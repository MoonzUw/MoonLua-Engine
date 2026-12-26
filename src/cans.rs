//! Latas de 2hot (`songs/2hot.hxc` e `SpraycanAtlasSprite.hxc`): Darnell chuta a lata, Pico engatilha e atira nela no ar; se
//! errar, ela explode na cara dele. O script não é executado: aqui estão as mesmas posições, tempos e estados.
//!
//! Só existe em música com essas notas e em cenário com a pilha de latas (`spraycanPile`). Nada aloca durante a música.

use std::path::PathBuf;

use macroquad::math::{vec2, Vec2};

use crate::animate::{Affine, AnimSource, AnimateSprite2D};
use crate::assets;
use crate::chart::Chart;
use crate::gfx::{RenderList, TextureStore};
use crate::rhythm::MISS_HEALTH;
use crate::sparrow::{try_load_sparrow_2d, Sprite2D};
use crate::stage::{find_layer_atlas_dir, find_layer_image, find_stage_asset, Stage};
use crate::stage_script::Rng;

const LIGHT: &str = "weekend-1-lightcan";
const KNEE: &str = "weekend-1-kneecan";
const KICK: &str = "weekend-1-kickcan";
const COCK: &str = "weekend-1-cockgun";
const FIRE: &str = "weekend-1-firegun";
/// Vida que a lata tira, no lugar da falta comum.
const HEALTH_LOSS: f64 = 0.5;
/// Depois de engatilhar, o tiro vale por 1 s.
const COCKED_SECS: f32 = 1.0;
const FPS: f32 = 24.0;
const DARK_SECS: f32 = 1.4;
/// Latas (e explosões) ao mesmo tempo: na música nunca há mais de duas.
const MAX_LIVE: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Flight {
    /// Chutada, no ar: ainda dá para acertar.
    Arcing,
    /// Pico errou: segue até ele.
    Lost,
    HitPico,
    Shot,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Can {
    flight: Flight,
    t: f32,
    boomed: bool,
}

/// Efeito de uma folha que toca uma vez.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Effect {
    sheet: usize,
    pos: Vec2,
    t: f32,
}

/// Índices em `Cans::sheets`.
const BOOM: usize = 0;
const BOOM_CLOSE: usize = 1;
const CASING: usize = 2;
const SHEETS: [(&str, &str); 3] =
    [("SpraypaintExplosion", "Explosion 1 movie0"), ("spraypaintExplosionEZ", "explosion round 1 short0"), ("PicoBullet", "Pop0")];

/// O que a nota pede à cena.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CanReaction {
    /// Pico leva a explosão: animação `shootMISS`.
    pub hurt: bool,
    /// Vida a tirar.
    pub damage: f64,
}

pub struct Cans {
    can: AnimateSprite2D,
    /// `(origem, quadros)` de `Can Start`, `Hit Pico` e `Can Shot`.
    clips: [(AnimSource, u32); 3],
    /// Canto da caixa da linha do tempo inteira.
    corner: Vec2,
    sheets: [Option<Sprite2D>; 3],
    /// Quadros de cada folha.
    frames: [Vec<usize>; 3],
    /// Canto da lata e camada (`zIndex`) logo atrás da pilha.
    pos: Vec2,
    pub z: i32,
    live: Vec<Can>,
    effects: Vec<Effect>,
    cocked: f32,
    /// Tempo desde o último acerto: o cenário escurece e volta.
    since_shot: f32,
    /// Pico pisca depois de levar a explosão (tempo desde ela; negativo = não).
    pub flicker: f32,
    sounds: Sounds,
    rng: Rng,
}

#[derive(Default)]
struct Sounds {
    light: Option<PathBuf>,
    kick: Option<PathBuf>,
    knee: Option<PathBuf>,
    prep: Option<PathBuf>,
    bonk: Option<PathBuf>,
    shots: Vec<PathBuf>,
}

fn has_kind(chart: &Chart, kind: &str) -> bool {
    chart.notes.iter().any(|n| n.kind.as_deref() == Some(kind))
}

impl Cans {
    pub fn load(store: &mut dyn TextureStore, chart: &Chart, stage: &Stage, seed: u64) -> Option<Self> {
        if !has_kind(chart, KICK) {
            return None;
        }
        let pile = &stage.data.layers[stage.layer_index("spraycanPile")?];
        let dir = stage.data.directory.as_deref();
        let mut can = AnimateSprite2D::load(store, &find_layer_atlas_dir("spraycanAtlas", dir)?)?;
        let clip = |name: &str| match can.atlas.find(name) {
            Some(s @ AnimSource::Main { len, .. }) => Some((s, len)),
            _ => None,
        };
        let (Some(start), Some(hit), Some(shot), Some((corner, _))) = (clip("Can Start"), clip("Hit Pico"), clip("Can Shot"), can.atlas.whole_bounds()) else {
            can.release(store);
            return None;
        };
        let sheets = SHEETS.map(|(name, _)| {
            let png = find_layer_image(name, dir);
            let xml = png.as_ref().map(|p| p.with_extension("xml")).filter(|p| p.is_file()).or_else(|| assets::find_sparrow(name).1);
            try_load_sparrow_2d(store, png, xml)
        });
        let frames = std::array::from_fn(|i| sheets[i].as_ref().map_or_else(Vec::new, |s| s.atlas.frames_with_prefix(SHEETS[i].1)));
        let sound = |n: &str| find_stage_asset(&format!("sounds/{n}.ogg"), dir);
        Some(Self {
            clips: [start, hit, shot],
            corner,
            sheets,
            frames,
            pos: vec2(pile.x - 10.0, pile.y - 550.0),
            z: pile.z - 1,
            live: Vec::with_capacity(MAX_LIVE),
            effects: Vec::with_capacity(MAX_LIVE * 2),
            cocked: 0.0,
            since_shot: f32::MAX / 4.0,
            flicker: -1.0,
            sounds: Sounds {
                light: sound("Darnell_Lighter"),
                kick: sound("Kick_Can_UP"),
                knee: sound("Kick_Can_FORWARD"),
                prep: sound("Gun_Prep"),
                bonk: sound("Pico_Bonk"),
                shots: (1..=4).filter_map(|i| sound(&format!("shot{i}"))).collect(),
            },
            rng: Rng::new(seed),
            can,
        })
    }

    pub fn release(&mut self, store: &mut dyn TextureStore) {
        self.can.release(store);
        for s in self.sheets.iter_mut().filter_map(Option::take) {
            store.release(s.tex.id);
        }
    }

    pub fn reset(&mut self) {
        self.live.clear();
        self.effects.clear();
        (self.cocked, self.since_shot, self.flicker) = (0.0, f32::MAX / 4.0, -1.0);
    }

    fn effect(&mut self, sheet: usize, pos: Vec2) {
        if self.effects.len() < self.effects.capacity() {
            self.effects.push(Effect { sheet, pos, t: 0.0 });
        }
    }

    /// Nota acertada ou perdida, de qualquer lado. `player` = canto do Pico no mundo.
    pub fn on_note(&mut self, kind: &str, hit: bool, player: Vec2, sounds: &mut Vec<PathBuf>) -> CanReaction {
        match (kind, hit) {
            (LIGHT, true) => sounds.extend(self.sounds.light.clone()),
            (KNEE, true) => sounds.extend(self.sounds.knee.clone()),
            (KICK, true) if self.live.len() < MAX_LIVE => {
                self.live.push(Can { flight: Flight::Arcing, t: 0.0, boomed: false });
                sounds.extend(self.sounds.kick.clone());
            }
            // Não engatilhar só custa a chance do tiro.
            (COCK, false) => return CanReaction { hurt: false, damage: -MISS_HEALTH },
            (COCK, true) => {
                self.cocked = COCKED_SECS;
                self.effect(CASING, player + vec2(250.0, 100.0));
                sounds.extend(self.sounds.prep.clone());
            }
            (FIRE, true) if self.cocked > 0.0 => {
                if let Some(c) = self.live.iter_mut().find(|c| c.flight == Flight::Arcing) {
                    *c = Can { flight: Flight::Shot, t: 0.0, boomed: false };
                    self.since_shot = 0.0;
                }
                let n = self.sounds.shots.len() as i64;
                if n > 0 {
                    sounds.extend(self.sounds.shots.get(self.rng.range(0, n - 1) as usize).cloned());
                }
            }
            // Sem engatilhar, o tiro não sai.
            (FIRE, _) => {
                self.cocked = 0.0;
                if let Some(c) = self.live.iter_mut().find(|c| c.flight == Flight::Arcing) {
                    c.flight = Flight::Lost;
                }
                sounds.extend(self.sounds.bonk.clone());
                self.flicker = 0.0;
                return CanReaction { hurt: true, damage: HEALTH_LOSS - if hit { 0.0 } else { MISS_HEALTH } };
            }
            _ => {}
        }
        CanReaction::default()
    }

    fn clip(flight: Flight) -> usize {
        match flight {
            Flight::Arcing | Flight::Lost => 0,
            Flight::HitPico => 1,
            Flight::Shot => 2,
        }
    }

    pub fn update(&mut self, dt: f32) {
        self.cocked = (self.cocked - dt).max(0.0);
        self.since_shot += dt;
        if self.flicker >= 0.0 {
            self.flicker += dt;
        }
        let mut i = 0;
        while i < self.live.len() {
            let c = &mut self.live[i];
            c.t += dt;
            let frame = (c.t * FPS) as u32;
            let boom = c.flight == Flight::Shot && !c.boomed && frame >= 3;
            c.boomed |= boom;
            let flight = c.flight;
            if boom {
                self.effect(BOOM, self.pos + vec2(150.0, -250.0));
            }
            if frame >= self.clips[Self::clip(flight)].1 {
                match flight {
                    // Ninguém atirou a tempo: acerta o Pico.
                    Flight::Arcing | Flight::Lost => {
                        self.live[i] = Can { flight: Flight::HitPico, t: 0.0, boomed: false };
                    }
                    Flight::HitPico => {
                        self.effect(BOOM_CLOSE, self.pos + vec2(750.0, -100.0));
                        self.live.remove(i);
                        continue;
                    }
                    Flight::Shot => {
                        self.live.remove(i);
                        continue;
                    }
                }
            }
            i += 1;
        }
        let frames = &self.frames;
        self.effects.retain_mut(|e| {
            e.t += dt;
            // O cartucho fica um pouco no chão.
            let extra = if e.sheet == CASING { 1.5 } else { 0.0 };
            e.t * FPS < frames[e.sheet].len() as f32 + extra * FPS
        });
    }

    /// Luz do cenário (sem os personagens): preto quase total no tiro e de volta em 1,4 s.
    pub fn shade(&self) -> f32 {
        let t = self.since_shot - 1.0 / FPS;
        match t {
            _ if t < 0.0 => 1.0,
            _ if t < 1.0 / FPS => 0x11 as f32 / 255.0,
            _ => {
                let from = 0x22 as f32 / 255.0;
                (from + (1.0 - from) * (t - 1.0 / FPS) / DARK_SECS).min(1.0)
            }
        }
    }

    /// Pico some neste quadro (pisca 1 s a 1/30 e 0,5 s a 1/60, depois da animação de `hurt_secs`).
    pub fn hides_player(&self, hurt_secs: f32) -> bool {
        let t = self.flicker - hurt_secs;
        match t {
            _ if self.flicker < 0.0 || !(0.0..1.5).contains(&t) => false,
            _ if t < 1.0 => (t * 30.0) as u32 % 2 == 0,
            _ => (t * 60.0) as u32 % 2 == 0,
        }
    }

    /// As latas, na camada delas.
    pub fn render(&self, out: &mut RenderList) {
        for c in &self.live {
            let (source, len) = &self.clips[Self::clip(c.flight)];
            let p = self.pos - self.corner;
            let frame = ((c.t * FPS) as u32).min(len.saturating_sub(1));
            self.can.draw_source_frame(out, source, frame, Affine([1.0, 0.0, 0.0, 1.0, p.x, p.y]), 0xFFFF_FFFF);
        }
    }

    /// Explosões e cartucho, por cima de tudo.
    pub fn render_effects(&self, out: &mut RenderList) {
        for e in &self.effects {
            let (Some(s), frames) = (&self.sheets[e.sheet], &self.frames[e.sheet]) else { continue };
            if let Some(f) = frames.get(((e.t * FPS) as usize).min(frames.len().saturating_sub(1))) {
                s.draw_frame(out, *f, e.pos, 1.0, 0xFFFF_FFFF, false);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cans() -> Cans {
        const ANIM: &str = r#"{"AN":{"N":"t","SN":"r","TL":{"L":[{"LN":"l","FR":[
          {"N":"Can Start","I":0,"DU":19,"E":[{"ASI":{"N":"0","MX":[1,0,0,1,0,0]}}]},
          {"N":"Hit Pico","I":19,"DU":7,"E":[]},{"N":"Can Shot","I":26,"DU":17,"E":[]}]}]}}}"#;
        const MAP: &str = r#"{"ATLAS":{"SPRITES":[{"SPRITE":{"name":"0","x":0,"y":0,"w":4,"h":4,"rotated":false}}]}}"#;
        let atlas = crate::animate::AnimateAtlas::parse(ANIM, &[MAP]).unwrap();
        let clip = |n: &str, len| (atlas.find(n).unwrap(), len);
        Cans {
            clips: [clip("Can Start", 19), clip("Hit Pico", 7), clip("Can Shot", 17)],
            corner: Vec2::ZERO,
            sheets: [None, None, None],
            frames: [vec![0; 10], vec![0; 10], vec![0; 10]],
            pos: Vec2::ZERO,
            z: 0,
            live: Vec::with_capacity(MAX_LIVE),
            effects: Vec::with_capacity(MAX_LIVE * 2),
            cocked: 0.0,
            since_shot: 99.0,
            flicker: -1.0,
            sounds: Sounds::default(),
            rng: Rng::new(1),
            can: AnimateSprite2D::from_atlas(atlas, Vec::new()),
        }
    }

    fn run(c: &mut Cans, secs: f32) {
        for _ in 0..(secs * 60.0).round() as u32 {
            c.update(1.0 / 60.0);
        }
    }

    #[test]
    fn a_shot_can_blows_up_in_the_air() {
        let (mut c, mut snd) = (cans(), Vec::new());
        c.on_note(KICK, true, Vec2::ZERO, &mut snd);
        run(&mut c, 0.33);
        c.on_note(COCK, true, Vec2::ZERO, &mut snd);
        run(&mut c, 0.33);
        assert_eq!(c.on_note(FIRE, true, Vec2::ZERO, &mut snd), CanReaction::default());
        assert_eq!(c.live[0].flight, Flight::Shot);
        run(&mut c, 0.2);
        assert!(c.effects.iter().any(|e| e.sheet == BOOM));
        assert!(c.shade() < 0.4, "o cenário escurece no tiro");
        run(&mut c, 2.0);
        assert!(c.live.is_empty() && c.shade() == 1.0);
        assert!(!c.hides_player(0.0));
    }

    #[test]
    fn a_missed_can_reaches_pico() {
        let (mut c, mut snd) = (cans(), Vec::new());
        c.on_note(KICK, true, Vec2::ZERO, &mut snd);
        run(&mut c, 0.6);
        let r = c.on_note(FIRE, false, Vec2::ZERO, &mut snd);
        assert!(r.hurt && r.damage > 0.0);
        run(&mut c, 0.3);
        assert_eq!(c.live[0].flight, Flight::HitPico);
        run(&mut c, 0.35);
        assert!(c.live.is_empty() && c.effects.iter().any(|e| e.sheet == BOOM_CLOSE));
        // Tiro sem engatilhar também não acerta.
        c.on_note(KICK, true, Vec2::ZERO, &mut snd);
        assert!(c.on_note(FIRE, true, Vec2::ZERO, &mut snd).hurt);
        c.reset();
        assert!(c.live.is_empty() && !c.hides_player(0.0));
    }
}
