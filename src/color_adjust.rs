//! "Adjust Color" do Animate, o `AdjustColorShader` do V-Slice: brilho, matiz, contraste e saturação.
//!
//! O efeito é uma conta afim por pixel. Num personagem ou prop ele é aplicado **na carga**, nos pixels da textura
//! ([`AdjustStore`]): o resultado é o do shader, igual nos dois backends e sem custo por frame. No quadro inteiro (filtro da
//! câmera) vira um retângulo com [`BlendFn::Adjust`](crate::gfx::BlendFn), que leva os quatro valores na cor.

use crate::gfx::{Blend, BlendFn, Filter, GfxError, RenderList, Tex, TexId, TextureStore};
use std::path::Path;

/// Valores do painel "Adjust Color": brilho, contraste e saturação em -100..=100, matiz em graus.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ColorAdjust {
    pub brightness: f32,
    pub hue: f32,
    pub contrast: f32,
    pub saturation: f32,
}

type Matrix = [[f32; 4]; 3];

impl ColorAdjust {
    /// Não muda nada (ou tem valor que não é número).
    pub fn is_neutral(&self) -> bool {
        let v = [self.brightness, self.hue, self.contrast, self.saturation];
        v.iter().any(|v| !v.is_finite()) || v.iter().all(|v| *v == 0.0)
    }

    /// Fator de contraste do `set_contrast`.
    fn contrast_factor(&self) -> f32 {
        let c = self.contrast / 100.0;
        if c > 0.0 { (0.008_522_59 * (4.764_54 * c).exp() * 1.01 - 0.008_607_816) * 10.0 + 1.0 } else { 1.0 + c }
    }

    /// `saída = M · (r, g, b, 1)`, com as cores em 0..=1.
    fn matrix(&self) -> Matrix {
        let (s, c) = self.hue.to_radians().sin_cos();
        let (wr, wg, wb) = (0.299, 0.587, 0.114);
        let hue = [
            [wr + (1.0 - wr) * c - wr * s, wg - wg * c - wg * s, wb - wb * c + (1.0 - wb) * s],
            [wr - wr * c + 0.143 * s, wg + (1.0 - wg) * c + 0.140 * s, wb - wb * c - 0.283 * s],
            [wr - wr * c - (1.0 - wr) * s, wg - wg * c + wg * s, wb + (1.0 - wb) * c + wb * s],
        ];
        let sat = 1.0 + if self.saturation > 0.0 { self.saturation * 3.0 } else { self.saturation } / 100.0;
        let luma = [0.2126, 0.7152, 0.0722];
        let (bright, k) = (self.brightness / 255.0, self.contrast_factor());
        std::array::from_fn(|row| {
            let mix: [f32; 3] = std::array::from_fn(|i| luma[i] * (1.0 - sat) + if i == row { sat } else { 0.0 });
            let mut out = [0.0; 4];
            for (weight, h) in mix.iter().zip(&hue) {
                for i in 0..3 {
                    out[i] += weight * k * h[i];
                }
                out[3] += weight * (k * bright * (h[0] + h[1] + h[2]) + 0.25 * (1.0 - k));
            }
            out
        })
    }

    /// Aplica aos pixels RGBA (alfa separado da cor). Pixels transparentes ficam como estão.
    pub fn apply(&self, rgba: &mut [u8]) {
        if self.is_neutral() {
            return;
        }
        let m = self.matrix();
        let run = |part: &mut [u8]| {
            for p in part.chunks_exact_mut(4).filter(|p| p[3] != 0) {
                let v = [f32::from(p[0]), f32::from(p[1]), f32::from(p[2])];
                for (out, r) in p.iter_mut().zip(&m) {
                    *out = (v[0] * r[0] + v[1] * r[1] + v[2] * r[2] + r[3] * 255.0 + 0.5) as u8; // satura em 0..=255
                }
            }
        };
        // Folhas de 4096×4096 têm 64 MB: divide entre os núcleos para a carga não ficar perceptível.
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(4));
        let part = (rgba.len() / 4).div_ceil(threads) * 4;
        if threads == 1 || rgba.len() < 1 << 20 {
            return run(rgba);
        }
        std::thread::scope(|s| {
            for chunk in rgba.chunks_mut(part) {
                s.spawn(|| run(chunk));
            }
        });
    }

    /// Os quatro valores num `0xRRGGBBAA`: brilho, matiz, contraste, saturação, com o zero em 128. O alfa nunca é 0, senão a
    /// lista de desenho descartaria o retângulo.
    pub fn pack(&self) -> u32 {
        let byte = |v: f32| (v.round() + 128.0).clamp(1.0, 255.0) as u32;
        let hue = (self.hue + 180.0).rem_euclid(360.0) - 180.0;
        (byte(self.brightness) << 24) | (byte(hue * 127.0 / 180.0) << 16) | (byte(self.contrast) << 8) | byte(self.saturation)
    }

    /// Filtro sobre tudo que já está na lista (a câmera da tela tem que estar ativa).
    pub fn draw_filter(&self, out: &mut RenderList) {
        if !self.is_neutral() {
            let [w, h] = out.logical();
            let pos = [[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]];
            out.quad(TexId::WHITE, pos, [[0.0; 2]; 4], [self.pack(); 4], Blend::Backdrop(BlendFn::Adjust));
        }
    }
}

/// Maior separação que cabe em [`draw_split`], em fração da largura da tela.
const MAX_SPLIT: f32 = 0.05;

/// Aberração cromática sobre tudo que já está na lista: o vermelho sai `amount` (fração da largura) para a direita e o azul para a
/// esquerda. A câmera da tela tem que estar ativa.
pub fn draw_split(out: &mut RenderList, amount: f32) {
    let v = (amount / MAX_SPLIT * 65535.0).round();
    if v.is_finite() && v >= 1.0 {
        let v = v.min(65535.0) as u32;
        let [w, h] = out.logical();
        let pos = [[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]];
        out.quad(TexId::WHITE, pos, [[0.0; 2]; 4], [(v << 16) | 0xFF; 4], Blend::Backdrop(BlendFn::Split));
    }
}

/// Store que ajusta a cor de cada imagem antes de enviá-la. Imagem que ele não consegue ler vai direto ao store de baixo,
/// que decide o que fazer com ela.
pub struct AdjustStore<'a> {
    pub inner: &'a mut dyn TextureStore,
    pub adjust: ColorAdjust,
}

impl<'a> AdjustStore<'a> {
    /// `adjust` ausente = nada muda.
    pub fn new(inner: &'a mut dyn TextureStore, adjust: Option<ColorAdjust>) -> Self {
        Self { inner, adjust: adjust.unwrap_or_default() }
    }
}

impl TextureStore for AdjustStore<'_> {
    fn load_image(&mut self, path: &Path, filter: Filter) -> Result<Tex, GfxError> {
        if !self.adjust.is_neutral()
            && let Some(mut img) = crate::preload::image(path).ok()
        {
            self.adjust.apply(&mut img.bytes);
            return self.inner.upload_rgba(img.width.into(), img.height.into(), &img.bytes, filter);
        }
        self.inner.load_image(path, filter)
    }
    fn upload_rgba(&mut self, w: u32, h: u32, rgba: &[u8], filter: Filter) -> Result<Tex, GfxError> {
        self.inner.upload_rgba(w, h, rgba, filter)
    }
    fn release(&mut self, id: TexId) {
        self.inner.release(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(a: ColorAdjust, rgb: [u8; 3]) -> [u8; 4] {
        let mut p = [rgb[0], rgb[1], rgb[2], 200];
        a.apply(&mut p);
        p
    }

    #[test]
    fn each_value_does_what_the_shader_does() {
        let z = ColorAdjust::default();
        assert_eq!(one(z, [10, 20, 30]), [10, 20, 30, 200]);
        assert_eq!(one(ColorAdjust { brightness: -30.0, ..z }, [100, 20, 255]), [70, 0, 225, 200]);
        // Contraste em volta de 0,25 (63,75).
        assert_eq!(one(ColorAdjust { contrast: -100.0, ..z }, [255, 0, 9]), [64, 64, 64, 200]);
        assert_eq!(one(ColorAdjust { contrast: 100.0, ..z }, [64, 0, 200])[1..3], [0, 255]);
        // Saturação zero = luminância.
        assert_eq!(one(ColorAdjust { saturation: -100.0, ..z }, [255, 0, 0]), [54, 54, 54, 200]);
        // Cinza não muda com o matiz; vermelho a 120° deixa de ser vermelho.
        let hue = |h| ColorAdjust { hue: h, ..z };
        assert!(one(hue(77.0), [90; 3])[..3].iter().all(|v| v.abs_diff(90) <= 1));
        assert!(one(hue(120.0), [255, 0, 0])[0] < 60);
        assert!(one(hue(360.0), [200, 30, 60]).iter().zip([200, 30, 60, 200]).all(|(a, b)| a.abs_diff(b) <= 1));
    }

    #[test]
    fn transparent_pixels_and_bad_values_are_left_alone() {
        let mut p = [1, 2, 3, 0];
        ColorAdjust { brightness: 50.0, ..Default::default() }.apply(&mut p);
        assert_eq!(p, [1, 2, 3, 0]);
        assert!(ColorAdjust { hue: f32::NAN, brightness: 9.0, ..Default::default() }.is_neutral());
    }

    #[test]
    fn big_images_are_split_without_seams() {
        let a = ColorAdjust { brightness: -20.0, hue: 40.0, contrast: 15.0, saturation: -30.0 };
        let mut big = [120, 60, 200, 255].repeat(300_001);
        a.apply(&mut big);
        let first = one(a, [120, 60, 200]);
        assert!(big.chunks_exact(4).all(|p| p[..3] == first[..3]));
    }

    #[test]
    fn packed_values_never_vanish() {
        assert_eq!(ColorAdjust::default().pack(), 0x8080_8080);
        let a = ColorAdjust { brightness: -10.0, hue: -90.0, contrast: 5.0, saturation: -500.0 };
        assert_eq!(a.pack(), 0x7640_8501);
        assert_eq!(ColorAdjust { hue: 270.0, ..Default::default() }.pack(), 0x8040_8080);
    }
}
