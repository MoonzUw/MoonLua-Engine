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
    FxRows,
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

/// [`Blend::Shaded`]: `Fx` = os valores de [`crate::screen_fx::SpriteFx::unpack`]. Mantenha igual ao `fs_sprite` do `wgpu_painter`.
/// Sai com a cor já multiplicada pela opacidade do ponto original, como nos shaders dos mods.
const FRAG_SPRITE: &str = "#version 100
#ifdef GL_FRAGMENT_PRECISION_HIGH
precision highp float;
#else
precision mediump float;
#endif
varying highp vec2 uv;
varying lowp vec4 color;
uniform sampler2D Texture;
uniform vec4 Fx;
uniform float Kind;
float hash1(float v) { return fract(sin(v) * 43768.5453); }
float hash2(vec2 v) { return fract(sin(dot(v, vec2(12.9898, 78.233))) * 43768.5453); }
vec2 hash22(vec2 v) { return vec2(hash2(v + 77.77), hash2(v + 999.999)); }
vec4 pre(vec2 p) { vec4 c = texture2D(Texture, clamp(p, vec2(0.0), vec2(1.0))); return vec4(c.rgb * c.a, c.a); }
void main() {
    vec4 own = pre(uv);
    vec3 c = own.rgb;
    if (Kind < 0.5) {
        c = mix(c, vec3(dot(c, vec3(0.2126, 0.7152, 0.0722))), Fx.x);
    } else if (Kind < 1.5) {
        c = pre(uv + vec2(0.05 * Fx.x * sin(Fx.y + uv.y * Fx.z), 0.0)).rgb;
    } else if (Kind < 2.5) {
        if (Fx.y > 0.5) {
            vec2 st = uv - 0.5;
            vec2 o = -st * dot(st, st) * Fx.x;
            c = vec3(pre(uv + o).r, pre(uv + o * 0.5).g, pre(uv + o * 0.25).b);
        } else {
            c = vec3(pre(uv - vec2(Fx.x, 0.0)).r, c.g, pre(uv + vec2(Fx.x, 0.0)).b);
        }
    } else {
        vec2 p = uv;
        float g = -1.0;
        for (int i = 1; i <= 5; i++) {
            float fi = float(i);
            vec2 h2 = hash22(vec2(fi + Fx.x));
            vec2 iq = floor((p * Fx.w * fi + h2) * (h2 * 2.0 - 1.0));
            if (hash2(iq) < Fx.y) {
                p += hash22(iq) * 2.0 - 1.0;
                g = hash1(fi + Fx.x);
            }
        }
        if (g >= 0.0) {
            if (Fx.z < 1.5) { c *= g; }
            else if (Fx.z < 2.5) { c = pre(uv + vec2(0.1 * (g * 2.0 - 1.0), 0.0)).rgb; }
            else if (Fx.z < 3.5) { c = vec3(own.a) - c; }
            else if (Fx.z < 4.5) { c = pre(fract(p)).rgb; }
            else { c = vec3(pre(uv + vec2(0.16 * g, 0.0)).r, pre(uv + vec2(0.04 * g, 0.0)).g, pre(uv - vec2(0.8 * g, 0.0)).b); }
        }
    }
    gl_FragColor = vec4(c * color.rgb * color.a, own.a * color.a);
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
    if (Mode > 16.5) {
        // 65280 = 255 * 256; a distância inteira vale 0,05 da largura (`color_adjust::MAX_SPLIT`).
        float away = floor(s.r * 255.0 + 0.5) * 256.0 + floor(s.g * 255.0 + 0.5);
        vec2 off = vec2(away / 65535.0 * 0.05, 0.0);
        float r = texture2D(_ScreenTexture, max(uv_screen - off, vec2(0.0))).r;
        float b = texture2D(_ScreenTexture, min(uv_screen + off, vec2(1.0))).b;
        gl_FragColor = vec4(r, d.g, b, 1.0);
        return;
    }
    if (Mode > 15.5) { gl_FragColor = vec4(adjust(d, s), 1.0); return; }
    gl_FragColor = vec4(mix(d, blend(d, s.rgb), s.a), 1.0);
}";

/// Os efeitos de [`crate::screen_fx`], à parte: uma placa que os recuse continua com os modos de mistura.
const FRAG_SCREEN_FX: &str = "#version 100
precision highp float;
varying highp vec2 uv;
varying highp vec2 uv_screen;
varying lowp vec4 color;
uniform sampler2D _ScreenTexture;
uniform float Mode;
uniform vec4 Rows[5];
// ---- Efeitos de tela dos mods (18 a 26): mantenha igual ao WGSL do `wgpu_painter`. ----
vec3 at_uv(vec2 p) { return texture2D(_ScreenTexture, clamp(p, vec2(0.0), vec2(1.0))).rgb; }
// A tela copiada tem o zero embaixo.
vec3 away(vec2 o) { return at_uv(uv_screen + vec2(o.x, -o.y)); }
float hash1(float v) { return fract(sin(v) * 43768.5453); }
float hash2(vec2 v) { return fract(sin(dot(v, vec2(12.9898, 78.233))) * 43768.5453); }
vec2 hash22(vec2 v) { return vec2(hash2(v + 77.77), hash2(v + 999.999)); }
// As rotas dos vaga-lumes são as do shader: o mesmo sorteio.
float route1(vec2 p) {
    vec3 a = fract(vec3(p.x, p.y, p.x) * vec3(213.897, 653.453, 253.098));
    a += dot(a, a.yzx + 79.76);
    return fract((a.x + a.y) * a.z);
}
vec2 route(vec2 p) { float n = route1(p); return vec2(n, route1(p + n)); }
vec3 tone(float i) {
    if (i < 0.5) { return vec3(8.0, 24.0, 32.0) / 255.0; }
    if (i < 1.5) { return vec3(52.0, 104.0, 86.0) / 255.0; }
    if (i < 2.5) { return vec3(136.0, 192.0, 112.0) / 255.0; }
    return vec3(224.0, 248.0, 208.0) / 255.0;
}
vec3 effect(vec3 d, vec4 c) {
    vec4 b = floor(c * 255.0 + 0.5);
    float wide = b.r * 256.0 + b.g;
    if (Mode < 18.5) {
        float r = b.r / 255.0 * 64.0 / 720.0;
        // O filtro do OpenFL não escurece.
        float light = b.b > 0.5 ? 1.0 : 33.0 / 42.0;
        if (r < 0.0004) { return d * light; }
        vec3 sum = d;
        for (int k = 0; k < 8; k++) {
            float a = float(k) * 0.78539816;
            vec2 dir = vec2(cos(a) * 0.5625, sin(a)) * r;
            for (int i = 1; i <= 4; i++) { sum += away(dir * float(i) * 0.25); }
        }
        return sum / 33.0 * light;
    }
    float phase = wide / 65536.0 * 6.2831853;
    if (Mode < 19.5) { return away(vec2(0.01 * sin(phase + length(uv) * 10.0 * b.b / 255.0 * 16.0))); }
    if (Mode < 20.5) { return away(vec2(0.05 * b.b / 255.0 * sin(phase + uv.y * b.a), 0.0)); }
    if (Mode < 21.5) {
        if (b.a > 199.5) {
            // Quadrados: a conta do `pixel.frag` que os mods usam, com o tamanho de 0 a 8.
            vec2 cell = vec2(wide / 65535.0 * 8.0) / vec2(500.0, 275.0);
            return away(floor(uv / cell) * cell - uv);
        }
        float seed = wide / 15.0;
        float thr = b.b / 255.0 * 0.25;
        vec2 p = uv;
        float g = -1.0;
        for (int i = 1; i <= 5; i++) {
            float fi = float(i);
            vec2 h2 = hash22(vec2(fi + seed));
            vec2 iq = floor((p * 10.0 * fi + h2) * (h2 * 2.0 - 1.0));
            if (hash2(iq) < thr) {
                p += hash22(iq) * 2.0 - 1.0;
                g = hash1(fi + seed);
            }
        }
        if (g < 0.0) { return d; }
        if (b.a < 1.5) { return d * g; }
        if (b.a < 2.5) { return away(vec2(0.1 * (g * 2.0 - 1.0), 0.0)); }
        if (b.a < 3.5) { return 1.0 - d; }
        if (b.a < 4.5) { return away(fract(p) - uv); }
        return vec3(away(vec2(0.16 * g, 0.0)).r, away(vec2(0.04 * g, 0.0)).g, away(vec2(-0.8 * g, 0.0)).b);
    }
    // Neve, vaga-lumes e tubo: os números vêm em `Rows` (`RenderList::fx_rows`).
    float t = Rows[0].x;
    if (Mode > 21.5 && Mode < 22.5) {
        float dof = Rows[0].y;
        float depth = Rows[0].z;
        float width = Rows[0].w;
        bool seeded = Rows[1].y > 0.5;
        float sway = seeded ? Rows[4].w : 7.238917;
        vec2 start = seeded ? vec2(1280.0, 720.0) : vec2(7.0);
        float light = 0.0;
        for (int i = 0; i < 64; i++) {
            float fi = float(i);
            if (fi >= Rows[1].x) { break; }
            vec2 q = (vec2(uv.x, uv.y * 0.5625) + (seeded ? start : vec2(0.0))) * (1.0 + fi * depth) + (seeded ? vec2(0.0) : start);
            q += vec2(q.y * (width * fract(fi * sway) - width * 0.5), -t / (1.0 + fi * depth * 0.03));
            vec2 r;
            if (seeded) {
                // O sorteio do shader do mod, com os números dele.
                vec3 n = vec3(floor(q), Rows[2].w + fi);
                vec3 m = floor(n) * 0.00001 + fract(n);
                vec3 v = Rows[2].xyz * m.x + Rows[3].xyz * m.y + Rows[4].xyz * m.z;
                r = fract((Rows[3].w + m) / fract(v)).xy;
            } else {
                r = hash22(floor(q) + fi * 3.17);
            }
            vec2 s = abs(fract(q) - 0.5 + 0.9 * r - 0.45);
            s += 0.01 * abs(2.0 * fract(10.0 * q.yx) - 1.0);
            float far = 0.6 * max(s.x - s.y, s.x + s.y) + max(s.x, s.y) - 0.01;
            float edge = 0.005 + 0.05 * min(0.5 * abs(fi - 5.0 - dof), 1.0);
            light += (1.0 - smoothstep(-edge, edge, far)) * r.x / (1.0 + 0.02 * fi * depth);
        }
        return min(d + light, vec3(1.0));
    }
    if (Mode > 22.5 && Mode < 23.5) {
        vec2 q = ((uv - Rows[1].xy) / Rows[1].zw * 2.0 - 1.0) * vec2(Rows[2].x, 1.0);
        float glow = 0.0;
        for (int i = 0; i < 6; i++) {
            float fi = float(i);
            vec2 r = route(vec2(fi, fi * 2.0));
            float to = distance(q, vec2(cos(t * r.x + fi) * 2.0, sin(t * r.y + fi)));
            float size_of = 0.0;
            if (abs(Rows[0].z - 2.0) > 0.5) { size_of = 0.003; }
            if (Rows[0].z > 1.5 && fi < 2.5) { size_of += 0.01; }
            glow += size_of / max(to, 0.001) * (sin(t + fi) / 2.5 + 0.7);
        }
        return min(d + glow * Rows[0].y * vec3(0.5, 0.6, 0.2), vec3(1.0));
    }
    if (Mode > 25.5) {
        // O vidro: quanto mais perto de um canto, mais longe se busca a imagem. Fora dela não há luz.
        vec2 c2 = uv * 2.0 - 1.0;
        vec2 p = c2 * (1.0 + Rows[0].x * c2.yx * c2.yx * vec2(1.0, 1.3)) * 0.5 + 0.5;
        vec2 rim = smoothstep(vec2(0.0), vec2(0.006), p) * smoothstep(vec2(0.0), vec2(0.006), 1.0 - p);
        float line = mod(p.y * 720.0, 4.0) < 2.0 ? 1.0 - Rows[0].y : 1.0;
        return away(p - uv) * (rim.x * rim.y * line);
    }
    float k = wide / 65535.0;
    if (Mode < 24.5) {
        // Quanto mais longe do meio, mais cada cor é puxada para ele.
        vec2 st = uv - 0.5;
        vec2 o = -st * dot(st, st) * k;
        return vec3(away(o).r, away(o * 0.5).g, away(o * 0.25).b);
    }
    // Os dois tons mais perto; quase empatados, eles se alternam em xadrez.
    vec3 first = tone(0.0);
    vec3 second = first;
    float at1 = 0.0;
    float at2 = 0.0;
    float d1 = 9.0;
    float d2 = 9.0;
    for (int i = 0; i < 4; i++) {
        vec3 c4 = tone(float(i));
        float e = distance(d, c4);
        if (e <= d1) { second = first; at2 = at1; d2 = d1; first = c4; at1 = float(i); d1 = e; }
        else if (e <= d2) { second = c4; at2 = float(i); d2 = e; }
    }
    if (b.b > 0.5 && d2 - d1 <= 0.125) {
        vec2 cell = floor(uv * vec2(640.0, 360.0));
        bool light = mod(cell.x + cell.y, 2.0) > 0.5;
        if (light != (at1 > at2)) { first = second; }
    }
    return mix(d, first, k);
}
void main() { gl_FragColor = vec4(effect(texture2D(_ScreenTexture, uv_screen).rgb, color), 1.0); }";

thread_local! {
    // Vivem até o fim do processo: o macroquad apaga o pipeline quando o último `Material` é dropado,
    // e draws ainda em lote panicam se ele sumir no meio do frame (mesmo cuidado de `animate.rs`).
    static MASKED: std::cell::OnceCell<Option<Material>> = const { std::cell::OnceCell::new() };
    static SILHOUETTE: std::cell::OnceCell<Option<Material>> = const { std::cell::OnceCell::new() };
    static BACKDROP: std::cell::OnceCell<Option<Material>> = const { std::cell::OnceCell::new() };
    static SCREEN_FX: std::cell::OnceCell<Option<Material>> = const { std::cell::OnceCell::new() };
    static SPRITE: std::cell::OnceCell<Option<Material>> = const { std::cell::OnceCell::new() };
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

/// Um material que relê a tela: a cor sai pronta do shader (`One`/`Zero`), alfa do destino preservado.
fn reads_the_screen(fragment: &str, rows: bool) -> Result<Material, macroquad::Error> {
    let mode = UniformDesc::new("Mode", UniformType::Float1);
    let params = MaterialParams {
        pipeline_params: PipelineParams {
            color_blend: Some(BlendState::new(Equation::Add, BlendFactor::One, BlendFactor::Zero)),
            alpha_blend: Some(BlendState::new(Equation::Add, BlendFactor::Zero, BlendFactor::One)),
            ..Default::default()
        },
        uniforms: if rows { vec![mode, UniformDesc::new("Rows", UniformType::Float4).array(super::FX_ROWS)] } else { vec![mode] },
        ..Default::default()
    };
    load_material(ShaderSource::Glsl { vertex: VERT_BACKDROP, fragment }, params)
}

/// Material de [`Blend::Backdrop`].
fn backdrop_material(f: BlendFn, rows: Option<&FxRows>) -> Option<Material> {
    let blends = || reads_the_screen(FRAG_BACKDROP, false).map_err(|e| eprintln!("[gfx] blends que leem o fundo indisponíveis ({e}); camadas ignoradas")).ok();
    let effects = || reads_the_screen(FRAG_SCREEN_FX, true).map_err(|e| super::refuse_screen_fx(&e.to_string())).ok();
    let m = if f.is_screen_fx() { SCREEN_FX.with(|c| c.get_or_init(effects).clone()) } else { BACKDROP.with(|c| c.get_or_init(blends).clone()) }?;
    m.set_uniform("Mode", f32::from(f as u8));
    if let Some(r) = rows.filter(|_| f.has_rows()) {
        m.set_uniform_array("Rows", &r.map(Vec4::from)[..]);
    }
    Some(m)
}

/// Material de [`Blend::Shaded`]. Sem ele, o sprite aparece sem o efeito.
fn sprite_material(effect: u32) -> Option<Material> {
    let m = SPRITE.with(|c| {
        c.get_or_init(|| {
            let over = || BlendState::new(Equation::Add, BlendFactor::One, BlendFactor::OneMinusValue(BlendValue::SourceAlpha));
            let params = MaterialParams {
                pipeline_params: PipelineParams { color_blend: Some(over()), alpha_blend: Some(over()), ..Default::default() },
                uniforms: vec![UniformDesc::new("Fx", UniformType::Float4), UniformDesc::new("Kind", UniformType::Float1)],
                ..Default::default()
            };
            load_material(ShaderSource::Glsl { vertex: VERT_BACKDROP, fragment: FRAG_SPRITE }, params)
                .map_err(|e| eprintln!("[gfx] shader de sprite indisponível ({e}); os sprites aparecem sem o efeito"))
                .ok()
        })
        .clone()
    })?;
    let (kind, values) = crate::screen_fx::SpriteFx::unpack(effect);
    m.set_uniform("Fx", values);
    m.set_uniform("Kind", kind as f32);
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

/// Textura do contrato que só ocupa a placa quando aparece. Um alvo de desenho é o jeito que o macroquad dá de pedir memória sem
/// ter a imagem inteira na mão.
struct Reserved {
    w: u32,
    h: u32,
    filter: Filter,
    coming: Option<RenderTarget>,
}

/// Backend macroquad. Precisa da janela do macroquad aberta para carregar texturas e desenhar.
pub struct MqPainter2D {
    /// `slots[0]` é sempre `None` (= branco, `TexId::WHITE`).
    slots: Vec<Option<Texture2D>>,
    free: Vec<u32>,
    /// Tamanho e memória das reservadas, por id.
    reserved: std::collections::HashMap<u32, Reserved>,
    ledger: crate::gfx::stream::Ledger,
    vcr: Option<Font>,
    /// Fontes do mod da música.
    mods: [Option<Font>; super::MOD_FONTS],
    mesh: Mesh,
    /// Os números dos efeitos de tela deste quadro ([`RenderList::fx_sets`]).
    fx: Vec<FxRows>,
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
            fx: Vec::with_capacity(super::FX_SETS),
            reserved: Default::default(),
            ledger: {
                // A resposta sobre a placa chega antes da primeira música.
                let _ = crate::gfx::stream::card();
                crate::gfx::stream::Ledger::from_env()
            },
            free: Vec::new(),
            vcr: None,
            mods: Default::default(),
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
            FontId::Mod(i) => self.mods.get(i as usize).and_then(Option::as_ref).or(self.vcr.as_ref()),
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
            // O vermelho da cor diz quais são os números dele.
            Blend::Backdrop(f) => backdrop_material(f, self.mesh.vertices.first().and_then(|v| self.fx.get(usize::from(v.color[0])))),
            Blend::Shaded(p) => sprite_material(p),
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
        self.ledger.add(image.bytes.len() as u64);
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
        self.ledger.add(u64::from(w) * u64::from(h) * 4);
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

    /// Começa como 1x1 transparente. O `Tex` de quem a pediu guarda o tamanho certo.
    fn reserve(&mut self, w: u32, h: u32, filter: Filter) -> Option<Tex> {
        let small = self.insert(Texture2D::from_rgba8(1, 1, &[0; 4]), filter);
        self.reserved.insert(small.id.0, Reserved { w, h, filter, coming: None });
        Some(Tex { w: w as f32, h: h as f32, ..small })
    }

    fn fill(&mut self, id: TexId, row: u32, rgba: &[u8]) -> bool {
        let Some(r) = self.reserved.get_mut(&id.0) else { return false };
        let (w, h) = (r.w, r.h);
        if row == 0 {
            let bytes = u64::from(w) * u64::from(h) * 4;
            if !self.ledger.fits(bytes) {
                crate::song::warn_once(format!("[gfx] WARN textura {w}×{h} recusada: teto de MOONLUA_VRAM_MB; fica transparente"));
                return false;
            }
            let t = render_target_ex(w, h, RenderTargetParams { sample_count: 1, depth: false });
            t.texture.set_filter(if r.filter == Filter::Nearest { FilterMode::Nearest } else { FilterMode::Linear });
            if r.coming.replace(t).is_none() {
                self.ledger.add(bytes);
            }
        }
        let Some(t) = &r.coming else { return false };
        let rows = (rgba.len() / (w as usize * 4)) as u32;
        // SAFETY: como o resto do macroquad, só na thread da janela, e ninguém guarda o empréstimo.
        let gl = unsafe { get_internal_gl() };
        gl.quad_context.texture_update_part(t.texture.raw_miniquad_id(), 0, row as i32, w as i32, rows as i32, rgba);
        if row + rows >= h
            && let Some(slot) = self.slots.get_mut(id.0 as usize)
        {
            *slot = r.coming.as_ref().map(|t| t.texture.clone());
        }
        true
    }

    fn load_font(&mut self, slot: u8, path: Option<&Path>) -> bool {
        let Some(place) = self.mods.get_mut(slot as usize) else { return false };
        *place = path.and_then(|p| {
            let bytes = std::fs::read(p).map_err(|e| eprintln!("[gfx] WARN fonte {}: {e}", p.display())).ok()?;
            load_ttf_font_from_bytes(&bytes).map_err(|e| eprintln!("[gfx] WARN fonte {}: {e}", p.display())).ok()
        });
        place.is_some()
    }

    fn evict(&mut self, id: TexId) {
        let Some(r) = self.reserved.get_mut(&id.0) else { return };
        if r.coming.take().is_some() {
            self.ledger.sub(u64::from(r.w) * u64::from(r.h) * 4);
            if let Some(slot) = self.slots.get_mut(id.0 as usize) {
                *slot = Some(Texture2D::from_rgba8(1, 1, &[0; 4]));
            }
        }
    }

    fn ledger(&mut self) -> Option<&mut crate::gfx::stream::Ledger> {
        Some(&mut self.ledger)
    }

    fn release(&mut self, id: TexId) {
        if id == TexId::WHITE {
            return;
        }
        if self.reserved.contains_key(&id.0) {
            self.evict(id);
            self.reserved.remove(&id.0);
        } else if let Some(Some(t)) = self.slots.get(id.0 as usize) {
            self.ledger.sub((t.width() * t.height()) as u64 * 4);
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
        self.fx.clear();
        self.fx.extend_from_slice(list.fx_sets());
        self.key = None;
        self.mesh.vertices.clear();
        self.mesh.indices.clear();
        let logical = list.logical();
        let mut view = View::screen(logical);
        set_camera(&camera_for(view, logical));

        let mut clipped = false;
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
                RenderCmd::Text { font, size, x, y, color, align, angle, start, len } => {
                    self.flush();
                    let s = list.text_of(start, len);
                    // O macroquad gira em torno do começo da linha; o contrato, em torno do ponto pedido.
                    let back = match align {
                        Align::Left => 0.0,
                        Align::Center => self.measure(font, size, s) * 0.5,
                        Align::Right => self.measure(font, size, s),
                    };
                    let (x, y) = (x - back * angle.cos(), y - back * angle.sin());
                    let params = TextParams {
                        font: self.font(font),
                        font_size: size as u16,
                        font_scale: 1.0,
                        rotation: angle,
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
                RenderCmd::Clip(r) => {
                    self.flush();
                    let screen = camera_for(View::screen(logical), logical);
                    let px = r.map(|[x0, y0, x1, y1]| crate::select_adapter::painter::scissor_px(Some(&screen), x0, y0, x1, y1, screen_dpi_scale()));
                    clipped = px.is_some();
                    let gl = unsafe { get_internal_gl() };
                    gl.quad_gl.scissor(px);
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
        if clipped {
            let gl = unsafe { get_internal_gl() };
            gl.quad_gl.scissor(None);
        }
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
/// A transição por adesivos ([`crate::stickers`]) vai por cima, qualquer que seja a tela.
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
            crate::stickers::on_frame(list, p);
            p.submit_with(list, &mut legacy);
        });
    });
    set_camera(&camera_for(View::screen(LOGICAL_HD), LOGICAL_HD));
}
