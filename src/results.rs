//! Tela de resultados, recriando o `ResultState.hx` do FNF v0.8.
//!
//! Tudo segue o original: os mesmos assets (`shared/images/resultScreen`),
//! posições, tempos (em quadros de 1/24 s), curvas de easing, a contagem dos
//! números, o rank (PERFECT/EXCELLENT/GREAT/GOOD/LOSS) e a animação do
//! personagem lida de `data/players/<player>.json` (`results`).
//!
//! Linha do tempo (segundos desde que a tela abriu):
//! - 3/24: a barra preta desce; 6/24: "RESULTS"; 8/24: caixas de som.
//! - 21/24: categorias; 36/24: "SCORE"; 37/24: score + porcentagem grande.
//! - 1,2 s + 0,3 s por linha: contagem de cada julgamento.
//! - atraso do rank: personagem, porcentagem pequena, texto do rank, música.

use crate::animate::{Affine, AnimateSprite, AnimateSprite2D};
use crate::assets;
use crate::audio::{decode_tolerant, MenuSfx};
use crate::menu::{MenuContext, MenuInput, Transition};
use crate::rhythm::Stats;
use crate::gfx::{Blend, RenderList, SpriteParams, Tex, TextureStore};
use crate::sparrow::{frame_draw, load_tex, load_texture_file, try_load_sparrow, try_load_sparrow_2d, AnimatedSprite, Sprite2D};
use kira::sound::static_sound::{StaticSoundData, StaticSoundHandle};
use kira::StartTime;
use macroquad::prelude::*;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

const SCREEN_W: f32 = 1280.0;
const SCREEN_H: f32 = 720.0;

/// `n` quadros a 24 fps, em segundos.
const fn f24(n: f32) -> f32 {
    n / 24.0
}

/// A barra gerada pelo `BitmapUtil.createResultsBar` tem 149 px; o código
/// soma `(barra - 148)` em várias posições.
const BAR_EXTRA: f32 = 1.0;

/// Ângulo do nome da música (graus).
const SONG_NAME_ANGLE: f32 = -4.4;
/// Rotação da câmera do texto do rank ao fundo (graus).
const SCROLL_CAMERA_ANGLE: f32 = -3.8;

// ---------------------------------------------------------------- pontuação

/// Contagem de julgamentos, como `Highscore.tallies` do FNF.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tallies {
    pub sick: u32,
    pub good: u32,
    pub bad: u32,
    pub shit: u32,
    pub missed: u32,
    pub max_combo: u32,
    pub total_notes_hit: u32,
    /// Notas do jogador no chart (o que dava para acertar).
    pub total_notes: u32,
}

impl Tallies {
    pub fn from_stats(s: &Stats, total_notes: u32) -> Self {
        Self {
            sick: s.sicks,
            good: s.goods,
            bad: s.bads,
            shit: s.shits,
            missed: s.misses,
            max_combo: s.max_combo,
            total_notes_hit: s.sicks + s.goods + s.bads + s.shits,
            total_notes,
        }
    }

    /// Soma de uma semana (`Highscore.combineTallies`): max combo é o maior.
    pub fn combine(&self, o: &Tallies) -> Tallies {
        Tallies {
            sick: self.sick + o.sick,
            good: self.good + o.good,
            bad: self.bad + o.bad,
            shit: self.shit + o.shit,
            missed: self.missed + o.missed,
            max_combo: self.max_combo.max(o.max_combo),
            total_notes_hit: self.total_notes_hit + o.total_notes_hit,
            total_notes: self.total_notes + o.total_notes,
        }
    }

    /// `(sick + good - miss) / total`, entre 0 e 1 (`Scoring.tallyCompletion`).
    pub fn completion(&self) -> f64 {
        if self.total_notes == 0 {
            return 0.0;
        }
        ((self.sick as f64 + self.good as f64 - self.missed as f64) / self.total_notes as f64).clamp(0.0, 1.0)
    }
}

/// `ScoringRank` (do pior para o melhor).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rank {
    Shit,
    Good,
    Great,
    Excellent,
    Perfect,
    PerfectGold,
}

impl Rank {
    /// `Scoring.calculateRank` (sem notas = SHIT, como o `?? SHIT` do ResultState).
    pub fn calculate(t: &Tallies) -> Rank {
        if t.total_notes == 0 {
            return Rank::Shit;
        }
        if t.sick == t.total_notes {
            return Rank::PerfectGold;
        }
        let c = t.completion();
        if c == 1.0 {
            Rank::Perfect
        } else if c >= 0.90 {
            Rank::Excellent
        } else if c >= 0.80 {
            Rank::Great
        } else if c >= 0.60 {
            Rank::Good
        } else {
            Rank::Shit
        }
    }

    /// Nome gravado no save.
    pub fn id(self) -> &'static str {
        match self {
            Rank::Shit => "loss",
            Rank::Good => "good",
            Rank::Great => "great",
            Rank::Excellent => "excellent",
            Rank::Perfect => "perfect",
            Rank::PerfectGold => "perfect-gold",
        }
    }

    /// Valores em quadros para [PERFECT, EXCELLENT, GREAT, GOOD, SHIT].
    fn pick(self, v: [f32; 5]) -> f32 {
        f24(match self {
            Rank::PerfectGold | Rank::Perfect => v[0],
            Rank::Excellent => v[1],
            Rank::Great => v[2],
            Rank::Good => v[3],
            Rank::Shit => v[4],
        })
    }

    pub fn music_delay(self) -> f32 {
        self.pick([95.0, 0.0, 5.0, 3.0, 2.0])
    }

    pub fn bf_delay(self) -> f32 {
        self.pick([95.0, 97.0, 95.0, 95.0, 95.0])
    }

    pub fn flash_delay(self) -> f32 {
        self.pick([129.0, 122.0, 109.0, 107.0, 186.0])
    }

    pub fn highscore_delay(self) -> f32 {
        self.pick([140.0, 140.0, 129.0, 127.0, 207.0])
    }

    /// Sufixo dos arquivos `rankText/rankScroll<X>.png` e `rankText<X>.png`.
    pub fn text_asset(self) -> &'static str {
        match self {
            Rank::PerfectGold | Rank::Perfect => "PERFECT",
            Rank::Excellent => "EXCELLENT",
            Rank::Great => "GREAT",
            Rank::Good => "GOOD",
            Rank::Shit => "LOSS",
        }
    }

    /// Chave das animações em `results` do JSON do player.
    pub fn anim_key(self) -> &'static str {
        match self {
            Rank::PerfectGold => "perfectGold",
            Rank::Perfect => "perfect",
            Rank::Excellent => "excellent",
            Rank::Great => "great",
            Rank::Good => "good",
            Rank::Shit => "loss",
        }
    }

    /// Chave da música em `results.music`.
    pub fn music_key(self) -> &'static str {
        match self {
            Rank::PerfectGold => "PERFECT_GOLD",
            Rank::Perfect => "PERFECT",
            Rank::Excellent => "EXCELLENT",
            Rank::Great => "GREAT",
            Rank::Good => "GOOD",
            Rank::Shit => "SHIT",
        }
    }

    /// Música padrão do BF quando o JSON não diz.
    fn default_music(self) -> &'static str {
        match self {
            Rank::PerfectGold | Rank::Perfect => "resultsPERFECT",
            Rank::Excellent => "resultsEXCELLENT",
            Rank::Great | Rank::Good => "resultsNORMAL",
            Rank::Shit => "resultsSHIT",
        }
    }
}

/// O que o gameplay passa para a tela (`ResultsStateParams`). Serializável: o processo filho do host wgpu
/// grava isto em JSON ([`RESULTS_OUT_ENV`]) e o host abre o Results no contrato.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResultsParams {
    /// `true` = semana do Story Mode; `false` = Freeplay.
    pub story_mode: bool,
    /// "Música by Artista" ou o nome da semana.
    pub title: String,
    pub difficulty_id: String,
    /// Personagem do jogador no chart (`bf`, `pico-playable`...).
    pub character_id: String,
    pub score: i64,
    pub tallies: Tallies,
    pub new_highscore: bool,
}

/// Arquivo onde o jogo (processo filho do host wgpu) grava os [`ResultsParams`] em vez de abrir o Results
/// do macroquad. Definido só pelo `wgpu_host`; sem ela o jogo abre o Results normal.
pub const RESULTS_OUT_ENV: &str = "MOONLUA_RESULTS_OUT";

impl ResultsParams {
    /// Grava em JSON (escrita atômica: `.tmp` + `rename`, para o host nunca ler meio arquivo).
    pub fn write_json(&self, path: &std::path::Path) -> Result<(), String> {
        let text = serde_json::to_string(self).map_err(|e| e.to_string())?;
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Lê e **apaga** o arquivo gravado pelo filho. `None` se não existir (Esc no gameplay) ou estiver ruim.
    pub fn take_json(path: &std::path::Path) -> Option<Self> {
        let text = std::fs::read_to_string(path).ok()?;
        let _ = std::fs::remove_file(path);
        serde_json::from_str(&text).map_err(|e| eprintln!("[results] {}: {e}", path.display())).ok()
    }
}

// ---------------------------------------------------------------- easing

fn quart_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0) - 1.0;
    1.0 - t * t * t * t
}

fn expo_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t >= 1.0 { 1.0 } else { 1.0 - 2f32.powf(-10.0 * t) }
}

fn quad_in(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t
}

fn quad_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    -t * (t - 2.0)
}

/// Tween simples de um valor (como `FlxTween.tween` com `startDelay`).
#[derive(Debug, Clone, Copy)]
struct Tw {
    from: f32,
    to: f32,
    start: f32,
    dur: f32,
    ease: fn(f32) -> f32,
}

impl Tw {
    fn new(from: f32, to: f32, start: f32, dur: f32, ease: fn(f32) -> f32) -> Self {
        Self { from, to, start, dur, ease }
    }

    /// `None` antes do início (o valor fica como estava).
    fn value(&self, now: f32) -> Option<f32> {
        if now < self.start {
            return None;
        }
        let u = ((now - self.start) / self.dur).min(1.0);
        Some(self.from + (self.to - self.from) * (self.ease)(u))
    }

    fn done(&self, now: f32) -> bool {
        now >= self.start + self.dur
    }
}

// ---------------------------------------------------------------- dados do player

#[derive(Debug, Default, Deserialize)]
struct PlayerJson {
    #[serde(default, rename = "ownedChars")]
    owned_chars: Vec<String>,
    #[serde(default)]
    results: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AnimData {
    #[serde(default)]
    render_type: String,
    asset_path: Option<String>,
    script_class: Option<String>,
    filter: Option<String>,
    z_index: Option<i32>,
    offsets: Option<[f32; 2]>,
    delay: Option<f32>,
    scale: Option<f32>,
    loop_frame: Option<u32>,
    loop_frame_label: Option<String>,
    start_frame_label: Option<String>,
    sound: Option<String>,
    looped: Option<bool>,
}

/// `data/players/*.json` cujo `ownedChars` tem o personagem; senão o `bf`.
fn load_player(character_id: &str) -> PlayerJson {
    let read = |p: &std::path::Path| -> Option<PlayerJson> {
        let text = std::fs::read_to_string(p).ok()?;
        crate::json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| eprintln!("[results] {}: {e}", p.display())).ok()
    };
    // Mods primeiro (um personagem jogável de mod vence o do base), depois o base.
    let dirs = assets::find_all("data/players");
    for dir in &dirs {
        let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
            .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")).collect())
            .unwrap_or_default();
        files.sort();
        for f in &files {
            if let Some(p) = read(f).filter(|p| p.owned_chars.iter().any(|c| c == character_id)) {
                return p;
            }
        }
    }
    dirs.iter().find_map(|d| read(&d.join("bf.json"))).unwrap_or_default()
}

/// `"shared:resultScreen/x"` -> `"resultScreen/x"`.
fn strip_library(path: &str) -> &str {
    path.split_once(':').map_or(path, |(_, p)| p)
}

/// Os scripts (`scripts/players/results/*.hxc`) só chamam
/// `loadTextureAtlas(...)`; aqui fica o atlas que cada um carrega.
fn script_atlas(class: &str) -> Option<String> {
    let known = match class {
        "BFBedPerfectResults" => Some("resultScreen/results-bf/resultsPERFECT/bed"),
        "BFShitResults" => Some("resultScreen/results-bf/resultsSHIT"),
        "PicoGoodResults" => Some("resultScreen/results-pico/resultsGOOD"),
        "PicoGreatResults" => Some("resultScreen/results-pico/resultsGREAT"),
        "PicoPerfectResults" => Some("resultScreen/results-pico/resultsPERFECT"),
        _ => None,
    };
    if let Some(k) = known {
        return Some(k.to_string());
    }
    // Script de mod: procura o `loadTextureAtlas("caminho"` no `.hxc`.
    // O script não é executado (HScript = no-op); só o caminho é lido.
    let dir = assets::find_asset("scripts/players/results")?;
    let mut visited = std::collections::HashSet::new();
    let mut stack = vec![(dir, 0u32)];
    while let Some((d, depth)) = stack.pop() {
        // Links em ciclo: cada pasta real só é visitada uma vez.
        if depth > SCRIPT_SCAN_MAX_DEPTH || !visited.insert(std::fs::canonicalize(&d).unwrap_or_else(|_| d.clone())) {
            continue;
        }
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push((p, depth + 1));
            } else if p.file_stem().is_some_and(|s| s == class) {
                if std::fs::metadata(&p).map_or(true, |m| m.len() > crate::script_entry::MAX_SCRIPT_BYTES) {
                    eprintln!("[hxc] {}: ignorado (tamanho)", p.display());
                    continue;
                }
                let Ok(text) = std::fs::read_to_string(&p) else { continue };
                match hxc_texture_atlas(&text) {
                    Some(path) => return Some(path),
                    None => eprintln!("[hxc] {}: loadTextureAtlas(\"...\") não encontrado; script ignorado (no-op)", p.display()),
                }
            }
        }
    }
    None
}

/// Limite de subpastas na busca de scripts de resultados.
const SCRIPT_SCAN_MAX_DEPTH: u32 = 8;

/// Primeiro `loadTextureAtlas(<expr>)` cujo argumento é um caminho fixo.
///
/// `<expr>` aceita literais (`"…"` / `'…'`) concatenados com `+`, em várias
/// linhas, e uma chamada envolvendo o literal (`Paths.animateAtlas("x", "lib")`
/// usa só o 1º argumento). Comentários `//` e `/* */` são ignorados (fora de
/// strings). Variáveis, interpolação `$x` em `'…'` ou expressão desconhecida
/// recusam aquela chamada e a busca segue. O caminho final passa por
/// [`safe_atlas_path`]; prefixo de biblioteca (`shared:`) é removido.
fn hxc_texture_atlas(text: &str) -> Option<String> {
    let toks = hx_tokens(text)?;
    let mut i = 0;
    while i < toks.len() {
        let is_call = matches!(toks[i], HxTok::Ident(id) if id == "loadTextureAtlas" || id.ends_with(".loadTextureAtlas"));
        if is_call && toks.get(i + 1) == Some(&HxTok::Punct('(')) {
            let mut j = i + 2;
            if let Some(path) = hx_path_expr(&toks, &mut j, 0) {
                let path = strip_library(path.trim()).to_string();
                if safe_atlas_path(&path) {
                    return Some(path);
                }
            }
        }
        i += 1;
    }
    None
}

/// Caminho relativo seguro: não vazio, ≤ 256 bytes, sem `/` inicial, `..`,
/// `\\` ou caracteres de controle.
fn safe_atlas_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 256
        && !path.starts_with('/')
        && !path.contains('\\')
        && !path.split('/').any(|c| c == "..")
        && !path.chars().any(char::is_control)
}

#[derive(Debug, Clone, PartialEq)]
enum HxTok<'a> {
    Ident(&'a str),
    /// Literal já sem escapes; `None` = tem interpolação (não é constante).
    Str(Option<String>),
    Punct(char),
}

/// Limites contra arquivos patológicos.
const HX_MAX_TOKENS: usize = 200_000;
const HX_MAX_DEPTH: u32 = 4;

/// Tokenizador mínimo de Haxe: identificadores (com `.`), strings, pontuação.
/// String sem fim encerra a lista ali (o que veio antes continua válido).
fn hx_tokens(text: &str) -> Option<Vec<HxTok<'_>>> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if out.len() >= HX_MAX_TOKENS {
            break;
        }
        let c = b[i];
        match c {
            b'/' if b.get(i + 1) == Some(&b'/') => {
                i = text[i..].find('\n').map_or(b.len(), |n| i + n);
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i = text[i + 2..].find("*/").map_or(b.len(), |n| i + 2 + n + 2);
            }
            b'"' | b'\'' => {
                let Some((lit, next)) = hx_string(text, i) else { break };
                out.push(HxTok::Str(lit));
                i = next;
            }
            c if c.is_ascii_alphabetic() || c == b'_' => {
                let start = i;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b'.') {
                    i += 1;
                }
                out.push(HxTok::Ident(&text[start..i]));
            }
            c if c.is_ascii_whitespace() => i += 1,
            c if c.is_ascii() => {
                out.push(HxTok::Punct(c as char));
                i += 1;
            }
            _ => {
                // Byte de caractere UTF-8 fora de string: pula o caractere todo.
                i += text[i..].chars().next().map_or(1, char::len_utf8);
            }
        }
    }
    Some(out)
}

/// Lê a string que começa em `start` (aspa). Devolve o conteúdo (ou `None` se
/// for `'…'` com `$x`/`${…}`) e o índice após a aspa final.
fn hx_string(text: &str, start: usize) -> Option<(Option<String>, usize)> {
    let q = text[start..].chars().next()?;
    let mut out = String::new();
    let mut interp = false;
    let mut chars = text[start + 1..].char_indices();
    while let Some((k, c)) = chars.next() {
        match c {
            c if c == q => return Some(((!interp).then_some(out), start + 1 + k + 1)),
            '\\' => match chars.next()?.1 {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'r' => out.push('\r'),
                other => out.push(other),
            },
            '$' if q == '\'' => match text[start + 1 + k + 1..].chars().next() {
                Some('$') => {
                    chars.next();
                    out.push('$');
                }
                Some(n) if n == '{' || n == '_' || n.is_ascii_alphabetic() => interp = true,
                _ => out.push('$'),
            },
            c => out.push(c),
        }
    }
    None
}

/// `lit (+ lit)*` ou `Ident(<expr>, …)`, terminando em `,` ou `)`.
/// Avança `j` até depois do terminador.
fn hx_path_expr(toks: &[HxTok<'_>], j: &mut usize, depth: u32) -> Option<String> {
    if depth > HX_MAX_DEPTH {
        return None;
    }
    let mut acc: Option<String> = None;
    loop {
        let term = match toks.get(*j)? {
            HxTok::Str(lit) => {
                *j += 1;
                lit.clone()?
            }
            HxTok::Ident(_) if toks.get(*j + 1) == Some(&HxTok::Punct('(')) => {
                *j += 2;
                let inner = hx_path_expr(toks, j, depth + 1)?;
                // Pula os argumentos restantes da chamada interna.
                if toks.get(*j - 1) == Some(&HxTok::Punct(',')) {
                    hx_skip_call(toks, j)?;
                }
                inner
            }
            _ => return None,
        };
        acc.get_or_insert_with(String::new).push_str(&term);
        if acc.as_ref().is_some_and(|a| a.len() > 512) {
            return None;
        }
        match toks.get(*j)? {
            HxTok::Punct('+') => *j += 1,
            HxTok::Punct(',' | ')') => {
                *j += 1;
                return acc;
            }
            _ => return None,
        }
    }
}

/// Avança até o `)` que fecha a chamada atual (aninhamento contado).
fn hx_skip_call(toks: &[HxTok<'_>], j: &mut usize) -> Option<()> {
    let mut level = 0u32;
    while let Some(t) = toks.get(*j) {
        *j += 1;
        match t {
            HxTok::Punct('(') => level += 1,
            HxTok::Punct(')') if level == 0 => return Some(()),
            HxTok::Punct(')') => level -= 1,
            _ => {}
        }
    }
    None
}

// ---------------------------------------------------------------- sprites

/// Spritesheet Sparrow com uma animação (todos os quadros do prefixo).
struct Seq {
    spr: AnimatedSprite,
    frames: Vec<usize>,
}

impl Seq {
    fn load_path(base: &str, prefix: &str) -> Option<Seq> {
        let (png, xml) = assets::find_sparrow(base);
        let spr = try_load_sparrow(png, xml)?;
        let frames = spr.atlas.frames_with_prefix(prefix);
        if frames.is_empty() {
            eprintln!("[results] {base}: sem quadros '{prefix}'");
            return None;
        }
        Some(Seq { spr, frames })
    }

    fn load(name: &str, prefix: &str) -> Option<Seq> {
        Self::load_path(&format!("resultScreen/{name}"), prefix)
    }

    /// Quadro (no atlas) `elapsed` segundos depois de começar a 24 fps, sem
    /// loop (para no último) ou voltando para `loop_from` ao terminar.
    fn frame_at(&self, elapsed: f32, loop_from: Option<usize>) -> usize {
        let n = self.frames.len();
        let i = (elapsed.max(0.0) * 24.0 + 1e-4) as usize;
        let k = if i < n {
            i
        } else {
            match loop_from {
                Some(f) if f < n => f + (i - n) % (n - f),
                _ => n - 1,
            }
        };
        self.frames[k]
    }

    fn draw(&self, elapsed: f32, loop_from: Option<usize>, pos: Vec2) {
        self.spr.draw_frame_ex(self.frame_at(elapsed, loop_from), pos, 1.0, WHITE, false);
    }
}

/// Desenha o quadro `index` escondendo o que fica à esquerda de `clip_x`
/// (o `clipRect` / `LeftMaskShader` do original).
fn draw_frame_clipped(spr: &AnimatedSprite, index: usize, pos: Vec2, clip_x: f32, color: Color) {
    let Some(f) = spr.atlas.frame_clamped(index) else { return };
    let top_left = pos + vec2(-f.frame_x, -f.frame_y);
    if f.rotated {
        if top_left.x >= clip_x {
            spr.draw_frame_ex(index, pos, 1.0, color, false);
        }
        return;
    }
    let cut = (clip_x - top_left.x).max(0.0);
    if cut >= f.width {
        return;
    }
    draw_texture_ex(&spr.texture, top_left.x + cut, top_left.y, color, DrawTextureParams {
        source: Some(Rect::new(f.x + cut, f.y, f.width - cut, f.height)),
        dest_size: Some(vec2(f.width - cut, f.height)),
        ..Default::default()
    });
}

fn draw_texture_clipped(tex: &Texture2D, pos: Vec2, clip_x: f32, color: Color) {
    let cut = (clip_x - pos.x).max(0.0);
    if cut >= tex.width() {
        return;
    }
    draw_texture_ex(tex, pos.x + cut, pos.y, color, DrawTextureParams {
        source: Some(Rect::new(cut, 0.0, tex.width() - cut, tex.height())),
        dest_size: Some(vec2(tex.width() - cut, tex.height())),
        ..Default::default()
    });
}

fn load_image(name: &str) -> Option<Texture2D> {
    let path = assets::find_image(&format!("resultScreen/{name}"))?;
    load_texture_file(&path).map_err(|e| eprintln!("[results] {e}")).ok()
}

/// Degradê vertical em tela cheia (`FlxGradient.createGradientFlxSprite`, 90°).
fn draw_vertical_gradient(top: Color, bottom: Color) {
    let v = |x: f32, y: f32, c: Color| Vertex::new(x, y, 0.0, 0.0, 0.0, c);
    draw_mesh(&Mesh {
        vertices: vec![v(0.0, 0.0, top), v(SCREEN_W, 0.0, top), v(SCREEN_W, SCREEN_H, bottom), v(0.0, SCREEN_H, bottom)],
        indices: vec![0, 1, 2, 0, 2, 3],
        texture: None,
    });
}

fn rgb(hex: u32, a: f32) -> Color {
    Color::new(((hex >> 16) & 0xff) as f32 / 255.0, ((hex >> 8) & 0xff) as f32 / 255.0, (hex & 0xff) as f32 / 255.0, a)
}

/// Shader `PureColor` (branco): usado no flash da porcentagem.
fn white_material() -> Option<Material> {
    const VERTEX: &str = r#"#version 100
attribute vec3 position;
attribute vec2 texcoord;
attribute vec4 color0;
varying lowp vec2 uv;
varying lowp vec4 color;
uniform mat4 Model;
uniform mat4 Projection;
void main() {
    gl_Position = Projection * Model * vec4(position, 1);
    color = color0 / 255.0;
    uv = texcoord;
}"#;
    const FRAGMENT: &str = r#"#version 100
precision lowp float;
varying lowp vec2 uv;
varying lowp vec4 color;
uniform sampler2D Texture;
void main() {
    float a = texture2D(Texture, uv).a * color.a;
    gl_FragColor = vec4(a, a, a, a);
}"#;
    load_material(ShaderSource::Glsl { vertex: VERTEX, fragment: FRAGMENT }, MaterialParams::default())
        .map_err(|e| eprintln!("[results] shader de flash: {e}"))
        .ok()
}

// ---------------------------------------------------------------- personagem

enum CharSprite {
    Atlas {
        spr: AnimateSprite,
        fps: f32,
        /// Trecho tocado primeiro (início, duração) na linha principal.
        intro: (u32, u32),
        /// Trecho repetido depois (ou `None` = para no último quadro).
        looping: Option<(u32, u32)>,
        bounds_min: Vec2,
        bounds_size: Vec2,
    },
    Sparrow {
        seq: Seq,
        loop_from: Option<usize>,
    },
    /// Atlas do Animate no contrato (wgpu): mesmo timing de [`CharSprite::Atlas`], desenho por
    /// [`AnimateSprite2D::draw_main_frame`].
    Atlas2D {
        spr: AnimateSprite2D,
        fps: f32,
        intro: (u32, u32),
        looping: Option<(u32, u32)>,
        bounds_min: Vec2,
        bounds_size: Vec2,
    },
    /// Sparrow no contrato (wgpu): mesmo timing de [`CharSprite::Sparrow`] (24 fps, `loop_from`).
    Sparrow2D {
        spr: Sprite2D,
        frames: Vec<usize>,
        loop_from: Option<usize>,
    },
}

/// Quadro da linha principal `e` segundos depois de começar (intro, depois o trecho em loop ou o último quadro).
/// Mesma conta do [`CharAnim::draw`] do macroquad.
fn atlas_frame(e: f32, fps: f32, intro: (u32, u32), looping: Option<(u32, u32)>) -> u32 {
    let i = (e.max(0.0) * fps + 1e-4) as u32;
    if i < intro.1 {
        intro.0 + i
    } else if let Some((ls, ll)) = looping.filter(|l| l.1 > 0) {
        ls + (i - intro.1) % ll
    } else {
        intro.0 + intro.1.saturating_sub(1)
    }
}

/// flixel-animate: canto da caixa total na posição; escala em torno do centro dessa caixa
/// (origin padrão do FlxSprite). Mesma conta do [`CharAnim::draw`] do macroquad.
fn atlas_transform(pos: Vec2, scale: f32, bounds_min: Vec2, bounds_size: Vec2) -> Affine {
    let origin = bounds_size / 2.0;
    let t = pos + origin - (bounds_min + origin) * scale;
    Affine([scale, 0.0, 0.0, scale, t.x, t.y])
}

/// Posição em `0..n` de um [`Seq`] `elapsed` segundos depois de começar a 24 fps (igual a [`Seq::frame_at`]).
fn seq_index(n: usize, elapsed: f32, loop_from: Option<usize>) -> usize {
    let i = (elapsed.max(0.0) * 24.0 + 1e-4) as usize;
    if i < n {
        i
    } else {
        match loop_from {
            Some(f) if f < n => f + (i - n) % (n - f),
            _ => n.saturating_sub(1),
        }
    }
}

struct CharAnim {
    sprite: CharSprite,
    pos: Vec2,
    scale: f32,
    z: i32,
    delay: f32,
    sound: Option<StaticSoundData>,
    /// Quando começou a tocar (fica invisível até lá).
    started: Option<f32>,
}

impl CharAnim {
    fn load(d: &AnimData) -> Option<CharAnim> {
        let offsets = d.offsets.unwrap_or([0.0, 0.0]);
        let pos = vec2(offsets[0], offsets[1]);
        let sound = d.sound.as_deref().and_then(|s| assets::find_sound(strip_library(s))).and_then(|p| decode_tolerant(&p).ok());
        let path = match (&d.script_class, &d.asset_path) {
            (Some(c), _) => script_atlas(c)?,
            (None, Some(p)) => strip_library(p).to_string(),
            _ => return None,
        };
        let sprite = match d.render_type.as_str() {
            "animateatlas" => {
                let dir = assets::find_asset(&format!("images/{path}"))?;
                let spr = AnimateSprite::load(&dir)?;
                let atlas = &spr.atlas;
                let main_len = atlas.main.length;
                let label = |name: &str| atlas.labels.iter().find(|l| l.0 == name).map(|l| (l.1, l.2));
                let intro = d.start_frame_label.as_deref().filter(|l| !l.is_empty()).and_then(label).unwrap_or((0, main_len));
                let looping = if d.looped == Some(false) {
                    None
                } else if let Some(l) = &d.loop_frame_label {
                    label(l)
                } else {
                    d.loop_frame.filter(|f| *f < main_len).map(|f| (f, main_len - f))
                };
                let (bmin, bmax) = atlas.whole_bounds().unwrap_or((Vec2::ZERO, Vec2::ZERO));
                let fps = if atlas.fps > 0.0 { atlas.fps } else { 24.0 };
                CharSprite::Atlas { fps, intro, looping, bounds_min: bmin, bounds_size: bmax - bmin, spr }
            }
            "sparrow" => {
                let seq = Seq::load_path(&path, "")?;
                CharSprite::Sparrow { loop_from: d.loop_frame.map(|f| f as usize), seq }
            }
            other => {
                eprintln!("[results] renderType desconhecido: {other}");
                return None;
            }
        };
        Some(CharAnim {
            sprite,
            pos,
            scale: d.scale.unwrap_or(1.0),
            z: d.z_index.unwrap_or(500),
            delay: d.delay.unwrap_or(0.0),
            sound,
            started: None,
        })
    }

    fn draw(&self, now: f32) {
        let Some(start) = self.started else { return };
        let e = now - start;
        match &self.sprite {
            CharSprite::Atlas { spr, fps, intro, looping, bounds_min, bounds_size } => {
                let i = (e.max(0.0) * fps + 1e-4) as u32;
                let frame = if i < intro.1 {
                    intro.0 + i
                } else if let Some((ls, ll)) = looping.filter(|l| l.1 > 0) {
                    ls + (i - intro.1) % ll
                } else {
                    intro.0 + intro.1.saturating_sub(1)
                };
                // flixel-animate: canto da caixa total na posição; escala em
                // torno do centro dessa caixa (origin padrão do FlxSprite).
                let s = self.scale;
                let origin = *bounds_size / 2.0;
                let t = self.pos + origin - (*bounds_min + origin) * s;
                spr.draw_main_frame(frame, Affine([s, 0.0, 0.0, s, t.x, t.y]), WHITE);
            }
            CharSprite::Sparrow { seq, loop_from } => seq.draw(e, *loop_from, self.pos),
            // Só existem no contrato (`new_contract`); o macroquad nunca os carrega.
            CharSprite::Atlas2D { .. } | CharSprite::Sparrow2D { .. } => {}
        }
    }

    /// Como [`CharAnim::load`], com as texturas no `store` do contrato (wgpu, sem janela do macroquad).
    fn load_contract(d: &AnimData, store: &mut dyn TextureStore) -> Option<CharAnim> {
        let offsets = d.offsets.unwrap_or([0.0, 0.0]);
        let sound = d.sound.as_deref().and_then(|s| assets::find_sound(strip_library(s))).and_then(|p| decode_tolerant(&p).ok());
        let path = match (&d.script_class, &d.asset_path) {
            (Some(c), _) => script_atlas(c)?,
            (None, Some(p)) => strip_library(p).to_string(),
            _ => return None,
        };
        let sprite = match d.render_type.as_str() {
            "animateatlas" => {
                let dir = assets::find_asset(&format!("images/{path}"))?;
                let spr = AnimateSprite2D::load(store, &dir)?;
                let atlas = &spr.atlas;
                let main_len = atlas.main.length;
                let label = |name: &str| atlas.labels.iter().find(|l| l.0 == name).map(|l| (l.1, l.2));
                let intro = d.start_frame_label.as_deref().filter(|l| !l.is_empty()).and_then(label).unwrap_or((0, main_len));
                let looping = if d.looped == Some(false) {
                    None
                } else if let Some(l) = &d.loop_frame_label {
                    label(l)
                } else {
                    d.loop_frame.filter(|f| *f < main_len).map(|f| (f, main_len - f))
                };
                let (bmin, bmax) = atlas.whole_bounds().unwrap_or((Vec2::ZERO, Vec2::ZERO));
                let fps = if atlas.fps > 0.0 { atlas.fps } else { 24.0 };
                CharSprite::Atlas2D { fps, intro, looping, bounds_min: bmin, bounds_size: bmax - bmin, spr }
            }
            "sparrow" => {
                let (png, xml) = assets::find_sparrow(&path);
                let spr = try_load_sparrow_2d(store, png, xml)?;
                let frames = spr.atlas.frames_with_prefix("");
                if frames.is_empty() {
                    eprintln!("[results] {path}: sem quadros");
                    store.release(spr.tex.id);
                    return None;
                }
                CharSprite::Sparrow2D { loop_from: d.loop_frame.map(|f| f as usize), frames, spr }
            }
            other => {
                eprintln!("[results] renderType desconhecido: {other}");
                return None;
            }
        };
        Some(CharAnim {
            sprite,
            pos: vec2(offsets[0], offsets[1]),
            scale: d.scale.unwrap_or(1.0),
            z: d.z_index.unwrap_or(500),
            delay: d.delay.unwrap_or(0.0),
            sound,
            started: None,
        })
    }

    /// Desenha no contrato (só os sprites `*2D`; os do macroquad são do [`CharAnim::draw`]). Zero alocação.
    fn render(&self, out: &mut RenderList, now: f32) {
        let Some(start) = self.started else { return };
        let e = now - start;
        match &self.sprite {
            CharSprite::Atlas2D { spr, fps, intro, looping, bounds_min, bounds_size } => {
                let frame = atlas_frame(e, *fps, *intro, *looping);
                spr.draw_main_frame(out, frame, atlas_transform(self.pos, self.scale, *bounds_min, *bounds_size), 0xFFFF_FFFF);
            }
            CharSprite::Sparrow2D { spr, frames, loop_from } => {
                if let Some(&f) = frames.get(seq_index(frames.len(), e, *loop_from)) {
                    spr.draw_frame(out, f, self.pos, 1.0, 0xFFFF_FFFF, false);
                }
            }
            CharSprite::Atlas { .. } | CharSprite::Sparrow { .. } => {}
        }
    }

    /// Libera as texturas do contrato.
    fn release(&mut self, store: &mut dyn TextureStore) {
        match &mut self.sprite {
            CharSprite::Atlas2D { spr, .. } => spr.release(store),
            CharSprite::Sparrow2D { spr, .. } => store.release(spr.tex.id),
            CharSprite::Atlas { .. } | CharSprite::Sparrow { .. } => {}
        }
    }
}

// ---------------------------------------------------------------- números

/// `ClearPercentCounter`: a porcentagem grande do centro e a pequena do topo.
struct PercentCounter {
    small: bool,
    pos: Vec2,
    value: u32,
    /// Variante (Left/Right) de cada dígito, escolhida quando ele é criado.
    variants: Vec<bool>,
    alpha: f32,
    flash: bool,
}

impl PercentCounter {
    fn new(small: bool, pos: Vec2, start: u32) -> Self {
        let mut c = Self { small, pos, value: start, variants: Vec::new(), alpha: 1.0, flash: false };
        c.set(start);
        c
    }

    fn digits(value: u32) -> Vec<u32> {
        value.to_string().bytes().map(|b| (b - b'0') as u32).collect()
    }

    fn set(&mut self, value: u32) {
        self.value = value;
        let len = Self::digits(value).len();
        while self.variants.len() < len {
            let index = self.variants.len() + 1;
            // "Three digits = LLR" (na prática: só o primeiro de 3 é Left).
            self.variants.push(if len == 3 { index >= 2 } else { index >= 1 });
        }
    }

    /// (dígito, posição relativa, variante) de cada número visível.
    fn layout(&self) -> Vec<(u32, Vec2, bool)> {
        let digits = Self::digits(self.value);
        let offset = if digits.len() == 1 { 1.0 } else if digits.len() == 3 { -1.0 } else { 0.0 };
        let (size, height_offset) = if self.small { (32.0, -4.0) } else { (72.0, 0.0) };
        digits
            .iter()
            .enumerate()
            .map(|(i, d)| {
                let k = i as f32 + offset;
                let x = k * size + if self.small { -24.0 } else { 0.0 };
                let y = k * height_offset + if self.small { 0.0 } else { 72.0 };
                (*d, vec2(x, y), self.variants[i])
            })
            .collect()
    }

    /// Como [`Self::height`], com a altura do texto já conhecida (contrato).
    fn height_with_text(&self, text_h: f32) -> f32 {
        let digit_h = if self.small { 46.0 } else { 91.0 };
        let (mut min, mut max) = (0.0f32, text_h);
        let (_, n) = digits_arr(self.value);
        for i in 0..n {
            let p = self.rel_pos(i, n);
            min = min.min(p.y);
            max = max.max(p.y + digit_h);
        }
        max - min
    }

    /// Posição relativa do dígito `i` de `n` (a conta do [`Self::layout`], sem alocar).
    fn rel_pos(&self, i: usize, n: usize) -> Vec2 {
        let offset = if n == 1 { 1.0 } else if n == 3 { -1.0 } else { 0.0 };
        let (size, height_offset) = if self.small { (32.0, -4.0) } else { (72.0, 0.0) };
        let k = i as f32 + offset;
        vec2(k * size + if self.small { -24.0 } else { 0.0 }, k * height_offset + if self.small { 0.0 } else { 72.0 })
    }

    /// Contrato: igual ao [`Self::draw`] (texto cortado, dígitos com `Silhouette` no flash). Zero alocação.
    fn render(&self, out: &mut RenderList, a: &ResultAssets2D, clip_x: f32) {
        if self.alpha <= 0.0 {
            return;
        }
        let color = crate::menu::c32(Color::new(1.0, 1.0, 1.0, self.alpha));
        if let Some(t) = if self.small { a.percent_text_small } else { a.percent_text } {
            let tx = if self.small { 40.0 } else { 0.0 };
            tex_clipped_2d(out, t, self.pos + vec2(tx, 0.0), clip_x, color);
        }
        let blend = if self.flash { Blend::Silhouette } else { Blend::Alpha };
        let (ds, n) = digits_arr(self.value);
        for (i, d) in ds.iter().take(n).enumerate() {
            let variant = self.variants.get(i).copied().unwrap_or(true);
            let atlas = if self.small {
                &a.percent_small
            } else if variant {
                &a.percent_right
            } else {
                &a.percent_left
            };
            if let Some((spr, frames)) = atlas {
                if let Some(&f) = frames.get(*d as usize) {
                    frame_clipped_2d(out, spr, f, self.pos + self.rel_pos(i, n), clip_x, color, blend);
                }
            }
        }
    }

    /// Altura do grupo (texto + dígitos), usada para escondê-lo acima da tela.
    fn height(&self, a: &ResultAssets) -> f32 {
        let text_h = if self.small { a.percent_text_small.as_ref() } else { a.percent_text.as_ref() }.map_or(0.0, |t| t.height());
        let digit_h = if self.small { 46.0 } else { 91.0 };
        let (mut min, mut max) = (0.0f32, text_h);
        for (_, p, _) in self.layout() {
            min = min.min(p.y);
            max = max.max(p.y + digit_h);
        }
        max - min
    }

    fn draw(&self, a: &ResultAssets, clip_x: f32, white: Option<&Material>) {
        if self.alpha <= 0.0 {
            return;
        }
        let color = Color::new(1.0, 1.0, 1.0, self.alpha);
        let text = if self.small { &a.percent_text_small } else { &a.percent_text };
        if let Some(t) = text {
            let tx = if self.small { 40.0 } else { 0.0 };
            draw_texture_clipped(t, self.pos + vec2(tx, 0.0), clip_x, color);
        }
        let flash = self.flash.then_some(white).flatten();
        if let Some(m) = flash {
            gl_use_material(m);
        }
        for (d, rel, variant) in self.layout() {
            let atlas = if self.small {
                &a.percent_small
            } else if variant {
                &a.percent_right
            } else {
                &a.percent_left
            };
            if let Some((spr, frames)) = atlas {
                draw_frame_clipped(spr, frames[d as usize], self.pos + rel, clip_x, color);
            }
        }
        if flash.is_some() {
            gl_use_default_material();
        }
    }
}

/// `TallyCounter`: número de cada julgamento, contando de 0.
struct Tally {
    pos: Vec2,
    needed: u32,
    color: Color,
    start: f32,
}

impl Tally {
    fn current(&self, now: f32) -> Option<u32> {
        if now < self.start {
            return None;
        }
        let u = (now - self.start) / 0.5;
        Some((self.needed as f32 * quart_out(u)).round() as u32)
    }

    /// Contrato: igual ao [`Self::draw`]. Zero alocação.
    fn render(&self, out: &mut RenderList, now: f32, a: &ResultAssets2D) {
        let (Some(v), Some((spr, frames))) = (self.current(now), a.tally.as_ref()) else { return };
        let (ds, n) = digits_arr(v);
        let color = crate::menu::c32(self.color);
        for (i, d) in ds.iter().take(n).enumerate() {
            if let Some(&f) = frames.get(*d as usize) {
                spr.draw_frame(out, f, self.pos + vec2(i as f32 * 43.0, 0.0), 1.0, color, false);
            }
        }
    }

    fn draw(&self, now: f32, a: &ResultAssets) {
        let (Some(v), Some((spr, frames))) = (self.current(now), a.tally.as_ref()) else { return };
        for (i, d) in PercentCounter::digits(v).into_iter().enumerate() {
            spr.draw_frame_ex(frames[d as usize], self.pos + vec2(i as f32 * 43.0, 0.0), 1.0, self.color, false);
        }
    }
}

const DISABLED: u8 = 10;
const GONE: u8 = 11;

#[derive(Debug, Clone, Copy, PartialEq)]
enum ScorePhase {
    Waiting { at: f32 },
    Shuffle { next: f32, ticks: u32 },
    Settle { start: f32 },
    Glow { at: f32 },
    Done,
}

/// `ScoreNum`: um dígito do placar digital (embaralha e para no valor).
struct ScoreNum {
    digit: u8,
    final_digit: u8,
    glow: bool,
    anim: u8,
    anim_start: f32,
    anim_frame: u32,
    final_delay: f32,
    phase: ScorePhase,
}

/// Quantas vezes o dígito gira antes de parar (`Std.int((41/24)/(1/24))`).
const SHUFFLE_TICKS: u32 = 41;

impl ScoreNum {
    fn play(&mut self, anim: u8, frame: u32, now: f32) {
        self.anim = anim;
        self.anim_frame = frame;
        self.anim_start = now;
    }

    fn set_digit(&mut self, val: u8, now: f32) {
        if self.anim != val {
            if self.glow {
                self.play(val, 0, now);
                self.glow = false;
            } else {
                self.play(val, 4, now);
            }
        }
        self.digit = val;
    }

    fn update(&mut self, now: f32) {
        loop {
            match self.phase {
                ScorePhase::Waiting { at } if now >= at => {
                    // playAnim() + shuffle()
                    self.play(self.digit, 0, at);
                    self.phase = ScorePhase::Shuffle { next: at + f24(1.0), ticks: 0 };
                }
                ScorePhase::Shuffle { next, ticks } if now >= next => {
                    let d = if self.digit + 1 > 9 { 0 } else { self.digit + 1 };
                    self.set_digit(d, next);
                    let ticks = ticks + 1;
                    self.phase = if ticks >= SHUFFLE_TICKS {
                        ScorePhase::Settle { start: next }
                    } else {
                        ScorePhase::Shuffle { next: next + f24(1.0), ticks }
                    };
                }
                ScorePhase::Settle { start } => {
                    let u = (now - start) / f24(23.0);
                    let v = (self.final_digit as f32 * quad_out(u)).floor() as u8;
                    self.set_digit(v.min(9), now);
                    if u >= 1.0 {
                        self.set_digit(self.final_digit, now);
                        self.phase = ScorePhase::Glow { at: start + f24(23.0) + self.final_delay / 24.0 };
                    } else {
                        return;
                    }
                }
                ScorePhase::Glow { at } if now >= at => {
                    self.play(self.anim, 0, at);
                    self.phase = ScorePhase::Done;
                }
                _ => return,
            }
        }
    }
}

/// `ResultScore`: 10 dígitos; os da esquerda sem valor ficam apagados.
struct ScoreDisplay {
    nums: Vec<ScoreNum>,
    pos: Vec2,
}

impl ScoreDisplay {
    const DIGITS: usize = 10;

    fn new(score: i64, start: f32) -> Self {
        let mut nums: Vec<ScoreNum> = (0..Self::DIGITS)
            .map(|_| ScoreNum {
                digit: DISABLED,
                final_digit: DISABLED,
                glow: true,
                anim: DISABLED,
                anim_start: 0.0,
                anim_frame: 0,
                final_delay: 0.0,
                phase: ScorePhase::Done,
            })
            .collect();
        let max = 10i64.pow(Self::DIGITS as u32) - 1;
        let mut value = score.clamp(0, max);
        let mut score_start = 0usize;
        let mut i = Self::DIGITS - 1;
        while value > 0 {
            score_start += 1;
            nums[i].final_digit = (value % 10) as u8;
            nums[i].anim = GONE;
            value /= 10;
            if i == 0 {
                break;
            }
            i -= 1;
        }
        for (i, num) in nums.iter_mut().enumerate().skip(Self::DIGITS - score_start) {
            let delay = (i as f32 - 1.0).max(0.0) / 24.0;
            num.final_delay = score_start as f32 - (i as f32 - 1.0);
            num.phase = ScorePhase::Waiting { at: start + delay };
        }
        // O grupo nasce em (35, 305) e cada dígito em (35 + 65i, 305): o
        // FlxSpriteGroup soma a posição de novo ao adicionar.
        Self { nums, pos: vec2(70.0, 610.0) }
    }

    fn update(&mut self, now: f32) {
        for n in &mut self.nums {
            n.update(now);
        }
    }

    /// Contrato: igual ao [`Self::draw`].
    fn render(&self, out: &mut RenderList, now: f32, a: &ResultAssets2D) {
        let Some((spr, anims)) = a.score_digits.as_ref() else { return };
        for (i, n) in self.nums.iter().enumerate() {
            let Some(frames) = anims.get(n.anim as usize).filter(|f| !f.is_empty()) else { continue };
            let k = (n.anim_frame as usize + ((now - n.anim_start).max(0.0) * 24.0 + 1e-4) as usize).min(frames.len() - 1);
            spr.draw_frame(out, frames[k], self.pos + vec2(65.0 * i as f32, 0.0), 1.0, 0xFFFF_FFFF, false);
        }
    }

    fn draw(&self, now: f32, a: &ResultAssets) {
        let Some(digits) = a.score_digits.as_ref() else { return };
        for (i, n) in self.nums.iter().enumerate() {
            let frames = &digits.1[n.anim as usize];
            if frames.is_empty() {
                continue;
            }
            let k = (n.anim_frame as usize + ((now - n.anim_start).max(0.0) * 24.0 + 1e-4) as usize).min(frames.len() - 1);
            digits.0.draw_frame_ex(frames[k], self.pos + vec2(65.0 * i as f32, 0.0), 1.0, WHITE, false);
        }
    }
}

// ---------------------------------------------------------------- nome da música

/// Fonte monoespaçada `tardlingSpritesheet` (células de 49x61).
const FONT_LETTERS: &str = "AaBbCcDdEeFfGgHhiIJjKkLlMmNnOoPpQqRrSsTtUuVvWwXxYyZz:1234567890().-";
const FONT_CELL: Vec2 = Vec2::new(49.0, 61.0);
const FONT_SPACING: f32 = -15.0;

struct SongName {
    /// (célula na textura, x local) de cada letra desenhável.
    glyphs: Vec<(Rect, f32)>,
    width: f32,
    height: f32,
}

impl SongName {
    fn new(text: &str, tex_width: f32) -> Self {
        let cols = (tex_width / FONT_CELL.x).floor().max(1.0) as usize;
        let chars: Vec<char> = text.chars().collect();
        let mut glyphs = Vec::new();
        let mut x = 0.0;
        for (i, c) in chars.iter().enumerate() {
            let index = FONT_LETTERS.chars().position(|l| l == *c);
            let advance = if *c == ' ' || index.is_some() { FONT_CELL.x } else { 0.0 };
            if let Some(idx) = index {
                let r = Rect::new((idx % cols) as f32 * FONT_CELL.x, (idx / cols) as f32 * FONT_CELL.y, FONT_CELL.x, FONT_CELL.y);
                glyphs.push((r, x));
            }
            x += advance + if i + 1 < chars.len() { FONT_SPACING } else { 0.0 };
        }
        Self { glyphs, width: x.max(0.0), height: FONT_CELL.y }
    }

    /// Contrato: igual ao [`Self::draw`] (girado em torno do centro, cortado à esquerda de `cut`).
    fn render(&self, out: &mut RenderList, tex: Tex, pos: Vec2, cut: f32) {
        let pivot = pos + vec2(self.width, self.height) / 2.0;
        let rotation = SONG_NAME_ANGLE.to_radians();
        for (src, gx) in &self.glyphs {
            let start = cut.max(*gx);
            let w = gx + src.w - start;
            if w <= 0.0 {
                continue;
            }
            let skip = start - gx;
            let p = SpriteParams {
                src: Some([src.x + skip, src.y, w, src.h]),
                dest_size: Some([w, src.h]),
                rotation,
                pivot: Some([pivot.x, pivot.y]),
                ..Default::default()
            };
            out.sprite(tex, pos.x + start, pos.y, 0xFFFF_FFFF, &p, Blend::Alpha);
        }
    }

    /// Desenha girado em torno do centro, cortando à esquerda de `cut` (local).
    fn draw(&self, tex: &Texture2D, pos: Vec2, cut: f32) {
        let pivot = pos + vec2(self.width, self.height) / 2.0;
        let rotation = SONG_NAME_ANGLE.to_radians();
        for (src, gx) in &self.glyphs {
            let start = cut.max(*gx);
            let w = gx + src.w - start;
            if w <= 0.0 {
                continue;
            }
            let skip = start - gx;
            draw_texture_ex(tex, pos.x + start, pos.y, WHITE, DrawTextureParams {
                source: Some(Rect::new(src.x + skip, src.y, w, src.h)),
                dest_size: Some(vec2(w, src.h)),
                rotation,
                pivot: Some(pivot),
                ..Default::default()
            });
        }
    }
}

/// Dificuldade + porcentagem pequena + nome, que deslizam na diagonal.
struct SongStuff {
    diff: Vec2,
    small: Vec2,
    name: Vec2,
    tweens: [Option<Tw>; 3],
    speed: Vec2,
    speed_tween: Option<(Vec2, f32)>,
    timer: Option<(f32, bool)>,
    moving: bool,
    moving_at: Option<f32>,
}

// ---------------------------------------------------------------- assets

type Frames = (AnimatedSprite, Vec<usize>);

/// Quadros "number N 0" de um atlas de porcentagem.
fn percent_atlas(name: &str) -> Option<Frames> {
    let (png, xml) = assets::find_sparrow(&format!("resultScreen/clearPercent/{name}"));
    let spr = try_load_sparrow(png, xml)?;
    let frames: Option<Vec<usize>> = (0..10).map(|d| spr.atlas.frames_with_prefix(&format!("number {d} 0")).first().copied()).collect();
    Some((spr, frames?))
}

#[derive(Default)]
struct ResultAssets {
    top_bar: Option<Texture2D>,
    difficulty: Option<Texture2D>,
    font: Option<Texture2D>,
    rank_hor: Option<Texture2D>,
    rank_ver: Option<Texture2D>,
    percent_text: Option<Texture2D>,
    percent_text_small: Option<Texture2D>,
    percent_left: Option<Frames>,
    percent_right: Option<Frames>,
    percent_small: Option<Frames>,
    /// Quadros de "0 small".."9 small".
    tally: Option<Frames>,
    /// 0-9, DISABLED, GONE.
    score_digits: Option<(AnimatedSprite, Vec<Vec<usize>>)>,
    sound_system: Option<Seq>,
    results: Option<Seq>,
    ratings: Option<Seq>,
    score_popin: Option<Seq>,
    highscore: Option<Seq>,
}

impl ResultAssets {
    fn load(rank: Rank, difficulty_id: &str) -> Self {
        let tally = {
            let (png, xml) = assets::find_sparrow("resultScreen/tallieNumber");
            try_load_sparrow(png, xml).and_then(|spr| {
                let frames: Option<Vec<usize>> =
                    (0..10).map(|d| spr.atlas.frames_with_prefix(&format!("{d} small")).first().copied()).collect();
                Some((spr, frames?))
            })
        };
        let score_digits = {
            let (png, xml) = assets::find_sparrow("resultScreen/score-digital-numbers");
            try_load_sparrow(png, xml).map(|spr| {
                const NAMES: [&str; 10] = ["ZERO", "ONE", "TWO", "THREE", "FOUR", "FIVE", "SIX", "SEVEN", "EIGHT", "NINE"];
                let mut anims: Vec<Vec<usize>> = NAMES.iter().map(|n| spr.atlas.frames_with_prefix(&format!("{n} DIGITAL"))).collect();
                anims.push(spr.atlas.frames_with_prefix("DISABLED"));
                anims.push(spr.atlas.frames_with_prefix("GONE"));
                (spr, anims)
            })
        };
        let difficulty = load_image(&format!("diff_{difficulty_id}")).or_else(|| load_image("diff_normal"));
        Self {
            top_bar: load_image("topBarBlack"),
            difficulty,
            font: load_image("tardlingSpritesheet"),
            rank_hor: load_image(&format!("rankText/rankScroll{}", rank.text_asset())),
            rank_ver: load_image(&format!("rankText/rankText{}", rank.text_asset())),
            percent_text: load_image("clearPercent/clearPercentText"),
            percent_text_small: load_image("clearPercent/clearPercentTextSmall"),
            percent_left: percent_atlas("clearPercentNumberLeft"),
            percent_right: percent_atlas("clearPercentNumberRight"),
            percent_small: percent_atlas("clearPercentNumberSmall"),
            tally,
            score_digits,
            sound_system: Seq::load("soundSystem", "sound system"),
            results: Seq::load("results", "results instance 1"),
            ratings: Seq::load("ratingsPopin", "Categories"),
            score_popin: Seq::load("scorePopin", "tally score"),
            highscore: Seq::load("highscoreNew", "highscoreAnim0"),
        }
    }
}

// ---------------------------------------------------------------- assets no contrato (wgpu)

type Frames2D = (Sprite2D, Vec<usize>);

/// [`Seq`] no contrato.
struct Seq2D {
    spr: Sprite2D,
    frames: Vec<usize>,
}

impl Seq2D {
    fn load(store: &mut dyn TextureStore, name: &str, prefix: &str) -> Option<Self> {
        let base = format!("resultScreen/{name}");
        let (png, xml) = assets::find_sparrow(&base);
        let spr = try_load_sparrow_2d(store, png, xml)?;
        let frames = spr.atlas.frames_with_prefix(prefix);
        if frames.is_empty() {
            eprintln!("[results] {base}: sem quadros '{prefix}'");
            store.release(spr.tex.id);
            return None;
        }
        Some(Self { spr, frames })
    }

    fn render(&self, out: &mut RenderList, elapsed: f32, loop_from: Option<usize>, pos: Vec2) {
        if let Some(&f) = self.frames.get(seq_index(self.frames.len(), elapsed, loop_from)) {
            self.spr.draw_frame(out, f, pos, 1.0, 0xFFFF_FFFF, false);
        }
    }
}

/// [`ResultAssets`] no contrato: mesmos arquivos, carregados num [`TextureStore`].
#[derive(Default)]
struct ResultAssets2D {
    top_bar: Option<Tex>,
    difficulty: Option<Tex>,
    font: Option<Tex>,
    rank_hor: Option<Tex>,
    rank_ver: Option<Tex>,
    percent_text: Option<Tex>,
    percent_text_small: Option<Tex>,
    percent_left: Option<Frames2D>,
    percent_right: Option<Frames2D>,
    percent_small: Option<Frames2D>,
    tally: Option<Frames2D>,
    score_digits: Option<(Sprite2D, Vec<Vec<usize>>)>,
    sound_system: Option<Seq2D>,
    results: Option<Seq2D>,
    ratings: Option<Seq2D>,
    score_popin: Option<Seq2D>,
    highscore: Option<Seq2D>,
}

fn load_image_2d(store: &mut dyn TextureStore, name: &str) -> Option<Tex> {
    let path = assets::find_image(&format!("resultScreen/{name}"))?;
    load_tex(store, &path).map_err(|e| eprintln!("[results] {e}")).ok()
}

/// Sparrow com um quadro por item de `prefixes` (o primeiro de cada prefixo). Faltou algum = `None`.
fn first_frames_2d(store: &mut dyn TextureStore, base: &str, prefixes: impl Iterator<Item = String>) -> Option<Frames2D> {
    let (png, xml) = assets::find_sparrow(base);
    let spr = try_load_sparrow_2d(store, png, xml)?;
    let frames: Option<Vec<usize>> = prefixes.map(|p| spr.atlas.frames_with_prefix(&p).first().copied()).collect();
    match frames {
        Some(f) => Some((spr, f)),
        None => {
            store.release(spr.tex.id);
            None
        }
    }
}

impl ResultAssets2D {
    fn load(store: &mut dyn TextureStore, rank: Rank, difficulty_id: &str) -> Self {
        let percent = |store: &mut dyn TextureStore, name: &str| {
            first_frames_2d(store, &format!("resultScreen/clearPercent/{name}"), (0..10).map(|d| format!("number {d} 0")))
        };
        let score_digits = {
            let (png, xml) = assets::find_sparrow("resultScreen/score-digital-numbers");
            try_load_sparrow_2d(store, png, xml).map(|spr| {
                const NAMES: [&str; 10] = ["ZERO", "ONE", "TWO", "THREE", "FOUR", "FIVE", "SIX", "SEVEN", "EIGHT", "NINE"];
                let mut anims: Vec<Vec<usize>> = NAMES.iter().map(|n| spr.atlas.frames_with_prefix(&format!("{n} DIGITAL"))).collect();
                anims.push(spr.atlas.frames_with_prefix("DISABLED"));
                anims.push(spr.atlas.frames_with_prefix("GONE"));
                (spr, anims)
            })
        };
        let difficulty = load_image_2d(store, &format!("diff_{difficulty_id}")).or_else(|| load_image_2d(store, "diff_normal"));
        Self {
            top_bar: load_image_2d(store, "topBarBlack"),
            difficulty,
            font: load_image_2d(store, "tardlingSpritesheet"),
            rank_hor: load_image_2d(store, &format!("rankText/rankScroll{}", rank.text_asset())),
            rank_ver: load_image_2d(store, &format!("rankText/rankText{}", rank.text_asset())),
            percent_text: load_image_2d(store, "clearPercent/clearPercentText"),
            percent_text_small: load_image_2d(store, "clearPercent/clearPercentTextSmall"),
            percent_left: percent(store, "clearPercentNumberLeft"),
            percent_right: percent(store, "clearPercentNumberRight"),
            percent_small: percent(store, "clearPercentNumberSmall"),
            tally: first_frames_2d(store, "resultScreen/tallieNumber", (0..10).map(|d| format!("{d} small"))),
            score_digits,
            sound_system: Seq2D::load(store, "soundSystem", "sound system"),
            results: Seq2D::load(store, "results", "results instance 1"),
            ratings: Seq2D::load(store, "ratingsPopin", "Categories"),
            score_popin: Seq2D::load(store, "scorePopin", "tally score"),
            highscore: Seq2D::load(store, "highscoreNew", "highscoreAnim0"),
        }
    }

    /// Quantas texturas estão carregadas.
    fn count(&self) -> usize {
        let texs = [self.top_bar, self.difficulty, self.font, self.rank_hor, self.rank_ver, self.percent_text, self.percent_text_small];
        let frames = [&self.percent_left, &self.percent_right, &self.percent_small, &self.tally];
        let seqs = [&self.sound_system, &self.results, &self.ratings, &self.score_popin, &self.highscore];
        texs.iter().flatten().count()
            + frames.iter().filter(|f| f.is_some()).count()
            + seqs.iter().filter(|s| s.is_some()).count()
            + self.score_digits.is_some() as usize
    }

    fn release(&mut self, store: &mut dyn TextureStore) {
        let a = std::mem::take(self);
        for t in [a.top_bar, a.difficulty, a.font, a.rank_hor, a.rank_ver, a.percent_text, a.percent_text_small].into_iter().flatten() {
            store.release(t.id);
        }
        for (spr, _) in [a.percent_left, a.percent_right, a.percent_small, a.tally].into_iter().flatten() {
            store.release(spr.tex.id);
        }
        for s in [a.sound_system, a.results, a.ratings, a.score_popin, a.highscore].into_iter().flatten() {
            store.release(s.spr.tex.id);
        }
        if let Some((spr, _)) = a.score_digits {
            store.release(spr.tex.id);
        }
    }
}

/// Dígitos decimais de `v` sem alocar (`u32` tem no máximo 10).
fn digits_arr(v: u32) -> ([u8; 10], usize) {
    let mut tmp = [0u8; 10];
    let mut n = 0;
    let mut x = v;
    loop {
        tmp[n] = (x % 10) as u8;
        n += 1;
        x /= 10;
        if x == 0 || n == 10 {
            break;
        }
    }
    let mut out = [0u8; 10];
    for i in 0..n {
        out[i] = tmp[n - 1 - i];
    }
    (out, n)
}

/// [`draw_texture_clipped`] no contrato.
fn tex_clipped_2d(out: &mut RenderList, tex: Tex, pos: Vec2, clip_x: f32, color: u32) {
    let cut = (clip_x - pos.x).max(0.0);
    if cut >= tex.w {
        return;
    }
    let p = SpriteParams { src: Some([cut, 0.0, tex.w - cut, tex.h]), dest_size: Some([tex.w - cut, tex.h]), ..Default::default() };
    out.sprite(tex, pos.x + cut, pos.y, color, &p, Blend::Alpha);
}

/// [`draw_frame_clipped`] no contrato, com o modo de mistura `blend` (o flash usa `Silhouette`).
fn frame_clipped_2d(out: &mut RenderList, spr: &Sprite2D, index: usize, pos: Vec2, clip_x: f32, color: u32, blend: Blend) {
    let Some(f) = spr.atlas.frame_clamped(index) else { return };
    let top_left = pos + vec2(-f.frame_x, -f.frame_y);
    if f.rotated {
        if top_left.x >= clip_x {
            let (p, params) = frame_draw(f, pos, 1.0, false);
            out.sprite(spr.tex, p.x, p.y, color, &params, blend);
        }
        return;
    }
    let cut = (clip_x - top_left.x).max(0.0);
    if cut >= f.width {
        return;
    }
    let p = SpriteParams { src: Some([f.x + cut, f.y, f.width - cut, f.height]), dest_size: Some([f.width - cut, f.height]), ..Default::default() };
    out.sprite(spr.tex, top_left.x + cut, top_left.y, color, &p, blend);
}

// ---------------------------------------------------------------- estado

pub struct ResultsState {
    params: ResultsParams,
    /// A saída, à espera dos adesivos.
    gate: crate::stickers::Gate<Transition>,
    rank: Rank,
    /// Segundos desde que a tela abriu.
    time: f32,
    a: ResultAssets,
    /// Os mesmos assets no contrato (só no [`ResultsState::new_contract`]; vazio no macroquad).
    a2d: ResultAssets2D,
    white: Option<Material>,
    chars: Vec<CharAnim>,
    song_name: SongName,
    song: SongStuff,
    small_percent: PercentCounter,
    small_visible: bool,
    big_percent: Option<PercentCounter>,
    clear_target: u32,
    /// Início do tween da porcentagem grande.
    big_start: f32,
    tallies: Vec<Tally>,
    score: ScoreDisplay,
    music_intro: Option<StaticSoundData>,
    music_loop: Option<StaticSoundData>,
    music: Vec<StaticSoundHandle>,
    music_started: Option<f32>,
    after_rank_done: bool,
}

impl ResultsState {
    /// Monta a tela (precisa da janela para as texturas).
    pub fn new(params: ResultsParams) -> Self {
        let rank = Rank::calculate(&params.tallies);
        let a = ResultAssets::load(rank, &params.difficulty_id);
        Self::build(params, rank, a, ResultAssets2D::default(), white_material, CharAnim::load)
    }

    /// Caminho wgpu (sem janela do macroquad): a tela inteira é carregada no `store` do contrato (texturas,
    /// Sparrow em [`Sprite2D`], personagem em [`AnimateSprite2D`]). A lógica (`update`, tempos, rank, música) é a
    /// mesma do [`ResultsState::new`]. Desenho: [`Self::render`].
    pub fn new_contract(params: ResultsParams, store: &mut dyn TextureStore) -> Self {
        let rank = Rank::calculate(&params.tallies);
        let a2d = ResultAssets2D::load(store, rank, &params.difficulty_id);
        Self::build(params, rank, ResultAssets::default(), a2d, || None, |d| CharAnim::load_contract(d, store))
    }

    /// Corpo comum de [`Self::new`] e [`Self::new_contract`].
    fn build(
        params: ResultsParams,
        rank: Rank,
        a: ResultAssets,
        a2d: ResultAssets2D,
        white: impl FnOnce() -> Option<Material>,
        load_char: impl FnMut(&AnimData) -> Option<CharAnim>,
    ) -> Self {
        let player = load_player(&params.character_id);

        let anim_datas: Vec<AnimData> = player
            .results
            .as_ref()
            .and_then(|r| r.get(rank.anim_key()))
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();
        // Preferences.naughtyness (padrão: ligado) -> só as "naughty" e as sem filtro.
        let mut chars: Vec<CharAnim> = anim_datas
            .iter()
            .filter(|d| matches!(d.filter.as_deref(), None | Some("both") | Some("naughty")))
            .filter_map(load_char)
            .collect();
        // Ordem de desenho por zIndex (estável, como o `refresh()` do Flixel).
        chars.sort_by_key(|c| c.z);

        let music_name = player
            .results
            .as_ref()
            .and_then(|r| r.get("music"))
            .and_then(|m| m.get(rank.music_key()))
            .and_then(|v| v.as_str())
            .unwrap_or(rank.default_music())
            .to_string();
        let decode = |rel: String| assets::find_asset(&rel).and_then(|p| decode_tolerant(&p).map_err(|e| eprintln!("[results] {e}")).ok());
        let music_intro = decode(format!("music/{music_name}/{music_name}-intro.ogg"));
        let music_loop = decode(format!("music/{music_name}/{music_name}.ogg"));

        let clear_target = if params.tallies.total_notes == 0 { 0 } else { (params.tallies.completion() * 100.0).floor() as u32 };

        let font_w = a.font.as_ref().map(|t| t.width()).or(a2d.font.map(|t| t.w));
        let song_name = SongName::new(&params.title, font_w.unwrap_or(512.0));
        let small_percent = PercentCounter::new(true, vec2(SCREEN_W / 2.0 + 300.0, SCREEN_H / 2.0 - 100.0 + BAR_EXTRA), 100);

        // Contadores: notas acertadas, max combo, sick, good, bad, shit, miss.
        let t = &params.tallies;
        let shift = if t.total_notes_hit >= 1000 { -30.0 } else { 0.0 };
        let rows: [(f32, f32, u32, u32); 7] = [
            (375.0 + shift, 150.0, t.total_notes_hit, 0xFFFFFF),
            (375.0 + shift, 200.0, t.max_combo, 0xFFFFFF),
            (230.0, 277.0, t.sick, 0x89E59E),
            (210.0, 331.0, t.good, 0x89C9E5),
            (190.0, 385.0, t.bad, 0xE6CF8A),
            (220.0, 439.0, t.shit, 0xE68C8A),
            (260.0, 493.0, t.missed, 0xC68AE6),
        ];
        let tallies = rows
            .iter()
            .enumerate()
            .map(|(i, (x, y, n, c))| Tally { pos: vec2(*x, *y), needed: *n, color: rgb(*c, 1.0), start: 1.20 + 0.3 * i as f32 })
            .collect();

        let angle = SONG_NAME_ANGLE.to_radians();
        let mut song = song_placeholder();
        song.speed = vec2(-angle.cos(), -angle.sin());
        let score = ScoreDisplay::new(params.score, f24(37.0));
        let mut s = Self {
            params,
            gate: Default::default(),
            rank,
            time: 0.0,
            a,
            a2d,
            white: white(),
            chars,
            song_name,
            song,
            small_percent,
            small_visible: false,
            big_percent: None,
            clear_target,
            big_start: f24(37.0),
            tallies,
            score,
            music_intro,
            music_loop,
            music: Vec::new(),
            music_started: None,
            after_rank_done: false,
        };
        s.timer_then_song_name(1.0, false);
        s
    }

    pub fn rank(&self) -> Rank {
        self.rank
    }

    /// Personagem(ns) do rank no contrato, na ordem do zIndex (só os carregados por [`Self::new_contract`];
    /// no macroquad quem desenha é o [`Self::draw`]). Zero alocação depois do aquecimento da `out`.
    pub fn render_characters(&self, out: &mut RenderList) {
        for c in &self.chars {
            c.render(out, self.time);
        }
    }

    /// Quantos personagens do contrato foram carregados (0 no macroquad).
    pub fn contract_characters(&self) -> usize {
        self.chars.iter().filter(|c| matches!(c.sprite, CharSprite::Atlas2D { .. } | CharSprite::Sparrow2D { .. })).count()
    }

    /// Libera as texturas do contrato (ao sair da tela no host wgpu).
    pub fn release_contract(&mut self, store: &mut dyn TextureStore) {
        for c in &mut self.chars {
            c.release(store);
        }
        self.a2d.release(store);
    }

    /// Texturas/atlas da tela carregados no contrato (sem contar personagens). 0 no macroquad.
    pub fn contract_assets(&self) -> usize {
        self.a2d.count()
    }

    /// A tela inteira no contrato (wgpu): a mesma ordem e as mesmas contas do [`Self::draw`] do macroquad.
    /// Zero alocação depois do aquecimento da `out`.
    pub fn render(&self, out: &mut RenderList) {
        let now = self.time;
        let a = &self.a2d;
        let c = |col: Color| crate::menu::c32(col);

        // cameraBG
        out.clear(0xFF00_FFFF);
        out.gradient_v(0.0, 0.0, SCREEN_W, SCREEN_H, c(rgb(0xFECC5C, 1.0)), c(rgb(0xFDC05C, 1.0)));

        // cameraScroll: texto do rank ao fundo, girado -3,8° em torno do canto da tela.
        let flash_at = self.rank.flash_delay();
        if now >= flash_at {
            if let Some(tex) = a.rank_hor {
                let e = now - flash_at;
                let p = SpriteParams { rotation: SCROLL_CAMERA_ANGLE.to_radians(), pivot: Some([0.0, 0.0]), ..Default::default() };
                let step = tex.w + 10.0;
                for i in 0..12 {
                    let y = 50.0 + 135.0 * i as f32 / 2.0 + 10.0;
                    let v = if i % 2 == 0 { -7.0 } else { 7.0 };
                    let mut x = (SCREEN_W / 2.0 - 320.0 + v * e).rem_euclid(step) - step;
                    while x < SCREEN_W + step {
                        out.sprite(tex, x, y, 0xFFFF_FFFF, &p, Blend::Alpha);
                        x += step;
                    }
                }
            }
        }

        // cameraEverything, na ordem do zIndex.
        let flash_alpha = if now >= flash_at {
            1.0 - (now - flash_at) / f24(14.0)
        } else if now >= f24(37.0) {
            1.0 - (now - f24(37.0)) / f24(5.0)
        } else {
            0.0
        };
        if flash_alpha > 0.0 {
            out.gradient_v(0.0, 0.0, SCREEN_W, SCREEN_H, c(rgb(0xFFF1A6, flash_alpha)), c(rgb(0xFFF1BE, flash_alpha)));
        }
        if let Some(big) = &self.big_percent {
            big.render(out, a, f32::MIN);
        }
        self.render_characters(out);
        if now >= flash_at {
            self.render_rank_vertical(out, now - flash_at);
        }

        // Dificuldade, nome e porcentagem pequena (cortados à esquerda).
        if let Some(d) = a.difficulty {
            tex_clipped_2d(out, d, self.song.diff, 525.0, 0xFFFF_FFFF);
        }
        if now >= f24(10.0) {
            if let Some(font) = a.font {
                self.song_name.render(out, font, self.song.name, (520.0 - self.song.name.x).max(0.0));
            }
        }
        if self.small_visible {
            self.small_percent.render(out, a, 520.0);
        }

        // Barra preta: desce em 7/24 depois de 3/24.
        if let Some(bar) = a.top_bar {
            let y = Tw::new(-bar.h, 0.0, f24(3.0), f24(7.0), quart_out).value(now).unwrap_or(-bar.h);
            out.sprite(bar, 0.0, y, 0xFFFF_FFFF, &SpriteParams::default(), Blend::Alpha);
        }

        let seq = |out: &mut RenderList, s: &Option<Seq2D>, at: f32, pos: Vec2, loop_from: Option<usize>| {
            if let Some(s) = s.as_ref().filter(|_| now >= at) {
                s.render(out, now - at, loop_from, pos);
            }
        };
        seq(out, &a.sound_system, f24(8.0), vec2(-15.0, -180.0), None);
        seq(out, &a.results, f24(6.0), vec2(SCREEN_W - 1480.0, -10.0), None);
        seq(out, &a.ratings, f24(21.0), vec2(-135.0, 135.0), None);
        seq(out, &a.score_popin, f24(36.0), vec2(-180.0, 515.0), None);
        if self.params.new_highscore {
            seq(out, &a.highscore, self.rank.highscore_delay(), vec2(44.0, 557.0), Some(16));
        }
        for t in &self.tallies {
            t.render(out, now, a);
        }
        if now >= f24(37.0) {
            self.score.render(out, now, a);
        }
    }

    /// [`Self::draw_rank_vertical`] no contrato.
    fn render_rank_vertical(&self, out: &mut RenderList, e: f32) {
        let Some(tex) = self.a2d.rank_ver else { return };
        if e >= f24(2.0) && e < f24(4.0) {
            return;
        }
        let scroll = (e - f24(30.0)).max(0.0) * 80.0;
        let step = tex.h + 30.0;
        let mut y = (100.0 - scroll).rem_euclid(step) - step;
        while y < SCREEN_H {
            out.sprite(tex, SCREEN_W - 44.0, y, 0xFFFF_FFFF, &SpriteParams::default(), Blend::Alpha);
            y += step;
        }
    }

    /// `true` = volta ao Story (semana); `false` = Freeplay.
    pub fn story_mode(&self) -> bool {
        self.params.story_mode
    }

    fn diff_size(&self) -> Vec2 {
        let a2d = self.a2d.difficulty.map(|t| vec2(t.w, t.h));
        self.a.difficulty.as_ref().map(|t| vec2(t.width(), t.height())).or(a2d).unwrap_or(vec2(227.0, 58.0))
    }

    /// Altura do grupo da porcentagem pequena (assets do macroquad ou do contrato).
    fn small_percent_height(&self) -> f32 {
        match self.a2d.percent_text_small {
            Some(t) if self.a.percent_text_small.is_none() => self.small_percent.height_with_text(t.h),
            _ => self.small_percent.height(&self.a),
        }
    }

    /// `timerThenSongName`: recoloca tudo acima da tela e faz descer.
    fn timer_then_song_name(&mut self, timer_len: f32, auto_scroll: bool) {
        let now = self.time;
        let diff_size = self.diff_size();
        let small_h = self.small_percent_height();
        let s = &mut self.song;
        s.moving = false;
        let diff_y_target = 122.0;
        s.diff = vec2(555.0, -diff_size.y);
        s.tweens[0] = Some(Tw::new(s.diff.y, diff_y_target + BAR_EXTRA, now + 0.8, 0.5, expo_out));
        s.small = vec2(s.diff.x + diff_size.x + 60.0, -small_h);
        s.tweens[1] = Some(Tw::new(s.small.y, 122.0 - 5.0 + BAR_EXTRA, now + 0.85, 0.5, expo_out));
        s.name.y = -self.song_name.height;
        let fucked_up_number = -(self.song_name.width * 0.5) * SONG_NAME_ANGLE.to_radians().sin() - 10.0;
        s.tweens[2] = Some(Tw::new(s.name.y, diff_y_target - 25.0 - fucked_up_number + BAR_EXTRA, now + 0.9, 0.5, expo_out));
        s.name.x = s.small.x + 94.0;
        s.timer = Some((now + timer_len, auto_scroll));
    }

    fn start_music(&mut self, ctx: &mut MenuContext) {
        self.music_started = Some(self.time);
        match (self.music_intro.clone(), self.music_loop.clone()) {
            (Some(intro), Some(main)) => {
                let delay = intro.duration();
                if let Some(h) = ctx.audio.play_data(intro) {
                    self.music.push(h);
                }
                if let Some(h) = ctx.audio.play_data(main.loop_region(..).start_time(StartTime::Delayed(delay))) {
                    self.music.push(h);
                }
            }
            (None, Some(main)) | (Some(main), None) => {
                if let Some(h) = ctx.audio.play_data(main.loop_region(..)) {
                    self.music.push(h);
                }
            }
            (None, None) => {}
        }
    }

    pub fn update(&mut self, input: &MenuInput, dt: f32, ctx: &mut MenuContext) -> Transition {
        if let Some(go) = self.gate.poll() {
            return go.unwrap_or(Transition::Stay);
        }
        let prev = self.time;
        self.time += dt;
        let now = self.time;
        let crossed = |at: f32| prev < at && now >= at;

        // Porcentagem grande: aparece em 37/24 e conta por 58/24.
        if crossed(f24(37.0)) {
            let start = self.clear_target.saturating_sub(36);
            self.big_percent = Some(PercentCounter::new(false, vec2(SCREEN_W / 2.0 + 190.0, SCREEN_H / 2.0 - 70.0), start));
        }
        if let Some(big) = self.big_percent.as_mut() {
            let from = self.clear_target.saturating_sub(36) as f32;
            let u = (now - self.big_start) / f24(58.0);
            let end = self.big_start + f24(58.0);
            if u < 1.0 {
                let v = (from + (self.clear_target as f32 - from) * quart_out(u)).round() as u32;
                if v != big.value {
                    big.set(v);
                    ctx.audio.play(MenuSfx::Scroll);
                }
            } else if crossed(end) || (prev < end && u >= 1.0) {
                big.set(self.clear_target);
                ctx.audio.play(MenuSfx::Confirm);
            }
            big.flash = now >= end && now < end + 0.4;
            // 0,25 s depois some em 0,5 s (com 0,5 s de espera).
            let fade_start = end + 0.25 + 0.5;
            big.alpha = if now < fade_start { 1.0 } else { 1.0 - quart_out((now - fade_start) / 0.5) };
        }

        // Personagem + porcentagem pequena no atraso do rank.
        let bf = self.rank.bf_delay();
        if !self.after_rank_done && now >= bf {
            self.after_rank_done = true;
            self.small_visible = true;
            self.small_percent.set(self.clear_target);
            self.song.moving_at = Some(bf + 2.5);
        }
        self.small_percent.flash = self.small_visible && now < bf + 0.4;
        for c in &mut self.chars {
            if c.started.is_none() && now >= bf + c.delay {
                c.started = Some(bf + c.delay);
                if let Some(snd) = c.sound.clone() {
                    let _ = ctx.audio.play_data(snd);
                }
            }
        }

        if self.music_started.is_none() && now >= self.rank.music_delay() {
            self.start_music(ctx);
        }

        self.score.update(now);
        self.update_song_stuff(dt);

        if input.accept || input.back {
            self.leave(ctx);
            let go = match self.params.story_mode {
                // Aberta pelos menus de um mod: a volta é para eles.
                _ if crate::mod_hub::trip::turn_back() => Transition::Mods,
                true => Transition::StoryMenu,
                false => Transition::Freeplay,
            };
            // A volta à sala do Online não espera nada.
            return if ctx.online.game().is_some() { go } else { self.gate.hold(go).unwrap_or(Transition::Stay) };
        }
        Transition::Stay
    }

    fn update_song_stuff(&mut self, dt: f32) {
        let now = self.time;
        let s = &mut self.song;
        if let Some(t) = s.tweens[0] {
            if let Some(v) = t.value(now) {
                s.diff.y = v;
            }
        }
        if let Some(t) = s.tweens[1] {
            if let Some(v) = t.value(now) {
                s.small.y = v;
            }
        }
        if let Some(t) = s.tweens[2] {
            if let Some(v) = t.value(now) {
                s.name.y = v;
            }
        }
        for t in s.tweens.iter_mut() {
            if t.is_some_and(|tw| tw.done(now)) {
                *t = None;
            }
        }
        if let Some((at, auto)) = s.timer {
            if now >= at {
                s.timer = None;
                let target = s.speed;
                s.speed = Vec2::ZERO;
                s.speed_tween = Some((target, at));
                s.moving = auto;
            }
        }
        if let Some((target, start)) = s.speed_tween {
            let u = (now - start) / 0.7;
            s.speed = target * quad_in(u);
            if u >= 1.0 {
                s.speed = target;
                s.speed_tween = None;
            }
        }
        if let Some(at) = s.moving_at {
            if now >= at {
                s.moving_at = None;
                s.moving = true;
            }
        }
        if s.moving {
            let step = s.speed * 60.0 * dt;
            s.diff += step;
            s.small += step;
            s.name += step;
            if s.name.x + self.song_name.width < 100.0 {
                self.timer_then_song_name(3.0, true);
            }
        }
        self.small_percent.pos = self.song.small;
    }

    /// Sai: a música acelera, desacelera e some (ou o intro, se ainda tocava).
    fn leave(&mut self, ctx: &mut MenuContext) {
        let intro_playing = match (self.music_started, &self.music_intro) {
            (Some(t), Some(intro)) if self.music.len() == 2 => self.time - t < intro.duration().as_secs_f32(),
            _ => false,
        };
        let mut handles = std::mem::take(&mut self.music);
        if intro_playing {
            // O loop ainda não começou: cancela e faz o fade só do intro.
            if let Some(mut lp) = handles.pop() {
                lp.stop(kira::Tween::default());
            }
        } else if handles.len() == 2 {
            let mut intro = handles.remove(0);
            intro.stop(kira::Tween::default());
        }
        for h in handles {
            ctx.audio.fade_out(h);
        }
    }

    pub fn draw(&self) {
        let now = self.time;
        let a = &self.a;

        // cameraBG
        clear_background(Color::from_rgba(255, 0, 255, 255));
        draw_vertical_gradient(rgb(0xFECC5C, 1.0), rgb(0xFDC05C, 1.0));

        // cameraScroll: texto do rank ao fundo, girado -3,8° em torno do canto.
        let flash_at = self.rank.flash_delay();
        if now >= flash_at {
            if let Some(tex) = &a.rank_hor {
                let e = now - flash_at;
                let rot = SCROLL_CAMERA_ANGLE.to_radians();
                let step = tex.width() + 10.0;
                for i in 0..12 {
                    let y = 50.0 + 135.0 * i as f32 / 2.0 + 10.0;
                    let v = if i % 2 == 0 { -7.0 } else { 7.0 };
                    let x0 = (SCREEN_W / 2.0 - 320.0 + v * e).rem_euclid(step) - step;
                    let mut x = x0;
                    while x < SCREEN_W + step {
                        draw_texture_ex(tex, x, y, WHITE, DrawTextureParams { rotation: rot, pivot: Some(Vec2::ZERO), ..Default::default() });
                        x += step;
                    }
                }
            }
        }

        // cameraEverything, na ordem do zIndex.
        let flash_alpha = if now >= flash_at {
            1.0 - (now - flash_at) / f24(14.0)
        } else if now >= f24(37.0) {
            1.0 - (now - f24(37.0)) / f24(5.0)
        } else {
            0.0
        };
        if flash_alpha > 0.0 {
            draw_vertical_gradient(rgb(0xFFF1A6, flash_alpha), rgb(0xFFF1BE, flash_alpha));
        }
        if let Some(big) = &self.big_percent {
            big.draw(a, f32::MIN, self.white.as_ref());
        }
        for c in &self.chars {
            c.draw(now);
        }
        if now >= flash_at {
            self.draw_rank_vertical(now - flash_at);
        }

        // Dificuldade, nome e porcentagem pequena (cortados à esquerda).
        if let Some(d) = &a.difficulty {
            draw_texture_clipped(d, self.song.diff, 525.0, WHITE);
        }
        if now >= f24(10.0) {
            if let Some(font) = &a.font {
                self.song_name.draw(font, self.song.name, (520.0 - self.song.name.x).max(0.0));
            }
        }
        if self.small_visible {
            self.small_percent.draw(a, 520.0, self.white.as_ref());
        }

        // Barra preta: desce em 7/24 depois de 3/24.
        if let Some(bar) = &a.top_bar {
            let y = Tw::new(-bar.height(), 0.0, f24(3.0), f24(7.0), quart_out).value(now).unwrap_or(-bar.height());
            draw_texture(bar, 0.0, y, WHITE);
        }

        let seq = |s: &Option<Seq>, at: f32, pos: Vec2, loop_from: Option<usize>| {
            if let Some(s) = s.as_ref().filter(|_| now >= at) {
                s.draw(now - at, loop_from, pos);
            }
        };
        seq(&a.sound_system, f24(8.0), vec2(-15.0, -180.0), None);
        seq(&a.results, f24(6.0), vec2(SCREEN_W - 1480.0, -10.0), None);
        seq(&a.ratings, f24(21.0), vec2(-135.0, 135.0), None);
        seq(&a.score_popin, f24(36.0), vec2(-180.0, 515.0), None);
        if self.params.new_highscore {
            seq(&a.highscore, self.rank.highscore_delay(), vec2(44.0, 557.0), Some(16));
        }
        for t in &self.tallies {
            t.draw(now, a);
        }
        if now >= f24(37.0) {
            self.score.draw(now, a);
        }
    }

    /// Texto vertical do rank na direita: pisca 3 vezes e depois sobe a 80 px/s.
    fn draw_rank_vertical(&self, e: f32) {
        let Some(tex) = &self.a.rank_ver else { return };
        // FlxFlicker(2/24 * 3, 2/24): some entre 2/24 e 4/24.
        if e >= f24(2.0) && e < f24(4.0) {
            return;
        }
        let scroll = (e - f24(30.0)).max(0.0) * 80.0;
        let step = tex.height() + 30.0;
        let y0 = (100.0 - scroll).rem_euclid(step) - step;
        let mut y = y0;
        while y < SCREEN_H {
            draw_texture(tex, SCREEN_W - 44.0, y, WHITE);
            y += step;
        }
    }
}

fn song_placeholder() -> SongStuff {
    SongStuff {
        diff: Vec2::ZERO,
        small: Vec2::ZERO,
        name: Vec2::ZERO,
        tweens: [None; 3],
        speed: Vec2::ZERO,
        speed_tween: None,
        timer: None,
        moving: false,
        moving_at: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hxc_atlas_parse_guard() {
        assert_eq!(hxc_texture_atlas("x.loadTextureAtlas( 'a/b' );").as_deref(), Some("a/b"));
        assert_eq!(hxc_texture_atlas("// loadTextureAtlas(\"nope\")\nloadTextureAtlas(\"ok\")").as_deref(), Some("ok"));
        assert_eq!(hxc_texture_atlas("loadTextureAtlas(\"../../etc\")"), None);
        assert_eq!(hxc_texture_atlas("loadTextureAtlas(path + \"x\")"), None);
        assert_eq!(hxc_texture_atlas("loadTextureAtlas(\"sem fim"), None);
    }

    #[test]
    fn hxc_atlas_comments_concat_wrappers() {
        let p = |s: &str| hxc_texture_atlas(s);
        // Comentário de bloco (também multilinha) é ignorado.
        assert_eq!(p("/* loadTextureAtlas('no') */ loadTextureAtlas('ok')").as_deref(), Some("ok"));
        assert_eq!(p("/*\n loadTextureAtlas(\"no\")\n*/\nloadTextureAtlas(\"ok\")").as_deref(), Some("ok"));
        // `//` dentro de string não corta a linha.
        assert_eq!(p("var u = \"http://x\"; loadTextureAtlas(\"a/b\");").as_deref(), Some("a/b"));
        // Concatenação, quebra de linha e comentário no meio.
        assert_eq!(
            p("loadTextureAtlas(\"resultScreen/\" +\n  'results-bf/' /* c */ + \"resultsSHIT\");").as_deref(),
            Some("resultScreen/results-bf/resultsSHIT")
        );
        // Wrapper: 1º argumento; biblioteca removida.
        assert_eq!(p("loadTextureAtlas(Paths.animateAtlas(\"r/x\", \"shared\"));").as_deref(), Some("r/x"));
        assert_eq!(p("loadTextureAtlas(\"shared:r/y\")").as_deref(), Some("r/y"));
        // Escapes e aspas internas.
        assert_eq!(p(r#"loadTextureAtlas("a\"b")"#).as_deref(), Some("a\"b"));
        // Não constante: variável no meio, interpolação; pula e acha a próxima.
        assert_eq!(p("loadTextureAtlas('a' + v); loadTextureAtlas('ok2')").as_deref(), Some("ok2"));
        assert_eq!(p("loadTextureAtlas('$dir/x')"), None);
        assert_eq!(p("loadTextureAtlas('$$dir')").as_deref(), Some("$dir"));
        // Caminhos perigosos montados por concatenação.
        assert_eq!(p("loadTextureAtlas('..' + '/etc')"), None);
        assert_eq!(p("loadTextureAtlas('/' + 'etc')"), None);
        assert_eq!(p("loadTextureAtlas('a\\\\b')"), None);
        // Entradas quebradas não entram em pânico.
        for bad in ["", "loadTextureAtlas(", "loadTextureAtlas(+)", "/* aberto", "'", "loadTextureAtlas(f(((", "ação ü loadTextureAtlas('ü/ok')"] {
            let _ = p(bad);
        }
        assert_eq!(p("ação loadTextureAtlas('ü/ok')").as_deref(), Some("ü/ok"));
        let deep = format!("loadTextureAtlas({}'x'{})", "f(".repeat(10), ")".repeat(10));
        assert_eq!(p(&deep), None);
    }

    fn t(sick: u32, good: u32, bad: u32, shit: u32, missed: u32) -> Tallies {
        let hit = sick + good + bad + shit;
        Tallies { sick, good, bad, shit, missed, max_combo: hit, total_notes_hit: hit, total_notes: hit + missed }
    }

    #[test]
    fn ranks_follow_scoring_hx() {
        assert_eq!(Rank::calculate(&t(100, 0, 0, 0, 0)), Rank::PerfectGold);
        assert_eq!(Rank::calculate(&t(90, 10, 0, 0, 0)), Rank::Perfect);
        assert_eq!(Rank::calculate(&t(80, 10, 10, 0, 0)), Rank::Excellent);
        assert_eq!(Rank::calculate(&t(80, 0, 20, 0, 0)), Rank::Great);
        assert_eq!(Rank::calculate(&t(60, 0, 0, 40, 0)), Rank::Good);
        assert_eq!(Rank::calculate(&t(50, 0, 0, 0, 50)), Rank::Shit);
        assert_eq!(Rank::calculate(&Tallies::default()), Rank::Shit);
        // Misses descontam: (70 + 10 - 10) / 90 = 0,78 -> GOOD.
        assert_eq!(Rank::calculate(&t(70, 10, 0, 0, 10)), Rank::Good);
    }

    #[test]
    fn week_tallies_sum_and_keep_best_combo() {
        let a = t(10, 2, 0, 0, 1);
        let b = Tallies { max_combo: 50, ..t(40, 0, 0, 0, 0) };
        let c = a.combine(&b);
        assert_eq!((c.sick, c.good, c.missed, c.total_notes, c.max_combo), (50, 2, 1, 53, 50));
    }

    #[test]
    fn score_digits_settle_on_value() {
        let mut s = ScoreDisplay::new(1230, 0.0);
        // Esquerda apagada, direita "GONE" até começar.
        assert_eq!(s.nums[0].anim, DISABLED);
        assert_eq!(s.nums[6].anim, GONE);
        let mut now = 0.0;
        while now < 5.0 {
            now += 1.0 / 60.0;
            s.update(now);
        }
        let shown: Vec<u8> = s.nums.iter().map(|n| n.anim).collect();
        assert_eq!(shown, [DISABLED, DISABLED, DISABLED, DISABLED, DISABLED, DISABLED, 1, 2, 3, 0]);
        assert!(s.nums.iter().all(|n| matches!(n.phase, ScorePhase::Done)));
    }

    #[test]
    fn song_name_width_matches_flixel() {
        // 3 letras: 49 + 49 + 49 - 2*15.
        assert_eq!(SongName::new("abc", 512.0).width, 117.0);
        // Espaço avança 49; caractere fora da fonte só soma o espaçamento.
        assert_eq!(SongName::new("a b", 512.0).width, 117.0);
        assert_eq!(SongName::new("a!b", 512.0).width, 49.0 + 0.0 + 49.0 - 30.0);
        assert_eq!(SongName::new("a!b", 512.0).glyphs.len(), 2);
    }

    #[test]
    fn percent_variants_like_clear_percent_counter() {
        let mut c = PercentCounter::new(false, Vec2::ZERO, 64);
        assert_eq!(c.variants, [true, true]);
        c.set(100);
        assert_eq!(c.variants, [true, true, true]);
        let c = PercentCounter::new(true, Vec2::ZERO, 100);
        assert_eq!(c.variants, [false, true, true]);
        let l = c.layout();
        assert_eq!(l[0].1, vec2(-32.0 - 24.0, 4.0));
        assert_eq!(l[2].1, vec2(32.0 - 24.0, -4.0));
    }

    #[test]
    fn script_classes_map_to_atlases() {
        assert_eq!(script_atlas("BFShitResults").as_deref(), Some("resultScreen/results-bf/resultsSHIT"));
        assert_eq!(strip_library("shared:resultScreen/x"), "resultScreen/x");
    }

    #[test]
    fn contract_char_timing_matches_flixel() {
        // intro de 10 quadros, depois loop no trecho (4, 6).
        assert_eq!(atlas_frame(0.0, 24.0, (2, 10), Some((4, 6))), 2);
        assert_eq!(atlas_frame(9.0 / 24.0, 24.0, (2, 10), Some((4, 6))), 11);
        assert_eq!(atlas_frame(10.0 / 24.0, 24.0, (2, 10), Some((4, 6))), 4);
        assert_eq!(atlas_frame(17.0 / 24.0, 24.0, (2, 10), Some((4, 6))), 5);
        // Sem loop: para no último quadro do intro. Tempo negativo = 1º quadro.
        assert_eq!(atlas_frame(99.0, 24.0, (2, 10), None), 11);
        assert_eq!(atlas_frame(-1.0, 24.0, (2, 10), None), 2);
        // Escala em torno do centro da caixa: o centro fica parado.
        let t = atlas_transform(vec2(100.0, 50.0), 0.5, vec2(-20.0, 0.0), vec2(200.0, 100.0));
        let center = t.apply(vec2(-20.0 + 100.0, 50.0));
        assert!((center - vec2(200.0, 100.0)).length() < 1e-3);
        // Sparrow a 24 fps com loop a partir do quadro 2.
        assert_eq!(seq_index(5, 4.0 / 24.0, Some(2)), 4);
        assert_eq!(seq_index(5, 5.0 / 24.0, Some(2)), 2);
        assert_eq!(seq_index(5, 99.0, None), 4);
        assert_eq!(seq_index(0, 1.0, None), 0);
    }

    #[test]
    fn digits_arr_matches_digits() {
        for v in [0u32, 7, 10, 95, 100, 4_294_967_295] {
            let (d, n) = digits_arr(v);
            let want: Vec<u8> = PercentCounter::digits(v).into_iter().map(|x| x as u8).collect();
            assert_eq!(&d[..n], want.as_slice(), "{v}");
        }
        let c = PercentCounter::new(false, Vec2::ZERO, 95);
        let lay = c.layout();
        for (i, (_, p, _)) in lay.iter().enumerate() {
            assert_eq!(c.rel_pos(i, lay.len()), *p);
        }
    }

    #[test]
    fn params_json_roundtrip_and_take_deletes() {
        let p = ResultsParams {
            story_mode: true,
            title: "Semana 1 \"ação\"".into(),
            difficulty_id: "hard".into(),
            character_id: "pico-playable".into(),
            score: -5,
            tallies: t(10, 2, 1, 0, 3),
            new_highscore: true,
        };
        let path = std::env::temp_dir().join(format!("moonlua-results-test-{}.json", std::process::id()));
        p.write_json(&path).unwrap();
        assert_eq!(ResultsParams::take_json(&path), Some(p));
        assert!(!path.exists());
        assert_eq!(ResultsParams::take_json(&path), None);
    }
}
