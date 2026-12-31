//! VFS da engine para o `moonz_select`: overlay `mods -> dependencies -> assets`,
//! texturas com contagem de referências e sons registrados para o worker de preview.
//!
//! Layout aceito em **cada** raiz (mod, dependência ou `assets/`), igual ao `funkin.assets`
//! do V-Slice: `<raiz>/<rel>`, `<raiz>/preload/<rel>` e `<raiz>/shared/<rel>`. Assim um
//! clone do pacote oficial pode entrar inteiro em `dependencies/<nome>/` (ou ser um link
//! simbólico para ele) sem mover pastas.
//!
//! Atlas aceitos para `load_frames`:
//! * Sparrow (`images/<x>.png` + `images/<x>.xml`), inclusive `rotated="true"`;
//! * Adobe Animate (`images/<x>/Animation.json` + `spritemapN.{json,png}`): o rótulo pedido
//!   (ou símbolo, ou a linha principal com prefixo vazio) é "assado" em uma textura no load.
//!
//! Regras do overlay (compatibilidade com mods feitos no Windows ou que trocam só parte de um atlas):
//! * em cada camada (mods, dependências, jogo) vale o nome exato e, sem ele, o mesmo nome ignorando maiúsculas; a camada
//!   de cima sempre vence a de baixo;
//! * o `.png` e o `.xml` de um atlas Sparrow são trocados em separado, como no Polymod: um mod só com o `.png` recolore o
//!   atlas do jogo. Se a imagem for pequena demais para os recortes do `.xml`, vale a que está ao lado dele;
//! * rótulo que o atlas da camada de cima não tem é procurado nos de baixo.
//!
//! Tudo aqui roda só em load/unload (nunca no update/render). O desenho consulta
//! [`Gfx`] por `TextureId`/`FontId` sem alocar.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use macroquad::prelude::*;
use moonz_select::engine::Rect as SRect;
use moonz_select::engine::{Rig, RigMark, SpriteFrame, Vfs};
use moonz_select::ids::{FontId, SoundId, TextureId};

use super::rig::RigHost;
use crate::animate::{Affine, AnimSource, AnimateAtlas, AnimateSprite, AtlasPlayer};
use crate::assets::{find_case_insensitive, ASSET_ROOTS};
use crate::sparrow::{load_texture_file, SparrowAtlas};

// ---------------------------------------------------------------------------
// Overlay de pastas
// ---------------------------------------------------------------------------

/// Bibliotecas do `funkin.assets` procuradas dentro de cada raiz, nesta ordem.
pub const LIBRARIES: [&str; 3] = ["", "preload", "shared"];

/// Raízes em ordem de prioridade: mods, dependências, fallback (`assets/...`).
/// Cada lista já está **expandida** (raiz + bibliotecas existentes).
#[derive(Clone, Debug, Default)]
pub struct Roots {
    pub mods: Vec<PathBuf>,
    pub deps: Vec<PathBuf>,
    pub fallback: Vec<PathBuf>,
}

/// `base`, `base/preload`, `base/shared` (só as que existem; `base` sempre entra).
pub fn expand_libraries(base: &Path) -> Vec<PathBuf> {
    LIBRARIES
        .iter()
        .filter_map(|lib| if lib.is_empty() { Some(base.to_path_buf()) } else { Some(base.join(lib)).filter(|p| p.is_dir()) })
        .collect()
}

/// Atlas encontrado para um caminho lógico.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AtlasSource {
    /// `.xml` do Sparrow.
    Sparrow(PathBuf),
    /// Pasta com `Animation.json` (Adobe Animate / BTA).
    Animate(PathBuf),
}

impl Roots {
    /// `mods/*/` (ordem alfabética inversa: o último nome vence), `dependencies/*/`
    /// (idem) e `assets/`. Links simbólicos para pastas valem. Pastas ausentes são ignoradas.
    pub fn from_cwd() -> Self {
        Self::from_base(Path::new("."))
    }

    /// Como [`from_cwd`](Self::from_cwd), relativo a `base` (testes / outra pasta de jogo).
    pub fn from_base(base: &Path) -> Self {
        let subdirs = |dir: PathBuf| -> Vec<PathBuf> {
            let Ok(rd) = std::fs::read_dir(&dir) else { return Vec::new() };
            let mut v: Vec<PathBuf> = rd
                .flatten()
                .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
                .map(|e| e.path())
                .filter(|p| p.is_dir()) // segue links simbólicos
                .collect();
            v.sort();
            v.reverse();
            v
        };
        let expand = |v: Vec<PathBuf>| v.iter().flat_map(|p| expand_libraries(p)).collect::<Vec<_>>();
        // `ASSET_ROOTS` = assets, assets/preload, assets/shared (mesma expansão, ordem da engine).
        let fallback = ASSET_ROOTS.iter().map(|r| if base == Path::new(".") { PathBuf::from(r) } else { base.join(r) }).collect();
        Self { mods: expand(subdirs(base.join("mods"))), deps: expand(subdirs(base.join("dependencies"))), fallback }
    }

    /// Todas as raízes, da maior para a menor prioridade.
    pub fn all(&self) -> impl Iterator<Item = &PathBuf> {
        self.mods.iter().chain(self.deps.iter()).chain(self.fallback.iter())
    }

    /// Mods, dependências e jogo, nesta ordem de prioridade.
    fn tiers(&self) -> [&[PathBuf]; 3] {
        [&self.mods, &self.deps, &self.fallback]
    }

    /// Primeiro `<raiz>/<sub>/<rel>` que existe, para cada `sub` candidato. Em cada camada, o nome exato e depois o mesmo
    /// ignorando maiúsculas.
    pub fn find(&self, subs: &[&str], rel: &str) -> Option<PathBuf> {
        self.find_any(subs, &[rel.to_owned()])
    }

    /// Como [`find`](Self::find), com vários nomes para o mesmo arquivo. A camada vale mais que o nome: o `Inst.wav` de um mod vence
    /// o `Inst.ogg` do jogo.
    fn find_any(&self, subs: &[&str], rels: &[String]) -> Option<PathBuf> {
        let join = |rel: &String| subs.iter().map(|s| if s.is_empty() { rel.clone() } else { format!("{s}/{rel}") }).collect::<Vec<_>>();
        let joined: Vec<String> = rels.iter().flat_map(join).collect();
        self.tiers().into_iter().find_map(|roots| {
            let exact = roots.iter().find_map(|root| joined.iter().map(|r| root.join(r)).find(|p| p.is_file()));
            exact.or_else(|| {
                roots.iter().find_map(|root| joined.iter().find_map(|r| find_case_insensitive(root, r).filter(|p| p.is_file())))
            })
        })
    }

    pub fn image(&self, logical: &str) -> Option<PathBuf> {
        self.find(&["images"], &format!("{logical}.png"))
    }
    pub fn atlas_xml(&self, logical: &str) -> Option<PathBuf> {
        self.find(&["images"], &format!("{logical}.xml"))
    }
    /// Pasta `images/<logical>/` com `Animation.json`.
    pub fn animate_dir(&self, logical: &str) -> Option<PathBuf> {
        self.find(&["images"], &format!("{logical}/Animation.json")).and_then(|p| p.parent().map(Path::to_path_buf))
    }
    /// Atlas de maior prioridade: em cada raiz, Sparrow antes de Animate.
    pub fn atlas(&self, logical: &str) -> Option<AtlasSource> {
        self.atlases(logical).into_iter().next()
    }
    /// Todos os atlas `logical`, da maior para a menor prioridade: quem não acha um rótulo no primeiro tenta o seguinte.
    pub fn atlases(&self, logical: &str) -> Vec<AtlasSource> {
        let xml = format!("images/{logical}.xml");
        let anim = format!("images/{logical}/Animation.json");
        let source = |root: &Path, find: &dyn Fn(&Path, &str) -> Option<PathBuf>| {
            let sparrow = find(root, &xml).map(AtlasSource::Sparrow);
            sparrow.or_else(|| find(root, &anim)?.parent().map(|p| AtlasSource::Animate(p.to_path_buf())))
        };
        let exact = |root: &Path, rel: &str| Some(root.join(rel)).filter(|p| p.is_file());
        let any_case = |root: &Path, rel: &str| find_case_insensitive(root, rel).filter(|p| p.is_file());
        let mut out: Vec<AtlasSource> = Vec::new();
        for roots in self.tiers() {
            let found = roots.iter().filter_map(|r| source(r, &exact)).chain(roots.iter().filter_map(|r| source(r, &any_case)));
            for s in found {
                if !out.contains(&s) {
                    out.push(s);
                }
            }
        }
        out
    }
    /// Todas as pastas do Animate `logical`, da maior para a menor prioridade, mesmo com um Sparrow de mesmo nome ao lado
    /// (o pacote traz `charSelectStage.xml` antigo junto da pasta).
    pub fn animate_dirs(&self, logical: &str) -> Vec<PathBuf> {
        let rel = format!("images/{logical}/Animation.json");
        let mut out: Vec<PathBuf> = Vec::new();
        for roots in self.tiers() {
            let exact = roots.iter().map(|r| r.join(&rel)).filter(|p| p.is_file());
            let any_case = roots.iter().filter_map(|r| find_case_insensitive(r, &rel)).filter(|p| p.is_file());
            for dir in exact.chain(any_case).filter_map(|p| p.parent().map(Path::to_path_buf)) {
                if !out.contains(&dir) {
                    out.push(dir);
                }
            }
        }
        out
    }
    /// Imagem do atlas Sparrow `xml`: a de maior prioridade do overlay, a que está ao lado dele e a do `imagePath`. Vale a
    /// primeira em que os recortes cabem.
    pub fn sheet_image(&self, xml: &Path, parsed: &SparrowAtlas, logical: &str) -> Option<PathBuf> {
        let over = self.image(logical);
        if let Some(p) = over.as_ref().filter(|p| self.rank(p) < self.rank(xml) && sheet_fits(p, parsed)) {
            return Some(p.clone());
        }
        let beside = Some(xml.with_extension("png")).filter(|p| p.is_file());
        let named = || Some(xml.parent()?.join(parsed.image_path.as_deref()?)).filter(|p| p.is_file());
        beside.or_else(named).or(over)
    }
    /// Posição da raiz que contém `path` (menor = maior prioridade). Uma raiz pode estar dentro de outra
    /// (`assets/preload` em `assets`): vale a mais funda.
    fn rank(&self, path: &Path) -> usize {
        let holds = self.all().enumerate().filter(|(_, r)| path.starts_with(r));
        holds.max_by_key(|(_, r)| r.components().count()).map_or(usize::MAX, |(i, _)| i)
    }
    /// `fonts/vcr` -> `<raiz>/fonts/vcr.ttf` (V-Slice: `assets/fonts/vcr.ttf`); também `.otf`.
    pub fn font_file(&self, logical: &str) -> Option<PathBuf> {
        self.find(&[""], &format!("{logical}.ttf")).or_else(|| self.find(&[""], &format!("{logical}.otf")))
    }
    /// `CS_locked` -> `<raiz>/sounds/CS_locked.ogg`; `songs/<id>/Inst` -> `<raiz>/songs/<id>/Inst.ogg`.
    pub fn sound(&self, logical: &str) -> Option<PathBuf> {
        self.find_any(&["", "sounds", "music"], &crate::assets::SOUND_TYPES.map(|e| format!("{logical}.{e}")))
    }
}

/// Ícones pixelados (`<id>pixel.png`): sem suavização, como no V-Slice.
pub(super) fn is_pixel_art(path: &Path) -> bool {
    path.file_stem().is_some_and(|s| s.to_string_lossy().to_lowercase().ends_with("pixel"))
}

pub(super) fn white_key(path: &Path) -> String {
    format!("{}#branco", path.display())
}

pub(super) fn whiten(rgba: &mut [u8]) {
    for p in rgba.chunks_exact_mut(4) {
        p[..3].copy_from_slice(&[255; 3]);
    }
}

/// Largura e altura de um PNG, lidas só do cabeçalho.
fn png_size(path: &Path) -> Option<(u32, u32)> {
    use std::io::Read;
    let mut h = [0u8; 24];
    std::fs::File::open(path).ok()?.read_exact(&mut h).ok()?;
    let side = |i: usize| u32::from_be_bytes([h[i], h[i + 1], h[i + 2], h[i + 3]]);
    (h.starts_with(b"\x89PNG") && &h[12..16] == b"IHDR").then(|| (side(16), side(20)))
}

/// Todos os recortes do atlas cabem na imagem?
fn sheet_fits(png: &Path, parsed: &SparrowAtlas) -> bool {
    let Some((w, h)) = png_size(png) else { return false };
    parsed.frames.iter().all(|f| f.x + f.width <= w as f32 && f.y + f.height <= h as f32)
}

// ---------------------------------------------------------------------------
// Armazenamento gráfico (lido pelo Painter)
// ---------------------------------------------------------------------------

struct TexSlot {
    tex: Option<Texture2D>,
    /// Texturas assadas: o `RenderPass` apaga a textura de cor quando é dropado,
    /// então o render target vive junto com o slot.
    target: Option<RenderTarget>,
    key: Option<Box<str>>,
    refs: u32,
}

/// Texturas e fontes vivas. O `Painter` só lê daqui.
pub struct Gfx {
    slots: Vec<TexSlot>,
    free: Vec<u32>,
    by_key: HashMap<Box<str>, u32>,
    fonts: Vec<Option<Font>>,
    free_fonts: Vec<u32>,
}

impl Gfx {
    fn new() -> Self {
        // Slot 0 = placeholder (xadrez 8×8), permanente. Fonte 0 = fonte padrão do macroquad.
        let mut bytes = Vec::with_capacity(8 * 8 * 4);
        for y in 0..8 {
            for x in 0..8 {
                let on = ((x / 4) + (y / 4)) % 2 == 0;
                bytes.extend_from_slice(if on { &[255, 0, 255, 255] } else { &[30, 30, 30, 255] });
            }
        }
        let img = Image { bytes, width: 8, height: 8 };
        let tex = Texture2D::from_image(&img);
        tex.set_filter(FilterMode::Nearest);
        Self {
            slots: vec![TexSlot { tex: Some(tex), target: None, key: None, refs: 1 }],
            free: Vec::new(),
            by_key: HashMap::new(),
            fonts: vec![None],
            free_fonts: Vec::new(),
        }
    }

    #[inline]
    pub fn texture(&self, id: TextureId) -> Option<&Texture2D> {
        self.slots.get(id.0 as usize).and_then(|s| s.tex.as_ref())
    }

    /// `None` = fonte padrão do macroquad.
    #[inline]
    pub fn font(&self, id: FontId) -> Option<&Font> {
        self.fonts.get(id.0 as usize).and_then(|f| f.as_ref())
    }

    pub fn live_textures(&self) -> usize {
        self.slots.iter().filter(|s| s.tex.is_some() && s.key.is_some()).count()
    }

    /// +1 ref se `key` já estiver viva.
    fn retain_key(&mut self, key: &str) -> Option<TextureId> {
        let &i = self.by_key.get(key)?;
        self.slots[i as usize].refs += 1;
        Some(TextureId(i))
    }

    fn insert(&mut self, key: Box<str>, tex: Texture2D, target: Option<RenderTarget>) -> TextureId {
        let slot = TexSlot { tex: Some(tex), target, key: Some(key.clone()), refs: 1 };
        let i = match self.free.pop() {
            Some(i) => {
                self.slots[i as usize] = slot;
                i
            }
            None => {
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
        match load_texture_file(path) {
            Ok(t) => {
                if is_pixel_art(path) {
                    t.set_filter(FilterMode::Nearest);
                }
                Some(self.insert(key, t, None))
            }
            Err(e) => {
                eprintln!("[select] textura inválida {}: {e}", path.display());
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
        let mut img = crate::preload::image(path).ok()?;
        whiten(&mut img.bytes);
        let t = Texture2D::from_image(&img);
        t.set_filter(if is_pixel_art(path) { FilterMode::Nearest } else { FilterMode::Linear });
        Some(self.insert(key, t, None))
    }

    /// Arquivo de onde `id` veio (`None` = assada ou placeholder).
    fn path_of(&self, id: TextureId) -> Option<PathBuf> {
        self.slots.get(id.0 as usize)?.key.as_deref().map(PathBuf::from).filter(|p| p.is_file())
    }

    fn release(&mut self, id: TextureId) {
        let i = id.0 as usize;
        if i == 0 || i >= self.slots.len() {
            return; // placeholder nunca sai; id inválido é ignorado
        }
        let s = &mut self.slots[i];
        if s.tex.is_none() || s.refs == 0 {
            return; // release duplo: ignorado
        }
        s.refs -= 1;
        if s.refs == 0 {
            s.tex = None;
            s.target = None;
            if let Some(k) = s.key.take() {
                self.by_key.remove(&k);
            }
            self.free.push(id.0);
        }
    }
}

// ---------------------------------------------------------------------------
// Sparrow -> SpriteFrame
// ---------------------------------------------------------------------------

/// Frames de um atlas Sparrow já parseado (sem GPU): `src` = recorte como está na textura,
/// `rotated` preservado, `full` = quadro lógico (ou o tamanho exibido, se o XML não tiver).
pub fn sparrow_frames(parsed: &SparrowAtlas, prefix: &str, tex: TextureId) -> Vec<SpriteFrame> {
    let idxs: Vec<usize> = if prefix.is_empty() { (0..parsed.frames.len()).collect() } else { parsed.frames_with_prefix(prefix) };
    idxs.iter()
        .map(|&i| {
            let f = &parsed.frames[i];
            let (dw, dh) = if f.rotated { (f.height, f.width) } else { (f.width, f.height) };
            SpriteFrame {
                tex,
                src: SRect::new(f.x, f.y, f.width, f.height),
                off: [f.frame_x, f.frame_y],
                full: [f.frame_width.max(dw), f.frame_height.max(dh)],
                rotated: f.rotated,
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Animate -> textura assada
// ---------------------------------------------------------------------------

/// Maior lado da textura assada por animação (16 MiB RGBA no máximo).
pub const BAKE_MAX_TEX: f32 = 2048.0;
/// Quadros únicos assados por animação; acima disso, quadros vizinhos repetem o mesmo
/// recorte (a contagem e o tempo da animação não mudam).
pub const BAKE_MAX_FRAMES: u32 = 64;

/// Plano de assadura (puro, testável): tamanho da célula, grade e qual célula cada
/// quadro usa.
#[derive(Clone, Debug, PartialEq)]
pub struct BakePlan {
    pub origin: Vec2,
    pub cell: Vec2,
    pub cols: u32,
    pub rows: u32,
    /// Quadro da animação desenhado em cada célula.
    pub cell_frames: Vec<u32>,
    /// Célula usada por cada quadro da animação (`len` entradas).
    pub frame_cells: Vec<u32>,
}

impl BakePlan {
    /// `bounds` = caixa (min, max) da animação inteira; `len` = quadros.
    pub fn new(bounds: (Vec2, Vec2), len: u32) -> Option<Self> {
        let (min, max) = bounds;
        let cell = (max - min).ceil().max(vec2(1.0, 1.0)) + vec2(2.0, 2.0); // 1 px de folga em volta
        if cell.x > BAKE_MAX_TEX || cell.y > BAKE_MAX_TEX || len == 0 {
            return None;
        }
        let max_cols = (BAKE_MAX_TEX / cell.x).floor().max(1.0) as u32;
        let max_rows = (BAKE_MAX_TEX / cell.y).floor().max(1.0) as u32;
        let unique = len.min(BAKE_MAX_FRAMES).min(max_cols * max_rows).max(1);
        let cols = unique.min(max_cols);
        let rows = unique.div_ceil(cols);
        let cell_frames: Vec<u32> = (0..unique).map(|c| (c as u64 * len as u64 / unique as u64) as u32).collect();
        let frame_cells: Vec<u32> = (0..len).map(|f| ((f as u64 * unique as u64) / len as u64) as u32).collect();
        Some(Self { origin: min - vec2(1.0, 1.0), cell, cols, rows, cell_frames, frame_cells })
    }

    pub fn texture_size(&self) -> (u32, u32) {
        ((self.cell.x * self.cols as f32) as u32, (self.cell.y * self.rows as f32) as u32)
    }

    pub fn cell_rect(&self, c: u32) -> SRect {
        let (cx, cy) = ((c % self.cols) as f32 * self.cell.x, (c / self.cols) as f32 * self.cell.y);
        SRect::new(cx, cy, self.cell.x, self.cell.y)
    }
}

fn source_len(s: &AnimSource) -> u32 {
    match s {
        AnimSource::Main { len, .. } | AnimSource::Symbol { len, .. } => (*len).max(1),
    }
}

/// Caixa da animação inteira (união dos quadros).
fn source_bounds(atlas: &AnimateAtlas, source: &AnimSource) -> Option<(Vec2, Vec2)> {
    let mut acc: Option<(Vec2, Vec2)> = None;
    for f in 0..source_len(source) {
        if let Some((a, b)) = atlas.bounds(source, f) {
            acc = Some(acc.map_or((a, b), |(mn, mx)| (mn.min(a), mx.max(b))));
        }
    }
    acc
}

/// Resolve o rótulo/símbolo (`""` = linha principal inteira).
pub fn animate_source(atlas: &AnimateAtlas, prefix: &str) -> Option<AnimSource> {
    if prefix.is_empty() { Some(atlas.main_source()) } else { atlas.find(prefix) }
}

// ---------------------------------------------------------------------------
// Tabela de sons (compartilhada com a thread de preview)
// ---------------------------------------------------------------------------

/// `SoundId` -> caminho do arquivo. Escrita só no load; a thread de preview lê no `prepare`.
pub type SoundTable = Arc<Mutex<Vec<PathBuf>>>;

pub fn sound_path(table: &SoundTable, id: SoundId) -> Option<PathBuf> {
    let g = table.lock().unwrap_or_else(|p| p.into_inner());
    g.get(id.0 as usize).cloned()
}

// ---------------------------------------------------------------------------
// Vfs
// ---------------------------------------------------------------------------

pub struct EngineVfs {
    pub roots: Roots,
    pub gfx: Gfx,
    sounds: SoundTable,
    sound_by_path: HashMap<PathBuf, SoundId>,
    /// Layout dos quadros assados (chave = textura), para reaproveitar enquanto ela viver.
    baked: HashMap<Box<str>, Box<[SpriteFrame]>>,
    /// Quantos `load_*` falharam (diagnóstico de primeira subida).
    pub misses: u32,
}

impl EngineVfs {
    /// Precisa da janela aberta (cria texturas).
    pub fn new(roots: Roots) -> Self {
        Self {
            roots,
            gfx: Gfx::new(),
            sounds: Arc::default(),
            sound_by_path: HashMap::new(),
            baked: HashMap::new(),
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
                eprintln!("[select] atlas inválido {}: {e}", xml.display());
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

    /// Assa o rótulo/símbolo `prefix` de um atlas do Animate em uma textura (grade de quadros).
    fn animate(&mut self, dir: &Path, prefix: &str) -> Option<Box<[SpriteFrame]>> {
        let key: Box<str> = format!("{}#{prefix}", dir.display()).into();
        if let Some(id) = self.gfx.retain_key(&key) {
            if let Some(f) = self.baked.get(&key) {
                debug_assert!(f.iter().all(|fr| fr.tex == id));
                return Some(f.clone());
            }
            self.gfx.release(id);
        }
        let (atlas, images) = match AnimateAtlas::from_dir(dir) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("[select] atlas do Animate inválido {}: {e}", dir.display());
                self.misses += 1;
                return None;
            }
        };
        let source = animate_source(&atlas, prefix)?;
        let len = source_len(&source);
        let Some(plan) = source_bounds(&atlas, &source).and_then(|b| BakePlan::new(b, len)) else {
            eprintln!("[select] '{}' ({prefix}): animação vazia ou grande demais para assar", dir.display());
            self.misses += 1;
            return None;
        };
        let Some(rt) = bake_pages(&atlas, &images, &source, std::slice::from_ref(&plan)).and_then(|mut v| v.pop()) else {
            self.misses += 1;
            return None;
        };
        let tex = self.gfx.insert(key.clone(), rt.texture.clone(), Some(rt));
        let frames: Box<[SpriteFrame]> = plan
            .frame_cells
            .iter()
            .map(|&c| SpriteFrame { tex, src: plan.cell_rect(c), off: [0.0, 0.0], full: [plan.cell.x, plan.cell.y], rotated: false })
            .collect();
        self.baked.insert(key, frames.clone());
        Some(frames)
    }
}

/// Desenha os quadros de cada plano numa textura própria (os spritemaps são lidos uma vez só). `None` = imagem ruim.
fn bake_pages(atlas: &AnimateAtlas, images: &[PathBuf], source: &AnimSource, plans: &[BakePlan]) -> Option<Vec<RenderTarget>> {
    let mut textures = Vec::with_capacity(images.len());
    for img in images {
        textures.push(load_texture_file(img).map_err(|e| eprintln!("[select] {e}")).ok()?);
    }
    let sprite = AnimateSprite { atlas: atlas.clone(), textures, player: AtlasPlayer::default() };
    let pages = plans.iter().map(|plan| {
        let (tw, th) = plan.texture_size();
        let rt = render_target(tw, th);
        rt.texture.set_filter(FilterMode::Linear);
        // zoom.y positivo com render target: a textura sai de pé (linha 0 = topo).
        let cam = Camera2D {
            target: vec2(tw as f32 * 0.5, th as f32 * 0.5),
            zoom: vec2(2.0 / tw as f32, 2.0 / th as f32),
            render_target: Some(rt.clone()),
            ..Default::default()
        };
        push_camera_state();
        set_camera(&cam);
        clear_background(Color::new(0.0, 0.0, 0.0, 0.0));
        for (c, &f) in plan.cell_frames.iter().enumerate() {
            let r = plan.cell_rect(c as u32);
            let t = Affine([1.0, 0.0, 0.0, 1.0, r.x - plan.origin.x, r.y - plan.origin.y]);
            sprite.draw_source_frame(source, f, t, WHITE);
        }
        set_default_camera(); // descarrega os draws no render target
        pop_camera_state();
        rt
    });
    Some(pages.collect())
}

impl RigHost for EngineVfs {
    fn retain(&mut self, key: &str) -> Option<TextureId> {
        self.gfx.retain_key(key)
    }
    fn map(&mut self, path: &Path, white: bool) -> Option<TextureId> {
        if white { self.gfx.acquire_white(path) } else { self.gfx.acquire(path) }
    }
    fn bake(&mut self, atlas: &AnimateAtlas, images: &[PathBuf], source: &AnimSource, pages: &[(String, BakePlan)]) -> Option<Vec<TextureId>> {
        let plans: Vec<BakePlan> = pages.iter().map(|(_, p)| p.clone()).collect();
        let baked = bake_pages(atlas, images, source, &plans)?;
        Some(pages.iter().zip(baked).map(|((key, _), rt)| self.gfx.insert(key.as_str().into(), rt.texture.clone(), Some(rt))).collect())
    }
    fn drop_texture(&mut self, id: TextureId) {
        self.gfx.release(id);
    }
}

impl Vfs for EngineVfs {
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
        // Sem atlas: o AssetBank tenta `load_texture` (PNG simples).
        self.roots.atlases(atlas).into_iter().find_map(|source| match source {
            AtlasSource::Sparrow(xml) => self.sparrow(&xml, atlas, prefix),
            AtlasSource::Animate(dir) => self.animate(&dir, prefix),
        })
    }

    fn load_font(&mut self, logical: &str) -> Option<FontId> {
        let path = self.roots.font_file(logical)?;
        let bytes = std::fs::read(&path).ok()?;
        match load_ttf_font_from_bytes(&bytes) {
            Ok(font) => {
                let slot = Some(font);
                let id = match self.gfx.free_fonts.pop() {
                    Some(i) => {
                        self.gfx.fonts[i as usize] = slot;
                        i
                    }
                    None => {
                        self.gfx.fonts.push(slot);
                        (self.gfx.fonts.len() - 1) as u32
                    }
                };
                Some(FontId(id))
            }
            Err(e) => {
                eprintln!("[select] fonte inválida {}: {e}", path.display());
                None
            }
        }
    }

    fn load_rig(&mut self, atlas: &str, labels: &[&str], mark: RigMark) -> Option<Rig> {
        let dirs = self.roots.animate_dirs(atlas);
        super::rig::load(self, dirs, labels, mark)
    }

    fn text_width(&self, font: FontId, size: f32, s: &str) -> f32 {
        measure_text(s, self.gfx.font(font), size.round().clamp(4.0, 200.0) as u16, 1.0).width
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
        // Layout assado cuja textura morreu: some junto (re-assa se pedirem de novo).
        let gfx = &self.gfx;
        self.baked.retain(|k, _| gfx.by_key.contains_key(k));
    }

    fn release_font(&mut self, id: FontId) {
        let i = id.0 as usize;
        if i != 0 && i < self.gfx.fonts.len() && self.gfx.fonts[i].is_some() {
            self.gfx.fonts[i] = None;
            self.gfx.free_fonts.push(id.0);
        }
    }

    fn placeholder_texture(&mut self) -> TextureId {
        TextureId(0)
    }

    fn default_font(&mut self) -> FontId {
        FontId(0)
    }

    fn texture_size(&self, id: TextureId) -> (f32, f32) {
        self.gfx.texture(id).map_or((8.0, 8.0), |t| (t.width(), t.height()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bake_plan_caps_unique_frames_but_keeps_length() {
        let p = BakePlan::new((vec2(-10.0, -20.0), vec2(290.0, 380.0)), 1501).unwrap();
        assert_eq!(p.frame_cells.len(), 1501);
        assert!(p.cell_frames.len() as u32 <= BAKE_MAX_FRAMES);
        let (w, h) = p.texture_size();
        assert!(w as f32 <= BAKE_MAX_TEX && h as f32 <= BAKE_MAX_TEX);
        assert_eq!(p.frame_cells[0], 0);
        assert_eq!(*p.frame_cells.last().unwrap() as usize, p.cell_frames.len() - 1);
        // Origem com 1 px de folga: o quadro (min) cai em (1,1) da célula.
        assert_eq!(p.origin, vec2(-11.0, -21.0));
    }

    #[test]
    fn bake_plan_rejects_huge_frames() {
        assert!(BakePlan::new((Vec2::ZERO, vec2(5000.0, 10.0)), 3).is_none());
    }

    #[test]
    fn sparrow_rotated_keeps_texture_rect() {
        let xml = r#"<TextureAtlas imagePath="a.png">
            <SubTexture name="x0000" x="10" y="20" width="30" height="40" rotated="true" frameX="-1" frameY="-2" frameWidth="44" frameHeight="34"/>
            <SubTexture name="y0000" x="0" y="0" width="8" height="6"/>
        </TextureAtlas>"#;
        let a = SparrowAtlas::parse(xml).unwrap();
        let f = sparrow_frames(&a, "x", TextureId(3));
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].src, SRect::new(10.0, 20.0, 30.0, 40.0));
        assert!(f[0].rotated);
        assert_eq!(f[0].display_size(), [40.0, 30.0]);
        assert_eq!(f[0].off, [-1.0, -2.0]);
        assert_eq!(f[0].full, [44.0, 34.0]);
        let g = sparrow_frames(&a, "y", TextureId(3));
        assert_eq!((g[0].rotated, g[0].full), (false, [8.0, 6.0]));
    }
}
