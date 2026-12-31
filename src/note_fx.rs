//! O perfil de efeitos de nota: halo da cor da direção atrás das setas, brilho nos sustains e o que aparece quando uma nota é acertada.
//!
//! O jeito é o do NightmareVision (um respingo da cor da coluna em cada acerto, uma chama na receptora enquanto se segura, tudo ligável por
//! partes), mais o halo. Nada dele é copiado: o que a engine desenha aqui sai de uma mancha redonda gerada na carga.
//!
//! Quem manda, do mais fraco para o mais forte: o padrão da engine, o perfil da engine que o mod declara (`profiles.json`, embutido), o `notefx.json` da pasta de configuração, o `data/notefx.json` do mod e a
//! música dentro dele. Um mod que não tem o arquivo mas cujos scripts mexem nos próprios respingos fica sem os da engine nos acertos; uma nota
//! com shader, com arte própria ou que é uma armadilha fica sem halo. A opção do jogador só dosa (ou desliga) o resultado.

use std::collections::BTreeMap;
use std::path::Path;

use macroquad::prelude::vec2;
use serde::{Deserialize, Serialize};

use crate::chart::Direction;
use crate::mod_engine::ModEngine;
use crate::gfx::{Blend, Filter, RenderList, SpriteParams, Tex, TexId, TextureStore};
use crate::render::NOTE_SIZE;
use crate::sparrow::SparrowAtlas;

/// Nome do arquivo em `data/`.
pub const FILE: &str = "notefx.json";
/// Lado da mancha.
const SPOT: u32 = 64;
/// Quanto dura o que se vê num acerto, em segundos.
pub const BURST_TIME: f32 = 0.3;
/// Faíscas de um acerto.
const SPARKS: usize = 6;

/// Quanto dos efeitos o jogador quer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Off,
    Soft,
    #[default]
    Full,
}

impl Level {
    const ALL: [Self; 3] = [Self::Off, Self::Soft, Self::Full];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "OFF",
            Self::Soft => crate::settings::tr("SUAVE", "SOFT"),
            Self::Full => crate::settings::tr("COMPLETO", "FULL"),
        }
    }

    pub fn shift(self, delta: i32) -> Self {
        Self::ALL[(self as i32 + delta).rem_euclid(Self::ALL.len() as i32) as usize]
    }

    fn strength(self) -> f32 {
        [0.0, 0.5, 1.0][self as usize]
    }
}

/// Uma folha de sprites do mod no lugar do desenho da engine. `%` nos nomes vira a cor da coluna (`Purple`, `Blue`, `Green`, `Red`).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Sheet {
    pub image: String,
    /// Prefixos dos quadros: o que abre, o que se repete e o que fecha. Um respingo só tem o `start`.
    pub start: String,
    #[serde(rename = "loop")]
    pub hold: String,
    pub end: String,
    pub fps: f32,
    pub scale: f32,
    /// Do centro da receptora, em pixels da tela.
    pub offset: [f32; 2],
    pub pixel: bool,
}

impl Default for Sheet {
    fn default() -> Self {
        Self { image: String::new(), start: String::new(), hold: String::new(), end: String::new(), fps: 24.0, scale: 1.0, offset: [0.0; 2], pixel: false }
    }
}

/// O efeito de um tipo de nota.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Kind {
    /// Halo e brilho do sustain. Sem isto, a força comum.
    pub halo: Option<f32>,
    pub color: Option<String>,
}

/// Um perfil, ou o que uma camada muda no de baixo.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Profile {
    /// Força do halo atrás das setas, `0` a `1`.
    pub halo: Option<f32>,
    /// Do brilho dos sustains.
    pub holds: Option<f32>,
    /// Do que aparece num acerto e na receptora acesa.
    pub hits: Option<f32>,
    /// Tamanho do halo, em setas.
    pub size: Option<f32>,
    /// `#RRGGBB` de cada direção: esquerda, baixo, cima, direita.
    pub colors: Option<[String; 4]>,
    /// Folha de cada acerto (com a força de `hits`) e a de quem está segurando.
    pub splash: Option<Sheet>,
    pub cover: Option<Sheet>,
    pub kinds: BTreeMap<String, Kind>,
}

impl Profile {
    fn over(mut self, top: &Self) -> Self {
        let pick = |a: Option<f32>, b: Option<f32>| b.or(a);
        self.halo = pick(self.halo, top.halo);
        self.holds = pick(self.holds, top.holds);
        self.hits = pick(self.hits, top.hits);
        self.size = pick(self.size, top.size);
        self.colors = top.colors.clone().or(self.colors);
        self.splash = top.splash.clone().or(self.splash);
        self.cover = top.cover.clone().or(self.cover);
        self.kinds.extend(top.kinds.iter().map(|(k, v)| (k.clone(), v.clone())));
        self
    }

    /// Diz o que se vê num acerto?
    fn has_hits(&self) -> bool {
        self.hits.is_some() || self.splash.is_some() || self.cover.is_some()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct FxFile {
    #[serde(flatten)]
    pub all: Profile,
    pub songs: BTreeMap<String, Profile>,
}

/// O arquivo tem os campos do perfil e o `songs` lado a lado, e um campo com o nome errado é dito.
fn parse(text: &str) -> Result<FxFile, String> {
    let mut v: serde_json::Map<String, serde_json::Value> = crate::json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| e.to_string())?;
    let songs = v.remove("songs").map(serde_json::from_value).transpose().map_err(|e| e.to_string())?.unwrap_or_default();
    Ok(FxFile { all: serde_json::from_value(v.into()).map_err(|e| e.to_string())?, songs })
}

fn read(path: &Path) -> Option<FxFile> {
    if !path.is_file() {
        return None;
    }
    let text = crate::assets::read_text(path).map_err(|e| e.to_string());
    text.and_then(|t| parse(&t)).map_err(|e| crate::song::warn_once(format!("[notefx] WARN arquivo=\"{}\" motivo=\"{e}\" ação=ignorado", path.display()))).ok()
}

/// Os perfis por engine ([`ModEngine::id`]). Uma engine que não está aqui usa o padrão.
const PROFILES: &str = include_str!("note_fx/profiles.json");

/// O perfil da primeira de `engines` que tem um em `text`. Ilegível: o padrão, com um aviso.
fn profile_of(text: &str, engines: &[ModEngine]) -> Option<Profile> {
    let all: BTreeMap<String, Profile> =
        crate::json::from_str(text).map_err(|e| crate::song::warn_once(format!("[notefx] WARN arquivo=\"profiles.json\" motivo=\"{e}\" ação=\"vale o padrão\""))).ok()?;
    engines.iter().find_map(|e| all.get(e.id()).cloned())
}

/// O perfil da música `song` de um mod. `owns`: os scripts dela mexem nos próprios efeitos de acerto.
fn settle(engine: Option<Profile>, user: Option<&FxFile>, file: Option<&FxFile>, song: &str, owns: bool) -> Profile {
    let mut p = engine.unwrap_or_default();
    if let Some(u) = user {
        p = p.over(&u.all);
    }
    let theirs = file.map(|f| {
        let own = f.songs.iter().find(|s| s.0.eq_ignore_ascii_case(song)).map(|s| s.1);
        own.map_or_else(|| f.all.clone(), |s| f.all.clone().over(s))
    });
    if owns && !theirs.as_ref().is_some_and(Profile::has_hits) {
        // Uma folha do jogador também sai do caminho deles.
        (p.hits, p.splash, p.cover) = (Some(0.0), None, None);
    }
    theirs.map_or(p.clone(), |t| p.over(&t))
}

/// O texto de um script fala dos respingos ou da chama dos sustains?
pub fn touches_hits(script: &str) -> bool {
    let has = |word: &[u8]| script.as_bytes().windows(word.len()).any(|w| w.eq_ignore_ascii_case(word));
    has(b"splash") || has(b"holdcover")
}

const COLOR_NAMES: [&str; 4] = ["Purple", "Blue", "Green", "Red"];

struct Lane {
    tex: Tex,
    atlas: SparrowAtlas,
    /// Abre, repete, fecha.
    parts: [Vec<usize>; 3],
}

/// Uma [`Sheet`] carregada.
struct Art {
    lanes: [Lane; 4],
    fps: f32,
    scale: f32,
    offset: [f32; 2],
}

impl Art {
    fn load(store: &mut dyn TextureStore, s: &Sheet) -> Option<Self> {
        let warn = |why: &str| crate::song::warn_once(format!("[notefx] WARN imagem=\"{}\" motivo=\"{why}\" ação=\"fica o efeito da engine\"", s.image));
        let mut seen: Vec<(String, Tex, SparrowAtlas)> = Vec::new();
        let filter = if s.pixel { Filter::Nearest } else { Filter::Linear };
        let mut lane = |color: &str| {
            let image = s.image.replace('%', color);
            if !seen.iter().any(|l| l.0 == image) {
                let png = crate::stage::find_layer_image(&image, None).ok_or("não existe")?;
                let atlas = SparrowAtlas::from_file(png.with_extension("xml")).map_err(|_| "o .xml não abre")?;
                let tex = crate::sparrow::load_tex_filter(store, &png, filter).map_err(|_| "a imagem não abre")?;
                seen.push((image.clone(), tex, atlas));
            }
            let (_, tex, atlas) = seen.iter().find(|l| l.0 == image).ok_or("não existe")?;
            let parts = [&s.start, &s.hold, &s.end].map(|p| if p.is_empty() { Vec::new() } else { atlas.frames_with_prefix(&p.replace('%', color)) });
            if parts.iter().all(Vec::is_empty) {
                return Err("nenhum quadro tem esses nomes");
            }
            Ok(Lane { tex: *tex, atlas: atlas.clone(), parts })
        };
        let lanes: Result<Vec<Lane>, &str> = COLOR_NAMES.iter().map(|c| lane(c)).collect();
        match lanes.map(<[Lane; 4]>::try_from) {
            Ok(Ok(lanes)) => {
                let finite = |v: f32, or: f32| if v.is_finite() { v } else { or };
                let offset = s.offset.map(|v| finite(v, 0.0));
                Some(Self { lanes, fps: finite(s.fps, 24.0).clamp(1.0, 120.0), scale: finite(s.scale, 1.0).clamp(0.05, 20.0), offset })
            }
            other => {
                warn(other.err().unwrap_or("faltam colunas"));
                seen.iter().for_each(|l| store.release(l.1.id));
                None
            }
        }
    }

    /// A peça `part` com `age` segundos; depois do último quadro, nada.
    fn draw(&self, out: &mut RenderList, lane: usize, part: usize, age: f32, at: [f32; 2], alpha: f32) {
        let l = &self.lanes[lane];
        let frames = &l.parts[part];
        let i = (age.max(0.0) * self.fps) as usize;
        let Some(&f) = (if part == 1 { frames.get(i % frames.len().max(1)) } else { frames.get(i) }) else { return };
        let center = vec2(at[0] + self.offset[0], at[1] + self.offset[1]);
        if let Some((p, params)) = crate::noteskin::frame_centered(&l.atlas, f, center, self.scale) {
            out.sprite(l.tex, p.x, p.y, 0xFFFF_FF00 | (alpha.clamp(0.0, 1.0) * 255.0) as u32, &params, Blend::Alpha);
        }
    }

    /// Segundos da peça `part`.
    fn length(&self, lane: usize, part: usize) -> f32 {
        self.lanes[lane].parts[part].len() as f32 / self.fps
    }

    fn release(self, store: &mut dyn TextureStore) {
        let ids = self.lanes.map(|l| l.tex.id);
        (0..4).filter(|&i| !ids[..i].contains(&ids[i])).for_each(|i| store.release(ids[i]));
    }
}

/// Os efeitos de nota de uma música, prontos para desenhar.
#[derive(Default)]
pub struct NoteFx {
    halo: f32,
    holds: f32,
    hits: f32,
    size: f32,
    colors: [u32; 4],
    kinds: BTreeMap<String, (Option<f32>, Option<u32>)>,
    /// A mancha. `None` = o backend não aceitou a textura: círculos no lugar.
    spot: Option<Tex>,
    splash: Option<Art>,
    cover: Option<Art>,
}

/// O branco dos reflexos e das faíscas.
const LIGHT: u32 = 0xFFFF_FF00;

/// Uma cor `0xRRGGBB00` e a força dela.
pub type Glow = (u32, f32);

fn color(s: &str) -> Option<u32> {
    let digits = s.trim().trim_start_matches('#');
    let c = Some(digits).filter(|d| d.len() == 6 && d.is_ascii()).and_then(|d| u32::from_str_radix(d, 16).ok());
    if c.is_none() {
        crate::song::warn_once(format!("[notefx] WARN cor=\"{s}\" motivo=\"não é #RRGGBB\" ação=\"fica a da direção\""));
    }
    c.map(|c| c << 8)
}

fn lane_rgb(d: Direction) -> u32 {
    let c = crate::render::lane_color(d);
    u32::from_be_bytes([c.r, c.g, c.b, 0.0].map(|v| (v * 255.0).round() as u8))
}

/// Alfa da mancha: cheia no meio e zero na borda, sem degrau.
fn spot_rgba() -> Vec<u8> {
    let half = SPOT as f32 / 2.0;
    let alpha = |x: u32, y: u32| {
        let r = ((x as f32 + 0.5 - half).hypot(y as f32 + 0.5 - half) / half).min(1.0);
        ((1.0 - r * r).powi(2) * 255.0).round() as u8
    };
    (0..SPOT * SPOT).flat_map(|i| [255, 255, 255, alpha(i % SPOT, i / SPOT)]).collect()
}

impl NoteFx {
    /// Os da música `song` do mod em `root`. `owns`: ver [`touches_hits`].
    pub fn load(store: &mut dyn TextureStore, root: Option<&Path>, song: &str, owns: bool) -> Self {
        let user = read(&crate::settings::config_dir().join(FILE));
        let mods = crate::assets::installed_mods();
        let of_mod = root.and_then(|r| mods.all().iter().find(|m| !m.global && m.path.starts_with(r)));
        let engine = of_mod.and_then(|m| profile_of(PROFILES, &crate::mod_engine::all(m)));
        let file = root.and_then(|r| crate::mods::data_file(r, &format!("data/{FILE}"))).and_then(|p| read(&p));
        Self::with(store, &settle(engine, user.as_ref(), file.as_ref(), song, owns))
    }

    pub fn with(store: &mut dyn TextureStore, p: &Profile) -> Self {
        let level = |v: Option<f32>, or: f32| v.filter(|v| v.is_finite()).unwrap_or(or).clamp(0.0, 1.0);
        let mut colors = Direction::ALL.map(lane_rgb);
        for (c, s) in colors.iter_mut().zip(p.colors.iter().flatten()) {
            *c = color(s).unwrap_or(*c);
        }
        let mut me = Self {
            halo: level(p.halo, 0.6),
            holds: level(p.holds, 0.6),
            hits: level(p.hits, 1.0),
            size: p.size.filter(|v| v.is_finite()).unwrap_or(1.7).clamp(1.0, 4.0),
            colors,
            kinds: p.kinds.iter().map(|(k, v)| (k.clone(), (v.halo.map(|h| level(Some(h), 0.0)), v.color.as_deref().and_then(color)))).collect(),
            ..Self::default()
        };
        if me.halo > 0.0 || me.holds > 0.0 || me.hits > 0.0 || me.kinds.values().any(|k| k.0.is_some_and(|h| h > 0.0)) {
            me.spot = store.upload_rgba(SPOT, SPOT, &spot_rgba(), Filter::Linear).map_err(|e| crate::song::warn_once(format!("[notefx] WARN motivo=\"{e}\" ação=\"os halos são círculos\""))).ok();
        }
        // Uma `image` vazia tira a da camada de baixo.
        let mut art = |s: &Option<Sheet>| s.as_ref().filter(|s| !s.image.is_empty()).and_then(|s| Art::load(store, s));
        me.splash = if me.hits > 0.0 { art(&p.splash) } else { None };
        me.cover = art(&p.cover);
        me
    }

    pub fn release(&mut self, store: &mut dyn TextureStore) {
        if let Some(t) = self.spot.take() {
            store.release(t.id);
        }
        [self.splash.take(), self.cover.take()].into_iter().flatten().for_each(|a| a.release(store));
    }

    pub fn textures(&self) -> impl Iterator<Item = TexId> + '_ {
        let art = [&self.splash, &self.cover].into_iter().flatten().flat_map(|a| a.lanes.iter().map(|l| l.tex.id));
        self.spot.iter().map(|t| t.id).chain(art)
    }

    /// O brilho de uma nota. `special`: ela tem shader, arte própria ou é uma armadilha; aí só com o tipo dela no perfil.
    pub fn glow_of(&self, dir: Direction, kind: Option<&str>, special: bool) -> Option<Glow> {
        let own = kind.filter(|_| !self.kinds.is_empty()).and_then(|k| self.kinds.get(k));
        let force = match own {
            Some((Some(h), _)) => *h,
            _ if special => return None,
            _ => 1.0,
        };
        let rgb = own.and_then(|o| o.1).unwrap_or(self.colors[dir.index()]);
        (force > 0.0).then_some((rgb, force))
    }
}

/// Os efeitos num quadro: o perfil da música com a dose do jogador.
#[derive(Clone, Copy)]
pub struct Look<'a> {
    fx: &'a NoteFx,
    level: f32,
    /// Luzes piscantes desligadas: nada pulsa nem estoura.
    calm: bool,
}

impl<'a> Look<'a> {
    /// `None` = nada a desenhar.
    pub fn new(fx: &'a NoteFx, level: Level, calm: bool) -> Option<Self> {
        (level != Level::Off).then(|| Self { fx, level: level.strength(), calm })
    }

    /// Uma mancha de `size` (largura, altura) centrada em `at`.
    fn spot(&self, out: &mut RenderList, at: [f32; 2], size: [f32; 2], rgb: u32, alpha: f32) {
        let alpha = (alpha * self.level).clamp(0.0, 1.0);
        let paint = |a: f32| rgb & 0xFFFF_FF00 | (a * 255.0) as u32;
        if alpha < 0.004 {
            return;
        }
        match self.fx.spot {
            Some(t) => {
                let p = SpriteParams { dest_size: Some(size), ..Default::default() };
                // A cor cobre em vez de somar: num cenário claro, somada, ela sumiria. O branco é luz, e soma.
                let blend = if rgb == LIGHT { Blend::Additive } else { Blend::Alpha };
                out.sprite(t, at[0] - size[0] / 2.0, at[1] - size[1] / 2.0, paint(alpha), &p, blend);
            }
            None => {
                for (r, k) in [(0.36, 0.22), (0.27, 0.3)] {
                    out.circle(at, size[0].min(size[1]) * r, paint(alpha * k));
                }
            }
        }
    }

    pub fn glow_of(&self, dir: Direction, kind: Option<&str>, special: bool) -> Option<Glow> {
        self.fx.glow_of(dir, kind, special)
    }

    /// O halo de uma cabeça.
    pub fn halo(&self, out: &mut RenderList, at: [f32; 2], (rgb, force): Glow) {
        let s = NOTE_SIZE * self.fx.size;
        self.spot(out, at, [s; 2], rgb, self.fx.halo * force);
    }

    /// O brilho de um sustain de `start` a `tail`, atrás dele. `song_s` anda com a música: parada, o brilho para.
    pub fn hold(&self, out: &mut RenderList, x: f32, start: f32, tail: f32, (rgb, force): Glow, held: bool, song_s: f32) {
        let (force, w, len) = (self.fx.holds * force * if held { 1.0 } else { 0.6 }, NOTE_SIZE * 0.95, (tail - start).abs());
        if force <= 0.0 || len < 1.0 {
            return;
        }
        let alpha = (force * self.level).clamp(0.0, 1.0);
        match self.fx.spot {
            Some(t) => {
                // A linha do meio da mancha, esticada: apaga para os lados e não para as pontas.
                let p = SpriteParams { src: Some([0.0, t.h / 2.0 - 0.5, t.w, 1.0]), dest_size: Some([w, len]), ..Default::default() };
                out.sprite(t, x - w / 2.0, start.min(tail), rgb | (alpha * 255.0) as u32, &p, Blend::Alpha);
            }
            None => out.rect(x - w * 0.3, start.min(tail), w * 0.6, len, rgb | (alpha * 60.0) as u32),
        }
        if held && !self.calm {
            // Reflexos que correm do fim para a receptora.
            const STEP: f32 = 170.0;
            let run = STEP - (song_s * 420.0).rem_euclid(STEP);
            let way = (tail - start).signum();
            for i in 0..((len / STEP) as usize + 1).min(12) {
                let d = run + i as f32 * STEP;
                if d < len {
                    self.spot(out, [x, start + way * d], [NOTE_SIZE * 0.5, NOTE_SIZE * 0.9], LIGHT, force * 0.7);
                }
            }
        }
    }

    /// Atrás de uma receptora: `lit` de 0 a 1.
    pub fn receptor(&self, out: &mut RenderList, at: [f32; 2], dir: Direction, lit: f32, holding: bool, song_s: f32) {
        let pulse = if holding && !self.calm { 0.85 + 0.15 * (song_s * 28.0).sin() } else { 1.0 };
        let s = NOTE_SIZE * self.fx.size * 1.15 * pulse;
        self.spot(out, at, [s; 2], self.fx.colors[dir.index()], self.fx.hits * lit * if self.calm { 0.4 } else { 0.9 });
    }

    /// Por cima das setas: um acerto de `force` há `age` segundos.
    pub fn burst(&self, out: &mut RenderList, at: [f32; 2], dir: Direction, force: f32, age: f32) {
        let force = force * self.fx.hits * if self.calm { 0.5 } else { 1.0 };
        if force <= 0.0 {
            return;
        }
        if let Some(a) = &self.fx.splash {
            a.draw(out, dir.index(), 0, age, at, force * self.level);
            return;
        }
        let t = age / BURST_TIME;
        if self.calm || !(0.0..1.0).contains(&t) {
            return;
        }
        let (left, rgb, out_by) = (1.0 - t, self.fx.colors[dir.index()], 1.0 - (1.0 - t).powi(3));
        let s = NOTE_SIZE * (1.1 + out_by);
        self.spot(out, at, [s; 2], rgb, force * left * left);
        let core = NOTE_SIZE * 0.8 * left;
        self.spot(out, at, [core; 2], LIGHT, force * left * left * 0.8);
        for i in 0..SPARKS {
            // Cada direção abre as faíscas num ângulo seu.
            let angle = (i as f32 + dir.index() as f32 * 0.25 + 0.5) / SPARKS as f32 * std::f32::consts::TAU;
            let (sin, cos) = angle.sin_cos();
            let far = NOTE_SIZE * (0.35 + out_by * (0.65 + 0.2 * (i % 2) as f32));
            let size = NOTE_SIZE * 0.26 * left;
            let p = [at[0] + cos * far, at[1] + sin * far];
            self.spot(out, p, [size * 1.7; 2], rgb, force);
            self.spot(out, p, [size; 2], LIGHT, force);
        }
    }

    /// Por cima da receptora de quem está segurando, ou largou, há `age` segundos.
    pub fn cover(&self, out: &mut RenderList, at: [f32; 2], dir: Direction, held: bool, age: f32) {
        let (Some(a), d) = (&self.fx.cover, dir.index()) else { return };
        let alpha = self.level * if self.calm { 0.6 } else { 1.0 };
        let open = a.length(d, 0);
        let (part, age) = match held {
            false => (2, age),
            true if age < open || a.lanes[d].parts[1].is_empty() => (0, age),
            true => (1, age - open),
        };
        a.draw(out, d, part, age, at, alpha);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_engine_profile_is_the_weakest_layer_and_a_broken_one_is_the_default() {
        let nmv = || profile_of(PROFILES, &[ModEngine::Psych, ModEngine::NightmareVision]);
        assert_eq!((nmv().and_then(|p| p.halo), nmv().and_then(|p| p.holds), nmv().and_then(|p| p.hits)), (Some(0.0), Some(0.0), Some(1.0)));
        assert_eq!(profile_of(PROFILES, &[ModEngine::Psych, ModEngine::Unknown]), None);
        assert_eq!(profile_of("{ não", &[ModEngine::NightmareVision]), None);
        // O jogador muda o perfil, e o mod muda os dois.
        let (user, own) = (parse(r#"{"halo": 0.3, "holds": 0.2}"#).unwrap(), parse(r#"{"halo": 0.9}"#).unwrap());
        let p = settle(nmv(), Some(&user), Some(&own), "x", false);
        assert_eq!((p.halo, p.holds, p.hits), (Some(0.9), Some(0.2), Some(1.0)));
        // Um mod cujos scripts cuidam dos acertos continua sem os da engine.
        assert_eq!(settle(nmv(), None, None, "x", true).hits, Some(0.0));
    }
    use crate::gfx::{GfxError, RenderCmd, LOGICAL_HD};

    /// Aceita (ou recusa) texturas, contando as vivas.
    #[derive(Default)]
    struct Store {
        refuse: bool,
        live: i32,
    }

    impl TextureStore for Store {
        fn load_image(&mut self, _: &Path, f: Filter) -> Result<Tex, GfxError> {
            self.upload_rgba(256, 256, &[], f)
        }
        fn upload_rgba(&mut self, w: u32, h: u32, _: &[u8], _: Filter) -> Result<Tex, GfxError> {
            if self.refuse {
                return Err(GfxError::Size { w, h, reason: "teste" });
            }
            self.live += 1;
            Ok(Tex { id: TexId(self.live as u32), w: w as f32, h: h as f32 })
        }
        fn release(&mut self, _: TexId) {
            self.live -= 1;
        }
    }

    fn list() -> RenderList {
        let mut l = RenderList::default();
        l.begin(LOGICAL_HD);
        l
    }

    fn drawn(l: &RenderList) -> usize {
        l.cmds().iter().filter(|c| matches!(c, RenderCmd::Quad { .. } | RenderCmd::Tri { .. })).count()
    }

    #[test]
    fn the_layers_of_a_profile_win_in_order() {
        let user = parse(r##"{"halo": 0.2, "holds": 0.3, "kinds": {"A": {"halo": 1}}}"##).unwrap();
        let file = parse(r##"{"halo": 0.4, "colors": ["#010203", "#FFFFFF", "#000000", "#0A0B0C"], "songs": {"Uma": {"halo": 0, "kinds": {"B": {"color": "#112233"}}}}}"##).unwrap();
        let p = settle(None, Some(&user), Some(&file), "uma", false);
        assert_eq!((p.halo, p.holds, p.hits, p.kinds.len()), (Some(0.0), Some(0.3), None, 2));
        assert_eq!(settle(None, Some(&user), Some(&file), "outra", false).halo, Some(0.4));
        assert_eq!(settle(None, None, None, "", false), Profile::default());
        // Um nome errado é um erro, e não um silêncio.
        assert!(parse(r#"{"hallo": 1}"#).is_err() && parse(r#"{"songs": {"a": {"halo": "muito"}}}"#).is_err());
    }

    #[test]
    fn a_mod_with_its_own_hit_effects_keeps_them() {
        assert!(touches_hits("setProperty('grpNoteSplashes.visible', false)") && touches_hits("class X { var h:HoldCover; }"));
        assert!(!touches_hits("function onCreate() end") && !touches_hits(""));
        let user = parse(r#"{"hits": 0.7}"#).unwrap();
        // Os scripts cuidam dos acertos: os da engine saem, e o halo fica.
        let p = settle(None, Some(&user), None, "x", true);
        assert_eq!((p.hits, p.halo), (Some(0.0), None));
        assert_eq!(settle(None, Some(&user), Some(&parse(r#"{"halo": 0.1}"#).unwrap()), "x", true).hits, Some(0.0));
        // A não ser que o arquivo do mod diga o que quer.
        assert_eq!(settle(None, None, Some(&parse(r#"{"hits": 1}"#).unwrap()), "x", true).hits, Some(1.0));
        let p = settle(None, Some(&user), Some(&parse(r#"{"cover": {"image": "a"}}"#).unwrap()), "x", true);
        assert_eq!((p.hits, p.cover.is_some()), (Some(0.7), true));
    }

    #[test]
    fn notes_with_a_look_of_their_own_have_no_halo_unless_the_profile_says() {
        let p = parse(r##"{"kinds": {"brilha": {"halo": 0.5, "color": "#102030"}, "apagada": {"halo": 0}, "cor": {"color": "#FF0000"}}}"##).unwrap().all;
        let fx = NoteFx::with(&mut Store::default(), &p);
        let of = |k: Option<&str>, special| fx.glow_of(Direction::Up, k, special);
        assert_eq!(of(None, false), Some((lane_rgb(Direction::Up), 1.0)));
        assert_eq!((of(None, true), of(Some("outra"), true), of(Some("cor"), true)), (None, None, None));
        assert_eq!(of(Some("brilha"), true), Some((0x1020_3000, 0.5)));
        assert_eq!((of(Some("apagada"), false), of(Some("cor"), false)), (None, Some((0xFF00_0000, 1.0))));
    }

    #[test]
    fn a_refused_texture_becomes_geometry_and_off_draws_nothing() {
        for refuse in [false, true] {
            let mut store = Store { refuse, ..Store::default() };
            let mut fx = NoteFx::with(&mut store, &Profile::default());
            assert_eq!((fx.spot.is_none(), fx.textures().count()), (refuse, usize::from(!refuse)));
            let look = Look::new(&fx, Level::Full, false).expect("ligado");
            let mut out = list();
            look.halo(&mut out, [100.0, 100.0], (0xFF00_0000, 1.0));
            look.hold(&mut out, 100.0, 100.0, 500.0, (0xFF00_0000, 1.0), true, 0.0);
            look.burst(&mut out, [100.0, 100.0], Direction::Left, 1.0, 0.05);
            assert!(drawn(&out) > 5, "recusa={refuse}");
            assert!(Look::new(&fx, Level::Off, false).is_none());
            fx.release(&mut store);
            assert_eq!(store.live, 0);
        }
    }

    #[test]
    fn calm_lights_neither_burst_nor_pulse() {
        let fx = NoteFx::with(&mut Store::default(), &Profile::default());
        let look = Look::new(&fx, Level::Full, true).expect("ligado");
        let mut out = list();
        let from = drawn(&out);
        look.burst(&mut out, [0.0; 2], Direction::Left, 1.0, 0.05);
        assert_eq!(drawn(&out), from);
        let at = |s: f32| {
            let mut out = list();
            look.receptor(&mut out, [50.0; 2], Direction::Up, 1.0, true, s);
            look.hold(&mut out, 50.0, 50.0, 400.0, (0, 1.0), true, s);
            format!("{:?}", out.cmds())
        };
        assert_eq!(at(0.0), at(0.4));
    }

    #[test]
    fn the_sheets_of_a_mod_replace_the_drawing_of_the_engine() {
        let xml = |c: &str| format!(r#"<TextureAtlas><SubTexture name="abre{c}0000" x="0" y="0" width="8" height="8"/><SubTexture name="gira{c}0000" x="8" y="0" width="8" height="8"/><SubTexture name="gira{c}0001" x="16" y="0" width="8" height="8"/><SubTexture name="fecha{c}0000" x="24" y="0" width="8" height="8"/></TextureAtlas>"#);
        let part = |c: &str| {
            let atlas = SparrowAtlas::parse(&xml(c)).unwrap();
            let parts = [format!("abre{c}"), format!("gira{c}"), format!("fecha{c}")].map(|p| atlas.frames_with_prefix(&p));
            Lane { tex: Tex { id: TexId(9), w: 32.0, h: 8.0 }, atlas, parts }
        };
        let art = Art { lanes: COLOR_NAMES.map(part), fps: 10.0, scale: 2.0, offset: [5.0, 0.0] };
        let fx = NoteFx { cover: Some(art), ..NoteFx::with(&mut Store::default(), &Profile::default()) };
        let look = Look::new(&fx, Level::Full, false).unwrap();
        let count = |held: bool, age: f32| {
            let mut out = list();
            look.cover(&mut out, [100.0; 2], Direction::Down, held, age);
            drawn(&out)
        };
        assert_eq!((count(true, 0.0), count(true, 50.0), count(false, 0.05), count(false, 0.2)), (1, 1, 1, 0));
        // Uma folha que não existe não leva o resto.
        let p = Profile { splash: Some(Sheet { image: "nao/existe%".into(), start: "a".into(), ..Sheet::default() }), ..Profile::default() };
        assert!(NoteFx::with(&mut Store::default(), &p).splash.is_none());
    }
}
