//! Cena da partida: stage + Boyfriend + Girlfriend + oponente + câmera,
//! reagindo aos [`GameEvent`]s do [`Gameplay`](crate::rhythm::Gameplay) e ao
//! beat do [`Conductor`].
//!
//! Uso no laço do PlayState:
//! ```ignore
//! for ev in gameplay.update(song_ms, &input) { scene.on_event(&ev); }
//! scene.update(dt, song_ms, &conductor, &chart, player_holding, opponent_holding);
//! scene.render_world(&mut out);             // câmera do mundo (macroquad: `scene.draw_world()`)
//! // HUD por cima: `render::render_gameplay_hud` com `hud_zoom: scene.hud_zoom()` e `icons: Some(&scene.icons)`
//! ```
//!
//! Texturas (stage, personagens, ícones) vêm de um [`TextureStore`]: [`PlayScene::load_with`] + [`PlayScene::release`].
//! [`PlayScene::load`] usa o painter global do macroquad e devolve as texturas do mundo sozinho no `Drop`.

use crate::cans::Cans;
use crate::encounter::{self, Encounter};
use crate::event_hooks::EventHooks;
use crate::prop_rain::PropRain;
use crate::character::{Character, CharacterData};
use crate::color_adjust::AdjustStore;
use crate::modifiers::{Mechanics, ModLevels};
use crate::screen_fx::{Cover, FxClock, FxPace, ScreenFx, SpriteFx};
use crate::hud_theme::{Clock, HudFile, HudTheme, Strums, Themed};
use crate::healthicon::{HealthIcon2D, HealthIcons2D};
use crate::lua_runtime::{LuaAction, LuaScripts};
use crate::chart::{self, Chart, DeathFiles, Side};
use crate::game_over::{Death, Defeat, PauseArt};
use crate::rhythm::{Conductor, GameEvent, Gameplay, NoteState};
use crate::note_kinds::{KindsFile, NoteBook, Singer};
use crate::noteskin::NoteSkin2D;
use crate::render::{Layout, BAR_BORDER, VIRTUAL_H};
use crate::settings::tr;
use crate::stage::{find_stage_asset, CharSlot, Stage, StageCamera, StageData};
use crate::gfx::{RenderList, Tex, TextureStore, View};
use crate::fight::{Blow, Fight, Ring};
use crate::gfx::mq::color_u32;
use crate::song_fx::{SongFx, Swinger};
use crate::stage_look::SongContext;
use crate::stage_setup::{mix, Act, Aim, Art, Turn, Cast, Change, Cue, Placed, Repeat, StageSetup, Swap, Sway, Target, Track, GIRLFRIEND, OPPONENT, PLAYER};
use crate::gimmicks::Gimmicks;
use crate::modchart::Modchart;
use crate::stage_setup::guests::{Above, On};
use crate::stage_setup::live::{Live, Reply, Sense};
use crate::gfx::stream::{self, mb, LazyStore, Residency, Span};
use crate::stage_script::{Behavior, Rain, ScriptAction, StageScript, Target as Who};
use macroquad::prelude::*;

/// Quem a câmera está focando.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Player,
    Opponent,
    Girlfriend,
}

/// Quanto dura a pose do Pico atingido pela lata, antes de ele piscar.
const HURT_SECS: f32 = 1.0;

pub struct PlayScene {
    pub stage: Stage,
    pub boyfriend: Character,
    pub girlfriend: Option<Character>,
    pub opponent: Character,
    pub camera: StageCamera,
    /// Ícones da barra de vida (jogador e oponente).
    pub icons: HealthIcons2D,
    /// Enquanto a cena existe, as buscas de arquivo seguem a música dela.
    _song: Option<crate::assets::SongScope>,
    /// Setas próprias da música (`noteStyle` do v0.8: `pixel` na semana 6). `None` = as comuns.
    pub note_skin: Option<NoteSkin2D>,
    /// Os efeitos de nota da música.
    pub note_fx: crate::note_fx::NoteFx,
    /// HUD do mod. `None` = o da engine.
    pub hud: Option<HudTheme>,
    /// O relógio do HUD do mod, quando a música o faz mentir.
    pub clock_trick: Option<crate::hud_theme::Trick>,
    pub focus: Focus,
    /// O oponente é a própria GF (Tutorial): usa o lugar dela.
    opponent_is_gf: bool,
    last_beat: Option<i64>,
    /// Acertos seguidos (GF fica triste num miss depois de combo > 5).
    streak: u32,
    /// Próximo evento do chart a disparar (`PlayAnimation`, `ZoomCamera`).
    next_event: usize,
    /// Comportamento do stage (relâmpago, trem...).
    pub script: StageScript,
    /// Sons pedidos pelo script, para o laço principal tocar.
    pending_sounds: Vec<std::path::PathBuf>,
    /// Transição de zoom do evento `ZoomCamera`.
    zoom_tween: Option<ZoomTween>,
    /// Bump de zoom da câmera/HUD a cada compasso (opção Camera Zoom).
    pub camera_bumps: bool,
    /// Scripts Lua da música (sandbox); vazio em [`PlayScene::placeholder`].
    pub lua: LuaScripts,
    last_step: Option<i64>,
    /// Último step em que os props do cenário dançaram (a contagem também conta: pode ser negativo).
    dance_step: Option<i64>,
    /// Stage/personagens carregados no painter global do macroquad ([`PlayScene::load`]): o `Drop` devolve.
    global_textures: bool,
    /// Luta de Blazin', quando os dois são lutadores.
    pub fight: Option<Fight>,
    /// Latas de 2hot.
    pub cans: Option<Cans>,
    /// Inimigos, tiros, carta e arena que o mod pede para esta música.
    pub encounter: Option<Encounter>,
    /// Regras e arte dos tipos de nota da música.
    pub notes: NoteBook,
    /// Multiplicador da pontuação no nível de mecânica escolhido.
    pub score_scale: f64,
    /// A música tomou o outro rumo ([`crate::stage_setup::StageSetup::branch`]).
    turned: bool,
    /// Tempo da música no último quadro.
    song_ms: f64,
    /// Objetos que caem num trecho da música.
    pub prop_rain: Option<PropRain>,
    /// O que o script da música faz com a câmera, as setas e o cenário.
    pub fx: SongFx,
    /// Modchart e mecânicas da música (Codename).
    pub modchart: Option<Modchart>,
    pub gimmicks: Option<Gimmicks>,
    /// Vida que os scripts tiram neste quadro: `(quanto, mínimo)`.
    drains: Vec<(f32, f32)>,
    /// Escala de cada um antes de os scripts mexerem nela.
    sizes: [Option<f32>; 3],
    /// Quem não canta mais do próprio lugar ([`Change::Mute`]).
    muted: [bool; 3],
    /// Quanto a GF está fora do lugar por causa dele.
    gf_shift: f32,
    /// Evento de velocidade da câmera: `(de, até, começo, duração em ms, curva)`.
    follow_tween: Option<(f32, f32, f64, f64, Ease)>,
    /// A velocidade da câmera no começo da música.
    first_speed: f32,
    /// Quem está na frente na luta.
    front: Side,
    /// Ícones do evento `SetHealthIcon`, carregados com a cena: trocam de lugar com o atual.
    spare_icons: Vec<(Side, HealthIcon2D)>,
    /// Os ícones do começo, para o reinício.
    first_icons: [String; 2],
    bop: CameraBop,
    /// Buffer das ações do cenário em cada frame.
    script_actions: Vec<ScriptAction>,
    /// Quanto da música já passou (0..1).
    progress: f32,
    /// Onde as mudanças da montagem do script ([`crate::stage_setup::Cue`]) estão.
    track: Track,
    /// Ponto da câmera que o script deu a cada personagem.
    camera_points: [Option<Vec2>; 3],
    /// [`Change::Crowd`] de cada lugar.
    crowd: [Vec2; 3],
    /// Giro (graus) que o script deu a cada personagem.
    angles: [f32; 3],
    /// Ponto de um `FocusCamera` que se soma ao de antes (`by`), já resolvido.
    summed: Option<Vec2>,
    /// A câmera indo até o alvo numa curva: `(de onde, começo, duração em ms, curva)`. Enquanto isso ela não o persegue.
    glide: Option<(Vec2, f64, f64, Ease)>,
    /// Os `update()` que dependem de quem joga, na thread deles, e o que ela respondeu neste quadro.
    live: Option<Live>,
    /// Mudanças da cena que um script pediu com a partida andando e que levam tempo: `(mudança, de onde saiu)`.
    asides: Vec<(crate::stage_setup::Cue, [f32; 2])>,
    /// Quanto cada acerto dá e cada erro tira, por ordem de um script: `[acerto, erro]`.
    pub stakes: [f64; 2],
    /// Um script mandou a música voltar para aqui; e os dela não a deixam acabar.
    rewind_to: Option<f64>,
    /// A cena que o script da música monta antes e depois dela.
    pub show: Option<Box<crate::cutscene::Show>>,
    /// O script da música e o do cenário, que rodam com ela ([`crate::cutscene`]).
    pub acts: Option<Box<crate::cutscene::Show>>,
    /// O que as teclas fazem aparecer ou mexem no cenário.
    guests: crate::stage_setup::guests::Guests,
    pub never_ends: bool,
    /// Quantas vezes ela pode voltar ([`crate::gimmicks::Looping`]).
    pub loop_limit: Option<u32>,
    /// Quem um script pôs para tocar sozinho ([`Gameplay::take_sides`]), e se ele tirou a derrota.
    pub hands: [bool; 2],
    pub immortal: bool,
    replies: Vec<Reply>,
    /// Peças do HUD em que os scripts mexem.
    pub hud_look: crate::hud_look::HudLook,
    /// Quanto as mudanças do script afastam a câmera do ponto que ela segue.
    look_by: Vec2,
    /// Ponto em que o script do cenário prende a câmera agora.
    held_camera: Option<Vec2>,
    /// `camera.fade` do script: cor e quanto cobre (0..=1), do mundo e de tudo com o HUD.
    fades: [([u8; 3], f32); 2],
    /// `camHUD.alpha` dos scripts.
    pub hud_alpha: f32,
    /// Zoom da câmera em cada personagem ([`crate::stage::StageData::focus`], `Set Cam Zoom`).
    focus_zoom: [Option<f32>; 3],
    /// Personagens que entram no meio da música, carregados com a cena: trocam de lugar com quem está.
    spare_characters: Vec<(usize, Character)>,
    /// Quem começa a música em cada lugar.
    first_cast: [String; 3],
    asked_health: Option<f64>,
    /// Moldura da barra de vida do cenário e o lugar dela no HUD.
    pub bar_frame: Option<(Tex, [f32; 4])>,
    /// Game Over de cada jogador possível desta música.
    pub deaths: Vec<Death>,
    /// Telas de derrota do mod, na ordem de `StageSetup::defeats`. `None` = falta algo nela: vale o Game Over comum.
    pub defeats: Vec<Option<Defeat>>,
    /// A pausa do mod, por trás do aviso comum.
    pub pause: Option<PauseArt>,
    /// Balanço que o script dá a cada personagem, e o deslocamento dele neste quadro. O lugar e a câmera não mudam.
    sways: [Option<Sway>; 3],
    /// Quanto o script tirou cada um do lugar que o cenário dá.
    moved: [Vec2; 3],
    /// Altura do salto de cada um agora: só o desenho.
    hops: [f32; 3],
    /// Giro que as pernas de um personagem lhe dão ([`Stage::lead_of`]), em graus.
    lead_angle: [f32; 3],
    /// Força de cada [`ScreenFx`] agora, por [`Cover`].
    screen_fx: [[f32; ScreenFx::COUNT]; Cover::COUNT],
    /// O tempo de cada um, em segundos dele, e como ele anda.
    fx_time: [[f32; ScreenFx::COUNT]; Cover::COUNT],
    fx_pace: [[FxPace; ScreenFx::COUNT]; Cover::COUNT],
    /// O de antes da mudança em andamento.
    fx_from: [[FxPace; ScreenFx::COUNT]; Cover::COUNT],
    /// O shader de cada personagem.
    char_fx: [FxClock; 3],
    /// Ajuste de cor da tela inteira, HUD incluído.
    over_filter: Option<crate::color_adjust::ColorAdjust>,
    /// O que é só da câmera do HUD.
    hud_filter: Option<crate::color_adjust::ColorAdjust>,
    /// Anéis no lugar da vida.
    pub rings: Option<crate::rings::RingRules>,
    /// Algum script tingiu alguém: o reinício desfaz.
    tinted: bool,
    /// `scrollFactor` que o script deu a cada um. `None` = o do cenário.
    scrolls: [Option<[f32; 2]>; 3],
    drift: [Vec2; 3],
    /// Trocas pedidas que não têm como acontecer, já avisadas.
    refused: Vec<(usize, String)>,
    /// Nome da música, para os avisos.
    title: String,
    /// Folhas grandes que entram e saem da placa conforme a música.
    residency: Residency,
    /// A música recomeçou: as folhas do começo ainda não foram conferidas.
    rewound: bool,
    born: std::time::Instant,
}

/// As contas do gatilho do streaming para uma cena, em bytes.
#[derive(Debug, Clone, Copy, Default)]
struct Budget {
    weight: u64,
    room: u64,
    choice: stream::Choice,
    /// O que a sessão já tinha na placa.
    session: u64,
    card: Option<crate::gfx::vram::Card>,
}

impl Budget {
    /// Uma linha quando a cena vai por partes, ou sempre com a depuração ligada.
    fn log(&self, title: &str, streams: bool) {
        if !streams && !stream::debug_on() {
            return;
        }
        let why = match (streams, self.choice) {
            (true, stream::Choice::Must) => "não cabe com folga",
            (true, _) => "a agenda poupa memória",
            (false, stream::Choice::Try) => "a agenda pouparia pouco",
            (false, _) => "cabe inteira",
        };
        let card = self.card.map_or_else(|| "desconhecida".into(), |c| format!("{:.0} MB, {:.0} em uso", mb(c.total), mb(c.used)));
        let way = if streams { "por partes" } else { "inteira" };
        eprintln!("[vram] cena=\"{title}\" streaming={way} motivo=\"{why}\" peso={:.0} MB cabem={:.0} MB sessão={:.0} MB placa=\"{card}\"", mb(self.weight), mb(self.room), mb(self.session));
    }
}

/// Evento `SetCameraBop`: a cada quantos steps a câmera pulsa, com que atraso e força.
#[derive(Debug, Clone, Copy, PartialEq)]
struct CameraBop {
    every: i64,
    offset: i64,
    intensity: f32,
}

impl Default for CameraBop {
    fn default() -> Self {
        Self { every: 16, offset: 0, intensity: 1.0 }
    }
}

impl CameraBop {
    /// `{rate, offset (beats), intensity}`.
    fn from_event(v: &serde_json::Value) -> Self {
        let num = |k: &str, or: f64| v.get(k).and_then(|v| v.as_f64().or_else(|| v.as_str()?.trim().parse().ok())).filter(|n| n.is_finite()).unwrap_or(or);
        let steps = |beats: f64| (beats * 4.0).round() as i64;
        Self { every: steps(num("rate", 4.0)), offset: steps(num("offset", 0.0)), intensity: num("intensity", 1.0).clamp(0.0, 20.0) as f32 }
    }

    fn hits(&self, step: i64) -> bool {
        self.every > 0 && self.intensity > 0.0 && (step + self.offset).rem_euclid(self.every) == 0
    }
}

/// Zoom animado do evento `ZoomCamera` (v0.8).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ZoomTween {
    pub from: f32,
    pub to: f32,
    pub start_ms: f64,
    pub duration_ms: f64,
    pub ease: Ease,
}

/// Curvas de easing do Flixel usadas nos eventos.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Ease {
    Linear,
    /// Potência (quad=2, cube=3, quart=4, quint=5), direção.
    Power(i32, EaseDir),
    Sine(EaseDir),
    Expo(EaseDir),
    Circ(EaseDir),
    /// `smoothStep` (e o `smootherStep`, quase igual).
    Smooth(EaseDir),
    /// Passa do ponto e volta.
    Back(EaseDir),
    Elastic(EaseDir),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EaseDir {
    In,
    Out,
    InOut,
}

impl Ease {
    /// `ease`/`easeDir` do v0.8 (`"quart"` + `"Out"`, ou `"quartOut"`).
    pub fn parse(ease: &str, dir: &str) -> Self {
        let full = format!("{ease}{dir}").to_lowercase();
        let (base, dir) = if let Some(b) = full.strip_suffix("inout") {
            (b, EaseDir::InOut)
        } else if let Some(b) = full.strip_suffix("out") {
            (b, EaseDir::Out)
        } else if let Some(b) = full.strip_suffix("in") {
            (b, EaseDir::In)
        } else {
            (full.as_str(), EaseDir::In)
        };
        match base {
            "quad" => Ease::Power(2, dir),
            "cube" => Ease::Power(3, dir),
            "quart" => Ease::Power(4, dir),
            "quint" => Ease::Power(5, dir),
            "sine" => Ease::Sine(dir),
            "expo" => Ease::Expo(dir),
            "circ" => Ease::Circ(dir),
            "smoothstep" | "smootherstep" => Ease::Smooth(dir),
            "back" => Ease::Back(dir),
            "elastic" => Ease::Elastic(dir),
            _ => Ease::Linear,
        }
    }

    pub fn apply(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        let curve = |f: &dyn Fn(f32) -> f32, dir: EaseDir| match dir {
            EaseDir::In => f(t),
            EaseDir::Out => 1.0 - f(1.0 - t),
            EaseDir::InOut => {
                if t < 0.5 { f(t * 2.0) / 2.0 } else { 1.0 - f((1.0 - t) * 2.0) / 2.0 }
            }
        };
        match self {
            Ease::Linear => t,
            Ease::Power(n, d) => curve(&|x| x.powi(n), d),
            Ease::Sine(d) => curve(&|x| 1.0 - (x * std::f32::consts::FRAC_PI_2).cos(), d),
            Ease::Circ(d) => curve(&|x| 1.0 - (1.0 - x * x).max(0.0).sqrt(), d),
            Ease::Smooth(d) => curve(&|x| x * x * (1.5 - x / 2.0), d),
            Ease::Back(d) => curve(&|x| x * x * (2.70158 * x - 1.70158), d),
            Ease::Elastic(d) => curve(
                &|x| match x {
                    0.0 | 1.0 => x,
                    _ => -(2f32.powf(10.0 * (x - 1.0)) * ((x - 1.1) * std::f32::consts::TAU / 0.4).sin()),
                },
                d,
            ),
            Ease::Expo(d) => curve(&|x| if x == 0.0 { 0.0 } else { 2f32.powf(10.0 * (x - 1.0)) }, d),
        }
    }
}

fn seed_from_time() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1)
}

/// Nomes efetivos (com os padrões do FNF) para bf/oponente/gf/stage.
pub fn scene_names(chart: &Chart) -> (String, String, String, String) {
    let pick = |v: &Option<String>, d: &str| v.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| d.into());
    (pick(&chart.player1, "bf"), pick(&chart.player2, "dad"), pick(&chart.gf, "gf"), pick(&chart.stage, "stage"))
}

/// Tipo de nota da Psych cantado pela GF.
pub const GF_SING: &str = "GF Sing";
/// Nota da Psych em que o jogador acena e a GF comemora.
pub const HEY: &str = "Hey!";

/// Troca, na lista de um cenário, quem uma skin veste.
fn dress(setup: &mut StageSetup, skins: &crate::skins::Worn) {
    for cue in setup.cues.iter_mut().chain(setup.branch.iter_mut().flat_map(|b| &mut b.1)) {
        if let Change::Character(who, p) = &mut cue.change
            && let Some(id) = skins.wear(*who, &p.id)
        {
            p.id = id;
        }
    }
}

/// `id`, que pode ser uma skin; se a arte dela não abrir, `bare`, quem ela vestia.
fn load_worn(store: &mut dyn TextureStore, id: &str, bare: &str, flip: bool) -> Character {
    let mut c = Character::load_with(store, id, flip);
    if id == bare || c.has_sprite() {
        return c;
    }
    c.release(store);
    crate::song::warn_once(format!("[skins] WARN personagem=\"{id}\" motivo=\"a arte não abre\" ação=\"fica {bare}\""));
    Character::load_with(store, bare, flip)
}

impl PlayScene {
    /// Monta a cena a partir dos personagens/stage já carregados.
    pub fn assemble(stage: Stage, mut bf: Character, mut gf: Character, mut opponent: Character) -> Self {
        let stage_name = stage.name.clone();
        let d = &stage.data;
        // Oponente que é a própria GF (Tutorial): fica no lugar dela e a GF some.
        let opponent_is_gf = opponent.name.starts_with("gf");
        // Cada lugar do cenário só mexe no personagem dele.
        let slots = d.slots.unwrap_or_default();
        let op_slot = if opponent_is_gf { slots.girlfriend } else { slots.opponent };
        for (c, s) in [(&mut bf, slots.boyfriend), (&mut gf, slots.girlfriend), (&mut opponent, op_slot)] {
            c.data.scale *= s.scale;
            if c.data.codename.is_some() && s.scale != 1.0 {
                c.data.animations.iter_mut().for_each(|a| a.offsets = a.offsets.map(|o| o * s.scale));
            }
            c.alpha = s.alpha;
        }
        let place = |c: &mut Character, p: [f32; 2]| place_on_stage(c, p, d.feet_positions);
        place(&mut bf, d.boyfriend);
        place(&mut gf, d.girlfriend);
        place(&mut opponent, if opponent_is_gf { d.girlfriend } else { d.opponent });
        let girlfriend = (!d.hide_girlfriend && !opponent_is_gf).then_some(gf);
        let icon = |c: &Character| {
            let id = if c.data.healthicon.is_empty() { c.name.clone() } else { c.data.healthicon.clone() };
            HealthIcon2D::placeholder(&id, c.data.bar_color())
        };
        let icons = HealthIcons2D { player: icon(&bf), opponent: icon(&opponent) };
        let mut scene = Self {
            icons,
            _song: None,
            note_skin: None,
            note_fx: Default::default(),
            hud: None,
            clock_trick: None,
            camera: stage.camera(),
            fx: SongFx::default(),
            modchart: None,
            gimmicks: None,
            drains: Vec::new(),
            sizes: [None; 3],
            muted: [false; 3],
            gf_shift: 0.0,
            follow_tween: None,
            summed: None,
            glide: None,
            rewind_to: None,
            guests: Default::default(),
            never_ends: false,
            loop_limit: None,
            live: None,
            asides: Vec::new(),
            stakes: [1.0; 2],
            hands: crate::rhythm::USUAL_HANDS,
            immortal: false,
            replies: Vec::new(),
            hud_look: Default::default(),
            look_by: Vec2::ZERO,
            first_speed: stage.camera().speed,
            stage,
            boyfriend: bf,
            girlfriend,
            opponent,
            focus: Focus::Opponent,
            opponent_is_gf,
            last_beat: None,
            streak: 0,
            next_event: 0,
            script: StageScript::load(&stage_name, seed_from_time()),
            pending_sounds: Vec::new(),
            zoom_tween: None,
            camera_bumps: true,
            lua: LuaScripts::empty(),
            last_step: None,
            dance_step: None,
            global_textures: false,
            fight: None,
            cans: None,
            prop_rain: None,
            encounter: None,
            notes: NoteBook::default(),
            score_scale: 1.0,
            turned: false,
            song_ms: 0.0,
            front: Side::Opponent,
            spare_icons: Vec::new(),
            first_icons: Default::default(),
            bop: CameraBop::default(),
            script_actions: Vec::new(),
            progress: 0.0,
            track: Track::default(),
            camera_points: [None; 3],
            crowd: [Vec2::ZERO; 3],
            angles: [0.0; 3],
            held_camera: None,
            fades: Default::default(),
            hud_alpha: 1.0,
            show: None,
            acts: None,
            focus_zoom: [None; 3],
            spare_characters: Vec::new(),
            first_cast: Default::default(),
            asked_health: None,
            bar_frame: None,
            deaths: Vec::new(),
            defeats: Vec::new(),
            pause: None,
            sways: [None; 3],
            moved: [Vec2::ZERO; 3],
            hops: [0.0; 3],
            lead_angle: [0.0; 3],
            fx_time: Default::default(),
            fx_pace: Default::default(),
            fx_from: Default::default(),
            screen_fx: Default::default(),
            char_fx: Default::default(),
            over_filter: None,
            hud_filter: None,
            rings: None,
            tinted: false,
            scrolls: [None; 3],
            refused: Vec::new(),
            title: String::new(),
            residency: Residency::default(),
            rewound: false,
            born: std::time::Instant::now(),
            drift: [Vec2::ZERO; 3],
        };
        scene.place_from_setup();
        scene.fight = {
            let (bf, op) = (&scene.boyfriend, &scene.opponent);
            Fight::between(seed_from_time(), |player, anim| if player { bf.has_anim(anim) } else { op.has_anim(anim) })
        };
        if scene.fight.is_some() {
            (scene.boyfriend.still, scene.opponent.still) = (true, true);
        }
        scene.start_script();
        scene.before_song();
        scene.camera.target = scene.fixed_camera().unwrap_or_else(|| scene.focus_point(Focus::Opponent));
        scene.camera.snap();
        scene
    }

    /// Carrega no painter global do macroquad (precisa da janela). Os ícones continuam com quem descarta a
    /// cena (`HealthIcons2D::release`; no `main.rs`, o `Drop` do `PlayState`); stage e personagens voltam ao
    /// painter no `Drop` da cena.
    pub fn load(chart: &Chart) -> Self {
        match crate::gfx::mq::with_global(|p| Self::load_with(p, chart)) {
            Some(mut s) => {
                s.global_textures = true;
                s
            }
            None => Self::placeholder(chart),
        }
    }

    /// Nomes, na carga adiantada ([`crate::preload`]), da música e das partes dela: cenário e elenco.
    pub fn load_scopes(chart: &Chart) -> (String, [String; 4]) {
        let (p1, p2, gf, stage) = scene_names(chart);
        let song = chart.files.song.as_deref().unwrap_or(&chart.name);
        let own = format!("song:{song}:{}", chart.variation.as_deref().unwrap_or("default"));
        (own, [format!("stage:{stage}"), format!("char:{p2}"), format!("char:{p1}"), format!("char:{gf}")])
    }

    /// Carrega stage, personagens e ícones (`icons/icon-<id>.png`) do chart no `store` (assets ou fallback).
    /// Quem descarta a cena devolve as texturas com [`release`](Self::release).
    pub fn load_with(store: &mut dyn TextureStore, chart: &Chart) -> Self {
        // A placa larga a cena anterior antes de esta entrar: as duas juntas são o maior pico de memória do jogo.
        store.flush();
        if let Some(l) = store.ledger() {
            l.restart_peak();
        }
        let mut book = Residency::default();
        let mut lazy = LazyStore::new(store, &mut book, false);
        let mut budget = Budget::default();
        let mut s = Self::load_scene(&mut lazy, chart, &mut budget);
        let kept = match budget.choice {
            stream::Choice::Try => lazy.finish_if_worth(budget.weight),
            _ => {
                lazy.finish();
                budget.choice == stream::Choice::Must
            }
        };
        s.residency = book;
        budget.log(&s.title, kept);
        s.log_memory(store, "carregada");
        s
    }

    /// Uma linha com a memória das texturas, com `MOONLUA_GPU_DEBUG` ou `MOONLUA_NET_DEBUG`.
    fn log_memory(&self, store: &mut dyn TextureStore, when: &str) {
        let Some(l) = store.ledger().filter(|_| stream::debug_on()) else { return };
        let r = &self.residency;
        let parts = if r.is_empty() {
            String::new()
        } else {
            format!(" | folhas grandes: {:.0} MB ao todo, {:.0} MB agora, até {:.0} MB pela agenda", mb(r.total()), mb(r.resident()), mb(r.planned_peak()))
        };
        eprintln!("[vram] cena=\"{}\" {when}: {:.0} MB em texturas, pico {:.0} MB{parts}", self.title, mb(l.used), mb(l.peak));
    }

    /// Um quadro: as folhas do próximo ato entram e as do anterior saem. `over`: na tela de Game Over, já traz o começo da
    /// música. `true` = a música recomeçou e a cena teve de esperar por alguma folha.
    pub fn stream(&mut self, store: &mut dyn TextureStore, over: bool) -> bool {
        self.guests.sync(store, &self.stage.fonts);
        if self.residency.is_empty() {
            return false;
        }
        if std::mem::take(&mut self.rewound) {
            let t = std::time::Instant::now();
            self.residency.settle(store, &stream::START);
            return t.elapsed().as_millis() > 30;
        }
        let clock = self.born.elapsed().as_secs_f64() * 1000.0;
        let now = [self.song_ms, stream::START[0], stream::START[1], stream::OVER];
        self.residency.step(store, if over { &now } else { &now[..1] }, clock);
        false
    }

    /// As folhas do trecho atual já estão todas na placa?
    pub fn streaming_done(&self) -> bool {
        self.residency.is_done(self.song_ms)
    }

    /// Bytes das imagens que a cena vai pedir, sem abrir nenhuma.
    fn weight(names: &[&str], board: Option<&StageSetup>, swaps: &[Swap]) -> u64 {
        let art = crate::stage_setup::disk_art();
        let mut images: std::collections::BTreeSet<String> = board.iter().flat_map(|b| b.props.iter().map(|p| p.image.clone())).collect();
        for id in names.iter().copied().chain(swaps.iter().map(|s| s.id.trim())).filter(|n| crate::script_entry::safe_name(n)) {
            let sheets = CharacterData::find_json(id).map(|d| d.image).unwrap_or_default();
            images.extend(sheets.split(',').map(|i| i.trim().to_owned()));
        }
        images.iter().filter(|i| !i.is_empty()).filter_map(|i| Art::image(&art, i)).map(|[w, h]| w as u64 * h as u64 * 4).sum()
    }

    fn load_scene(store: &mut LazyStore, chart: &Chart, budget: &mut Budget) -> Self {
        let (own, _) = Self::load_scopes(chart);
        let _scope = crate::preload::scope(own);
        let (mut p1, mut p2, mut gf, stage) = scene_names(chart);
        let by_folder = || {
            let folder = chart.codename.as_ref().map(|c| c.folder.as_str()).filter(|f| !f.is_empty()).or(chart.files.song.as_deref())?;
            let dir = crate::assets::find_song_dir(&crate::assets::songs_dir(), folder);
            Some(crate::assets::mod_owners().get(crate::assets::owner_of(&dir)?)?.dir.clone())
        };
        // Uma música do jogo não passa a ser do mod que só tem um mix dela na pasta de mesmo nome.
        let song_mod = if chart.files.opened.is_some() { chart.files.owner.clone() } else { by_folder() };
        let song = crate::assets::enter_song(song_mod.as_deref());
        let context = SongContext {
            song: chart.files.song.clone(),
            variation: chart.files.song.is_some().then(|| chart.variation.clone().unwrap_or_else(|| "default".into())),
        };
        // Os arquivos da engine para o mod dono do cenário: o que cada tipo de nota e cada evento faz e o que cada nível muda.
        // Sem script de cenário (Psych), vale o mod dono da música.
        let level = chart.files.modifiers.mechanics;
        let owner = crate::script_entry::stage_mod(&stage).or(song_mod).or_else(by_folder);
        let gimmick_file = owner.as_deref().map(crate::gimmicks::GimmickFile::of_mod).unwrap_or_default();
        let follow = if chart.codename.is_some() { crate::script_entry::codename_scene } else { crate::script_entry::nightmare_scene };
        let followed = follow(chart, &stage, level != Mechanics::Off, &gimmick_file);
        let (mut codename, pack) = followed.unzip();
        let own_hits = pack.as_ref().is_some_and(|p| p.scripts.iter().any(|s| crate::note_fx::touches_hits(&s.1)));
        if let Some(c) = &mut codename {
            for (name, lead) in [&mut p1, &mut p2, &mut gf].into_iter().zip(&mut c.leads) {
                if let Some(l) = lead.take() {
                    *name = l;
                }
            }
            std::mem::take(&mut c.warnings).into_iter().for_each(crate::song::warn_once);
            // Uma tela que é só um vídeo passa pelo Game Over comum, que sabe tocá-lo.
            if let Some((screen, _)) = c.over.as_ref().filter(|o| !o.0.props.is_empty() || !o.0.sounds.is_empty()) {
                (c.setup.defeats, c.setup.defeat_at) = (vec![screen.clone()], vec![(f64::NEG_INFINITY, Some(0))]);
            }
            let gone = chart.codename.as_ref().and_then(|c| gimmick_file.song(&c.folder)?.pendulum.as_ref()).map_or("", |p| p.instead.as_str());
            c.setup.props.iter_mut().filter(|p| !gone.is_empty() && p.image == gone).for_each(|p| p.alpha = 0.0);
        }
        let hooked = owner.as_deref().map(|root| {
            let has = |a: encounter::Asset| crate::drift::mod_has(root, a);
            EventHooks::of_mod(root).build(chart, &stage, level != Mechanics::Off, &has)
        });
        let mut hooked = hooked.unwrap_or_default();
        std::mem::take(&mut hooked.warnings).into_iter().for_each(crate::song::warn_once);
        let mut handled = std::mem::take(&mut hooked.handled);
        if level != Mechanics::Off {
            hooked.windows.extend(gimmick_file.windows(chart));
        }
        let rings = hooked.rings.take();
        let (windows, slides) = (hooked.windows.clone(), hooked.props.len());
        let kinds: std::collections::BTreeSet<String> = chart.notes.iter().filter_map(|n| n.kind.clone()).collect();
        let mut swaps = Vec::new();
        let cast = Cast {
            title: chart.name.clone(),
            song: chart.files.song.clone().unwrap_or_else(|| chart.name.clone()),
            variation: chart.variation.clone().unwrap_or_else(|| "default".into()),
            difficulty: chart.files.difficulty.clone().unwrap_or_default(),
            names: [Some(p1.clone()), Some(p2.clone()), chart.gf.clone().filter(|g| !g.trim().is_empty())],
            bpm: chart.bpm_changes.clone(),
            end_ms: chart.notes.iter().map(|n| n.end_ms()).fold(0.0, f64::max) + 10_000.0,
            seed: seed_from_time(),
            turn: None,
            set: Vec::new(),
            note_kinds: kinds.into_iter().collect(),
            board: {
                let hooks: Vec<_> = crate::script_entry::stage_scripts(&stage).iter().filter_map(|s| s.lua_path().map(std::path::Path::to_path_buf)).collect();
                let mut board = crate::lua_runtime::record_stage(chart, &hooks);
                if let Some(b) = &mut board {
                    swaps = std::mem::take(&mut b.swaps);
                }
                board = board.filter(|b| !b.is_idle());
                if let Some(c) = &mut codename {
                    handled.append(&mut c.handled);
                    swaps.append(&mut c.setup.swaps);
                    board = Some(std::mem::take(&mut c.setup));
                }
                hooked.add_to(&mut board);
                board
            },
        };
        let of_chart = chart.events.iter().filter(|e| e.kind == CHANGE_CHARACTER).map(|e| {
            let (who, id) = crate::lua_runtime::event_values(e);
            Swap { who, id, at_ms: e.time_ms, script: OF_CHART.into() }
        });
        let mut swaps: Vec<Swap> = of_chart.chain(swaps).collect();
        // As skins entram depois de os scripts saberem quem é quem: para eles, nada mudou.
        let skins = &chart.files.skins;
        let bare = [p1.clone(), p2.clone(), gf.clone()];
        for (who, id) in [(PLAYER, &mut p1), (OPPONENT, &mut p2), (GIRLFRIEND, &mut gf)] {
            *id = skins.wear(who, id).unwrap_or_else(|| std::mem::take(id));
        }
        for s in &mut swaps {
            s.id = skins.wear(psych_who(&s.who), &s.id).unwrap_or_else(|| std::mem::take(&mut s.id));
        }
        let mut cast = cast;
        cast.board.iter_mut().for_each(|b| dress(b, skins));
        song.pin(skins.pins());
        // Com um teto pequeno, uma música que caberia inteira numa placa comum também vai por partes.
        // O mesmo quando a sessão ou os outros programas já ocupam a placa.
        let (session, card) = (TextureStore::ledger(store).copied(), stream::card());
        let (weight, room) = (Self::weight(&[&p1, &p2, &gf], cast.board.as_ref(), &swaps), stream::room(session.as_ref(), card));
        let choice = match std::env::var("MOONLUA_STREAM").as_deref() {
            Ok("0") => stream::Choice::Whole,
            Ok("1") => stream::Choice::Must,
            _ => stream::choose(weight, room),
        };
        store.activate(choice != stream::Choice::Whole);
        *budget = Budget { weight, room, choice, session: session.map_or(0, |l| l.used), card };
        // Quem fica em cada lugar, e quando. Um pedido que não tem como acontecer não tira ninguém do lugar.
        let cues = cast.board.as_ref().map(|b| b.cues.clone()).unwrap_or_default();
        let plan: [std::collections::HashMap<String, Vec<Span>>; 3] = if store.is_active() {
            let art = crate::stage_setup::disk_art();
            let exists = |id: &str| {
                let sheet = CharacterData::find_json(id).filter(|_| crate::script_entry::safe_name(id)).map(|d| d.image);
                sheet.is_some_and(|i| Art::image(&art, i.split(',').next().unwrap_or_default().trim()).is_some())
            };
            [(&p1, PLAYER), (&p2, OPPONENT), (&gf, GIRLFRIEND)].map(|(first, who)| {
                let mine = swaps.iter().filter(|s| psych_who(&s.who) == who && exists(s.id.trim())).map(|s| (s.at_ms, s.id.clone())).collect::<Vec<_>>();
                crate::cast_plan::cast(first, &mine, &crate::cast_plan::slot(who, &cues))
            })
        } else {
            Default::default()
        };
        let spans = |who: usize, id: &str| plan[who].get(&id.trim().to_lowercase()).map(Vec::as_slice);
        let kinds_file = owner.as_deref().map(KindsFile::of_mod).unwrap_or_default();
        let levels = owner.as_deref().map(ModLevels::of_mod).unwrap_or_default();
        let conductor = Conductor::new(chart);
        let rules = encounter::Rules::find(&cast.song, &stage, &cast.difficulty, level);
        let turn = rules.as_ref().and_then(|r| r.route.as_ref()).map(|r| Turn { at_ms: conductor.ms_at_step(r.before_step), set: r.set.clone().into_iter().collect() });
        let cast = Cast { turn, set: levels.set(level), ..cast };
        let mut stage = Stage::load_cast(store, &stage, &context, &cast);
        stage.data.setup.iter_mut().for_each(|s| dress(s, skins));
        // Um cenário montado por script próprio não aceita o que vem de fora: os golpes entram nele, as imagens não.
        if slides > 0 && stage.data.setup.as_ref().is_none_or(|s| s.props.len() < slides) {
            crate::song::warn_once(format!("[hooks] WARN música=\"{}\": o cenário `{}` já se monta sozinho; as imagens de data/{} ficam de fora", chart.name, stage.name, crate::event_hooks::FILE));
        }
        if !windows.is_empty() && let Some(setup) = stage.data.setup.as_mut().filter(|s| s.moves.is_none()) {
            setup.moves = Some(crate::stage_setup::Moves { windows, strike: None });
        }
        let spots = chart.codename.as_ref().and_then(|c| c.spots);
        if let Some(s) = spots {
            stage.data.reseat(s);
            // A altura entre os props já foi dada a cada lugar, e não ao ponto.
            if let (Some(z), Some(l)) = (stage.data.setup.as_ref().and_then(|s| s.whole), &mut stage.data.slots) {
                (l.boyfriend.z, l.opponent.z, l.girlfriend.z) = (z[PLAYER], z[OPPONENT], z[GIRLFRIEND]);
            }
        }
        // Quem está no lugar do jogador olha para onde o ponto do cenário manda.
        let turned = |seat: usize| spots.map_or(seat == PLAYER, |s| s[seat] == PLAYER);
        stage.data.resolve_optional_gf(chart.gf.as_deref());
        stage.data.hide_girlfriend |= !chart.has_girlfriend();
        if let Some(c) = &codename {
            stage.data.camera_filter = stage.data.camera_filter.or(c.filter.filter(|f| f.1 == Cover::World).map(|f| f.0));
            stage.data.character_adjust.iter_mut().zip(c.adjust).for_each(|(a, own)| *a = own.or(*a));
        }
        let [bf_adjust, dad_adjust, gf_adjust] = stage.data.character_adjust;
        store.shown_in(spans(PLAYER, &p1));
        let boyfriend = load_worn(&mut AdjustStore::new(store, bf_adjust), &p1, &bare[PLAYER], turned(PLAYER));
        store.shown_in(spans(GIRLFRIEND, &gf));
        let girlfriend = if chart.has_girlfriend() {
            load_worn(&mut AdjustStore::new(store, gf_adjust), &gf, &bare[GIRLFRIEND], turned(GIRLFRIEND))
        } else {
            Character::placeholder(&gf, CharacterData::generic(&gf), false)
        };
        store.shown_in(spans(OPPONENT, &p2));
        let opponent = load_worn(&mut AdjustStore::new(store, dad_adjust), &p2, &bare[OPPONENT], turned(OPPONENT));
        store.shown_in(None);
        let mut s = Self::assemble(stage, boyfriend, girlfriend, opponent);
        let (pl, op) = (&s.icons.player, &s.icons.opponent);
        let (pl_id, pl_c, op_id, op_c) = (pl.id.clone(), pl.color, op.id.clone(), op.color);
        let (pl_px, op_px) = (s.boyfriend.data.icon_pixel, s.opponent.data.icon_pixel);
        s.icons = HealthIcons2D {
            player: HealthIcon2D::load_for(store, &p1, true, &pl_id, pl_c, pl_px),
            opponent: HealthIcon2D::load_for(store, &p2, false, &op_id, op_c, op_px),
        };
        s.first_icons = [pl_id, op_id];
        for e in chart.events.iter().filter(|e| e.kind == "SetHealthIcon") {
            let Some((side, id)) = icon_event(&e.value) else { continue };
            let known = s.spare_icons.iter().any(|(s, i)| *s == side && i.id == id) || s.first_icons[(side == Side::Opponent) as usize] == id;
            if !known {
                let pixel = e.value.get("isPixel").and_then(|v| v.as_bool()).unwrap_or(false);
                let color = if side == Side::Player { pl_c } else { op_c };
                s.spare_icons.push((side, HealthIcon2D::load_pixel_with(store, id, color, pixel)));
            }
        }
        s.load_setup(store);
        s.title.clone_from(&chart.name);
        s.load_replacements(store, &swaps, &spans);
        store.shown_in(None);
        s.load_deaths(store, &cast, &chart.files.death);
        if let Some(c) = &mut codename {
            if let Some(v) = c.over.as_ref().and_then(|o| o.1.as_deref()) {
                match crate::video::find_video(v) {
                    Some(p) => s.deaths.iter_mut().for_each(|d| d.config.video = Some(p.clone())),
                    None => crate::song::warn_once(format!("[game over] WARN falta=\"vídeo {v}\" ação=\"a tela segue sem ele\"")),
                }
            }
            s.pause = c.pause.take().and_then(|p| PauseArt::load(store, p));
        }
        let screens = s.stage.data.setup.as_ref().map(|s| s.defeats.clone()).unwrap_or_default();
        // A arte da derrota da Codename são folhas inteiras: só ocupa a placa quando aparece.
        store.for_the_end(codename.is_some());
        s.defeats = screens.into_iter().map(|d| Defeat::load(store, d)).collect();
        store.for_the_end(false);
        s.cans = Cans::load(store, chart, &s.stage, seed_from_time());
        let reactions = s.stage.data.setup.as_ref().map(|x| x.notes.clone()).unwrap_or_default();
        s.notes = NoteBook::load(store, chart, &kinds_file, &reactions, &|src, kind| crate::stage_setup::note_script_on_disk(src, kind));
        s.score_scale = levels.score(level, &cast.song);
        if level == Mechanics::Off
            && let Some(setup) = &mut s.stage.data.setup
        {
            setup.moves = None;
        }
        // As manchas das notas usam as da música, se ela as tiver.
        let mut rules = rules;
        if s.notes.stains() && chart.files.modifiers.special_notes 
            && let Some(stain) = kinds_file.hell_stain.filter(|_| level == Mechanics::Hell).or(kinds_file.stain)
        {
            let r = rules.get_or_insert_with(Default::default);
            r.stain.get_or_insert(stain);
            r.stained_by_notes = true;
        }
        s.encounter = rules.and_then(|r| Encounter::load(store, r, conductor, seed_from_time()));
        s.hide_owned_props();
        let directory = s.stage.data.directory.clone();
        s.prop_rain = PropRain::load(store, &s.stage.name, directory.as_deref(), &context, seed_from_time());
        s.note_skin = chart.note_style.as_deref().and_then(|n| NoteSkin2D::load_style_with(store, n));
        let mut handled = handled;
        s.rings = rings;
        if let Some(c) = &codename {
            let seats: Vec<usize> = pack.as_ref().and_then(|p| p.chart.codename.as_ref()).map(|c| c.lines.iter().map(|l| l.seat).collect()).unwrap_or_default();
            let line_of = |i: usize| match *seats.get(i)? {
                PLAYER => Some(Side::Player),
                OPPONENT => Some(Side::Opponent),
                _ => None,
            };
            let (mut m, unused) = Modchart::new(&c.mods, &line_of);
            // Com o jogador noutra linha, as setas dela não nascem no lado de sempre.
            for l in chart.codename.iter().filter(|c| c.spots.is_some()).flat_map(|c| &c.lines) {
                match l.seat {
                    OPPONENT => m.home[0] = (l.across - 0.25) * crate::render::VIRTUAL_W,
                    PLAYER => m.home[1] = (l.across - 0.75) * crate::render::VIRTUAL_W,
                    _ => {}
                }
            }
            for (names, mark, why) in [(&unused.unknown, " WARN", ""), (&unused.no_lane, "", " motivo=\"a coluna não existe neste campo de quatro teclas\"")] {
                if !names.is_empty() {
                    let names: Vec<&str> = names.iter().map(String::as_str).collect();
                    crate::song::warn_once(format!("[modchart]{mark} música=\"{}\" modificadores=\"{}\"{why} ação=ignorado", chart.name, names.join(", ")));
                }
            }
            s.over_filter = c.filter.filter(|f| f.1 == Cover::All).map(|f| f.0);
            s.hud_filter = c.filter.filter(|f| f.1 == Cover::Hud).map(|f| f.0);
            s.notes.set_shaders(c.note_fx.clone(), chart.files.calm);
            s.never_ends = c.live && pack.as_ref().is_some_and(|p| crate::stage_setup::live::never_ends(&p.scripts));
            s.live = pack.filter(|_| c.live).and_then(|p| Live::start(p, crate::stage_setup::live::Known { ids: c.ids.clone(), later: c.later.clone() }, || Box::new(crate::stage_setup::disk_art())));
            // Um script pode mexer nas setas só com a partida andando.
            s.modchart = Some(m).filter(|m| !m.is_empty() || s.live.is_some());
            s.loop_limit = chart.codename.as_ref().and_then(|c| gimmick_file.song(&c.folder)?.looping?.times);
            s.load_bar_art(store, &gimmick_file.hud.art);
            for cue in &c.setup.cues {
                if let Change::Icon(who, id) = &cue.change {
                    s.spare_icon(store, if *who == PLAYER { Side::Player } else { Side::Opponent }, id);
                }
            }
        }
        if level != Mechanics::Off
            && let (Some(root), Some(rules)) = (owner.as_deref(), chart.codename.as_ref().and_then(|c| gimmick_file.song(&c.folder)))
        {
            let mut rules = std::borrow::Cow::Borrowed(rules);
            let role = chart.codename.as_ref().and_then(|c| rules.roles.values().find(|r| !c.statics.is_empty() && r.set.iter().all(|(k, v)| c.statics.contains(&(k.clone(), *v)))));
            if role.is_some_and(|r| r.no_pendulum) {
                rules.to_mut().pendulum = None;
            }
            s.gimmicks = Gimmicks::load(store, &rules, chart, root, seed_from_time());
        }
        (0..crate::gfx::MOD_FONTS as u8).for_each(|slot| {
            store.load_font(slot, None);
        });
        if let Some(root) = owner.as_deref() {
            handled.extend(s.load_hud(store, chart, root));
            s.load_fonts(store, root);
        }
        // O chart manda; depois o `noteStyle`; depois o tema.
        if let Some(own) = chart.files.arrow_skin.as_deref().and_then(|n| NoteSkin2D::load_sheet_with(store, crate::script_entry::noteskin_sheet(n).as_deref().unwrap_or(n))) {
            if let Some(old) = s.note_skin.replace(own) {
                old.release(store);
            }
        }
        // As comuns foram carregadas na ordem do menu: um mod mais abaixo com as próprias setas as recebe aqui, só na música dele.
        let common = |f: &&str| crate::assets::find_unpinned(&format!("images/{f}")) != crate::assets::find_common(&format!("images/{f}"));
        if s.note_skin.is_none() && crate::skins::NOTE_FILES.iter().any(|f| common(&f)) {
            s.note_skin = Some(NoteSkin2D::load_with(store));
        }
        let own_strums = s.note_skin.is_some();
        if let Some(old) = skins.strums(store, own_strums).and_then(|new| s.note_skin.replace(new)) {
            old.release(store);
        }
        s._song = Some(song);
        s.script.set_song(&chart.name);
        s.fx = chart.files.song.as_deref().map(|n| SongFx::of_song(n, chart.variation.as_deref())).unwrap_or_default();
        // Personagens `-dark`: a versão normal só aparece no clarão, então só carrega onde há um.
        if matches!(s.script.behavior, Behavior::SpookyErect(_)) {
            let slots = s.stage.data.slots.unwrap_or_default();
            let op_slot = if s.opponent_is_gf { slots.girlfriend } else { slots.opponent };
            s.boyfriend.load_normal_layer(store, slots.boyfriend.scale);
            s.opponent.load_normal_layer(store, op_slot.scale);
            if let Some(gf) = s.girlfriend.as_mut() {
                gf.load_normal_layer(store, slots.girlfriend.scale);
            }
        }
        let floor = s.hud_floor();
        if let Some(gf) = s.girlfriend.as_mut() {
            // O apoio usa o mesmo ajuste de quem se senta nele, como o `synchronizeShader` dos scripts.
            gf.load_support(&mut AdjustStore::new(store, gf_adjust), s.script.support_layout(), floor);
        }
        // Roses: as fãs do fundo assustadas (`school.hxc`).
        if chart.name.to_lowercase().starts_with("roses") {
            s.stage.set_dance_suffix("freaks", "-scared");
        }
        let hooks: Vec<std::path::PathBuf> = s.script.lua_hooks().map(std::path::Path::to_path_buf).collect();
        s.lua = LuaScripts::load(chart, &hooks);
        crate::compat::warn_unsupported(chart, &|k| s.notes.rule(k).is_some() || s.sings_kind(chart, k), &|k| handled.contains(k) || s.lua.mentions(k));
        let song = chart.codename.as_ref().map(|c| c.folder.as_str()).filter(|f| !f.is_empty()).or(chart.files.song.as_deref()).unwrap_or(&chart.name);
        s.note_fx = crate::note_fx::NoteFx::load(store, owner.as_deref(), song, own_hits || s.lua.any(crate::note_fx::touches_hits));
        s.apply_lua();
        s
    }

    /// O HUD do mod (`data/hud.json`) para este cenário. Devolve o evento que ele resolve, se algum.
    fn load_hud(&mut self, store: &mut dyn TextureStore, chart: &Chart, root: &std::path::Path) -> Option<String> {
        let file = HudFile::of_mod(root);
        let theme = file.pick(&self.stage.name)?;
        let has = |a: encounter::Asset| crate::drift::mod_has(root, a);
        self.hud = HudTheme::load(store, theme, root, &has);
        if self.note_skin.is_none() {
            self.note_skin = match &theme.strums {
                Strums::Sheet(name) if name.is_empty() => None,
                Strums::Sheet(name) => NoteSkin2D::load_sheet_with(store, name),
                Strums::Grid { grid, scale, tail, tails } => NoteSkin2D::load_grid_with(store, grid, *scale, *tail, tails.as_deref()),
            };
        }
        self.clock_trick = file.trick(chart).filter(|_| self.hud.as_ref().is_some_and(HudTheme::has_clock));
        file.clock_event(chart).filter(|_| self.hud.as_ref().is_some_and(HudTheme::has_clock)).map(str::to_owned)
    }

    /// As fontes do mod que os textos dos scripts pedem. As que faltam caem na da engine.
    fn load_fonts(&mut self, store: &mut dyn TextureStore, root: &std::path::Path) {
        let asked: std::collections::BTreeSet<String> = self.stage.data.setup.iter().flat_map(|s| &s.props).filter_map(|p| p.text.as_ref()).map(|t| t.font.clone()).filter(|f| !f.is_empty()).collect();
        for name in asked.into_iter().take(crate::gfx::MOD_FONTS - 1) {
            if crate::hud_theme::load_font(store, root, &name, self.stage.fonts.len() as u8 + 1) {
                self.stage.fonts.push(name);
            }
        }
    }

    /// O HUD do mod neste instante. `length_ms`: da música.
    pub fn themed(&self, song_ms: f64, length_ms: f64) -> Option<Themed<'_>> {
        let bar = |c: &Character| {
            let [r, g, b] = c.data.healthbar_colors;
            u32::from_be_bytes([r, g, b, 255])
        };
        let clock = Clock::at(length_ms, song_ms, self.clock_trick);
        Some(Themed { theme: self.hud.as_ref()?, colors: [bar(&self.opponent), bar(&self.boyfriend)], clock, rings: 0, rating: None })
    }

    /// Devolve todas as texturas (stage, personagens e ícones) ao `store` de onde vieram.
    pub fn release(&mut self, store: &mut dyn TextureStore) {
        self.release_world(store);
        self.icons.release(store);
    }

    /// Setas do `noteStyle` da música, ou `common` se ela usa as comuns.
    pub fn skin_or<'a>(&'a self, common: &'a NoteSkin2D) -> &'a NoteSkin2D {
        self.note_skin.as_ref().unwrap_or(common)
    }

    /// Stage + personagens + setas da música (sem os ícones).
    fn release_world(&mut self, store: &mut dyn TextureStore) {
        self.log_memory(store, "no fim");
        self.residency.clear();
        self.stage.release(store);
        self.guests.release(store);
        if let Some(mut g) = self.gimmicks.take() {
            g.release(store);
        }
        self.boyfriend.release(store);
        self.opponent.release(store);
        self.notes.release(store);
        self.note_fx.release(store);
        self.spare_icons.iter_mut().for_each(|(_, i)| i.release(store));
        self.spare_characters.iter_mut().for_each(|(_, c)| c.release(store));
        self.deaths.iter_mut().for_each(|d| d.release(store));
        self.defeats.iter_mut().flatten().for_each(|d| d.release(store));
        if let Some(mut p) = self.pause.take() {
            p.release(store);
        }
        if let Some((t, _)) = self.bar_frame.take() {
            store.release(t.id);
        }
        if let Some(mut c) = self.cans.take() {
            c.release(store);
        }
        if let Some(mut r) = self.prop_rain.take() {
            r.release(store);
        }
        if let Some(mut e) = self.encounter.take() {
            e.release(store);
        }
        if let Some(mut hud) = self.hud.take() {
            hud.release(store);
        }
        if let Some(skin) = self.note_skin.take() {
            skin.release(store);
        }
        if let Some(gf) = self.girlfriend.as_mut() {
            gf.release(store);
        }
    }

    /// Tudo em fallback, sem texturas (testes / headless).
    pub fn placeholder(chart: &Chart) -> Self {
        let (p1, p2, gf, stage) = scene_names(chart);
        let ch = |n: &str, player: bool| {
            let data = CharacterData::builtin(n).unwrap_or_else(|| CharacterData::generic(n));
            Character::placeholder(n, data, player)
        };
        let mut data = StageData::builtin_stage();
        data.hide_girlfriend |= !chart.has_girlfriend();
        Self::assemble(Stage::placeholder(&stage, data), ch(&p1, true), ch(&gf, false), ch(&p2, false))
    }

    /// Volta ao estado inicial (reinício da música) sem recarregar texturas.
    pub fn reset(&mut self) {
        for c in self.characters_mut() {
            c.rest();
        }
        self.last_beat = None;
        self.streak = 0;
        self.next_event = 0;
        self.zoom_tween = None;
        self.camera.default_zoom = self.stage.data.default_zoom;
        let mut script = StageScript::load(&self.stage.name, seed_from_time());
        script.keep_song(&self.script);
        self.script = script;
        self.bop = CameraBop::default();
        self.fx.reset();
        self.shift_girlfriend(0.0);
        self.follow_tween = None;
        (self.summed, self.glide, self.look_by, self.camera.by) = (None, None, Vec2::ZERO, 1.0);
        self.hud_look.reset();
        if let Some(l) = &mut self.live {
            l.restart();
        }
        self.free_hands();
        if let Some(m) = &mut self.modchart {
            m.restart();
        }
        self.camera.speed = self.first_speed;
        self.front = Side::Opponent;
        if let Some(f) = &mut self.fight {
            f.reset();
        }
        if let Some(c) = &mut self.cans {
            c.reset();
        }
        if let Some(r) = &mut self.prop_rain {
            r.reset();
        }
        if let Some(e) = &mut self.encounter {
            e.reset();
        }
        self.turned = false;
        self.stage.light = 1.0;
        for (side, i) in [(Side::Player, 0), (Side::Opponent, 1)] {
            let id = std::mem::take(&mut self.first_icons[i]);
            self.set_icon(side, &id);
            self.first_icons[i] = id;
        }
        self.pending_sounds.clear();
        self.rewind_to = None;
        self.guests.clear();
        self.deaths.iter_mut().for_each(Death::reset);
        self.defeats.iter_mut().flatten().for_each(Defeat::reset);
        self.sways = [None; 3];
        self.moved = [Vec2::ZERO; 3];
        self.muted = [false; 3];
        self.drains.clear();
        if let Some(g) = &mut self.gimmicks {
            g.reset();
        }
        for who in 0..3 {
            if let (Some(k), Some(c)) = (self.sizes[who].take(), self.character_mut(who)) {
                c.rescale(k);
            }
        }
        self.rewound = true;
        self.hops = [0.0; 3];
        self.lead_angle = [0.0; 3];
        self.screen_fx = Default::default();
        self.fx_time = Default::default();
        self.fx_pace = Default::default();
        self.char_fx = Default::default();
        if std::mem::take(&mut self.tinted) {
            self.characters_mut().for_each(|c| c.set_tint([1.0; 3]));
        }
        self.scrolls = [None; 3];
        self.drift = [Vec2::ZERO; 3];
        self.lua.restart();
        let _ = self.lua.take_actions();
        self.last_step = None;
        self.dance_step = None;
        self.stage.reset_layers();
        self.track.rewind();
        self.held_camera = None;
        self.fades = Default::default();
        self.hud_alpha = 1.0;
        self.characters_mut().for_each(|c| c.alpha = 1.0);
        self.camera_points = [None; 3];
        self.crowd = [Vec2::ZERO; 3];
        for (who, id) in [PLAYER, OPPONENT, GIRLFRIEND].into_iter().zip(self.first_cast.clone()) {
            if !id.is_empty() {
                self.change_character(who, &id);
            }
        }
        self.asked_health = None;
        self.spare_characters.iter_mut().for_each(|(_, c)| c.rest());
        self.place_from_setup();
        self.start_script();
        self.before_song();
        self.focus = Focus::Opponent;
        self.camera.zoom = self.camera.default_zoom;
        self.camera.hud_zoom = 1.0;
        self.camera.target = self.fixed_camera().unwrap_or_else(|| self.focus_point(Focus::Opponent));
        self.camera.snap();
    }

    /// O que o cenário define antes do primeiro quadro (luzes em repouso).
    fn start_script(&mut self) {
        let mut acts = self.script.start();
        self.apply_script(&mut acts);
    }

    fn shift_girlfriend(&mut self, dy: f32) {
        if let Some(gf) = &mut self.girlfriend {
            gf.pos.y += dy - self.gf_shift;
            self.gf_shift = dy;
        }
    }

    /// Os efeitos do script da música, neste frame.
    fn update_fx(&mut self, dt: f32, song_ms: f64, crochet_ms: f64, counting: bool) {
        if let Some((from, to, start, length, ease)) = self.follow_tween {
            let k = if length > 0.0 { ((song_ms - start) / length) as f32 } else { 1.0 };
            self.camera.speed = from + (to - from) * ease.apply(k);
            if k >= 1.0 {
                self.follow_tween = None;
            }
        }
        if self.fx.is_empty() {
            return;
        }
        self.fx.update(dt, counting);
        [self.camera.angle, self.camera.hud_angle] = self.fx.angles();
        let fx = std::mem::take(&mut self.fx);
        if let Some((who, dy)) = fx.swing(crochet_ms as f32 / 1000.0) {
            for w in who {
                match w {
                    Swinger::Girlfriend => self.shift_girlfriend(dy),
                    Swinger::Prop(name) => self.stage.shift_layer_y(name, dy),
                }
            }
        }
        self.fx = fx;
    }

    /// Um frame de conversa: a cena respira, mas a contagem ainda não começou.
    pub fn idle(&mut self, dt: f32, chart: &Chart, conductor: &Conductor) {
        for c in self.characters_mut() {
            c.update(dt, conductor.crochet_at(0.0) / 4.0, false);
        }
        self.stage.idle(dt);
        (self.focus, self.camera.target) = self.camera_target_at(chart, 0.0);
        self.camera.update(dt);
        self.update_fx(dt, 0.0, conductor.crochet_at(0.0), false);
    }

    /// `Set Camera Speed` (nome de mod, reconhecido pelos campos): `{speed, duration (steps), ease}`.
    /// `FocusCamera` da Codename: o ponto que se soma ao de agora (`by`) e a curva até ele (`glide`, em steps).
    fn start_glide(&mut self, chart: &Chart, ev: &chart::SongEvent) {
        let by = ev.value.get("by").and_then(|v| v.as_bool()) == Some(true);
        self.summed = by.then(|| self.summed.unwrap_or(self.camera.target - self.look_by) + Vec2::from(ev.focus_offset()));
        let text = |k: &str| ev.value.get(k).and_then(|v| v.as_str()).unwrap_or_default();
        self.glide = ev.value.get("glide").and_then(|v| v.as_f64()).map(|steps| {
            let ms = steps * Conductor::new(chart).crochet_at(ev.time_ms) / 4.0;
            (self.camera.pos, ev.time_ms, ms, Ease::parse(text("glideEase"), text("glideDir")))
        });
    }

    /// Leva a câmera pela curva do último `FocusCamera`, se ela tem uma.
    fn follow_glide(&mut self, song_ms: f64) {
        let Some((from, start, ms, ease)) = self.glide else { return };
        let k = if ms > 0.0 { ((song_ms - start) / ms).clamp(0.0, 1.0) as f32 } else { 1.0 };
        self.camera.pos = from.lerp(self.camera.target, ease.apply(k));
        if k >= 1.0 {
            self.glide = None;
        }
    }

    fn follow_event(&mut self, chart: &Chart, ev: &chart::SongEvent) {
        let num = |k: &str| ev.value.get(k).and_then(|v| v.as_f64().or_else(|| v.as_str()?.trim().parse().ok()));
        let Some(speed) = num("speed").filter(|s| (0.0..=100.0).contains(s)) else { return };
        if !ev.kind.to_lowercase().contains("camera") {
            return;
        }
        let ease = ev.value.get("ease").and_then(|e| e.as_str()).unwrap_or("linear");
        let steps = if ease == "INSTANT" { 0.0 } else { num("duration").unwrap_or(4.0).max(0.0) };
        let length = steps * Conductor::new(chart).crochet_at(ev.time_ms) / 4.0;
        self.follow_tween = Some((self.camera.speed, speed as f32 * self.first_speed, ev.time_ms, length, Ease::parse(ease, "")));
    }

    fn characters_mut(&mut self) -> impl Iterator<Item = &mut Character> {
        self.girlfriend.iter_mut().chain([&mut self.opponent, &mut self.boyfriend])
    }

    /// Quem é o `who` de [`crate::stage_setup`].
    fn character_mut(&mut self, who: usize) -> Option<&mut Character> {
        match who {
            PLAYER => Some(&mut self.boyfriend),
            OPPONENT => Some(&mut self.opponent),
            _ => self.girlfriend.as_mut(),
        }
    }

    /// Põe o elenco onde o script do cenário o monta. Sem montagem, não muda nada.
    fn place_from_setup(&mut self) {
        self.focus_zoom = [None; 3];
        for (who, f) in self.stage.data.focus.into_iter().enumerate() {
            if let Some((at, zoom)) = f {
                self.camera_points[who] = Some(at.into());
                self.focus_zoom[who] = zoom;
            }
        }
        let Some(setup) = self.stage.data.setup.take() else { return };
        for (who, p) in setup.characters.iter().enumerate() {
            if let Some(p) = p {
                self.apply_placed(who, p);
            }
        }
        self.stage.data.setup = Some(setup);
    }

    fn apply_placed(&mut self, who: usize, p: &Placed) {
        let spare = self.spare_characters.iter().position(|(w, c)| *w == who && c.name == p.id);
        let current = match who {
            PLAYER => Some(&mut self.boyfriend),
            OPPONENT => Some(&mut self.opponent),
            _ => self.girlfriend.as_mut(),
        };
        let Some(c) = current else { return };
        if let Some(i) = spare.filter(|_| c.name != p.id) {
            std::mem::swap(c, &mut self.spare_characters[i].1);
            c.dance();
        }
        c.put(p.pos.into());
        c.data.scale = p.scale;
        c.alpha = p.alpha;
        self.camera_points[who] = Some(p.camera.into());
        self.angles[who] = p.angle;
    }

    /// O que os scripts mudam ao montar o cenário: a câmera já nasce no lugar.
    fn before_song(&mut self) {
        self.follow_cues(crate::lua_runtime::BEFORE_MS);
        if let Some(z) = self.focus_zoom[OPPONENT] {
            self.camera.default_zoom = z;
            self.camera.zoom = z;
        }
        // Quem ainda vai mexer nos `cues` (mecânicas) os encontra do começo.
        self.track.rewind();
    }

    /// O que o script do cenário já mudou em `song_ms`. Só depende do tempo da música.
    fn follow_cues(&mut self, song_ms: f64) {
        let Some(setup) = self.stage.data.setup.take() else { return };
        let mut track = std::mem::take(&mut self.track);
        let cues = setup.branch.as_ref().filter(|_| self.turned).map_or(&setup.cues, |b| &b.1);
        track.follow(cues, song_ms, self);
        self.track = track;
        self.stage.data.setup = Some(setup);
    }

    /// O sprite que uma mecânica desenha e move não aparece também como prop parado.
    fn hide_owned_props(&mut self) {
        let (Some(e), Some(setup)) = (&self.encounter, self.stage.data.setup.as_mut()) else { return };
        let owned: Vec<bool> = setup.props.iter().map(|p| e.owns_image(&p.image)).collect();
        let shows = |c: &Cue| matches!(c.change, Change::PropAlpha(i, _) if owned.get(i) == Some(&true));
        setup.cues.retain(|c| !shows(c));
        if let Some(b) = &mut setup.branch {
            b.1.retain(|c| !shows(c));
        }
    }

    /// Quem está em cena agora, para as mecânicas.
    pub fn encounter_cast(&self) -> encounter::Cast {
        // Onde eles são desenhados: o cenário pode dar a cada um a própria distância da câmera.
        let slots = self.stage.data.slots.as_ref();
        let rect = |c: &Character, who: usize, scroll: Option<[f32; 2]>| {
            let at = c.pos + c.anchor() + self.moved[who];
            let p = self.scrolls[who].or(scroll).map_or(at, |s| self.camera.parallax(at, s.into()));
            Rect::new(p.x, p.y, c.size().x, c.size().y)
        };
        let (player, opponent) = (slots.map(|s| s.boyfriend.scroll), slots.map(|s| s.opponent.scroll));
        encounter::Cast { player: rect(&self.boyfriend, PLAYER, player), opponent: rect(&self.opponent, OPPONENT, opponent), on_player: self.focus == Focus::Player }
    }

    /// Daqui em diante a música segue pelo outro rumo do script, se ele tem um.
    pub fn take_turn(&mut self) {
        if self.turned {
            return;
        }
        self.turned = true;
        if let Some((at, cues)) = self.stage.data.setup.as_ref().and_then(|s| s.branch.as_ref()) {
            self.track.jump(cues, *at);
        }
    }

    pub fn has_turned(&self) -> bool {
        self.turned
    }

    /// Uma mudança fora da lista do cenário, já inteira: o resultado de uma esquiva ou de um ataque em `at_ms`.
    pub fn apply_look(&mut self, change: &Change, at_ms: f64) {
        let cue = Cue { at_ms, seconds: 0.0, ease: Ease::Linear, repeat: Repeat::Once, from: None, change: change.clone() };
        if let Some(from) = Target::start(self, &cue) {
            Target::set(self, change, from, 1.0);
        }
    }

    /// Quanto o balanço do script afasta cada personagem do lugar dele neste quadro.
    pub fn drift(&self) -> [Vec2; 3] {
        self.drift
    }

    /// Carrega quem o script põe em cena no meio da música e a moldura da barra de vida.
    fn load_setup(&mut self, store: &mut dyn TextureStore) {
        let Some(setup) = self.stage.data.setup.take() else { return };
        let adjust = self.stage.data.character_adjust;
        for cue in setup.cues.iter().chain(setup.branch.iter().flat_map(|b| &b.1)) {
            let Change::Character(who, p) = &cue.change else { continue };
            let known = self.character_mut(*who).is_none_or(|c| c.name == p.id) || self.spare_characters.iter().any(|(w, c)| w == who && c.name == p.id);
            if !known {
                let c = Character::load_with(&mut AdjustStore::new(store, adjust[*who]), &p.id, *who == PLAYER);
                self.spare_characters.push((*who, c));
            }
        }
        let frame = setup.hud.iter().find(|p| p.anims.is_empty() && crate::render::frames_health_bar(p.pos, p.scale));
        self.bar_frame = frame.and_then(|p| {
            let path = crate::stage::find_layer_image(&p.image, self.stage.data.directory.as_deref())?;
            let t = crate::sparrow::load_tex(store, &path).map_err(|e| eprintln!("[stage] {e}")).ok()?;
            Some((t, [p.pos[0], p.pos[1], t.w * p.scale[0], t.h * p.scale[1]]))
        });
        self.stage.data.setup = Some(setup);
    }

    /// Quem entra em cena por `Change Character`, com o ícone: os do chart e os que um script pede. Quem não tem JSON ou folha não
    /// entra, e fica quem já estava.
    fn load_replacements<'a>(&mut self, store: &mut LazyStore, asked: &[Swap], spans: &dyn Fn(usize, &str) -> Option<&'a [Span]>) {
        self.first_cast = [PLAYER, OPPONENT, GIRLFRIEND].map(|w| self.character_mut(w).map(|c| c.name.clone()).unwrap_or_default());
        let (art, mut spent) = (crate::stage_setup::disk_art(), 0.0f32);
        for s in asked {
            let (who, id) = (psych_who(&s.who), s.id.trim());
            let same = |n: &str| n.eq_ignore_ascii_case(id);
            let known = self.character_mut(who).is_none_or(|c| same(&c.name)) || self.spare_characters.iter().any(|(w, c)| *w == who && same(&c.name));
            if known || self.refused.iter().any(|(w, i)| *w == who && same(i)) {
                continue;
            }
            if !crate::script_entry::safe_name(id) {
                self.refuse(who, s, "nome inválido");
                continue;
            }
            if self.spare_characters.len() >= MAX_SPARE {
                self.refuse(who, s, "personagens demais na música");
                continue;
            }
            // Os do chart sempre entram. Os que só um script pede também, quando as folhas entram e saem da placa; senão, só os
            // que cabem no que sobra dela.
            if s.script != OF_CHART && !store.is_active() {
                let size = CharacterData::find_json(id).and_then(|d| Art::image(&art, d.image.split(',').next()?.trim()));
                let bytes = size.map_or(0.0, |[w, h]| w * h * 4.0);
                if spent + bytes > MAX_SPARE_BYTES {
                    self.refuse(who, s, "memória de vídeo demais");
                    continue;
                }
                spent += bytes;
            }
            let adjust = self.stage.data.character_adjust[who];
            store.shown_in(spans(who, id));
            let mut c = Character::load_with(&mut AdjustStore::new(store, adjust), id, who == PLAYER);
            store.shown_in(None);
            // Sem arte nenhuma (nem a de quem está em cena), a troca ainda vale para as poses e a câmera.
            if !c.has_sprite() && self.character_mut(who).is_some_and(|c| c.has_sprite()) {
                c.release(store);
                self.refuse(who, s, "sem JSON ou folha");
                continue;
            }
            if who != GIRLFRIEND {
                let icon = if c.data.healthicon.is_empty() { c.name.clone() } else { c.data.healthicon.clone() };
                let side = if who == PLAYER { Side::Player } else { Side::Opponent };
                if self.first_icons[usize::from(who == OPPONENT)] != icon && !self.spare_icons.iter().any(|(s, i)| *s == side && i.id == icon) {
                    self.spare_icons.push((side, HealthIcon2D::load_for(store, &c.name, who == PLAYER, &icon, c.data.bar_color(), c.data.icon_pixel)));
                }
            }
            self.spare_characters.push((who, c));
        }
    }

    /// `s` não vai acontecer: uma linha no log, com de onde veio o pedido.
    fn refuse(&mut self, who: usize, s: &Swap, why: &str) {
        let stays = self.character_mut(who).map(|c| c.name.clone()).unwrap_or_default();
        let (at, place) = (s.at_ms.max(0.0) / 1000.0, ["bf", "dad", "gf"][who.min(2)]);
        crate::song::warn_once(format!(
            "[scene] WARN evento=\"{CHANGE_CHARACTER}\" música=\"{}\" origem=\"{}\" t={at:.1}s quem={place} pedido=\"{}\" motivo=\"{why}\" ação=\"mantém {stays}\"",
            self.title,
            s.script,
            s.id.trim()
        ));
        self.refused.push((who, s.id.trim().to_owned()));
    }

    /// Põe `id`, já carregado, no lugar de `who`.
    fn change_character(&mut self, who: usize, id: &str) {
        let same = |n: &str| n.eq_ignore_ascii_case(id.trim());
        if self.character_mut(who).is_none_or(|c| same(&c.name)) {
            return;
        }
        let Some(i) = self.spare_characters.iter().position(|(w, c)| *w == who && same(&c.name)) else {
            if !self.refused.iter().any(|(w, i)| *w == who && same(i)) {
                let s = Swap { who: String::new(), id: id.into(), at_ms: self.song_ms, script: "script, na partida".into() };
                self.refuse(who, &s, "não estava previsto na carga");
            }
            return;
        };
        let d = &self.stage.data;
        let at = match who {
            PLAYER => d.boyfriend,
            OPPONENT if self.opponent_is_gf => d.girlfriend,
            OPPONENT => d.opponent,
            _ => d.girlfriend,
        };
        let feet = d.feet_positions;
        let c = match who {
            PLAYER => Some(&mut self.boyfriend),
            OPPONENT => Some(&mut self.opponent),
            _ => self.girlfriend.as_mut(),
        };
        let Some(c) = c else { return };
        std::mem::swap(c, &mut self.spare_characters[i].1);
        place_on_stage(c, at, feet);
        c.dance();
        let icon = if c.data.healthicon.is_empty() { c.name.clone() } else { c.data.healthicon.clone() };
        match who {
            PLAYER => self.set_icon(Side::Player, &icon),
            OPPONENT => self.set_icon(Side::Opponent, &icon),
            _ => {}
        }
    }

    /// Eventos da Psych que mexem na cena. O que não couber aqui fica para os scripts do mod.
    fn psych_event(&mut self, name: &str, v1: &str, v2: &str) {
        let num = |s: &str| s.trim().parse::<f32>().ok().filter(|n| n.is_finite());
        match name {
            CHANGE_CHARACTER => self.change_character(psych_who(v1), v2),
            "Alt Idle Animation" => {
                if let Some(c) = self.character_mut(psych_who(v1)) {
                    c.set_idle_suffix(v2.trim());
                }
            }
            "Add Camera Zoom" if self.camera_bumps && self.camera.zoom < 1.35 => {
                self.camera.zoom += num(v1).unwrap_or(0.015).clamp(-1.0, 1.0);
                self.camera.hud_zoom += num(v2).unwrap_or(0.03).clamp(-1.0, 1.0);
            }
            // `segundos, força`: o primeiro é o do mundo; o HUD não treme aqui.
            "Screen Shake" => {
                let mut p = v1.split(',').map(num);
                if let (Some(Some(secs)), Some(Some(force))) = (p.next(), p.next()) {
                    self.camera.shake(force.clamp(0.0, 0.2), secs.clamp(0.0, 30.0));
                }
            }
            "Camera Follow Pos" => {
                let at = (num(v1), num(v2));
                self.held_camera = (at != (None, None)).then(|| vec2(at.0.unwrap_or(0.0), at.1.unwrap_or(0.0)));
            }
            // Forks da Psych: a câmera de um personagem, ou de todos.
            "Set Cam Zoom" => {
                let Some(z) = num(v1).map(|z| z.clamp(0.05, 10.0)) else { return };
                if v2.trim().is_empty() {
                    self.zoom_tween = None;
                    self.camera.default_zoom = z;
                    self.focus_zoom = [Some(z); 3];
                } else {
                    self.focus_zoom[psych_who(v2)] = Some(z);
                }
            }
            "Set Cam Pos" => {
                if let Some((Some(x), Some(y))) = v1.split_once(',').map(|(x, y)| (num(x), num(y))) {
                    // Um alvo que não é ninguém não muda a câmera do jogador.
                    let known = ["", "bf", "boyfriend", "player", "0", "dad", "opponent", "1", "gf", "girlfriend", "2"];
                    if known.contains(&v2.trim().to_lowercase().as_str()) {
                        self.camera_points[psych_who(v2)] = Some(vec2(x, y));
                    }
                }
            }
            "Set Property" => match (v1.trim(), num(v2)) {
                ("cameraSpeed", Some(s)) => self.camera.speed = self.first_speed * s.clamp(0.0, 100.0),
                ("defaultCamZoom", Some(z)) => {
                    self.zoom_tween = None;
                    self.camera.default_zoom = z.clamp(0.05, 10.0);
                }
                _ => {}
            },
            _ => {}
        }
    }

    /// `health` depois do que os scripts tiraram ou deram desde a última chamada. Um dreno não passa do mínimo dele.
    pub fn drain_life(&mut self, health: f64) -> f64 {
        self.drains.drain(..).fold(health, |h, (by, floor)| {
            let to = h + f64::from(by);
            if by < 0.0 { to.max(f64::from(floor).min(h)) } else { to }
        })
    }

    /// A vida que os scripts pediram desde a última chamada.
    pub fn take_health(&mut self) -> Option<f64> {
        self.asked_health.take()
    }

    /// O Game Over do jogador e de quem entra no lugar dele no meio da música.
    fn load_deaths(&mut self, store: &mut dyn TextureStore, cast: &Cast, files: &DeathFiles) {
        let players = self.spare_characters.iter().filter(|(who, _)| *who == PLAYER).map(|(_, c)| c);
        // A mesma folha de Game Over serve a todos os jogadores da música.
        let store = &mut crate::stage::SharedStore::new(store);
        for c in std::iter::once(&self.boyfriend).chain(players) {
            let [_, opponent, gf] = cast.names.clone();
            let cast = Cast { names: [Some(c.name.clone()), opponent, gf], ..cast.clone() };
            let script = crate::stage_setup::death_of(&self.stage.name, &cast);
            self.deaths.push(Death::load(store, c, script, files));
        }
    }

    /// De onde vieram as posições do elenco, para o painel F1.
    pub fn layout_source(&self) -> &'static str {
        if self.stage.data.setup.is_some() {
            tr("script do cenário", "stage script")
        } else if self.stage.data.feet_positions {
            tr("JSON (pés)", "JSON (feet)")
        } else {
            tr("JSON/preset (canto)", "JSON/preset (corner)")
        }
    }

    /// Guias do painel F1, na câmera do mundo: caixa do idle (ciano), quadro da animação atual com os offsets (amarelo), canto
    /// (cruz branca) e ponto da câmera (cruz da cor do personagem). A cruz vermelha é o centro da câmera agora.
    pub fn render_guides(&self, out: &mut RenderList) {
        let line = 2.0 / self.camera.zoom.max(0.05);
        let cross = |out: &mut RenderList, p: Vec2, size: f32, c: Color| {
            let (s, c) = (size * line, color_u32(c));
            out.rect(p.x - s, p.y - line / 2.0, 2.0 * s, line, c);
            out.rect(p.x - line / 2.0, p.y - s, line, 2.0 * s, c);
        };
        let frame = |out: &mut RenderList, p: Vec2, size: Vec2, c: Color| {
            let c = color_u32(c);
            out.rect(p.x, p.y, size.x, line, c);
            out.rect(p.x, p.y + size.y - line, size.x, line, c);
            out.rect(p.x, p.y, line, size.y, c);
            out.rect(p.x + size.x - line, p.y, line, size.y, c);
        };
        out.view(self.camera.view());
        let slots = self.stage.data.slots.unwrap_or_default();
        let op_slot = if self.opponent_is_gf { slots.girlfriend } else { slots.opponent };
        let cast = [
            (Some(&self.boyfriend), slots.boyfriend, Focus::Player, SKYBLUE),
            (Some(&self.opponent), op_slot, Focus::Opponent, ORANGE),
            (self.girlfriend.as_ref(), slots.girlfriend, Focus::Girlfriend, PINK),
        ];
        for (c, slot, focus, color) in cast {
            let Some(c) = c else { continue };
            let p = self.camera.parallax(c.pos, slot.scroll.into());
            frame(out, p, c.size(), Color::new(0.0, 1.0, 1.0, 0.8));
            let (at, size) = c.anim_rect(p);
            frame(out, at, size, Color::new(1.0, 1.0, 0.0, 0.8));
            cross(out, p, 10.0, WHITE);
            cross(out, self.focus_point(focus), 16.0, color);
        }
        cross(out, self.camera.pos, 22.0, RED);
        out.view(View::screen(out.logical()));
    }

    pub fn focus_point(&self, focus: Focus) -> Vec2 {
        let who = match focus {
            Focus::Player => PLAYER,
            Focus::Opponent => OPPONENT,
            Focus::Girlfriend if self.girlfriend.is_none() => OPPONENT,
            Focus::Girlfriend => GIRLFRIEND,
        };
        if let Some(p) = self.camera_points[who] {
            return p;
        }
        let d = &self.stage.data;
        let v = |p: [f32; 2]| vec2(p[0], p[1]);
        self.crowd[who] + match focus {
            Focus::Player => self.boyfriend.camera_focus(v(d.camera_boyfriend)),
            // Sem sprite (o personagem é de um pacote que não está instalado), a câmera não fica num lugar vazio: mostra
            // quem está em cena.
            Focus::Opponent if self.opponent_missing() => match &self.girlfriend {
                Some(gf) => (gf.midpoint() + self.boyfriend.camera_focus(v(d.camera_boyfriend))) / 2.0,
                None => self.boyfriend.camera_focus(v(d.camera_boyfriend)),
            },
            Focus::Opponent => self.opponent.camera_focus(v(d.camera_opponent)),
            Focus::Girlfriend => match &self.girlfriend {
                Some(gf) => gf.camera_focus(v(d.camera_girlfriend)),
                None => self.opponent.camera_focus(v(d.camera_opponent)),
            },
        }
    }

    /// `zIndex` de um personagem no cenário.
    pub fn height_of(&self, who: usize) -> i32 {
        let slots = self.stage.data.slots.unwrap_or_default();
        match who {
            PLAYER => slots.boyfriend.z,
            OPPONENT if !self.opponent_is_gf => slots.opponent.z,
            _ => slots.girlfriend.z,
        }
    }

    /// Evento de velocidade da dança, reconhecido pelos campos (`{target, rate}`, em beats): de um personagem ou de um prop.
    fn bop_event(&mut self, v: &serde_json::Value) {
        let num = |v: &serde_json::Value| v.as_f64().or_else(|| v.as_str()?.trim().parse().ok());
        let (Some(target), Some(rate)) = (v.get("target").and_then(|t| t.as_str()), v.get("rate").and_then(num)) else { return };
        match self.target_mut(target) {
            Some(c) => c.set_bop(rate),
            None => self.stage.set_layer_bop(target, rate),
        }
    }

    /// O oponente não tem arte, mas o resto do elenco tem.
    fn opponent_missing(&self) -> bool {
        self.boyfriend.has_sprite() && !self.opponent.has_sprite()
    }

    pub fn on_event(&mut self, ev: &GameEvent) {
        self.on_note(ev, None, 1.0);
    }

    /// [`on_event`](Self::on_event) com o tipo da nota ([`crate::note_anims::kind_of`]) e a vida depois dela. Devolve a vida
    /// que o cenário ainda tira (a lata que explode no jogador).
    pub fn on_note(&mut self, ev: &GameEvent, kind: Option<&str>, health: f64) -> f64 {
        self.lua.on_note(ev);
        let side = match ev {
            GameEvent::PlayerHit { .. } | GameEvent::TrapHit { .. } => Some(Side::Player),
            GameEvent::OpponentHit { .. } => Some(Side::Opponent),
            _ => None,
        };
        if let Some((force, secs)) = side.and_then(|s| self.fx.on_hit(s)) {
            self.camera.shake(force, secs);
        }
        if matches!(ev, GameEvent::PlayerHit { .. } | GameEvent::OpponentHit { .. }) {
            self.script.on_hit();
        }
        if self.fight.is_some() {
            self.fight_note(ev, kind, health);
            return 0.0;
        }
        let hit = match ev {
            GameEvent::PlayerHit { .. } | GameEvent::OpponentHit { .. } => Some(true),
            GameEvent::PlayerMiss { .. } => Some(false),
            _ => None,
        };
        let reaction = match (&mut self.cans, kind, hit) {
            (Some(c), Some(k), Some(hit)) => c.on_note(k, hit, self.boyfriend.pos, &mut self.pending_sounds),
            _ => Default::default(),
        };
        let ruled = kind.and_then(|k| self.notes.rule(k)).map_or(Singer::Owner, |r| r.singer);
        let singer = match ruled {
            Singer::Owner if kind == Some(GF_SING) => Singer::Girlfriend,
            s => s,
        };
        // Sem GF em cena, quem tem a nota canta.
        let singer = if singer == Singer::Girlfriend && self.girlfriend.is_none() { Singer::Owner } else { singer };
        if singer == Singer::Both
            && let GameEvent::PlayerHit { direction, .. } | GameEvent::OpponentHit { direction } = *ev
            && let Some(gf) = &mut self.girlfriend
        {
            gf.sing(direction, false);
        }
        match *ev {
            // `GF Sing` da Psych: quem canta é a GF.
            GameEvent::PlayerHit { direction, .. } | GameEvent::OpponentHit { direction } if singer == Singer::Girlfriend => {
                if let Some(gf) = &mut self.girlfriend {
                    gf.sing(direction, false);
                }
            }
            // Outro personagem, que a engine não tem, é que canta esta.
            GameEvent::PlayerHit { .. } | GameEvent::OpponentHit { .. } if singer == Singer::Nobody => {}
            GameEvent::PlayerHit { .. } if self.muted[PLAYER] => self.streak += 1,
            GameEvent::OpponentHit { .. } if self.muted[OPPONENT] => {}
            GameEvent::PlayerHit { direction, .. } => {
                if !kind.is_some_and(|k| self.boyfriend.sing_kind(direction, k)) {
                    self.boyfriend.sing(direction, false);
                }
                self.streak += 1;
                if kind == Some(HEY) {
                    self.boyfriend.special("hey");
                    if let Some(gf) = &mut self.girlfriend {
                        gf.special("cheer");
                    }
                }
            }
            GameEvent::OpponentHit { direction } => {
                if !kind.is_some_and(|k| self.opponent.sing_kind(direction, k)) {
                    self.opponent.sing(direction, false);
                }
            }
            GameEvent::PlayerMiss { direction }
            | GameEvent::SustainDropped { direction }
            | GameEvent::GhostMiss { direction }
            | GameEvent::TrapHit { direction, .. } => {
                self.boyfriend.sing(direction, true);
                if self.streak > 5 {
                    if let Some(gf) = self.girlfriend.as_mut() {
                        // FNF antigo: "sad"; v0.8: "drop70".
                        if !gf.special("sad") {
                            gf.special("drop70");
                        }
                    }
                }
                self.streak = 0;
            }
        }
        if reaction.hurt {
            self.boyfriend.special("shootMISS");
        }
        reaction.damage
    }

    /// Quem canta as notas do tipo `kind` nesta música tem uma pose para ele.
    fn sings_kind(&self, chart: &Chart, kind: &str) -> bool {
        let of = |side: Side| chart.notes.iter().any(|n| n.side == side && n.kind.as_deref() == Some(kind));
        let by = |side: Side, c: &Character| !of(side) || c.knows_kind(kind);
        by(Side::Player, &self.boyfriend) && by(Side::Opponent, &self.opponent)
    }

    /// Uma nota da luta: os dois reagem, quem bate vai para a frente e a câmera treme.
    fn fight_note(&mut self, ev: &GameEvent, kind: Option<&str>, health: f64) {
        let blow = match *ev {
            GameEvent::PlayerHit { judgement, .. } => Blow::Hit(Side::Player, Some(judgement)),
            GameEvent::OpponentHit { .. } => Blow::Hit(Side::Opponent, None),
            GameEvent::PlayerMiss { .. } => Blow::Miss,
            GameEvent::GhostMiss { .. } | GameEvent::TrapHit { .. } => Blow::Ghost,
            GameEvent::SustainDropped { .. } => return,
        };
        let ring = Ring { health, player_anim: self.boyfriend.current_anim(), opponent_anim: self.opponent.current_anim() };
        let Some(m) = self.fight.as_mut().and_then(|f| f.react(blow, kind, ring)) else { return };
        for (c, anims) in [(&mut self.boyfriend, m.player), (&mut self.opponent, m.opponent)] {
            // Ficar parado não recomeça a pose.
            let _ = anims.iter().any(|a| c.play_anim(a, *a != "idle"));
        }
        self.front = m.front.unwrap_or(self.front);
        if let Some((intensity, seconds)) = m.shake {
            self.camera.shake(intensity, seconds);
        }
    }

    /// Troca o ícone de `side` pelo de reserva `id`, se for outro.
    /// Guarda o ícone `id` para uma troca no meio da música.
    fn spare_icon(&mut self, store: &mut dyn TextureStore, side: Side, id: &str) {
        let first = &self.first_icons[usize::from(side == Side::Opponent)];
        if !crate::script_entry::safe_name(id) || first == id || self.spare_icons.iter().any(|(s, i)| *s == side && i.id == id) || self.spare_icons.len() >= 24 {
            return;
        }
        let now = if side == Side::Player { &self.icons.player } else { &self.icons.opponent };
        let icon = HealthIcon2D::load_for(store, "", side == Side::Player, id, now.color, false);
        self.spare_icons.push((side, icon));
    }

    /// A moldura que o mod põe na barra de vida da engine.
    fn load_bar_art(&mut self, store: &mut dyn TextureStore, image: &str) {
        if image.is_empty() || self.bar_frame.is_some() {
            return;
        }
        let found = crate::stage::find_layer_image(image, None).and_then(|p| store.load_image(&p, crate::gfx::Filter::Linear).map_err(|e| eprintln!("[hud] {e}")).ok());
        match found {
            Some(t) => {
                self.bar_frame = Some((t, [(crate::render::VIRTUAL_W - t.w) / 2.0, Layout::default().health_bar_y() - 0.5, t.w, t.h]));
                self.hud_look.framed = true;
            }
            None => crate::song::warn_once(format!("[hud] WARN falta=\"imagem {image}\" ação=\"moldura da engine\"")),
        }
    }

    /// Conta aos scripts como a partida está e aplica o que eles responderam. `true` = um deles encerrou a música.
    fn free_hands(&mut self) {
        (self.hands, self.immortal, self.stakes) = (crate::rhythm::USUAL_HANDS, false, [1.0; 2]);
        self.asides.clear();
    }

    /// Uma nota do jogador, para os scripts que a acompanham.
    pub fn strike(&mut self, ev: &GameEvent, kind: Option<&str>) {
        let Some(live) = &mut self.live else { return };
        match ev {
            GameEvent::PlayerHit { direction, .. } | GameEvent::TrapHit { direction, .. } => live.strike(true, kind, direction.index()),
            GameEvent::PlayerMiss { direction } | GameEvent::SustainDropped { direction } => live.strike(false, kind, direction.index()),
            _ => {}
        }
    }

    /// Os scripts da partida recomeçam do nada; o resto da cena não muda.
    pub fn restart_scripts(&mut self) {
        if let Some(l) = &mut self.live {
            l.restart();
        }
        self.free_hands();
    }

    /// Para onde um script mandou a música voltar, uma vez.
    pub fn take_rewind(&mut self) -> Option<f64> {
        self.rewind_to.take()
    }

    /// A música voltou para `now_ms` sem ser um recomeço: quem toca cada lado, as setas e os scripts seguem como estão. O cenário
    /// refaz o caminho dele, com o que era da montagem já no fim.
    pub fn come_back(&mut self, now_ms: f64, chart: &Chart) {
        let kept = (self.live.take(), self.modchart.take(), self.hands, self.immortal, std::mem::take(&mut self.drains), std::mem::take(&mut self.guests));
        self.reset();
        (self.live, self.modchart, self.hands, self.immortal, self.drains, self.guests) = kept;
        if let Some(m) = &mut self.modchart {
            m.come_back(now_ms);
        }
        self.next_event = chart.events.partition_point(|e| e.time_ms < now_ms);
        if let Some(setup) = self.stage.data.setup.take() {
            let mut track = std::mem::take(&mut self.track);
            track.come_back(&setup.cues, now_ms, self);
            self.track = track;
            self.stage.data.setup = Some(setup);
        }
        self.guests.come_back(now_ms, &mut self.stage);
    }

    /// Algum script pergunta o volume da música?
    pub fn wants_amplitude(&self) -> bool {
        self.live.as_ref().is_some_and(Live::wants_amplitude)
    }

    /// `keys`: o teclado; de cada tecla só chega aos scripts o que o texto deles pergunta. `amplitude`: o volume da música agora, 0 a 1.
    pub fn step_live(&mut self, song_ms: f64, stats: &crate::rhythm::Stats, keys: crate::script_keys::Taps, amplitude: f32) -> bool {
        let Some(live) = &mut self.live else { return false };
        let sense = Sense {
            ms: song_ms,
            health: stats.health,
            accuracy: stats.codename_accuracy().unwrap_or(-1.0),
            misses: stats.misses,
            score: stats.score,
            combo: stats.combo,
            scroll: self.camera.scroll().into(),
            zoom: self.camera.zoom,
            life: 0,
            keys,
            amplitude: f64::from(amplitude),
        };
        let mut all = std::mem::take(&mut self.replies);
        let open = live.exchange(sense, &mut all);
        if !open {
            // Sem o script ninguém devolveria o lado.
            self.live = None;
            self.guests.clear();
            self.free_hands();
        }
        let mut over = false;
        for r in all.drain(..) {
            match r {
                Reply::Health { by, floor } => self.drains.push((by, floor)),
                Reply::Kill => over = true,
                Reply::Sound(name) => match crate::assets::find_sound(&name) {
                    Some(p) => self.pending_sounds.push(p),
                    None => crate::song::warn_once(format!("[codename] WARN falta=\"sounds/{name}.ogg\"")),
                },
                Reply::Scroll(p) => self.camera.pos = Vec2::from(p) + vec2(crate::render::VIRTUAL_W, VIRTUAL_H) / 2.0,
                Reply::Zoom(z) => self.camera.zoom = z.clamp(0.05, 10.0),
                Reply::Bar(i, v) => self.stage.set(&Change::PropBar(i, v), [v, 0.0], 1.0),
                Reply::Text(i, t) => self.stage.retext(i, t),
                Reply::Lane(cue) => {
                    if let Some(m) = &mut self.modchart {
                        m.put(&cue, song_ms);
                    }
                }
                Reply::Hands(auto) if open => self.hands = auto,
                Reply::Mortal(can_die) if open => self.immortal = !can_die,
                Reply::Stakes(s) if open => self.stakes = s,
                Reply::Hands(_) | Reply::Mortal(_) | Reply::Stakes(_) => {}
                Reply::PropFx(i, fx) => self.stage.set(&Change::PropFx(i, fx), [fx.force, 0.0], 1.0),
                Reply::Guest { key, prop, above } => {
                    let slots = self.stage.data.slots.as_ref();
                    let place = match above {
                        Above::Nothing => (i32::MIN, true),
                        Above::Prop(i) => (self.stage.data.layers.get(i).map_or(i32::MAX, |l| l.z), false),
                        Above::Cast(who) => (slots.map_or(i32::MAX, |s| [s.boyfriend.z, s.opponent.z, s.girlfriend.z][who.min(2)]), true),
                    };
                    self.guests.arrive(key, *prop, place);
                }
                Reply::GuestText(key, t) => self.guests.retext(key, t),
                Reply::Move(On::Scene, cue) => {
                    // Uma que não leva tempo já chega com um quadro de atraso: vale de uma vez.
                    self.asides.retain(|a| !crate::stage_setup::same_target(&a.0.change, &cue.change));
                    if let Some(from) = Target::start(self, &cue) {
                        Target::set(self, &cue.change, from, cue.progress(song_ms));
                        if !cue.is_over(song_ms) {
                            self.asides.push((cue, from));
                        }
                    }
                }
                Reply::Move(on, cue) => {
                    if let (On::Prop(_), Some(setup)) = (on, &self.stage.data.setup) {
                        self.track.let_go(setup.branch.as_ref().filter(|_| self.turned).map_or(&setup.cues, |b| &b.1), &cue.change);
                    }
                    self.guests.change(on, cue, &mut self.stage);
                }
                Reply::Rewind(to) => self.rewind_to = Some(to),
                Reply::Screen(c, fx, k) => self.screen_fx[c as usize][fx as usize] = k,
            }
        }
        self.replies = all;
        for (cue, from) in std::mem::take(&mut self.asides) {
            Target::set(self, &cue.change, from, cue.progress(song_ms));
            if !cue.is_over(song_ms) {
                self.asides.push((cue, from));
            }
        }
        over
    }

    fn set_icon(&mut self, side: Side, id: &str) {
        let now = if side == Side::Player { &mut self.icons.player } else { &mut self.icons.opponent };
        if now.id != id && let Some((_, spare)) = self.spare_icons.iter_mut().find(|(s, i)| *s == side && i.id == id) {
            std::mem::swap(now, spare);
        }
    }

    /// Foco da câmera: último `FocusCamera` (v0.8) ou, sem eventos, a seção
    /// ativa (`mustHitSection`).
    /// Roda todo frame: percorre os eventos sem montar lista (zero alocação).
    pub fn camera_focus_at(chart: &Chart, song_ms: f64) -> Focus {
        Self::focus_event_at(chart, song_ms).0
    }

    /// [`camera_focus_at`](Self::camera_focus_at) e o `(alvo, x, y)` do evento ativo, se houver um.
    fn focus_event_at(chart: &Chart, song_ms: f64) -> (Focus, Option<(i64, Vec2)>) {
        let mut any = false;
        let mut active = None;
        for e in &chart.events {
            if let Some(c) = e.focus_target() {
                any = true;
                if e.time_ms <= song_ms {
                    active = Some((c, e));
                }
            }
        }
        if !any {
            return (Self::section_focus(chart, song_ms), None);
        }
        let focus = match active {
            Some((0, _)) => Focus::Player,
            Some((2, _)) => Focus::Girlfriend,
            _ => Focus::Opponent,
        };
        (focus, active.map(|(c, e)| (c, e.focus_offset().into())))
    }

    /// Ponto que a câmera persegue em `song_ms`: o alvo do `FocusCamera` mais o `x`/`y` do evento, ou o ponto fixo do
    /// cenário (Blazin').
    fn camera_target_at(&self, chart: &Chart, song_ms: f64) -> (Focus, Vec2) {
        let (focus, event) = Self::focus_event_at(chart, song_ms);
        if let Some(p) = self.held_camera {
            return (focus, p);
        }
        if let (None, Some(p)) = (event, self.fixed_camera()) {
            return (focus, p);
        }
        match event {
            Some((-1, p)) => (focus, self.summed.unwrap_or(p)),
            Some((_, offset)) => (focus, self.focus_point(focus) + offset),
            None => (focus, self.focus_point(focus)),
        }
    }

    /// Até que altura do mundo um prop da GF pode descer sem passar por trás da barra de vida, com a câmera em cada cantor
    /// no zoom do cenário (e no "bump" do compasso). Closes que o chart pede não contam: o HUD fica na frente deles.
    fn hud_floor(&self) -> f32 {
        let zoom = self.stage.data.default_zoom + StageCamera::BUMP;
        let bar = (Layout::default().health_bar_y() - BAR_BORDER - VIRTUAL_H / 2.0) / zoom;
        let scroll = self.stage.data.slots.map_or(self.stage.data.girlfriend_scroll, |s| s.girlfriend.scroll)[1];
        let fixed = self.fixed_camera();
        let floor = |focus| {
            let camera = fixed.unwrap_or_else(|| self.focus_point(focus)).y;
            // O parallax desloca o prop junto com a câmera.
            camera + bar - (camera - VIRTUAL_H / 2.0) * (1.0 - scroll)
        };
        floor(Focus::Opponent).min(floor(Focus::Player))
    }

    /// Câmera parada no espectador, com o deslocamento que o cenário pede.
    fn fixed_camera(&self) -> Option<Vec2> {
        let offset = self.stage.data.camera_on_spectator?;
        self.girlfriend.as_ref()?;
        Some(self.focus_point(Focus::Girlfriend) + Vec2::from(offset))
    }

    /// Dispara eventos `PlayAnimation` até `song_ms`.
    fn run_events(&mut self, chart: &Chart, song_ms: f64) {
        while let Some(ev) = chart.events.get(self.next_event) {
            if ev.time_ms > song_ms {
                break;
            }
            self.next_event += 1;
            // Sem scripts a chamada não faz nada, mas montaria os valores do evento (aloca).
            if !self.lua.is_empty() {
                self.lua.on_chart_event(ev);
            }
            self.fx.on_event(&ev.kind);
            match ev.kind.as_str() {
                "FocusCamera" => self.start_glide(chart, ev),
                "ZoomCamera" => self.start_zoom(chart, ev.time_ms, &ev.value),
                "PlayAnimation" => self.play_anim_event(&ev.value),
                // Um pulso só, com a força que o chart diz.
                "Camera Bop" if self.camera_bumps => {
                    let force = ev.value.get("force").and_then(|v| v.as_f64()).unwrap_or(1.0);
                    self.camera.bump_by(force.clamp(0.0, 10.0) as f32);
                }
                "SetCameraBop" => self.bop = CameraBop::from_event(&ev.value),
                "SetHealthIcon" => {
                    if let Some((side, id)) = icon_event(&ev.value) {
                        self.set_icon(side, id);
                    }
                }
                _ => {
                    self.suffix_event(&ev.value);
                    if ev.kind.to_lowercase().contains("bop") {
                        self.bop_event(&ev.value);
                    }
                    self.follow_event(chart, ev);
                    if ev.value.get("value1").is_some() {
                        let (v1, v2) = crate::lua_runtime::event_values(ev);
                        self.psych_event(&ev.kind, &v1, &v2);
                    }
                }
            }
        }
    }

    /// Evento de sufixo de animação, reconhecido pelos campos (cada mod dá um nome ao dele):
    /// `{target: bf|dad|gf, suffix, onIdle, onSing}`.
    fn suffix_event(&mut self, v: &serde_json::Value) {
        let text = |k: &str| v.get(k).and_then(|v| v.as_str());
        let flag = |k: &str| v.get(k).and_then(|v| v.as_bool());
        let (Some(target), Some(suffix)) = (text("target"), text("suffix")) else { return };
        if flag("onIdle").is_none() && flag("onSing").is_none() {
            return;
        }
        if let Some(c) = self.target_mut(target) {
            c.set_suffix(suffix, flag("onIdle").unwrap_or(false), flag("onSing").unwrap_or(true));
        }
    }

    fn target_mut(&mut self, target: &str) -> Option<&mut Character> {
        match target {
            "bf" | "boyfriend" | "player" => Some(&mut self.boyfriend),
            "dad" | "opponent" => Some(&mut self.opponent),
            "gf" | "girlfriend" => self.girlfriend.as_mut(),
            _ => None,
        }
    }

    /// `PlayAnimation`: `{anim, target: bf|dad|gf}`.
    fn play_anim_event(&mut self, value: &serde_json::Value) {
        let anim = value.get("anim").and_then(|v| v.as_str()).unwrap_or_default();
        let target = value.get("target").and_then(|v| v.as_str()).unwrap_or("bf");
        if let Some(c) = self.target_mut(target) {
            c.special(anim);
        }
    }

    /// Aplica o que os scripts Lua pediram. `triggerEvent` pode gerar mais
    /// ações; no máximo 8 rodadas por frame.
    fn apply_lua(&mut self) {
        for _ in 0..8 {
            let acts = self.lua.take_actions();
            if acts.is_empty() {
                return;
            }
            for a in acts {
                match a {
                    LuaAction::CharAnim { target, anim, force } => {
                        let who = match target {
                            Who::Boyfriend => Some(&mut self.boyfriend),
                            Who::Opponent => Some(&mut self.opponent),
                            Who::Girlfriend => self.girlfriend.as_mut(),
                        };
                        if let Some(c) = who {
                            if force {
                                c.special(&anim);
                            } else {
                                c.special_soft(&anim);
                            }
                        }
                    }
                    LuaAction::Sound(name) => match crate::assets::find_sound(&name) {
                        Some(p) => self.pending_sounds.push(p),
                        None => eprintln!("[lua] som {name} não encontrado"),
                    },
                    LuaAction::Health(h) => self.asked_health = Some(h),
                    LuaAction::Event { name, v1, v2 } => {
                        self.psych_event(&name, &v1, &v2);
                        for ev in chart::psych_event(0.0, &name, v1.clone(), v2.clone()) {
                            if ev.kind == "PlayAnimation" {
                                self.play_anim_event(&ev.value);
                            }
                            self.suffix_event(&ev.value);
                        }
                        self.lua.on_event(&name, &v1, &v2);
                    }
                }
            }
        }
    }

    /// `ZoomCamera`: `{zoom, duration (steps), ease, easeDir, mode: "direct"|"stage"}`.
    fn start_zoom(&mut self, chart: &Chart, time_ms: f64, v: &serde_json::Value) {
        let num = |k: &str| v.get(k).and_then(serde_json::Value::as_f64);
        let Some(zoom) = num("zoom").or_else(|| v.as_f64()) else { return };
        let mode = v.get("mode").and_then(|m| m.as_str()).unwrap_or("direct");
        let target = if mode == "stage" { zoom as f32 * self.stage.data.default_zoom } else { zoom as f32 };
        let target = if v.get("times").and_then(|t| t.as_bool()) == Some(true) { (target * self.camera.default_zoom).clamp(0.05, 20.0) } else { target };
        let step_ms = Conductor::new(chart).crochet_at(time_ms) / 4.0;
        let duration_ms = num("duration").unwrap_or(4.0) * step_ms;
        let ease = Ease::parse(
            v.get("ease").and_then(|e| e.as_str()).unwrap_or("linear"),
            v.get("easeDir").and_then(|e| e.as_str()).unwrap_or(""),
        );
        if duration_ms <= 0.0 || v.get("ease").and_then(|e| e.as_str()) == Some("INSTANT") {
            self.camera.default_zoom = target;
            self.zoom_tween = None;
        } else {
            self.zoom_tween = Some(ZoomTween { from: self.camera.default_zoom, to: target, start_ms: time_ms, duration_ms, ease });
        }
    }

    fn apply_script(&mut self, actions: &mut Vec<ScriptAction>) {
        for a in actions.drain(..) {
            match a {
                ScriptAction::LayerAnim { layer, anim } => {
                    self.stage.play_layer_anim(layer, anim);
                }
                ScriptAction::LayerX { layer, x } => self.stage.set_layer_x(layer, x),
                ScriptAction::LayerPlace { layer, pos, angle } => self.stage.set_layer_place(layer, pos, angle),
                ScriptAction::LayerAlpha { layer, alpha } => self.stage.set_layer_alpha(layer, alpha),
                ScriptAction::CharTint { target, rgb } => {
                    let who = match target {
                        Who::Boyfriend => Some(&mut self.boyfriend),
                        Who::Opponent => Some(&mut self.opponent),
                        Who::Girlfriend => self.girlfriend.as_mut(),
                    };
                    if let Some(c) = who {
                        c.set_tint(rgb);
                    }
                }
                ScriptAction::LayerTint { layer, rgb, alpha } => {
                    self.stage.set_layer_tint(layer, Color::new(rgb[0], rgb[1], rgb[2], alpha))
                }
                // Valores de montagem: o `StageLook` já os aplicou na carga do cenário.
                ScriptAction::CameraZoom(_) | ScriptAction::HideGirlfriend(_) | ScriptAction::CameraOffset { .. } | ScriptAction::NoOp => {}
                ScriptAction::CharLight(light) => self.characters_mut().for_each(|c| c.light = light),
                ScriptAction::Sound(rel) => {
                    match find_stage_asset(&rel, self.stage.data.directory.as_deref()) {
                        Some(p) => self.pending_sounds.push(p),
                        None => eprintln!("[stage] som {rel} não encontrado"),
                    }
                }
                ScriptAction::CharAnim { target, anim, force } => {
                    let who = match target {
                        Who::Boyfriend => Some(&mut self.boyfriend),
                        Who::Opponent => Some(&mut self.opponent),
                        Who::Girlfriend => self.girlfriend.as_mut(),
                    };
                    if let Some(c) = who {
                        // A Nene dá outros nomes ao cabelo no vento do trem.
                        let anim = match anim {
                            "hairBlow" if !c.has_anim(anim) => "hairBlowNormal",
                            "hairFall" if !c.has_anim(anim) => "hairFallNormal",
                            _ => anim,
                        };
                        if force {
                            c.special(anim);
                        } else {
                            c.special_soft(anim);
                        }
                    }
                }
            }
        }
    }

    /// Sons pedidos desde a última chamada (o laço principal toca).
    pub fn take_sounds(&mut self) -> Vec<std::path::PathBuf> {
        std::mem::take(&mut self.pending_sounds)
    }

    /// Como [`take_sounds`](Self::take_sounds), movendo os sons para `out` (os dois `Vec` mantêm a capacidade).
    pub fn drain_sounds_into(&mut self, out: &mut Vec<std::path::PathBuf>) {
        out.append(&mut self.pending_sounds);
    }

    /// Seção ativa diz quem a câmera foca (`mustHitSection`).
    pub fn section_focus(chart: &Chart, song_ms: f64) -> Focus {
        let sec = chart.sections.iter().rev().find(|s| s.start_ms <= song_ms).or(chart.sections.first());
        match sec {
            Some(s) if s.must_hit => Focus::Player,
            _ => Focus::Opponent,
        }
    }

    pub fn update(
        &mut self,
        dt: f32,
        song_ms: f64,
        conductor: &Conductor,
        chart: &Chart,
        player_holding: bool,
        opponent_holding: bool,
    ) {
        let crochet = conductor.crochet_at(song_ms.max(0.0));
        let beat = if song_ms < 0.0 { (song_ms / crochet).floor() as i64 } else { conductor.beat_at(song_ms).floor() as i64 };
        if self.last_beat != Some(beat) {
            self.last_beat = Some(beat);
            for c in self.characters_mut() {
                c.on_beat(beat);
            }
            if song_ms >= 0.0 {
                let mut acts = self.script.on_beat(beat);
                self.apply_script(&mut acts);
                self.lua.on_beat(beat);
                if let Some(r) = &mut self.prop_rain {
                    r.on_beat(beat);
                }
            }
            if song_ms >= 0.0 {
                self.icons.bump();
            }
        }

        let step = if song_ms < 0.0 { song_ms / (crochet / 4.0) } else { conductor.step_at(song_ms) }.floor() as i64;
        if self.dance_step != Some(step) {
            self.dance_step = Some(step);
            self.stage.on_step(step);
            for c in self.characters_mut() {
                c.on_step(step);
            }
        }
        let new_step = song_ms >= 0.0 && self.last_step != Some(step);
        if new_step {
            self.last_step = Some(step);
            self.lua.on_step(step);
        }
        // O tempo dos efeitos é o da música: pausada, eles param.
        let passed = ((song_ms - self.song_ms) / 1000.0).clamp(0.0, 0.25) as f32;
        self.stage.calm = self.script.calm;
        for (time, pace) in self.fx_time.iter_mut().zip(&self.fx_pace) {
            for ((t, p), fx) in time.iter_mut().zip(pace).zip(ScreenFx::ALL) {
                *t = if fx.on_the_clock() { p.base + (song_ms / 1000.0) as f32 * p.speed } else { *t + passed * p.speed };
            }
        }
        self.song_ms = song_ms;
        self.follow_cues(song_ms);
        self.drift = std::array::from_fn(|who| self.moved[who] + vec2(0.0, self.hops[who]) + self.sways[who].map_or(Vec2::ZERO, |s| s.at(song_ms).into()));
        self.lua.on_update(dt, song_ms);
        self.run_events(chart, song_ms);
        // Depois dos eventos: um `SetCameraBop` no próprio step já vale.
        if new_step && self.camera_bumps && self.bop.hits(step) {
            self.camera.bump_by(self.bop.intensity);
        }
        self.apply_lua();
        let who = match self.focus {
            Focus::Player => PLAYER,
            Focus::Opponent => OPPONENT,
            Focus::Girlfriend => GIRLFRIEND,
        };
        if let Some(z) = self.focus_zoom[who].filter(|_| self.zoom_tween.is_none()) {
            self.camera.default_zoom = z;
        }
        if let Some(z) = self.zoom_tween {
            let k = ((song_ms - z.start_ms) / z.duration_ms) as f32;
            self.camera.default_zoom = z.from + (z.to - z.from) * z.ease.apply(k);
            if k >= 1.0 {
                self.zoom_tween = None;
            }
        }
        let mut acts = std::mem::take(&mut self.script_actions);
        self.script.update_into(dt, crochet, &mut acts);
        self.apply_script(&mut acts);
        self.script_actions = acts;
        if let Some(c) = &mut self.cans {
            c.update(dt);
            self.stage.light = c.shade();
        }
        if let Some(r) = &mut self.prop_rain {
            r.update(dt);
        }
        self.stage.set_song_ms(song_ms);
        self.stage.update(dt);
        self.guests.step(dt, song_ms, &mut self.stage);
        self.update_fx(dt, song_ms, crochet, true);
        let length = chart.notes.last().map_or(0.0, |n| n.end_ms());
        self.progress = if length > 0.0 { (song_ms / length).clamp(0.0, 1.0) as f32 } else { 0.0 };
        (self.focus, self.camera.target) = self.camera_target_at(chart, song_ms);
        if let Some(p) = self.encounter.as_ref().and_then(Encounter::camera) {
            self.camera.target = p;
        }
        if let Some(gf) = self.girlfriend.as_mut()
            && self.focus != Focus::Girlfriend
        {
            gf.look_support(self.focus == Focus::Player);
        }

        let step = crochet / 4.0;
        if let Some(gf) = self.girlfriend.as_mut() {
            gf.update(dt, step, false);
        }
        self.opponent.update(dt, step, opponent_holding);
        self.boyfriend.update(dt, step, player_holding);
        self.follow_parts();
        self.camera.target += self.look_by;
        self.camera.update(dt);
        self.follow_glide(song_ms);
        self.icons.update(dt);
    }

    /// Os props que são parte de um personagem e o personagem, um no lugar do outro.
    fn follow_parts(&mut self) {
        for who in [PLAYER, OPPONENT, GIRLFRIEND] {
            let lead = self.stage.lead_of(who);
            let drift = self.drift[who];
            let Some(c) = self.character_mut(who) else { continue };
            let idle = c.current_anim() == "idle";
            let mut sway = [0.0; 3];
            if let Some((frame, sing)) = lead {
                if idle {
                    c.show_idle_frame(frame);
                } else {
                    sway = sing;
                }
            }
            let host = crate::stage::Host { pos: c.pos + drift + vec2(sway[0], sway[1]), alpha: c.alpha, tint: c.tint(), idle };
            self.stage.hosts[who] = host;
            self.drift[who] += vec2(sway[0], sway[1]);
            self.lead_angle[who] = sway[2];
        }
    }

    /// Algum sustain do oponente em andamento (mantém a pose dele).
    pub fn opponent_holding(gameplay: &Gameplay, song_ms: f64) -> bool {
        Self::holding(gameplay, Side::Opponent, song_ms)
    }

    /// Há um sustain do lado `side` passando agora?
    pub fn holding(gameplay: &Gameplay, side: Side, song_ms: f64) -> bool {
        gameplay.notes.iter().any(|n| {
            n.note.side == side
                && n.note.is_sustain()
                && n.note.time_ms <= song_ms
                && song_ms < n.note.end_ms()
                && n.state != NoteState::Missed
        })
    }

    /// Alguém em cena mostra o espectro da música?
    pub fn has_visualizer(&self) -> bool {
        self.girlfriend.as_ref().is_some_and(Character::has_visualizer)
    }

    /// Alturas do visualizador neste frame.
    pub fn set_visualizer(&mut self, levels: &crate::spectrum::Levels) {
        if let Some(gf) = self.girlfriend.as_mut() {
            gf.set_visualizer(levels);
        }
    }

    /// Ajuste de cor que um script põe só no HUD. Quem não tem um não mexe no que já houver.
    pub(crate) fn tint_hud(&mut self, adjust: Option<crate::color_adjust::ColorAdjust>) {
        if adjust.is_some() {
            self.hud_filter = adjust;
        }
    }

    /// Um script pôs a vida num valor (0 a 2).
    pub fn ask_health(&mut self, health: f64) {
        self.asked_health = Some(health).filter(|h| h.is_finite());
    }

    pub fn hud_zoom(&self) -> f32 {
        self.camera.hud_zoom
    }

    /// Um personagem no lugar dele: parallax e rotação do cenário.
    fn render_slot(&self, out: &mut RenderList, c: &Character, slot: &CharSlot, who: usize) {
        let start = out.len();
        let (angle, scroll) = (self.angles[who] + self.lead_angle[who], self.scrolls[who].unwrap_or(slot.scroll));
        let p = self.camera.parallax(c.pos + self.drift[who], scroll.into());
        c.render(out, p, 1.0);
        if let Some(fx) = self.char_fx[who].pack(self.song_ms, self.script.calm) {
            out.shade_since(start, fx);
        }
        out.rotate_since(start, (p + c.size() / 2.0).into(), (slot.angle + angle).to_radians());
    }

    /// Volta à câmera da tela e passa o filtro de cor do cenário sobre o mundo pronto.
    fn end_world(&self, out: &mut RenderList) {
        if let Some(c) = &self.cans {
            c.render_effects(out);
        }
        if let Some(r) = &self.prop_rain {
            r.render(out);
        }
        out.view(View::screen(out.logical()));
        if let Some((intensity, rain)) = self.script.rain(self.progress) {
            draw_rain(out, intensity, rain);
        }
        self.render_fade(out, 0);
        self.stage.render_screen_layers(out, &self.camera);
        self.guests.render_on_screen(out, &self.camera, false);
        if let Some(filter) = &self.stage.data.camera_filter {
            filter.draw_filter(out);
        }
        // Só com as luzes piscando ligadas, como nos mods.
        if let Some(e) = self.encounter.as_ref().filter(|_| !self.script.calm) {
            crate::color_adjust::draw_split(out, e.chroma(self.song_ms));
        }
        self.render_effects(out, Cover::World);
        if let Some(r) = &self.prop_rain {
            r.render_overlay(out);
        }
    }

    /// Os props até a altura `to`, a partir da camada `from.0`, com os que as teclas criaram no meio deles. Devolve de onde continuar.
    fn render_props(&self, out: &mut RenderList, from: (usize, Option<(i32, bool)>), to: (i32, bool)) -> (usize, Option<(i32, bool)>) {
        let mut next = from.0;
        for (z, s) in self.guests.world(from.1, to) {
            next = self.stage.render_layers_until(out, &self.camera, next, z);
            s.render_layers_until(out, &self.camera, 0, i32::MAX);
        }
        for show in [&self.show, &self.acts].into_iter().flatten() {
            for (z, i) in show.between(from.1, to) {
                next = self.stage.render_layers_until(out, &self.camera, next, z);
                show.draw_world(out, i, self);
            }
        }
        (self.stage.render_layers_until(out, &self.camera, next, to.0), Some(to))
    }

    /// O que fica entre as notas e a barra de vida.
    pub fn render_over_notes(&self, out: &mut RenderList) {
        self.stage.render_on_screen(out, &self.camera, true);
        self.guests.render_on_screen(out, &self.camera, true);
    }

    pub fn covers_notes(&self) -> bool {
        self.stage.covers_notes() || self.guests.covers_notes()
    }

    /// O que as teclas criaram nesta partida.
    pub fn guests(&self) -> &crate::stage_setup::guests::Guests {
        &self.guests
    }

    fn has_effects(&self, cover: Cover) -> bool {
        self.screen_fx[cover as usize].iter().any(|k| *k > 0.0)
    }

    /// Os efeitos que ficam entre o cenário e os personagens.
    fn render_behind(&self, out: &mut RenderList) {
        out.view(View::screen(out.logical()));
        self.render_effects(out, Cover::Behind);
        out.view(self.camera.view());
    }

    fn render_effects(&self, out: &mut RenderList, cover: Cover) {
        let c = cover as usize;
        for fx in FX_ORDER {
            // O preto e branco do HUD já foi posto em cada peça.
            if cover == Cover::Hud && fx == ScreenFx::Gray {
                continue;
            }
            // O que pulsa fica de fora com as luzes piscando desligadas.
            if !matches!(fx, ScreenFx::Split | ScreenFx::Blocks) || !self.script.calm {
                let i = fx as usize;
                let mut pace = self.fx_pace[c][i];
                if pace.area[2] > 0.0 {
                    // O pano não anda com a câmera, mas cresce com ela, em volta do meio da tela.
                    let ([x, y, w, h], z) = (pace.area, self.camera.zoom);
                    let [cx, cy] = [crate::render::VIRTUAL_W / 2.0, VIRTUAL_H / 2.0];
                    pace.area = [cx + (x - cx) * z, cy + (y - cy) * z, w * z, h * z];
                }
                fx.render_at(out, self.screen_fx[c][i], self.fx_time[c][i], pace);
            }
        }
    }

    /// Os efeitos que são só do HUD, que ocupa a lista daqui (`from`) até o fim. O HUD não tem uma imagem própria: eles valem nos
    /// retângulos em volta das peças dele, com o pedaço de cenário que estiver atrás. Preto e branco é exato, peça por peça.
    pub fn render_on_hud(&self, out: &mut RenderList, from: usize) {
        let fx = &self.screen_fx[Cover::Hud as usize];
        out.gray_since(from, fx[ScreenFx::Gray as usize]);
        let others = fx.iter().enumerate().any(|(i, k)| i != ScreenFx::Gray as usize && *k > 0.0);
        if !others && self.hud_filter.is_none() {
            return;
        }
        let (areas, n) = out.areas_since(from);
        out.view(View::screen(out.logical()));
        for a in &areas[..n] {
            out.clip(Some(*a));
            if let Some(f) = &self.hud_filter {
                f.draw_filter(out);
            }
            self.render_effects(out, Cover::Hud);
        }
        if n > 0 {
            out.clip(None);
        }
    }

    /// Os efeitos que cobrem também o HUD, com ele já desenhado. Sem nenhum ligado, a lista não muda.
    pub fn render_over_hud(&self, out: &mut RenderList) {
        if self.over_filter.is_none() && self.screen_fx[Cover::All as usize].iter().all(|k| *k <= 0.0) {
            return;
        }
        out.view(View::screen(out.logical()));
        if let Some(f) = &self.over_filter {
            f.draw_filter(out);
        }
        self.render_effects(out, Cover::All);
    }

    /// Os sprites que cobrem também o HUD, com ele já desenhado.
    pub fn render_top_layers(&self, out: &mut RenderList) {
        if self.stage.data.layers.iter().any(|l| l.over_hud) {
            out.view(View::screen(out.logical()));
            self.stage.render_over_hud(out, &self.camera);
        }
    }

    /// O `camera.fade` que cobre também o HUD: por cima dele, com a câmera da tela.
    pub fn render_screen_fade(&self, out: &mut RenderList) {
        self.render_fade(out, 1);
    }

    fn render_fade(&self, out: &mut RenderList, i: usize) {
        let ([r, g, b], k) = self.fades[i];
        out.fade(u32::from_be_bytes([r, g, b, (k.clamp(0.0, 1.0) * 255.0).round() as u8]));
    }

    /// Cenário + personagens com a câmera do mundo, no contrato. v0.8: props e personagens por `zIndex` (empate: props,
    /// GF, jogador, oponente, a ordem em que o PlayState os põe no cenário). Outros formatos: GF, oponente, BF entre as
    /// camadas de trás e as da frente.
    /// Termina devolvendo a câmera da tela à lista. Não aloca (lista já aquecida).
    pub fn render_world(&self, out: &mut RenderList) {
        if self.stage.data.setup.is_some() {
            // A câmera do V-Slice é preta onde o cenário não chega.
            out.view(View::screen(out.logical()));
            out.rect(0.0, 0.0, crate::render::VIRTUAL_W, VIRTUAL_H, 0x0000_00FF);
        }
        out.view(self.camera.view());
        if let Some(slots) = &self.stage.data.slots {
            let op_slot = if self.opponent_is_gf { &slots.girlfriend } else { &slots.opponent };
            let (mut bf_z, mut op_z) = (slots.boyfriend.z, op_slot.z);
            if self.fight.is_some() && (bf_z > op_z) != (self.front == Side::Player) {
                std::mem::swap(&mut bf_z, &mut op_z);
            }
            let mut order = [
                (self.girlfriend.as_ref(), &slots.girlfriend, slots.girlfriend.z, GIRLFRIEND),
                (Some(&self.boyfriend), &slots.boyfriend, bf_z, PLAYER),
                (Some(&self.opponent), op_slot, op_z, OPPONENT),
            ];
            order.sort_by_key(|o| o.2); // estável e, com 3 itens, sem alocar
            let mut next = (0, None);
            let mut behind = self.has_effects(Cover::Behind);
            for (c, slot, z, who) in order {
                let Some(c) = c else { continue };
                next = self.render_props(out, next, (z, false));
                if std::mem::take(&mut behind) {
                    self.render_behind(out);
                }
                let hidden = std::ptr::eq(c, &self.boyfriend) && self.cans.as_ref().is_some_and(|c| c.hides_player(HURT_SECS));
                if !hidden {
                    self.render_slot(out, c, slot, who);
                }
            }
            if let Some(c) = &self.cans {
                next = self.render_props(out, next, (c.z, false));
                c.render(out);
            }
            self.render_props(out, next, (i32::MAX, true));
            self.render_encounter(out);
            self.end_world(out);
            return;
        }
        self.stage.render_layers(out, &self.camera, false);
        if self.has_effects(Cover::Behind) {
            self.render_behind(out);
        }
        if let Some(gf) = &self.girlfriend {
            // FNF antigo: scroll 0.95 na GF; v0.8: o que o stage disser.
            let scroll = self.scrolls[GIRLFRIEND].unwrap_or(self.stage.data.girlfriend_scroll);
            gf.render(out, self.camera.parallax(gf.pos + self.drift[GIRLFRIEND], scroll.into()), 1.0);
        }
        for (c, who) in [(&self.opponent, OPPONENT), (&self.boyfriend, PLAYER)] {
            let at = c.pos + self.drift[who];
            c.render(out, self.scrolls[who].map_or(at, |s| self.camera.parallax(at, s.into())), 1.0);
        }
        self.stage.render_layers(out, &self.camera, true);
        self.render_encounter(out);
        self.end_world(out);
    }

    fn render_encounter(&self, out: &mut RenderList) {
        if let Some(e) = &self.encounter {
            e.render_world(out, self.song_ms, &self.encounter_cast(), self.script.calm);
        }
    }

    /// [`render_world`](Self::render_world) desenhado agora no macroquad (`gfx::mq::draw_now`), por cima do que
    /// já estiver na tela. Termina com a câmera virtual 1280×720 ativa.
    pub fn draw_world(&self) {
        crate::gfx::mq::draw_now(|out, _| self.render_world(out), |_, _| {});
    }
}

impl Target for PlayScene {
    fn start(&mut self, cue: &Cue) -> Option<[f32; 2]> {
        if self.guests.owns(&cue.change) {
            return None;
        }
        match &cue.change {
            Change::Zoom(_) => {
                self.zoom_tween = None;
                Some([self.camera.default_zoom, 0.0])
            }
            Change::Camera(p) => {
                let from = self.held_camera.unwrap_or(self.camera.pos);
                if p.is_none() || cue.seconds <= 0.0 {
                    self.held_camera = p.map(Vec2::from);
                    return None;
                }
                Some(from.into())
            }
            Change::Character(who, p) => {
                self.apply_placed(*who, p);
                Some(cue.from.unwrap_or(p.pos))
            }
            Change::Focus(..) => Some([0.0; 2]),
            Change::Fade { .. } => Some([0.0; 2]),
            Change::Move(who, ..) => self.moved.get(*who).map(|m| (*m).into()),
            Change::Hop(who, _) => self.hops.get(*who).map(|h| [*h, 0.0]),
            Change::Scroll(who, s) => {
                if let Some(slot) = self.scrolls.get_mut(*who) {
                    *slot = Some(*s);
                }
                None
            }
            Change::Health { by, floor } => {
                self.drains.push((*by, *floor));
                None
            }
            Change::Sound(name) => {
                match crate::assets::find_sound(name) {
                    Some(p) => self.pending_sounds.push(p),
                    None => crate::song::warn_once(format!("[codename] WARN falta=\"sounds/{name}.ogg\"")),
                }
                None
            }
            Change::Crowd(who, by) => {
                if let Some(c) = self.crowd.get_mut(*who) {
                    *c = Vec2::from(*by);
                }
                None
            }
            Change::CharScale(who, k) => {
                let who = *who;
                let first = self.sizes.get(who).copied().flatten();
                if let Some(c) = self.character_mut(who) {
                    let home = first.unwrap_or(c.data.scale);
                    c.rescale(home * k.clamp(0.01, 20.0));
                    self.sizes[who] = Some(home);
                }
                None
            }
            Change::Hud(_) => Some([self.hud_alpha, 0.0]),
            Change::ZoomBy(_) => Some([self.camera.by, 0.0]),
            Change::LookBy(_) => Some(self.look_by.into()),
            Change::Wear(who, id) => {
                self.change_character(*who, id);
                None
            }
            Change::Mute(who, on) => {
                if let Some(m) = self.muted.get_mut(*who) {
                    *m = *on;
                }
                None
            }
            Change::Icon(who, id) => {
                self.set_icon(if *who == PLAYER { Side::Player } else { Side::Opponent }, id);
                None
            }
            Change::HudAlpha(..) | Change::HudMove(..) | Change::HudSize(..) | Change::HudFlip(_) | Change::BarColors(_) | Change::Margin(_) | Change::MarginPulse(_) => self.hud_look.start(&cue.change),
            Change::CharAlpha(who, _) => self.character_mut(*who).map(|c| [c.alpha, 0.0]),
            Change::Screen(c, fx, _) => Some([self.screen_fx[*c as usize][*fx as usize], 0.0]),
            Change::ScreenPace(c, fx, _) => {
                self.fx_from[*c as usize][*fx as usize] = self.fx_pace[*c as usize][*fx as usize];
                Some([0.0; 2])
            }
            Change::CharFx(who, to) => self.char_fx.get(*who).map(|c| [c.start(to), 0.0]),
            Change::CharTint(who, _) => {
                self.tinted = true;
                self.character_mut(*who).map(|c| [crate::stage_setup::pack(c.tint().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)), 0.0])
            }
            Change::Sway(who, s) => {
                if let Some(slot) = self.sways.get_mut(*who) {
                    *slot = *s;
                }
                None
            }
            Change::Act(who, act) => {
                if let Some(c) = self.character_mut(*who) {
                    match act {
                        Act::Play(anim, true) => drop(c.special(anim)),
                        Act::Play(anim, false) => drop(c.special_soft(anim)),
                        Act::DanceEvery(beats) => c.dance_every = *beats,
                        Act::IdleSuffix(s) => c.set_idle_suffix(s),
                        Act::SingSuffix(s) => c.set_sing_suffix(s),
                        Act::Voice(v) => c.set_voice(Some(v)),
                    }
                }
                None
            }
            _ => self.stage.start(cue),
        }
    }

    fn set(&mut self, change: &Change, from: [f32; 2], k: f32) {
        match change {
            Change::Zoom(z) => {
                self.camera.default_zoom = mix(from[0], *z, k);
                let now = self.camera.default_zoom;
                self.focus_zoom.iter_mut().flatten().for_each(|f| *f = now);
            }
            Change::Focus(who, Aim::Zoom, z) => self.focus_zoom[*who] = Some(*z),
            Change::Focus(who, aim, v) => {
                let focus = [Focus::Player, Focus::Opponent, Focus::Girlfriend][*who];
                let mut p = self.camera_points[*who].unwrap_or_else(|| self.focus_point(focus));
                *if *aim == Aim::X { &mut p.x } else { &mut p.y } = *v;
                self.camera_points[*who] = Some(p);
            }
            // O lugar do JSON é o zero: quem entrar por uma troca de personagem herda o deslocamento.
            Change::Move(who, aim, v) => {
                let d = &self.stage.data;
                let home = match *who {
                    PLAYER => d.boyfriend,
                    OPPONENT if !self.opponent_is_gf => d.opponent,
                    _ => d.girlfriend,
                };
                match aim {
                    Aim::X => self.moved[*who].x = mix(from[0], v - home[0], k),
                    Aim::Y => self.moved[*who].y = mix(from[1], v - home[1], k),
                    Aim::Zoom => {}
                }
            }
            Change::Hop(who, dy) => self.hops[*who] = mix(from[0], *dy, k),
            Change::Hud(a) => self.hud_alpha = mix(from[0], *a, k),
            Change::ZoomBy(z) => self.camera.by = mix(from[0], *z, k),
            Change::LookBy(p) => self.look_by = vec2(mix(from[0], p[0], k), mix(from[1], p[1], k)),
            Change::HudAlpha(..) | Change::HudMove(..) | Change::HudSize(..) | Change::Margin(_) => self.hud_look.set(change, from, k),
            Change::CharAlpha(who, a) => {
                if let Some(c) = self.character_mut(*who) {
                    c.alpha = mix(from[0], *a, k);
                }
            }
            Change::ScreenPace(c, fx, to) => {
                let from = self.fx_from[*c as usize][*fx as usize];
                // Quem vem do nada não tem de onde andar.
                let k = if from == FxPace::default() || from.kind != to.kind { 1.0 } else { k };
                self.fx_pace[*c as usize][*fx as usize] = from.toward(**to, k);
            }
            Change::Screen(c, fx, v) => self.screen_fx[*c as usize][*fx as usize] = mix(from[0], *v, k),
            Change::CharFx(who, to) => {
                let now = self.song_ms;
                if let Some(c) = self.char_fx.get_mut(*who) {
                    c.set(SpriteFx { force: mix(from[0], to.force, k), ..*to }, now);
                }
            }
            Change::CharTint(who, to) => {
                let rgb = crate::stage_setup::mix_color(from[0], *to, k).map(|v| f32::from(v) / 255.0);
                if let Some(c) = self.character_mut(*who) {
                    c.set_tint(rgb);
                }
            }
            Change::Camera(Some(p)) => {
                let at = vec2(mix(from[0], p[0], k), mix(from[1], p[1], k));
                // O tween já é o movimento: a câmera não o persegue.
                (self.held_camera, self.camera.pos, self.camera.target) = (Some(at), at, at);
            }
            Change::Character(who, p) => {
                if let Some(c) = self.character_mut(*who) {
                    c.pos = vec2(mix(from[0], p.pos[0], k), mix(from[1], p.pos[1], k));
                }
            }
            Change::Fade { screen, color, clears } => {
                let shade = if *clears { 1.0 - k } else { k };
                self.fades[usize::from(*screen)] = (*color, shade);
            }
            _ => self.stage.set(change, from, k),
        }
    }
}

/// Em que ordem os efeitos de tela entram: os que torcem a imagem antes dos que a tingem, e a neve por cima de tudo.
const FX_ORDER: [ScreenFx; ScreenFx::COUNT] = [
    ScreenFx::Fireflies, ScreenFx::Blur, ScreenFx::Heat, ScreenFx::Wave, ScreenFx::Blocks, ScreenFx::Gray, ScreenFx::Green, ScreenFx::Lines, ScreenFx::Vignette, ScreenFx::Split,
    ScreenFx::Snow, ScreenFx::Pixels,
];

/// Personagens a mais que uma música pode carregar.
const MAX_SPARE: usize = 24;
/// Memória de vídeo das folhas que só os scripts pedem: há mods com folhas de 256 MB cada.
const MAX_SPARE_BYTES: f32 = 1536.0 * 1024.0 * 1024.0;
/// Origem de uma troca que está no próprio chart.
const OF_CHART: &str = "chart";
pub(crate) const CHANGE_CHARACTER: &str = "Change Character";

/// De quem a Psych fala num evento: nome ou número (0 = jogador, 1 = oponente, 2 = GF).
pub(crate) fn psych_who(s: &str) -> usize {
    match s.trim().to_lowercase().as_str() {
        "gf" | "girlfriend" | "2" => GIRLFRIEND,
        "dad" | "opponent" | "1" => OPPONENT,
        _ => PLAYER,
    }
}

/// Stage v0.8 dá a posição dos pés; personagens antigos (Psych) num stage v0.8 ficam com os pés lá também, e vice-versa.
fn place_on_stage(c: &mut Character, at: [f32; 2], feet: bool) {
    let p = Vec2::from(at);
    if feet && !c.data.vslice {
        let size = c.size();
        c.put(p - vec2(size.x / 2.0, size.y));
    } else if !feet && c.data.vslice {
        c.put(p + vec2(0.0, 350.0) * (c.is_player as i32 as f32));
    } else {
        c.place(p);
    }
}

/// `SetHealthIcon`: `{char: 0 = jogador | 1 = oponente, id}`.
fn icon_event(v: &serde_json::Value) -> Option<(Side, &str)> {
    let side = if v.get("char").and_then(|c| c.as_i64()).unwrap_or(0) == 0 { Side::Player } else { Side::Opponent };
    Some((side, v.get("id")?.as_str().filter(|i| crate::script_entry::safe_name(i))?))
}

/// Chuva sobre o mundo pronto, na câmera da tela: riscos cuja posição sai só do índice e do relógio. Três distâncias, as de
/// perto maiores e mais rápidas. Não aloca.
fn draw_rain(out: &mut RenderList, intensity: f32, rain: &Rain) {
    const SLANT: f32 = 0.12;
    /// Fração de `n` vezes um número irracional: espalha sem repetir.
    fn spread(n: u32, k: f32) -> f32 {
        (n as f32 * k).fract()
    }
    let [w, h] = out.logical();
    let drops = (intensity.sqrt() * 260.0).min(260.0) as u32;
    let [r, g, b] = rain.color;
    for i in 0..drops {
        let near = (1 + i % 3) as f32 / 3.0;
        let len = 34.0 + 70.0 * near;
        let fall = spread(i, 0.754_877_7) + rain.time * (0.9 + 1.5 * near);
        // Cada volta cai em outra coluna.
        let x = spread(i.wrapping_mul(7) + (fall as u32 % 512).wrapping_mul(31), 0.569_840_3) * (w + 200.0) - 40.0;
        let y = fall.fract() * (h + len) - len;
        let color = color_u32(Color::new(r, g, b, 0.10 + 0.22 * near));
        out.line([x, y], [x - len * SLANT, y + len], 1.0 + 1.2 * near, color);
    }
}

impl Drop for PlayScene {
    /// Só para a cena de [`PlayScene::load`]: devolve stage e personagens ao painter global do macroquad.
    fn drop(&mut self) {
        if self.global_textures {
            let _ = crate::gfx::mq::with_global(|p| self.release_world(p));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chart::Direction;
    use crate::rhythm::Judgement;

    fn chart(json_extra: &str) -> Chart {
        let json = format!(
            r#"{{"song":{{"song":"T","bpm":120,"speed":1{json_extra},"notes":[
                {{"lengthInSteps":16,"mustHitSection":false,"sectionNotes":[[0,1,0]]}},
                {{"lengthInSteps":16,"mustHitSection":true,"sectionNotes":[[2000,5,0]]}}]}}}}"#
        );
        Chart::from_json_str(&json).unwrap()
    }

    #[test]
    fn defaults_and_positions() {
        let c = chart("");
        assert_eq!(scene_names(&c), ("bf".into(), "dad".into(), "gf".into(), "stage".into()));
        let s = PlayScene::placeholder(&c);
        assert_eq!(s.boyfriend.pos, vec2(770.0, 450.0)); // 100 + position 350
        assert_eq!(s.opponent.pos, vec2(100.0, 100.0));
        assert_eq!(s.girlfriend.as_ref().unwrap().pos, vec2(400.0, 130.0));
        assert!(s.boyfriend.is_player && !s.opponent.is_player);
        assert_eq!((s.icons.player.id.as_str(), s.icons.opponent.id.as_str()), ("bf", "dad"));
    }

    #[test]
    fn gf_as_opponent_replaces_girlfriend() {
        let s = PlayScene::placeholder(&chart(r#","player2":"gf""#));
        assert!(s.girlfriend.is_none());
        assert_eq!(s.opponent.pos, vec2(400.0, 130.0));
    }

    /// A.G.O.T.I (V-Slice) não declara `girlfriend`: o mod põe a dele no cenário, e a padrão aparecia junto.
    #[test]
    fn vslice_song_without_girlfriend_has_none() {
        let song = |gf: &str| {
            let meta = format!(
                r#"{{"songName": "T", "timeChanges": [{{"t": 0, "bpm": 100}}],
                "playData": {{"characters": {{"player": "bf"{gf}, "opponent": "dad"}}, "stage": "mainStage"}}}}"#
            );
            let chart = r#"{"scrollSpeed": {"normal": 1}, "notes": {"normal": [{"t": 0, "d": 6}]},
                "events": [{"t": 0, "e": "FocusCamera", "v": 2}, {"t": 500, "e": "PlayAnimation", "v": {"anim": "cheer", "target": "gf"}}]}"#;
            Chart::from_vslice(chart, &meta, None).unwrap()
        };
        for none in ["", r#", "girlfriend": """#, r#", "girlfriend": null"#] {
            let c = song(none);
            let mut s = PlayScene::placeholder(&c);
            assert!(!c.has_girlfriend() && s.girlfriend.is_none(), "{none}");
            let conductor = Conductor::new(&c);
            for t in [100.0, 600.0, 1200.0] {
                s.update(0.016, t, &conductor, &c, false, false);
            }
        }
        let c = song(r#", "girlfriend": "gf""#);
        assert!(c.has_girlfriend() && PlayScene::placeholder(&c).girlfriend.is_some());
        // Na Psych, sem `gfVersion` vale a padrão.
        assert!(PlayScene::placeholder(&chart("")).girlfriend.is_some() && PlayScene::placeholder(&chart(r#","gfVersion":"""#)).girlfriend.is_some());
    }

    #[test]
    fn events_drive_animations() {
        let mut s = PlayScene::placeholder(&chart(""));
        s.on_event(&GameEvent::OpponentHit { direction: Direction::Up });
        assert_eq!(s.opponent.current_anim(), "singUP");
        for _ in 0..6 {
            s.on_event(&GameEvent::PlayerHit { direction: Direction::Left, judgement: Judgement::Sick, diff_ms: 0.0 });
        }
        assert_eq!(s.boyfriend.current_anim(), "singLEFT");
        s.on_event(&GameEvent::PlayerMiss { direction: Direction::Right });
        assert_eq!(s.boyfriend.current_anim(), "singRIGHTmiss");
        assert_eq!(s.girlfriend.as_ref().unwrap().current_anim(), "sad");
    }

    #[test]
    fn camera_follows_must_hit_and_bumps() {
        let c = chart("");
        let mut s = PlayScene::placeholder(&c);
        let conductor = Conductor::new(&c);
        let start_zoom = s.camera.zoom;
        s.update(1.0 / 60.0, 0.0, &conductor, &c, false, false);
        assert_eq!(s.focus, Focus::Opponent);
        assert!(s.camera.zoom > start_zoom); // beat 0 = bump
        s.update(1.0 / 60.0, 2100.0, &conductor, &c, false, false);
        assert_eq!(s.focus, Focus::Player);
        assert_eq!(s.camera.target, s.focus_point(Focus::Player));
        s.reset();
        assert_eq!(s.camera.zoom, s.camera.default_zoom);
    }

    #[test]
    fn ease_curves() {
        assert_eq!(Ease::parse("quart", "Out"), Ease::Power(4, EaseDir::Out));
        assert_eq!(Ease::parse("sineInOut", ""), Ease::Sine(EaseDir::InOut));
        assert_eq!(Ease::parse("linear", ""), Ease::Linear);
        for e in [Ease::Linear, Ease::Power(4, EaseDir::Out), Ease::Sine(EaseDir::InOut), Ease::Expo(EaseDir::In), Ease::Circ(EaseDir::Out), Ease::Back(EaseDir::In), Ease::Elastic(EaseDir::Out)] {
            assert!(e.apply(0.0).abs() < 1e-3 && (e.apply(1.0) - 1.0).abs() < 1e-3);
        }
        assert!(Ease::Power(4, EaseDir::Out).apply(0.5) > 0.9);
    }

    #[test]
    fn zoom_camera_event_and_stage_script() {
        let meta = r#"{"songName": "T", "timeChanges": [{"t": 0, "bpm": 150}],
            "playData": {"characters": {"player": "bf", "girlfriend": "gf", "opponent": "pico"}, "stage": "phillyTrain"}}"#;
        let chart_json = r#"{"scrollSpeed": {"normal": 1}, "notes": {"normal": [{"t": 0, "d": 6}]},
            "events": [{"t": 1000, "e": "ZoomCamera", "v": {"duration": 16, "ease": "quart", "easeDir": "Out", "mode": "direct", "zoom": 1.5}}]}"#;
        let c = Chart::from_vslice(chart_json, meta, None).unwrap();
        let mut s = PlayScene::placeholder(&c);
        assert!(matches!(s.script.behavior, crate::stage_script::Behavior::PhillyTrain(_)));
        let conductor = Conductor::new(&c);
        s.update(0.016, 900.0, &conductor, &c, false, false);
        let before = s.camera.default_zoom;
        s.update(0.016, 1000.0, &conductor, &c, false, false);
        assert!(s.zoom_tween.is_some());
        // 16 steps a 150 BPM = 1600 ms.
        s.update(0.016, 2700.0, &conductor, &c, false, false);
        assert!(s.zoom_tween.is_none());
        assert!((s.camera.default_zoom - 1.5).abs() < 1e-3);
        assert_ne!(before, 1.5);
        // O script não quebra sem props carregados e não pede sons inexistentes.
        for b in 0..200 {
            s.update(0.25, 3000.0 + b as f64 * 400.0, &conductor, &c, false, false);
        }
        let _ = s.take_sounds();
    }

    #[test]
    fn vslice_events_focus_and_play_animation() {
        let meta = r#"{"songName": "T", "timeChanges": [{"t": 0, "bpm": 100}],
            "playData": {"characters": {"player": "bf", "girlfriend": "gf", "opponent": "dad"}, "stage": "mainStage"}}"#;
        let chart_json = r#"{"scrollSpeed": {"normal": 1}, "notes": {"normal": [{"t": 0, "d": 6}]},
            "events": [{"t": 0, "e": "FocusCamera", "v": 1}, {"t": 1000, "e": "FocusCamera", "v": {"char": 2}},
                       {"t": 1500, "e": "PlayAnimation", "v": {"anim": "hey", "target": "bf", "force": true}}]}"#;
        let c = Chart::from_vslice(chart_json, meta, None).unwrap();
        assert_eq!(scene_names(&c).3, "mainStage");
        let mut s = PlayScene::placeholder(&c);
        let conductor = Conductor::new(&c);
        s.update(0.016, 100.0, &conductor, &c, false, false);
        assert_eq!(s.focus, Focus::Opponent);
        s.update(0.016, 1100.0, &conductor, &c, false, false);
        assert_eq!(s.focus, Focus::Girlfriend);
        s.update(0.016, 1600.0, &conductor, &c, false, false);
        assert_eq!(s.boyfriend.current_anim(), "hey");
    }

    #[test]
    fn camera_bop_event_sets_rate_and_strength() {
        let bop = |j: &str| CameraBop::from_event(&serde_json::from_str(j).unwrap());
        assert_eq!(bop("{}"), CameraBop::default());
        let b = bop(r#"{"rate": 2, "offset": 1, "intensity": 1.8}"#);
        let hits: Vec<i64> = (0..32).filter(|s| b.hits(*s)).collect();
        assert_eq!((hits, b.intensity), (vec![4, 12, 20, 28], 1.8));
        assert!((0..32).all(|s| !bop(r#"{"rate": 0}"#).hits(s) && !bop(r#"{"rate": 1, "intensity": 0}"#).hits(s)));
    }

    #[test]
    fn suffix_event_changes_dance_and_poses_until_the_restart() {
        let mut data = CharacterData::builtin("dad").unwrap();
        for a in ["danceLeft", "danceRight", "danceLeft-alt", "danceRight-alt", "singUP-alt"] {
            data.animations.push(crate::character::AnimDef { anim: a.into(), ..data.animations[0].clone() });
        }
        let mut s = PlayScene::placeholder(&chart(""));
        s.opponent = Character::placeholder("x", data, false);
        s.suffix_event(&serde_json::json!({"target": "dad", "suffix": "-alt", "onIdle": true, "onSing": true}));
        s.opponent.dance();
        assert!(s.opponent.current_anim().ends_with("-alt"));
        s.on_event(&GameEvent::OpponentHit { direction: Direction::Up });
        assert_eq!(s.opponent.current_anim(), "singUP-alt");
        s.on_event(&GameEvent::OpponentHit { direction: Direction::Left });
        assert_eq!(s.opponent.current_anim(), "singLEFT", "sem a versão com sufixo, a comum");
        s.reset();
        assert!(!s.opponent.current_anim().contains("alt"));
        s.suffix_event(&serde_json::json!({"target": "dad", "suffix": "-alt"}));
        s.opponent.dance();
        assert!(!s.opponent.current_anim().contains("alt"), "outro evento com campos parecidos");
    }

    /// O que o cenário mostra: por camada, lugar, opacidade, animação e quadro; mais a câmera e o zoom.
    fn look(s: &PlayScene) -> (Vec<([f32; 2], f32, Option<(String, usize)>)>, Option<Vec2>, f32) {
        let layer = |i: usize| (s.stage.layer_now(i), s.stage.layer_frame(i).map(|(a, f)| (a.to_owned(), f)));
        let layers = (0..s.stage.data.layers.len()).map(layer).map(|((p, a), f)| (p, a, f)).collect();
        (layers, s.held_camera, s.camera.default_zoom)
    }

    /// Anda a música de `from` a `to` em quadros de `dt` segundos, na velocidade `rate`.
    fn walk(s: &mut PlayScene, chart: &Chart, from: f64, to: f64, dt: f64, rate: f64) {
        let conductor = Conductor::new(chart);
        let mut t = from;
        while t < to {
            t = (t + dt * 1000.0 * rate).min(to);
            s.update(dt as f32, t, &conductor, chart, false, false);
        }
    }

    fn tunnel_scene() -> PlayScene {
        let setup = crate::stage_setup::tests::tunnel();
        let ch = |n: &str, p: bool| Character::placeholder(n, CharacterData::generic(n), p);
        PlayScene::assemble(Stage::of_setup(setup, 12), ch("bf", true), ch("gf", false), ch("gelado", false))
    }

    /// O corredor de Nightmare-Run ficava parado no primeiro trecho.
    #[test]
    fn a_scripted_background_follows_the_song_and_nothing_else() {
        let c = chart("");
        let mut smooth = tunnel_scene();
        let start = look(&smooth);
        let (mut slow, mut fast, mut seen) = (tunnel_scene(), tunnel_scene(), std::collections::HashSet::new());
        let mut from = -2400.0;
        for to in [-1900.0, -10.0, 730.0, 3333.0, 6100.0, 6700.0, 8123.0, 12_345.0, 30_010.0, 59_000.0] {
            walk(&mut smooth, &c, from, to, 1.0 / 144.0, 1.0);
            // Quadros longos, e uma música uma vez e meia mais rápida.
            walk(&mut slow, &c, from, to, 0.21, 1.0);
            walk(&mut fast, &c, from, to, 1.0 / 60.0, 1.5);
            let now = look(&smooth);
            assert_eq!(now, look(&slow), "{to} ms: depende do tamanho do quadro");
            assert_eq!(now, look(&fast), "{to} ms: depende da velocidade da música");
            let lit: Vec<usize> = (0..3).filter(|i| now.0[*i].1 > 0.0).collect();
            assert_eq!(lit.len(), 1, "{to} ms: um trecho por vez");
            seen.insert((lit[0], now.0[lit[0]].2.clone()));
            from = to;
        }
        assert!(seen.len() > 6, "o corredor não anda: {seen:?}");
        assert_eq!(smooth.held_camera, Some(vec2(500.0, 400.0)));
        // O reinício volta tudo ao começo e a segunda vez é igual à primeira.
        let end = look(&smooth);
        smooth.reset();
        assert_eq!(look(&smooth), start);
        walk(&mut smooth, &c, -2400.0, 59_000.0, 1.0 / 60.0, 1.0);
        assert_eq!(look(&smooth), end);
    }

    /// Pausar é não andar a música: o cenário fica onde está.
    #[test]
    fn a_scripted_background_waits_while_the_song_waits() {
        let c = chart("");
        let mut s = tunnel_scene();
        walk(&mut s, &c, -2400.0, 7000.0, 1.0 / 60.0, 1.0);
        let now = look(&s);
        for _ in 0..200 {
            s.update(1.0 / 60.0, 7000.0, &Conductor::new(&c), &c, false, false);
        }
        assert_eq!(look(&s), now);
    }

    /// A transformação de Freaky-Machine: a função que o `camera.fade` chama ao terminar não rodava.
    #[test]
    fn a_fade_covers_the_screen_and_changes_the_opponent_behind_it() {
        let c = chart("");
        let scene = || {
            let ch = |n: &str, p: bool| Character::placeholder(n, CharacterData::generic(n), p);
            PlayScene::assemble(Stage::of_setup(crate::stage_setup::tests::changing(), 6), ch("bf", true), ch("gf", false), ch("gelado", false))
        };
        for (dt, rate) in [(1.0 / 144.0, 1.0), (0.3, 1.0), (1.0 / 60.0, 1.5)] {
            let mut s = scene();
            let y = s.opponent.pos.y;
            let covers = |s: &PlayScene| {
                let mut out = RenderList::default();
                s.render_screen_fade(&mut out);
                out.cmds().iter().find_map(|c| if let crate::gfx::RenderCmd::Fade { color } = c { Some(*color) } else { None })
            };
            for round in 0..2 {
                walk(&mut s, &c, -2400.0, 6900.0, dt, rate);
                assert_eq!((covers(&s), s.opponent.dance_every), (None, 0), "parado na pose até a troca");
                walk(&mut s, &c, 6900.0, 7500.0, dt, rate);
                assert_eq!((covers(&s), s.opponent.pos.y), (Some(0x1020_3080), y), "a meio do fade nada mudou ainda");
                if round == 1 {
                    break;
                }
                walk(&mut s, &c, 7500.0, 8000.0, dt, rate);
                assert_eq!((covers(&s), s.opponent.pos.y, s.opponent.dance_every), (Some(0x1020_30FF), y - 250.0, 1));
                walk(&mut s, &c, 8000.0, 11_900.0, dt, rate);
                assert_eq!(covers(&s), Some(0x1020_30FF), "fica preta até clarear");
                walk(&mut s, &c, 11_900.0, 12_000.0, dt, rate);
                assert_eq!((covers(&s), s.opponent.pos.y), (None, y - 250.0));
                s.reset();
                assert_eq!((covers(&s), s.opponent.pos.y, s.fades), (None, y, Default::default()));
            }
            // Reinício no meio do fade: a função dele não fica pendurada.
            s.reset();
            assert_eq!((covers(&s), s.opponent.pos.y), (None, y));
            assert_eq!(s.opponent.dance_every, scene().opponent.dance_every);
            walk(&mut s, &c, -2400.0, 1500.0, dt, rate);
            assert_eq!((covers(&s), s.opponent.pos.y), (None, y));
        }
    }

    /// O balanço só depende do tempo da música, não mexe no lugar nem na câmera, e o retry começa parado.
    #[test]
    fn a_floating_opponent_sways_with_the_song_and_stops_on_retry() {
        let sway = Sway { middle: [0.0; 2], reach: [0.0, 10.0], speed: 0.00333, phase: 0.0 };
        let cue = |at_ms: f64, s| Cue { at_ms, seconds: 0.0, ease: Ease::Linear, repeat: Repeat::Once, from: None, change: Change::Sway(OPPONENT, s) };
        let scene = || {
            let mut s = tunnel_scene();
            let setup = s.stage.data.setup.as_mut().unwrap();
            setup.cues.extend([cue(2000.0, Some(sway)), cue(8000.0, None)]);
            setup.cues.sort_by(|a, b| a.at_ms.total_cmp(&b.at_ms));
            s
        };
        let c = chart("");
        let (mut smooth, mut rough) = (scene(), scene());
        let home = smooth.opponent.pos;
        walk(&mut smooth, &c, 0.0, 5000.0, 1000.0 / 144.0, 1.0);
        walk(&mut rough, &c, 0.0, 5000.0, 1000.0 / 20.0, 1.0);
        let at = |s: &mut PlayScene, ms: f64| {
            s.update(0.0, ms, &Conductor::new(&c), &c, false, false);
            s.drift()[OPPONENT]
        };
        let want = vec2(0.0, (5000.0f64 * 0.00333).sin() as f32 * 10.0);
        assert!((at(&mut smooth, 5000.0) - want).length() < 1e-3 && (at(&mut rough, 5000.0) - want).length() < 1e-3);
        assert_eq!((smooth.opponent.pos, smooth.drift()[PLAYER]), (home, Vec2::ZERO), "o lugar dele não muda");
        smooth.reset();
        assert_eq!(smooth.drift(), [Vec2::ZERO; 3]);
        assert_eq!(at(&mut smooth, 1000.0), Vec2::ZERO, "só depois da transformação");
        assert_eq!(at(&mut rough, 8001.0), Vec2::ZERO);
    }

    /// O placeholder com uma montagem de script no lugar do cenário.
    fn staged(setup: crate::stage_setup::StageSetup) -> PlayScene {
        let mut s = PlayScene::placeholder(&chart(""));
        s.stage = Stage::of_setup(setup, 6);
        s.reset();
        s
    }

    /// O projétil voa no tempo da música, em qualquer tamanho de quadro, e tentar de novo o tira da tela.
    #[test]
    fn projectiles_are_on_song_time_and_gone_on_retry() {
        let setup = crate::stage_setup::tests::shooting();
        let shot = setup.props.iter().position(|p| p.image == "bala").unwrap();
        let c = chart("");
        let conductor = Conductor::new(&c);
        let seen = |s: &PlayScene| {
            let mut out = RenderList::default();
            out.begin(crate::gfx::LOGICAL_HD);
            s.stage.render_layers(&mut out, &s.camera, false);
            out.cmds().iter().filter(|c| matches!(c, crate::gfx::RenderCmd::Quad { .. })).count()
        };
        let mut s = staged(setup);
        let empty = seen(&s);
        let mut places = Vec::new();
        for dt in [5.0, 33.0, 100.0] {
            s.reset();
            assert_eq!(seen(&s), empty, "nada no ar no começo nem depois de tentar de novo");
            let mut t = 0.0;
            while t < 3600.0 {
                s.update((dt / 1000.0) as f32, t, &conductor, &c, false, false);
                t += dt;
            }
            s.update(0.0, 3600.0, &conductor, &c, false, false);
            assert!(seen(&s) > empty, "o tiro está na cena");
            places.push(s.stage.layer_pos(shot));
        }
        assert!(places.windows(2).all(|w| (w[0].x - w[1].x).abs() < 0.5), "{places:?}");
        // Parada, a música não o leva.
        (0..20).for_each(|_| s.update(0.0, 3600.0, &conductor, &c, false, false));
        assert_eq!(s.stage.layer_pos(shot), places[2]);
    }

    /// Dark Forest: o script leva o elenco para longe do lugar do JSON e a câmera ia sozinha.
    #[test]
    fn a_moved_character_is_drawn_there_and_goes_back_on_retry() {
        let mut s = PlayScene::placeholder(&chart(""));
        let home = (s.stage.data.opponent, s.opponent.pos);
        s.set(&Change::Move(OPPONENT, Aim::Y, home.0[1] - 400.0), [0.0; 2], 0.5);
        s.set(&Change::Move(OPPONENT, Aim::X, home.0[0] + 30.0), [0.0; 2], 1.0);
        s.update(0.016, 0.0, &Conductor::new(&chart("")), &chart(""), false, false);
        assert_eq!((s.drift()[OPPONENT], s.opponent.pos, s.drift()[PLAYER]), (vec2(30.0, -200.0), home.1, Vec2::ZERO));
        assert_eq!(s.encounter_cast().opponent.x, home.1.x + 30.0);
        s.reset();
        assert_eq!(s.drift()[OPPONENT], Vec2::ZERO);
    }

    #[test]
    fn a_hop_and_a_scroll_factor_only_change_the_drawing() {
        let (c, k) = (chart(""), Conductor::new(&chart("")));
        let mut s = PlayScene::placeholder(&c);
        let (cast, focus) = (s.encounter_cast(), s.focus_point(Focus::Opponent));
        s.set(&Change::Hop(OPPONENT, -800.0), [0.0; 2], 0.5);
        s.update(0.016, 0.0, &k, &c, false, false);
        assert_eq!(s.drift()[OPPONENT], vec2(0.0, -400.0));
        assert_eq!((s.encounter_cast().opponent, s.focus_point(Focus::Opponent)), (cast.opponent, focus), "mecânicas e câmera ficam");
        let cue = Cue { at_ms: 0.0, seconds: 0.0, ease: Ease::Linear, repeat: Repeat::Once, from: None, change: Change::Scroll(PLAYER, [0.1, 0.1]) };
        s.camera.pos = vec2(1300.0, 600.0);
        assert!(s.start(&cue).is_none());
        let moved = s.encounter_cast().player.x - s.boyfriend.pos.x;
        assert!((moved - (1300.0 - 640.0) * 0.9).abs() < 0.5, "anda com a câmera: {moved}");
        s.reset();
        assert!(s.drift()[OPPONENT] == Vec2::ZERO && s.scrolls == [None; 3]);
    }

    #[test]
    fn a_character_nobody_loaded_leaves_the_current_one_and_one_warning() {
        let mut s = PlayScene::placeholder(&chart(""));
        let who = s.opponent.name.clone();
        for _ in 0..3 {
            s.psych_event(CHANGE_CHARACTER, "1", "mxV2");
            s.psych_event(CHANGE_CHARACTER, "dad", "MXV2 ");
        }
        assert_eq!((s.opponent.name.as_str(), s.refused.len()), (who.as_str(), 1));
        assert_eq!(s.refused[0], (OPPONENT, "mxV2".to_string()));
    }

    #[test]
    fn a_camera_event_for_nobody_changes_nothing() {
        let mut s = PlayScene::placeholder(&chart(""));
        s.psych_event("Set Cam Pos", "300, -40", "luigi");
        assert_eq!(s.camera_points, [None; 3]);
        s.psych_event("Set Cam Pos", "300, -40", "");
        assert_eq!(s.focus_point(Focus::Player), vec2(300.0, -40.0));
    }

    #[test]
    fn the_camera_and_the_hud_follow_the_psych_events_and_reset() {
        let mut s = PlayScene::placeholder(&chart(""));
        s.psych_event("Set Cam Pos", "300, -40", "dad");
        s.psych_event("Set Cam Zoom", "0.7", "bf");
        assert_eq!((s.focus_point(Focus::Opponent), s.focus_zoom[PLAYER]), (vec2(300.0, -40.0), Some(0.7)));
        s.psych_event("Set Cam Zoom", "0.6", "");
        assert_eq!((s.focus_zoom, s.camera.default_zoom), ([Some(0.6); 3], 0.6));
        // Lixo não muda nada.
        s.psych_event("Set Cam Pos", "nada", "bf");
        s.psych_event("Set Cam Zoom", "", "bf");
        assert_eq!(s.focus_zoom[PLAYER], Some(0.6));
        s.set(&Change::Hud(0.0), [1.0, 0.0], 0.5);
        s.set(&Change::Focus(PLAYER, Aim::X, 12.0), [0.0; 2], 1.0);
        assert_eq!((s.hud_alpha, s.focus_point(Focus::Player).x), (0.5, 12.0));
        s.reset();
        assert_eq!((s.hud_alpha, s.focus_zoom, s.camera_points), (1.0, [None; 3], [None; 3]));
    }

    #[test]
    fn the_other_turn_starts_where_the_common_one_stops() {
        let mut s = staged(crate::stage_setup::tests::forked());
        let c = chart("");
        let conductor = Conductor::new(&c);
        for turns in [true, false, true] {
            s.reset();
            assert!(!s.has_turned());
            for i in 0..190 {
                let t = f64::from(i) * 50.0;
                if turns && t >= 9000.0 {
                    s.take_turn();
                }
                s.update(0.05, t, &conductor, &c, false, false);
            }
            let want = if turns { 0.9 } else { 0.4 };
            assert!((s.camera.default_zoom - want).abs() < 1e-6, "{turns}: {}", s.camera.default_zoom);
        }
    }
}
