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
//! - **phillyTrainErect**: o mesmo trem e as mesmas janelas, com as cores da versão Erect.
//!
//! - **phillyStreets** (weekend 1, com a Erect): semáforo, carros nos dois sentidos e a chuva, que aperta ao longo da música.
//!
//! - **phillyBlazin** (com a Erect): raios com clarão a cada 7–15 s, chuva forte que quase para no ar entre um golpe e
//!   outro, e os lutadores escurecidos.
//!
//! - **tankmanBattlefield** (semana 7): o tanque que dá a volta no fundo; na Erect, o atirador que bebe.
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
    /// Posição e giro (graus) absolutos de um prop.
    LayerPlace { layer: &'static str, pos: [f32; 2], angle: f32 },
    /// Opacidade de um prop, no lugar da do JSON.
    LayerAlpha { layer: &'static str, alpha: f32 },
    /// Cor que multiplica um personagem.
    CharTint { target: Target, rgb: [f32; 3] },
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
    /// Cores das janelas.
    pub colors: [u32; 5],
}

/// Cores das janelas do `phillyTrainErect`.
pub const PHILLY_ERECT_LIGHT_COLORS: [u32; 5] = [0xB66F43, 0x329A6D, 0x932C28, 0x2663AC, 0x502D64];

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
            colors: PHILLY_LIGHT_COLORS,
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

/// Um carro do `phillyStreets` numa curva de Bézier.
#[derive(Debug, Clone, Copy)]
struct Drive {
    path: [[f32; 2]; 3],
    /// Giro no começo e no fim (graus).
    turn: [f32; 2],
    seconds: f32,
    delay: f32,
    time: f32,
    ease: fn(f32) -> f32,
    /// Para no semáforo no fim.
    stops: bool,
}

impl Drive {
    /// Posição e giro agora.
    fn place(&self) -> ([f32; 2], f32) {
        let t = (self.ease)(((self.time - self.delay) / self.seconds).clamp(0.0, 1.0));
        let u = 1.0 - t;
        let at = |i: usize| u * u * self.path[0][i] + 2.0 * u * t * self.path[1][i] + t * t * self.path[2][i];
        ([at(0), at(1)], self.turn[0] + (self.turn[1] - self.turn[0]) * t)
    }

    fn done(&self) -> bool {
        self.time >= self.delay + self.seconds
    }
}

#[derive(Debug, Clone, Default)]
pub struct Streets {
    /// Semáforo vermelho.
    pub red: bool,
    last_change: i64,
    interval: i64,
    /// Carro da pista de cá e da de lá.
    cars: [Option<Drive>; 2],
    /// Desvio da arte do carro sorteado.
    art: [[f32; 2]; 2],
    /// Parado no sinal vermelho.
    waiting: bool,
}

const CAR_LAYERS: [&str; 2] = ["phillyCars", "phillyCars2"];
/// `(animação, desvio da arte, segundos no mínimo e no máximo)` de cada modelo.
const CARS: [(&str, [f32; 2], [f32; 2]); 4] =
    [("car1", [0.0, 0.0], [1.0, 1.7]), ("car2", [20.0, -15.0], [0.6, 1.2]), ("car3", [30.0, 50.0], [1.5, 2.5]), ("car4", [10.0, 60.0], [1.5, 2.5])];

impl Streets {
    fn new() -> Self {
        Self { interval: 8, ..Default::default() }
    }

    /// Carro novo: da esquerda para a direita (0) ou voltando (1). Com o sinal vermelho, o de cá para nele.
    fn drive(&mut self, lane: usize, rng: &mut Rng, out: &mut Vec<ScriptAction>) {
        let (anim, art, [min, max]) = CARS[rng.range(0, 3) as usize];
        let seconds = min + (max - min) * rng.next_f32();
        let (path, turn, ease): (_, _, fn(f32) -> f32) = match (lane, self.red) {
            (0, true) => ([[1173.4, 860.7], [1383.4, 835.7], [1563.4, 826.7]], [-7.0, -5.0], |t| 1.0 - (1.0 - t).powi(3)),
            (0, false) => ([[1263.4, 850.7], [2093.4, 761.7], [2795.4, 1058.7]], [-8.0, 18.0], |t| t),
            _ => ([[2795.4, 1018.7], [2093.4, 781.7], [1263.4, 870.7]], [18.0, -8.0], |t| t),
        };
        let stops = lane == 0 && self.red;
        self.art[lane] = art;
        self.cars[lane] = Some(Drive { path, turn, seconds, delay: 0.0, time: 0.0, ease, stops });
        out.push(ScriptAction::LayerAnim { layer: CAR_LAYERS[lane], anim });
    }

    /// O sinal abriu para o carro que esperava.
    fn leave(&mut self, rng: &mut Rng) {
        self.waiting = false;
        self.cars[0] = Some(Drive {
            path: [[1563.4, 826.7], [2093.4, 761.7], [2795.4, 1058.7]],
            turn: [-5.0, 18.0],
            seconds: 1.8 + 1.2 * rng.next_f32(),
            delay: 0.2 + rng.next_f32(),
            time: 0.0,
            ease: |t| 1.0 - (t * std::f32::consts::FRAC_PI_2).cos(),
            stops: false,
        });
    }

    fn on_beat(&mut self, beat: i64, rng: &mut Rng, out: &mut Vec<ScriptAction>) {
        let change = beat == self.last_change + self.interval;
        if rng.chance(10.0) && !change && self.cars[0].is_none() && !self.waiting {
            self.drive(0, rng, out);
        }
        if rng.chance(10.0) && !change && self.cars[1].is_none() && !self.red {
            self.drive(1, rng, out);
        }
        if change {
            self.last_change = beat;
            self.red = !self.red;
            self.interval = if self.red { 20 } else { 30 };
            let anim = if self.red { "tored" } else { "togreen" };
            out.push(ScriptAction::LayerAnim { layer: "phillyTraffic", anim });
            if !self.red && self.waiting {
                self.leave(rng);
            }
        }
    }

    fn update(&mut self, dt: f32, rng: &mut Rng, out: &mut Vec<ScriptAction>) {
        for lane in 0..2 {
            let Some(car) = &mut self.cars[lane] else { continue };
            car.time += dt;
            let (p, angle) = car.place();
            let (done, stops) = (car.done(), car.stops);
            let art = self.art[lane];
            out.push(ScriptAction::LayerPlace { layer: CAR_LAYERS[lane], pos: [p[0] - art[0], p[1] - art[1]], angle });
            if done {
                self.cars[lane] = None;
                if stops {
                    self.waiting = true;
                    if !self.red {
                        self.leave(rng);
                    }
                }
            }
        }
    }
}

/// Raios de Blazin'.
#[derive(Debug, Clone)]
pub struct Storm {
    /// Segundos até o próximo raio.
    pub next: f32,
    /// Segundos desde o raio, enquanto o clarão dura.
    pub flash: Option<f32>,
}

/// Camadas acesas só pelo raio: `(nome, opacidade no começo, segundos até apagar)`.
const STORM_LIGHTS: [(&str, f32, f32); 3] = [("skyAdditive", 0.7, STORM_LONG), ("foregroundMultiply", 0.64, STORM_LONG), ("additionalLighten", 0.3, STORM_SHORT)];
const STORM_LONG: f32 = 1.5;
const STORM_SHORT: f32 = 0.3;
/// Luz normal dos lutadores e do espectador, e a de todos no instante do raio.
const STORM_CAST: [(Target, f32); 3] = [(Target::Boyfriend, 0.871), (Target::Opponent, 0.871), (Target::Girlfriend, 0.533)];
const STORM_DARK: f32 = 0.376;

impl Storm {
    fn cast(out: &mut Vec<ScriptAction>, flash: f32) {
        out.extend(STORM_CAST.map(|(target, lit)| {
            let c = STORM_DARK + (lit - STORM_DARK) * (flash / STORM_SHORT).min(1.0);
            ScriptAction::CharTint { target, rgb: [c; 3] }
        }));
    }

    fn update(&mut self, dt: f32, rng: &mut Rng, calm: bool, out: &mut Vec<ScriptAction>) {
        self.next -= dt;
        if self.next <= 0.0 {
            self.next = 7.0 + 8.0 * rng.next_f32();
            self.flash = Some(0.0);
            let x = if rng.chance(65.0) { rng.range(-250, 280) } else { rng.range(780, 900) };
            out.push(ScriptAction::LayerX { layer: "lightning", x: x as f32 });
            out.push(ScriptAction::LayerAlpha { layer: "lightning", alpha: 1.0 });
            out.push(ScriptAction::LayerAnim { layer: "lightning", anim: "strike" });
            out.push(ScriptAction::Sound(format!("sounds/Lightning{}.ogg", rng.range(1, 3))));
        }
        let Some(t) = &mut self.flash else { return };
        *t += dt;
        let now = *t;
        if !calm {
            out.extend(STORM_LIGHTS.map(|(layer, from, secs)| ScriptAction::LayerAlpha { layer, alpha: from * (1.0 - now / secs).max(0.0) }));
        }
        Self::cast(out, now);
        if now >= STORM_LONG {
            self.flash = None;
            out.push(ScriptAction::LayerAlpha { layer: "lightning", alpha: 0.0 });
        }
    }
}

/// Tanque do fundo da semana 7: ângulo na volta e velocidade (graus por segundo). Na Erect, só o atirador.
#[derive(Debug, Clone, Default)]
pub struct Battlefield {
    pub angle: f32,
    pub speed: f32,
    erect: bool,
}

impl Battlefield {
    /// O tanque anda num arco enorme, só com a parte de cima dele acima do chão.
    fn place(&self) -> Option<ScriptAction> {
        let (sin, cos) = (self.angle + 180.0).to_radians().sin_cos();
        let pos = [400.0 + cos * 1500.0, 1300.0 + sin * 1100.0];
        (!self.erect).then_some(ScriptAction::LayerPlace { layer: "tankRolling", pos, angle: self.angle - 75.0 })
    }
}

/// Chuva do cenário ([`StageScript::rain`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rain {
    /// Do começo ao fim da música.
    intensity: [f32; 2],
    /// `rainTimeScale`: a chuva de Blazin' quase para e cada nota a acelera.
    speed: f32,
    slows: bool,
    /// Relógio da queda.
    pub time: f32,
    pub color: [f32; 3],
}

#[derive(Debug, Clone)]
pub enum Behavior {
    None,
    SpookyMansion(Spooky),
    SpookyErect(SpookyErect),
    PhillyTrain(Philly),
    LimoRide(Limo),
    PhillyStreets(Streets),
    Blazin(Storm),
    Battlefield(Battlefield),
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
    NativeStage {
        ids: &["phillyTrainErect"],
        make: || Behavior::PhillyTrain(Philly { colors: PHILLY_ERECT_LIGHT_COLORS, ..Default::default() }),
    },
    NativeStage { ids: &["phillyStreets", "phillyStreetsErect"], make: || Behavior::PhillyStreets(Streets::new()) },
    NativeStage { ids: &["phillyBlazin", "phillyBlazinErect"], make: || Behavior::Blazin(Storm { next: 3.0, flash: None }) },
    NativeStage { ids: &["tankmanBattlefield"], make: || Behavior::Battlefield(Battlefield::default()) },
    NativeStage {
        ids: &["tankmanBattlefieldErect"],
        make: || Behavior::Battlefield(Battlefield { erect: true, ..Default::default() }),
    },
];

/// Chuva de um cenário nativo.
fn native_rain(name: &str) -> Option<Rain> {
    let color = if name.ends_with("Erect") { [0.659, 0.678, 0.710] } else { [0.4, 0.5, 0.8] };
    let rain = |intensity, slows| Some(Rain { intensity, speed: 1.0, slows, time: 0.0, color });
    match name {
        "phillyBlazin" => rain([0.5; 2], true),
        "phillyBlazinErect" => rain([0.3; 2], true),
        // O resto depende da música ([`StageScript::set_song`]).
        "phillyStreets" | "phillyStreetsErect" => rain([0.0; 2], false),
        _ => None,
    }
}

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
    /// Menos clarões ([`crate::settings::Settings::flashing_lights`] desligado).
    pub calm: bool,
    rain: Option<Rain>,
    erect: bool,
    rng: Rng,
}

impl StageScript {
    /// Só o comportamento nativo (lógica pura, sem disco).
    pub fn for_stage(name: &str, seed: u64) -> Self {
        let mut rng = Rng::new(seed);
        let mut behavior = native_behavior(name);
        if let Behavior::Battlefield(b) = &mut behavior {
            (b.angle, b.speed) = (rng.range(-90, 45) as f32, 5.0 + 2.0 * rng.next_f32());
        }
        let erect = name.ends_with("Erect");
        Self { behavior, scripts: Vec::new(), opening_strike: false, calm: false, rain: native_rain(name), erect, rng }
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
        let song = song.to_lowercase();
        self.opening_strike = song.starts_with("spookeez");
        if let (Behavior::PhillyStreets(_), Some(rain)) = (&self.behavior, &mut self.rain) {
            let [from, to] = match song.replace(' ', "-").as_str() {
                s if s.starts_with("darnell") => [0.0, 0.1],
                s if s.starts_with("lit-up") => [0.1, 0.2],
                s if s.starts_with("2hot") => [0.2, 0.4],
                _ => [0.0, 0.0],
            };
            // Na Erect a chuva é um décimo disso, contra um fundo já enevoado.
            let k = if self.erect { 0.1 } else { 1.0 };
            rain.intensity = [from * k, to * k];
        }
    }

    /// Leva a chuva de um script para outro (reinício da música).
    pub fn keep_song(&mut self, old: &Self) {
        (self.opening_strike, self.calm) = (old.opening_strike, old.calm);
        if let (Some(new), Some(old)) = (&mut self.rain, &old.rain) {
            new.intensity = old.intensity;
        }
    }

    /// `(intensidade agora, chuva)`, com `progress` = quanto da música já passou (0..1).
    pub fn rain(&self, progress: f32) -> Option<(f32, &Rain)> {
        let r = self.rain.as_ref()?;
        let now = r.intensity[0] + (r.intensity[1] - r.intensity[0]) * progress.clamp(0.0, 1.0);
        (now > 0.0).then_some((now, r))
    }

    /// Nota acertada: em Blazin' a chuva acelera.
    pub fn on_hit(&mut self) {
        if let Some(r) = self.rain.as_mut().filter(|r| r.slows) {
            r.speed += 0.7;
        }
    }

    /// Estado do cenário antes do primeiro quadro, que o JSON não traz: as luzes do relâmpago começam em repouso.
    pub fn start(&self) -> Vec<ScriptAction> {
        let mut out = Vec::new();
        if let Behavior::SpookyErect(_) = self.behavior {
            push_light(&mut out, AMBIENT_LIGHT);
        }
        if let Behavior::Blazin(_) = self.behavior {
            Storm::cast(&mut out, STORM_SHORT);
        }
        if let Behavior::Battlefield(b) = &self.behavior {
            out.extend(b.place());
        }
        out
    }

    pub fn on_beat(&mut self, beat: i64) -> Vec<ScriptAction> {
        let mut out = Vec::new();
        let rng = &mut self.rng;
        match &mut self.behavior {
            Behavior::None | Behavior::Blazin(_) => {}
            Behavior::PhillyStreets(s) => s.on_beat(beat, rng, &mut out),
            Behavior::Battlefield(b) => {
                if b.erect && rng.chance(2.0) {
                    out.push(ScriptAction::LayerAnim { layer: "sniper", anim: "sip" });
                }
            }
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
                    let mut next = rng.range(0, p.colors.len() as i64 - 1) as usize;
                    if next == p.light {
                        next = (next + 1) % p.colors.len();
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
        self.update_into(dt, crochet_ms, &mut out);
        out
    }

    /// [`update`](Self::update) num `Vec` reaproveitado: não aloca por frame.
    pub fn update_into(&mut self, dt: f32, crochet_ms: f64, out: &mut Vec<ScriptAction>) {
        if let Some(r) = &mut self.rain {
            r.time += dt * r.speed;
            if r.slows {
                // `smoothLerpPrecision(velocidade, 0.02, dt, 1.535)`: falta 1% depois de 1,535 s.
                r.speed = 0.02 + (r.speed - 0.02) * 0.01f32.powf(dt / 1.535);
            }
        }
        match &mut self.behavior {
            Behavior::PhillyStreets(s) => {
                s.update(dt, &mut self.rng, out);
                return;
            }
            Behavior::Blazin(s) => {
                s.update(dt, &mut self.rng, self.calm, out);
                return;
            }
            Behavior::Battlefield(b) => {
                b.angle += dt * b.speed;
                out.extend(b.place());
                return;
            }
            _ => {}
        }
        if let Behavior::SpookyErect(s) = &mut self.behavior {
            if let Some(t) = &mut s.flash {
                *t += dt;
                let light = lightning_light(*t);
                push_light(out, light);
                if *t >= 0.12 && light <= AMBIENT_LIGHT {
                    s.flash = None;
                }
            }
            return;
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
            return;
        }
        let Behavior::PhillyTrain(p) = &mut self.behavior else { return };
        // Janelas apagando (como o shader de luz do PhillyTrainStage).
        p.lights_alpha = (p.lights_alpha - (crochet_ms as f32 / 1000.0) * dt * 1.5).max(0.0);
        out.push(ScriptAction::LayerTint { layer: "lights", rgb: rgb(p.colors[p.light]), alpha: p.lights_alpha });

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

    #[test]
    fn erect_train_has_its_own_window_colors() {
        let mut s = StageScript::for_stage("phillyTrainErect", 3);
        s.on_beat(4);
        let Behavior::PhillyTrain(p) = &s.behavior else { panic!() };
        assert_eq!(p.colors, PHILLY_ERECT_LIGHT_COLORS);
        assert!(s.update(0.01, 400.0).iter().any(|a| matches!(a, ScriptAction::LayerTint { layer: "lights", .. })));
    }

    #[test]
    fn traffic_lights_and_cars() {
        let mut s = StageScript::for_stage("phillyStreetsErect", 9);
        let (mut lights, mut stopped, mut places) = (Vec::new(), false, 0);
        for beat in 0..400 {
            for a in s.on_beat(beat) {
                if let ScriptAction::LayerAnim { layer: "phillyTraffic", anim } = a {
                    lights.push((beat, anim));
                }
            }
            for _ in 0..24 {
                for a in s.update(1.0 / 60.0, 400.0) {
                    let ScriptAction::LayerPlace { layer, pos, angle } = a else { panic!("{a:?}") };
                    assert!(CAR_LAYERS.contains(&layer) && (1100.0..2900.0).contains(&pos[0]) && (-9.0..19.0).contains(&angle));
                    places += 1;
                }
            }
            let Behavior::PhillyStreets(st) = &s.behavior else { panic!() };
            stopped |= st.waiting;
        }
        assert_eq!(lights[..4], [(8, "tored"), (28, "togreen"), (58, "tored"), (78, "togreen")]);
        assert!(places > 500 && stopped, "carros passam, e algum espera no sinal");
    }

    #[test]
    fn storm_strikes_and_fades() {
        let run = |calm: bool| {
            let mut s = StageScript::for_stage("phillyBlazinErect", 5);
            s.calm = calm;
            let acts: Vec<ScriptAction> = (0..60 * 40).flat_map(|_| s.update(1.0 / 60.0, 400.0)).collect();
            acts
        };
        let acts = run(false);
        let strikes = acts.iter().filter(|a| matches!(a, ScriptAction::Sound(f) if f.starts_with("sounds/Lightning"))).count();
        assert!((3..=6).contains(&strikes), "{strikes}");
        let sky: Vec<f32> = acts.iter().filter_map(|a| if let ScriptAction::LayerAlpha { layer: "skyAdditive", alpha } = a { Some(*alpha) } else { None }).collect();
        assert!(sky[0] > 0.6 && sky.iter().all(|a| (0.0..=0.7).contains(a)) && sky.contains(&0.0));
        assert!(!run(true).iter().any(|a| matches!(a, ScriptAction::LayerAlpha { layer: "skyAdditive", .. })), "sem clarões, se o jogador pediu");
        let start = StageScript::for_stage("phillyBlazin", 5).start();
        assert!(start.contains(&ScriptAction::CharTint { target: Target::Girlfriend, rgb: [0.533; 3] }));
    }

    #[test]
    fn rain_follows_the_song_and_the_blows() {
        let mut s = StageScript::for_stage("phillyStreets", 1);
        s.set_song("2hot");
        assert!((s.rain(0.0).unwrap().0 - 0.2).abs() < 1e-6 && (s.rain(9.0).unwrap().0 - 0.4).abs() < 1e-6);
        s.set_song("Darnell (BF Mix)");
        assert!(s.rain(0.0).is_none() && s.rain(0.5).is_some());
        let mut b = StageScript::for_stage("phillyBlazin", 1);
        let step = |b: &mut StageScript| {
            let before = b.rain(0.0).unwrap().1.time;
            b.update(0.1, 400.0);
            b.rain(0.0).unwrap().1.time - before
        };
        for _ in 0..50 {
            step(&mut b);
        }
        let slow = step(&mut b);
        b.on_hit();
        assert!(slow < 0.01 && step(&mut b) > slow * 10.0);
        assert!(StageScript::for_stage("mainStage", 1).rain(1.0).is_none());
    }

    #[test]
    fn the_tank_goes_around() {
        let mut s = StageScript::for_stage("tankmanBattlefield", 2);
        let at = |a: Vec<ScriptAction>| a.iter().find_map(|a| if let ScriptAction::LayerPlace { layer: "tankRolling", pos, .. } = a { Some(*pos) } else { None });
        let from = at(s.start()).unwrap();
        let to = at(s.update(1.0, 400.0)).unwrap();
        assert!(from != to);
        assert!(at(StageScript::for_stage("tankmanBattlefieldErect", 2).start()).is_none());
    }
}
