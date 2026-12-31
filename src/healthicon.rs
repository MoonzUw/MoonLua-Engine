//! Ícones de vida dos personagens (`images/icons/icon-<id>.png`), como no FNF:
//!
//! - A imagem tem quadros de 150x150 lado a lado: 1 quadro (só normal) ou
//!   2 (normal + perdendo). `icon-face` é usado se o do personagem faltar.
//! - O jogador fica à direita do ponto de divisão da barra, espelhado; o
//!   oponente à esquerda. Os dois encostam nele sem se cobrir (no FNF cada um
//!   passa 26 px do ponto, e ícones largos ficam empilhados).
//! - Um quadro que não é quadrado (300x200, 312x132 dos mods da Psych) fica com 150 de largura e a altura na proporção dele.
//! - "Perdendo": jogador com vida < 20%, oponente com a vida do jogador > 80%.
//! - "Bump" de escala 1.2 a cada beat, voltando a 1.
//!
//! O script de um personagem do V-Slice pode trocar o ícone por quadros de uma folha (`iconP2.frames = getSparrowAtlas(...)`):
//! ele vem antes do `icon-<id>.png`. Ordem completa em [`HealthIcon2D::load_for`]. Sem imagem nenhuma, desenha um círculo na
//! cor do personagem.

use crate::assets;
use crate::gfx::{Blend, RenderList, SpriteParams, Tex, TextureStore};
use crate::noteskin::SkinTexture;
use crate::sparrow::{frame_draw, load_tex_filter, pixel_filter, SparrowAtlas, SparrowFrame};
use crate::stage_setup::IconArt;
use macroquad::prelude::*;
use std::path::PathBuf;

/// Lado de um quadro de ícone.
pub const ICON_SIZE: f32 = 150.0;
/// Altura máxima, em larguras.
const ICON_TALLEST: f32 = 1.5;

/// Quantos quadros quadrados cabem na imagem (1..=3).
pub fn icon_frames(width: f32, height: f32) -> u32 {
    if height <= 0.0 { 1 } else { ((width / height).round() as u32).clamp(1, 3) }
}

/// Quadro a desenhar: 1 (perdendo) só se a imagem tiver esse quadro.
pub fn icon_frame(frames: u32, losing: bool) -> u32 {
    if losing && frames >= 2 { 1 } else { 0 }
}

/// Tamanho na tela de um quadro de `w` por `h`: a largura de sempre, sem achatar. Um quadro muito alto encolhe inteiro.
pub fn icon_size(w: f32, h: f32) -> [f32; 2] {
    if !(w > 0.0 && h > 0.0) {
        return [ICON_SIZE; 2];
    }
    let tall = h / w;
    let k = (ICON_TALLEST / tall).min(1.0);
    [ICON_SIZE * k, ICON_SIZE * tall * k]
}

/// Fração de vida do jogador (0..1) -> (jogador perdendo, oponente perdendo).
pub fn losing_state(health_percent: f32) -> (bool, bool) {
    (health_percent < 0.2, health_percent > 0.8)
}

/// Ícone de vida, genérico na textura (ver [`HealthIcon2D`]).
pub struct HealthIconOf<T> {
    pub id: String,
    texture: Option<T>,
    frames: u32,
    /// Quadros normal e perdendo de uma folha. `None` = quadros de 150 px lado a lado.
    sheet: Option<Box<[SparrowFrame; 2]>>,
    /// Cor do círculo de fallback.
    pub color: Color,
    pub scale: f32,
}

/// Ícone do contrato [`crate::gfx`] (os dois backends).
pub type HealthIcon2D = HealthIconOf<Tex>;

/// O primeiro `icon-<id>.png` que `find` acha: o do id, os das versões mais genéricas dele (`bf-car` -> `bf`) e o `icon-face`.
fn icon_path(id: &str, find: &dyn Fn(&str) -> Option<PathBuf>) -> Option<PathBuf> {
    // Os XML da Codename dão o nome do arquivo inteiro (`icon-hypno`, `Hypno2`) ou o de uma pasta com o ícone dentro.
    let exact = if id.starts_with("icon-") { find(&format!("icons/{id}")) } else { None };
    let own = exact.or_else(|| crate::character::variant_chain(id).find_map(|n| find(&format!("icons/icon-{n}"))));
    let own = own.or_else(|| find(&format!("icons/{id}"))).or_else(|| find(&format!("icons/{id}/icon")));
    own.or_else(|| {
        crate::song::warn_once(format!("[icon] WARN falta=\"images/icons/icon-{id}.png\" procurado=\"{}\" ação=\"icon-face\" (ou diga onde ele está em data/icons.json)", assets::searched(&format!("images/icons/icon-{id}.png"))));
        find("icons/icon-face")
    })
}

/// Um ícone que o mod não traz como `icon-<id>.png`, dito em `data/icons.json` (do mod ou do overlay dele).
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Listed {
    /// Imagem em `images/`, com ou sem XML.
    image: String,
    /// Prefixos do quadro normal e do de quem perde.
    #[serde(default)]
    idle: Option<String>,
    #[serde(default)]
    losing: Option<String>,
    /// Um pedaço do quadro: `[x, y, largura, altura]`.
    #[serde(default)]
    clip: Option<[f32; 4]>,
}

/// O ícone de `id` (nome do ícone ou do personagem) no primeiro `data/icons.json` que o tem.
pub(crate) fn listed(id: &str) -> Option<IconArt> {
    assets::find_all("data/icons.json").iter().find_map(|p| {
        let all: std::collections::BTreeMap<String, serde_json::Value> = serde_json::from_str(&assets::read_text(p).ok()?)
            .map_err(|e| crate::song::warn_once(format!("[icon] WARN arquivo=\"{}\" motivo=\"{e}\" ação=ignorado", p.display())))
            .ok()?;
        let own = all.into_iter().find(|(k, _)| k.eq_ignore_ascii_case(id))?.1;
        let l: Listed = serde_json::from_value(own).map_err(|e| crate::song::warn_once(format!("[icon] WARN arquivo=\"{}\" ícone=\"{id}\" motivo=\"{e}\" ação=ignorado", p.display()))).ok()?;
        Some(IconArt { image: l.image, idle: l.idle, losing: l.losing, clip: l.clip })
    })
}

/// O pedaço `[x, y, largura, altura]` de um quadro, em pixels dele (as margens cortadas do atlas contam).
fn cut(f: &SparrowFrame, [x, y, w, h]: [f32; 4]) -> SparrowFrame {
    if f.rotated || !(w > 0.0 && h > 0.0) {
        return f.clone();
    }
    // Onde o desenho começa dentro do quadro inteiro.
    let (ox, oy) = (-f.frame_x, -f.frame_y);
    let (l, t) = ((x - ox).clamp(0.0, f.width), (y - oy).clamp(0.0, f.height));
    let (r, b) = ((x + w - ox).clamp(l, f.width), (y + h - oy).clamp(t, f.height));
    SparrowFrame { x: f.x + l, y: f.y + t, width: r - l, height: b - t, frame_x: x - ox - l, frame_y: y - oy - t, frame_width: w, frame_height: h, ..f.clone() }
}

/// Os quadros normal e perdendo de `art` numa folha. Falta um: vale o outro.
fn sheet_frames(atlas: &SparrowAtlas, art: &IconArt) -> Option<[SparrowFrame; 2]> {
    let frame = |p: &Option<String>| atlas.frames.get(*atlas.frames_with_prefix(p.as_deref()?).first()?).cloned();
    let frame = |p: &Option<String>| frame(p).map(|f| art.clip.map_or_else(|| f.clone(), |c| cut(&f, c)));
    let (idle, losing) = (frame(&art.idle), frame(&art.losing));
    let normal = idle.clone().or_else(|| losing.clone())?;
    Some([normal, losing.or(idle)?])
}

/// Desenha o quadro `f` de `image`, `k` vezes menor, na casa `n` de `out` (casas `cell`, lado a lado): cada ponto é a média do pedaço
/// que ele cobre, pesada pela opacidade.
fn shrink(image: &Image, f: &SparrowFrame, k: f32, cell: [usize; 2], out: &mut [u8], n: usize) {
    let (stride, wide) = (usize::from(image.width) * 4, cell[0] * 2 * 4);
    let (ox, oy) = (-f.frame_x, -f.frame_y);
    let span = |i: usize, off: f32, len: f32| {
        let (a, b) = (i as f32 / k - off, (i + 1) as f32 / k - off);
        (a.max(0.0).floor() as usize, b.min(len).ceil().max(0.0) as usize)
    };
    for y in 0..cell[1] {
        let (y0, y1) = span(y, oy, f.height);
        for x in 0..cell[0] {
            let (x0, x1) = span(x, ox, f.width);
            let (mut sum, mut seen) = ([0u32; 4], 0u32);
            for sy in y0..y1 {
                let row = (f.y as usize + sy) * stride;
                for sx in x0..x1 {
                    let i = row + (f.x as usize + sx) * 4;
                    let Some(p) = image.bytes.get(i..i + 4) else { continue };
                    let a = u32::from(p[3]);
                    (0..3).for_each(|c| sum[c] += u32::from(p[c]) * a);
                    sum[3] += a;
                    seen += 1;
                }
            }
            let to = y * wide + (n * cell[0] + x) * 4;
            if let (Some(p), true) = (out.get_mut(to..to + 4), sum[3] > 0) {
                (0..3).for_each(|c| p[c] = (sum[c] / sum[3]) as u8);
                p[3] = (sum[3] / seen.max(1)) as u8;
            }
        }
    }
}

impl<T: SkinTexture> HealthIconOf<T> {
    /// Sem textura (testes / fallback).
    pub fn placeholder(id: &str, color: Color) -> Self {
        Self { id: id.into(), texture: None, frames: 1, sheet: None, color, scale: 1.0 }
    }

    fn with_texture(id: &str, color: Color, tex: Option<T>) -> Self {
        let mut icon = Self::placeholder(id, color);
        if let Some(tex) = tex {
            let (w, h) = tex.size();
            icon.frames = icon_frames(w, h);
            icon.texture = Some(tex);
        }
        icon
    }

    pub fn has_texture(&self) -> bool {
        self.texture.is_some()
    }

    pub fn bump(&mut self) {
        self.scale = 1.2;
    }

    pub fn update(&mut self, dt: f32) {
        // FNF: lerp(1, scale, exp(-dt * 9)).
        self.scale = 1.0 + (self.scale - 1.0) * (-dt * 9.0).exp();
    }

    /// Canto + parâmetros do quadro centrado em `center` (`None` = sem textura: círculo).
    fn quad(&self, center: Vec2, losing: bool, flip_x: bool) -> Option<(&T, Vec2, SpriteParams)> {
        let tex = self.texture.as_ref()?;
        if let Some(sheet) = &self.sheet {
            // No tamanho da folha, sem passar da célula do ícone.
            let (f, cell) = (&sheet[usize::from(losing)], sheet[0].logical_size());
            let scale = self.scale * (ICON_SIZE / cell.x.max(cell.y).max(1.0)).min(1.0);
            let (p, params) = frame_draw(f, center - f.logical_size() * scale / 2.0, scale, flip_x);
            return Some((tex, p, params));
        }
        let (tw, th) = tex.size();
        let fw = tw / self.frames as f32;
        let size = icon_size(fw, th).map(|s| s * self.scale);
        let frame = icon_frame(self.frames, losing) as f32;
        let params =
            SpriteParams { src: Some([frame * fw, 0.0, fw, th]), dest_size: Some(size), flip_x, ..Default::default() };
        Some((tex, vec2(center.x - size[0] / 2.0, center.y - size[1] / 2.0), params))
    }

    /// Círculos do fallback: (raio da borda preta, raio, cor).
    fn circle(&self, losing: bool) -> (f32, f32, Color) {
        let r = 40.0 * self.scale;
        let c = if losing { Color::new(self.color.r * 0.6, self.color.g * 0.6, self.color.b * 0.6, 1.0) } else { self.color };
        (r + 4.0, r, c)
    }
}

impl HealthIcon2D {
    /// `icon-<id>.png`, senão `icon-face.png`, senão círculo, no `store` do contrato.
    pub fn load_with(store: &mut dyn TextureStore, id: &str, color: Color) -> Self {
        Self::load_pixel_with(store, id, color, false)
    }

    /// [`load_with`](Self::load_with), sem suavização para ícones em pixel art (`healthIcon.isPixel`).
    pub fn load_pixel_with(store: &mut dyn TextureStore, id: &str, color: Color, pixel: bool) -> Self {
        let tex = icon_path(id, &assets::find_image).and_then(|p| load_tex_filter(store, &p, pixel_filter(pixel)).map_err(|e| eprintln!("[icon] {e}")).ok());
        Self::with_texture(id, color, tex)
    }

    /// Ícone do personagem `character`: o que o script dele monta, senão [`load_pixel_with`](Self::load_pixel_with). Folha,
    /// animação ou imagem que falte passa para o próximo, com um aviso.
    pub fn load_for(store: &mut dyn TextureStore, character: &str, player: bool, id: &str, color: Color, pixel: bool) -> Self {
        if crate::chart::is_nobody(id) {
            return Self::placeholder(id, color);
        }
        if let Some(art) = listed(id) {
            match Self::load_piece(store, id, &art, color, pixel) {
                Some(icon) => return icon,
                None => crate::song::warn_once(format!("[icon] WARN ícone=\"{id}\" pedido=\"images/{}.png\" quadros=\"{}\" procurado=\"{}\" motivo=\"data/icons.json aponta para o que não existe\" ação=\"o comum\"", art.image, art.idle.as_deref().unwrap_or_default(), assets::searched(&format!("images/{}.png", art.image)))),
            }
        }
        // Pasta da Codename com uma folha e os nomes das animações.
        if let Some(icon) = crate::codename_xml::icon(id).and_then(|a| Self::load_art(store, id, &a, color, pixel)) {
            return icon;
        }
        if let Some(art) = crate::stage_setup::icon_of(character, player) {
            match Self::load_art(store, id, &art, color, pixel) {
                Some(icon) => return icon,
                None => eprintln!("[icon] {character}: `{}` não tem o ícone que o script pede: usando icon-{id}", art.image),
            }
        }
        Self::load_pixel_with(store, id, color, pixel)
    }

    /// Os dois quadros de `art` numa textura do tamanho deles: a folha de um personagem inteiro não ocupa a placa outra vez.
    fn load_piece(store: &mut dyn TextureStore, id: &str, art: &IconArt, color: Color, pixel: bool) -> Option<Self> {
        let png = crate::stage::find_layer_image(&art.image, None)?;
        let image = crate::preload::decode_file(&png).map_err(|e| eprintln!("[icon] {}: {e}", png.display())).ok()?;
        let (iw, ih) = (f32::from(image.width), f32::from(image.height));
        let frames = if art.idle.is_none() && art.losing.is_none() {
            let f = SparrowFrame { name: String::new(), x: 0.0, y: 0.0, width: iw, height: ih, frame_x: 0.0, frame_y: 0.0, frame_width: iw, frame_height: ih, rotated: false };
            let f = art.clip.map_or_else(|| f.clone(), |c| cut(&f, c));
            [f.clone(), f]
        } else {
            sheet_frames(&SparrowAtlas::from_file(png.with_extension("xml")).ok()?, art)?
        };
        let inside = |f: &SparrowFrame| !f.rotated && f.width >= 1.0 && f.height >= 1.0 && f.x >= 0.0 && f.y >= 0.0 && f.x + f.width <= iw && f.y + f.height <= ih;
        if !frames.iter().all(inside) {
            return None;
        }
        let whole = frames.iter().map(|f| f.logical_size()).fold(Vec2::ZERO, |a, b| a.max(b));
        let k = (2.0 * ICON_SIZE / whole.x.max(whole.y)).min(1.0);
        let cell = [(whole.x * k).ceil().max(1.0) as usize, (whole.y * k).ceil().max(1.0) as usize];
        let mut out = vec![0u8; cell[0] * 2 * cell[1] * 4];
        for (n, f) in frames.iter().enumerate() {
            shrink(&image, f, k, cell, &mut out, n);
        }
        let tex = store.upload_rgba(cell[0] as u32 * 2, cell[1] as u32, &out, pixel_filter(pixel)).map_err(|e| eprintln!("[icon] {e}")).ok()?;
        let mut icon = Self::with_texture(id, color, Some(tex));
        let at = |n: usize| {
            let (w, h) = (cell[0] as f32, cell[1] as f32);
            SparrowFrame { name: String::new(), x: n as f32 * w, y: 0.0, width: w, height: h, frame_x: 0.0, frame_y: 0.0, frame_width: w, frame_height: h, rotated: false }
        };
        icon.sheet = Some(Box::new([at(0), at(1)]));
        Some(icon)
    }

    fn load_art(store: &mut dyn TextureStore, id: &str, art: &IconArt, color: Color, pixel: bool) -> Option<Self> {
        let png = crate::stage::find_layer_image(&art.image, None)?;
        // Os quadros antes da textura: uma folha sem eles não chega a ser carregada.
        let whole = art.idle.is_none() && art.losing.is_none();
        let frames = if whole { None } else { Some(sheet_frames(&SparrowAtlas::from_file(png.with_extension("xml")).ok()?, art)?) };
        let tex = load_tex_filter(store, &png, pixel_filter(pixel)).map_err(|e| eprintln!("[icon] {e}")).ok()?;
        // Quadro que sai da imagem apareceria cortado ou vazio.
        let inside = |f: &SparrowFrame| f.width >= 1.0 && f.height >= 1.0 && f.x >= 0.0 && f.y >= 0.0 && f.x + f.width <= tex.w + 1.0 && f.y + f.height <= tex.h + 1.0;
        if frames.as_ref().is_some_and(|f| !f.iter().all(inside)) {
            store.release(tex.id);
            return None;
        }
        let mut icon = Self::with_texture(id, color, Some(tex));
        icon.sheet = Some(Box::new(frames.unwrap_or_else(|| {
            let f = SparrowFrame { name: String::new(), x: 0.0, y: 0.0, width: tex.w, height: tex.h, frame_x: 0.0, frame_y: 0.0, frame_width: tex.w, frame_height: tex.h, rotated: false };
            let f = art.clip.map_or_else(|| f.clone(), |c| cut(&f, c));
            [f.clone(), f]
        })));
        Some(icon)
    }

    /// Desenha centrado em `center`.
    pub fn draw_2d(&self, out: &mut RenderList, center: Vec2, losing: bool, flip_x: bool) {
        if crate::chart::is_nobody(&self.id) {
            return;
        }
        match self.quad(center, losing, flip_x) {
            Some((tex, p, params)) => out.sprite(*tex, p.x, p.y, 0xFFFF_FFFF, &params, Blend::Alpha),
            None => {
                let (rb, r, c) = self.circle(losing);
                out.circle([center.x, center.y], rb, 0x0000_00FF);
                out.circle([center.x, center.y], r, crate::gfx::mq::color_u32(c));
            }
        }
    }

    /// Devolve a textura ao `store`; o ícone vira o círculo de fallback (chamar de novo não faz nada).
    pub fn release(&mut self, store: &mut dyn TextureStore) {
        if let Some(t) = self.texture.take() {
            store.release(t.id);
        }
        self.sheet = None;
        self.frames = 1;
    }
}

/// Ícones do jogador e do oponente.
pub struct HealthIconsOf<T> {
    pub player: HealthIconOf<T>,
    pub opponent: HealthIconOf<T>,
}

/// Ícones do contrato.
pub type HealthIcons2D = HealthIconsOf<Tex>;

/// Centros (oponente, jogador) em volta do ponto de divisão `split` da barra: cada quadro começa nele, em qualquer
/// escala do "bump".
fn icon_centers<T>(icons: &HealthIconsOf<T>, split: f32, center_y: f32) -> (Vec2, Vec2) {
    let ps = ICON_SIZE * icons.player.scale;
    let os = ICON_SIZE * icons.opponent.scale;
    (vec2(split - os / 2.0, center_y), vec2(split + ps / 2.0, center_y))
}

impl<T: SkinTexture> HealthIconsOf<T> {
    pub fn bump(&mut self) {
        self.player.bump();
        self.opponent.bump();
    }

    pub fn update(&mut self, dt: f32) {
        self.player.update(dt);
        self.opponent.update(dt);
    }
}

impl HealthIcons2D {
    /// Desenha em volta do ponto de divisão `split` da barra (y = `center_y`).
    pub fn draw_2d(&self, out: &mut RenderList, split: f32, center_y: f32, health_percent: f32) {
        let (p_losing, o_losing) = losing_state(health_percent);
        let (oc, pc) = icon_centers(self, split, center_y);
        self.opponent.draw_2d(out, oc, o_losing, false);
        self.player.draw_2d(out, pc, p_losing, true);
    }

    /// [`draw_2d`](Self::draw_2d) com o que os scripts pediram: opacidade, altura e lados trocados. `turn`: o sentido da vertical.
    pub fn draw_with(&self, out: &mut RenderList, split: f32, center_y: f32, health_percent: f32, look: &crate::hud_look::HudLook, turn: f32) {
        use crate::stage_setup::HudPart;
        let (p_losing, o_losing) = losing_state(health_percent);
        let (left, right) = icon_centers(self, split, center_y);
        let (pc, oc) = if look.flip { (vec2(split - (right.x - split), center_y), vec2(split + (split - left.x), center_y)) } else { (right, left) };
        for (icon, at, losing, part, faces) in [(&self.opponent, oc, o_losing, HudPart::Opponent, false), (&self.player, pc, p_losing, HudPart::Player, true)] {
            let (p, start) = (look.part(part), out.len());
            icon.draw_2d(out, at + vec2(0.0, p.shift[1] * turn), losing, faces != look.flip);
            out.dim_since(start, p.alpha);
        }
    }

    /// Devolve as texturas ao `store` (os dois viram círculos).
    pub fn release(&mut self, store: &mut dyn TextureStore) {
        self.player.release(store);
        self.opponent.release(store);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_and_losing() {
        assert_eq!(icon_frames(300.0, 150.0), 2);
        assert_eq!(icon_frames(150.0, 150.0), 1);
        assert_eq!(icon_frames(450.0, 150.0), 3);
        assert_eq!(icon_frame(2, true), 1);
        assert_eq!(icon_frame(1, true), 0);
        assert_eq!(icon_frame(2, false), 0);
        assert_eq!(losing_state(0.1), (true, false));
        assert_eq!(losing_state(0.5), (false, false));
        assert_eq!(losing_state(0.9), (false, true));
    }

    /// Os ícones 300x200 e 312x132 do Mario's Madness saíam achatados num quadrado.
    #[test]
    fn icons_keep_their_proportion() {
        let drawn = |w: f32, h: f32| {
            let icon = HealthIcon2D::with_texture("x", WHITE, Some(Tex { id: crate::gfx::TexId(1), w, h }));
            let (_, p, params) = icon.quad(vec2(500.0, 640.0), false, false).unwrap();
            (params.dest_size.unwrap(), params.src.unwrap(), p)
        };
        assert_eq!(drawn(300.0, 150.0), ([150.0, 150.0], [0.0, 0.0, 150.0, 150.0], vec2(425.0, 565.0)));
        assert_eq!(drawn(300.0, 200.0), ([150.0, 200.0], [0.0, 0.0, 150.0, 200.0], vec2(425.0, 540.0)));
        let (size, src, _) = drawn(312.0, 132.0);
        assert!((size[1] / size[0] - 132.0 / 156.0).abs() < 1e-3 && src[2] == 156.0, "{size:?}");
        // Um ícone pequeno cresce como antes; um muito alto não passa por cima da tela.
        assert_eq!(drawn(64.0, 32.0).0, [150.0, 150.0]);
        assert!(icon_size(150.0, 900.0)[1] <= ICON_SIZE * ICON_TALLEST);
        assert_eq!((icon_size(0.0, 10.0), icon_size(f32::NAN, 1.0)), ([150.0; 2], [150.0; 2]));
    }

    /// O ícone do jogador cobria parte do ícone do oponente (Skid e Pump).
    #[test]
    fn icons_never_cover_each_other() {
        let icon = |id: u32| {
            let tex = Tex { id: crate::gfx::TexId(id), w: 300.0, h: 150.0 };
            HealthIcon2D::with_texture("x", WHITE, Some(tex))
        };
        let mut icons = HealthIcons2D { player: icon(1), opponent: icon(2) };
        icons.bump();
        for _ in 0..30 {
            for health in [0.0, 0.1, 0.5, 0.9, 1.0] {
                let split = 400.0 + 480.0 * (1.0 - health);
                let mut out = RenderList::default();
                icons.draw_2d(&mut out, split, 650.0, health);
                let span = |id: u32| {
                    out.cmds().iter().find_map(|c| match c {
                        crate::gfx::RenderCmd::Quad { tex, pos, .. } if tex.0 == id => {
                            let xs = pos.map(|p| p[0]);
                            Some((xs.iter().copied().fold(f32::MAX, f32::min), xs.iter().copied().fold(f32::MIN, f32::max)))
                        }
                        _ => None,
                    })
                };
                let (player, opponent) = (span(1).unwrap(), span(2).unwrap());
                assert!(opponent.1 <= player.0 + 1e-3, "vida {health}: {opponent:?} cobre {player:?}");
                assert!(opponent.1 > split - 1.0 && player.0 < split + 1.0, "continuam colados no ponto de divisão");
            }
            icons.update(1.0 / 60.0);
        }
    }

    /// O ícone do Bendy vem de uma folha citada no script; sem `icon-bendy.png`, aparecia o rosto cinza.
    #[test]
    fn a_script_icon_uses_the_frames_of_its_sheet() {
        let xml = r#"<TextureAtlas><SubTexture name="Bendo instance 10000" x="10" y="20" width="126" height="115"/>
            <SubTexture name="Bravo0000" x="200" y="0" width="300" height="200"/></TextureAtlas>"#;
        let atlas = SparrowAtlas::parse(xml).unwrap();
        let art = |idle: Option<&str>, losing: Option<&str>| IconArt { image: "f".into(), idle: idle.map(Into::into), losing: losing.map(Into::into), clip: None };
        let names = |a: IconArt| sheet_frames(&atlas, &a).map(|f| f.map(|f| f.name));
        assert_eq!(names(art(Some("Bendo instance 1"), Some("Bravo"))).unwrap(), ["Bendo instance 10000", "Bravo0000"]);
        assert_eq!(names(art(Some("Bendo instance 1"), Some("não tem"))).unwrap(), ["Bendo instance 10000"; 2]);
        assert_eq!(names(art(Some("não tem"), None)), None, "passa para o icon-<id>.png");

        let mut icon = HealthIcon2D::with_texture("bendy", WHITE, Some(Tex { id: crate::gfx::TexId(1), w: 1024.0, h: 512.0 }));
        icon.sheet = sheet_frames(&atlas, &art(Some("Bendo instance 1"), Some("Bravo"))).map(Box::new);
        let (_, p, params) = icon.quad(vec2(500.0, 600.0), false, false).unwrap();
        assert_eq!((params.src, params.dest_size, p), (Some([10.0, 20.0, 126.0, 115.0]), Some([126.0, 115.0]), vec2(437.0, 542.5)));
        assert_eq!(icon.quad(Vec2::ZERO, true, false).unwrap().2.src, Some([200.0, 0.0, 300.0, 200.0]));
    }

    #[test]
    fn missing_variants_fall_back_step_by_step() {
        let with = |have: &'static [&'static str]| move |rel: &str| have.contains(&rel).then(|| PathBuf::from(rel));
        let pick = |id: &str, have| icon_path(id, &with(have)).map(|p| p.display().to_string());
        const ALL: &[&str] = &["icons/icon-bf-car", "icons/icon-bf", "icons/icon-face"];
        assert_eq!(pick("bf-car", ALL).as_deref(), Some("icons/icon-bf-car"));
        assert_eq!(pick("bf-car-noite", ALL).as_deref(), Some("icons/icon-bf-car"));
        assert_eq!(pick("bf-dark", ALL).as_deref(), Some("icons/icon-bf"));
        assert_eq!(pick("bendy", ALL).as_deref(), Some("icons/icon-face"));
        assert_eq!(pick("bendy", &[]), None);
        // Nada em disco: o círculo, e o HUD continua desenhando.
        let mut out = RenderList::default();
        HealthIcon2D::placeholder("bendy", WHITE).draw_2d(&mut out, vec2(10.0, 10.0), false, false);
        assert!(!out.is_empty());
    }

    #[test]
    fn bump_decays() {
        let mut i = HealthIcon2D::placeholder("bf", WHITE);
        i.bump();
        assert_eq!(i.scale, 1.2);
        i.update(0.1);
        assert!(i.scale < 1.1 && i.scale > 1.0);
        for _ in 0..60 {
            i.update(1.0 / 60.0);
        }
        assert!((i.scale - 1.0).abs() < 1e-3);
    }
}
