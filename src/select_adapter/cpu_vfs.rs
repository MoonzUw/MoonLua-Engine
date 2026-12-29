//! VFS só de CPU para o backend wgpu (`--features wgpu-backend`): mesmo overlay, mesmas regras
//! de refcount e o mesmo layout de frames do [`EngineVfs`](super::vfs::EngineVfs), mas as
//! texturas são decodificadas para RGBA na memória e nunca tocam o macroquad. Assim a tela
//! abre sem janela/contexto GL do macroquad.
//!
//! * PNG → RGBA8 (`macroquad::texture::Image::from_file_with_format`, só o decodificador
//!   do crate `image`; não cria textura nem precisa de contexto).
//! * Atlas Sparrow: [`sparrow_frames`] (igual ao `EngineVfs`).
//! * Adobe Animate: o rótulo/símbolo é "assado" **em software** numa grade de quadros
//!   ([`BakePlan`], o mesmo plano do `EngineVfs`): amostragem bilinear, `over` com alfa
//!   não-premultiplicado e o recorte `Clp`/`Clpb` (pedaços `Masked` só entram onde o destino
//!   já tem alfa).
//!
//! Tudo aqui roda só em load/unload. O `WgpuPainter` lê [`CpuGfx`] por `TextureId` e, ao
//! subir uma textura para a GPU, pode soltar os pixels da CPU ([`CpuGfx::take_pixels`]).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use macroquad::math::Vec2;
use moonz_select::engine::Rect as SRect;
use moonz_select::engine::{Rig, RigMark, SpriteFrame, Vfs};
use moonz_select::ids::{FontId, SoundId, TextureId};

use super::rig::RigHost;
use super::vfs::{animate_source, is_pixel_art, sparrow_frames, white_key, whiten, AtlasSource, BakePlan, Roots, SoundTable};
use super::wgpu_painter::find_select_font;
use crate::animate::{AnimSource, AnimateAtlas, PieceRole};
use crate::sparrow::SparrowAtlas;

// ---------------------------------------------------------------------------
// Imagens RGBA na CPU
// ---------------------------------------------------------------------------

/// Imagem RGBA8 não-premultiplicada, linha 0 = topo.
#[derive(Clone, Debug, PartialEq)]
pub struct Rgba {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u8>,
}

impl Rgba {
    pub fn new(w: u32, h: u32) -> Self {
        Self { w, h, px: vec![0; (w as usize) * (h as usize) * 4] }
    }

    /// Decodifica um PNG (ou outro formato que o `image` do macroquad entenda).
    pub fn decode(bytes: &[u8]) -> Result<Self, String> {
        Self::from_image(crate::preload::decode(bytes)?)
    }

    fn from_image(img: macroquad::texture::Image) -> Result<Self, String> {
        let (w, h) = (u32::from(img.width), u32::from(img.height));
        if w == 0 || h == 0 || img.bytes.len() < (w as usize) * (h as usize) * 4 {
            return Err(format!("imagem vazia ou truncada ({w}×{h})"));
        }
        Ok(Self { w, h, px: img.bytes })
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        crate::preload::image(path).and_then(Self::from_image).map_err(|e| format!("{}: {e}", path.display()))
    }

    #[inline]
    fn texel(&self, x: i64, y: i64) -> [f32; 4] {
        let x = x.clamp(0, self.w as i64 - 1) as usize;
        let y = y.clamp(0, self.h as i64 - 1) as usize;
        let i = (y * self.w as usize + x) * 4;
        match self.px.get(i..i + 4) {
            Some(p) => [p[0] as f32, p[1] as f32, p[2] as f32, p[3] as f32],
            None => [0.0; 4],
        }
    }

    /// Bilinear em coordenadas de pixel (centro do texel = `n + 0.5`), borda presa.
    /// Interpola com cor premultiplicada para não escurecer as bordas; devolve não-premultiplicado
    /// em 0..=1.
    fn sample(&self, u: f32, v: f32) -> [f32; 4] {
        let (fx, fy) = (u - 0.5, v - 0.5);
        let (x0, y0) = (fx.floor(), fy.floor());
        let (tx, ty) = (fx - x0, fy - y0);
        let (x0, y0) = (x0 as i64, y0 as i64);
        let mut acc = [0.0f32; 4];
        for (dx, dy, w) in [(0, 0, (1.0 - tx) * (1.0 - ty)), (1, 0, tx * (1.0 - ty)), (0, 1, (1.0 - tx) * ty), (1, 1, tx * ty)] {
            let t = self.texel(x0 + dx, y0 + dy);
            let a = t[3] * w;
            acc[0] += t[0] * a;
            acc[1] += t[1] * a;
            acc[2] += t[2] * a;
            acc[3] += a;
        }
        if acc[3] <= 0.0 {
            return [0.0; 4];
        }
        [acc[0] / acc[3] / 255.0, acc[1] / acc[3] / 255.0, acc[2] / acc[3] / 255.0, acc[3] / 255.0]
    }
}

// ---------------------------------------------------------------------------
// Assadura do Animate em software
// ---------------------------------------------------------------------------

/// Inversa de uma afim `[a, b, c, d, tx, ty]` (Flash). `None` se degenerada.
fn invert(m: [f32; 6]) -> Option<[f32; 6]> {
    let [a, b, c, d, tx, ty] = m;
    let det = a * d - b * c;
    if !det.is_finite() || det.abs() < 1e-8 {
        return None;
    }
    let (ia, ib, ic, id) = (d / det, -b / det, -c / det, a / det);
    Some([ia, ib, ic, id, -(ia * tx + ic * ty), -(ib * tx + id * ty)])
}

#[inline]
fn apply(m: &[f32; 6], x: f32, y: f32) -> (f32, f32) {
    (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
}

/// Desenha um pedaço (já com a matriz local → pixel do destino) em `dst`, só dentro de `clip`.
fn draw_piece(dst: &mut Rgba, src: &Rgba, r: &crate::animate::SpriteRect, m: [f32; 6], role: PieceRole, clip: SRect) {
    let s = r.size();
    if s.x <= 0.0 || s.y <= 0.0 {
        return;
    }
    let Some(inv) = invert(m) else { return };
    // Caixa do pedaço no destino, presa ao recorte da célula e à imagem.
    let (mut mnx, mut mny, mut mxx, mut mxy) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for (x, y) in [(0.0, 0.0), (s.x, 0.0), (s.x, s.y), (0.0, s.y)] {
        let (wx, wy) = apply(&m, x, y);
        mnx = mnx.min(wx);
        mny = mny.min(wy);
        mxx = mxx.max(wx);
        mxy = mxy.max(wy);
    }
    let x0 = mnx.max(clip.x).max(0.0).floor() as i64;
    let y0 = mny.max(clip.y).max(0.0).floor() as i64;
    let x1 = mxx.min(clip.x + clip.w).min(dst.w as f32).ceil() as i64;
    let y1 = mxy.min(clip.y + clip.h).min(dst.h as f32).ceil() as i64;
    for py in y0.max(0)..y1 {
        for px in x0.max(0)..x1 {
            let (lx, ly) = apply(&inv, px as f32 + 0.5, py as f32 + 0.5);
            if !(lx >= 0.0 && ly >= 0.0 && lx < s.x && ly < s.y) {
                continue;
            }
            // Local → texel (mesma convenção de `SpriteRect::corner_pixels`).
            let (u, v) = if r.rotated { (r.x + r.w - ly, r.y + lx) } else { (r.x + lx, r.y + ly) };
            let c = src.sample(u, v);
            if c[3] <= 0.0 {
                continue;
            }
            let i = (py as usize * dst.w as usize + px as usize) * 4;
            let Some(d) = dst.px.get_mut(i..i + 4) else { continue };
            let da = d[3] as f32 / 255.0;
            let dc = [d[0] as f32 / 255.0, d[1] as f32 / 255.0, d[2] as f32 / 255.0];
            let (rgb, a) = match role {
                // Recortado: só onde a máscara já pôs alfa; o alfa do destino não muda.
                PieceRole::Masked => {
                    let k = c[3] * da;
                    ([c[0] * k + dc[0] * (1.0 - k), c[1] * k + dc[1] * (1.0 - k), c[2] * k + dc[2] * (1.0 - k)], da)
                }
                PieceRole::Plain | PieceRole::Mask => {
                    let a = c[3] + da * (1.0 - c[3]);
                    if a <= 0.0 {
                        continue;
                    }
                    let mix = |s: f32, d: f32| (s * c[3] + d * da * (1.0 - c[3])) / a;
                    ([mix(c[0], dc[0]), mix(c[1], dc[1]), mix(c[2], dc[2])], a)
                }
            };
            let q = |f: f32| (f * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
            d.copy_from_slice(&[q(rgb[0]), q(rgb[1]), q(rgb[2]), q(a)]);
        }
    }
}

/// Assa cada célula de `plan` (quadro `plan.cell_frames[c]` de `source`) numa imagem RGBA.
pub fn bake_animate(atlas: &AnimateAtlas, source: &AnimSource, plan: &BakePlan, images: &[Rgba]) -> Rgba {
    let (tw, th) = plan.texture_size();
    let mut out = Rgba::new(tw.max(1), th.max(1));
    for (c, &f) in plan.cell_frames.iter().enumerate() {
        let cell = plan.cell_rect(c as u32);
        let to_cell = [1.0, 0.0, 0.0, 1.0, cell.x - plan.origin.x, cell.y - plan.origin.y];
        for p in atlas.collect(source, f) {
            let Some(r) = atlas.sprites.get(&p.sprite) else { continue };
            let Some(img) = images.get(r.texture) else { continue };
            let m = compose(to_cell, p.matrix.0);
            draw_piece(&mut out, img, r, m, p.role, cell);
        }
    }
    out
}

/// `parent ∘ child` (igual a `Affine::then`).
fn compose(p: [f32; 6], c: [f32; 6]) -> [f32; 6] {
    let [a, b, cc, d, tx, ty] = p;
    let [a2, b2, c2, d2, tx2, ty2] = c;
    [a * a2 + cc * b2, b * a2 + d * b2, a * c2 + cc * d2, b * c2 + d * d2, a * tx2 + cc * ty2 + tx, b * tx2 + d * ty2 + ty]
}

fn source_len(s: &AnimSource) -> u32 {
    match s {
        AnimSource::Main { len, .. } | AnimSource::Symbol { len, .. } => (*len).max(1),
    }
}

fn source_bounds(atlas: &AnimateAtlas, source: &AnimSource) -> Option<(Vec2, Vec2)> {
    let mut acc: Option<(Vec2, Vec2)> = None;
    for f in 0..source_len(source) {
        if let Some((a, b)) = atlas.bounds(source, f) {
            acc = Some(acc.map_or((a, b), |(mn, mx)| (mn.min(a), mx.max(b))));
        }
    }
    acc
}

// ---------------------------------------------------------------------------
// Armazenamento (lido pelo WgpuPainter)
// ---------------------------------------------------------------------------

/// Textura viva. `pixels` some depois do upload para a GPU (`take_pixels`); o tamanho fica.
pub struct CpuTex {
    pub w: u32,
    pub h: u32,
    pixels: Option<Vec<u8>>,
    /// Identidade única por carga: slots são reaproveitados após o unload.
    pub generation: u64,
    /// Sem suavização (ícones pixelados).
    pub nearest: bool,
}

impl CpuTex {
    pub fn pixels(&self) -> Option<&[u8]> {
        self.pixels.as_deref()
    }
}

struct Slot {
    tex: Option<CpuTex>,
    key: Option<Box<str>>,
    refs: u32,
}

pub struct CpuGfx {
    /// Único por sessão do Select: os slots e as gerações recomeçam a cada uma, e a GPU guarda texturas por slot.
    pub id: u64,
    slots: Vec<Slot>,
    free: Vec<u32>,
    by_key: HashMap<Box<str>, u32>,
    next_gen: u64,
    /// Fontes além da VCR, na ordem do `FontId` (a primeira é `FontId(2)`): o `WgpuPainter` monta um atlas para cada.
    pub fonts: Vec<PathBuf>,
}

impl Default for CpuGfx {
    fn default() -> Self {
        Self::new()
    }
}

impl CpuGfx {
    pub fn new() -> Self {
        // Slot 0 = placeholder (xadrez 8×8), permanente (o painter desenha o contorno magenta).
        let mut px = Vec::with_capacity(8 * 8 * 4);
        for y in 0..8 {
            for x in 0..8 {
                let on = ((x / 4) + (y / 4)) % 2 == 0;
                px.extend_from_slice(if on { &[255, 0, 255, 255] } else { &[30, 30, 30, 255] });
            }
        }
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Self {
            id: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            slots: vec![Slot { tex: Some(CpuTex { w: 8, h: 8, pixels: Some(px), generation: 0, nearest: true }), key: None, refs: 1 }],
            free: Vec::new(),
            by_key: HashMap::new(),
            next_gen: 1,
            fonts: Vec::new(),
        }
    }

    #[inline]
    pub fn texture(&self, id: TextureId) -> Option<&CpuTex> {
        self.slots.get(id.0 as usize).and_then(|s| s.tex.as_ref())
    }

    /// Solta os pixels da CPU (já estão na GPU). O tamanho continua valendo.
    pub fn take_pixels(&mut self, id: TextureId) -> Option<Vec<u8>> {
        self.slots.get_mut(id.0 as usize).and_then(|s| s.tex.as_mut()).and_then(|t| t.pixels.take())
    }

    pub fn live_textures(&self) -> usize {
        self.slots.iter().filter(|s| s.tex.is_some() && s.key.is_some()).count()
    }

    fn retain_key(&mut self, key: &str) -> Option<TextureId> {
        let &i = self.by_key.get(key)?;
        let s = self.slots.get_mut(i as usize)?;
        s.refs += 1;
        Some(TextureId(i))
    }

    fn insert(&mut self, key: Box<str>, img: Rgba) -> TextureId {
        let generation = self.next_gen;
        self.next_gen += 1;
        let slot = Slot { tex: Some(CpuTex { w: img.w, h: img.h, pixels: Some(img.px), generation, nearest: is_pixel_art(Path::new(key.trim_end_matches("#branco"))) }), key: Some(key.clone()), refs: 1 };
        let i = match self.free.pop() {
            Some(i) if (i as usize) < self.slots.len() => {
                self.slots[i as usize] = slot;
                i
            }
            _ => {
                self.slots.push(slot);
                (self.slots.len() - 1) as u32
            }
        };
        self.by_key.insert(key, i);
        TextureId(i)
    }

    fn acquire(&mut self, path: &Path) -> Option<TextureId> {
        let key: Box<str> = path.to_string_lossy().into();
        if let Some(id) = self.retain_key(&key) {
            return Some(id);
        }
        match Rgba::load(path) {
            Ok(img) => Some(self.insert(key, img)),
            Err(e) => {
                eprintln!("[select/cpu] textura inválida {e}");
                None
            }
        }
    }

    /// Como [`acquire`](Self::acquire), com todos os pixels brancos (o alfa fica).
    fn acquire_white(&mut self, path: &Path) -> Option<TextureId> {
        let key: Box<str> = white_key(path).into();
        if let Some(id) = self.retain_key(&key) {
            return Some(id);
        }
        let mut img = Rgba::load(path).ok()?;
        whiten(&mut img.px);
        Some(self.insert(key, img))
    }

    fn path_of(&self, id: TextureId) -> Option<PathBuf> {
        self.slots.get(id.0 as usize)?.key.as_deref().map(PathBuf::from).filter(|p| p.is_file())
    }

    fn release(&mut self, id: TextureId) {
        let i = id.0 as usize;
        if i == 0 {
            return;
        }
        let Some(s) = self.slots.get_mut(i) else { return };
        if s.tex.is_none() || s.refs == 0 {
            return;
        }
        s.refs -= 1;
        if s.refs == 0 {
            s.tex = None;
            if let Some(k) = s.key.take() {
                self.by_key.remove(&k);
            }
            self.free.push(id.0);
        }
    }
}

// ---------------------------------------------------------------------------
// Vfs
// ---------------------------------------------------------------------------

pub struct CpuVfs {
    pub roots: Roots,
    pub gfx: CpuGfx,
    sounds: SoundTable,
    sound_by_path: HashMap<PathBuf, SoundId>,
    baked: HashMap<Box<str>, Box<[SpriteFrame]>>,
    /// Fonte achada no `load_font` (o `WgpuPainter` monta o atlas a partir dela).
    pub font_path: Option<PathBuf>,
    pub misses: u32,
}

impl CpuVfs {
    pub fn new(roots: Roots) -> Self {
        Self {
            roots,
            gfx: CpuGfx::new(),
            sounds: Arc::default(),
            sound_by_path: HashMap::new(),
            baked: HashMap::new(),
            font_path: None,
            misses: 0,
        }
    }

    pub fn sound_table(&self) -> SoundTable {
        Arc::clone(&self.sounds)
    }

    fn sparrow(&mut self, xml: &Path, atlas: &str, prefix: &str) -> Option<Box<[SpriteFrame]>> {
        let parsed = match SparrowAtlas::from_file(xml) {
            Ok(a) => a,
            Err(e) => {
                eprintln!("[select/cpu] atlas inválido {}: {e}", xml.display());
                self.misses += 1;
                return None;
            }
        };
        let png = self.roots.sheet_image(xml, &parsed, atlas)?;
        if !prefix.is_empty() && parsed.frames_with_prefix(prefix).is_empty() {
            return None;
        }
        let tex = self.gfx.acquire(&png)?;
        let frames = sparrow_frames(&parsed, prefix, tex);
        if frames.is_empty() {
            self.gfx.release(tex);
            return None;
        }
        Some(frames.into_boxed_slice())
    }

    fn animate(&mut self, dir: &Path, prefix: &str) -> Option<Box<[SpriteFrame]>> {
        let key: Box<str> = format!("{}#{prefix}", dir.display()).into();
        if let Some(id) = self.gfx.retain_key(&key) {
            if let Some(f) = self.baked.get(&key) {
                return Some(f.clone());
            }
            self.gfx.release(id);
        }
        let (atlas, images) = match AnimateAtlas::from_dir(dir) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("[select/cpu] atlas do Animate inválido {}: {e}", dir.display());
                self.misses += 1;
                return None;
            }
        };
        let source = animate_source(&atlas, prefix)?;
        let len = source_len(&source);
        let Some(plan) = source_bounds(&atlas, &source).and_then(|b| BakePlan::new(b, len)) else {
            eprintln!("[select/cpu] '{}' ({prefix}): animação vazia ou grande demais para assar", dir.display());
            self.misses += 1;
            return None;
        };
        let mut maps = Vec::with_capacity(images.len());
        for img in &images {
            match Rgba::load(img) {
                Ok(m) => maps.push(m),
                Err(e) => {
                    eprintln!("[select/cpu] {e}");
                    self.misses += 1;
                    return None;
                }
            }
        }
        let baked = bake_animate(&atlas, &source, &plan, &maps);
        drop(maps);
        let tex = self.gfx.insert(key.clone(), baked);
        let frames: Box<[SpriteFrame]> = plan
            .frame_cells
            .iter()
            .map(|&c| SpriteFrame { tex, src: plan.cell_rect(c), off: [0.0, 0.0], full: [plan.cell.x, plan.cell.y], rotated: false })
            .collect();
        self.baked.insert(key, frames.clone());
        Some(frames)
    }
}

impl RigHost for CpuVfs {
    fn retain(&mut self, key: &str) -> Option<TextureId> {
        self.gfx.retain_key(key)
    }
    fn map(&mut self, path: &Path, white: bool) -> Option<TextureId> {
        if white { self.gfx.acquire_white(path) } else { self.gfx.acquire(path) }
    }
    fn bake(&mut self, atlas: &AnimateAtlas, images: &[PathBuf], source: &AnimSource, pages: &[(String, BakePlan)]) -> Option<Vec<TextureId>> {
        let maps = images.iter().map(|p| Rgba::load(p).map_err(|e| eprintln!("[select/cpu] {e}"))).collect::<Result<Vec<_>, _>>().ok()?;
        Some(pages.iter().map(|(key, plan)| self.gfx.insert(key.as_str().into(), bake_animate(atlas, source, plan, &maps))).collect())
    }
    fn drop_texture(&mut self, id: TextureId) {
        self.gfx.release(id);
    }
}

impl Vfs for CpuVfs {
    fn load_texture(&mut self, logical: &str) -> Option<TextureId> {
        let Some(path) = self.roots.image(logical) else {
            self.misses += 1;
            return None;
        };
        let id = self.gfx.acquire(&path);
        if id.is_none() {
            self.misses += 1;
        }
        id
    }

    fn load_frames(&mut self, atlas: &str, prefix: &str) -> Option<Box<[SpriteFrame]>> {
        self.roots.atlases(atlas).into_iter().find_map(|source| match source {
            AtlasSource::Sparrow(xml) => self.sparrow(&xml, atlas, prefix),
            AtlasSource::Animate(dir) => self.animate(&dir, prefix),
        })
    }

    /// Os atlas de fonte são do `WgpuPainter`: aqui só se registra o arquivo (e se ele abre
    /// como TTF/OTF), para o `UiAssets` saber se caiu no fallback.
    fn load_font(&mut self, logical: &str) -> Option<FontId> {
        let path = if logical == "fonts/vcr" { find_select_font(&self.roots) } else { self.roots.font_file(logical) }?;
        let bytes = std::fs::read(&path).map_err(|e| eprintln!("[select/cpu] fonte {}: {e}", path.display())).ok()?;
        if let Err(e) = fontdue::Font::from_bytes(bytes, fontdue::FontSettings::default()) {
            eprintln!("[select/cpu] fonte inválida {}: {e}", path.display());
            return None;
        }
        if logical != "fonts/vcr" {
            let i = self.gfx.fonts.iter().position(|p| *p == path).unwrap_or_else(|| {
                self.gfx.fonts.push(path);
                self.gfx.fonts.len() - 1
            });
            return Some(FontId(i as u32 + 2));
        }
        self.font_path = Some(path);
        Some(FontId(1))
    }

    fn load_rig(&mut self, atlas: &str, labels: &[&str], mark: RigMark) -> Option<Rig> {
        let dirs = self.roots.animate_dirs(atlas);
        super::rig::load(self, dirs, labels, mark)
    }

    fn text_width(&self, font: FontId, size: f32, s: &str) -> f32 {
        let extra = font.0.checked_sub(2).and_then(|i| self.gfx.fonts.get(i as usize));
        let bytes = extra.or(self.font_path.as_ref()).and_then(|p| std::fs::read(p).ok());
        match bytes.and_then(|b| fontdue::Font::from_bytes(b, fontdue::FontSettings::default()).ok()) {
            Some(f) => s.chars().map(|c| f.metrics(c, size).advance_width).sum(),
            None => s.chars().count() as f32 * size * 0.6,
        }
    }

    fn load_white(&mut self, tex: TextureId) -> Option<TextureId> {
        let path = self.gfx.path_of(tex)?;
        self.gfx.acquire_white(&path)
    }

    fn resolve_sound(&mut self, logical: &str) -> Option<SoundId> {
        let path = self.roots.sound(logical)?;
        if let Some(&id) = self.sound_by_path.get(&path) {
            return Some(id);
        }
        let mut table = self.sounds.lock().unwrap_or_else(|p| p.into_inner());
        let id = SoundId(table.len() as u32);
        table.push(path.clone());
        drop(table);
        self.sound_by_path.insert(path, id);
        Some(id)
    }

    fn release_texture(&mut self, id: TextureId) {
        self.gfx.release(id);
        let gfx = &self.gfx;
        self.baked.retain(|k, _| gfx.by_key.contains_key(k));
    }

    fn release_font(&mut self, _id: FontId) {}

    fn placeholder_texture(&mut self) -> TextureId {
        TextureId(0)
    }

    fn default_font(&mut self) -> FontId {
        FontId(0)
    }

    fn texture_size(&self, id: TextureId) -> (f32, f32) {
        self.gfx.texture(id).map_or((8.0, 8.0), |t| (t.w as f32, t.h as f32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(w: u32, h: u32, rgba: [u8; 4]) -> Vec<u8> {
        // PNG mínimo montado à mão (RGBA8, sem filtro, zlib "stored"): sem depender de encoder.
        fn crc(data: &[u8]) -> u32 {
            let mut c = !0u32;
            for &b in data {
                c ^= b as u32;
                for _ in 0..8 {
                    c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
                }
            }
            !c
        }
        fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
            out.extend_from_slice(&(data.len() as u32).to_be_bytes());
            let mut body = kind.to_vec();
            body.extend_from_slice(data);
            out.extend_from_slice(&body);
            out.extend_from_slice(&crc(&body).to_be_bytes());
        }
        let mut raw = Vec::new();
        let row: Vec<u8> = std::iter::once(0).chain(rgba.repeat(w as usize)).collect();
        for _ in 0..h {
            raw.extend_from_slice(&row);
        }
        let (mut a, mut b) = (1u32, 0u32);
        for &x in &raw {
            a = (a + x as u32) % 65521;
            b = (b + a) % 65521;
        }
        let mut z = vec![0x78, 0x01];
        for (i, blk) in raw.chunks(65535).enumerate() {
            let last = (i + 1) * 65535 >= raw.len();
            z.push(last as u8);
            z.extend_from_slice(&(blk.len() as u16).to_le_bytes());
            z.extend_from_slice(&(!(blk.len() as u16)).to_le_bytes());
            z.extend_from_slice(blk);
        }
        z.extend_from_slice(&((b << 16) | a).to_be_bytes());
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&w.to_be_bytes());
        ihdr.extend_from_slice(&h.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        chunk(&mut out, b"IHDR", &ihdr);
        chunk(&mut out, b"IDAT", &z);
        chunk(&mut out, b"IEND", &[]);
        out
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("moonlua-cpuvfs-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::create_dir_all(&d);
        d
    }

    #[test]
    fn decodes_png_to_rgba() {
        let img = Rgba::decode(&png(3, 2, [10, 20, 30, 255])).expect("png válido");
        assert_eq!((img.w, img.h, img.px.len()), (3, 2, 24));
        assert_eq!(&img.px[0..4], &[10, 20, 30, 255]);
        assert!(Rgba::decode(b"nada").is_err());
    }

    #[test]
    fn textures_refcount_and_slot_reuse_bumps_generation() {
        let base = tmp("refs");
        let img = base.join("assets/images/x.png");
        let _ = std::fs::create_dir_all(img.parent().unwrap_or(&base));
        let _ = std::fs::write(&img, png(4, 4, [255, 255, 255, 255]));
        let mut vfs = CpuVfs::new(Roots::from_base(&base));
        let a = vfs.load_texture("x").expect("carrega");
        let b = vfs.load_texture("x").expect("dedup");
        assert_eq!(a, b);
        assert_eq!(vfs.texture_size(a), (4.0, 4.0));
        let g1 = vfs.gfx.texture(a).map(|t| t.generation);
        vfs.release_texture(a);
        assert_eq!(vfs.gfx.live_textures(), 1);
        vfs.release_texture(b);
        assert_eq!(vfs.gfx.live_textures(), 0);
        let c = vfs.load_texture("x").expect("recarrega");
        assert_eq!(c, a, "slot reaproveitado");
        assert_ne!(vfs.gfx.texture(c).map(|t| t.generation), g1, "geração nova");
        assert!(vfs.gfx.take_pixels(c).is_some());
        assert!(vfs.gfx.texture(c).is_some_and(|t| t.pixels().is_none() && t.w == 4));
        assert!(vfs.load_texture("nao_existe").is_none());
        let _ = std::fs::remove_dir_all(&base);
    }

    const ANIM: &str = r#"{
      "AN": {"N": "t", "SN": "root", "TL": {"L": [
        {"LN": "labels", "FR": [{"N": "Idle", "I": 0, "DU": 2, "E": []}]},
        {"LN": "art", "FR": [
          {"I": 0, "DU": 1, "E": [{"ASI": {"N": "red", "MX": [1,0,0,1,0,0]}}]},
          {"I": 1, "DU": 1, "E": [{"ASI": {"N": "rot", "MX": [1,0,0,1,0,0]}}]}]}
      ]}},
      "MD": {"V": "BTA 1.2.0", "FRT": 24}
    }"#;
    // Spritemap 8×4: metade esquerda vermelha (4×4), metade direita azul usada como pedaço girado 4×2.
    const MAP: &str = r#"{"ATLAS": {"SPRITES": [
        {"SPRITE": {"name": "red", "x": 0, "y": 0, "w": 4, "h": 4, "rotated": false}},
        {"SPRITE": {"name": "rot", "x": 4, "y": 0, "w": 4, "h": 2, "rotated": true}}]},
      "meta": {"image": "spritemap1.png"}}"#;

    fn sheet() -> Rgba {
        let mut s = Rgba::new(8, 4);
        for y in 0..4 {
            for x in 0..8 {
                let i = ((y * 8 + x) * 4) as usize;
                s.px[i..i + 4].copy_from_slice(if x < 4 { &[255, 0, 0, 255] } else { &[0, 0, 255, 255] });
            }
        }
        s
    }

    #[test]
    fn software_bake_places_frames_in_cells() {
        let atlas = AnimateAtlas::parse(ANIM, &[MAP]).expect("json");
        let source = atlas.find("Idle").expect("rótulo");
        let bounds = source_bounds(&atlas, &source).expect("caixa");
        let plan = BakePlan::new(bounds, 2).expect("plano");
        let out = bake_animate(&atlas, &source, &plan, &[sheet()]);
        let (tw, th) = plan.texture_size();
        assert_eq!((out.w, out.h), (tw, th));
        let at = |x: f32, y: f32| {
            let i = ((y as u32 * out.w + x as u32) * 4) as usize;
            [out.px[i], out.px[i + 1], out.px[i + 2], out.px[i + 3]]
        };
        // Célula 0: quadro vermelho 4×4 em (1,1) (1 px de folga).
        let c0 = plan.cell_rect(0);
        assert_eq!(at(c0.x + 2.5, c0.y + 2.5), [255, 0, 0, 255]);
        assert_eq!(at(c0.x, c0.y)[3], 0, "folga transparente");
        // Célula 1: pedaço girado ocupa 2×4 desrotacionado, azul.
        let c1 = plan.cell_rect(plan.frame_cells[1]);
        assert_eq!(at(c1.x + 1.5, c1.y + 2.5), [0, 0, 255, 255]);
        assert_eq!(at(c1.x + 3.5, c1.y + 2.5)[3], 0, "fora do pedaço girado (2 px de largura)");
    }

    #[test]
    fn masked_piece_only_paints_over_existing_alpha() {
        let src = {
            let mut s = Rgba::new(2, 2);
            s.px.copy_from_slice(&[0, 255, 0, 255].repeat(4));
            s
        };
        let r = crate::animate::SpriteRect { texture: 0, x: 0.0, y: 0.0, w: 2.0, h: 2.0, rotated: false };
        let mut dst = Rgba::new(4, 2);
        dst.px[0..4].copy_from_slice(&[255, 0, 0, 255]); // só (0,0) tem alfa
        let id = [2.0, 0.0, 0.0, 1.0, 0.0, 0.0]; // estica para 4×2
        draw_piece(&mut dst, &src, &r, id, PieceRole::Masked, SRect::new(0.0, 0.0, 4.0, 2.0));
        assert_eq!(&dst.px[0..4], &[0, 255, 0, 255], "pinta sobre a silhueta");
        assert_eq!(&dst.px[4..8], &[0, 0, 0, 0], "fora da silhueta nada muda");
    }

    #[test]
    fn invert_roundtrip_and_degenerate() {
        let m = [0.0, 2.0, -3.0, 0.0, 5.0, 7.0];
        let inv = invert(m).expect("invertível");
        let (x, y) = apply(&m, 1.5, -2.0);
        let (bx, by) = apply(&inv, x, y);
        assert!((bx - 1.5).abs() < 1e-4 && (by + 2.0).abs() < 1e-4);
        assert!(invert([0.0; 6]).is_none());
    }

    /// A textura 1 desta sessão não é a 1 da anterior: quem guarda texturas na GPU compara este número.
    #[test]
    fn each_session_has_its_own_identity() {
        assert_ne!(CpuGfx::new().id, CpuGfx::new().id);
    }
}
