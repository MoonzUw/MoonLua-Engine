//! Comportamentos de stage que no FNF ficam em scripts (`scripts/stages/*.hxc`):
//!
//! - **spookyMansion** (semana 2): a cada beat, 10% de chance de relâmpago
//!   (se já passaram 8–24 beats do último): som `thunder_1/2`, animação
//!   `lightning` do prop `halloweenBG`, BF e GF com `scared`.
//! - **phillyTrain** (semana 3): as janelas (`lights`) trocam de cor a cada
//!   4 beats e vão apagando; o trem (`train`) passa de vez em quando
//!   (`train_passes.ogg`), com a GF em `hairBlow` e depois `hairFall`.
//!
//! - **spookyMansionErect**: o mesmo relâmpago, mas o clarão são camadas (`bgLight`, `stairsLight`), quase apagadas
//!   fora dele ([`AMBIENT_LIGHT`]), e a versão normal dos personagens `-dark` ([`ScriptAction::CharLight`]).
//!
//! - **limoRide** (semana 4): 10% de chance por beat de um carro passar (`fastCar`, `carPass0/1`); na versão Erect,
//!   também a estrela cadente (`shootingStar`).
//!
//! Lógica pura (sem GPU nem áudio): devolve [`ScriptAction`]s que a cena
//! aplica no stage, nos personagens e no áudio. Aleatoriedade com semente
//! fixa para os testes.
//!
//! Despacho: [`StageScript::load`] junta o comportamento nativo (tabela
//! [`NATIVE`], por id do stage) com os scripts do mod achados por
//! [`script_entry::stage_scripts`] (`.lua` = hook, `.hx`/`.hxc` = no-op + log).

use crate::script_entry::{self, ScriptEntry};

/// Quem recebe uma animação.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Boyfriend,
    Girlfriend,
    Opponent,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ScriptAction {
    /// Toca animação num prop animado.
    LayerAnim { layer: &'static str, anim: &'static str },
    /// Posição x absoluta de um prop.
    LayerX { layer: &'static str, x: f32 },
    /// Cor (RGB 0..1) e alpha de um prop.
    LayerTint { layer: &'static str, rgb: [f32; 3], alpha: f32 },
    /// Som relativo à pasta da semana (`sounds/thunder_1.ogg`).
    Sound(String),
    /// Animação num personagem; `force = false` não reinicia se já estiver tocando.
    CharAnim { target: Target, anim: &'static str, force: bool },
    /// Clarão sobre todos os personagens que têm camada normal: 0 = só a escura (repouso), 1 = só a normal.
    CharLight(f32),
    /// Zoom padrão da câmera, declarado na montagem do cenário.
    CameraZoom(f32),
    /// O cenário esconde (ou mostra) a GF.
    HideGirlfriend(bool),
    /// Deslocamento da câmera quando ela foca alguém.
    CameraOffset { target: Target, offset: [f32; 2] },
    /// Comando desconhecido ou valor que não é constante: não faz nada.
    NoOp,
}

impl ScriptAction {
    /// Lê uma atribuição `target = value` da montagem de um cenário (`.hxc`/`.hx`). Só aceita constantes; todo o resto
    /// é [`NoOp`](Self::NoOp).
    pub fn from_assignment(target: &str, value: &str) -> Self {
        let (target, value) = (target.trim(), value.trim());
        let (owner, field) = target.rsplit_once('.').unwrap_or(("", target));
        let number = |s: &str| s.trim().parse().ok().filter(|n: &f32| n.is_finite());
        let zoom = || number(value).filter(|z| *z > 0.05 && *z < 10.0).map(Self::CameraZoom);
        let offset = |target| {
            let (x, y) = value.strip_prefix('[')?.strip_suffix(']')?.split_once(',')?;
            Some(Self::CameraOffset { target, offset: [number(x)?, number(y)?] })
        };
        let action = match field {
            "camZoom" | "defaultCamZoom" => zoom(),
            "cameraZoom" if owner.ends_with("_data") => zoom(),
            "hideGirlfriend" | "hide_girlfriend" => value.parse().ok().map(Self::HideGirlfriend),
            "cameraOffsets" => match owner.rsplit_once("_data.characters.").map(|o| o.1) {
                Some("bf") => offset(Target::Boyfriend),
                Some("dad") => offset(Target::Opponent),
                Some("gf") => offset(Target::Girlfriend),
                _ => None,
            },
            "boyfriendCameraOffset" => offset(Target::Boyfriend),
            "opponentCameraOffset" => offset(Target::Opponent),
            "girlfriendCameraOffset" => offset(Target::Girlfriend),
            _ => None,
        };
        action.unwrap_or(Self::NoOp)
    }
}

/// xorshift64* simples e determinístico.
#[derive(Debug, Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }

    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub fn next_f32(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }

    pub fn chance(&mut self, percent: f32) -> bool {
        self.next_f32() * 100.0 < percent
    }

    /// Inteiro em `min..=max`.
    pub fn range(&mut self, min: i64, max: i64) -> i64 {
        min + (self.next_u64() % ((max - min + 1).max(1) as u64)) as i64
    }
}

#[derive(Debug, Clone)]
pub struct Spooky {
    pub last_strike: i64,
    pub offset: i64,
}

/// Relâmpago do `spookyMansionErect`.
#[derive(Debug, Clone)]
pub struct SpookyErect {
    pub last_strike: i64,
    pub offset: i64,
    /// Segundos desde o relâmpago, enquanto o clarão dura.
    pub flash: Option<f32>,
}

/// Camadas acesas só durante o relâmpago.
const ERECT_LIGHTS: [&str; 2] = ["bgLight", "stairsLight"];

/// Luz do cenário em repouso, igual no fundo e nos personagens. No V-Slice é 0: os personagens `-dark` viram silhuetas
/// num quarto quase preto. Aqui sobra o bastante para ler os dois.
pub const AMBIENT_LIGHT: f32 = 0.35;

/// Limites do apoio (caixa de som, A-Bot) de um personagem num cenário.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SupportLayout {
    /// Largura máxima do corpo do apoio, em px do mundo.
    pub max_width: f32,
    /// Assento de uma caixa de som (0..1 do quadro dela): não sai do lugar ao escalar.
    pub pivot: [f32; 2],
}

impl SupportLayout {
    /// Tamanho do script, encolhendo em volta do assento (meio do tampo).
    pub const DEFAULT: Self = Self { max_width: f32::INFINITY, pivot: [0.5, 0.28] };
    /// Assento na borda de cima, para apoios sem nada acima dele.
    pub const TOP_SEAT: [f32; 2] = [0.5, 0.04];
    /// Menor escala: abaixo dela o personagem já não parece sentado em nada.
    pub const MIN_SCALE: f32 = 0.4;

    /// Escala de um apoio de largura `width` com `below` px do assento à base, quando só cabem `room`. Nunca aumenta.
    pub fn fit(&self, width: f32, below: f32, room: f32) -> f32 {
        let part = |have: f32, need: f32| if need > 0.0 { have / need } else { 1.0 };
        part(room, below).min(part(self.max_width, width)).clamp(Self::MIN_SCALE, 1.0)
    }
}

/// Apoio da GF no `spookyMansionErect`, onde o vão entre os cantores é estreito: mais largo que isto, passa por trás dos
/// dois.
pub const ERECT_SUPPORT: SupportLayout = SupportLayout { max_width: 443.7, ..SupportLayout::DEFAULT };

/// Intensidade do clarão `t` segundos depois do relâmpago: acende, apaga em 0,06 s, reacende em 0,12 s e volta à luz de
/// repouso em até 1,5 s.
pub fn lightning_light(t: f32) -> f32 {
    if t < 0.06 {
        1.0
    } else if t < 0.12 {
        AMBIENT_LIGHT
    } else {
        (1.0 - (t - 0.12) / 1.5).clamp(AMBIENT_LIGHT, 1.0)
    }
}

fn push_light(out: &mut Vec<ScriptAction>, light: f32) {
    out.extend(ERECT_LIGHTS.map(|layer| ScriptAction::LayerTint { layer, rgb: [1.0; 3], alpha: light }));
    out.push(ScriptAction::CharLight(light));
}

/// Cores das janelas do Philly (PhillyTrainStage).
pub const PHILLY_LIGHT_COLORS: [u32; 5] = [0x31A2FD, 0x31FD8C, 0xFB33F5, 0xFD4531, 0xFBA633];

fn rgb(c: u32) -> [f32; 3] {
    [((c >> 16) & 0xFF) as f32 / 255.0, ((c >> 8) & 0xFF) as f32 / 255.0, (c & 0xFF) as f32 / 255.0]
}

#[derive(Debug, Clone)]
pub struct Philly {
    pub light: usize,
    pub lights_alpha: f32,
    pub train_x: f32,
    pub train_moving: bool,
    pub train_started: bool,
    pub train_finishing: bool,
    pub train_cars: i32,
    pub train_cooldown: i64,
    /// Tempo desde que o som do trem começou (s).
    pub train_sound_time: f32,
    frame_timer: f32,
}

/// Posição inicial/de reinício do trem (FNF: `FlxG.width + 200`).
pub const TRAIN_RESET_X: f32 = 1480.0;

impl Default for Philly {
    fn default() -> Self {
        Self {
            light: 0,
            lights_alpha: 0.0,
            train_x: 2000.0,
            train_moving: false,
            train_started: false,
            train_finishing: false,
            train_cars: 8,
            train_cooldown: 0,
            train_sound_time: 0.0,
            frame_timer: 0.0,
        }
    }
}

/// Onde o carro espera para passar (LimoRideStage).
pub const CAR_RESET_X: f32 = -12600.0;

#[derive(Debug, Clone, Default)]
pub struct Limo {
    /// Carro na pista: `(x, px por segundo, tempo desde a saída)`.
    pub car: Option<(f32, f32, f32)>,
    /// Beat da próxima estrela permitida.
    pub next_star: i64,
}

#[derive(Debug, Clone)]
pub enum Behavior {
    None,
    SpookyMansion(Spooky),
    SpookyErect(SpookyErect),
    PhillyTrain(Philly),
    LimoRide(Limo),
}

/// Comportamento nativo de um stage do jogo base: ids aceitos (v0.8 e
/// nomes antigos/Psych) e o construtor.
pub struct NativeStage {
    pub ids: &'static [&'static str],
    pub make: fn() -> Behavior,
}

/// Tabela de comportamentos nativos. Stage novo = uma linha aqui.
pub const NATIVE: &[NativeStage] = &[
    NativeStage { ids: &["spookyMansion", "spooky"], make: || Behavior::SpookyMansion(Spooky { last_strike: 0, offset: 8 }) },
    NativeStage {
        ids: &["spookyMansionErect"],
        make: || Behavior::SpookyErect(SpookyErect { last_strike: 0, offset: 8, flash: None }),
    },
    NativeStage { ids: &["limoRide", "limoRideErect", "limo"], make: || Behavior::LimoRide(Limo::default()) },
    NativeStage { ids: &["phillyTrain", "philly"], make: || Behavior::PhillyTrain(Philly::default()) },
];

/// Comportamento nativo para o id (comparação exata; vazio = nenhum).
pub fn native_behavior(name: &str) -> Behavior {
    NATIVE.iter().find(|n| n.ids.contains(&name)).map_or(Behavior::None, |n| (n.make)())
}

#[derive(Debug, Clone)]
pub struct StageScript {
    pub behavior: Behavior,
    /// Scripts do mod para este stage (hooks Lua e HScripts em no-op).
    pub scripts: Vec<ScriptEntry>,
    /// Spookeez: relâmpago sem som no beat 4 ([`set_song`](Self::set_song)).
    pub opening_strike: bool,
    rng: Rng,
}

impl StageScript {
    /// Só o comportamento nativo (lógica pura, sem disco).
    pub fn for_stage(name: &str, seed: u64) -> Self {
        Self { behavior: native_behavior(name), scripts: Vec::new(), opening_strike: false, rng: Rng::new(seed) }
    }

    /// Nativo + scripts do mod encontrados nos assets.
    pub fn load(name: &str, seed: u64) -> Self {
        Self { scripts: script_entry::stage_scripts(name), ..Self::for_stage(name, seed) }
    }

    /// Hooks Lua a entregar ao sandbox.
    pub fn lua_hooks(&self) -> impl Iterator<Item = &std::path::Path> {
        self.scripts.iter().filter_map(ScriptEntry::lua_path)
    }

    pub fn is_none(&self) -> bool {
        matches!(self.behavior, Behavior::None)
    }

    /// Como desenhar o apoio da GF, se o script dela tiver um. O tamanho ainda pode diminuir para caber acima da barra.
    pub fn support_layout(&self) -> SupportLayout {
        if matches!(self.behavior, Behavior::SpookyErect(_)) { ERECT_SUPPORT } else { SupportLayout::DEFAULT }
    }

    /// Diz qual é a música (alguns cenários têm um momento marcado numa delas).
    pub fn set_song(&mut self, song: &str) {
        self.opening_strike = song.to_lowercase().starts_with("spookeez");
    }

    /// Estado do cenário antes do primeiro quadro, que o JSON não traz: as luzes do relâmpago começam em repouso.
    pub fn start(&self) -> Vec<ScriptAction> {
        let mut out = Vec::new();
        if let Behavior::SpookyErect(_) = self.behavior {
            push_light(&mut out, AMBIENT_LIGHT);
        }
        out
    }

    pub fn on_beat(&mut self, beat: i64) -> Vec<ScriptAction> {
        let mut out = Vec::new();
        let rng = &mut self.rng;
        match &mut self.behavior {
            Behavior::None => {}
            Behavior::SpookyMansion(s) => {
                if rng.chance(10.0) && beat > s.last_strike + s.offset {
                    let n = rng.range(1, 2);
                    out.push(ScriptAction::Sound(format!("sounds/thunder_{n}.ogg")));
                    out.push(ScriptAction::LayerAnim { layer: "halloweenBG", anim: "lightning" });
                    out.push(ScriptAction::CharAnim { target: Target::Boyfriend, anim: "scared", force: true });
                    out.push(ScriptAction::CharAnim { target: Target::Girlfriend, anim: "scared", force: true });
                    s.last_strike = beat;
                    s.offset = rng.range(8, 24);
                }
            }
            Behavior::SpookyErect(s) => {
                let opening = self.opening_strike && beat == 4;
                let random = rng.chance(10.0) && beat > s.last_strike + s.offset;
                if opening || random {
                    if random {
                        out.push(ScriptAction::Sound(format!("sounds/thunder_{}.ogg", rng.range(1, 2))));
                    }
                    push_light(&mut out, 1.0);
                    out.push(ScriptAction::CharAnim { target: Target::Boyfriend, anim: "scared", force: true });
                    out.push(ScriptAction::CharAnim { target: Target::Girlfriend, anim: "scared", force: true });
                    *s = SpookyErect { last_strike: beat, offset: rng.range(8, 24), flash: Some(0.0) };
                }
            }
            Behavior::LimoRide(l) => {
                if rng.chance(10.0) && l.car.is_none() {
                    // FNF: random(170, 220) / elapsed * 3, a 60 quadros por segundo.
                    l.car = Some((CAR_RESET_X, rng.range(170, 220) as f32 * 180.0, 0.0));
                    out.push(ScriptAction::Sound(format!("sounds/carPass{}.ogg", rng.range(0, 1))));
                }
                if rng.chance(10.0) && beat > l.next_star {
                    out.push(ScriptAction::LayerX { layer: "shootingStar", x: rng.range(50, 900) as f32 });
                    out.push(ScriptAction::LayerAnim { layer: "shootingStar", anim: "shooting star" });
                    l.next_star = beat + rng.range(4, 8);
                }
            }
            Behavior::PhillyTrain(p) => {
                if !p.train_moving {
                    p.train_cooldown += 1;
                }
                if beat.rem_euclid(4) == 0 {
                    // Cor nova, diferente da atual.
                    let mut next = rng.range(0, PHILLY_LIGHT_COLORS.len() as i64 - 1) as usize;
                    if next == p.light {
                        next = (next + 1) % PHILLY_LIGHT_COLORS.len();
                    }
                    p.light = next;
                    p.lights_alpha = 1.0;
                }
                if beat.rem_euclid(8) == 4 && rng.chance(30.0) && !p.train_moving && p.train_cooldown > 8 {
                    p.train_cooldown = rng.range(-4, 0);
                    p.train_moving = true;
                    p.train_sound_time = 0.0;
                    out.push(ScriptAction::Sound("sounds/train_passes.ogg".into()));
                }
            }
        }
        out
    }

    pub fn update(&mut self, dt: f32, crochet_ms: f64) -> Vec<ScriptAction> {
        let mut out = Vec::new();
        if let Behavior::SpookyErect(s) = &mut self.behavior {
            if let Some(t) = &mut s.flash {
                *t += dt;
                let light = lightning_light(*t);
                push_light(&mut out, light);
                if *t >= 0.12 && light <= AMBIENT_LIGHT {
                    s.flash = None;
                }
            }
            return out;
        }
        if let Behavior::LimoRide(l) = &mut self.behavior {
            if let Some((x, speed, time)) = &mut l.car {
                *x += *speed * dt;
                *time += dt;
                // Dois segundos depois ele volta para o ponto de espera.
                let done = *time >= 2.0;
                out.push(ScriptAction::LayerX { layer: "fastCar", x: if done { CAR_RESET_X } else { *x } });
                if done {
                    l.car = None;
                }
            }
            return out;
        }
        let Behavior::PhillyTrain(p) = &mut self.behavior else { return out };
        // Janelas apagando (como o shader de luz do PhillyTrainStage).
        p.lights_alpha = (p.lights_alpha - (crochet_ms as f32 / 1000.0) * dt * 1.5).max(0.0);
        out.push(ScriptAction::LayerTint { layer: "lights", rgb: rgb(PHILLY_LIGHT_COLORS[p.light]), alpha: p.lights_alpha });

        if p.train_moving {
            p.train_sound_time += dt;
            p.frame_timer += dt;
            while p.frame_timer >= 1.0 / 24.0 {
                p.frame_timer -= 1.0 / 24.0;
                // updateTrainPos
                if p.train_sound_time >= 4.7 {
                    p.train_started = true;
                    out.push(ScriptAction::CharAnim { target: Target::Girlfriend, anim: "hairBlow", force: false });
                }
                if p.train_started {
                    p.train_x -= 400.0;
                    if p.train_x < -2000.0 && !p.train_finishing {
                        p.train_x = -1150.0;
                        p.train_cars -= 1;
                        if p.train_cars <= 0 {
                            p.train_finishing = true;
                        }
                    }
                    if p.train_x < -4000.0 && p.train_finishing {
                        // trainReset
                        out.push(ScriptAction::CharAnim { target: Target::Girlfriend, anim: "hairFall", force: true });
                        p.train_x = TRAIN_RESET_X;
                        p.train_moving = false;
                        p.train_cars = 8;
                        p.train_finishing = false;
                        p.train_started = false;
                        break;
                    }
                }
            }
        }
        out.push(ScriptAction::LayerX { layer: "train", x: p.train_x });
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assignments_become_typed_actions_and_the_rest_is_a_no_op() {
        let a = ScriptAction::from_assignment;
        let cam = |target, offset| ScriptAction::CameraOffset { target, offset };
        assert_eq!(a("PlayState.instance.defaultCamZoom", "0.65"), ScriptAction::CameraZoom(0.65));
        assert_eq!(a("this._data.cameraZoom", " 0.45 "), ScriptAction::CameraZoom(0.45));
        assert_eq!(a("hideGirlfriend", "true"), ScriptAction::HideGirlfriend(true));
        assert_eq!(a("_data.characters.bf.cameraOffsets", "[-100, 5.5]"), cam(Target::Boyfriend, [-100.0, 5.5]));
        assert_eq!(a("game.opponentCameraOffset", "[1, 2]"), cam(Target::Opponent, [1.0, 2.0]));
        for (target, value) in [
            ("", ""), ("spawnGhost", "true"), ("defaultCamZoom", "zoom * 2"), ("defaultCamZoom", "NaN"), ("defaultCamZoom", "0"),
            ("other.cameraZoom", "0.5"), ("hideGirlfriend", "!x"), ("_data.characters.bf.cameraOffsets", "[1]"),
            ("_data.characters.bf.cameraOffsets", "[1, 2, 3]"), ("_data.characters.x.cameraOffsets", "[1, 2]"), ("a.cameraOffsets", "[1, 2]"),
        ] {
            assert_eq!(a(target, value), ScriptAction::NoOp, "{target} = {value}");
        }
    }

    #[test]
    fn picks_script_by_stage_name() {
        assert!(matches!(StageScript::for_stage("spookyMansion", 1).behavior, Behavior::SpookyMansion(_)));
        assert!(matches!(StageScript::for_stage("phillyTrain", 1).behavior, Behavior::PhillyTrain(_)));
        assert!(StageScript::for_stage("mainStage", 1).is_none());
        assert!(StageScript::for_stage("mainStage", 1).on_beat(4).is_empty());
        assert!(matches!(StageScript::for_stage("philly", 1).behavior, Behavior::PhillyTrain(_)));
        assert!(StageScript::for_stage("", 1).is_none());
        assert!(StageScript::for_stage("../spooky", 1).is_none());
    }

    #[test]
    fn native_table_ids_are_unique() {
        let mut ids: Vec<&str> = NATIVE.iter().flat_map(|n| n.ids.iter().copied()).collect();
        let n = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), n);
    }

    #[test]
    fn load_without_mod_scripts_keeps_native() {
        let s = StageScript::load("stageQueNaoExisteXYZ", 1);
        assert!(s.is_none() && s.scripts.is_empty() && s.lua_hooks().next().is_none());
        assert!(matches!(StageScript::load("spookyMansion", 1).behavior, Behavior::SpookyMansion(_)));
    }

    #[test]
    fn rng_is_deterministic_and_in_range() {
        let mut a = Rng::new(42);
        let mut b = Rng::new(42);
        for _ in 0..100 {
            let v = a.range(8, 24);
            assert_eq!(v, b.range(8, 24));
            assert!((8..=24).contains(&v));
        }
    }

    #[test]
    fn spooky_lightning_eventually_strikes_with_spacing() {
        let mut s = StageScript::for_stage("spookyMansion", 7);
        let mut strikes = Vec::new();
        for beat in 0..2000 {
            let acts = s.on_beat(beat);
            if acts.iter().any(|a| matches!(a, ScriptAction::LayerAnim { anim: "lightning", .. })) {
                assert!(acts.contains(&ScriptAction::CharAnim { target: Target::Boyfriend, anim: "scared", force: true }));
                assert!(acts.iter().any(|a| matches!(a, ScriptAction::Sound(f) if f.starts_with("sounds/thunder_"))));
                strikes.push(beat);
            }
        }
        assert!(strikes.len() > 5);
        assert!(strikes.windows(2).all(|w| w[1] - w[0] > 8));
    }

    /// As luzes do `spookyMansionErect` ficavam acesas para sempre, com os personagens escuros na frente.
    #[test]
    fn erect_mansion_lights_only_shine_during_lightning() {
        let light = |acts: &[ScriptAction]| -> Option<f32> {
            let c = acts.iter().find_map(|a| if let ScriptAction::CharLight(l) = a { Some(*l) } else { None })?;
            // Cenário e personagens mudam juntos.
            for layer in ["bgLight", "stairsLight"] {
                assert!(acts.contains(&ScriptAction::LayerTint { layer, rgb: [1.0; 3], alpha: c }), "{layer} {c}");
            }
            Some(c)
        };
        let mut s = StageScript::for_stage("spookyMansionErect", 7);
        s.set_song("Spookeez (Nene Mix)");
        assert_eq!(light(&s.start()), Some(AMBIENT_LIGHT), "em repouso");
        assert!((0..4).all(|b| s.on_beat(b).is_empty()) && s.update(0.1, 400.0).is_empty());
        let strike = s.on_beat(4);
        assert_eq!(light(&strike), Some(1.0));
        assert!(!strike.iter().any(|a| matches!(a, ScriptAction::Sound(_))), "o da abertura não tem trovão");
        let mut seen = Vec::new();
        for _ in 0..120 {
            seen.extend(light(&s.update(1.0 / 60.0, 400.0)));
        }
        assert!(seen.iter().take(8).any(|l| *l == AMBIENT_LIGHT), "pisca antes do clarão longo");
        assert_eq!(seen.last(), Some(&AMBIENT_LIGHT), "volta ao repouso");
        assert!(seen.len() < 110, "e para de mandar ações");

        // Outra música: só os sorteados, com trovão e espaçados.
        let mut s = StageScript::for_stage("spookyMansionErect", 7);
        s.set_song("South");
        let strikes: Vec<i64> = (0..2000).filter(|b| !s.on_beat(*b).is_empty()).collect();
        assert!(strikes.len() > 5 && strikes.windows(2).all(|w| w[1] - w[0] > 8));
    }

    #[test]
    fn support_scale_fits_the_room_and_never_grows() {
        let l = SupportLayout::DEFAULT;
        assert_eq!(l.fit(700.0, 300.0, 900.0), 1.0);
        assert_eq!(l.fit(700.0, 300.0, 300.0), 1.0);
        assert!((l.fit(700.0, 300.0, 180.0) - 0.6).abs() < 1e-5);
        assert_eq!(l.fit(700.0, 300.0, -50.0), SupportLayout::MIN_SCALE);
        assert_eq!(l.fit(0.0, 0.0, 100.0), 1.0, "apoio vazio");
        let narrow = SupportLayout { max_width: 350.0, ..l };
        assert_eq!(narrow.fit(700.0, 300.0, 900.0), 0.5);
        assert_eq!(narrow.fit(200.0, 300.0, 900.0), 1.0);
        assert_eq!(StageScript::for_stage("mainStage", 1).support_layout(), SupportLayout::DEFAULT);
        assert_eq!(StageScript::for_stage("spookyMansionErect", 1).support_layout(), ERECT_SUPPORT);
    }

    #[test]
    fn limo_car_passes_and_goes_back() {
        for id in ["limoRide", "limoRideErect"] {
            let mut s = StageScript::for_stage(id, 5);
            let start = (0..500).find(|b| s.on_beat(*b).iter().any(|a| matches!(a, ScriptAction::Sound(f) if f.starts_with("sounds/carPass"))));
            assert!(start.is_some(), "{id}: nenhum carro");
            let xs: Vec<f32> = (0..200)
                .flat_map(|_| s.update(1.0 / 60.0, 400.0))
                .filter_map(|a| if let ScriptAction::LayerX { layer: "fastCar", x } = a { Some(x) } else { None })
                .collect();
            assert!(xs[0] > CAR_RESET_X && xs.iter().any(|x| *x > 2000.0), "{id}");
            assert_eq!(xs.last(), Some(&CAR_RESET_X), "{id}: volta ao ponto de espera");
        }
    }

    #[test]
    fn philly_lights_and_train_cycle() {
        let mut s = StageScript::for_stage("phillyTrain", 3);
        s.on_beat(4);
        let Behavior::PhillyTrain(p) = &s.behavior else { panic!() };
        assert_eq!(p.lights_alpha, 1.0);
        let acts = s.update(0.5, 400.0);
        assert!(acts.iter().any(|a| matches!(a, ScriptAction::LayerTint { layer: "lights", alpha, .. } if *alpha < 1.0)));

        // Força o trem a sair e roda até ele voltar.
        let mut started = false;
        for beat in 5..2000 {
            if s.on_beat(beat).contains(&ScriptAction::Sound("sounds/train_passes.ogg".into())) {
                started = true;
                break;
            }
        }
        assert!(started);
        let mut blew = false;
        let mut fell = false;
        for _ in 0..(60 * 30) {
            for a in s.update(1.0 / 60.0, 400.0) {
                match a {
                    ScriptAction::CharAnim { anim: "hairBlow", .. } => blew = true,
                    ScriptAction::CharAnim { anim: "hairFall", .. } => fell = true,
                    _ => {}
                }
            }
            if fell {
                break;
            }
        }
        assert!(blew && fell);
        let Behavior::PhillyTrain(p) = &s.behavior else { panic!() };
        assert!(!p.train_moving);
        assert_eq!(p.train_x, TRAIN_RESET_X);
    }
}
