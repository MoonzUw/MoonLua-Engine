//! Botão "MODS" do menu principal no traço dos botões oficiais.
//!
//! O jogo base não tem este botão, e os outros não usam uma fonte: cada um é um desenho à mão. As quatro letras,
//! porém, existem em `mainmenu/storymode` (**S**TORY **MOD**E), no mesmo traço, contorno e escala do Freeplay. Aqui
//! elas são recortadas e juntadas **na carga**, na CPU, quadro a quadro (parado e selecionado, com o tremido
//! original), e sobem como uma textura comum: vale igual no macroquad e no wgpu, e segue o mod que trocar o atlas.
//!
//! "ONLINE" ([`load_online`]) segue a mesma ideia com duas folhas: O, N e I de "OPTIONS", L e E de "FREEPLAY". Dali sai só
//! o miolo das letras; o contorno é refeito em volta da palavra pronta, com a grossura do original.
//!
//! "SKINS" ([`load_skins`]) é igual, com S, I e N de "OPTIONS". Nenhum botão tem um K: ele é traçado aqui, com a altura e a grossura do N.
//!
//! Se os atlas não tiverem as letras soltas do desenho oficial, devolve `None` e o menu usa o alfabeto.

use std::path::{Path, PathBuf};

use crate::gfx::{Filter, TextureStore};
use crate::sparrow::{SparrowAtlas, SparrowFrame, Sprite2D};

/// Letras de "STORY MODE", da esquerda para a direita.
const LETTERS: usize = 9;
const S: u8 = 0;
const M: u8 = 5;
const D: u8 = 7;
const E: u8 = 8;
/// Sem letra.
const NONE: u8 = u8::MAX;
/// Mancha menor que isto não é uma letra (serrilhado).
const MIN_AREA: usize = 60;
/// Folga transparente em volta durante a montagem (cabe o contorno mais grosso).
const MARGIN: i32 = 40;
/// Maior lado aceito num quadro (nada disto roda em imagens enormes).
const MAX_SIDE: usize = 2048;

/// Imagem RGBA8 na CPU.
#[derive(Clone, Debug, PartialEq)]
pub struct Rgba {
    pub w: usize,
    pub h: usize,
    pub px: Vec<[u8; 4]>,
}

impl Rgba {
    pub fn new(w: usize, h: usize) -> Self {
        Self { w, h, px: vec![[0; 4]; w * h] }
    }

    fn at(&self, x: i32, y: i32) -> [u8; 4] {
        index(self.w, self.h, x, y).and_then(|i| self.px.get(i)).copied().unwrap_or_default()
    }

    fn put(&mut self, x: i32, y: i32, c: [u8; 4]) {
        if let Some(p) = index(self.w, self.h, x, y).and_then(|i| self.px.get_mut(i)) {
            *p = c;
        }
    }
}

fn index(w: usize, h: usize, x: i32, y: i32) -> Option<usize> {
    let (x, y) = (usize::try_from(x).ok()?, usize::try_from(y).ok()?);
    (x < w && y < h).then_some(y * w + x)
}

/// `true` = cor do miolo da letra: escura no botão parado, clara no selecionado.
fn is_fill(c: [u8; 4], selected: bool) -> bool {
    let lum = (u32::from(c[0]) + u32::from(c[1]) + u32::from(c[2])) / 3;
    c[3] > 128 && (lum >= 128) == selected
}

/// Dono (letra) de cada pixel do miolo, só se houver exatamente `count` manchas soltas.
fn label_letters(img: &Rgba, selected: bool, count: usize) -> Option<Vec<u8>> {
    let mut owner = vec![NONE; img.px.len()];
    let mut seen = vec![false; img.px.len()];
    let mut blobs: Vec<Vec<usize>> = Vec::new();
    for start in 0..img.px.len() {
        if seen[start] || !is_fill(img.px[start], selected) {
            continue;
        }
        let mut blob = vec![start];
        seen[start] = true;
        let mut next = 0;
        while let Some(&i) = blob.get(next) {
            next += 1;
            let (x, y) = ((i % img.w) as i32, (i / img.w) as i32);
            for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                if let Some(j) = index(img.w, img.h, x + dx, y + dy)
                    && !seen[j]
                    && is_fill(img.px[j], selected)
                {
                    seen[j] = true;
                    blob.push(j);
                }
            }
        }
        if blob.len() >= MIN_AREA {
            blobs.push(blob);
        }
    }
    if blobs.len() != count {
        return None;
    }
    blobs.sort_by_key(|b| b.iter().map(|i| i % img.w).min());
    for (letter, blob) in (0u8..).zip(&blobs) {
        for &i in blob {
            owner[i] = letter;
        }
    }
    Some(owner)
}

/// Para cada pixel, a semente mais próxima: (dono, distância). Duas varreduras propagando a coordenada da semente.
fn nearest(w: usize, h: usize, owner: &[u8]) -> Vec<(u8, f32)> {
    const FAR: i32 = i32::MAX;
    let mut seed: Vec<i32> = owner.iter().enumerate().map(|(i, o)| if *o == NONE { FAR } else { i as i32 }).collect();
    let dist2 = |s: i32, x: i32, y: i32| -> i64 {
        if s == FAR {
            return i64::MAX;
        }
        let (dx, dy) = (i64::from(s % w as i32 - x), i64::from(s / w as i32 - y));
        dx * dx + dy * dy
    };
    let mut relax = |x: i32, y: i32, around: &[(i32, i32)]| {
        let Some(i) = index(w, h, x, y) else { return };
        for (dx, dy) in around {
            if let Some(j) = index(w, h, x + dx, y + dy)
                && dist2(seed[j], x, y) < dist2(seed[i], x, y)
            {
                seed[i] = seed[j];
            }
        }
    };
    let (iw, ih) = (w as i32, h as i32);
    for y in 0..ih {
        (0..iw).for_each(|x| relax(x, y, &[(-1, 0), (0, -1), (-1, -1), (1, -1)]));
        (0..iw).rev().for_each(|x| relax(x, y, &[(1, 0)]));
    }
    for y in (0..ih).rev() {
        (0..iw).rev().for_each(|x| relax(x, y, &[(1, 0), (0, 1), (1, 1), (-1, 1)]));
        (0..iw).for_each(|x| relax(x, y, &[(-1, 0)]));
    }
    seed.iter()
        .enumerate()
        .map(|(i, &s)| match usize::try_from(s).ok().and_then(|s| owner.get(s)) {
            Some(o) if s != FAR => (*o, (dist2(s, (i % w) as i32, (i / w) as i32) as f32).sqrt()),
            _ => (NONE, f32::MAX),
        })
        .collect()
}

/// Só as letras que passam em `keep`.
fn only(owner: &[u8], keep: impl Fn(u8) -> bool) -> Vec<u8> {
    owner.iter().map(|&o| if o != NONE && keep(o) { o } else { NONE }).collect()
}

/// Limites horizontais de uma letra.
fn span(owner: &[u8], w: usize, letter: u8) -> Option<(i32, i32)> {
    let xs = || owner.iter().enumerate().filter(|(_, o)| **o == letter).map(|(i, _)| (i % w) as i32);
    Some((xs().min()?, xs().max()?))
}

/// Grossura do contorno: distância mediana da borda externa ao miolo mais próximo.
fn outline_width(img: &Rgba, near: &[(u8, f32)]) -> Option<f32> {
    let mut edge: Vec<f32> = near
        .iter()
        .enumerate()
        .filter(|(i, _)| {
            let (x, y) = ((i % img.w) as i32, (i / img.w) as i32);
            img.at(x, y)[3] > 128 && [(1, 0), (-1, 0), (0, 1), (0, -1)].iter().any(|(dx, dy)| img.at(x + dx, y + dy)[3] <= 128)
        })
        .map(|(_, n)| n.1)
        .collect();
    edge.sort_by(f32::total_cmp);
    edge.get(edge.len() / 2).copied()
}

/// "MODS" a partir de um quadro lógico de "STORY MODE". `left` = coluna do original que vira a coluna [`MARGIN`]
/// (a mesma em todos os quadros da animação, para o tremido não virar deslize).
fn compose(img: &Rgba, selected: bool, left: Option<i32>) -> Option<(Rgba, i32)> {
    if img.w == 0 || img.h == 0 || img.w.max(img.h) > MAX_SIDE {
        return None;
    }
    let owner = label_letters(img, selected, LETTERS)?;
    let near = nearest(img.w, img.h, &owner);
    let outline = outline_width(img, &near)?;
    let (d_box, s_box, m_box) = (span(&owner, img.w, D)?, span(&owner, img.w, S)?, span(&owner, img.w, M)?);
    let left = left.unwrap_or(m_box.0);
    let is_mod = |o: u8| (M..=D).contains(&o);

    // Espaço entre letras do próprio desenho: o do D ao E vira o do D ao S.
    let to_d = nearest(img.w, img.h, &only(&owner, |o| o == D));
    let gap = to_d.iter().zip(&owner).filter(|(_, o)| **o == E).map(|(n, _)| n.1).fold(f32::MAX, f32::min);

    let shift = MARGIN - left;
    let w = usize::try_from(d_box.1 + shift + (s_box.1 - s_box.0) + gap.ceil() as i32 + 2 * MARGIN).ok()?;
    let h = img.h;
    let mut out_owner = vec![NONE; w * h];
    for (i, &o) in owner.iter().enumerate().filter(|(_, o)| is_mod(**o)) {
        if let Some(j) = index(w, h, (i % img.w) as i32 + shift, (i / img.w) as i32) {
            out_owner[j] = o;
        }
    }
    // Encosta o S no D até o espaço ficar igual ao original.
    let to_mod = nearest(w, h, &out_owner);
    let s_px: Vec<(i32, i32)> =
        owner.iter().enumerate().filter(|(_, o)| **o == S).map(|(i, _)| ((i % img.w) as i32, (i / img.w) as i32)).collect();
    let fits = |dx: i32| s_px.iter().all(|&(x, y)| index(w, h, x + dx, y).is_some_and(|i| to_mod[i].1 >= gap));
    let mut s_shift = d_box.1 + shift - s_box.0 + gap.ceil() as i32 + 1;
    while s_shift > 0 && fits(s_shift - 1) {
        s_shift -= 1;
    }
    for &(x, y) in &s_px {
        if let Some(j) = index(w, h, x + s_shift, y) {
            out_owner[j] = S;
        }
    }

    // Cada letra leva o pedaço de contorno mais perto dela do que das vizinhas; onde dois se cruzam, o miolo vence.
    let mut out = Rgba::new(w, h);
    // Rebarba do corte (contorno que ia para a letra vizinha) passa da grossura normal: fica de fora.
    let reach = outline * 1.12 + 0.5;
    for (i, &(o, far)) in near.iter().enumerate().filter(|(_, n)| n.1 <= reach) {
        let soft = (reach - far).min(1.0);
        let dx = if is_mod(o) { shift } else if o == S { s_shift } else { continue };
        let (x, y, c) = ((i % img.w) as i32 + dx, (i / img.w) as i32, img.px[i]);
        let c = [c[0], c[1], c[2], (f32::from(c[3]) * soft) as u8];
        let old = out.at(x, y);
        let brighter = c[0] > old[0];
        if c[3] > old[3] || (c[3] == old[3] && brighter == selected) {
            out.put(x, y, c);
        }
    }
    // O lado que encostava noutra letra não tem contorno: completa com a mesma grossura.
    let ink = if selected { 0 } else { 255 };
    for (i, (_, d)) in nearest(w, h, &out_owner).into_iter().enumerate() {
        let a = ((outline + 0.5 - d).clamp(0.0, 1.0) * 255.0) as u8;
        if a > out.px[i][3] {
            out.px[i] = [ink, ink, ink, a];
        }
    }
    Some((out, left))
}

/// Quadro do atlas no tamanho lógico (com as margens `frameX`/`frameY` do Sparrow).
fn logical_frame(sheet: &Rgba, f: &SparrowFrame) -> Option<Rgba> {
    let size = f.logical_size();
    if f.rotated || !(1.0..=MAX_SIDE as f32).contains(&size.x) || !(1.0..=MAX_SIDE as f32).contains(&size.y) {
        return None;
    }
    let mut out = Rgba::new(size.x as usize, size.y as usize);
    for y in 0..(f.height as i32).min(MAX_SIDE as i32) {
        for x in 0..(f.width as i32).min(MAX_SIDE as i32) {
            out.put(x - f.frame_x as i32, y - f.frame_y as i32, sheet.at(f.x as i32 + x, f.y as i32 + y));
        }
    }
    Some(out)
}

/// Recortes diferentes de uma animação e a ordem em que ela os usa (o atlas repete o mesmo recorte em vários quadros).
fn distinct_frames<'a>(atlas: &'a SparrowAtlas, prefix: &str) -> (Vec<&'a SparrowFrame>, Vec<usize>) {
    let mut sources: Vec<&SparrowFrame> = Vec::new();
    let mut order = Vec::new();
    for f in atlas.frames_with_prefix(prefix).into_iter().filter_map(|i| atlas.frame_clamped(i)) {
        let at = sources.iter().position(|s| (s.x, s.y) == (f.x, f.y)).unwrap_or_else(|| {
            sources.push(f);
            sources.len() - 1
        });
        order.push(at);
    }
    (sources, order)
}

/// Quadros prontos de uma animação, todos do mesmo tamanho, e a ordem deles.
fn build_anim(sheet: &Rgba, atlas: &SparrowAtlas, prefix: &str, selected: bool) -> Option<(Vec<Rgba>, Vec<usize>)> {
    let (sources, order) = distinct_frames(atlas, prefix);
    let mut left = None;
    let mut frames = Vec::new();
    for f in sources {
        let (img, used) = compose(&logical_frame(sheet, f)?, selected, left)?;
        left = Some(used);
        frames.push(img);
    }
    // Corta as folgas laterais comuns, para o botão ficar centrado pelo desenho.
    let cols = |img: &Rgba| {
        let xs = || img.px.iter().enumerate().filter(|(_, p)| p[3] > 0).map(|(i, _)| i % img.w);
        xs().min().zip(xs().max())
    };
    let x0 = frames.iter().filter_map(cols).map(|c| c.0).min()?;
    let x1 = frames.iter().filter_map(cols).map(|c| c.1).max()?;
    let cut = frames
        .iter()
        .map(|img| {
            let mut out = Rgba::new(x1 - x0 + 1, img.h);
            for y in 0..out.h {
                for x in 0..out.w {
                    out.put(x as i32, y as i32, img.at((x + x0) as i32, y as i32));
                }
            }
            out
        })
        .collect();
    Some((cut, order))
}

/// Folha + atlas do botão: animações `mods idle` e `mods selected`.
pub fn build(sheet: &Rgba, atlas: &SparrowAtlas) -> Option<(Rgba, SparrowAtlas)> {
    let mut frames: Vec<Rgba> = Vec::new();
    let mut entries: Vec<(String, usize)> = Vec::new();
    for (name, prefix, selected) in [("mods idle", "storymode idle", false), ("mods selected", "storymode selected", true)] {
        let (imgs, order) = build_anim(sheet, atlas, prefix, selected)?;
        entries.extend(order.iter().enumerate().map(|(n, at)| (format!("{name}{n:04}"), frames.len() + at)));
        frames.extend(imgs);
    }
    pack(&frames, entries)
}

/// Junta os quadros numa folha. `entries` = nome do quadro e índice em `frames`.
fn pack(frames: &[Rgba], entries: Vec<(String, usize)>) -> Option<(Rgba, SparrowAtlas)> {
    // Um pixel vazio entre os quadros: o filtro linear não puxa o vizinho.
    let mut out = Rgba::new(frames.iter().map(|f| f.w).max()?, frames.iter().map(|f| f.h + 1).sum());
    let mut tops = Vec::new();
    let mut top = 0;
    for f in frames {
        tops.push(top);
        for (i, &c) in f.px.iter().enumerate() {
            out.put((i % f.w) as i32, (top + i / f.w) as i32, c);
        }
        top += f.h + 1;
    }
    let mut made = SparrowAtlas::default();
    for (name, at) in entries {
        let (f, y) = (frames.get(at)?, *tops.get(at)?);
        let (w, h) = (f.w as f32, f.h as f32);
        made.frames.push(SparrowFrame {
            name,
            x: 0.0,
            y: y as f32,
            width: w,
            height: h,
            frame_x: 0.0,
            frame_y: 0.0,
            frame_width: w,
            frame_height: h,
            rotated: false,
        });
    }
    Some((out, made))
}

// ---------------------------------------------------------------- "ONLINE"

/// Miolo de uma letra: cobertura (0 a 1) de cada pixel, no tamanho exato dela.
#[derive(Clone)]
struct Glyph {
    w: usize,
    h: usize,
    cover: Vec<f32>,
}

impl Glyph {
    /// `letters` = manchas que formam a letra (o I tem duas).
    fn cut(img: &Rgba, selected: bool, owner: &[u8], letters: &[u8]) -> Option<Self> {
        let mine = |x: i32, y: i32| index(img.w, img.h, x, y).is_some_and(|i| letters.contains(&owner[i]));
        let inside = || (0..owner.len()).filter(|i| letters.contains(&owner[*i]));
        let (x0, x1) = (inside().map(|i| i % img.w).min()? as i32 - 1, inside().map(|i| i % img.w).max()? as i32 + 1);
        let (y0, y1) = (inside().map(|i| i / img.w).min()? as i32 - 1, inside().map(|i| i / img.w).max()? as i32 + 1);
        let (w, h) = ((x1 - x0 + 1) as usize, (y1 - y0 + 1) as usize);
        let mut cover = Vec::with_capacity(w * h);
        for y in y0..=y1 {
            for x in x0..=x1 {
                // A borda serrilhada fica logo fora do miolo.
                let near = (-1..=1).any(|dy| (-1..=1).any(|dx| mine(x + dx, y + dy)));
                let c = img.at(x, y);
                let lum = (f32::from(c[0]) + f32::from(c[1]) + f32::from(c[2])) / 765.0;
                let ink = if selected { lum } else { 1.0 - lum };
                cover.push(if near { ink * f32::from(c[3]) / 255.0 } else { 0.0 });
            }
        }
        Some(Self { w, h, cover })
    }

    fn at(&self, x: i32, y: i32) -> f32 {
        index(self.w, self.h, x, y).map_or(0.0, |i| self.cover[i])
    }

    /// Grossura do traço vertical da esquerda, na meia altura.
    fn stem(&self) -> f32 {
        let y = self.h as i32 / 2;
        (0..self.w as i32).map(|x| self.at(x, y)).skip_while(|c| *c < 0.5).take_while(|c| *c >= 0.5).sum()
    }

    /// Um K de `h` pixels de altura e traço de `t`, com as pontas arredondadas e um pouco torto, como o resto do desenho.
    fn k(h: usize, t: f32) -> Self {
        let hf = h as f32 - 2.0;
        let r = t / 2.0;
        let w = (hf * 0.78 + t).ceil() as usize + 2;
        let (top, low, right) = (1.0 + r, 1.0 + hf - r, w as f32 - 1.0 - r);
        let lines = [
            [[1.0 + r + hf * 0.02, top], [1.0 + r, low]],
            [[right - hf * 0.03, top + hf * 0.03], [1.0 + r + hf * 0.05, 1.0 + hf * 0.58]],
            [[1.0 + r + hf * 0.24, 1.0 + hf * 0.46], [right, low]],
        ];
        let far = |p: [f32; 2], [a, b]: [[f32; 2]; 2]| {
            let (d, q) = ([b[0] - a[0], b[1] - a[1]], [p[0] - a[0], p[1] - a[1]]);
            let u = ((q[0] * d[0] + q[1] * d[1]) / (d[0] * d[0] + d[1] * d[1]).max(1e-3)).clamp(0.0, 1.0);
            (q[0] - d[0] * u).hypot(q[1] - d[1] * u)
        };
        let dot = |i: usize| {
            let p = [(i % w) as f32 + 0.5, (i / w) as f32 + 0.5];
            let d = lines.iter().map(|l| far(p, *l)).fold(f32::MAX, f32::min);
            (r + 0.5 - d).clamp(0.0, 1.0)
        };
        Self { w, h, cover: (0..w * h).map(dot).collect() }
    }

    /// Reamostragem bilinear.
    fn scaled(&self, k: f32) -> Self {
        let (w, h) = ((self.w as f32 * k).round().max(1.0) as usize, (self.h as f32 * k).round().max(1.0) as usize);
        let mut cover = Vec::with_capacity(w * h);
        for y in 0..h {
            for x in 0..w {
                let (sx, sy) = ((x as f32 + 0.5) / k - 0.5, (y as f32 + 0.5) / k - 0.5);
                let (fx, fy) = (sx - sx.floor(), sy - sy.floor());
                let (ix, iy) = (sx.floor() as i32, sy.floor() as i32);
                let row = |y| self.at(ix, y) * (1.0 - fx) + self.at(ix + 1, y) * fx;
                cover.push(row(iy) * (1.0 - fy) + row(iy + 1) * fy);
            }
        }
        Self { w, h, cover }
    }
}

/// Manchas de "OPTIONS" (o pingo do I conta) e de "FREEPLAY" selecionado; parado, o P encosta no L.
const OPTIONS_BLOBS: usize = 8;
const FREEPLAY_BLOBS: usize = 8;
const FREEPLAY_IDLE_BLOBS: usize = 7;

/// Põe as letras lado a lado na mesma linha de base e refaz o contorno em volta delas.
fn compose_word(word: &[&Glyph], gap: usize, outline: f32, selected: bool) -> Option<Rgba> {
    /// Quanto cada letra sobe, em parte da altura dela: a linha dos botões oficiais também não é reta.
    const LIFT: [f32; 4] = [0.0, 0.05, 0.01, 0.04];
    let tall = word.iter().map(|g| g.h).max()?;
    let pad = outline.ceil() as usize + 2;
    let mut out = Rgba::new(word.iter().map(|g| g.w + gap).sum::<usize>() - gap + 2 * pad, tall + 2 * pad);
    let mut cover = vec![0.0f32; out.px.len()];
    let mut left = pad;
    for (i, g) in word.iter().enumerate() {
        let lift = (LIFT[i % LIFT.len()] * g.h as f32) as usize;
        let top = pad + (tall - g.h).saturating_sub(lift);
        for (j, c) in g.cover.iter().enumerate() {
            let k = (top + j / g.w) * out.w + left + j % g.w;
            cover[k] = cover[k].max(*c);
        }
        left += g.w + gap;
    }
    let owner: Vec<u8> = cover.iter().map(|c| if *c > 0.5 { 0 } else { NONE }).collect();
    let (ink, fill) = if selected { (0.0, 255.0) } else { (255.0, 0.0) };
    for ((px, c), (_, d)) in out.px.iter_mut().zip(&cover).zip(nearest(out.w, out.h, &owner)) {
        let v = (ink + (fill - ink) * c) as u8;
        *px = [v, v, v, ((outline + 0.5 - d).clamp(0.0, 1.0) * 255.0) as u8];
    }
    Some(out)
}

type Sheet = (Rgba, SparrowAtlas);

/// Quadros de uma animação do botão "ONLINE".
fn online_anim(options: &Sheet, freeplay: &Sheet, selected: bool) -> Option<(Vec<Rgba>, Vec<usize>)> {
    let anim = |s| if selected { format!("{s} selected") } else { format!("{s} idle") };
    let (opts, order) = distinct_frames(&options.1, &anim("options"));
    let (frees, _) = distinct_frames(&freeplay.1, &anim("freeplay"));
    let (loose, _) = distinct_frames(&freeplay.1, "freeplay selected");
    if opts.is_empty() || frees.is_empty() || loose.is_empty() {
        return None;
    }
    let mut frames = Vec::new();
    for (i, f) in opts.iter().enumerate() {
        let img = logical_frame(&options.0, f)?;
        let owner = label_letters(&img, selected, OPTIONS_BLOBS)?;
        let cut = |l: &[u8]| Glyph::cut(&img, selected, &owner, l);
        // O P T I(haste e pingo) O N S
        let (o, i_, n) = (cut(&[0])?, cut(&[3, 4])?, cut(&[6])?);
        let img_f = logical_frame(&freeplay.0, frees[i % frees.len()])?;
        let count = if selected { FREEPLAY_BLOBS } else { FREEPLAY_IDLE_BLOBS };
        // F R E E P L A Y
        let e = Glyph::cut(&img_f, selected, &label_letters(&img_f, selected, count)?, &[2])?;
        let img_l = logical_frame(&freeplay.0, loose[i % loose.len()])?;
        let owner_l = label_letters(&img_l, true, FREEPLAY_BLOBS)?;
        let l = Glyph::cut(&img_l, true, &owner_l, &[5])?;
        // O L do desenho é baixinho: fica com 85% da altura do N.
        let l = l.scaled(n.h as f32 * 0.85 / l.h as f32);
        let outline = outline_width(&img, &nearest(img.w, img.h, &owner))?;
        frames.push(compose_word(&[&o, &n, &l, &i_, &n, &e], 3, outline, selected)?);
    }
    Some((same_size(&frames)?, order))
}

/// Mesmo tamanho em todos os quadros, para o tremido não virar deslize.
fn same_size(frames: &[Rgba]) -> Option<Vec<Rgba>> {
    let (w, h) = (frames.iter().map(|f| f.w).max()?, frames.iter().map(|f| f.h).max()?);
    let same = frames.iter().map(|f| {
        let mut out = Rgba::new(w, h);
        for (i, &c) in f.px.iter().enumerate() {
            out.put((i % f.w + (w - f.w) / 2) as i32, (i / f.w + (h - f.h) / 2) as i32, c);
        }
        out
    });
    Some(same.collect())
}

/// Quadros de uma animação do botão "SKINS".
fn skins_anim(options: &Sheet, selected: bool) -> Option<(Vec<Rgba>, Vec<usize>)> {
    let (opts, order) = distinct_frames(&options.1, if selected { "options selected" } else { "options idle" });
    let mut frames = Vec::new();
    for f in opts {
        let img = logical_frame(&options.0, f)?;
        let owner = label_letters(&img, selected, OPTIONS_BLOBS)?;
        let cut = |l: &[u8]| Glyph::cut(&img, selected, &owner, l);
        // O P T I(haste e pingo) O N S
        let (i_, n, s) = (cut(&[3, 4])?, cut(&[6])?, cut(&[7])?);
        let k = Glyph::k(n.h, n.stem().clamp(4.0, n.h as f32 * 0.4));
        let outline = outline_width(&img, &nearest(img.w, img.h, &owner))?;
        frames.push(compose_word(&[&s, &k, &i_, &n, &s], 3, outline, selected)?);
    }
    Some((same_size(&frames)?, order))
}

/// Folha + atlas do botão: animações `skins idle` e `skins selected`.
fn build_skins(options: &Sheet) -> Option<(Rgba, SparrowAtlas)> {
    let mut frames: Vec<Rgba> = Vec::new();
    let mut entries: Vec<(String, usize)> = Vec::new();
    for (name, selected) in [("skins idle", false), ("skins selected", true)] {
        let (imgs, order) = skins_anim(options, selected)?;
        entries.extend(order.iter().enumerate().map(|(n, at)| (format!("{name}{n:04}"), frames.len() + at)));
        frames.extend(imgs);
    }
    pack(&frames, entries)
}

/// Folha + atlas do botão: animações `online idle` e `online selected`.
fn build_online(options: &Sheet, freeplay: &Sheet) -> Option<(Rgba, SparrowAtlas)> {
    let mut frames: Vec<Rgba> = Vec::new();
    let mut entries: Vec<(String, usize)> = Vec::new();
    for (name, selected) in [("online idle", false), ("online selected", true)] {
        let (imgs, order) = online_anim(options, freeplay, selected)?;
        entries.extend(order.iter().enumerate().map(|(n, at)| (format!("{name}{n:04}"), frames.len() + at)));
        frames.extend(imgs);
    }
    pack(&frames, entries)
}

/// Lê um PNG na CPU. `None` (com log) se não abrir.
pub fn read_png(path: &Path) -> Option<Rgba> {
    let log = |e: String| eprintln!("[menu] {}: {e}", path.display());
    let bytes = std::fs::read(path).map_err(|e| log(e.to_string())).ok()?;
    let img = macroquad::texture::Image::from_file_with_format(&bytes, None).map_err(|e| log(e.to_string())).ok()?;
    let px: Vec<[u8; 4]> = img.bytes.chunks_exact(4).map(|c| [c[0], c[1], c[2], c[3]]).collect();
    let (w, h) = (usize::from(img.width), usize::from(img.height));
    (px.len() == w * h && w > 0 && h > 0).then_some(Rgba { w, h, px })
}

/// Monta e sobe o botão a partir do `png` + `xml` de `mainmenu/storymode`.
pub fn load(store: &mut dyn TextureStore, png: &Path, xml: &Path) -> Option<Sprite2D> {
    let atlas = SparrowAtlas::from_file(xml).ok()?;
    upload(store, build(&read_png(png)?, &atlas)?)
}

/// Monta e sobe o botão "ONLINE" a partir do `png` + `xml` de `mainmenu/options` e de `mainmenu/freeplay`.
pub fn load_online(store: &mut dyn TextureStore, options: &(PathBuf, PathBuf), freeplay: &(PathBuf, PathBuf)) -> Option<Sprite2D> {
    let read = |(png, xml): &(PathBuf, PathBuf)| Some((read_png(png)?, SparrowAtlas::from_file(xml).ok()?));
    upload(store, build_online(&read(options)?, &read(freeplay)?)?)
}

/// Monta e sobe o botão "SKINS" a partir do `png` + `xml` de `mainmenu/options`.
pub fn load_skins(store: &mut dyn TextureStore, png: &Path, xml: &Path) -> Option<Sprite2D> {
    let atlas = SparrowAtlas::from_file(xml).ok()?;
    upload(store, build_skins(&(read_png(png)?, atlas))?)
}

fn upload(store: &mut dyn TextureStore, (sheet, atlas): (Rgba, SparrowAtlas)) -> Option<Sprite2D> {
    let bytes: Vec<u8> = sheet.px.iter().flatten().copied().collect();
    let tex = store
        .upload_rgba(sheet.w as u32, sheet.h as u32, &bytes, Filter::Linear)
        .map_err(|e| eprintln!("[menu] botão do menu principal: {e}"))
        .ok()?;
    Some(Sprite2D::new(atlas, tex))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Nove "letras" (blocos 20×40, a cada 24 px) com contorno de 5 px.
    fn sheet(selected: bool, letters: i32) -> Rgba {
        let (ink, fill) = if selected { ([0, 0, 0, 255], [255; 4]) } else { ([255; 4], [0, 0, 0, 255]) };
        let mut img = Rgba::new(240, 60);
        for grow in [5, 0] {
            for l in 0..letters {
                for y in 10 - grow..50 + grow {
                    for x in 10 + l * 24 - grow..30 + l * 24 + grow {
                        img.put(x, y, if grow > 0 { ink } else { fill });
                    }
                }
            }
        }
        img
    }

    #[test]
    fn composes_four_letters_with_the_original_gap_and_outline() {
        for selected in [false, true] {
            let (out, _) = compose(&sheet(selected, 9), selected, None).expect("MODS");
            // Linha do meio: 4 miolos de 20 px separados por 4 px de contorno.
            let fills: Vec<i32> = (0..out.w as i32).filter(|x| is_fill(out.at(*x, 30), selected)).collect();
            assert_eq!(fills.len(), 80, "{selected}");
            assert_eq!(fills.last().zip(fills.first()).map(|(b, a)| b - a + 1), Some(4 * 20 + 3 * 4));
            // Contorno fechado também à direita do S (no original ali vinha o T).
            let right = fills.last().copied().unwrap_or_default();
            assert!((1..=4).all(|d| out.at(right + d, 30)[3] == 255), "{selected}");
            assert_eq!(out.at(right + 12, 30)[3], 0);
        }
    }

    #[test]
    fn a_word_keeps_its_letters_inside_one_closed_outline() {
        let g = Glyph { w: 10, h: 20, cover: vec![1.0; 200] };
        let small = g.scaled(0.5);
        assert_eq!((small.w, small.h), (5, 10));
        let img = compose_word(&[&g, &small, &g], 3, 4.0, true).expect("palavra");
        let mid = pixel_row(&img, img.h as i32 - 9);
        assert_eq!(mid.iter().filter(|c| c[0] == 255 && c[3] == 255).count(), 25);
        // Entre as letras só há contorno, nunca fundo; nas pontas ele acaba dentro da imagem.
        let solid: Vec<usize> = (0..img.w).filter(|x| mid[*x][3] == 255).collect();
        assert_eq!(solid.last().zip(solid.first()).map(|(b, a)| b - a + 1), Some(solid.len()));
        assert!(mid[0][3] == 0 && mid[img.w - 1][3] == 0);
    }

    fn pixel_row(img: &Rgba, y: i32) -> Vec<[u8; 4]> {
        (0..img.w as i32).map(|x| img.at(x, y)).collect()
    }

    #[test]
    fn unexpected_drawings_are_refused() {
        assert!(compose(&sheet(false, 7), false, None).is_none());
        assert!(compose(&Rgba::new(0, 0), false, None).is_none());
        assert!(compose(&Rgba::new(50, 50), true, None).is_none());
        assert!(build(&Rgba::new(8, 8), &SparrowAtlas::default()).is_none());
        let empty = || (Rgba::new(8, 8), SparrowAtlas::default());
        assert!(build_online(&empty(), &empty()).is_none());
        assert!(build_skins(&empty()).is_none());
    }

    #[test]
    fn the_drawn_k_has_a_stem_and_two_arms() {
        let k = Glyph::k(60, 14.0);
        let runs = |y: i32| (0..k.w as i32).filter(|x| k.at(*x, y) >= 0.5 && k.at(x - 1, y) < 0.5).count();
        assert_eq!([runs(8), runs(30), runs(52)], [2, 1, 2]);
        assert!(k.h == 60 && k.cover.iter().all(|c| (0.0..=1.0).contains(c)));
    }
}
