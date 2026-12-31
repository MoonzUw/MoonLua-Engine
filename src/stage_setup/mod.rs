//! Montagem de um cenário cujo JSON é só um rascunho e cujo script (`.hxc`) calcula tudo: posição, escala, câmera e fundo,
//! diferentes para cada música.
//!
//! O script **não ganha acesso ao jogo**. As funções de montagem dele são avaliadas num mundo de faz de conta (números,
//! textos e sprites sem textura), com limite de passos, e o que sobra desse mundo vira um [`StageSetup`]. O que não se
//! conhece vale `null` e não faz nada. Se faltar o essencial, não há `StageSetup` e valem os presets de [`crate::stage`].
//!
//! Ordem, como no V-Slice: `onCreate` do cenário → personagens → `onSongLoaded` → `onCountdownStart` da música → a função
//! do módulo que escreve `cameraFocusPoint`. Os temporizadores criados até aqui não valem.
//!
//! Depois a música inteira é percorrida de evento em evento ([`timeline`]): cada `event.step == N`, cada temporizador e cada
//! fim de animação, com o `onUpdate` do cenário depois de cada um. É assim que um fundo feito de trechos troca de trecho. O que
//! mudou vira [`Cue`]s com o tempo **da música** em ms, e quem as toca não usa outro relógio: o mesmo instante mostra sempre a
//! mesma coisa, e a música mais lenta ou mais rápida leva o cenário junto. Sorteios saem de uma semente fixa por música.
//!
//! Medidas do Flixel reproduzidas em [`Sprite`]: `scale` cresce em volta de `origin`, `updateHitbox()` devolve o canto ao
//! lugar, e um personagem com `updateHitbox` vazio fica com o tamanho do primeiro quadro da folha.

pub(crate) mod parse;

use crate::chart::BpmChange;
use crate::gfx::Blend;
use crate::rhythm::Conductor;
use crate::scene::Ease;
use crate::stage_script::Rng;
use moves::{Habit, Key, Trigger};
use names::Names;
use parse::{Class, Expr, Func, Stmt};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

/// Jogador, oponente e espectador.
pub const PLAYER: usize = 0;
pub const OPPONENT: usize = 1;
pub const GIRLFRIEND: usize = 2;

/// A música e o elenco para que o cenário é montado.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Cast {
    /// Nome da música, como na metadata.
    pub title: String,
    /// Pasta da música.
    pub song: String,
    pub variation: String,
    pub difficulty: String,
    /// Ids do jogador, do oponente e do espectador.
    pub names: [Option<String>; 3],
    /// Andamento da música e o tempo da última nota.
    pub bpm: Vec<BpmChange>,
    pub end_ms: f64,
    /// Muda os sorteios do Game Over de uma partida para a outra. Os do cenário são sempre os mesmos.
    pub seed: u64,
    /// Outro rumo que a partida pode tomar no meio da música.
    pub turn: Option<Turn>,
    /// Variáveis que o nível de mecânica escolhido põe nos módulos ([`crate::modifiers`]).
    pub set: Vec<(String, serde_json::Value)>,
    /// Tipos de nota do chart.
    pub note_kinds: Vec<String>,
    /// O que os scripts Lua da música montam ([`crate::lua_runtime::record_stage`]), para um cenário da Psych sem camadas no JSON.
    pub board: Option<StageSetup>,
}

/// Variáveis dos módulos do mod que mudam em `at_ms`, se o jogador fizer por onde ([`crate::encounter::Route`]).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Turn {
    pub at_ms: f64,
    pub set: Vec<(String, serde_json::Value)>,
}

/// Onde e como um personagem fica.
#[derive(Debug, Clone, PartialEq)]
pub struct Placed {
    pub id: String,
    /// Canto superior esquerdo do desenho, já com a escala.
    pub pos: [f32; 2],
    pub scale: f32,
    pub scroll: [f32; 2],
    pub alpha: f32,
    /// Graus.
    pub angle: f32,
    /// Ponto da câmera, absoluto.
    pub camera: [f32; 2],
}

#[derive(Debug, Clone, PartialEq)]
pub struct SetupAnim {
    pub prefix: String,
    pub fps: f32,
    pub looped: bool,
    /// Só estes quadros do prefixo (vazio = todos).
    pub indices: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SetupProp {
    /// Caminho em `images/`, com a biblioteca (`shared:x`) se houver. Vazio = retângulo de cor.
    pub image: String,
    /// `(largura, altura, cor)` de um `makeGraphic`.
    pub solid: Option<([f32; 2], [u8; 3])>,
    /// Canto superior esquerdo do desenho, já com a escala.
    pub pos: [f32; 2],
    pub scale: [f32; 2],
    pub scroll: [f32; 2],
    pub z: i32,
    pub alpha: f32,
    pub blend: Blend,
    pub color: Option<[u8; 3]>,
    pub pixel: bool,
    pub flip_x: bool,
    pub flip_y: bool,
    /// Quadro de uma imagem em grade, sem XML (`loadGraphic(etiqueta, imagem, largura, altura)`).
    pub grid: Option<[f32; 2]>,
    /// `(nome, animação)`. A primeira é a que está tocando no começo ou, se nenhuma toca, a única que importa.
    pub anims: Vec<(String, SetupAnim)>,
    /// Já toca desde o começo.
    pub playing: bool,
    /// Desenhado parado na tela, por cima do mundo e por baixo do HUD (a cortina de uma troca de fundo).
    pub screen: bool,
    /// Com `screen`: por cima das notas e por baixo da barra de vida.
    pub over_notes: bool,
    /// Por cima também do HUD (`camOther`).
    pub over_hud: bool,
    /// Com `screen`: onde ele fica com as setas embaixo.
    pub mirror: Option<Mirror>,
    /// Toca a animação a cada tantos beats (0 = não dança).
    pub dance_every: f32,
    pub repeat: [bool; 2],
    pub velocity: [f32; 2],
    /// Com `repeat`: espaço vazio entre uma cópia e a outra.
    pub gap: [f32; 2],
    /// De quem ele é parte: `pos` conta a partir do canto do personagem.
    pub owner: Option<BodyPart>,
    /// Graus, em volta do meio.
    pub angle: f32,
    pub text: Option<SetupText>,
    pub video: Option<SetupVideo>,
    /// A folha é um atlas do Animate (uma pasta).
    pub atlas: bool,
    /// Deslocamento de cada animação, antes da escala.
    pub anim_offsets: Vec<(String, [f32; 2])>,
    /// Uma barra que enche (`FlxBar`), no lugar do retângulo de `solid`.
    pub bar: Option<Bar>,
    /// Aparece só até esta coluna da imagem (`clipRect`): um medidor. [`Change::PropBar`] o muda, nestes mesmos pixels.
    pub cut: Option<f32>,
    /// Ajuste de cor do shader que o sprite tem desde a montagem.
    pub adjust: Option<crate::color_adjust::ColorAdjust>,
}

/// Barra que enche: cada cor com a transparência dela.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bar {
    pub from: BarFrom,
    pub empty: [u8; 4],
    pub fill: [u8; 4],
    /// Quanto ela nasce cheia, 0..=1.
    pub value: f32,
}

/// De que lado a barra começa a encher.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum BarFrom {
    #[default]
    Left,
    Right,
    Top,
    Bottom,
}

/// Peças do HUD da engine em que os scripts mexem.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HudPart {
    Bar,
    /// A moldura dela.
    Frame,
    Player,
    Opponent,
    Text,
}

impl HudPart {
    pub const COUNT: usize = 5;
    pub const ALL: [Self; Self::COUNT] = [Self::Bar, Self::Frame, Self::Player, Self::Opponent, Self::Text];
}

/// Um pedaço do corpo de um personagem que vive noutra folha (as pernas de quem corre): anda, some e se tinge com ele.
#[derive(Debug, Clone, PartialEq)]
pub struct BodyPart {
    /// [`PLAYER`], [`OPPONENT`] ou [`GIRLFRIEND`].
    pub who: usize,
    /// Só aparece enquanto ele não canta.
    pub idle_only: bool,
    /// O personagem segue os quadros deste prop: parado, mostra o mesmo quadro; cantando, sai do lugar o que `sing` diz.
    pub leads: bool,
    /// `[dx, dy, graus]`, espalhados pela animação do prop.
    pub sing: Vec<[f32; 3]>,
}

/// Uma cor num número só, sem perder nada: os tweens guardam de onde partiram em `f32`.
pub(crate) fn pack([r, g, b]: [u8; 3]) -> f32 {
    u32::from_be_bytes([0, r, g, b]) as f32
}

/// Entre a cor guardada por [`pack`] e `to`.
pub(crate) fn mix_color(from: f32, to: [u8; 3], k: f32) -> [u8; 3] {
    let [_, r, g, b] = (from as u32).to_be_bytes();
    let k = k.clamp(0.0, 1.0);
    std::array::from_fn(|i| (f32::from([r, g, b][i]) * (1.0 - k) + f32::from(to[i]) * k).round() as u8)
}

/// Um prop da tela com as setas embaixo: a altura `y` vira `from - y`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mirror {
    pub from: f32,
    /// Altura antes da primeira ordem. `None` = pela mesma conta.
    pub rest: Option<f32>,
    pub flip_y: bool,
}

impl SetupProp {
    /// Sem imagem, no canto do mundo.
    pub(crate) fn blank() -> Self {
        Self {
            image: String::new(),
            solid: None,
            pos: [0.0; 2],
            scale: [1.0; 2],
            scroll: [1.0; 2],
            z: 0,
            alpha: 1.0,
            blend: Blend::Alpha,
            color: None,
            pixel: false,
            flip_x: false,
            flip_y: false,
            grid: None,
            anims: Vec::new(),
            playing: false,
            screen: false,
            over_notes: false,
            over_hud: false,
            mirror: None,
            dance_every: 0.0,
            repeat: [false; 2],
            velocity: [0.0; 2],
            gap: [0.0; 2],
            owner: None,
            angle: 0.0,
            text: None,
            video: None,
            atlas: false,
            anim_offsets: Vec::new(),
            bar: None,
            cut: None,
            adjust: None,
        }
    }
}

/// `FlxText`: o texto já inteiro.
#[derive(Debug, Clone, PartialEq)]
pub struct SetupText {
    pub text: String,
    pub size: f32,
    /// Arquivo em `fonts/` do mod. Vazio, ou sem o arquivo = a da engine.
    pub font: String,
    /// Contorno: espessura em pixels e cor.
    pub border: Option<(f32, [u8; 3])>,
    pub color: [u8; 3],
    /// Largura da caixa e se ele fica no meio dela.
    pub width: f32,
    pub centered: bool,
    /// Letras por segundo de quem aparece aos poucos, e desde quando. 0 = inteiro de uma vez.
    pub typing: f32,
    pub since_ms: f64,
}

/// Vídeo que o prop mostra no lugar de uma imagem.
#[derive(Debug, Clone, PartialEq)]
pub struct SetupVideo {
    pub file: PathBuf,
    pub size: [f32; 2],
    /// Tempo da música em que ele começa.
    pub start_ms: f64,
    pub looped: bool,
}

impl Change {
    /// O prop que muda, se for de um.
    pub fn prop(&self) -> Option<usize> {
        match self {
            Self::PropPos(i, _) | Self::PropAlpha(i, _) | Self::PropPlay(i, ..) | Self::PropAngle(i, _) | Self::PropTint(i, _) | Self::PropScale(i, _) | Self::PropBar(i, _) | Self::PropFx(i, _) => Some(*i),
            _ => None,
        }
    }

    pub fn prop_mut(&mut self) -> Option<&mut usize> {
        match self {
            Self::PropPos(i, _) | Self::PropAlpha(i, _) | Self::PropPlay(i, ..) | Self::PropAngle(i, _) | Self::PropTint(i, _) | Self::PropScale(i, _) | Self::PropBar(i, _) | Self::PropFx(i, _) => Some(i),
            _ => None,
        }
    }
}

/// O que muda numa [`Cue`].
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    Zoom(f32),
    PropPos(usize, [f32; 2]),
    PropAlpha(usize, f32),
    /// Recomeça a animação `nome` do prop a partir de um quadro.
    PropPlay(usize, String, u32),
    Character(usize, Placed),
    /// Prende a câmera num ponto; `None` = volta a seguir quem canta.
    Camera(Option<[f32; 2]>),
    /// `camera.fade`: a cor cobre o mundo ou tudo, HUD incluído. `clears` = o contrário, a cor vai embora.
    Fade { screen: bool, color: [u8; 3], clears: bool },
    /// O que um personagem faz: pose, dança ou sufixo.
    Act(usize, Act),
    /// O personagem passa a flutuar em volta do lugar dele. `None` = para.
    Sway(usize, Option<Sway>),
    PropAngle(usize, f32),
    /// Opacidade do HUD inteiro (`camHUD.alpha`).
    Hud(f32),
    /// Opacidade de um personagem.
    CharAlpha(usize, f32),
    /// Cor que multiplica um personagem e os props que são parte dele.
    CharTint(usize, [u8; 3]),
    /// Cor que multiplica o prop.
    PropTint(usize, [u8; 3]),
    /// Escala do prop. Quem cresce em volta do meio muda de lugar junto, noutra mudança.
    PropScale(usize, [f32; 2]),
    /// Força de um efeito sobre a tela pronta, 0..=1.
    Screen(crate::screen_fx::Cover, crate::screen_fx::ScreenFx, f32),
    /// Como um efeito de tela anda.
    ScreenPace(crate::screen_fx::Cover, crate::screen_fx::ScreenFx, Box<crate::screen_fx::FxPace>),
    /// O shader de um prop só, ou de um personagem.
    PropFx(usize, crate::screen_fx::SpriteFx),
    CharFx(usize, crate::screen_fx::SpriteFx),
    /// Onde a câmera para nele, um eixo por vez, e com que zoom.
    Focus(usize, Aim, f32),
    /// Para onde o lugar de um personagem vai, um eixo por vez (`dadGroup.x`), nas coordenadas do JSON do cenário.
    Move(usize, Aim, f32),
    /// Salto: o desenho do personagem sobe (negativo) ou desce, por cima de tudo o que já o move. O lugar, a câmera e as
    /// mecânicas não mudam.
    Hop(usize, f32),
    /// Distância da câmera de um personagem (`scrollFactor`).
    Scroll(usize, [f32; 2]),
    /// Escala de um personagem, em volta do meio dele: vezes a do JSON.
    CharScale(usize, f32),
    /// Quanto a câmera de um lugar se afasta de quem está nele, por causa dos outros da mesma strumline (Codename).
    Crowd(usize, [f32; 2]),
    /// Quanto uma barra ([`Bar`]) está cheia, 0..=1.
    PropBar(usize, f32),
    /// Opacidade de uma peça do HUD, e quanto ela sai do lugar.
    HudAlpha(HudPart, f32),
    HudMove(HudPart, [f32; 2]),
    HudSize(HudPart, [f32; 2]),
    /// Cores da barra de vida, da esquerda para a direita.
    BarColors([[u8; 3]; 2]),
    /// O jogador fica à esquerda na barra de vida.
    HudFlip(bool),
    /// Ícone do jogador ([`PLAYER`]) ou do oponente.
    Icon(usize, String),
    /// Cor das margens da janela, fora da área do jogo, e se a luz delas vai e volta.
    Margin([u8; 3]),
    MarginPulse(bool),
    /// Vezes o zoom que a câmera tem.
    ZoomBy(f32),
    /// Quanto a câmera olha para o lado do ponto que ela segue (`targetOffset`).
    LookBy([f32; 2]),
    /// Soma na vida (0 a 2), sem passar de `floor` para baixo.
    Health { by: f32, floor: f32 },
    /// Um som do mod, em `sounds/` sem extensão.
    Sound(String),
    /// Outro personagem entra no lugar, como no evento de troca (`load()` do NightmareVision).
    Wear(usize, String),
    /// Quem está no lugar deixa de cantar: outro canta por ele.
    Mute(usize, bool),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Aim {
    X,
    Y,
    Zoom,
}

/// Balanço que o `onUpdate` de um script calcula com `Math.sin` do tempo da música. Só o desenho anda: o lugar do personagem e
/// a câmera ficam.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sway {
    /// Meio do balanço em relação ao lugar do personagem, e quanto ele vai para cada lado, em pixels.
    pub middle: [f32; 2],
    pub reach: [f32; 2],
    /// Ângulo do seno: `speed` por ms da música, mais `phase`.
    pub speed: f64,
    pub phase: f64,
}

/// Nenhum script balança mais que isto; uma conta errada não leva o personagem embora.
const MAX_SWAY: f32 = 150.0;

impl Sway {
    /// Deslocamento em `song_ms`. Só depende do tempo; tempo inválido = parado.
    pub fn at(&self, song_ms: f64) -> [f32; 2] {
        let s = (song_ms * self.speed + self.phase).sin() as f32;
        if !s.is_finite() {
            return [0.0; 2];
        }
        std::array::from_fn(|i| (self.middle[i] + self.reach[i] * s).clamp(-MAX_SWAY, MAX_SWAY))
    }
}

/// Ordem do script a um personagem.
#[derive(Debug, Clone, PartialEq)]
pub enum Act {
    /// `playAnimation(nome, recomeça)`.
    Play(String, bool),
    /// `danceEvery`, em beats. 0 = fica na última pose até outra ordem.
    DanceEvery(i64),
    /// `idleSuffix`.
    IdleSuffix(String),
    /// Sufixo com que o `onNoteHit` da música o faz cantar.
    SingSuffix(String),
    /// Que animação o script do personagem passa a tocar em cada pedido.
    Voice(Voice),
}

/// O que um tween faz ao chegar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Repeat {
    Once,
    /// Volta ao começo.
    Loop,
    /// Vai e volta.
    PingPong,
}

/// Mudança num instante da música, na hora ou ao longo de `seconds`.
#[derive(Debug, Clone, PartialEq)]
pub struct Cue {
    /// Tempo da música. Negativo = durante a contagem.
    pub at_ms: f64,
    pub seconds: f32,
    pub ease: Ease,
    pub repeat: Repeat,
    /// De onde uma posição sai. `None` = de onde estiver.
    pub from: Option<[f32; 2]>,
    pub change: Change,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct StageSetup {
    pub zoom: f32,
    pub characters: [Option<Placed>; 3],
    pub props: Vec<SetupProp>,
    /// Imagens da câmera do HUD (a moldura da barra de vida).
    pub hud: Vec<SetupProp>,
    /// Em ordem de tempo.
    pub cues: Vec<Cue>,
    /// Quando as animações do começo começaram.
    pub start_ms: f64,
    /// Esquivas e ataques que os módulos do mod pedem.
    pub moves: Option<Moves>,
    /// Telas de derrota próprias do mod, e qual vale a partir de cada tempo da música (`None` = o Game Over comum).
    pub defeats: Vec<DefeatScreen>,
    pub defeat_at: Vec<(f64, Option<usize>)>,
    /// As mudanças da música inteira no outro rumo ([`Turn`]), que valem a partir deste tempo.
    pub branch: Option<(f64, Vec<Cue>)>,
    /// O que os scripts fazem com cada tipo de nota do chart.
    pub notes: Vec<(String, Reaction)>,
    /// Quem os scripts vão pôr em cena, para já estar carregado.
    pub swaps: Vec<Swap>,
    /// As camadas do XML do cenário já estão em `props`, e aqui a altura de cada personagem entre elas (cenários da Codename).
    pub whole: Option<[i32; 3]>,
}

/// `triggerEvent('Change Character', quem, id)` de um script da música.
#[derive(Debug, Clone, PartialEq)]
pub struct Swap {
    pub who: String,
    pub id: String,
    pub at_ms: f64,
    /// Arquivo do script.
    pub script: String,
}

impl StageSetup {
    /// Não monta nem muda nada?
    pub fn is_idle(&self) -> bool {
        self.props.is_empty() && self.cues.is_empty() && self.moves.is_none() && self.zoom <= 0.0
    }

    /// A tela de quem morre em `song_ms`.
    pub fn defeat_in(&self, song_ms: f64) -> Option<usize> {
        self.defeat_at.iter().rev().find(|d| d.0 <= song_ms).and_then(|d| d.1)
    }
}

/// Medidas de um personagem.
#[derive(Debug, Clone, PartialEq)]
pub struct CharFacts {
    pub scale: f32,
    pub offsets: [f32; 2],
    pub camera: [f32; 2],
    /// Primeiro quadro da folha e primeiro quadro da animação inicial, sem escala.
    pub sheet_frame: [f32; 2],
    pub idle_frame: [f32; 2],
    /// O script anula o `updateHitbox()`.
    pub frozen_hitbox: bool,
    /// O script zera o `offset` em todo quadro.
    pub zero_offset: bool,
}

/// Tamanhos que a montagem consulta.
pub trait Art {
    fn image(&self, path: &str) -> Option<[f32; 2]>;
    /// Primeiro quadro da folha, ou da animação `prefix`.
    fn sheet(&self, path: &str, prefix: Option<&str>) -> Option<[f32; 2]>;
    /// Quantos quadros a animação `prefix` tem.
    fn frames(&self, path: &str, prefix: &str) -> usize;
    fn character(&self, id: &str) -> Option<CharFacts>;
    /// Quadros, quadros por segundo e laço de uma animação de um personagem.
    fn pose(&self, character: &str, anim: &str) -> Option<(usize, f32, bool)> {
        let _ = (character, anim);
        None
    }
    /// Texto do script de um personagem.
    fn script(&self, character: &str) -> Option<String> {
        let _ = character;
        None
    }
    /// Arquivo e tamanho de um vídeo.
    fn video(&self, name: &str) -> Option<(PathBuf, [f32; 2])> {
        let _ = name;
        None
    }
    /// Quanto um vídeo dura.
    fn video_ms(&self, file: &std::path::Path) -> Option<f64> {
        let _ = file;
        None
    }
}

/// Textos dos scripts que participam.
pub struct Scripts<'a> {
    pub stage: &'a str,
    pub song: Option<&'a str>,
    /// `(nome, texto)` dos módulos do mesmo mod que mexem na câmera.
    pub modules: Vec<(String, String)>,
    /// `(nome, texto)` dos outros `.hxc` soltos do mod: telas e módulos que os de cima abrem pelo nome.
    pub library: Vec<(String, String)>,
}

/// O que o JSON do cenário diz: nome, zoom e, por personagem, `(pés, câmera, scroll)`.
pub struct Draft<'a> {
    pub name: &'a str,
    pub zoom: f32,
    pub characters: [([f32; 2], [f32; 2], [f32; 2]); 3],
}

const SCREEN: [f64; 2] = [1280.0, 720.0];
/// Opacidade que os scripts usam no lugar de zero para manter a textura carregada.
const INVISIBLE: f32 = 0.01;
const BUDGET: u32 = 400_000;
/// Passos de cada evento da música, e quantos eventos ela pode ter.
const EVENT_BUDGET: u32 = 60_000;
/// Passos a mais para os módulos que perguntam teclas se prepararem.
const WARM_UP: u32 = 400_000;
/// Situações diferentes em que se pergunta pela tela de derrota de uma música.
const MAX_DEFEATS: usize = 6;
const MAX_EVENTS: usize = 4000;
/// Voltas de um `while`: nenhum termina por conta de algo que só o jogo muda.
const MAX_TURNS: u32 = 500;
/// Beats de contagem antes da música: o cenário já se mexe neles.
const LEAD_BEATS: f64 = 4.0;
/// Daqui em diante o relógio é de uma tela de derrota, não da música.
const SCREEN_TIME: f64 = 1_000_000.0;

#[derive(Debug, Clone)]
enum Value {
    Null,
    Num(f64),
    Bool(bool),
    Str(Rc<str>),
    /// Folha de quadros (`Paths.getSparrowAtlas`).
    Sheet(Rc<str>),
    List(Rc<RefCell<Vec<Value>>>),
    Obj(usize),
    /// Função anônima, com o dono e as variáveis de onde nasceu.
    Func(Rc<Closure>),
}

#[derive(Debug)]
struct Closure {
    func: Rc<Func>,
    this: usize,
    locals: Locals,
}

use Value::{Null, Num};

impl Value {
    fn num(&self) -> Option<f64> {
        if let Num(n) = self { Some(*n).filter(|n| n.is_finite()) } else { None }
    }

    fn text(&self) -> Option<Rc<str>> {
        if let Self::Str(s) = self { Some(s.clone()) } else { None }
    }

    fn truth(&self) -> bool {
        matches!(self, Self::Bool(true))
    }

    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Null, Null) => true,
            (Num(a), Num(b)) => a == b,
            (Self::Bool(a), Self::Bool(b)) => a == b,
            (Self::Str(a), Self::Str(b)) | (Self::Sheet(a), Self::Sheet(b)) => a == b,
            (Self::Obj(a), Self::Obj(b)) => a == b,
            _ => false,
        }
    }
}

fn text(s: &str) -> Value {
    Value::Str(s.into())
}

fn list(items: Vec<Value>) -> Value {
    Value::List(Rc::new(RefCell::new(items)))
}

/// Parte de um `FlxSprite` que não é campo simples.
#[derive(Debug, Default)]
struct Sprite {
    image: String,
    sheet: bool,
    solid: Option<[u8; 3]>,
    frame: [f64; 2],
    origin: [f64; 2],
    anims: Vec<(Rc<str>, SetupAnim)>,
    playing: Option<Rc<str>>,
    /// Quantas vezes `animation.play` recomeçou uma animação.
    plays: u32,
    /// Tempo e quadro em que a atual começou, e quantos ela tem.
    started: f64,
    first: u32,
    length: usize,
    /// O fim dela já foi avisado.
    ended: bool,
    /// Personagem: o id e as manias do script dele.
    character: Option<(String, bool, bool)>,
    repeat: [bool; 2],
    /// O vídeo de que ele mostra os quadros.
    video: Option<usize>,
    /// `FlxText`: tamanho da letra, cor e se fica no meio da caixa.
    text: Option<(f32, [u8; 3], bool)>,
    /// Classe do mod que o cria e o move.
    class: Option<Rc<Class>>,
}

#[derive(Debug)]
enum Kind {
    Plain,
    /// `FlxPoint` (`scale`, `scrollFactor`...).
    Point,
    Sprite(Box<Sprite>),
    /// `sprite.animation`.
    Animation(usize),
    Group(Rc<RefCell<Vec<Value>>>),
    Script(Rc<Class>),
    Camera { world: bool },
    Timer,
    /// Nota de mentira para perguntar ao `onNoteHit` como o dono dela canta.
    Note { player: bool },
    /// Vídeo de cutscene e o que há dentro dele (`bitmap.bitmapData`): existe, mas não toca aqui.
    Video,
    /// `GameOverSubState`: guarda os sufixos e recebe sprites próprios.
    Death,
    /// `ConversationRegistry.instance` e uma conversa dele.
    Talks,
    Talk,
    /// `FlxG.sound`.
    Sound,
    /// `PlayerSettings.player1.controls`.
    Controls,
    /// `FlxSound` com a música da partida.
    Tune,
}

#[derive(Debug)]
struct Obj {
    kind: Kind,
    fields: Names<Value>,
}

#[derive(Clone, Copy, PartialEq)]
enum Owner {
    Stage,
    Play,
    Death,
}

/// `new FlxTimer().start(segundos, função, vezes)`.
struct Timer {
    id: usize,
    /// Nasceu de algo que só se sabe com a partida andando ([`codename::Loose::live`]).
    live: bool,
    due: f64,
    every: f64,
    /// Vezes que faltam. `None` = para sempre.
    left: Option<u32>,
    run: Value,
}

/// `camera.fade` em andamento.
struct Fade {
    camera: usize,
    until: f64,
    /// Chamada quando ele termina.
    done: Value,
}

/// Um tween desde a última foto.
struct Tween {
    id: usize,
    field: Rc<str>,
    from: f64,
    to: f64,
    seconds: f32,
    delay: f32,
    ease: Ease,
    repeat: Repeat,
}

/// Como uma instrução termina.
enum Flow {
    Next,
    Return(Value),
    Break,
    Continue,
}

struct World<'a> {
    art: &'a dyn Art,
    objs: Vec<Obj>,
    globals: HashMap<&'static str, Value>,
    budget: u32,
    calls: u32,
    /// O cenário (também o `this` do script dele) e o `PlayState`.
    stage: usize,
    play: usize,
    cast: [Option<usize>; 3],
    /// O que foi posto em cena, em ordem.
    added: Vec<(Owner, usize)>,
    modules: HashMap<String, usize>,
    tweens: Vec<Tween>,
    timers: Vec<Timer>,
    fades: Vec<Fade>,
    /// Fades e ordens aos personagens desde a última foto. O personagem vai pelo objeto: só no fim do evento se sabe que lugar
    /// ele ocupa.
    faded: Vec<Cue>,
    acts: Vec<(usize, Act)>,
    /// Dentro do `onUpdate`: roda em todo quadro e reage à vida, então as ordens dele aos personagens não contam.
    updating: bool,
    /// Sufixo de canto do jogador e do oponente.
    sings: [String; 2],
    /// Script e última voz de cada personagem que passou pela cena, e a pergunta em andamento.
    voices: HashMap<String, Option<(usize, Voice)>>,
    heard: Option<voice::Heard>,
    /// Tempo da música agora. `None` = ainda na montagem.
    now: Option<f64>,
    rng: Rng,
    death: usize,
    /// Algum módulo pergunta teclas: os erros do jogador são de verdade.
    plays: bool,
    /// Tecla que se finge apertada agora.
    pressed: Option<Key>,
    /// O teclado de verdade, só para os scripts da Codename com a partida andando.
    keys: crate::script_keys::Taps,
    /// Vida, sons e tremores que os scripts pediram com a música andando.
    effects: Vec<(f64, Effect)>,
    /// `Math.sin` devolve o primeiro valor e guarda o que lhe pediram.
    sine: Option<(f64, Option<f64>)>,
    library: &'a [(String, String)],
    classes: HashMap<String, Rc<Class>>,
    /// O que já estava aceso no HUD na montagem: é do jogo, não uma cortina.
    ignored: Vec<usize>,
    tunes: Vec<usize>,
    /// O que cada vídeo chama.
    ends: Vec<(usize, Value)>,
    /// Rumo desta volta pela música, até ele ser tomado.
    turn: Option<Turn>,
    /// O script mandou fechar o jogo.
    quits: bool,
    /// Tela de derrota aberta, quando ela passou a aceitar o Enter e se ela troca o estado do jogo.
    screen: Option<usize>,
    accepts_at: Option<f64>,
    switched: u32,
    /// Já se pergunta pela derrota, e alguém criou um `PlayState` novo.
    defeated: bool,
    reborn: bool,
    /// A lista `[x, y]` em que o módulo guarda o ponto da câmera de cada personagem: é ela que o script muda depois.
    camera_lists: [Option<Rc<RefCell<Vec<Value>>>>; 3],
    /// Scripts sem classe ([`codename`]).
    loose: Option<Box<codename::Loose>>,
}

type Locals = Names<Value>;

impl<'a> World<'a> {
    fn object(&mut self, kind: Kind, fields: Vec<(&str, Value)>) -> usize {
        self.objs.push(Obj { kind, fields: fields.into_iter().map(|(k, v)| (k.into(), v)).collect() });
        self.objs.len() - 1
    }

    fn point(&mut self, x: f64, y: f64) -> Value {
        Value::Obj(self.object(Kind::Point, vec![("x", Num(x)), ("y", Num(y))]))
    }

    fn sprite(&mut self, x: f64, y: f64) -> usize {
        let id = self.object(Kind::Sprite(Box::default()), Vec::new());
        let parts = [("scale", 1.0), ("scrollFactor", 1.0), ("offset", 0.0), ("velocity", 0.0)].map(|(n, v)| (n, self.point(v, v)));
        let anim = self.object(Kind::Animation(id), Vec::new());
        let f = &mut self.objs[id].fields;
        f.extend(parts.map(|(n, p)| (Rc::from(n), p)));
        f.insert("animation".into(), Value::Obj(anim));
        for (k, v) in [("x", x), ("y", y), ("width", 0.0), ("height", 0.0), ("alpha", 1.0), ("zIndex", 0.0)] {
            f.insert(k.into(), Num(v));
        }
        f.insert("visible".into(), Value::Bool(true));
        id
    }

    fn sprite_of(&self, id: usize) -> Option<&Sprite> {
        if let Kind::Sprite(s) = &self.objs[id].kind { Some(s) } else { None }
    }

    fn sprite_mut(&mut self, id: usize) -> Option<&mut Sprite> {
        if let Kind::Sprite(s) = &mut self.objs[id].kind { Some(s) } else { None }
    }

    fn field(&self, id: usize, name: &str) -> Value {
        self.objs[id].fields.get(name).cloned().unwrap_or(Null)
    }

    fn number(&self, id: usize, name: &str) -> f64 {
        self.field(id, name).num().unwrap_or(0.0)
    }

    /// Par de um ponto filho (`scale`, `offset`...).
    fn pair(&self, id: usize, name: &str) -> [f64; 2] {
        if let Value::Obj(p) = self.field(id, name) { [self.number(p, "x"), self.number(p, "y")] } else { [0.0; 2] }
    }

    fn put(&mut self, id: usize, name: &str, v: f64) {
        self.objs[id].fields.insert(name.into(), Num(v));
    }

    fn put_pair(&mut self, id: usize, name: &str, [x, y]: [f64; 2]) {
        if let Value::Obj(p) = self.field(id, name) {
            self.put(p, "x", x);
            self.put(p, "y", y);
        }
    }

    /// Imagem ou folha nova: tamanho, origem e caixa voltam aos do primeiro quadro.
    fn set_graphic(&mut self, id: usize, image: &str, sheet: bool) {
        let size = if sheet { self.art.sheet(image, None) } else { self.art.image(image) };
        let size = size.unwrap_or_default().map(f64::from);
        if let Some(s) = self.sprite_mut(id) {
            (s.image, s.sheet, s.solid) = (image.into(), sheet, None);
        }
        self.reset_size(id, size);
    }

    fn reset_size(&mut self, id: usize, size: [f64; 2]) {
        if let Some(s) = self.sprite_mut(id) {
            (s.frame, s.origin) = (size, size.map(|v| v / 2.0));
        }
        self.put(id, "width", size[0]);
        self.put(id, "height", size[1]);
    }

    /// `updateHitbox()` do Flixel.
    fn update_hitbox(&mut self, id: usize) {
        let Some(s) = self.sprite_of(id) else { return };
        if s.character.as_ref().is_some_and(|c| c.1) {
            return;
        }
        let (frame, scale) = (s.frame, self.pair(id, "scale"));
        let size = [frame[0] * scale[0].abs(), frame[1] * scale[1].abs()];
        self.put(id, "width", size[0]);
        self.put(id, "height", size[1]);
        self.put_pair(id, "offset", [(frame[0] - size[0]) / 2.0, (frame[1] - size[1]) / 2.0]);
        if let Some(s) = self.sprite_mut(id) {
            s.origin = frame.map(|v| v / 2.0);
        }
    }

    /// Canto superior esquerdo do que se vê: a escala cresce em volta da origem.
    fn drawn(&self, id: usize) -> [f32; 2] {
        let Some(s) = self.sprite_of(id) else { return [0.0; 2] };
        let zeroed = s.character.as_ref().is_some_and(|c| c.2);
        let offset = if zeroed { [0.0; 2] } else { self.pair(id, "offset") };
        let (scale, at) = (self.pair(id, "scale"), [self.number(id, "x"), self.number(id, "y")]);
        std::array::from_fn(|i| (at[i] - offset[i] + s.origin[i] * (1.0 - scale[i].abs())) as f32)
    }

    fn alpha(&self, id: usize) -> f32 {
        let a = self.number(id, "alpha").clamp(0.0, 1.0) as f32;
        if self.field(id, "visible").truth() && a >= INVISIBLE { a } else { 0.0 }
    }

    fn midpoint(&self, id: usize) -> [f64; 2] {
        [self.number(id, "x") + self.number(id, "width") / 2.0, self.number(id, "y") + self.number(id, "height") / 2.0]
    }

    /// Personagem recém-criado, como sai do `fetchCharacter`.
    fn character(&mut self, name: &str) -> Option<usize> {
        let c = self.art.character(name)?;
        let id = self.sprite(0.0, 0.0);
        self.reset_size(id, c.sheet_frame.map(f64::from));
        self.put_pair(id, "scale", [f64::from(c.scale); 2]);
        if let Some(s) = self.sprite_mut(id) {
            s.character = Some((name.into(), c.frozen_hitbox, c.zero_offset));
        }
        if !c.frozen_hitbox {
            if let Some(s) = self.sprite_mut(id) {
                s.frame = c.idle_frame.map(f64::from);
            }
            self.update_hitbox(id);
        } else if let Some(s) = self.sprite_mut(id) {
            s.frame = c.idle_frame.map(f64::from); // `setGraphicSize` usa o quadro que está na tela
        }
        let offsets = list(c.offsets.iter().map(|v| Num(f64::from(*v))).collect());
        let focus = self.point(0.0, 0.0);
        let f = &mut self.objs[id].fields;
        f.insert("characterId".into(), text(name));
        f.insert("globalOffsets".into(), offsets);
        f.insert("cameraFocusPoint".into(), focus);
        Some(id)
    }

    /// Põe o personagem no lugar que o JSON do cenário dá (os pés), como o `addCharacter`.
    fn stand(&mut self, id: usize, (feet, camera, scroll): ([f32; 2], [f32; 2], [f32; 2]), facts: &CharFacts) {
        let size = [self.number(id, "width"), self.number(id, "height")];
        self.put(id, "x", f64::from(feet[0] + facts.offsets[0]) - size[0] / 2.0);
        self.put(id, "y", f64::from(feet[1] + facts.offsets[1]) - size[1]);
        self.put_pair(id, "scrollFactor", scroll.map(f64::from));
        let mid = self.midpoint(id);
        self.put_pair(id, "cameraFocusPoint", std::array::from_fn(|i| mid[i] + f64::from(facts.camera[i] + camera[i])));
    }

    // -------------------------------------------------------------------------------------------- avaliação

    /// Chama `name` do script `this`. Sem ela: `null`.
    fn call_script(&mut self, this: usize, name: &str, args: Vec<Value>) -> Value {
        let Some(f) = self.class_of(this).and_then(|c| c.funcs.get(name).cloned()) else { return Null };
        self.call_func(this, &f, args)
    }

    fn call_func(&mut self, this: usize, f: &Func, args: Vec<Value>) -> Value {
        self.call_with(this, f, Locals::default(), args)
    }

    /// Chama uma função guardada (temporizador, `finishCallback`).
    fn call_value(&mut self, f: &Value, args: Vec<Value>) {
        if let Value::Func(c) = f {
            let c = c.clone();
            self.call_with(c.this, &c.func, c.locals.clone(), args);
        }
    }

    fn call_with(&mut self, this: usize, f: &Func, mut locals: Locals, args: Vec<Value>) -> Value {
        if self.calls > 24 {
            return Null;
        }
        self.calls += 1;
        let mut args = args.into_iter();
        for (i, p) in f.params.iter().enumerate() {
            let v = match (args.next(), f.defaults.get(i)) {
                (Some(v), _) => v,
                (None, Some(Some(e))) => self.eval(this, e, &mut Locals::default()),
                _ => Null,
            };
            locals.insert(p.clone(), v);
        }
        let mut last = Null;
        // Sem `return`, vale a última conta do corpo (como no hscript).
        let flow = self.stmt(this, &f.body, &mut locals, &mut last);
        self.calls -= 1;
        if let Flow::Return(v) = flow { v } else { last }
    }

    fn stmt(&mut self, this: usize, s: &Stmt, l: &mut Locals, last: &mut Value) -> Flow {
        if self.budget == 0 {
            return Flow::Return(Null);
        }
        self.budget -= 1;
        match s {
            Stmt::Nop => {}
            Stmt::Expr(e) => *last = self.eval(this, e, l),
            Stmt::Var(name, e) => {
                let v = self.eval(this, e, l);
                l.insert(name.clone(), v);
            }
            Stmt::Block(all) => {
                for s in all {
                    match self.stmt(this, s, l, last) {
                        Flow::Next => {}
                        other => return other,
                    }
                }
            }
            Stmt::If(cond, yes, no) => {
                let branch = if self.eval(this, cond, l).truth() { yes } else { no };
                return self.stmt(this, branch, l, last);
            }
            Stmt::For(name, over, body) => {
                let over = self.eval(this, over, l);
                let items = match &over {
                    Value::List(v) => v.borrow().clone(),
                    Value::Obj(o) => match &self.objs[*o].kind {
                        Kind::Group(m) => m.borrow().clone(),
                        _ => Vec::new(),
                    },
                    _ => Vec::new(),
                };
                for item in items {
                    l.insert(name.clone(), item);
                    match self.stmt(this, body, l, last) {
                        Flow::Break => break,
                        Flow::Return(v) => return Flow::Return(v),
                        _ => {}
                    }
                }
            }
            Stmt::While(cond, body) => {
                for _ in 0..MAX_TURNS {
                    if !self.eval(this, cond, l).truth() {
                        break;
                    }
                    match self.stmt(this, body, l, last) {
                        Flow::Break => break,
                        Flow::Return(v) => return Flow::Return(v),
                        _ => {}
                    }
                }
            }
            Stmt::Switch(on, cases) => {
                let on = self.eval(this, on, l);
                let hit = cases.iter().find(|(values, _)| {
                    let values: Vec<Value> = values.iter().map(|v| self.eval(this, v, l)).collect();
                    values.iter().any(|v| v.same(&on))
                });
                for s in hit.or_else(|| cases.iter().find(|c| c.0.is_empty())).map_or(&[][..], |c| &c.1) {
                    match self.stmt(this, s, l, last) {
                        Flow::Next => {}
                        other => return other,
                    }
                }
            }
            Stmt::Return(e) => return Flow::Return(self.eval(this, e, l)),
            Stmt::Break => return Flow::Break,
            Stmt::Continue => return Flow::Continue,
        }
        Flow::Next
    }

    fn eval(&mut self, this: usize, e: &Expr, l: &mut Locals) -> Value {
        if self.budget == 0 {
            return Null;
        }
        self.budget -= 1;
        match e {
            Expr::Null => Null,
            Expr::Func(func) => Value::Func(Rc::new(Closure { func: func.clone(), this, locals: l.clone() })),
            Expr::Num(n) => Num(*n),
            Expr::Bool(b) => Value::Bool(*b),
            Expr::Str(s) => Value::Str(s.clone()),
            Expr::Name(n) => match &**n {
                "this" => Value::Obj(this),
                _ if self.loose.is_some() && !l.contains_key(n) => self.loose_name(this, n),
                _ => {
                    let known = l.get(n).or_else(|| self.objs[this].fields.get(n)).or_else(|| self.globals.get(&**n)).cloned();
                    known.unwrap_or_else(|| match self.class_of(this).and_then(|c| c.funcs.get(n)) {
                        // Função da classe passada adiante (`onEndReached.add(acabou)`).
                        Some(f) => Value::Func(Rc::new(Closure { func: f.clone(), this, locals: Locals::default() })),
                        // `frameWidth` de dentro da classe do próprio sprite.
                        None if self.sprite_of(this).is_some() => self.get(&Value::Obj(this), n),
                        None => Null,
                    })
                }
            },
            Expr::Field(o, name) => {
                if let Some(v) = constant(o, name) {
                    return v;
                }
                if self.loose.is_some()
                    && let Expr::Field(of, when) = &**o
                    && matches!(&**of, Expr::Field(_, k) if &**k == "keys")
                    && let Some(on) = self.keys.state(when)
                    && !on.is_empty()
                {
                    return Value::Bool(if &**name == "ANY" { !on.is_empty() } else { on.has(crate::script_keys::Keys::named(name)) });
                }
                // `FlxG.keys.justPressed.SPACE`
                if matches!(&**o, Expr::Field(_, k) if &**k == "justPressed") {
                    return Value::Bool(self.pressed.is_some_and(|p| Key::named(name) == Some(p)));
                }
                let o = self.eval(this, o, l);
                self.get(&o, name)
            }
            Expr::Index(o, i) => {
                let (o, i) = (self.eval(this, o, l), self.eval(this, i, l));
                match (o, i.num()) {
                    (Value::Obj(g), Some(i)) if i >= 0.0 && matches!(self.objs[g].kind, Kind::Group(_)) => match &self.objs[g].kind {
                        Kind::Group(m) => m.borrow().get(i as usize).cloned().unwrap_or(Null),
                        _ => Null,
                    },
                    (Value::List(v), Some(i)) if i >= 0.0 => v.borrow().get(i as usize).cloned().unwrap_or(Null),
                    _ => Null,
                }
            }
            Expr::Call(f, args) => self.call(this, f, args, l),
            Expr::New(class, args) => {
                let args: Vec<Value> = args.iter().map(|a| self.eval(this, a, l)).collect();
                self.create(class, &args)
            }
            Expr::Pair(_, v) => self.eval(this, v, l),
            Expr::Array(items) => list(items.iter().map(|i| self.eval(this, i, l)).collect()),
            Expr::Object(items) => {
                let fields = items.iter().map(|(k, v)| (k.clone(), self.eval(this, v, l))).collect();
                self.objs.push(Obj { kind: Kind::Plain, fields });
                Value::Obj(self.objs.len() - 1)
            }
            Expr::Unary(op, e) => match (*op, self.eval(this, e, l)) {
                ("!", v) => Value::Bool(!v.truth()),
                ("-", Num(n)) => Num(-n),
                _ => Null,
            },
            Expr::Binary("&&", a, b) => Value::Bool(self.eval(this, a, l).truth() && self.eval(this, b, l).truth()),
            Expr::Binary("||", a, b) => Value::Bool(self.eval(this, a, l).truth() || self.eval(this, b, l).truth()),
            Expr::Binary(op, a, b) => {
                let health = |e: &Expr| matches!(e, Expr::Name(n) if &**n == "health");
                let asks = [health(a), health(b)];
                let (a, b) = (self.eval(this, a, l), self.eval(this, b, l));
                if self.loose.is_some() && asks.contains(&true) && matches!(*op, "<" | ">" | "<=" | ">=") {
                    self.loose_floor(if asks[0] { &b } else { &a });
                }
                binary(op, &a, &b)
            }
            Expr::Ternary(c, a, b) => {
                let pick = if self.eval(this, c, l).truth() { a } else { b };
                self.eval(this, pick, l)
            }
            Expr::Assign(op, target, value) => {
                let mut v = self.eval(this, value, l);
                if self.loose.is_some()
                    && let Expr::Name(n) = &**target
                    && &**n == "health"
                    && !l.contains_key(n)
                {
                    return self.loose_health(op, v);
                }
                // A vida é do jogo: a mudança é anotada, e aqui ela fica como estava.
                if let Expr::Field(o, name) = &**target
                    && &**name == "health"
                    && self.now.is_some()
                    && matches!(self.eval(this, o, l), Value::Obj(id) if id == self.play)
                {
                    if self.is_night() {
                        return self.loose_health(op, v);
                    }
                    match (*op, v.num()) {
                        ("+=", Some(n)) => self.note(Effect::Health(n as f32)),
                        ("-=", Some(n)) => self.note(Effect::Health(-n as f32)),
                        ("=", Some(n)) if n <= 0.0 => self.note(Effect::Kill),
                        _ => {}
                    }
                    return v;
                }
                if *op != "=" {
                    let old = self.eval(this, target, l);
                    v = binary(op.trim_end_matches('='), &old, &v);
                    if matches!(v, Null) {
                        return old; // conta com algo desconhecido: fica como estava
                    }
                }
                self.assign(this, target, v.clone(), l);
                v
            }
        }
    }

    fn assign(&mut self, this: usize, target: &Expr, v: Value, l: &mut Locals) {
        match target {
            Expr::Name(n) => {
                let local = l.contains_key(n);
                if !local && Some(this) == self.screen && v.truth() && self.accepts_at.is_none() && n.to_lowercase().contains("accept") {
                    self.accepts_at = self.now;
                }
                if !local && self.sprite_of(this).is_some() {
                    return self.set(this, n, v);
                }
                if !local && self.loose.is_some() {
                    return self.loose_assign(this, n, v);
                }
                let map = if local { l } else { &mut self.objs[this].fields };
                map.insert(n.clone(), v);
            }
            Expr::Field(o, name) => {
                if let Value::Obj(id) = self.eval(this, o, l) {
                    self.set(id, name, v);
                }
            }
            Expr::Index(o, i) => {
                let (o, i) = (self.eval(this, o, l), self.eval(this, i, l));
                if let (Value::List(items), Some(i)) = (o, i.num().filter(|i| (0.0..4096.0).contains(i)))
                {
                    // Como no Haxe, a lista cresce até caber.
                    let (mut items, i) = (items.borrow_mut(), i as usize);
                    if items.len() <= i {
                        items.resize(i + 1, Null);
                    }
                    items[i] = v;
                }
            }
            _ => {}
        }
    }

    fn get(&self, o: &Value, name: &str) -> Value {
        match o {
            Value::Obj(id) if name == "active" && self.loose.is_some() && matches!(self.objs[*id].kind, Kind::Timer) => {
                Value::Bool(self.timers.iter().any(|t| t.id == *id))
            }
            Value::Str(s) if name == "length" => Num(s.chars().count() as f64),
            Value::List(v) if name == "length" => Num(v.borrow().len() as f64),
            // `FlxTween.num(..., (v) -> x = v.value)`: aqui o tween é o próprio número.
            Num(_) if name == "value" && self.loose.is_some() => o.clone(),
            Value::Obj(id) => {
                let id = *id;
                if let Some(v) = self.objs[id].fields.get(name) {
                    return v.clone();
                }
                match (&self.objs[id].kind, name) {
                    (Kind::Group(m), "members") => Value::List(m.clone()),
                    (Kind::Group(m), "length") => Num(m.borrow().len() as f64),
                    (Kind::Sprite(s), "frameWidth") => Num(s.frame[0]),
                    (Kind::Sprite(s), "frameHeight") => Num(s.frame[1]),
                    (Kind::Video, "bitmap" | "bitmapData" | "onEndReached" | "onFormatSetup") => o.clone(),
                    (Kind::Controls, "ACCEPT" | "ACCEPT_P") => Value::Bool(self.pressed == Some(Key::Accept) || self.keys.control(name)),
                    (Kind::Controls, _) if self.loose.is_some() => Value::Bool(self.keys.control(name)),
                    // `animation.onFinish.add(f)`: quem guarda `f` é a própria `animation`.
                    (Kind::Animation(_), "onFinish") if self.loose.is_some() => o.clone(),
                    (Kind::Animation(s), _) => self.animation_field(id, *s, name),
                    (Kind::Script(_), "camZoom") if id == self.stage => self.stage_zoom(),
                    _ if id == self.play && name == "currentCameraZoom" => self.stage_zoom(),
                    _ => Null,
                }
            }
            _ => Null,
        }
    }

    fn time(&self) -> f64 {
        self.now.unwrap_or(0.0)
    }

    /// Quadro em que a animação atual está e se já acabou.
    fn anim_state(&self, s: &Sprite) -> (u32, bool) {
        let Some((_, a)) = s.anims.iter().find(|a| Some(&a.0) == s.playing.as_ref()) else { return (0, false) };
        let at = u64::from(s.first) + ((self.time() - s.started).max(0.0) / 1000.0 * f64::from(a.fps) + 1e-6) as u64;
        let len = s.length.max(1) as u64;
        if a.looped { ((at % len) as u32, false) } else { (at.min(len - 1) as u32, s.length > 0 && at >= len) }
    }

    /// `animation.curAnim` é a própria `animation`: os campos que os scripts leem são os mesmos.
    fn animation_field(&self, id: usize, sprite: usize, name: &str) -> Value {
        let Some(s) = self.sprite_of(sprite) else { return Null };
        let Some(playing) = &s.playing else { return Null };
        match name {
            "curAnim" => Value::Obj(id),
            "name" => Value::Str(playing.clone()),
            "finished" => Value::Bool(self.anim_state(s).1),
            "curFrame" | "frameIndex" => Num(f64::from(self.anim_state(s).0)),
            _ => Null,
        }
    }

    /// Quando a animação atual acaba, se ela acaba e alguém ainda não foi avisado.
    fn anim_end(&self, id: usize) -> Option<f64> {
        let s = self.sprite_of(id).filter(|s| !s.ended && s.length > 0)?;
        let (_, a) = s.anims.iter().find(|a| Some(&a.0) == s.playing.as_ref()).filter(|a| !a.1.looped)?;
        let left = (s.length as f64 - f64::from(s.first)).max(1.0);
        Some(s.started + left / f64::from(a.fps) * 1000.0)
    }

    fn stage_zoom(&self) -> Value {
        if let Value::Obj(d) = self.field(self.stage, "_data") { self.field(d, "cameraZoom") } else { Null }
    }

    fn set(&mut self, id: usize, name: &Rc<str>, v: Value) {
        if self.loose.is_some() && self.loose_set(id, name, &v) {
            return;
        }
        if matches!(self.objs[id].kind, Kind::Sprite(_)) {
            match (&**name, &v) {
                ("frames", Value::Sheet(s)) => return self.set_graphic(id, &s.clone(), true),
                ("frames" | "animation" | "scale" | "offset" | "scrollFactor" | "velocity", _) => return,
                // Conta com algo desconhecido não tira o sprite do lugar.
                ("x" | "y" | "width" | "height" | "alpha" | "zIndex", v) if v.num().is_none() => return,
                _ => {}
            }
        }
        if let (Kind::Animation(s), "curFrame", Some(n)) = (&self.objs[id].kind, &**name, v.num()) {
            let (s, now) = (*s, self.time());
            if let Some(s) = self.sprite_mut(s) {
                (s.first, s.started) = (n.max(0.0) as u32, now);
            }
            return;
        }
        match (&**name, &v) {
            ("danceEvery", Num(n)) => self.act(id, Act::DanceEvery(n.round().clamp(0.0, 1000.0) as i64)),
            ("idleSuffix", Value::Str(s)) => self.act(id, Act::IdleSuffix(s.to_string())),
            _ => {}
        }
        if matches!(self.objs[id].kind, Kind::Point) && v.num().is_none() {
            return;
        }
        self.objs[id].fields.insert(name.clone(), v);
    }

    /// Anota uma ordem a um personagem, com a música andando.
    fn act(&mut self, id: usize, act: Act) {
        if self.now.is_some() && !self.updating && self.sprite_of(id).is_some_and(|s| s.character.is_some()) {
            self.acts.push((id, act));
        }
    }

    /// `fade(cor, segundos = 1, clareia = false, ao terminar, força = false)` do Flixel: um pedido novo, sem forçar, não
    /// interrompe o que está andando.
    fn fade(&mut self, camera: usize, screen: bool, args: &[Value]) {
        let Some(now) = self.now else { return };
        if self.fades.iter().any(|f| f.camera == camera) && !args.get(4).is_some_and(Value::truth) {
            return;
        }
        let rgb = args.first().and_then(Value::num).unwrap_or(0.0) as u64;
        let seconds = args.get(1).and_then(Value::num).unwrap_or(1.0).clamp(0.0, 600.0);
        self.fades.retain(|f| f.camera != camera);
        self.fades.push(Fade { camera, until: now + seconds * 1000.0, done: args.get(3).cloned().unwrap_or(Null) });
        let change = Change::Fade { screen, color: [(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8], clears: args.get(2).is_some_and(Value::truth) };
        self.faded.push(Cue { at_ms: now, seconds: seconds as f32, ease: Ease::Linear, repeat: Repeat::Once, from: None, change });
    }

    /// Pergunta ao `onNoteHit` da música com que sufixo cada lado canta agora. A pergunta não deixa rastro na fila de eventos.
    fn ask_singing(&mut self, song: usize) {
        for who in [PLAYER, OPPONENT] {
            let (timers, added, fades, tweens) = (self.timers.len(), self.added.len(), self.fades.len(), self.tweens.len());
            let data = Value::Obj(self.object(Kind::Note { player: who == PLAYER }, Vec::new()));
            let note = Value::Obj(self.object(Kind::Plain, vec![("noteData", data), ("kind", text(""))]));
            let event = Value::Obj(self.object(Kind::Plain, vec![("note", note)]));
            let before = std::mem::take(&mut self.acts);
            self.call_script(song, "onNoteHit", vec![event]);
            let asked = std::mem::replace(&mut self.acts, before);
            self.timers.truncate(timers);
            self.added.truncate(added);
            self.fades.truncate(fades);
            self.tweens.truncate(tweens);
            let id = self.cast[who];
            let suffix = asked.into_iter().find_map(|(i, a)| match a {
                Act::SingSuffix(s) if Some(i) == id => Some(s),
                _ => None,
            });
            let suffix = suffix.unwrap_or_default();
            if let Some(id) = id.filter(|_| suffix != self.sings[who]) {
                self.sings[who].clone_from(&suffix);
                self.act(id, Act::SingSuffix(suffix));
            }
        }
    }

    fn create(&mut self, class: &str, args: &[Value]) -> Value {
        if self.loose.is_some()
            && let Some(v) = self.loose_create(class, args)
        {
            return v;
        }
        let n = |i: usize| args.get(i).and_then(Value::num);
        match class {
            "FlxSprite" | "FunkinSprite" | "StageProp" => {
                let id = self.sprite(n(0).unwrap_or(0.0), n(1).unwrap_or(0.0));
                if let Some(Value::Str(image)) = args.get(2) {
                    self.set_graphic(id, &image.clone(), false);
                }
                Value::Obj(id)
            }
            "FlxBackdrop" => {
                let id = self.sprite(0.0, 0.0);
                if let Some(Value::Str(image)) = args.first() {
                    self.set_graphic(id, &image.clone(), false);
                }
                // `FlxAxes`: X = 0x01, Y = 0x10, XY = 0x11 (o padrão).
                let axes = n(1).map_or(0x11, |a| a as u32);
                if let Some(s) = self.sprite_mut(id) {
                    s.repeat = [axes & 0x01 != 0, axes & 0x10 != 0];
                }
                Value::Obj(id)
            }
            "FlxPoint" => self.point(n(0).unwrap_or(0.0), n(1).unwrap_or(0.0)),
            c if c.ends_with("Group") => Value::Obj(self.object(Kind::Group(Rc::default()), Vec::new())),
            "FlxText" => {
                let id = self.sprite(n(0).unwrap_or(0.0), n(1).unwrap_or(0.0));
                let words = args.get(3).and_then(Value::text).unwrap_or_else(|| "".into());
                let size = n(4).unwrap_or(8.0);
                self.reset_size(id, [n(2).filter(|w| *w > 0.0).unwrap_or(SCREEN[0]), size * 1.25]);
                self.objs[id].fields.insert("text".into(), Value::Str(words));
                if let Some(s) = self.sprite_mut(id) {
                    s.text = Some((size as f32, [255; 3], false));
                }
                Value::Obj(id)
            }
            "FunkinVideoSprite" | "FlxVideoSprite" => Value::Obj(self.object(Kind::Video, Vec::new())),
            "PlayState" => {
                self.reborn = true;
                Null
            }
            "FlxTimer" => Value::Obj(self.object(Kind::Timer, Vec::new())),
            "FlxSound" | "FunkinSound" => {
                let id = self.object(Kind::Tune, vec![("volume", Num(1.0)), ("pitch", Num(1.0))]);
                self.tunes.push(id);
                Value::Obj(id)
            }
            "FlxCamera" => Value::Obj(self.object(Kind::Camera { world: false }, Vec::new())),
            _ => Value::Obj(self.object(Kind::Plain, Vec::new())),
        }
    }

    fn call(&mut self, this: usize, f: &Expr, args: &[Expr], l: &mut Locals) -> Value {
        let mut values = |w: &mut Self| -> Vec<Value> { args.iter().map(|a| w.eval(this, a, l)).collect() };
        match f {
            Expr::Name(name) if self.loose.is_some() => {
                let args = values(self);
                let kept = l.get(name).cloned();
                self.loose_call(this, name, kept, args)
            }
            Expr::Name(name) => {
                let args = values(self);
                let own = self.class_of(this).is_some_and(|c| c.funcs.contains_key(name));
                if !own && self.sprite_of(this).is_some() {
                    if &**name == "super" {
                        for (f, v) in ["x", "y"].into_iter().zip(&args) {
                            self.put(this, f, v.num().unwrap_or(0.0));
                        }
                        return Null;
                    }
                    return self.sprite_method(this, name, &args);
                }
                // `getDad()` sem dono, num script de cenário, é o método herdado de `Stage`.
                if !own && this == self.stage {
                    return self.stage_method(name, args);
                }
                if !own
                    && &**name == "playAnimation"
                    && let Some(h) = &mut self.heard
                {
                    h.name = args.first().and_then(Value::text);
                    return Null;
                }
                if !own && Some(this) == self.screen {
                    match (&**name, args.last()) {
                        ("add" | "insert", Some(Value::Obj(what))) => self.added.push((Owner::Death, *what)),
                        ("openSubState", _) => self.switched += 1,
                        _ => {}
                    }
                    return Null;
                }
                self.call_script(this, name, args)
            }
            Expr::Field(o, name) => {
                if &**name == "anyJustPressed" {
                    let key = args.first().and_then(|a| self.key_of(this, a, l));
                    return Value::Bool(key.is_some() && key == self.pressed || self.any_key(this, "justPressed", args, l));
                }
                if self.loose.is_some() && let Some(when) = [("anyPressed", "pressed"), ("anyJustReleased", "justReleased")].iter().find(|w| w.0 == &**name) {
                    return Value::Bool(self.any_key(this, when.1, args, l));
                }
                let args = values(self);
                if let Some(h) = &mut self.heard
                    && matches!(&**o, Expr::Name(s) if &**s == "super")
                    && &**name == "playAnimation"
                {
                    h.name = args.first().and_then(Value::text);
                    return Null;
                }
                if self.loose.is_some()
                    && let Expr::Name(class) = &**o
                    && let Some(v) = self.loose_static(class, name, &args)
                {
                    return v;
                }
                if let Expr::Name(class) = &**o
                    && let Some(v) = self.call_static(class, name, &args)
                {
                    return v;
                }
                let o = self.eval(this, o, l);
                self.method(&o, name, args)
            }
            _ => Null,
        }
    }

    /// `FlxG.keys.anyJustPressed([FlxKey.Z, 'SPACE'])` com o teclado de verdade.
    fn any_key(&mut self, this: usize, when: &str, args: &[Expr], l: &mut Locals) -> bool {
        let Some(on) = self.keys.state(when).filter(|k| !k.is_empty()) else { return false };
        let named = |w: &mut Self, e: &Expr, l: &mut Locals| match e {
            Expr::Field(_, n) => on.has(crate::script_keys::Keys::named(n)),
            e => w.eval(this, e, l).text().is_some_and(|n| on.has(crate::script_keys::Keys::named(&n))),
        };
        match args.first() {
            Some(Expr::Array(all)) => all.iter().any(|e| named(self, e, l)),
            Some(e) => named(self, e, l),
            None => false,
        }
    }

    /// Funções de classe. `None` = não é uma conhecida.
    fn call_static(&mut self, class: &str, name: &str, args: &[Value]) -> Option<Value> {
        let n = |i: usize| args.get(i).and_then(Value::num);
        let num = |v: Option<f64>| Some(v.map_or(Null, Num));
        match (class, name) {
            ("Std", "int") => num(n(0).map(f64::trunc)),
            ("Std", "parseFloat" | "parseInt") => num(args.first().and_then(Value::text).and_then(|s| s.trim().parse().ok())),
            ("Std", "string") => Some(text(&show(args.first().unwrap_or(&Null)))),
            ("Math", f) => num(match f {
                "abs" => n(0).map(f64::abs),
                "floor" => n(0).map(f64::floor),
                "ceil" => n(0).map(f64::ceil),
                "round" => n(0).map(f64::round),
                "sin" => match (&mut self.sine, n(0)) {
                    (Some((v, asked)), Some(x)) => {
                        *asked = Some(x);
                        Some(*v)
                    }
                    (_, x) => x.map(f64::sin),
                },
                "random" => Some(f64::from(self.rng.next_f32())),
                "pow" => n(0).zip(n(1)).map(|(a, b)| a.powf(b)),
                "cos" => n(0).map(f64::cos),
                "sqrt" => n(0).map(f64::sqrt),
                "min" => n(0).zip(n(1)).map(|(a, b)| a.min(b)),
                "max" => n(0).zip(n(1)).map(|(a, b)| a.max(b)),
                _ => None,
            }),
            ("Paths", "image") => Some(library_path(args).map_or(Null, |p| text(&p))),
            ("Paths", "getSparrowAtlas") => Some(library_path(args).map_or(Null, |p| Value::Sheet(p.as_str().into()))),
            ("CharacterDataParser" | "CharacterRegistry", "fetchCharacter") => {
                let id = args.first().and_then(Value::text)?;
                Some(self.character(&id).map_or(Null, Value::Obj))
            }
            ("ModuleHandler", "getModule") => {
                let id = args.first().and_then(Value::text)?;
                let known = self.modules.get(&*id).copied();
                Some(known.or_else(|| self.borrow_module(&id)).map_or(Null, Value::Obj))
            }
            ("Paths", "sound" | "music") => {
                Some(library_path(args).map_or(Null, |p| text(&moves::sound_path(name, &p))))
            }
            ("Paths", "inst") => Some(args.first().and_then(Value::text).map_or(Null, Value::Str)),
            ("System" | "Sys", "exit") => {
                self.quits = true;
                Some(Null)
            }
            // `Std.isOfType(objeto, Classe)`: só entre objetos que dizem a classe.
            ("Std", "isOfType") => {
                let class = |v: Option<&Value>| if let Some(Value::Obj(id)) = v { self.field(*id, "class").text() } else { None };
                let (a, b) = (class(args.first()), class(args.get(1)));
                Some(Value::Bool(a.is_some() && a == b))
            }
            // `FlxTween.angle(sprite, de, para, segundos, opções)`
            ("FlxTween", "angle") => {
                if let (Some(Value::Obj(id)), Some(from), Some(to)) = (args.first(), n(1), n(2)) {
                    self.put(*id, "angle", from);
                    let goal = Value::Obj(self.object(Kind::Plain, vec![("angle", Num(to))]));
                    let seconds = args.get(3).cloned().unwrap_or(Null);
                    self.tween(&[args[0].clone(), goal, seconds, args.get(4).cloned().unwrap_or(Null)]);
                }
                Some(Null)
            }
            // Numa tela de derrota, o que um número anda até o fim: a velocidade da música.
            ("FlxTween", "num") if self.defeated => {
                if let (Some(f @ Value::Func(_)), Some(to)) = (args.get(4), n(1)) {
                    self.put(self.play, "tweened", n(2).unwrap_or(1.0));
                    self.call_value(&f.clone(), vec![Num(to)]);
                }
                Some(Null)
            }
            ("Paths", "videos" | "video") => Some(args.first().and_then(Value::text).map_or(Null, Value::Str)),
            ("ScriptedMusicBeatSubState" | "ScriptedMusicBeatState", "init") => Some(self.open_class(args).map_or(Null, Value::Obj)),
            // Sprite com classe própria. Sem a classe, a caixa dele não importa: só o que os scripts leem e mudam.
            ("ScriptedFlxSprite", "init") => {
                if let Some(id) = self.spawn(args.to_vec()) {
                    return Some(Value::Obj(id));
                }
                let id = self.sprite(n(args.len().saturating_sub(3)).unwrap_or(0.0), 0.0);
                Some(Value::Obj(id))
            }
            ("StringTools", "replace") => {
                let t = |i: usize| args.get(i).and_then(Value::text);
                let (s, from, to) = (t(0)?, t(1)?, t(2)?);
                Some(if from.is_empty() { Value::Str(s) } else { text(&s.replace(&*from, &to)) })
            }
            ("StringTools", "contains") => {
                let (a, b) = (args.first().and_then(Value::text)?, args.get(1).and_then(Value::text)?);
                Some(Value::Bool(a.contains(&*b)))
            }
            // `FlxTimer.wait(segundos, função)`
            ("FlxTimer", "wait") => {
                let id = self.object(Kind::Timer, Vec::new());
                self.start_timer(id, args);
                Some(Value::Obj(id))
            }
            ("FlxTween", "tween") => {
                self.tween(args);
                Some(Null)
            }
            _ => None,
        }
    }

    fn start_timer(&mut self, id: usize, args: &[Value]) {
        // Na montagem não há música andando: o que esperar aqui é a abertura, que não é imitada.
        let Some(now) = self.now else { return };
        let every = args.first().and_then(Value::num).unwrap_or(1.0).clamp(0.0, 600.0) * 1000.0;
        let left = match args.get(2).and_then(Value::num).unwrap_or(1.0) {
            n if n < 1.0 => None,
            n => Some(n as u32),
        };
        self.timers.retain(|t| t.id != id);
        if let Some(run @ Value::Func(_)) = args.get(1)
            && self.timers.len() < 256
        {
            let live = self.loose.as_ref().is_some_and(|l| l.live);
            self.timers.push(Timer { id, live, due: now + every, every, left, run: run.clone() });
        }
    }

    /// `FlxTween.tween(objeto, {campo: valor}, segundos, opções)`: o mundo já fica com o valor final, e a foto diz como chegar.
    fn tween(&mut self, args: &[Value]) {
        let (Some(Value::Obj(id)), Some(Value::Obj(goal))) = (args.first(), args.get(1)) else { return };
        let (id, seconds) = (*id, args.get(2).and_then(Value::num).unwrap_or(1.0).clamp(0.0, 600.0) as f32);
        let option = |w: &Self, name: &str| if let Some(Value::Obj(o)) = args.get(3) { w.field(*o, name) } else { Null };
        let ease = option(self, "ease").text().map_or(Ease::Linear, |e| Ease::parse(&e, ""));
        let delay = option(self, "startDelay").num().unwrap_or(0.0).clamp(0.0, 600.0) as f32;
        // `FlxTweenType`: PERSIST 1, LOOPING 2, PINGPONG 4, ONESHOT 8, BACKWARD 16.
        let repeat = match option(self, "type").num().unwrap_or(8.0) as i64 {
            2 => Repeat::Loop,
            4 => Repeat::PingPong,
            _ => Repeat::Once,
        };
        let goal: Vec<(Rc<str>, Value)> = self.objs[*goal].fields.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        for (field, v) in goal {
            let (Some(to), from) = (v.num(), self.get(&Value::Obj(id), &field).num()) else { continue };
            self.set(id, &field, v);
            self.tweens.push(Tween { id, field, from: from.unwrap_or(to), to, seconds, delay, ease, repeat });
        }
    }

    fn method(&mut self, o: &Value, name: &str, args: Vec<Value>) -> Value {
        let id = match o {
            Value::Str(s) => {
                let arg = args.first().and_then(Value::text);
                return match (name, arg) {
                    ("toLowerCase", _) => text(&s.to_lowercase()),
                    ("toUpperCase", _) => text(&s.to_uppercase()),
                    ("startsWith", Some(a)) => Value::Bool(s.starts_with(&*a)),
                    ("endsWith", Some(a)) => Value::Bool(s.ends_with(&*a)),
                    ("contains", Some(a)) => Value::Bool(s.contains(&*a)),
                    ("substr", _) => {
                        let n = |i: usize| args.get(i).and_then(Value::num).map(|v| v.max(0.0) as usize);
                        text(&s.chars().skip(n(0).unwrap_or(0)).take(n(1).unwrap_or(usize::MAX)).collect::<String>())
                    }
                    _ => Null,
                };
            }
            Value::List(v) if name == "filter" && self.loose.is_some() => {
                let all = v.borrow().clone();
                let keep = args.into_iter().next().unwrap_or(Null);
                let kept = all.into_iter().filter(|x| self.ask(&keep, vec![x.clone()]).truth()).collect();
                return Value::List(Rc::new(RefCell::new(kept)));
            }
            Value::List(v) => return list_method(v, name, args),
            Value::Obj(id) => *id,
            _ => return Null,
        };
        if self.loose.is_some()
            && let Some(v) = self.loose_method(id, name, &args)
        {
            return v;
        }
        match &self.objs[id].kind {
            Kind::Point => {
                if matches!(name, "set" | "setPosition") {
                    let x = args.first().map_or(Some(0.0), Value::num);
                    let y = args.get(1).map_or(x, Value::num);
                    if let (Some(x), Some(y)) = (x, y) {
                        self.put(id, "x", x);
                        self.put(id, "y", y);
                    }
                }
                Null
            }
            Kind::Animation(sprite) => {
                let sprite = *sprite;
                self.animation_method(sprite, name, &args)
            }
            Kind::Group(m) => {
                if name == "add"
                    && let Some(v) = args.first()
                {
                    m.borrow_mut().push(v.clone());
                }
                Null
            }
            Kind::Sprite(s) => match (name, args.first().and_then(Value::text)) {
                ("scriptGet", Some(n)) => self.get(o, &n),
                ("scriptSet", Some(n)) => {
                    if let Some(v) = args.get(1) {
                        self.set(id, &n, v.clone());
                    }
                    Null
                }
                ("scriptCall", Some(f)) => {
                    let pass = if let Some(Value::List(v)) = args.get(1) { v.borrow().clone() } else { Vec::new() };
                    self.call_script(id, &f, pass)
                }
                _ if s.class.as_ref().is_some_and(|c| c.funcs.contains_key(name)) => self.call_script(id, name, args),
                _ => self.sprite_method(id, name, &args),
            },
            Kind::Tune => {
                let n = |i: usize| args.get(i).and_then(Value::num);
                match name {
                    "loadEmbedded" | "loadStream" => {
                        let song = args.first().and_then(Value::text).map_or(Null, Value::Str);
                        self.objs[id].fields.insert("song".into(), song);
                        return o.clone();
                    }
                    // `fadeOut(segundos, volume final)`
                    "fadeOut" => {
                        let (s, to) = (n(0).unwrap_or(1.0), n(1).unwrap_or(0.0));
                        self.put(id, "seconds", s);
                        self.put(id, "volume", to);
                    }
                    "play" => self.put(id, "played", 1.0),
                    "stop" => self.put(id, "played", 0.0),
                    _ => {}
                }
                Null
            }
            Kind::Camera { world } => {
                let n = |i: usize, or: f64| args.get(i).and_then(Value::num).unwrap_or(or) as f32;
                match name {
                    "fade" => self.fade(id, !*world, &args),
                    "shake" => self.note(Effect::Shake(n(0, 0.05).clamp(0.0, 0.05), n(1, 0.5).clamp(0.0, 2.0))),
                    _ => {}
                }
                Null
            }
            Kind::Note { player } => match name {
                "getMustHitNote" => Value::Bool(*player),
                "getDirection" => Num(0.0),
                _ => Null,
            },
            Kind::Video => {
                match name {
                    "load" => {
                        let looped = matches!(args.get(1), Some(Value::List(l)) if l.borrow().iter().any(|o| o.text().is_some_and(|o| o.contains("input-repeat"))));
                        let f = &mut self.objs[id].fields;
                        f.insert("source".into(), args.into_iter().next().unwrap_or(Null));
                        f.insert("looped".into(), Value::Bool(looped));
                        return Value::Bool(true);
                    }
                    // `bitmap.onEndReached.add(função)`: a última vale (`onFormatSetup` é o mesmo objeto, e vem com um `if`).
                    "add" => {
                        if let Some(f @ Value::Func(_)) = args.first() {
                            self.ends.push((id, f.clone()));
                        }
                    }
                    "play" => {
                        let now = self.now.map_or(Null, Num);
                        self.objs[id].fields.insert("since".into(), now);
                    }
                    _ => {}
                }
                Null
            }
            Kind::Talks if name == "fetchEntry" => {
                let which = args.into_iter().next().unwrap_or(Null);
                Value::Obj(self.object(Kind::Talk, vec![("id", which), ("alive", Value::Bool(true))]))
            }
            Kind::Sound => {
                let (path, volume) = (args.first().and_then(Value::text), args.get(1).and_then(Value::num).unwrap_or(1.0) as f32);
                match (name, path) {
                    ("play", Some(p)) => self.note(Effect::Sound(p.to_string(), volume.clamp(0.0, 1.0))),
                    ("playMusic", Some(p)) => self.note(Effect::Music(p.to_string())),
                    _ => {}
                }
                Null
            }
            Kind::Script(_) => match name {
                "scriptGet" => args.first().and_then(Value::text).map_or(Null, |n| self.get(o, &n)),
                "scriptSet" => {
                    if let (Some(n), Some(v)) = (args.first().and_then(Value::text), args.get(1)) {
                        self.objs[id].fields.insert(n, v.clone());
                    }
                    Null
                }
                "scriptCall" => {
                    let Some(f) = args.first().and_then(Value::text) else { return Null };
                    let pass = if let Some(Value::List(v)) = args.get(1) { v.borrow().clone() } else { Vec::new() };
                    self.call_script(id, &f, pass)
                }
                _ if id == self.stage => self.stage_method(name, args),
                _ => self.call_script(id, name, args),
            },
            Kind::Timer => {
                match name {
                    "start" => self.start_timer(id, &args),
                    "cancel" | "destroy" => self.timers.retain(|t| t.id != id),
                    _ => {}
                }
                Value::Obj(id)
            }
            Kind::Death => {
                if let ("add", Some(Value::Obj(what))) = (name, args.first()) {
                    self.added.push((Owner::Death, *what));
                }
                Null
            }
            Kind::Plain if name == "play" && self.heard.is_some() => {
                let frame = args.get(3).and_then(Value::num);
                if let Some(h) = &mut self.heard {
                    h.frame = frame;
                }
                Null
            }
            Kind::Plain if name == "fetchEntry" => {
                let same = args.first().is_some_and(|a| a.same(&self.field(self.stage, "id")));
                if same { Value::Obj(self.stage) } else { Null }
            }
            Kind::Plain if id == self.play && matches!(name, "add" | "insert") => {
                if let Some(Value::Obj(what)) = args.last() {
                    self.added.push((Owner::Play, *what));
                }
                Null
            }
            Kind::Plain if id == self.play && name == "remove" => self.remove(&args),
            // `event.cancel()`
            Kind::Plain if matches!(name, "cancel" | "cancelEvent") => {
                self.objs[id].fields.insert("cancelled".into(), Value::Bool(true));
                Null
            }
            Kind::Plain if matches!(name, "openSubState" | "switchState") => {
                self.switched += 1;
                if let Some(Value::Obj(what)) = args.first()
                    && self.screen == Some(*what)
                {
                    self.objs[*what].fields.insert("opened".into(), Value::Bool(name == "switchState"));
                }
                Null
            }
            // Sorteio (`FlxG.random`): a semente é da música, então ela corre igual toda vez.
            Kind::Plain if matches!(name, "int" | "float") => {
                let n = |i: usize, or: f64| args.get(i).and_then(Value::num).unwrap_or(or);
                let (low, high, r) = (n(0, 0.0), n(1, 1.0), f64::from(self.rng.next_f32()));
                Num(if name == "int" { (low + r * (high - low + 1.0)).floor().min(high).max(low) } else { low + r * (high - low) })
            }
            Kind::Plain if name == "getObject" && self.loose.is_some() => {
                let Some(Value::List(l)) = args.first() else { return Null };
                let all = l.borrow();
                let i = (f64::from(self.rng.next_f32()) * all.len() as f64) as usize;
                all.get(i.min(all.len().saturating_sub(1))).cloned().unwrap_or(Null)
            }
            Kind::Plain if name == "bool" => {
                let chance = args.first().and_then(Value::num).unwrap_or(50.0);
                Value::Bool(f64::from(self.rng.next_f32()) * 100.0 < chance)
            }
            _ => Null,
        }
    }

    fn remove(&mut self, args: &[Value]) -> Value {
        if let Some(Value::Obj(what)) = args.first() {
            self.added.retain(|(_, id)| id != what);
        }
        Null
    }

    fn stage_method(&mut self, name: &str, args: Vec<Value>) -> Value {
        let who = match name {
            "getBoyfriend" => PLAYER,
            "getDad" | "getOpponent" => OPPONENT,
            "getGirlfriend" => GIRLFRIEND,
            "add" => {
                if let Some(Value::Obj(what)) = args.first() {
                    self.added.push((Owner::Stage, *what));
                }
                return Null;
            }
            "remove" => return self.remove(&args),
            "addCharacter" => {
                let who = args.get(1).and_then(Value::text);
                if let (Some(Value::Obj(c)), Some(who)) = (args.first(), who) {
                    let i = match &*who {
                        "BF" => PLAYER,
                        "DAD" => OPPONENT,
                        _ => GIRLFRIEND,
                    };
                    // Quem entra herda o lugar e a câmera de quem estava lá, até o script dizer outros.
                    if let Some(old) = self.cast[i] {
                        for f in ["x", "y"] {
                            let v = self.number(old, f);
                            self.put(*c, f, v);
                        }
                        let focus = self.pair(old, "cameraFocusPoint");
                        self.put_pair(*c, "cameraFocusPoint", focus);
                    }
                    self.cast[i] = Some(*c);
                }
                return Null;
            }
            _ => return self.call_script(self.stage, name, args),
        };
        self.cast[who].map_or(Null, Value::Obj)
    }

    fn animation_method(&mut self, id: usize, name: &str, args: &[Value]) -> Value {
        let word = |i: usize| args.get(i).and_then(Value::text);
        // `addByIndices(nome, prefixo, índices, "", fps, repete)`
        let at = match name {
            "addByPrefix" => 2,
            "addByIndices" => 4,
            _ => 0,
        };
        let looped = !matches!(args.get(at + 1), Some(Value::Bool(false)));
        let fps = args.get(at).and_then(Value::num).filter(|f| *f > 0.0).unwrap_or(24.0) as f32;
        let mut frame = None;
        let (now, state) = (self.time(), self.sprite_of(id).map_or((0, false), |s| self.anim_state(s)));
        if let Some(s) = self.sprite_mut(id) {
            if at > 0 {
                if let (Some(n), Some(prefix)) = (word(0), word(1)) {
                    s.anims.retain(|a| a.0 != n);
                    s.anims.push((n, SetupAnim { prefix: prefix.to_string(), fps, looped, indices: Vec::new() }));
                }
            } else if name == "play"
                && let Some(anim) = word(0)
            {
                // Sem `force`, a que já toca continua.
                if !args.get(1).is_some_and(Value::truth) && s.playing.as_ref() == Some(&anim) && !state.1 {
                    return Null;
                }
                s.plays += 1;
                (s.started, s.ended) = (now, false);
                s.playing = Some(anim);
                let prefix = s.anims.iter().find(|a| Some(&a.0) == s.playing.as_ref()).map(|a| a.1.prefix.clone());
                frame = prefix.map(|p| (s.image.clone(), p));
            }
        }
        if let Some((image, prefix)) = &frame {
            let length = self.art.frames(image, prefix);
            let first = args.get(3).and_then(Value::num).unwrap_or(0.0).max(0.0) as u32;
            if let Some(s) = self.sprite_mut(id) {
                s.length = length;
                s.first = first.min(length.saturating_sub(1) as u32);
            }
        }
        if let Some((image, prefix)) = frame
            && let Some(size) = self.art.sheet(&image, Some(&prefix))
            && let Some(s) = self.sprite_mut(id)
        {
            s.frame = size.map(f64::from);
        }
        Null
    }

    fn sprite_method(&mut self, id: usize, name: &str, args: &[Value]) -> Value {
        let n = |i: usize| args.get(i).and_then(Value::num);
        match name {
            "overlaps" => {
                return match args.first() {
                    Some(Value::Obj(o)) if self.sprite_of(*o).is_some() => Value::Bool(self.overlap(id, *o)),
                    _ => Value::Bool(false),
                };
            }
            "loadGraphic" => {
                match args.first() {
                    Some(Value::Str(image)) => self.set_graphic(id, &image.clone(), false),
                    // Mostra um vídeo: sem ele, sobraria o retângulo que o script usa de molde.
                    Some(Value::Obj(v)) if matches!(self.objs[*v].kind, Kind::Video) => {
                        let v = *v;
                        if let Some(s) = self.sprite_mut(id) {
                            s.video = Some(v);
                        }
                    }
                    _ => {}
                }
                return Value::Obj(id);
            }
            "makeGraphic" | "makeSolidColor" => {
                let size = [n(0).unwrap_or(0.0), n(1).unwrap_or(0.0)];
                self.reset_size(id, size);
                let color = n(2).map(|c| c as i64 as u32);
                let rgb = color.unwrap_or(0xFFFF_FFFF);
                // `0x99000000`: a cor leva a transparência junto.
                if self.loose.is_some() {
                    self.objs[id].fields.insert("@ink".into(), Num(f64::from(rgb >> 24) / 255.0));
                }
                if let Some(s) = self.sprite_mut(id) {
                    (s.image, s.sheet) = (String::new(), false);
                    s.solid = Some([(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8]);
                }
                return Value::Obj(id);
            }
            "setGraphicSize" => {
                let frame = self.sprite_of(id).map_or([0.0; 2], |s| s.frame);
                let (w, h) = (n(0).unwrap_or(0.0), n(1).unwrap_or(0.0));
                if (w <= 0.0 && h <= 0.0) || frame.contains(&0.0) {
                    return Null;
                }
                let (sx, sy) = (w / frame[0], h / frame[1]);
                self.put_pair(id, "scale", [if w > 0.0 { sx } else { sy }, if h > 0.0 { sy } else { sx }]);
            }
            "updateHitbox" => self.update_hitbox(id),
            "setPosition" => {
                for (f, v) in ["x", "y"].into_iter().zip([n(0), n(1)]) {
                    if let Some(v) = v {
                        self.put(id, f, v);
                    }
                }
            }
            "screenCenter" => {
                let axes = n(0).map_or(0x11, |a| a as u32);
                for (f, size, bit, full) in [("x", "width", 0x01, SCREEN[0]), ("y", "height", 0x10, SCREEN[1])] {
                    if axes & bit != 0 {
                        let v = (full - self.number(id, size)) / 2.0;
                        self.put(id, f, v);
                    }
                }
            }
            "getMidpoint" | "getGraphicMidpoint" => {
                let [x, y] = self.midpoint(id);
                return self.point(x, y);
            }
            "dance" => {
                if let Some(s) = self.sprite_mut(id).filter(|s| s.character.is_some()) {
                    (s.playing, s.ended) = (None, true);
                }
            }
            "playAnimation" => {
                if let Some(anim) = args.first().and_then(Value::text) {
                    self.pose(id, &anim);
                    self.act(id, Act::Play(anim.to_string(), args.get(1).is_some_and(Value::truth)));
                }
            }
            // `playSingAnimation(direção, erro, sufixo)`
            "playSingAnimation" => {
                let suffix = args.get(2).and_then(Value::text).filter(|s| !s.is_empty()).map_or(String::new(), |s| format!("-{s}"));
                self.act(id, Act::SingSuffix(suffix));
            }
            // `setFormat(fonte, tamanho, cor, alinhamento)`
            "setFormat" => {
                let (size, rgb) = (n(1).unwrap_or(8.0), n(2).unwrap_or(16_777_215.0) as i64 as u32);
                let centered = args.get(3).and_then(Value::text).is_some_and(|a| a.eq_ignore_ascii_case("center"));
                if let Some(s) = self.sprite_mut(id).filter(|s| s.text.is_some()) {
                    s.text = Some((size as f32, [(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8], centered));
                    let width = s.frame[0];
                    self.reset_size(id, [width, size * 1.25]);
                }
            }
            "kill" => {
                self.objs[id].fields.insert("visible".into(), Value::Bool(false));
            }
            _ => {}
        }
        Null
    }

    /// Um personagem passa a tocar `anim`: quem espera pelo fim dela (`finishCallback`) precisa saber quanto ela dura.
    fn pose(&mut self, id: usize, anim: &Rc<str>) {
        let Some(name) = self.sprite_of(id).and_then(|s| Some(s.character.as_ref()?.0.clone())) else { return };
        let (now, known) = (self.time(), self.art.pose(&name, anim));
        let Some(s) = self.sprite_mut(id) else { return };
        let (length, fps, looped) = known.unwrap_or((0, 24.0, false));
        s.anims.retain(|a| a.0 != *anim);
        s.anims.push((anim.clone(), SetupAnim { prefix: String::new(), fps, looped, indices: Vec::new() }));
        (s.playing, s.started, s.first, s.length, s.ended) = (Some(anim.clone()), now, 0, length, false);
    }

    // -------------------------------------------------------------------------------------------- resultado

    /// Está só numa câmera que não é a do mundo?
    fn on_hud(&self, id: usize) -> bool {
        let Value::List(v) = self.field(id, "cameras") else { return false };
        let v = v.borrow();
        !v.is_empty() && v.iter().all(|c| matches!(c, Value::Obj(o) if !matches!(self.objs[*o].kind, Kind::Camera { world: true })))
    }

    /// Sprites em cena, com o `zIndex` (o do grupo vale para os membros), na ordem de desenho.
    fn drawables(&self) -> Vec<(Owner, usize, i32)> {
        let mut out = Vec::new();
        for &(owner, id) in &self.added {
            let z = self.number(id, "zIndex") as i32;
            match &self.objs[id].kind {
                Kind::Sprite(_) => out.push((owner, id, z)),
                Kind::Group(m) => {
                    out.extend(m.borrow().iter().filter_map(|v| match v {
                        Value::Obj(o) if matches!(self.objs[*o].kind, Kind::Sprite(_)) => Some((owner, *o, z)),
                        _ => None,
                    }));
                }
                _ => {}
            }
        }
        out.retain(|(_, id, _)| !self.cast.contains(&Some(*id)));
        out.sort_by_key(|(_, _, z)| *z);
        out
    }

    fn prop(&self, id: usize, z: i32) -> Option<SetupProp> {
        let s = self.sprite_of(id)?;
        if s.image.is_empty() && s.solid.is_none() && s.text.is_none() || s.frame.contains(&0.0) {
            return None;
        }
        let mut anims: Vec<(String, SetupAnim)> =
            if s.sheet { s.anims.iter().map(|(n, a)| (n.to_string(), a.clone())).collect() } else { Vec::new() };
        let current = anims.iter().position(|a| Some(a.0.as_str()) == s.playing.as_deref());
        if let Some(i) = current {
            anims[..=i].rotate_right(1); // a que toca vem primeiro
        }
        let blend = match self.field(id, "blend") {
            Num(n) => crate::stage_look::blend_number(&n.to_string()),
            Value::Str(n) => Blend::from_name(&n),
            _ => None,
        };
        let rgb = |v: Value| v.num().map(|n| n as u64).map(|c| [(c >> 16) as u8, (c >> 8) as u8, c as u8]);
        Some(SetupProp {
            flip_y: false,
            grid: None,
            gap: [0.0; 2],
            owner: None,
            image: s.image.clone(),
            solid: s.solid.map(|c| (s.frame.map(|v| v as f32), c)),
            pos: self.drawn(id),
            scale: self.pair(id, "scale").map(|v| v as f32),
            scroll: self.pair(id, "scrollFactor").map(|v| v as f32),
            z,
            alpha: self.alpha(id),
            blend: blend.unwrap_or(Blend::Alpha),
            color: rgb(self.field(id, "color")),
            pixel: matches!(self.field(id, "antialiasing"), Value::Bool(false)),
            flip_x: self.field(id, "flipX").truth(),
            anims,
            playing: current.is_some(),
            screen: false,
            over_notes: false,
            over_hud: false,
            mirror: None,
            dance_every: 0.0,
            repeat: s.repeat,
            velocity: self.pair(id, "velocity").map(|v| v as f32),
            angle: self.number(id, "angle") as f32,
            text: s.text.map(|(size, color, centered)| SetupText {
                font: String::new(),
                border: None,
                text: self.field(id, "text").text().map_or(String::new(), |t| t.to_string()),
                size,
                color,
                width: s.frame[0] as f32,
                centered,
                typing: 0.0,
                since_ms: 0.0,
            }),
            video: None,
            atlas: false,
            anim_offsets: Vec::new(),
            bar: None,
            cut: None,
            adjust: None,
        })
    }

    fn placed(&self, who: usize) -> Option<Placed> {
        let id = self.cast[who]?;
        Some(Placed {
            id: self.sprite_of(id)?.character.as_ref()?.0.clone(),
            pos: self.drawn(id),
            scale: self.pair(id, "scale")[0] as f32,
            scroll: self.pair(id, "scrollFactor").map(|v| v as f32),
            alpha: self.alpha(id),
            angle: self.number(id, "angle") as f32,
            camera: self.camera_point(who, id).map(|v| v as f32),
        })
    }

    fn camera_point(&self, who: usize, id: usize) -> [f64; 2] {
        let kept = self.camera_lists[who].as_ref().and_then(|l| as_point(&l.borrow()));
        kept.unwrap_or_else(|| self.pair(id, "cameraFocusPoint"))
    }

    /// Acha, nas variáveis do módulo `id`, a lista com o ponto de câmera que cada personagem acabou de receber.
    fn link_cameras(&mut self, id: usize) {
        for who in 0..3 {
            let Some(c) = self.cast[who] else { continue };
            let focus = self.pair(c, "cameraFocusPoint");
            let list = self.objs[id].fields.values().find_map(|v| match v {
                Value::List(l) if as_point(&l.borrow()) == Some(focus) => Some(l.clone()),
                _ => None,
            });
            self.camera_lists[who] = list;
        }
    }

    fn camera_zoom(&self) -> f32 {
        self.get(&Value::Obj(self.play), "currentCameraZoom").num().unwrap_or(1.0).clamp(0.05, 10.0) as f32
    }

    /// O tween que levou algum de `fields` até o valor de agora.
    fn tween_of(&self, id: usize, fields: &[&str]) -> Option<&Tween> {
        self.tweens.iter().rfind(|t| t.id == id && fields.contains(&&*t.field) && self.get(&Value::Obj(id), &t.field).num() == Some(t.to))
    }

    /// Mudança em `fields` de `id`, com o tempo e a curva do tween que a fez, se houve um.
    fn cue(&self, id: usize, fields: &[&str], to: Option<[f32; 2]>, change: Change) -> Cue {
        let now = self.time();
        let Some(t) = self.tween_of(id, fields) else {
            return Cue { at_ms: now, seconds: 0.0, ease: Ease::Linear, repeat: Repeat::Once, from: None, change };
        };
        // O desenho anda o mesmo que o campo: a origem é o destino menos o que o tween percorre.
        let back = |f: &str| self.tween_of(id, &[f]).map_or(0.0, |t| (t.to - t.from) as f32);
        let from = to.map(|p| [p[0] - back("x"), p[1] - back("y")]);
        Cue { at_ms: now + f64::from(t.delay) * 1000.0, seconds: t.seconds, ease: t.ease, repeat: t.repeat, from, change }
    }
}

fn as_point(l: &[Value]) -> Option<[f64; 2]> {
    if let [x, y] = l { Some([x.num()?, y.num()?]) } else { None }
}

fn binary(op: &str, a: &Value, b: &Value) -> Value {
    match op {
        "==" => return Value::Bool(a.same(b)),
        "!=" => return Value::Bool(!a.same(b)),
        "??" => return if matches!(a, Null) { b.clone() } else { a.clone() },
        "+" if matches!(a, Value::Str(_)) || matches!(b, Value::Str(_)) => return text(&(show(a) + &show(b))),
        _ => {}
    }
    let (Some(x), Some(y)) = (a.num(), b.num()) else {
        return if matches!(op, "<" | ">" | "<=" | ">=") { Value::Bool(false) } else { Null };
    };
    match op {
        "<" => Value::Bool(x < y),
        ">" => Value::Bool(x > y),
        "<=" => Value::Bool(x <= y),
        ">=" => Value::Bool(x >= y),
        "..." => list((x as i64..(y as i64).min(x as i64 + 1000)).map(|i| Num(i as f64)).collect()),
        _ => {
            let r = match op {
                "+" => x + y,
                "-" => x - y,
                "*" => x * y,
                "/" => x / y,
                "%" => x % y,
                _ => return Null,
            };
            if r.is_finite() { Num(r) } else { Null }
        }
    }
}

fn show(v: &Value) -> String {
    match v {
        Num(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Str(s) => s.to_string(),
        _ => "null".into(),
    }
}

/// `CharacterType.BF` e constantes parecidas.
fn constant(o: &Expr, name: &str) -> Option<Value> {
    match o {
        Expr::Name(c) if matches!(&**c, "CharacterType" | "FlxEase" | "CountdownStep") => Some(text(name)),
        Expr::Name(c) if &**c == "FlxTweenType" => Some(Num(match name {
            "LOOPING" => 2.0,
            "PINGPONG" => 4.0,
            _ => 8.0,
        })),
        Expr::Name(c) if &**c == "Math" && name == "PI" => Some(Num(std::f64::consts::PI)),
        _ => None,
    }
}

/// `Paths.image('x'[, 'biblioteca'])` -> `x` ou `biblioteca:x`.
fn library_path(args: &[Value]) -> Option<String> {
    let path = args.first()?.text()?;
    let safe = |p: &str| p.split(['/', ':']).all(crate::script_entry::safe_name);
    let full = match args.get(1).and_then(Value::text) {
        Some(lib) => format!("{lib}:{path}"),
        None => path.to_string(),
    };
    safe(&full).then_some(full)
}

fn list_method(v: &Rc<RefCell<Vec<Value>>>, name: &str, args: Vec<Value>) -> Value {
    let Some(a) = args.into_iter().next() else { return Null };
    let find = || v.borrow().iter().position(|x| x.same(&a));
    match name {
        "push" => {
            if v.borrow().len() < 4096 {
                v.borrow_mut().push(a);
            }
            Null
        }
        "contains" => Value::Bool(find().is_some()),
        "indexOf" => Num(find().map_or(-1.0, |i| i as f64)),
        "remove" => {
            let at = find();
            at.map(|i| v.borrow_mut().remove(i));
            Value::Bool(at.is_some())
        }
        _ => Null,
    }
}

/// O que se vê num instante, para comparar com o seguinte.
#[derive(Clone)]
struct Shot {
    zoom: f32,
    /// Posição, opacidade, quantas animações já tocaram e giro.
    props: Vec<([f32; 2], f32, u32, f32)>,
    characters: [Option<Placed>; 3],
    camera: Option<[f32; 2]>,
}

impl Shot {
    fn take(w: &World, props: &[Entry], camera: Option<[f32; 2]>) -> Self {
        let shown = w.drawables();
        let look = |e: &Entry| {
            let there = shown.iter().any(|(_, id, _)| *id == e.id);
            (w.drawn(e.id), if there { w.alpha(e.id) } else { 0.0 }, w.sprite_of(e.id).map_or(0, |s| s.plays), w.number(e.id, "angle") as f32)
        };
        Self {
            zoom: w.camera_zoom(),
            props: props.iter().map(look).collect(),
            characters: std::array::from_fn(|i| w.placed(i)),
            camera,
        }
    }
}

/// Um sprite que aparece em algum momento.
struct Entry {
    id: usize,
    prop: SetupProp,
}

/// Junta a `entries` os sprites novos em cena: os do mundo e as cortinas (folha animada, tocada uma vez, na câmera do HUD).
fn collect(w: &World, entries: &mut Vec<Entry>) {
    for (owner, id, z) in w.drawables() {
        if entries.iter().any(|e| e.id == id) || w.ignored.contains(&id) {
            continue;
        }
        let screen = w.on_hud(id);
        // O que o `PlayState` põe na câmera do jogo fica na frente do cenário.
        let z = if owner == Owner::Play && !screen { i32::MAX } else { z };
        let Some(mut prop) = w.prop(id, z) else { continue };
        // Folha animada na câmera do HUD, apagada no começo: uma cortina, ou uma chuva que o script acende num trecho.
        let sheet = !prop.anims.is_empty();
        if !screen || (sheet && (prop.alpha == 0.0 || w.now.is_some())) {
            prop.screen = screen;
            entries.push(Entry { id, prop });
        }
    }
}

/// Ler e avaliar um script é recursivo: roda numa thread com pilha de sobra, para um script estragado não derrubar o jogo. Um
/// panic aqui também vira `None`.
fn with_deep_stack<T: Send>(f: impl FnOnce() -> Option<T> + Send) -> Option<T> {
    std::thread::scope(|s| std::thread::Builder::new().stack_size(64 << 20).spawn_scoped(s, f).ok()?.join().ok()?)
}

impl<'a> World<'a> {
    /// Mundo com o `PlayState` e as classes que os scripts consultam. `stage`: o script do cenário, se houver.
    fn new(art: &'a dyn Art, stage: Option<Class>, name: &str, zoom: f32, cast: &Cast) -> Self {
        let seed = cast.title.bytes().chain(cast.song.bytes()).fold(0x9E37_79B9u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01B3));
        let mut w = World {
            art,
            objs: Vec::new(),
            globals: HashMap::new(),
            budget: BUDGET,
            calls: 0,
            stage: 0,
            play: 0,
            cast: [None; 3],
            added: Vec::new(),
            modules: HashMap::new(),
            tweens: Vec::new(),
            timers: Vec::new(),
            fades: Vec::new(),
            faded: Vec::new(),
            acts: Vec::new(),
            updating: false,
            sings: Default::default(),
            voices: HashMap::new(),
            heard: None,
            now: None,
            rng: Rng::new(seed),
            death: 0,
            plays: false,
            pressed: None,
            keys: Default::default(),
            effects: Vec::new(),
            sine: None,
            library: &[],
            classes: HashMap::new(),
            ignored: Vec::new(),
            turn: None,
            quits: false,
            tunes: Vec::new(),
            ends: Vec::new(),
            screen: None,
            accepts_at: None,
            switched: 0,
            defeated: false,
            reborn: false,
            camera_lists: [None, None, None],
            loose: None,
        };
        let data = Value::Obj(w.object(Kind::Plain, vec![("cameraZoom", Num(f64::from(zoom)))]));
        w.stage = w.object(Kind::Script(Rc::new(stage.unwrap_or_default())), vec![("_data", data), ("id", text(name))]);
        let chart = vec![("songName", text(&cast.title)), ("stage", text(name)), ("difficulty", text(&cast.difficulty))];
        let chart = Value::Obj(w.object(Kind::Plain, chart));
        let song = Value::Obj(w.object(Kind::Plain, vec![("id", text(&cast.song)), ("songName", text(&cast.title))]));
        let hud = Value::Obj(w.object(Kind::Camera { world: false }, Vec::new()));
        let cutscene = Value::Obj(w.object(Kind::Camera { world: false }, Vec::new()));
        let game = Value::Obj(w.object(Kind::Camera { world: true }, Vec::new()));
        let clock = Conductor::from_changes(cast.bpm.clone());
        let beat = clock.crochet_at(0.0);
        let fields = vec![("currentStep", Num(0.0)), ("songPosition", Num(0.0)), ("bpm", Num(clock.bpm_at(0.0))), ("beatLengthMs", Num(beat)), ("stepLengthMs", Num(beat / 4.0))];
        let conductor = Value::Obj(w.object(Kind::Plain, fields));
        let follow = w.point(0.0, 0.0);
        let instance = vec![
            ("currentStage", Value::Obj(w.stage)),
            ("currentStageId", text(name)),
            ("currentChart", chart),
            ("currentSong", song),
            ("currentVariation", text(&cast.variation)),
            ("currentDifficulty", text(&cast.difficulty)),
            ("camHUD", hud),
            ("camCutscene", cutscene),
            ("camGame", game.clone()),
            ("cameraFollowPoint", follow),
            ("conductorInUse", conductor.clone()),
            ("health", Num(1.0)),
        ];
        w.play = w.object(Kind::Plain, instance);
        let holder = |w: &mut World, v: Value| Value::Obj(w.object(Kind::Plain, vec![("instance", v)]));
        let play = Value::Obj(w.play);
        let play = holder(&mut w, play);
        let registry = Value::Obj(w.object(Kind::Plain, Vec::new()));
        let registry = holder(&mut w, registry);
        let conductor = holder(&mut w, conductor);
        let wide = w.point(1.0, 1.0);
        // As opções de fábrica do V-Slice.
        let flags = vec![("flashingLights", Value::Bool(true)), ("naughtyness", Value::Bool(true)), ("downscroll", Value::Bool(false))];
        let preferences = Value::Obj(w.object(Kind::Plain, flags));
        let random = Value::Obj(w.object(Kind::Plain, Vec::new()));
        let state = Value::Obj(w.play);
        let sound = Value::Obj(w.object(Kind::Sound, Vec::new()));
        let flx = vec![("sound", sound), ("random", random), ("width", Num(SCREEN[0])), ("height", Num(SCREEN[1])), ("camera", game), ("state", state)];
        // A classe e a instância são o mesmo objeto: os sufixos são estáticos, `add` é da instância.
        w.death = w.object(Kind::Death, Vec::new());
        let death = Value::Obj(w.death);
        w.objs[w.death].fields.insert("instance".into(), death.clone());
        let talks = Value::Obj(w.object(Kind::Talks, Vec::new()));
        let talks = holder(&mut w, talks);
        let controls = Value::Obj(w.object(Kind::Controls, Vec::new()));
        let player = Value::Obj(w.object(Kind::Plain, vec![("controls", controls)]));
        let players = Value::Obj(w.object(Kind::Plain, vec![("player1", player)]));
        let limits = Value::Obj(w.object(Kind::Plain, vec![("HEALTH_MIN", Num(0.0)), ("HEALTH_MAX", Num(2.0))]));
        w.globals = [
            ("ConversationRegistry", talks),
            ("PlayerSettings", players),
            ("Constants", limits),
            ("PlayState", play),
            ("StageRegistry", registry),
            ("Conductor", conductor),
            ("Preferences", preferences),
            ("GameOverSubState", death),
            ("FlxG", Value::Obj(w.object(Kind::Plain, flx))),
            ("FullScreenScaleMode", Value::Obj(w.object(Kind::Plain, vec![("wideScale", wide)]))),
        ]
        .into();
        w
    }

    fn script(&mut self, class: Class) -> usize {
        self.object(Kind::Script(Rc::new(class)), Vec::new())
    }

    /// Dá às variáveis de cada classe o valor com que elas nascem.
    fn init_vars(&mut self) {
        for id in 0..self.objs.len() {
            let Kind::Script(c) = &self.objs[id].kind else { continue };
            for (name, e) in &c.clone().vars {
                let v = self.eval(id, e, &mut Locals::default());
                self.objs[id].fields.insert(name.clone(), v);
            }
        }
    }

    /// Muda variáveis de um módulo, só as que ele tem.
    fn put_vars(&mut self, module: usize, set: &[(String, serde_json::Value)]) {
        for (name, v) in set {
            if let Some(old) = self.objs[module].fields.get_mut(name.as_str()) {
                *old = from_json(v);
            }
        }
    }

    fn event(&mut self, step: i64) -> Value {
        let n = Num(step as f64);
        Value::Obj(self.object(Kind::Plain, vec![("step", n.clone()), ("beat", n), ("elapsed", Num(0.0))]))
    }
}

/// Monta o cenário. `None` = o script não dá para acompanhar, ou não põe os personagens no lugar.
pub fn run(scripts: &Scripts, draft: &Draft, cast: &Cast, art: &dyn Art) -> Option<StageSetup> {
    let round = |habit: Habit| perform(scripts, draft, cast, art, habit, None, None);
    let mut idle = round(Habit::Idle)?;
    let mut found = Moves::default();
    for (k, key) in idle.keys.iter().enumerate() {
        // Uma volta a mais pela música só para o gatilho que abre alguma vez, até um de cada tecla servir.
        if *key == Key::Dodge && found.windows.is_empty() && moves::has_windows(&idle.take.open[k]) {
            if let Some(hit) = round(Habit::Always(k)) {
                found.windows = moves::windows_of(k, &idle.take, &hit.take);
            }
        } else if *key == Key::Attack
            && found.strike.is_none()
            && idle.take.open[k].iter().any(|w| w[1] > 0.0)
            && let Some(used) = round(Habit::Once(k))
        {
            found.strike = moves::strike_of(k, &idle.take, &used.take);
        }
    }
    // Cada combinação das condições que abrem uma tela de derrota pode dar numa tela diferente.
    let (mut defeats, mut defeat_at, mut known) = (Vec::new(), Vec::new(), Vec::<(u64, Option<usize>)>::new());
    for &(at, state) in &idle.doors {
        let screen = match known.iter().find(|k| k.0 == state) {
            Some(k) => k.1,
            None if state == 0 && idle.late_doors.is_empty() || known.len() >= MAX_DEFEATS => None,
            None => {
                let screen = perform(scripts, draft, cast, art, Habit::Idle, Some(at), None).and_then(|p| p.defeat);
                screen.map(|d| {
                    let same = defeats.iter().position(|x: &DefeatScreen| *x == d);
                    same.unwrap_or_else(|| {
                        defeats.push(d);
                        defeats.len() - 1
                    })
                })
            }
        };
        known.push((state, screen));
        // Antes do primeiro evento da música já vale a primeira.
        defeat_at.push((if defeat_at.is_empty() { f64::NEG_INFINITY } else { at }, screen));
    }
    defeat_at.dedup_by(|b, a| a.1 == b.1);
    let clean = |cues: &mut Vec<Cue>, found: &Moves| {
        moves::without_failures(cues, found);
        cues.retain(|c| !matches!(&c.change, Change::Act(PLAYER, Act::Play(n, _)) if n.ends_with("miss")));
        cues.sort_by(|a, b| a.at_ms.total_cmp(&b.at_ms));
    };
    let mut cues = std::mem::take(&mut idle.take.cues);
    clean(&mut cues, &found);
    // O outro rumo: a mesma música, com as variáveis mudadas no meio dela.
    let other = cast.turn.as_ref().and_then(|t| Some((t.at_ms, perform(scripts, draft, cast, art, Habit::Idle, None, Some(t.clone()))?)));
    let mut branch = other.map(|(at, mut o)| {
        let mut cues = std::mem::take(&mut o.take.cues);
        clean(&mut cues, &found);
        join_entries(&mut idle.entries, o.entries, &mut cues);
        (at, cues)
    });
    let mut lists = vec![&mut cues];
    lists.extend(branch.as_mut().map(|b| &mut b.1));
    let props = shown_props(idle.entries, &mut lists, &mut found);
    // Igual ao rumo comum: não há outro.
    let branch = branch.filter(|b| b.1 != cues);
    let moves = (!found.windows.is_empty() || found.strike.is_some()).then_some(found);
    Some(StageSetup { zoom: idle.first.zoom, characters: idle.first.characters, props, hud: idle.hud, cues, start_ms: idle.start_ms, moves, defeats, defeat_at, branch, notes: idle.notes, swaps: Vec::new(), whole: None })
}

/// Uma volta pela montagem e pela música.
struct Performed {
    first: Shot,
    hud: Vec<SetupProp>,
    entries: Vec<Entry>,
    start_ms: f64,
    take: moves::Take,
    /// Tecla de cada gatilho.
    keys: Vec<Key>,
    /// Quais das condições que abrem uma tela de derrota valem a partir de cada tempo, um bit por condição.
    doors: Vec<(f64, u64)>,
    /// Alguma tela não depende delas (`onGameOver`).
    late_doors: Vec<usize>,
    /// Só numa volta que para no meio da música.
    defeat: Option<DefeatScreen>,
    notes: Vec<(String, Reaction)>,
}

/// Um valor de um JSON da engine para uma variável de script.
fn from_json(v: &serde_json::Value) -> Value {
    match v {
        serde_json::Value::Bool(b) => Value::Bool(*b),
        serde_json::Value::Number(n) => Num(n.as_f64().unwrap_or(0.0)),
        serde_json::Value::String(s) => text(s),
        _ => Null,
    }
}

fn perform(scripts: &Scripts, draft: &Draft, cast: &Cast, art: &dyn Art, habit: Habit, until: Option<f64>, turn: Option<Turn>) -> Option<Performed> {
    let class = Class::parse(scripts.stage)?;
    // Sem isto o script não posiciona ninguém: o JSON já diz tudo.
    if !class.funcs.contains_key("onSongLoaded") {
        return None;
    }
    let mut w = World::new(art, Some(class), draft.name, draft.zoom, cast);
    w.library = &scripts.library;
    w.turn = turn;
    let song_script = scripts.song.and_then(Class::parse).map(|c| w.script(c));
    let mut camera_modules = Vec::new();
    // O que a conta da câmera usa não pode mudar: ela é refeita à parte, abaixo.
    let mut kept = std::collections::HashSet::new();
    for (name, src) in &scripts.modules {
        let Some(c) = Class::parse(src) else { continue };
        let id = w.script(c);
        w.modules.insert(name.clone(), id);
        camera_modules.extend(camera_function(src).map(|f| {
            let margins = camera_margins(src, &f);
            kept.extend(words_of(src, &f, &margins));
            (id, f, margins)
        }));
    }
    w.init_vars();
    for m in w.modules.values().copied().collect::<Vec<_>>() {
        w.put_vars(m, &cast.set);
    }
    // Só interessa o módulo que pergunta teclas: os outros continuam a não rodar com a música.
    let mut asking: Vec<usize> = w.modules.values().copied().collect();
    asking.sort_unstable();
    let triggers: Vec<Trigger> = asking.into_iter().flat_map(|m| w.triggers(m)).collect();

    let e = w.event(0);
    let stage = w.stage;
    w.call_script(stage, "onCreate", vec![e.clone()]);
    for (i, name) in cast.names.iter().enumerate() {
        let Some(name) = name.as_deref().filter(|n| !n.trim().is_empty()) else { continue };
        let Some(id) = w.character(name) else {
            // O espectador pode faltar; sem um dos cantores não há o que montar.
            if i == GIRLFRIEND { continue } else { return None }
        };
        let facts = art.character(name)?;
        w.stand(id, draft.characters[i], &facts);
        w.cast[i] = Some(id);
    }
    let spots = |w: &World| [PLAYER, OPPONENT].map(|i| w.cast[i].map(|id| w.drawn(id)));
    let json = spots(&w);
    w.call_script(stage, "onSongLoaded", vec![e.clone()]);
    if spots(&w) == json {
        return None; // não mexe nos cantores: não é um cenário montado por script
    }
    let mut players: Vec<usize> = triggers.iter().map(|t| t.this).collect();
    players.dedup();
    w.plays = !players.is_empty();
    w.budget += WARM_UP;
    let flags = w.warm_up(&players, &["onSongLoaded", "onCountdownStart"], &kept);
    if let Some(s) = song_script {
        w.call_script(s, "onSongLoaded", vec![e.clone()]);
        w.call_script(s, "onCountdownStart", vec![e.clone()]);
        if !players.is_empty() {
            // `event.cancel()` na contagem é uma conversa antes da música: depois dela a contagem começa de novo.
            if let Value::Obj(ev) = e
                && w.field(ev, "cancelled").truth()
            {
                w.warm_up(&players, &["onCountdownStart"], &kept);
                // Quem começa a contagem é o jogo, e com ela a cena acabou.
                w.objs[w.play].fields.insert("isInCutscene".into(), Value::Bool(false));
                let e = w.event(0);
                w.call_script(s, "onCountdownStart", vec![e]);
            }
            for step in ["THREE", "TWO", "ONE", "GO"] {
                let e = w.object(Kind::Plain, vec![("step", text(step))]);
                w.call_script(s, "onCountdownStep", vec![Value::Obj(e)]);
            }
        }
    }
    for (id, f, margins) in camera_modules {
        w.call_script(id, &f, Vec::new());
        w.link_cameras(id);
        for m in margins {
            w.call_script(id, &m, Vec::new());
        }
    }
    if w.budget == 0 {
        eprintln!("[stage] `{}`: script comprido demais para acompanhar", draft.name);
        return None;
    }

    for (id, name, v) in flags {
        w.objs[id].fields.insert(name, v);
    }
    let hud = w.drawables();
    let hud = hud.iter().filter(|(o, id, _)| *o == Owner::Play && w.on_hud(*id)).filter_map(|(_, id, z)| w.prop(*id, *z));
    let hud = hud.filter(|p| p.alpha > 0.0 && p.solid.is_none()).collect();
    let mut entries = Vec::new();
    collect(&w, &mut entries);
    w.ignored = w.drawables().into_iter().map(|d| d.1).filter(|id| w.on_hud(*id) && !entries.iter().any(|e| e.id == *id)).collect();
    let first = Shot::take(&w, &entries, None);

    let conductor = Conductor::from_changes(cast.bpm.clone());
    let start_ms = -LEAD_BEATS * conductor.crochet_at(0.0);
    // As animações da montagem começam com a contagem.
    for id in 0..w.objs.len() {
        if let Some(s) = w.sprite_mut(id) {
            s.started = start_ms;
        }
    }
    let mut steps: Vec<(f64, i64)> = Vec::new();
    let asking = scripts.modules.iter().filter(|(n, _)| w.modules.get(n).is_some_and(|m| players.contains(m))).map(|m| m.1.as_str());
    for script in [Some(scripts.stage), scripts.song].into_iter().flatten().chain(asking) {
        steps.extend(parse::moments(script, "step").into_iter().map(|s| (conductor.ms_at_step(s as f64), s)));
    }
    steps.sort_by(|a, b| a.0.total_cmp(&b.0));
    steps.dedup();
    let mut beats: Vec<(f64, i64)> = Vec::new();
    if w.plays {
        // Menos que isto é dança, que já tem o relógio dela.
        for every in scripts.song.map(|s| parse::every(s, "beat")).unwrap_or_default().into_iter().filter(|n| *n >= 8) {
            let last = conductor.beat_at(cast.end_ms).max(0.0) as i64;
            beats.extend((1..=last / every).map(|i| (conductor.ms_at_step((i * every * 4) as f64), i * every)));
        }
        beats.sort_by_key(|b| b.1);
        beats.dedup_by_key(|b| b.1);
    }
    let (doors, late_doors) = w.defeat_doors(&players);
    let regions = w.regions(&players);
    let mut watch = Watch { regions, doors, seen_doors: Vec::new(), sways: w.sway_rules(), players, open: vec![Vec::new(); triggers.len()], triggers, habit, presses: Vec::new(), cooldown_ms: 0.0, beats };
    let (mut cues, _) = timeline(&mut w, song_script, &steps, &conductor, (start_ms, until.unwrap_or(cast.end_ms)), &mut entries, first.clone(), &mut watch);
    let effects = std::mem::take(&mut w.effects);
    let keys = watch.triggers.iter().map(|t| t.key).collect();

    // Quem toca uma animação no beat dança. Por último: estas chamadas mexem no mundo.
    let count = |w: &World| -> Vec<u32> { entries.iter().map(|e| w.sprite_of(e.id).map_or(0, |s| s.plays)).collect() };
    let mut plays = vec![count(&w)];
    for beat in [1, 2] {
        w.budget = EVENT_BUDGET;
        let e = w.event(beat);
        w.call_script(stage, "onBeatHit", vec![e]);
        plays.push(count(&w));
    }
    for (i, e) in entries.iter_mut().enumerate() {
        e.prop.dance_every = match (plays[1][i] > plays[0][i], plays[2][i] > plays[1][i]) {
            (true, _) => 1.0,
            (_, true) => 2.0,
            _ => 0.0,
        };
    }

    // Animação em laço que ninguém mandou tocar: quem a toca está em algo que não dá para acompanhar.
    for (i, e) in entries.iter_mut().enumerate() {
        let started = cues.iter().any(|c| matches!(c.change, Change::PropPlay(j, ..) if j == i));
        e.prop.playing |= !started && e.prop.anims.first().is_some_and(|(_, a)| a.looped);
    }

    // Quem o `onUpdate` de um módulo leva de um lado para o outro a cada quadro não dá para acompanhar: parado no meio da cena,
    // taparia tudo.
    let followed: Vec<usize> = watch.regions.iter().flat_map(|r| r.leads.iter().copied()).collect();
    for id in w.led_by_updates(&watch.players).into_iter().filter(|id| !followed.contains(id)) {
        if let Some(n) = entries.iter().position(|e| e.id == id) {
            cues.retain(|c| !matches!(c.change, Change::PropAlpha(i, _) if i == n));
            entries[n].prop.alpha = 0.0;
        }
    }

    // O molde de um vídeo mostra o vídeo. Sem ele, um retângulo liso no lugar tamparia a cena: fica o que há atrás.
    for (n, e) in entries.iter_mut().enumerate() {
        let Some(v) = w.sprite_of(e.id).and_then(|s| s.video) else { continue };
        let lit = cues.iter().filter(|c| matches!(c.change, Change::PropAlpha(i, a) if i == n && a > 0.0)).map(|c| c.at_ms).reduce(f64::min);
        let shown = if e.prop.alpha > 0.0 { Some(start_ms) } else { lit };
        let file = w.field(v, "source").text().and_then(|n| art.video(&n));
        if let (Some(shown), Some((file, size))) = (shown, file) {
            // Mandado tocar na montagem, ele começa quando aparece: o tempo de carga não é da música.
            let start_ms = w.field(v, "since").num().unwrap_or(shown);
            e.prop.solid = None;
            e.prop.video = Some(SetupVideo { file, size, start_ms, looped: w.field(v, "looped").truth() });
        } else {
            cues.retain(|c| !matches!(c.change, Change::PropAlpha(i, _) if i == n));
            e.prop.alpha = 0.0;
        }
    }
    let defeat = if until.is_some() { w.defeat(&watch.players, cast) } else { None };
    // Uma volta que para no meio não precisa delas.
    let notes = if until.is_none() && habit == Habit::Idle {
        let mut listeners: Vec<usize> = w.modules.values().copied().chain(song_script).collect();
        listeners.sort_unstable();
        w.reactions(&listeners, &cast.note_kinds)
    } else {
        Vec::new()
    };
    let doors = if watch.players.is_empty() || (watch.doors.is_empty() && late_doors.is_empty()) { Vec::new() } else { watch.seen_doors };
    let take = moves::Take { cues, effects, open: watch.open, presses: watch.presses, cooldown_ms: watch.cooldown_ms };
    Some(Performed { first, hud, entries, start_ms, take, keys, doors, late_doors, defeat, notes })
}

/// Palavras que a conta da câmera de um módulo usa.
fn words_of(src: &str, camera: &str, margins: &[String]) -> Vec<String> {
    let script = crate::hx_read::Script::parse(src);
    let bodies = margins.iter().map(String::as_str).chain([camera]).filter_map(|f| script.body(f));
    bodies.flat_map(|b| b.split(|c: char| !crate::hx_read::is_word(c))).filter(|w| !w.is_empty()).map(str::to_owned).collect()
}

/// O que se acompanha durante uma volta pela música além do cenário.
struct Watch {
    /// Módulos que perguntam teclas: o `onStepHit` deles também roda.
    players: Vec<usize>,
    triggers: Vec<Trigger>,
    habit: Habit,
    open: Vec<Vec<[f64; 2]>>,
    presses: Vec<(f64, Vec<moves::Timed>)>,
    cooldown_ms: f64,
    sways: Vec<(usize, Stmt)>,
    /// Beats em que o `onBeatHit` da música faz algo de tempos em tempos (`event.beat % 48 == 0`).
    beats: Vec<(f64, i64)>,
    /// Condições do `onUpdate` que abrem uma tela de derrota, e quando cada combinação delas começou a valer.
    doors: Vec<(usize, Expr)>,
    seen_doors: Vec<(f64, u64)>,
    /// Trechos do `onUpdate` dos módulos que rodam a cada passo.
    regions: Vec<actor::Region>,
}

impl Watch {
    /// Só o cenário.
    fn nothing() -> Self {
        Self { players: Vec::new(), triggers: Vec::new(), habit: Habit::Idle, open: Vec::new(), presses: Vec::new(), cooldown_ms: 0.0, sways: Vec::new(), beats: Vec::new(), doors: Vec::new(), seen_doors: Vec::new(), regions: Vec::new() }
    }

    /// Depois de cada evento: que teclas valem agora, e o aperto do jogador de mentira.
    fn after(&mut self, w: &mut World, entries: &mut Vec<Entry>, mut before: Shot) -> Shot {
        if w.plays {
            let state = self.doors.iter().enumerate().fold(0, |s, (i, (m, cond))| s | u64::from(w.eval(*m, cond, &mut Locals::default()).truth()) << i);
            if self.seen_doors.last().is_none_or(|d| d.1 != state) {
                self.seen_doors.push((w.time(), state));
            }
        }
        for (k, t) in self.triggers.iter().enumerate() {
            let (now, open) = (w.time(), w.is_open(t));
            let last = self.open[k].last_mut().filter(|l| l[1] == f64::MAX);
            match (last, open) {
                (Some(l), false) => l[1] = now,
                (None, true) => self.open[k].push([now, f64::MAX]),
                _ => {}
            }
            let press = match self.habit {
                Habit::Idle => false,
                Habit::Always(i) => i == k,
                // Com a música já andando: na contagem o ataque não conta.
                Habit::Once(i) => i == k && self.presses.is_empty() && now >= 0.0,
            };
            if !press || !open {
                continue;
            }
            let from = w.effects.len();
            w.press(t);
            self.cooldown_ms = self.cooldown_ms.max(w.cooldown_of(t));
            let mut done: Vec<moves::Timed> = w.effects.drain(from..).map(|(_, effect)| moves::Timed { ms: 0.0, effect }).collect();
            let mut cues = Vec::new();
            let camera = before.camera;
            before = settle(w, entries, before, camera, &mut cues);
            let look = |c: &Cue| match &c.change {
                Change::Act(who, Act::Play(..)) => *who != GIRLFRIEND,
                Change::Character(who, _) => *who == PLAYER,
                Change::PropAlpha(..) | Change::PropPlay(..) => true,
                _ => false,
            };
            done.extend(cues.into_iter().filter(look).map(|c| moves::Timed { ms: 0.0, effect: Effect::Look(c.change) }));
            if self.presses.len() < 500 {
                self.presses.push((now, done));
            }
        }
        before
    }
}

impl World<'_> {
    /// Roda funções dos módulos que perguntam teclas só para as variáveis deles ficarem prontas: o que elas mudam no elenco, no
    /// cenário e na lista `kept` de variáveis volta a ser o que era.
    /// Devolve as variáveis `true`/`false` e os cenários da lista, com o valor de verdade: valem depois da conta da câmera.
    fn warm_up(&mut self, modules: &[usize], calls: &[&str], kept: &std::collections::HashSet<String>) -> Vec<(usize, Rc<str>, Value)> {
        let mut flags = Vec::new();
        if modules.is_empty() {
            return flags;
        }
        let fields: Vec<_> = self.objs.iter().map(|o| o.fields.clone()).collect();
        let lists: Vec<(Rc<RefCell<Vec<Value>>>, Vec<Value>)> = modules
            .iter()
            .flat_map(|m| self.objs[*m].fields.iter())
            .filter_map(|(n, v)| if let Value::List(l) = v { kept.contains(&**n).then(|| (l.clone(), l.borrow().clone())) } else { None })
            .collect();
        let (added, cast) = (self.added.clone(), self.cast);
        let e = self.event(0);
        for call in calls {
            for m in modules {
                self.call_script(*m, call, vec![e.clone()]);
            }
        }
        // Cenários que o módulo guarda numa variável no `onUpdate` ou no meio de uma função.
        for m in modules {
            let Kind::Script(class) = &self.objs[*m].kind else { continue };
            let class = class.clone();
            let mut stages = Vec::new();
            for f in class.funcs.values() {
                moves::each_in(&f.body, &mut |e| {
                    if let Expr::Assign("=", to, v) = e
                        && let (Expr::Name(n), Expr::Call(f, _)) = (&**to, &**v)
                        && matches!(&**f, Expr::Field(_, n) if &**n == "fetchEntry")
                        && class.vars.iter().any(|(v, _)| v == n)
                    {
                        stages.push(e.clone());
                    }
                });
            }
            for e in stages {
                self.eval(*m, &e, &mut Locals::default());
            }
        }
        for (id, old) in fields.into_iter().enumerate() {
            if !modules.contains(&id) {
                self.objs[id].fields = old;
                continue;
            }
            for (n, v) in old {
                if kept.contains(&*n)
                    && let Some(new @ (Value::Bool(_) | Value::Obj(_))) = self.objs[id].fields.insert(n.clone(), v)
                {
                    flags.push((id, n, new));
                }
            }
        }
        for (l, old) in lists {
            *l.borrow_mut() = old;
        }
        // Os sprites com classe própria que o módulo cria (projéteis à espera) são dele: ficam, fora do HUD.
        let mut actors = std::mem::replace(&mut self.added, added);
        actors.retain(|(_, id)| self.sprite_of(*id).is_some_and(|s| s.class.is_some()) && !self.on_hud(*id) && !self.added.iter().any(|a| a.1 == *id));
        self.added.extend(actors);
        self.cast = cast;
        flags
    }

    /// Sprites do cenário que o `onUpdate` de um dos `modules` põe no lugar: `cenario.scriptGet('nome').x = ...`.
    fn led_by_updates(&self, modules: &[usize]) -> Vec<usize> {
        let mut out = Vec::new();
        for m in modules {
            let Some(f) = self.class_of(*m).and_then(|c| c.funcs.get("onUpdate")) else { continue };
            moves::each_in(&f.body, &mut |e| {
                if let Expr::Assign(_, to, _) = e
                    && let Expr::Field(of, axis) = &**to
                    && matches!(&**axis, "x" | "y")
                    && let Expr::Call(get, args) = &**of
                    && matches!(&**get, Expr::Field(_, n) if &**n == "scriptGet")
                    && let Some(Expr::Str(name)) = args.first()
                    && let Value::Obj(id) = self.field(self.stage, name)
                {
                    out.push(id);
                }
            });
        }
        out
    }

    /// Comandos do `onUpdate` dos módulos que põem um personagem num seno do tempo da música, com as variáveis de que
    /// dependem.
    fn sway_rules(&self) -> Vec<(usize, Stmt)> {
        let mut modules: Vec<usize> = self.modules.values().copied().collect();
        modules.sort_unstable();
        let mut out = Vec::new();
        for m in modules {
            let Kind::Script(class) = &self.objs[m].kind else { continue };
            let Some(Stmt::Block(all)) = class.funcs.get("onUpdate").map(|f| &f.body) else { continue };
            let sways = |s: &Stmt| {
                let mut found = false;
                moves::each_in(s, &mut |e| {
                    let Expr::Assign("=", to, v) = e else { return };
                    let (mut sine, mut song) = (false, false);
                    moves::each_expr(v, &mut |e| match e {
                        Expr::Field(_, n) => {
                            sine |= matches!(&**n, "sin" | "fastSin");
                            song |= &**n == "songPosition";
                        }
                        _ => {}
                    });
                    found |= sine && song && matches!(&**to, Expr::Field(_, n) if matches!(&**n, "x" | "y"));
                });
                found
            };
            // Um comando comprido faz muito mais que balançar alguém.
            let small = |s: &Stmt| {
                let mut n = 0;
                moves::each_in(s, &mut |_| n += 1);
                n < 200
            };
            out.extend(all.iter().filter(|s| small(s) && sways(s)).map(|s| (m, s.clone())));
        }
        out
    }

    /// Quem balança agora, e como. O script é perguntado com o seno em 0 e em 1, e em dois tempos: daí saem o meio, o tamanho e
    /// a velocidade, qualquer que seja a conta.
    fn swaying(&mut self, rules: &[(usize, Stmt)]) -> [Option<Sway>; 3] {
        let mut out = [None; 3];
        let Value::Obj(clock) = self.field(self.play, "conductorInUse") else { return out };
        let (now, updating) = (self.time(), std::mem::replace(&mut self.updating, true));
        for (m, rule) in rules {
            let places = |w: &Self| w.cast.map(|c| c.map(|id| [w.number(id, "x"), w.number(id, "y")]));
            let home = places(self);
            let ask = |w: &mut Self, sine: f64, at: f64| {
                w.sine = Some((sine, None));
                w.put(clock, "songPosition", at);
                w.stmt(*m, rule, &mut Locals::default(), &mut Null);
                let got = (places(w), w.sine.take().and_then(|s| s.1));
                w.put(clock, "songPosition", now);
                for (id, at) in w.cast.into_iter().zip(home) {
                    if let (Some(id), Some([x, y])) = (id, at) {
                        w.put(id, "x", x);
                        w.put(id, "y", y);
                    }
                }
                got
            };
            let (low, Some(a)) = ask(self, 0.0, now) else { continue };
            let (high, Some(b)) = ask(self, 1.0, now + 1000.0) else { continue };
            let speed = (b - a) / 1000.0;
            for who in 0..3 {
                let (Some(home), Some(low), Some(high)) = (home[who], low[who], high[who]) else { continue };
                let sway = Sway {
                    middle: std::array::from_fn(|i| (low[i] - home[i]) as f32),
                    reach: std::array::from_fn(|i| (high[i] - low[i]) as f32),
                    speed,
                    phase: a - speed * now,
                };
                if sway.reach != [0.0; 2] && speed.is_finite() && speed.abs() < 0.1 {
                    out[who] = Some(sway);
                }
            }
        }
        self.updating = updating;
        out
    }
}

/// Percorre a música, de evento em evento, e devolve o que muda. Sprites que só aparecem no meio entram em `entries`
/// apagados.
fn timeline(
    w: &mut World,
    song: Option<usize>,
    steps: &[(f64, i64)],
    conductor: &Conductor,
    (start, end): (f64, f64),
    entries: &mut Vec<Entry>,
    mut before: Shot,
    watch: &mut Watch,
) -> (Vec<Cue>, Shot) {
    let mut swaying = [None; 3];
    enum Next {
        Step(i64),
        Beat(i64),
        Timer(usize),
        Ended(usize),
        Faded(usize),
        /// Um passo dos sprites que se mexem sozinhos.
        Tick,
    }
    let (mut awake, mut next_tick, mut ticks): (Vec<usize>, Option<f64>, u32) = (Vec::new(), None, 0);
    let (stage, mut cues, mut steps) = (w.stage, Vec::new(), steps.iter().peekable());
    let beats = std::mem::take(&mut watch.beats);
    let mut beats = beats.iter().peekable();
    let updates = matches!(&w.objs[stage].kind, Kind::Script(c) if c.funcs.contains_key("onUpdate"));
    let sings = song.filter(|s| matches!(&w.objs[*s].kind, Kind::Script(c) if c.funcs.contains_key("onNoteHit")));
    let waits = |w: &World, id: usize| matches!(w.field(id, "animation"), Value::Obj(a) if matches!(w.field(a, "finishCallback"), Value::Func(_)));
    let mut now = start;
    w.now = Some(now);
    let (mut events, mut launched) = (0, HashMap::new());
    while events < MAX_EVENTS {
        // O que acontece primeiro. Empate: temporizador, animação, fade, step.
        let mut next: Option<(f64, Next)> = None;
        let mut offer = |at: f64, what: Next| {
            if next.as_ref().is_none_or(|n| at < n.0) {
                next = Some((at, what));
            }
        };
        for (i, t) in w.timers.iter().enumerate() {
            offer(t.due, Next::Timer(i));
        }
        for (_, id, _) in w.drawables() {
            // Apagada, só interessa a quem espera por ela.
            if let Some(at) = w.anim_end(id).filter(|_| (w.alpha(id) > 0.0 && !w.is_away(id)) || waits(w, id)) {
                offer(at, Next::Ended(id));
            }
        }
        for id in w.cast.into_iter().flatten().filter(|id| waits(w, *id)) {
            if let Some(at) = w.anim_end(id) {
                offer(at, Next::Ended(id));
            }
        }
        if let Some(at) = next_tick {
            offer(at, Next::Tick);
        }
        for (i, f) in w.fades.iter().enumerate() {
            offer(f.until, Next::Faded(i));
        }
        if let Some((at, beat)) = beats.peek() {
            offer(*at, Next::Beat(*beat));
        }
        if let Some((at, step)) = steps.peek() {
            offer(*at, Next::Step(*step));
        }
        let Some((at, what)) = next.filter(|n| n.0 <= end) else { break };
        now = now.max(at);
        w.now = Some(now);
        w.budget = EVENT_BUDGET;
        w.tweens.clear();
        if let Some(t) = w.turn.take_if(|t| t.at_ms <= now + 1e-6) {
            for m in w.modules.values().copied().collect::<Vec<_>>() {
                w.put_vars(m, &t.set);
            }
        }
        if w.plays {
            // Quem morre é o jogador de verdade: aqui a música vai sempre até o fim.
            w.objs[w.play].fields.insert("isPlayerDying".into(), Value::Bool(false));
        }
        if let Value::Obj(c) = w.field(w.play, "conductorInUse") {
            w.put(c, "currentStep", conductor.step_at(now).floor());
            w.put(c, "songPosition", now);
            w.put(c, "bpm", conductor.bpm_at(now));
            w.put(c, "beatLengthMs", conductor.crochet_at(now));
            w.put(c, "stepLengthMs", conductor.crochet_at(now) / 4.0);
        }
        if matches!(what, Next::Tick) {
            awake.retain(|id| w.tick(*id));
            let followed = w.run_regions(&watch.regions, &awake);
            // Um passo só mexe nos próprios sprites: nada mais precisa ser perguntado.
            let (from, old) = (cues.len(), before.clone());
            let camera = before.camera;
            before = settle(w, entries, before, camera, &mut cues);
            let moved: Vec<usize> = entries.iter().enumerate().filter(|(_, e)| w.sprite_of(e.id).is_some_and(|s| s.class.is_some())).map(|e| e.0).collect();
            actor::smooth(&mut cues, from, &old, &moved, &launched);
            ticks += 1;
            // Um encontro pode ter posto alguém novo em cena.
            for id in w.actors() {
                if !awake.contains(&id) {
                    awake.push(id);
                }
            }
            next_tick = ((followed || !awake.is_empty()) && ticks < actor::MAX_TICKS).then_some(now + actor::TICK_MS);
            continue;
        }
        events += 1;
        match what {
            Next::Tick => {}
            Next::Step(step) => {
                steps.next();
                let e = w.event(step);
                w.call_script(stage, "onStepHit", vec![e.clone()]);
                if let Some(s) = song {
                    w.call_script(s, "onStepHit", vec![e.clone()]);
                }
                let from = w.acts.len();
                for m in &watch.players {
                    w.call_script(*m, "onStepHit", vec![e.clone()]);
                }
                // Quem troca a dança de volta é o ataque do jogador, que pode não existir: só as poses soltas valem.
                let mut i = 0;
                w.acts.retain(|a| {
                    i += 1;
                    i <= from || matches!(a.1, Act::Play(..))
                });
            }
            Next::Beat(beat) => {
                beats.next();
                let e = w.event(beat);
                if let Some(s) = song {
                    w.call_script(s, "onBeatHit", vec![e]);
                }
            }
            Next::Timer(i) => {
                let t = &mut w.timers[i];
                let run = t.run.clone();
                t.due += t.every.max(1.0);
                t.left = t.left.map(|n| n - 1);
                let id = t.id;
                if t.left == Some(0) {
                    w.timers.remove(i);
                }
                w.call_value(&run, vec![Value::Obj(id)]);
            }
            Next::Ended(id) => {
                let name = w.sprite_mut(id).and_then(|s| {
                    s.ended = true;
                    s.playing.clone()
                });
                if let Value::Obj(a) = w.field(id, "animation") {
                    let call = w.field(a, "finishCallback");
                    w.call_value(&call, vec![name.map_or(Null, Value::Str)]);
                }
            }
            Next::Faded(i) => {
                let done = w.fades.remove(i).done;
                w.call_value(&done, Vec::new());
            }
        }
        if let Some(s) = sings {
            w.ask_singing(s);
        }
        if w.now.is_some_and(|t| t < SCREEN_TIME) {
            w.ask_voices();
        }
        // O `onUpdate` que prende a câmera escreve `cameraFollowPoint` em todo quadro.
        let mut camera = None;
        if updates {
            w.put_pair(w.play, "cameraFollowPoint", [f64::NAN; 2]);
            let e = w.event(0);
            w.updating = true;
            w.call_script(stage, "onUpdate", vec![e]);
            w.updating = false;
            if let Value::Obj(p) = w.field(w.play, "cameraFollowPoint")
                && let (Some(x), Some(y)) = (w.field(p, "x").num(), w.field(p, "y").num())
            {
                camera = Some([x as f32, y as f32]);
            }
        }
        let from = cues.len();
        before = settle(w, entries, before, camera, &mut cues);
        launched.extend(cues[from..].iter().filter_map(|c| if let Change::PropPos(p, _) = c.change { Some((p, now)) } else { None }));
        if !watch.sways.is_empty() {
            let new = w.swaying(&watch.sways);
            for who in 0..3 {
                if !same_sway(swaying[who], new[who]) {
                    cues.push(w.cue(w.play, &[], None, Change::Sway(who, new[who])));
                    swaying[who] = new[who];
                }
            }
        }
        before = watch.after(w, entries, before);
        // O evento pode ter disparado alguém.
        awake = w.actors();
        if (!awake.is_empty() || w.leads(&watch.regions)) && ticks < actor::MAX_TICKS {
            next_tick = next_tick.or(Some(now + actor::TICK_MS));
        }
    }
    (cues, before)
}

/// O mesmo balanço, a menos de restos de conta.
fn same_sway(a: Option<Sway>, b: Option<Sway>) -> bool {
    let (Some(a), Some(b)) = (a, b) else { return a == b };
    let turn = (a.phase - b.phase).abs() % std::f64::consts::TAU;
    let near = |a: [f32; 2], b: [f32; 2]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.01);
    near(a.middle, b.middle) && near(a.reach, b.reach) && (a.speed - b.speed).abs() < 1e-9 && turn.min(std::f64::consts::TAU - turn) < 1e-3
}

/// Fim de um evento: acolhe os sprites novos, apagados, anota o que mudou desde `before` e devolve como ficou.
fn settle(w: &mut World, entries: &mut Vec<Entry>, mut before: Shot, camera: Option<[f32; 2]>, cues: &mut Vec<Cue>) -> Shot {
    let known = entries.len();
    collect(w, entries);
    for e in &mut entries[known..] {
        // Já entra andando ou girando: sai de onde o tween começa.
        let pos = if w.tween_of(e.id, &["x", "y"]).is_some() { [f32::NAN; 2] } else { w.drawn(e.id) };
        if let Some(t) = w.tween_of(e.id, &["angle"]) {
            e.prop.angle = t.from as f32;
        }
        before.props.push((pos, 0.0, w.sprite_of(e.id).map_or(0, |s| s.plays), e.prop.angle));
        e.prop.alpha = 0.0;
    }
    let after = Shot::take(w, entries, camera);
    changes(w, entries, &before, &after, cues);
    // Novo em cena com a animação já andando.
    for (i, e) in entries.iter().enumerate().skip(known).filter(|(_, e)| e.prop.playing) {
        cues.extend(play_cue(w, i, e.id));
    }
    cues.append(&mut w.faded);
    // Depois das trocas de personagem: a ordem vale para quem ficou em cena.
    let mut acts = std::mem::take(&mut w.acts);
    // Sem um módulo que pergunte teclas ninguém esquiva: a pose de erro do jogador seria o resultado de algo que não existe.
    let miss = |(id, a): &(usize, Act)| Some(*id) == w.cast[PLAYER] && matches!(a, Act::Play(n, _) if n.ends_with("miss")) && !w.plays;
    if acts.iter().any(miss) {
        acts.retain(|(id, a)| Some(*id) != w.cast[PLAYER] || !matches!(a, Act::Play(..)));
    }
    for (id, act) in acts {
        if let Some(who) = w.cast.iter().position(|c| *c == Some(id)) {
            cues.push(w.cue(id, &[], None, Change::Act(who, act)));
        }
    }
    after
}

/// Os props que aparecem em algum momento, por altura; os outros não gastam textura. Os índices em `cues` acompanham.
fn shown_props(entries: Vec<Entry>, cues: &mut [&mut Vec<Cue>], found: &mut Moves) -> Vec<SetupProp> {
    let turned_on = |c: &Change, i: usize| matches!(c, Change::PropAlpha(j, a) if *j == i && *a > 0.0);
    let by_moves: Vec<Change> = moves::looks(found).flatten().filter_map(|t| if let Effect::Look(c) = &t.effect { Some(c.clone()) } else { None }).collect();
    let lit = |i: usize| cues.iter().any(|l| l.iter().any(|c| turned_on(&c.change, i))) || by_moves.iter().any(|c| turned_on(c, i));
    let mut order: Vec<usize> = (0..entries.len()).filter(|i| entries[*i].prop.alpha > 0.0 || lit(*i)).collect();
    order.sort_by_key(|i| entries[*i].prop.z);
    let mut slots = vec![None; entries.len()];
    order.iter().enumerate().for_each(|(new, old)| slots[*old] = Some(new));
    let fix = |c: &mut Change| match c {
            Change::PropPos(i, _) | Change::PropAlpha(i, _) | Change::PropPlay(i, ..) | Change::PropAngle(i, _) | Change::PropTint(i, _) | Change::PropScale(i, _) => slots[*i].map(|n| *i = n).is_some(),
        _ => true,
    };
    cues.iter_mut().for_each(|l| l.retain_mut(|c| fix(&mut c.change)));
    for list in moves::looks(found) {
        list.retain_mut(|t| if let Effect::Look(c) = &mut t.effect { fix(c) } else { true });
    }
    order.iter().map(|i| entries[*i].prop.clone()).collect()
}

/// Junta aos sprites de uma volta os de outra: os iguais são o mesmo, os novos entram apagados. Os índices em `cues` acompanham.
fn join_entries(all: &mut Vec<Entry>, other: Vec<Entry>, cues: &mut [Cue]) {
    let (known, mut map) = (all.len(), Vec::with_capacity(other.len()));
    let mut taken = vec![false; known];
    for e in other {
        let same = |a: &Entry| SetupProp { alpha: 0.0, playing: false, ..a.prop.clone() } == SetupProp { alpha: 0.0, playing: false, ..e.prop.clone() };
        let i = (0..known).find(|i| !taken[*i] && same(&all[*i])).unwrap_or_else(|| {
            all.push(Entry { id: e.id, prop: SetupProp { alpha: 0.0, ..e.prop.clone() } });
            all.len() - 1
        });
        if i < known {
            taken[i] = true;
        }
        map.push(i);
    }
    for c in cues {
        if let Change::PropPos(i, _) | Change::PropAlpha(i, _) | Change::PropPlay(i, ..) | Change::PropAngle(i, _) | Change::PropTint(i, _) | Change::PropScale(i, _) = &mut c.change {
            *i = map[*i];
        }
    }
}

fn play_cue(w: &World, i: usize, id: usize) -> Option<Cue> {
    let s = w.sprite_of(id)?;
    let change = Change::PropPlay(i, s.playing.as_ref()?.to_string(), s.first);
    Some(Cue { at_ms: s.started, seconds: 0.0, ease: Ease::Linear, repeat: Repeat::Once, from: None, change })
}

/// O que mudou de `old` para `new`, com os tweens do evento.
fn changes(w: &World, entries: &[Entry], old: &Shot, new: &Shot, cues: &mut Vec<Cue>) {
    if new.zoom != old.zoom {
        cues.push(w.cue(w.play, &["currentCameraZoom"], None, Change::Zoom(new.zoom)));
    }
    if new.camera != old.camera {
        cues.push(w.cue(w.play, &[], None, Change::Camera(new.camera)));
    }
    for (i, e) in entries.iter().enumerate() {
        let (a, b) = (&old.props[i], &new.props[i]);
        if a.2 != b.2 {
            cues.extend(play_cue(w, i, e.id));
        }
        // Um tween que volta ao começo termina onde já estava, mas anda.
        let moves = w.tween_of(e.id, &["x", "y"]).is_some_and(|t| t.repeat != Repeat::Once);
        if a.0 != b.0 || moves {
            cues.push(w.cue(e.id, &["x", "y"], Some(b.0), Change::PropPos(i, b.0)));
        }
        if a.1 != b.1 {
            cues.push(w.cue(e.id, &["alpha"], None, Change::PropAlpha(i, b.1)));
        }
        if a.3 != b.3 {
            cues.push(w.cue(e.id, &["angle"], None, Change::PropAngle(i, b.3)));
        }
    }
    for (i, p) in new.characters.iter().enumerate() {
        let (Some(p), Some(id)) = (p, w.cast[i]) else { continue };
        if old.characters[i].as_ref() != Some(p) {
            cues.push(w.cue(id, &["x", "y"], Some(p.pos), Change::Character(i, p.clone())));
        }
    }
}

/// A função de um módulo que calcula o ponto da câmera de cada personagem, para todos os cenários do mod. Os `on...` são
/// chamados pelo jogo e fazem muito mais que isso.
fn camera_function(src: &str) -> Option<String> {
    let script = crate::hx_read::Script::parse(src);
    let event = |n: &str| n.strip_prefix("on").is_some_and(|r| r.starts_with(char::is_uppercase));
    let writes = |b: &str| b.contains(".cameraFocusPoint.x = ") && b.contains("getMidpoint()");
    script.functions().find(|(n, b)| !event(n) && writes(b)).map(|(n, _)| n.to_owned())
}

/// Funções do módulo que só ajustam variáveis usadas por `camera` (a folga da câmera de um cenário). O módulo as chama já
/// com a música andando: não valem para o começo, só para as contas que um step refaz.
fn camera_margins(src: &str, camera: &str) -> Vec<String> {
    let script = crate::hx_read::Script::parse(src);
    let Some(used) = script.body(camera) else { return Vec::new() };
    let uses = |v: &str| used.split(|c: char| !crate::hx_read::is_word(c)).any(|w| w == v);
    let Some(class) = Class::parse(src) else { return Vec::new() };
    let only_margins = |f: &Func| {
        let mut names = Vec::new();
        f.params.is_empty() && assigned(&f.body, &mut names) && !names.is_empty() && names.iter().all(|n| uses(n))
    };
    let mut found: Vec<String> = class.funcs.iter().filter(|(n, f)| &***n != camera && only_margins(f)).map(|(n, _)| n.to_string()).collect();
    found.sort();
    found
}

/// Junta em `names` as variáveis que `s` muda. `false` = ele faz outra coisa além disso.
fn assigned(s: &Stmt, names: &mut Vec<Rc<str>>) -> bool {
    match s {
        Stmt::Nop | Stmt::Break => true,
        Stmt::Expr(Expr::Assign(_, target, _)) => {
            if let Expr::Name(n) = &**target {
                names.push(n.clone());
                return true;
            }
            false
        }
        Stmt::Block(all) => all.iter().all(|s| assigned(s, names)),
        Stmt::If(_, a, b) => assigned(a, names) && assigned(b, names),
        Stmt::Switch(_, cases) => cases.iter().all(|c| c.1.iter().all(|s| assigned(s, names))),
        _ => false,
    }
}

pub use defeat::{Choice, DefeatScreen, Tune};
pub use moves::{Effect, Moves, Strike, Timed, Window};
pub use notes::{kind_of_script, note_script, NoteLook, NoteScript, Reaction};
#[cfg(test)]
pub(crate) use notes::note_script_plain;
pub use character::{DeathOverlay, DeathScript, IconArt, DEATH_ANIMS};
pub(crate) use disk::png_size as image_size;
pub use disk::{death_of, disk_art, for_stage, icon_of, note_script_on_disk, script_quirks, title_of_mods, voice_named};
pub use title::{title, TitleScreen};
pub(crate) use track::same_target;
pub use track::{mix, Target, Track};
pub use voice::{voice, Voice};
mod actor;
mod character;
pub mod codename;
pub mod live;
mod defeat;
mod disk;
pub mod guests;
mod moves;
pub(crate) mod names;
mod notes;
mod title;
mod track;
mod voice;

#[cfg(test)]
pub(crate) mod tests;
