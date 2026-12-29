//! Skin das setas (receptoras, notas e sustains) a partir dos assets do FNF.
//!
//! Ordem de busca (cada parte tem fallback próprio):
//! - notas: `images/notes` (v0.8) e depois `images/NOTE_assets` (legado/Psych);
//! - receptoras: `images/noteStrumline` (v0.8) e depois `images/NOTE_assets`;
//! - sustains: `images/NOTE_hold_assets.png` (v0.8, 8 colunas: corpo e ponta
//!   de cada direção) ou as peças `hold piece`/`hold end` do `NOTE_assets`.
//!
//! Uma música do v0.8 pode pedir outro `noteStyle` (`pixel` na semana 6): [`NoteSkin2D::load_style_with`] lê
//! `data/notestyles/<id>.json` (com os remendos `_merge/` e o `fallback` dele) e a cena usa essa skin só naquela música.
//!
//! O que faltar (arquivo, quadro ou direção) cai nas formas geométricas de
//! [`crate::render`], sem impedir a música de rodar. A resolução dos quadros
//! ([`NoteFrames`]) é pura e testável sem GPU.

use crate::assets;
use crate::chart::Direction;
use crate::gfx::{Blend, RenderList, SpriteParams, Tex, TextureStore};
use crate::sparrow::{load_tex, load_tex_filter, pixel_filter, SparrowAtlas};
use macroquad::prelude::*;
use std::path::Path;

/// Escala das setas no FNF (`noteStyle` funkin: 0.7).
pub const NOTE_SCALE: f32 = 0.7;
/// Quadros por segundo das animações das receptoras (StrumlineNote: 24).
pub const STRUM_FPS: f32 = 24.0;

/// Como o sustain é desenhado (`SustainTrail` do v0.8).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HoldShape {
    pub scale: f32,
    /// Fração da ponta que fica antes do fim do sustain; o resto passa dele.
    pub end_offset: f32,
    /// Onde a ponta é cortada (o fim da imagem é só margem da suavização).
    pub bottom_clip: f32,
    /// `offsets[0]` do `holdNote`: quanto a peça vai para a esquerda. O `offsets[1]` só compensa a diferença entre o
    /// meio da receptora e o da cabeça, que aqui são o mesmo ponto.
    pub offset_x: f32,
}

impl HoldShape {
    /// Peças do `NOTE_assets` antigo: a ponta termina no fim do sustain.
    pub const LEGACY: Self = Self { scale: NOTE_SCALE, end_offset: 1.0, bottom_clip: 1.0, offset_x: 0.0 };
    /// Grade `NOTE_hold_assets` do estilo `funkin`.
    pub const FUNKIN: Self = Self { end_offset: 0.5, bottom_clip: 0.9, ..Self::LEGACY };
}

const DIR_NAMES: [(&str, &str, &str); 4] =
    [("Left", "left", "purple"), ("Down", "down", "blue"), ("Up", "up", "green"), ("Right", "right", "red")];

/// Quadros de uma direção (índices no atlas correspondente).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LaneFrames {
    pub note: Option<usize>,
    pub strum_static: Option<usize>,
    pub press: Vec<usize>,
    pub confirm: Vec<usize>,
    pub confirm_hold: Vec<usize>,
    /// Sustain via atlas Sparrow (legado). O v0.8 usa a grade do `NOTE_hold_assets`.
    pub hold_piece: Option<usize>,
    pub hold_end: Option<usize>,
}

/// Quadros de uma receptora: (static, press, confirm, confirmHold).
pub type StrumFrames = (Option<usize>, Vec<usize>, Vec<usize>, Vec<usize>);

/// Quadros resolvidos por direção, sem textura.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NoteFrames {
    pub lanes: [LaneFrames; 4],
}

fn first_frames(atlas: &SparrowAtlas, candidates: &[String]) -> Vec<usize> {
    let refs: Vec<&str> = candidates.iter().map(String::as_str).collect();
    atlas.resolve_prefix(&refs).map(|p| atlas.frames_with_prefix(&p)).unwrap_or_default()
}

impl NoteFrames {
    /// Quadros de notas (cabeças) em `atlas`.
    pub fn resolve_notes(atlas: &SparrowAtlas) -> [Option<usize>; 4] {
        DIR_NAMES.map(|(cap, _, color)| {
            first_frames(atlas, &[format!("note{cap}"), color.to_string(), format!("{color} instance")])
                .first()
                .copied()
        })
    }

    /// Receptoras: static/press/confirm/confirmHold (v0.8 e legado).
    pub fn resolve_strums(atlas: &SparrowAtlas) -> [StrumFrames; 4] {
        DIR_NAMES.map(|(cap, low, _)| {
            let upper = low.to_uppercase();
            let stat = first_frames(atlas, &[format!("static{cap}"), format!("arrow{upper}")]).first().copied();
            let press = first_frames(atlas, &[format!("press{cap}"), format!("{low} press"), format!("{low} press instance")]);
            let confirm =
                first_frames(atlas, &[format!("confirm{cap}"), format!("{low} confirm"), format!("{low} confirm instance")]);
            let mut hold = first_frames(atlas, &[format!("confirmHold{cap}")]);
            if hold.is_empty() {
                hold = confirm.last().map(|i| vec![*i]).unwrap_or_default();
            }
            (stat, press, confirm, hold)
        })
    }

    /// Peças de sustain no formato Sparrow (`purple hold piece`, `pruple end hold`...).
    pub fn resolve_holds(atlas: &SparrowAtlas) -> [(Option<usize>, Option<usize>); 4] {
        DIR_NAMES.map(|(_, _, color)| {
            let piece = first_frames(atlas, &[format!("{color} hold piece"), format!("{color} hold piece instance")]);
            let mut end_names = vec![format!("{color} hold end"), format!("{color} hold end instance")];
            if color == "purple" {
                // Erro de digitação clássico do FNF, mantido nos assets oficiais.
                end_names.push("pruple end hold".into());
                end_names.push("pruple end hold instance".into());
            }
            let end = first_frames(atlas, &end_names);
            (piece.first().copied(), end.first().copied())
        })
    }

    pub fn lane(&self, dir: Direction) -> &LaneFrames {
        &self.lanes[dir.index()]
    }
}

/// Quadro de uma animação de receptora: `elapsed` em segundos desde o início,
/// segurando o último quadro (ou em loop com `looped`).
pub fn anim_frame(frames: &[usize], elapsed: f32, looped: bool) -> Option<usize> {
    if frames.is_empty() {
        return None;
    }
    let n = (elapsed.max(0.0) * STRUM_FPS) as usize;
    Some(frames[if looped { n % frames.len() } else { n.min(frames.len() - 1) }])
}

/// Colunas da grade `NOTE_hold_assets` do v0.8: corpo = `dir*2`, ponta = `dir*2+1`.
pub fn hold_grid_columns(dir: Direction) -> (usize, usize) {
    (dir.index() * 2, dir.index() * 2 + 1)
}

/// Textura de uma skin. Hoje só o [`Tex`] do contrato [`crate::gfx`] (os dois backends carregam por um
/// [`TextureStore`]); fica genérico para testes e para um backend futuro com handle próprio.
pub trait SkinTexture: Clone {
    /// Largura e altura em pixels.
    fn size(&self) -> (f32, f32);
}

impl SkinTexture for Tex {
    fn size(&self) -> (f32, f32) {
        (self.w, self.h)
    }
}

#[derive(Clone)]
struct Sheet<T> {
    atlas: SparrowAtlas,
    texture: T,
}

fn load_sheet<T>(name: &str, load: &mut dyn FnMut(&Path) -> Result<T, String>) -> Option<Sheet<T>> {
    let (png, xml) = assets::find_sparrow(name);
    let xml = xml?;
    let atlas = match SparrowAtlas::from_file(&xml) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("[noteskin] {}: {e}", xml.display());
            return None;
        }
    };
    let png = png.or_else(|| Some(xml.parent()?.join(atlas.image_path.as_deref()?)).filter(|p| p.exists()))?;
    match load(&png) {
        Ok(texture) => Some(Sheet { atlas, texture }),
        Err(e) => {
            eprintln!("[noteskin] {e}");
            None
        }
    }
}

/// Skin carregada, genérica na textura (ver [`NoteSkin2D`]). Sem nenhum arquivo, todas as
/// partes ficam `None` e o render usa as formas geométricas.
pub struct NoteSkinOf<T> {
    notes: Option<Sheet<T>>,
    strums: Option<Sheet<T>>,
    holds: Option<Sheet<T>>,
    /// Grade do v0.8 (`NOTE_hold_assets.png`, sem XML).
    hold_grid: Option<T>,
    /// Escala da cabeça da nota e das receptoras.
    scales: (f32, f32),
    /// Só para a grade; as peças do Sparrow usam [`HoldShape::LEGACY`].
    grid_shape: HoldShape,
    /// Escala das peças do rabo numa folha.
    hold_scale: f32,
    pub frames: NoteFrames,
}

impl<T> NoteSkinOf<T> {
    /// Do centro do quadro da receptora parada ao meio do desenho dela (o recorte do atlas não é simétrico: até 1,75 px
    /// no `noteStrumline` oficial). Notas e sustains somam isto e caem em cima da receptora. Zero sem receptora.
    pub fn strum_anchor(&self, dir: Direction) -> Vec2 {
        let frame = self.strums.as_ref().zip(self.frames.lane(dir).strum_static).and_then(|(s, i)| s.atlas.frame_clamped(i));
        frame.map_or(Vec2::ZERO, |f| {
            (vec2(-f.frame_x, -f.frame_y) + f.display_size() / 2.0 - f.logical_size() / 2.0) * self.scales.1
        })
    }
}

/// O que cada casa da grade é, linha a linha, com os nomes que uma folha da Psych teria.
const GRID_NOTES: &[&str] = &[
    "arrowLEFT0000", "arrowDOWN0000", "arrowUP0000", "arrowRIGHT0000", "purple0000", "blue0000", "green0000", "red0000",
    "left press0000", "down press0000", "up press0000", "right press0000", "left confirm0000", "down confirm0000", "up confirm0000", "right confirm0000",
    "left confirm0001", "down confirm0001", "up confirm0001", "right confirm0001",
];
const GRID_TAILS: &[&str] = &[
    "purple hold piece0000", "blue hold piece0000", "green hold piece0000", "red hold piece0000", "pruple end hold0000", "blue hold end0000", "green hold end0000",
    "red hold end0000",
];

/// As casas de uma grade de notas sem XML.
pub(crate) fn grid_notes(tex: Tex) -> SparrowAtlas {
    grid_atlas(tex, GRID_NOTES, 5)
}

fn grid_atlas(tex: Tex, names: &[&str], rows: u32) -> SparrowAtlas {
    grid_cells(tex, names, rows, None)
}

fn grid_cells(tex: Tex, names: &[&str], rows: u32, part: Option<[f32; 2]>) -> SparrowAtlas {
    let (w, h) = ((tex.w / 4.0).floor(), (tex.h / rows as f32).floor());
    let [dx, shown] = part.filter(|[x, w2]| *x >= 0.0 && *w2 >= 1.0 && x + w2 <= w).unwrap_or([0.0, w]);
    let sub = |(i, n): (usize, &&str)| format!(r#"<SubTexture name="{n}" x="{}" y="{}" width="{shown}" height="{h}"/>"#, (i % 4) as f32 * w + dx, (i / 4) as f32 * h);
    let xml = format!("<TextureAtlas>{}</TextureAtlas>", names.iter().enumerate().map(sub).collect::<String>());
    SparrowAtlas::parse(&xml).unwrap_or_default()
}

/// Skin do contrato [`crate::gfx`] (texturas de um [`TextureStore`]: `WgpuPainter` ou `MqPainter2D`).
pub type NoteSkin2D = NoteSkinOf<Tex>;

impl<T> Default for NoteSkinOf<T> {
    fn default() -> Self {
        Self {
            notes: None,
            strums: None,
            holds: None,
            hold_grid: None,
            scales: (NOTE_SCALE, NOTE_SCALE),
            grid_shape: HoldShape::FUNKIN,
            hold_scale: NOTE_SCALE,
            frames: NoteFrames::default(),
        }
    }
}

/// Onde desenhar um quadro de skin: canto (para `draw_texture_ex` / [`RenderList::sprite`]) + parâmetros.
pub type FrameQuad = (Vec2, SpriteParams);

impl<T: SkinTexture> NoteSkinOf<T> {
    /// Skin vazia (só geometria). Não precisa de janela.
    pub fn fallback() -> Self {
        Self::default()
    }

    /// Busca das partes da skin (ver o topo do módulo), com o carregador de textura `load` (erro = log + fallback daquela parte).
    fn load_using(load: &mut dyn FnMut(&Path) -> Result<T, String>) -> Self {
        let mut skin = Self::default();
        let legacy = load_sheet("NOTE_assets", load);

        // Notas: v0.8 primeiro; legado se faltar alguma direção.
        for sheet in [load_sheet("notes", load), legacy.clone()].into_iter().flatten() {
            let notes = NoteFrames::resolve_notes(&sheet.atlas);
            if notes.iter().any(Option::is_some) {
                for (lane, n) in skin.frames.lanes.iter_mut().zip(notes) {
                    lane.note = n;
                }
                skin.notes = Some(sheet);
                break;
            }
        }

        for sheet in [load_sheet("noteStrumline", load), legacy.clone()].into_iter().flatten() {
            let strums = NoteFrames::resolve_strums(&sheet.atlas);
            if strums.iter().any(|s| s.0.is_some()) {
                for (lane, (st, press, confirm, hold)) in skin.frames.lanes.iter_mut().zip(strums) {
                    lane.strum_static = st;
                    lane.press = press;
                    lane.confirm = confirm;
                    lane.confirm_hold = hold;
                }
                skin.strums = Some(sheet);
                break;
            }
        }

        // Grade de 8 colunas; um NOTE_hold_assets com XML (mod) cai no Sparrow abaixo (sem carregar a imagem
        // à toa: no contrato isso ocuparia um slot de textura).
        if assets::find_asset("images/NOTE_hold_assets.xml").is_none() {
            skin.hold_grid = assets::find_image("NOTE_hold_assets").and_then(|p| match load(&p) {
                Ok(t) => Some(t),
                Err(e) => {
                    eprintln!("[noteskin] {e}");
                    None
                }
            });
        }
        if skin.hold_grid.is_none() {
            for sheet in [load_sheet("NOTE_hold_assets", load), legacy].into_iter().flatten() {
                let holds = NoteFrames::resolve_holds(&sheet.atlas);
                if holds.iter().any(|h| h.0.is_some()) {
                    for (lane, (piece, end)) in skin.frames.lanes.iter_mut().zip(holds) {
                        lane.hold_piece = piece;
                        lane.hold_end = end;
                    }
                    skin.holds = Some(sheet);
                    break;
                }
            }
        }

        let missing: Vec<&str> = [
            ("notas", skin.notes.is_some()),
            ("receptoras", skin.strums.is_some()),
            ("sustains", skin.hold_grid.is_some() || skin.holds.is_some()),
        ]
        .into_iter()
        .filter(|(_, ok)| !ok)
        .map(|(n, _)| n)
        .collect();
        if !missing.is_empty() {
            eprintln!("[noteskin] sem sprites para {}: usando setas geométricas", missing.join(", "));
        }
        skin
    }

    pub fn has_note(&self, dir: Direction) -> bool {
        self.notes.is_some() && self.frames.lane(dir).note.is_some()
    }

    pub fn has_strum(&self, dir: Direction) -> bool {
        self.strums.is_some() && self.frames.lane(dir).strum_static.is_some()
    }

    pub fn has_hold(&self, dir: Direction) -> bool {
        self.hold_grid.is_some() || (self.holds.is_some() && self.frames.lane(dir).hold_piece.is_some())
    }

    /// Cabeça da nota centrada em `center`. `None` = sem sprite (fallback geométrico); `Some((_, None))` =
    /// quadro fora do atlas (não desenha nada, como antes).
    pub fn note_quad(&self, dir: Direction, center: Vec2) -> Option<(&T, Option<FrameQuad>)> {
        match (&self.notes, self.frames.lane(dir).note) {
            (Some(sheet), Some(i)) => Some((&sheet.texture, frame_centered(&sheet.atlas, i, center, self.scales.0))),
            _ => None,
        }
    }

    /// Quadro qualquer do atlas de receptoras, centrado em `center` (mesmo contrato de [`Self::note_quad`]).
    pub fn strum_quad(&self, index: usize, center: Vec2) -> Option<(&T, Option<FrameQuad>)> {
        self.strums.as_ref().map(|sheet| (&sheet.texture, frame_centered(&sheet.atlas, index, center, self.scales.1)))
    }

    /// Peças do sustain (corpo, ponta). `None` = sem sprite; comprimento zero = `Some` sem peças.
    pub fn hold_quads(&self, dir: Direction, x: f32, start: f32, tail: f32) -> Option<(&T, [Option<FrameQuad>; 2])> {
        if let Some(tex) = &self.hold_grid {
            if (tail - start).abs() < f32::EPSILON {
                return Some((tex, [None, None]));
            }
            let (tw, th) = tex.size();
            let col_w = tw / 8.0;
            let (body, end) = hold_grid_columns(dir);
            let src_body = [body as f32 * col_w, 0.0, col_w, th];
            let src_end = [end as f32 * col_w, 0.0, col_w, th];
            return Some((tex, hold_parts(src_body, src_end, x, start, tail, self.grid_shape)));
        }
        let lane = self.frames.lane(dir);
        let (Some(sheet), Some(piece)) = (&self.holds, lane.hold_piece) else { return None };
        if (tail - start).abs() < f32::EPSILON {
            return Some((&sheet.texture, [None, None]));
        }
        let f = sheet.atlas.frame_clamped(piece)?;
        let src_body = [f.x, f.y, f.width, f.height];
        let src_end = match lane.hold_end {
            Some(e) => sheet.atlas.frame_clamped(e).map_or(src_body, |f| [f.x, f.y, f.width, f.height]),
            None => src_body,
        };
        Some((&sheet.texture, hold_parts(src_body, src_end, x, start, tail, HoldShape { scale: self.hold_scale, ..HoldShape::LEGACY })))
    }
}

impl NoteSkin2D {
    /// Carrega a skin no `store` do contrato: `MqPainter2D` (build padrão, precisa da janela), `WgpuPainter`
    /// (host wgpu) ou um store falso (testes).
    pub fn load_with(store: &mut dyn TextureStore) -> Self {
        Self::load_using(&mut |p| load_tex(store, p).map_err(|e| e.to_string()))
    }

    /// Skin de uma folha só, no formato `NOTE_assets` da Psych (`images/<name>.png` + `.xml`). `None` = usar a comum: a folha não
    /// existe, não abriu ou não tem as quatro direções.
    pub fn load_sheet_with(store: &mut dyn TextureStore, name: &str) -> Option<Self> {
        let no = |why: &str| crate::song::warn_once(format!("[noteskin] WARN folha=\"{name}\": {why}; valem as setas comuns"));
        let Some(png) = crate::stage::find_layer_image(name, None) else {
            no("não existe");
            return None;
        };
        let atlas = SparrowAtlas::from_file(png.with_extension("xml")).map_err(|e| no(&e.to_string())).ok()?;
        let full = NoteFrames::resolve_notes(&atlas).iter().all(Option::is_some) && NoteFrames::resolve_strums(&atlas).iter().all(|s| s.0.is_some());
        if !full {
            no("faltam direções no XML");
            return None;
        }
        let tex = load_tex_filter(store, &png, pixel_filter(false)).map_err(|e| no(&e.to_string())).ok()?;
        Some(Self::from_parts(Some((atlas.clone(), tex)), Some((atlas.clone(), tex)), Some((atlas, tex)), None))
    }

    /// Skin em grade da Psych (`images/<name>.png`, 4 colunas por 5 linhas: receptoras, notas, aperto e dois quadros de acerto; o
    /// rabo em `<name>ENDS.png`, 4 por 2). `tail` é a faixa `[x, largura]` desenhada em cada casa do rabo, quando sobra margem de um
    /// lado só. `None` = usar a comum.
    pub fn load_grid_with(store: &mut dyn TextureStore, name: &str, scale: f32, tail: Option<[f32; 2]>, tails: Option<&str>) -> Option<Self> {
        let no = |why: &str| crate::song::warn_once(format!("[noteskin] WARN grade=\"{name}\": {why}; valem as setas comuns"));
        let mut open = |name: &str| {
            let png = crate::stage::find_layer_image(name, None)?;
            load_tex_filter(store, &png, pixel_filter(true)).map_err(|e| no(&e.to_string())).ok()
        };
        let Some(tex) = open(name) else {
            no("não existe");
            return None;
        };
        let atlas = grid_atlas(tex, GRID_NOTES, 5);
        let ends = tails.map_or_else(|| format!("{name}ENDS"), str::to_owned);
        let tail = open(&ends).map(|t| (grid_cells(t, GRID_TAILS, 2, tail), t));
        let mut skin = Self::from_parts(Some((atlas.clone(), tex)), Some((atlas, tex)), tail, None);
        let scale = if scale.is_finite() && scale > 0.0 { scale } else { 6.0 };
        (skin.scales, skin.hold_scale) = ((scale, scale), scale);
        Some(skin)
    }

    /// Skin do `noteStyle` `id`. `None` = usar a comum: é o estilo `funkin`, o JSON não existe ou nenhuma imagem dele
    /// carregou. Peça que o estilo não define vem do `fallback` dele.
    pub fn load_style_with(store: &mut dyn TextureStore, id: &str) -> Option<Self> {
        if id.eq_ignore_ascii_case("funkin") {
            return None;
        }
        let styles = style_chain(id);
        if styles.is_empty() {
            eprintln!("[noteskin] noteStyle `{id}` não encontrado: usando as setas comuns");
            return None;
        }
        let part = |name: &str| styles.iter().map(|s| &s["assets"][name]).find(|p| p["assetPath"].is_string());
        let num = |v: &serde_json::Value, d: f32| v.as_f64().map(|n| n as f32).filter(|n| n.is_finite()).unwrap_or(d);
        let pixel = |p: &serde_json::Value| p["isPixel"].as_bool().unwrap_or(false);
        let image = |p: &serde_json::Value| crate::stage::find_layer_image(p["assetPath"].as_str()?, None);
        let mut skin = Self::default();
        let sheet = |store: &mut dyn TextureStore, p: &serde_json::Value| -> Option<Sheet<Tex>> {
            let png = image(p)?;
            let atlas = SparrowAtlas::from_file(png.with_extension("xml")).map_err(|e| eprintln!("[noteskin] {e}")).ok()?;
            let texture = load_tex_filter(store, &png, pixel_filter(pixel(p))).map_err(|e| eprintln!("[noteskin] {e}")).ok()?;
            Some(Sheet { atlas, texture })
        };
        let frames = |atlas: &SparrowAtlas, p: &serde_json::Value, key: &str| -> Vec<usize> {
            p["data"][key]["prefix"].as_str().map(|x| atlas.frames_with_prefix(x)).unwrap_or_default()
        };
        if let Some(p) = part("note")
            && let Some(s) = sheet(store, p)
        {
            for (lane, (_, dir, _)) in skin.frames.lanes.iter_mut().zip(DIR_NAMES) {
                lane.note = frames(&s.atlas, p, dir).first().copied();
            }
            skin.scales.0 = num(&p["scale"], 1.0);
            skin.notes = Some(s);
        }
        if let Some(p) = part("noteStrumline")
            && let Some(s) = sheet(store, p)
        {
            for (lane, (_, dir, _)) in skin.frames.lanes.iter_mut().zip(DIR_NAMES) {
                lane.strum_static = frames(&s.atlas, p, &format!("{dir}Static")).first().copied();
                lane.press = frames(&s.atlas, p, &format!("{dir}Press"));
                lane.confirm = frames(&s.atlas, p, &format!("{dir}Confirm"));
                lane.confirm_hold = frames(&s.atlas, p, &format!("{dir}ConfirmHold"));
            }
            skin.scales.1 = num(&p["scale"], 1.0);
            skin.strums = Some(s);
        }
        if let Some(p) = part("holdNote")
            && let Some(png) = image(p)
        {
            let px = pixel(p);
            skin.hold_grid = load_tex_filter(store, &png, pixel_filter(px)).map_err(|e| eprintln!("[noteskin] {e}")).ok();
            let (end_offset, bottom_clip) =
                if px { (1.0, 1.0) } else { (HoldShape::FUNKIN.end_offset, HoldShape::FUNKIN.bottom_clip) };
            skin.grid_shape = HoldShape { scale: num(&p["scale"], 1.0), end_offset, bottom_clip, offset_x: num(&p["offsets"][0], 0.0) };
        }
        if skin.notes.is_none() || skin.strums.is_none() {
            eprintln!("[noteskin] noteStyle `{id}` sem imagens: usando as setas comuns");
            skin.release(store);
            return None;
        }
        Some(skin)
    }

    /// Monta uma skin a partir de partes já carregadas (testes e mods que trazem a skin pronta).
    /// `notes`/`strums`/`holds` = atlas + textura; `hold_grid` = grade de 8 colunas do v0.8.
    pub fn from_parts(
        notes: Option<(SparrowAtlas, Tex)>,
        strums: Option<(SparrowAtlas, Tex)>,
        holds: Option<(SparrowAtlas, Tex)>,
        hold_grid: Option<Tex>,
    ) -> Self {
        let mut skin = Self::default();
        if let Some((atlas, texture)) = notes {
            for (lane, n) in skin.frames.lanes.iter_mut().zip(NoteFrames::resolve_notes(&atlas)) {
                lane.note = n;
            }
            skin.notes = Some(Sheet { atlas, texture });
        }
        if let Some((atlas, texture)) = strums {
            for (lane, (st, press, confirm, hold)) in skin.frames.lanes.iter_mut().zip(NoteFrames::resolve_strums(&atlas)) {
                lane.strum_static = st;
                lane.press = press;
                lane.confirm = confirm;
                lane.confirm_hold = hold;
            }
            skin.strums = Some(Sheet { atlas, texture });
        }
        skin.hold_grid = hold_grid;
        if skin.hold_grid.is_none()
            && let Some((atlas, texture)) = holds
        {
            for (lane, (piece, end)) in skin.frames.lanes.iter_mut().zip(NoteFrames::resolve_holds(&atlas)) {
                lane.hold_piece = piece;
                lane.hold_end = end;
            }
            skin.holds = Some(Sheet { atlas, texture });
        }
        skin
    }

    /// Cabeça da nota no contrato. `false` se não houver sprite.
    pub fn note_2d(&self, out: &mut RenderList, dir: Direction, center: Vec2, color: u32) -> bool {
        match self.note_quad(dir, center) {
            Some((tex, q)) => {
                if let Some((p, params)) = q {
                    out.sprite(*tex, p.x, p.y, color, &params, Blend::Alpha);
                }
                true
            }
            None => false,
        }
    }

    /// Quadro do atlas de receptoras no contrato (cor branca, como no macroquad).
    pub fn strum_frame_2d(&self, out: &mut RenderList, index: usize, center: Vec2) -> bool {
        match self.strum_quad(index, center) {
            Some((tex, q)) => {
                if let Some((p, params)) = q {
                    out.sprite(*tex, p.x, p.y, 0xFFFF_FFFF, &params, Blend::Alpha);
                }
                true
            }
            None => false,
        }
    }

    /// Sustain de `start` (onde começa, já recortado pela receptora) até `tail` (fim do sustain), centrado em `x`.
    /// Com `tail` acima de `start` (downscroll) a peça é desenhada espelhada. A ponta é cortada do lado do corpo
    /// quando falta comprimento, como o `SustainTrail` do FNF.
    pub fn hold_2d(&self, out: &mut RenderList, dir: Direction, x: f32, start: f32, tail: f32, color: u32) -> bool {
        if (tail - start).abs() < f32::EPSILON {
            return true;
        }
        match self.hold_quads(dir, x, start, tail) {
            Some((tex, parts)) => {
                for (p, params) in parts.iter().flatten() {
                    out.sprite(*tex, p.x, p.y, color, params, Blend::Alpha);
                }
                true
            }
            None => false,
        }
    }

    /// Devolve as texturas ao `store` (ids repetidos, como o legado compartilhado, são ignorados pelo store).
    pub fn release(self, store: &mut dyn TextureStore) {
        for t in [self.notes.map(|s| s.texture), self.strums.map(|s| s.texture), self.holds.map(|s| s.texture), self.hold_grid]
            .into_iter()
            .flatten()
        {
            store.release(t.id);
        }
    }
}

/// JSON do estilo `id` e dos `fallback` dele, com os remendos `_merge/` dos mods ativos.
fn style_chain(id: &str) -> Vec<serde_json::Value> {
    let mut out: Vec<serde_json::Value> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    let mut next = Some(id.to_string());
    while let Some(id) = next.take().filter(|i| !i.is_empty() && !i.contains(['/', '\\']) && !seen.contains(i)) {
        let rel = format!("data/notestyles/{id}.json");
        let Some(text) = assets::find_asset(&rel).and_then(|p| std::fs::read_to_string(p).ok()) else { break };
        let json = match crate::json::from_str::<serde_json::Value>(text.trim_start_matches('\u{feff}')) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("[noteskin] {rel}: {e}");
                break;
            }
        };
        let merged = crate::merge::merge_json(json, &assets::mods().merge_files(&rel), |v| Ok::<_, String>(v.clone()));
        let Ok(v) = merged else { break };
        next = v["fallback"].as_str().map(str::to_owned);
        seen.push(id);
        out.push(v);
    }
    out
}

/// Quadro `index` centrado em `center` (com `frameX/frameY` e quadros girados do Sparrow).
pub(crate) fn frame_centered(atlas: &SparrowAtlas, index: usize, center: Vec2, scale: f32) -> Option<FrameQuad> {
    let f = atlas.frame_clamped(index)?;
    let src = Some([f.x, f.y, f.width, f.height]);
    let logical = f.logical_size() * scale;
    let top_left = center - logical / 2.0 + vec2(-f.frame_x, -f.frame_y) * scale;
    let shown = f.display_size() * scale;
    if f.rotated {
        let c = top_left + shown / 2.0;
        let raw = vec2(f.width, f.height) * scale;
        let p = c - raw / 2.0;
        Some((p, SpriteParams {
            src,
            dest_size: Some([raw.x, raw.y]),
            rotation: -std::f32::consts::FRAC_PI_2,
            ..Default::default()
        }))
    } else {
        Some((top_left, SpriteParams { src, dest_size: Some([shown.x, shown.y]), ..Default::default() }))
    }
}

/// Corpo esticado + ponta, como o `SustainTrail`: a ponta começa `end_offset` da altura dela antes do fim do sustain e
/// passa dele até `bottom_clip`. Sustain mais curto que essa parte: a ponta é recortada por cima.
/// `body`/`end` = recortes `[x, y, w, h]`.
fn hold_parts(body: [f32; 4], end: [f32; 4], x: f32, start: f32, tail: f32, shape: HoldShape) -> [Option<FrameQuad>; 2] {
    let flip = tail < start;
    let x = x - shape.offset_x;
    let w = body[2] * shape.scale;
    let end_h = end[3] * shape.scale;
    let (before, after) = (end_h * shape.end_offset, end_h * (shape.bottom_clip - shape.end_offset));
    let len = (tail - start).abs();
    let body_len = (len - before).max(0.0);
    let body_q = (body_len > 0.0).then(|| {
        let y = if flip { start - body_len } else { start };
        (vec2(x - w / 2.0, y), SpriteParams {
            src: Some(body),
            dest_size: Some([w, body_len]),
            flip_y: flip,
            ..Default::default()
        })
    });
    let shown = len.min(before);
    let cut = (before - shown) / shape.scale;
    let ew = end[2] * shape.scale;
    let y = if flip { tail - after } else { tail - shown };
    let end_q = (vec2(x - ew / 2.0, y), SpriteParams {
        src: Some([end[0], end[1] + cut, end[2], end[3] * shape.bottom_clip - cut]),
        dest_size: Some([ew, shown + after]),
        flip_y: flip,
        ..Default::default()
    });
    [body_q, Some(end_q)]
}

#[cfg(test)]
mod tests {
    use super::*;

    const V08_NOTES: &str = r#"<TextureAtlas imagePath="notes.png">
      <SubTexture name="noteDown0001" x="0" y="0" width="157" height="154"/>
      <SubTexture name="noteLeft0001" x="157" y="0" width="154" height="157"/>
      <SubTexture name="noteRight0001" x="0" y="154" width="154" height="157"/>
      <SubTexture name="noteUp0001" x="154" y="157" width="157" height="154"/>
    </TextureAtlas>"#;

    const V08_STRUMS: &str = r#"<TextureAtlas>
      <SubTexture name="staticLeft0001" x="0" y="0" width="10" height="10"/>
      <SubTexture name="pressLeft0002" x="0" y="0" width="10" height="10"/>
      <SubTexture name="pressLeft0001" x="0" y="0" width="10" height="10"/>
      <SubTexture name="confirmLeft0001" x="0" y="0" width="10" height="10"/>
      <SubTexture name="confirmHoldLeft0001" x="0" y="0" width="10" height="10"/>
      <SubTexture name="staticDown0001" x="0" y="0" width="10" height="10"/>
      <SubTexture name="confirmDown0001" x="0" y="0" width="10" height="10"/>
      <SubTexture name="confirmDown0002" x="0" y="0" width="10" height="10"/>
    </TextureAtlas>"#;

    const LEGACY: &str = r#"<TextureAtlas>
      <SubTexture name="purple0000" x="0" y="0" width="10" height="10"/>
      <SubTexture name="arrowLEFT0000" x="0" y="0" width="10" height="10"/>
      <SubTexture name="left press0000" x="0" y="0" width="10" height="10"/>
      <SubTexture name="left confirm0000" x="0" y="0" width="10" height="10"/>
      <SubTexture name="purple hold piece0000" x="0" y="0" width="10" height="10"/>
      <SubTexture name="pruple end hold0000" x="0" y="0" width="10" height="10"/>
      <SubTexture name="red hold piece0000" x="0" y="0" width="10" height="10"/>
    </TextureAtlas>"#;

    #[test]
    fn resolves_v08_notes_and_strums() {
        let notes = NoteFrames::resolve_notes(&SparrowAtlas::parse(V08_NOTES).unwrap());
        assert_eq!(notes, [Some(1), Some(0), Some(3), Some(2)]);

        let strums = NoteFrames::resolve_strums(&SparrowAtlas::parse(V08_STRUMS).unwrap());
        let (st, press, confirm, hold) = &strums[0];
        assert_eq!((*st, press.clone(), confirm.clone(), hold.clone()), (Some(0), vec![2, 1], vec![3], vec![4]));
        // Sem confirmHold: usa o último quadro do confirm.
        assert_eq!(strums[1].3, vec![7]);
        // Direção ausente fica vazia (fallback geométrico).
        assert_eq!(strums[2].0, None);
        assert!(strums[2].1.is_empty());
    }

    #[test]
    fn a_grid_without_xml_is_cut_by_the_psych_order() {
        let tex = |w, h| Tex { id: crate::gfx::TexId(3), w, h };
        let atlas = grid_notes(tex(68.0, 85.0));
        let notes = NoteFrames::resolve_notes(&atlas);
        assert!(notes.iter().all(Option::is_some) && NoteFrames::resolve_strums(&atlas).iter().all(|s| s.0.is_some()));
        let f = atlas.frame_clamped(notes[3].unwrap()).unwrap();
        assert_eq!([f.x, f.y, f.width, f.height], [51.0, 17.0, 17.0, 17.0], "a direita é a última da segunda linha");
        // O rabo: a casa inteira, ou só a faixa pintada dela. Uma faixa que não cabe é ignorada.
        let tail = |part| {
            let a = grid_cells(tex(240.0, 12.0), GRID_TAILS, 2, part);
            let (body, end) = NoteFrames::resolve_holds(&a)[1];
            [body, end].map(|i| a.frame_clamped(i.unwrap()).map(|f| [f.x, f.y, f.width]).unwrap())
        };
        assert_eq!(tail(None), [[60.0, 0.0, 60.0], [60.0, 6.0, 60.0]]);
        assert_eq!(tail(Some([3.0, 25.0])), [[63.0, 0.0, 25.0], [63.0, 6.0, 25.0]]);
        assert_eq!(tail(Some([40.0, 30.0])), tail(None));
    }

    #[test]
    fn resolves_legacy_names() {
        let atlas = SparrowAtlas::parse(LEGACY).unwrap();
        assert_eq!(NoteFrames::resolve_notes(&atlas)[0], Some(0));
        let s = &NoteFrames::resolve_strums(&atlas)[0];
        assert_eq!((s.0, s.1.clone(), s.2.clone()), (Some(1), vec![2], vec![3]));
        let holds = NoteFrames::resolve_holds(&atlas);
        assert_eq!(holds[0], (Some(4), Some(5)));
        assert_eq!(holds[3], (Some(6), None));
        assert_eq!(holds[1], (None, None));
    }

    #[test]
    fn strum_anim_frames() {
        let f = [10, 11, 12, 13];
        assert_eq!(anim_frame(&f, 0.0, false), Some(10));
        assert_eq!(anim_frame(&f, 1.5 / STRUM_FPS, false), Some(11));
        assert_eq!(anim_frame(&f, 10.0, false), Some(13));
        assert_eq!(anim_frame(&f, 5.0 / STRUM_FPS, true), Some(11));
        assert_eq!(anim_frame(&[], 0.0, false), None);
        assert_eq!(hold_grid_columns(Direction::Up), (4, 5));
    }

    #[test]
    fn hold_shapes_match_the_note_styles() {
        let (body, end) = ([0.0, 0.0, 52.0, 100.0], [52.0, 0.0, 52.0, 100.0]);
        let rect = |q: &Option<FrameQuad>| q.as_ref().map(|(p, s)| (p.x, p.y, s.dest_size.unwrap_or_default()[1]));
        // Pixel: ponta inteira antes do fim, 2 px para a esquerda (`offsets` do pixel.json).
        let px = HoldShape { scale: 6.0, end_offset: 1.0, bottom_clip: 1.0, offset_x: 2.0 };
        let [b, e] = hold_parts([0.0, 0.0, 9.0, 6.0], [9.0, 0.0, 9.0, 6.0], 100.0, 0.0, 200.0, px);
        assert_eq!((rect(&b), rect(&e)), (Some((71.0, 0.0, 164.0)), Some((71.0, 164.0, 36.0))));
        // Funkin mais curto que a ponta: sem corpo, e o recorte começa abaixo do topo da ponta.
        let [b, e] = hold_parts(body, end, 0.0, 0.0, 14.0, HoldShape::FUNKIN);
        assert!(b.is_none());
        let src = e.as_ref().and_then(|(_, p)| p.src).unwrap_or_default();
        assert!((src[1] - 30.0).abs() < 1e-3 && (src[1] + src[3] - 90.0).abs() < 1e-3, "{src:?}");
        assert!((rect(&e).unwrap_or_default().2 - 42.0).abs() < 1e-3);
    }

    #[test]
    fn fallback_skin_has_nothing() {
        let s = NoteSkin2D::fallback();
        for d in Direction::ALL {
            assert!(!s.has_note(d) && !s.has_strum(d) && !s.has_hold(d));
        }
    }
}
