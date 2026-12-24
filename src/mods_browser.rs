//! Downloader de mods dentro do menu de mods: lista simples do GameBanana, uma página por tela, com a barra de progresso
//! e a linha de status no rodapé (no estilo do Psych Online).
//!
//! A tela nunca espera: rede, extração e disco ficam nas [`Task`]s de [`crate::mod_download`], e o [`ModsBrowser::update`]
//! só lê as mensagens que já chegaram. Os textos são montados quando algo muda; o desenho não aloca.

use crate::audio::MenuSfx;
use crate::gfx::{Align, FontId, RenderList, TextMetrics};
use crate::menu::{wrap_index, MenuContext, MenuInput};
use crate::mod_download::api::{ModEntry, Page, RemoteFile, PER_PAGE};
use crate::mod_download::install::{scan_installed, Installed, Meta};
use crate::mod_download::net::Http;
use crate::mod_download::{install_mod, list_files, list_mods, DlError, Event, Phase, Progress, Task};
use crate::mods_menu::fit;
use crate::render::{VIRTUAL_H, VIRTUAL_W};
use std::collections::HashMap;
use std::fmt::Write;
use std::path::PathBuf;
use std::sync::Arc;

/// Espera antes de pedir uma página: folhear depressa vira um pedido só.
const PAGE_DELAY: f32 = 0.25;
const MAX_QUERY: usize = 40;

const LIST_Y: f32 = 112.0;
const ROW_H: f32 = 33.0;
const LEFT: f32 = 60.0;
const RIGHT: f32 = VIRTUAL_W - 60.0;
const FOOTER_Y: f32 = 618.0;
/// `x, y, largura, altura`.
type Area = (f32, f32, f32, f32);
const SEARCH: Area = (LEFT, 58.0, 700.0, 38.0);
const PREV: Area = (RIGHT - 300.0, 58.0, 40.0, 38.0);
const NEXT: Area = (RIGHT - 40.0, 58.0, 40.0, 38.0);

const WHITE: u32 = 0xFFFF_FFFF;
const GRAY: u32 = 0xB4B8_C6FF;
const DIM: u32 = 0x9CA0_B2FF;
const GREEN: u32 = 0x8CFF_8CFF;
const YELLOW: u32 = 0xFFE0_70FF;
const RED: u32 = 0xFF8C_8CFF;
const ACCENT: u32 = 0x71A0_FDFF;

const HELP_LIST: &str = "Cima/Baixo: escolher | Esq/Dir: pagina | Enter: baixar | Tab: buscar | Esc: voltar";
const HELP_FILES: &str = "Cima/Baixo: escolher o arquivo | Enter: baixar | Esc: voltar a lista";
const HELP_SEARCH: &str = "Digite o nome do mod | Enter: buscar | Esc: desistir";
const HELP_BUSY: &str = "Cima/Baixo: escolher | Esq/Dir: pagina | Tab: buscar | Esc: cancelar o download";

/// O que a tela pede ao menu de mods.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrowserAction {
    Stay,
    Close,
    /// Um mod entrou em `mods/` (ou foi atualizado).
    Installed(Box<Installed>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tone {
    Info,
    Good,
    Bad,
}

/// Linha pronta para desenhar.
#[derive(Debug, Default)]
struct Line {
    name: String,
    right: String,
    tag: &'static str,
    tag_color: u32,
    /// Texto do rodapé com a linha escolhida.
    info: String,
}

/// Mod à espera da escolha do arquivo.
struct Files {
    entry: ModEntry,
    files: Vec<RemoteFile>,
    selected: usize,
    lines: Vec<Line>,
}

struct Install {
    task: Task<Installed>,
    name: String,
    progress: Option<Progress>,
}

pub struct ModsBrowser {
    http: Arc<dyn Http>,
    mods_dir: PathBuf,
    installed: HashMap<u64, Meta>,

    query: String,
    /// Texto do campo enquanto é editado.
    typing: Option<String>,
    page: u32,
    pages: u32,
    mods: Vec<ModEntry>,
    lines: Vec<Line>,
    selected: usize,

    /// Segundos até pedir a página atual.
    fetch_in: Option<f32>,
    list: Option<Task<Page>>,
    files: Option<(ModEntry, Task<Vec<RemoteFile>>)>,
    choosing: Option<Files>,
    install: Option<Install>,
    /// Segundos em que o servidor pediu para não insistir.
    cooldown: f32,

    status: String,
    tone: Tone,
    search_label: String,
    page_label: String,
    pointer: Option<(i16, i16)>,
}

impl ModsBrowser {
    /// Abre já pedindo a primeira página. `mods_dir` = pasta `mods/` do jogo.
    pub fn new(http: Arc<dyn Http>, mods_dir: PathBuf) -> Self {
        let mut s = Self {
            installed: scan_installed(&mods_dir),
            http,
            mods_dir,
            query: String::new(),
            typing: None,
            page: 1,
            pages: 1,
            mods: Vec::new(),
            lines: Vec::new(),
            selected: 0,
            fetch_in: None,
            list: None,
            files: None,
            choosing: None,
            install: None,
            cooldown: 0.0,
            status: String::new(),
            tone: Tone::Info,
            search_label: String::new(),
            page_label: String::new(),
            pointer: None,
        };
        s.request_page(1, 0.0);
        s
    }

    pub fn status(&self) -> &str {
        &self.status
    }

    pub fn page(&self) -> u32 {
        self.page
    }

    /// Nomes das linhas na tela (mods ou arquivos).
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.visible().0.iter().map(|l| l.name.as_str())
    }

    pub fn is_typing(&self) -> bool {
        self.typing.is_some()
    }

    /// Há um download ou extração em andamento.
    pub fn is_installing(&self) -> bool {
        self.install.is_some()
    }

    fn visible(&self) -> (&[Line], usize) {
        match &self.choosing {
            Some(f) => (&f.lines, f.selected),
            None => (&self.lines, self.selected),
        }
    }

    fn say(&mut self, tone: Tone, text: &str) {
        self.status.clear();
        self.status.push_str(text);
        self.tone = tone;
    }

    fn quiet(&mut self) {
        // O aviso de espera e o progresso ficam até acabarem.
        if self.cooldown <= 0.0 && self.install.is_none() {
            self.say(Tone::Info, "");
        }
    }

    fn fail(&mut self, e: &DlError) {
        if let DlError::RateLimited(secs) = e {
            self.cooldown = *secs as f32;
        }
        self.say(if *e == DlError::Cancelled { Tone::Info } else { Tone::Bad }, &e.to_string());
    }

    fn relabel(&mut self) {
        self.search_label.clear();
        self.search_label.push_str(match (&self.typing, self.query.is_empty()) {
            (Some(t), _) => t,
            (None, false) => &self.query,
            (None, true) => "Buscar mods (Tab)",
        });
        if self.typing.is_some() {
            self.search_label.push('_');
        }
        self.page_label.clear();
        let _ = write!(self.page_label, "{} / {}", self.page, self.pages);
    }

    fn request_page(&mut self, page: u32, delay: f32) {
        self.page = page.clamp(1, self.pages.max(1));
        // O pedido anterior, se houver, já não interessa: largar a tarefa a cancela.
        self.list = None;
        self.files = None;
        self.mods.clear();
        self.lines.clear();
        self.selected = 0;
        self.fetch_in = Some(delay);
        self.quiet();
        self.relabel();
    }

    /// Uma vez por frame. Nunca bloqueia.
    pub fn update(&mut self, input: &MenuInput, dt: f32, ctx: &mut MenuContext) -> BrowserAction {
        self.tick(dt);
        self.poll_list();
        self.poll_files(ctx);
        let done = self.poll_install(ctx);
        if self.typing.is_some() {
            self.update_search(input, ctx);
        } else if self.update_keys(input, ctx) == BrowserAction::Close {
            return BrowserAction::Close;
        }
        done.map_or(BrowserAction::Stay, |i| BrowserAction::Installed(Box::new(i)))
    }

    fn tick(&mut self, dt: f32) {
        if self.cooldown > 0.0 {
            let before = self.cooldown.ceil();
            self.cooldown = (self.cooldown - dt).max(0.0);
            if self.install.is_some() {
                // A linha é do progresso.
            } else if self.cooldown == 0.0 {
                self.say(Tone::Info, "");
            } else if self.cooldown.ceil() != before {
                let e = DlError::RateLimited(self.cooldown.ceil() as u32);
                self.say(Tone::Bad, &e.to_string());
            }
        }
        if let Some(t) = &mut self.fetch_in {
            *t -= dt;
            if *t <= 0.0 && self.cooldown <= 0.0 {
                self.fetch_in = None;
                self.list = Some(list_mods(self.http.clone(), &self.query, self.page));
            }
        }
    }

    fn poll_list(&mut self) {
        let Some(Event::Done(r)) = self.list.as_ref().and_then(Task::poll) else { return };
        self.list = None;
        match r {
            Ok(p) => {
                self.pages = p.pages();
                self.mods = p.mods;
                self.rebuild_lines();
                if p.hidden > 0 && self.install.is_none() {
                    let msg = format!("{} mod(s) desta pagina ocultos pela classificacao de conteudo.", p.hidden);
                    self.say(Tone::Info, &msg);
                }
            }
            Err(e) => self.fail_list(&e),
        }
        self.relabel();
    }

    fn fail_list(&mut self, e: &DlError) {
        self.fail(e);
        if matches!(e, DlError::RateLimited(_)) {
            // Tenta sozinho quando a espera acabar.
            self.fetch_in = Some(0.0);
        }
    }

    fn rebuild_lines(&mut self) {
        self.lines = self.mods.iter().map(|m| mod_line(m, self.installed.get(&m.id))).collect();
        self.selected = self.selected.min(self.lines.len().saturating_sub(1));
    }

    fn poll_files(&mut self, ctx: &mut MenuContext) {
        let Some(Event::Done(r)) = self.files.as_ref().and_then(|(_, t)| t.poll()) else { return };
        let Some((entry, _)) = self.files.take() else { return };
        self.quiet();
        match r {
            // Um arquivo só não precisa de escolha.
            Ok(mut files) if files.len() == 1 => {
                if let Some(f) = files.pop() {
                    self.start_install(entry, f, ctx);
                }
            }
            Ok(files) => {
                let lines = files.iter().map(file_line).collect();
                self.choosing = Some(Files { entry, files, selected: 0, lines });
            }
            Err(e) => self.fail(&e),
        }
    }

    fn start_install(&mut self, entry: ModEntry, file: RemoteFile, ctx: &mut MenuContext) {
        if let Some(why) = &file.blocked {
            let why = why.clone();
            self.fail(&why);
            ctx.audio.play(MenuSfx::Cancel);
            return;
        }
        self.choosing = None;
        let name = entry.name.clone();
        self.install = Some(Install { task: install_mod(self.http.clone(), self.mods_dir.clone(), entry, file), name, progress: None });
        self.say(Tone::Info, "Preparando o download...");
        ctx.audio.play(MenuSfx::Confirm);
    }

    fn poll_install(&mut self, ctx: &mut MenuContext) -> Option<Installed> {
        let (mut last, mut done) = (None, None);
        // Várias mensagens podem chegar no mesmo frame: só a última conta.
        while let Some(e) = self.install.as_ref().filter(|_| done.is_none()).and_then(|i| i.task.poll()) {
            match e {
                Event::Progress(p) => last = Some(p),
                Event::Done(r) => done = Some(r),
            }
        }
        if let (Some(p), Some(i), None) = (last, &mut self.install, &done) {
            i.progress = Some(p);
            if !i.task.is_cancelled() {
                self.status.clear();
                write_progress(&mut self.status, &i.name, p);
                self.tone = Tone::Info;
            }
        }
        let r = done?;
        self.install = None;
        match r {
            Ok(i) => {
                let verb = if i.replaced { "atualizado" } else { "instalado" };
                self.say(Tone::Good, &format!("{} {verb} em mods/{}.", i.meta.name, i.folder));
                self.installed.insert(i.meta.id, i.meta.clone());
                self.rebuild_lines();
                ctx.audio.play(MenuSfx::Confirm);
                Some(i)
            }
            Err(e) => {
                self.fail(&e);
                ctx.audio.play(MenuSfx::Cancel);
                None
            }
        }
    }

    fn update_search(&mut self, input: &MenuInput, ctx: &mut MenuContext) {
        let Some(text) = &mut self.typing else { return };
        let clicked_out = input.pointer.click && !inside(SEARCH, input);
        for &c in input.text.typed.chars() {
            if text.chars().count() < MAX_QUERY {
                text.push(c);
            }
        }
        if input.text.erase {
            text.pop();
        }
        if input.text.enter {
            let query = text.trim().to_string();
            // A API recusa uma letra só.
            if query.chars().count() == 1 {
                self.say(Tone::Bad, "Digite pelo menos 2 letras.");
                ctx.audio.play(MenuSfx::Cancel);
                return;
            }
            self.query = query;
            self.typing = None;
            self.pages = 1;
            self.request_page(1, 0.0);
            ctx.audio.play(MenuSfx::Confirm);
        } else if input.text.escape || input.tab || clicked_out {
            self.typing = None;
            ctx.audio.play(MenuSfx::Cancel);
        }
        self.relabel();
    }

    fn update_keys(&mut self, input: &MenuInput, ctx: &mut MenuContext) -> BrowserAction {
        if input.back {
            ctx.audio.play(MenuSfx::Cancel);
            return self.go_back();
        }
        let listing = self.choosing.is_none();
        if input.tab || (input.pointer.click && inside(SEARCH, input)) {
            self.choosing = None;
            self.files = None;
            self.typing = Some(self.query.clone());
            self.quiet();
            self.relabel();
            ctx.audio.play(MenuSfx::Scroll);
            return BrowserAction::Stay;
        }
        if input.refresh && listing {
            self.request_page(self.page, 0.0);
            return BrowserAction::Stay;
        }

        let hovered = self.hovered(input);
        let count = self.visible().0.len();
        let mut to = None;
        let v = input.vertical() + i32::from(input.pointer.wheel);
        if v != 0 && count > 0 {
            to = Some(wrap_index(self.visible().1, v.signum(), count));
        } else if self.pointer_moved(input) || input.pointer.click {
            to = hovered.filter(|h| *h != self.visible().1);
        }
        if let Some(i) = to {
            match &mut self.choosing {
                Some(f) => f.selected = i,
                None => {
                    self.selected = i;
                    // O arquivo pedido era o da linha anterior.
                    self.files = None;
                }
            }
            self.quiet();
            ctx.audio.play(MenuSfx::Scroll);
        }

        let click = |a: Area| input.pointer.click && inside(a, input);
        let turn = input.horizontal() + i32::from(click(NEXT)) - i32::from(click(PREV));
        if turn != 0 && listing {
            let page = if turn > 0 { self.page.saturating_add(1) } else { self.page - 1 };
            if (1..=self.pages).contains(&page) {
                self.request_page(page, PAGE_DELAY);
                ctx.audio.play(MenuSfx::Scroll);
            }
        } else if input.accept || (input.pointer.click && hovered.is_some()) {
            self.accept(ctx);
        }
        BrowserAction::Stay
    }

    /// Esc: cancela o download, sai da escolha de arquivo, limpa a busca ou fecha, nesta ordem.
    fn go_back(&mut self) -> BrowserAction {
        if let Some(i) = &self.install {
            i.task.cancel();
            self.say(Tone::Info, "Cancelando...");
        } else if self.choosing.take().is_some() || self.files.take().is_some() {
            self.quiet();
        } else if !self.query.is_empty() {
            self.query.clear();
            self.pages = 1;
            self.request_page(1, 0.0);
        } else {
            return BrowserAction::Close;
        }
        BrowserAction::Stay
    }

    fn accept(&mut self, ctx: &mut MenuContext) {
        if self.install.is_some() {
            // O progresso continua na linha de status; um download por vez.
            ctx.audio.play(MenuSfx::Cancel);
            return;
        }
        if let Some(f) = &self.choosing {
            if let Some(file) = f.files.get(f.selected) {
                let (entry, file) = (f.entry.clone(), file.clone());
                self.start_install(entry, file, ctx);
            }
            return;
        }
        if self.list.is_some() || self.fetch_in.is_some() || self.files.is_some() {
            return;
        }
        let Some(m) = self.mods.get(self.selected).cloned() else {
            // Lista vazia (erro de rede, por exemplo): Enter tenta de novo.
            self.request_page(self.page, 0.0);
            return;
        };
        if self.cooldown > 0.0 {
            ctx.audio.play(MenuSfx::Cancel);
        } else if self.installed.get(&m.id).is_some_and(|i| !i.outdated(&m)) {
            self.say(Tone::Good, "Este mod ja esta instalado e atualizado.");
            ctx.audio.play(MenuSfx::Cancel);
        } else {
            self.say(Tone::Info, "Procurando os arquivos do mod...");
            self.files = Some((m.clone(), list_files(self.http.clone(), m.id)));
            ctx.audio.play(MenuSfx::Scroll);
        }
    }

    fn hovered(&self, input: &MenuInput) -> Option<usize> {
        let (x, y) = (f32::from(input.pointer.x), f32::from(input.pointer.y));
        if !(LEFT - 16.0..RIGHT + 16.0).contains(&x) || y < LIST_Y {
            return None;
        }
        let (lines, selected) = self.visible();
        let i = first_line(lines.len(), selected) + ((y - LIST_Y) / ROW_H) as usize;
        (i < lines.len() && y < LIST_Y + PER_PAGE as f32 * ROW_H).then_some(i)
    }

    /// Mouse parado não disputa a seleção com o teclado.
    fn pointer_moved(&mut self, input: &MenuInput) -> bool {
        let now = (input.pointer.x, input.pointer.y);
        self.pointer.replace(now).is_some_and(|before| before != now)
    }

    pub fn render(&self, out: &mut RenderList, m: &dyn TextMetrics) {
        out.rect(0.0, 0.0, VIRTUAL_W, VIRTUAL_H, 0x0A0A_12C8);
        let title = self.choosing.as_ref().map_or("BAIXAR MODS - GAMEBANANA", |f| f.entry.name.as_str());
        out.text(FontId::Ui, title, LEFT, 40.0, fit(m, title, 34.0, RIGHT - LEFT), WHITE, Align::Left);
        if self.choosing.is_none() {
            self.render_top_bar(out, m);
        }

        let (lines, selected) = self.visible();
        let first = first_line(lines.len(), selected);
        for (i, l) in lines.iter().enumerate().skip(first).take(PER_PAGE as usize) {
            render_line(out, m, l, LIST_Y + (i - first) as f32 * ROW_H, i == selected);
        }
        if lines.is_empty() {
            let msg = if self.list.is_some() || self.fetch_in.is_some() { "Carregando..." } else { "Nada por aqui. Enter: tentar de novo" };
            out.text(FontId::Ui, msg, VIRTUAL_W / 2.0, 360.0, 30.0, GRAY, Align::Center);
        }
        self.render_footer(out, m);
    }

    fn render_top_bar(&self, out: &mut RenderList, m: &dyn TextMetrics) {
        let (x, y, w, h) = SEARCH;
        out.rect(x, y, w, h, 0x0000_0090);
        out.rect(x, y + h - 2.0, w, 2.0, if self.typing.is_some() { ACCENT } else { DIM });
        let color = if self.typing.is_some() || !self.query.is_empty() { WHITE } else { DIM };
        out.text(FontId::Ui, &self.search_label, x + 12.0, y + 26.0, fit(m, &self.search_label, 26.0, w - 24.0), color, Align::Left);
        for ((x, y, w, _), label, on) in [(PREV, "<", self.page > 1), (NEXT, ">", self.page < self.pages)] {
            out.text(FontId::Ui, label, x + w / 2.0, y + 28.0, 34.0, if on { WHITE } else { DIM }, Align::Center);
        }
        out.text(FontId::Ui, &self.page_label, (PREV.0 + PREV.2 + NEXT.0) / 2.0, y + 26.0, 26.0, GRAY, Align::Center);
    }

    fn render_footer(&self, out: &mut RenderList, m: &dyn TextMetrics) {
        out.rect(0.0, FOOTER_Y, VIRTUAL_W, VIRTUAL_H - FOOTER_Y, 0x0000_00B0);
        let (lines, selected) = self.visible();
        let (text, color) = if self.status.is_empty() {
            (lines.get(selected).map_or("", |l| l.info.as_str()), GRAY)
        } else {
            (self.status.as_str(), match self.tone {
                Tone::Info => WHITE,
                Tone::Good => GREEN,
                Tone::Bad => RED,
            })
        };
        out.text(FontId::Ui, text, LEFT, FOOTER_Y + 32.0, fit(m, text, 26.0, RIGHT - LEFT), color, Align::Left);
        if let Some(i) = &self.install {
            let y = FOOTER_Y + 45.0;
            out.rect(LEFT, y, RIGHT - LEFT, 14.0, 0xFFFF_FF28);
            let ratio = i.progress.map_or(0.0, |p| p.ratio());
            let color = if i.progress.is_some_and(|p| p.phase == Phase::Extract) { GREEN } else { ACCENT };
            out.rect(LEFT, y, (RIGHT - LEFT) * ratio, 14.0, color);
        }
        let help = match (&self.typing, &self.choosing, &self.install) {
            (Some(_), ..) => HELP_SEARCH,
            (_, Some(_), _) => HELP_FILES,
            (.., Some(_)) => HELP_BUSY,
            _ => HELP_LIST,
        };
        out.text(FontId::Ui, help, LEFT, VIRTUAL_H - 14.0, 20.0, DIM, Align::Left);
    }
}

/// Primeira linha na tela (só rola se um mod tiver mais arquivos do que cabe).
fn first_line(count: usize, selected: usize) -> usize {
    let fits = PER_PAGE as usize;
    if count <= fits { 0 } else { selected.saturating_sub(fits / 2).min(count - fits) }
}

fn inside((x, y, w, h): Area, input: &MenuInput) -> bool {
    (x..x + w).contains(&f32::from(input.pointer.x)) && (y..y + h).contains(&f32::from(input.pointer.y))
}

fn render_line(out: &mut RenderList, m: &dyn TextMetrics, l: &Line, y: f32, active: bool) {
    const NAME_W: f32 = 700.0;
    if active {
        out.rect(LEFT - 16.0, y, RIGHT - LEFT + 32.0, ROW_H, 0xFFFF_FF24);
        out.rect(LEFT - 16.0, y, 4.0, ROW_H, ACCENT);
    }
    let base = y + 23.0;
    out.text(FontId::Ui, &l.name, LEFT, base, fit(m, &l.name, 26.0, NAME_W), if active { WHITE } else { GRAY }, Align::Left);
    out.text(FontId::Ui, l.tag, LEFT + NAME_W + 20.0, base, 20.0, l.tag_color, Align::Left);
    out.text(FontId::Ui, &l.right, RIGHT, base, fit(m, &l.right, 20.0, 300.0), DIM, Align::Right);
}

fn mod_line(m: &ModEntry, installed: Option<&Meta>) -> Line {
    let (tag, tag_color) = match installed {
        Some(i) if i.outdated(m) => ("ATUALIZAR", YELLOW),
        Some(_) => ("INSTALADO", GREEN),
        None => ("", 0),
    };
    let version = if m.version.is_empty() { String::new() } else { format!("versao {}", m.version) };
    let likes = format!("{} curtidas", m.likes);
    let by = if m.author.is_empty() { String::new() } else { format!("por {}", m.author) };
    let info = [by, version, likes].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" | ");
    Line { name: m.name.clone(), right: m.category.clone(), tag, tag_color, info }
}

fn file_line(f: &RemoteFile) -> Line {
    let (tag, tag_color) = match &f.blocked {
        None => ("", 0),
        Some(DlError::Unsupported(_)) => ("SO .ZIP", YELLOW),
        Some(_) => ("BLOQUEADO", RED),
    };
    let mut right = String::new();
    write_size(&mut right, f.size);
    let info = match &f.blocked {
        Some(why) => why.to_string(),
        None if f.version.is_empty() => f.description.clone(),
        None if f.description.is_empty() => format!("versao {}", f.version),
        None => format!("{} | versao {}", f.description, f.version),
    };
    Line { name: f.name.clone(), right, tag, tag_color, info }
}

fn write_size(out: &mut String, bytes: u64) {
    let mb = bytes as f64 / (1024.0 * 1024.0);
    let _ = if mb >= 1.0 { write!(out, "{mb:.1} MB") } else { write!(out, "{:.0} KB", bytes as f64 / 1024.0) };
}

fn write_progress(out: &mut String, name: &str, p: Progress) {
    let verb = match p.phase {
        Phase::Download => "Baixando",
        Phase::Extract => "Extraindo",
    };
    let _ = write!(out, "{verb} {name}: ");
    write_size(out, p.done);
    if p.total > 0 {
        out.push_str(" de ");
        write_size(out, p.total);
        let _ = write!(out, " ({:.0}%)", p.ratio() * 100.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::MenuAudio;
    use crate::gfx::{RenderCmd, LOGICAL_HD};
    use crate::mod_download::net::Sink;
    use crate::mod_download::unzip::tests::make_zip;
    use crate::mod_download::{Cancel, Result};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    struct Mono;
    impl TextMetrics for Mono {
        fn measure(&self, _: FontId, size: f32, s: &str) -> f32 {
            s.chars().count() as f32 * size * 0.5
        }
    }

    /// GameBanana de mentira. Com `stall`, o download manda metade e espera o cancelamento.
    #[derive(Default)]
    struct Fake {
        urls: Mutex<Vec<String>>,
        limit_next: AtomicBool,
        stall: AtomicBool,
    }

    fn zip() -> Vec<u8> {
        make_zip(&[("Mod/pack.json", br#"{"name":"Alfa"}"#, 0), ("Mod/images/a.png", b"png", 0)])
    }

    impl Http for Fake {
        fn get(&self, url: &str, cancel: &Cancel, sink: Sink) -> Result<()> {
            self.urls.lock().expect("urls").push(url.to_string());
            if self.limit_next.swap(false, Ordering::Relaxed) {
                return Err(DlError::RateLimited(3));
            }
            let clean = |id: u32, name: &str, size: usize| {
                format!(r#"{{"_idRow":{id},"_sFile":"{name}","_nFilesize":{size},"_sAvState":"done","_sAvResult":"clean"}}"#)
            };
            let body = if url.contains("/Mod/1/") {
                format!(r#"{{"_aFiles":[{}]}}"#, clean(10, "a.zip", zip().len())).into_bytes()
            } else if url.contains("/Mod/2/") {
                format!(r#"{{"_aFiles":[{},{}]}}"#, clean(20, "b.7z", 5), clean(10, "b.zip", zip().len())).into_bytes()
            } else if url.contains("/Mod/") && url.contains("DownloadPage") {
                br#"{"_aFiles":[]}"#.to_vec()
            } else if url.contains("/dl/") {
                let z = zip();
                if self.stall.load(Ordering::Relaxed) {
                    sink(&z[..z.len() / 2], None)?;
                    loop {
                        cancel.check()?;
                        std::thread::sleep(Duration::from_millis(1));
                    }
                }
                z
            } else if url.contains("Generic_Name") {
                br#"{"_aMetadata":{"_nRecordCount":0},"_aRecords":[]}"#.to_vec()
            } else {
                let page = if url.contains("_nPage=2&") { 100 } else { 0 };
                let rec = |i: u32, n: &str| format!(r#"{{"_idRow":{},"_sName":"{n}","_sVersion":"1.0","_nLikeCount":5}}"#, i + page);
                format!(r#"{{"_aMetadata":{{"_nRecordCount":31}},"_aRecords":[{},{},{}]}}"#, rec(1, "Alfa"), rec(2, "Beta"), rec(3, "Gama")).into_bytes()
            };
            sink(&body, Some(body.len() as u64))
        }
    }

    struct Rig {
        dir: PathBuf,
        fake: Arc<Fake>,
        ctx: MenuContext,
        b: ModsBrowser,
    }

    impl Rig {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("moonlua-browser-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("mods")).expect("pasta");
            let fake = Arc::new(Fake::default());
            let b = ModsBrowser::new(fake.clone(), dir.join("mods"));
            let mut r = Self { dir, fake, ctx: MenuContext::new(MenuAudio::silent()), b };
            r.until(|b| b.names().count() == 3);
            r
        }

        fn step(&mut self, f: impl FnOnce(&mut MenuInput)) -> BrowserAction {
            let mut i = MenuInput::default();
            f(&mut i);
            self.b.update(&i, 0.016, &mut self.ctx)
        }

        /// Roda frames até `ok`; devolve o que foi instalado no caminho.
        fn until(&mut self, ok: impl Fn(&ModsBrowser) -> bool) -> Option<Installed> {
            let start = Instant::now();
            let mut got = None;
            while !ok(&self.b) {
                assert!(start.elapsed() < Duration::from_secs(20), "parou em: {}", self.b.status());
                if let BrowserAction::Installed(i) = self.step(|_| {}) {
                    got = Some(*i);
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            got
        }

        fn last_url(&self) -> String {
            self.fake.urls.lock().expect("urls").last().cloned().unwrap_or_default()
        }

        fn requests(&self) -> usize {
            self.fake.urls.lock().expect("urls").len()
        }
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn single_file_mod_installs_and_is_marked() {
        let mut r = Rig::new("instala");
        r.step(|i| i.accept = true);
        let got = r.until(|b| b.status().contains("instalado em")).expect("instalado");
        assert_eq!((got.folder.as_str(), got.meta.id), ("alfa", 1));
        assert!(r.dir.join("mods/alfa/images/a.png").is_file());
        assert_eq!(r.b.lines[0].tag, "INSTALADO");
        // De novo: nada a baixar.
        let n = r.requests();
        r.step(|i| i.accept = true);
        assert!(r.b.status().contains("ja esta instalado"));
        assert_eq!(r.requests(), n);
        // Reaberta, a tela lembra; versão nova no site vira ATUALIZAR.
        let meta = scan_installed(&r.dir.join("mods"));
        let newer = ModEntry { id: 1, version: "2.0".into(), ..Default::default() };
        assert_eq!(mod_line(&newer, meta.get(&1)).tag, "ATUALIZAR");
    }

    #[test]
    fn several_files_ask_which_and_refuse_other_formats() {
        let mut r = Rig::new("arquivos");
        r.step(|i| i.down = true);
        r.step(|i| i.accept = true);
        r.until(|b| b.choosing.is_some());
        assert_eq!(r.b.names().collect::<Vec<_>>(), ["b.7z", "b.zip"]);
        r.step(|i| i.accept = true);
        assert!(r.b.status().contains(".7z") && !r.b.is_installing());
        // Esc volta para a lista, no mesmo lugar.
        assert_eq!(r.step(|i| i.back = true), BrowserAction::Stay);
        assert_eq!((r.b.names().next(), r.b.selected), (Some("Alfa"), 1));
        r.step(|i| i.accept = true);
        r.until(|b| b.choosing.is_some());
        r.step(|i| i.down = true);
        r.step(|i| i.accept = true);
        assert!(r.until(|b| !b.is_installing()).is_some());
        assert!(r.dir.join("mods/beta/pack.json").is_file());
    }

    #[test]
    fn cancel_keeps_the_screen_and_cleans_up() {
        let mut r = Rig::new("cancela");
        r.fake.stall.store(true, Ordering::Relaxed);
        r.step(|i| i.accept = true);
        r.until(|b| b.status().starts_with("Baixando Alfa"));
        // A lista continua viva; outro Enter não começa um segundo download.
        r.step(|i| i.down = true);
        r.step(|i| i.accept = true);
        assert!(r.b.is_installing() && r.b.files.is_none());
        assert_eq!(r.step(|i| i.back = true), BrowserAction::Stay);
        assert!(r.until(|b| !b.is_installing()).is_none());
        assert_eq!(r.b.status(), "Cancelado.");
        assert_eq!(std::fs::read_dir(r.dir.join("mods")).expect("ler").count(), 0);
        assert_eq!(r.step(|i| i.back = true), BrowserAction::Close);
    }

    #[test]
    fn rate_limit_counts_down_and_retries_alone() {
        let mut r = Rig::new("limite");
        r.fake.limit_next.store(true, Ordering::Relaxed);
        r.step(|i| i.refresh = true);
        r.until(|b| b.cooldown > 0.0);
        assert!(r.b.status().contains("Aguarde 3 s"), "{}", r.b.status());
        let n = r.requests();
        let mut idle = |dt: f32| r.b.update(&MenuInput::default(), dt, &mut r.ctx);
        idle(1.5);
        assert!(r.b.status().contains("Aguarde 2 s"), "{}", r.b.status());
        assert_eq!(r.requests(), n, "nada durante a espera");
        r.until(|b| b.names().count() == 3);
        assert_eq!(r.b.status(), "");
    }

    #[test]
    fn missing_files_are_reported() {
        let mut r = Rig::new("ausente");
        r.step(|i| i.up = true);
        r.step(|i| i.accept = true);
        r.until(|b| b.status().contains("nao tem arquivo"));
        assert!(r.b.choosing.is_none() && !r.b.is_installing());
    }

    #[test]
    fn pages_are_debounced_and_bounded() {
        let mut r = Rig::new("paginas");
        assert_eq!(r.b.pages, 3);
        r.step(|i| i.left = true);
        assert_eq!(r.b.page(), 1);
        let n = r.requests();
        r.step(|i| i.right = true);
        r.step(|i| i.right = true);
        r.step(|i| i.right = true);
        assert_eq!(r.b.page(), 3);
        r.step(|i| i.pointer = pointer(PREV.0 + 5.0, PREV.1 + 5.0, true));
        assert_eq!(r.b.page(), 2);
        r.until(|b| b.names().count() == 3);
        assert_eq!(r.requests(), n + 1, "folhear depressa = um pedido");
        assert!(r.last_url().contains("_nPage=2&"));
    }

    fn pointer(x: f32, y: f32, click: bool) -> crate::menu::Pointer {
        crate::menu::Pointer { x: x as i16, y: y as i16, click, wheel: 0 }
    }

    #[test]
    fn mouse_hovers_scrolls_and_clicks() {
        let mut r = Rig::new("mouse");
        let row = |i: f32| LIST_Y + ROW_H * i + 5.0;
        // A primeira posição conhecida não muda a seleção; mexer, sim.
        r.b.pointer = None;
        r.step(|i| i.pointer = pointer(200.0, row(2.0), false));
        assert_eq!(r.b.selected, 0);
        r.step(|i| i.pointer = pointer(201.0, row(2.0), false));
        assert_eq!(r.b.selected, 2);
        // Parado, o teclado manda.
        r.step(|i| {
            i.pointer = pointer(201.0, row(2.0), false);
            i.up = true;
        });
        assert_eq!(r.b.selected, 1);
        r.step(|i| i.pointer = crate::menu::Pointer { wheel: -1, ..pointer(201.0, row(2.0), false) });
        assert_eq!(r.b.selected, 0);
        // Clique fora das linhas não faz nada; numa linha, baixa.
        r.step(|i| i.pointer = pointer(201.0, row(9.0), true));
        assert!(r.b.files.is_none());
        r.step(|i| i.pointer = pointer(201.0, row(0.0), true));
        assert!(r.b.files.is_some());
    }

    #[test]
    fn search_treats_letters_as_text() {
        let mut r = Rig::new("busca");
        r.step(|i| i.tab = true);
        assert!(r.b.is_typing());
        let mut word = |s: &str| {
            r.step(|i| {
                // "w", "s" e espaço também são teclas de navegação.
                (i.up, i.down, i.accept) = (true, true, true);
                s.chars().for_each(|c| i.text.typed.push(c));
            })
        };
        word("vs w");
        word("x");
        assert_eq!((r.b.typing.as_deref(), r.b.selected), (Some("vs wx"), 0));
        // Backspace apaga; não sai da tela.
        assert_eq!(r.step(|i| (i.back, i.text.erase) = (true, true)), BrowserAction::Stay);
        r.step(|i| (i.accept, i.text.enter) = (true, true));
        assert!(!r.b.is_typing());
        r.until(|b| b.list.is_none() && b.fetch_in.is_none());
        assert!(r.last_url().contains("contains%2Cvs%20w&"), "{}", r.last_url());
        assert_eq!(r.b.names().count(), 0);
        // Esc limpa a busca antes de fechar.
        assert_eq!(r.step(|i| i.back = true), BrowserAction::Stay);
        r.until(|b| b.names().count() == 3);
        assert_eq!(r.step(|i| i.back = true), BrowserAction::Close);
    }

    #[test]
    fn drawing_reuses_its_buffers() {
        let mut r = Rig::new("desenho");
        r.fake.stall.store(true, Ordering::Relaxed);
        r.step(|i| i.accept = true);
        r.until(|b| b.status().starts_with("Baixando"));
        let mut out = RenderList::default();
        out.begin(LOGICAL_HD);
        r.b.render(&mut out, &Mono);
        let texts: Vec<&str> = out
            .cmds()
            .iter()
            .filter_map(|c| match c {
                RenderCmd::Text { start, len, .. } => Some(out.text_of(*start, *len)),
                _ => None,
            })
            .collect();
        for want in ["Alfa", "Beta", "1 / 3", HELP_BUSY] {
            assert!(texts.contains(&want), "{want}: {texts:?}");
        }
        assert_eq!((out.legacy_count(), out.skipped()), (0, 0));
        let caps = out.capacities();
        out.begin(LOGICAL_HD);
        r.b.render(&mut out, &Mono);
        assert_eq!(out.capacities(), caps);
    }

    #[test]
    fn long_file_lists_scroll() {
        assert_eq!((first_line(15, 14), first_line(40, 0), first_line(40, 20), first_line(40, 39)), (0, 0, 13, 25));
    }
}
