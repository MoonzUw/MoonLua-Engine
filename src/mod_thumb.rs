//! Miniatura de um mod para o menu de mods: acha a capa/ícone na pasta dele e sobe reduzida.
//!
//! Ordem: ícone próprio de cada engine e nomes comuns na raiz do mod (`_polymod_icon`, `pack`, `icon`, `cover`...),
//! os mesmos nomes em `images/`, e por fim o primeiro ícone de vida (`images/icons/icon-*.png`). Só PNG (o que a engine
//! decodifica). Arquivo quebrado ou grande demais passa para o próximo; sem nenhum, a tela desenha o placeholder.
//!
//! A redução é feita na CPU, por média de área: uma capa de 2000 px não ocupa a GPU nem serrilha a 76 px.

use std::path::{Path, PathBuf};

use crate::assets;
use crate::button_text::{read_png, Rgba};
use crate::gfx::{Filter, Tex, TextureStore};

/// Maior lado da textura enviada (o dobro do tamanho na tela a 720p: continua nítida em 1440p).
pub const THUMB_MAX: usize = 152;
/// Arquivo maior que isto é ignorado.
const MAX_BYTES: u64 = 24 * 1024 * 1024;
/// Lado máximo da imagem de origem.
const MAX_SIDE: u32 = 8192;
/// Quadro dos ícones animados da Psych (`pack.png` é uma folha de quadros 150×150).
const PSYCH_ICON: usize = 150;
/// Entradas olhadas em `images/icons/`.
const MAX_ENTRIES: usize = 256;

/// Nomes de capa/ícone, do mais específico ao mais genérico.
const NAMES: [&str; 12] = [
    "_polymod_icon", "pack", "pack-pixel", "icon", "modicon", "mod_icon", "cover", "thumbnail", "thumb", "preview", "logo", "banner",
];

/// Arquivos a tentar, em ordem.
pub fn candidates(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for sub in ["", "images/", "shared/images/", "preload/images/"] {
        out.extend(NAMES.iter().filter_map(|n| assets::find_case_insensitive(dir, &format!("{sub}{n}.png"))).filter(|p| p.is_file()));
    }
    for sub in ["images/icons", "shared/images/icons", "preload/images/icons"] {
        let Some(d) = assets::find_case_insensitive(dir, sub) else { continue };
        let Ok(rd) = std::fs::read_dir(d) else { continue };
        let first = rd.flatten().take(MAX_ENTRIES).map(|e| e.path()).filter(|p| is_health_icon(p) && p.is_file()).min();
        out.extend(first);
    }
    out
}

fn is_health_icon(p: &Path) -> bool {
    let name = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    name.starts_with("icon-") && name.ends_with(".png")
}

/// Primeira miniatura que carregar.
pub fn load(store: &mut dyn TextureStore, dir: &Path) -> Option<Tex> {
    candidates(dir).iter().find_map(|p| upload(store, p, first_frame(p)))
}

/// Uma imagem qualquer, inteira, com os mesmos limites.
pub fn load_file(store: &mut dyn TextureStore, path: &Path) -> Option<Tex> {
    upload(store, path, Sheet::Whole)
}

fn upload(store: &mut dyn TextureStore, p: &Path, sheet: Sheet) -> Option<Tex> {
    let img = shrink(&read_checked(p)?, sheet)?;
    let bytes: Vec<u8> = img.px.iter().flatten().copied().collect();
    store.upload_rgba(img.w as u32, img.h as u32, &bytes, Filter::Linear).map_err(|e| eprintln!("[mods] {}: {e}", p.display())).ok()
}

/// Confere tamanho do arquivo e do PNG (cabeçalho `IHDR`) antes de decodificar.
fn read_checked(path: &Path) -> Option<Rgba> {
    use std::io::Read as _;
    if std::fs::metadata(path).ok()?.len() > MAX_BYTES {
        eprintln!("[mods] {} grande demais para miniatura; ignorado", path.display());
        return None;
    }
    let mut head = [0u8; 24];
    std::fs::File::open(path).ok()?.read_exact(&mut head).ok()?;
    let side = |i: usize| u32::from_be_bytes([head[i], head[i + 1], head[i + 2], head[i + 3]]);
    if !head.starts_with(b"\x89PNG") || !(1..=MAX_SIDE).contains(&side(16)) || !(1..=MAX_SIDE).contains(&side(20)) {
        eprintln!("[mods] {} não é um PNG utilizável; ignorado", path.display());
        return None;
    }
    read_png(path)
}

/// Como achar o primeiro quadro de uma folha.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sheet {
    /// Imagem inteira.
    Whole,
    /// `pack.png` da Psych: grade de quadros 150×150.
    Psych,
    /// Ícone de vida: quadros quadrados lado a lado.
    Strip,
}

fn first_frame(path: &Path) -> Sheet {
    let stem = path.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
    if stem == "pack" {
        Sheet::Psych
    } else if stem.starts_with("icon-") {
        Sheet::Strip
    } else {
        Sheet::Whole
    }
}

fn frame_size(w: usize, h: usize, sheet: Sheet) -> (usize, usize) {
    match sheet {
        Sheet::Psych if w % PSYCH_ICON == 0 && h % PSYCH_ICON == 0 => (PSYCH_ICON, PSYCH_ICON),
        Sheet::Strip if w > h && w % h == 0 => (h, h),
        _ => (w, h),
    }
}

/// Primeiro quadro reduzido para caber em [`THUMB_MAX`], na proporção original (nunca ampliado).
fn shrink(img: &Rgba, sheet: Sheet) -> Option<Rgba> {
    if img.w == 0 || img.h == 0 {
        return None;
    }
    let (sw, sh) = frame_size(img.w, img.h, sheet);
    let k = (THUMB_MAX as f32 / sw.max(sh) as f32).min(1.0);
    let (w, h) = (((sw as f32 * k).round() as usize).max(1), ((sh as f32 * k).round() as usize).max(1));
    let mut out = Rgba::new(w, h);
    for y in 0..h {
        let (y0, y1) = (y * sh / h, ((y + 1) * sh).div_ceil(h));
        for x in 0..w {
            let (x0, x1) = (x * sw / w, ((x + 1) * sw).div_ceil(w));
            // Média pesada pelo alfa: a cor escondida nos pixels transparentes não vaza para a borda.
            let (mut rgb, mut alpha, mut n) = ([0u64; 3], 0u64, 0u64);
            for p in (y0..y1).filter_map(|sy| img.px.get(sy * img.w + x0..sy * img.w + x1)).flatten() {
                let a = u64::from(p[3]);
                for (sum, c) in rgb.iter_mut().zip(p) {
                    *sum += u64::from(*c) * a;
                }
                alpha += a;
                n += 1;
            }
            if alpha > 0 {
                let c = rgb.map(|s| (s / alpha) as u8);
                out.px[y * w + x] = [c[0], c[1], c[2], (alpha / n) as u8];
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_rules() {
        assert_eq!(frame_size(600, 300, Sheet::Psych), (150, 150));
        assert_eq!(frame_size(512, 512, Sheet::Psych), (512, 512));
        assert_eq!(frame_size(300, 150, Sheet::Strip), (150, 150));
        assert_eq!(frame_size(300, 150, Sheet::Whole), (300, 150));
        assert_eq!(first_frame(Path::new("x/Pack.png")), Sheet::Psych);
        assert_eq!(first_frame(Path::new("x/icon-bf.png")), Sheet::Strip);
        assert_eq!(first_frame(Path::new("x/icon.png")), Sheet::Whole);
    }

    #[test]
    fn shrinks_keeping_shape_and_edge_color() {
        let mut img = Rgba::new(608, 304);
        // Metade esquerda vermelha opaca; a direita é verde, mas transparente.
        for (i, p) in img.px.iter_mut().enumerate() {
            *p = if i % 608 < 303 { [255, 0, 0, 255] } else { [0, 255, 0, 0] };
        }
        let t = shrink(&img, Sheet::Whole).expect("miniatura");
        assert_eq!((t.w, t.h), (152, 76));
        assert_eq!(t.px[0], [255, 0, 0, 255]);
        assert!(t.px.iter().all(|p| p[1] == 0), "o verde transparente vazou");
        // Pequena: não amplia.
        assert_eq!(shrink(&Rgba::new(32, 16), Sheet::Whole).map(|t| (t.w, t.h)), Some((32, 16)));
    }

    #[test]
    fn candidate_order_and_no_images() {
        let dir = std::env::temp_dir().join(format!("moonlua-thumb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for f in ["images/icons/icon-z.png", "images/icons/icon-a.png", "images/Logo.png", "Pack.PNG", "icon.jpg"] {
            let p = dir.join(f);
            std::fs::create_dir_all(p.parent().expect("pai")).expect("pasta");
            std::fs::write(p, "x").expect("arquivo");
        }
        let got: Vec<_> = candidates(&dir).iter().filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())).collect();
        assert_eq!(got, ["Pack.PNG", "Logo.png", "icon-a.png"]);
        assert!(candidates(Path::new("nao/existe")).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
}
