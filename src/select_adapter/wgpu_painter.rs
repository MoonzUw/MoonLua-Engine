//! Protótipo de backend winit + wgpu do `moonz_select` (só com `--features wgpu-backend`).
//!
//! Ciclo por frame (o mesmo contrato do [`AltPainter`](super::alt_painter)):
//!
//! 1. `SelectScreen::step_with(.., Some(&mut painter))` → [`Painter::submit`]: converte o
//!    `DrawList` em quads/lotes **na CPU** (vetores reaproveitados: zero alocação depois do
//!    aquecimento). Nenhuma chamada de GPU aqui.
//! 2. [`WgpuPainter::sync_cpu_textures`] (`CpuVfs`, sem macroquad) ou
//!    [`WgpuPainter::sync_textures`] (`EngineVfs`, lidas de volta do macroquad 1× por textura):
//!    sobe para a GPU as texturas que o frame usou e ainda não estão no cache.
//! 3. [`WgpuPainter::present`]: acquire do swapchain → upload dos vértices → 1 render pass →
//!    `queue.submit` → `surface.present()`, cronometrando cada etapa.
//!
//! Limitações do protótipo (de propósito): uma fonte só (atlas ASCII + Latin-1 do `vcr.ttf`,
//! ou da ProggyClean embutida se ela faltar ou for inválida; ver [`find_select_font`]), sem scissor (o corte de texto já é na última letra inteira,
//! como no `MqPainter`), sem mipmaps. Regras mantidas: sem panic (erros de wgpu viram log),
//! nada de shader além do passthrough/multiply/texto.
//!
//! Também implementa o contrato [`crate::gfx::Painter2D`] (menus, Story, Options no host wgpu): a lista vira quads
//! em [`crate::gfx::batch::run`] (puro, testado sem GPU) e entra nos mesmos lotes/vértices; texturas do contrato
//! ficam numa tabela própria (separada dos slots do Select), a fonte `Ui` é a ProggyClean embutida (a fonte
//! padrão do macroquad) e há dois pipelines a mais: `Masked` (recorte do Animate) e `Silhouette` (`PureColor`).
//! [`crate::gfx::RenderCmd::Legacy`] é pulado e contado em [`WgpuFrameStats::legacy`].

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use moonz_select::engine::Rect;
use moonz_select::ids::{FontId, TextureId};
use moonz_select::view::painter::{Align, Blend, DrawCmd, DrawList, Painter};
use winit::window::Window;

use crate::gfx::batch::{self, GlyphTable, PipeKind, QuadSink, TexKey};
use crate::gfx::{BlendFn, FxRows, GfxError, Painter2D, FX_ROWS, FX_SETS, RenderList, Tex, TexId, TextMetrics, TextureStore};

use super::painter::{clip_span, fit_prefix};
use super::cpu_vfs::CpuGfx;
use super::vfs::Gfx;

/// Vértice = `[x, y, u, v, rgba]` (u/v em **pixels** da textura; o shader normaliza).
type Vertex = [u32; 5];

const VERTEX_BYTES: u64 = std::mem::size_of::<Vertex>() as u64;
/// A área lógica (16 bytes) e os números dos efeitos de tela ([`RenderList::fx_sets`]).
const UNIFORM_BYTES: u64 = 16 + (FX_SETS * FX_ROWS * 16) as u64;
// `U.rows` do shader.
const _: () = assert!(FX_SETS * FX_ROWS == 40);
const CLEAR: wgpu::Color = wgpu::Color { r: 18.0 / 255.0, g: 12.0 / 255.0, b: 30.0 / 255.0, a: 1.0 };
/// Tamanho de rasterização do atlas da fonte (o texto é escalado a partir daqui).
const FONT_BASE_PX: f32 = 32.0;
const ATLAS_W: u32 = 512;
/// As fontes extras aparecem maiores (textos do fundo do Freeplay).
const EXTRA_BASE_PX: f32 = 48.0;

const SHADER: &str = r#"
struct U { screen: vec2<f32>, pad: vec2<f32>, rows: array<vec4<f32>, 40> };
@group(0) @binding(0) var<uniform> u: U;
@group(1) @binding(0) var t: texture_2d<f32>;
@group(1) @binding(1) var s: sampler;

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
};

@vertex
fn vs(@location(0) pos: vec2<f32>, @location(1) uv: vec2<f32>, @location(2) color: vec4<f32>) -> VOut {
    var o: VOut;
    let n = pos / u.screen * 2.0 - 1.0;
    o.pos = vec4<f32>(n.x, -n.y, 0.0, 1.0);
    o.uv = uv;
    o.color = color;
    return o;
}

fn texel(uv: vec2<f32>) -> vec4<f32> {
    let d = vec2<f32>(textureDimensions(t));
    return textureSample(t, s, uv / d);
}

@fragment
fn fs_main(i: VOut) -> @location(0) vec4<f32> {
    return i.color * texel(i.uv);
}

// Multiply com alpha (igual ao MqPainter): dst * mix(1, src, a).
@fragment
fn fs_mul(i: VOut) -> @location(0) vec4<f32> {
    let c = i.color * texel(i.uv);
    return vec4<f32>(mix(vec3<f32>(1.0), c.rgb, c.a), 1.0);
}

// Atlas da fonte em R8: canal vermelho = cobertura.
@fragment
fn fs_text(i: VOut) -> @location(0) vec4<f32> {
    return vec4<f32>(i.color.rgb, i.color.a * texel(i.uv).r);
}

// PureColor do Results (silhueta branca): rgba = (a, a, a, a).
@fragment
fn fs_sil(i: VOut) -> @location(0) vec4<f32> {
    let a = i.color.a * texel(i.uv).a;
    return vec4<f32>(a, a, a, a);
}

// ---- Blend::Backdrop: lê a cópia do quadro (`back`) e mistura no shader ----
@group(2) @binding(0) var back: texture_2d<f32>;

struct BOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) @interpolate(flat) mode: u32,
};

// O modo (`BlendFn`) vem no índice de instância: um pipeline só para todos.
@vertex
fn vs_back(@location(0) pos: vec2<f32>, @location(1) uv: vec2<f32>, @location(2) color: vec4<f32>, @builtin(instance_index) mode: u32) -> BOut {
    let n = pos / u.screen * 2.0 - 1.0;
    var o: BOut;
    o.pos = vec4<f32>(n.x, -n.y, 0.0, 1.0);
    o.uv = uv;
    o.color = color;
    o.mode = mode;
    return o;
}

fn lum(c: vec3<f32>) -> f32 { return dot(c, vec3<f32>(0.30, 0.59, 0.11)); }
fn max3(c: vec3<f32>) -> f32 { return max(max(c.r, c.g), c.b); }
fn min3(c: vec3<f32>) -> f32 { return min(min(c.r, c.g), c.b); }
fn sat(c: vec3<f32>) -> f32 { return max3(c) - min3(c); }
fn set_lum(b: vec3<f32>, l: f32) -> vec3<f32> {
    var c = b + (l - lum(b));
    let n = min3(c);
    let x = max3(c);
    if (n < 0.0) { c = l + (c - l) * l / (l - n); }
    if (x > 1.0) { c = l + (c - l) * (1.0 - l) / (x - l); }
    return c;
}
fn set_sat(c: vec3<f32>, s: f32) -> vec3<f32> {
    let n = min3(c);
    let d = max3(c) - n;
    if (d > 0.0) { return (c - n) * s / d; }
    return vec3<f32>(0.0);
}
fn hard(d: vec3<f32>, s: vec3<f32>) -> vec3<f32> {
    return select(1.0 - (1.0 - d) * (2.0 - 2.0 * s), 2.0 * d * s, s <= vec3<f32>(0.5));
}
fn soft1(d: f32, s: f32) -> f32 {
    if (s <= 0.5) { return d - (1.0 - 2.0 * s) * d * (1.0 - d); }
    var g = sqrt(d);
    if (d <= 0.25) { g = ((16.0 * d - 12.0) * d + 4.0) * d; }
    return d + (2.0 * s - 1.0) * (g - d);
}
fn dodge1(d: f32, s: f32) -> f32 {
    if (d <= 0.0) { return 0.0; }
    if (s >= 1.0) { return 1.0; }
    return min(1.0, d / (1.0 - s));
}
fn burn1(d: f32, s: f32) -> f32 {
    if (d >= 1.0) { return 1.0; }
    if (s <= 0.0) { return 0.0; }
    return 1.0 - min(1.0, (1.0 - d) / s);
}
// Fórmulas do `customBlend.frag` do FNF v0.8 (mantenha igual ao GLSL de `gfx/mq.rs`).
fn blend_fn(mode: u32, d: vec3<f32>, s: vec3<f32>) -> vec3<f32> {
    switch (mode) {
        case 0u: { return d + s - d * s; }
        case 1u: { return hard(s, d); }
        case 2u: { return min(d, s); }
        case 3u: { return max(d, s); }
        case 4u: { return hard(d, s); }
        case 5u: { return vec3<f32>(soft1(d.r, s.r), soft1(d.g, s.g), soft1(d.b, s.b)); }
        case 6u: { return vec3<f32>(dodge1(d.r, s.r), dodge1(d.g, s.g), dodge1(d.b, s.b)); }
        case 7u: { return vec3<f32>(burn1(d.r, s.r), burn1(d.g, s.g), burn1(d.b, s.b)); }
        case 8u: { return abs(d - s); }
        case 9u: { return d + s - 2.0 * d * s; }
        case 10u: { return max(d - s, vec3<f32>(0.0)); }
        case 11u: { return 1.0 - d; }
        case 12u: { return set_lum(set_sat(s, sat(d)), lum(d)); }
        case 13u: { return set_lum(set_sat(d, sat(s)), lum(d)); }
        case 14u: { return set_lum(s, lum(d)); }
        default: { return set_lum(d, lum(s)); }
    }
}

// `adjustColor.frag` do FNF v0.8; `p` = brilho, matiz, contraste, saturação (`ColorAdjust::pack`).
fn adjust(d: vec3<f32>, p: vec4<f32>) -> vec3<f32> {
    let v = floor(p * 255.0 + 0.5) - 128.0;
    let a = v.g * 0.0247369;
    let c = cos(a);
    let s = sin(a);
    let b = d + v.r / 255.0;
    let g = dot(b, vec3<f32>(0.299, 0.587, 0.114));
    var h = g + (b - g) * c + s * vec3<f32>(
        dot(b, vec3<f32>(-0.299, -0.587, 0.886)), dot(b, vec3<f32>(0.143, 0.140, -0.283)), dot(b, vec3<f32>(-0.701, 0.587, 0.114)));
    var k = 1.0 + v.b / 100.0;
    if (v.b > 0.0) { k = (0.00852259 * exp(0.0476454 * v.b) * 1.01 - 0.0086078159) * 10.0 + 1.0; }
    h = (h - 0.25) * k + 0.25;
    var t = 1.0 + v.a / 100.0;
    if (v.a > 0.0) { t = 1.0 + v.a * 0.03; }
    return clamp(mix(vec3<f32>(dot(h, vec3<f32>(0.2126, 0.7152, 0.0722))), h, t), vec3<f32>(0.0), vec3<f32>(1.0));
}

// ---- Efeitos de tela dos mods (18 a 26): mantenha igual ao GLSL de `gfx/mq.rs`. ----
fn fetch(p: vec2<f32>) -> vec3<f32> {
    let size = vec2<i32>(textureDimensions(back));
    let q = p - 0.5;
    let f = fract(q);
    let a = vec2<i32>(floor(q));
    let top = size - 1;
    let c00 = textureLoad(back, clamp(a, vec2<i32>(0), top), 0).rgb;
    let c10 = textureLoad(back, clamp(a + vec2<i32>(1, 0), vec2<i32>(0), top), 0).rgb;
    let c01 = textureLoad(back, clamp(a + vec2<i32>(0, 1), vec2<i32>(0), top), 0).rgb;
    let c11 = textureLoad(back, clamp(a + vec2<i32>(1, 1), vec2<i32>(0), top), 0).rgb;
    return mix(mix(c00, c10, f.x), mix(c01, c11, f.x), f.y);
}
fn hash1(v: f32) -> f32 { return fract(sin(v) * 43768.5453); }
fn hash2(v: vec2<f32>) -> f32 { return fract(sin(dot(v, vec2<f32>(12.9898, 78.233))) * 43768.5453); }
fn hash22(v: vec2<f32>) -> vec2<f32> { return vec2<f32>(hash2(v + 77.77), hash2(v + 999.999)); }
// As rotas dos vaga-lumes são as do shader: o mesmo sorteio.
fn route1(p: vec2<f32>) -> f32 {
    var a = fract(p.xyx * vec3<f32>(213.897, 653.453, 253.098));
    a = a + dot(a, a.yzx + 79.76);
    return fract((a.x + a.y) * a.z);
}
fn route(p: vec2<f32>) -> vec2<f32> {
    let n = route1(p);
    return vec2<f32>(n, route1(p + n));
}
fn tone(i: i32) -> vec3<f32> {
    if (i == 0) { return vec3<f32>(8.0, 24.0, 32.0) / 255.0; }
    if (i == 1) { return vec3<f32>(52.0, 104.0, 86.0) / 255.0; }
    if (i == 2) { return vec3<f32>(136.0, 192.0, 112.0) / 255.0; }
    return vec3<f32>(224.0, 248.0, 208.0) / 255.0;
}
fn effect(mode: u32, at: vec2<f32>, uv: vec2<f32>, d: vec3<f32>, c: vec4<f32>) -> vec3<f32> {
    let size = vec2<f32>(textureDimensions(back));
    let b = floor(c * 255.0 + 0.5);
    let wide = b.r * 256.0 + b.g;
    if (mode == 18u) {
        // Oito direções e quatro anéis; a soma do shader dos mods escurece um pouco, e aqui também.
        let r = b.r / 255.0 * 64.0 * size.y / 720.0;
        // O filtro do OpenFL não escurece.
        let light = select(33.0 / 42.0, 1.0, b.b > 0.5);
        if (r < 0.3) { return d * light; }
        var sum = d;
        for (var k = 0; k < 8; k = k + 1) {
            let a = f32(k) * 0.78539816;
            let dir = vec2<f32>(cos(a), sin(a)) * r;
            for (var i = 1; i <= 4; i = i + 1) { sum = sum + fetch(at + dir * f32(i) * 0.25); }
        }
        return sum / 33.0 * light;
    }
    let phase = wide / 65536.0 * 6.2831853;
    if (mode == 19u) {
        let o = 0.01 * sin(phase + length(uv) * 10.0 * b.b / 255.0 * 16.0);
        return fetch(at + vec2<f32>(o) * size);
    }
    if (mode == 20u) {
        let o = 0.05 * b.b / 255.0 * sin(phase + uv.y * b.a);
        return fetch(at + vec2<f32>(o, 0.0) * size);
    }
    if (mode == 21u) {
        if (b.a > 199.5) {
            // Quadrados: a conta do `pixel.frag` que os mods usam, com o tamanho de 0 a 8.
            let cell = vec2<f32>(wide / 65535.0 * 8.0) / vec2<f32>(500.0, 275.0);
            return fetch(at + (floor(uv / cell) * cell - uv) * size);
        }
        let seed = wide / 15.0;
        let thr = b.b / 255.0 * 0.25;
        var p = uv;
        var g = -1.0;
        for (var i = 1; i <= 5; i = i + 1) {
            let fi = f32(i);
            let h2 = hash22(vec2<f32>(fi + seed));
            let iq = floor((p * 10.0 * fi + h2) * (h2 * 2.0 - 1.0));
            if (hash2(iq) < thr) {
                p = p + hash22(iq) * 2.0 - 1.0;
                g = hash1(fi + seed);
            }
        }
        if (g < 0.0) { return d; }
        if (b.a < 1.5) { return d * g; }
        if (b.a < 2.5) { return fetch(at + vec2<f32>(0.1 * (g * 2.0 - 1.0), 0.0) * size); }
        if (b.a < 3.5) { return 1.0 - d; }
        if (b.a < 4.5) { return fetch(at + (fract(p) - uv) * size); }
        return vec3<f32>(fetch(at + vec2<f32>(0.16 * g, 0.0) * size).r, fetch(at + vec2<f32>(0.04 * g, 0.0) * size).g, fetch(at + vec2<f32>(-0.8 * g, 0.0) * size).b);
    }
    // Neve, vaga-lumes e tubo: os números vêm em `u.rows` (`RenderList::fx_rows`); a cor diz onde.
    let slot = min(u32(b.r), 7u) * 5u;
    let r0 = u.rows[slot];
    let r1 = u.rows[slot + 1u];
    let r2 = u.rows[slot + 2u];
    let t = r0.x;
    if (mode == 22u) {
        // Camadas de flocos em paralaxe, as de longe menores.
        let r3 = u.rows[slot + 3u];
        let r4 = u.rows[slot + 4u];
        let seeded = r1.y > 0.5;
        let dof = r0.y;
        let depth = r0.z;
        let width = r0.w;
        var light = 0.0;
        for (var i = 0; i < min(i32(r1.x), 64); i = i + 1) {
            let fi = f32(i);
            let far_by = 1.0 + fi * depth;
            var q = vec2<f32>(uv.x, uv.y * 0.5625);
            var sway = 7.238917;
            if (seeded) { q = (q + vec2<f32>(1280.0, 720.0)) * far_by; sway = r4.w; } else { q = q * far_by + 7.0; }
            q = q + vec2<f32>(q.y * (width * fract(fi * sway) - width * 0.5), -t / (1.0 + fi * depth * 0.03));
            var r = vec2<f32>(0.0);
            if (seeded) {
                // O sorteio do shader do mod, com os números dele.
                let n = vec3<f32>(floor(q), r2.w + fi);
                let m = floor(n) * 0.00001 + fract(n);
                let v = r2.xyz * m.x + r3.xyz * m.y + r4.xyz * m.z;
                r = fract((r3.w + m) / fract(v)).xy;
            } else {
                r = hash22(floor(q) + fi * 3.17);
            }
            let s = abs(fract(q) - 0.5 + 0.9 * r - 0.45) + 0.01 * abs(2.0 * fract(10.0 * q.yx) - 1.0);
            let far = 0.6 * max(s.x - s.y, s.x + s.y) + max(s.x, s.y) - 0.01;
            let edge = 0.005 + 0.05 * min(0.5 * abs(fi - 5.0 - dof), 1.0);
            light = light + (1.0 - smoothstep(-edge, edge, far)) * r.x / (1.0 + 0.02 * fi * depth);
        }
        return min(d + light, vec3<f32>(1.0));
    }
    if (mode == 23u) {
        // Vaga-lumes: seis pequenos (1), três maiores (2) ou os dois (3), no pano que o mod lhes deu.
        let q = ((uv - r1.xy) / r1.zw * 2.0 - 1.0) * vec2<f32>(r2.x, 1.0);
        var glow = 0.0;
        for (var i = 0; i < 6; i = i + 1) {
            let fi = f32(i);
            let r = route(vec2<f32>(fi, fi * 2.0));
            let to = distance(q, vec2<f32>(cos(t * r.x + fi) * 2.0, sin(t * r.y + fi)));
            var size_of = 0.0;
            if (abs(r0.z - 2.0) > 0.5) { size_of = 0.003; }
            if (r0.z > 1.5 && i < 3) { size_of = size_of + 0.01; }
            glow = glow + size_of / max(to, 0.001) * (sin(t + fi) / 2.5 + 0.7);
        }
        return min(d + glow * r0.y * vec3<f32>(0.5, 0.6, 0.2), vec3<f32>(1.0));
    }
    if (mode == 26u) {
        // O vidro: quanto mais perto de um canto, mais longe se busca a imagem. Fora dela não há luz.
        let c2 = uv * 2.0 - 1.0;
        let p = c2 * (1.0 + r0.x * c2.yx * c2.yx * vec2<f32>(1.0, 1.3)) * 0.5 + 0.5;
        let rim = smoothstep(vec2<f32>(0.0), vec2<f32>(0.006), p) * smoothstep(vec2<f32>(0.0), vec2<f32>(0.006), 1.0 - p);
        let row = p.y * 720.0;
        var line = 1.0;
        if (row - floor(row / 4.0) * 4.0 < 2.0) { line = 1.0 - r0.y; }
        return fetch(at + (p - uv) * size) * (rim.x * rim.y * line);
    }
    let k = wide / 65535.0;
    if (mode == 24u) {
        // Quanto mais longe do meio, mais cada cor é puxada para ele.
        let st = uv - 0.5;
        let o = -st * dot(st, st) * k * size;
        return vec3<f32>(fetch(at + o).r, fetch(at + o * 0.5).g, fetch(at + o * 0.25).b);
    }
    // Os dois tons mais perto; quase empatados, eles se alternam em xadrez.
    var first = tone(0);
    var second = first;
    var at1 = 0;
    var at2 = 0;
    var d1 = 9.0;
    var d2 = 9.0;
    for (var i = 0; i < 4; i = i + 1) {
        let c4 = tone(i);
        let e = distance(d, c4);
        if (e <= d1) {
            second = first; at2 = at1; d2 = d1;
            first = c4; at1 = i; d1 = e;
        } else if (e <= d2) {
            second = c4; at2 = i; d2 = e;
        }
    }
    if (b.b > 0.5 && d2 - d1 <= 0.125) {
        let cell = vec2<i32>(floor(uv * vec2<f32>(640.0, 360.0)));
        let light = (cell.x + cell.y) % 2 != 0;
        if (light != (at1 > at2)) { first = second; }
    }
    return mix(d, first, k);
}

// ---- Blend::Shaded: o shader de um sprite só. Mantenha igual ao `FRAG_SPRITE` de `gfx/mq.rs`. ----
// O efeito e os valores vêm no índice de instância (`SpriteFx::pack`).
fn pre(p: vec2<f32>) -> vec4<f32> {
    let c = textureSampleLevel(t, s, clamp(p, vec2<f32>(0.0), vec2<f32>(1.0)), 0.0);
    return vec4<f32>(c.rgb * c.a, c.a);
}
@fragment
fn fs_sprite(i: BOut) -> @location(0) vec4<f32> {
    let uv = i.uv / vec2<f32>(textureDimensions(t));
    let own = pre(uv);
    var c = own.rgb;
    let kind = i.mode >> 30u;
    if (kind == 0u) {
        c = mix(c, vec3<f32>(dot(c, vec3<f32>(0.2126, 0.7152, 0.0722))), f32(i.mode & 1023u) / 1023.0);
    } else if (kind == 1u) {
        let phase = f32((i.mode >> 18u) & 4095u) / 4096.0 * 6.2831853;
        let force = f32((i.mode >> 8u) & 1023u) / 1023.0 * 4.0;
        c = pre(uv + vec2<f32>(0.05 * force * sin(phase + uv.y * f32(i.mode & 255u)), 0.0)).rgb;
    } else if (kind == 2u) {
        let force = f32(i.mode & 65535u) / 65535.0;
        if ((i.mode & 65536u) != 0u) {
            let st = uv - 0.5;
            let o = -st * dot(st, st) * force;
            c = vec3<f32>(pre(uv + o).r, pre(uv + o * 0.5).g, pre(uv + o * 0.25).b);
        } else {
            let off = vec2<f32>(force * 0.05, 0.0);
            c = vec3<f32>(pre(uv - off).r, c.g, pre(uv + off).b);
        }
    } else {
        let seed = f32((i.mode >> 19u) & 2047u) / 15.0;
        let root = f32((i.mode >> 9u) & 1023u) / 1023.0;
        let thr = root * root * 0.25;
        let look = (i.mode >> 6u) & 7u;
        let cells = f32(i.mode & 63u);
        var p = uv;
        var g = -1.0;
        for (var k = 1; k <= 5; k = k + 1) {
            let fi = f32(k);
            let h2 = hash22(vec2<f32>(fi + seed));
            let iq = floor((p * cells * fi + h2) * (h2 * 2.0 - 1.0));
            if (hash2(iq) < thr) {
                p = p + hash22(iq) * 2.0 - 1.0;
                g = hash1(fi + seed);
            }
        }
        if (g >= 0.0) {
            if (look <= 1u) { c = c * g; }
            else if (look == 2u) { c = pre(uv + vec2<f32>(0.1 * (g * 2.0 - 1.0), 0.0)).rgb; }
            else if (look == 3u) { c = vec3<f32>(own.a) - c; }
            else if (look == 4u) { c = pre(fract(p)).rgb; }
            else { c = vec3<f32>(pre(uv + vec2<f32>(0.16 * g, 0.0)).r, pre(uv + vec2<f32>(0.04 * g, 0.0)).g, pre(uv - vec2<f32>(0.8 * g, 0.0)).b); }
        }
    }
    return vec4<f32>(c * i.color.rgb * i.color.a, own.a * i.color.a);
}

@fragment
fn fs_back(i: BOut) -> @location(0) vec4<f32> {
    let c = i.color * texel(i.uv);
    let d = textureLoad(back, vec2<i32>(i.pos.xy), 0).rgb;
    if (i.mode == 17u) {
        // Mantenha igual ao GLSL de `gfx/mq.rs`.
        let away = floor(c.r * 255.0 + 0.5) * 256.0 + floor(c.g * 255.0 + 0.5);
        let width = i32(textureDimensions(back).x);
        let off = i32(round(away / 65535.0 * 0.05 * f32(width)));
        let at = vec2<i32>(i.pos.xy);
        let r = textureLoad(back, vec2<i32>(max(at.x - off, 0), at.y), 0).r;
        let b = textureLoad(back, vec2<i32>(min(at.x + off, width - 1), at.y), 0).b;
        return vec4<f32>(r, d.g, b, 1.0);
    }
    if (i.mode == 16u) { return vec4<f32>(adjust(d, c), 1.0); }
    return vec4<f32>(mix(d, blend_fn(i.mode, d, c.rgb), c.a), 1.0);
}

// À parte: uma placa que recuse os efeitos continua com os modos de mistura.
@fragment
fn fs_effect(i: BOut) -> @location(0) vec4<f32> {
    let d = textureLoad(back, vec2<i32>(i.pos.xy), 0).rgb;
    return vec4<f32>(effect(i.mode, i.pos.xy, i.uv, d, i.color), 1.0);
}

// Quadro montado fora da tela -> swapchain (mesmo tamanho, 1:1).
@vertex
fn vs_blit(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(f32(i & 1u) * 4.0 - 1.0, f32(i >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_blit(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    return textureLoad(back, vec2<i32>(p.xy), 0);
}
"#;

/// Present mode pedido (`WGPU_PRESENT=fifo|mailbox|immediate`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresentChoice {
    Fifo,
    Mailbox,
    Immediate,
}

impl PresentChoice {
    /// `fifo`, `mailbox` ou `immediate`, sem diferenciar maiúsculas.
    pub fn parse(v: &str) -> Option<Self> {
        let modes = [("fifo", Self::Fifo), ("mailbox", Self::Mailbox), ("immediate", Self::Immediate)];
        modes.into_iter().find(|(n, _)| v.trim().eq_ignore_ascii_case(n)).map(|(_, m)| m)
    }

    /// O pedido em `name`. `None` = ausente, vazio ou inválido (com aviso): vale o padrão ([`default_for`](Self::default_for)).
    pub fn requested(name: &str) -> Option<Self> {
        let v = std::env::var(name).ok().filter(|v| !v.trim().is_empty())?;
        let choice = Self::parse(&v);
        if choice.is_none() {
            eprintln!("[wgpu] {name}='{v}' inválido (fifo|mailbox|immediate): usando o padrão");
        }
        choice
    }

    /// Sem pedido: Mailbox numa janela Wayland, onde o FIFO prende o jogo quando o compositor perde uma atualização; FIFO no
    /// resto. A superfície que não aceita Mailbox cai em FIFO ([`WgpuPainter::new`]).
    pub fn default_for(wayland: bool) -> Self {
        if wayland { Self::Mailbox } else { Self::Fifo }
    }

    /// [`requested`](Self::requested), ou `Fifo`.
    pub fn from_env(name: &str) -> Self {
        Self::requested(name).unwrap_or(Self::Fifo)
    }

    fn mode(self) -> wgpu::PresentMode {
        match self {
            Self::Fifo => wgpu::PresentMode::Fifo,
            Self::Mailbox => wgpu::PresentMode::Mailbox,
            Self::Immediate => wgpu::PresentMode::Immediate,
        }
    }
}

/// Tempos de um `present` (todos zero se o frame foi pulado).
#[derive(Clone, Copy, Debug, Default)]
pub struct PresentTimes {
    /// `surface.get_current_texture()` (onde FIFO/Mailbox costumam bloquear).
    pub acquire: Duration,
    /// Upload de vértices + render pass + `queue.submit`.
    pub encode_submit: Duration,
    /// Espera pela GPU, só com `MOONLUA_FRAME_SYNC=1`.
    pub gpu: Duration,
    /// `SurfaceTexture::present()`.
    pub present: Duration,
    /// `false` = swapchain indisponível (ocluso/timeout/outdated): nada foi desenhado.
    pub presented: bool,
}

impl PresentTimes {
    pub fn total(&self) -> Duration {
        self.acquire + self.encode_submit + self.gpu + self.present
    }
}

/// Contadores do último frame montado.
#[derive(Clone, Copy, Debug, Default)]
pub struct WgpuFrameStats {
    pub quads: u32,
    pub batches: u32,
    pub texts: u32,
    pub skipped: u32,
    /// Texturas referenciadas que ainda não estão na GPU (desenhadas como branco).
    pub missing_tex: u32,
    /// Marcadores `Legacy` do contrato pulados (sem paridade fora do macroquad).
    pub legacy: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pipe {
    Alpha,
    Additive,
    Multiply,
    Text,
    Masked,
    Silhouette,
    /// Precisa da cópia do quadro (`back`): fecha o render pass e copia antes de desenhar.
    Backdrop(BlendFn),
    /// Efeito de um sprite só, com os valores dele.
    Shaded(u32),
}

impl Pipe {
    /// Posição em `WgpuPainter::pipes`.
    fn index(self) -> usize {
        match self {
            Self::Alpha => 0,
            Self::Additive => 1,
            Self::Multiply => 2,
            Self::Text => 3,
            Self::Masked => 4,
            Self::Silhouette => 5,
            Self::Backdrop(f) if f.is_screen_fx() => 8,
            Self::Backdrop(_) => 6,
            Self::Shaded(_) => 7,
        }
    }

    /// Índice de instância do desenho (= modo do `fs_back` e do `fs_effect`, valores do `fs_sprite`; os outros shaders ignoram).
    fn instance(self) -> u32 {
        match self {
            Self::Backdrop(f) => u32::from(f as u8),
            // Nunca o último número: o desenho vai de `i` a `i + 1`.
            Self::Shaded(p) => p.min(u32::MAX - 1),
            _ => 0,
        }
    }

    fn of(k: PipeKind) -> Self {
        match k {
            PipeKind::Alpha => Self::Alpha,
            PipeKind::Additive => Self::Additive,
            PipeKind::Multiply => Self::Multiply,
            PipeKind::Text => Self::Text,
            PipeKind::Masked => Self::Masked,
            PipeKind::Silhouette => Self::Silhouette,
            PipeKind::Backdrop(f) => Self::Backdrop(f),
            PipeKind::Shaded(p) => Self::Shaded(p),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TexRef {
    White,
    /// Atlas do Select (`vcr.ttf` ou a embutida).
    Font,
    /// Atlas da fonte `Ui` do contrato (ProggyClean).
    UiFont,
    /// Fontes extras do Select ([`CpuGfx::fonts`]).
    ExtraFont(u32),
    /// Fonte do mod da música ([`TextureStore::load_font`]).
    ModFont(u8),
    Slot(u32),
    /// Textura do contrato (`TextureStore`).
    G2d(u32),
}

#[derive(Clone, Copy, Debug)]
struct Batch {
    pipe: Pipe,
    tex: TexRef,
    /// Recorte em coordenadas lógicas `[x0, y0, x1, y1]`.
    clip: Option<[f32; 4]>,
    first_index: u32,
    index_count: u32,
}

/// Métricas de glifo compartilhadas com o contrato (`gfx::batch`).
type Glyph = batch::GlyphMetrics;

/// Identidade da textura de origem: slots do VFS são reaproveitados após o unload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TexIdent {
    /// Textura do macroquad (`EngineVfs`).
    Mq(macroquad::miniquad::TextureId),
    /// Geração do `CpuGfx` (`CpuVfs`).
    Cpu(u64),
}

struct GpuTex {
    ident: TexIdent,
    bind: wgpu::BindGroup,
    _tex: wgpu::Texture,
}

/// Quadro fora da tela + cópia dele, só para frames com [`Pipe::Backdrop`] (criados no primeiro uso e a cada
/// mudança de tamanho). A superfície pode não aceitar `COPY_SRC`, por isso o quadro é montado aqui e vai para ela no fim.
struct Offscreen {
    size: (u32, u32),
    scene: wgpu::Texture,
    scene_view: wgpu::TextureView,
    scene_bind: wgpu::BindGroup,
    copy: wgpu::Texture,
    copy_bind: wgpu::BindGroup,
}

impl Offscreen {
    fn new(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, format: wgpu::TextureFormat, (width, height): (u32, u32)) -> Self {
        let make = |label: &str, usage: wgpu::TextureUsages| {
            let tex = device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: usage | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
            let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout,
                entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) }],
            });
            (tex, view, bind)
        };
        let (scene, scene_view, scene_bind) = make("scene", wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC);
        let (copy, _, copy_bind) = make("backdrop", wgpu::TextureUsages::COPY_DST);
        Self { size: (width, height), scene, scene_view, scene_bind, copy, copy_bind }
    }

    fn snapshot(&self, enc: &mut wgpu::CommandEncoder) {
        let (width, height) = self.size;
        enc.copy_texture_to_texture(
            self.scene.as_image_copy(),
            self.copy.as_image_copy(),
            wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        );
    }
}

/// Textura do contrato. Sem memória na placa (ainda não veio, saiu de cena ou foi recusada), é desenhada transparente.
struct Tex2d {
    w: u32,
    h: u32,
    filter: crate::gfx::Filter,
    gpu: Option<(wgpu::Texture, wgpu::BindGroup)>,
    /// Todas as linhas já subiram.
    ready: bool,
}

impl Tex2d {
    fn bytes(&self) -> u64 {
        u64::from(self.w) * u64::from(self.h) * 4
    }
}

/// Erros do wgpu que ninguém esperava: um quadro errado se repete 60 vezes por segundo, então o mesmo erro sai uma vez e depois só
/// a conta (10, 100, 1000...).
#[derive(Default)]
struct ErrorLog {
    last: String,
    times: u64,
}

impl ErrorLog {
    /// A linha do registro, se houver o que dizer.
    fn note(&mut self, e: &str) -> Option<String> {
        if self.last == e {
            self.times += 1;
            return (self.times >= 10 && self.times.to_string().trim_end_matches('0') == "1").then(|| format!("[wgpu] WARN o mesmo erro, {} vezes", self.times));
        }
        (self.last, self.times) = (e.to_owned(), 1);
        Some(format!("[wgpu] erro: {e}"))
    }
}

/// Roda `f` com os erros do wgpu presos aqui: falta de memória, validação e erro interno viram `Err`, e nada vaza para o registro
/// nem para os quadros seguintes.
fn checked<T>(device: &wgpu::Device, f: impl FnOnce() -> T) -> Result<T, String> {
    let scopes = [wgpu::ErrorFilter::Validation, wgpu::ErrorFilter::Internal, wgpu::ErrorFilter::OutOfMemory].map(|k| device.push_error_scope(k));
    let made = f();
    let mut failed = None;
    for s in scopes.into_iter().rev() {
        if let Some(e) = pollster::block_on(s.pop()) {
            failed = Some(match e {
                wgpu::Error::OutOfMemory { .. } => "sem memória de vídeo".to_owned(),
                e => e.to_string().lines().map(str::trim).collect::<Vec<_>>().join(" "),
            });
        }
    }
    match failed {
        Some(e) => Err(e),
        None => Ok(made),
    }
}

pub struct WgpuPainter {
    // ---- lado CPU (preenchido no submit) ----
    verts: Vec<Vertex>,
    batches: Vec<Batch>,
    /// Slots referenciados neste frame (para o `sync_textures`).
    used: Vec<u32>,
    /// Fonte do Select (`vcr.ttf` ou embutida), `base_px` = tamanho de rasterização.
    font: GlyphTable,
    /// Uma por entrada de [`CpuGfx::fonts`]; `None` = arquivo ruim (vale a do Select).
    extra_fonts: Vec<Option<(GlyphTable, wgpu::BindGroup, wgpu::Texture)>>,
    /// Fontes do mod da música.
    mod_fonts: [Option<(GlyphTable, wgpu::BindGroup, wgpu::Texture)>; crate::gfx::MOD_FONTS],
    /// Fonte `Ui` do contrato (ProggyClean embutida).
    ui_font: GlyphTable,
    /// Cor de limpeza do frame (o `submit` do contrato pode trocar; o do Select volta ao fundo do Select).
    clear: wgpu::Color,
    /// Swapchain `Suboptimal` no último acquire: reconfigura no próximo `present`.
    reconfigure: bool,
    pending: WgpuFrameStats,
    last: WgpuFrameStats,
    logical: (f32, f32),

    // ---- lado GPU ----
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    pipes: [wgpu::RenderPipeline; 9],
    blit: wgpu::RenderPipeline,
    back_layout: wgpu::BindGroupLayout,
    offscreen: Option<Offscreen>,
    tex_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    sampler_nearest: wgpu::Sampler,
    uniform: wgpu::Buffer,
    uniform_bind: wgpu::BindGroup,
    uniform_val: (f32, f32),
    /// Os números dos efeitos de tela deste quadro, e quantos são.
    fx: [FxRows; FX_SETS],
    fx_len: usize,
    vbuf: wgpu::Buffer,
    vbuf_verts: u64,
    ibuf: wgpu::Buffer,
    ibuf_quads: u64,
    white_bind: wgpu::BindGroup,
    _white: wgpu::Texture,
    font_bind: wgpu::BindGroup,
    _font: wgpu::Texture,
    /// 1x1 transparente, no lugar de uma textura do contrato que não está na placa.
    clear_bind: wgpu::BindGroup,
    _clear: wgpu::Texture,
    ui_font_bind: wgpu::BindGroup,
    _ui_font: wgpu::Texture,
    slots: Vec<Option<GpuTex>>,
    /// De que [`CpuGfx`] são os `slots` e as `extra_fonts`.
    owner: u64,
    /// Recorte do comando que está sendo montado.
    clip: Option<[f32; 4]>,
    /// Texturas do contrato; `g2d[0]` sempre `None` (= `TexId::WHITE`).
    g2d: Vec<Option<Tex2d>>,
    g2d_free: Vec<u32>,
    ledger: crate::gfx::stream::Ledger,
    /// Bytes escritos desde a última vez que a fila andou.
    staged: usize,

    pub adapter_info: String,
    /// Backend que venceu o [`backend_plan`].
    pub backend: wgpu::Backend,
    /// Como ele foi escolhido (`automático`, `fallback: ...`, `forçado por WGPU_BACKEND=...`).
    pub backend_note: String,
    /// Fonte que foi para o atlas (`vcr.ttf`, embutida ou blocos).
    pub font_origin: FontOrigin,
    pub present_mode: wgpu::PresentMode,
    /// Diagnóstico: espera a GPU a cada quadro (`MOONLUA_FRAME_SYNC`).
    gpu_sync: bool,
    pub format: wgpu::TextureFormat,
    pub uploads: u32,
    pub upload_time: Duration,
    /// Modos de apresentação que a superfície aceita ([`set_present`](Self::set_present) troca sem recriar nada).
    present_modes: Vec<wgpu::PresentMode>,
}

#[inline]
fn rgba_bits(c: u32) -> u32 {
    // 0xRRGGBBAA -> bytes [R, G, B, A] na memória (Unorm8x4).
    u32::from_ne_bytes(c.to_be_bytes())
}

#[inline]
fn valid(r: &Rect) -> bool {
    r.x.is_finite() && r.y.is_finite() && r.w.is_finite() && r.h.is_finite() && r.w != 0.0 && r.h != 0.0
}

fn quad_indices(quads: u64) -> Vec<u32> {
    let mut v = Vec::with_capacity((quads * 6) as usize);
    for q in 0..quads as u32 {
        let b = q * 4;
        v.extend_from_slice(&[b, b + 1, b + 2, b, b + 2, b + 3]);
    }
    v
}

/// Fonte de fallback embutida (ProggyClean, MIT; a mesma fonte padrão do macroquad, ver
/// `fonts/LICENSE-ProggyClean.txt`). Cobre 32..=126 e 160..=255.
pub const FALLBACK_FONT: &[u8] = include_bytes!("fonts/ProggyClean.ttf");
/// A ProggyClean é desenhada numa grade de 13 px: rasterizar em 2× deixa o pixel nítido.
const FALLBACK_BASE_PX: f32 = 26.0;

/// De onde veio a fonte do atlas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontOrigin {
    /// O arquivo pedido (normalmente `fonts/vcr.ttf`).
    File,
    /// [`FALLBACK_FONT`] (arquivo ausente ou inválido).
    Embedded,
    /// Último recurso se nem a embutida carregar (não deveria acontecer): barrinhas.
    Blocks,
}

impl FontOrigin {
    pub fn label(self) -> &'static str {
        match self {
            Self::File => "vcr.ttf",
            Self::Embedded => "ProggyClean embutida",
            Self::Blocks => "blocos",
        }
    }
}

/// Procura a fonte do Select para o backend wgpu, sem mexer no VFS:
///
/// 1. `MOONLUA_FONT=<arquivo>` (se existir);
/// 2. `Roots::font_file("fonts/vcr")` (mods → dependencies → assets, com `preload/`/`shared/`);
/// 3. `<raiz>/fonts/` de cada raiz sem diferenciar maiúsculas (`VCR.TTF`, `vcr.otf`,
///    `VCR OSD Mono.ttf`...), porque cópias do V-Slice/Psych às vezes vêm com outro nome.
///
/// Roda só na inicialização (aloca à vontade).
pub fn find_select_font(roots: &super::vfs::Roots) -> Option<std::path::PathBuf> {
    if let Some(p) = std::env::var_os("MOONLUA_FONT").map(std::path::PathBuf::from) {
        if p.is_file() {
            return Some(p);
        }
        eprintln!("[wgpu] MOONLUA_FONT={} não existe: procurando fonts/vcr.ttf", p.display());
    }
    if let Some(p) = roots.font_file("fonts/vcr") {
        return Some(p);
    }
    roots.all().find_map(|root| {
        let rd = std::fs::read_dir(root.join("fonts")).ok()?;
        let mut hits: Vec<std::path::PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file())
            .filter(|p| {
                let name = p.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
                (name.ends_with(".ttf") || name.ends_with(".otf")) && name.starts_with("vcr")
            })
            .collect();
        hits.sort(); // determinístico: `vcr.ttf` antes de `vcr osd mono.ttf`
        hits.into_iter().next()
    })
}

/// Recorte lógico `[x0, y0, x1, y1]` em pixels do alvo `[x, y, largura, altura]`, sem sair dele (o wgpu recusa).
fn scissor_of(c: [f32; 4], k: f32, origin: [f32; 2], size: (u32, u32)) -> [u32; 4] {
    let at = |v: f32, o: f32, max: u32| (v * k + o).round().clamp(0.0, max as f32) as u32;
    let (x0, x1) = (at(c[0], origin[0], size.0), at(c[2], origin[0], size.0));
    let (y0, y1) = (at(c[1], origin[1], size.1), at(c[3], origin[1], size.1));
    [x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0)]
}

fn pipe_of(blend: Blend) -> Pipe {
    match blend {
        Blend::Alpha => Pipe::Alpha,
        Blend::Additive => Pipe::Additive,
        Blend::Multiply => Pipe::Multiply,
    }
}

fn parse_font(bytes: Vec<u8>, what: &str) -> Option<fontdue::Font> {
    fontdue::Font::from_bytes(bytes, fontdue::FontSettings::default()).map_err(|e| eprintln!("[wgpu] fonte {what}: {e}")).ok()
}

/// Atlas R8 (`ATLAS_W` × altura) + tabela de glifos + tamanho de rasterização + origem.
/// Ordem: `path` → [`FALLBACK_FONT`] → glifos-bloco (só se a embutida falhar).
fn build_font_atlas(path: Option<&Path>) -> (Vec<u8>, u32, Box<[Glyph; 256]>, f32, FontOrigin) {
    let from_file = path.and_then(|p| {
        let bytes = std::fs::read(p).map_err(|e| eprintln!("[wgpu] fonte {}: {e}", p.display())).ok()?;
        parse_font(bytes, &p.display().to_string())
    });
    let (font, base, origin) = match from_file {
        Some(f) => (Some(f), FONT_BASE_PX, FontOrigin::File),
        None => match parse_font(FALLBACK_FONT.to_vec(), "embutida") {
            Some(f) => (Some(f), FALLBACK_BASE_PX, FontOrigin::Embedded),
            None => (None, FONT_BASE_PX, FontOrigin::Blocks),
        },
    };
    let Some(font) = font else {
        let (px, h, glyphs, line) = block_atlas();
        return (px, h, glyphs, line, origin);
    };
    let (px, h, glyphs) = raster_atlas(&font, base);
    (px, h, glyphs, base, origin)
}

/// Só o bloco branco 4×4 em (0,0) e glifos-bloco (o layout/custo continuam parecidos).
fn block_atlas() -> (Vec<u8>, u32, Box<[Glyph; 256]>, f32) {
    let mut glyphs = Box::new([Glyph::default(); 256]);
    let mut px = vec![0u8; (ATLAS_W * 4) as usize];
    for y in 0..4 {
        for x in 0..4 {
            px[(y * ATLAS_W + x) as usize] = 255;
        }
    }
    let block = Glyph { u: 1.0, v: 1.0, w: 2.0, h: 2.0, xmin: 2.0, ymin: 0.0, adv: FONT_BASE_PX * 0.6, dw: FONT_BASE_PX * 0.45, dh: FONT_BASE_PX * 0.6 };
    for (c, g) in glyphs.iter_mut().enumerate() {
        *g = if c == 32 { Glyph { dw: 0.0, dh: 0.0, ..block } } else { block };
    }
    (px, 4, glyphs, FONT_BASE_PX)
}

fn raster_atlas(font: &fontdue::Font, base: f32) -> (Vec<u8>, u32, Box<[Glyph; 256]>) {
    let mut glyphs = Box::new([Glyph::default(); 256]);
    // Empacota em linhas. Começa com o bloco branco 4×4. Caracteres que a fonte não tem
    // (índice 0 = `.notdef`, a "caixa branca") não entram: viram '?' abaixo.
    let chars: Vec<u8> = (32u8..=126).chain(160u8..=255).filter(|&c| c == b' ' || c == b'?' || font.lookup_glyph_index(c as char) != 0).collect();
    let mut rasters = Vec::with_capacity(chars.len());
    for &c in &chars {
        rasters.push((c, font.rasterize(c as char, base)));
    }
    let (mut x, mut y, mut row_h) = (6u32, 0u32, 4u32);
    let mut placed = Vec::with_capacity(rasters.len());
    for (c, (m, _)) in &rasters {
        let (w, h) = (m.width as u32, m.height as u32);
        if x + w + 1 > ATLAS_W {
            x = 0;
            y += row_h + 1;
            row_h = 0;
        }
        placed.push((*c, x, y));
        x += w + 1;
        row_h = row_h.max(h);
    }
    let height = (y + row_h + 1).max(4);
    let mut px = vec![0u8; (ATLAS_W * height) as usize];
    for yy in 0..4 {
        for xx in 0..4 {
            px[(yy * ATLAS_W + xx) as usize] = 255;
        }
    }
    for ((c, (m, bmp)), (_, gx, gy)) in rasters.iter().zip(&placed) {
        for row in 0..m.height {
            let dst = ((gy + row as u32) * ATLAS_W + gx) as usize;
            let src = row * m.width;
            if let (Some(d), Some(s)) = (px.get_mut(dst..dst + m.width), bmp.get(src..src + m.width)) {
                d.copy_from_slice(s);
            }
        }
        glyphs[*c as usize] = Glyph {
            u: *gx as f32,
            v: *gy as f32,
            w: m.width as f32,
            h: m.height as f32,
            xmin: m.xmin as f32,
            ymin: m.ymin as f32,
            adv: m.advance_width,
            dw: m.width as f32,
            dh: m.height as f32,
        };
    }
    // Sem glifo (controle, 127..160, ou ausente na fonte): usa o '?'.
    let q = glyphs[b'?' as usize];
    let mut have = [false; 256];
    for &c in &chars {
        have[c as usize] = true;
    }
    for (c, g) in glyphs.iter_mut().enumerate() {
        if !have[c] {
            *g = q;
        }
    }
    (px, height, glyphs)
}

// ---------------------------------------------------------------------------
// Escolha de backend (Vulkan primeiro, depois Metal / DX12 / GL)
// ---------------------------------------------------------------------------

/// Ordem de preferência. Metal só existe no macOS e DX12 só no Windows (o `enabled` do
/// binário já tira os que não foram compilados); GL é o último recurso em todo lugar.
pub const BACKEND_ORDER: [wgpu::Backends; 4] = [wgpu::Backends::VULKAN, wgpu::Backends::METAL, wgpu::Backends::DX12, wgpu::Backends::GL];

pub fn backend_label(b: wgpu::Backend) -> &'static str {
    match b {
        wgpu::Backend::Vulkan => "Vulkan",
        wgpu::Backend::Metal => "Metal",
        wgpu::Backend::Dx12 => "DX12",
        wgpu::Backend::Gl => "GL",
        wgpu::Backend::BrowserWebGpu => "WebGPU",
        wgpu::Backend::Noop => "noop",
    }
}

fn backends_label(b: wgpu::Backends) -> &'static str {
    if b == wgpu::Backends::VULKAN {
        "Vulkan"
    } else if b == wgpu::Backends::METAL {
        "Metal"
    } else if b == wgpu::Backends::DX12 {
        "DX12"
    } else if b == wgpu::Backends::GL {
        "GL"
    } else {
        "?"
    }
}

/// Tentativas em ordem + de onde elas vieram.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackendPlan {
    pub attempts: Vec<wgpu::Backends>,
    /// `Some(valor)` = o usuário forçou `WGPU_BACKEND=valor` (só esses entram).
    pub forced: Option<String>,
}

/// Monta a ordem de tentativas (puro, testável).
///
/// * `WGPU_BACKEND` válido (`vulkan`, `gl`, `dx12`, `metal`, ou lista `vulkan,gl`): só esses,
///   na ordem de [`BACKEND_ORDER`], ignorando `allowed` — o launcher manda.
/// * ausente, vazio ou sem nenhum nome conhecido: `allowed` na ordem de [`BACKEND_ORDER`]
///   (com aviso se o valor era inválido).
/// * `enabled` = backends compilados neste binário.
pub fn backend_plan(allowed: wgpu::Backends, env: Option<&str>, enabled: wgpu::Backends) -> BackendPlan {
    let env = env.map(str::trim).filter(|v| !v.is_empty());
    let forced = env.and_then(|v| {
        let set = wgpu::Backends::from_comma_list(v) & (wgpu::Backends::VULKAN | wgpu::Backends::METAL | wgpu::Backends::DX12 | wgpu::Backends::GL);
        if set.is_empty() {
            eprintln!("[wgpu] WGPU_BACKEND='{v}' não reconhecido (vulkan|gl|dx12|metal): usando a ordem automática");
            None
        } else {
            Some((set, v.to_owned()))
        }
    });
    let pool = forced.as_ref().map_or(allowed, |(set, _)| *set);
    let attempts: Vec<wgpu::Backends> = BACKEND_ORDER.iter().copied().filter(|b| pool.contains(*b) && enabled.contains(*b)).collect();
    if let Some((set, v)) = &forced {
        if attempts.is_empty() {
            eprintln!("[wgpu] WGPU_BACKEND='{v}' ({set:?}) não foi compilado neste binário (disponíveis: {enabled:?})");
        }
    }
    BackendPlan { attempts, forced: forced.map(|(_, v)| v) }
}

/// Superfície + adaptador + dispositivo + fila de uma tentativa que deu certo.
type GpuParts = (wgpu::Surface<'static>, wgpu::Adapter, wgpu::Device, wgpu::Queue);

struct Gpu {
    surface: wgpu::Surface<'static>,
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    note: String,
}

/// Uma tentativa completa (instância → superfície → adaptador → dispositivo) em `backend`.
/// Panic interno do driver/wgpu vira `Err` e a próxima tentativa segue.
fn try_backend(window: &Arc<Window>, display: &winit::event_loop::OwnedDisplayHandle, backend: wgpu::Backends) -> Result<GpuParts, String> {
    let attempt = || -> Result<_, String> {
        let mut desc = wgpu::InstanceDescriptor::new_with_display_handle(Box::new(display.clone())).with_env();
        desc.backends = backend; // a ordem é nossa; flags/opções do ambiente continuam valendo
        let instance = wgpu::Instance::new(desc);
        let surface = instance.create_surface(window.clone()).map_err(|e| format!("create_surface: {e}"))?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
            ..Default::default()
        }))
        .map_err(|e| format!("request_adapter: {e}"))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("moonlua-select"),
            required_limits: wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits()),
            ..Default::default()
        }))
        .map_err(|e| format!("request_device: {e}"))?;
        Ok((surface, adapter, device, queue))
    };
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(attempt)).unwrap_or_else(|_| Err("pânico no driver/wgpu (veja a mensagem acima)".to_owned()))
}

/// Percorre o plano. Um adaptador de **software** (lavapipe/llvmpipe/WARP) só vence se nenhum
/// backend seguinte achar uma GPU de verdade (ex.: Vulkan quebrado do driver + lavapipe instalado).
fn open_gpu(window: &Arc<Window>, display: &winit::event_loop::OwnedDisplayHandle, plan: &BackendPlan) -> Result<Gpu, String> {
    if plan.attempts.is_empty() {
        return Err("nenhum backend para tentar (veja WGPU_BACKEND)".to_owned());
    }
    let mut failed: Vec<String> = Vec::new();
    let mut software: Option<(GpuParts, &'static str)> = None;
    for (i, &b) in plan.attempts.iter().enumerate() {
        let name = backends_label(b);
        let next = plan.attempts.get(i + 1).map_or("— fim da lista", |n| backends_label(*n));
        match try_backend(window, display, b) {
            Ok(g) if g.1.get_info().device_type == wgpu::DeviceType::Cpu => {
                let what = g.1.get_info().name;
                if software.is_none() {
                    if i + 1 < plan.attempts.len() {
                        eprintln!("[wgpu] {name}: só adaptador de software ({what}); tentando {next} atrás de uma GPU");
                    }
                    software = Some((g, name));
                } else {
                    // Também software: o primeiro da ordem continua valendo.
                    eprintln!("[wgpu] {name}: também só software ({what}); próximo: {next}");
                }
            }
            Ok((surface, adapter, device, queue)) => {
                let note = describe(plan, &failed);
                // Achou GPU de verdade: descarta o candidato de software.
                drop(software);
                return Ok(Gpu { surface, adapter, device, queue, note });
            }
            Err(e) => {
                eprintln!("[wgpu] AVISO: {name} indisponível ({e}); próximo: {next}");
                failed.push(name.to_owned());
            }
        }
    }
    match software {
        Some(((surface, adapter, device, queue), name)) => {
            let mut note = describe(plan, &failed);
            note.push_str(&format!("; sem GPU de hardware, usando o software do {name}"));
            Ok(Gpu { surface, adapter, device, queue, note })
        }
        None => Err(format!("nenhum backend funcionou (tentados: {})", failed.join(", "))),
    }
}

fn describe(plan: &BackendPlan, failed: &[String]) -> String {
    match (&plan.forced, failed.is_empty()) {
        (Some(v), true) => format!("forçado por WGPU_BACKEND={v}"),
        (Some(v), false) => format!("forçado por WGPU_BACKEND={v}; falharam: {}", failed.join(", ")),
        (None, true) => "automático".to_owned(),
        (None, false) => format!("fallback: {} falhou", failed.join(", ")),
    }
}

impl WgpuPainter {
    /// Cria instância/superfície/dispositivo para `window`, tentando os backends na ordem do
    /// [`backend_plan`] (Vulkan → Metal → DX12 → GL, ou só os de `WGPU_BACKEND`). `font`: `vcr.ttf` (ausente, ilegível
    /// ou inválida = [`FALLBACK_FONT`] embutida; nunca vira blocos se a embutida carregar).
    /// `backends`: backends permitidos se `WGPU_BACKEND` não estiver definido (a ordem é sempre
    /// a do plano). Com o macroquad
    /// vivo no mesmo processo use [`wgpu::Backends::PRIMARY`] (o GLES/EGL do wgpu briga com o
    /// contexto GL do macroquad). Um panic interno do wgpu na criação vira `Err`.
    pub fn new(
        window: Arc<Window>,
        display: winit::event_loop::OwnedDisplayHandle,
        choice: PresentChoice,
        font: Option<&Path>,
        backends: wgpu::Backends,
    ) -> Result<Self, String> {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| Self::create(window, display, choice, font, backends)))
            .unwrap_or_else(|_| Err("o wgpu entrou em pânico na inicialização (veja a mensagem acima)".to_owned()))
    }

    fn create(
        window: Arc<Window>,
        display: winit::event_loop::OwnedDisplayHandle,
        choice: PresentChoice,
        font: Option<&Path>,
        backends: wgpu::Backends,
    ) -> Result<Self, String> {
        let plan = backend_plan(backends, std::env::var("WGPU_BACKEND").ok().as_deref(), wgpu::Instance::enabled_backend_features());
        let gpu = open_gpu(&window, &display, &plan)?;
        let (surface, adapter, device, queue) = (gpu.surface, gpu.adapter, gpu.device, gpu.queue);
        let info = adapter.get_info();
        let adapter_info = format!("{} ({:?}, {:?})", info.name, info.backend, info.device_type);
        let backend = info.backend;
        let backend_note = gpu.note;
        eprintln!("[wgpu] backend escolhido: {} | {} | {}", backend_label(backend), adapter_info, backend_note);
        // Erros de validação viram log em vez de panic.
        let log = std::sync::Mutex::new(ErrorLog::default());
        device.on_uncaptured_error(Arc::new(move |e: wgpu::Error| {
            if let Some(l) = log.lock().unwrap_or_else(std::sync::PoisonError::into_inner).note(&e.to_string()) {
                eprintln!("{l}");
            }
        }));

        let caps = surface.get_capabilities(&adapter);
        // Sem sRGB: as cores do DrawList já são "de tela", igual ao macroquad/GL.
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| !f.has_srgb_suffix())
            .or_else(|| caps.formats.first().copied())
            .ok_or("superfície sem formatos")?;
        let want = choice.mode();
        let present_modes = caps.present_modes.clone();
        let present_mode = if caps.present_modes.contains(&want) {
            want
        } else {
            eprintln!("[wgpu] {want:?} não suportado aqui (há {:?}); usando Fifo", caps.present_modes);
            wgpu::PresentMode::Fifo
        };
        let size = window.inner_size();
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            color_space: Default::default(),
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode,
            desired_maximum_frame_latency: 2,
            alpha_mode: caps.alpha_modes.first().copied().unwrap_or(wgpu::CompositeAlphaMode::Auto),
            view_formats: Vec::new(),
        };
        surface.configure(&device, &config);

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("select"), source: wgpu::ShaderSource::Wgsl(SHADER.into()) });
        let uni_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("uniform"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                count: None,
            }],
        });
        let tex_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tex"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("select"),
            bind_group_layouts: &[Some(&uni_layout), Some(&tex_layout)],
            immediate_size: 0,
        });
        // Grupo 2 = cópia do quadro (`Blend::Backdrop`) ou o quadro pronto (blit).
        let back_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("backdrop"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let layout_back = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("backdrop"),
            bind_group_layouts: &[Some(&uni_layout), Some(&tex_layout), Some(&back_layout)],
            immediate_size: 0,
        });

        let alpha = wgpu::BlendState::ALPHA_BLENDING;
        let keep_alpha = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add };
        let additive = wgpu::BlendState {
            color: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::SrcAlpha, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add },
            alpha: keep_alpha,
        };
        let multiply = wgpu::BlendState {
            color: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Dst, dst_factor: wgpu::BlendFactor::Zero, operation: wgpu::BlendOperation::Add },
            alpha: keep_alpha,
        };
        let attrs = wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Unorm8x4];
        let quads = [Some(wgpu::VertexBufferLayout { array_stride: VERTEX_BYTES, step_mode: wgpu::VertexStepMode::Vertex, attributes: &attrs })];
        let pipeline = |label: &str, layout: &wgpu::PipelineLayout, vs: &str, fs: &str, buffers: &[Option<wgpu::VertexBufferLayout>], blend: Option<wgpu::BlendState>| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(vs),
                    compilation_options: Default::default(),
                    buffers,
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState { format, blend, write_mask: wgpu::ColorWrites::ALL })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let make = |label: &str, fs: &str, blend: wgpu::BlendState| pipeline(label, &layout, "vs", fs, &quads, Some(blend));
        // O shader já devolve a cor misturada; só o alfa do destino é preservado.
        let replace = wgpu::BlendState {
            color: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::Zero, operation: wgpu::BlendOperation::Add },
            alpha: keep_alpha,
        };
        // Recorte do Animate (`Clpb`): src·dstA + dst·(1−dstA), alfa do destino preservado.
        let masked = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::DstAlpha,
                dst_factor: wgpu::BlendFactor::OneMinusDstAlpha,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: keep_alpha,
        };
        let backdrop = pipeline("backdrop", &layout_back, "vs_back", "fs_back", &quads, Some(replace));
        // Recusado, ninguém mais pede estes efeitos ([`crate::gfx::screen_fx_ok`]); o lugar dele fica com um que nunca é usado assim.
        let effects = checked(&device, || pipeline("effects", &layout_back, "vs_back", "fs_effect", &quads, Some(replace)));
        let effects = effects.unwrap_or_else(|e| {
            crate::gfx::refuse_screen_fx(&e);
            backdrop.clone()
        });
        // Ordem = `Pipe::index`.
        let pipes = [
            make("alpha", "fs_main", alpha),
            make("additive", "fs_main", additive),
            make("multiply", "fs_mul", multiply),
            make("text", "fs_text", alpha),
            make("masked", "fs_main", masked),
            make("silhouette", "fs_sil", alpha),
            backdrop,
            pipeline("sprite", &layout, "vs_back", "fs_sprite", &quads, Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING)),
            effects,
        ];
        let blit = pipeline("blit", &layout_back, "vs_blit", "fs_blit", &[], None);

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("linear"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let sampler_nearest = device.create_sampler(&wgpu::SamplerDescriptor { label: Some("nearest"), ..Default::default() });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("uniform"),
            size: UNIFORM_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let uniform_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("uniform"),
            layout: &uni_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() }],
        });

        let me_tex = |label: &str, w: u32, h: u32, fmt: wgpu::TextureFormat, bpp: u32, data: &[u8]| {
            upload_texture(&device, &queue, &tex_layout, &sampler, label, w, h, fmt, bpp, data)
        };
        let (white, white_bind) = me_tex("white", 1, 1, wgpu::TextureFormat::Rgba8Unorm, 4, &[255; 4])?;
        let (clear, clear_bind) = me_tex("clear", 1, 1, wgpu::TextureFormat::Rgba8Unorm, 4, &[0; 4])?;
        let (atlas, atlas_h, glyphs, font_line, font_origin) = build_font_atlas(font);
        let (font_tex, font_bind) = me_tex("font", ATLAS_W, atlas_h, wgpu::TextureFormat::R8Unorm, 1, &atlas)?;
        // Fonte `Ui` do contrato: sempre a ProggyClean embutida (a mesma do `draw_text(.., None, ..)` do macroquad).
        let (ui_atlas, ui_h, ui_glyphs, ui_line, _) = build_font_atlas(None);
        let (ui_font_tex, ui_font_bind) = me_tex("ui-font", ATLAS_W, ui_h, wgpu::TextureFormat::R8Unorm, 1, &ui_atlas)?;

        let vbuf_verts = 4096;
        let ibuf_quads = 1024;
        let vbuf = make_vbuf(&device, vbuf_verts);
        let ibuf = make_ibuf(&device, &queue, ibuf_quads);

        Ok(Self {
            verts: Vec::with_capacity(vbuf_verts as usize),
            batches: Vec::with_capacity(256),
            used: Vec::with_capacity(64),
            font: GlyphTable { glyphs, base_px: font_line },
            extra_fonts: Vec::new(),
            mod_fonts: Default::default(),
            ui_font: GlyphTable { glyphs: ui_glyphs, base_px: ui_line },
            clear: CLEAR,
            reconfigure: false,
            pending: WgpuFrameStats::default(),
            last: WgpuFrameStats::default(),
            logical: (1280.0, 720.0),
            window,
            surface,
            device,
            queue,
            config,
            pipes,
            blit,
            back_layout,
            offscreen: None,
            tex_layout,
            sampler,
            sampler_nearest,
            uniform,
            uniform_bind,
            uniform_val: (0.0, 0.0),
            fx: Default::default(),
            fx_len: 0,
            vbuf,
            vbuf_verts,
            ibuf,
            ibuf_quads,
            white_bind,
            _white: white,
            font_bind,
            _font: font_tex,
            ui_font_bind,
            _ui_font: ui_font_tex,
            clear_bind,
            _clear: clear,
            slots: Vec::new(),
            owner: 0,
            clip: None,
            g2d: vec![None],
            g2d_free: Vec::new(),
            ledger: {
                // A resposta sobre a placa chega antes da primeira música.
                let _ = crate::gfx::stream::card();
                crate::gfx::stream::Ledger::from_env()
            },
            staged: 0,
            adapter_info,
            backend,
            backend_note,
            font_origin,
            present_mode,
            gpu_sync: crate::frame_log::wants_gpu_sync(),
            format,
            uploads: 0,
            upload_time: Duration::ZERO,
            present_modes,
        })
    }

    /// Modo de apresentação em uso (o pedido pode ter caído em `Fifo` se a superfície não aceitava).
    pub fn present_choice(&self) -> PresentChoice {
        match self.config.present_mode {
            wgpu::PresentMode::Mailbox => PresentChoice::Mailbox,
            wgpu::PresentMode::Immediate => PresentChoice::Immediate,
            _ => PresentChoice::Fifo,
        }
    }

    /// A superfície aceita esse modo?
    pub fn supports_present(&self, choice: PresentChoice) -> bool {
        self.present_modes.contains(&choice.mode())
    }

    /// Troca o modo de apresentação na hora (só reconfigura o swapchain; pipelines, buffers e texturas ficam).
    /// `false` = não suportado ou já é esse.
    pub fn set_present(&mut self, choice: PresentChoice) -> bool {
        let want = choice.mode();
        if self.config.present_mode == want || !self.present_modes.contains(&want) {
            return false;
        }
        self.config.present_mode = want;
        self.present_mode = want;
        self.surface.configure(&self.device, &self.config);
        true
    }

    pub fn last_stats(&self) -> WgpuFrameStats {
        self.last
    }

    pub fn window(&self) -> &Window {
        &self.window
    }

    /// Reconfigura o swapchain (janela redimensionada / superfície desatualizada).
    /// Mesmo tamanho = nada (vários `Resized` iguais, ou o `resize` da retomada, não reconfiguram de novo).
    pub fn resize(&mut self, w: u32, h: u32) {
        if w == 0 || h == 0 || (w == self.config.width && h == self.config.height) {
            return;
        }
        self.config.width = w;
        self.config.height = h;
        self.surface.configure(&self.device, &self.config);
    }

    /// Sobe as texturas usadas no último `submit` que faltam (ou mudaram) na GPU.
    /// Devolve quantas foram enviadas. Depois do aquecimento: só compara ids (sem alocar).
    pub fn sync_textures(&mut self, gfx: &Gfx) -> u32 {
        let mut sent = 0;
        for i in 0..self.used.len() {
            let id = self.used[i];
            let Some(t) = gfx.texture(TextureId(id)) else { continue };
            let ident = TexIdent::Mq(t.raw_miniquad_id());
            let fresh = matches!(self.slots.get(id as usize), Some(Some(g)) if g.ident == ident);
            if fresh {
                continue;
            }
            let t0 = Instant::now();
            let img = t.get_texture_data();
            let (w, h) = (u32::from(img.width), u32::from(img.height));
            if w == 0 || h == 0 || img.bytes.len() < (w * h * 4) as usize {
                continue;
            }
            self.put_slot(id, ident, w, h, &img.bytes, false);
            self.upload_time += t0.elapsed();
            sent += 1;
        }
        sent
    }

    /// Como [`sync_textures`](Self::sync_textures), mas do [`CpuGfx`] (sem macroquad).
    /// Depois do upload os pixels saem da RAM (`take_pixels`): só a GPU guarda a imagem.
    /// Depois do aquecimento: só compara gerações (sem alocar).
    pub fn sync_cpu_textures(&mut self, gfx: &mut CpuGfx) -> u32 {
        let mut sent = 0;
        if self.owner != gfx.id {
            // Outra sessão do Select (reaberto, ou com outros mods): nada da anterior vale, e a GPU a esquece.
            self.owner = gfx.id;
            let old: u64 = self.slots.drain(..).flatten().map(|g| tex_bytes(&g._tex)).sum();
            self.ledger.sub(old);
            self.extra_fonts.clear();
        }
        while let Some(path) = gfx.fonts.get(self.extra_fonts.len()) {
            let loaded = std::fs::read(path).ok().and_then(|b| parse_font(b, &path.display().to_string())).and_then(|f| {
                let (px, h, glyphs) = raster_atlas(&f, EXTRA_BASE_PX);
                let (tex, bind) =
                    upload_texture(&self.device, &self.queue, &self.tex_layout, &self.sampler, "font-extra", ATLAS_W, h, wgpu::TextureFormat::R8Unorm, 1, &px).map_err(|e| eprintln!("[wgpu] WARN fonte extra: {e}")).ok()?;
                Some((GlyphTable { glyphs, base_px: EXTRA_BASE_PX }, bind, tex))
            });
            self.extra_fonts.push(loaded);
        }
        for i in 0..self.used.len() {
            let id = self.used[i];
            let Some(t) = gfx.texture(TextureId(id)) else { continue };
            let ident = TexIdent::Cpu(t.generation);
            if matches!(self.slots.get(id as usize), Some(Some(g)) if g.ident == ident) {
                continue;
            }
            let (w, h, nearest) = (t.w, t.h, t.nearest);
            let t0 = Instant::now();
            let Some(px) = gfx.take_pixels(TextureId(id)) else {
                // Já subiu antes numa geração que a GPU perdeu (não deveria acontecer): fica branco.
                continue;
            };
            if w == 0 || h == 0 || px.len() < (w as usize) * (h as usize) * 4 {
                continue;
            }
            self.put_slot(id, ident, w, h, &px, nearest);
            self.upload_time += t0.elapsed();
            sent += 1;
        }
        sent
    }

    fn put_slot(&mut self, id: u32, ident: TexIdent, w: u32, h: u32, rgba: &[u8], nearest: bool) {
        let sampler = if nearest { &self.sampler_nearest } else { &self.sampler };
        let max = self.device.limits().max_texture_dimension_2d;
        if w > max || h > max {
            eprintln!("[wgpu] textura {id} ({w}×{h}) maior que o limite da GPU ({max}): fica branca");
            return;
        }
        let made = if self.ledger.fits(u64::from(w) * u64::from(h) * 4) {
            upload_texture(&self.device, &self.queue, &self.tex_layout, sampler, "vfs", w, h, wgpu::TextureFormat::Rgba8Unorm, 4, rgba)
        } else {
            Err("teto de MOONLUA_VRAM_MB".to_owned())
        };
        let (tex, bind, held) = match made {
            Ok((t, b)) => (t, b, u64::from(w) * u64::from(h) * 4),
            // Fica transparente, e não é pedida outra vez a cada quadro.
            Err(e) => {
                crate::song::warn_once(format!("[wgpu] WARN textura {id} do Select ({w}×{h}) recusada: {e}; fica transparente"));
                (self._clear.clone(), self.clear_bind.clone(), 0)
            }
        };
        if self.slots.len() <= id as usize {
            self.slots.resize_with(id as usize + 1, || None);
        }
        if let Some(slot) = self.slots.get_mut(id as usize) {
            let old = slot.replace(GpuTex { ident, bind, _tex: tex });
            self.ledger.sub(old.map_or(0, |g| tex_bytes(&g._tex)));
            self.ledger.add(held);
        }
        self.uploads += 1;
    }

    /// Acquire → desenha os lotes do último `submit` → submit → present.
    pub fn present(&mut self) -> PresentTimes {
        let mut times = PresentTimes::default();
        self.last = self.pending;
        self.last.missing_tex = self.used.iter().filter(|&&id| !matches!(self.slots.get(id as usize), Some(Some(_)))).count() as u32;
        self.pending = WgpuFrameStats::default();

        let t0 = Instant::now();
        if std::mem::take(&mut self.reconfigure) {
            let s = self.window.inner_size();
            self.config.width = s.width.max(1);
            self.config.height = s.height.max(1);
            self.surface.configure(&self.device, &self.config);
        }
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f) => f,
            wgpu::CurrentSurfaceTexture::Suboptimal(f) => {
                // Usa este frame e reconfigura no começo do próximo.
                self.reconfigure = true;
                f
            }
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                // Superfície perdida: reconfigura mesmo com o tamanho igual.
                let s = self.window.inner_size();
                self.config.width = s.width.max(1);
                self.config.height = s.height.max(1);
                self.surface.configure(&self.device, &self.config);
                times.acquire = t0.elapsed();
                return times;
            }
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded | wgpu::CurrentSurfaceTexture::Validation => {
                times.acquire = t0.elapsed();
                return times;
            }
        };
        let t1 = Instant::now();

        // Buffers crescem só quando o frame não cabe (potência de 2): normalmente nunca depois do aquecimento.
        let nverts = self.verts.len() as u64;
        if nverts > self.vbuf_verts {
            self.vbuf_verts = nverts.next_power_of_two();
            self.vbuf = make_vbuf(&self.device, self.vbuf_verts);
        }
        let nquads = nverts / 4;
        if nquads > self.ibuf_quads {
            self.ibuf_quads = nquads.next_power_of_two();
            self.ibuf = make_ibuf(&self.device, &self.queue, self.ibuf_quads);
        }
        if !self.verts.is_empty() {
            self.queue.write_buffer(&self.vbuf, 0, bytemuck_cast(&self.verts));
        }
        if self.uniform_val != self.logical {
            self.uniform_val = self.logical;
            let mut u = [0u8; 16];
            u[0..4].copy_from_slice(&self.logical.0.to_ne_bytes());
            u[4..8].copy_from_slice(&self.logical.1.to_ne_bytes());
            self.queue.write_buffer(&self.uniform, 0, &u);
        }
        if self.fx_len > 0 {
            let mut bytes = [0u8; FX_ROWS * FX_SETS * 16];
            for (to, v) in bytes.chunks_exact_mut(4).zip(self.fx[..self.fx_len].iter().flatten().flatten()) {
                to.copy_from_slice(&v.to_ne_bytes());
            }
            self.queue.write_buffer(&self.uniform, 16, &bytes[..self.fx_len * FX_ROWS * 16]);
        }

        let view = frame.texture.create_view(&wgpu::TextureViewDescriptor::default());
        // Só os frames com `Blend::Backdrop` passam pelo quadro fora da tela; os demais vão direto ao swapchain.
        let size = (self.config.width, self.config.height);
        let offscreen = if self.batches.iter().any(|b| matches!(b.pipe, Pipe::Backdrop(_))) {
            if self.offscreen.as_ref().is_none_or(|o| o.size != size) {
                // O quadro antigo sai antes de o novo entrar.
                self.offscreen = None;
                self.offscreen = checked(&self.device, || Offscreen::new(&self.device, &self.back_layout, self.config.format, size))
                    .map_err(|e| crate::song::warn_once(format!("[wgpu] WARN quadro fora da tela recusado: {e}; os modos de mistura que leem o fundo ficam de fora")))
                    .ok();
            }
            self.offscreen.as_ref()
        } else {
            None
        };
        let target = offscreen.map_or(&view, |o| &o.scene_view);
        let mut enc = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("select") });
        // Um render pass por trecho: cada `Backdrop` (menos no começo da lista) abre um novo, depois da cópia do quadro.
        let mut start = 0;
        loop {
            let first = start == 0;
            let end = self.batches[start..]
                .iter()
                .skip(1)
                .position(|b| matches!(b.pipe, Pipe::Backdrop(_)))
                .map_or(self.batches.len(), |i| start + 1 + i);
            let segment = &self.batches[start..end];
            // O 1º lote sendo `Backdrop`, o fundo é a cor de limpeza: limpa antes num pass vazio.
            let backdrop = segment.first().is_some_and(|b| matches!(b.pipe, Pipe::Backdrop(_)));
            if first && backdrop {
                drop(begin_pass(&mut enc, target, wgpu::LoadOp::Clear(self.clear)));
            }
            if backdrop && let Some(o) = offscreen {
                o.snapshot(&mut enc);
            }
            let load = if first && !backdrop { wgpu::LoadOp::Clear(self.clear) } else { wgpu::LoadOp::Load };
            let mut pass = begin_pass(&mut enc, target, load);
            // Letterbox: 1280×720 lógicos centrados na janela.
            let (fw, fh) = (self.config.width as f32, self.config.height as f32);
            let (lw, lh) = (self.logical.0.max(1.0), self.logical.1.max(1.0));
            let k = (fw / lw).min(fh / lh);
            let (vw, vh) = ((lw * k).max(1.0), (lh * k).max(1.0));
            pass.set_viewport((fw - vw) * 0.5, (fh - vh) * 0.5, vw, vh, 0.0, 1.0);
            pass.set_bind_group(0, &self.uniform_bind, &[]);
            if nverts > 0 {
                pass.set_vertex_buffer(0, self.vbuf.slice(..nverts * VERTEX_BYTES));
                pass.set_index_buffer(self.ibuf.slice(..), wgpu::IndexFormat::Uint32);
            }
            let mut cur_pipe = None;
            let mut cur_clip = None;
            for b in segment {
                if offscreen.is_none() && matches!(b.pipe, Pipe::Backdrop(_)) {
                    continue;
                }
                if cur_clip != b.clip {
                    let [x, y, w, h] = b.clip.map_or([0, 0, size.0, size.1], |c| scissor_of(c, k, [(fw - vw) * 0.5, (fh - vh) * 0.5], size));
                    // Nada dele aparece.
                    if w == 0 || h == 0 {
                        continue;
                    }
                    pass.set_scissor_rect(x, y, w, h);
                    cur_clip = b.clip;
                }
                if cur_pipe != Some(b.pipe) {
                    pass.set_pipeline(&self.pipes[b.pipe.index()]);
                    cur_pipe = Some(b.pipe);
                }
                if matches!(b.pipe, Pipe::Backdrop(_)) && let Some(o) = offscreen {
                    pass.set_bind_group(2, &o.copy_bind, &[]);
                }
                let bind = match b.tex {
                    TexRef::White => &self.white_bind,
                    TexRef::Font => &self.font_bind,
                    TexRef::UiFont => &self.ui_font_bind,
                    TexRef::ExtraFont(i) => match self.extra_fonts.get(i as usize) {
                        Some(Some((_, bind, _))) => bind,
                        _ => &self.white_bind,
                    },
                    TexRef::ModFont(i) => match self.mod_fonts.get(i as usize) {
                        Some(Some((_, bind, _))) => bind,
                        _ => &self.white_bind,
                    },
                    TexRef::Slot(id) => match self.slots.get(id as usize) {
                        Some(Some(g)) => &g.bind,
                        _ => &self.white_bind,
                    },
                    TexRef::G2d(id) => match self.g2d.get(id as usize) {
                        Some(Some(Tex2d { gpu: Some((_, bind)), ready: true, .. })) => bind,
                        Some(Some(_)) => &self.clear_bind,
                        _ => &self.white_bind,
                    },
                };
                pass.set_bind_group(1, bind, &[]);
                let inst = b.pipe.instance();
                pass.draw_indexed(b.first_index..b.first_index + b.index_count, 0, inst..inst + 1);
            }
            drop(pass);
            start = end;
            if start >= self.batches.len() {
                break;
            }
        }
        if let Some(o) = offscreen {
            let mut pass = begin_pass(&mut enc, &view, wgpu::LoadOp::Clear(wgpu::Color::BLACK));
            pass.set_pipeline(&self.blit);
            pass.set_bind_group(0, &self.uniform_bind, &[]);
            pass.set_bind_group(1, &self.white_bind, &[]);
            pass.set_bind_group(2, &o.scene_bind, &[]);
            pass.draw(0..3, 0..1);
        }
        self.queue.submit(std::iter::once(enc.finish()));
        let submitted = Instant::now();
        if self.gpu_sync && let Err(e) = self.device.poll(wgpu::PollType::wait_indefinitely()) {
            eprintln!("[wgpu] espera da GPU falhou: {e}");
            self.gpu_sync = false;
        }
        let t2 = Instant::now();
        self.window.pre_present_notify();
        self.queue.present(frame);
        let t3 = Instant::now();

        times.acquire = t1 - t0;
        times.encode_submit = submitted - t1;
        times.gpu = t2 - submitted;
        times.present = t3 - t2;
        times.presented = true;
        times
    }

    // -----------------------------------------------------------------------
    // Montagem na CPU
    // -----------------------------------------------------------------------

    /// Quad com cantos TL, TR, BR, BL (posição lógica e UV em pixels).
    #[inline]
    fn quad(&mut self, pipe: Pipe, tex: TexRef, p: [[f32; 2]; 4], uv: [[f32; 2]; 4], color: u32) {
        let mut sink = Sink { verts: &mut self.verts, batches: &mut self.batches, pending: &mut self.pending, clear: &mut self.clear, clip: self.clip };
        sink.push(pipe, tex, p, uv, [color; 4]);
    }

    #[inline]
    fn solid(&mut self, x: f32, y: f32, w: f32, h: f32, color: u32) {
        let p = [[x, y], [x + w, y], [x + w, y + h], [x, y + h]];
        self.quad(Pipe::Alpha, TexRef::White, p, [[0.0, 0.0]; 4], color);
    }

    #[allow(clippy::too_many_arguments)]
    fn sprite(&mut self, tex: TextureId, src: Rect, dst: Rect, rot: f32, color: u32, blend: Blend, rotated: bool) {
        let (fx, fy) = (dst.w < 0.0, dst.h < 0.0);
        let (x, w) = if fx { (dst.x + dst.w, -dst.w) } else { (dst.x, dst.w) };
        let (y, h) = if fy { (dst.y + dst.h, -dst.h) } else { (dst.y, dst.h) };
        let s_tl = [src.x, src.y];
        let s_tr = [src.x + src.w, src.y];
        let s_br = [src.x + src.w, src.y + src.h];
        let s_bl = [src.x, src.y + src.h];
        // Recorte Sparrow guardado girado 90° horário: volta -90° (mesmo resultado do MqPainter).
        let mut uv = if rotated { [s_tr, s_br, s_bl, s_tl] } else { [s_tl, s_tr, s_br, s_bl] };
        if fx {
            uv.swap(0, 1);
            uv.swap(3, 2);
        }
        if fy {
            uv.swap(0, 3);
            uv.swap(1, 2);
        }
        let mut p = [[x, y], [x + w, y], [x + w, y + h], [x, y + h]];
        if rot != 0.0 {
            let (sn, cs) = rot.sin_cos();
            let (cx, cy) = (x + w * 0.5, y + h * 0.5);
            for q in &mut p {
                let (dx, dy) = (q[0] - cx, q[1] - cy);
                *q = [cx + dx * cs - dy * sn, cy + dx * sn + dy * cs];
            }
        }
        let pipe = pipe_of(blend);
        if !self.used.contains(&tex.0) {
            self.used.push(tex.0);
        }
        self.quad(pipe, TexRef::Slot(tex.0), p, uv, color);
    }

    /// Tabela e atlas da fonte `id`; a que falta cai na do Select.
    fn font_of(&self, id: FontId) -> (&GlyphTable, TexRef) {
        let extra = id.0.checked_sub(2).and_then(|i| Some((self.extra_fonts.get(i as usize)?.as_ref()?, i)));
        extra.map_or((&self.font, TexRef::Font), |((t, _, _), i)| (t, TexRef::ExtraFont(i)))
    }

    fn text(&mut self, cmd: &DrawCmd, list: &DrawList) {
        let DrawCmd::Text { font, size, x, y, color, clip_w, align, start, len } = *cmd else { return };
        let s = list.text_of(start, len);
        let (table, tex) = self.font_of(font);
        let scale = size / table.base_px;
        let w = table.measure(s, scale);
        let clipped = clip_w > 0.0 && w > clip_w;
        let s = if clipped { fit_prefix(s, clip_w, |t| table.measure(t, scale)) } else { s };
        let left = if clipped {
            clip_span(x, clip_w, align).0
        } else {
            match align {
                Align::Left => x,
                Align::Center => x - w * 0.5,
                Align::Right => x - w,
            }
        };
        // Mesmo baseline do MqPainter: `y` = topo da caixa.
        let base = y + size * 0.8;
        let mut pen = left;
        for c in s.chars() {
            let g = self.font_of(font).0.glyph(c);
            if g.dw > 0.0 && g.dh > 0.0 {
                let gx = pen + g.xmin * scale;
                let gy = base - (g.ymin + g.dh) * scale;
                let (gw, gh) = (g.dw * scale, g.dh * scale);
                let p = [[gx, gy], [gx + gw, gy], [gx + gw, gy + gh], [gx, gy + gh]];
                let uv = [[g.u, g.v], [g.u + g.w, g.v], [g.u + g.w, g.v + g.h], [g.u, g.v + g.h]];
                self.quad(Pipe::Text, tex, p, uv, color);
            }
            pen += g.adv * scale;
        }
        self.pending.texts += 1;
    }
}

impl Painter for WgpuPainter {
    fn submit(&mut self, list: &DrawList) {
        self.verts.clear();
        self.batches.clear();
        self.used.clear();
        self.clear = CLEAR;
        self.clip = None;
        let screen = list.screen();
        self.logical = (screen.width, screen.height);
        for cmd in list.cmds() {
            match *cmd {
                DrawCmd::Rect { r, color } => {
                    if !valid(&r) {
                        self.pending.skipped += 1;
                        continue;
                    }
                    self.solid(r.x, r.y, r.w, r.h, color);
                }
                DrawCmd::Sprite { tex, src, dst, rot, color, blend, rotated } => {
                    if !valid(&dst) {
                        self.pending.skipped += 1;
                        continue;
                    }
                    if tex.0 == 0 {
                        // Placeholder (asset ausente): igual ao MqPainter, área translúcida + contorno magenta.
                        let (x, y, w, h) = (dst.x.min(dst.x + dst.w), dst.y.min(dst.y + dst.h), dst.w.abs(), dst.h.abs());
                        let a = (color & 0xFF) as f32 / 255.0;
                        let fill = ((0.10 * a).min(0.25) * 255.0) as u32;
                        self.solid(x, y, w, h, 0xFF00_FF00 | fill);
                        if w >= 12.0 && h >= 12.0 {
                            let line = 0xFF00_FF00 | ((0.55 * a * 255.0) as u32);
                            self.solid(x, y, w, 2.0, line);
                            self.solid(x, y + h - 2.0, w, 2.0, line);
                            self.solid(x, y, 2.0, h, line);
                            self.solid(x + w - 2.0, y, 2.0, h, line);
                        }
                        continue;
                    }
                    if !valid(&src) {
                        self.pending.skipped += 1;
                        continue;
                    }
                    self.sprite(tex, src, dst, rot, color, blend, rotated);
                }
                DrawCmd::Quad { tex, p, uv, color, blend } => {
                    if tex.0 == 0 || !p.iter().flatten().all(|v| v.is_finite()) {
                        self.pending.skipped += 1;
                        continue;
                    }
                    if !self.used.contains(&tex.0) {
                        self.used.push(tex.0);
                    }
                    self.quad(pipe_of(blend), TexRef::Slot(tex.0), p, uv, color);
                }
                DrawCmd::Text { size, x, y, len, .. } => {
                    if !(size > 0.0 && x.is_finite() && y.is_finite()) || len == 0 {
                        self.pending.skipped += 1;
                        continue;
                    }
                    self.text(cmd, list);
                }
                DrawCmd::Clip(r) => self.clip = r.map(|r| [r.x, r.y, r.x + r.w, r.y + r.h]),
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Contrato `gfx` (Painter2D)
// ---------------------------------------------------------------------------

/// Empréstimo dos vetores do frame: deixa o `batch::run` ler as fontes do painter enquanto empilha quads.
struct Sink<'a> {
    verts: &'a mut Vec<Vertex>,
    batches: &'a mut Vec<Batch>,
    pending: &'a mut WgpuFrameStats,
    clear: &'a mut wgpu::Color,
    clip: Option<[f32; 4]>,
}

impl Sink<'_> {
    #[inline]
    fn push(&mut self, pipe: Pipe, tex: TexRef, p: [[f32; 2]; 4], uv: [[f32; 2]; 4], color: [u32; 4]) {
        let first = (self.verts.len() / 4 * 6) as u32;
        match self.batches.last() {
            Some(b) if b.pipe == pipe && b.tex == tex && b.clip == self.clip && !matches!(pipe, Pipe::Backdrop(_)) => {}
            _ => {
                self.batches.push(Batch { pipe, tex, clip: self.clip, first_index: first, index_count: 0 });
                self.pending.batches += 1;
            }
        }
        for i in 0..4 {
            self.verts.push([p[i][0].to_bits(), p[i][1].to_bits(), uv[i][0].to_bits(), uv[i][1].to_bits(), rgba_bits(color[i])]);
        }
        if let Some(b) = self.batches.last_mut() {
            b.index_count += 6;
        }
        self.pending.quads += 1;
    }
}

impl QuadSink for Sink<'_> {
    fn quad(&mut self, pipe: PipeKind, tex: TexKey, pos: [[f32; 2]; 4], uv: [[f32; 2]; 4], color: [u32; 4]) {
        let tex = match tex {
            TexKey::White => TexRef::White,
            TexKey::FontUi => TexRef::UiFont,
            TexKey::FontVcr => TexRef::Font,
            TexKey::FontMod(i) => TexRef::ModFont(i),
            TexKey::Tex(id) => TexRef::G2d(id),
        };
        self.push(Pipe::of(pipe), tex, pos, uv, color);
    }

    fn clip(&mut self, r: Option<[f32; 4]>) {
        self.clip = r;
    }

    fn clear(&mut self, c: u32) {
        let f = |v: u32| f64::from(v & 0xFF) / 255.0;
        *self.clear = wgpu::Color { r: f(c >> 24), g: f(c >> 16), b: f(c >> 8), a: f(c) };
    }
}

impl WgpuPainter {
    fn insert_g2d(&mut self, w: u32, h: u32, rgba: &[u8], filter: crate::gfx::Filter) -> Result<Tex, GfxError> {
        if w == 0 || h == 0 {
            return Err(GfxError::Size { w, h, reason: "vazia" });
        }
        if rgba.len() < (w as usize) * (h as usize) * 4 {
            return Err(GfxError::Size { w, h, reason: "poucos bytes para RGBA8" });
        }
        let max = self.device.limits().max_texture_dimension_2d;
        if w > max || h > max {
            return Err(GfxError::Size { w, h, reason: "maior que o limite da GPU" });
        }
        let t0 = Instant::now();
        let tex = self.new_slot(w, h, filter);
        self.fill(tex.id, 0, rgba);
        self.uploads += 1;
        self.upload_time += t0.elapsed();
        Ok(tex)
    }

    /// Um lugar para uma textura `w`x`h`, ainda sem memória na placa.
    fn new_slot(&mut self, w: u32, h: u32, filter: crate::gfx::Filter) -> Tex {
        let slot = Some(Tex2d { w, h, filter, gpu: None, ready: false });
        let id = match self.g2d_free.pop() {
            Some(id) => {
                if let Some(s) = self.g2d.get_mut(id as usize) {
                    *s = slot;
                }
                id
            }
            None => {
                self.g2d.push(slot);
                (self.g2d.len() - 1) as u32
            }
        };
        Tex { id: TexId(id), w: w as f32, h: h as f32 }
    }

    /// Memória para `id`. Recusada, espera a placa largar o que já foi devolvido e tenta mais uma vez.
    fn allocate(&mut self, id: TexId) -> Result<(), String> {
        let Some(Some(t)) = self.g2d.get(id.0 as usize) else { return Err("textura desconhecida".into()) };
        let (w, h, filter, bytes) = (t.w, t.h, t.filter, t.bytes());
        let mut last = String::new();
        for again in [false, true] {
            if again {
                self.flush();
            }
            if !self.ledger.fits(bytes) {
                last = "teto de MOONLUA_VRAM_MB".into();
                continue;
            }
            let sampler = match filter {
                crate::gfx::Filter::Linear => &self.sampler,
                crate::gfx::Filter::Nearest => &self.sampler_nearest,
            };
            match new_texture(&self.device, &self.tex_layout, sampler, "gfx", w, h, wgpu::TextureFormat::Rgba8Unorm) {
                Ok(gpu) => {
                    if let Some(Some(t)) = self.g2d.get_mut(id.0 as usize) {
                        (t.gpu, t.ready) = (Some(gpu), false);
                    }
                    self.ledger.add(bytes);
                    return Ok(());
                }
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    /// Texturas do contrato vivas (para testes/diagnóstico).
    pub fn g2d_live(&self) -> usize {
        self.g2d.iter().filter(|s| s.is_some()).count()
    }
}

impl TextureStore for WgpuPainter {
    /// Decodifica na CPU (`macroquad::texture::Image`, sem contexto do macroquad) e sobe na hora.
    fn load_image(&mut self, path: &Path, filter: crate::gfx::Filter) -> Result<Tex, GfxError> {
        let img = crate::preload::image(path).map_err(|reason| GfxError::Decode { path: path.display().to_string(), reason })?;
        self.insert_g2d(u32::from(img.width), u32::from(img.height), &img.bytes, filter)
    }

    fn upload_rgba(&mut self, w: u32, h: u32, rgba: &[u8], filter: crate::gfx::Filter) -> Result<Tex, GfxError> {
        self.insert_g2d(w, h, rgba, filter)
    }

    fn update_rgba(&mut self, id: TexId, w: u32, h: u32, rgba: &[u8]) -> bool {
        let Some(Some(t)) = self.g2d.get(id.0 as usize) else { return false };
        let same = (t.w, t.h) == (w, h) && rgba.len() == (w as usize) * (h as usize) * 4;
        if same && let Some((tex, _)) = &t.gpu {
            write_rows(&self.queue, tex, w, 4, 0, rgba);
        }
        same
    }

    fn reserve(&mut self, w: u32, h: u32, filter: crate::gfx::Filter) -> Option<Tex> {
        let max = self.device.limits().max_texture_dimension_2d;
        (w > 0 && h > 0 && w <= max && h <= max).then(|| self.new_slot(w, h, filter))
    }

    fn fill(&mut self, id: TexId, row: u32, rgba: &[u8]) -> bool {
        let Some(Some(t)) = self.g2d.get(id.0 as usize) else { return false };
        let (w, h, stride) = (t.w, t.h, t.w as usize * 4);
        if t.gpu.is_none() {
            if row > 0 {
                return false;
            }
            if let Err(e) = self.allocate(id) {
                crate::song::warn_once(format!("[wgpu] WARN textura {w}×{h} recusada: {e}; fica transparente ({:.0} MB em uso)", crate::gfx::stream::mb(self.ledger.used)));
                return false;
            }
        }
        // Em faixas: uma folha de 256 MB de uma vez pediria outros 256 MB só para a cópia.
        const STRIP: usize = 16 << 20;
        let rows = (STRIP / stride).max(1);
        let mut y = row;
        for part in rgba[..rgba.len().min((h.saturating_sub(row)) as usize * stride)].chunks(rows * stride) {
            let Some(Some(Tex2d { gpu: Some((tex, _)), .. })) = self.g2d.get(id.0 as usize) else { return false };
            if let Err(e) = checked(&self.device, || write_rows(&self.queue, tex, w, 4, y, part)) {
                crate::song::warn_once(format!("[wgpu] WARN cópia para a textura {w}×{h} recusada: {e}; fica transparente"));
                self.evict(id);
                return false;
            }
            y += (part.len() / stride) as u32;
            self.staged += part.len();
            if self.staged >= 2 * STRIP {
                self.staged = 0;
                self.queue.submit(None);
                let _ = self.device.poll(wgpu::PollType::Poll);
            }
        }
        if let Some(Some(t)) = self.g2d.get_mut(id.0 as usize) {
            t.ready |= y >= h;
        }
        true
    }

    fn load_font(&mut self, slot: u8, path: Option<&Path>) -> bool {
        let Some(place) = self.mod_fonts.get_mut(slot as usize) else { return false };
        *place = path.and_then(|p| {
            let bytes = std::fs::read(p).map_err(|e| eprintln!("[wgpu] WARN fonte {}: {e}", p.display())).ok()?;
            let (px, h, glyphs) = raster_atlas(&parse_font(bytes, &p.display().to_string())?, EXTRA_BASE_PX);
            let (tex, bind) = upload_texture(&self.device, &self.queue, &self.tex_layout, &self.sampler, "font-mod", ATLAS_W, h, wgpu::TextureFormat::R8Unorm, 1, &px)
                .map_err(|e| eprintln!("[wgpu] WARN fonte {}: {e}", p.display()))
                .ok()?;
            Some((GlyphTable { glyphs, base_px: EXTRA_BASE_PX }, bind, tex))
        });
        place.is_some()
    }

    fn evict(&mut self, id: TexId) {
        if let Some(Some(t)) = self.g2d.get_mut(id.0 as usize)
            && t.gpu.take().is_some()
        {
            t.ready = false;
            self.ledger.sub(t.bytes());
        }
    }

    fn flush(&mut self) {
        self.staged = 0;
        self.queue.submit(None);
        if let Err(e) = self.device.poll(wgpu::PollType::wait_indefinitely()) {
            eprintln!("[wgpu] WARN espera da placa: {e}");
        }
    }

    fn ledger(&mut self) -> Option<&mut crate::gfx::stream::Ledger> {
        Some(&mut self.ledger)
    }

    fn release(&mut self, id: TexId) {
        if id == TexId::WHITE {
            return;
        }
        self.evict(id);
        if let Some(slot) = self.g2d.get_mut(id.0 as usize)
            && slot.take().is_some()
        {
            self.g2d_free.push(id.0);
        }
    }
}

impl TextMetrics for WgpuPainter {
    fn measure(&self, font: crate::gfx::FontId, size: f32, s: &str) -> f32 {
        let (table, _) = self.fonts().pick(font);
        table.measure_px(s, size)
    }
}

impl WgpuPainter {
    /// Fontes do contrato: `Ui` = ProggyClean; `Vcr` só se o atlas do Select veio do arquivo.
    fn fonts(&self) -> batch::Fonts<'_> {
        batch::Fonts { ui: &self.ui_font, vcr: (self.font_origin == FontOrigin::File).then_some(&self.font), mods: self.mod_fonts.each_ref().map(|f| f.as_ref().map(|f| &f.0)) }
    }
}

impl Painter2D for WgpuPainter {
    fn submit(&mut self, list: &RenderList) {
        self.verts.clear();
        self.batches.clear();
        self.used.clear();
        self.clear = wgpu::Color::BLACK;
        let l = list.logical();
        self.logical = (l[0], l[1]);
        self.fx_len = list.fx_sets().len();
        self.fx[..self.fx_len].copy_from_slice(list.fx_sets());
        self.submit_over(list);
    }
}

impl WgpuPainter {
    /// Soma `list` ao quadro que já foi entregue, por cima dele (do Select ou do contrato). Sem efeitos de faixa e sem
    /// mudar a cor de fundo a não ser que `list` limpe.
    pub fn submit_over(&mut self, list: &RenderList) {
        self.pending.skipped += list.skipped();
        let vcr = (self.font_origin == FontOrigin::File).then_some(&self.font);
        let fonts = batch::Fonts { ui: &self.ui_font, vcr, mods: self.mod_fonts.each_ref().map(|f| f.as_ref().map(|f| &f.0)) };
        let mut sink = Sink { verts: &mut self.verts, batches: &mut self.batches, pending: &mut self.pending, clear: &mut self.clear, clip: None };
        let st = batch::run(list, fonts, &mut sink);
        self.pending.texts += st.texts;
        self.pending.legacy += st.legacy;
    }
}

fn begin_pass<'e>(enc: &'e mut wgpu::CommandEncoder, view: &wgpu::TextureView, load: wgpu::LoadOp<wgpu::Color>) -> wgpu::RenderPass<'e> {
    enc.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("select"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations { load, store: wgpu::StoreOp::Store },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}

fn bytemuck_cast(v: &[Vertex]) -> &[u8] {
    bytemuck::cast_slice(v)
}

fn make_vbuf(device: &wgpu::Device, verts: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("verts"),
        size: verts * VERTEX_BYTES,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn make_ibuf(device: &wgpu::Device, queue: &wgpu::Queue, quads: u64) -> wgpu::Buffer {
    let idx = quad_indices(quads);
    let buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("indices"),
        size: quads * 6 * 4,
        usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&buf, 0, bytemuck::cast_slice(&idx));
    buf
}

fn tex_bytes(t: &wgpu::Texture) -> u64 {
    // A 1x1 transparente está no lugar de uma recusada.
    let bytes = u64::from(t.width()) * u64::from(t.height()) * 4;
    if bytes > 4 { bytes } else { 0 }
}

/// Uma textura e o grupo dela, ou o motivo da recusa. A vista e o grupo só nascem de uma textura que a placa aceitou: feitos
/// sobre uma recusada, cada quadro que os usasse seria outro erro de validação.
fn new_texture(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    label: &str,
    w: u32,
    h: u32,
    format: wgpu::TextureFormat,
) -> Result<(wgpu::Texture, wgpu::BindGroup), String> {
    let tex = checked(device, || {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
    })?;
    let bind = checked(device, || {
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(sampler) },
            ],
        })
    })?;
    Ok((tex, bind))
}

/// Linhas inteiras de `tex` a partir de `y`.
fn write_rows(queue: &wgpu::Queue, tex: &wgpu::Texture, w: u32, bpp: u32, y: u32, data: &[u8]) {
    let rows = (data.len() / (w as usize * bpp as usize)) as u32;
    queue.write_texture(
        wgpu::TexelCopyTextureInfo { texture: tex, mip_level: 0, origin: wgpu::Origin3d { x: 0, y, z: 0 }, aspect: wgpu::TextureAspect::All },
        data,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * bpp), rows_per_image: Some(rows) },
        wgpu::Extent3d { width: w, height: rows, depth_or_array_layers: 1 },
    );
}

#[allow(clippy::too_many_arguments)]
fn upload_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    label: &str,
    w: u32,
    h: u32,
    format: wgpu::TextureFormat,
    bpp: u32,
    data: &[u8],
) -> Result<(wgpu::Texture, wgpu::BindGroup), String> {
    let (tex, bind) = new_texture(device, layout, sampler, label, w, h, format)?;
    let full = w as usize * h as usize * bpp as usize;
    checked(device, || write_rows(queue, &tex, w, bpp, 0, &data[..data.len().min(full)]))?;
    Ok((tex, bind))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_error_is_not_a_cascade() {
        let mut l = ErrorLog::default();
        let lines: Vec<_> = (0..1000).filter_map(|_| l.note("Validation Error: x")).collect();
        assert_eq!(lines, ["[wgpu] erro: Validation Error: x", "[wgpu] WARN o mesmo erro, 10 vezes", "[wgpu] WARN o mesmo erro, 100 vezes", "[wgpu] WARN o mesmo erro, 1000 vezes"]);
        assert!(l.note("outro").is_some_and(|m| m.contains("outro")));
    }

    /// Com a placa que houver (a do Mesa em software serve). Sem nenhuma, não há o que provar.
    #[test]
    fn a_refused_texture_never_becomes_a_view_or_a_bind_group() {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())) else {
            return eprintln!("sem adaptador: teste pulado");
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).expect("dispositivo");
        let leaked = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let count = leaked.clone();
        device.on_uncaptured_error(Arc::new(move |_| {
            count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }));
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry { binding: 1, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
            ],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor::default());
        let make = |w, h| new_texture(&device, &layout, &sampler, "t", w, h, wgpu::TextureFormat::Rgba8Unorm);
        let huge = device.limits().max_texture_dimension_2d + 1;
        let why = make(huge, 4).expect_err("maior que o limite");
        assert!(!why.is_empty() && !why.contains('\n'), "{why}");
        // A recusa não estraga o que vem depois.
        let (tex, _) = make(8, 4).expect("cabe");
        checked(&device, || write_rows(&queue, &tex, 8, 4, 2, &[7; 64])).expect("duas linhas");
        assert!(checked(&device, || write_rows(&queue, &tex, 8, 4, 3, &[7; 64])).is_err(), "passa do fim");
        queue.submit(None);
        device.poll(wgpu::PollType::wait_indefinitely()).expect("espera");
        assert_eq!(leaked.load(std::sync::atomic::Ordering::Relaxed), 0, "nenhum erro escapou");
    }

    #[test]
    fn rgba_bits_is_memory_order_rgba() {
        assert_eq!(rgba_bits(0x1122_3344).to_ne_bytes(), [0x11, 0x22, 0x33, 0x44]);
    }

    #[test]
    fn quad_indices_two_triangles_per_quad() {
        assert_eq!(quad_indices(2), vec![0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7]);
    }

    /// Cobertura (canal R) de um glifo no atlas.
    fn coverage(px: &[u8], g: &Glyph) -> (usize, usize) {
        let (mut on, mut total) = (0, 0);
        for y in g.v as u32..(g.v + g.h) as u32 {
            for x in g.u as u32..(g.u + g.w) as u32 {
                total += 1;
                if px.get((y * ATLAS_W + x) as usize).copied().unwrap_or(0) > 127 {
                    on += 1;
                }
            }
        }
        (on, total)
    }

    #[test]
    fn font_fallback_is_embedded_font_not_blocks() {
        let (px, h, g, line, origin) = build_font_atlas(None);
        assert_eq!(origin, FontOrigin::Embedded);
        assert_eq!(px.len(), (ATLAS_W * h) as usize);
        assert_eq!(line, FALLBACK_BASE_PX);
        assert!(g[b' ' as usize].dw == 0.0 && g[b' ' as usize].adv > 0.0);
        // Glifos de verdade: recortes diferentes, nem vazios nem retângulos cheios.
        for c in [b'A', b'g', b'0', b'?', 0xE9 /* é */] {
            let gl = g[c as usize];
            assert!(gl.dw > 0.0 && gl.dh > 0.0, "{c}");
            let (on, total) = coverage(&px, &gl);
            assert!(on > 0 && on < total, "glifo {c} é bloco/vazio ({on}/{total})");
        }
        assert_ne!((g[b'A' as usize].u, g[b'A' as usize].v), (g[b'B' as usize].u, g[b'B' as usize].v));
        // Controle sem glifo cai no '?'.
        assert_eq!(g[7].u, g[b'?' as usize].u);
    }

    #[test]
    fn present_mode_names_and_defaults() {
        use PresentChoice::{Fifo, Immediate, Mailbox};
        assert_eq!(["fifo", " MailBox ", "IMMEDIATE", "vsync", ""].map(PresentChoice::parse), [Some(Fifo), Some(Mailbox), Some(Immediate), None, None]);
        assert_eq!([PresentChoice::default_for(true), PresentChoice::default_for(false)], [Mailbox, Fifo]);
    }

    #[test]
    fn missing_or_invalid_file_falls_back_to_embedded() {
        let missing = std::path::Path::new("/nao/existe/fonts/vcr.ttf");
        assert_eq!(build_font_atlas(Some(missing)).4, FontOrigin::Embedded);
        let bad = std::env::temp_dir().join(format!("moonlua-bad-font-{}.ttf", std::process::id()));
        let _ = std::fs::write(&bad, b"isto nao e uma fonte");
        assert_eq!(build_font_atlas(Some(&bad)).4, FontOrigin::Embedded);
        let _ = std::fs::remove_file(&bad);
    }

    #[test]
    fn real_font_file_is_used() {
        let ok = std::env::temp_dir().join(format!("moonlua-ok-font-{}.ttf", std::process::id()));
        let _ = std::fs::write(&ok, FALLBACK_FONT);
        let (_, _, _, line, origin) = build_font_atlas(Some(&ok));
        let _ = std::fs::remove_file(&ok);
        assert_eq!((origin, line), (FontOrigin::File, FONT_BASE_PX));
    }

    #[test]
    fn find_select_font_is_case_insensitive_in_fonts_dir() {
        let base = std::env::temp_dir().join(format!("moonlua-font-roots-{}", std::process::id()));
        let fonts = base.join("dependencies/pack/fonts");
        let _ = std::fs::create_dir_all(&fonts);
        let _ = std::fs::write(fonts.join("VCR OSD Mono.TTF"), FALLBACK_FONT);
        let roots = super::super::vfs::Roots::from_base(&base);
        let found = find_select_font(&roots);
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(found.and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())).as_deref(), Some("VCR OSD Mono.TTF"));
    }

    #[test]
    fn block_atlas_still_available_as_last_resort() {
        let (px, h, g, line) = block_atlas();
        assert_eq!(px.len(), (ATLAS_W * h) as usize);
        assert_eq!(line, FONT_BASE_PX);
        assert!(g[b'A' as usize].dw > 0.0 && g[b' ' as usize].dw == 0.0);
    }

    use wgpu::Backends as B;
    const ALL4: B = B::VULKAN.union(B::METAL).union(B::DX12).union(B::GL);

    #[test]
    fn plan_tries_vulkan_first_then_fallbacks() {
        let p = backend_plan(B::all(), None, ALL4);
        assert_eq!(p.attempts, vec![B::VULKAN, B::METAL, B::DX12, B::GL]);
        assert_eq!(p.forced, None);
        // Linux típico (Vulkan + GL compilados).
        assert_eq!(backend_plan(B::all(), None, B::VULKAN | B::GL).attempts, vec![B::VULKAN, B::GL]);
        // `allowed` limita (ex.: PRIMARY sem GL quando o macroquad vive no mesmo processo).
        assert_eq!(backend_plan(B::PRIMARY, None, B::VULKAN | B::GL).attempts, vec![B::VULKAN]);
    }

    #[test]
    fn plan_respects_forced_env_even_outside_allowed() {
        let p = backend_plan(B::PRIMARY, Some("gl"), B::VULKAN | B::GL);
        assert_eq!((p.attempts, p.forced.as_deref()), (vec![B::GL], Some("gl")));
        // Lista: vira o conjunto, mas a ordem continua Vulkan primeiro.
        assert_eq!(backend_plan(B::all(), Some(" GL , vk "), ALL4).attempts, vec![B::VULKAN, B::GL]);
        // Forçado mas não compilado: plano vazio (vira erro claro no open, sem cair para outro).
        assert!(backend_plan(B::all(), Some("dx12"), B::VULKAN | B::GL).attempts.is_empty());
    }

    #[test]
    fn plan_ignores_empty_or_unknown_env() {
        for v in ["", "   ", "banana"] {
            let p = backend_plan(B::all(), Some(v), B::VULKAN | B::GL);
            assert_eq!((p.attempts, p.forced), (vec![B::VULKAN, B::GL], None), "{v:?}");
        }
    }

    #[test]
    fn describe_notes() {
        let auto = BackendPlan { attempts: vec![B::VULKAN, B::GL], forced: None };
        assert_eq!(describe(&auto, &[]), "automático");
        assert_eq!(describe(&auto, &["Vulkan".to_owned()]), "fallback: Vulkan falhou");
        let forced = BackendPlan { attempts: vec![B::GL], forced: Some("gl".to_owned()) };
        assert_eq!(describe(&forced, &[]), "forçado por WGPU_BACKEND=gl");
        assert_eq!(backend_label(wgpu::Backend::Vulkan), "Vulkan");
    }

    #[test]
    fn the_clip_becomes_a_scissor_inside_the_target() {
        assert_eq!(scissor_of([10.0, 20.0, 110.0, 70.0], 1.5, [0.0, 0.0], (1920, 1080)), [15, 30, 150, 75]);
        // Fora da janela: cortado na borda, e nunca negativo.
        assert_eq!(scissor_of([-50.0, 700.0, 5000.0, 9000.0], 1.0, [0.0, 0.0], (1280, 720)), [0, 700, 1280, 20]);
        assert_eq!(scissor_of([50.0, 50.0, 10.0, 10.0], 1.0, [0.0, 0.0], (1280, 720))[2..], [0, 0]);
    }

    /// Um erro no WGSL só apareceria com uma janela aberta: tudo preto.
    #[test]
    fn the_shader_parses_and_validates() {
        use wgpu::naga::{front::wgsl, valid};
        let module = wgsl::parse_str(SHADER).unwrap_or_else(|e| panic!("{}", e.emit_to_string(SHADER)));
        let mut v = valid::Validator::new(valid::ValidationFlags::all(), valid::Capabilities::empty());
        if let Err(e) = v.validate(&module) {
            panic!("{}", e.emit_to_string(SHADER));
        }
    }
}
