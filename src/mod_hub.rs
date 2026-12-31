//! Os menus próprios de um mod: semanas (cartuchos), loja, lista de músicas com o que já se abriu, fichas dos personagens (a Pokédex do
//! mod, por exemplo), um mapa por onde se anda até elas ([`map`]) e alguém que aparece com uma oferta.
//!
//! Não roda os estados dele: a engine tem estas telas, e `data/screens.json` ([`data`]) diz onde o mod guarda os textos, os
//! preços e a arte de cada uma. Abre-se pelo menu de mods ([`crate::mods_menu`]), e uma tela que falhe não leva nada junto: sem o
//! arquivo não há menu do mod, sem uma imagem fica um quadro no lugar, e voltar leva sempre ao menu da engine.
//!
//! A tela só usa o contrato [`crate::gfx`], como as outras. A arte é recortada das folhas numa thread ([`art`]).

pub mod art;
pub mod data;
pub mod map;
pub mod trip;

use crate::assets::ModOwner;
use crate::audio::MenuSfx;
use crate::gfx::{Align, FontId, RenderList, Tex, TextMetrics, TextureStore};
use crate::i18n::t;
use crate::menu::{wrap_index, MenuContext, MenuInput, Transition};
use crate::mod_identity::Identity;
use crate::play::SongPick;
use crate::render::{VIRTUAL_H, VIRTUAL_W};
use crate::settings::tr;
use crate::song::Difficulty;
use art::{Gallery, Wish};
use data::{played_songs, Art, Book, Content, Progress, Refusal, Unlock};
use map::Walker;
use kira::sound::static_sound::StaticSoundHandle;
use kira::Tween;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

const FONT: FontId = FontId::Mod(0);
/// Altura da faixa branca de cima.
const BAR: f32 = VIRTUAL_H / 7.0;
const INK: u32 = 0x1111_11FF;
const WHITE: u32 = 0xFFFF_FFFF;
const GRAY: u32 = 0x8888_88FF;
/// Letras por segundo da fala do vendedor, e quanto a confirmação de uma música espera.
const LETTERS_PER_S: f32 = 25.0;
const LEAVE_S: f32 = 0.7;
/// Colunas da vitrine.
const SHELF: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Home,
    Weeks,
    Shop,
    Songs,
    Dex,
    /// Alguém com uma oferta ([`data::Encounter`]).
    Talk,
    Map,
    Credits,
}

/// Quantas telas há.
const PAGES: usize = 8;

impl Page {
    fn label(self) -> &'static str {
        match self {
            Self::Home => "",
            Self::Weeks => tr("HISTORIA", "STORY"),
            Self::Shop => tr("LOJA", "SHOP"),
            Self::Songs => tr("MUSICAS", "SONGS"),
            Self::Dex => "POKEDEX",
            Self::Talk => tr("VISITA", "VISITOR"),
            Self::Map => tr("MAPA", "MAP"),
            Self::Credits => tr("CREDITOS", "CREDITS"),
        }
    }
}

/// Onde se está na loja.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Counter {
    /// Comprar, vender ou sair.
    Door,
    /// Escolhendo na vitrine; `true` = perguntou se é isso mesmo.
    Shelf(Deal, bool),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Deal {
    Buy,
    Sell,
}

/// O que a tela pede a quem a abriu.
#[derive(Debug, Clone, PartialEq)]
pub enum HubAction {
    Stay,
    Close,
    /// Uma música ou uma semana ([`Transition::StartSong`], [`Transition::StartWeek`]).
    Start(Transition),
}

pub struct ModHub {
    content: Content,
    who: Identity,
    progress: Progress,
    book: Book,
    /// Grava o progresso (desligado nos testes).
    live: bool,
    page: Page,
    pages: Vec<Page>,
    /// Cursor de cada tela, na ordem de [`Page`].
    at: [usize; PAGES],
    counter: Counter,
    /// A ficha aberta na página de texto.
    reading: bool,
    walker: Walker,
    /// A tela de agora foi aberta pelo mapa: sair dela volta para ele.
    from_map: bool,
    /// Lendo uma placa do mapa.
    sign: bool,
    /// Um lugar acabou de acontecer: só se anda de novo depois de soltar as teclas.
    halted: bool,
    /// Em que fala o encontro está, e o que se respondeu a ele.
    line: usize,
    answer: Option<bool>,
    said: String,
    said_for: f32,
    time: f32,
    leaving: Option<(f32, Transition)>,
    gallery: Gallery,
    /// Imagens pequenas da moldura das telas, por caminho: a página a que pertencem muda com [`Self::page`].
    frames: Vec<(String, Option<Tex>)>,
    font_ready: bool,
    sound: Option<(PathBuf, StaticSoundHandle)>,
    dice: u32,
    money_text: String,
    message: &'static str,
    /// Com quem se joga a música sob o cursor, quando há escolha (as dificuldades dela), e qual está escolhida.
    roles: Vec<String>,
    role: usize,
}

impl ModHub {
    /// Os menus do mod `of`. `None` = ele não tem, ou nada deles se lê.
    pub fn open(of: &ModOwner) -> Option<Self> {
        let content = Content::load(&of.dir)?;
        let who = Identity::from(of);
        let mut progress = Progress::load();
        let played = who.clone();
        let book = progress.book(&who, &content.file, || played_songs(&played)).clone();
        Some(Self { live: true, ..Self::with(content, who, progress, book) })
    }

    /// Sem disco (testes).
    pub fn detached(content: Content, book: Book) -> Self {
        Self::with(content, Identity::default(), Progress::default(), book)
    }

    fn with(content: Content, who: Identity, progress: Progress, book: Book) -> Self {
        let mut s = Self {
            pages: Vec::new(),
            content,
            who,
            progress,
            book,
            live: false,
            page: Page::Home,
            at: [0; PAGES],
            counter: Counter::Door,
            reading: false,
            walker: Walker::at([0, 0]),
            from_map: false,
            sign: false,
            halted: false,
            line: 0,
            answer: None,
            said: String::new(),
            said_for: 0.0,
            time: 0.0,
            leaving: None,
            gallery: Gallery::default(),
            frames: Vec::new(),
            font_ready: false,
            sound: None,
            dice: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.subsec_nanos() | 1),
            money_text: String::new(),
            message: "",
            roles: Vec::new(),
            role: 0,
        };
        s.count_money();
        if let Some(m) = &s.content.file.map {
            s.walker = Walker::at(m.start);
        }
        s.list_pages();
        s.meet();
        s
    }

    /// As telas que há para abrir agora.
    fn list_pages(&mut self) {
        let c = &self.content;
        let waits = c.file.encounter.as_ref().is_some_and(|e| self.book.awaited(e));
        let all = [
            (Page::Weeks, !c.weeks.is_empty()),
            (Page::Shop, !c.items.is_empty()),
            (Page::Songs, !c.songs.is_empty()),
            (Page::Dex, !c.entries.is_empty()),
            (Page::Talk, waits),
            (Page::Map, c.file.map.is_some()),
            // Sem nenhum nome ela abre do mesmo jeito, e diz isso.
            (Page::Credits, c.file.credits.is_some()),
        ];
        self.pages.clear();
        self.pages.extend(all.into_iter().filter(|p| p.1).map(|p| p.0));
        let home = &mut self.at[Page::Home as usize];
        *home = (*home).min(self.pages.len());
    }

    /// Quem espera pelo jogador aparece sozinho na primeira vez.
    fn meet(&mut self) {
        if !self.book.met && self.pages.contains(&Page::Talk) {
            self.enter(Page::Talk);
        }
    }

    /// Onde se está, para voltar depois ([`trip`]).
    pub fn place(&self, folder: &str) -> trip::Place {
        trip::Place { folder: folder.to_owned(), page: self.page, at: self.at, tile: self.walker.tile, from_map: self.from_map }
    }

    /// Volta para onde se estava, se a tela ainda existe. Um encontro à espera vem antes.
    pub fn go_to(&mut self, p: &trip::Place) {
        self.at = p.at;
        self.walker = Walker::at(p.tile);
        if self.page == Page::Talk {
            self.from_map = p.page == Page::Map;
        } else if self.pages.contains(&p.page) {
            self.enter(p.page);
            self.from_map = p.from_map;
        }
        let rows = self.rows();
        let i = &mut self.at[self.page as usize];
        *i = (*i).min(rows.saturating_sub(1));
    }

    /// O que está escrito agora na fala do vendedor, do encontro ou de uma placa.
    pub fn said(&self) -> &str {
        &self.said
    }

    /// A casa do mapa em que se está.
    pub fn standing(&self) -> [i32; 2] {
        self.walker.tile
    }

    pub fn page(&self) -> Page {
        self.page
    }

    pub fn book(&self) -> &Book {
        &self.book
    }

    pub fn content(&self) -> &Content {
        &self.content
    }

    /// O item sob o cursor da tela atual.
    pub fn selected(&self) -> usize {
        self.at[self.page as usize]
    }

    /// Bytes de arte na placa.
    pub fn bytes(&self) -> usize {
        self.gallery.bytes() + self.frames.iter().filter_map(|f| f.1).map(|t| (t.w * t.h * 4.0) as usize).sum::<usize>()
    }

    /// Ainda há arte a caminho?
    pub fn loading(&self) -> bool {
        self.gallery.busy()
    }

    fn count_money(&mut self) {
        self.money_text.clear();
        let _ = write!(self.money_text, "$ {}", self.book.money);
    }

    /// Leva o que mudou para o disco.
    fn keep(&mut self) {
        self.count_money();
        self.list_pages();
        if self.live {
            *self.progress.book(&self.who, &self.content.file, Vec::new) = self.book.clone();
            if !self.progress.save() {
                self.message = "Nao foi possivel gravar o progresso (o motivo esta no terminal).";
            }
        }
    }

    /// Voltou de uma música: o que ela rendeu já está no disco.
    pub fn refresh(&mut self) {
        if self.live {
            self.progress = Progress::load();
            self.book = self.progress.book(&self.who, &self.content.file, Vec::new).clone();
            self.count_money();
        }
        self.leaving = None;
        self.list_pages();
        self.meet();
    }

    fn pick(&mut self, of: impl Fn(&data::Lines) -> &Vec<String>, or: &str) {
        self.dice = self.dice.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let all = of(&self.content.lines);
        let line = if all.is_empty() { or } else { &all[(self.dice >> 8) as usize % all.len()] };
        let line = line.to_owned();
        self.say(line);
    }

    fn say(&mut self, line: String) {
        (self.said, self.said_for) = (line, 0.0);
    }

    fn enter(&mut self, page: Page) {
        (self.page, self.counter, self.reading, self.sign, self.message) = (page, Counter::Door, false, false, "");
        match page {
            Page::Shop => self.pick(|l| &l.idle, "..."),
            Page::Songs => {
                // Vista na lista, deixa de ser novidade; a marca some na próxima visita.
                let seen = self.book.songs.values_mut().fold(false, |any, s| std::mem::replace(s, Unlock::Open) == Unlock::New || any);
                if seen {
                    self.keep();
                }
                self.list_roles();
            }
            Page::Talk => {
                (self.line, self.answer) = (0, None);
                self.at[Page::Talk as usize] = 0;
                let first = self.content.file.encounter.as_ref().and_then(|e| e.lines.first()).cloned().unwrap_or_default();
                self.say(first);
            }
            _ => {}
        }
    }

    /// Sai da tela de agora para quem a abriu.
    fn go_back(&mut self) {
        let to = if std::mem::take(&mut self.from_map) { Page::Map } else { Page::Home };
        self.enter(to);
    }

    /// As opções do balcão, na ordem. `None` = sair.
    fn door(&self) -> &'static [Option<Deal>] {
        let sells = self.content.file.shop.as_ref().is_some_and(|s| s.sell.is_some());
        if sells { &[Some(Deal::Buy), Some(Deal::Sell), None] } else { &[Some(Deal::Buy), None] }
    }

    /// A fala ainda está saindo?
    fn talking(&self) -> bool {
        ((self.said_for * LETTERS_PER_S) as usize) < self.said.chars().count()
    }

    /// Toca um som do mod.
    fn sound_of(&self, name: &str, ctx: &mut MenuContext) {
        if name.is_empty() || !self.live {
            return;
        }
        let found = self.content.find(&format!("sounds/{name}.ogg")).ok_or_else(|| "não existe".to_owned()).and_then(|p| crate::audio::decode_tolerant(&p));
        match found {
            Ok(d) => drop(ctx.audio.play_clip(d)),
            Err(e) => crate::song::warn_once(format!("[hub] WARN som=\"{name}\" motivo=\"{e}\" ação=\"sem ele\"")),
        }
    }

    /// Os cartuchos que se veem: os que se tem e, no fim, os que estão escondidos.
    fn shown_weeks(&self) -> Vec<usize> {
        let has = |i: &usize| self.book.weeks.contains(&self.content.weeks[*i].rule.id);
        let all = 0..self.content.weeks.len();
        all.clone().filter(has).chain(all.filter(|i| !has(i) && self.content.weeks[*i].rule.hidden)).collect()
    }

    fn rows(&self) -> usize {
        match self.page {
            Page::Home => self.pages.len() + 1,
            Page::Weeks => self.shown_weeks().len(),
            Page::Shop if self.counter == Counter::Door => self.door().len(),
            Page::Shop => self.content.items.len(),
            Page::Songs => self.content.songs.len(),
            Page::Dex => self.content.entries.len(),
            Page::Talk => 2,
            Page::Map => 0,
            Page::Credits => self.content.credits.len(),
        }
    }

    fn step(&mut self, by: i32, ctx: &mut MenuContext) {
        let n = self.rows();
        if by != 0 && n > 1 {
            let i = &mut self.at[self.page as usize];
            *i = wrap_index((*i).min(n - 1), by, n);
            ctx.audio.play(MenuSfx::Scroll);
        }
    }

    /// As escolhas da música sob o cursor.
    fn list_roles(&mut self) {
        self.role = 0;
        self.roles.clear();
        let song = self.content.songs.get(self.at[Page::Songs as usize]).filter(|s| self.book.has_song(&s.0));
        if let Some(dir) = song.and_then(|s| self.content.song_dir(&s.0)) {
            self.roles = crate::song::available_difficulties(&dir);
            self.role = self.roles.iter().position(|r| r.eq_ignore_ascii_case(self.difficulty().as_str())).unwrap_or(0);
        }
    }

    fn difficulty(&self) -> Difficulty {
        Difficulty::parse(&self.content.file.difficulty).unwrap_or(Difficulty::Hard)
    }

    fn refuse(&mut self, why: &'static str, ctx: &mut MenuContext) {
        self.message = why;
        ctx.audio.play(MenuSfx::Cancel);
    }

    /// Quem diz é o vendedor, no balão dele: a faixa de aviso taparia a porta da loja.
    fn not_for_sale(&mut self, ctx: &mut MenuContext) {
        self.say(t("So se vende o que foi comprado aqui.").to_owned());
        ctx.audio.play(MenuSfx::Cancel);
    }

    fn leave(&mut self, to: Transition, ctx: &mut MenuContext) {
        self.leaving = Some((LEAVE_S, to));
        ctx.audio.play(MenuSfx::Confirm);
    }

    pub fn update(&mut self, input: &MenuInput, dt: f32, ctx: &mut MenuContext) -> HubAction {
        self.time += dt;
        self.said_for += dt;
        self.follow_music(ctx);
        if let Some((left, _)) = &mut self.leaving {
            *left -= dt;
            if *left > 0.0 {
                return HubAction::Stay;
            }
            self.hush();
            return self.leaving.take().map_or(HubAction::Stay, |(_, t)| HubAction::Start(t));
        }
        let turn = input.vertical();
        let wheel = i32::from(input.pointer.wheel);
        match self.page {
            Page::Home => {
                self.step(if turn != 0 { turn } else { wheel }, ctx);
                if input.back || input.accept && self.selected() >= self.pages.len() {
                    ctx.audio.play(MenuSfx::Cancel);
                    self.hush();
                    ctx.audio.start_music();
                    return HubAction::Close;
                }
                if input.accept && let Some(p) = self.pages.get(self.selected()).copied() {
                    self.enter(p);
                    ctx.audio.play(MenuSfx::Confirm);
                }
            }
            Page::Shop => self.update_shop(input, ctx),
            Page::Talk => self.update_talk(input, ctx),
            Page::Map => self.update_map(input, dt, ctx),
            Page::Dex if self.reading => {
                let by = if turn != 0 { turn } else { input.horizontal() };
                self.step(by, ctx);
                if input.back || input.accept {
                    self.reading = false;
                    ctx.audio.play(MenuSfx::Cancel);
                }
            }
            _ => {
                let by = if self.page == Page::Weeks && turn == 0 { input.horizontal() } else { turn };
                let before = self.selected();
                self.step(if by != 0 { by } else { wheel }, ctx);
                if self.page == Page::Songs {
                    if self.selected() != before {
                        self.list_roles();
                    } else if input.horizontal() != 0 && self.roles.len() > 1 {
                        self.role = wrap_index(self.role, input.horizontal(), self.roles.len());
                        ctx.audio.play(MenuSfx::Scroll);
                    }
                }
                if input.back {
                    ctx.audio.play(MenuSfx::Cancel);
                    self.go_back();
                } else if input.accept {
                    self.accept(ctx);
                }
            }
        }
        HubAction::Stay
    }

    fn accept(&mut self, ctx: &mut MenuContext) {
        let i = self.selected();
        match self.page {
            Page::Weeks => {
                if let Some(w) = self.shown_weeks().get(i).copied() {
                    self.start_week(w, LEAVE_S, ctx);
                }
            }
            Page::Songs => {
                let Some((id, _)) = self.content.songs.get(i).cloned() else { return };
                if !self.book.has_song(&id) {
                    return self.refuse("Musica trancada: termine a semana dela ou compre na loja.", ctx);
                }
                match self.content.song_dir(&id) {
                    Some(dir) => {
                        let role = self.roles.get(self.role).filter(|_| self.roles.len() > 1).cloned();
                        let named = role.as_deref().and_then(Difficulty::parse);
                        let pick = SongPick { difficulty: role.filter(|_| named.is_none()), ..SongPick::default() };
                        self.leave(Transition::StartSong { dir, difficulty: named.unwrap_or(self.difficulty()), pick }, ctx);
                    }
                    None => self.refuse("Esta musica nao esta na pasta do mod.", ctx),
                }
            }
            Page::Dex if self.known(i) => {
                self.reading = true;
                ctx.audio.play(MenuSfx::Confirm);
            }
            Page::Dex => self.refuse("Termine a musica deste personagem para ver a ficha.", ctx),
            Page::Credits => {
                let Some(url) = self.content.credits.get(i).map(|p| p.url.clone()).filter(|u| !u.is_empty()) else { return };
                if !self.live || crate::newgrounds::open_link(&url) {
                    ctx.audio.play(MenuSfx::Confirm);
                } else {
                    self.refuse("Nao foi possivel abrir o navegador.", ctx);
                }
            }
            Page::Home | Page::Shop | Page::Talk | Page::Map => {}
        }
    }

    /// Começa a semana `w` daqui a `wait` segundos.
    fn start_week(&mut self, w: usize, wait: f32, ctx: &mut MenuContext) {
        let Some(w) = self.content.weeks.get(w).cloned() else { return };
        let songs: Vec<PathBuf> = w.songs.iter().filter_map(|s| self.content.song_dir(s)).collect();
        if songs.is_empty() {
            return self.refuse("As musicas desta semana nao estao na pasta do mod.", ctx);
        }
        self.book.found(&self.content.file, &w.rule.id);
        self.keep();
        self.leave(Transition::StartWeek { week_id: w.rule.id, songs, difficulty: self.difficulty() }, ctx);
        if let Some((left, _)) = &mut self.leaving {
            *left = wait.max(LEAVE_S);
        }
    }

    fn update_talk(&mut self, input: &MenuInput, ctx: &mut MenuContext) {
        let Some(e) = self.content.file.encounter.clone() else { return self.go_back() };
        let last = self.line + 1 >= e.lines.len();
        if input.back && self.answer.is_none() {
            // Ir embora sem responder: ele não aparece sozinho de novo, mas continua na lista.
            self.book.met = true;
            self.keep();
            ctx.audio.play(MenuSfx::Cancel);
            return self.go_back();
        }
        if last && self.answer.is_none() && !self.talking() {
            self.step(if input.horizontal() != 0 { input.horizontal() } else { input.vertical() }, ctx);
        }
        if !input.accept && !input.back {
            return;
        }
        if self.talking() {
            self.said_for = f32::MAX;
        } else if let Some(yes) = self.answer {
            if yes && !e.gift.weeks.is_empty() && !self.content.weeks.is_empty() {
                self.enter(Page::Weeks);
            } else {
                self.go_back();
            }
        } else if !last {
            self.line += 1;
            self.say(e.lines[self.line].clone());
        } else {
            let yes = self.selected() == 0;
            self.answer = Some(yes);
            self.book.answer(&e, yes);
            self.keep();
            ctx.audio.play(MenuSfx::Confirm);
            self.sound_of(if yes { &e.yes_sound } else { &e.no_sound }, ctx);
            let line = if yes { &e.yes } else { &e.no };
            self.say(line.clone());
        }
    }

    fn update_map(&mut self, input: &MenuInput, dt: f32, ctx: &mut MenuContext) {
        if self.sign {
            if input.accept || input.back {
                if self.talking() {
                    self.said_for = f32::MAX;
                } else {
                    self.sign = false;
                    ctx.audio.play(MenuSfx::Cancel);
                }
            }
            return;
        }
        if input.back {
            ctx.audio.play(MenuSfx::Cancel);
            return self.enter(Page::Home);
        }
        let Some(m) = &self.content.file.map else { return self.enter(Page::Home) };
        let ahead = if input.accept { self.walker.ahead(m) } else { None };
        self.halted &= input.way() != [0, 0];
        let way = if self.halted { [0, 0] } else { input.way() };
        let Some(i) = ahead.or_else(|| self.walker.walk(m, way, dt)) else { return };
        let Some(spot) = m.spots.get(i).cloned() else { return };
        if spot.step {
            self.walker.step_back();
            self.halted = true;
        }
        if !spot.sound.is_empty() {
            self.sound_of(&spot.sound, ctx);
        }
        if spot.opens_options() {
            self.leave(Transition::Options, ctx);
        } else if let Some(page) = spot.page() {
            if self.pages.contains(&page) {
                ctx.audio.play(MenuSfx::Confirm);
                self.enter(page);
                self.from_map = true;
            } else {
                self.refuse("Nao ha nada aqui agora.", ctx);
            }
        } else if !spot.week.is_empty() {
            match self.content.weeks.iter().position(|w| w.rule.id == spot.week) {
                Some(w) => self.start_week(w, spot.wait, ctx),
                None => self.refuse("Nao ha nada aqui agora.", ctx),
            }
        } else if !spot.text.is_empty() {
            self.message = "";
            self.sign = true;
            self.say(spot.text);
        }
    }

    /// A ficha `i` já se vê?
    fn known(&self, i: usize) -> bool {
        let rule = self.content.file.dex.as_ref().map(|d| d.reveal).unwrap_or_default();
        self.content.entries.get(i).is_some_and(|e| self.book.reveals(rule, e.song.as_deref()))
    }

    fn update_shop(&mut self, input: &MenuInput, ctx: &mut MenuContext) {
        let n = self.content.items.len();
        match self.counter {
            Counter::Door => {
                self.step(input.vertical(), ctx);
                let chosen = self.door().get(self.selected()).copied().flatten();
                if input.back || input.accept && chosen.is_none() {
                    ctx.audio.play(MenuSfx::Cancel);
                    self.at[Page::Shop as usize] = 0;
                    self.go_back();
                } else if let Some(deal) = chosen.filter(|_| input.accept) {
                    if deal == Deal::Sell && self.book.bought.is_empty() {
                        return self.not_for_sale(ctx);
                    }
                    self.message = "";
                    self.counter = Counter::Shelf(deal, false);
                    let sells = |i: &_| deal == Deal::Sell && self.book.worth(&self.content.file, i).is_some();
                    self.at[Page::Shop as usize] = self.content.items.iter().position(sells).unwrap_or(0);
                    match deal {
                        Deal::Buy => self.pick(|l| &l.buy, "..."),
                        Deal::Sell => self.pick(|l| &l.sell, "..."),
                    }
                    ctx.audio.play(MenuSfx::Confirm);
                }
            }
            Counter::Shelf(deal, asking) => {
                let i = self.selected().min(n.saturating_sub(1));
                if input.back {
                    ctx.audio.play(MenuSfx::Cancel);
                    self.counter = if asking { Counter::Shelf(deal, false) } else { Counter::Door };
                    if !asking {
                        self.at[Page::Shop as usize] = 0;
                    }
                } else if input.accept {
                    let Some(item) = self.content.items.get(i).cloned() else { return };
                    self.message = "";
                    let open = match deal {
                        Deal::Buy => !self.book.owns(&item),
                        Deal::Sell => self.book.worth(&self.content.file, &item).is_some(),
                    };
                    if !open {
                        if deal == Deal::Sell {
                            return self.not_for_sale(ctx);
                        }
                        ctx.audio.play(MenuSfx::Cancel);
                    } else if !asking {
                        self.counter = Counter::Shelf(deal, true);
                        self.say(item.about.clone());
                        ctx.audio.play(MenuSfx::Confirm);
                    } else {
                        self.counter = Counter::Shelf(deal, false);
                        let made = match deal {
                            Deal::Buy => self.book.buy(&item),
                            Deal::Sell => self.book.sell(&self.content.file, &item, &self.content.items).map(drop),
                        };
                        match made {
                            Ok(()) => {
                                ctx.audio.play(MenuSfx::Confirm);
                                self.keep();
                            }
                            Err(why) => {
                                ctx.audio.play(MenuSfx::Cancel);
                                if why == Refusal::Poor {
                                    self.pick(|l| &l.poor, "...");
                                }
                            }
                        }
                    }
                } else if !asking {
                    let up_down = input.vertical() * SHELF as i32;
                    let to = i as i32 + if up_down != 0 { up_down } else { input.horizontal() };
                    if to != i as i32 && (0..n as i32).contains(&to) {
                        self.at[Page::Shop as usize] = to as usize;
                        ctx.audio.play(MenuSfx::Scroll);
                    }
                }
            }
        }
    }

    // -------------------------------------------------------------------------------------------- música

    fn follow_music(&mut self, ctx: &mut MenuContext) {
        let f = &self.content.file;
        let own = match self.page {
            Page::Home => None,
            Page::Weeks => f.weeks.as_ref().map(|p| &p.music),
            Page::Shop => f.shop.as_ref().map(|p| &p.music),
            Page::Songs => f.songs.as_ref().map(|p| &p.music),
            Page::Dex => f.dex.as_ref().map(|p| &p.music),
            Page::Talk => f.encounter.as_ref().map(|p| &p.music),
            Page::Map => f.map.as_ref().map(|p| &p.music),
            Page::Credits => f.credits.as_ref().map(|p| &p.music),
        };
        let name = own.filter(|n| !n.is_empty()).unwrap_or(&f.music);
        let Some(path) = self.content.find(&format!("music/{name}.ogg")) else { return };
        if self.sound.as_ref().is_some_and(|s| s.0 == path) || !self.live {
            return;
        }
        if let Some(d) = self.gallery.song(&path) {
            if let Some((_, mut old)) = self.sound.take() {
                old.stop(fade());
            }
            ctx.audio.pause_music();
            match ctx.audio.play_clip(d.loop_region(..)) {
                Some(h) => self.sound = Some((path, h)),
                None => ctx.audio.start_music(),
            }
        }
    }

    fn hush(&mut self) {
        if let Some((_, mut h)) = self.sound.take() {
            h.stop(fade());
        }
    }

    // -------------------------------------------------------------------------------------------- arte

    fn wish(&self, key: String, a: &Art, pixel: bool) -> Wish {
        let find = |ext: &str| self.content.find(&format!("images/{}.{ext}", a.image));
        Wish { key, png: find("png"), xml: find("xml"), prefix: a.prefix.clone(), pixel }
    }

    /// O que a tela de agora mostra, o mais importante primeiro.
    fn wishes(&self) -> Vec<Wish> {
        let f = &self.content.file;
        let mut out = Vec::new();
        match self.page {
            Page::Home | Page::Map | Page::Credits => {}
            Page::Talk => {
                if let Some(e) = &f.encounter {
                    out.push(self.wish("visita".into(), &e.art, false));
                    if !e.asking.image.is_empty() {
                        out.push(self.wish("visita pergunta".into(), &e.asking, false));
                    }
                }
            }
            Page::Weeks => {
                if let Some(w) = &f.weeks {
                    let shown = self.shown_weeks();
                    let ids = shown.iter().map(|i| &self.content.weeks[*i].rule).filter(|r| self.book.weeks.contains(&r.id));
                    out.extend(ids.map(|r| self.wish(r.id.clone(), &w.art.of(&r.id), false)));
                }
            }
            Page::Shop => {
                if let Some(s) = &f.shop {
                    out.push(self.wish("vendedor".into(), &s.keeper, false));
                    let art = |i: &data::Item| self.wish(i.id.clone(), &Art { prefix: i.prefix.clone(), ..s.art.of(&i.id) }, false);
                    out.extend(self.content.items.iter().filter(|_| self.counter != Counter::Door).map(art));
                }
            }
            Page::Songs => {
                if let Some(s) = &f.songs {
                    let i = self.selected();
                    let id = self.content.songs.get(i).map(|s| s.0.as_str()).filter(|id| self.book.has_song(id));
                    out.push(match id {
                        Some(id) => self.wish(id.to_owned(), &s.art.of(id), false),
                        None => self.wish("?".into(), &s.unknown, false),
                    });
                }
            }
            Page::Dex => {
                let i = self.selected();
                if let Some(e) = self.content.entries.get(i).filter(|_| self.known(i)) {
                    out.push(Wish { key: e.name.clone(), png: Some(e.image.clone()), xml: None, prefix: String::new(), pixel: true });
                }
            }
        }
        out
    }

    /// Molduras da tela de agora, por caminho em `images/`.
    fn frame_names(&self) -> Vec<String> {
        let f = &self.content.file;
        let names = match self.page {
            Page::Home => vec![&f.back],
            Page::Shop => f.shop.iter().flat_map(|s| [&s.bubble, &s.panel]).collect(),
            Page::Dex => f.dex.iter().flat_map(|d| [&d.frame, &d.page]).collect(),
            Page::Talk => f.encounter.iter().map(|e| &e.panel).collect(),
            Page::Credits => f.credits.iter().map(|k| if k.back.is_empty() { &f.back } else { &k.back }).collect(),
            Page::Map => f.map.iter().flat_map(|m| [&m.image, &m.under, &m.hero.image, &m.panel]).collect(),
            _ => Vec::new(),
        };
        names.into_iter().filter(|n| !n.is_empty()).cloned().collect()
    }

    /// Uma vez por quadro, antes do desenho: pede a arte da tela e devolve a que ela já não usa.
    pub fn sync(&mut self, store: &mut dyn TextureStore) {
        if !self.font_ready {
            self.font_ready = true;
            let path = self.content.find(&format!("fonts/{}", self.content.file.font));
            if !store.load_font(0, path.as_deref()) && !self.content.file.font.is_empty() {
                crate::song::warn_once(format!("[hub] WARN fonte=\"{}\" ação=\"vale a da engine\"", self.content.file.font));
            }
        }
        let names = self.frame_names();
        self.frames.retain(|(n, tex)| {
            let keep = names.contains(n);
            if let (false, Some(t)) = (keep, tex) {
                store.release(t.id);
            }
            keep
        });
        for n in names {
            if !self.frames.iter().any(|f| f.0 == n) {
                let path = self.content.find(&format!("images/{n}.png"));
                let tex = path.and_then(|p| crate::sparrow::load_tex_filter(store, &p, crate::gfx::Filter::Nearest).map_err(|e| eprintln!("[hub] {e}")).ok());
                if tex.is_none() {
                    crate::song::warn_once(format!("[hub] WARN imagem=\"{n}\" ação=\"uma moldura simples\""));
                }
                self.frames.push((n, tex));
            }
        }
        let wishes = self.wishes();
        self.gallery.sync(store, &wishes);
    }

    /// Devolve tudo o que está na placa. A música para quando a tela fecha ou uma música da partida começa.
    pub fn release(&mut self, store: &mut dyn TextureStore) {
        for (_, t) in self.frames.drain(..) {
            if let Some(t) = t {
                store.release(t.id);
            }
        }
        self.gallery.clear(store);
        if let Some((_, mut h)) = self.sound.take() {
            h.stop(fade());
        }
        if std::mem::take(&mut self.font_ready) {
            store.load_font(0, None);
        }
    }

    // -------------------------------------------------------------------------------------------- desenho

    fn frame(&self, name: &str) -> Option<Tex> {
        self.frames.iter().find(|f| f.0 == name)?.1
    }

    /// Uma caixa com a moldura `name` do mod, ou uma simples.
    fn box_at(&self, out: &mut RenderList, name: &str, [x, y, w, h]: [f32; 4]) {
        match self.frame(name) {
            Some(tex) => {
                let p = crate::gfx::SpriteParams { dest_size: Some([w, h]), ..Default::default() };
                out.sprite(tex, x, y, WHITE, &p, crate::gfx::Blend::Alpha);
            }
            None => {
                out.rect(x, y, w, h, INK);
                out.rect(x + 4.0, y + 4.0, w - 8.0, h - 8.0, 0xF8F8_F8FF);
            }
        }
    }

    pub fn render(&self, out: &mut RenderList, m: &dyn TextMetrics) {
        out.rect(0.0, 0.0, VIRTUAL_W, VIRTUAL_H, 0x0C0A_12FF);
        match self.page {
            Page::Home => self.render_home(out, m),
            Page::Weeks => self.render_weeks(out, m),
            Page::Shop => self.render_shop(out, m),
            Page::Songs => self.render_songs(out, m),
            Page::Dex => self.render_dex(out, m),
            Page::Talk => self.render_talk(out, m),
            Page::Map => self.render_map(out, m),
            Page::Credits => self.render_credits(out, m),
        }
        if !self.message.is_empty() {
            out.rect(0.0, VIRTUAL_H - 44.0, VIRTUAL_W, 44.0, 0x0000_00D0);
            text(out, m, t(self.message), VIRTUAL_W / 2.0, VIRTUAL_H - 15.0, 24.0, 0xFFD0_70FF, Align::Center, VIRTUAL_W - 40.0);
        }
        if let Some((left, _)) = &self.leaving {
            let k = 1.0 - (left / LEAVE_S).clamp(0.0, 1.0);
            out.fade((k * 255.0) as u32);
        }
    }

    fn header(&self, out: &mut RenderList, m: &dyn TextMetrics, title: &str) {
        out.rect(0.0, 0.0, VIRTUAL_W, BAR, WHITE);
        text(out, m, title, VIRTUAL_W / 2.0, BAR * 0.68, 46.0, INK, Align::Center, VIRTUAL_W - 520.0);
        text(out, m, &self.money_text, VIRTUAL_W - 40.0, BAR * 0.65, 32.0, INK, Align::Right, 210.0);
    }

    fn label_of(&self, p: Page) -> &str {
        let name = self.content.file.encounter.as_ref().map(|e| e.name.as_str()).filter(|n| p == Page::Talk && !n.is_empty());
        name.unwrap_or_else(|| p.label())
    }

    /// Uma fala, que sai letra a letra, com até `rows` linhas a partir do canto `at`.
    fn render_said(&self, out: &mut RenderList, m: &dyn TextMetrics, at: [f32; 2], wide: f32, size: f32, rows: usize) {
        let mut left = (self.said_for * LETTERS_PER_S) as usize;
        let mut row = 0;
        // Quebra pela frase inteira: as palavras não pulam de linha enquanto aparecem.
        for part in self.said.split('\n').map(str::trim).filter(|p| !p.is_empty()) {
            wrapped(m, part, size, wide, |_, line| {
                let end = line.char_indices().nth(left).map_or(line.len(), |c| c.0);
                left = left.saturating_sub(line.chars().count());
                if row < rows && end > 0 {
                    out.text(FONT, &line[..end], at[0], at[1] + row as f32 * size * 1.28, size, INK, Align::Left);
                }
                row += 1;
            });
        }
    }

    fn render_talk(&self, out: &mut RenderList, m: &dyn TextMetrics) {
        let Some(e) = &self.content.file.encounter else { return };
        let asks = self.answer.is_none() && self.line + 1 >= e.lines.len();
        let key = if asks && self.gallery.size("visita pergunta").is_some() { "visita pergunta" } else { "visita" };
        self.gallery.fit(out, key, [240.0, 10.0, 800.0, 470.0], self.time, WHITE, "");
        self.box_at(out, "", [220.0, 490.0, 840.0, 210.0]);
        if self.frame(&e.panel).is_some() {
            self.box_at(out, &e.panel, [220.0, 490.0, 840.0, 210.0]);
        }
        // A moldura do mod pode ser escura: a fala tem o fundo dela.
        out.rect(244.0, 512.0, 792.0, 166.0, 0xF8F8_F8FF);
        self.render_said(out, m, [264.0, 552.0], 750.0, 30.0, 3);
        if asks && !self.talking() {
            for (i, label) in [tr("SIM", "YES"), tr("NAO", "NO")].into_iter().enumerate() {
                let on = i == self.selected();
                text(out, m, label, 520.0 + i as f32 * 240.0, 662.0, 32.0, if on { INK } else { 0xA0A0_A0FF }, Align::Center, 200.0);
            }
        }
    }

    fn render_map(&self, out: &mut RenderList, m: &dyn TextMetrics) {
        let Some(map) = &self.content.file.map else { return };
        let (k, image) = (map.zoom, self.frame(&map.image));
        let view = [VIRTUAL_W / k, VIRTUAL_H / k];
        let whole = image.map_or([0.0, 0.0, view[0], view[1]], |t| [0.0, 0.0, t.w, t.h]);
        let at = self.walker.pos().map(|v| (v + 0.5) * map.tile);
        // Em pontos da tela inteiros: a imagem não treme ao andar.
        let cam = map::camera(at, view, map.bounds.unwrap_or(whole)).map(|v| (v * k).round());
        let sized = |w: f32, h: f32| crate::gfx::SpriteParams { dest_size: Some([w * k, h * k]), ..Default::default() };
        if let Some(t) = self.frame(&map.under).filter(|t| t.w * k >= 16.0 && t.h * k >= 16.0) {
            let side = [t.w * k, t.h * k];
            let first = [-cam[0].rem_euclid(side[0]), -cam[1].rem_euclid(side[1])];
            for y in 0..(VIRTUAL_H / side[1]) as usize + 2 {
                for x in 0..(VIRTUAL_W / side[0]) as usize + 2 {
                    out.sprite(t, first[0] + x as f32 * side[0], first[1] + y as f32 * side[1], WHITE, &sized(t.w, t.h), crate::gfx::Blend::Alpha);
                }
            }
        }
        if let Some(t) = image {
            out.sprite(t, -cam[0], -cam[1], WHITE, &sized(t.w, t.h), crate::gfx::Blend::Alpha);
        }
        let ([w, h], (frame, flip)) = (map.hero.frame, self.walker.frame(&map.hero));
        let corner = [(at[0] - w / 2.0) * k - cam[0], (at[1] - h / 2.0 - map.hero.lift) * k - cam[1]];
        match self.frame(&map.hero.image) {
            Some(t) => {
                let p = crate::gfx::SpriteParams { src: Some([frame as f32 * w, 0.0, w, h]), flip_x: flip, ..sized(w, h) };
                out.sprite(t, corner[0], corner[1], WHITE, &p, crate::gfx::Blend::Alpha);
            }
            None => out.rect(corner[0], corner[1], w * k, h * k, 0xE040_40FF),
        }
        if self.sign {
            let area = [286.0, 530.0, 708.0, 168.0];
            self.box_at(out, &map.panel, area);
            self.render_said(out, m, [area[0] + 30.0, area[1] + 46.0], area[2] - 60.0, 25.0, 4);
        }
    }

    /// Uma imagem do mod cobrindo a tela.
    fn cover(&self, out: &mut RenderList, name: &str, color: u32) {
        if let Some(tex) = self.frame(name) {
            let k = (VIRTUAL_W / tex.w).max(VIRTUAL_H / tex.h);
            let size = [tex.w * k, tex.h * k];
            let p = crate::gfx::SpriteParams { dest_size: Some(size), ..Default::default() };
            out.sprite(tex, (VIRTUAL_W - size[0]) / 2.0, (VIRTUAL_H - size[1]) / 2.0, color, &p, crate::gfx::Blend::Alpha);
        }
    }

    /// Os nomes à esquerda, e o que cada um fez à direita.
    fn render_credits(&self, out: &mut RenderList, m: &dyn TextMetrics) {
        const ROW: f32 = 56.0;
        const LIST_W: f32 = 520.0;
        let back = self.content.file.credits.as_ref().map(|k| k.back.as_str()).filter(|b| !b.is_empty());
        self.cover(out, back.unwrap_or(&self.content.file.back), 0x4040_40FF);
        out.rect(0.0, BAR, LIST_W + 40.0, VIRTUAL_H - BAR, 0x0000_0090);
        out.rect(LIST_W + 70.0, BAR + 30.0, VIRTUAL_W - LIST_W - 110.0, VIRTUAL_H - BAR - 100.0, 0x0000_00B0);
        let at = self.selected();
        for (i, p) in self.content.credits.iter().enumerate() {
            let y = 400.0 + (i as f32 - at as f32) * ROW;
            if !(BAR + 34.0..VIRTUAL_H - 16.0).contains(&y) {
                continue;
            }
            let on = i == at;
            if on {
                out.rect(0.0, y - 36.0, LIST_W + 40.0, ROW - 6.0, 0xFFFF_FF28);
            }
            let color = if on { WHITE } else if p.heading { 0xFFD0_70FF } else { 0xB8B8_B8FF };
            text(out, m, &p.name, if p.heading { 30.0 } else { 54.0 }, y, 30.0, color, Align::Left, LIST_W - 40.0);
        }
        let (x, wide) = (LIST_W + 100.0, VIRTUAL_W - LIST_W - 170.0);
        match self.content.credits.get(at) {
            Some(p) => {
                text(out, m, &p.name, x, BAR + 90.0, 40.0, WHITE, Align::Left, wide);
                wrapped(m, &p.about, 25.0, wide, |i, line| {
                    let y = BAR + 150.0 + i as f32 * 34.0;
                    if y < VIRTUAL_H - 130.0 {
                        out.text(FONT, line, x, y, 25.0, 0xE0E0_E0FF, Align::Left);
                    }
                });
                if !p.url.is_empty() {
                    text(out, m, tr("Enter: abrir no navegador", "Enter: open in the browser"), x, VIRTUAL_H - 122.0, 22.0, 0xFFD0_70FF, Align::Left, wide);
                    text(out, m, &p.url, x, VIRTUAL_H - 92.0, 20.0, GRAY, Align::Left, wide);
                }
            }
            None => text(out, m, tr("Este mod nao traz os creditos dele.", "This mod does not list its credits."), x, 400.0, 28.0, WHITE, Align::Left, wide),
        }
        self.header(out, m, Page::Credits.label());
    }

    fn render_home(&self, out: &mut RenderList, m: &dyn TextMetrics) {
        self.cover(out, &self.content.file.back, 0x7070_70FF);
        self.header(out, m, &self.content.file.title);
        let last = std::iter::once(tr("VOLTAR", "BACK"));
        // Com muitas telas, as linhas apertam até caberem.
        let row = (470.0 / self.pages.len().max(1) as f32).min(92.0);
        for (i, label) in self.pages.iter().map(|p| self.label_of(*p)).chain(last).enumerate() {
            let on = i == self.selected();
            let y = 210.0 + i as f32 * row;
            out.rect(VIRTUAL_W / 2.0 - 260.0, y - row * 0.54, 520.0, row * 0.8, if on { WHITE } else { 0x0000_00A0 });
            text(out, m, label, VIRTUAL_W / 2.0, y, 40.0 * (row / 92.0).max(0.8), if on { INK } else { WHITE }, Align::Center, 480.0);
        }
    }

    fn render_weeks(&self, out: &mut RenderList, m: &dyn TextMetrics) {
        let shown = self.shown_weeks();
        let at = self.selected().min(shown.len().saturating_sub(1));
        for (n, i) in shown.iter().enumerate() {
            let rule = &self.content.weeks[*i].rule;
            let away = n as f32 - at as f32;
            if away.abs() > 1.5 {
                continue;
            }
            let (side, alpha) = if away == 0.0 { (400.0, 0xFF) } else { (260.0, 0x50) };
            let area = [VIRTUAL_W / 2.0 + away * 400.0 - side / 2.0, 330.0 - side / 2.0, side, side];
            if self.book.weeks.contains(&rule.id) {
                self.gallery.fit(out, &rule.id, area, self.time, 0xFFFF_FF00 | alpha, &rule.name);
            } else {
                out.rect(area[0], area[1], area[2], area[3], 0x2020_2800 | alpha);
                text(out, m, "???", area[0] + side / 2.0, area[1] + side / 2.0 + 20.0, 60.0, 0xFFFF_FF00 | alpha, Align::Center, side);
            }
        }
        if let Some(w) = shown.get(at).map(|i| &self.content.weeks[*i]) {
            let known = self.book.weeks.contains(&w.rule.id);
            self.header(out, m, if known { &w.rule.name } else { "???" });
            for (i, s) in w.songs.iter().take(6).enumerate().filter(|_| known) {
                text(out, m, &title_of(&self.content, s), VIRTUAL_W / 2.0, 580.0 + i as f32 * 36.0, 28.0, WHITE, Align::Center, 700.0);
            }
        }
    }

    fn render_shop(&self, out: &mut RenderList, m: &dyn TextMetrics) {
        let Some(s) = &self.content.file.shop else { return };
        self.gallery.fit(out, "vendedor", [20.0, BAR, 780.0, 440.0], self.time, WHITE, "");
        self.header(out, m, Page::Shop.label());
        let bubble = [230.0, 530.0, 708.0, 168.0];
        self.box_at(out, &s.bubble, bubble);
        self.render_said(out, m, [bubble[0] + 30.0, bubble[1] + 48.0], bubble[2] - 60.0, 25.0, 4);
        if self.counter == Counter::Door {
            self.box_at(out, "", [990.0, 530.0, 250.0, 168.0]);
            let row = if self.door().len() > 2 { 48.0 } else { 62.0 };
            for (i, deal) in self.door().iter().enumerate() {
                let label = match deal {
                    Some(Deal::Buy) => tr("Comprar", "Buy"),
                    Some(Deal::Sell) => tr("Vender", "Sell"),
                    None => tr("Sair", "Exit"),
                };
                let on = i == self.selected();
                text(out, m, label, 1040.0, 580.0 + i as f32 * row, if on { 36.0 } else { 32.0 }, INK, Align::Left, 180.0);
                if on {
                    out.tri([1012.0, 556.0 + i as f32 * row], [1030.0, 567.0 + i as f32 * row], [1012.0, 578.0 + i as f32 * row], INK);
                }
            }
            return;
        }
        let panel = [240.0, 120.0, 800.0, 400.0];
        self.box_at(out, &s.panel, panel);
        let row = self.selected() / SHELF;
        // Duas prateleiras de cada vez.
        let first = row.saturating_sub(1);
        for (i, item) in self.content.items.iter().enumerate().skip(first * SHELF).take(SHELF * 2) {
            let (x, y) = (panel[0] + 30.0 + (i % SHELF) as f32 * 187.0, panel[1] + 24.0 + (i / SHELF - first) as f32 * 180.0);
            let on = i == self.selected();
            if on {
                out.rect(x, y, 177.0, 172.0, 0x0000_0030);
            }
            self.gallery.fit(out, &item.id, [x + 30.0, y + 8.0, 117.0, 112.0], self.time, WHITE, "");
            if let Counter::Shelf(Deal::Sell, asking) = self.counter {
                match self.book.worth(&self.content.file, item) {
                    Some(_) if on && asking => text(out, m, tr("VENDER?", "SELL?"), x + 88.0, y + 154.0, 24.0, INK, Align::Center, 170.0),
                    Some(v) => number(out, v, x + 88.0, y + 154.0, 24.0, INK),
                    None => text(out, m, "---", x + 88.0, y + 154.0, 24.0, GRAY, Align::Center, 170.0),
                }
                continue;
            }
            let owned = self.book.owns(item);
            if owned || on && self.counter == Counter::Shelf(Deal::Buy, true) {
                let label = if owned { tr("SEU", "OWNED") } else { tr("LEVAR?", "CONFIRM?") };
                text(out, m, label, x + 88.0, y + 154.0, 24.0, if owned { GRAY } else { INK }, Align::Center, 170.0);
            } else {
                number(out, item.price, x + 88.0, y + 154.0, 24.0, INK);
            }
        }
    }

    fn render_songs(&self, out: &mut RenderList, m: &dyn TextMetrics) {
        const ROW: f32 = 84.0;
        let at = self.selected();
        let open = self.content.songs.get(at).is_some_and(|s| self.book.has_song(&s.0));
        let key = self.content.songs.get(at).filter(|_| open).map_or("?", |s| s.0.as_str());
        self.gallery.fit(out, key, [770.0, 140.0, 470.0, 540.0], self.time, WHITE, "");
        for (i, (id, title)) in self.content.songs.iter().enumerate() {
            let y = 400.0 + (i as f32 - at as f32) * ROW;
            if !(BAR + 30.0..VIRTUAL_H - 20.0).contains(&y) {
                continue;
            }
            let (on, has) = (i == at, self.book.has_song(id));
            let color = if on { WHITE } else { GRAY };
            let size = if on { 46.0 } else { 36.0 };
            if has {
                text(out, m, title, 80.0, y, size, color, Align::Left, 640.0);
            } else {
                // Só se vê quantas letras o nome tem.
                let hidden = "????????????????????????";
                text(out, m, &hidden[..title.chars().count().clamp(1, hidden.len())], 80.0, y, size, color & 0xFFFF_FF90, Align::Left, 640.0);
            }
        }
        if self.roles.len() > 1 && let Some(r) = self.roles.get(self.role) {
            // `<papel>-<dificuldade>`: só o papel interessa aqui.
            let name = r.strip_suffix(self.difficulty().as_str()).map_or(r.as_str(), |n| n.trim_end_matches('-'));
            out.text(FONT, "<", 800.0, 706.0, 30.0, WHITE, Align::Center);
            text(out, m, if name.is_empty() { tr("PADRAO", "DEFAULT") } else { name }, 1005.0, 706.0, 30.0, WHITE, Align::Center, 340.0);
            out.text(FONT, ">", 1210.0, 706.0, 30.0, WHITE, Align::Center);
        }
        self.header(out, m, Page::Songs.label());
    }

    fn render_dex(&self, out: &mut RenderList, m: &dyn TextMetrics) {
        let Some(d) = &self.content.file.dex else { return };
        let at = self.selected();
        let Some(e) = self.content.entries.get(at) else { return };
        let known = self.known(at);
        out.rect(0.0, 0.0, VIRTUAL_W, VIRTUAL_H, 0x6C78_90FF);
        if self.reading {
            return self.render_entry(out, m, &d.page, e);
        }
        // A figura fica por baixo da moldura, no vão que ela tem à esquerda, sem a cabeça sumir na faixa do nome.
        const TOP: f32 = 168.0;
        let place = if let Some([w, h]) = self.gallery.size(&e.name) { [e.at[0], e.at[1].max(TOP), w * e.scale, h * e.scale] } else { [220.0, 260.0, 300.0, 300.0] };
        if known {
            self.gallery.fit(out, &e.name, place, 0.0, WHITE, "");
        } else {
            text(out, m, "?", 370.0, 520.0, 220.0, 0x2028_38FF, Align::Center, 400.0);
        }
        match self.frame(&d.frame) {
            Some(tex) => {
                let p = crate::gfx::SpriteParams { dest_size: Some([VIRTUAL_W, VIRTUAL_H]), ..Default::default() };
                out.sprite(tex, 0.0, 0.0, WHITE, &p, crate::gfx::Blend::Alpha);
            }
            None => {
                self.box_at(out, "", [0.0, 0.0, 750.0, 160.0]);
                self.box_at(out, "", [746.0, 0.0, VIRTUAL_W - 746.0, VIRTUAL_H]);
            }
        }
        let unknown = "???";
        text(out, m, if known { &e.name } else { unknown }, 40.0, 66.0, 34.0, INK, Align::Left, 690.0);
        text(out, m, if known { &e.tagline } else { unknown }, 40.0, 118.0, 24.0, 0x5050_50FF, Align::Left, 690.0);
        const ROW: f32 = 44.0;
        for (i, e) in self.content.entries.iter().enumerate() {
            let y = 340.0 + (i as f32 - at as f32) * ROW;
            if !(30.0..VIRTUAL_H - 40.0).contains(&y) {
                continue;
            }
            if i == at {
                out.rect(764.0, y - 32.0, VIRTUAL_W - 764.0, ROW, 0x0000_0024);
            }
            number(out, i64::from(e.number), 800.0, y, 24.0, GRAY);
            text(out, m, if self.known(i) { &e.name } else { unknown }, 836.0, y, 26.0, INK, Align::Left, VIRTUAL_W - 860.0);
        }
    }

    fn render_entry(&self, out: &mut RenderList, m: &dyn TextMetrics, page: &str, e: &data::Entry) {
        const H: f32 = 712.0;
        let w = self.frame(page).map_or(816.0, |t| H * t.w / t.h);
        let x = (VIRTUAL_W - w) / 2.0;
        self.box_at(out, page, [x, 4.0, w, H]);
        self.gallery.fit(out, &e.name, [x + w * 0.27, 26.0, w * 0.46, 210.0], 0.0, WHITE, "");
        let middle = VIRTUAL_W / 2.0;
        text(out, m, &e.name, middle, 272.0, 32.0, INK, Align::Center, w - 60.0);
        text(out, m, &e.tagline, middle, 306.0, 22.0, 0x5050_50FF, Align::Center, w - 60.0);
        text(out, m, &e.height, x + w * 0.14, 180.0, 24.0, INK, Align::Center, w * 0.22);
        text(out, m, &e.weight, x + w * 0.86, 180.0, 24.0, INK, Align::Center, w * 0.22);
        // Um texto comprido encolhe até caber.
        let size = [24.0, 21.0, 18.0, 15.0].into_iter().find(|s| {
            let mut lines = 0;
            wrapped(m, &e.about, *s, w - 80.0, |i, _| lines = i + 1);
            lines as f32 * s * 1.35 <= VIRTUAL_H - 410.0
        });
        let size = size.unwrap_or(13.0);
        wrapped(m, &e.about, size, w - 80.0, |i, line| {
            let y = 394.0 + i as f32 * size * 1.35;
            if y < VIRTUAL_H - 14.0 {
                out.text(FONT, line, x + 40.0, y, size, INK, Align::Left);
            }
        });
    }
}

fn fade() -> Tween {
    Tween { duration: Duration::from_millis(300), ..Default::default() }
}

fn title_of(c: &Content, song: &str) -> String {
    c.songs.iter().find(|s| s.0.eq_ignore_ascii_case(song)).map_or_else(|| song.replace('-', " "), |s| s.1.clone())
}

/// Texto numa linha, menor se passar de `max`.
#[allow(clippy::too_many_arguments)]
fn text(out: &mut RenderList, m: &dyn TextMetrics, s: &str, x: f32, y: f32, size: f32, color: u32, align: Align, max: f32) {
    let w = m.measure(FONT, size, s);
    let size = if w > max { (size * max / w).floor().max(8.0) } else { size };
    out.text(FONT, s, x, y, size, color, align);
}

/// Um número centrado, sem montar texto a cada quadro.
fn number(out: &mut RenderList, n: i64, x: f32, y: f32, size: f32, color: u32) {
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    let mut n = n.max(0);
    loop {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 || i == 0 {
            break;
        }
    }
    out.text(FONT, std::str::from_utf8(&buf[i..]).unwrap_or("0"), x, y, size, color, Align::Center);
}

/// Chama `f(linha, texto)` com `s` quebrado entre palavras em linhas de até `max`.
fn wrapped<'a>(m: &dyn TextMetrics, s: &'a str, size: f32, max: f32, mut f: impl FnMut(usize, &'a str)) {
    let (mut start, mut end, mut n) = (0, 0, 0);
    for (i, w) in s.split(' ').scan(0, |at, w| {
        let i = *at;
        *at += w.len() + 1;
        Some((i, w))
    }) {
        let next = i + w.len();
        if end > start && m.measure(FONT, size, &s[start..next]) > max {
            f(n, &s[start..end]);
            (start, n) = (i, n + 1);
        }
        end = next;
    }
    if end > start {
        f(n, &s[start..end]);
    }
}

/// O mod em `dir` tem menu próprio? Só olha o arquivo.
pub fn exists(dir: &Path) -> bool {
    crate::mods::data_file(dir, &format!("data/{}", data::FILE)).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Mono;
    impl TextMetrics for Mono {
        fn measure(&self, _: FontId, size: f32, s: &str) -> f32 {
            s.chars().count() as f32 * size * 0.5
        }
    }

    #[test]
    fn lines_break_between_words_and_keep_every_letter() {
        let mut got = Vec::new();
        wrapped(&Mono, "um dois tres quatro ações", 2.0, 9.0, |i, l| got.push((i, l)));
        assert_eq!(got, [(0, "um dois"), (1, "tres"), (2, "quatro"), (3, "ações")]);
        wrapped(&Mono, "", 2.0, 9.0, |_, _| panic!("nada a escrever"));
    }
}
