//! Mecânicas que dependem do que o jogador faz a cada instante, e que por isso não saem de uma lista pronta: inimigos que chegam,
//! esperam e batem; quem atravessa a cena correndo; rajadas de tiros; a carta que carrega com os acertos; a tinta na tela; e o
//! coração que foge de golpes dentro de uma arena.
//!
//! As regras vêm de um JSON do mod, ao lado do chart (`data/songs/<música>/encounters.json`) ou do cenário
//! (`data/stages/<cenário>.encounters.json`). O código não conhece nome de mod, música ou personagem. Campo que falta tem um valor
//! neutro; imagem que falta desliga só a peça dela, com um aviso; sem o arquivo, nada disto existe.
//!
//! Tudo é medido em ms da música: pausar para tudo, e [`Encounter::reset`] volta ao começo.

use crate::chart::Direction;
use crate::gfx::{Blend, RenderList, SpriteParams, Tex, TextureStore};
use crate::mechanics::{ActionKey, Slot, BLUE, GOLD, GREEN, RED};
use crate::modifiers::Mechanics;
use crate::render::{VIRTUAL_H, VIRTUAL_W};
use crate::rhythm::{Conductor, GameEvent, Judgement};
use crate::sparrow::Sprite2D;
use crate::stage_script::Rng;
use crate::stage_setup::{Act, Change, Effect, OPPONENT, PLAYER};
use macroquad::prelude::{vec2, Rect, Vec2};
use serde::Deserialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

// ------------------------------------------------------------------------------------------------ o arquivo

/// Uma animação de uma folha.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Clip {
    pub prefix: String,
    pub fps: Option<f32>,
    #[serde(rename = "loop")]
    pub looped: bool,
    /// O desenho sai do lugar dele isto, antes da escala.
    pub offset: [f32; 2],
}

/// De onde uma posição conta.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Anchor {
    #[default]
    World,
    Player,
    Opponent,
}

/// O que um golpe faz com o jogador.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Harm {
    /// Vida que ele tira (0 a 2).
    pub health: f32,
    /// Quantas manchas ele põe na tela.
    pub stains: u32,
    pub sounds: Vec<String>,
    /// Pose do jogador.
    pub anim: String,
    /// Força e segundos.
    pub shake: [f32; 2],
}

/// Inimigo que chega, espera e bate de tempos em tempos. Só o ataque o tira de cena.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Foe {
    pub image: String,
    /// `walk`, `idle`, `windup`, `attack`, `hit` e `dead`.
    pub clips: HashMap<String, Clip>,
    pub scale: f32,
    pub anchor: Anchor,
    pub from: [f32; 2],
    pub to: [f32; 2],
    /// Trechos em steps em que ele pode aparecer. Ao fim de um, ele morre.
    pub steps: Vec<[f64; 2]>,
    pub walk_ms: f64,
    /// Do começo do trecho, ou da morte do anterior, até o próximo sair.
    pub spawn_ms: f64,
    pub hp: u32,
    /// Entre um golpe e outro, e quanto depois de armar ele acerta.
    pub attack_ms: f64,
    pub hit_ms: f64,
    pub harm: Harm,
    /// Pose do jogador ao atacá-lo.
    pub player_anim: String,
    pub hit_sounds: Vec<String>,
    pub dead_sounds: Vec<String>,
    pub attack_sounds: Vec<String>,
}

/// Quem atravessa a cena correndo: encosta e machuca, se o jogador não estiver esquivando.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Runner {
    pub image: String,
    /// `right` e `left`.
    pub clips: HashMap<String, Clip>,
    pub scale: f32,
    /// Altura a partir do jogador.
    pub y: f32,
    /// Pixels por segundo.
    pub speed: f32,
    pub every_beats: i64,
    /// Vazio = a música inteira.
    pub steps: Vec<[f64; 2]>,
    /// Vem do lado de quem a câmera mostra (senão, sorteado).
    pub follows_camera: bool,
    /// Tempo encostado até machucar.
    pub touch_ms: f64,
    pub harm: Harm,
}

/// Tiro de uma rajada.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Shot {
    pub image: String,
    /// Uma delas por tiro, em ordem.
    pub clips: Vec<Clip>,
    pub scale: f32,
    pub additive: bool,
    /// Meio do desenho, a partir do meio do oponente: um por direção (nota), ou o primeiro para todas.
    pub at: Vec<[f32; 2]>,
    /// Quanto depois do disparo ele acerta.
    pub hit_ms: f64,
    pub harm: Harm,
    pub sounds: Vec<String>,
}

/// Rajada do oponente: atira sem parar desde um step até o jogador usar a carta, ou a cada nota dele num trecho.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Gun {
    /// Em que steps ela começa. Só para com a carta.
    pub start_steps: Vec<f64>,
    /// Ou: trechos em que cada nota do oponente é um tiro.
    pub note_steps: Vec<[f64; 2]>,
    pub every_ms: f64,
    pub shot: Shot,
    /// Clarão do disparo.
    pub flash: Option<Shot>,
    /// Depois de tantos acertos, cada tiro tira esta fração a mais que o anterior.
    pub grows_after: u32,
    pub grows: f32,
    /// Uma nota do oponente a cala.
    pub stops_on_note: bool,
    /// Enquanto ela dura, os acertos não curam.
    pub stops_healing: bool,
    /// Sufixo da dança do oponente enquanto ela dura.
    pub opponent_suffix: String,
}

/// Carta que enche com os acertos e, cheia, é usada com a tecla de ataque.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Charge {
    pub max: f32,
    pub per_sick: f32,
    /// Quanto cada tipo de nota enche.
    pub kinds: HashMap<String, f32>,
    pub kind_sound: String,
    pub empty_image: String,
    pub full_image: String,
    /// Canto na tela (HUD de 1280x720, com a barra embaixo).
    pub at: [f32; 2],
    /// Vida que ela devolve, e quanto depois do uso.
    pub health: f32,
    pub delay_ms: f64,
    pub player_anim: String,
    pub opponent_anim: String,
    pub use_sounds: Vec<String>,
    pub hit_sounds: Vec<String>,
}

/// Manchas que cobrem a tela, uma mais feia que a outra, e somem sozinhas.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Stain {
    pub images: Vec<String>,
    pub sound: String,
    pub hold_ms: f64,
    pub fade_ms: f64,
    /// Com tantas de uma vez, o jogador morre. 0 = nunca.
    pub kills_at: u32,
    /// Ou: morre quem é atingido já tendo mais que estas.
    pub kills_over: Option<u32>,
    /// Opacidade de cada mancha. Vazio = opacas.
    pub alphas: Vec<f32>,
}

/// Aberração cromática da câmera: o vermelho e o azul saem do lugar, em fração da largura da tela.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Chroma {
    /// O tempo todo.
    pub base: f32,
    /// A cada nota do oponente: de quanto a quanto, e por quanto tempo (ms), sorteados.
    pub note: Option<[f32; 2]>,
    pub note_ms: [f64; 2],
    /// Quando um ataque é disparado, quando ele é esquivado, e quando o jogador ataca ou usa a carta.
    pub attack: f32,
    pub dodge: f32,
    pub strike: f32,
    /// Quando um golpe da arena dispara.
    pub blast: f32,
    /// Até voltar ao normal.
    pub fade_ms: f64,
}

/// Golpe dentro da arena.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Blast {
    pub image: String,
    pub clip: Clip,
    pub steps: Vec<f64>,
    /// Canto do desenho: x a partir da arena, y a partir do coração.
    pub at: [f32; 2],
    /// Gira para mirar o coração.
    pub aims: bool,
    /// Quando ele passa a machucar, e por quanto tempo.
    pub fire_ms: f64,
    pub burn_ms: f64,
    /// Faixa que machuca, em volta do meio do desenho.
    pub width: f32,
    pub harm: Harm,
    pub ready_sounds: Vec<String>,
    pub fire_sounds: Vec<String>,
    pub shake: [f32; 2],
}

/// Trecho em que as teclas das notas movem um coração dentro de um quadro.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Arena {
    pub steps: Vec<[f64; 2]>,
    pub image: String,
    /// Onde o coração começa, e `[x, y, largura, altura]` do quadro, no mundo.
    pub start: [f32; 2],
    pub bounds: [f32; 4],
    /// Onde a câmera fica enquanto ele dura. Sem isto, segue quem canta.
    pub camera: Option<[f32; 2]>,
    pub speed: f32,
    /// Depois de um golpe, tempo piscando sem se machucar.
    pub safe_ms: f64,
    pub blasts: Vec<Blast>,
}

/// Outro rumo para a música: quem atacar tantas vezes antes de um step vê o script seguir com estas variáveis mudadas.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Route {
    pub attacks: u32,
    pub before_step: f64,
    /// Variáveis do módulo do mod.
    pub set: HashMap<String, serde_json::Value>,
    pub sound: String,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Rules {
    /// Só nestas dificuldades. Vazio = em todas.
    pub difficulties: Vec<String>,
    pub foes: Vec<Foe>,
    pub runners: Vec<Runner>,
    pub guns: Vec<Gun>,
    pub charge: Option<Charge>,
    pub stain: Option<Stain>,
    pub arena: Option<Arena>,
    pub route: Option<Route>,
    /// Pose da esquiva, por quanto tempo ela protege, e quanto esperar até a próxima.
    pub dodge_anim: String,
    pub dodge_ms: f64,
    pub dodge_wait_ms: f64,
    /// Entre um ataque a um inimigo e outro.
    pub attack_wait_ms: f64,
    pub chroma: Option<Chroma>,
    /// O que muda com as mecânicas em [`Mechanics::Hell`]: campos deste mesmo arquivo, que trocam os de cima.
    pub hell: Option<serde_json::Value>,
    /// De onde os números saíram ([`crate::drift`]).
    pub from: Vec<crate::drift::Origin>,
    /// As notas da música põem manchas: elas valem mesmo sem outra mecânica.
    #[serde(skip)]
    pub stained_by_notes: bool,
}

impl Rules {
    /// `None` = o arquivo não é utilizável (com o motivo no log).
    pub fn parse(text: &str, difficulty: &str, level: Mechanics) -> Option<Self> {
        let rules = Self::parse_any(text, level)?;
        let mine = rules.difficulties.is_empty() || rules.difficulties.iter().any(|d| d.eq_ignore_ascii_case(difficulty));
        mine.then_some(rules)
    }

    /// Como [`parse`](Self::parse), em qualquer dificuldade.
    pub fn parse_any(text: &str, level: Mechanics) -> Option<Self> {
        let read = || -> serde_json::Result<Self> {
            let mut v: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))?;
            if let Some(serde_json::Value::Object(hell)) = v.get("hell").cloned().filter(|_| level == Mechanics::Hell) {
                patch(&mut v, serde_json::Value::Object(hell));
            }
            serde_json::from_value(v)
        };
        let rules = read().map_err(|e| eprintln!("[encounter] WARN: arquivo ignorado: {e}")).ok()?;
        Some(rules.sane())
    }

    /// Números que travariam o jogo ou dividiriam por zero viram outros que não.
    fn sane(mut self) -> Self {
        let scale = |s: &mut f32| *s = if s.is_finite() && *s > 0.0 { s.min(20.0) } else { 1.0 };
        for f in &mut self.foes {
            scale(&mut f.scale);
            f.hp = f.hp.max(1);
            f.walk_ms = f.walk_ms.max(1.0);
            f.attack_ms = f.attack_ms.max(500.0);
            f.spawn_ms = f.spawn_ms.max(0.0);
        }
        for r in &mut self.runners {
            scale(&mut r.scale);
            r.speed = r.speed.abs().max(50.0);
        }
        for g in &mut self.guns {
            scale(&mut g.shot.scale);
            if let Some(f) = &mut g.flash {
                scale(&mut f.scale);
            }
            g.every_ms = g.every_ms.max(50.0);
        }
        if let Some(c) = &mut self.charge {
            c.max = c.max.max(1.0);
        }
        self
    }

    /// As regras da música, senão as do cenário. Com as mecânicas desligadas, nenhuma.
    pub fn find(song: &str, stage: &str, difficulty: &str, level: Mechanics) -> Option<Self> {
        if level == Mechanics::Off {
            return None;
        }
        let safe = crate::script_entry::safe_name;
        let song = safe(song).then(|| format!("data/songs/{song}/encounters.json"));
        let stage = safe(stage).then(|| format!("data/stages/{stage}.encounters.json"));
        let (rel, path) = song.into_iter().chain(stage).find_map(|p| crate::assets::find_asset(&p).map(|f| (p, f)))?;
        let rules = Self::parse(&std::fs::read_to_string(&path).ok()?, difficulty, level)?;
        if let Some(root) = mod_root(&path, &rel) {
            crate::drift::check(&root, &rel, &rules.from);
        }
        Some(rules)
    }

    /// Imagens, animações e sons que as regras pedem e que `has` não acha: `(o que é, nome)`.
    pub fn missing(&self, has: &dyn Fn(Asset) -> bool) -> Vec<String> {
        let mut out = Vec::new();
        let mut sheet = |image: &str, clips: &mut dyn Iterator<Item = &Clip>| {
            if !has(Asset::Image(image)) {
                out.push(format!("imagem {image}"));
                return;
            }
            out.extend(clips.filter(|c| !has(Asset::Clip(image, &c.prefix))).map(|c| format!("animação `{}` de {image}", c.prefix)));
        };
        self.foes.iter().for_each(|f| sheet(&f.image, &mut f.clips.values()));
        self.runners.iter().for_each(|r| sheet(&r.image, &mut r.clips.values()));
        for s in self.guns.iter().flat_map(|g| std::iter::once(&g.shot).chain(&g.flash)) {
            sheet(&s.image, &mut s.clips.iter());
        }
        if let Some(c) = &self.charge {
            [&c.empty_image, &c.full_image].into_iter().for_each(|i| sheet(i, &mut std::iter::empty()));
        }
        self.stain.iter().flat_map(|s| &s.images).for_each(|i| sheet(i, &mut std::iter::empty()));
        if let Some(a) = &self.arena {
            sheet(&a.image, &mut std::iter::empty());
            a.blasts.iter().for_each(|b| sheet(&b.image, &mut std::iter::once(&b.clip)));
        }
        let mut sounds: Vec<&String> = Vec::new();
        for f in &self.foes {
            sounds.extend(f.harm.sounds.iter().chain(&f.hit_sounds).chain(&f.dead_sounds).chain(&f.attack_sounds));
        }
        sounds.extend(self.runners.iter().flat_map(|r| &r.harm.sounds));
        sounds.extend(self.guns.iter().flat_map(|g| g.shot.sounds.iter().chain(&g.shot.harm.sounds)));
        if let Some(c) = &self.charge {
            sounds.extend(c.use_sounds.iter().chain(&c.hit_sounds).chain([&c.kind_sound]));
        }
        sounds.extend(self.arena.iter().flat_map(|a| &a.blasts).flat_map(|b| b.ready_sounds.iter().chain(&b.fire_sounds).chain(&b.harm.sounds)));
        sounds.extend(self.stain.iter().map(|s| &s.sound));
        sounds.extend(self.route.iter().map(|r| &r.sound));
        out.extend(sounds.into_iter().filter(|s| !s.is_empty() && !has(Asset::Sound(s))).map(|s| format!("som {s}")));
        let spans = self.foes.iter().map(|f| &f.steps).chain(self.runners.iter().map(|r| &r.steps)).chain(self.guns.iter().map(|g| &g.note_steps)).chain(self.arena.iter().map(|a| &a.steps));
        out.extend(spans.flatten().filter(|s| s[0] >= s[1]).map(|s| format!("trecho de steps ao contrário: {s:?}")));
        out.sort();
        out.dedup();
        out
    }
}

/// O que [`Rules::missing`] pergunta.
#[derive(Debug, Clone, Copy)]
pub enum Asset<'a> {
    Image(&'a str),
    Clip(&'a str, &'a str),
    Sound(&'a str),
}

/// Põe os campos de `with` em `v`, objeto a objeto. Numa lista, `{"0": {...}}` mexe só naquele item; outra lista a troca inteira.
fn patch(v: &mut serde_json::Value, with: serde_json::Value) {
    match (v, with) {
        (serde_json::Value::Array(a), serde_json::Value::Object(b)) => {
            for (k, x) in b {
                if let Some(item) = k.parse::<usize>().ok().and_then(|i| a.get_mut(i)) {
                    patch(item, x);
                }
            }
        }
        (serde_json::Value::Object(a), serde_json::Value::Object(b)) => {
            for (k, x) in b {
                patch(a.entry(k).or_insert(serde_json::Value::Null), x);
            }
        }
        (v, with) => *v = with,
    }
}

/// Raiz do mod dono de `path`, achado como `rel`: no overlay, a do mod a que ele pertence.
pub fn mod_root(path: &Path, rel: &str) -> Option<PathBuf> {
    let root = path.ancestors().nth(rel.split('/').count())?;
    let parent = root.parent()?;
    if parent.file_name().is_some_and(|n| n == crate::mods::OVERLAY) {
        return Some(parent.parent()?.join(root.file_name()?));
    }
    Some(root.to_path_buf())
}

// ------------------------------------------------------------------------------------------------ a partida

/// Quem está na cena neste quadro.
#[derive(Debug, Clone, Copy)]
pub struct Cast {
    pub player: Rect,
    pub opponent: Rect,
    /// A câmera está no jogador.
    pub on_player: bool,
}

/// O que o jogador fez neste quadro.
#[derive(Debug, Clone, Copy, Default)]
pub struct Hands {
    pub dodge: bool,
    pub attack: bool,
    /// Faixas seguradas.
    pub held: [bool; 4],
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Mood {
    /// O próximo sai aqui.
    Away(f64),
    Walk(f64),
    /// Parado, com o último golpe dado aqui.
    Idle(f64),
    Windup(f64),
    /// `true` = o golpe já foi resolvido.
    Attack(f64, bool),
    Hit(f64),
    Dead(f64),
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct FoeNow {
    mood: Mood,
    hp: u32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct RunnerNow {
    left: bool,
    start: f64,
    x: f32,
    touched: f64,
    done: bool,
}

/// Tiro (ou clarão) no ar.
#[derive(Debug, Clone, Copy, PartialEq)]
struct ShotNow {
    gun: usize,
    flash: bool,
    clip: usize,
    at: Vec2,
    start: f64,
    /// Dano que falta dar. `None` = já deu, ou é só um clarão.
    harm: Option<f32>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct BlastNow {
    kind: usize,
    at: Vec2,
    angle: f32,
    start: f64,
    fired: bool,
}

/// Tudo que muda durante a partida.
#[derive(Debug, Clone, Default, PartialEq)]
struct Now {
    last_ms: f64,
    last_beat: i64,
    foes: Vec<FoeNow>,
    runners: Vec<Option<RunnerNow>>,
    /// Rajada em andamento: desde quando, e o próximo tiro.
    firing: Vec<Option<f64>>,
    /// Quantos tiros já acertaram, e o quanto eles cresceram.
    hits: u32,
    growth: f32,
    fired: usize,
    shots: Vec<ShotNow>,
    charge: f32,
    stains: u32,
    /// Quantas havia antes da última: é ela que diz a imagem.
    stains_before: u32,
    stained_at: f64,
    /// Último salto da aberração cromática: quanto, quando e por quanto tempo.
    chroma: (f32, f64, f64),
    heart: Vec2,
    in_arena: bool,
    heart_safe: f64,
    /// Ataques que o script aceitou, para a rota.
    strikes: u32,
    blasts: Vec<BlastNow>,
    dodge_at: f64,
    attack_at: f64,
    /// Efeitos marcados para depois.
    later: Vec<(f64, Effect)>,
}

/// Folha com as animações das regras, ou uma imagem parada.
enum Art {
    Sheet(Sprite2D),
    Still(Tex),
}

/// Momentos em que a imagem se separa ([`Chroma`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flash {
    Attack,
    Dodge,
    Strike,
    Blast,
}

/// As mecânicas de uma música, com a arte carregada.
pub struct Encounter {
    pub rules: Rules,
    art: HashMap<String, Art>,
    conductor: Conductor,
    rng: Rng,
    seed: u64,
    now: Now,
}

const NEVER: f64 = -1e12;

fn inside(spans: &[[f64; 2]], step: f64) -> bool {
    spans.iter().any(|s| s[0] <= step && step < s[1])
}

fn seconds(ms: f64) -> f32 {
    (ms / 1000.0) as f32
}

/// Nome da animação `i` de um tiro na folha dele.
fn clip_name(i: usize) -> &'static str {
    ["#0", "#1", "#2", "#3", "#4", "#5", "#6", "#7"][i % 8]
}

impl Encounter {
    /// Carrega a arte que as regras pedem. Peça sem imagem, ou sem uma animação que ela não pode perder, sai das regras.
    pub fn load(store: &mut dyn TextureStore, rules: Rules, conductor: Conductor, seed: u64) -> Option<Self> {
        Self::with_art(rules, conductor, seed, &mut |image, clips| load_art(store, image, clips))
    }

    fn with_art(mut rules: Rules, conductor: Conductor, seed: u64, load: &mut dyn FnMut(&str, &[(String, Clip)]) -> Option<Art>) -> Option<Self> {
        let mut art = HashMap::new();
        // `need`: animações sem as quais a peça não existe.
        let mut get = |image: &str, clips: Vec<(String, Clip)>, need: &[&str]| -> bool {
            let key = image.to_owned();
            if !art.contains_key(&key) {
                let Some(a) = load(image, &clips) else {
                    eprintln!("[encounter] `{image}`: sem a imagem ou as animações pedidas; a mecânica dela fica desligada");
                    return false;
                };
                art.insert(key.clone(), a);
            }
            need.iter().all(|n| match &mut art.get_mut(&key) {
                Some(Art::Sheet(s)) => s.player.has(n) || clips.iter().any(|(c, clip)| c == n && add_clip(s, c, clip)),
                Some(Art::Still(_)) => clips.is_empty(),
                None => false,
            })
        };
        let named = |m: &HashMap<String, Clip>, tag: &str| m.iter().map(|(n, c)| (format!("{tag}{n}"), c.clone())).collect::<Vec<_>>();
        let listed = |l: &[Clip]| l.iter().enumerate().take(8).map(|(i, c)| (clip_name(i).to_owned(), c.clone())).collect::<Vec<_>>();
        rules.foes.retain(|f| get(&f.image, named(&f.clips, ""), &["walk", "idle", "attack"]));
        rules.runners.retain(|r| get(&r.image, named(&r.clips, ""), &["left", "right"]));
        rules.guns.retain(|g| !g.shot.clips.is_empty() && !g.shot.at.is_empty() && get(&g.shot.image, listed(&g.shot.clips), &["#0"]));
        for g in &mut rules.guns {
            // O clarão pode sair da mesma folha dos tiros.
            let clips = |f: &Shot| f.clips.iter().map(|c| ("flash".to_owned(), c.clone())).take(1).collect::<Vec<_>>();
            g.flash = g.flash.take().filter(|f| !f.at.is_empty() && get(&f.image, clips(f), &["flash"]));
        }
        rules.charge = rules.charge.take().filter(|c| get(&c.empty_image, Vec::new(), &[]) && get(&c.full_image, Vec::new(), &[]));
        if let Some(s) = &mut rules.stain {
            s.images.retain(|i| get(i, Vec::new(), &[]));
        }
        rules.arena = rules.arena.take().filter(|a| get(&a.image, Vec::new(), &[]));
        if let Some(a) = &mut rules.arena {
            a.blasts.retain(|b| get(&b.image, vec![("blast".into(), b.clip.clone())], &["blast"]));
        }
        let empty = rules.foes.is_empty() && rules.runners.is_empty() && rules.guns.is_empty() && rules.charge.is_none() && rules.arena.is_none();
        let stained = rules.stained_by_notes && rules.stain.as_ref().is_some_and(|s| !s.images.is_empty());
        if empty && rules.route.is_none() && rules.chroma.is_none() && !stained {
            return None;
        }
        let mut e = Self { rules, art, conductor, rng: Rng::new(seed), seed, now: Now::default() };
        e.reset();
        Some(e)
    }

    pub fn release(&mut self, store: &mut dyn TextureStore) {
        for (_, a) in self.art.drain() {
            let tex = match a {
                Art::Sheet(s) => s.tex,
                Art::Still(t) => t,
            };
            store.release(tex.id);
        }
    }

    /// Começo da música: ninguém em cena, nada carregado, nada marcado.
    pub fn reset(&mut self) {
        self.rng = Rng::new(self.seed);
        self.now = Now {
            last_ms: f64::NEG_INFINITY,
            foes: self.rules.foes.iter().map(|f| FoeNow { mood: Mood::Away(f64::INFINITY), hp: f.hp }).collect(),
            runners: vec![None; self.rules.runners.len()],
            firing: vec![None; self.rules.guns.len()],
            growth: 1.0,
            stained_at: NEVER,
            chroma: (0.0, NEVER, 0.0),
            heart: self.rules.arena.as_ref().map_or(Vec2::ZERO, |a| a.start.into()),
            heart_safe: NEVER,
            dodge_at: NEVER,
            attack_at: NEVER,
            ..Now::default()
        };
    }

    fn clip_len(&self, image: &str, name: &str) -> f64 {
        match self.art.get(image) {
            Some(Art::Sheet(s)) => s.player.length_of(name).map_or(0.0, |s| f64::from(s) * 1000.0),
            _ => 0.0,
        }
    }

    fn pick<'a>(&mut self, list: &'a [String]) -> Option<&'a String> {
        let i = (self.rng.next_f32() * list.len() as f32) as usize;
        list.get(i.min(list.len().saturating_sub(1)))
    }

    fn say(&mut self, list: &[String], out: &mut Vec<Effect>) {
        if let Some(s) = self.pick(list) {
            out.push(Effect::Sound(sound(s), 1.0));
        }
    }

    fn pose(who: usize, anim: &str, out: &mut Vec<Effect>) {
        if !anim.is_empty() {
            out.push(Effect::Look(Change::Act(who, Act::Play(anim.into(), true))));
        }
    }

    pub(crate) fn hurt(&mut self, harm: &Harm, times: f32, now: f64, out: &mut Vec<Effect>) {
        self.say(&harm.sounds, out);
        Self::pose(PLAYER, &harm.anim, out);
        if harm.shake[0] > 0.0 {
            out.push(Effect::Shake(harm.shake[0], harm.shake[1]));
        }
        if harm.health > 0.0 {
            out.push(Effect::Health(-harm.health * times));
        }
        if harm.stains > 0 && let Some(s) = &self.rules.stain {
            // Uma mancha que já estava sumindo recomeça a conta.
            if now >= self.now.stained_at + s.hold_ms + s.fade_ms {
                self.now.stains = 0;
            }
            self.now.stains_before = self.now.stains;
            self.now.stains += harm.stains;
            self.now.stained_at = now;
            if !s.sound.is_empty() {
                out.push(Effect::Sound(sound(&s.sound), 1.0));
            }
            if s.kills_at > 0 && self.now.stains >= s.kills_at || s.kills_over.is_some_and(|n| self.now.stains_before > n) {
                out.push(Effect::Kill);
            }
        }
    }

    /// Um ataque saiu, foi esquivado, ou o jogador bateu.
    pub fn flash(&mut self, what: Flash, now: f64) {
        let Some(c) = &self.rules.chroma else { return };
        let value = match what {
            Flash::Attack => c.attack,
            Flash::Dodge => c.dodge,
            Flash::Strike => c.strike,
            Flash::Blast => c.blast,
        };
        if value > 0.0 {
            self.now.chroma = (value, now, c.fade_ms);
        }
    }

    /// Quanto o vermelho e o azul estão fora do lugar agora.
    pub fn chroma(&self, now: f64) -> f32 {
        let Some(c) = &self.rules.chroma else { return 0.0 };
        let (value, at, ms) = self.now.chroma;
        let k = if ms > 0.0 { ((now - at) / ms).clamp(0.0, 1.0) as f32 } else { 1.0 };
        if now < at { c.base } else { value + (c.base - value) * k }
    }

    fn dodging(&self, now: f64) -> bool {
        now - self.now.dodge_at < self.rules.dodge_ms
    }

    /// Há algo de que esquivar com a tecla?
    fn dodges(&self) -> bool {
        !self.rules.foes.is_empty() || !self.rules.runners.is_empty()
    }

    /// Os acertos não curam agora.
    pub fn stops_healing(&self) -> bool {
        self.now.firing.iter().zip(&self.rules.guns).any(|(f, g)| f.is_some() && g.stops_healing)
    }

    pub fn in_arena(&self) -> bool {
        self.now.in_arena
    }

    /// Ponto em que a arena prende a câmera agora.
    pub fn camera(&self) -> Option<Vec2> {
        self.rules.arena.as_ref().filter(|_| self.now.in_arena)?.camera.map(Vec2::from)
    }

    /// Quantos ataques e até quando, para a música mudar de rumo.
    pub fn takes_route(&self, now: f64) -> bool {
        self.rules.route.as_ref().is_some_and(|r| self.now.strikes >= r.attacks && now >= self.conductor.ms_at_step(r.before_step))
    }

    /// O jogador usou o ataque que o script da música aceita.
    pub fn on_strike(&mut self, now: f64) {
        let Some(r) = self.rules.route.as_ref().filter(|r| now < self.conductor.ms_at_step(r.before_step)) else { return };
        self.now.strikes += 1;
        if self.now.strikes == r.attacks && !r.sound.is_empty() {
            let at = now + self.conductor.crochet_at(now);
            self.now.later.push((at, Effect::Sound(sound(&r.sound), 1.0)));
        }
    }

    #[cfg(test)]
    pub(crate) fn state(&self) -> impl std::fmt::Debug + '_ {
        &self.now
    }

    /// Imagem do coração: o script do cenário também tem um, parado.
    pub fn owns_image(&self, image: &str) -> bool {
        self.rules.arena.as_ref().is_some_and(|a| a.image == image)
    }

    /// Uma nota: a carta enche com as do jogador, e o oponente atira com as dele.
    pub fn on_note(&mut self, ev: &GameEvent, kind: Option<&str>, now: f64, cast: &Cast, out: &mut Vec<Effect>) {
        match *ev {
            GameEvent::PlayerHit { judgement, .. } => {
                let Some(c) = &self.rules.charge else { return };
                let extra = kind.and_then(|k| c.kinds.get(k)).copied();
                if extra.is_some() && !c.kind_sound.is_empty() {
                    out.push(Effect::Sound(sound(&c.kind_sound), 1.0));
                }
                let more = extra.unwrap_or(0.0) + if judgement == Judgement::Sick { c.per_sick } else { 0.0 };
                self.now.charge = (self.now.charge + more).min(c.max);
            }
            GameEvent::OpponentHit { direction } => {
                if let Some(c) = &self.rules.chroma
                    && let Some([low, high]) = c.note
                {
                    let (value, ms) = (low + (high - low) * self.rng.next_f32(), c.note_ms[0] + (c.note_ms[1] - c.note_ms[0]) * f64::from(self.rng.next_f32()));
                    self.now.chroma = (value, now, ms);
                }
                let step = self.conductor.step_at(now);
                for i in 0..self.rules.guns.len() {
                    if self.rules.guns[i].stops_on_note {
                        self.silence(i, out);
                    }
                }
                for i in 0..self.rules.guns.len() {
                    if inside(&self.rules.guns[i].note_steps, step) {
                        self.shoot(i, direction, now, cast, out);
                    }
                }
            }
            _ => {}
        }
    }

    fn shoot(&mut self, gun: usize, dir: Direction, now: f64, cast: &Cast, out: &mut Vec<Effect>) {
        let g = self.rules.guns[gun].clone();
        let middle = vec2(cast.opponent.x + cast.opponent.w / 2.0, cast.opponent.y + cast.opponent.h / 2.0);
        let place = |s: &Shot| middle + Vec2::from(*s.at.get(dir.index()).unwrap_or(&s.at[0]));
        // Um chart com notas grudadas não enche a tela.
        if self.now.shots.len() >= 64 {
            return;
        }
        if let Some(f) = &g.flash {
            self.now.shots.push(ShotNow { gun, flash: true, clip: 0, at: place(f), start: now, harm: None });
        }
        if g.grows_after > 0 && self.now.hits >= g.grows_after {
            self.now.growth = (self.now.growth + g.grows).min(20.0);
        }
        let clip = self.now.fired % g.shot.clips.len().min(8);
        self.now.fired += 1;
        self.now.shots.push(ShotNow { gun, flash: false, clip, at: place(&g.shot), start: now, harm: Some(if g.grows_after > 0 { self.now.growth } else { 1.0 }) });
        self.say(&g.shot.sounds, out);
    }

    /// Avança até `now` (ms da música) e põe em `out` o que acontece neste quadro. `started`: o jogador já pontuou.
    pub fn step(&mut self, now: f64, dt: f32, hands: Hands, cast: &Cast, started: bool, out: &mut Vec<Effect>) {
        if !now.is_finite() {
            return;
        }
        let last = std::mem::replace(&mut self.now.last_ms, now);
        let (step, before) = (self.conductor.step_at(now), if last.is_finite() { self.conductor.step_at(last) } else { f64::NEG_INFINITY });
        let crossed = |s: f64| before < s && s <= step;
        let mut i = 0;
        while i < self.now.later.len() {
            if self.now.later[i].0 <= now {
                out.push(self.now.later.remove(i).1);
            } else {
                i += 1;
            }
        }
        if hands.dodge && self.dodges() && !self.now.in_arena && now >= 0.0 && now - self.now.dodge_at >= self.rules.dodge_wait_ms {
            self.now.dodge_at = now;
            Self::pose(PLAYER, &self.rules.dodge_anim.clone(), out);
        }
        if hands.attack && now >= 0.0 {
            self.attack(now, out);
        }
        for i in 0..self.rules.foes.len() {
            self.step_foe(i, now, step, out);
        }
        for i in 0..self.rules.runners.len() {
            self.step_runner(i, now, dt, step, cast, out);
        }
        self.now.last_beat = self.conductor.beat_at(now).floor() as i64;
        for i in 0..self.rules.guns.len() {
            let g = &self.rules.guns[i];
            if self.now.firing[i].is_none() && g.start_steps.iter().any(|s| crossed(*s)) {
                self.now.firing[i] = Some(now);
                if !g.opponent_suffix.is_empty() {
                    Self::suffix(&g.opponent_suffix, out);
                }
            }
            let every = g.every_ms;
            // Um quadro longo não vira uma saraivada: no máximo um tiro por quadro.
            if let Some(next) = self.now.firing[i].filter(|n| *n <= now) {
                self.now.firing[i] = Some((next + every).max(now));
                if started {
                    self.shoot(i, Direction::Left, now, cast, out);
                }
            }
        }
        self.step_shots(now, out);
        self.step_arena(now, dt, step, &crossed, hands, out);
    }

    /// A rajada `i` para, e o oponente volta a dançar como antes.
    fn silence(&mut self, i: usize, out: &mut Vec<Effect>) {
        if self.now.firing[i].take().is_some() && !self.rules.guns[i].opponent_suffix.is_empty() {
            Self::suffix("", out);
        }
    }

    fn suffix(suffix: &str, out: &mut Vec<Effect>) {
        out.push(Effect::Look(Change::Act(OPPONENT, Act::IdleSuffix(suffix.into()))));
    }

    /// A tecla de ataque: a carta cheia, ou o inimigo que espera.
    fn attack(&mut self, now: f64, out: &mut Vec<Effect>) {
        if let Some(c) = self.rules.charge.clone().filter(|c| self.now.charge >= c.max) {
            self.now.charge = 0.0;
            self.flash(Flash::Strike, now);
            (self.now.hits, self.now.growth) = (0, 1.0);
            (0..self.rules.guns.len()).for_each(|i| self.silence(i, out));
            Self::pose(PLAYER, &c.player_anim, out);
            self.say(&c.use_sounds, out);
            let mut late = vec![Effect::Health(c.health)];
            Self::pose(OPPONENT, &c.opponent_anim, &mut late);
            self.say(&c.hit_sounds, &mut late);
            self.now.later.extend(late.into_iter().map(|e| (now + c.delay_ms, e)));
        }
        if self.rules.foes.is_empty() || now - self.now.attack_at < self.rules.attack_wait_ms {
            return;
        }
        // Vai em quem está na frente do jogador; se são dois, em quem está para bater.
        let waiting = |m: Mood| match m {
            Mood::Windup(t) => Some(t - 1e9),
            Mood::Idle(t) | Mood::Attack(t, _) => Some(t),
            _ => None,
        };
        let near = (0..self.now.foes.len()).filter_map(|i| Some((i, waiting(self.now.foes[i].mood)?))).min_by(|a, b| a.1.total_cmp(&b.1));
        let Some((i, _)) = near else { return };
        self.now.attack_at = now;
        let f = self.rules.foes[i].clone();
        Self::pose(PLAYER, &f.player_anim, out);
        let foe = &mut self.now.foes[i];
        foe.hp -= 1;
        if foe.hp == 0 {
            foe.mood = Mood::Dead(now);
            self.say(&f.dead_sounds, out);
        } else {
            foe.mood = Mood::Hit(now);
            self.say(&f.hit_sounds, out);
        }
    }

    fn step_foe(&mut self, i: usize, now: f64, step: f64, out: &mut Vec<Effect>) {
        let (hp, spawn, walk, every, wait) = {
            let f = &self.rules.foes[i];
            (f.hp, f.spawn_ms, f.walk_ms, f.attack_ms, f.hit_ms)
        };
        let active = inside(&self.rules.foes[i].steps, step);
        let length = |e: &Self, n: &str| e.clip_len(&e.rules.foes[i].image, n);
        let mood = self.now.foes[i].mood;
        let next = match mood {
            Mood::Away(at) if active && at == f64::INFINITY => Mood::Away(now + spawn),
            Mood::Away(at) if active && now >= at => {
                self.now.foes[i].hp = hp;
                Mood::Walk(now)
            }
            Mood::Away(_) if !active => Mood::Away(f64::INFINITY),
            Mood::Dead(at) if now - at >= length(self, "dead") => Mood::Away(if active { now + spawn } else { f64::INFINITY }),
            // O trecho acabou: quem está em cena cai.
            Mood::Walk(_) | Mood::Idle(_) | Mood::Windup(_) | Mood::Attack(..) | Mood::Hit(_) if !active => {
                let sounds = self.rules.foes[i].dead_sounds.clone();
                self.say(&sounds, out);
                Mood::Dead(now)
            }
            Mood::Walk(at) if now - at >= walk => Mood::Idle(now),
            Mood::Idle(at) if now - at >= every => Mood::Windup(now),
            Mood::Windup(at) if now - at >= length(self, "windup") => {
                let sounds = self.rules.foes[i].attack_sounds.clone();
                self.say(&sounds, out);
                Mood::Attack(now, false)
            }
            Mood::Attack(at, false) if now - at >= wait => {
                if !self.dodging(now) {
                    let harm = self.rules.foes[i].harm.clone();
                    self.hurt(&harm, 1.0, now, out);
                }
                Mood::Attack(at, true)
            }
            // O próximo golpe conta de quando ele armou este.
            Mood::Attack(at, true) if now - at >= length(self, "attack") => Mood::Idle(at),
            Mood::Hit(at) if now - at >= length(self, "hit") => Mood::Idle(now),
            other => other,
        };
        self.now.foes[i].mood = next;
    }

    fn step_runner(&mut self, i: usize, now: f64, dt: f32, step: f64, cast: &Cast, out: &mut Vec<Effect>) {
        let r = &self.rules.runners[i];
        let beat = self.conductor.beat_at(now).floor() as i64;
        let due = r.every_beats > 0 && beat > 0 && beat != self.now.last_beat && beat % r.every_beats == 0;
        let size = self.size(&r.image, "right") * r.scale;
        let (speed, touch, follows) = (r.speed, r.touch_ms, r.follows_camera);
        let here = r.steps.is_empty() || inside(&r.steps, step);
        // Fora da tela dos dois lados, qualquer que seja o zoom do cenário.
        let edge = [cast.player.x - VIRTUAL_W * 2.0 - size.x, cast.player.x + cast.player.w + VIRTUAL_W * 2.0];
        match self.now.runners[i] {
            None if due && here => {
                let left = if follows { cast.on_player } else { self.rng.next_f32() < 0.5 };
                self.now.runners[i] = Some(RunnerNow { left, start: now, x: if left { edge[1] } else { edge[0] }, touched: 0.0, done: false });
            }
            Some(mut n) => {
                n.x += speed * dt * if n.left { -1.0 } else { 1.0 };
                let middle = n.x + size.x / 2.0;
                let near = (middle - (cast.player.x + cast.player.w / 2.0)).abs() < (cast.player.w + size.x * 0.4) / 2.0;
                if near && !n.done && !self.dodging(now) {
                    n.touched += f64::from(dt) * 1000.0;
                    if n.touched >= touch {
                        n.done = true;
                        let harm = self.rules.runners[i].harm.clone();
                        self.hurt(&harm, 1.0, now, out);
                    }
                } else if near && self.dodging(now) {
                    // Esquivou deste: ele já passou.
                    n.done = true;
                }
                self.now.runners[i] = Some(n).filter(|n| if n.left { n.x > edge[0] } else { n.x < edge[1] });
            }
            None => {}
        }
    }

    fn step_shots(&mut self, now: f64, out: &mut Vec<Effect>) {
        let mut shots = std::mem::take(&mut self.now.shots);
        for s in &mut shots {
            let g = &self.rules.guns[s.gun];
            if now - s.start >= g.shot.hit_ms && let Some(times) = s.harm.take() {
                let harm = g.shot.harm.clone();
                self.now.hits += u32::from(g.grows_after > 0);
                self.hurt(&harm, times, now, out);
            }
        }
        shots.retain(|s| {
            let g = &self.rules.guns[s.gun];
            let length = match (&g.flash, s.flash) {
                (Some(f), true) => self.clip_len(&f.image, "flash"),
                _ => self.clip_len(&g.shot.image, clip_name(s.clip)).max(g.shot.hit_ms),
            };
            now - s.start < length
        });
        self.now.shots = shots;
    }

    fn step_arena(&mut self, now: f64, dt: f32, step: f64, crossed: &dyn Fn(f64) -> bool, hands: Hands, out: &mut Vec<Effect>) {
        // Fora do lugar enquanto isto roda: nada aqui precisa dela em `rules`.
        let Some(a) = self.rules.arena.take() else { return };
        let inside_now = inside(&a.steps, step);
        if inside_now && !self.now.in_arena {
            self.now.heart = a.start.into();
        }
        self.now.in_arena = inside_now;
        let size = self.size(&a.image, "");
        if inside_now {
            let axis = |less: Direction, more: Direction| f32::from(u8::from(hands.held[more.index()])) - f32::from(u8::from(hands.held[less.index()]));
            let go = vec2(axis(Direction::Left, Direction::Right), axis(Direction::Up, Direction::Down)) * a.speed * dt;
            let [x, y, w, h] = a.bounds;
            self.now.heart = (self.now.heart + go).clamp(vec2(x, y), vec2(x + (w - size.x).max(0.0), y + (h - size.y).max(0.0)));
            for (kind, b) in a.blasts.iter().enumerate() {
                if b.steps.iter().any(|s| crossed(*s)) && self.now.blasts.len() < 16 {
                    let at = vec2(a.bounds[0] + b.at[0], self.now.heart.y + b.at[1]);
                    let to = self.now.heart - at;
                    let angle = if b.aims && to.x != 0.0 { (to.y / to.x).atan() } else { 0.0 };
                    self.now.blasts.push(BlastNow { kind, at, angle, start: now, fired: false });
                    self.say(&b.ready_sounds, out);
                }
            }
        }
        let mut blasts = std::mem::take(&mut self.now.blasts);
        for n in &mut blasts {
            let b = &a.blasts[n.kind];
            let t = now - n.start;
            if t >= b.fire_ms && !n.fired {
                n.fired = true;
                self.say(&b.fire_sounds, out);
                self.flash(Flash::Blast, now);
                if b.shake[0] > 0.0 {
                    out.push(Effect::Shake(b.shake[0], b.shake[1]));
                }
            }
            let burning = n.fired && t < b.fire_ms + b.burn_ms;
            if burning && inside_now && now >= self.now.heart_safe {
                // Distância do meio do coração até a linha do golpe.
                let middle = n.at + self.size(&b.image, "blast") / 2.0;
                let d = self.now.heart + size / 2.0 - middle;
                let off = (d.y * n.angle.cos() - d.x * n.angle.sin()).abs();
                if off < b.width / 2.0 + size.y * 0.3 {
                    self.now.heart_safe = now + a.safe_ms;
                    self.hurt(&b.harm, 1.0, now, out);
                }
            }
        }
        blasts.retain(|n| now - n.start < self.clip_len(&a.blasts[n.kind].image, "blast").max(a.blasts[n.kind].fire_ms + a.blasts[n.kind].burn_ms));
        self.now.blasts = blasts;
        self.rules.arena = Some(a);
    }

    // -------------------------------------------------------------------------------------------- desenho

    fn size(&self, image: &str, clip: &str) -> Vec2 {
        match self.art.get(image) {
            Some(Art::Sheet(s)) => s.player.frame_of(clip).and_then(|i| s.atlas.frame_clamped(i)).map_or(Vec2::ZERO, |f| f.logical_size()),
            Some(Art::Still(t)) => vec2(t.w, t.h),
            None => Vec2::ZERO,
        }
    }

    /// Quadro de `clip` aos `ms`, com o canto do quadro em `pos`.
    fn draw(&self, out: &mut RenderList, image: &str, clip: &str, ms: f64, pos: Vec2, scale: f32, blend: Blend) {
        match self.art.get(image) {
            Some(Art::Sheet(s)) => {
                if let Some(i) = s.player.frame_at(clip, seconds(ms)) {
                    s.frame_blend(out, i, pos, Vec2::splat(scale), 0xFFFF_FFFF, false, blend);
                }
            }
            Some(Art::Still(t)) => out.sprite(*t, pos.x, pos.y, 0xFFFF_FFFF, &SpriteParams { dest_size: Some([t.w * scale, t.h * scale]), ..Default::default() }, blend),
            None => {}
        }
    }

    /// Onde o canto de um inimigo está agora, sem o offset da animação.
    fn foe_at(&self, i: usize, now: f64, cast: &Cast) -> Vec2 {
        let f = &self.rules.foes[i];
        let base = match f.anchor {
            Anchor::World => Vec2::ZERO,
            Anchor::Player => vec2(cast.player.x, cast.player.y),
            Anchor::Opponent => vec2(cast.opponent.x, cast.opponent.y),
        };
        let k = if let Mood::Walk(at) = self.now.foes[i].mood { ((now - at) / f.walk_ms).clamp(0.0, 1.0) as f32 } else { 1.0 };
        base + Vec2::from(f.from).lerp(f.to.into(), k)
    }

    /// Por cima dos personagens, com a câmera do mundo já posta em `out`. `calm`: sem piscar.
    pub fn render_world(&self, out: &mut RenderList, now: f64, cast: &Cast, calm: bool) {
        for (i, f) in self.rules.foes.iter().enumerate() {
            let (name, at) = match self.now.foes[i].mood {
                Mood::Away(_) => continue,
                Mood::Walk(t) => ("walk", t),
                Mood::Idle(t) => ("idle", t),
                Mood::Windup(t) => ("windup", t),
                Mood::Attack(t, _) => ("attack", t),
                Mood::Hit(t) => ("hit", t),
                Mood::Dead(t) => ("dead", t),
            };
            // Os pés ficam no lugar: cada animação tem um quadro de outro tamanho.
            let offset = f.clips.get(name).map_or(Vec2::ZERO, |c| c.offset.into());
            self.draw(out, &f.image, name, now - at, self.foe_at(i, now, cast) - offset * f.scale, f.scale, Blend::Alpha);
        }
        for (r, n) in self.rules.runners.iter().zip(&self.now.runners) {
            if let Some(n) = n {
                self.draw(out, &r.image, if n.left { "left" } else { "right" }, now - n.start, vec2(n.x, cast.player.y + r.y), r.scale, Blend::Alpha);
            }
        }
        for s in &self.now.shots {
            let g = &self.rules.guns[s.gun];
            let (shot, name) = match (&g.flash, s.flash) {
                (Some(f), true) => (f, "flash"),
                _ => (&g.shot, clip_name(s.clip)),
            };
            let size = self.size(&shot.image, name) * shot.scale;
            self.draw(out, &shot.image, name, now - s.start, s.at - size / 2.0, shot.scale, if shot.additive { Blend::Additive } else { Blend::Alpha });
        }
        let Some(a) = &self.rules.arena else { return };
        for n in &self.now.blasts {
            let image = &a.blasts[n.kind].image;
            let (start, middle) = (out.len(), n.at + self.size(image, "blast") / 2.0);
            self.draw(out, image, "blast", now - n.start, n.at, 1.0, Blend::Alpha);
            out.rotate_since(start, middle.into(), n.angle);
        }
        let blinks = !calm && now < self.now.heart_safe && (now / 100.0) as i64 % 2 == 0;
        if self.now.in_arena && !blinks {
            self.draw(out, &a.image, "", 0.0, self.now.heart, 1.0, Blend::Alpha);
        }
    }

    /// Manchas e carta, por baixo das notas e da barra de vida. `downscroll`: a barra de vida está em cima, e a carta também.
    pub fn render_under(&self, out: &mut RenderList, now: f64, downscroll: bool) {
        self.render_stain(out, now);
        let Some(c) = &self.rules.charge else { return };
        let (k, y) = ((self.now.charge / c.max).clamp(0.0, 1.0), if downscroll { 8.0 } else { c.at[1] });
        if let (Some(Art::Still(empty)), Some(Art::Still(full))) = (self.art.get(&c.empty_image), self.art.get(&c.full_image)) {
            out.sprite(*empty, c.at[0], y, 0xFFFF_FFFF, &SpriteParams::default(), Blend::Alpha);
            let h = full.h * k;
            let part = SpriteParams { src: Some([0.0, full.h - h, full.w, h]), ..Default::default() };
            out.sprite(*full, c.at[0], y + full.h - h, 0xFFFF_FFFF, &part, Blend::Alpha);
        }
    }

    fn render_stain(&self, out: &mut RenderList, now: f64) {
        let Some(s) = self.rules.stain.as_ref().filter(|s| !s.images.is_empty() && self.now.stains > 0) else { return };
        let age = now - self.now.stained_at - s.hold_ms;
        let alpha = if age <= 0.0 { 1.0 } else { 1.0 - (age / s.fade_ms.max(1.0)) as f32 };
        // A primeira mancha é a mais leve, por mais que o golpe ponha de uma vez.
        let level = self.now.stains_before as usize;
        let alpha = alpha * s.alphas.get(level).or(s.alphas.last()).copied().unwrap_or(1.0).clamp(0.0, 1.0);
        let image = &s.images[level.min(s.images.len() - 1)];
        if let Some(Art::Still(t)) = self.art.get(image).filter(|_| alpha > 0.0) {
            let color = 0xFFFF_FF00 | (alpha.min(1.0) * 255.0) as u32;
            out.sprite(*t, 0.0, 0.0, color, &SpriteParams { dest_size: Some([VIRTUAL_W, VIRTUAL_H]), ..Default::default() }, Blend::Alpha);
        }
    }

    /// Teclas que valem agora e avisos, na coluna livre do HUD.
    pub fn render_hud(&self, out: &mut RenderList, now: f64, keys: [ActionKey; 2], calm: bool, slot: Slot) {
        if self.rules.charge.as_ref().is_some_and(|c| self.now.charge >= c.max) {
            slot.badge(out, 0, "ATAQUE", keys[1], GOLD, 0.0);
        }
        let lit = calm || (now / 90.0) as i64 % 2 == 0;
        let waits = |m: &FoeNow| matches!(m.mood, Mood::Idle(_) | Mood::Windup(_) | Mood::Attack(..));
        if self.now.foes.iter().any(waits) {
            let wait = 1.0 - ((now - self.now.attack_at) / self.rules.attack_wait_ms.max(1.0)).clamp(0.0, 1.0) as f32;
            slot.badge(out, 0, "ATAQUE", keys[1], GOLD, wait);
        }
        // O golpe que está para vir: quando a esquiva tem de valer.
        let foe = |(m, f): (&FoeNow, &Foe)| match m.mood {
            Mood::Windup(t) => Some(t + self.clip_len(&f.image, "windup") + f.hit_ms - now),
            Mood::Attack(t, false) => Some(t + f.hit_ms - now),
            _ => None,
        };
        let coming = self.now.foes.iter().zip(&self.rules.foes).filter_map(foe).reduce(f64::min);
        let runs = self.now.runners.iter().flatten().any(|r| !r.done);
        if coming.is_some() || runs {
            let ready = now - self.now.dodge_at >= self.rules.dodge_wait_ms;
            let wait = 1.0 - ((now - self.now.dodge_at) / self.rules.dodge_wait_ms.max(1.0)).clamp(0.0, 1.0) as f32;
            slot.badge(out, 1, "ESQUIVA", keys[0], if ready { GREEN } else { BLUE }, wait);
            // Apertar cedo demais não protege: o aviso acende quando a esquiva já alcança o golpe.
            match coming {
                Some(left) if left <= self.rules.dodge_ms && !self.dodging(now) => slot.warn(out, "ESQUIVE!", RED, (left / self.rules.dodge_ms.max(1.0)).clamp(0.0, 1.0) as f32, lit),
                None => slot.say(out, "CUIDADO!", if lit { RED } else { GOLD }),
                _ => {}
            }
        }
    }

}

/// `x/y` -> `sounds/x/y.ogg`.
fn sound(name: &str) -> String {
    format!("sounds/{name}.ogg")
}

fn add_clip(s: &mut Sprite2D, name: &str, c: &Clip) -> bool {
    s.add_by_prefix(name, &c.prefix, c.fps.filter(|f| *f > 0.0).unwrap_or(24.0), c.looped)
}

fn load_art(store: &mut dyn TextureStore, image: &str, clips: &[(String, Clip)]) -> Option<Art> {
    if image.is_empty() {
        return None;
    }
    let png = crate::stage::find_layer_image(image, None)?;
    if clips.is_empty() {
        return crate::sparrow::load_tex(store, &png).map_err(|e| eprintln!("[encounter] {e}")).ok().map(Art::Still);
    }
    let mut s = crate::sparrow::try_load_sparrow_2d(store, Some(png.clone()), Some(png.with_extension("xml")))?;
    let mut any = false;
    for (n, c) in clips {
        any |= add_clip(&mut s, n, c);
    }
    if !any {
        store.release(s.tex.id);
        return None;
    }
    Some(Art::Sheet(s))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::chart::BpmChange;
    use crate::gfx::{RenderCmd, TexId};
    use crate::render::Layout;
    use crate::sparrow::{SparrowAtlas, SparrowFrame};

    /// Folhas de 100x100 com 10 quadros por animação; imagens de 50x50. `falta*` não existe.
    fn fake(image: &str, clips: &[(String, Clip)]) -> Option<Art> {
        let tex = Tex { id: TexId(40 + image.len() as u32), w: 50.0, h: 50.0 };
        if image.is_empty() || image.starts_with("falta") {
            return None;
        }
        if clips.is_empty() {
            return Some(Art::Still(tex));
        }
        let frame = |name: String| SparrowFrame { name, x: 0.0, y: 0.0, width: 100.0, height: 100.0, frame_x: 0.0, frame_y: 0.0, frame_width: 100.0, frame_height: 100.0, rotated: false };
        let prefixes: std::collections::BTreeSet<&str> = clips.iter().map(|c| c.1.prefix.as_str()).collect();
        let frames = prefixes.iter().flat_map(|p| (0..10).map(|i| frame(format!("{p}{i:04}"))).collect::<Vec<_>>()).collect();
        let mut s = Sprite2D::new(SparrowAtlas { image_path: None, frames }, tex);
        clips.iter().for_each(|(n, c)| assert!(add_clip(&mut s, n, c)));
        Some(Art::Sheet(s))
    }

    /// 100 BPM: um step são 150 ms, um beat 600 ms.
    pub(crate) fn build(json: &str) -> Option<Encounter> {
        let conductor = Conductor::from_changes(vec![BpmChange { time_ms: 0.0, bpm: 100.0, step: 0.0 }]);
        Encounter::with_art(Rules::parse(json, "hard", Mechanics::Standard)?, conductor, 7, &mut fake)
    }

    fn cast() -> Cast {
        Cast { player: Rect::new(1000.0, 400.0, 200.0, 300.0), opponent: Rect::new(0.0, 400.0, 200.0, 300.0), on_player: false }
    }

    /// Toca de `from` a `to` em quadros de `dt` ms: `(ms, efeito)`.
    fn play(e: &mut Encounter, [from, to]: [f64; 2], dt: f64, hands: &dyn Fn(f64) -> Hands) -> Vec<(f64, Effect)> {
        let (mut log, mut out, mut t) = (Vec::new(), Vec::new(), from);
        while t < to {
            e.step(t, (dt / 1000.0) as f32, hands(t), &cast(), true, &mut out);
            log.extend(out.drain(..).map(|x| (t, x)));
            t += dt;
        }
        log
    }

    fn still(_: f64) -> Hands {
        Hands::default()
    }

    fn life(log: &[(f64, Effect)]) -> f32 {
        log.iter().map(|(_, e)| if let Effect::Health(h) = e { *h } else { 0.0 }).sum()
    }

    fn near(t: f64, at: f64, dt: f64) -> bool {
        (at..at + dt * 1.01).contains(&t)
    }

    const FOE: &str = r#"{"dodgeAnim":"dodge","dodgeMs":600,"dodgeWaitMs":1600,"attackWaitMs":3000,
        "foes":[{"image":"bicho","anchor":"player","from":[1000,0],"to":[200,0],"steps":[[0,400]],"walkMs":2000,"spawnMs":1000,"hp":2,"attackMs":4000,"hitMs":100,
          "harm":{"health":0.5,"sounds":["ai"]},"playerAnim":"bate","deadSounds":["fim"],
          "clips":{"walk":{"prefix":"a","fps":10,"loop":true},"idle":{"prefix":"b","fps":10,"loop":true},"windup":{"prefix":"c","fps":10},"attack":{"prefix":"d","fps":10},"hit":{"prefix":"e","fps":10},"dead":{"prefix":"f","fps":10}}}]}"#;

    #[test]
    fn a_foe_arrives_strikes_and_leaves_only_when_beaten() {
        // Nasce em 1 s, chega em 3 s, arma em 7 s, bate em 8 s + 100 ms.
        for dt in [4.0, 16.0, 50.0] {
            let mut e = build(FOE).unwrap();
            let log = play(&mut e, [-500.0, 9000.0], dt, &still);
            let hits: Vec<f64> = log.iter().filter(|l| matches!(l.1, Effect::Health(_))).map(|l| l.0).collect();
            assert!(hits.len() == 1 && (hits[0] - 8100.0).abs() < dt * 5.0, "{dt}: {hits:?}");
        }
        // Esquivar na hora protege; cedo demais, não, e a esquiva não volta antes da espera.
        let dodge = |at: &'static [f64]| move |t: f64| Hands { dodge: at.iter().any(|a| near(t, *a, 16.0)), ..Default::default() };
        let mut e = build(FOE).unwrap();
        let log = play(&mut e, [0.0, 9000.0], 16.0, &dodge(&[7800.0]));
        assert_eq!(life(&log), 0.0);
        assert!(log.iter().any(|l| l.1 == Effect::Look(Change::Act(PLAYER, Act::Play("dodge".into(), true)))));
        e.reset();
        assert_eq!(life(&play(&mut e, [0.0, 9000.0], 16.0, &dodge(&[7000.0, 7900.0]))), -0.5);
        // Dois ataques o derrubam; o segundo só vale depois da espera. Outro nasce 1 s depois de ele sair.
        let attack = |t: f64| Hands { attack: [3500.0, 4000.0, 6600.0].iter().any(|a| near(t, *a, 16.0)), ..Default::default() };
        e.reset();
        let log = play(&mut e, [0.0, 8000.0], 16.0, &attack);
        assert_eq!(log.iter().filter(|l| matches!(&l.1, Effect::Look(Change::Act(PLAYER, Act::Play(n, _))) if n == "bate")).count(), 2);
        assert_eq!((life(&log), log.iter().filter(|l| l.1 == Effect::Sound("sounds/fim.ogg".into(), 1.0)).count()), (0.0, 1));
        assert!(matches!(e.now.foes[0].mood, Mood::Away(_)));
        play(&mut e, [8000.0, 9000.0], 16.0, &still);
        assert!(matches!(e.now.foes[0], FoeNow { mood: Mood::Walk(_), hp: 2 }));
        // No fim do trecho (step 400 = 60 s) quem estiver em cena cai.
        play(&mut e, [59_000.0, 62_000.0], 16.0, &still);
        assert_eq!(e.now.foes[0].mood, Mood::Away(f64::INFINITY));
    }

    #[test]
    fn a_runner_hurts_whoever_does_not_dodge_it() {
        let json = r#"{"dodgeMs":1600,"dodgeWaitMs":1600,"runners":[{"image":"corre","clips":{"left":{"prefix":"a"},"right":{"prefix":"b"}},"speed":1200,"everyBeats":5,"steps":[[0,30]],"followsCamera":true,"touchMs":80,"harm":{"health":1}}]}"#;
        let mut e = build(json).unwrap();
        // Só no beat 5 (3 s): o 10 já é fora do trecho. Machuca uma vez.
        let log = play(&mut e, [0.0, 12_000.0], 16.0, &still);
        let hits: Vec<f64> = log.iter().map(|l| l.0).collect();
        assert_eq!((life(&log), hits.len()), (-1.0, 1), "{log:?}");
        assert!(hits[0] > 4000.0 && hits[0] < 6500.0, "corre até o jogador: {hits:?}");
        assert_eq!(e.now.runners, [None], "sai de cena sozinho");
        let at = hits[0] - 300.0;
        e.reset();
        assert_eq!(life(&play(&mut e, [0.0, 12_000.0], 16.0, &|t| Hands { dodge: near(t, at, 16.0), ..Default::default() })), 0.0);
    }

    const GUN: &str = r#"{"guns":[{"startSteps":[10],"everyMs":200,"stopsHealing":true,"opponentSuffix":"-atira","growsAfter":3,"grows":0.5,
          "shot":{"image":"tiro","clips":[{"prefix":"a","fps":20},{"prefix":"b","fps":20}],"at":[[300,0]],"hitMs":100,"harm":{"health":0.1}},"flash":{"image":"tiro","clips":[{"prefix":"c","fps":50}],"at":[[100,0]]}}],
        "charge":{"max":10,"perSick":2,"kinds":{"parry":10},"emptyImage":"vazia","fullImage":"cheia","at":[960,500],"health":0.5,"delayMs":300,"playerAnim":"attack","opponentAnim":"hit"}}"#;

    #[test]
    fn shots_go_on_until_the_card_is_used() {
        let mut e = build(GUN).unwrap();
        // Step 10 = 1500 ms; um tiro a cada 200 ms, que acerta 100 ms depois. Do quarto em diante cada um tira mais.
        let log = play(&mut e, [0.0, 2450.0], 10.0, &still);
        let hits: Vec<f32> = log.iter().filter_map(|l| if let Effect::Health(h) = l.1 { Some(-h) } else { None }).collect();
        assert_eq!(hits.len(), 5, "{log:?}");
        assert!(hits[..3].iter().all(|h| (h - 0.1).abs() < 1e-6) && hits[4] > hits[3] && hits[3] > 0.1, "{hits:?}");
        assert!(e.stops_healing());
        let sick = GameEvent::PlayerHit { direction: Direction::Up, judgement: Judgement::Sick, diff_ms: 0.0 };
        let mut out = Vec::new();
        for _ in 0..4 {
            e.on_note(&sick, None, 2450.0, &cast(), &mut out);
        }
        // Carta pela metade: a tecla não faz nada.
        let press = |t: f64| Hands { attack: near(t, 2450.0, 10.0), ..Default::default() };
        play(&mut e, [2450.0, 2500.0], 10.0, &press);
        assert!(e.stops_healing() && e.now.charge == 8.0);
        e.on_note(&sick, Some("parry"), 2500.0, &cast(), &mut out);
        assert_eq!(e.now.charge, 10.0, "nunca passa do máximo");
        let log = play(&mut e, [2500.0, 5000.0], 10.0, &|t| Hands { attack: near(t, 2500.0, 10.0), ..Default::default() });
        assert!(!e.stops_healing() && e.now.charge == 0.0 && e.now.shots.is_empty(), "a carta cala a rajada");
        assert!(log.iter().any(|l| l.1 == Effect::Health(0.5) && (l.0 - 2800.0).abs() < 11.0));
        assert_eq!(log.iter().filter(|l| l.1 == Effect::Look(Change::Act(OPPONENT, Act::IdleSuffix(String::new())))).count(), 1);
        // Tentar de novo: nada no ar, a carta vazia, e tudo igual outra vez.
        e.reset();
        assert_eq!((e.now.charge, e.now.shots.len(), e.stops_healing()), (0.0, 0, false));
        assert_eq!(play(&mut e, [0.0, 2450.0], 10.0, &still).iter().filter(|l| matches!(l.1, Effect::Health(_))).count(), 5);
        // Quem ainda não pontuou não é alvo.
        let mut e = build(GUN).unwrap();
        let mut out = Vec::new();
        (0..400).for_each(|i| e.step(f64::from(i) * 10.0, 0.01, Hands::default(), &cast(), false, &mut out));
        assert_eq!(out, [Effect::Look(Change::Act(OPPONENT, Act::IdleSuffix("-atira".into())))]);
    }

    #[test]
    fn each_opponent_note_can_be_a_shot() {
        let mut e = build(r#"{"guns":[{"noteSteps":[[10,20]],"shot":{"image":"verde","clips":[{"prefix":"a","fps":10}],"at":[[1,0],[2,0],[3,0],[4,0]],"hitMs":500,"harm":{"health":0.02}}}]}"#).unwrap();
        let mut out = Vec::new();
        for (ms, d) in [(1000.0, Direction::Up), (1600.0, Direction::Up), (1700.0, Direction::Right), (3100.0, Direction::Up)] {
            e.on_note(&GameEvent::OpponentHit { direction: d }, None, ms, &cast(), &mut out);
        }
        assert_eq!(e.now.shots.iter().map(|s| s.at.x).collect::<Vec<_>>(), [103.0, 104.0], "só dentro do trecho, cada direção no lugar dela");
        assert!((life(&play(&mut e, [1700.0, 4000.0], 10.0, &still)) + 0.04).abs() < 1e-6);
    }

    #[test]
    fn stains_pile_up_fade_and_may_kill() {
        let json = FOE.replace(r#""health":0.5"#, r#""stains":2"#).replace("{\"dodgeAnim\"", r#"{"stain":{"images":["m1","m22","m333"],"sound":"tinta","holdMs":2000,"fadeMs":1000,"killsAt":4},"dodgeAnim""#);
        let mut e = build(&json).unwrap();
        let alpha = |e: &Encounter, now: f64| {
            let mut out = RenderList::default();
            e.render_stain(&mut out, now);
            out.cmds().iter().find_map(|c| if let RenderCmd::Quad { tex, color, .. } = c { Some((tex.0, color[0] & 0xFF)) } else { None })
        };
        play(&mut e, [0.0, 8200.0], 16.0, &still);
        let at = e.now.stained_at;
        assert_eq!((alpha(&e, at), alpha(&e, at + 3100.0)), (Some((42, 255)), None), "tela limpa = a primeira imagem, por mais que o golpe ponha de uma vez");
        assert!(alpha(&e, at + 2500.0).is_some_and(|a| (120..=135).contains(&a.1)));
        // O golpe seguinte vem com a tela limpa: recomeça do zero, sem matar.
        assert!(!play(&mut e, [8200.0, 13_000.0], 16.0, &still).iter().any(|l| l.1 == Effect::Kill));
        // Duas de uma vez antes de sumir: morre.
        let harm = e.rules.foes[0].harm.clone();
        let mut out = Vec::new();
        e.hurt(&harm, 1.0, e.now.stained_at + 100.0, &mut out);
        assert!(out.contains(&Effect::Kill));
    }

    #[test]
    fn stains_kill_only_past_the_last_one_and_darken_step_by_step() {
        let mut e = build(r#"{"chroma":{},"stain":{"images":["m1","m22"],"holdMs":2000,"fadeMs":1000,"killsOver":2,"alphas":[0.2,0.6]}}"#).unwrap();
        let mut out = Vec::new();
        let mut shades = Vec::new();
        for i in 0..4 {
            assert!(!out.contains(&Effect::Kill), "{i}");
            let now = 1000.0 + f64::from(i) * 100.0;
            e.hurt(&Harm { stains: 1, ..Default::default() }, 1.0, now, &mut out);
            let mut l = RenderList::default();
            e.render_stain(&mut l, now);
            shades.push(l.cmds().iter().find_map(|c| if let RenderCmd::Quad { tex, color, .. } = c { Some((tex.0, color[0] & 0xFF)) } else { None }));
        }
        assert!(out.contains(&Effect::Kill), "a quarta: já havia três");
        assert_eq!(shades, [Some((42, 51)), Some((43, 153)), Some((43, 153)), Some((43, 153))]);
        // Com a tela limpa, a conta recomeça.
        e.reset();
        out.clear();
        for i in 0..6 {
            e.hurt(&Harm { stains: 1, ..Default::default() }, 1.0, f64::from(i) * 5000.0, &mut out);
        }
        assert!(!out.contains(&Effect::Kill));
    }

    #[test]
    fn colors_split_and_come_back() {
        let mut e = build(r#"{"chroma":{"base":0.001,"note":[0.01,0.01],"noteMs":[100,100],"strike":0.005,"blast":0.02,"fadeMs":200}}"#).unwrap();
        let near = |a: f32, b: f32| assert!((a - b).abs() < 1e-5, "{a} {b}");
        near(e.chroma(500.0), 0.001);
        e.flash(Flash::Strike, 1000.0);
        near(e.chroma(1000.0), 0.005);
        near(e.chroma(1100.0), 0.003);
        near(e.chroma(1300.0), 0.001);
        e.flash(Flash::Dodge, 1400.0);
        near(e.chroma(1400.0), 0.001);
        e.on_note(&GameEvent::OpponentHit { direction: Direction::Up }, None, 2000.0, &cast(), &mut Vec::new());
        near(e.chroma(2000.0), 0.01);
        near(e.chroma(2100.0), 0.001);
        // Sem o bloco, nada se mexe.
        let mut e = build(r#"{"route":{"attacks":1}}"#).unwrap();
        e.flash(Flash::Blast, 0.0);
        assert_eq!(e.chroma(0.0), 0.0);
    }

    #[test]
    fn the_hardest_level_changes_only_what_it_names() {
        let text = r#"{"attackWaitMs":2500,"foes":[{"image":"a","hp":4},{"image":"b","hp":3}],"hell":{"attackWaitMs":5000,"foes":{"1":{"hp":9}}}}"#;
        let read = |l| Rules::parse(text, "hard", l).unwrap();
        let (common, hell) = (read(Mechanics::Standard), read(Mechanics::Hell));
        assert_eq!((common.attack_wait_ms, common.foes[1].hp), (2500.0, 3));
        assert_eq!((hell.attack_wait_ms, hell.foes[0].hp, hell.foes[1].hp), (5000.0, 4, 9));
        assert!(Rules::parse(r#"{"foes":{"nada":1}}"#, "hard", Mechanics::Standard).is_none(), "um arquivo errado é ignorado, não derruba o jogo");
    }

    const ARENA: &str = r#"{"arena":{"steps":[[10,100]],"image":"coracao","start":[500,300],"bounds":[100,100,800,400],"speed":600,"camera":[7,8],"safeMs":1500,
        "blasts":[{"image":"raio","clip":{"prefix":"a","fps":10},"steps":[20],"at":[-200,-25],"fireMs":500,"burnMs":300,"width":80,"harm":{"health":1}}]}}"#;

    #[test]
    fn the_heart_moves_inside_its_box_and_can_leave_the_line_of_fire() {
        let mut e = build(ARENA).unwrap();
        let hold = |d: Direction| move |_: f64| {
            let mut h = Hands::default();
            h.held[d.index()] = true;
            h
        };
        play(&mut e, [0.0, 1400.0], 10.0, &hold(Direction::Up));
        assert!(!e.in_arena() && e.camera().is_none() && e.now.heart == vec2(500.0, 300.0), "fora do trecho as teclas são das notas");
        // Step 10 = 1,5 s. Nunca sai do quadro, qualquer que seja o tamanho do passo.
        for (d, at) in [(Direction::Up, vec2(500.0, 100.0)), (Direction::Left, vec2(100.0, 100.0)), (Direction::Down, vec2(100.0, 450.0)), (Direction::Right, vec2(850.0, 450.0))] {
            for dt in [10.0, 100.0] {
                play(&mut e, [1600.0, 2900.0], dt, &hold(d));
                assert_eq!(e.now.heart, at, "{d:?}");
            }
        }
        assert_eq!(e.camera(), Some(vec2(7.0, 8.0)));
        // Step 20 = 3 s: mira a altura do coração e acerta de 3,5 s em diante, uma vez só enquanto ele pisca.
        e.reset();
        let log = play(&mut e, [0.0, 5000.0], 10.0, &still);
        assert_eq!(log.iter().filter(|l| matches!(l.1, Effect::Health(_))).map(|l| (l.0 / 10.0).round() * 10.0).collect::<Vec<_>>(), [3500.0]);
        e.reset();
        let run = |t: f64| if (3000.0..3400.0).contains(&t) { hold(Direction::Down)(t) } else { Hands::default() };
        assert_eq!(life(&play(&mut e, [0.0, 5000.0], 10.0, &run)), 0.0, "quem sai da linha não se machuca");
        play(&mut e, [14_900.0, 15_100.0], 10.0, &still);
        assert!(!e.in_arena());
    }

    #[test]
    fn enough_attacks_in_time_change_the_route() {
        let json = r#"{"route":{"attacks":3,"beforeStep":100,"set":{"x":true},"sound":"escuro"}}"#;
        let mut e = build(json).unwrap();
        e.on_strike(1000.0);
        e.on_strike(2000.0);
        assert!(!e.takes_route(15_000.0), "dois não bastam");
        e.on_strike(3000.0);
        assert!(!e.takes_route(14_000.0) && e.takes_route(15_000.0));
        assert!(play(&mut e, [3000.0, 4000.0], 10.0, &still).iter().any(|l| l.1 == Effect::Sound("sounds/escuro.ogg".into(), 1.0) && (l.0 - 3600.0).abs() < 11.0));
        e.reset();
        assert!(!e.takes_route(15_000.0));
        (0..5).for_each(|_| e.on_strike(16_000.0));
        assert!(!e.takes_route(20_000.0), "tarde demais");
    }

    #[test]
    fn what_is_missing_turns_off_only_its_own_part() {
        for bad in ["", "{", "[]", r#"{"foes":3}"#, r#"{"inimigos":[]}"#, "{}", r#"{"difficulties":["easy"],"route":{"attacks":1}}"#] {
            assert!(build(bad).is_none(), "{bad}");
        }
        // Sem a folha do inimigo, o resto continua.
        let both = format!(r#"{{"foes":[{{"image":"falta","clips":{{"walk":{{"prefix":"a"}}}}}}],{}"#, &GUN[1..]);
        let e = build(&both).unwrap();
        assert!(e.rules.foes.is_empty() && e.rules.charge.is_some() && e.rules.guns.len() == 1);
        let e = build(&GUN.replace("\"tiro\"", "\"falta\"")).unwrap();
        assert!(e.rules.guns.is_empty() && e.rules.charge.is_some());
        // Números absurdos não travam nada.
        let mad = GUN.replace("\"everyMs\":200", "\"everyMs\":-1").replace("\"max\":10", "\"max\":0").replace("\"grows\":0.5", "\"grows\":1e30");
        let mut e = build(&mad).unwrap();
        let log = play(&mut e, [0.0, 60_000.0], 16.0, &still);
        assert!(log.iter().all(|l| if let Effect::Health(h) = l.1 { h.is_finite() } else { true }) && e.now.shots.len() <= 64);
        e.step(f64::NAN, 0.016, Hands::default(), &cast(), true, &mut Vec::new());
    }

    #[test]
    fn pausing_stops_everything_and_nothing_is_drawn_when_idle() {
        let mut e = build(FOE).unwrap();
        let picture = |e: &Encounter, now: f64| {
            let mut out = RenderList::default();
            e.render_world(&mut out, now, &cast(), true);
            e.render_stain(&mut out, now);
            e.render_hud(&mut out, now, [ActionKey::Q, ActionKey::E], true, Slot::of(Layout::default()));
            format!("{:?}", out.cmds())
        };
        assert_eq!(picture(&e, 0.0), "[]");
        play(&mut e, [0.0, 5000.0], 16.0, &still);
        let (now, state) = (e.now.last_ms, e.now.clone());
        let seen = picture(&e, now);
        assert_ne!(seen, "[]");
        (0..50).for_each(|_| e.step(now, 0.0, Hands::default(), &cast(), true, &mut Vec::new()));
        assert_eq!((e.now.clone(), picture(&e, now)), (state, seen));
    }
}
