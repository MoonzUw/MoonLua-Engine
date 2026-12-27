//! Contrato interno de desenho da engine, independente de backend.
//!
//! Os módulos de jogo descrevem o frame numa [`RenderList`] (comandos [`RenderCmd`]) e um backend
//! que implementa [`Painter2D`] desenha a lista. Backends:
//!
//! * [`mq::MqPainter2D`]: macroquad (build padrão). Traduz para `draw_mesh` / `draw_text_ex` / `Camera2D`.
//! * wgpu (`--features wgpu-backend`): o `WgpuPainter` do Select também implementa [`Painter2D`]
//!   (`select_adapter::wgpu_painter`), além de seguir consumindo o `DrawList` do `moonz_select`.
//!
//! Regras do contrato:
//!
//! * **Nada de macroquad aqui** (nem tipos): pontos são `[f32; 2]`, cores `0xRRGGBBAA` (igual ao `moonz_select`).
//! * **Zero alocação por frame** depois do aquecimento: [`RenderList::begin`] só limpa os vetores e a arena de
//!   texto, mantendo a capacidade.
//! * O backend só implementa 6 comandos de desenho, mais o marcador [`RenderCmd::Legacy`]. Os ajudantes ([`RenderList::sprite`], [`RenderList::affine`],
//!   [`RenderList::line`], [`RenderList::circle`]...) calculam os cantos na CPU, com a mesma geometria das funções
//!   do macroquad que eles substituem (`draw_texture_ex`, `draw_line`, `draw_circle`), para o porte ser 1:1.
//! * Coordenadas: área lógica (padrão 1280×720), `y` para baixo. [`RenderCmd::SetView`] escolhe a câmera
//!   (estilo `FlxCamera`); [`RenderCmd::Fade`] sempre cobre a área lógica inteira, ignorando a câmera.
//! * Sem panic: entradas inválidas (NaN, tamanho zero) são descartadas e contadas em [`RenderList::skipped`].
//! * **Fallback explícito**: o que ainda não tem paridade no contrato (personagens do `character.rs`, atlas do
//!   Animate) vira um [`RenderCmd::Legacy`] no ponto exato da ordem de desenho. O backend macroquad chama o
//!   código antigo ali ([`mq::MqPainter2D::submit_with`]); um backend sem macroquad (wgpu) pula e conta o marcador
//!   ([`RenderList::legacy_count`]), então nunca há meia-tela "inventada".

pub mod batch;
pub mod mq;
pub mod pacing;

use std::path::Path;

/// Área lógica padrão (a mesma `VIRTUAL_W × VIRTUAL_H` do `render`).
pub const LOGICAL_HD: [f32; 2] = [1280.0, 720.0];

/// Handle barato de textura. `TexId::WHITE` (0) = branco 1×1 (retângulos e triângulos sólidos).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct TexId(pub u32);

impl TexId {
    pub const WHITE: TexId = TexId(0);
}

/// Textura carregada: id + tamanho em pixels (o layout do jogo usa o tamanho, como `tex.width()` hoje).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tex {
    pub id: TexId,
    pub w: f32,
    pub h: f32,
}

/// Modo de mistura de um quad/triângulo.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Blend {
    #[default]
    Alpha,
    /// `src·a + dst` (`BlendMode.ADD` / `SCREEN` aproximado).
    Additive,
    /// `dst · mix(1, src, a)` (`BlendMode.MULTIPLY`).
    Multiply,
    /// Recorte `Clp`/`Clpb` do Animate: `src·dstA + dst·(1−dstA)`, alfa do destino preservado.
    Masked,
    /// Shader `PureColor` (silhueta branca): `rgba = (a, a, a, a)` com `a = texel.a · cor.a`.
    Silhouette,
    /// Modos que leem o que já está na tela (`overlay`, `hue`...): `mix(dst, f(dst, src), src.a)`.
    /// Cada quad é um lote próprio (o fundo é copiado antes dele): use só em camadas grandes, não em partículas.
    Backdrop(BlendFn),
}

/// Função `f(dst, src)` de [`Blend::Backdrop`] (as mesmas do `customBlend.frag` do FNF v0.8 / W3C).
/// O valor numérico é o que os shaders dos dois backends recebem.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum BlendFn {
    Screen = 0,
    Overlay = 1,
    Darken = 2,
    Lighten = 3,
    HardLight = 4,
    SoftLight = 5,
    ColorDodge = 6,
    ColorBurn = 7,
    Difference = 8,
    Exclusion = 9,
    Subtract = 10,
    Invert = 11,
    Hue = 12,
    Saturation = 13,
    Color = 14,
    Luminosity = 15,
    /// Filtro de cor da câmera: a cor do quad traz os valores ([`crate::color_adjust::ColorAdjust::pack`]). Não é um blend
    /// do OpenFL, então [`Blend::from_name`] não o conhece.
    Adjust = 16,
}

impl Blend {
    /// Nome do OpenFL (`BlendMode.fromString`), como nos JSON de stage. Vazio/`normal` = [`Blend::Alpha`];
    /// `None` = desconhecido ou sem sentido fora de uma camada (`layer`, `alpha`, `erase`, `shader`).
    pub fn from_name(name: &str) -> Option<Self> {
        const FNS: [(&str, BlendFn); 16] = [
            ("screen", BlendFn::Screen),
            ("overlay", BlendFn::Overlay),
            ("darken", BlendFn::Darken),
            ("lighten", BlendFn::Lighten),
            ("hardlight", BlendFn::HardLight),
            ("softlight", BlendFn::SoftLight),
            ("colordodge", BlendFn::ColorDodge),
            ("colorburn", BlendFn::ColorBurn),
            ("difference", BlendFn::Difference),
            ("exclusion", BlendFn::Exclusion),
            ("subtract", BlendFn::Subtract),
            ("invert", BlendFn::Invert),
            ("hue", BlendFn::Hue),
            ("saturation", BlendFn::Saturation),
            ("color", BlendFn::Color),
            ("luminosity", BlendFn::Luminosity),
        ];
        let n = name.trim();
        let is = |s: &str| n.eq_ignore_ascii_case(s);
        if n.is_empty() || is("normal") {
            Some(Self::Alpha)
        } else if is("add") {
            Some(Self::Additive)
        } else if is("multiply") {
            Some(Self::Multiply)
        } else {
            FNS.iter().find(|(s, _)| is(s)).map(|&(_, f)| Self::Backdrop(f))
        }
    }
}

/// Fonte do texto.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FontId {
    /// Fonte padrão atual do jogo (a ProggyClean embutida do macroquad).
    #[default]
    Ui,
    /// `fonts/vcr.ttf` (Select / V-Slice). Sem ela o backend usa [`FontId::Ui`].
    Vcr,
}

/// Filtro de amostragem da textura.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Filter {
    #[default]
    Linear,
    /// Stages pixel (`antialiasing = false` no Flixel).
    Nearest,
}

/// Alinhamento horizontal do texto em relação a `x`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

/// Câmera 2D estilo `FlxCamera`: `center` (mundo) fica no meio da área lógica; `zoom` em torno do centro.
/// `tela = giro((mundo − center) · zoom) + logical / 2`, com o giro em torno do centro.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub center: [f32; 2],
    pub zoom: f32,
    /// Radianos, sentido horário na tela (o `angle` da `FlxCamera`).
    pub angle: f32,
}

impl View {
    /// Câmera da tela (HUD sem bump) para a área lógica `logical`.
    pub fn screen(logical: [f32; 2]) -> Self {
        Self { center: [logical[0] * 0.5, logical[1] * 0.5], zoom: 1.0, angle: 0.0 }
    }

    /// HUD com zoom em torno do centro da tela (bump do compasso).
    pub fn hud(logical: [f32; 2], zoom: f32) -> Self {
        Self { zoom, ..Self::screen(logical) }
    }

    /// Mundo → coordenadas lógicas da tela.
    pub fn apply(&self, p: [f32; 2], logical: [f32; 2]) -> [f32; 2] {
        let d = [(p[0] - self.center[0]) * self.zoom, (p[1] - self.center[1]) * self.zoom];
        let d = if self.angle == 0.0 {
            d
        } else {
            let (sin, cos) = self.angle.sin_cos();
            [d[0] * cos - d[1] * sin, d[0] * sin + d[1] * cos]
        };
        [d[0] + logical[0] * 0.5, d[1] + logical[1] * 0.5]
    }
}

/// Os 6 comandos que um backend precisa saber desenhar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RenderCmd {
    /// Limpa o alvo inteiro (não só a área lógica).
    Clear { color: u32 },
    /// Troca a câmera dos comandos seguintes (até o próximo `SetView`).
    SetView(View),
    /// Quad texturizado: cantos em sentido horário a partir do "topo-esquerda" do recorte; `uv` em **pixels**
    /// da textura; uma cor por canto (degradês). `tex == TexId::WHITE` = sólido.
    Quad { tex: TexId, pos: [[f32; 2]; 4], uv: [[f32; 2]; 4], color: [u32; 4], blend: Blend },
    /// Triângulo sólido.
    Tri { pos: [[f32; 2]; 3], color: u32, blend: Blend },
    /// Texto da arena (`start..start+len`). `y` = **linha de base** (como `draw_text` do macroquad).
    Text { font: FontId, size: f32, x: f32, y: f32, color: u32, align: Align, start: u32, len: u32 },
    /// Retângulo na área lógica inteira, ignorando a câmera (transições, fade para os resultados).
    Fade { color: u32 },
    /// Marcador de fallback: o elemento `slot` (definido pela tela) ainda não tem paridade no contrato.
    /// `args` = parâmetros livres da tela (posição, escala...). O macroquad desenha com o código antigo neste
    /// ponto; backends sem macroquad não desenham nada (e contam).
    Legacy { slot: u16, args: [f32; 3] },
}

/// Parâmetros de [`RenderList::sprite`]: os mesmos de `DrawTextureParams` do macroquad.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SpriteParams {
    /// Recorte `[x, y, w, h]` em pixels; `None` = textura inteira.
    pub src: Option<[f32; 4]>,
    /// Tamanho exibido; `None` = tamanho do recorte.
    pub dest_size: Option<[f32; 2]>,
    /// Rotação em radianos (sentido horário na tela, `y` para baixo), em torno de `pivot`.
    pub rotation: f32,
    pub flip_x: bool,
    pub flip_y: bool,
    /// Pivô **absoluto** da rotação; `None` = centro do retângulo exibido.
    pub pivot: Option<[f32; 2]>,
}

/// Lista de desenho de um frame (vetor de comandos + arena de texto, reaproveitados entre frames).
#[derive(Debug)]
pub struct RenderList {
    cmds: Vec<RenderCmd>,
    arena: String,
    logical: [f32; 2],
    skipped: u32,
    legacy: u32,
}

impl Default for RenderList {
    fn default() -> Self {
        Self::with_capacity(2048, 4096)
    }
}

#[inline]
fn finite2(p: [f32; 2]) -> bool {
    p[0].is_finite() && p[1].is_finite()
}

impl RenderList {
    pub fn with_capacity(cmds: usize, text_bytes: usize) -> Self {
        Self { cmds: Vec::with_capacity(cmds), arena: String::with_capacity(text_bytes), logical: LOGICAL_HD, skipped: 0, legacy: 0 }
    }

    /// Começa um frame com a área lógica `logical` (mantém a capacidade: sem alocar).
    pub fn begin(&mut self, logical: [f32; 2]) {
        self.cmds.clear();
        self.arena.clear();
        self.skipped = 0;
        self.legacy = 0;
        self.logical = if finite2(logical) && logical[0] > 0.0 && logical[1] > 0.0 { logical } else { LOGICAL_HD };
    }

    pub fn logical(&self) -> [f32; 2] {
        self.logical
    }
    pub fn cmds(&self) -> &[RenderCmd] {
        &self.cmds
    }
    pub fn len(&self) -> usize {
        self.cmds.len()
    }
    pub fn is_empty(&self) -> bool {
        self.cmds.is_empty()
    }
    /// Comandos descartados neste frame (coordenadas não finitas, tamanho zero, texto vazio).
    pub fn skipped(&self) -> u32 {
        self.skipped
    }
    /// Marcadores [`RenderCmd::Legacy`] neste frame (elementos sem paridade no contrato).
    pub fn legacy_count(&self) -> u32 {
        self.legacy
    }
    /// `(capacidade de comandos, capacidade da arena)`: estável depois do aquecimento.
    pub fn capacities(&self) -> (usize, usize) {
        (self.cmds.capacity(), self.arena.capacity())
    }
    /// Texto de um comando [`RenderCmd::Text`].
    pub fn text_of(&self, start: u32, len: u32) -> &str {
        let (s, e) = (start as usize, start as usize + len as usize);
        self.arena.get(s..e).unwrap_or("")
    }

    // ---------------------------------------------------------------- comandos crus

    pub fn clear(&mut self, color: u32) {
        self.cmds.push(RenderCmd::Clear { color });
    }

    pub fn view(&mut self, v: View) {
        if finite2(v.center) && v.zoom.is_finite() && v.zoom > 0.0 && v.angle.is_finite() {
            self.cmds.push(RenderCmd::SetView(v));
        } else {
            self.skipped += 1;
        }
    }

    pub fn fade(&mut self, color: u32) {
        if color & 0xFF != 0 {
            self.cmds.push(RenderCmd::Fade { color });
        }
    }

    /// Marca um elemento sem paridade (ver [`RenderCmd::Legacy`]). Argumentos não finitos = descartado.
    pub fn legacy(&mut self, slot: u16, args: [f32; 3]) {
        if args.iter().all(|a| a.is_finite()) {
            self.legacy += 1;
            self.cmds.push(RenderCmd::Legacy { slot, args });
        } else {
            self.skipped += 1;
        }
    }

    /// Quad cru (cantos e `uv` já prontos).
    pub fn quad(&mut self, tex: TexId, pos: [[f32; 2]; 4], uv: [[f32; 2]; 4], color: [u32; 4], blend: Blend) {
        if color.iter().all(|c| c & 0xFF == 0) {
            return;
        }
        if !pos.iter().chain(uv.iter()).all(|p| finite2(*p)) {
            self.skipped += 1;
            return;
        }
        self.cmds.push(RenderCmd::Quad { tex, pos, uv, color, blend });
    }

    pub fn tri(&mut self, a: [f32; 2], b: [f32; 2], c: [f32; 2], color: u32) {
        if color & 0xFF == 0 {
            return;
        }
        if !(finite2(a) && finite2(b) && finite2(c)) {
            self.skipped += 1;
            return;
        }
        self.cmds.push(RenderCmd::Tri { pos: [a, b, c], color, blend: Blend::Alpha });
    }

    /// Texto com a linha de base em `y` (igual ao `draw_text`). O alinhamento usa as métricas do backend.
    #[allow(clippy::too_many_arguments)]
    pub fn text(&mut self, font: FontId, s: &str, x: f32, y: f32, size: f32, color: u32, align: Align) {
        if s.is_empty() || color & 0xFF == 0 {
            return;
        }
        if !(x.is_finite() && y.is_finite() && size.is_finite() && size > 0.0) {
            self.skipped += 1;
            return;
        }
        let (Ok(start), Ok(len)) = (u32::try_from(self.arena.len()), u32::try_from(s.len())) else {
            self.skipped += 1;
            return;
        };
        self.arena.push_str(s);
        self.cmds.push(RenderCmd::Text { font, size, x, y, color, align, start, len });
    }

    // ---------------------------------------------------------------- ajudantes (geometria na CPU)

    /// Retângulo sólido (`draw_rectangle`).
    pub fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, color: u32) {
        self.gradient_v(x, y, w, h, color, color);
    }

    /// Degradê vertical (`FlxGradient`, 90°): `top` em cima, `bottom` embaixo.
    pub fn gradient_v(&mut self, x: f32, y: f32, w: f32, h: f32, top: u32, bottom: u32) {
        if w == 0.0 || h == 0.0 {
            return;
        }
        let pos = [[x, y], [x + w, y], [x + w, y + h], [x, y + h]];
        self.quad(TexId::WHITE, pos, [[0.0; 2]; 4], [top, top, bottom, bottom], Blend::Alpha);
    }

    /// Equivalente ao `draw_texture_ex(tex, x, y, color, params)` do macroquad (mesma ordem de flip, pivô e
    /// rotação), com o modo de mistura `blend`.
    pub fn sprite(&mut self, tex: Tex, x: f32, y: f32, color: u32, p: &SpriteParams, blend: Blend) {
        let [sx, sy, sw, sh] = p.src.unwrap_or([0.0, 0.0, tex.w, tex.h]);
        let [mut w, mut h] = p.dest_size.unwrap_or([sw, sh]);
        if w == 0.0 || h == 0.0 || sw == 0.0 || sh == 0.0 {
            return;
        }
        let (mut x, mut y) = (x, y);
        if p.flip_x {
            x += w;
            w = -w;
        }
        if p.flip_y {
            y += h;
            h = -h;
        }
        let pv = p.pivot.unwrap_or([x + w * 0.5, y + h * 0.5]);
        let (sin, cos) = p.rotation.sin_cos();
        let rot = |cx: f32, cy: f32| {
            let (dx, dy) = (cx - pv[0], cy - pv[1]);
            [dx * cos - dy * sin + pv[0], dx * sin + dy * cos + pv[1]]
        };
        let pos = [rot(x, y), rot(x + w, y), rot(x + w, y + h), rot(x, y + h)];
        let uv = [[sx, sy], [sx + sw, sy], [sx + sw, sy + sh], [sx, sy + sh]];
        self.quad(tex.id, pos, uv, [color; 4], blend);
    }

    /// Recorte `src = [x, y, w, h]` (px) desenhado pela matriz do Flash `m = [a, b, c, d, tx, ty]`
    /// (igual a `animate::Affine::apply`: `x' = a·x + c·y + tx`, `y' = b·x + d·y + ty`).
    pub fn affine(&mut self, tex: TexId, src: [f32; 4], m: [f32; 6], color: u32, blend: Blend) {
        let [sx, sy, sw, sh] = src;
        let uv = [[sx, sy], [sx + sw, sy], [sx + sw, sy + sh], [sx, sy + sh]];
        self.affine_uv(tex, [sw, sh], uv, m, color, blend);
    }

    /// Como [`affine`](Self::affine), com os 4 `uv` explícitos (recortes guardados girados no atlas).
    pub fn affine_uv(&mut self, tex: TexId, size: [f32; 2], uv: [[f32; 2]; 4], m: [f32; 6], color: u32, blend: Blend) {
        let [a, b, c, d, tx, ty] = m;
        let ap = |x: f32, y: f32| [a * x + c * y + tx, b * x + d * y + ty];
        let [w, h] = size;
        let pos = [ap(0.0, 0.0), ap(w, 0.0), ap(w, h), ap(0.0, h)];
        self.quad(tex, pos, uv, [color; 4], blend);
    }

    /// Gira em torno de `pivot` (radianos, sentido horário na tela) os quads e triângulos empilhados desde o
    /// comando `start` (um [`len`](Self::len) guardado antes). É o `angle` do Flixel para um elemento de vários
    /// comandos (pedaços do Animate, formas): a escala já está nos cantos, então o giro vem depois dela.
    /// Texto não gira (o contrato só tem texto alinhado aos eixos).
    pub fn rotate_since(&mut self, start: usize, pivot: [f32; 2], radians: f32) {
        if radians == 0.0 || !radians.is_finite() || !finite2(pivot) {
            return;
        }
        let (sin, cos) = radians.sin_cos();
        let rot = |p: &mut [f32; 2]| {
            let (dx, dy) = (p[0] - pivot[0], p[1] - pivot[1]);
            *p = [dx * cos - dy * sin + pivot[0], dx * sin + dy * cos + pivot[1]];
        };
        for cmd in self.cmds.iter_mut().skip(start) {
            match cmd {
                RenderCmd::Quad { pos, .. } => pos.iter_mut().for_each(rot),
                RenderCmd::Tri { pos, .. } => pos.iter_mut().for_each(rot),
                _ => {}
            }
        }
    }

    /// Espelha na vertical, em torno de `center_y`, os quads e triângulos empilhados desde `start` (o `flipY` do Flixel).
    pub fn flip_y_since(&mut self, start: usize, center_y: f32) {
        let flip = |p: &mut [f32; 2]| p[1] = 2.0 * center_y - p[1];
        for cmd in self.cmds.iter_mut().skip(start) {
            match cmd {
                RenderCmd::Quad { pos, .. } => pos.iter_mut().for_each(flip),
                RenderCmd::Tri { pos, .. } => pos.iter_mut().for_each(flip),
                _ => {}
            }
        }
    }

    /// Linha com espessura (`draw_line`: faixa centrada no segmento).
    pub fn line(&mut self, a: [f32; 2], b: [f32; 2], thickness: f32, color: u32) {
        let (nx, ny) = (a[1] - b[1], b[0] - a[0]);
        let len = (nx * nx + ny * ny).sqrt();
        if len <= f32::EPSILON || thickness.is_nan() || thickness <= 0.0 {
            return;
        }
        let k = thickness * 0.5 / len;
        let (tx, ty) = (nx * k, ny * k);
        let pos = [[a[0] + tx, a[1] + ty], [b[0] + tx, b[1] + ty], [b[0] - tx, b[1] - ty], [a[0] - tx, a[1] - ty]];
        self.quad(TexId::WHITE, pos, [[0.0; 2]; 4], [color; 4], Blend::Alpha);
    }

    /// Círculo cheio (`draw_circle`: polígono de 20 lados).
    pub fn circle(&mut self, c: [f32; 2], r: f32, color: u32) {
        const SIDES: u32 = 20;
        if r.is_nan() || r <= 0.0 {
            return;
        }
        let step = std::f32::consts::TAU / SIDES as f32;
        let mut prev = [c[0] + r, c[1]];
        for i in 1..=SIDES {
            let (s, co) = (i as f32 * step).sin_cos();
            let p = [c[0] + r * co, c[1] + r * s];
            self.tri(c, prev, p, color);
            prev = p;
        }
    }
}

// ---------------------------------------------------------------- traits do backend

/// Erro de carga de textura (nunca panic).
#[derive(Debug, thiserror::Error)]
pub enum GfxError {
    #[error("{path}: {source}")]
    Io { path: String, source: std::io::Error },
    #[error("{path}: imagem inválida ({reason})")]
    Decode { path: String, reason: String },
    #[error("textura {w}×{h} inválida ({reason})")]
    Size { w: u32, h: u32, reason: &'static str },
}

/// Carga/descarga de texturas. Só na carga das telas (pode alocar).
pub trait TextureStore {
    fn load_image(&mut self, path: &Path, filter: Filter) -> Result<Tex, GfxError>;
    fn upload_rgba(&mut self, w: u32, h: u32, rgba: &[u8], filter: Filter) -> Result<Tex, GfxError>;
    /// Troca a imagem de uma textura do mesmo tamanho (vídeo). `false` = o backend não sabe: suba outra.
    fn update_rgba(&mut self, _id: TexId, _w: u32, _h: u32, _rgba: &[u8]) -> bool {
        false
    }
    /// Libera a textura (substitui o `drop` do `Texture2D`). Ids inválidos ou repetidos são ignorados.
    fn release(&mut self, id: TexId);
}

/// Anota as texturas carregadas por [`track`](Self::track) para devolver todas de uma vez (recarga dos menus quando
/// os mods mudam). Só para o que vive até [`release_all`](Self::release_all) no mesmo store.
#[derive(Debug, Default)]
pub struct TexTracker {
    live: Vec<TexId>,
}

impl TexTracker {
    /// Roda `f` com o `store`, anotando o que ela carregar (o que ela mesma devolver sai da lista).
    pub fn track<R>(&mut self, store: &mut dyn TextureStore, f: impl FnOnce(&mut dyn TextureStore) -> R) -> R {
        f(&mut Tracked { store, live: &mut self.live })
    }

    pub fn len(&self) -> usize {
        self.live.len()
    }

    pub fn is_empty(&self) -> bool {
        self.live.is_empty()
    }

    /// Devolve ao `store` tudo que foi anotado. Quem ainda guardar um desses `Tex` precisa ser recarregado.
    pub fn release_all(&mut self, store: &mut dyn TextureStore) {
        for id in self.live.drain(..) {
            store.release(id);
        }
    }
}

struct Tracked<'a> {
    store: &'a mut dyn TextureStore,
    live: &'a mut Vec<TexId>,
}

impl TextureStore for Tracked<'_> {
    fn load_image(&mut self, path: &Path, filter: Filter) -> Result<Tex, GfxError> {
        let t = self.store.load_image(path, filter)?;
        self.live.push(t.id);
        Ok(t)
    }

    fn upload_rgba(&mut self, w: u32, h: u32, rgba: &[u8], filter: Filter) -> Result<Tex, GfxError> {
        let t = self.store.upload_rgba(w, h, rgba, filter)?;
        self.live.push(t.id);
        Ok(t)
    }

    fn release(&mut self, id: TexId) {
        self.live.retain(|t| *t != id);
        self.store.release(id);
    }
}

/// Métricas de texto na CPU (usadas no layout, antes do desenho).
pub trait TextMetrics {
    /// Largura de `s` em unidades lógicas.
    fn measure(&self, font: FontId, size: f32, s: &str) -> f32;
}

/// Backend de desenho: consome a lista do frame (1×/frame). Apresentar o frame é do host
/// (`next_frame().await` no macroquad, `present()` no wgpu).
pub trait Painter2D: TextureStore + TextMetrics {
    fn submit(&mut self, list: &RenderList);
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: Tex = Tex { id: TexId(7), w: 100.0, h: 50.0 };

    fn only_quad(l: &RenderList) -> ([[f32; 2]; 4], [[f32; 2]; 4]) {
        match l.cmds() {
            [RenderCmd::Quad { pos, uv, .. }] => (*pos, *uv),
            other => panic!("esperava 1 quad, veio {other:?}"),
        }
    }

    fn close(a: [[f32; 2]; 4], b: [[f32; 2]; 4]) -> bool {
        a.iter().flatten().zip(b.iter().flatten()).all(|(x, y)| (x - y).abs() < 1e-3)
    }

    #[test]
    fn sprite_plain_src_and_dest() {
        let mut l = RenderList::default();
        let p = SpriteParams { src: Some([10.0, 5.0, 20.0, 10.0]), dest_size: Some([40.0, 20.0]), ..Default::default() };
        l.sprite(T, 1.0, 2.0, 0xFFFF_FFFF, &p, Blend::Alpha);
        let (pos, uv) = only_quad(&l);
        assert!(close(pos, [[1.0, 2.0], [41.0, 2.0], [41.0, 22.0], [1.0, 22.0]]));
        assert!(close(uv, [[10.0, 5.0], [30.0, 5.0], [30.0, 15.0], [10.0, 15.0]]));
    }

    #[test]
    fn sprite_flip_x_mirrors_like_macroquad() {
        let mut l = RenderList::default();
        l.sprite(T, 0.0, 0.0, 0xFFFF_FFFF, &SpriteParams { flip_x: true, ..Default::default() }, Blend::Alpha);
        let (pos, _) = only_quad(&l);
        // macroquad: x += w; w = -w -> o canto do uv (0,0) vai para a direita.
        assert!(close(pos, [[100.0, 0.0], [0.0, 0.0], [0.0, 50.0], [100.0, 50.0]]));
    }

    #[test]
    fn sprite_rotation_around_center_and_pivot() {
        let mut l = RenderList::default();
        let p = SpriteParams { rotation: std::f32::consts::FRAC_PI_2, ..Default::default() };
        l.sprite(T, 0.0, 0.0, 0xFFFF_FFFF, &p, Blend::Alpha);
        let (pos, _) = only_quad(&l);
        // Centro (50, 25); 90° horário: (0,0) -> (75, -25).
        assert!((pos[0][0] - 75.0).abs() < 1e-3 && (pos[0][1] + 25.0).abs() < 1e-3);

        let mut l = RenderList::default();
        let p = SpriteParams { rotation: std::f32::consts::FRAC_PI_2, pivot: Some([0.0, 0.0]), ..Default::default() };
        l.sprite(T, 0.0, 0.0, 0xFFFF_FFFF, &p, Blend::Alpha);
        let (pos, _) = only_quad(&l);
        assert!(close(pos, [[0.0, 0.0], [0.0, 100.0], [-50.0, 100.0], [-50.0, 0.0]]));
    }

    #[test]
    fn rotate_since_matches_sprite_rotation_and_keeps_earlier_commands() {
        let angle = -10f32.to_radians();
        let mut want = RenderList::default();
        want.sprite(T, 5.0, 6.0, 0xFFFF_FFFF, &SpriteParams { rotation: angle, ..Default::default() }, Blend::Alpha);
        let mut l = RenderList::default();
        l.rect(0.0, 0.0, 10.0, 10.0, 0xFFFF_FFFF);
        let mark = l.len();
        l.sprite(T, 5.0, 6.0, 0xFFFF_FFFF, &SpriteParams::default(), Blend::Alpha);
        l.tri([55.0, 31.0], [65.0, 31.0], [55.0, 41.0], 0xFFFF_FFFF);
        l.rotate_since(mark, [55.0, 31.0], angle);
        let (RenderCmd::Quad { pos: first, .. }, RenderCmd::Quad { pos, .. }, RenderCmd::Tri { pos: tri, .. }) =
            (l.cmds()[0], l.cmds()[1], l.cmds()[2])
        else {
            panic!("quad, quad, tri")
        };
        assert_eq!(first[2], [10.0, 10.0], "comandos anteriores ficam como estavam");
        assert!(close(pos, only_quad(&want).0));
        assert_eq!(tri[0], [55.0, 31.0], "o pivô não sai do lugar");
        assert!((tri[1][0] - (55.0 + 10.0 * angle.cos())).abs() < 1e-3 && tri[1][1] < 31.0);
        // Entradas inválidas não estragam a lista.
        let before = l.cmds().to_vec();
        l.rotate_since(0, [0.0, 0.0], f32::NAN);
        l.rotate_since(99, [0.0, 0.0], 1.0);
        assert_eq!(l.cmds(), before);
    }

    #[test]
    fn affine_matches_flash_matrix() {
        let mut l = RenderList::default();
        // Espelho + translação (personagem Animate virado).
        l.affine(TexId(3), [0.0, 0.0, 10.0, 20.0], [-2.0, 0.0, 0.0, 2.0, 100.0, 5.0], 0xFFFF_FFFF, Blend::Masked);
        let (pos, uv) = only_quad(&l);
        assert!(close(pos, [[100.0, 5.0], [80.0, 5.0], [80.0, 45.0], [100.0, 45.0]]));
        assert!(close(uv, [[0.0, 0.0], [10.0, 0.0], [10.0, 20.0], [0.0, 20.0]]));
        assert!(matches!(l.cmds()[0], RenderCmd::Quad { blend: Blend::Masked, .. }));
    }

    #[test]
    fn gradient_colors_per_corner() {
        let mut l = RenderList::default();
        l.gradient_v(0.0, 0.0, 10.0, 10.0, 0xFF00_00FF, 0x0000_FFFF);
        assert!(matches!(l.cmds()[0], RenderCmd::Quad { color: [0xFF00_00FF, 0xFF00_00FF, 0x0000_FFFF, 0x0000_FFFF], .. }));
    }

    #[test]
    fn invalid_input_is_skipped_not_panicking() {
        let mut l = RenderList::default();
        l.rect(f32::NAN, 0.0, 10.0, 10.0, 0xFFFF_FFFF);
        l.text(FontId::Ui, "x", 0.0, f32::INFINITY, 10.0, 0xFFFF_FFFF, Align::Left);
        l.view(View { center: [0.0, 0.0], zoom: 0.0, angle: 0.0 });
        l.rect(0.0, 0.0, 10.0, 10.0, 0xFFFF_FF00); // transparente: some sem contar
        l.circle([0.0, 0.0], -1.0, 0xFFFF_FFFF);
        assert!(l.is_empty());
        assert_eq!(l.skipped(), 3);
    }

    #[test]
    fn line_and_circle_geometry() {
        let mut l = RenderList::default();
        l.line([0.0, 0.0], [10.0, 0.0], 4.0, 0xFFFF_FFFF);
        let (pos, _) = only_quad(&l);
        assert!(close(pos, [[0.0, 2.0], [10.0, 2.0], [10.0, -2.0], [0.0, -2.0]]));
        let mut l = RenderList::default();
        l.circle([5.0, 5.0], 3.0, 0xFFFF_FFFF);
        assert_eq!(l.len(), 20);
    }

    #[test]
    fn text_arena_and_view() {
        let mut l = RenderList::default();
        l.view(View::hud(LOGICAL_HD, 1.03));
        l.text(FontId::Vcr, "SICK!!", 640.0, 300.0, 48.0, 0xFFFF_FFFF, Align::Center);
        l.text(FontId::Ui, "combo", 0.0, 0.0, 20.0, 0xFFFF_FFFF, Align::Left);
        match l.cmds()[2] {
            RenderCmd::Text { start, len, .. } => assert_eq!(l.text_of(start, len), "combo"),
            _ => panic!("esperava texto"),
        }
        let v = View { center: [100.0, 100.0], zoom: 2.0, angle: 0.0 };
        assert_eq!(v.apply([100.0, 100.0], LOGICAL_HD), [640.0, 360.0]);
        assert_eq!(v.apply([110.0, 100.0], LOGICAL_HD), [660.0, 360.0]);
    }

    #[test]
    fn legacy_markers_keep_their_place_and_are_counted() {
        let mut l = RenderList::default();
        l.rect(0.0, 0.0, 1.0, 1.0, 0xFFFF_FFFF);
        l.legacy(3, [10.0, 20.0, 0.5]);
        l.rect(0.0, 0.0, 1.0, 1.0, 0xFFFF_FFFF);
        l.legacy(4, [f32::NAN, 0.0, 1.0]);
        assert_eq!(l.legacy_count(), 1);
        assert_eq!(l.skipped(), 1);
        assert!(matches!(l.cmds()[1], RenderCmd::Legacy { slot: 3, args: [10.0, 20.0, 0.5] }));
        l.begin(LOGICAL_HD);
        assert_eq!(l.legacy_count(), 0);
    }

    #[test]
    fn begin_keeps_capacity_zero_alloc_after_warmup() {
        let mut l = RenderList::with_capacity(8, 16);
        for _ in 0..3 {
            l.begin(LOGICAL_HD);
            for i in 0..200 {
                l.rect(i as f32, 0.0, 1.0, 1.0, 0xFFFF_FFFF);
                l.text(FontId::Ui, "abc", 0.0, 0.0, 10.0, 0xFFFF_FFFF, Align::Left);
            }
        }
        let caps = l.capacities();
        l.begin(LOGICAL_HD);
        for i in 0..200 {
            l.rect(i as f32, 0.0, 1.0, 1.0, 0xFFFF_FFFF);
            l.text(FontId::Ui, "abc", 0.0, 0.0, 10.0, 0xFFFF_FFFF, Align::Left);
        }
        assert_eq!(l.capacities(), caps);
    }
}
