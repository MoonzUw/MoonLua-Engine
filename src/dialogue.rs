//! Diálogos do V-Slice (`data/dialogue/`): conversas, quem fala, caixas e o texto que se escreve letra a letra. A conversa e a
//! hora dela (antes ou depois da música) saem de `startConversation(...)` no `.hxc` da música, que é só lido
//! ([`crate::hx_read`]); os sons, do `.hxc` da conversa.
//!
//! Enter completa a frase ou passa para a próxima, R pula a conversa e Esc sai da música. As letras são as da `vcr.ttf`, qualquer
//! que seja a fonte pedida pela caixa.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::time::Duration;

use kira::sound::static_sound::{StaticSoundData, StaticSoundHandle};
use macroquad::prelude::{vec2, Vec2};
use serde::de::DeserializeOwned;
use serde::Deserialize;

use crate::assets;
use crate::audio::{decode_tolerant, linear_to_db};
use crate::gfx::{Align, FontId, RenderList, TextMetrics, Tex, TextureStore};
use crate::hx_read::{calls, Script};
use crate::script_entry::{dialogue_script, quoted, safe_name, song_script_for};
use crate::sparrow::{load_tex_filter, pixel_filter, SparrowAtlas, Sprite2D};

const W: f32 = 1280.0;
const H: f32 = 720.0;
/// Segundos por letra.
const LETTER: f32 = 0.05;
/// O escuro que se abre antes da conversa: espera e duração.
const OPENING: [f32; 2] = [0.25, 2.0];
/// Espera no preto antes da conversa do fim.
const OUTRO_WAIT: f32 = 1.0;
const HINT_SECS: f32 = 5.0;
const MAX_JSON: u64 = 1 << 20;

// ------------------------------------------------------------------------------------------------ qual conversa

/// Uma conversa que o script de uma música abre.
#[derive(Debug, Clone, PartialEq)]
pub struct Cue {
    pub id: String,
    /// A tela abre do preto.
    pub opening: bool,
    /// O HUD some enquanto se fala.
    pub hides_hud: bool,
}

/// As conversas de uma música.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SongDialogues {
    pub intro: Option<Cue>,
    pub outro: Option<Cue>,
}

impl SongDialogues {
    /// `story`: no Story Mode. Fora dele só valem as dos scripts que não perguntam por ele.
    pub fn of_song(song: &str, variation: Option<&str>, story: bool) -> Self {
        let Some(text) = song_script_for(song, variation).filter(|t| t.contains("startConversation(")) else { return Self::default() };
        let mut s = Self::parse(&Script::parse(&text), story);
        for cue in [&mut s.intro, &mut s.outro] {
            if let Some(c) = cue.take_if(|c| !safe_name(&c.id) || assets::find_asset(&format!("data/dialogue/conversations/{}.json", c.id)).is_none()) {
                eprintln!("[dialogo] conversa `{}` não está nos assets nem nos mods", c.id);
            }
        }
        s
    }

    fn parse(s: &Script, story: bool) -> Self {
        if !story && s.text.contains("isStoryMode") {
            return Self::default();
        }
        let at_end: Vec<&str> = s.reachable("onSongEnd").into_iter().map(|(n, _)| n).collect();
        let mut out = Self::default();
        for (name, body) in s.functions() {
            let Some(id) = calls(body, "startConversation").first().and_then(|a| s.string(body, a.first()?)) else { continue };
            let slot = if at_end.contains(&name) { &mut out.outro } else { &mut out.intro };
            if slot.is_none() {
                let opening = s.functions().any(|(f, b)| (f == name || !calls(b, name).is_empty()) && b.contains("makeSolidColor("));
                let hides_hud = s.functions().any(|(f, b)| (f == name || !calls(b, name).is_empty()) && b.replace(' ', "").contains("camHUD.alpha=0;"));
                *slot = Some(Cue { id, opening, hides_hud });
            }
        }
        out
    }
}

// ------------------------------------------------------------------------------------------------ dados

#[derive(Debug, Deserialize)]
struct ConversationData {
    #[serde(default)]
    backdrop: Option<Backdrop>,
    #[serde(default)]
    music: Option<Music>,
    #[serde(default)]
    outro: Option<Outro>,
    #[serde(default)]
    dialogue: Vec<Entry>,
}

#[derive(Debug, Deserialize)]
struct Backdrop {
    #[serde(default)]
    color: String,
    #[serde(default, rename = "fadeTime")]
    fade_time: f32,
}

#[derive(Debug, Deserialize)]
struct Music {
    #[serde(default)]
    asset: String,
    #[serde(default, rename = "fadeTime")]
    fade_time: f32,
}

#[derive(Debug, Deserialize)]
struct Outro {
    #[serde(default, rename = "type")]
    kind: String,
    #[serde(default, rename = "fadeTime")]
    fade_time: f32,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct Entry {
    #[serde(default)]
    speaker: String,
    #[serde(default, rename = "speakerAnimation")]
    speaker_anim: String,
    #[serde(default, rename = "box")]
    box_id: String,
    #[serde(default, rename = "boxAnimation")]
    box_anim: String,
    #[serde(default)]
    text: Vec<String>,
}

fn one() -> f32 {
    1.0
}

/// Quem fala ou a caixa: uma folha Sparrow com um lugar na tela.
#[derive(Debug, Deserialize)]
struct FigureData {
    #[serde(default, rename = "assetPath")]
    asset: String,
    #[serde(default, rename = "isPixel")]
    pixel: bool,
    #[serde(default, rename = "flipX")]
    flip_x: bool,
    #[serde(default)]
    offsets: [f32; 2],
    #[serde(default = "one")]
    scale: f32,
    #[serde(default)]
    text: Option<TextData>,
    #[serde(default)]
    animations: Vec<AnimData>,
}

#[derive(Debug, Clone, Deserialize)]
struct TextData {
    #[serde(default)]
    offsets: [f32; 2],
    #[serde(default = "text_width")]
    width: f32,
    #[serde(default = "text_size")]
    size: f32,
    #[serde(default)]
    color: String,
    #[serde(default, rename = "shadowColor")]
    shadow: String,
    #[serde(default = "text_shadow", rename = "shadowWidth")]
    shadow_width: f32,
}

fn text_width() -> f32 {
    300.0
}
fn text_size() -> f32 {
    32.0
}
fn text_shadow() -> f32 {
    2.0
}

#[derive(Debug, Deserialize)]
struct AnimData {
    name: String,
    prefix: String,
    #[serde(default)]
    offsets: [f32; 2],
    #[serde(default, rename = "frameRate")]
    fps: Option<f32>,
    #[serde(default)]
    looped: bool,
    #[serde(default, rename = "frameIndices")]
    indices: Vec<u32>,
}

fn read_json<T: DeserializeOwned>(kind: &str, id: &str) -> Option<T> {
    let rel = format!("data/dialogue/{kind}/{id}.json");
    let path = safe_name(id).then(|| assets::find_asset(&rel)).flatten()?;
    let small = std::fs::metadata(&path).ok()?.len() <= MAX_JSON;
    let text = small.then(|| std::fs::read_to_string(&path).ok()).flatten()?;
    let text = crate::dialogue_lang::localize(&rel, &path, &text);
    crate::json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| eprintln!("[dialogo] {}: {e}", path.display())).ok()
}

/// Um arquivo dos assets, também dentro das bibliotecas das semanas (`week6/images/...`), onde o jogo guarda os do Senpai.
pub(crate) fn find(rel: &str) -> Option<PathBuf> {
    assets::find_asset(rel).or_else(|| (1..=7).map(|n| format!("week{n}")).chain(["weekend1".to_owned()]).find_map(|w| assets::find_asset(&format!("{w}/{rel}"))))
}

/// `#RRGGBB` ou `#AARRGGBB` (como o `FlxColor`) para RGBA.
fn color(text: &str) -> Option<u32> {
    let hex = text.trim().trim_start_matches('#').trim_start_matches("0x");
    let n = u32::from_str_radix(hex, 16).ok()?;
    match hex.len() {
        6 => Some(n << 8 | 0xFF),
        8 => Some(n.rotate_left(8)),
        _ => None,
    }
}

/// `color` com a opacidade multiplicada.
fn faded(color: u32, alpha: f32) -> u32 {
    let a = (color & 0xFF) as f32 * alpha.clamp(0.0, 1.0);
    (color & 0xFFFF_FF00) | a.round() as u32
}

/// Em degraus, como os escurecimentos do V-Slice.
fn stepped(k: f32, steps: f32) -> f32 {
    (k.clamp(0.0, 1.0) * steps).floor() / steps
}

// ------------------------------------------------------------------------------------------------ figuras

struct Figure {
    id: String,
    sprite: Sprite2D,
    /// Canto superior esquerdo, sem o deslocamento da animação.
    pos: Vec2,
    scale: f32,
    flip_x: bool,
    offsets: Vec<(String, Vec2)>,
    text: Option<TextData>,
}

impl Figure {
    /// `sheets` guarda as folhas já abertas: várias figuras dividem a mesma.
    fn load(store: &mut dyn TextureStore, sheets: &mut Vec<(String, Tex)>, kind: &str, id: &str) -> Option<Self> {
        let data: FigureData = read_json(kind, id)?;
        // `shared:dialogue/x`: a biblioteca já está nas pastas de busca.
        let name = data.asset.rsplit(':').next().unwrap_or_default();
        let (png, xml) = (find(&format!("images/{name}.png")), find(&format!("images/{name}.xml")));
        let (Some(png), Some(xml)) = (png, xml) else {
            eprintln!("[dialogo] {kind}/{id}: folha `{name}` não encontrada");
            return None;
        };
        let atlas = SparrowAtlas::from_file(&xml).map_err(|e| eprintln!("[dialogo] {}: {e}", xml.display())).ok()?;
        let tex = match sheets.iter().find(|(n, _)| n == name) {
            Some((_, t)) => *t,
            None => {
                let t = load_tex_filter(store, &png, pixel_filter(data.pixel)).map_err(|e| eprintln!("[dialogo] {}: {e}", png.display())).ok()?;
                sheets.push((name.to_owned(), t));
                t
            }
        };
        let size = atlas.frame_clamped(0)?.logical_size();
        let mut sprite = Sprite2D::new(atlas, tex);
        let mut offsets = Vec::new();
        for a in &data.animations {
            let fps = a.fps.filter(|f| f.is_finite() && *f > 0.0).unwrap_or(24.0);
            let ok = if a.indices.is_empty() { sprite.add_by_prefix(&a.name, &a.prefix, fps, a.looped) } else { sprite.add_by_indices(&a.name, &a.prefix, &a.indices, fps, a.looped) };
            if ok {
                offsets.push((a.name.clone(), a.offsets.into()));
            }
        }
        // O original centraliza quem fala pelo tamanho da folha sem escala, e a caixa quando ela ainda está vazia.
        let center = if kind == "speakers" { (vec2(W, H) - size) / 2.0 } else { vec2(W, H) / 2.0 };
        let scale = if data.scale.is_finite() && data.scale > 0.0 { data.scale } else { 1.0 };
        Some(Self { id: id.to_owned(), sprite, pos: center + Vec2::from(data.offsets), scale, flip_x: data.flip_x, offsets, text: data.text })
    }

    fn has(&self, anim: &str) -> bool {
        self.sprite.player.has(anim)
    }

    /// Toca `anim`; sem ela, a mesma sem cada `-sufixo` e, por fim, `idle`.
    fn play(&mut self, anim: &str, again: bool) {
        let mut name = anim;
        while !self.has(name) {
            name = match name.rsplit_once('-') {
                Some((base, _)) => base,
                None if name != "idle" => "idle",
                None => return,
            };
        }
        self.sprite.play(name, again);
    }

    fn corner(&self) -> Vec2 {
        let now = self.sprite.player.current().unwrap_or_default();
        self.pos + self.offsets.iter().find(|(n, _)| n == now).map_or(Vec2::ZERO, |(_, o)| *o)
    }

    fn draw(&self, out: &mut RenderList, alpha: f32) {
        self.sprite.draw_ex(out, self.corner(), self.scale, faded(0xFFFF_FFFF, alpha), self.flip_x);
    }
}

// ------------------------------------------------------------------------------------------------ sons

type Play<'a> = &'a mut dyn FnMut(StaticSoundData) -> Option<StaticSoundHandle>;

/// O que o `.hxc` da conversa diz dos sons: `[(quem fala, som da letra, volume)]`, com quem fala vazio valendo para os outros,
/// e o som de passar a frase.
#[derive(Debug, Clone, Default, PartialEq)]
struct Voices {
    letters: Vec<(String, String, f32)>,
    next: Option<(String, f32)>,
}

impl Voices {
    fn parse(s: &Script) -> Self {
        let path_of = |expr: &str| calls(expr, "Paths.sound").first().and_then(|a| Some(quoted(a.first()?)?.0.to_owned()));
        let volume = |a: Option<&&str>| a.and_then(|v| v.parse::<f32>().ok()).filter(|v| (0.0..=1.0).contains(v)).unwrap_or(1.0);
        // `som = FunkinSound.load(Paths.sound('x'), 0.6)`
        let sound = |body: &str, var: &str| -> Option<(String, f32)> {
            let value = s.value(body, var)?;
            let args = calls(value, "FunkinSound.load").into_iter().next()?;
            Some((path_of(args.first()?)?, volume(args.get(1))))
        };
        let next = s.body("onDialogueLine").and_then(|b| {
            let args = calls(b, "FunkinSound.playOnce").into_iter().next()?;
            Some((path_of(args.first()?)?, volume(args.get(1))))
        });
        let mut letters = Vec::new();
        for (_, body) in s.functions() {
            let Some((_, list)) = body.split_once("textDisplay.sounds = [") else { continue };
            let var = list.split(']').next().unwrap_or("").trim();
            if let Some((p, v)) = sound(body, var) {
                letters.push((String::new(), p, v));
                continue;
            }
            // Escolhido por quem fala: `(id == "a") ? x : y` ou `switch (id) { case "a", "b": x; default: y; }`.
            let choice = body.find(&format!("var {var}")).map_or("", |i| &body[i..]);
            let first = choice.split(';').next().unwrap_or("");
            if let Some((cond, sides)) = first.split_once('?') {
                let (a, b) = sides.split_once(':').unwrap_or((sides, ""));
                let who = cond.split_once("==").and_then(|(_, w)| quoted(w.trim_start())).map(|(w, _)| w.to_owned());
                letters.extend(who.zip(sound(body, a.trim())).map(|(w, (p, v))| (w, p, v)));
                letters.extend(sound(body, b.trim()).map(|(p, v)| (String::new(), p, v)));
            } else if let Some((_, cases)) = first.contains("switch").then(|| choice.split_once('{')).flatten() {
                for case in cases.split('}').next().unwrap_or("").split(';') {
                    let Some((who, var)) = case.rsplit_once(':') else { continue };
                    let Some((p, v)) = sound(body, var.trim()) else { continue };
                    match who.trim().strip_prefix("case") {
                        Some(names) => letters.extend(names.split(',').filter_map(|n| quoted(n.trim())).map(|(n, _)| (n.to_owned(), p.clone(), v))),
                        None => letters.push((String::new(), p, v)),
                    }
                }
            }
        }
        // Os que valem para todos ficam no fim.
        letters.sort_by_key(|(w, ..)| w.is_empty());
        Self { letters, next }
    }
}

fn load_sound(name: &str, volume: f32) -> Option<StaticSoundData> {
    let path = find(&format!("sounds/{name}.ogg"))?;
    decode_tolerant(&path).map_err(|e| eprintln!("[dialogo] {}: {e}", path.display())).ok().map(|d| d.volume(linear_to_db(volume)))
}

fn decode_later(path: &Path) -> Receiver<Option<StaticSoundData>> {
    let (tx, rx) = channel();
    let path = path.to_path_buf();
    std::thread::spawn(move || {
        let _ = tx.send(decode_tolerant(&path).map_err(|e| eprintln!("[dialogo] {}: {e}", path.display())).ok());
    });
    rx
}

fn fade_to(h: &mut StaticSoundHandle, volume: f32, secs: f32) {
    h.set_volume(linear_to_db(volume), kira::Tween { duration: Duration::from_secs_f32(secs.clamp(0.0, 30.0)), ..Default::default() });
}

// ------------------------------------------------------------------------------------------------ em cena

#[derive(Debug, Clone, Copy, PartialEq)]
enum Phase {
    /// No escuro, antes da primeira frase.
    Opening(f32),
    Typing,
    Waiting,
    /// Tudo some: segundos que já passaram.
    Leaving(f32),
}

/// Uma conversa aberta.
struct Talk {
    data: ConversationData,
    speakers: Vec<Figure>,
    boxes: Vec<Figure>,
    sheets: Vec<(String, Tex)>,
    /// Sons das letras, por quem fala.
    letters: Vec<(String, StaticSoundData)>,
    next_sound: Option<StaticSoundData>,
    click_sound: Option<StaticSoundData>,
    music: Option<Receiver<Option<StaticSoundData>>>,
    playing: Option<StaticSoundHandle>,
    letter: Option<StaticSoundHandle>,
    phase: Phase,
    /// Segundos desde que a conversa apareceu.
    age: f32,
    entry: usize,
    line: usize,
    speaker: Option<usize>,
    bubble: Option<usize>,
    text: String,
    /// Letras já escritas e o tempo até a próxima.
    shown: usize,
    timer: f32,
    /// `text` quebrado em linhas, e o tamanho da letra.
    layout: (String, Vec<String>, f32),
}

impl Drop for Talk {
    fn drop(&mut self) {
        for h in [&mut self.playing, &mut self.letter].into_iter().flatten() {
            h.stop(kira::Tween { duration: Duration::from_millis(80), ..Default::default() });
        }
    }
}

impl Talk {
    fn load(store: &mut dyn TextureStore, cue: &Cue, wait: f32) -> Option<Self> {
        crate::dialogue_lang::refresh();
        let data: ConversationData = read_json("conversations", &cue.id)?;
        if data.dialogue.is_empty() {
            return None;
        }
        let (mut speakers, mut boxes, mut sheets) = (Vec::new(), Vec::new(), Vec::new());
        for (kind, list) in [("speakers", &mut speakers), ("boxes", &mut boxes)] {
            let mut ids: Vec<&str> = data.dialogue.iter().map(|e| if kind == "speakers" { e.speaker.as_str() } else { e.box_id.as_str() }).filter(|i| !i.is_empty()).collect();
            ids.sort_unstable();
            ids.dedup();
            list.extend(ids.into_iter().filter_map(|id| Figure::load(store, &mut sheets, kind, id)));
        }
        if boxes.is_empty() {
            // Sem caixa não há o que ler.
            sheets.iter().for_each(|(_, t)| store.release(t.id));
            return None;
        }
        let voices = dialogue_script(&cue.id).map(|t| Voices::parse(&Script::parse(&t))).unwrap_or_default();
        let mut letters: Vec<_> = voices.letters.into_iter().filter_map(|(w, n, v)| Some((w, load_sound(&n, v)?))).collect();
        if !letters.iter().any(|(w, _)| w.is_empty()) {
            letters.extend(load_sound("pixelText", 0.6).map(|s| (String::new(), s)));
        }
        let music = data.music.as_ref().filter(|m| !m.asset.is_empty()).and_then(|m| {
            let path = assets::find_music(&m.asset).or_else(|| find(&format!("music/{0}/{0}.ogg", m.asset))).or_else(|| find(&format!("music/{}.ogg", m.asset)));
            if path.is_none() {
                eprintln!("[dialogo] música `{}` não encontrada", m.asset);
            }
            path.map(|p| decode_later(&p))
        });
        let clicks = boxes.iter().any(|b: &Figure| b.has("click"));
        Some(Self {
            speakers,
            boxes,
            sheets,
            letters,
            next_sound: voices.next.and_then(|(n, v)| load_sound(&n, v)),
            click_sound: clicks.then(|| load_sound("textboxClick", 0.6)).flatten(),
            music,
            playing: None,
            letter: None,
            phase: Phase::Opening(wait),
            age: 0.0,
            entry: 0,
            line: 0,
            speaker: None,
            bubble: None,
            text: String::new(),
            shown: 0,
            timer: 0.0,
            layout: Default::default(),
            data,
        })
    }

    /// Abre a fala atual: quem fala, a caixa e a primeira frase.
    fn open_entry(&mut self) {
        let e = self.data.dialogue[self.entry].clone();
        self.speaker = self.speakers.iter().position(|f| f.id == e.speaker).or(self.speaker.filter(|_| e.speaker.is_empty()));
        self.bubble = self.boxes.iter().position(|f| f.id == e.box_id).or(self.bubble);
        if let Some(i) = self.speaker.filter(|_| !e.speaker_anim.is_empty()) {
            self.speakers[i].play(&e.speaker_anim, false);
        }
        if let Some(i) = self.bubble.filter(|_| !e.box_anim.is_empty()) {
            self.boxes[i].play(&e.box_anim, false);
        }
        self.text.clear();
        self.write(e.text.first().map_or("", String::as_str));
    }

    /// Escreve `line` depois do que já está na caixa.
    fn write(&mut self, line: &str) {
        self.shown = self.text.chars().count();
        self.text.push_str(line);
        (self.timer, self.phase) = (0.0, Phase::Typing);
    }

    fn finish_line(&mut self) {
        (self.shown, self.phase) = (usize::MAX, Phase::Waiting);
        if let Some(b) = self.bubble.map(|i| &mut self.boxes[i]).filter(|b| b.has("sentenceEnd")) {
            b.play("sentenceEnd", true);
        }
    }

    /// Enter: completa a frase ou passa para a próxima.
    fn advance(&mut self, play: Play) {
        match self.phase {
            Phase::Opening(_) => {}
            Phase::Typing => self.finish_line(),
            Phase::Waiting => {
                let click = self.bubble.map(|i| &mut self.boxes[i]).filter(|b| b.has("click")).map(|b| b.play("click", true)).and(self.click_sound.clone());
                if let Some(s) = self.next_sound.clone().or(click) {
                    let _ = play(s);
                }
                self.line += 1;
                let lines = &self.data.dialogue[self.entry].text;
                if let Some(next) = lines.get(self.line).cloned() {
                    self.write(&next);
                } else if self.entry + 1 < self.data.dialogue.len() {
                    (self.entry, self.line) = (self.entry + 1, 0);
                    self.open_entry();
                } else {
                    self.leave();
                }
            }
            Phase::Leaving(_) => self.phase = Phase::Leaving(f32::MAX),
        }
    }

    fn leave_secs(&self) -> f32 {
        self.data.outro.as_ref().filter(|o| o.kind == "fade").map_or(0.0, |o| o.fade_time.clamp(0.0, 10.0))
    }

    fn leave(&mut self) {
        if matches!(self.phase, Phase::Leaving(_)) {
            return;
        }
        let secs = self.leave_secs();
        self.phase = Phase::Leaving(0.0);
        self.music = None;
        if let Some(h) = &mut self.playing {
            fade_to(h, 0.0, secs);
        }
        if let Some(b) = self.bubble.map(|i| &mut self.boxes[i]).filter(|b| b.has("exit")) {
            b.play("exit", true);
        }
    }

    /// `false` = acabou.
    fn update(&mut self, dt: f32, advance: bool, skip: bool, play: Play) -> bool {
        if skip {
            self.leave();
        } else if advance {
            self.advance(play);
        }
        for f in self.speakers.iter_mut().chain(&mut self.boxes) {
            f.sprite.update(dt);
            if f.sprite.player.is_finished() {
                match f.sprite.player.current() {
                    Some("sentenceEnd") => f.play("idle", true),
                    Some("click") if self.phase == Phase::Typing => f.play("speaking", true),
                    _ => {}
                }
            }
        }
        match &mut self.phase {
            Phase::Opening(left) => {
                *left -= dt;
                if *left <= 0.0 {
                    self.open_entry();
                }
                return true;
            }
            Phase::Typing => {
                self.timer += dt;
                let total = self.text.chars().count();
                let steps = (self.timer / LETTER) as usize;
                if steps > 0 {
                    self.timer -= steps as f32 * LETTER;
                    self.shown = (self.shown + steps).min(total);
                    let who = self.speaker.map_or("", |i| self.speakers[i].id.as_str());
                    if let Some((_, s)) = self.letters.iter().find(|(w, _)| w.eq_ignore_ascii_case(who) || w.is_empty()) {
                        // Uma letra corta o som da outra.
                        if let Some(old) = &mut self.letter {
                            old.stop(kira::Tween { duration: Duration::from_millis(5), ..Default::default() });
                        }
                        self.letter = play(s.clone());
                    }
                }
                if self.shown >= total {
                    self.finish_line();
                }
            }
            Phase::Waiting => {}
            Phase::Leaving(t) => {
                *t += dt;
                if *t >= self.leave_secs() {
                    return false;
                }
            }
        }
        self.age += dt;
        match self.music.as_ref().map(Receiver::try_recv) {
            Some(Err(TryRecvError::Empty)) | None => {}
            Some(done) => {
                self.music = None;
                let quiet = done.ok().flatten().map(|d| d.loop_region(..).volume(linear_to_db(0.0)));
                self.playing = quiet.and_then(&mut *play);
                if let Some(h) = &mut self.playing {
                    fade_to(h, 1.0, self.data.music.as_ref().map_or(0.0, |m| m.fade_time));
                }
            }
        }
        true
    }

    /// Quebra o texto na largura da caixa. Se não couber até o fim da tela, diminui a letra.
    fn wrap(&mut self, m: &dyn TextMetrics, t: &TextData, top: f32) {
        if self.layout.0 == self.text {
            return;
        }
        let mut size = t.size.clamp(8.0, 120.0);
        let mut lines;
        loop {
            lines = Vec::new();
            for paragraph in self.text.split('\n') {
                let mut line = String::new();
                for word in paragraph.split_inclusive(' ') {
                    if !line.is_empty() && m.measure(FontId::Vcr, size, &format!("{line}{}", word.trim_end())) > t.width {
                        lines.push(std::mem::take(&mut line));
                    }
                    line.push_str(word);
                }
                lines.push(line);
            }
            let bottom = top + lines.len() as f32 * size * LINE;
            if bottom <= H - 8.0 || size < 14.0 {
                break;
            }
            size *= 0.92;
        }
        self.layout = (self.text.clone(), lines, size);
    }

    fn render(&mut self, out: &mut RenderList, m: &dyn TextMetrics) {
        let alpha = match self.phase {
            Phase::Opening(_) => return,
            Phase::Leaving(t) => 1.0 - stepped(t / self.leave_secs().max(0.001), 8.0),
            _ => 1.0,
        };
        if let Some(b) = &self.data.backdrop
            && let Some(c) = color(&b.color)
        {
            let k = if b.fade_time > 0.0 { stepped(self.age / b.fade_time, 10.0) } else { 1.0 };
            out.rect(0.0, 0.0, W, H, faded(c, alpha * k));
        }
        if let Some(i) = self.speaker {
            self.speakers[i].draw(out, alpha);
        }
        let Some(i) = self.bubble else { return };
        self.boxes[i].draw(out, alpha);
        let Some(t) = self.boxes[i].text.clone() else { return };
        // A caixa que se fecha não leva o texto junto.
        if matches!(self.phase, Phase::Leaving(_)) && self.boxes[i].has("exit") {
            return;
        }
        let at = self.boxes[i].corner() + Vec2::from(t.offsets);
        self.wrap(m, &t, at.y);
        let (_, lines, size) = &self.layout;
        let ink = faded(color(&t.color).unwrap_or(0x0000_00FF), alpha);
        let shadow = color(&t.shadow).filter(|c| c & 0xFF > 0 && t.shadow_width > 0.0);
        let mut left = self.shown;
        for (n, line) in lines.iter().enumerate() {
            let chars = line.chars().count();
            let end = line.char_indices().nth(left).map_or(line.len(), |(b, _)| b);
            let y = at.y + size * (0.8 + n as f32 * LINE);
            if let Some(c) = shadow {
                out.text(FontId::Vcr, &line[..end], at.x + t.shadow_width, y + t.shadow_width, *size, faded(c, alpha), Align::Left);
            }
            out.text(FontId::Vcr, &line[..end], at.x, y, *size, ink, Align::Left);
            left = left.saturating_sub(chars);
            if left == 0 {
                break;
            }
        }
    }
}

/// Altura de uma linha, em tamanhos de letra.
const LINE: f32 = 1.08;

/// A tela de diálogo: o que falta abrir, a conversa e o escuro em volta.
#[derive(Default)]
pub struct DialogueScreen {
    cue: Option<Cue>,
    talk: Option<Talk>,
    /// Depois da música: sobre o preto.
    after: bool,
    time: f32,
}

impl DialogueScreen {
    /// Marca a conversa; as imagens abrem no próximo [`sync`](Self::sync).
    pub fn start(&mut self, cue: Cue, after: bool) {
        *self = Self { cue: Some(cue), talk: None, after, time: 0.0 };
    }

    pub fn is_playing(&self) -> bool {
        self.cue.is_some()
    }

    /// As imagens abriram? (Uma conversa que falta acaba sem nunca abrir.)
    pub fn is_open(&self) -> bool {
        self.talk.is_some()
    }

    /// Larga a conversa no meio. As texturas saem no próximo [`release`](Self::release).
    pub fn cancel(&mut self) {
        self.cue = None;
    }

    /// Uma vez por frame, fora do desenho: abre as imagens da conversa marcada. Sem ela, a tela acaba.
    pub fn sync(&mut self, store: &mut dyn TextureStore) {
        let Some(cue) = self.cue.as_ref().filter(|_| self.talk.is_none()) else { return };
        let wait = if self.after { OUTRO_WAIT } else if cue.opening { OPENING[0] + OPENING[1] } else { 0.0 };
        match Talk::load(store, cue, wait) {
            Some(t) => (self.talk, self.time) = (Some(t), 0.0),
            None => {
                eprintln!("[dialogo] conversa `{}` pulada", cue.id);
                self.cue = None;
            }
        }
    }

    /// `false` = acabou neste quadro. As texturas saem em [`release`](Self::release).
    pub fn update(&mut self, dt: f32, advance: bool, skip: bool, play: Play) -> bool {
        // O primeiro quadro depois de abrir as imagens vem com o tempo que isso levou.
        let dt = dt.min(0.1);
        if let Some(t) = &mut self.talk {
            self.time += dt;
            if !t.update(dt, advance, skip, play) {
                self.cue = None;
            }
        }
        self.is_playing()
    }

    /// Devolve as texturas de uma conversa que acabou, ou de todas com `all`.
    pub fn release(&mut self, store: &mut dyn TextureStore, all: bool) {
        if all || self.cue.is_none() {
            for (_, t) in self.talk.take().iter_mut().flat_map(|t| t.sheets.drain(..)) {
                store.release(t.id);
            }
            self.cue = None;
        }
    }

    pub fn hides_hud(&self) -> bool {
        self.cue.as_ref().is_some_and(|c| c.hides_hud)
    }

    /// Por cima da cena (ou do preto, depois da música).
    pub fn render(&mut self, out: &mut RenderList, m: &dyn TextMetrics) {
        if self.after {
            out.rect(0.0, 0.0, W, H, 0x0000_00FF);
        } else if self.cue.as_ref().is_some_and(|c| c.opening) {
            let k = if self.talk.is_none() { 0.0 } else { stepped((self.time - OPENING[0]) / OPENING[1], 8.0) };
            if k < 1.0 {
                out.rect(0.0, 0.0, W, H, faded(0x0000_00FF, 1.0 - k));
            }
        }
        let Some(t) = &mut self.talk else { return };
        t.render(out, m);
        let alpha = (HINT_SECS - t.age).clamp(0.0, 1.0) * 0.8;
        if alpha > 0.0 && !matches!(t.phase, Phase::Opening(_)) {
            let c = macroquad::prelude::Color::new(1.0, 1.0, 1.0, alpha);
            crate::menu::text_outlined(out, "Enter: continuar | R: pular", W - 24.0, 32.0, 24.0, c, 1.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cues(script: &str, story: bool) -> SongDialogues {
        SongDialogues::parse(&Script::parse(script), story)
    }

    #[test]
    fn finds_the_conversations_of_a_song_script() {
        let s = r#"class A extends Song {
            function onCountdownStart(e) { if (!PlayStatePlaylist.isStoryMode) done = true; if (!done) { e.cancel(); open(); } }
            function open() { game.camHUD.alpha = 0; black = new FunkinSprite(0, 0).makeSolidColor(9, 9, 0xFF000000); FlxTween.num(0, 1, 2, {onComplete: function(_) { talk(); }}); }
            function talk() { var tail:String = isSpanish() ? "-es" : "-en"; PlayState.instance.startConversation('song' + tail); }
            function onSongEnd(e) { e.cancel(); finish(); }
            function finish() { var tail = es ? "-es" : "-en"; PlayState.instance.startConversation("songend" + tail); }
        }"#;
        let d = cues(s, true);
        assert_eq!(d.intro, Some(Cue { id: "song-en".into(), opening: true, hides_hud: true }));
        assert_eq!(d.outro, Some(Cue { id: "songend-en".into(), opening: false, hides_hud: false }));
        assert_eq!(cues(s, false), SongDialogues::default(), "só no Story");
        // Sem perguntar pelo Story, vale sempre; a versão censurada não é a de fábrica.
        let s = "function go() { var target = 'roses-x'; if (!Preferences.naughtyness) target += \"-censored\"; PlayState.instance.startConversation(target); }";
        assert_eq!(cues(s, false).intro.map(|c| (c.id, c.opening)), Some(("roses-x".into(), false)));
        assert_eq!(cues("function go() { startConversation(pick()); }", true), SongDialogues::default());
    }

    #[test]
    fn finds_the_sounds_of_a_conversation_script() {
        let head = "function onCreate(e) { a = FunkinSound.load(Paths.sound('low'), 0.6); b = FunkinSound.load(Paths.sound('high')); }\n\
                    function onDialogueLine(e) { FunkinSound.playOnce(Paths.sound(\"tick\"), 0.5); }\n";
        let voices = |s: &str| Voices::parse(&Script::parse(&format!("{head}{s}")));
        let row = |w: &str, n: &str, v: f32| (w.to_owned(), n.to_owned(), v);
        let one = voices("function v() { currentDialogueBox.textDisplay.sounds = [a]; }");
        assert_eq!(one, Voices { letters: vec![row("", "low", 0.6)], next: Some(("tick".into(), 0.5)) });
        let pick = voices("function v() { var t:FunkinSound = (id == \"ago\") ? a : b; box.textDisplay.sounds = [t]; }");
        assert_eq!(pick.letters, [row("ago", "low", 0.6), row("", "high", 1.0)]);
        let cases = voices("function v() { var t:FunkinSound = switch (id) { case \"x\", \"y\": a; default: b; }; box.textDisplay.sounds = [t]; }");
        assert_eq!(cases.letters, [row("x", "low", 0.6), row("y", "low", 0.6), row("", "high", 1.0)]);
        assert_eq!(voices("function v() { box.textDisplay.sounds = [odd]; }").letters, []);
    }

    #[test]
    fn colors_and_steps() {
        assert_eq!((color("#141414"), color("#BFB3DFD8"), color("#12"), color("azul")), (Some(0x1414_14FF), Some(0xB3DF_D8BF), None, None));
        assert_eq!((faded(0x1122_33FF, 0.5), faded(0x1122_3380, 0.0)), (0x1122_3380, 0x1122_3300));
        assert_eq!((stepped(0.13, 8.0), stepped(-1.0, 8.0), stepped(3.0, 8.0)), (0.125, 0.0, 1.0));
    }
}
