//! Atlas do Adobe Animate → [`Rig`] do `moonz_select`: os quadros viram listas de pedaços com matriz, cor e mistura, e a tela
//! os desenha direto do spritemap. Nada é assado, então a posição, o tamanho e os 24 quadros por segundo do Animate ficam.
//!
//! A exceção são os quadros com camada-máscara (`Clp`/`Clpb`): recortar pede o alfa do destino, então eles são desenhados
//! uma vez em páginas próprias e viram um pedaço só.
//!
//! Só roda na carga.

use std::path::{Path, PathBuf};

use moonz_select::engine::{Rig, RigAnim, RigMark, RigPiece};
use moonz_select::ids::TextureId;
use moonz_select::view::painter::{mul_color, Blend};
use serde_json::Value;

use super::vfs::{BakePlan, BAKE_MAX_TEX};
use crate::animate::{instance_color, element_matrix, Affine, AnimSource, AnimateAtlas, PieceRole, Timeline};

/// O que o [`load`] pede ao VFS de cada backend.
pub trait RigHost {
    /// +1 referência se a textura `key` já existir.
    fn retain(&mut self, key: &str) -> Option<TextureId>;
    /// Spritemap inteiro (`white`: só o alfa).
    fn map(&mut self, path: &Path, white: bool) -> Option<TextureId>;
    /// Uma textura por página, com os quadros de `source` que o plano dela pede.
    fn bake(&mut self, atlas: &AnimateAtlas, images: &[PathBuf], source: &AnimSource, pages: &[(String, BakePlan)]) -> Option<Vec<TextureId>>;
    fn drop_texture(&mut self, id: TextureId);
}

const MAX_DEPTH: usize = 32;

/// Modo de mistura do OpenFL. `Err` = não dá para imitar (subtrair, apagar, inverter): o pedaço não é desenhado.
fn blend_of(b: &Value) -> Result<Option<Blend>, ()> {
    match b.as_i64() {
        // Somar, clarear e tela.
        Some(0 | 8 | 12) => Ok(Some(Blend::Additive)),
        // Escurecer, luz direta, multiplicar e sobrepor.
        Some(2 | 5 | 9 | 11) => Ok(Some(Blend::Multiply)),
        Some(3 | 4 | 6 | 14) => Err(()),
        _ => Ok(None),
    }
}

/// Pedaço antes de ganhar textura: `map` = índice do spritemap.
#[derive(Clone, PartialEq)]
struct Raw {
    map: usize,
    white: bool,
    piece: RigPiece,
}

struct Flat<'a> {
    atlas: &'a AnimateAtlas,
    mark: RigMark<'a>,
}

#[derive(Clone, Copy)]
struct Ctx {
    m: Affine,
    color: u32,
    blend: Option<Blend>,
    marked: bool,
}

impl Flat<'_> {
    fn run(&self, tl: &Timeline, frame: u32, cx: Ctx, out: &mut Vec<Raw>, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        for layer in tl.layers.iter().rev().filter(|l| !l.is_mask()) {
            let Some(key) = layer.fr.iter().find(|f| f.i <= frame && frame < f.i + f.du) else { continue };
            let white = matches!(self.mark, RigMark::WhiteLayer(n) if layer.ln.as_deref() == Some(n));
            for e in &key.e {
                if let Some(asi) = &e.asi {
                    let Some(r) = self.atlas.sprites.get(&asi.n) else { continue };
                    let s = r.size();
                    out.push(Raw {
                        map: r.texture,
                        white,
                        piece: RigPiece {
                            tex: TextureId(0),
                            uv: r.corner_pixels().map(|c| [c.x, c.y]),
                            size: [s.x, s.y],
                            mx: cx.m.then(&element_matrix(&asi.mx, &asi.m3d)).0,
                            color: cx.color,
                            blend: cx.blend,
                            marked: cx.marked || white,
                        },
                    });
                } else if let Some(si) = &e.si {
                    let Some(child) = self.atlas.symbols.get(&si.sn) else { continue };
                    let Ok(blend) = si.blend.as_ref().map_or(Ok(None), blend_of) else { continue };
                    let color = si.color.as_ref().map_or(u32::MAX, instance_color);
                    if color & 0xFF == 0 {
                        continue;
                    }
                    let rel = frame - key.i;
                    let cf = match si.lp.as_deref() {
                        Some("SF" | "singleframe") => si.ff,
                        Some("PO" | "playonce") => (si.ff + rel).min(child.length - 1),
                        _ => (si.ff + rel) % child.length,
                    };
                    let child_cx = Ctx {
                        m: cx.m.then(&element_matrix(&si.mx, &si.m3d)),
                        color: mul_color(cx.color, color),
                        blend: blend.or(cx.blend),
                        marked: cx.marked || matches!(self.mark, RigMark::Symbol(n) if n == si.sn),
                    };
                    self.run(child, cf, child_cx, out, depth + 1);
                }
            }
        }
    }

    fn frame(&self, source: &AnimSource, frame: u32) -> Vec<Raw> {
        let mut out = Vec::new();
        let cx = Ctx { m: Affine::IDENTITY, color: u32::MAX, blend: None, marked: false };
        match source {
            AnimSource::Main { start, .. } => self.run(&self.atlas.main, start + frame, cx, &mut out, 0),
            AnimSource::Symbol { name, .. } => {
                if let Some(tl) = self.atlas.symbols.get(name) {
                    self.run(tl, frame, cx, &mut out, 0);
                }
            }
        }
        out
    }
}

/// Páginas para os quadros `frames` de `source`: `(planos, página e célula de cada um)`. Quadros iguais dividem a célula.
fn pages(atlas: &AnimateAtlas, source: &AnimSource, frames: &[u32]) -> Option<(Vec<BakePlan>, Vec<(usize, u32)>)> {
    let mut unique: Vec<(u32, Vec<crate::animate::Piece>)> = Vec::new();
    let mut which = Vec::with_capacity(frames.len());
    let mut bounds: Option<(macroquad::math::Vec2, macroquad::math::Vec2)> = None;
    for &f in frames {
        let pieces = atlas.collect(source, f);
        let at = unique.iter().position(|(_, p)| *p == pieces).unwrap_or_else(|| {
            unique.push((f, pieces));
            unique.len() - 1
        });
        which.push(at);
        if let Some((a, b)) = atlas.bounds(source, f) {
            bounds = Some(bounds.map_or((a, b), |(mn, mx)| (mn.min(a), mx.max(b))));
        }
    }
    let one = BakePlan::new(bounds?, 1)?;
    let (cols, rows) = ((BAKE_MAX_TEX / one.cell.x) as usize, (BAKE_MAX_TEX / one.cell.y) as usize);
    let per_page = (cols * rows).max(1);
    let plans = unique
        .chunks(per_page)
        .map(|c| BakePlan {
            cols: cols.min(c.len()) as u32,
            rows: c.len().div_ceil(cols) as u32,
            cell_frames: c.iter().map(|(f, _)| *f).collect(),
            frame_cells: (0..c.len() as u32).collect(),
            ..one.clone()
        })
        .collect();
    Some((plans, which.into_iter().map(|u| (u / per_page, (u % per_page) as u32)).collect()))
}

/// Primeiro atlas do Animate de `dirs` com alguma das animações pedidas.
pub fn load(host: &mut dyn RigHost, dirs: Vec<PathBuf>, labels: &[&str], mark: RigMark) -> Option<Rig> {
    for dir in dirs {
        let (atlas, images) = match AnimateAtlas::from_dir(&dir) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("[select] atlas do Animate inválido {}: {e}", dir.display());
                continue;
            }
        };
        if let Some(rig) = build(host, &dir, &atlas, &images, labels, mark) {
            return Some(rig);
        }
    }
    None
}

fn build(host: &mut dyn RigHost, dir: &Path, atlas: &AnimateAtlas, images: &[PathBuf], labels: &[&str], mark: RigMark) -> Option<Rig> {
    let flat = Flat { atlas, mark };
    let mut rig = Rig { stage: atlas.stage_matrix.0, ..Default::default() };
    // (mapa, branco) → textura, na ordem em que aparecem.
    let mut maps: Vec<((usize, bool), TextureId)> = Vec::new();
    for label in labels {
        let source = if label.is_empty() { Some(atlas.main_source()) } else { atlas.find(label) };
        let Some(source) = source else { continue };
        let Some((a, b)) = atlas.timeline_bounds(&source) else { continue };
        let len = match &source {
            AnimSource::Main { len, .. } | AnimSource::Symbol { len, .. } => (*len).max(1),
        };
        rig.anims.push(RigAnim { name: (*label).into(), start: rig.frames.len() as u32, len, bounds: [a.x, a.y, b.x, b.y] });
        let masked: Vec<u32> = (0..len).filter(|f| atlas.collect(&source, *f).iter().any(|p| p.role == PieceRole::Masked)).collect();
        let baked = if masked.is_empty() { None } else { bake(host, dir, atlas, images, &source, label, &masked, &mut rig.textures) };
        for f in 0..len {
            let start = rig.pieces.len() as u32;
            let cell = masked.iter().position(|m| *m == f).and_then(|i| baked.as_ref()?.get(i));
            if let Some(piece) = cell {
                rig.pieces.push(*piece);
            } else {
                for Raw { map, white, mut piece } in flat.frame(&source, f) {
                    let tex = match maps.iter().find(|(k, _)| *k == (map, white)) {
                        Some((_, t)) => *t,
                        None => {
                            let Some(t) = images.get(map).and_then(|p| host.map(p, white)) else {
                                rig.textures.iter().for_each(|t| host.drop_texture(*t));
                                return None;
                            };
                            rig.textures.push(t);
                            maps.push(((map, white), t));
                            t
                        }
                    };
                    piece.tex = tex;
                    rig.pieces.push(piece);
                }
            }
            rig.frames.push((start, rig.pieces.len() as u32 - start));
        }
    }
    (!rig.anims.is_empty()).then_some(rig)
}

/// Um pedaço por quadro de `frames`, já assado. `None` = sem páginas (o quadro sai sem o recorte).
#[allow(clippy::too_many_arguments)]
fn bake(
    host: &mut dyn RigHost,
    dir: &Path,
    atlas: &AnimateAtlas,
    images: &[PathBuf],
    source: &AnimSource,
    label: &str,
    frames: &[u32],
    textures: &mut Vec<TextureId>,
) -> Option<Vec<RigPiece>> {
    let (plans, cells) = pages(atlas, source, frames)?;
    let keyed: Vec<(String, BakePlan)> = plans.into_iter().enumerate().map(|(i, p)| (format!("{}#{label}#{i}", dir.display()), p)).collect();
    let mut live: Vec<TextureId> = keyed.iter().map_while(|(k, _)| host.retain(k)).collect();
    if live.len() < keyed.len() {
        live.iter().for_each(|t| host.drop_texture(*t));
        live = host.bake(atlas, images, source, &keyed)?;
    }
    textures.extend_from_slice(&live);
    let piece = |&(page, cell): &(usize, u32)| {
        let (_, plan) = keyed.get(page)?;
        let r = plan.cell_rect(cell);
        Some(RigPiece {
            tex: *live.get(page)?,
            uv: [[r.x, r.y], [r.x + r.w, r.y], [r.x + r.w, r.y + r.h], [r.x, r.y + r.h]],
            size: [r.w, r.h],
            mx: [1.0, 0.0, 0.0, 1.0, plan.origin.x, plan.origin.y],
            color: u32::MAX,
            blend: None,
            marked: false,
        })
    };
    cells.iter().map(piece).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn color_effects_become_a_multiplier() {
        assert_eq!(instance_color(&json!({"M": "CA", "AM": 0.0})), 0xFFFF_FF00);
        assert_eq!(instance_color(&json!({"mode": "Alpha", "alphaMultiplier": 1.0})), 0xFFFF_FFFF);
        assert_eq!(instance_color(&json!({"M": "AD", "RM": 0.0, "GM": 0.0, "BM": 0.0, "AM": 1.0, "RO": 255.0})), 0xFF00_00FF);
        assert_eq!(instance_color(&json!({"M": "CBRT", "BRT": -1.0})), 0x0000_00FF);
        assert_eq!(instance_color(&json!({"M": "?"})), 0xFFFF_FFFF);
    }

    #[test]
    fn unsupported_blends_are_not_drawn() {
        assert_eq!(blend_of(&json!(0)), Ok(Some(Blend::Additive)));
        assert_eq!(blend_of(&json!(9)), Ok(Some(Blend::Multiply)));
        assert_eq!(blend_of(&json!(10)), Ok(None));
        assert!(blend_of(&json!(14)).is_err());
    }
}
