//! O menu de pausa, por cima da partida parada: continuar, recomeçar, trocar a dificuldade, as opções da engine, o modo treino e sair.
//!
//! Aqui só há o menu. Quem para a música e faz o que ele pede é o [`PlayState`](crate::play::PlayState), que também sabe o que esta música
//! permite ([`PauseInfo`]). A tela de opções é a de sempre ([`OptionsState`]), com um [`MenuContext`] só dela: o dos menus é do laço
//! principal, e ele não chega até aqui.
//!
//! As letras, o fundo das opções e os sons abrem na primeira pausa ([`PauseMenu::sync`]) e saem com a música.

use crate::audio::{MenuAudio, MenuSfx};
use crate::chart::Direction;
use crate::gfx::{RenderList, TexTracker, TextMetrics, TextureStore};
use crate::menu::{c32, text_outlined, wrap_index, MenuContext, MenuInput, Transition};
use crate::options::OptionsState;
use crate::play::{KeyFrame, SongPick};
use crate::render::{VIRTUAL_H, VIRTUAL_W};
use crate::script_keys::Keys;
use crate::settings::{tr, Settings, OFFSET_RANGE};
use macroquad::prelude::{Color, WHITE};
use std::fmt::Write as _;

/// Segurando a tecla: quanto se espera, e de quanto em quanto tempo o valor anda.
const REPEAT_AFTER: f32 = 0.4;
const REPEAT_EVERY: f32 = 0.05;
/// Entrada do menu, em segundos.
const ENTER_S: f32 = 0.35;
const LEFT: f32 = 76.0;
const ROW: f32 = 92.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PauseItem {
    Resume,
    Restart,
    Difficulty,
    Options,
    Practice,
    Exit,
}

impl PauseItem {
    pub const ALL: [Self; 6] = [Self::Resume, Self::Restart, Self::Difficulty, Self::Options, Self::Practice, Self::Exit];

    fn label(self, practice: bool) -> &'static str {
        match self {
            Self::Resume => tr("CONTINUAR", "RESUME"),
            Self::Restart => tr("RECOMEÇAR", "RESTART SONG"),
            Self::Difficulty => tr("DIFICULDADE", "CHANGE DIFFICULTY"),
            Self::Options => tr("OPÇÕES", "OPTIONS"),
            Self::Practice if practice => tr("MODO TREINO  ON", "PRACTICE MODE  ON"),
            Self::Practice => tr("MODO TREINO  OFF", "PRACTICE MODE  OFF"),
            Self::Exit => tr("SAIR", "EXIT TO MENU"),
        }
    }
}

/// Uma dificuldade para onde se pode ir.
#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    pub difficulty: String,
    pub label: String,
    pub pick: SongPick,
}

/// O que o menu mostra da partida, montado quando ele abre.
#[derive(Debug, Clone, Default)]
pub struct PauseInfo {
    pub song: String,
    pub artist: Option<String>,
    pub difficulty: String,
    pub deaths: u32,
    pub practice: bool,
    /// As dificuldades da música, e a de agora.
    pub choices: Vec<Choice>,
    pub current: usize,
    /// Por que não dá para trocar a dificuldade. `None` = dá.
    pub locked: Option<&'static str>,
}

/// O que ele pede à partida.
#[derive(Debug, Clone, PartialEq)]
pub enum PauseAction {
    Stay,
    Resume,
    Restart,
    TogglePractice,
    Change(Choice),
    Exit,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Page {
    #[default]
    List,
    Difficulties,
    Options,
}

/// O que se carrega na primeira pausa.
struct Kit {
    ctx: MenuContext,
    options: OptionsState,
    textures: TexTracker,
    /// As letras e o fundo já estão no `store`.
    dressed: bool,
}

impl Kit {
    fn bare() -> Box<Self> {
        Box::new(Self { ctx: MenuContext::new(MenuAudio::silent()), options: OptionsState::for_pause(), textures: TexTracker::default(), dressed: false })
    }
}

#[derive(Default)]
pub struct PauseMenu {
    open: bool,
    page: Page,
    /// Linha escolhida na lista e nas dificuldades.
    at: usize,
    level: usize,
    time: f32,
    /// Há quanto tempo Shift e uma seta estão seguradas.
    held: f32,
    info: PauseInfo,
    /// As opções como estão agora: as de fora, mais o que se mudou aqui.
    settings: Settings,
    changed: bool,
    message: &'static str,
    /// Textos do canto direito, refeitos só quando mudam.
    lines: [String; 4],
    offset: String,
    kit: Option<Box<Kit>>,
}

impl PauseMenu {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open(&mut self, info: PauseInfo, settings: &Settings) {
        (self.open, self.page, self.at, self.time, self.held, self.message, self.changed) = (true, Page::List, 0, 0.0, 0.0, "", false);
        self.settings = settings.clone();
        self.level = info.current;
        self.info = info;
        self.write();
    }

    pub fn close(&mut self) {
        self.open = false;
    }

    /// O item escolhido. `None` = noutra página.
    pub fn selected(&self) -> Option<PauseItem> {
        PauseItem::ALL.get(self.at).copied().filter(|_| self.page == Page::List)
    }

    /// A tela de opções está aberta? Ela cobre tudo.
    pub fn in_options(&self) -> bool {
        self.open && self.page == Page::Options
    }

    pub fn info(&self) -> &PauseInfo {
        &self.info
    }

    pub fn set_practice(&mut self, on: bool) {
        self.info.practice = on;
        self.write();
    }

    /// O F11 muda a tela cheia por fora.
    pub fn follow(&mut self, settings: &Settings) {
        self.settings.fullscreen = settings.fullscreen;
    }

    /// As opções, se algo mudou desde a última vez que se perguntou.
    pub fn take_changes(&mut self) -> Option<Settings> {
        std::mem::take(&mut self.changed).then(|| self.settings.clone())
    }

    fn write(&mut self) {
        for l in &mut self.lines {
            l.clear();
        }
        let i = &self.info;
        let [song, artist, level, deaths] = &mut self.lines;
        song.push_str(if i.song.trim().is_empty() { tr("Musica sem nome", "Untitled song") } else { i.song.trim() });
        let who = i.artist.as_deref().map(str::trim).filter(|a| !a.is_empty()).unwrap_or(tr("desconhecido", "unknown"));
        let _ = write!(artist, "{}: {who}", tr("Artista", "Artist"));
        let _ = write!(level, "{}: {}", tr("Dificuldade", "Difficulty"), if i.difficulty.is_empty() { "-" } else { &i.difficulty });
        let _ = write!(deaths, "{}: {}", tr("Derrotas", "Blue Balls"), i.deaths);
        self.write_offset();
    }

    fn write_offset(&mut self) {
        self.offset.clear();
        let _ = write!(self.offset, "Global Offset: {} ms", self.settings.offset_ms);
    }

    fn play(&mut self, sfx: MenuSfx) {
        if let Some(k) = &mut self.kit {
            k.ctx.audio.play(sfx);
        }
    }

    /// Um frame com a partida parada.
    pub fn step(&mut self, dt: f32, keys: &KeyFrame) -> PauseAction {
        self.time += dt;
        if let Some(k) = &mut self.kit {
            k.ctx.audio.set_master_volume(self.settings.volume_linear());
            k.ctx.flashing_lights = self.settings.flashing_lights;
            k.ctx.tick(dt);
        }
        let hit = |d: Direction| keys.lanes.pressed[d.index()];
        if self.page == Page::Options {
            self.step_options(dt, keys);
            return PauseAction::Stay;
        }
        let turn = i32::from(hit(Direction::Down)) - i32::from(hit(Direction::Up));
        if self.nudge_offset(dt, keys, turn) {
            return PauseAction::Stay;
        }
        if turn != 0 {
            self.message = "";
            let (at, n) = match self.page {
                Page::Difficulties => (&mut self.level, self.info.choices.len()),
                _ => (&mut self.at, PauseItem::ALL.len()),
            };
            if n > 1 {
                *at = wrap_index((*at).min(n - 1), turn, n);
                self.play(MenuSfx::Scroll);
            }
        }
        if self.page == Page::Difficulties {
            return self.step_difficulties(keys);
        }
        if keys.back {
            self.play(MenuSfx::Cancel);
            return PauseAction::Resume;
        }
        if !keys.pause {
            return PauseAction::Stay;
        }
        self.message = "";
        match PauseItem::ALL[self.at.min(PauseItem::ALL.len() - 1)] {
            PauseItem::Resume => PauseAction::Resume,
            PauseItem::Restart => PauseAction::Restart,
            PauseItem::Difficulty => {
                match self.info.locked {
                    Some(why) => {
                        self.message = why;
                        self.play(MenuSfx::Cancel);
                    }
                    None => {
                        (self.page, self.level) = (Page::Difficulties, self.info.current);
                        self.play(MenuSfx::Confirm);
                    }
                }
                PauseAction::Stay
            }
            PauseItem::Options => {
                self.page = Page::Options;
                let k = self.kit.get_or_insert_with(Kit::bare);
                k.options.on_enter(&mut k.ctx);
                k.ctx.audio.play(MenuSfx::Confirm);
                PauseAction::Stay
            }
            PauseItem::Practice => {
                self.play(MenuSfx::Confirm);
                PauseAction::TogglePractice
            }
            PauseItem::Exit => PauseAction::Exit,
        }
    }

    /// Shift + Cima/Baixo: um milissegundo por toque, e corrido se ficar segurado. `true` = as setas são dele.
    fn nudge_offset(&mut self, dt: f32, keys: &KeyFrame, turn: i32) -> bool {
        if !keys.script.down.has(Keys::named("SHIFT")) {
            self.held = 0.0;
            return false;
        }
        let down = |d: Direction| i32::from(keys.lanes.held[d.index()]);
        let way = down(Direction::Up) - down(Direction::Down);
        let mut by = -turn;
        if way == 0 || turn != 0 {
            self.held = 0.0;
        } else {
            let ticks = |t: f32| ((t - REPEAT_AFTER) / REPEAT_EVERY).floor().max(-1.0) as i32 + 1;
            let before = ticks(self.held);
            self.held += dt.clamp(0.0, 0.25);
            by = way * (ticks(self.held) - before);
        }
        let to = (self.settings.offset_ms + by).clamp(OFFSET_RANGE.0, OFFSET_RANGE.1);
        if to != self.settings.offset_ms {
            (self.settings.offset_ms, self.changed) = (to, true);
            self.write_offset();
            if turn != 0 {
                self.play(MenuSfx::Scroll);
            }
        }
        true
    }

    fn step_difficulties(&mut self, keys: &KeyFrame) -> PauseAction {
        if keys.back {
            self.page = Page::List;
            self.play(MenuSfx::Cancel);
        } else if keys.pause {
            // A de agora só volta à lista: para recomeçar há o item dele.
            if self.level != self.info.current
                && let Some(c) = self.info.choices.get(self.level)
            {
                return PauseAction::Change(c.clone());
            }
            self.page = Page::List;
            self.play(MenuSfx::Cancel);
        }
        PauseAction::Stay
    }

    fn step_options(&mut self, dt: f32, keys: &KeyFrame) {
        let k = self.kit.get_or_insert_with(Kit::bare);
        let on = |l: &[bool; 4], d: Direction| l[d.index()];
        let (hit, held) = (&keys.lanes.pressed, &keys.lanes.held);
        let input = MenuInput {
            up: on(hit, Direction::Up),
            down: on(hit, Direction::Down),
            left: on(hit, Direction::Left),
            right: on(hit, Direction::Right),
            accept: keys.pause,
            back: keys.back,
            held: [Direction::Up, Direction::Down, Direction::Left, Direction::Right].map(|d| on(held, d)),
            ..MenuInput::default()
        };
        let before = self.settings.clone();
        // Fora dos menus, sair das opções é voltar para a pausa.
        if k.options.update(&input, dt, &mut k.ctx, &mut self.settings) != Transition::Stay {
            self.page = Page::List;
        }
        if self.settings != before {
            self.changed = true;
            self.message = if self.settings.modifiers != before.modifiers {
                tr("As regras novas valem quando a musica abrir de novo.", "The new rules apply the next time the song opens.")
            } else {
                ""
            };
            // O idioma pode ter mudado.
            self.write();
        }
    }

    /// Uma vez por frame, antes do desenho: na primeira pausa carrega as letras, o fundo das opções e os sons.
    pub fn sync(&mut self, store: &mut dyn TextureStore, audible: bool) {
        if !self.open {
            return;
        }
        let k = self.kit.get_or_insert_with(Kit::bare);
        if !k.dressed {
            k.dressed = true;
            if audible {
                k.ctx.audio = MenuAudio::load(MenuSfx::ALL.map(|s| crate::assets::find_sound(s.file_stem())), None);
            }
            let (ctx, options) = (&mut k.ctx, &mut k.options);
            k.textures.track(store, |s| {
                ctx.alphabet = crate::alphabet::Alphabet::load_with(s);
                options.dress(s);
            });
        }
        k.options.sync_medals(store);
    }

    /// Devolve ao `store` o que [`sync`](Self::sync) carregou.
    pub fn release(&mut self, store: &mut dyn TextureStore) {
        if let Some(mut k) = self.kit.take() {
            k.options.close_medals(store);
            k.textures.release_all(store);
        }
        if self.page == Page::Options {
            self.page = Page::List;
        }
    }

    /// Por cima do que já está na lista, com a câmera da tela. `dark`: escurece a cena (a pausa de um mod traz o próprio escuro).
    pub fn render(&self, out: &mut RenderList, m: &dyn TextMetrics, dark: bool) {
        if self.page == Page::Options {
            if let Some(k) = &self.kit {
                k.options.render(&k.ctx, out, m);
            }
            return;
        }
        let k = (self.time / ENTER_S).clamp(0.0, 1.0);
        let ease = 1.0 - (1.0 - k).powi(3);
        if dark {
            out.rect(0.0, 0.0, VIRTUAL_W, VIRTUAL_H, (ease * 153.0) as u32);
        }
        let write = |out: &mut RenderList, text: &str, x: f32, y: f32, h: f32, color: Color| match &self.kit {
            Some(k) if k.ctx.alphabet.covers(text) => k.ctx.alphabet.draw(out, m, text, x, y, h, color, 0.0),
            _ => text_outlined(out, text, x, y + h * 0.82, h, color, 0.0),
        };
        let slide = (1.0 - ease) * -160.0;
        match self.page {
            Page::Difficulties => {
                // Uma janela de sete em volta da escolhida.
                let n = self.info.choices.len();
                let first = self.level.saturating_sub(3).min(n.saturating_sub(7));
                for (i, c) in self.info.choices.iter().enumerate().skip(first).take(7) {
                    self.row(out, &write, &c.label, i - first, i == self.level, slide);
                }
            }
            _ => {
                for (i, item) in PauseItem::ALL.into_iter().enumerate() {
                    self.row(out, &write, item.label(self.info.practice), i, i == self.at, slide);
                }
            }
        }
        for (i, line) in self.lines.iter().enumerate() {
            // Um nome comprido encolhe, e não passa por cima da lista.
            let size = crate::mods_menu::fit(m, line, if i == 0 { 38.0 } else { 30.0 }, VIRTUAL_W * 0.46);
            text_outlined(out, line, VIRTUAL_W - 24.0, 44.0 + i as f32 * 38.0 - slide * 0.1, size, Color::new(1.0, 1.0, 1.0, ease), 1.0);
        }
        if self.info.practice {
            text_outlined(out, tr("MODO TREINO: SEM RECORDE", "PRACTICE MODE: NO RECORD"), VIRTUAL_W - 24.0, 44.0 + 4.0 * 38.0, 28.0, Color::new(1.0, 0.45, 0.45, ease), 1.0);
        }
        text_outlined(out, &self.offset, VIRTUAL_W - 24.0, VIRTUAL_H - 46.0, 28.0, Color::new(1.0, 1.0, 1.0, ease), 1.0);
        text_outlined(out, tr("Shift + Cima/Baixo", "Shift + Up/Down"), VIRTUAL_W - 24.0, VIRTUAL_H - 18.0, 22.0, Color::new(0.8, 0.8, 0.8, ease), 1.0);
        if !self.message.is_empty() {
            out.rect(0.0, VIRTUAL_H - 48.0, VIRTUAL_W * 0.68, 48.0, 0x0000_00B0);
            let size = crate::mods_menu::fit(m, self.message, 24.0, VIRTUAL_W * 0.68 - 48.0);
            out.text(crate::gfx::FontId::Ui, self.message, 24.0, VIRTUAL_H - 16.0, size, c32(Color::new(1.0, 0.85, 0.5, 1.0)), crate::gfx::Align::Left);
        }
    }

    fn row(&self, out: &mut RenderList, write: &dyn Fn(&mut RenderList, &str, f32, f32, f32, Color), text: &str, i: usize, on: bool, slide: f32) {
        let h = if on { 58.0 } else { 50.0 };
        let y = 92.0 + i as f32 * ROW + (ROW - h) / 2.0 - 20.0;
        let x = LEFT + if on { 26.0 } else { 0.0 } + slide;
        write(out, text, x, y, h, if on { WHITE } else { Color::new(1.0, 1.0, 1.0, 0.55) });
        if on {
            out.tri([x - 34.0, y + 12.0], [x - 34.0, y + h - 12.0], [x - 12.0, y + h / 2.0], 0xFFFF_FFFF);
        }
    }
}
