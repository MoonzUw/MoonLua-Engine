//! Estado do Freeplay: lista de cápsulas filtrada pelo personagem, seleção,
//! dificuldade/variação, preview debounced e saída.
//!
//! Comportamento replicado do V-Slice `FreeplayState`:
//! * capsule 0 = **Random**; seleção dá wrap nas pontas;
//! * Up/Down: 1 passo ao apertar; após 0.9 s segurando, 1 passo a cada 0.07 s;
//! * Left/Right: dificuldade. Passa por todas as que o personagem tem em alguma música (Erect e Nightmare inclusive); a
//!   lista mostra só as músicas que têm a escolhida e, se a atual não tiver, a seleção vai para a mais próxima;
//! * Q/E: filtro (FAV, ALL, A-B, ...); F: favoritar; Tab: volta ao Character Select;
//! * Accept: confirma (Random sorteia entre as músicas visíveis); após o delay do estilo
//!   a música começa; Back sai.

use crate::engine::{AudioClock, AudioPreview};
use crate::ids::{CharId, DiffId, SongId, VariationId};
use crate::state::data::*;
use crate::state::event::{Event, EventQueue, Sfx};
use crate::state::input::{Action, InputFrame};
use crate::state::preview::{PreviewConfig, PreviewScheduler};
use crate::tuning::timing::logic as T;

/// Dependências externas do update. Só empréstimos: nada é clonado.
pub struct FpCtx<'a> {
    pub cat: &'a Catalog,
    pub scores: &'a dyn ScoreStore,
    pub favs: &'a mut Favorites,
    pub audio: &'a mut dyn AudioPreview,
    pub clock: &'a dyn AudioClock,
}

pub const NO_ENTRY: u16 = u16::MAX;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CapsuleSlot {
    /// `SongId::NONE` = cápsula "Random".
    pub song: SongId,
    /// Entrada (variação×dificuldade) exibida; `NO_ENTRY` se nenhuma.
    pub entry: u16,
    pub rank: Option<Rank>,
    pub score: u32,
    pub completion: f32,
    pub fav: bool,
}

impl CapsuleSlot {
    #[inline] pub fn is_random(&self) -> bool { self.song.is_none() }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FpExit { CharSelect, Back }

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FpPhase {
    Intro(f32),
    Browse,
    /// Música escolhida, flicker/DJ; `f32` = tempo decorrido.
    Confirming(f32),
    Exiting { t: f32, to: FpExit },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FpOutcome {
    Play { song: SongId, variation: VariationId, diff: DiffId, ch: CharId },
    CharSelect,
    Back,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BeatInfo {
    /// 0..1 dentro do beat atual.
    pub phase: f32,
    pub index: u32,
}

/// Toque já interpretado pela view (que conhece o layout).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FpTouch {
    /// Arrasto vertical da lista neste frame, em *slots* (positivo = avançar na lista).
    pub drag_slots: f32,
    /// Começou/continua um arrasto da lista.
    pub dragging: bool,
    /// Soltou: velocidade em slots/s para inércia.
    pub release_velocity: Option<f32>,
    /// Toque simples numa cápsula (índice na lista).
    pub tapped_capsule: Option<usize>,
    /// Toque simples no DJ (volta ao Character Select).
    pub tapped_dj: bool,
    /// Toque nas setas de dificuldade: -1 / +1.
    pub diff_delta: i8,
    /// Toque em letra do filtro.
    pub tapped_filter: Option<u8>,
    /// Botão voltar.
    pub tapped_back: bool,
}

pub struct FreeplayState {
    pub phase: FpPhase,
    pub character: CharId,
    pub skin: u8,
    pub list: Vec<CapsuleSlot>,
    pub cur: usize,
    /// Posição fracionária da lista (arrasto/inércia). Igual a `cur` em repouso.
    pub scroll: f32,
    pub filter: u8,
    /// Dificuldade preferida pelo jogador.
    pub pref_diff: DiffId,
    pub from_char_select: bool,
    /// Voltou de uma música: a tela já abre montada, sem a entrada do DJ (cartão rosa com o resto preto).
    pub resumed: bool,
    /// Incrementa a cada reconstrução da lista (a view reinicia o jump-in).
    pub list_gen: u32,
    /// A última lista entra já no lugar, sem o salto das cápsulas (troca de dificuldade).
    pub no_jump: bool,
    /// Sentido da última troca de dificuldade e quantas já houve (a view desliza o nome para esse lado).
    pub diff_dir: i8,
    pub diff_seq: u32,
    pub beat: BeatInfo,
    pub preview: PreviewScheduler,
    /// Preview da cápsula Random (música `freeplayRandom` do V-Slice).
    pub random_preview: PreviewSpec,
    diff_union: u32,
    hold: f32,
    hold_acc: f32,
    spamming: bool,
    fling: f32,
    dragging: bool,
    idle_t: f32,
    rng: u32,
    chosen: Option<(SongId, VariationId, DiffId)>,
    finished: bool,
    remembered_song: SongId,
}

impl FreeplayState {
    pub fn new(seed: u32) -> Self {
        Self {
            phase: FpPhase::Intro(0.0),
            character: CharId::NONE,
            skin: 0,
            list: Vec::with_capacity(128),
            cur: 0,
            scroll: 0.0,
            filter: FILTER_ALL,
            pref_diff: DiffId(1),
            from_char_select: false,
            resumed: false,
            list_gen: 0,
            no_jump: false,
            diff_dir: 0,
            diff_seq: 0,
            beat: BeatInfo::default(),
            preview: PreviewScheduler::new(PreviewConfig::default()),
            random_preview: PreviewSpec::NONE,
            diff_union: 0,
            hold: 0.0,
            hold_acc: 0.0,
            spamming: false,
            fling: 0.0,
            dragging: false,
            idle_t: 0.0,
            rng: seed | 1,
            chosen: None,
            finished: false,
            remembered_song: SongId::NONE,
        }
    }

    /// Pré-aloca para `n` cápsulas: depois disso nenhuma reconstrução de lista aloca.
    pub fn reserve(&mut self, n: usize) { self.list.reserve(n.saturating_sub(self.list.len())); }

    /// O que estava escolhido da última vez, antes de entrar na tela.
    pub fn remember(&mut self, song: SongId, filter: Option<u8>) {
        self.remembered_song = song;
        self.filter = filter.filter(|f| (*f as usize) < FILTER_LABELS.len()).unwrap_or(FILTER_ALL);
    }

    /// A música escolhida (`NONE` = aleatória), também fora da tela.
    pub fn remembered(&self) -> SongId { self.remembered_song }

    /// Entra na tela. Reutiliza os buffers (sem realocar após o 1º uso).
    pub fn enter(&mut self, cx: &mut FpCtx, ch: CharId, skin: u8, pref_diff: DiffId, from_cs: bool) {
        self.character = ch;
        self.skin = skin;
        self.pref_diff = pref_diff;
        self.from_char_select = from_cs;
        self.resumed = false;
        self.phase = FpPhase::Intro(0.0);
        self.finished = false;
        self.chosen = None;
        self.fling = 0.0;
        self.dragging = false;
        self.hold = 0.0;
        self.spamming = false;
        // O filtro escolhido vale até o jogador mudar; se não sobrou nenhuma música nele, a lista inteira.
        let keep = self.remembered_song;
        self.rebuild(cx, keep);
        if self.filter != FILTER_ALL && self.list.iter().all(CapsuleSlot::is_random) {
            self.filter = FILTER_ALL;
            self.rebuild(cx, keep);
        }
    }

    /// Sai da tela: para o áudio e esvazia a lista (capacidade mantida).
    pub fn leave(&mut self, audio: &mut dyn AudioPreview) {
        self.preview.cancel(audio, 0.25);
        self.list.clear();
    }

    // ------------------------------------------------------------------
    // Consulta
    // ------------------------------------------------------------------

    #[inline] pub fn current(&self) -> Option<&CapsuleSlot> { self.list.get(self.cur) }

    pub fn current_entry<'a>(&self, cat: &'a Catalog) -> Option<&'a DiffEntry> {
        let c = self.current()?;
        cat.song(c.song)?.entries.get(c.entry as usize)
    }

    pub fn current_bpm(&self, cat: &Catalog) -> f32 {
        self.current_entry(cat).map_or(100.0, |e| e.bpm.max(1.0))
    }

    /// Dificuldades que o personagem tem em alguma música (as bolinhas e as setas do V-Slice).
    pub fn all_diffs(&self) -> u32 { self.diff_union }

    /// Máscara de dificuldades da cápsula atual.
    pub fn available_diffs(&self, cat: &Catalog) -> u32 {
        match self.current() {
            Some(c) if c.is_random() => self.diff_union,
            Some(c) => self.song_diff_mask(cat, c.song),
            None => 0,
        }
    }

    fn song_diff_mask(&self, cat: &Catalog, song: SongId) -> u32 {
        let (Some(song), Some(ch)) = (cat.song(song), cat.character(self.character)) else { return 0 };
        song.entries
            .iter()
            .filter(|e| ch.can_play(e.players_mask) && e.diff.0 < 32)
            .fold(0u32, |m, e| m | (1 << e.diff.0))
    }

    /// `startDelay` do `FreeplayStyle` da skin atual.
    pub fn start_delay(&self, cat: &Catalog) -> f32 {
        cat.character(self.character)
            .and_then(|c| cat.style(c.skin(self.skin).style))
            .map_or(T::FP_CONFIRM_DELAY, |s| s.start_delay)
    }

    // ------------------------------------------------------------------
    // Lista
    // ------------------------------------------------------------------

    /// Entrada jogável pelo personagem na dificuldade `diff` (a primeira variação que a tiver).
    fn pick_entry(&self, cat: &Catalog, song: &SongDef, diff: DiffId) -> u16 {
        let Some(ch) = cat.character(self.character) else { return NO_ENTRY };
        song.entries.iter().position(|e| e.diff == diff && ch.can_play(e.players_mask)).map_or(NO_ENTRY, |i| i as u16)
    }

    fn fill_slot(&self, cx: &FpCtx, song: &SongDef) -> CapsuleSlot {
        let entry = self.pick_entry(cx.cat, song, self.pref_diff);
        let mut slot = CapsuleSlot {
            song: song.id,
            entry,
            rank: None,
            score: 0,
            completion: 0.0,
            fav: cx.favs.is_fav(song.id),
        };
        let rec = song
            .entries
            .get(entry as usize)
            .and_then(|e| cx.scores.get(ScoreKey { song: song.id, variation: e.variation, diff: e.diff }));
        if let Some(r) = rec {
            slot.rank = r.rank;
            slot.score = r.score;
            slot.completion = r.completion;
        }
        slot
    }

    /// Reconstrói a lista segundo `self.filter`. Mantém a seleção em `keep` se existir
    /// (senão, a 1ª música real — como o V-Slice).
    pub fn rebuild(&mut self, cx: &mut FpCtx, keep: SongId) {
        self.list.clear();
        self.list.push(CapsuleSlot {
            song: SongId::NONE,
            entry: NO_ENTRY,
            rank: None,
            score: 0,
            completion: 0.0,
            fav: false,
        });
        let cat = cx.cat;
        // Sobre todas as músicas, não só as do filtro.
        self.diff_union = cat.songs.iter().fold(0, |m, s| m | self.song_diff_mask(cat, s.id));
        if (self.diff_union >> self.pref_diff.0.min(31)) & 1 == 0 && self.diff_union != 0 {
            // Personagem sem nenhuma música nesta dificuldade: vai para a mais próxima (empate: a menor).
            let near = (0..32u32).filter(|d| (self.diff_union >> d) & 1 == 1).min_by_key(|d| d.abs_diff(self.pref_diff.0));
            self.pref_diff = near.map_or(self.pref_diff, DiffId);
        }
        for song in &cat.songs {
            if !filter_matches(self.filter, song, cx.favs) {
                continue;
            }
            let slot = self.fill_slot(cx, song);
            if slot.entry == NO_ENTRY {
                continue; // personagem não joga esta música, ou ela não tem esta dificuldade
            }
            self.list.push(slot);
        }
        self.no_jump = false;
        self.cur = if keep.is_none() { 1.min(self.list.len() - 1) } else {
            self.list.iter().position(|c| c.song == keep).unwrap_or(1.min(self.list.len() - 1))
        };
        self.scroll = self.cur as f32;
        self.list_gen = self.list_gen.wrapping_add(1);
        self.selection_changed(cx);
    }

    fn selection_changed(&mut self, cx: &mut FpCtx) {
        let spec = match self.list.get(self.cur) {
            Some(c) if c.is_random() => Some(self.random_preview),
            Some(c) => cx.cat.song(c.song).and_then(|s| s.entries.get(c.entry as usize)).map(|e| e.preview),
            None => None,
        };
        self.remembered_song = self.list.get(self.cur).map_or(SongId::NONE, |c| c.song);
        self.preview.select(spec, cx.audio);
    }

    // ------------------------------------------------------------------
    // Ações
    // ------------------------------------------------------------------

    pub fn change_selection(&mut self, delta: i32, cx: &mut FpCtx, ev: &mut EventQueue) {
        let n = self.list.len() as i32;
        if n == 0 || delta == 0 {
            return;
        }
        self.cur = (self.cur as i32 + delta).rem_euclid(n) as usize;
        self.scroll = self.cur as f32;
        self.fling = 0.0;
        ev.push(Event::Sfx(Sfx::Scroll));
        ev.push(Event::Haptic(0.1));
        self.selection_changed(cx);
    }

    pub fn change_diff(&mut self, delta: i32, cx: &mut FpCtx, ev: &mut EventQueue) {
        let mask = self.diff_union;
        if delta == 0 || mask.count_ones() < 2 {
            return;
        }
        let step = delta.signum();
        let mut d = self.pref_diff.0.min(31) as i32;
        for _ in 0..32 {
            d = (d + step).rem_euclid(32);
            if (mask >> d) & 1 == 1 {
                break;
            }
        }
        self.pref_diff = DiffId(d as u32);
        self.diff_dir = step as i8;
        self.diff_seq = self.diff_seq.wrapping_add(1);
        // A música atual ou, se ela não tiver esta dificuldade, a mais próxima na lista que tenha.
        let at = self.current().map_or(SongId::NONE, |c| c.song);
        let keep = self.closest_with_diff(cx, at);
        let random = at.is_none();
        self.rebuild(cx, keep);
        self.no_jump = true;
        if random {
            self.cur = 0;
            self.scroll = 0.0;
            self.selection_changed(cx);
        }
        ev.push(Event::Sfx(Sfx::Scroll));
    }

    fn closest_with_diff(&self, cx: &FpCtx, from: SongId) -> SongId {
        if from.is_none() {
            return from;
        }
        let mut best = (u32::MAX, from);
        for s in cx.cat.songs.iter().filter(|s| filter_matches(self.filter, s, cx.favs)) {
            if self.pick_entry(cx.cat, s, self.pref_diff) != NO_ENTRY {
                let d = s.id.0.abs_diff(from.0);
                if d < best.0 {
                    best = (d, s.id);
                }
            }
        }
        best.1
    }

    pub fn change_filter(&mut self, delta: i32, cx: &mut FpCtx, ev: &mut EventQueue) {
        let n = FILTER_LABELS.len() as i32;
        let f = (self.filter as i32 + delta).rem_euclid(n) as u8;
        self.set_filter(f, cx, ev);
    }

    pub fn set_filter(&mut self, f: u8, cx: &mut FpCtx, ev: &mut EventQueue) {
        if f == self.filter || (f as usize) >= FILTER_LABELS.len() {
            return;
        }
        self.filter = f;
        ev.push(Event::Sfx(Sfx::Scroll));
        let keep = self.remembered_song;
        self.rebuild(cx, keep);
    }

    pub fn toggle_favorite(&mut self, cx: &mut FpCtx, ev: &mut EventQueue) {
        let Some(c) = self.list.get(self.cur).copied() else { return };
        if c.is_random() {
            return;
        }
        let now = cx.favs.toggle(c.song);
        self.list[self.cur].fav = now;
        ev.push(Event::Sfx(Sfx::Confirm));
        if self.filter == FILTER_FAV && !now {
            // Saiu do filtro: reconstrói mantendo-se perto.
            let near = self.list.get(self.cur + 1).or(self.list.get(self.cur.wrapping_sub(1))).map_or(SongId::NONE, |c| c.song);
            self.rebuild(cx, near);
        }
    }

    fn xorshift(&mut self) -> u32 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        x
    }

    pub fn accept(&mut self, cx: &mut FpCtx, ev: &mut EventQueue) {
        if !matches!(self.phase, FpPhase::Browse) {
            return;
        }
        let Some(c) = self.list.get(self.cur).copied() else { return };
        let song_id = if c.is_random() {
            if self.list.len() < 2 {
                ev.push(Event::Sfx(Sfx::Locked));
                return;
            }
            let k = 1 + (self.xorshift() as usize) % (self.list.len() - 1);
            self.list[k].song
        } else {
            c.song
        };
        let Some(song) = cx.cat.song(song_id) else { return };
        let ei = self.pick_entry(cx.cat, song, self.pref_diff);
        let Some(e) = song.entries.get(ei as usize) else {
            ev.push(Event::Sfx(Sfx::Locked));
            return;
        };
        self.chosen = Some((song_id, e.variation, e.diff));
        self.preview.cancel(cx.audio, 0.4);
        self.phase = FpPhase::Confirming(0.0);
        ev.push(Event::Sfx(Sfx::Confirm));
        ev.push(Event::Haptic(0.6));
    }

    /// Música confirmada, enquanto a animação roda.
    pub fn confirming(&self) -> Option<(SongId, VariationId, DiffId)> {
        self.chosen.filter(|_| matches!(self.phase, FpPhase::Confirming(_)))
    }

    pub fn request_exit(&mut self, to: FpExit, cx: &mut FpCtx, ev: &mut EventQueue) {
        if matches!(self.phase, FpPhase::Browse | FpPhase::Intro(_)) {
            self.preview.cancel(cx.audio, 0.3);
            self.phase = FpPhase::Exiting { t: 0.0, to };
            ev.push(Event::Sfx(Sfx::Cancel));
            ev.push(Event::ResumeMenuMusic);
        }
    }

    // ------------------------------------------------------------------
    // Touch (a view traduz pixels → slots)
    // ------------------------------------------------------------------

    fn apply_touch(&mut self, t: &FpTouch, cx: &mut FpCtx, ev: &mut EventQueue) {
        let max = self.list.len().saturating_sub(1) as f32;
        if t.dragging {
            self.dragging = true;
            self.fling = 0.0;
            self.scroll = (self.scroll + t.drag_slots).clamp(0.0, max);
            self.sync_cur_from_scroll(cx, ev);
        }
        if let Some(v) = t.release_velocity {
            self.dragging = false;
            self.fling = v.clamp(-40.0, 40.0);
        }
        if let Some(k) = t.tapped_capsule {
            if k == self.cur {
                self.accept(cx, ev);
            } else if k < self.list.len() {
                self.cur = k;
                self.scroll = k as f32;
                ev.push(Event::Sfx(Sfx::Scroll));
                self.selection_changed(cx);
            }
        }
        if t.diff_delta != 0 {
            self.change_diff(t.diff_delta as i32, cx, ev);
        }
        if let Some(f) = t.tapped_filter {
            self.set_filter(f, cx, ev);
        }
        if t.tapped_dj {
            self.request_exit(FpExit::CharSelect, cx, ev);
        }
        if t.tapped_back {
            self.request_exit(FpExit::Back, cx, ev);
        }
    }

    fn sync_cur_from_scroll(&mut self, cx: &mut FpCtx, ev: &mut EventQueue) {
        let k = (self.scroll.round() as usize).min(self.list.len().saturating_sub(1));
        if k != self.cur {
            self.cur = k;
            ev.push(Event::Sfx(Sfx::Scroll));
            self.selection_changed(cx); // debounced: arrastar rápido não abre arquivos
        }
    }

    // ------------------------------------------------------------------
    // Update
    // ------------------------------------------------------------------

    pub fn update(
        &mut self,
        dt: f32,
        inp: &InputFrame,
        touch: &FpTouch,
        cx: &mut FpCtx,
        ev: &mut EventQueue,
    ) -> Option<FpOutcome> {
        self.preview.update(dt, cx.audio);
        self.update_beat(dt, cx);

        match self.phase {
            FpPhase::Intro(t) => {
                let dur = if self.from_char_select { T::FP_INTRO_FROM_CS } else { T::FP_INTRO };
                let t = t + dt;
                self.phase = if t >= dur { FpPhase::Browse } else { FpPhase::Intro(t) };
                None
            }
            FpPhase::Browse => {
                self.browse(dt, inp, touch, cx, ev);
                None
            }
            FpPhase::Confirming(t) => {
                let t = t + dt;
                let delay = self.start_delay(cx.cat);
                self.phase = FpPhase::Confirming(t);
                if t >= delay && !self.finished {
                    self.finished = true;
                    return self.chosen.map(|(song, variation, diff)| FpOutcome::Play {
                        song,
                        variation,
                        diff,
                        ch: self.character,
                    });
                }
                None
            }
            FpPhase::Exiting { t, to } => {
                let t = t + dt;
                self.phase = FpPhase::Exiting { t, to };
                if t >= T::FP_EXIT && !self.finished {
                    self.finished = true;
                    return Some(match to {
                        FpExit::CharSelect => FpOutcome::CharSelect,
                        FpExit::Back => FpOutcome::Back,
                    });
                }
                None
            }
        }
    }

    fn browse(&mut self, dt: f32, inp: &InputFrame, touch: &FpTouch, cx: &mut FpCtx, ev: &mut EventQueue) {
        // Up/Down com auto-repeat idêntico ao V-Slice.
        let up = inp.held(Action::Up);
        let down = inp.held(Action::Down);
        if up != down {
            let dir = if up { -1 } else { 1 };
            if self.spamming {
                self.hold_acc += dt;
                while self.hold_acc >= T::FP_HOLD_STEP {
                    self.hold_acc -= T::FP_HOLD_STEP;
                    self.change_selection(dir, cx, ev);
                }
            } else if self.hold >= T::FP_HOLD_INIT {
                self.spamming = true;
                self.hold_acc = 0.0;
            } else if self.hold <= 0.0 {
                self.change_selection(dir, cx, ev);
            }
            self.hold += dt;
        } else {
            self.hold = 0.0;
            self.hold_acc = 0.0;
            self.spamming = false;
        }

        if inp.wheel.abs() >= 1.0 {
            self.change_selection(if inp.wheel > 0.0 { 1 } else { -1 }, cx, ev);
        }
        if inp.pressed(Action::Left) { self.change_diff(-1, cx, ev); }
        if inp.pressed(Action::Right) { self.change_diff(1, cx, ev); }
        if inp.pressed(Action::FilterPrev) { self.change_filter(-1, cx, ev); }
        if inp.pressed(Action::FilterNext) { self.change_filter(1, cx, ev); }
        if inp.pressed(Action::Favorite) { self.toggle_favorite(cx, ev); }

        self.apply_touch(touch, cx, ev);

        // Inércia do flick.
        if !self.dragging && self.fling.abs() > 0.4 {
            let max = self.list.len().saturating_sub(1) as f32;
            self.scroll = (self.scroll + self.fling * dt).clamp(0.0, max);
            self.fling *= (-5.0 * dt).exp();
            if self.scroll <= 0.0 || self.scroll >= max {
                self.fling = 0.0;
            }
            self.sync_cur_from_scroll(cx, ev);
        } else if !self.dragging && self.fling != 0.0 {
            self.fling = 0.0;
        }
        // Recentra suavemente quando parado (o V-Slice faz `curSelected = round(curSelectedFloat)`).
        if !self.dragging && self.fling == 0.0 {
            self.scroll = self.cur as f32;
        }

        if inp.pressed(Action::Accept) { self.accept(cx, ev); }
        if inp.pressed(Action::CharSelect) { self.request_exit(FpExit::CharSelect, cx, ev); }
        if inp.pressed(Action::Back) { self.request_exit(FpExit::Back, cx, ev); }
    }

    fn update_beat(&mut self, dt: f32, cx: &FpCtx) {
        let bpm = self.current_bpm(cx.cat) as f64;
        self.idle_t += dt;
        let beats = match cx.audio.playing() {
            Some(p) if p.token == self.preview.token() => {
                let t = (cx.clock.now() - p.started_at).max(0.0);
                t * bpm / 60.0
            }
            _ => self.idle_t as f64 * 100.0 / 60.0, // sem preview: 100 BPM livre
        };
        self.beat = BeatInfo { phase: beats.fract() as f32, index: beats as u32 };
    }
}
