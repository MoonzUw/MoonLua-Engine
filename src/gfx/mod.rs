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
pub mod stream;
pub mod vram;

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
    /// O sprite passa por um efeito que relê a própria textura (shader de um sprite só). O número traz o efeito e os valores
    /// dele ([`crate::screen_fx::SpriteFx::pack`]); a mistura é a comum.
    Shaded(u32),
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
    /// Aberração cromática: a cor do quad traz a distância em 16 bits ([`crate::color_adjust::draw_split`]).
    Split = 17,
    /// Efeitos dos shaders de tela dos mods ([`crate::screen_fx`]). A cor do quad traz os números de cada um, ou o lugar deles em
    /// [`RenderList::fx_rows`] ([`BlendFn::has_rows`]), e o `uv` vai de 0 a 1 de canto a canto.
    Blur = 18,
    /// Ar quente: a imagem inteira ondula em anéis.
    Heat = 19,
    /// As linhas da imagem balançam para os lados.
    Wave = 20,
    /// Blocos fora do lugar.
    Blocks = 21,
    Snow = 22,
    Fireflies = 23,
    /// Aberração cromática com distorção de almofada: cada cor é puxada para o meio com uma força.
    Pincushion = 24,
    /// Os quatro tons de um Game Boy, com ou sem pontilhado.
    GameBoy = 25,
    /// O vidro curvo de um monitor antigo, com as linhas de varredura.
    Tube = 26,
}

impl BlendFn {
    /// Um efeito de [`crate::screen_fx`]: tem um shader só dele, que uma placa pode recusar sem levar os modos de mistura junto.
    pub fn is_screen_fx(self) -> bool {
        self as u8 >= Self::Blur as u8
    }

    /// Os números dele estão em [`RenderList::fx_rows`]?
    pub fn has_rows(self) -> bool {
        matches!(self, Self::Snow | Self::Fireflies | Self::Tube)
    }
}

/// Linhas de quatro números que um efeito de tela pode levar, e quantos efeitos por quadro.
pub const FX_ROWS: usize = 5;
pub const FX_SETS: usize = 8;
pub type FxRows = [[f32; 4]; FX_ROWS];

static NO_SCREEN_FX: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A placa aceita os shaders dos efeitos de tela? Vale `true` até um backend dizer que não ([`refuse_screen_fx`]).
pub fn screen_fx_ok() -> bool {
    !NO_SCREEN_FX.load(std::sync::atomic::Ordering::Relaxed)
}

/// A placa recusou os shaders dos efeitos de tela: dali em diante valem as versões simples.
pub(crate) fn refuse_screen_fx(why: &str) {
    if !NO_SCREEN_FX.swap(true, std::sync::atomic::Ordering::Relaxed) {
        eprintln!("[shader] WARN a placa recusou os efeitos de tela ({why}); aberração e Game Boy simples, os outros não aparecem");
    }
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
    /// Fonte do mod da música, por vaga ([`TextureStore::load_font`]). Vaga vazia = [`FontId::Vcr`].
    Mod(u8),
}

/// Vagas para as fontes de um mod.
pub const MOD_FONTS: usize = 4;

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
    /// `angle`: radianos, em torno de `(x, y)`.
    Text { font: FontId, size: f32, x: f32, y: f32, color: u32, align: Align, angle: f32, start: u32, len: u32 },
    /// Retângulo na área lógica inteira, ignorando a câmera (transições, fade para os resultados).
    Fade { color: u32 },
    /// Daqui em diante só aparece o que cai em `[x0, y0, x1, y1]` da área lógica (a câmera não o move). `None` = tudo.
    Clip(Option<[f32; 4]>),
    /// Marcador de fallback: o elemento `slot` (definido pela tela) ainda não tem paridade no contrato.
    /// `args` = parâmetros livres da tela (posição, escala...). O macroquad desenha com o código antigo neste
    /// ponto; backends sem macroquad não desenham nada (e contam).
    Legacy { slot: u16, args: [f32; 3] },
}

/// Quantos retângulos [`RenderList::areas_since`] devolve no máximo.
pub const MAX_AREAS: usize = 8;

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
    fx: [FxRows; FX_SETS],
    fx_len: u8,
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
        Self { cmds: Vec::with_capacity(cmds), arena: String::with_capacity(text_bytes), logical: LOGICAL_HD, skipped: 0, legacy: 0, fx: Default::default(), fx_len: 0 }
    }

    /// Começa um frame com a área lógica `logical` (mantém a capacidade: sem alocar).
    pub fn begin(&mut self, logical: [f32; 2]) {
        self.cmds.clear();
        self.arena.clear();
        self.skipped = 0;
        self.legacy = 0;
        self.fx_len = 0;
        self.logical = if finite2(logical) && logical[0] > 0.0 && logical[1] > 0.0 { logical } else { LOGICAL_HD };
    }

    pub fn logical(&self) -> [f32; 2] {
        self.logical
    }

    /// Guarda os números de um efeito de tela para este quadro e devolve o lugar deles. `None` = já há [`FX_SETS`] outros.
    pub fn fx_rows(&mut self, rows: FxRows) -> Option<u8> {
        let used = usize::from(self.fx_len);
        if let Some(i) = self.fx[..used].iter().position(|r| *r == rows) {
            return Some(i as u8);
        }
        *self.fx.get_mut(used)? = rows;
        self.fx_len += 1;
        Some(used as u8)
    }

    /// Os números de todos os efeitos deste quadro.
    pub fn fx_sets(&self) -> &[FxRows] {
        &self.fx[..usize::from(self.fx_len)]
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

    /// Recorta os comandos seguintes em `[x, y, w, h]` da tela, até o próximo `clip`.
    pub fn clip(&mut self, rect: Option<[f32; 4]>) {
        self.cmds.push(RenderCmd::Clip(rect.map(|[x, y, w, h]| [x, y, x + w.max(0.0), y + h.max(0.0)])));
    }

    pub fn fade(&mut self, color: u32) {
        if color & 0xFF != 0 {
            self.cmds.push(RenderCmd::Fade { color });
        }
    }

    /// Multiplica a opacidade de tudo o que foi desenhado desde o comando `start` ([`len`](Self::len)).
    pub fn dim_since(&mut self, start: usize, alpha: f32) {
        let alpha = if alpha.is_finite() { alpha.clamp(0.0, 1.0) } else { 1.0 };
        if alpha >= 1.0 {
            return;
        }
        let dim = |c: &mut u32| *c = (*c & !0xFF) | ((*c & 0xFF) as f32 * alpha).round() as u32;
        for cmd in self.cmds.iter_mut().skip(start) {
            match cmd {
                RenderCmd::Quad { color, .. } => color.iter_mut().for_each(dim),
                RenderCmd::Tri { color, .. } | RenderCmd::Text { color, .. } | RenderCmd::Fade { color } => dim(color),
                _ => {}
            }
        }
    }

    /// Tira a cor do que foi desenhado desde o comando `start`, na proporção `k`. Quem tem mistura própria fica como está.
    pub fn gray_since(&mut self, start: usize, k: f32) {
        let fx = crate::screen_fx::SpriteFx { force: k, ..crate::screen_fx::SpriteFx::NONE };
        let Some(effect) = fx.pack(0.0) else { return };
        self.shade_since(start, effect);
        // O que não tem textura leva a conta na própria cor.
        let gray = |c: &mut u32| {
            let [r, g, b, a] = c.to_be_bytes();
            let y = 0.2126 * f32::from(r) + 0.7152 * f32::from(g) + 0.0722 * f32::from(b);
            let mix = |v: u8| (f32::from(v) + (y - f32::from(v)) * k.clamp(0.0, 1.0)).round() as u8;
            *c = u32::from_be_bytes([mix(r), mix(g), mix(b), a]);
        };
        for cmd in self.cmds.iter_mut().skip(start) {
            match cmd {
                RenderCmd::Quad { tex: TexId::WHITE, color, blend: Blend::Alpha, .. } => color.iter_mut().for_each(gray),
                RenderCmd::Tri { color, .. } | RenderCmd::Text { color, .. } => gray(color),
                _ => {}
            }
        }
    }

    /// Retângulos da tela, sem se cobrirem, que juntos contêm o que foi desenhado desde o comando `start`: `(lista, quantos)`. Peças
    /// vizinhas ficam no mesmo. Um pano que cobre quase a tela toda não conta. Não aloca.
    pub fn areas_since(&self, start: usize) -> ([[f32; 4]; MAX_AREAS], usize) {
        /// Folga em volta de cada peça, e distância até a qual duas são uma só.
        const PAD: f32 = 6.0;
        const NEAR: f32 = 24.0;
        let [w, h] = self.logical;
        let (mut out, mut n) = ([[0.0f32; 4]; MAX_AREAS], 0usize);
        let mut view = View::screen(self.logical);
        for cmd in self.cmds[..start.min(self.cmds.len())].iter().rev() {
            if let RenderCmd::SetView(v) = cmd {
                view = *v;
                break;
            }
        }
        let near = |a: &[f32; 4], b: &[f32; 4], gap: f32| a[0] <= b[2] + gap && b[0] <= a[2] + gap && a[1] <= b[3] + gap && b[1] <= a[3] + gap;
        let join = |a: &[f32; 4], b: &[f32; 4]| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])];
        let mut add = |points: &[[f32; 2]], view: &View| {
            let mut r = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
            for p in points {
                let p = view.apply(*p, [w, h]);
                r = join(&r, &[p[0], p[1], p[0], p[1]]);
            }
            let mut r = [(r[0] - PAD).max(0.0), (r[1] - PAD).max(0.0), (r[2] + PAD).min(w), (r[3] + PAD).min(h)];
            // Também cai fora o que não é número.
            let solid = r[2] > r[0] && r[3] > r[1];
            if !solid || (r[2] - r[0]) * (r[3] - r[1]) > 0.7 * w * h {
                return;
            }
            // Crescer pode encostar em outro: repete até ninguém se tocar.
            let mut i = 0;
            while i < n {
                // Sem lugar, junta com o que houver.
                if near(&r, &out[i], NEAR) || n == MAX_AREAS {
                    r = join(&r, &out[i]);
                    n -= 1;
                    out[i] = out[n];
                    i = 0;
                } else {
                    i += 1;
                }
            }
            out[n] = r;
            n += 1;
        };
        for cmd in &self.cmds[start.min(self.cmds.len())..] {
            match cmd {
                RenderCmd::SetView(v) => view = *v,
                RenderCmd::Quad { pos, color, .. } if color.iter().any(|c| c & 0xFF != 0) => add(pos, &view),
                RenderCmd::Tri { pos, color, .. } if color & 0xFF != 0 => add(pos, &view),
                RenderCmd::Text { size, x, y, color, align, len, .. } if color & 0xFF != 0 => {
                    // A largura certa é de quem tem a fonte; esta sobra um pouco.
                    let wide = *len as f32 * size * 0.62;
                    let x = x - match align {
                        Align::Left => 0.0,
                        Align::Center => wide / 2.0,
                        Align::Right => wide,
                    };
                    add(&[[x, y - size], [x + wide, y + size * 0.3]], &view);
                }
                _ => {}
            }
        }
        (out, n)
    }

    /// Passa por um efeito de sprite ([`Blend::Shaded`]) as imagens desenhadas desde o comando `start`. Texto, retângulos e o que
    /// tem mistura própria ficam como estão.
    pub fn shade_since(&mut self, start: usize, effect: u32) {
        for cmd in self.cmds.iter_mut().skip(start) {
            if let RenderCmd::Quad { tex, blend, .. } = cmd
                && *blend == Blend::Alpha
                && *tex != TexId::WHITE
            {
                *blend = Blend::Shaded(effect);
            }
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
        self.cmds.push(RenderCmd::Text { font, size, x, y, color, align, angle: 0.0, start, len });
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
                RenderCmd::Text { x, y, angle, .. } => {
                    let mut p = [*x, *y];
                    rot(&mut p);
                    ([*x, *y], *angle) = (p, *angle + radians);
                }
                _ => {}
            }
        }
    }

    /// Tira o que passa de `right` nos quads empilhados desde `start`, com a textura cortada junto. Só para quem ainda não girou.
    pub fn cut_since(&mut self, start: usize, right: f32) {
        if !right.is_finite() {
            return;
        }
        for cmd in self.cmds.iter_mut().skip(start) {
            let RenderCmd::Quad { pos, uv, .. } = cmd else { continue };
            // Cada canto da direita anda pela borda em que está, até o da esquerda no máximo.
            for (a, b) in [(0, 1), (3, 2)] {
                let (a, b) = if pos[a][0] <= pos[b][0] { (a, b) } else { (b, a) };
                let wide = pos[b][0] - pos[a][0];
                if pos[b][0] <= right || wide <= 0.0 {
                    continue;
                }
                let k = ((right - pos[a][0]) / wide).clamp(0.0, 1.0);
                for v in [&mut *pos, uv] {
                    v[b] = std::array::from_fn(|i| v[a][i] + (v[b][i] - v[a][i]) * k);
                }
            }
        }
    }

    /// Encolhe ou aumenta, em torno de `pivot`, os quads e triângulos empilhados desde `start`.
    pub fn scale_since(&mut self, start: usize, pivot: [f32; 2], by: [f32; 2]) {
        if by == [1.0; 2] || !finite2(by) || !finite2(pivot) {
            return;
        }
        let scale = |p: &mut [f32; 2]| *p = [pivot[0] + (p[0] - pivot[0]) * by[0], pivot[1] + (p[1] - pivot[1]) * by[1]];
        for cmd in self.cmds.iter_mut().skip(start) {
            match cmd {
                RenderCmd::Quad { pos, .. } => pos.iter_mut().for_each(scale),
                RenderCmd::Tri { pos, .. } => pos.iter_mut().for_each(scale),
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
    #[error("textura {w}×{h} recusada pela placa ({reason})")]
    OutOfMemory { w: u32, h: u32, reason: String },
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
    /// Uma textura sem memória na placa, desenhada transparente até ser preenchida ([`stream`]). `None` = o backend não sabe.
    fn reserve(&mut self, _w: u32, _h: u32, _filter: Filter) -> Option<Tex> {
        None
    }
    /// Sobe linhas inteiras de uma textura reservada, de cima para baixo. A primeira linha pede a memória e a última a põe em
    /// cena. `false` = a placa recusou (ou o id não é de uma reservada), e ela volta a ficar sem memória.
    fn fill(&mut self, _id: TexId, _row: u32, _rgba: &[u8]) -> bool {
        false
    }
    /// Põe o `.ttf`/`.otf` de `path` na vaga `slot` de [`FontId::Mod`]; `None` a esvazia. `false` = vale a fonte da engine.
    fn load_font(&mut self, _slot: u8, _path: Option<&Path>) -> bool {
        false
    }
    /// Devolve a memória de uma textura reservada; o id continua valendo.
    fn evict(&mut self, _id: TexId) {}
    /// Espera a placa largar o que já foi devolvido: antes de carregar outra cena.
    fn flush(&mut self) {}
    /// Memória das texturas deste backend.
    fn ledger(&mut self) -> Option<&mut stream::Ledger> {
        None
    }
    /// As próximas imagens só aparecem nestes trechos da música. `None` = sempre. Só o [`stream::LazyStore`] usa.
    fn shown_in(&mut self, _spans: Option<&[stream::Span]>) {}
    /// Mais alguém usa `id`, nos trechos de [`shown_in`](Self::shown_in).
    fn shared(&mut self, _id: TexId) {}
}

/// De que arquivo, com que filtro, e em que versão dele (tamanho e data) uma textura saiu.
#[derive(Debug, Clone, PartialEq)]
struct Origin {
    path: std::path::PathBuf,
    filter: Filter,
    len: u64,
    changed: Option<std::time::SystemTime>,
}

impl Origin {
    fn of(path: &Path, filter: Filter) -> Option<Self> {
        let m = std::fs::metadata(path).ok()?;
        Some(Self { path: path.to_path_buf(), filter, len: m.len(), changed: m.modified().ok() })
    }
}

#[derive(Debug)]
struct Held {
    tex: Tex,
    /// `None` = veio de bytes na memória: não há como saber se é a mesma.
    origin: Option<Origin>,
}

/// Quantas texturas uma recarga aproveitou, carregou e devolveu.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Reloaded {
    pub kept: usize,
    pub loaded: usize,
    pub dropped: usize,
}

/// Anota as texturas carregadas por [`track`](Self::track) para devolver todas de uma vez, ou para as aproveitar quando os
/// mods mudam ([`retrack`](Self::retrack)). Só para o que vive até [`release_all`](Self::release_all) no mesmo store.
#[derive(Debug, Default)]
pub struct TexTracker {
    live: Vec<Held>,
}

impl TexTracker {
    /// Roda `f` com o `store`, anotando o que ela carregar (o que ela mesma devolver sai da lista).
    pub fn track<R>(&mut self, store: &mut dyn TextureStore, f: impl FnOnce(&mut dyn TextureStore) -> R) -> R {
        f(&mut Tracked { store, live: &mut self.live, spare: Vec::new(), done: Reloaded::default() })
    }

    /// Carrega tudo de novo com `f`, mas o arquivo que é o mesmo de antes (caminho, tamanho e data) fica com a textura que já está
    /// na placa. O que ninguém pediu é devolvido no fim. Se a placa recusar uma imagem nova, o que sobra sai antes, e tenta-se
    /// outra vez.
    pub fn retrack<R>(&mut self, store: &mut dyn TextureStore, f: impl FnOnce(&mut dyn TextureStore) -> R) -> (R, Reloaded) {
        let mut t = Tracked { store, spare: std::mem::take(&mut self.live), live: &mut self.live, done: Reloaded::default() };
        let r = f(&mut t);
        t.drop_spare();
        let done = t.done;
        (r, done)
    }

    /// Os arquivos de onde as texturas anotadas vieram.
    pub fn files(&self) -> impl Iterator<Item = &Path> {
        self.live.iter().filter_map(|h| Some(h.origin.as_ref()?.path.as_path()))
    }

    pub fn len(&self) -> usize {
        self.live.len()
    }

    pub fn is_empty(&self) -> bool {
        self.live.is_empty()
    }

    /// Devolve ao `store` tudo que foi anotado. Quem ainda guardar um desses `Tex` precisa ser recarregado.
    pub fn release_all(&mut self, store: &mut dyn TextureStore) {
        for h in self.live.drain(..) {
            store.release(h.tex.id);
        }
    }
}

struct Tracked<'a> {
    store: &'a mut dyn TextureStore,
    live: &'a mut Vec<Held>,
    /// Texturas da carga anterior que ainda ninguém pediu.
    spare: Vec<Held>,
    done: Reloaded,
}

impl Tracked<'_> {
    fn drop_spare(&mut self) {
        self.done.dropped += self.spare.len();
        for h in self.spare.drain(..) {
            self.store.release(h.tex.id);
        }
    }
}

impl TextureStore for Tracked<'_> {
    fn load_image(&mut self, path: &Path, filter: Filter) -> Result<Tex, GfxError> {
        let origin = Origin::of(path, filter);
        if let Some(i) = origin.as_ref().and_then(|o| self.spare.iter().position(|h| h.origin.as_ref() == Some(o))) {
            let held = self.spare.swap_remove(i);
            let tex = held.tex;
            self.live.push(held);
            self.done.kept += 1;
            return Ok(tex);
        }
        let mut found = self.store.load_image(path, filter);
        if found.is_err() && !self.spare.is_empty() {
            self.drop_spare();
            self.store.flush();
            found = self.store.load_image(path, filter);
        }
        let tex = found?;
        self.done.loaded += 1;
        self.live.push(Held { tex, origin });
        Ok(tex)
    }

    fn upload_rgba(&mut self, w: u32, h: u32, rgba: &[u8], filter: Filter) -> Result<Tex, GfxError> {
        let tex = self.store.upload_rgba(w, h, rgba, filter)?;
        self.done.loaded += 1;
        self.live.push(Held { tex, origin: None });
        Ok(tex)
    }

    fn release(&mut self, id: TexId) {
        self.live.retain(|t| t.tex.id != id);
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

    #[test]
    fn a_meter_is_cut_with_its_texture() {
        let mut out = RenderList::default();
        out.quad(TexId(7), [[0.0, 0.0], [100.0, 0.0], [100.0, 10.0], [0.0, 10.0]], [[0.0, 0.0], [50.0, 0.0], [50.0, 5.0], [0.0, 5.0]], [u32::MAX; 4], Blend::Alpha);
        let edge = |out: &RenderList| if let RenderCmd::Quad { pos, uv, .. } = &out.cmds()[0] { (pos[1][0], pos[2][0], uv[1][0], uv[2][0], pos[0][0]) } else { panic!("quad") };
        out.cut_since(0, 300.0);
        out.cut_since(0, f32::NAN);
        assert_eq!(edge(&out).0, 100.0);
        out.cut_since(0, 40.0);
        assert_eq!(edge(&out), (40.0, 40.0, 20.0, 20.0, 0.0));
        out.cut_since(0, -5.0);
        assert_eq!(edge(&out), (0.0, 0.0, 0.0, 0.0, 0.0));
    }

    /// Trocar os mods só recarrega o que mudou.
    #[test]
    fn a_reload_keeps_the_textures_whose_file_is_the_same() {
        struct Card(u32, Vec<u32>, usize);
        impl TextureStore for Card {
            fn load_image(&mut self, _: &Path, _: Filter) -> Result<Tex, GfxError> {
                if self.1.len() >= self.2 {
                    return Err(GfxError::Size { w: 1, h: 1, reason: "cheia" });
                }
                self.0 += 1;
                self.1.push(self.0);
                Ok(Tex { id: TexId(self.0), w: 1.0, h: 1.0 })
            }
            fn upload_rgba(&mut self, w: u32, h: u32, _: &[u8], _: Filter) -> Result<Tex, GfxError> {
                Err(GfxError::Size { w, h, reason: "não usado" })
            }
            fn release(&mut self, id: TexId) {
                self.1.retain(|t| *t != id.0);
            }
        }
        let dir = std::env::temp_dir().join(format!("moonlua-retrack-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("pasta");
        let file = |n: &str, body: &str| {
            let p = dir.join(n);
            std::fs::write(&p, body).expect("arquivo");
            p
        };
        let (a, b, c) = (file("a.png", "a"), file("b.png", "b"), file("c.png", "c"));
        let load = |s: &mut dyn TextureStore, list: &[(&std::path::PathBuf, Filter)]| list.iter().map(|(p, f)| s.load_image(p, *f).ok().map(|t| t.id.0)).collect::<Vec<_>>();
        let (mut card, mut t, soft) = (Card(0, Vec::new(), 3), TexTracker::default(), Filter::Linear);
        assert_eq!(t.track(&mut card, |s| load(s, &[(&a, soft), (&a, soft), (&b, soft)])), [Some(1), Some(2), Some(3)]);
        // `b` saiu e `c` entrou; a placa está cheia, e por isso o que sobra sai antes.
        let (ids, done) = t.retrack(&mut card, |s| load(s, &[(&a, soft), (&c, soft), (&a, Filter::Nearest)]));
        assert_eq!(ids, [Some(1), Some(4), Some(5)]);
        assert_eq!(done, Reloaded { kept: 1, loaded: 2, dropped: 2 });
        assert_eq!((t.len(), card.1.len(), t.files().count()), (3, 3, 3));
        // O mesmo caminho com outro conteúdo é outra imagem.
        file("c.png", "outro");
        let (ids, done) = t.retrack(&mut card, |s| load(s, &[(&a, soft), (&c, soft)]));
        assert_eq!((ids, done), (vec![Some(1), Some(6)], Reloaded { kept: 1, loaded: 1, dropped: 2 }));
        t.release_all(&mut card);
        assert!(card.1.is_empty() && t.is_empty());
        std::fs::remove_dir_all(&dir).expect("limpa");
    }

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
    fn a_text_turns_with_everything_else() {
        let mut l = RenderList::default();
        l.text(FontId::Mod(1), "HA!", 10.0, 0.0, 20.0, 0xFFFF_FFFF, Align::Left);
        l.rotate_since(0, [0.0, 0.0], std::f32::consts::FRAC_PI_2);
        let RenderCmd::Text { x, y, angle, .. } = l.cmds()[0] else { panic!("texto") };
        assert!(x.abs() < 1e-4 && (y - 10.0).abs() < 1e-4 && (angle - std::f32::consts::FRAC_PI_2).abs() < 1e-6);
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
    fn areas_gather_neighbours_and_never_cover_each_other() {
        let mut l = RenderList::default();
        l.view(View { center: [0.0, 0.0], zoom: 1.0, angle: 0.0 });
        l.rect(0.0, 0.0, 10.0, 10.0, 0xFFFF_FFFF);
        let start = l.len();
        // A câmera que já valia conta: o canto deste é o meio da tela.
        l.rect(0.0, 0.0, 10.0, 10.0, 0xFFFF_FFFF);
        l.view(View::screen(LOGICAL_HD));
        l.rect(0.0, 0.0, 1280.0, 720.0, 0x0000_00FF);
        l.rect(100.0, 100.0, 50.0, 50.0, 0xFFFF_FFFF);
        l.rect(160.0, 100.0, 50.0, 50.0, 0xFFFF_FFFF);
        l.rect(900.0, 500.0, 50.0, 50.0, 0xFFFF_FF00);
        let (a, n) = l.areas_since(start);
        assert_eq!(&a[..n], [[634.0, 354.0, 656.0, 376.0], [94.0, 94.0, 216.0, 156.0]]);
        // Muitas peças longe umas das outras: o limite vale, e ainda cobre todas.
        let mut l = RenderList::default();
        for i in 0..60 {
            l.rect((i % 12) as f32 * 105.0, (i / 12) as f32 * 140.0, 20.0, 20.0, 0xFFFF_FFFF);
        }
        let (a, n) = l.areas_since(0);
        assert!((1..=MAX_AREAS).contains(&n));
        assert!((0..60).all(|i| a[..n].iter().any(|r| r[0] <= (i % 12) as f32 * 105.0 && r[2] >= (i % 12) as f32 * 105.0 + 20.0 && r[1] <= (i / 12) as f32 * 140.0)));
        assert!((0..n).all(|i| (0..i).all(|j| a[i][0] >= a[j][2] || a[j][0] >= a[i][2] || a[i][1] >= a[j][3] || a[j][1] >= a[i][3])));
        assert_eq!(l.areas_since(999).1, 0);
    }

    #[test]
    fn gray_reaches_images_colors_and_text() {
        let mut l = RenderList::default();
        l.rect(0.0, 0.0, 5.0, 5.0, 0xFF00_00FF);
        let start = l.len();
        l.rect(0.0, 0.0, 5.0, 5.0, 0xFF00_00FF);
        l.sprite(Tex { id: TexId(3), w: 4.0, h: 4.0 }, 0.0, 0.0, 0xFFFF_FFFF, &SpriteParams::default(), Blend::Alpha);
        l.gray_since(start, 0.0);
        assert!(matches!(l.cmds()[1], RenderCmd::Quad { color: [0xFF00_00FF, ..], .. }));
        l.gray_since(start, 1.0);
        assert!(matches!(l.cmds()[0], RenderCmd::Quad { color: [0xFF00_00FF, ..], .. }), "o que veio antes fica");
        assert!(matches!(l.cmds()[1], RenderCmd::Quad { color: [0x3636_36FF, ..], .. }));
        assert!(matches!(l.cmds()[2], RenderCmd::Quad { blend: Blend::Shaded(1023), .. }));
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
