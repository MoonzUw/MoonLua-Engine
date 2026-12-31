//! Lobby do modo Online, em duas colunas: à esquerda "Criar partida" e "Buscar partidas" (ou a sala aberta), à direita a
//! identidade, os amigos e os pedidos.
//!
//! Teclas (e controle): Cima/Baixo escolhem a linha, Esq/Dir mudam o valor, Enter confirma, Tab (Select no controle)
//! troca de coluna, Esc sai da sala ou volta ao menu. Nos campos de texto, Cima/Baixo trocam a letra e Dir passa para a
//! próxima, para quem não tem teclado.
//!
//! A tela só lê a cópia do estado em [`crate::online::Online`]; sem servidor ela abre do mesmo jeito e diz o motivo no
//! rodapé. Os textos são refeitos quando algo muda ([`OnlineState::rebuild`]); o desenho não aloca.

use crate::audio::MenuSfx;
use crate::gfx::{Align, Blend, FontId, RenderList, SpriteParams, Tex, TextMetrics, TextureStore};
use crate::i18n::{phrase, t};
use crate::menu::{c32, menu_backdrop, song_color, text_outlined, wrap_index, MenuContext, MenuInput, Transition};
use crate::mods_menu::fit;
use crate::online::protocol::{
    parse_code, playable, Draft, Mode, Pending, PendingKind, Presence, Room, Target, TargetKind, NO_VERSUS, CODE_CHARS, CODE_LEN, MAX_NICK,
};
use crate::online::{Link, Offline, Online, Op};
use crate::render::{VIRTUAL_H, VIRTUAL_W};
use crate::settings::{tr, SaveData, Settings};
use crate::song::{order_by_weeks, Difficulty, SongEntry};
use crate::story::WeekEntry;
use macroquad::prelude::*;
use std::fmt::Write as _;
use std::path::PathBuf;

/// `x, y, largura, altura`.
type Area = (f32, f32, f32, f32);

const TOP: f32 = 104.0;
const BOTTOM: f32 = 640.0;
const MAIN_X: f32 = 40.0;
const MAIN_W: f32 = 800.0;
const SIDE_X: f32 = 860.0;
const SIDE_W: f32 = 380.0;
const PAD: f32 = 16.0;

const FORM_Y: f32 = TOP + 60.0;
const FORM_ROW: f32 = 68.0;
const FILTER_ROW: f32 = 40.0;
const ROOMS_Y: f32 = FORM_Y + 4.0 * FILTER_ROW + 10.0;
const ROOM_ROW: f32 = 38.0;
const ROOMS_FIT: usize = 7;

const SIDE_ROW: f32 = 34.0;
const FRIENDS_Y: f32 = TOP + 116.0;
const FRIEND_ROW: f32 = 54.0;
const FRIENDS_FIT: usize = 4;
const INBOX_Y: f32 = FRIENDS_Y + FRIENDS_FIT as f32 * FRIEND_ROW + 40.0;
const INBOX_FIT: usize = 2;

const WHITE32: u32 = 0xFFFF_FFFF;
const GRAY32: u32 = 0xC4C8_D6FF;
const DIM32: u32 = 0x9CA0_B2FF;
const ACCENT: u32 = 0x71C8_FDFF;
const RED32: u32 = 0xFF9C_9CFF;

const HELP_MAIN: &str = "Cima/Baixo: linha | Esq/Dir: mudar | Enter: confirmar | Tab: amigos | Esc: voltar";
const HELP_SIDE: &str = "Cima/Baixo: linha | Esq/Dir: acao | Enter: confirmar | Tab: partidas | Esc: voltar";
const HELP_ROOM: &str = "Cima/Baixo: escolher | Enter: confirmar | Tab: amigos | Esc: sair da sala";
const HELP_FIELD: &str = "Digite, ou Cima/Baixo: letra e Dir: proxima | Enter: enviar | Esc: desistir";
const ROOM_NOTE: &str = "Com os dois prontos, a partida comeca sozinha.";
/// Quanto falta para o começo quando a música começa a ser carregada.
const LOAD_AT: f32 = 3.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Create,
    Search,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MainRow {
    Tabs,
    Kind,
    Target,
    Difficulty,
    Mode,
    Visibility,
    Submit,
    Code,
    FilterMode,
    FilterDifficulty,
    FilterFree,
    Room(usize),
    Ready,
    LeaveRoom,
}

const CREATE_ROWS: [MainRow; 7] = [
    MainRow::Tabs,
    MainRow::Kind,
    MainRow::Target,
    MainRow::Difficulty,
    MainRow::Mode,
    MainRow::Visibility,
    MainRow::Submit,
];
const SEARCH_ROWS: [MainRow; 5] =
    [MainRow::Tabs, MainRow::Code, MainRow::FilterMode, MainRow::FilterDifficulty, MainRow::FilterFree];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SideRow {
    Identity,
    AddFriend,
    Friend(usize),
    Inbox(usize),
}

/// Música ou semana que dá para jogar nesta máquina.
#[derive(Debug, Clone, PartialEq)]
struct Entry {
    id: String,
    title: String,
    difficulties: [bool; 3],
    /// Pasta da música (vazia numa semana).
    dir: PathBuf,
}

impl Entry {
    fn song(s: &SongEntry) -> Option<Self> {
        s.charts.contains(&true).then(|| Self { id: s.name.clone(), title: s.display_name(), difficulties: s.charts, dir: s.dir.clone() })
    }

    /// Só semanas completas: a outra pessoa conta com todas as músicas.
    fn week(w: &WeekEntry, songs: &[SongEntry]) -> Option<Self> {
        let mut difficulties = [true; 3];
        for id in &w.week.songs {
            let s = songs.iter().find(|s| s.name.eq_ignore_ascii_case(id))?;
            difficulties.iter_mut().zip(s.charts).for_each(|(all, has)| *all &= has);
        }
        let title = if w.week.name.trim().is_empty() { &w.week.id } else { &w.week.name };
        (!w.week.songs.is_empty() && difficulties.contains(&true)).then(|| Self {
            id: w.week.id.clone(),
            title: title.clone(),
            difficulties,
            dir: PathBuf::new(),
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
struct Form {
    kind: TargetKind,
    /// Posição na lista de cada tipo.
    song: usize,
    week: usize,
    difficulty: Difficulty,
    mode: Mode,
    private: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Filter {
    mode: Option<Mode>,
    difficulty: Option<Difficulty>,
    only_free: bool,
}

impl Filter {
    fn accepts(&self, r: &Room) -> bool {
        self.mode.is_none_or(|m| m == r.spec.mode)
            && self.difficulty.is_none_or(|d| d == r.spec.difficulty)
            && (!self.only_free || r.free() > 0)
    }
}

/// Texto sendo digitado.
#[derive(Debug, Clone, PartialEq)]
struct Field {
    /// Código de sala, ou nick de um amigo.
    code: bool,
    text: String,
}

impl Field {
    const NICK_CHARS: &'static str = "abcdefghijklmnopqrstuvwxyz0123456789-_";

    fn charset(&self) -> &'static str {
        if self.code { CODE_CHARS } else { Self::NICK_CHARS }
    }

    fn max(&self) -> usize {
        if self.code { CODE_LEN } else { MAX_NICK }
    }

    fn push(&mut self, c: char) {
        let c = if self.code { c.to_ascii_uppercase() } else { c };
        let known = self.charset().contains(c.to_ascii_lowercase()) || self.charset().contains(c);
        if known && self.text.chars().count() < self.max() {
            self.text.push(c);
        }
    }

    /// Troca a última letra pela vizinha (controle, sem teclado).
    fn cycle(&mut self, delta: i32) {
        let set = self.charset();
        let at = self.text.pop().and_then(|c| set.chars().position(|x| x == c.to_ascii_lowercase() || x == c));
        let next = at.map_or(0, |i| wrap_index(i, delta, set.chars().count()));
        self.text.extend(set.chars().nth(next));
    }
}

/// Uma linha pronta: nome à esquerda, valor à direita.
#[derive(Debug, Clone, Default)]
struct Line {
    name: String,
    value: String,
    color: u32,
    /// Amigo dono do avatar (0 = sem imagem), e a inicial e a cor para quando ela falta.
    friend: u64,
    initial: String,
    tint: u32,
}

#[derive(Default)]
struct Lines {
    /// Na ordem de [`CREATE_ROWS`]/[`SEARCH_ROWS`], sem as abas.
    form: Vec<Line>,
    rooms: Vec<Line>,
    identity: String,
    friends: Vec<Line>,
    inbox: Vec<Line>,
    friends_title: String,
    inbox_title: String,
    /// Sala aberta: código e detalhes.
    room_code: String,
    room: Vec<String>,
    /// O que falta para jogar, ou a contagem.
    note: String,
    ready: &'static str,
    info: String,
}

#[derive(Default)]
pub struct OnlineState {
    bg: Option<Tex>,
    tab: Tab,
    /// Foco na barra de amigos.
    side: bool,
    row: usize,
    side_row: usize,
    /// Botão escolhido na linha do amigo ou do pedido.
    action: usize,
    form: Form,
    filter: Filter,
    field: Option<Field>,
    songs: Vec<Entry>,
    weeks: Vec<Entry>,
    /// Salas que passam no filtro (índices de `View::snap.rooms`).
    shown: Vec<usize>,
    in_room: bool,
    room_code: Option<String>,
    /// Segundos da contagem na tela.
    countdown: Option<u32>,
    friends: usize,
    inbox: usize,
    seen: u64,
    seen_notice: u64,
    dirty: bool,
    /// `(texto, é erro)`; vazio = o rodapé explica a linha escolhida.
    status: (String, bool),
    lines: Lines,
    changed: bool,
    wanted: Vec<(u64, PathBuf)>,
    avatars: Vec<(u64, PathBuf, Option<Tex>)>,
}

impl OnlineState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Carrega o fundo no `store` do contrato.
    pub fn load_with(store: &mut dyn TextureStore) -> Self {
        let bg = crate::assets::find_image("menuDesat")
            .and_then(|p| crate::sparrow::load_tex(store, &p).map_err(|e| eprintln!("[online] {e}")).ok());
        Self { bg, ..Self::default() }
    }

    pub fn tab(&self) -> Tab {
        self.tab
    }

    /// Texto do rodapé.
    pub fn status(&self) -> &str {
        if self.status.0.is_empty() { &self.lines.info } else { &self.status.0 }
    }

    /// As preferências mudaram e precisam ser gravadas.
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    pub fn on_enter(&mut self, ctx: &mut MenuContext) {
        crate::mod_hub::trip::forget();
        let base = crate::assets::songs_dir();
        let mut songs = crate::song::discover_songs_with_mods(&base);
        order_by_weeks(&mut songs, &crate::song::active_weeks());
        let weeks: Vec<WeekEntry> = crate::story::active_story_weeks().into_iter().map(|w| WeekEntry::new(w, &base)).collect();
        self.set_library(&songs, &weeks);
        (self.side, self.row, self.side_row, self.action, self.field) = (false, 0, 0, 0, None);
        self.status.0.clear();
        self.dirty = true;
        self.seen_notice = ctx.online.view().notice.id;
        if !ctx.online.close_match() {
            self.say("Voce desistiu da partida.", false);
        }
        ctx.online.set_lobby(true);
        ctx.audio.start_music();
    }

    fn set_library(&mut self, songs: &[SongEntry], weeks: &[WeekEntry]) {
        self.songs = songs.iter().filter_map(Entry::song).collect();
        self.weeks = weeks.iter().filter_map(|w| Entry::week(w, songs)).collect();
        self.form.song = self.form.song.min(self.songs.len().saturating_sub(1));
        self.form.week = self.form.week.min(self.weeks.len().saturating_sub(1));
        self.fix_difficulty();
    }

    // ------------------------------------------------------------ formulário

    fn entry(&self) -> Option<&Entry> {
        match self.form.kind {
            TargetKind::Song => self.songs.get(self.form.song),
            TargetKind::Week => self.weeks.get(self.form.week),
        }
    }

    fn draft(&self) -> Option<Draft> {
        let e = self.entry()?;
        Some(Draft {
            target: Target { kind: self.form.kind, id: e.id.clone(), title: e.title.clone() },
            difficulty: self.form.difficulty,
            mode: self.form.mode,
            public: !self.form.private,
        })
    }

    /// Outra música pode não ter a dificuldade escolhida.
    fn fix_difficulty(&mut self) {
        let Some(has) = self.entry().map(|e| e.difficulties) else { return };
        let order = [self.form.difficulty, Difficulty::Normal, Difficulty::Hard, Difficulty::Easy];
        if let Some(d) = order.into_iter().find(|d| has[d.index()]) {
            self.form.difficulty = d;
        }
    }

    fn shift_difficulty(&mut self, delta: i32) {
        let Some(has) = self.entry().map(|e| e.difficulties) else { return };
        for _ in 0..has.len() {
            self.form.difficulty = self.form.difficulty.shift(delta);
            if has[self.form.difficulty.index()] {
                return;
            }
        }
    }

    /// Leva um desafio para o formulário. `false` = a música não está instalada.
    fn load_target(&mut self, t: &Target, d: Difficulty) -> bool {
        let list = if t.kind == TargetKind::Song { &self.songs } else { &self.weeks };
        let Some(i) = list.iter().position(|e| e.id.eq_ignore_ascii_case(&t.id)) else { return false };
        match t.kind {
            TargetKind::Song => self.form.song = i,
            TargetKind::Week => self.form.week = i,
        }
        (self.form.kind, self.form.difficulty) = (t.kind, d);
        self.fix_difficulty();
        true
    }

    // ------------------------------------------------------------ linhas

    fn main_rows(&self) -> usize {
        match (self.in_room, self.tab) {
            (true, _) => 2,
            (_, Tab::Create) => CREATE_ROWS.len(),
            (_, Tab::Search) => SEARCH_ROWS.len() + self.shown.len(),
        }
    }

    fn main_row(&self, i: usize) -> MainRow {
        match (self.in_room, self.tab) {
            (true, _) => if i == 0 { MainRow::Ready } else { MainRow::LeaveRoom },
            (_, Tab::Create) => CREATE_ROWS.get(i).copied().unwrap_or(MainRow::Tabs),
            (_, Tab::Search) => SEARCH_ROWS.get(i).copied().unwrap_or(MainRow::Room(i.saturating_sub(SEARCH_ROWS.len()))),
        }
    }

    fn side_rows(&self) -> usize {
        2 + self.friends + self.inbox
    }

    fn side_item(&self, i: usize) -> SideRow {
        match i {
            0 => SideRow::Identity,
            1 => SideRow::AddFriend,
            i if i < 2 + self.friends => SideRow::Friend(i - 2),
            i => SideRow::Inbox(i - 2 - self.friends),
        }
    }

    /// Primeira linha visível das listas que rolam.
    fn first_room(&self) -> usize {
        let at = if self.side { 0 } else { self.row.saturating_sub(SEARCH_ROWS.len()) };
        window(self.shown.len(), at, ROOMS_FIT)
    }

    fn first_friend(&self) -> usize {
        let at = if self.side { self.side_row.saturating_sub(2) } else { 0 };
        window(self.friends, at.min(self.friends), FRIENDS_FIT)
    }

    fn first_inbox(&self) -> usize {
        let at = if self.side { self.side_row.saturating_sub(2 + self.friends) } else { 0 };
        window(self.inbox, at, INBOX_FIT)
    }

    /// Onde a linha aparece. `None` = fora da parte visível da lista.
    fn main_area(&self, i: usize) -> Option<Area> {
        let line = |y, h| Some((MAIN_X + PAD, y, MAIN_W - 2.0 * PAD, h));
        match self.main_row(i) {
            MainRow::Tabs => Some((MAIN_X, TOP, MAIN_W, 46.0)),
            MainRow::Ready => line(BOTTOM - 122.0, 50.0),
            MainRow::LeaveRoom => line(BOTTOM - 62.0, 46.0),
            MainRow::Room(r) => {
                let at = r.checked_sub(self.first_room()).filter(|k| *k < ROOMS_FIT)?;
                line(ROOMS_Y + at as f32 * ROOM_ROW, ROOM_ROW - 2.0)
            }
            _ if self.tab == Tab::Create => line(FORM_Y + (i - 1) as f32 * FORM_ROW, FORM_ROW - 10.0),
            _ => line(FORM_Y + (i - 1) as f32 * FILTER_ROW, FILTER_ROW - 4.0),
        }
    }

    fn side_area(&self, i: usize) -> Option<Area> {
        let line = |y, h| Some((SIDE_X + 8.0, y, SIDE_W - 16.0, h));
        match self.side_item(i) {
            SideRow::Identity => line(TOP + 40.0, SIDE_ROW),
            SideRow::AddFriend => line(TOP + 40.0 + SIDE_ROW + 2.0, SIDE_ROW),
            SideRow::Friend(f) => {
                let at = f.checked_sub(self.first_friend()).filter(|k| *k < FRIENDS_FIT)?;
                line(FRIENDS_Y + at as f32 * FRIEND_ROW, FRIEND_ROW - 4.0)
            }
            SideRow::Inbox(p) => {
                let at = p.checked_sub(self.first_inbox()).filter(|k| *k < INBOX_FIT)?;
                line(INBOX_Y + at as f32 * FRIEND_ROW, FRIEND_ROW - 4.0)
            }
        }
    }

    // ------------------------------------------------------------ entrada

    fn say(&mut self, text: &str, bad: bool) {
        self.status.0.clear();
        self.status.0.push_str(&phrase(text));
        self.status.1 = bad;
    }

    /// Uma vez por frame. Nunca espera a rede.
    pub fn update(&mut self, input: &MenuInput, dt: f32, ctx: &mut MenuContext, settings: &mut Settings, save: &SaveData) -> Transition {
        crate::settings::catch_up(settings);
        ctx.online.tick(dt);
        if self.seen != ctx.online.revision() {
            self.follow(&ctx.online);
        }
        if let Some(t) = self.watch_start(ctx) {
            return t;
        }
        let t = if self.field.is_some() { self.type_in(input, ctx) } else { self.keys(input, ctx, settings, save) };
        if std::mem::take(&mut self.dirty) {
            self.rebuild(ctx, save);
        }
        t
    }

    /// Contagem da partida marcada. Perto do começo, pede ao laço principal para carregar a música.
    fn watch_start(&mut self, ctx: &mut MenuContext) -> Option<Transition> {
        let left = ctx.online.starts_in().filter(|_| self.in_room);
        let shown = left.map(|s| s.max(0.0).ceil() as u32);
        if shown != self.countdown {
            self.countdown = shown;
            self.dirty = true;
            if shown.is_some() {
                ctx.audio.play(MenuSfx::Scroll);
            }
        }
        if left? > LOAD_AT {
            return None;
        }
        let spec = &ctx.online.view().snap.room.as_ref()?.spec;
        let difficulty = spec.difficulty;
        let dir = self.songs.iter().find(|e| e.id.eq_ignore_ascii_case(&spec.target.id)).map(|e| e.dir.clone())?;
        if spec.playable().is_err() || !ctx.online.open_match() {
            return None;
        }
        self.field = None;
        self.countdown = None;
        ctx.audio.play(MenuSfx::Confirm);
        // Quem monta a partida usa as regras padrão.
        crate::play::rival_is_next();
        Some(Transition::StartRival { dir, difficulty })
    }

    /// Estado novo do servidor: mantém a sala escolhida mesmo que a lista mude de ordem.
    fn follow(&mut self, online: &Online) {
        let v = online.view();
        self.seen = online.revision();
        self.dirty = true;
        if v.notice.id != self.seen_notice {
            self.seen_notice = v.notice.id;
            self.say(&v.notice.text, v.notice.bad);
        }
        if self.in_room != v.snap.room.is_some() {
            self.in_room = !self.in_room;
            (self.row, self.field) = (0, None);
        }
        (self.friends, self.inbox) = (v.snap.friends.len(), v.snap.inbox.len());
        self.filter_rooms(online);
        self.side_row = self.side_row.min(self.side_rows() - 1);
        self.wanted.clear();
        self.wanted.extend(v.avatars.iter().map(|(id, p)| (*id, p.clone())));
    }

    fn filter_rooms(&mut self, online: &Online) {
        let rooms = &online.view().snap.rooms;
        self.shown = (0..rooms.len()).filter(|i| self.filter.accepts(&rooms[*i])).collect();
        if let (false, Tab::Search, Some(at)) = (self.in_room, self.tab, self.row.checked_sub(SEARCH_ROWS.len())) {
            let same = self.room_code.as_ref().and_then(|c| self.shown.iter().position(|i| rooms[*i].code == *c));
            let at = same.unwrap_or(at.min(self.shown.len().saturating_sub(1)));
            self.row = if self.shown.is_empty() { SEARCH_ROWS.len() - 1 } else { SEARCH_ROWS.len() + at };
        }
        self.remember_room(online);
    }

    fn remember_room(&mut self, online: &Online) {
        self.room_code = match self.main_row(self.row) {
            MainRow::Room(r) => self.room(online, r).map(|r| r.code.clone()),
            _ => None,
        };
    }

    fn room<'a>(&self, online: &'a Online, shown: usize) -> Option<&'a Room> {
        online.view().snap.rooms.get(*self.shown.get(shown)?)
    }

    fn type_in(&mut self, input: &MenuInput, ctx: &mut MenuContext) -> Transition {
        let Some(f) = &mut self.field else { return Transition::Stay };
        let typed = input.text.typed.chars();
        for c in typed {
            f.push(*c);
        }
        if input.text.erase {
            f.text.pop();
        }
        // WASD e Espaço também chegam como direção e confirmação: digitando, só valem como letra.
        if typed.is_empty() {
            if input.vertical() != 0 {
                f.cycle(input.vertical());
            } else if input.right {
                let first = f.charset().chars().next().unwrap_or('A');
                f.push(first);
            } else if input.left {
                f.text.pop();
            }
        }
        let send = input.text.enter || (input.accept && typed.is_empty());
        let quit = input.text.escape || input.tab || (input.back && !input.text.erase);
        if quit {
            self.field = None;
            ctx.audio.play(MenuSfx::Cancel);
        } else if send {
            let op = match parse_code(&f.text) {
                Some(code) if f.code => Op::Join(code),
                None if f.code => {
                    self.say("O codigo tem 6 letras ou numeros.", true);
                    ctx.audio.play(MenuSfx::Cancel);
                    return Transition::Stay;
                }
                _ if f.text.trim().is_empty() => return Transition::Stay,
                _ => Op::AddFriend(f.text.trim().to_string()),
            };
            self.field = None;
            self.request(ctx, op);
        }
        self.dirty = true;
        Transition::Stay
    }

    fn request(&mut self, ctx: &mut MenuContext, op: Op) {
        let link = ctx.online.view().link;
        if ctx.online.send(op) {
            self.say("Enviando...", false);
            ctx.audio.play(MenuSfx::Confirm);
            return;
        }
        match link {
            Link::Offline(why) => self.say(why.why(), true),
            _ => self.say("Aguarde o pedido anterior.", true),
        }
        ctx.audio.play(MenuSfx::Cancel);
    }

    fn keys(&mut self, input: &MenuInput, ctx: &mut MenuContext, settings: &mut Settings, save: &SaveData) -> Transition {
        if input.back {
            ctx.audio.play(MenuSfx::Cancel);
            if self.in_room {
                if !ctx.online.send(Op::Leave) {
                    self.say("Aguarde o pedido anterior.", true);
                }
                return Transition::Stay;
            }
            ctx.online.set_lobby(false);
            return Transition::MainMenu;
        }
        if input.tab {
            self.side = !self.side;
            self.moved(ctx);
        }
        let clicked = self.point(input, ctx);
        let v = input.vertical() + i32::from(input.pointer.wheel);
        if v != 0 {
            let count = if self.side { self.side_rows() } else { self.main_rows() };
            let row = if self.side { &mut self.side_row } else { &mut self.row };
            *row = wrap_index(*row, v.signum(), count);
            self.moved(ctx);
        }
        let h = input.horizontal();
        if h != 0 || input.accept || clicked {
            let accept = input.accept || clicked;
            if self.side {
                self.press_side(h, accept, ctx, settings, save);
            } else {
                self.press_main(h, accept, ctx);
            }
            self.dirty = true;
        }
        Transition::Stay
    }

    fn moved(&mut self, ctx: &mut MenuContext) {
        self.action = 0;
        self.status.0.clear();
        self.remember_room(&ctx.online);
        self.dirty = true;
        ctx.audio.play(MenuSfx::Scroll);
    }

    /// Mouse: o clique escolhe a linha; na linha já escolhida, confirma. `true` = confirmar.
    fn point(&mut self, input: &MenuInput, ctx: &mut MenuContext) -> bool {
        if !input.pointer.click {
            return false;
        }
        let (x, y) = (f32::from(input.pointer.x), f32::from(input.pointer.y));
        let hit = |a: Option<Area>| a.is_some_and(|(ax, ay, w, h)| (ax..ax + w).contains(&x) && (ay..ay + h).contains(&y));
        if let Some(i) = (0..self.main_rows()).find(|i| hit(self.main_area(*i))) {
            if self.main_row(i) == MainRow::Tabs {
                let tab = if x < MAIN_X + MAIN_W / 2.0 { Tab::Create } else { Tab::Search };
                (self.side, self.row) = (false, 0);
                self.set_tab(tab, ctx);
                return false;
            }
            if !self.side && self.row == i {
                return true;
            }
            (self.side, self.row) = (false, i);
            self.moved(ctx);
        } else if let Some(i) = (0..self.side_rows()).find(|i| hit(self.side_area(*i))) {
            if self.side && self.side_row == i {
                return true;
            }
            (self.side, self.side_row) = (true, i);
            self.moved(ctx);
        }
        false
    }

    fn set_tab(&mut self, tab: Tab, ctx: &mut MenuContext) {
        if self.tab != tab {
            self.tab = tab;
            self.moved(ctx);
        }
    }

    fn press_main(&mut self, h: i32, accept: bool, ctx: &mut MenuContext) {
        // Nas linhas de valor, Enter equivale a Direita.
        let step = if h != 0 { h } else { 1 };
        let flip = |m: Mode| if m == Mode::Rival { Mode::Versus } else { Mode::Rival };
        match self.main_row(self.row) {
            MainRow::Tabs => {
                let other = if self.tab == Tab::Create { Tab::Search } else { Tab::Create };
                return self.set_tab(other, ctx);
            }
            MainRow::Kind => {
                self.form.kind = if self.form.kind == TargetKind::Song { TargetKind::Week } else { TargetKind::Song };
                self.fix_difficulty();
            }
            MainRow::Target => {
                match self.form.kind {
                    TargetKind::Song => self.form.song = wrap_index(self.form.song, step, self.songs.len()),
                    TargetKind::Week => self.form.week = wrap_index(self.form.week, step, self.weeks.len()),
                }
                self.fix_difficulty();
            }
            MainRow::Difficulty => self.shift_difficulty(step),
            MainRow::Mode => self.form.mode = flip(self.form.mode),
            MainRow::Visibility => self.form.private = !self.form.private,
            MainRow::Submit if accept => {
                return match self.draft() {
                    Some(d) => self.request(ctx, Op::Create(d)),
                    None => {
                        self.say("Nada para jogar aqui: instale uma musica primeiro.", true);
                        ctx.audio.play(MenuSfx::Cancel);
                    }
                };
            }
            MainRow::Code if accept => {
                self.status.0.clear();
                self.field = Some(Field { code: true, text: String::new() });
            }
            MainRow::FilterMode => {
                self.filter.mode = cycle_option(self.filter.mode, &[Mode::Rival, Mode::Versus], step);
                self.filter_rooms(&ctx.online);
            }
            MainRow::FilterDifficulty => {
                self.filter.difficulty = cycle_option(self.filter.difficulty, &Difficulty::ALL, step);
                self.filter_rooms(&ctx.online);
            }
            MainRow::FilterFree => {
                self.filter.only_free = !self.filter.only_free;
                self.filter_rooms(&ctx.online);
            }
            MainRow::Room(r) if accept => {
                let code = self.room(&ctx.online, r).map(|r| r.code.clone());
                return code.into_iter().for_each(|c| self.request(ctx, Op::Join(c)));
            }
            MainRow::Ready if accept => {
                let late = self.countdown.map(|_| "A partida ja vai comecar. Esc: sair da sala.");
                let why = ctx.online.view().snap.room.as_ref().and_then(|r| r.spec.playable().err()).or(late);
                return match why {
                    None => self.request(ctx, Op::Ready(!am_ready(&ctx.online))),
                    Some(why) => {
                        self.say(why, true);
                        ctx.audio.play(MenuSfx::Cancel);
                    }
                };
            }
            MainRow::LeaveRoom if accept => return self.request(ctx, Op::Leave),
            _ => return,
        }
        ctx.audio.play(MenuSfx::Scroll);
    }

    fn press_side(&mut self, h: i32, accept: bool, ctx: &mut MenuContext, settings: &mut Settings, save: &SaveData) {
        let row = self.side_item(self.side_row);
        if matches!(row, SideRow::Friend(_) | SideRow::Inbox(_)) && h != 0 {
            self.action ^= 1;
            ctx.audio.play(MenuSfx::Scroll);
            return;
        }
        match row {
            SideRow::Identity => {
                if self.in_room {
                    self.say("Saia da sala para trocar de identidade.", true);
                    ctx.audio.play(MenuSfx::Cancel);
                    return;
                }
                settings.online.share_identity = !settings.online.share_identity;
                ctx.online.configure(&settings.online);
                self.changed = true;
                let missing = settings.online.share_identity && ctx.online.account_nick().is_none();
                self.say(if missing { "Falta entrar na conta: Options > LOGIN IN NG." } else { "" }, missing);
                ctx.audio.play(MenuSfx::Confirm);
            }
            SideRow::AddFriend if accept => {
                self.status.0.clear();
                self.field = Some(Field { code: false, text: String::new() });
                ctx.audio.play(MenuSfx::Scroll);
            }
            SideRow::Friend(i) if accept => {
                let Some(friend) = ctx.online.view().snap.friends.get(i).map(|f| f.id) else { return };
                if self.action == 0 {
                    if self.in_room {
                        self.request(ctx, Op::Invite(friend));
                    } else {
                        self.say("Crie uma partida antes de convidar.", true);
                        ctx.audio.play(MenuSfx::Cancel);
                    }
                    return;
                }
                match self.draft().map(|d| (record(save, &d), d)) {
                    Some((score, draft)) if score > 0 => self.request(ctx, Op::Challenge { friend, draft, score }),
                    _ => {
                        self.say("Sem recorde na musica escolhida em Criar partida.", true);
                        ctx.audio.play(MenuSfx::Cancel);
                    }
                }
            }
            SideRow::Inbox(i) if accept => {
                let Some(p) = ctx.online.view().snap.inbox.get(i).cloned() else { return };
                self.answer(p, ctx);
            }
            _ => {}
        }
    }

    fn answer(&mut self, p: Pending, ctx: &mut MenuContext) {
        let accept = self.action == 0;
        match p.kind {
            // Entrar na sala já responde ao convite.
            PendingKind::Invite { code } if accept => return self.request(ctx, Op::Join(code)),
            PendingKind::Challenge { spec, .. } if accept => {
                if !self.load_target(&spec.target, spec.difficulty) {
                    self.say("Voce nao tem a musica deste desafio.", true);
                    ctx.audio.play(MenuSfx::Cancel);
                    return;
                }
                self.tab = Tab::Create;
            }
            _ => {}
        }
        self.request(ctx, Op::Answer { id: p.id, accept });
    }

    // ------------------------------------------------------------ textos

    fn rebuild(&mut self, ctx: &MenuContext, save: &SaveData) {
        let v = ctx.online.view();
        let line = |name: &str, value: String| Line { name: t(name).into(), value, color: WHITE32, ..Line::default() };
        let choice = |s: &str| format!("< {s} >");
        self.lines.form = match self.tab {
            Tab::Create => {
                let song = self.form.kind == TargetKind::Song;
                let empty = t(if song { "nenhuma musica instalada" } else { "nenhuma semana completa" });
                vec![
                    line("Tipo", choice(t(if song { "Musica" } else { "Semana" }))),
                    line(if song { "Musica" } else { "Semana" }, self.entry().map_or(empty.into(), |e| choice(&e.title))),
                    line("Dificuldade", choice(self.form.difficulty.label())),
                    line("Modo", choice(mode_label(self.form.mode))),
                    line("Sala", choice(t(if self.form.private { "Privada (so com codigo)" } else { "Publica" }))),
                    line("CRIAR SALA", String::new()),
                ]
            }
            Tab::Search => {
                let code = match &self.field {
                    Some(f) if f.code => format!("{}_", f.text),
                    _ => t("Enter: digitar").into(),
                };
                vec![
                    line("Entrar por codigo", code),
                    line("Modo", choice(self.filter.mode.map_or(t("Todos"), mode_label))),
                    line("Dificuldade", choice(self.filter.difficulty.map_or(t("Todas"), Difficulty::label))),
                    line("Salas", choice(t(if self.filter.only_free { "So com vaga" } else { "Todas" }))),
                ]
            }
        };
        self.lines.rooms = (0..self.shown.len())
            .filter_map(|i| self.room(&ctx.online, i))
            .map(|r| {
                let goal = &r.spec.target;
                let list = if goal.kind == TargetKind::Song { &self.songs } else { &self.weeks };
                let have = list.iter().any(|e| e.id.eq_ignore_ascii_case(&goal.id));
                let week = if goal.kind == TargetKind::Week { tr("Semana: ", "Week: ") } else { "" };
                let missing = if have { "" } else { tr(" | falta instalar", " | not installed") };
                Line {
                    name: format!("{week}{} [{}]", goal.title, r.spec.difficulty.label()),
                    value: format!("{} | {} | {}/{}{missing}", mode_label(r.spec.mode), r.host, r.players.len(), r.slots),
                    color: if r.free() > 0 && have { WHITE32 } else { DIM32 },
                    ..Line::default()
                }
            })
            .collect();

        self.lines.identity = match (ctx.online.shares_identity(), ctx.online.account_nick()) {
            (true, Some(n)) => format!("< @{n} >"),
            (true, None) => choice(t("Newgrounds (sem login)")),
            (false, _) => choice(t("Convidado")),
        };
        self.lines.friends = v.snap.friends.iter().map(|f| {
            let (value, color) = match f.status {
                Presence::Online => ("online", 0x7CF0_8CFF),
                Presence::Room => (t("em uma sala"), 0xFFD8_66FF),
                Presence::Offline => ("offline", DIM32),
            };
            Line { friend: f.id, ..avatar_line(&f.nick, value.into(), color) }
        }).collect();
        self.lines.inbox = v.snap.inbox.iter().map(|p| {
            let value = match &p.kind {
                PendingKind::Friend => t("quer ser seu amigo").into(),
                PendingKind::Invite { code } => format!("{} {code}", tr("convidou para a sala", "invited you to room")),
                PendingKind::Challenge { spec, score } => format!("{} {}: {score}", spec.target.title, spec.difficulty.label()),
            };
            avatar_line(&p.from, value, GRAY32)
        }).collect();
        self.lines.friends_title = format!("{} ({})", tr("AMIGOS", "FRIENDS"), self.friends);
        self.lines.inbox_title = format!("{} ({})", tr("PEDIDOS", "REQUESTS"), self.inbox);

        self.lines.room.clear();
        self.lines.room_code.clear();
        self.lines.note.clear();
        self.lines.ready = if self.countdown.is_some() {
            "PREPARE-SE"
        } else if am_ready(&ctx.online) {
            "CANCELAR PRONTO"
        } else { "ESTOU PRONTO" };
        if let Some(r) = &v.snap.room {
            self.lines.room_code.push_str(&r.code);
            let kind = t(if r.spec.target.kind == TargetKind::Week { "Semana" } else { "Musica" });
            self.lines.room.extend([
                format!("{kind}: {} [{}]", r.spec.target.title, r.spec.difficulty.label()),
                format!("{}: {} | {}", t("Modo"), mode_label(r.spec.mode), if r.spec.public { tr("Sala publica", "Public room") } else { tr("Sala privada", "Private room") }),
            ]);
            for (i, p) in r.players.iter().enumerate() {
                let you = if v.snap.seat == Some(i) { tr(" (voce)", " (you)") } else { "" };
                let ready = if r.ready.get(i) == Some(&true) { tr("PRONTO", "READY") } else { tr("esperando", "waiting") };
                self.lines.room.push(format!("{p}{you}: {ready}"));
            }
            if r.free() > 0 {
                self.lines.room.push(t("Aguardando outro jogador...").into());
            }
            if let Some((title, text)) = ctx.online.last_result().filter(|_| self.countdown.is_none()) {
                self.lines.room.push(format!("{}: {} {text}", tr("Ultima partida", "Last match"), t(title)));
            }
            let _ = match (r.spec.playable(), self.countdown) {
                (Err(why), _) => write!(self.lines.note, "{}", t(why)),
                (_, Some(s)) => write!(self.lines.note, "{} {s}...", tr("A partida comeca em", "The match starts in")),
                _ if r.playing => write!(self.lines.note, "{}", t("O rival ainda esta tocando a ultima partida.")),
                _ => write!(self.lines.note, "{}", t(ROOM_NOTE)),
            };
        }
        self.write_info(ctx, save);
    }

    /// Rodapé: por que está offline ou o que a linha escolhida faz.
    fn write_info(&mut self, ctx: &MenuContext, save: &SaveData) {
        let mut info = std::mem::take(&mut self.lines.info);
        info.clear();
        let link = ctx.online.view().link;
        let text = if self.field.is_some() {
            ""
        } else if self.side && self.side_row == 0 {
            if ctx.online.shares_identity() && link == Link::Guest && ctx.online.account_nick().is_some() {
                "Seu nick esta em uso em outra sessao neste servidor. Nova tentativa automatica em instantes."
            } else if ctx.online.shares_identity() {
                "Este servidor ve seu nick e id do Newgrounds. Enter: voltar a ser convidado."
            } else {
                "Enter: mostrar seu nick e id do Newgrounds. A sessao e as chaves nunca saem do jogo."
            }
        } else if let Link::Offline(why) = link {
            why.why()
        } else if self.side {
            let friend = matches!(self.side_item(self.side_row), SideRow::Friend(_));
            if let Some(d) = self.draft().filter(|_| friend && self.action == 1) {
                let best = record(save, &d);
                let _ = write!(info, "{} {} {}: {best}", tr("Desafiar com seu recorde em", "Challenge with your record on"), d.target.title, d.difficulty.label());
                ""
            } else if link == Link::Guest {
                "Convidados nao tem lista de amigos: use a identidade do Newgrounds."
            } else {
                ""
            }
        } else {
            match self.main_row(self.row) {
                MainRow::Mode if self.form.mode == Mode::Rival => "Rival: os dois tocam o mesmo lado; vence a maior pontuacao.",
                MainRow::Mode => NO_VERSUS,
                MainRow::Submit => playable(self.form.mode, self.form.kind).err().unwrap_or("Os arquivos da musica sao conferidos antes de entrar."),
                MainRow::Ready => "Sem pausa e sem Game Over: os dois tocam ate o fim.",
                MainRow::Visibility => "Toda sala tem um codigo. As privadas nao aparecem na busca.",
                MainRow::Room(_) => "Os arquivos da musica sao conferidos antes de entrar.",
                _ => "",
            }
        };
        info.push_str(t(text));
        self.lines.info = info;
    }

    // ------------------------------------------------------------ desenho

    /// Antes do [`render`](Self::render): carrega um avatar por vez com a tela aberta e devolve tudo fora dela.
    pub fn sync_avatars(&mut self, store: &mut dyn TextureStore, active: bool) {
        let wanted = &self.wanted;
        self.avatars.retain(|(id, path, tex)| {
            let keep = active && wanted.iter().any(|(i, p)| i == id && p == path);
            if let (false, Some(t)) = (keep, tex) {
                store.release(t.id);
            }
            keep
        });
        if active && let Some((id, path)) = wanted.iter().find(|(id, _)| self.avatars.iter().all(|a| a.0 != *id)) {
            self.avatars.push((*id, path.clone(), crate::mod_thumb::load_file(store, path)));
        }
    }

    /// Desenha agora no macroquad (build padrão).
    pub fn draw(&self, ctx: &MenuContext) {
        crate::gfx::mq::draw_now(|out, m| self.render(ctx, out, m), |slot, args| {
            ctx.draw_legacy(slot, args);
        });
    }

    /// Monta o frame no contrato.
    pub fn render(&self, ctx: &MenuContext, out: &mut RenderList, m: &dyn TextMetrics) {
        let tint = Color::from_rgba(96, 150, 235, 255);
        match self.bg {
            Some(bg) => {
                let s = (VIRTUAL_W / bg.w).max(VIRTUAL_H / bg.h) * 1.1;
                let size = vec2(bg.w, bg.h) * s;
                let p = SpriteParams { dest_size: Some([size.x, size.y]), ..Default::default() };
                out.sprite(bg, (VIRTUAL_W - size.x) / 2.0, (VIRTUAL_H - size.y) / 2.0, c32(tint), &p, Blend::Alpha);
            }
            None => menu_backdrop(out, tint, ctx.time, 0.0),
        }
        ctx.alphabet.draw(out, m, "ONLINE", MAIN_X, 24.0, 60.0, WHITE, 0.0);
        let link = ctx.online.view().link;
        let badge = t(ctx.online.badge());
        text_outlined(out, badge, VIRTUAL_W - MAIN_X, 66.0, 30.0, Color::from_hex(link.color() >> 8), 1.0);
        let w = m.measure(FontId::Ui, 30.0, badge);
        out.circle([VIRTUAL_W - MAIN_X - w - 18.0, 58.0], 10.0, 0x0000_00FF);
        out.circle([VIRTUAL_W - MAIN_X - w - 18.0, 58.0], 7.0, link.color());

        out.rect(MAIN_X, TOP, MAIN_W, BOTTOM - TOP, 0x0000_00B4);
        out.rect(SIDE_X, TOP, SIDE_W, BOTTOM - TOP, 0x0000_00B4);
        if self.in_room {
            self.render_room(out, m);
        } else {
            self.render_tabs(out);
            self.render_form(out, m);
            if self.tab == Tab::Search {
                self.render_rooms(ctx, out, m);
            }
        }
        self.render_side(out, m);
        self.render_footer(out, m);
    }

    fn focus(&self, out: &mut RenderList, side: bool, i: usize, (x, y, w, h): Area) -> bool {
        let row = if side { self.side_row } else { self.row };
        let on = self.side == side && row == i;
        out.rect(x, y, w, h, if on { 0xFFFF_FF2E } else { 0xFFFF_FF0C });
        if on {
            out.rect(x, y, 4.0, h, ACCENT);
        }
        on
    }

    fn render_tabs(&self, out: &mut RenderList) {
        let half = MAIN_W / 2.0;
        for (i, (tab, label)) in [(Tab::Create, "CRIAR PARTIDA"), (Tab::Search, "BUSCAR PARTIDAS")].into_iter().enumerate() {
            let x = MAIN_X + i as f32 * half;
            let on = tab == self.tab;
            let focus = on && !self.side && self.row == 0;
            out.rect(x, TOP, half, 46.0, if focus { 0xFFFF_FF3C } else if on { 0xFFFF_FF20 } else { 0x0000_0050 });
            if on {
                out.rect(x, TOP + 43.0, half, 3.0, ACCENT);
            }
            out.text(FontId::Ui, t(label), x + half / 2.0, TOP + 32.0, 30.0, if on { WHITE32 } else { DIM32 }, Align::Center);
        }
    }

    fn render_form(&self, out: &mut RenderList, m: &dyn TextMetrics) {
        for (k, l) in self.lines.form.iter().enumerate() {
            let i = k + 1;
            let Some(a) = self.main_area(i) else { continue };
            let on = self.focus(out, false, i, a);
            let base = a.1 + a.3 / 2.0 + 9.0;
            if l.value.is_empty() {
                out.rect(a.0, a.1, a.2, a.3, if on { 0x2E8F_D0FF } else { 0x2E8F_D070 });
                out.text(FontId::Ui, &l.name, a.0 + a.2 / 2.0, base, 30.0, WHITE32, Align::Center);
                continue;
            }
            out.text(FontId::Ui, &l.name, a.0 + PAD, base, 26.0, GRAY32, Align::Left);
            let size = fit(m, &l.value, 28.0, a.2 - 260.0);
            out.text(FontId::Ui, &l.value, a.0 + a.2 - PAD, base, size, if on { WHITE32 } else { GRAY32 }, Align::Right);
        }
    }

    fn render_rooms(&self, ctx: &MenuContext, out: &mut RenderList, m: &dyn TextMetrics) {
        if self.shown.is_empty() {
            let text = if ctx.online.view().link == Link::Offline(Offline::Disabled) {
                "Modo Online desativado"
            } else if !ctx.online.view().link.is_up() {
                "Sem conexao: nenhuma sala para mostrar"
            } else if ctx.online.view().snap.rooms.is_empty() {
                "Nenhuma sala aberta agora"
            } else {
                "Nenhuma sala com estes filtros"
            };
            out.text(FontId::Ui, t(text), MAIN_X + MAIN_W / 2.0, ROOMS_Y + 110.0, 28.0, DIM32, Align::Center);
        }
        let first = self.first_room();
        for (r, l) in self.lines.rooms.iter().enumerate().skip(first).take(ROOMS_FIT) {
            let i = SEARCH_ROWS.len() + r;
            let Some(a) = self.main_area(i) else { continue };
            self.focus(out, false, i, a);
            let base = a.1 + 25.0;
            out.text(FontId::Ui, &l.name, a.0 + PAD, base, fit(m, &l.name, 25.0, 360.0), l.color, Align::Left);
            out.text(FontId::Ui, &l.value, a.0 + a.2 - PAD, base, fit(m, &l.value, 22.0, 360.0), GRAY32, Align::Right);
        }
        scrollbar(out, MAIN_X + MAIN_W - 9.0, ROOMS_Y, ROOMS_FIT as f32 * ROOM_ROW, self.shown.len(), first, ROOMS_FIT);
    }

    fn render_room(&self, out: &mut RenderList, m: &dyn TextMetrics) {
        let cx = MAIN_X + MAIN_W / 2.0;
        out.text(FontId::Ui, t("CODIGO DA SALA"), cx, TOP + 50.0, 26.0, GRAY32, Align::Center);
        out.text(FontId::Ui, &self.lines.room_code, cx, TOP + 130.0, 92.0, WHITE32, Align::Center);
        for (i, l) in self.lines.room.iter().enumerate() {
            let y = TOP + 186.0 + i as f32 * 36.0;
            out.text(FontId::Ui, l, cx, y, fit(m, l, 30.0, MAIN_W - 60.0), WHITE32, Align::Center);
        }
        let size = if self.countdown.is_some() { 40.0 } else { 26.0 };
        out.text(FontId::Ui, &self.lines.note, cx, BOTTOM - 142.0, fit(m, &self.lines.note, size, MAIN_W - 60.0), 0xFFD8_66FF, Align::Center);
        for (i, label) in [(0, self.lines.ready), (1, "SAIR DA SALA")] {
            let Some(a) = self.main_area(i) else { continue };
            let on = self.focus(out, false, i, a);
            if i == 0 {
                out.rect(a.0, a.1, a.2, a.3, if on { 0x2E8F_D0FF } else { 0x2E8F_D070 });
            }
            out.text(FontId::Ui, t(label), cx, a.1 + 34.0, 30.0, WHITE32, Align::Center);
        }
    }

    fn render_side(&self, out: &mut RenderList, m: &dyn TextMetrics) {
        out.text(FontId::Ui, &self.lines.friends_title, SIDE_X + PAD, TOP + 30.0, 28.0, WHITE32, Align::Left);
        let typing = self.field.as_ref().filter(|f| !f.code);
        let nick = typing.map_or(t("Enter: digitar nick"), |f| f.text.as_str());
        for (i, name, value) in [(0, "Voce", self.lines.identity.as_str()), (1, "Adicionar", nick)] {
            let Some(a) = self.side_area(i) else { continue };
            self.focus(out, true, i, a);
            out.text(FontId::Ui, t(name), a.0 + 12.0, a.1 + 23.0, 22.0, GRAY32, Align::Left);
            let color = if i == 1 && typing.is_none() { DIM32 } else { WHITE32 };
            out.text(FontId::Ui, value, a.0 + a.2 - 12.0, a.1 + 23.0, fit(m, value, 22.0, a.2 - 120.0), color, Align::Right);
        }
        if self.lines.friends.is_empty() {
            out.text(FontId::Ui, t("Ninguem por aqui ainda"), SIDE_X + SIDE_W / 2.0, FRIENDS_Y + 90.0, 24.0, DIM32, Align::Center);
        }
        for (k, l) in self.lines.friends.iter().enumerate() {
            self.render_person(out, m, 2 + k, l, ["Convidar", "Desafiar"]);
        }
        let first = self.first_friend();
        let h = FRIENDS_FIT as f32 * FRIEND_ROW;
        scrollbar(out, SIDE_X + SIDE_W - 6.0, FRIENDS_Y, h, self.friends, first, FRIENDS_FIT);

        out.text(FontId::Ui, &self.lines.inbox_title, SIDE_X + PAD, INBOX_Y - 12.0, 28.0, WHITE32, Align::Left);
        for (k, l) in self.lines.inbox.iter().enumerate() {
            self.render_person(out, m, 2 + self.friends + k, l, ["Aceitar", "Recusar"]);
        }
        let h = INBOX_FIT as f32 * FRIEND_ROW;
        scrollbar(out, SIDE_X + SIDE_W - 6.0, INBOX_Y, h, self.inbox, self.first_inbox(), INBOX_FIT);
    }

    fn render_person(&self, out: &mut RenderList, m: &dyn TextMetrics, i: usize, l: &Line, actions: [&str; 2]) {
        let Some(a) = self.side_area(i) else { return };
        let on = self.focus(out, true, i, a);
        let side = a.3 - 10.0;
        let (x, y) = (a.0 + 10.0, a.1 + 5.0);
        match self.avatars.iter().find(|a| a.0 == l.friend).and_then(|a| a.2) {
            Some(pic) => {
                let p = SpriteParams { dest_size: Some([side, side]), ..Default::default() };
                out.sprite(pic, x, y, WHITE32, &p, Blend::Alpha);
            }
            None => {
                out.rect(x, y, side, side, l.tint);
                out.text(FontId::Ui, &l.initial, x + side / 2.0, y + 29.0, 32.0, WHITE32, Align::Center);
            }
        }
        let left = x + side + 12.0;
        // Com a linha escolhida, os botões ocupam a direita.
        let room = a.0 + a.2 - left - if on { 112.0 } else { 10.0 };
        out.text(FontId::Ui, &l.name, left, a.1 + 21.0, fit(m, &l.name, 25.0, room), WHITE32, Align::Left);
        out.text(FontId::Ui, &l.value, left, a.1 + 42.0, fit(m, &l.value, 20.0, room), l.color, Align::Left);
        if on {
            for (k, label) in actions.into_iter().enumerate() {
                let (bx, by) = (a.0 + a.2 - 104.0, a.1 + 3.0 + k as f32 * 22.0);
                let picked = k == self.action;
                out.rect(bx, by, 98.0, 21.0, if picked { 0x2E8F_D0FF } else { 0x0000_0070 });
                out.text(FontId::Ui, t(label), bx + 49.0, by + 16.0, 19.0, if picked { WHITE32 } else { GRAY32 }, Align::Center);
            }
        }
    }

    fn render_footer(&self, out: &mut RenderList, m: &dyn TextMetrics) {
        out.rect(0.0, BOTTOM + 12.0, VIRTUAL_W, VIRTUAL_H - BOTTOM - 12.0, 0x0000_0099);
        let text = self.status();
        let color = if self.status.0.is_empty() || !self.status.1 { WHITE32 } else { RED32 };
        out.text(FontId::Ui, text, VIRTUAL_W / 2.0, BOTTOM + 38.0, fit(m, text, 26.0, VIRTUAL_W - 80.0), color, Align::Center);
        let help = match (&self.field, self.side, self.in_room) {
            (Some(_), ..) => HELP_FIELD,
            (_, true, _) => HELP_SIDE,
            (.., true) => HELP_ROOM,
            _ => HELP_MAIN,
        };
        out.text(FontId::Ui, t(help), VIRTUAL_W / 2.0, VIRTUAL_H - 12.0, 21.0, GRAY32, Align::Center);
    }
}

fn am_ready(online: &Online) -> bool {
    let s = &online.view().snap;
    s.room.as_ref().zip(s.seat).is_some_and(|(r, i)| r.ready.get(i) == Some(&true))
}

fn mode_label(m: Mode) -> &'static str {
    match m {
        Mode::Rival => "Rival",
        Mode::Versus => "Versus",
    }
}

fn avatar_line(nick: &str, value: String, color: u32) -> Line {
    let c = song_color(nick);
    Line {
        name: nick.into(),
        value,
        color,
        friend: 0,
        initial: nick.chars().next().unwrap_or('?').to_uppercase().collect(),
        tint: c32(Color::new(c.r * 0.7, c.g * 0.7, c.b * 0.7, 1.0)),
    }
}

/// Meu recorde na partida montada (0 = nenhum).
fn record(save: &SaveData, d: &Draft) -> i64 {
    match d.target.kind {
        TargetKind::Song => save.song_score(&d.target.id, d.difficulty),
        TargetKind::Week => save.week_score(&d.target.id, d.difficulty),
    }
}

/// `None` -> primeira -> ... -> última -> `None`.
fn cycle_option<T: Copy + PartialEq>(now: Option<T>, all: &[T], delta: i32) -> Option<T> {
    let at = now.and_then(|n| all.iter().position(|x| *x == n)).map_or(0, |i| i + 1);
    wrap_index(at, delta, all.len() + 1).checked_sub(1).and_then(|i| all.get(i)).copied()
}

/// Primeira linha de uma lista que rola, com a escolhida perto do meio.
fn window(count: usize, selected: usize, fits: usize) -> usize {
    if count <= fits { 0 } else { selected.saturating_sub(fits / 2).min(count - fits) }
}

fn scrollbar(out: &mut RenderList, x: f32, y: f32, h: f32, count: usize, first: usize, fits: usize) {
    if count > fits {
        let bar = (h * fits as f32 / count as f32).max(20.0);
        out.rect(x, y, 4.0, h, 0xFFFF_FF26);
        out.rect(x, y + (h - bar) * first as f32 / (count - fits) as f32, 4.0, bar, 0xFFFF_FFCC);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::MenuAudio;
    use crate::gfx::LOGICAL_HD;
    use crate::online::protocol::{Friend, GameInfo, RivalState, RoomSpec, Snapshot};
    use crate::online::{Notice, OnlineConfig, View};
    use std::time::{Duration, Instant};

    struct Mono;
    impl TextMetrics for Mono {
        fn measure(&self, _: FontId, size: f32, s: &str) -> f32 {
            s.chars().count() as f32 * size * 0.5
        }
    }

    struct Rig {
        s: OnlineState,
        ctx: MenuContext,
        settings: Settings,
        save: SaveData,
    }

    fn entry(id: &str, difficulties: [bool; 3]) -> Entry {
        Entry { id: id.into(), title: id.to_uppercase(), difficulties, dir: PathBuf::from(id) }
    }

    fn room(code: &str, song: &str, difficulty: Difficulty, mode: Mode, players: usize) -> Room {
        let target = Target { kind: TargetKind::Song, id: song.into(), title: song.into() };
        let spec = RoomSpec { target, difficulty, mode, public: true, hash: "h".into() };
        Room { code: code.into(), host: "ana".into(), spec, players: vec!["ana".into(); players], slots: 2, ready: vec![false; players], playing: false }
    }

    impl Rig {
        fn new(view: View) -> Self {
            let mut ctx = MenuContext::new(MenuAudio::silent());
            ctx.online = Online::fake(view);
            let mut r = Self { s: OnlineState::new(), ctx, settings: Settings::default(), save: SaveData::default() };
            r.s.songs = vec![entry("bopeebo", [true; 3]), entry("fresh", [false, true, false]), entry("south", [true, false, true])];
            r.s.weeks = vec![entry("week1", [true; 3])];
            r.frame(|_| {});
            r
        }

        fn frame(&mut self, f: impl FnOnce(&mut MenuInput)) -> Transition {
            let mut i = MenuInput::default();
            f(&mut i);
            self.s.update(&i, 0.016, &mut self.ctx, &mut self.settings, &self.save)
        }

        fn down(&mut self, n: usize) {
            (0..n).for_each(|_| drop(self.frame(|i| i.down = true)));
        }

        fn typed(&mut self, text: &str) {
            for c in text.chars() {
                // Como no teclado de verdade: W/A/S/D e Espaço também viram direção e confirmação.
                self.frame(|i| {
                    i.text.typed.push(c);
                    (i.up, i.left, i.down, i.right) = (c == 'w', c == 'a', c == 's', c == 'd');
                    i.accept = c == ' ';
                });
            }
        }

        fn set(&mut self, view: View) {
            let revision = self.ctx.online.revision();
            self.ctx.online = Online::fake(view);
            // Um estado novo sempre muda a revisão.
            self.s.seen = u64::MAX - revision;
            self.frame(|_| {});
        }
    }

    fn up(snap: Snapshot) -> View {
        View { link: Link::Guest, me: "Convidado-1".into(), snap, ..View::default() }
    }

    fn rooms() -> Snapshot {
        Snapshot {
            rooms: vec![
                room("AAAAAA", "bopeebo", Difficulty::Hard, Mode::Rival, 1),
                room("BBBBBB", "fresh", Difficulty::Normal, Mode::Versus, 2),
                room("CCCCCC", "outra", Difficulty::Hard, Mode::Versus, 1),
            ],
            ..Snapshot::default()
        }
    }

    #[test]
    fn tabs_switch_and_keep_what_was_chosen() {
        let mut r = Rig::new(up(rooms()));
        assert_eq!((r.s.tab(), r.s.main_row(r.s.row)), (Tab::Create, MainRow::Tabs));
        // Música sem Hard/Easy ajusta a dificuldade, e a troca pula as que não existem.
        r.down(2);
        r.frame(|i| i.right = true);
        assert_eq!((r.s.form.song, r.s.form.difficulty), (1, Difficulty::Normal));
        r.frame(|i| i.right = true);
        assert_eq!(r.s.form.difficulty, Difficulty::Hard);
        r.down(1);
        r.frame(|i| i.right = true);
        assert_eq!(r.s.form.difficulty, Difficulty::Easy);
        r.down(2);
        r.frame(|i| i.accept = true);
        let d = r.s.draft().expect("partida");
        assert_eq!((d.target.id.as_str(), d.difficulty, d.public), ("south", Difficulty::Easy, false));
        // Ida e volta entre as abas preserva o formulário; o foco volta para as abas pela volta da lista.
        r.down(2);
        assert_eq!(r.s.main_row(r.s.row), MainRow::Tabs);
        r.frame(|i| i.right = true);
        assert_eq!((r.s.tab(), r.s.lines.rooms.len()), (Tab::Search, 3));
        r.frame(|i| i.left = true);
        assert_eq!((r.s.tab(), r.s.draft()), (Tab::Create, Some(d)));
    }

    #[test]
    fn filters_and_the_chosen_room_survive_a_refresh() {
        let mut r = Rig::new(up(rooms()));
        r.frame(|i| i.right = true);
        r.down(4);
        r.frame(|i| i.accept = true);
        assert_eq!(r.s.shown, [0, 2]);
        // Sem a música instalada a linha avisa.
        assert!(r.s.lines.rooms[1].value.contains("falta instalar") && !r.s.lines.rooms[0].value.contains("falta"));
        r.down(2);
        assert_eq!(r.s.room_code.as_deref(), Some("CCCCCC"));
        let mut other = rooms();
        other.rooms.reverse();
        r.set(up(other));
        assert_eq!((r.s.room_code.as_deref(), r.s.main_row(r.s.row)), (Some("CCCCCC"), MainRow::Room(0)));
        // A lista esvaziou: o foco volta para os filtros.
        r.set(up(Snapshot::default()));
        assert_eq!(r.s.main_row(r.s.row), MainRow::FilterFree);
        // Por modo e dificuldade.
        r.s.filter = Filter { mode: Some(Mode::Versus), difficulty: Some(Difficulty::Hard), only_free: false };
        r.set(up(rooms()));
        assert_eq!(r.s.shown, [2]);
    }

    #[test]
    fn offline_still_opens_explains_and_leaves_with_esc() {
        let disabled = OnlineConfig { enabled: false, server: "https://a.b".into(), ..Default::default() };
        // Sem `configure`: não depende de haver servidor oficial, nem usa a rede.
        for why in [Offline::Disabled, Offline::NoServer, Offline::Official, Offline::Version(std::cmp::Ordering::Greater)] {
            let mut r = Rig::new(View { link: Link::Offline(why), ..View::default() });
            if why == Offline::Disabled {
                r.ctx.online = Online::default();
                r.ctx.online.configure(&disabled);
            }
            r.s.on_enter(&mut r.ctx);
            r.s.songs = vec![entry("bopeebo", [true; 3])];
            r.frame(|_| {});
            assert_eq!(r.s.status(), why.why());
            r.frame(|i| i.up = true);
            assert_eq!(r.s.main_row(r.s.row), MainRow::Submit);
            assert_eq!(r.frame(|i| i.accept = true), Transition::Stay);
            assert!(r.s.status.1 && r.s.status() == why.why());
            let mut out = RenderList::default();
            for tab in [Tab::Create, Tab::Search] {
                r.s.tab = tab;
                out.begin(LOGICAL_HD);
                r.s.render(&r.ctx, &mut out, &Mono);
                assert!(out.len() > 20 && out.skipped() == 0);
            }
            assert_eq!(r.frame(|i| i.back = true), Transition::MainMenu);
        }
    }

    #[test]
    fn code_field_works_with_keyboard_and_with_a_gamepad() {
        let mut r = Rig::new(up(Snapshot::default()));
        r.frame(|i| i.right = true);
        r.down(1);
        r.frame(|i| i.accept = true);
        r.typed("wasd o!");
        assert_eq!(r.s.field.as_ref().map(|f| f.text.as_str()), Some("WASD"));
        // Backspace apaga em vez de voltar.
        r.frame(|i| (i.back, i.text.erase) = (true, true));
        assert_eq!(r.s.field.as_ref().map(|f| f.text.as_str()), Some("WAS"));
        r.frame(|i| (i.accept, i.text.enter) = (true, true));
        assert!(r.s.status.1 && r.s.field.is_some());
        // Controle: Dir cria a letra, Cima/Baixo trocam, B desiste e o Esc seguinte sai.
        r.frame(|i| i.right = true);
        r.frame(|i| i.down = true);
        assert_eq!(r.s.field.as_ref().map(|f| f.text.as_str()), Some("WASB"));
        assert_eq!(r.frame(|i| i.back = true), Transition::Stay);
        assert!(r.s.field.is_none());
        assert_eq!(r.frame(|i| i.back = true), Transition::MainMenu);
    }

    #[test]
    fn identity_toggle_is_saved_and_friends_need_a_room_or_a_record() {
        let friend = Friend { id: 7, nick: "bia".into(), status: Presence::Online, avatar: String::new() };
        let invite = Pending { id: 1, from: "leo".into(), kind: PendingKind::Friend };
        let mut r = Rig::new(up(Snapshot { friends: vec![friend], inbox: vec![invite], ..Default::default() }));
        r.frame(|i| i.tab = true);
        assert!(r.s.side && r.s.side_item(r.s.side_row) == SideRow::Identity);
        r.frame(|i| i.accept = true);
        assert!(r.settings.online.share_identity && r.s.take_changed() && !r.s.take_changed());
        assert!(r.s.status().contains("LOGIN IN NG"));
        // `configure` com a identidade nova não mexe no estado; volta ao falso para seguir.
        let friend = Friend { id: 7, nick: "bia".into(), status: Presence::Online, avatar: String::new() };
        r.set(up(Snapshot { friends: vec![friend], ..Default::default() }));
        r.down(2);
        assert_eq!(r.s.side_item(r.s.side_row), SideRow::Friend(0));
        r.frame(|i| i.accept = true);
        assert_eq!(r.s.status(), "Crie uma partida antes de convidar.");
        r.frame(|i| i.right = true);
        r.frame(|i| i.accept = true);
        assert!(r.s.status().starts_with("Sem recorde"));
        r.save.submit_song("bopeebo", Difficulty::Normal, 500);
        r.frame(|i| i.tab = true);
        r.frame(|i| i.tab = true);
        r.frame(|i| i.right = true);
        assert!(r.s.status().ends_with("BOPEEBO NORMAL: 500"), "{}", r.s.status());
    }

    #[test]
    fn an_open_room_replaces_the_tabs_and_esc_leaves_it_first() {
        let mine = Snapshot { room: Some(room("AAAAAA", "bopeebo", Difficulty::Hard, Mode::Rival, 1)), ..rooms() };
        let mut v = up(mine);
        v.notice = Notice { id: 1, text: "Sala AAAAAA criada.".into(), bad: false };
        let mut r = Rig::new(v);
        assert_eq!((r.s.main_rows(), r.s.main_row(0), r.s.main_row(1)), (2, MainRow::Ready, MainRow::LeaveRoom));
        assert_eq!((r.s.status(), r.s.lines.room_code.as_str()), ("Sala AAAAAA criada.", "AAAAAA"));
        assert_eq!(r.frame(|i| i.back = true), Transition::Stay);
        r.set(up(rooms()));
        assert_eq!(r.s.main_row(0), MainRow::Tabs);
        assert_eq!(r.frame(|i| i.back = true), Transition::MainMenu);
    }

    fn marked(mode: Mode, left_ms: u64) -> View {
        let mut mine = room("AAAAAA", "bopeebo", Difficulty::Hard, mode, 2);
        mine.ready = vec![true, false];
        let game = GameInfo { id: 3, starts_in_ms: 0, rival: "bia".into(), state: RivalState::default() };
        let mut v = up(Snapshot { room: Some(mine), seat: Some(0), game: Some(game), ..Snapshot::default() });
        v.start = Some((3, Instant::now() + Duration::from_millis(left_ms)));
        v
    }

    #[test]
    fn the_countdown_shows_and_then_starts_the_same_song_once() {
        let mut r = Rig::new(marked(Mode::Rival, 5500));
        assert_eq!((r.s.lines.note.as_str(), r.s.lines.ready), ("A partida comeca em 6...", "PREPARE-SE"));
        r.frame(|i| i.accept = true);
        assert!(r.s.status().starts_with("A partida ja vai comecar"));
        assert!(r.s.lines.room.iter().any(|l| l == "ana (voce): PRONTO") && r.s.lines.room.iter().any(|l| l == "ana: esperando"));
        r.ctx.online = Online::fake(marked(Mode::Rival, 2000));
        let t = r.frame(|_| {});
        assert_eq!(t, Transition::StartRival { dir: PathBuf::from("bopeebo"), difficulty: Difficulty::Hard });
        assert!(r.ctx.online.in_match());
        // De volta à sala, a mesma partida não abre outra vez.
        r.ctx.online.close_match();
        assert_eq!(r.frame(|_| {}), Transition::Stay);
    }

    #[test]
    fn versus_says_it_is_not_ready_and_never_starts() {
        let mut r = Rig::new(marked(Mode::Versus, 1000));
        assert_eq!(r.frame(|i| i.accept = true), Transition::Stay);
        assert_eq!((r.s.status(), r.s.lines.note.as_str()), (NO_VERSUS, NO_VERSUS));
        assert!(!r.ctx.online.in_match());
        // Também antes de criar a sala.
        let mut r = Rig::new(up(Snapshot::default()));
        r.s.form.mode = Mode::Versus;
        r.down(4);
        assert_eq!(r.s.status(), NO_VERSUS);
        r.down(2);
        assert_eq!(r.s.status(), NO_VERSUS);
    }

    #[test]
    fn drawing_does_not_grow_after_warming_up_and_everything_fits() {
        let mut snap = rooms();
        snap.rooms = (0..40).map(|_| room("AAAAAA", "bopeebo", Difficulty::Hard, Mode::Rival, 1)).collect();
        snap.friends = (0..30).map(|id| Friend { id, nick: format!("amigo{id}"), status: Presence::Room, avatar: String::new() }).collect();
        snap.inbox = (0..9).map(|id| Pending { id, from: "x".into(), kind: PendingKind::Friend }).collect();
        let mut r = Rig::new(up(snap));
        r.frame(|i| i.right = true);
        // A linha escolhida está sempre visível, nas duas colunas.
        for side in [false, true] {
            r.s.side = side;
            let count = if side { r.s.side_rows() } else { r.s.main_rows() };
            for i in 0..count {
                if side { r.s.side_row = i } else { r.s.row = i }
                let (_, y, _, h) = if side { r.s.side_area(i) } else { r.s.main_area(i) }.expect("visível");
                assert!(y >= TOP && y + h <= BOTTOM, "{side} {i}: {y}");
            }
        }
        let mut out = RenderList::default();
        out.begin(LOGICAL_HD);
        r.s.render(&r.ctx, &mut out, &Mono);
        let caps = out.capacities();
        for _ in 0..3 {
            out.begin(LOGICAL_HD);
            r.s.render(&r.ctx, &mut out, &Mono);
        }
        assert_eq!(out.capacities(), caps);
    }
}
