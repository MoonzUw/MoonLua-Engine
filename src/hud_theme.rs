//! O HUD de um mod, descrito em `data/hud.json` (do mod ou do overlay dele): moldura da barra de vida, linha de pontos,
//! temporizador, setas e borda da tela. Sem o arquivo, ou sem a arte que ele pede, vale o HUD da engine.
//!
//! ```json
//! {"themes": {"mario": {"bar": "healthBarNEW", "color": "F42626", "timer": {"image": "timeBar"}, "strums": "Mario_NOTE_assets"}},
//!  "default": "mario", "byStage": {"piracy": "", "allfinal": "mario-final"}}
//! ```
//!
//! O que muda de lado com a opção Downscroll continua mudando: o tema só diz o desenho.

use crate::chart::Chart;
use crate::encounter::Asset;
use crate::gfx::{Align, Blend, FontId, RenderList, SpriteParams, Tex, TexId, TextMetrics, TextureStore};
use crate::render::{Layout, VIRTUAL_H, VIRTUAL_W};
use crate::rhythm::{Stats, MAX_HEALTH};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

/// Arquivo do mod (`data/hud.json`), só o nome.
pub const FILE: &str = "hud.json";

/// Da Psych do Mario's Madness: abaixo de cada fração, a nota.
const RANKS: [(f64, &str); 9] = [(0.2, "F"), (0.4, "E"), (0.5, "D"), (0.6, "C"), (0.69, "B"), (0.7, "A"), (0.8, "A+"), (0.9, "S"), (1.0, "S+")];
const PERFECT: &str = "SS+";
const TEXT_SIZE: f32 = 20.0;
const TIME_SIZE: f32 = 22.0;
/// Meio e largura do temporizador, como na Psych (`STRUM_X + 640 - 248`, 400 de largura).
const TIME_X: f32 = 634.0;
const BLACK: u32 = 0x0000_00FF;

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Timer {
    /// Moldura da barra do tempo. Vazia = só os números.
    pub image: String,
    /// `RRGGBB`. Vazia = a do tema.
    pub color: String,
    /// Palavra em cima dos números.
    pub label: String,
    /// Só os segundos, sem os minutos.
    pub seconds: bool,
}

impl Default for Timer {
    fn default() -> Self {
        Self { image: String::new(), color: String::new(), label: String::new(), seconds: false }
    }
}

/// Faixas pretas com os cantos de dentro arredondados.
#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Border {
    /// Largura das faixas dos lados e altura das de cima e de baixo.
    pub inset: [f32; 2],
    pub radius: f32,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Theme {
    /// Moldura da barra de vida, no meio da tela.
    pub bar: String,
    /// Textos e barra do tempo, `RRGGBB`.
    pub color: String,
    pub timer: Option<Timer>,
    pub strums: Strums,
    pub border: Option<Border>,
    /// Arquivo em `fonts/` do mod. Sem ele, a fonte da engine.
    pub font: String,
    /// Fundo escuro atrás da linha de pontos e do relógio, 0..=1.
    pub shade: Option<f32>,
    /// Tamanho do HUD inteiro, setas incluídas (a `camHUD.zoom` do mod). Sem isto, 1.
    pub zoom: Option<f32>,
    /// Textos soltos, no lugar da barra e da linha de pontos de sempre: para os HUDs que não são os da Psych.
    pub texts: Vec<Label>,
}

/// As setas do tema.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum Strums {
    /// Folha com XML (`NOTE_assets` da Psych). Vazia = as comuns.
    Sheet(String),
    /// Grade sem XML, em pixel art (`pixelUI/...` da Psych).
    Grid {
        grid: String,
        scale: f32,
        #[serde(default)]
        tail: Option<[f32; 2]>,
        /// Imagem dos rabos, quando ela não se chama `<grid>ENDS`.
        #[serde(default)]
        tails: Option<String>,
    },
}

impl Default for Strums {
    fn default() -> Self {
        Self::Sheet(String::new())
    }
}

/// Um texto do HUD. `{score}`, `{misses}`, `{combo}`, `{rank}`, `{rating}` (o último julgamento), `{health}` (0 a 200), `{rings}`,
/// `{time}`; `{score:6}` completa com zeros.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Label {
    pub text: String,
    /// Ponto de referência e linha de base, em 1280×720.
    pub at: [f32; 2],
    /// Com as setas embaixo. Sem isto, não muda de lado.
    pub down: Option<[f32; 2]>,
    pub size: f32,
    /// `left`, `center` ou `right`.
    pub align: String,
    pub color: String,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct HudFile {
    pub themes: BTreeMap<String, Theme>,
    pub default: String,
    /// `{cenário: tema}`. Vazio = o HUD da engine.
    pub by_stage: BTreeMap<String, String>,
    pub clock: Option<ClockFile>,
}

/// O evento que devolve o tempo escondido, e as músicas que o escondem.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct ClockFile {
    pub event: String,
    pub songs: BTreeMap<String, Hidden>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Hidden {
    /// Segundos que o relógio esconde.
    pub hide: f64,
    pub smooth: bool,
    pub shake: bool,
}

impl HudFile {
    pub fn parse(text: &str) -> Option<Self> {
        serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| eprintln!("[hud] WARN: data/{FILE} ignorado: {e}")).ok()
    }

    pub fn of_mod(root: &Path) -> Self {
        crate::mods::data_file(root, &format!("data/{FILE}")).and_then(|p| Self::parse(&std::fs::read_to_string(p).ok()?)).unwrap_or_default()
    }

    /// O relógio que mente da música do chart: precisa do tempo escondido e do evento que o devolve.
    pub fn trick(&self, chart: &Chart) -> Option<Trick> {
        /// O que a Psych usa quando o evento não diz a duração.
        const DEFAULT_S: f64 = 3.0;
        let clock = self.clock.as_ref()?;
        let hidden = clock.songs.get(chart.files.song.as_deref()?).filter(|h| h.hide.is_finite() && h.hide > 0.0)?;
        let e = chart.events.iter().find(|e| !clock.event.is_empty() && e.kind == clock.event)?;
        let (seconds, _) = crate::lua_runtime::event_values(e);
        let seconds = seconds.trim().parse().ok().filter(|s: &f64| s.is_finite() && *s >= 0.0).unwrap_or(DEFAULT_S);
        Some(Trick { hide_s: hidden.hide, at_ms: e.time_ms, seconds, smooth: hidden.smooth, shake: hidden.shake })
    }

    /// O evento do relógio, se a música do chart está na lista: `hide: 0` = nela ele não faz nada, nem no mod.
    pub fn clock_event(&self, chart: &Chart) -> Option<&str> {
        let clock = self.clock.as_ref()?;
        clock.songs.contains_key(chart.files.song.as_deref()?).then_some(clock.event.as_str())
    }

    /// O tema de `stage`. Um nome que não existe é um `WARN` e o HUD da engine.
    pub fn pick(&self, stage: &str) -> Option<&Theme> {
        let name = self.by_stage.get(stage).unwrap_or(&self.default);
        if name.is_empty() {
            return None;
        }
        let found = self.themes.get(name);
        if found.is_none() {
            crate::song::warn_once(format!("[hud] WARN cenário=\"{stage}\": o tema `{name}` não existe em data/{FILE}; vale o HUD da engine"));
        }
        found
    }
}

fn rgb(s: &str) -> Option<u32> {
    let s = s.trim().trim_start_matches('#');
    (s.len() == 6).then(|| u32::from_str_radix(s, 16).ok()).flatten().map(|c| c << 8 | 0xFF)
}

/// Põe `fonts/<name>` do mod na vaga `slot`. `false` = vale a fonte da engine; se o mod pediu uma, com aviso.
pub fn load_font(store: &mut dyn TextureStore, root: &Path, name: &str, slot: u8) -> bool {
    if name.is_empty() {
        return false;
    }
    let safe = !name.contains("..") && !name.starts_with('/');
    let found = crate::mods::data_file(root, &format!("fonts/{name}")).filter(|_| safe);
    let ok = found.is_some_and(|p| store.load_font(slot, Some(&p)));
    if !ok {
        crate::song::warn_once(format!("[hud] WARN falta=\"fonts/{name}\" ação=\"fonte da engine\""));
    }
    ok
}

/// Um tema com a arte na placa.
#[derive(Debug, Clone, PartialEq)]
pub struct HudTheme {
    /// `None` = só textos.
    bar: Option<Tex>,
    color: u32,
    timer: Option<LoadedTimer>,
    border: Option<Border>,
    font: FontId,
    shade: f32,
    pub zoom: f32,
    texts: Vec<(Label, u32, Align)>,
}

#[derive(Debug, Clone, PartialEq)]
struct LoadedTimer {
    frame: Option<Tex>,
    color: u32,
    label: String,
    seconds: bool,
}

impl HudTheme {
    /// `None` = o HUD da engine: falta a moldura da vida.
    pub fn load(store: &mut dyn TextureStore, theme: &Theme, root: &Path, has: &dyn Fn(Asset) -> bool) -> Option<Self> {
        // Um tema que só troca as setas fica com o HUD da engine, e não há o que avisar.
        if theme.bar.is_empty() && theme.texts.is_empty() && theme.strums != Strums::default() {
            return None;
        }
        let mut image = |name: &str, action: &str| {
            let found = Some(name).filter(|n| !n.is_empty() && has(Asset::Image(n))).and_then(|n| crate::stage::find_layer_image(n, None));
            let tex = found.and_then(|p| store.load_image(&p, crate::gfx::Filter::Linear).map_err(|e| eprintln!("[hud] {e}")).ok());
            if tex.is_none() {
                crate::song::warn_once(format!("[hud] WARN falta=\"imagem {name}\" ação=\"{action}\""));
            }
            tex
        };
        // Sem moldura pedida, valem os textos; com ela pedida e ausente, o HUD da engine.
        let bar = if theme.bar.is_empty() && !theme.texts.is_empty() { None } else { Some(image(&theme.bar, "HUD da engine")?) };
        let color = rgb(&theme.color).unwrap_or(0xFFFF_FFFF);
        let timer = theme.timer.as_ref().map(|t| LoadedTimer {
            frame: if t.image.is_empty() { None } else { image(&t.image, "só os números") },
            color: rgb(&t.color).unwrap_or(color),
            label: t.label.clone(),
            seconds: t.seconds,
        });
        let sane = |b: &Border| b.inset.iter().chain([&b.radius]).all(|v| (0.0..=200.0).contains(v));
        let texts = theme.texts.iter().take(16).filter(|l| l.at.iter().chain(l.down.iter().flatten()).all(|v| v.is_finite())).map(|l| {
            let align = match l.align.as_str() {
                "center" => Align::Center,
                "right" => Align::Right,
                _ => Align::Left,
            };
            (Label { size: if l.size > 0.0 { l.size.min(300.0) } else { TEXT_SIZE }, ..l.clone() }, rgb(&l.color).unwrap_or(color), align)
        });
        let font = if load_font(store, root, &theme.font, 0) { FontId::Mod(0) } else { FontId::Vcr };
        Some(Self { bar, color, timer, border: theme.border.filter(sane), font, shade: theme.shade.unwrap_or(0.65).clamp(0.0, 1.0), zoom: theme.zoom.unwrap_or(1.0).clamp(0.3, 2.0), texts: texts.collect() })
    }

    pub fn has_clock(&self) -> bool {
        self.timer.is_some() || self.texts.iter().any(|t| t.0.text.contains("{time}"))
    }

    pub fn release(&mut self, store: &mut dyn TextureStore) {
        if let Some(b) = self.bar.take() {
            store.release(b.id);
        }
        if let Some(t) = self.timer.as_mut().and_then(|t| t.frame.take()) {
            store.release(t.id);
        }
    }
}

/// O que o relógio mostra: quanto da música passou (0..=1), o que falta em segundos e quanto a barra treme, em pixels.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Clock {
    pub done: f32,
    pub left_s: u32,
    pub shake: [f32; 2],
}

/// Um relógio que mente: esconde os últimos `hide_s` segundos da música, até devolvê-los no meio dela.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Trick {
    pub hide_s: f64,
    pub at_ms: f64,
    pub seconds: f64,
    /// Devolve com `quadInOut` em vez de reto.
    pub smooth: bool,
    /// Treme enquanto devolve.
    pub shake: bool,
}

impl Clock {
    pub fn at(length_ms: f64, song_ms: f64, trick: Option<Trick>) -> Self {
        let now = song_ms.clamp(0.0, length_ms.max(0.0));
        let (hidden, shaking) = trick.map_or((0.0, false), |t| {
            let k = if t.seconds > 0.0 { ((song_ms - t.at_ms) / 1000.0 / t.seconds).clamp(0.0, 1.0) } else { f64::from(u8::from(song_ms >= t.at_ms)) };
            let eased = if t.smooth { f64::from(crate::scene::Ease::parse("quadInOut", "").apply(k as f32)) } else { k };
            (t.hide_s * (1.0 - eased), t.shake && k > 0.0 && k < 1.0)
        });
        let end = length_ms - hidden * 1000.0;
        // Vai e volta em 80 ms de um lado e 40 ms de cima para baixo.
        let wave = |period: f64, reach: f32| ((1.0 - ((song_ms / period).rem_euclid(2.0) - 1.0).abs()) as f32) * reach;
        Self {
            done: if end > 0.0 { (now / end).clamp(0.0, 1.0) as f32 } else { 1.0 },
            left_s: ((end - now) / 1000.0).floor().max(0.0) as u32,
            shake: if shaking { [wave(40.0, 12.0), wave(20.0, 6.0)] } else { [0.0; 2] },
        }
    }
}

/// O tema e o que muda a cada quadro nele.
#[derive(Debug, Clone, Copy)]
pub struct Themed<'a> {
    pub theme: &'a HudTheme,
    /// Cores da barra: do oponente e do jogador.
    pub colors: [u32; 2],
    pub clock: Clock,
    pub rings: u32,
    /// O último julgamento, enquanto ele está à vista.
    pub rating: Option<crate::rhythm::Judgement>,
}

/// A nota da linha de pontos. `None` = nada julgado ainda.
pub fn rank(accuracy: Option<f64>) -> &'static str {
    let Some(a) = accuracy else { return "?" };
    RANKS.iter().find(|r| a < r.0).map_or(PERFECT, |r| r.1)
}

/// Textos prontos, refeitos só quando mudam.
#[derive(Debug, Default)]
pub struct Lines {
    score_key: Option<(i64, u32, i64)>,
    score: String,
    score_w: f32,
    time_key: Option<(u32, bool)>,
    time: String,
    /// Montagem dos textos soltos: a capacidade fica de um quadro para o outro.
    scratch: String,
}

impl Lines {
    /// Troca as chaves de `text` pelos valores deste quadro.
    fn fill(&mut self, text: &str, stats: &Stats, frame: &Themed<'_>) -> &str {
        let out = &mut self.scratch;
        out.clear();
        let mut rest = text;
        while let Some((before, after)) = rest.split_once('{') {
            out.push_str(before);
            let Some((key, tail)) = after.split_once('}') else {
                rest = after;
                break;
            };
            let (key, width) = key.split_once(':').map_or((key, 0), |(k, w)| (k, w.parse::<usize>().unwrap_or(0).min(12)));
            let accuracy = (stats.total_judged() > 0).then(|| stats.accuracy() / 100.0);
            let _ = match key {
                "score" => write!(out, "{:0width$}", stats.score.max(0)),
                "misses" => write!(out, "{:0width$}", stats.misses),
                "combo" => write!(out, "{:0width$}", stats.combo),
                "rings" => write!(out, "{:0width$}", frame.rings),
                "health" => write!(out, "{:0width$}", (stats.health.clamp(0.0, MAX_HEALTH) / MAX_HEALTH * 200.0) as u32),
                "rank" => write!(out, "{}", rank(accuracy)),
                "rating" => write!(out, "{}", frame.rating.map_or("", |j| j.label())),
                "ratingCombo" if frame.rating.is_some() => write!(out, "{}", stats.combo),
                "time" => write!(out, "{}:{:02}", frame.clock.left_s / 60, frame.clock.left_s % 60),
                _ => Ok(()),
            };
            rest = tail;
        }
        out.push_str(rest);
        &self.scratch
    }

    fn write(&mut self, stats: &Stats, clock: Clock, seconds: bool, measure: &dyn Fn(&str) -> f32) {
        let accuracy = (stats.total_judged() > 0).then(|| stats.accuracy() / 100.0);
        let key = (stats.score, stats.misses, accuracy.map_or(-1, |a| (a * 10_000.0) as i64));
        if self.score_key != Some(key) {
            self.score_key = Some(key);
            self.score.clear();
            self.score.reserve(96);
            let _ = write!(self.score, "SCORE: {}      MISSES: {}      RATING: {}", stats.score, stats.misses, rank(accuracy));
            if let Some(a) = accuracy {
                let _ = write!(self.score, " ({}%)", (a * 100.0).floor());
            }
            self.score_w = measure(&self.score);
        }
        if self.time_key != Some((clock.left_s, seconds)) {
            self.time_key = Some((clock.left_s, seconds));
            self.time.clear();
            let _ = if seconds { write!(self.time, "{}", clock.left_s) } else { write!(self.time, "{}:{:02}", clock.left_s / 60, clock.left_s % 60) };
        }
    }
}

/// Contorno preto de 2 px: segura a leitura mesmo num fundo claro.
fn outlined(out: &mut RenderList, font: FontId, text: &str, x: f32, y: f32, size: f32, color: u32, align: Align) {
    for (dx, dy) in [(-2.0, 0.0), (2.0, 0.0), (0.0, -2.0), (0.0, 2.0), (-1.5, -1.5), (1.5, 1.5), (-1.5, 1.5), (1.5, -1.5)] {
        out.text(font, text, x + dx, y + dy, size, BLACK, align);
    }
    out.text(font, text, x, y, size, color, align);
}

/// Fundo escuro de `w` por `h` que some nas pontas: escurece o cenário, qualquer que seja, sem parecer uma caixa.
fn shade(out: &mut RenderList, x: f32, y: f32, w: f32, h: f32, strength: f32) {
    let dark = (strength * 255.0) as u32;
    if dark == 0 || w <= 0.0 {
        return;
    }
    const FADE: f32 = 40.0;
    out.rect(x, y, w, h, dark);
    let mut side = |a: f32, b: f32, color: [u32; 4]| out.quad(TexId::WHITE, [[a, y], [b, y], [b, y + h], [a, y + h]], [[0.0; 2]; 4], color, Blend::Alpha);
    side(x - FADE, x, [0, dark, dark, 0]);
    side(x + w, x + w + FADE, [dark, 0, 0, dark]);
}

impl HudTheme {
    /// Barra de vida, linha de pontos e temporizador. Devolve o ponto em que a
    /// barra se divide, para os ícones.
    /// `None` = o tema não tem barra, e os ícones ficam de fora.
    pub fn render(&self, out: &mut RenderList, m: &dyn TextMetrics, layout: Layout, stats: &Stats, frame: Themed<'_>, lines: &mut Lines) -> Option<[f32; 2]> {
        for (label, color, align) in &self.texts {
            let [x, y] = label.down.filter(|_| layout.downscroll).unwrap_or(label.at);
            outlined(out, self.font, lines.fill(&label.text, stats, &frame), x, y, label.size, *color, *align);
        }
        let bar = self.bar?;
        let (colors, clock, health) = (frame.colors, frame.clock, (stats.health / MAX_HEALTH) as f32);
        // A Psych centra a imagem `healthBar` (601x19) e enche 4 px para dentro dela.
        const BAR: [f32; 2] = [593.0, 11.0];
        let top = layout.health_bar_y();
        let (x, y) = ((VIRTUAL_W - BAR[0]) / 2.0, top + 4.0);
        let split = x + BAR[0] * (1.0 - health.clamp(0.0, 1.0));
        out.rect(x - 4.0, top, BAR[0] + 8.0, BAR[1] + 8.0, BLACK);
        out.rect(x, y, split - x, BAR[1], colors[0]);
        out.rect(split, y, x + BAR[0] - split, BAR[1], colors[1]);
        let p = SpriteParams::default();
        out.sprite(bar, (VIRTUAL_W - bar.w) / 2.0, top - 5.0, 0xFFFF_FFFF, &p, Blend::Alpha);
        lines.write(stats, clock, self.timer.as_ref().is_some_and(|t| t.seconds), &|s| m.measure(self.font, TEXT_SIZE, s));
        if let Some(t) = &self.timer {
            let y = if layout.downscroll { VIRTUAL_H - 45.0 } else if t.label.is_empty() { 20.0 } else { 44.0 };
            let [dx, dy] = clock.shake;
            if let Some(f) = t.frame {
                let (fx, fy) = (TIME_X - f.w / 2.0 + dx, y + 3.0 + dy);
                out.rect(fx, fy, f.w, f.h, BLACK);
                out.rect(fx + 4.0, fy + 4.0, (f.w - 8.0) * clock.done, f.h - 8.0, t.color);
            }
            outlined(out, self.font, &lines.time, TIME_X + dx, y + TIME_SIZE - 1.0 + dy, TIME_SIZE, if t.frame.is_some() { 0xFFFF_FFFF } else { t.color }, Align::Center);
            if !t.label.is_empty() {
                outlined(out, self.font, &t.label, TIME_X, y - 3.0, TIME_SIZE, t.color, Align::Center);
            }
        }
        Some([split, y + BAR[1] / 2.0])
    }

    /// O placar, depois dos ícones: um ícone alto não cobre os números. `lines` é o que [`Self::render`] escreveu neste quadro.
    pub fn render_score(&self, out: &mut RenderList, layout: Layout, lines: &Lines) {
        if self.bar.is_none() {
            return;
        }
        let top = layout.health_bar_y();
        shade(out, (VIRTUAL_W - lines.score_w) / 2.0, top + 34.0, lines.score_w, TEXT_SIZE + 7.0, self.shade);
        outlined(out, self.font, &lines.score, VIRTUAL_W / 2.0, top + 36.0 + TEXT_SIZE - 3.0, TEXT_SIZE, self.color, Align::Center);
    }

    /// A borda da tela, por cima de tudo o que é da partida.
    pub fn render_border(&self, out: &mut RenderList) {
        let Some(Border { inset: [bx, by], radius }) = self.border else { return };
        for (x, y, w, h) in [(0.0, 0.0, VIRTUAL_W, by), (0.0, VIRTUAL_H - by, VIRTUAL_W, by), (0.0, by, bx, VIRTUAL_H - 2.0 * by), (VIRTUAL_W - bx, by, bx, VIRTUAL_H - 2.0 * by)] {
            if w > 0.0 && h > 0.0 {
                out.rect(x, y, w, h, BLACK);
            }
        }
        // Cada canto em faixas de um pixel: o que sobra entre o quadrado e o quarto de círculo.
        for i in 0..radius as u32 {
            let up = radius - i as f32 - 0.5;
            let w = radius - (radius * radius - up * up).max(0.0).sqrt();
            for y in [by + i as f32, VIRTUAL_H - by - i as f32 - 1.0] {
                out.rect(bx, y, w, 1.0, BLACK);
                out.rect(VIRTUAL_W - bx - w, y, w, 1.0, BLACK);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gfx::{Filter, GfxError, RenderCmd, TexId};
    use crate::rhythm::Judgement;

    const TEXT: &str = r#"{"themes":{"m":{"bar":"moldura","color":"F42626","timer":{"image":"tempo"},"strums":"setas","border":{"inset":[20,10],"radius":30}}},
        "default":"m","byStage":{"piracy":"","torto":"nao-ha"}}"#;

    fn theme(timer: bool) -> HudTheme {
        let t = |n, w, h| Tex { id: TexId(n), w, h };
        let timer = timer.then(|| LoadedTimer { frame: Some(t(6, 400.0, 19.0)), color: 0xF426_26FF, label: String::new(), seconds: false });
        HudTheme { font: FontId::Vcr, shade: 0.5, zoom: 1.0, texts: Vec::new(), bar: Some(t(5, 692.0, 31.0)), color: 0xF426_26FF, timer, border: Some(Border { inset: [20.0, 10.0], radius: 30.0 }) }
    }

    struct Mono;
    impl TextMetrics for Mono {
        fn measure(&self, _: FontId, size: f32, s: &str) -> f32 {
            s.chars().count() as f32 * size * 0.5
        }
    }

    #[test]
    fn loose_texts_take_the_place_of_the_bar() {
        let f = HudFile::parse(r#"{"themes":{"nes":{"texts":[{"text":"{score:6}","at":[152,700],"down":[152,40],"size":40},{"text":"R{rings:2} {health} {rating}{x","at":[9,9]}],"strums":{"grid":"pixelUI/NES","scale":6}}},"default":"nes"}"#).expect("arquivo");
        let spec = f.pick("x").expect("tema");
        assert_eq!(spec.strums, Strums::Grid { grid: "pixelUI/NES".into(), scale: 6.0, tail: None, tails: None });
        struct Nothing;
        impl TextureStore for Nothing {
            fn load_image(&mut self, _: &Path, _: Filter) -> Result<Tex, GfxError> {
                unreachable!("o tema não pede imagem")
            }
            fn upload_rgba(&mut self, _: u32, _: u32, _: &[u8], _: Filter) -> Result<Tex, GfxError> {
                unreachable!()
            }
            fn release(&mut self, _: TexId) {}
        }
        let theme = HudTheme::load(&mut Nothing, spec, Path::new("."), &|_| false).expect("só textos");
        let mut stats = Stats::default();
        (stats.score, stats.health) = (4321, MAX_HEALTH / 2.0);
        let (mut out, mut lines) = (RenderList::default(), Lines::default());
        let frame = Themed { theme: &theme, colors: [0; 2], clock: Clock::default(), rings: 7, rating: None };
        let layout = Layout { downscroll: true, ..Layout::default() };
        assert!(theme.render(&mut out, &Mono, layout, &stats, frame, &mut lines).is_none(), "sem barra não há onde pôr ícones");
        let texts: Vec<(&str, f32)> = out.cmds().iter().filter_map(|c| if let RenderCmd::Text { start, len, y, color, .. } = c { (*color != BLACK).then(|| (out.text_of(*start, *len), *y)) } else { None }).collect();
        assert_eq!(texts, [("004321", 40.0), ("R07 100 x", 9.0)], "uma chave aberta não derruba o texto");
    }

    #[test]
    fn a_dark_band_holds_the_score_on_any_background() {
        let theme = theme(false);
        let (mut out, mut lines) = (RenderList::default(), Lines::default());
        let frame = Themed { theme: &theme, colors: [0; 2], clock: Clock::default(), rings: 0, rating: None };
        theme.render(&mut out, &Mono, Layout::default(), &Stats::default(), frame, &mut lines);
        assert!(!out.cmds().iter().any(|c| matches!(c, RenderCmd::Text { .. })), "o placar espera os ícones");
        theme.render_score(&mut out, Layout::default(), &lines);
        let text_y = out.cmds().iter().find_map(|c| if let RenderCmd::Text { y, .. } = c { Some(*y) } else { None }).expect("pontos");
        let band = out.cmds().iter().any(|c| if let RenderCmd::Quad { pos, color, .. } = c { let b = box_of(pos); color[0] == 127 && b[1] < text_y - 14.0 && b[3] > text_y && b[2] - b[0] > 100.0 } else { false });
        assert!(band);
    }

    fn box_of(pos: &[[f32; 2]; 4]) -> [f32; 4] {
        let of = |i: usize, f: fn(f32, f32) -> f32, z: f32| pos.iter().map(|p| p[i]).fold(z, f);
        [of(0, f32::min, f32::MAX), of(1, f32::min, f32::MAX), of(0, f32::max, f32::MIN), of(1, f32::max, f32::MIN)]
    }

    #[test]
    fn the_stage_picks_the_theme_or_the_hud_of_the_engine() {
        let f = HudFile::parse(TEXT).expect("arquivo");
        assert_eq!(f.pick("allfinal").map(|t| t.strums.clone()), Some(Strums::Sheet("setas".into())));
        assert!(f.pick("piracy").is_none() && f.pick("torto").is_none(), "vazio ou errado: HUD da engine");
        assert!(HudFile::default().pick("x").is_none() && HudFile::parse(r#"{"temas":{}}"#).is_none());
    }

    #[test]
    fn without_the_frame_there_is_no_theme() {
        struct Nothing;
        impl TextureStore for Nothing {
            fn load_image(&mut self, _: &Path, _: Filter) -> Result<Tex, GfxError> {
                unreachable!("não há o que abrir")
            }
            fn upload_rgba(&mut self, _: u32, _: u32, _: &[u8], _: Filter) -> Result<Tex, GfxError> {
                unreachable!()
            }
            fn release(&mut self, _: TexId) {}
        }
        let f = HudFile::parse(TEXT).expect("arquivo");
        assert!(HudTheme::load(&mut Nothing, &f.themes["m"], Path::new("."), &|_| false).is_none());
    }

    #[test]
    fn the_bar_and_the_clock_change_sides_with_the_arrows() {
        let mut stats = Stats::default();
        stats.register_hit(Judgement::Sick);
        stats.register_miss();
        for down in [false, true] {
            let (mut out, mut lines) = (RenderList::default(), Lines::default());
            let layout = Layout { downscroll: down, ..Layout::default() };
            stats.health = MAX_HEALTH / 4.0;
            let theme = theme(true);
            let clock = Clock { done: 0.5, left_s: 125, shake: [0.0; 2] };
            let split = theme.render(&mut out, &Mono, layout, &stats, Themed { theme: &theme, colors: [0x1111_11FF, 0x2222_22FF], clock, rings: 0, rating: None }, &mut lines).expect("barra");
            assert!((split[0] - (343.5 + 593.0 * 0.75)).abs() < 0.01 && (split[1] < 360.0) == down);
            let frame = out.cmds().iter().find_map(|c| if let RenderCmd::Quad { tex, pos, .. } = c { (tex.0 == 5).then(|| box_of(pos)) } else { None }).expect("moldura");
            assert!((frame[0] - 294.0).abs() < 0.01 && (frame[1] < 360.0) == down, "{frame:?}");
            assert_eq!(lines.time, "2:05");
            assert!(lines.score.starts_with("SCORE: ") && lines.score.ends_with("MISSES: 1      RATING: C (50%)"), "{}", lines.score);
        }
    }

    #[test]
    fn a_clock_that_lies_gives_the_time_back() {
        // Música de 214 s que esconde 20,1 s e os devolve a partir de 193,26 s, em 20,22 s.
        let t = Trick { hide_s: 20.1, at_ms: 193_260.0, seconds: 20.22, smooth: false, shake: true };
        let at = |ms: f64| Clock::at(214_000.0, ms, Some(t));
        assert_eq!((at(0.0).left_s, at(193_000.0).left_s), (193, 0), "parece que vai acabar");
        assert!(at(193_900.0).done > 0.99 && at(193_000.0).shake == [0.0; 2]);
        let mid = at(203_000.0);
        assert!(mid.done < 1.0 && mid.shake[0] <= 12.0 && mid.shake[1] <= 6.0, "{mid:?}");
        assert!((193_300..213_400).step_by(7).any(|ms| at(f64::from(ms)).shake[0] > 6.0));
        assert_eq!(at(213_600.0).shake, [0.0; 2]);
        assert_eq!(at(-2000.0).done, 0.0);
        assert_eq!(Clock::at(100_000.0, 25_000.0, None), Clock { done: 0.25, left_s: 75, shake: [0.0; 2] });
        assert_eq!(Clock::at(0.0, 5.0, None).left_s, 0);
    }

    #[test]
    fn only_a_song_that_hides_time_and_has_the_event_lies() {
        let f = HudFile::parse(r#"{"clock":{"event":"Timebar Gimmick","songs":{"demise":{"hide":20.1,"shake":true}}}}"#).expect("arquivo");
        let chart = |song: &str, value: &str| {
            let text = format!(r#"{{"song":{{"song":"x","notes":[],"bpm":100,"events":[[193260,[["Timebar Gimmick","{value}",""]]]]}}}}"#);
            let mut c = Chart::from_json_str(&text).expect("chart");
            c.files.song = Some(song.into());
            c
        };
        let t = f.trick(&chart("demise", "20.22")).expect("mente");
        assert_eq!((t.at_ms, t.seconds, t.shake, t.smooth), (193_260.0, 20.22, true, false));
        assert_eq!(f.trick(&chart("demise", "NaN")).map(|t| t.seconds), Some(3.0));
        assert!(f.trick(&chart("outra", "20.22")).is_none() && f.clock_event(&chart("outra", "1")).is_none());
        let still = HudFile::parse(r#"{"clock":{"event":"Timebar Gimmick","songs":{"demise":{"hide":0}}}}"#).expect("arquivo");
        assert!(still.trick(&chart("demise", "1")).is_none() && still.clock_event(&chart("demise", "1")) == Some("Timebar Gimmick"));
        assert!(HudFile::default().trick(&chart("demise", "1")).is_none());
    }

    #[test]
    fn ranks_follow_the_mod() {
        assert_eq!([None, Some(0.0), Some(0.695), Some(0.7), Some(0.95), Some(1.0)].map(rank), ["?", "F", "A", "A+", "S+", "SS+"]);
    }

    #[test]
    fn the_border_only_covers_the_edges() {
        let mut out = RenderList::default();
        theme(false).render_border(&mut out);
        let covers = |x: f32, y: f32| out.cmds().iter().any(|c| if let RenderCmd::Quad { pos, .. } = c { let b = box_of(pos); b[0] <= x && x < b[2] && b[1] <= y && y < b[3] } else { false });
        assert!(covers(5.0, 300.0) && covers(600.0, 5.0) && covers(1275.0, 715.0) && covers(22.0, 12.0) && covers(1258.0, 708.0));
        assert!(!covers(640.0, 360.0) && !covers(60.0, 60.0) && !covers(45.0, 30.0) && !covers(640.0, 11.0));
    }
}
