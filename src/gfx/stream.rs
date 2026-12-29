//! Folhas grandes que entram e saem da placa conforme a música, sem perder resolução.
//!
//! Uma música que troca de cenário e de elenco a cada ato pode somar mais imagens do que cabem na placa. A cena diz, na carga,
//! em que trechos cada folha aparece ([`Span`]); o [`Residency`] mantém na placa só as do trecho atual e as que vêm logo a
//! seguir. O [`Tex`] de cada folha é o mesmo do começo ao fim: quem desenha não sabe se ela está lá.
//!
//! A imagem é decodificada em outra thread e sobe em faixas, para nenhum quadro carregar uma folha inteira. Se a placa recusar
//! a memória, a folha fica transparente, sai um `WARN` e ela é pedida de novo depois.

use super::{Filter, GfxError, Tex, TexId, TextureStore};
use macroquad::texture::Image;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};

/// Um trecho da música, em ms: `[de, até)`.
pub type Span = (f64, f64);

/// Abaixo disto a imagem vai para a placa na carga e fica até o fim.
pub const SMALL_BYTES: u64 = 4 << 20;
/// A cena que passa disto usa o vai e vem em qualquer placa.
pub const HEAVY_BYTES: u64 = 700 << 20;
/// A partir daqui ele é tentado, e só fica se a agenda poupar bastante ([`WORTH`]).
pub const TRY_BYTES: u64 = 350 << 20;
/// Parte do peso da cena que a agenda tem de poupar para valer a pena.
const WORTH: f64 = 0.25;

/// O que o gatilho decidiu para uma cena.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Choice {
    /// Tudo na placa do começo ao fim.
    #[default]
    Whole,
    /// Vai por partes se a agenda poupar.
    Try,
    /// Não cabe com folga: vai por partes.
    Must,
}

/// Quanto uma cena pode ocupar inteira: três quartos do que sobra, sem passar de [`HEAVY_BYTES`]. `card`: o que o sistema diz da
/// placa. O que a sessão já tem nela (menus, HUD) está em `l.used`.
pub fn room(l: Option<&Ledger>, card: Option<super::vram::Card>) -> u64 {
    let used = l.map_or(0, |l| l.used);
    let asked = l.and_then(|l| l.limit).map(|t| t.saturating_sub(used));
    let free = card.map(|c| super::vram::free_for(c, used));
    [asked, free].into_iter().flatten().map(|b| b / 4 * 3).fold(HEAVY_BYTES, u64::min)
}

/// A placa, pela última resposta do sistema, e já pergunta de novo para a cena seguinte. Com um teto pedido à mão, ele manda.
pub fn card() -> Option<super::vram::Card> {
    if std::env::var_os("MOONLUA_VRAM_MB").is_some() {
        return None;
    }
    super::vram::refresh();
    super::vram::last()
}

/// Uma cena de `weight` bytes com `room` para ela.
pub fn choose(weight: u64, room: u64) -> Choice {
    if weight > room {
        Choice::Must
    } else if weight >= TRY_BYTES {
        Choice::Try
    } else {
        Choice::Whole
    }
}
/// Antecedência mínima, em ms.
const LEAD_MS: f64 = 5000.0;
/// Quanto a decodificação anda por ms, numa máquina modesta: as folhas de um ato grande começam mais cedo.
const BYTES_PER_MS: f64 = 90_000.0;
const MAX_LEAD_MS: f64 = 20_000.0;
/// Folhas cujo trecho começa a menos disto umas das outras disputam a mesma antecedência.
const SAME_ACT_MS: f64 = 4000.0;
/// Quanto uma folha fica depois de sair de cena (a troca seguinte pode trazê-la de volta).
const TAIL_MS: f64 = 1500.0;
/// O que sobe por quadro.
const FRAME_BYTES: usize = 12 << 20;
/// O que sobe por quadro quando a folha já devia estar em cena.
const LATE_BYTES: usize = 48 << 20;
/// O começo de uma música: a contagem e o primeiro instante.
pub const START: [f64; 2] = [-2000.0, 0.0];
/// O instante em que a tela de derrota está aberta: não é um tempo da música.
pub const OVER: f64 = -1e300;
/// Espera depois de a placa recusar memória.
const RETRY_MS: f64 = 1000.0;
/// Decodificadas ou a caminho, fora da placa.
const MAX_IN_RAM: u64 = 512 << 20;

/// Memória das texturas de um backend, em bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Ledger {
    pub used: u64,
    pub peak: u64,
    /// Teto pedido com `MOONLUA_VRAM_MB`, para provar numa placa grande o que acontece numa pequena.
    pub limit: Option<u64>,
}

impl Ledger {
    pub fn from_env() -> Self {
        let mb = std::env::var("MOONLUA_VRAM_MB").ok().and_then(|v| v.trim().parse::<u64>().ok()).filter(|n| *n > 0);
        Self { limit: mb.map(|n| n << 20), ..Self::default() }
    }

    pub fn fits(&self, bytes: u64) -> bool {
        self.limit.is_none_or(|l| self.used + bytes <= l)
    }

    pub fn add(&mut self, bytes: u64) {
        self.used += bytes;
        self.peak = self.peak.max(self.used);
    }

    pub fn sub(&mut self, bytes: u64) {
        self.used = self.used.saturating_sub(bytes);
    }

    /// O pico passa a contar daqui.
    pub fn restart_peak(&mut self) {
        self.peak = self.used;
    }
}

/// `MOONLUA_GPU_DEBUG=1` (ou `MOONLUA_NET_DEBUG`, que já liga os registros de depuração): memória de textura por cena.
pub fn debug_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        ["MOONLUA_GPU_DEBUG", crate::mod_download::diag::ENV].iter().any(|v| std::env::var(v).is_ok_and(|v| !v.is_empty() && v != "0"))
    })
}

pub fn mb(bytes: u64) -> f64 {
    bytes as f64 / f64::from(1 << 20)
}

fn size_of(t: Tex) -> u64 {
    t.w as u64 * t.h as u64 * 4
}

enum State {
    Out,
    Decoding,
    /// Imagem pronta e quantas linhas já subiram.
    Filling(Image, u32),
    In,
    /// Não abre: não se pede de novo.
    Broken,
}

struct Item {
    tex: Tex,
    path: PathBuf,
    spans: Vec<Span>,
    /// É da tela de derrota: só vem quando o jogador morre.
    over: bool,
    /// Quantas camadas ou personagens usam a mesma folha.
    uses: u32,
    /// Com quanta antecedência começa a vir.
    lead_ms: f64,
    state: State,
    /// A placa recusou: nova tentativa só depois deste tempo do relógio de quem chama.
    wait_until: f64,
    refused: bool,
    late: bool,
}

impl Item {
    fn bytes(&self) -> u64 {
        size_of(self.tex)
    }

    fn shown(&self, at: f64) -> bool {
        if at == OVER { self.over } else { self.spans.iter().any(|s| s.0 <= at && at < s.1) }
    }

    fn wanted(&self, at: f64) -> bool {
        if at == OVER { self.over } else { self.spans.iter().any(|s| s.0 - self.lead_ms <= at && at < s.1 + TAIL_MS) }
    }

    /// Quanto falta para ela aparecer. Fora de cena por muito tempo = infinito.
    fn due(&self, at: f64) -> f64 {
        if at == OVER {
            return if self.over { 0.0 } else { f64::INFINITY };
        }
        self.spans.iter().filter(|s| at < s.1).map(|s| (s.0 - at).max(0.0)).fold(f64::INFINITY, f64::min)
    }
}

type Decoded = (PathBuf, Result<Image, String>);

/// Thread que decodifica, uma folha por vez, na ordem dos pedidos.
struct Decoder {
    ask: Sender<PathBuf>,
    done: Receiver<Decoded>,
}

impl Decoder {
    fn start() -> Option<Self> {
        let (ask, asked) = channel::<PathBuf>();
        let (send, done) = channel();
        std::thread::Builder::new()
            .name("folhas".into())
            .spawn(move || {
                while let Ok(p) = asked.recv() {
                    let img = crate::preload::decode_file(&p);
                    if send.send((p, img)).is_err() {
                        break;
                    }
                }
            })
            .ok()?;
        Some(Self { ask, done })
    }
}

/// Junta os trechos que se tocam. Os vazios saem.
pub fn merge(mut spans: Vec<Span>) -> Vec<Span> {
    spans.retain(|s| s.1 > s.0);
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out: Vec<Span> = Vec::with_capacity(spans.len());
    for s in spans {
        match out.last_mut() {
            Some(l) if s.0 <= l.1 => l.1 = l.1.max(s.1),
            _ => out.push(s),
        }
    }
    out
}

/// Onde os dois valem.
pub fn intersect(a: &[Span], b: &[Span]) -> Vec<Span> {
    merge(a.iter().flat_map(|x| b.iter().map(move |y| (x.0.max(y.0), x.1.min(y.1)))).collect())
}

/// As folhas grandes de uma cena.
#[derive(Default)]
pub struct Residency {
    items: Vec<Item>,
    /// Duas: enquanto uma abre uma folha de 8192x8192, a outra segue.
    decoders: Vec<Decoder>,
    next: usize,
    /// Trecho anterior, para o registro.
    noted_mb: u64,
}

impl Residency {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Bytes de todas as folhas, na placa ou não.
    pub fn total(&self) -> u64 {
        self.items.iter().map(Item::bytes).sum()
    }

    /// O que está na placa. Uma folha recusada espera na memória do computador e não conta.
    pub fn resident(&self) -> u64 {
        self.items.iter().filter(|i| matches!(i.state, State::In | State::Filling(_, 1..))).map(Item::bytes).sum()
    }

    pub fn is_ready(&self, id: TexId) -> bool {
        self.items.iter().find(|i| i.tex.id == id).is_none_or(|i| matches!(i.state, State::In))
    }

    /// Nada do que aparece em `at` está faltando.
    pub fn is_done(&self, at: f64) -> bool {
        !self.items.iter().any(|i| i.shown(at) && !matches!(i.state, State::In | State::Broken))
    }

    /// O maior tanto que estas folhas ocupam ao mesmo tempo, pela agenda.
    pub fn planned_peak(&self) -> u64 {
        let edges = self.items.iter().flat_map(|i| i.spans.iter().map(|s| (s.0 - i.lead_ms).max(0.0)));
        edges.map(|t| self.items.iter().filter(|i| i.wanted(t)).map(Item::bytes).sum()).max().unwrap_or(0)
    }

    /// A agenda poupa o bastante de uma cena de `weight` bytes?
    pub fn is_worth(&self, weight: u64) -> bool {
        let scene: u64 = self.items.iter().filter(|i| !i.spans.is_empty() || !i.over).map(Item::bytes).sum();
        scene.saturating_sub(self.planned_peak()) as f64 >= weight as f64 * WORTH
    }

    /// Todas as folhas ficam na placa a música inteira.
    fn pin(&mut self) {
        self.items.iter_mut().filter(|i| !i.spans.is_empty() || !i.over).for_each(|i| i.spans = vec![crate::cast_plan::ALWAYS]);
    }

    /// Fecha a agenda: a antecedência de cada folha conta com as que têm de vir junto dela.
    fn plan(&mut self) {
        let starts: Vec<(f64, u64)> = self.items.iter().flat_map(|i| i.spans.iter().map(|s| (s.0, i.bytes()))).collect();
        for i in &mut self.items {
            i.spans = merge(std::mem::take(&mut i.spans));
            let load = |at: f64| starts.iter().filter(|s| (s.0 - at).abs() < SAME_ACT_MS).map(|s| s.1).sum::<u64>() as f64;
            let most = i.spans.iter().map(|s| load(s.0)).fold(0.0, f64::max);
            i.lead_ms = (LEAD_MS + most / BYTES_PER_MS).min(MAX_LEAD_MS);
        }
    }

    /// Põe na placa tudo o que aparece em `at`, esperando, e tira o resto: o fim da carga e o reinício da música.
    pub fn settle(&mut self, store: &mut dyn TextureStore, at: &[f64]) {
        self.collect();
        for i in self.items.iter_mut().filter(|i| !at.iter().any(|t| i.shown(*t)) && !matches!(i.state, State::Out | State::Broken | State::Decoding)) {
            store.evict(i.tex.id);
            i.state = State::Out;
        }
        for i in self.items.iter_mut().filter(|i| at.iter().any(|t| i.shown(*t))) {
            let (img, from) = match std::mem::replace(&mut i.state, State::Out) {
                s @ (State::In | State::Broken) => {
                    i.state = s;
                    continue;
                }
                State::Filling(img, row) => (Ok(img), row),
                State::Out | State::Decoding => (crate::preload::image(&i.path), 0),
            };
            match img {
                Ok(img) => {
                    i.refused = fill(store, i.tex, &img, from, usize::MAX) != Some(u32::from(img.height));
                    if !i.refused {
                        i.state = State::In;
                    }
                }
                Err(e) => broken(i, &e),
            }
        }
    }

    /// O que as threads acabaram.
    fn collect(&mut self) {
        for d in &self.decoders {
            while let Ok((path, img)) = d.done.try_recv() {
                let Some(i) = self.items.iter_mut().find(|i| i.path == path && matches!(i.state, State::Decoding)) else { continue };
                match img {
                    Ok(img) => i.state = State::Filling(img, 0),
                    Err(e) => broken(i, &e),
                }
            }
        }
    }

    /// Um quadro. `moments`: os instantes da música que importam agora (o atual e, no Game Over, também o do reinício).
    /// `clock`: relógio que não volta, em ms.
    pub fn step(&mut self, store: &mut dyn TextureStore, moments: &[f64], clock: f64) {
        if self.items.is_empty() {
            return;
        }
        self.collect();
        // Primeiro sai o que não serve, para o que entra caber.
        for i in &mut self.items {
            if !moments.iter().any(|t| i.wanted(*t)) && matches!(i.state, State::In | State::Filling(..)) {
                store.evict(i.tex.id);
                i.state = State::Out;
                i.late = false;
            }
        }
        let due = |i: &Item| moments.iter().map(|t| i.due(*t)).fold(f64::INFINITY, f64::min);
        // Uma folha por quadro, a que falta há mais tempo.
        let now = moments.first().copied().unwrap_or(0.0);
        let first = self.items.iter().enumerate().filter(|(_, i)| matches!(i.state, State::Filling(..)) && i.wait_until <= clock).min_by(|a, b| due(a.1).total_cmp(&due(b.1))).map(|x| x.0);
        if let Some(i) = first.and_then(|k| self.items.get_mut(k)) {
            let budget = if i.shown(now) { LATE_BYTES } else { FRAME_BYTES };
            if let State::Filling(img, row) = &mut i.state {
                match fill(store, i.tex, img, *row, budget) {
                    Some(r) if r == u32::from(img.height) => (i.state, i.refused) = (State::In, false),
                    Some(r) => *row = r,
                    None => (*row, i.wait_until, i.refused) = (0, clock + RETRY_MS, true),
                }
            }
        }
        self.ask(moments);
        for i in self.items.iter_mut().filter(|i| !i.late && !matches!(i.state, State::In | State::Broken) && i.shown(now)) {
            i.late = true;
            if debug_on() {
                let why = if i.refused { "não coube na placa: fora da cena, com nova tentativa a cada segundo; passou de" } else { "chegou atrasada: em cena desde antes de" };
                eprintln!("[vram] WARN {} {why} {:.1} s", i.path.display(), now / 1000.0);
            }
        }
        if debug_on() {
            let (n, mbs) = (self.items.iter().filter(|i| matches!(i.state, State::In)).count(), mb(self.resident()) as u64);
            if mbs.abs_diff(self.noted_mb) >= 128 {
                self.noted_mb = mbs;
                eprintln!("[vram] {:.1} s: {n} de {} folha(s) grandes na placa, {mbs} MB", now / 1000.0, self.items.len());
            }
        }
    }

    /// Pede às threads as próximas folhas, sem encher a memória do computador.
    fn ask(&mut self, moments: &[f64]) {
        loop {
            let held: u64 = self.items.iter().filter(|i| matches!(i.state, State::Decoding | State::Filling(..))).map(Item::bytes).sum();
            let due = |i: &Item| moments.iter().map(|t| i.due(*t)).fold(f64::INFINITY, f64::min);
            let next = self.items.iter_mut().filter(|i| matches!(i.state, State::Out) && moments.iter().any(|t| i.wanted(*t))).min_by(|a, b| due(a).total_cmp(&due(b)));
            let Some(i) = next.filter(|i| held == 0 || held + i.bytes() <= MAX_IN_RAM) else { return };
            if self.decoders.is_empty() {
                self.decoders.extend((0..2).filter_map(|_| Decoder::start()));
            }
            self.next += 1;
            let n = self.decoders.len().max(1);
            match self.decoders.get(self.next % n).filter(|d| d.ask.send(i.path.clone()).is_ok()) {
                Some(_) => i.state = State::Decoding,
                // Sem thread: abre aqui mesmo.
                None => match crate::preload::decode_file(&i.path) {
                    Ok(img) => i.state = State::Filling(img, 0),
                    Err(e) => broken(i, &e),
                },
            }
        }
    }

    /// Esquece tudo (as texturas são devolvidas por quem as tem).
    pub fn clear(&mut self) {
        self.items.clear();
        self.decoders.clear();
    }
}

fn broken(i: &mut Item, why: &str) {
    crate::song::warn_once(format!("[vram] WARN {}: {why}; fica transparente", i.path.display()));
    i.state = State::Broken;
}

/// Sobe até `budget` bytes a partir da linha `from`. `None` = a placa recusou.
fn fill(store: &mut dyn TextureStore, tex: Tex, img: &Image, from: u32, budget: usize) -> Option<u32> {
    let (w, h) = (u32::from(img.width), u32::from(img.height));
    if (w, h) != (tex.w as u32, tex.h as u32) {
        return None;
    }
    let stride = w as usize * 4;
    let to = h.min(from + (budget / stride).max(1).min(u32::MAX as usize) as u32);
    let part = img.bytes.get(from as usize * stride..to as usize * stride)?;
    store.fill(tex.id, from, part).then_some(to)
}

/// Store da carga de uma cena: as folhas grandes ficam a cargo do [`Residency`], e o resto passa direto.
pub struct LazyStore<'a> {
    inner: &'a mut dyn TextureStore,
    book: &'a mut Residency,
    active: bool,
    over: bool,
    spans: Option<Vec<Span>>,
}

impl<'a> LazyStore<'a> {
    /// `active` = `false`: tudo passa direto.
    pub fn new(inner: &'a mut dyn TextureStore, book: &'a mut Residency, active: bool) -> Self {
        Self { inner, book, active, over: false, spans: None }
    }

    pub fn activate(&mut self, on: bool) {
        self.active = on;
    }

    /// As próximas imagens são da tela de derrota ([`OVER`]), haja ou não vai e vem na cena.
    pub fn for_the_end(&mut self, on: bool) {
        self.over = on;
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Fim da carga: fecha a agenda e traz o que aparece no começo da música.
    pub fn finish(self) {
        self.book.plan();
        self.book.settle(self.inner, &START);
    }

    /// [`finish`](Self::finish) de uma cena que só vai por partes se isso poupar ([`Choice::Try`]). `false` = ficou inteira.
    pub fn finish_if_worth(self, weight: u64) -> bool {
        self.book.plan();
        let worth = self.book.is_worth(weight);
        if !worth {
            self.book.pin();
        }
        self.book.settle(self.inner, &START);
        worth
    }
}

impl TextureStore for LazyStore<'_> {
    fn load_image(&mut self, path: &Path, filter: Filter) -> Result<Tex, GfxError> {
        let own = if self.over { Some(Vec::new()) } else { self.spans.clone().filter(|_| self.active) };
        let Some(spans) = own else { return self.inner.load_image(path, filter) };
        if let Some(i) = self.book.items.iter_mut().find(|i| i.path == path) {
            i.spans.extend(spans);
            i.over |= self.over;
            i.uses += 1;
            return Ok(i.tex);
        }
        let size = crate::stage_setup::image_size(path).map(|s| (s[0] as u32, s[1] as u32));
        let big = size.filter(|(w, h)| u64::from(*w) * u64::from(*h) * 4 >= SMALL_BYTES);
        let Some(tex) = big.and_then(|(w, h)| self.inner.reserve(w, h, filter)) else { return self.inner.load_image(path, filter) };
        self.book.items.push(Item { tex, path: path.into(), spans, over: self.over, uses: 1, lead_ms: LEAD_MS, state: State::Out, wait_until: 0.0, refused: false, late: false });
        Ok(tex)
    }

    fn upload_rgba(&mut self, w: u32, h: u32, rgba: &[u8], filter: Filter) -> Result<Tex, GfxError> {
        self.inner.upload_rgba(w, h, rgba, filter)
    }

    fn update_rgba(&mut self, id: TexId, w: u32, h: u32, rgba: &[u8]) -> bool {
        self.inner.update_rgba(id, w, h, rgba)
    }

    fn release(&mut self, id: TexId) {
        if let Some(k) = self.book.items.iter().position(|i| i.tex.id == id) {
            self.book.items[k].uses -= 1;
            if self.book.items[k].uses > 0 {
                return;
            }
            self.book.items.swap_remove(k);
        }
        self.inner.release(id);
    }

    fn load_font(&mut self, slot: u8, path: Option<&Path>) -> bool {
        self.inner.load_font(slot, path)
    }

    fn ledger(&mut self) -> Option<&mut Ledger> {
        self.inner.ledger()
    }

    fn shown_in(&mut self, spans: Option<&[Span]>) {
        self.spans = spans.map(<[Span]>::to_vec);
    }

    fn shared(&mut self, id: TexId) {
        if self.over {
            self.book.items.iter_mut().filter(|i| i.tex.id == id).for_each(|i| i.over = true);
        } else if let (Some(spans), Some(i)) = (&self.spans, self.book.items.iter_mut().find(|i| i.tex.id == id)) {
            i.spans.extend_from_slice(spans);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn the_trigger_looks_at_the_session_and_at_the_card() {
        let mb = |n: u64| n << 20;
        let ledger = |used, limit: Option<u64>| Ledger { used: mb(used), limit: limit.map(mb), ..Default::default() };
        // Sem saber nada, o teto fixo.
        assert_eq!(room(None, None), HEAVY_BYTES);
        // Uma placa de 4 GB quase vazia não aperta; com outro programa grande aberto, sim.
        let card = |used| Some(super::super::vram::Card { total: mb(4096), used: mb(used) });
        assert_eq!(room(Some(&ledger(200, None)), card(900)), HEAVY_BYTES);
        assert_eq!(room(Some(&ledger(200, None)), card(3440)), mb(300));
        // O que a sessão já tem desconta, também do teto pedido à mão.
        assert_eq!((room(Some(&ledger(0, Some(450))), None), room(Some(&ledger(50, Some(450))), None)), (mb(450) / 4 * 3, mb(300)));
        assert_eq!([choose(mb(500), mb(300)), choose(mb(500), HEAVY_BYTES), choose(mb(200), HEAVY_BYTES), choose(mb(701), HEAVY_BYTES)], [Choice::Must, Choice::Try, Choice::Whole, Choice::Must]);
    }

    #[test]
    fn a_plan_that_saves_little_is_dropped_and_the_defeat_waits_for_its_turn() {
        let item = |id: u32, side: f32, spans: Vec<Span>, over| Item { tex: Tex { id: TexId(id), w: side, h: side }, path: PathBuf::from(id.to_string()), spans, over, uses: 1, lead_ms: 0.0, state: State::Out, wait_until: 0.0, refused: false, late: false };
        let first = vec![(f64::NEG_INFINITY, 50_000.0)];
        let mut b = Residency { items: vec![item(1, 1024.0, first.clone(), false), item(2, 1024.0, vec![(100_000.0, f64::INFINITY)], false), item(3, 4096.0, Vec::new(), true)], ..Default::default() };
        let weight = 2 * (1024 * 1024 * 4);
        assert!(b.is_worth(weight), "metade de cada vez; a arte da derrota não conta");
        b.items[1].spans = first;
        assert!(!b.is_worth(weight));
        b.pin();
        assert!(b.items[1].shown(99_000.0) && !b.items[2].shown(0.0) && !b.items[2].wanted(1e9));
        assert!(b.items[2].shown(OVER) && !b.items[0].shown(OVER), "só com o jogador morto");
    }

    /// Placa de mentira: conta a memória e recusa o que passa do teto.
    #[derive(Default)]
    struct Card {
        next: u32,
        /// Tamanho e linhas que já subiram, por id.
        tex: HashMap<u32, ((u32, u32), Option<u32>)>,
        ledger: Ledger,
        direct: u32,
    }

    impl Card {
        fn whole(&self, id: TexId) -> bool {
            self.tex.get(&id.0).is_some_and(|t| t.1 == Some(t.0 .1))
        }
    }

    impl TextureStore for Card {
        fn load_image(&mut self, _: &Path, _: Filter) -> Result<Tex, GfxError> {
            self.direct += 1;
            Ok(Tex { id: TexId(9000 + self.direct), w: 1.0, h: 1.0 })
        }
        fn upload_rgba(&mut self, w: u32, h: u32, _: &[u8], _: Filter) -> Result<Tex, GfxError> {
            Err(GfxError::Size { w, h, reason: "não usado" })
        }
        fn release(&mut self, id: TexId) {
            self.evict(id);
            self.tex.remove(&id.0);
        }
        fn reserve(&mut self, w: u32, h: u32, _: Filter) -> Option<Tex> {
            self.next += 1;
            self.tex.insert(self.next, ((w, h), None));
            Some(Tex { id: TexId(self.next), w: w as f32, h: h as f32 })
        }
        fn fill(&mut self, id: TexId, row: u32, rgba: &[u8]) -> bool {
            let Some(((w, h), done)) = self.tex.get_mut(&id.0) else { return false };
            let bytes = u64::from(*w) * u64::from(*h) * 4;
            if row == 0 {
                if !self.ledger.fits(bytes) {
                    return false;
                }
                self.ledger.add(bytes);
            }
            assert_eq!(done.unwrap_or(0), row, "as faixas vêm em ordem, sem buraco");
            *done = Some(row + (rgba.len() / (*w as usize * 4)) as u32);
            true
        }
        fn evict(&mut self, id: TexId) {
            if let Some(((w, h), done)) = self.tex.get_mut(&id.0)
                && done.take().is_some()
            {
                self.ledger.sub(u64::from(*w) * u64::from(*h) * 4);
            }
        }
        fn ledger(&mut self) -> Option<&mut Ledger> {
            Some(&mut self.ledger)
        }
    }

    const SIDE: u16 = 1024;
    const SHEET: u64 = 4 << 20;

    /// Folhas de 4 MB no disco.
    fn sheets(tag: &str, n: usize) -> Vec<PathBuf> {
        let dir = std::env::temp_dir().join(format!("moonlua-folhas-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("pasta");
        let img = Image { bytes: vec![200; SHEET as usize], width: SIDE, height: SIDE };
        (0..n)
            .map(|i| {
                let p = dir.join(format!("{i}.png"));
                img.export_png(&p.to_string_lossy());
                p
            })
            .collect()
    }

    fn book(card: &mut Card, files: &[PathBuf], spans: &[Span]) -> (Residency, Vec<Tex>) {
        let mut r = Residency::default();
        let mut lazy = LazyStore::new(card, &mut r, true);
        let tex = files.iter().zip(spans).map(|(p, s)| {
            lazy.shown_in(Some(&[*s]));
            lazy.load_image(p, Filter::Linear).expect("reservada")
        }).collect();
        lazy.finish();
        (r, tex)
    }

    /// Anda de `from` a `to` como a partida, dando tempo às threads.
    fn play(r: &mut Residency, card: &mut Card, from: f64, to: f64, clock: &mut f64) {
        let mut t = from;
        while t < to {
            r.step(card, &[t], *clock);
            for _ in 0..500 {
                if !r.items.iter().any(|i| matches!(i.state, State::Decoding)) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
                r.step(card, &[t], *clock);
            }
            t += 100.0;
            *clock += 100.0;
        }
    }

    #[test]
    fn each_act_brings_its_sheets_and_drops_the_old_ones() {
        let files = sheets("atos", 4);
        let end = f64::INFINITY;
        let mut card = Card::default();
        let (mut r, tex) = book(&mut card, &files, &[(f64::NEG_INFINITY, 60_000.0), (60_000.0, 120_000.0), (120_000.0, end), (f64::NEG_INFINITY, end)]);
        assert!(card.whole(tex[0].id) && card.whole(tex[3].id) && !card.whole(tex[1].id), "só o primeiro ato e a que fica sempre");
        assert_eq!((card.ledger.used, r.total()), (2 * SHEET, 4 * SHEET));
        let mut clock = 0.0;
        play(&mut r, &mut card, 0.0, 50_000.0, &mut clock);
        assert_eq!(card.ledger.used, 2 * SHEET, "longe da troca, nada chega");
        play(&mut r, &mut card, 50_000.0, 60_000.0, &mut clock);
        assert!(card.whole(tex[1].id) && card.whole(tex[0].id), "a próxima chega antes de aparecer");
        play(&mut r, &mut card, 60_000.0, 65_000.0, &mut clock);
        assert!(card.whole(tex[1].id) && !card.whole(tex[0].id), "a anterior sai");
        play(&mut r, &mut card, 65_000.0, 125_000.0, &mut clock);
        assert!(card.whole(tex[2].id) && card.ledger.used == 2 * SHEET);
        assert_eq!(card.ledger.peak, 3 * SHEET, "nunca as quatro juntas");
        assert_eq!(r.planned_peak(), 3 * SHEET);
        // Recomeçar traz de volta o começo, na hora, com o mesmo `Tex`.
        r.settle(&mut card, &START);
        assert!(card.whole(tex[0].id) && card.whole(tex[3].id) && card.ledger.used == 2 * SHEET);
        // Fim da cena: nada fica na placa.
        tex.iter().for_each(|t| card.release(t.id));
        assert_eq!(card.ledger.used, 0);
    }

    #[test]
    fn game_over_already_brings_the_start_back() {
        let files = sheets("fim", 2);
        let mut card = Card::default();
        let (mut r, tex) = book(&mut card, &files, &[(f64::NEG_INFINITY, 1000.0), (50_000.0, f64::INFINITY)]);
        let mut clock = 0.0;
        play(&mut r, &mut card, 40_000.0, 55_000.0, &mut clock);
        assert!(!card.whole(tex[0].id) && card.whole(tex[1].id));
        for _ in 0..300 {
            r.step(&mut card, &[55_000.0, START[0], START[1]], clock);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(card.whole(tex[0].id) && card.whole(tex[1].id), "a tela de derrota continua inteira");
    }

    #[test]
    fn a_full_card_refuses_waits_and_tries_again() {
        let files = sheets("cheia", 2);
        let mut card = Card { ledger: Ledger { limit: Some(SHEET + SHEET / 2), ..Ledger::default() }, ..Card::default() };
        let (mut r, tex) = book(&mut card, &files, &[(f64::NEG_INFINITY, 10_000.0), (8_000.0, f64::INFINITY)]);
        let mut clock = 0.0;
        play(&mut r, &mut card, 0.0, 9_900.0, &mut clock);
        assert!(card.whole(tex[0].id) && !card.whole(tex[1].id) && !r.is_ready(tex[1].id), "a que está em cena não cai");
        assert_eq!(r.resident(), SHEET, "a recusada espera na memória do computador");
        play(&mut r, &mut card, 9_900.0, 14_000.0, &mut clock);
        assert!(card.whole(tex[1].id) && r.is_ready(tex[1].id), "coube depois que a outra saiu");
        assert!(card.ledger.peak <= SHEET + SHEET / 2);
    }

    #[test]
    fn small_unplanned_and_broken_images_do_not_stream() {
        let mut card = Card::default();
        let mut r = Residency::default();
        let files = sheets("resto", 1);
        let bad = files[0].with_file_name("ruim.png");
        let mut bytes = std::fs::read(&files[0]).expect("png");
        bytes.truncate(200);
        std::fs::write(&bad, bytes).expect("arquivo");
        let mut lazy = LazyStore::new(&mut card, &mut r, true);
        lazy.load_image(&files[0], Filter::Linear).expect("sem trechos: direto");
        lazy.shown_in(Some(&[(0.0, 1.0)]));
        lazy.load_image(Path::new("nao-existe.png"), Filter::Linear).expect("sem medida: direto");
        lazy.shown_in(Some(&[(f64::NEG_INFINITY, f64::INFINITY)]));
        let a = lazy.load_image(&bad, Filter::Linear).expect("reservada");
        let b = lazy.load_image(&bad, Filter::Linear).expect("a mesma");
        assert_eq!(a.id, b.id);
        lazy.finish();
        assert_eq!((card.direct, card.ledger.used, r.total()), (2, 0, SHEET));
        assert!(matches!(r.items[0].state, State::Broken), "não se tenta abrir de novo a cada quadro");
    }

    #[test]
    fn spans_join_and_cross() {
        assert_eq!(merge(vec![(5.0, 9.0), (0.0, 2.0), (2.0, 3.0), (4.0, 4.0), (6.0, 7.0)]), [(0.0, 3.0), (5.0, 9.0)]);
        assert_eq!(intersect(&[(0.0, 5.0), (8.0, 12.0)], &[(3.0, 9.0)]), [(3.0, 5.0), (8.0, 9.0)]);
    }

    #[test]
    fn the_ledger_knows_the_peak_and_the_ceiling() {
        let mut l = Ledger { limit: Some(100), ..Ledger::default() };
        l.add(70);
        l.sub(50);
        assert!(l.fits(80) && !l.fits(81));
        assert_eq!((l.used, l.peak), (20, 70));
        l.restart_peak();
        l.sub(999);
        assert_eq!((l.used, l.peak), (0, 20));
    }
}
