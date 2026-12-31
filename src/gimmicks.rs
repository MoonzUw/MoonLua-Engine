//! Mecânicas que um mod faz no `update()` do script dele e que dependem do que o jogador faz: o pêndulo que se acerta no ritmo, a
//! palavra que se digita contra o relógio, o frio que tira vida até alguém pedir ajuda, a vida mínima que sobe. As regras vêm de
//! `data/gimmicks.json` (do mod ou do overlay dele); sem o arquivo nada acontece.
//!
//! ```json
//! {"replaces": ["data/scripts/pendulum"],
//!  "songs": {"lullaby": {"pendulum": {"offset": -10, "art": {"image": "UI/pendulo", "prefix": "Pendulo"}}},
//!            "monochrome": {"typing": {"call": "unownMechanic", "words": "data/unownTexts.json#monochromeTexts.words"}}}}
//! ```
//!
//! Tudo é medido no tempo da música: pausar para tudo, e recomeçar volta ao começo. Peça de arte que falta não tira a regra: no
//! lugar dela entra um desenho simples, com um aviso na carga. `replaces` são os scripts e as funções que a engine não executa
//! porque a mecânica daqui já faz o que eles fazem.

use crate::chart::Chart;
use crate::gfx::{Align, FontId, RenderList, TextureStore};
use crate::render::{VIRTUAL_H, VIRTUAL_W};
use crate::rhythm::Conductor;
use crate::sparrow::Sprite2D;
use macroquad::prelude::{vec2, Vec2};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

/// Arquivo do mod, só o nome.
pub const FILE: &str = "gimmicks.json";
/// Letras da maior palavra que se pede.
const MAX_WORD: usize = 40;

// ------------------------------------------------------------------------------------------------ regras

/// Uma folha ou imagem do mod.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Art {
    pub image: String,
    pub prefix: String,
    pub fps: Option<f32>,
    pub scale: Option<f32>,
}

/// Aperte no meio do balanço. Errar ou deixar passar tira energia; sem energia, acaba.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Pendulum {
    pub from_step: f64,
    pub to_step: Option<f64>,
    /// Beats entre um acerto e o seguinte.
    pub every_beats: f64,
    /// Folga de cada lado, em frações de `everyBeats`.
    pub window: f64,
    pub start: f64,
    pub max: f64,
    /// Energia que uma batida perdida tira. Acertar devolve metade, apertar fora de hora tira metade.
    pub loss: f64,
    /// Graus: o balanço, e o meio dele.
    pub swing: f32,
    pub offset: f32,
    pub art: Art,
    /// Chuvisco que cobre a tela conforme a energia cai.
    pub cover: Art,
    pub good: Art,
    pub bad: Art,
    pub miss_sound: String,
    /// Imagem do cenário que este pêndulo substitui.
    pub instead: String,
}

impl Default for Pendulum {
    fn default() -> Self {
        Self {
            from_step: 0.0,
            to_step: None,
            every_beats: 2.0,
            window: 0.2,
            start: 1.5,
            max: 2.0,
            loss: 0.15,
            swing: 32.0,
            offset: 0.0,
            art: Art::default(),
            cover: Art::default(),
            good: Art::default(),
            bad: Art::default(),
            miss_sound: String::new(),
            instead: String::new(),
        }
    }
}

/// Escreva a palavra antes de o tempo acabar.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Typing {
    /// Função que o evento `HScript Call` do chart chama. O argumento, se houver, é a palavra.
    pub call: String,
    /// `arquivo.json#campo.campo`: a lista de onde sai a palavra quando o evento não diz qual.
    pub words: String,
    pub seconds: f64,
    /// Vida que cada letra que faltou tira.
    pub loss: f64,
    /// Folha com uma animação por letra (`A`, `B`...).
    pub letters: Art,
    /// Véu sobre a cena, `RRGGBBAA`.
    pub veil: String,
}

impl Default for Typing {
    fn default() -> Self {
        Self { call: String::new(), words: String::new(), seconds: 6.0, loss: 0.3, letters: Art::default(), veil: "FF141496".into() }
    }
}

/// O frio sobe sozinho e tira vida; a tecla da esquiva o afasta, um número contado de vezes.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Cold {
    pub from_step: f64,
    pub to_step: Option<f64>,
    pub start: f64,
    /// Por segundo, de 0 a 100.
    pub rise: f64,
    /// Vida por segundo e por ponto de frio, abaixo e acima da metade.
    pub harm: [f64; 2],
    pub relief: f64,
    pub heal: f64,
    pub uses: u32,
    pub sound: String,
    /// Animação da GF quando ela ajuda.
    pub anim: String,
}

impl Default for Cold {
    fn default() -> Self {
        Self { from_step: 0.0, to_step: None, start: 30.0, rise: 1.35, harm: [0.0016, 0.0025], relief: 33.0, heal: 0.1, uses: 8, sound: String::new(), anim: String::new() }
    }
}

/// A cada chamada, a vida mínima sobe. Abaixo dela, acaba.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Limit {
    pub call: String,
    pub add: f64,
    pub delay: f64,
    pub seconds: f64,
}

impl Default for Limit {
    fn default() -> Self {
        Self { call: String::new(), add: 0.35, delay: 0.7, seconds: 1.0 }
    }
}

/// Notas da quinta tecla: cada uma vira uma janela da tecla da esquiva.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct ExtraKey {
    pub harm: f32,
    /// Folga de cada lado da nota.
    pub window_ms: f64,
    pub anim: String,
    pub sound: String,
}

impl Default for ExtraKey {
    fn default() -> Self {
        Self { harm: 0.2, window_ms: 180.0, anim: String::new(), sound: String::new() }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct SongRules {
    pub pendulum: Option<Pendulum>,
    pub typing: Option<Typing>,
    pub cold: Option<Cold>,
    pub limit: Option<Limit>,
    pub extra_key: Option<ExtraKey>,
    /// Com quem se joga: cada papel é uma dificuldade a mais no Freeplay (`<papel>-<dificuldade>`). `"default"` é o da música como
    /// ela é.
    pub roles: BTreeMap<String, Role>,
    /// O script do mod faz a música recomeçar sozinha (`Conductor.songPosition = 0`).
    #[serde(rename = "loop")]
    pub looping: Option<Looping>,
}

/// Música que recomeça sozinha. Sem isto, vale o que o script pedir, sempre.
#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Looping {
    /// Quantas vezes ela pode recomeçar; depois disso, acaba como as outras. Ausente = sempre.
    pub times: Option<u32>,
}

/// Um personagem que se pode escolher antes da música.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Role {
    /// A strumline do chart que passa a ser a do jogador.
    pub line: Option<usize>,
    /// O que a tela de escolha do mod deixa nas variáveis dos scripts.
    pub set: BTreeMap<String, bool>,
    /// Este papel não tem o pêndulo.
    pub no_pendulum: bool,
}

/// O papel comum.
pub const DEFAULT_ROLE: &str = "default";

impl SongRules {
    /// O papel que a dificuldade `id` pede, e o nome dele. `None` = a música não tem papéis.
    pub fn role(&self, id: &str) -> Option<(&str, &Role)> {
        let own = self.roles.iter().find(|(n, _)| *n != DEFAULT_ROLE && id.strip_prefix(n.as_str()).is_some_and(|r| r.starts_with('-')));
        own.or_else(|| self.roles.get_key_value(DEFAULT_ROLE)).map(|(n, r)| (n.as_str(), r))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct GimmickFile {
    pub replaces: BTreeSet<String>,
    /// Trocas no texto de um script antes de o ler, para um erro de digitação do mod: `{script: [[de, para]]}`.
    pub fixes: BTreeMap<String, Vec<[String; 2]>>,
    /// Pela pasta da música, em minúsculas.
    pub songs: BTreeMap<String, SongRules>,
    /// Scripts cujo `update()` só mexe no que a engine já desenha: não precisam rodar com a partida andando.
    pub still: BTreeSet<String>,
    /// Com que nomes os scripts do mod chamam as peças do HUD, quando ele troca as da Codename pelas dele.
    pub hud: HudNames,
    /// Funções de biblioteca nativa (`.ndll`) que não fazem falta, e o que acontece no lugar delas. As outras dão um aviso.
    pub native: BTreeMap<String, String>,
    /// Acertos de um shader do mod, pelo nome dele.
    pub shaders: BTreeMap<String, crate::screen_fx::ShaderRule>,
}

/// Peças do HUD que o mod criou no lugar das da Codename: mexer nelas mexe na peça da engine que faz o papel.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct HudNames {
    pub bar: String,
    pub frame: String,
    pub player: String,
    pub opponent: String,
    /// Variável que põe o jogador à esquerda.
    pub flip: String,
    /// Lista das duas cores da barra, da esquerda para a direita, e as variáveis com a cor de cada lado.
    pub colors: String,
    pub player_color: String,
    pub opponent_color: String,
    /// Função que pinta as margens da janela, `(cor, segundos = 1)`, e a que para e volta o pulso delas.
    pub margin: String,
    pub margin_pulse: String,
    /// Imagem da moldura da barra.
    pub art: String,
}

impl GimmickFile {
    pub fn parse(text: &str) -> Option<Self> {
        serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| eprintln!("[gimmick] WARN: data/{FILE} ignorado: {e}")).ok()
    }

    /// As regras do mod dono da pasta `song_dir`. Guardadas até o arquivo mudar: a lista de músicas pergunta uma vez por música.
    pub fn of_song(song_dir: &Path) -> Option<std::sync::Arc<Self>> {
        type Stamp = (std::path::PathBuf, Option<std::time::SystemTime>, u64);
        static SEEN: std::sync::Mutex<Vec<(Stamp, std::sync::Arc<GimmickFile>)>> = std::sync::Mutex::new(Vec::new());
        // Os mods são guardados com o `./` da raiz.
        let owner = crate::assets::owner_of(song_dir).or_else(|| crate::assets::owner_of(&Path::new(".").join(song_dir)))?;
        let root = crate::assets::mod_owners().get(owner)?.dir.clone();
        let file = crate::mods::data_file(&root, &format!("data/{FILE}"))?;
        let meta = std::fs::metadata(&file).ok()?;
        let stamp = (file, meta.modified().ok(), meta.len());
        let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(s) = seen.iter().find(|s| s.0 == stamp) {
            return Some(s.1.clone());
        }
        let rules = std::sync::Arc::new(Self::parse(&crate::assets::read_text(&stamp.0).ok()?).unwrap_or_default());
        seen.retain(|s| s.0.0 != stamp.0);
        seen.push((stamp, rules.clone()));
        Some(rules)
    }

    pub fn of_mod(root: &Path) -> Self {
        crate::mods::data_file(root, &format!("data/{FILE}")).and_then(|p| Self::parse(&std::fs::read_to_string(p).ok()?)).unwrap_or_default()
    }

    pub fn song(&self, song: &str) -> Option<&SongRules> {
        self.songs.iter().find(|s| s.0.eq_ignore_ascii_case(song)).map(|s| s.1)
    }

    /// As janelas da quinta tecla de `chart`.
    pub fn windows(&self, chart: &Chart) -> Vec<crate::stage_setup::Window> {
        use crate::stage_setup::{Act, Change, Effect, Timed, Window, PLAYER};
        let Some(k) = chart.codename.as_ref().and_then(|c| self.song(&c.folder)?.extra_key.as_ref()) else { return Vec::new() };
        let Some(notes) = chart.codename.as_ref().map(|c| &c.extra_key) else { return Vec::new() };
        let mut out: Vec<Window> = Vec::with_capacity(notes.len());
        for at in notes {
            // Duas janelas nunca se cobrem: a segunda espera a primeira fechar.
            let open_ms = (at - k.window_ms).max(out.last().map_or(f64::MIN, |w| w.close_ms + 1.0));
            let close_ms = at + k.window_ms;
            if close_ms - open_ms < 40.0 {
                continue;
            }
            let mut press = Vec::new();
            if !k.anim.is_empty() {
                press.push(Timed { ms: 0.0, effect: Effect::Look(Change::Act(PLAYER, Act::Play(k.anim.clone(), true))) });
            }
            if !k.sound.is_empty() {
                press.push(Timed { ms: 0.0, effect: Effect::Sound(format!("sounds/{}.ogg", k.sound), 1.0) });
            }
            let fail = vec![Timed { ms: close_ms, effect: Effect::Health(-k.harm.clamp(0.0, 2.0)) }];
            out.push(Window { open_ms, close_ms, lead_ms: 0.0, always: Vec::new(), press, safe: Vec::new(), fail });
        }
        out
    }
}

/// `arquivo.json#a.b`, dentro do mod: a lista de textos que está lá.
fn word_list(root: &Path, spec: &str) -> Vec<String> {
    let (file, path) = spec.split_once('#').unwrap_or((spec, ""));
    let text = crate::mods::data_file(root, file).filter(|_| !file.contains("..")).and_then(|p| crate::assets::read_text(p).ok());
    let json: Option<serde_json::Value> = text.and_then(|t| crate::json::from_str(t.trim_start_matches('\u{feff}')).ok());
    let at = json.as_ref().and_then(|v| path.split('.').filter(|k| !k.is_empty()).try_fold(v, |v, k| v.get(k)));
    at.and_then(|v| v.as_array()).into_iter().flatten().filter_map(|w| w.as_str()).filter_map(clean_word).collect()
}

/// Só o que se digita: letras, espaço, `!` e `?`.
fn clean_word(w: &str) -> Option<String> {
    let w: String = w.trim().to_uppercase().chars().filter(|c| c.is_ascii_uppercase() || matches!(c, ' ' | '!' | '?')).take(MAX_WORD).collect();
    (!w.trim().is_empty()).then_some(w)
}

// ------------------------------------------------------------------------------------------------ partida

/// O que o jogador apertou neste quadro.
#[derive(Debug, Clone, Copy, Default)]
pub struct Input {
    pub key: bool,
    pub typed: Typed,
}

/// Até quatro letras digitadas num quadro, em maiúsculas.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Typed([u8; 4]);

impl Typed {
    pub const NONE: Self = Self([0; 4]);

    pub fn push(&mut self, c: char) {
        let c = c.to_ascii_uppercase();
        if c.is_ascii_uppercase() || matches!(c, '!' | '?') {
            if let Some(slot) = self.0.iter_mut().find(|s| **s == 0) {
                *slot = c as u8;
            }
        }
    }

    fn iter(self) -> impl Iterator<Item = u8> {
        self.0.into_iter().take_while(|c| *c != 0)
    }
}

/// O que as mecânicas pedem ao jogo num quadro.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Asked {
    pub health: f64,
    pub kill: bool,
    /// Errou o pêndulo; pediu ajuda contra o frio.
    pub missed: bool,
    pub helped: bool,
}

#[derive(Debug, Clone, PartialEq)]
struct Swing {
    rule: Pendulum,
    from_ms: f64,
    to_ms: f64,
    energy: f64,
    inside: bool,
    hit: bool,
    /// Já se passou por uma janela: a primeira, cortada pelo começo, não conta.
    ready: bool,
    /// Acerto (`true`) ou erro, e quando.
    mark: Option<(bool, f64)>,
}

#[derive(Debug, Clone, PartialEq)]
struct Word {
    at_ms: f64,
    text: String,
}

#[derive(Debug, Clone, PartialEq)]
struct Spell {
    rule: Typing,
    words: Vec<Word>,
    /// Palavra atual ou próxima, letras já escritas, e se ela já acabou.
    next: usize,
    done: usize,
}

#[derive(Debug, Clone, PartialEq)]
struct Freeze {
    rule: Cold,
    from_ms: f64,
    to_ms: f64,
    value: f64,
    /// Quanto do alívio ainda falta descer.
    relief: f64,
    uses: u32,
}

/// As mecânicas de uma música e o que já aconteceu nelas.
#[derive(Default)]
pub struct Gimmicks {
    swing: Option<Swing>,
    spell: Option<Spell>,
    freeze: Option<Freeze>,
    /// `(começo, duração, quanto)`.
    limits: Vec<(f64, f64, f64)>,
    last_ms: Option<f64>,
    art: Sheets,
    clock: String,
}

#[derive(Default)]
struct Sheets {
    bob: Option<Sprite2D>,
    cover: Option<Sprite2D>,
    good: Option<Sprite2D>,
    bad: Option<Sprite2D>,
    letters: Option<Sprite2D>,
}

fn calls<'a>(chart: &'a Chart, name: &'a str) -> impl Iterator<Item = (f64, String)> + 'a {
    let of = move |e: &&crate::chart::SongEvent| e.kind == "HScript Call" && !name.is_empty() && crate::lua_runtime::event_values(e).0 == name;
    chart.events.iter().filter(of).map(|e| (e.time_ms, crate::lua_runtime::event_values(e).1))
}

impl Gimmicks {
    /// As regras de `chart`, sem arte. `words`: a lista que um `spec` aponta. `None` = a música não tem nenhuma.
    pub fn of(rules: &SongRules, chart: &Chart, words: &dyn Fn(&str) -> Vec<String>, seed: u64) -> Option<Self> {
        let clock = Conductor::new(chart);
        let at = |s: f64| if s.is_finite() { clock.ms_at_step(s.max(0.0)) } else { 0.0 };
        let end = |s: Option<f64>| s.map_or(chart.end_ms(), at);
        let swing = rules.pendulum.as_ref().filter(|p| p.every_beats > 0.0).map(|p| Swing { from_ms: at(p.from_step), to_ms: end(p.to_step), energy: p.start, inside: false, hit: false, ready: false, mark: None, rule: p.clone() });
        let spell = rules.typing.as_ref().and_then(|t| {
            let list = words(&t.words);
            let mut n = seed;
            let words: Vec<Word> = calls(chart, &t.call)
                .filter_map(|(at_ms, arg)| {
                    n = n.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
                    let pick = || list.get((n >> 33) as usize % list.len().max(1)).cloned();
                    Some(Word { at_ms, text: clean_word(&arg).or_else(pick)? })
                })
                .collect();
            (!words.is_empty()).then(|| Spell { rule: t.clone(), words, next: 0, done: 0 })
        });
        let freeze = rules.cold.as_ref().map(|c| Freeze { from_ms: at(c.from_step), to_ms: end(c.to_step), value: c.start, relief: 0.0, uses: 0, rule: c.clone() });
        let limits = rules.limit.iter().flat_map(|l| calls(chart, &l.call).map(|(at, _)| (at + l.delay * 1000.0, l.seconds.max(0.01) * 1000.0, l.add)).collect::<Vec<_>>()).collect::<Vec<_>>();
        let out = Self { swing, spell, freeze, limits, ..Default::default() };
        (out.swing.is_some() || out.spell.is_some() || out.freeze.is_some() || !out.limits.is_empty()).then_some(out)
    }

    /// [`of`](Self::of) com a arte do mod em `root`.
    pub fn load(store: &mut dyn TextureStore, rules: &SongRules, chart: &Chart, root: &Path, seed: u64) -> Option<Self> {
        let mut g = Self::of(rules, chart, &|spec| word_list(root, spec), seed)?;
        let mut sheet = |a: &Art, looped: bool, letters: bool| -> Option<Sprite2D> {
            if a.image.is_empty() {
                return None;
            }
            let (png, xml) = crate::assets::find_sparrow(&a.image);
            let mut s = crate::sparrow::try_load_sheet_2d(store, png, xml, crate::gfx::Filter::Linear);
            if let Some(s) = &mut s {
                let fps = a.fps.unwrap_or(24.0);
                if letters {
                    for c in ('A'..='Z').chain(['!', '?']) {
                        let n = c.to_string();
                        s.add_by_prefix(&n, &n, fps, true);
                    }
                } else if !s.add_by_prefix("a", &a.prefix, fps, looped) || !s.play("a", true) {
                    crate::song::warn_once(format!("[gimmick] WARN folha=\"{}\" sem a animação \"{}\"", a.image, a.prefix));
                }
            } else {
                crate::song::warn_once(format!("[gimmick] WARN falta=\"images/{}\" ação=\"desenho simples\"", a.image));
            }
            s
        };
        if let Some(p) = &g.swing {
            let r = p.rule.clone();
            g.art.bob = sheet(&r.art, true, false);
            g.art.cover = sheet(&r.cover, true, false);
            g.art.good = sheet(&r.good, false, false);
            // As duas marcas costumam estar na mesma folha: uma textura só.
            g.art.bad = if r.bad.image == r.good.image {
                g.art.good.as_ref().map(|s| {
                    let mut b = Sprite2D::new(s.atlas.clone(), s.tex);
                    b.add_by_prefix("a", &r.bad.prefix, r.bad.fps.unwrap_or(24.0), false);
                    b
                })
            } else {
                sheet(&r.bad, false, false)
            };
        }
        if let Some(s) = &g.spell {
            g.art.letters = sheet(&s.rule.letters.clone(), true, true);
        }
        Some(g)
    }

    pub fn release(&mut self, store: &mut dyn TextureStore) {
        let art = std::mem::take(&mut self.art);
        let mut gone: Vec<crate::gfx::TexId> = Vec::new();
        for s in [art.bob, art.cover, art.good, art.bad, art.letters].into_iter().flatten() {
            if !gone.contains(&s.tex.id) {
                gone.push(s.tex.id);
                store.release(s.tex.id);
            }
        }
    }

    /// Volta ao começo da música.
    pub fn reset(&mut self) {
        if let Some(s) = &mut self.swing {
            (s.energy, s.inside, s.hit, s.ready, s.mark) = (s.rule.start, false, false, false, None);
        }
        if let Some(s) = &mut self.spell {
            (s.next, s.done) = (0, 0);
        }
        if let Some(f) = &mut self.freeze {
            (f.value, f.relief, f.uses) = (f.rule.start, 0.0, 0);
        }
        self.last_ms = None;
    }

    /// Há uma palavra na tela: as letras são dela, e não atalhos.
    pub fn is_typing(&self, song_ms: f64) -> bool {
        self.spell.as_ref().is_some_and(|s| s.words.get(s.next).is_some_and(|w| w.at_ms <= song_ms))
    }

    /// O mesmo, no instante do último [`step`](Self::step).
    pub fn wants_letters(&self) -> bool {
        self.last_ms.is_some_and(|ms| self.is_typing(ms))
    }

    /// Nomes dos sons e da pose que as regras pedem: `(erro do pêndulo, ajuda, pose da GF)`.
    pub fn cues(&self) -> (&str, &str, &str) {
        let cold = self.freeze.as_ref().map(|f| &f.rule);
        (self.swing.as_ref().map_or("", |s| &s.rule.miss_sound), cold.map_or("", |c| &c.sound), cold.map_or("", |c| &c.anim))
    }

    /// Um quadro da música. `health`: a vida agora.
    pub fn step(&mut self, song_ms: f64, beat: f64, health: f64, input: Input) -> Asked {
        let mut out = Asked::default();
        let dt = self.last_ms.replace(song_ms).map_or(0.0, |l| (song_ms - l).clamp(0.0, 250.0)) / 1000.0;
        if let Some(s) = self.swing.as_mut().filter(|s| s.from_ms <= song_ms && song_ms < s.to_ms) {
            let turn = beat / s.rule.every_beats;
            let near = turn >= turn.ceil() - s.rule.window || turn <= turn.floor() + s.rule.window;
            if s.inside != near {
                // A janela fechou sem ninguém apertar.
                if s.inside && !s.hit && s.ready {
                    s.energy -= s.rule.loss;
                    (s.mark, out.missed) = (Some((false, song_ms)), true);
                }
                s.ready |= !near;
                (s.inside, s.hit) = (near, false);
            }
            if input.key {
                let good = near && !s.hit;
                s.energy += if good { s.rule.loss / 2.0 } else { -s.rule.loss / 2.0 };
                out.missed |= !good;
                s.hit |= good;
                s.mark = Some((good, song_ms));
            }
            s.energy = s.energy.min(s.rule.max);
            out.kill |= s.energy <= 0.0;
        }
        if let Some(s) = &mut self.spell
            && let Some(w) = s.words.get(s.next).filter(|w| w.at_ms <= song_ms)
        {
            let all = w.text.as_bytes();
            for c in input.typed.iter() {
                if all.get(s.done) == Some(&c) {
                    s.done += 1;
                    while all.get(s.done) == Some(&b' ') {
                        s.done += 1;
                    }
                }
            }
            let late = song_ms >= w.at_ms + s.rule.seconds * 1000.0;
            if s.done >= all.len() || late {
                // Só as letras contam: o espaço não se digita.
                let left = all[s.done.min(all.len())..].iter().filter(|c| **c != b' ').count();
                out.health -= left as f64 * s.rule.loss;
                (s.next, s.done) = (s.next + 1, 0);
            }
        }
        if let Some(f) = self.freeze.as_mut().filter(|f| f.from_ms <= song_ms && song_ms < f.to_ms) {
            if input.key && f.uses < f.rule.uses {
                f.uses += 1;
                f.relief += f.rule.relief;
                out.health += f.rule.heal;
                out.helped = true;
            }
            let down = f.relief.min(f.rule.relief * dt / 1.5);
            f.relief -= down;
            f.value = (f.value + f.rule.rise * dt - down).clamp(0.0, 100.0);
            out.health -= f.value * f.rule.harm[usize::from(f.value >= 50.0)] * dt;
        }
        let floor = self.floor(song_ms);
        out.kill |= floor > 0.0 && health + out.health < floor;
        out
    }

    /// Vida mínima agora.
    fn floor(&self, song_ms: f64) -> f64 {
        self.limits.iter().map(|(at, ms, add)| add * ((song_ms - at) / ms).clamp(0.0, 1.0)).sum::<f64>().min(1.9)
    }

    /// Por cima do HUD. `key`: o nome da tecla.
    pub fn render(&mut self, out: &mut RenderList, song_ms: f64, beat: f64, downscroll: bool, key: &str) {
        let seconds = (song_ms.max(0.0) / 1000.0) as f32;
        if let Some(s) = &self.swing
            && s.from_ms <= song_ms
            && song_ms < s.to_ms
        {
            let y = if downscroll { VIRTUAL_H * 0.5 } else { VIRTUAL_H * 0.02 };
            let angle = ((beat / s.rule.every_beats * std::f64::consts::PI).sin() as f32 * s.rule.swing + s.rule.offset).to_radians();
            let pivot = vec2(VIRTUAL_W / 2.0, y);
            let (start, ink) = (out.len(), if s.inside && !s.hit { 0xFFFF_FFFF } else { 0xFFFF_FFCC });
            match &self.art.bob {
                Some(b) => {
                    let scale = s.rule.art.scale.unwrap_or(1.0);
                    let f = b.player.frame_at("a", seconds).unwrap_or(0);
                    let w = b.atlas.frame_clamped(f).map_or(0.0, |f| f.logical_size().x);
                    b.draw_frame(out, f, pivot - vec2(w * scale / 2.0, 0.0), scale, ink, false);
                }
                None => {
                    out.rect(pivot.x - 2.0, pivot.y, 4.0, 190.0, ink);
                    out.rect(pivot.x - 18.0, pivot.y + 180.0, 36.0, 36.0, ink);
                }
            }
            out.rotate_since(start, pivot.into(), angle);
            if let Some((good, at)) = s.mark.filter(|m| (0.0..450.0).contains(&(song_ms - m.1))) {
                let (art, scale) = if good { (&self.art.good, &s.rule.good) } else { (&self.art.bad, &s.rule.bad) };
                let center = vec2(VIRTUAL_W / 2.0, if downscroll { VIRTUAL_H * 0.36 } else { VIRTUAL_H * 0.64 });
                match art {
                    Some(a) => mark(out, a, ((song_ms - at) / 1000.0) as f32, center, scale.scale.unwrap_or(0.75)),
                    None => out.text(FontId::Ui, if good { "OK" } else { "X" }, center.x, center.y, 56.0, if good { crate::mechanics::GREEN } else { crate::mechanics::RED }, Align::Center),
                }
            } else if s.mark.is_none() {
                shaded(out, key, vec2(VIRTUAL_W / 2.0, if downscroll { VIRTUAL_H * 0.44 } else { VIRTUAL_H * 0.6 }), 30.0, 0xFFFF_FFFF);
            }
            // Quanto menos energia, mais chuvisco.
            let fog = (0.95 - s.energy).clamp(0.0, 0.95) as f32;
            if fog > 0.004 {
                let ink = 0xFFFF_FF00 | (fog * 255.0) as u32;
                match &self.art.cover {
                    Some(c) => cover(out, c, seconds, ink),
                    None => out.rect(0.0, 0.0, VIRTUAL_W, VIRTUAL_H, (fog * 200.0) as u32),
                }
            }
        }
        if let Some(s) = &self.spell
            && let Some(w) = s.words.get(s.next).filter(|w| w.at_ms <= song_ms)
        {
            let veil = u32::from_str_radix(&s.rule.veil, 16).unwrap_or(0xFF14_1496);
            out.rect(0.0, 0.0, VIRTUAL_W, VIRTUAL_H, veil);
            let n = w.text.len().max(1) as f32;
            let step = (1100.0 / n).min(120.0);
            let left = VIRTUAL_W / 2.0 - step * (n - 1.0) / 2.0;
            for (i, c) in w.text.bytes().enumerate().filter(|c| c.1 != b' ') {
                let (x, done) = (left + step * i as f32, i < s.done);
                let ink = if done { 0xFFFF_FF50 } else { 0xFFFF_FFFF };
                letter(out, self.art.letters.as_ref(), c, seconds, vec2(x, VIRTUAL_H * 0.4), step, ink);
                if !done {
                    out.rect(x - step * 0.35, VIRTUAL_H * 0.55, step * 0.7, 4.0, 0xFFFF_FFFF);
                }
            }
            let left = (s.rule.seconds - (song_ms - w.at_ms) / 1000.0).max(0.0);
            self.clock.clear();
            let _ = write!(self.clock, "{:.0}", left.ceil());
            shaded(out, &self.clock, vec2(VIRTUAL_W / 2.0, VIRTUAL_H * 0.65), 34.0, 0xFFFF_FFFF);
            out.rect(VIRTUAL_W * 0.06, VIRTUAL_H * 0.7, 1123.0 * (left / s.rule.seconds.max(0.01)) as f32, 15.0, 0xFFFF_FFFF);
        }
        if let Some(f) = self.freeze.as_ref().filter(|f| f.from_ms <= song_ms && song_ms < f.to_ms) {
            let (x, y, h) = (50.0, VIRTUAL_H * if downscroll { 0.26 } else { 0.2 }, 420.0);
            let k = (f.value / 100.0) as f32;
            out.rect(x - 3.0, y - 3.0, 26.0, h + 6.0, 0x0000_00FF);
            out.rect(x, y, 20.0, h, 0x6060_60FF);
            out.rect(x, y + h * (1.0 - k), 20.0, h * k, if f.value >= 50.0 { 0x5AB4_FFFF } else { 0x00E5_FFFF });
            self.clock.clear();
            let _ = write!(self.clock, "{key} x{}", f.rule.uses - f.uses.min(f.rule.uses));
            for (d, c) in [(2.0, 0x0000_00C0), (0.0, 0xFFFF_FFFF)] {
                out.text(FontId::Ui, &self.clock, x - 20.0 + d, y + h + 34.0 + d, 24.0, c, Align::Left);
            }
        }
        // A vida mínima, na barra do jogo: um traço diz até onde ela pode cair.
        let floor = self.floor(song_ms);
        if floor > 0.0 {
            let bar = crate::render::Layout { downscroll, middlescroll: false }.health_bar_y();
            let w = 600.0 * (floor / 2.0) as f32;
            out.rect(VIRTUAL_W / 2.0 + 300.0 - w, bar, w, 18.0, 0x0000_00B0);
        }
    }
}

fn shaded(out: &mut RenderList, text: &str, at: Vec2, size: f32, color: u32) {
    out.text(FontId::Ui, text, at.x + 2.0, at.y + 2.0, size, 0x0000_00C0, Align::Center);
    out.text(FontId::Ui, text, at.x, at.y, size, color, Align::Center);
}

fn mark(out: &mut RenderList, a: &Sprite2D, seconds: f32, center: Vec2, scale: f32) {
    let f = a.player.frame_at("a", seconds).unwrap_or(0);
    let size = a.atlas.frame_clamped(f).map_or(Vec2::ZERO, |f| f.logical_size()) * scale;
    a.draw_frame(out, f, center - size / 2.0, scale, 0xFFFF_FFFF, false);
}

/// Um quadro esticado sobre a tela inteira.
fn cover(out: &mut RenderList, a: &Sprite2D, seconds: f32, color: u32) {
    let f = a.player.frame_at("a", seconds).unwrap_or(0);
    let Some(frame) = a.atlas.frame_clamped(f) else { return };
    let size = frame.logical_size().max(Vec2::ONE);
    let (p, params) = crate::sparrow::frame_draw_xy(frame, Vec2::ZERO, vec2(VIRTUAL_W, VIRTUAL_H) / size, false);
    out.sprite(a.tex, p.x, p.y, color, &params, crate::gfx::Blend::Alpha);
}

const LETTERS: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZ!?";

fn letter(out: &mut RenderList, art: Option<&Sprite2D>, c: u8, seconds: f32, center: Vec2, room: f32, color: u32) {
    let Some(name) = LETTERS.find(c as char).map(|i| &LETTERS[i..=i]) else { return };
    let frame = art.and_then(|a| Some((a, a.player.frame_at(name, seconds)?)));
    match frame.and_then(|(a, f)| Some((a, f, a.atlas.frame_clamped(f)?.logical_size()))) {
        Some((a, f, size)) => {
            let scale = (room / size.x.max(1.0)).min(220.0 / size.y.max(1.0));
            a.draw_frame(out, f, center - size * scale / 2.0, scale, color, false);
        }
        None => out.text(FontId::Ui, name, center.x, center.y + 24.0, 72.0, color, Align::Center),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chart(events: &str) -> Chart {
        let text = format!(r#"{{"codenameChart":true,"scrollSpeed":1,"strumLines":[{{"type":0,"position":"dad","characters":["a"],"notes":[]}},{{"type":1,"position":"boyfriend","keyCount":5,"characters":["b"],"notes":[{{"time":60000,"id":1}},{{"time":2000,"id":4}},{{"time":2100,"id":4}},{{"time":4000,"id":4}}]}}],"events":{events}}}"#);
        Chart::from_codename(&text, Some(r#"{"bpm":120}"#), None, "x").expect("chart")
    }

    fn rules(json: &str) -> SongRules {
        serde_json::from_str(json).expect("regras")
    }

    /// A 120 BPM: 500 ms por beat, um acerto a cada segundo.
    fn swing(press: &dyn Fn(i64) -> bool, until: i64) -> (Gimmicks, bool) {
        let mut g = Gimmicks::of(&rules(r#"{"pendulum":{}}"#), &chart("[]"), &|_| Vec::new(), 1).expect("há");
        let mut dead = false;
        for ms in (0..until).step_by(10) {
            dead |= g.step(ms as f64, ms as f64 / 500.0, 1.0, Input { key: press(ms), ..Default::default() }).kill;
        }
        (g, dead)
    }

    #[test]
    fn the_pendulum_wants_a_press_in_the_middle() {
        let (g, dead) = swing(&|ms| ms % 1000 == 0, 20_000);
        assert!(!dead && g.swing.as_ref().is_some_and(|s| s.energy == s.rule.max));
        let (_, dead) = swing(&|_| false, 9_000);
        assert!(!dead, "1,5 de energia são dez batidas perdidas");
        assert!(swing(&|_| false, 12_000).1);
        assert!(swing(&|ms| ms % 1000 == 500, 8_000).1, "apertar fora de hora também tira");
    }

    #[test]
    fn a_word_costs_what_was_left_unwritten() {
        let c = chart(r#"[{"name":"HScript Call","time":1000,"params":["digite","OI TU!"]},{"name":"HScript Call","time":9000,"params":["digite",""]}]"#);
        let r = rules(r#"{"typing":{"call":"digite","seconds":2,"loss":0.25}}"#);
        let mut g = Gimmicks::of(&r, &c, &|_| vec!["ABC".into()], 7).expect("há");
        let mut typed = Typed::default();
        "oxit".chars().for_each(|c| typed.push(c));
        assert_eq!(g.step(500.0, 0.0, 1.0, Input { typed, key: false }), Asked::default());
        assert!(!g.is_typing(999.0) && g.is_typing(1000.0));
        g.step(1100.0, 0.0, 1.0, Input { typed, key: false });
        assert_eq!(g.step(2900.0, 0.0, 1.0, Input::default()).health, 0.0);
        assert_eq!(g.step(3000.0, 0.0, 1.0, Input::default()).health, -0.5, "faltaram U e !");
        assert!(!g.is_typing(4000.0) && g.is_typing(9000.0));
        let mut abc = Typed::default();
        "abc".chars().for_each(|c| abc.push(c));
        assert_eq!(g.step(9100.0, 0.0, 1.0, Input { typed: abc, key: false }).health, 0.0);
        assert!(!g.is_typing(9200.0));
        g.reset();
        assert!(g.is_typing(1000.0));
    }

    #[test]
    fn the_cold_and_the_floor_take_life() {
        let c = chart(r#"[{"name":"HScript Call","time":1000,"params":["sobe",""]}]"#);
        let mut g = Gimmicks::of(&rules(r#"{"cold":{"uses":1},"limit":{"call":"sobe","add":0.5,"delay":0,"seconds":1}}"#), &c, &|_| Vec::new(), 1).expect("há");
        let mut lost = 0.0;
        for ms in (0..1000).step_by(100) {
            let a = g.step(ms as f64, 0.0, 1.0, Input::default());
            assert!(!a.kill);
            lost += a.health;
        }
        assert!((-0.06..-0.03).contains(&lost), "{lost}");
        let help = g.step(1000.0, 0.0, 1.0, Input { key: true, ..Default::default() });
        assert!(help.helped && help.health > 0.09);
        assert!(!g.step(1100.0, 0.0, 1.0, Input { key: true, ..Default::default() }).helped, "acabaram");
        assert!(g.step(2100.0, 0.0, 0.4, Input::default()).kill && !g.step(2200.0, 0.0, 0.8, Input::default()).kill);
    }

    #[test]
    fn the_fifth_key_becomes_windows_that_do_not_overlap() {
        let f = GimmickFile::parse(r#"{"songs":{"X":{"extraKey":{"harm":0.4,"windowMs":100}}}}"#).expect("lê");
        let w = f.windows(&chart("[]"));
        assert_eq!(w.iter().map(|w| (w.open_ms, w.close_ms)).collect::<Vec<_>>(), [(1900.0, 2100.0), (2101.0, 2200.0), (3900.0, 4100.0)]);
        assert!(w.iter().all(|w| w.wants_press()));
        assert!(GimmickFile::parse(r#"{"songs":{"x":{"pendulo":{}}}}"#).is_none(), "um campo errado é um aviso");
        assert!(GimmickFile::default().windows(&chart("[]")).is_empty());
    }

    #[test]
    fn without_art_the_rules_are_still_drawn() {
        let c = chart(r#"[{"name":"HScript Call","time":0,"params":["digite","A!"]}]"#);
        let mut g = Gimmicks::of(&rules(r#"{"pendulum":{"start":0.3},"typing":{"call":"digite"},"cold":{}}"#), &c, &|_| Vec::new(), 1).expect("há");
        g.step(100.0, 0.2, 1.0, Input { key: true, ..Default::default() });
        let mut out = RenderList::default();
        for down in [false, true] {
            g.render(&mut out, 100.0, 0.2, down, "ESPACO");
        }
        assert!(out.len() > 20);
    }
}
