//! A arte dos menus de um mod, tirada das folhas dele sem pôr a folha na placa: um retrato de 600 px mora às vezes numa imagem de 8192×4096
//! (134 MB). Uma thread decodifica o arquivo, recorta alguns quadros da animação e devolve uma folhinha; a tela mostra um retângulo até
//! ela chegar, e nunca espera.

use crate::gfx::{Align, Blend, Filter, FontId, RenderList, SpriteParams, Tex, TextureStore};
use crate::sparrow::{SparrowAtlas, SparrowFrame};
use kira::sound::static_sound::StaticSoundData;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};

/// Quadros guardados de uma animação, e o peso de uma folhinha e de todas.
const FRAMES: usize = 8;
const SHEET_BYTES: usize = 10 << 20;
pub const TOTAL_BYTES: usize = 40 << 20;
const FPS: f32 = 24.0;
/// Trabalhos ao mesmo tempo: uma folha grande ocupa uns 200 MB de RAM enquanto é recortada.
const JOBS: usize = 1;

/// Uma folhinha pronta para subir.
#[derive(Debug, Clone, PartialEq)]
pub struct Cut {
    pub size: [u32; 2],
    pub rgba: Vec<u8>,
    /// Tamanho de um quadro, e quantos há em cada linha e ao todo.
    pub cell: [u32; 2],
    pub row: u32,
    pub count: u32,
    pub seconds: f32,
}

/// Copia o quadro `f` de uma imagem de `w` pontos de largura para `to`, onde a folhinha tem `wide` pontos de largura e a casa começa
/// em `at`. O que cair fora da casa ou da imagem é ignorado.
fn copy(from: &[u8], [w, h]: [usize; 2], f: &SparrowFrame, to: &mut [u8], wide: usize, at: [usize; 2], cell: [usize; 2]) {
    let shown = f.display_size();
    for y in 0..shown.y.max(0.0) as usize {
        for x in 0..shown.x.max(0.0) as usize {
            // Girada 90° na folha: a linha vira coluna.
            let (sx, sy) = if f.rotated { (f.width as usize - 1 - y.min(f.width as usize - 1), x) } else { (x, y) };
            let (sx, sy) = (f.x.max(0.0) as usize + sx, f.y.max(0.0) as usize + sy);
            let (dx, dy) = (x as f32 - f.frame_x, y as f32 - f.frame_y);
            if sx >= w || sy >= h || dx < 0.0 || dy < 0.0 || dx as usize >= cell[0] || dy as usize >= cell[1] {
                continue;
            }
            let (s, d) = ((sy * w + sx) * 4, ((at[1] + dy as usize) * wide + at[0] + dx as usize) * 4);
            if let (Some(s), Some(d)) = (from.get(s..s + 4), to.get_mut(d..d + 4)) {
                d.copy_from_slice(s);
            }
        }
    }
}

/// Recorta até [`FRAMES`] quadros, espalhados pela animação `prefix` (vazio = a primeira da folha). Sem XML, a imagem inteira.
pub fn cut(png: &Path, xml: Option<&Path>, prefix: &str) -> Result<Cut, String> {
    let atlas = xml.map(|x| SparrowAtlas::from_file(x).map_err(|e| e.to_string())).transpose()?;
    let image = crate::preload::decode_file(png)?;
    let size = [usize::from(image.width), usize::from(image.height)];
    let whole = |w: f32, h: f32| SparrowFrame { name: String::new(), x: 0.0, y: 0.0, width: w, height: h, frame_x: 0.0, frame_y: 0.0, frame_width: w, frame_height: h, rotated: false };
    let frames: Vec<SparrowFrame> = match &atlas {
        None => vec![whole(size[0] as f32, size[1] as f32)],
        Some(a) => {
            let named = a.frames_with_prefix(prefix);
            let all = if named.is_empty() { vec![0] } else { named };
            all.into_iter().filter_map(|i| a.frame_clamped(i).cloned()).collect()
        }
    };
    let side = |f: fn(&SparrowFrame) -> f32| frames.iter().map(f).fold(1.0f32, f32::max).ceil().clamp(1.0, 8192.0) as usize;
    let cell = [side(|f| f.frame_width), side(|f| f.frame_height)];
    let bytes = cell[0] * cell[1] * 4;
    if bytes > SHEET_BYTES {
        return Err(format!("um quadro de {}x{} é grande demais para um menu", cell[0], cell[1]));
    }
    let count = frames.len().min(FRAMES).min(SHEET_BYTES / bytes).max(1);
    let row = count.min((4096 / cell[0]).max(1));
    let sheet = [cell[0] * row, cell[1] * count.div_ceil(row)];
    let mut rgba = vec![0u8; sheet[0] * sheet[1] * 4];
    for i in 0..count {
        let f = &frames[i * frames.len() / count];
        copy(&image.bytes, size, f, &mut rgba, sheet[0], [i % row * cell[0], i / row * cell[1]], cell);
    }
    Ok(Cut { size: sheet.map(|v| v as u32), rgba, cell: cell.map(|v| v as u32), row: row as u32, count: count as u32, seconds: frames.len() as f32 / FPS })
}

enum Done {
    Art(String, Result<Cut, String>),
    Music(PathBuf, Option<Box<StaticSoundData>>),
}

/// Uma folhinha na placa.
#[derive(Debug, Clone, Copy)]
struct Sheet {
    tex: Tex,
    cell: [f32; 2],
    row: u32,
    count: u32,
    seconds: f32,
}

#[derive(Debug, Clone, Copy)]
enum Slot {
    Coming,
    Missing,
    Ready(Sheet),
}

/// O que uma tela quer mostrar.
#[derive(Debug, Clone, PartialEq)]
pub struct Wish {
    pub key: String,
    pub png: Option<PathBuf>,
    pub xml: Option<PathBuf>,
    pub prefix: String,
    pub pixel: bool,
}

/// As folhinhas de uma tela.
pub struct Gallery {
    slots: BTreeMap<String, Slot>,
    pixel: BTreeMap<String, bool>,
    tx: Sender<Done>,
    rx: Receiver<Done>,
    running: usize,
    music: Option<(PathBuf, Box<StaticSoundData>)>,
    asked: Option<PathBuf>,
}

impl Default for Gallery {
    fn default() -> Self {
        let (tx, rx) = channel();
        Self { slots: BTreeMap::new(), pixel: BTreeMap::new(), tx, rx, running: 0, music: None, asked: None }
    }
}

impl Gallery {
    /// Bytes na placa.
    pub fn bytes(&self) -> usize {
        self.slots.values().map(|s| if let Slot::Ready(s) = s { (s.tex.w * s.tex.h * 4.0) as usize } else { 0 }).sum()
    }

    /// Ainda há arte a caminho?
    pub fn busy(&self) -> bool {
        self.running > 0
    }

    /// Põe em dia o que `wishes` pede, na ordem dela: no máximo uma imagem sobe por quadro, e o que ninguém pede sai quando o espaço
    /// acaba.
    pub fn sync(&mut self, store: &mut dyn TextureStore, wishes: &[Wish]) {
        while let Ok(d) = self.rx.try_recv() {
            self.running = self.running.saturating_sub(1);
            match d {
                Done::Music(path, sound) => self.music = sound.map(|s| (path, s)),
                Done::Art(key, cut) => {
                    // Já não é desta tela.
                    if !self.slots.contains_key(&key) {
                        continue;
                    }
                    let up = cut.and_then(|c| {
                        self.make_room(store, wishes, c.rgba.len());
                        let filter = if self.pixel.get(&key) == Some(&true) { Filter::Nearest } else { Filter::Linear };
                        let tex = store.upload_rgba(c.size[0], c.size[1], &c.rgba, filter).map_err(|e| e.to_string())?;
                        Ok(Sheet { tex, cell: c.cell.map(|v| v as f32), row: c.row, count: c.count, seconds: c.seconds })
                    });
                    let slot = up.map(Slot::Ready).unwrap_or_else(|e| {
                        crate::song::warn_once(format!("[hub] WARN imagem=\"{key}\" motivo=\"{e}\" ação=\"um quadro no lugar dela\""));
                        Slot::Missing
                    });
                    self.slots.insert(key, slot);
                    break;
                }
            }
        }
        for w in wishes {
            if self.slots.contains_key(&w.key) {
                continue;
            }
            let Some(png) = w.png.clone() else {
                crate::song::warn_once(format!("[hub] WARN imagem=\"{}\" motivo=\"não existe\" ação=\"um quadro no lugar dela\"", w.key));
                self.slots.insert(w.key.clone(), Slot::Missing);
                continue;
            };
            if self.running >= JOBS {
                break;
            }
            let (key, xml, prefix) = (w.key.clone(), w.xml.clone(), w.prefix.clone());
            self.slots.insert(key.clone(), Slot::Coming);
            self.pixel.insert(key.clone(), w.pixel);
            self.spawn(move || Done::Art(key, cut(&png, xml.as_deref(), &prefix)));
        }
    }

    fn spawn(&mut self, job: impl FnOnce() -> Done + Send + 'static) {
        let tx = self.tx.clone();
        let run = move || {
            let _ = tx.send(job());
        };
        if std::thread::Builder::new().name("arte dos menus".into()).spawn(run).is_ok() {
            self.running += 1;
        }
    }

    fn make_room(&mut self, store: &mut dyn TextureStore, wishes: &[Wish], bytes: usize) {
        let spare: Vec<String> = self.slots.keys().filter(|k| !wishes.iter().any(|w| w.key == **k)).cloned().collect();
        for k in spare {
            if self.bytes() + bytes <= TOTAL_BYTES {
                break;
            }
            self.drop_slot(store, &k);
        }
    }

    fn drop_slot(&mut self, store: &mut dyn TextureStore, key: &str) {
        if let Some(Slot::Ready(s)) = self.slots.remove(key) {
            store.release(s.tex.id);
        }
    }

    /// Devolve tudo.
    pub fn clear(&mut self, store: &mut dyn TextureStore) {
        for k in self.slots.keys().cloned().collect::<Vec<_>>() {
            self.drop_slot(store, &k);
        }
        (self.music, self.asked) = (None, None);
    }

    /// A música `path`, quando a thread a tiver decodificado. Cada pedido é entregue uma vez.
    pub fn song(&mut self, path: &Path) -> Option<StaticSoundData> {
        if self.asked.as_deref() != Some(path) {
            self.asked = Some(path.to_owned());
            let p = path.to_owned();
            self.spawn(move || {
                let sound = crate::audio::decode_tolerant(&p).map_err(|e| eprintln!("[hub] WARN: {}: {e}", p.display())).ok();
                Done::Music(p, sound.map(Box::new))
            });
        }
        if self.music.as_ref().is_some_and(|m| m.0 == path) { self.music.take().map(|m| *m.1) } else { None }
    }

    /// Tamanho de um quadro de `key`, se ela já chegou.
    pub fn size(&self, key: &str) -> Option<[f32; 2]> {
        if let Some(Slot::Ready(s)) = self.slots.get(key) { Some(s.cell) } else { None }
    }

    /// Desenha `key` com `size` pontos a partir do canto `at`, no quadro do tempo `t`. `false` = ainda não chegou, ou falta.
    pub fn draw(&self, out: &mut RenderList, key: &str, at: [f32; 2], size: [f32; 2], t: f32, color: u32) -> bool {
        let Some(Slot::Ready(s)) = self.slots.get(key) else { return false };
        let i = if s.count > 1 && s.seconds > 0.0 { ((t / s.seconds).rem_euclid(1.0) * s.count as f32) as u32 % s.count } else { 0 };
        let src = [(i % s.row) as f32 * s.cell[0], (i / s.row) as f32 * s.cell[1], s.cell[0], s.cell[1]];
        out.sprite(s.tex, at[0], at[1], color, &SpriteParams { src: Some(src), dest_size: Some(size), ..Default::default() }, Blend::Alpha);
        true
    }

    /// Desenha `key` inteira e centrada na caixa `[x, y, largura, altura]`. Sem ela, um quadro liso com `label`.
    pub fn fit(&self, out: &mut RenderList, key: &str, [x, y, w, h]: [f32; 4], t: f32, color: u32, label: &str) {
        match self.size(key) {
            Some([cw, ch]) => {
                let k = (w / cw).min(h / ch);
                let size = [cw * k, ch * k];
                self.draw(out, key, [x + (w - size[0]) / 2.0, y + (h - size[1]) / 2.0], size, t, color);
            }
            None => {
                out.rect(x, y, w, h, 0x0000_0040);
                let mark = if matches!(self.slots.get(key), Some(Slot::Missing)) { label } else { "..." };
                out.text(FontId::Mod(0), mark, x + w / 2.0, y + h / 2.0, 22.0, 0xFFFF_FFFF, Align::Center);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(x: f32, y: f32, w: f32, h: f32, rotated: bool) -> SparrowFrame {
        let (fw, fh) = if rotated { (h, w) } else { (w, h) };
        SparrowFrame { name: "a".into(), x, y, width: w, height: h, frame_x: 0.0, frame_y: 0.0, frame_width: fw, frame_height: fh, rotated }
    }

    #[test]
    fn a_frame_is_copied_to_its_cell_and_turned_back() {
        // 3×2: o vermelho de cada ponto é o número dele.
        let from: Vec<u8> = (0..6u8).flat_map(|i| [i, 0, 0, 255]).collect();
        let reds = |to: &[u8]| to.chunks(4).map(|p| p[0]).collect::<Vec<_>>();
        let mut to = vec![0; 4 * 4 * 2];
        copy(&from, [3, 2], &frame(1.0, 0.0, 2.0, 2.0, false), &mut to, 4, [2, 0], [2, 2]);
        assert_eq!(reds(&to), [0, 0, 1, 2, 0, 0, 4, 5]);
        let mut to = vec![0; 4 * 2 * 3];
        copy(&from, [3, 2], &frame(0.0, 0.0, 3.0, 2.0, true), &mut to, 2, [0, 0], [2, 3]);
        assert_eq!(reds(&to), [2, 5, 1, 4, 0, 3]);
        // Um recorte que sai da folha não lê fora dela.
        let mut to = vec![9; 4 * 4];
        copy(&from, [3, 2], &frame(2.0, 1.0, 50.0, 50.0, false), &mut to, 2, [0, 0], [2, 2]);
        assert_eq!(reds(&to), [5, 9, 9, 9]);
    }
}
