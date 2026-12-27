//! Backend macroquad do contrato [`Painter2D`] (build padrão).
//!
//! * Quads/triângulos viram lotes de `draw_mesh` (malha reaproveitada: sem alocar depois do aquecimento).
//!   Um lote fecha quando muda a textura, o blend ou a câmera, ou antes de texto / clear / fade.
//! * `SetView` vira `set_camera` com a mesma câmera de `render::world_camera` (centro + zoom).
//! * Texto: `draw_text_ex` com a fonte padrão do macroquad ([`FontId::Ui`]) ou o `vcr.ttf` carregado por
//!   [`MqPainter2D::set_vcr_font`].
//! * Blends: `Additive`/`Multiply` reaproveitam os materiais do `MqPainter` do Select; `Masked` e `Silhouette`
//!   têm materiais próprios (os mesmos shaders de `animate.rs` e `results.rs`). Material recusado pelo driver =
//!   cai em `Alpha` (com log uma vez), nunca panic.
//! * No fim do `submit` a câmera volta para `set_default_camera()`.
//! * [`RenderCmd::Legacy`]: [`MqPainter2D::submit_with`] fecha o lote, põe a câmera da tela e chama o callback
//!   da tela (o código macroquad antigo do elemento sem paridade); `submit` sem callback só pula o marcador.
//! * Telas do build padrão desenham por [`draw_now`]: um `MqPainter2D` e uma `RenderList` por thread
//!   ([`with_global`]), carregados pelas telas com `load()` (que usam o mesmo painter como [`TextureStore`]).

use std::path::Path;

use macroquad::miniquad::{BlendFactor, BlendState, BlendValue, Equation, PipelineParams};
use macroquad::models::{draw_mesh, Mesh, Vertex};
use macroquad::prelude::*;

use super::{
    Align, Blend, BlendFn, Filter, FontId, GfxError, Painter2D, RenderCmd, RenderList, SpriteParams, Tex, TexId, TextMetrics, TextureStore,
    View, LOGICAL_HD,
};

/// Vértices por lote (índices `u16`).
const MAX_BATCH_VERTS: usize = 60_000;

const VERT: &str = "#version 100
attribute vec3 position;
attribute vec2 texcoord;
attribute vec4 color0;
varying lowp vec2 uv;
varying lowp vec4 color;
uniform mat4 Model;
uniform mat4 Projection;
void main() {
    gl_Position = Projection * Model * vec4(position, 1);
    color = color0 / 255.0;
    uv = texcoord;
}";

const FRAG_PASS: &str = "#version 100
varying lowp vec4 color;
varying lowp vec2 uv;
uniform sampler2D Texture;
void main() {
    gl_FragColor = color * texture2D(Texture, uv);
}";

const FRAG_SILHOUETTE: &str = "#version 100
precision lowp float;
varying lowp vec2 uv;
varying lowp vec4 color;
uniform sampler2D Texture;
void main() {
    float a = texture2D(Texture, uv).a * color.a;
    gl_FragColor = vec4(a, a, a, a);
}";

/// [`Blend::Backdrop`]: `_ScreenTexture` = cópia da tela que o macroquad tira antes do desenho.
const VERT_BACKDROP: &str = "#version 100
attribute vec3 position;
attribute vec2 texcoord;
attribute vec4 color0;
varying highp vec2 uv;
varying highp vec2 uv_screen;
varying lowp vec4 color;
uniform mat4 Model;
uniform mat4 Projection;
void main() {
    gl_Position = Projection * Model * vec4(position, 1);
    color = color0 / 255.0;
    uv = texcoord;
    uv_screen = gl_Position.xy * 0.5 + 0.5;
}";

/// Fórmulas do `customBlend.frag` do FNF v0.8; `Mode` = [`super::BlendFn`] (mantenha igual ao WGSL do `wgpu_painter`).
const FRAG_BACKDROP: &str = "#version 100
precision highp float;
varying highp vec2 uv;
varying highp vec2 uv_screen;
varying lowp vec4 color;
uniform sampler2D Texture;
uniform sampler2D _ScreenTexture;
uniform float Mode;
float lum(vec3 c) { return dot(c, vec3(0.30, 0.59, 0.11)); }
float max3(vec3 c) { return max(max(c.r, c.g), c.b); }
float min3(vec3 c) { return min(min(c.r, c.g), c.b); }
float sat(vec3 c) { return max3(c) - min3(c); }
vec3 set_lum(vec3 b, float l) {
    vec3 c = b + (l - lum(b));
    float n = min3(c);
    float x = max3(c);
    if (n < 0.0) { c = l + (c - l) * l / (l - n); }
    if (x > 1.0) { c = l + (c - l) * (1.0 - l) / (x - l); }
    return c;
}
vec3 set_sat(vec3 c, float s) {
    float n = min3(c);
    float d = max3(c) - n;
    return d > 0.0 ? (c - n) * s / d : vec3(0.0);
}
vec3 hard(vec3 d, vec3 s) {
    return mix(1.0 - (1.0 - d) * (2.0 - 2.0 * s), 2.0 * d * s, vec3(lessThanEqual(s, vec3(0.5))));
}
float soft1(float d, float s) {
    if (s <= 0.5) { return d - (1.0 - 2.0 * s) * d * (1.0 - d); }
    float g = d <= 0.25 ? ((16.0 * d - 12.0) * d + 4.0) * d : sqrt(d);
    return d + (2.0 * s - 1.0) * (g - d);
}
float dodge1(float d, float s) { return d <= 0.0 ? 0.0 : (s >= 1.0 ? 1.0 : min(1.0, d / (1.0 - s))); }
float burn1(float d, float s) { return d >= 1.0 ? 1.0 : (s <= 0.0 ? 0.0 : 1.0 - min(1.0, (1.0 - d) / s)); }
vec3 blend(vec3 d, vec3 s) {
    if (Mode < 0.5) { return d + s - d * s; }
    if (Mode < 1.5) { return hard(s, d); }
    if (Mode < 2.5) { return min(d, s); }
    if (Mode < 3.5) { return max(d, s); }
    if (Mode < 4.5) { return hard(d, s); }
    if (Mode < 5.5) { return vec3(soft1(d.r, s.r), soft1(d.g, s.g), soft1(d.b, s.b)); }
    if (Mode < 6.5) { return vec3(dodge1(d.r, s.r), dodge1(d.g, s.g), dodge1(d.b, s.b)); }
    if (Mode < 7.5) { return vec3(burn1(d.r, s.r), burn1(d.g, s.g), burn1(d.b, s.b)); }
    if (Mode < 8.5) { return abs(d - s); }
    if (Mode < 9.5) { return d + s - 2.0 * d * s; }
    if (Mode < 10.5) { return max(d - s, vec3(0.0)); }
    if (Mode < 11.5) { return 1.0 - d; }
    if (Mode < 12.5) { return set_lum(set_sat(s, sat(d)), lum(d)); }
    if (Mode < 13.5) { return set_lum(set_sat(d, sat(s)), lum(d)); }
    if (Mode < 14.5) { return set_lum(s, lum(d)); }
    return set_lum(d, lum(s));
}
// `adjustColor.frag` do FNF v0.8; `p` = brilho, matiz, contraste, saturação (`ColorAdjust::pack`).
vec3 adjust(vec3 d, vec4 p) {
    vec4 v = floor(p * 255.0 + 0.5) - 128.0;
    float a = v.g * 0.0247369;
    float c = cos(a);
    float s = sin(a);
    vec3 w = vec3(0.299, 0.587, 0.114);
    vec3 b = d + v.r / 255.0;
    float g = dot(b, w);
    vec3 h = g + (b - g) * c + s * vec3(
        dot(b, vec3(-0.299, -0.587, 0.886)), dot(b, vec3(0.143, 0.140, -0.283)), dot(b, vec3(-0.701, 0.587, 0.114)));
    float k = v.b / 100.0;
    k = k > 0.0 ? (0.00852259 * exp(4.76454 * k) * 1.01 - 0.0086078159) * 10.0 + 1.0 : 1.0 + k;
    h = (h - 0.25) * k + 0.25;
    float t = v.a / 100.0;
    t = 1.0 + (t > 0.0 ? t * 3.0 : t);
    return clamp(mix(vec3(dot(h, vec3(0.2126, 0.7152, 0.0722))), h, t), 0.0, 1.0);
}
void main() {
    vec4 s = color * texture2D(Texture, uv);
    vec3 d = texture2D(_ScreenTexture, uv_screen).rgb;
    if (Mode > 15.5) { gl_FragColor = vec4(adjust(d, s), 1.0); return; }
    gl_FragColor = vec4(mix(d, blend(d, s.rgb), s.a), 1.0);
}";

thread_local! {
    // Vivem até o fim do processo: o macroquad apaga o pipeline quando o último `Material` é dropado,
    // e draws ainda em lote panicam se ele sumir no meio do frame (mesmo cuidado de `animate.rs`).
    static MASKED: std::cell::OnceCell<Option<Material>> = const { std::cell::OnceCell::new() };
    static SILHOUETTE: std::cell::OnceCell<Option<Material>> = const { std::cell::OnceCell::new() };
    static BACKDROP: std::cell::OnceCell<Option<Material>> = const { std::cell::OnceCell::new() };
}

fn masked_material() -> Option<Material> {
    MASKED.with(|c| {
        c.get_or_init(|| {
            let params = MaterialParams {
                pipeline_params: PipelineParams {
                    color_blend: Some(BlendState::new(
                        Equation::Add,
                        BlendFactor::Value(BlendValue::DestinationAlpha),
                        BlendFactor::OneMinusValue(BlendValue::DestinationAlpha),
                    )),
                    alpha_blend: Some(BlendState::new(Equation::Add, BlendFactor::Zero, BlendFactor::One)),
                    ..Default::default()
                },
                ..Default::default()
            };
            load_material(ShaderSource::Glsl { vertex: VERT, fragment: FRAG_PASS }, params)
                .map_err(|e| eprintln!("[gfx] blend Masked indisponível ({e}); usando Alpha"))
                .ok()
        })
        .clone()
    })
}

fn silhouette_material() -> Option<Material> {
    SILHOUETTE.with(|c| {
        c.get_or_init(|| {
            load_material(ShaderSource::Glsl { vertex: VERT, fragment: FRAG_SILHOUETTE }, MaterialParams::default())
                .map_err(|e| eprintln!("[gfx] blend Silhouette indisponível ({e}); usando Alpha"))
                .ok()
        })
        .clone()
    })
}

/// Material de [`Blend::Backdrop`]: a cor sai pronta do shader (`One`/`Zero`), alfa do destino preservado.
fn backdrop_material(f: BlendFn) -> Option<Material> {
    let m = BACKDROP.with(|c| {
        c.get_or_init(|| {
            let params = MaterialParams {
                pipeline_params: PipelineParams {
                    color_blend: Some(BlendState::new(Equation::Add, BlendFactor::One, BlendFactor::Zero)),
                    alpha_blend: Some(BlendState::new(Equation::Add, BlendFactor::Zero, BlendFactor::One)),
                    ..Default::default()
                },
                uniforms: vec![UniformDesc::new("Mode", UniformType::Float1)],
                ..Default::default()
            };
            load_material(ShaderSource::Glsl { vertex: VERT_BACKDROP, fragment: FRAG_BACKDROP }, params)
                .map_err(|e| eprintln!("[gfx] blends que leem o fundo indisponíveis ({e}); camadas ignoradas"))
                .ok()
        })
        .clone()
    })?;
    m.set_uniform("Mode", f32::from(f as u8));
    Some(m)
}

#[inline]
fn color_of(c: u32) -> Color {
    Color::from_rgba((c >> 24) as u8, (c >> 16) as u8, (c >> 8) as u8, c as u8)
}

/// `Color` do macroquad -> `0xRRGGBBAA` (mesmo arredondamento do `Vertex` do macroquad: trunca `c·255`).
#[inline]
pub fn color_u32(c: Color) -> u32 {
    let b = |v: f32| u32::from((v.clamp(0.0, 1.0) * 255.0) as u8);
    (b(c.r) << 24) | (b(c.g) << 16) | (b(c.b) << 8) | b(c.a)
}

/// [`SpriteParams`] do contrato -> `DrawTextureParams` (para o código macroquad que desenha a mesma geometria).
pub fn to_mq_params(p: &SpriteParams) -> DrawTextureParams {
    DrawTextureParams {
        source: p.src.map(|[x, y, w, h]| Rect::new(x, y, w, h)),
        dest_size: p.dest_size.map(|[w, h]| vec2(w, h)),
        rotation: p.rotation,
        flip_x: p.flip_x,
        flip_y: p.flip_y,
        pivot: p.pivot.map(|[x, y]| vec2(x, y)),
    }
}

fn camera_for(v: View, logical: [f32; 2]) -> Camera2D {
    // Mesma câmera de `render::world_camera` (que assume 1280×720), para qualquer área lógica.
    Camera2D {
        target: vec2(v.center[0], v.center[1]),
        zoom: vec2(2.0 / logical[0] * v.zoom, 2.0 / logical[1] * v.zoom),
        rotation: v.angle.to_degrees(),
        ..Default::default()
    }
}

/// Lote em montagem.
#[derive(Clone, Copy, PartialEq)]
struct BatchKey {
    tex: TexId,
    blend: Blend,
}

/// Backend macroquad. Precisa da janela do macroquad aberta para carregar texturas e desenhar.
pub struct MqPainter2D {
    /// `slots[0]` é sempre `None` (= branco, `TexId::WHITE`).
    slots: Vec<Option<Texture2D>>,
    free: Vec<u32>,
    vcr: Option<Font>,
    mesh: Mesh,
    key: Option<BatchKey>,
    /// Textura que ninguém mais usa (ver [`forget_binding`](Self::forget_binding)).
    spacer: Option<Mesh>,
    /// Quantos lotes (`draw_mesh`) o último `submit` gerou.
    pub last_batches: u32,
}

impl Default for MqPainter2D {
    fn default() -> Self {
        Self::new()
    }
}

impl MqPainter2D {
    pub fn new() -> Self {
        Self {
            slots: vec![None],
            free: Vec::new(),
            vcr: None,
            mesh: Mesh { vertices: Vec::with_capacity(4096), indices: Vec::with_capacity(6144), texture: None },
            key: None,
            spacer: None,
            last_batches: 0,
        }
    }

    /// Fonte do [`FontId::Vcr`] (bytes de um `.ttf`/`.otf`). Inválida = segue com a fonte padrão.
    pub fn set_vcr_font(&mut self, bytes: &[u8]) -> bool {
        match load_ttf_font_from_bytes(bytes) {
            Ok(f) => {
                self.vcr = Some(f);
                true
            }
            Err(e) => {
                eprintln!("[gfx] fonte vcr inválida ({e}); usando a padrão");
                false
            }
        }
    }

    /// `Texture2D` de um id (para o código que ainda desenha direto no macroquad durante o porte).
    pub fn texture(&self, id: TexId) -> Option<&Texture2D> {
        self.slots.get(id.0 as usize).and_then(Option::as_ref)
    }

    fn font(&self, font: FontId) -> Option<&Font> {
        match font {
            FontId::Ui => None,
            FontId::Vcr => self.vcr.as_ref(),
        }
    }

    fn insert(&mut self, t: Texture2D, filter: Filter) -> Tex {
        t.set_filter(match filter {
            Filter::Linear => FilterMode::Linear,
            Filter::Nearest => FilterMode::Nearest,
        });
        let (w, h) = (t.width(), t.height());
        let id = match self.free.pop() {
            Some(id) => {
                if let Some(s) = self.slots.get_mut(id as usize) {
                    *s = Some(t);
                }
                id
            }
            None => {
                self.slots.push(Some(t));
                (self.slots.len() - 1) as u32
            }
        };
        Tex { id: TexId(id), w, h }
    }

    /// A cópia da tela do macroquad troca a textura ligada sem o miniquad saber: se o quad seguinte usa a mesma textura do
    /// lote anterior, ele não a religa e desenha a própria tela no lugar dela. Um triângulo sem área com outra textura
    /// obriga a religar.
    fn forget_binding(&mut self) {
        let mesh = self.spacer.get_or_insert_with(|| Mesh {
            vertices: vec![Vertex::new(0.0, 0.0, 0.0, 0.0, 0.0, Color::new(0.0, 0.0, 0.0, 0.0)); 3],
            indices: vec![0, 1, 2],
            texture: Some(Texture2D::from_rgba8(1, 1, &[0; 4])),
        });
        draw_mesh(mesh);
    }

    /// Desenha o lote pendente.
    fn flush(&mut self) {
        let Some(key) = self.key.take() else { return };
        if self.mesh.indices.is_empty() {
            return;
        }
        self.mesh.texture = self.slots.get(key.tex.0 as usize).and_then(Option::clone);
        let material = match key.blend {
            Blend::Alpha => None,
            Blend::Additive => crate::select_adapter::painter::make_additive_material(),
            Blend::Multiply => crate::select_adapter::painter::make_multiply_material(),
            Blend::Masked => masked_material(),
            Blend::Silhouette => silhouette_material(),
            Blend::Backdrop(f) => backdrop_material(f),
        };
        // Sem o shader, um `overlay` em alfa normal taparia a cena: melhor não desenhar.
        if material.is_none() && matches!(key.blend, Blend::Backdrop(_)) {
            self.mesh.vertices.clear();
            self.mesh.indices.clear();
            self.mesh.texture = None;
            return;
        }
        if let Some(m) = &material {
            gl_use_material(m);
        }
        draw_mesh(&self.mesh);
        if material.is_some() {
            gl_use_default_material();
        }
        self.mesh.vertices.clear();
        self.mesh.indices.clear();
        self.mesh.texture = None;
        self.last_batches += 1;
    }

    /// Prepara o lote para `key` com espaço para `verts` vértices.
    fn want(&mut self, key: BatchKey, verts: usize) {
        if self.key != Some(key) || self.mesh.vertices.len() + verts > MAX_BATCH_VERTS {
            self.flush();
            self.key = Some(key);
        }
    }

    fn tex_size(&self, id: TexId) -> (f32, f32) {
        match self.texture(id) {
            Some(t) => (t.width().max(1.0), t.height().max(1.0)),
            None => (1.0, 1.0),
        }
    }
}

impl TextureStore for MqPainter2D {
    fn load_image(&mut self, path: &Path, filter: Filter) -> Result<Tex, GfxError> {
        let image = crate::preload::image(path).map_err(|reason| GfxError::Decode { path: path.display().to_string(), reason })?;
        if image.width == 0 || image.height == 0 {
            return Err(GfxError::Size { w: u32::from(image.width), h: u32::from(image.height), reason: "vazia" });
        }
        Ok(self.insert(Texture2D::from_image(&image), filter))
    }

    fn upload_rgba(&mut self, w: u32, h: u32, rgba: &[u8], filter: Filter) -> Result<Tex, GfxError> {
        let (Ok(w16), Ok(h16)) = (u16::try_from(w), u16::try_from(h)) else {
            return Err(GfxError::Size { w, h, reason: "maior que 65535" });
        };
        if w == 0 || h == 0 {
            return Err(GfxError::Size { w, h, reason: "vazia" });
        }
        if rgba.len() < (w as usize) * (h as usize) * 4 {
            return Err(GfxError::Size { w, h, reason: "poucos bytes para RGBA8" });
        }
        Ok(self.insert(Texture2D::from_rgba8(w16, h16, rgba), filter))
    }

    fn update_rgba(&mut self, id: TexId, w: u32, h: u32, rgba: &[u8]) -> bool {
        let Some(Some(t)) = self.slots.get(id.0 as usize) else { return false };
        let same = (t.width(), t.height()) == (w as f32, h as f32) && rgba.len() == (w as usize) * (h as usize) * 4;
        if same {
            t.update_from_bytes(w, h, rgba);
        }
        same
    }

    fn release(&mut self, id: TexId) {
        if id == TexId::WHITE {
            return;
        }
        if let Some(slot) = self.slots.get_mut(id.0 as usize)
            && slot.take().is_some()
        {
            self.free.push(id.0);
        }
    }
}

impl TextMetrics for MqPainter2D {
    fn measure(&self, font: FontId, size: f32, s: &str) -> f32 {
        if s.is_empty() || size.is_nan() || size <= 0.0 {
            return 0.0;
        }
        measure_text(s, self.font(font), size as u16, 1.0).width
    }
}

impl Painter2D for MqPainter2D {
    fn submit(&mut self, list: &RenderList) {
        self.submit_with(list, &mut |_, _| {});
    }
}

impl MqPainter2D {
    /// Como [`Painter2D::submit`], chamando `legacy(slot, args)` em cada [`RenderCmd::Legacy`] com a câmera da
    /// tela (área lógica) ativa e o material padrão. Depois do callback a câmera do contrato é reposta.
    pub fn submit_with(&mut self, list: &RenderList, legacy: &mut dyn FnMut(u16, [f32; 3])) {
        self.last_batches = 0;
        self.key = None;
        self.mesh.vertices.clear();
        self.mesh.indices.clear();
        let logical = list.logical();
        let mut view = View::screen(logical);
        set_camera(&camera_for(view, logical));

        for cmd in list.cmds() {
            match *cmd {
                RenderCmd::Clear { color } => {
                    self.flush();
                    clear_background(color_of(color));
                }
                RenderCmd::SetView(v) => {
                    if v != view {
                        self.flush();
                        view = v;
                        set_camera(&camera_for(view, logical));
                    }
                }
                RenderCmd::Quad { tex, pos, uv, color, blend } => {
                    if matches!(blend, Blend::Backdrop(_)) {
                        // Fecha tudo que veio antes (inclusive no macroquad: `set_camera` descarrega os draws),
                        // para a cópia da tela já ter as camadas de baixo.
                        self.flush();
                        self.forget_binding();
                        set_camera(&camera_for(view, logical));
                    }
                    self.want(BatchKey { tex, blend }, 4);
                    let (tw, th) = self.tex_size(tex);
                    let base = self.mesh.vertices.len() as u16;
                    for i in 0..4 {
                        let (p, t, c) = (pos[i], uv[i], color[i]);
                        self.mesh.vertices.push(Vertex::new(p[0], p[1], 0.0, t[0] / tw, t[1] / th, color_of(c)));
                    }
                    self.mesh.indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
                }
                RenderCmd::Tri { pos, color, blend } => {
                    self.want(BatchKey { tex: TexId::WHITE, blend }, 3);
                    let base = self.mesh.vertices.len() as u16;
                    let c = color_of(color);
                    for p in pos {
                        self.mesh.vertices.push(Vertex::new(p[0], p[1], 0.0, 0.0, 0.0, c));
                    }
                    self.mesh.indices.extend_from_slice(&[base, base + 1, base + 2]);
                }
                RenderCmd::Text { font, size, x, y, color, align, start, len } => {
                    self.flush();
                    let s = list.text_of(start, len);
                    let x = match align {
                        Align::Left => x,
                        Align::Center => x - self.measure(font, size, s) * 0.5,
                        Align::Right => x - self.measure(font, size, s),
                    };
                    let params = TextParams {
                        font: self.font(font),
                        font_size: size as u16,
                        font_scale: 1.0,
                        color: color_of(color),
                        ..Default::default()
                    };
                    draw_text_ex(s, x, y, params);
                }
                RenderCmd::Fade { color } => {
                    self.flush();
                    let screen = View::screen(logical);
                    if view != screen {
                        set_camera(&camera_for(screen, logical));
                    }
                    draw_rectangle(0.0, 0.0, logical[0], logical[1], color_of(color));
                    if view != screen {
                        set_camera(&camera_for(view, logical));
                    }
                }
                RenderCmd::Legacy { slot, args } => {
                    self.flush();
                    set_camera(&camera_for(View::screen(logical), logical));
                    legacy(slot, args);
                    gl_use_default_material();
                    set_camera(&camera_for(view, logical));
                }
            }
        }
        self.flush();
        set_default_camera();
    }
}

// ---------------------------------------------------------------- painter por thread (build padrão)

thread_local! {
    static GLOBAL: std::cell::RefCell<Option<MqPainter2D>> = const { std::cell::RefCell::new(None) };
    static FRAME: std::cell::RefCell<Option<RenderList>> = const { std::cell::RefCell::new(None) };
}

/// Roda `f` com o `MqPainter2D` da thread (criado no primeiro uso; precisa da janela do macroquad para
/// carregar/desenhar). Chamada aninhada (dentro de outro `with_global`) devolve `None` em vez de panic.
pub fn with_global<R>(f: impl FnOnce(&mut MqPainter2D) -> R) -> Option<R> {
    GLOBAL.with(|g| {
        let Ok(mut g) = g.try_borrow_mut() else {
            eprintln!("[gfx] painter macroquad já em uso (chamada aninhada); ignorado");
            return None;
        };
        Some(f(g.get_or_insert_with(MqPainter2D::new)))
    })
}

/// Monta e desenha uma lista agora, no macroquad: `build` recebe a lista do frame (reaproveitada: sem alocar
/// depois do aquecimento) e as métricas de texto; `legacy` desenha os marcadores [`RenderCmd::Legacy`].
/// No fim deixa a câmera virtual 1280×720 ativa (o estado que o laço do `main.rs` espera entre as telas).
pub fn draw_now(build: impl FnOnce(&mut RenderList, &dyn TextMetrics), mut legacy: impl FnMut(u16, [f32; 3])) {
    FRAME.with(|fr| {
        let Ok(mut fr) = fr.try_borrow_mut() else {
            eprintln!("[gfx] draw_now aninhado; ignorado");
            return;
        };
        let list = fr.get_or_insert_with(RenderList::default);
        list.begin(LOGICAL_HD);
        with_global(|p| {
            build(list, &*p);
            p.submit_with(list, &mut legacy);
        });
    });
    set_camera(&camera_for(View::screen(LOGICAL_HD), LOGICAL_HD));
}
