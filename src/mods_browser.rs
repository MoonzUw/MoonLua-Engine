//! Downloader de mods dentro do menu de mods: lista simples do GameBanana, uma página por tela, com a barra de progresso
//! e a linha de status no rodapé (no estilo do Psych Online).
//!
//! A tela nunca espera: rede, extração e disco ficam nas [`Task`]s de [`crate::mod_download`], e o [`ModsBrowser::update`]
//! só lê as mensagens que já chegaram. Os textos são montados quando algo muda; o desenho não aloca.

use crate::i18n::{phrase, t};
use crate::settings::tr;
use crate::audio::MenuSfx;
use crate::gfx::{Align, FontId, RenderList, TextMetrics};
use crate::menu::{wrap_index, MenuContext, MenuInput};
use crate::mod_download::api::{Category, Downloads, Mirror, ModEntry, Page, Query, RemoteFile, Sort, PER_PAGE};
use crate::mod_download::catalog::Cache;
use crate::mod_download::install::{scan_installed, Installed, Meta};
use crate::mod_download::local::{self, LocalPack};
use crate::mod_download::net::Http;
use crate::mod_download::{archive, mediafire, install_local, install_mirror, install_mod, list_files, list_mods, DlError, Event, Phase, Progress, Task};
use crate::mods_menu::fit;
use crate::render::{VIRTUAL_H, VIRTUAL_W};
use std::collections::HashMap;
use std::fmt::Write;
use std::path::PathBuf;
use std::sync::Arc;

/// Espera antes de pedir uma página: folhear depressa vira um pedido só.
const PAGE_DELAY: f32 = 0.25;
const MAX_QUERY: usize = 40;
const MAX_PATH: usize = 400;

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
const CATEGORY: Area = (RIGHT - 580.0, 14.0, 290.0, 34.0);
const ORDER: Area = (RIGHT - 280.0, 14.0, 280.0, 34.0);

const WHITE: u32 = 0xFFFF_FFFF;
const GRAY: u32 = 0xB4B8_C6FF;
const DIM: u32 = 0x9CA0_B2FF;
const GREEN: u32 = 0x8CFF_8CFF;
const YELLOW: u32 = 0xFFE0_70FF;
const RED: u32 = 0xFF8C_8CFF;
const ACCENT: u32 = 0x71A0_FDFF;

const HELP_LIST: &str = "Enter: baixar | Esq/Dir: pagina | Tab: buscar | C: categoria | O: ordem | I: importar arquivo local | F5: atualizar | Esc: voltar";
const HELP_FILES: &str = "Cima/Baixo: escolher | Enter: baixar, abrir o link ou importar | Esc: voltar a lista";
const HELP_LOCAL: &str = "Enter: importar | Tab: digitar o caminho de um pacote | Esc: voltar";
const HELP_PATH: &str = "Caminho de um .zip, .7z, .rar ou da pasta do jogo | Enter: importar | Esc: desistir";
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

/// Uma linha da escolha.
#[derive(Debug, Clone)]
enum Choice {
    File(RemoteFile),
    /// Abre no navegador do sistema.
    Mirror(Mirror),
    /// Mostra os pacotes deste computador.
    ImportLocal,
    Local(LocalPack),
}

/// Mod à espera da escolha do arquivo, ou a lista de pacotes deste computador.
struct Files {
    /// `None` = importação avulsa, sem mod do GameBanana.
    entry: Option<ModEntry>,
    title: String,
    rows: Vec<Choice>,
    /// É a lista de pacotes locais.
    local: bool,
    selected: usize,
    lines: Vec<Line>,
}

impl Files {
    fn new(entry: Option<ModEntry>, title: String, rows: Vec<Choice>, local: bool) -> Self {
        let lines = rows.iter().map(choice_line).collect();
        Self { entry, title, rows, local, selected: 0, lines }
    }

    /// O que a página de download oferece, com os mirrors e a importação no fim.
    fn of(entry: ModEntry, d: Downloads) -> Self {
        let mut rows: Vec<Choice> = d.files.into_iter().map(Choice::File).collect();
        rows.extend(d.mirrors.into_iter().map(Choice::Mirror));
        rows.push(Choice::ImportLocal);
        let title = entry.name.clone();
        Self::new(Some(entry), title, rows, false)
    }
}

struct Install {
    task: Task<Installed>,
    /// De que mod do site é: se o pacote só tiver links, eles aparecem na página dele.
    entry: Option<ModEntry>,
    name: String,
    progress: Option<Progress>,
    /// Baixando um mirror: se não der, ele abre no navegador.
    mirror: Option<Mirror>,
}

pub struct ModsBrowser {
    http: Arc<dyn Http>,
    mods_dir: PathBuf,
    cache: Option<Cache>,
    installed: HashMap<u64, Meta>,

    query: String,
    category: Category,
    sort: Sort,
    /// O próximo pedido ignora o cache.
    fresh: bool,
    /// Texto do campo enquanto é editado: a busca ou, com a lista de pacotes locais aberta, um caminho.
    typing: Option<String>,
    page: u32,
    pages: u32,
    mods: Vec<ModEntry>,
    lines: Vec<Line>,
    selected: usize,

    /// Segundos até pedir a página atual.
    fetch_in: Option<f32>,
    list: Option<Task<Page>>,
    files: Option<(ModEntry, Task<Downloads>)>,
    choosing: Option<Files>,
    install: Option<Install>,
    /// Segundos em que o servidor pediu para não insistir.
    cooldown: f32,

    status: String,
    tone: Tone,
    search_label: String,
    page_label: String,
    category_label: String,
    sort_label: String,
    pointer: Option<(i16, i16)>,
}

impl ModsBrowser {
    /// Abre já pedindo a primeira página. `mods_dir` = pasta `mods/` do jogo.
    pub fn new(http: Arc<dyn Http>, mods_dir: PathBuf) -> Self {
        let mut s = Self {
            installed: scan_installed(&mods_dir),
            http,
            mods_dir,
            cache: Cache::in_config(),
            query: String::new(),
            category: Category::default(),
            sort: Sort::default(),
            fresh: false,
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
            category_label: String::new(),
            sort_label: String::new(),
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
        self.status.push_str(&phrase(text));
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
            (None, true) => t("Buscar mods (Tab)"),
        });
        if self.typing.is_some() {
            self.search_label.push('_');
        }
        self.page_label.clear();
        let _ = write!(self.page_label, "{} / {}", self.page, self.pages);
        self.category_label.clear();
        let _ = write!(self.category_label, "[C] {}", t(self.category.label()));
        self.sort_label.clear();
        let _ = write!(self.sort_label, "[O] {}", t(self.sort.label()));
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
                let query = Query { text: self.query.clone(), category: self.category, sort: self.sort, page: self.page };
                self.list = Some(list_mods(self.http.clone(), self.cache.clone(), query, std::mem::take(&mut self.fresh)));
            }
        }
    }

    fn poll_list(&mut self) {
        let Some(Event::Done(r)) = self.list.as_ref().and_then(Task::poll) else { return };
        self.list = None;
        match r {
            Ok(p) => {
                self.pages = p.pages;
                self.mods = p.mods;
                self.rebuild_lines();
                if let Some(e) = p.partial.filter(|_| self.install.is_none()) {
                    self.say(Tone::Bad, &format!("Lista incompleta ou guardada antes. {e}"));
                } else if p.hidden > 0 && self.install.is_none() {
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
            Ok(mut d) if d.files.len() == 1 && d.mirrors.is_empty() => {
                if let Some(f) = d.files.pop() {
                    self.start_install(entry, f, ctx);
                }
            }
            Ok(d) => {
                if d.files.is_empty() {
                    self.say(Tone::Info, "Este mod so tem links: baixe por um deles e depois importe o arquivo.");
                }
                self.choosing = Some(Files::of(entry, d));
            }
            Err(e) => self.fail(&e),
        }
    }

    fn start_install(&mut self, entry: ModEntry, file: RemoteFile, ctx: &mut MenuContext) {
        if let Some(why) = file.blocked.clone().or_else(|| archive::can_open(&file.name).err()) {
            self.fail(&why);
            ctx.audio.play(MenuSfx::Cancel);
            return;
        }
        self.choosing = None;
        let name = entry.name.clone();
        let task = install_mod(self.http.clone(), self.mods_dir.clone(), entry.clone(), file);
        self.install = Some(Install { task, entry: Some(entry), name, progress: None, mirror: None });
        self.say(Tone::Info, "Preparando o download...");
        ctx.audio.play(MenuSfx::Confirm);
    }

    fn start_import(&mut self, entry: Option<ModEntry>, pack: LocalPack, ctx: &mut MenuContext) {
        // Uma pasta não precisa de quem a abra.
        if let Some(why) = archive::can_open(&pack.name).err().filter(|_| pack.size > 0) {
            self.fail(&why);
            ctx.audio.play(MenuSfx::Cancel);
            return;
        }
        self.choosing = None;
        let name = entry.as_ref().map_or(pack.name, |e| e.name.clone());
        let task = install_local(self.mods_dir.clone(), pack.path, entry.clone());
        self.install = Some(Install { task, entry, name, progress: None, mirror: None });
        self.say(Tone::Info, "Lendo o pacote...");
        ctx.audio.play(MenuSfx::Confirm);
    }

    /// Lista os pacotes deste computador. `entry` = o mod de cuja página se veio.
    fn open_local(&mut self, entry: Option<ModEntry>) {
        let root = self.mods_dir.parent().map(PathBuf::from).unwrap_or_default();
        let rows: Vec<Choice> = local::find(&local::places(&root)).into_iter().map(Choice::Local).collect();
        if rows.is_empty() {
            self.say(Tone::Info, "Nenhum pacote em import/ nem nos downloads. Tab: digitar o caminho.");
        } else {
            self.quiet();
        }
        let title = entry.as_ref().map_or_else(|| tr("IMPORTAR ARQUIVO LOCAL", "IMPORT LOCAL FILE").to_string(), |e| format!("{}: {}", tr("IMPORTAR", "IMPORT"), e.name));
        self.choosing = Some(Files::new(entry, title, rows, true));
    }

    /// Um arquivo do MediaFire é baixado daqui mesmo; os outros sites, e o que ele recusar, vão para o navegador.
    fn choose_mirror(&mut self, m: Mirror, entry: Option<ModEntry>, ctx: &mut MenuContext) {
        if !mediafire::is_file_link(&m.url) {
            return self.open_mirror(&m, ctx);
        }
        self.choosing = None;
        let name = entry.as_ref().map_or_else(|| m.host().to_string(), |e| e.name.clone());
        let task = install_mirror(self.http.clone(), self.mods_dir.clone(), m.url.clone(), entry.clone());
        self.install = Some(Install { task, entry, name, progress: None, mirror: Some(m) });
        self.say(Tone::Info, "Procurando o link direto no MediaFire...");
        ctx.audio.play(MenuSfx::Confirm);
    }

    fn open_mirror(&mut self, m: &Mirror, ctx: &mut MenuContext) {
        // Os testes não abrem o navegador de ninguém.
        let opened = cfg!(test) || crate::newgrounds::open_link(&m.url);
        let text = if opened {
            format!("Aberto no navegador: {}. Depois de baixar, use Importar arquivo local.", m.host())
        } else {
            format!("Nao consegui abrir o navegador. Link: {}", m.url)
        };
        self.say(if opened { Tone::Good } else { Tone::Bad }, &text);
        ctx.audio.play(if opened { MenuSfx::Confirm } else { MenuSfx::Cancel });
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
        let (entry, mirror) = self.install.take().map_or((None, None), |i| (i.entry, i.mirror));
        match r {
            Ok(i) => {
                let verb = if i.replaced { tr("atualizado em", "updated in") } else { tr("instalado em", "installed in") };
                self.say(Tone::Good, &format!("{} {verb} mods/{}.", i.meta.name, i.folder));
                if i.meta.id != 0 {
                    self.installed.insert(i.meta.id, i.meta.clone());
                }
                self.rebuild_lines();
                ctx.audio.play(MenuSfx::Confirm);
                Some(i)
            }
            Err(e) => {
                self.fail(&e);
                if let Some(m) = mirror.filter(|_| matches!(e, DlError::NeedsBrowser(_) | DlError::Network(_) | DlError::Timeout | DlError::Tls(_) | DlError::Incomplete { .. })) {
                    eprintln!("[mods] WARN: {}: {e} Abrindo no navegador.", m.url);
                    self.open_mirror(&m, ctx);
                    let rows = vec![Choice::Mirror(m), Choice::ImportLocal];
                    let title = entry.as_ref().map_or_else(|| "MIRROR".to_string(), |e| e.name.clone());
                    self.choosing = Some(Files::new(entry, title, rows, false));
                    return None;
                }
                if let DlError::OnlyLinks(links) = e {
                    let title = entry.as_ref().map_or_else(|| tr("LINKS DO PACOTE", "PACKAGE LINKS").to_string(), |e| e.name.clone());
                    let rows = links.into_iter().map(Choice::Mirror).chain([Choice::ImportLocal]).collect();
                    self.choosing = Some(Files::new(entry, title, rows, false));
                }
                ctx.audio.play(MenuSfx::Cancel);
                None
            }
        }
    }

    fn update_search(&mut self, input: &MenuInput, ctx: &mut MenuContext) {
        let Some(text) = &mut self.typing else { return };
        let path = self.choosing.as_ref().is_some_and(|f| f.local);
        let clicked_out = input.pointer.click && !inside(SEARCH, input);
        for &c in input.text.typed.chars() {
            if text.chars().count() < if path { MAX_PATH } else { MAX_QUERY } {
                text.push(c);
            }
        }
        if input.text.erase {
            text.pop();
        }
        if input.text.enter && path {
            let Some(pack) = LocalPack::typed(text) else {
                self.say(Tone::Bad, "Nao achei um pacote nem um jogo nesse caminho (use o caminho inteiro).");
                ctx.audio.play(MenuSfx::Cancel);
                return;
            };
            self.typing = None;
            let entry = self.choosing.as_ref().and_then(|f| f.entry.clone());
            if self.install.is_none() {
                self.start_import(entry, pack, ctx);
            }
        } else if input.text.enter {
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
        let click = |a: Area| input.pointer.click && inside(a, input);
        if self.choosing.as_ref().is_some_and(|f| f.local) && (input.tab || click(SEARCH)) {
            self.typing = Some(String::new());
            self.quiet();
            self.relabel();
            ctx.audio.play(MenuSfx::Scroll);
            return BrowserAction::Stay;
        }
        if listing {
            let key = |k: char| input.text.typed.chars().iter().any(|c| c.eq_ignore_ascii_case(&k));
            let (category, sort) = (key('c') || click(CATEGORY), key('o') || click(ORDER));
            if category || sort {
                if category {
                    self.category = self.category.next();
                } else {
                    self.sort = self.sort.next();
                }
                self.pages = 1;
                self.request_page(1, PAGE_DELAY);
                ctx.audio.play(MenuSfx::Scroll);
                return BrowserAction::Stay;
            }
            if key('i') {
                self.files = None;
                self.open_local(None);
                ctx.audio.play(MenuSfx::Scroll);
                return BrowserAction::Stay;
            }
        }
        if input.tab || click(SEARCH) {
            self.choosing = None;
            self.files = None;
            self.typing = Some(self.query.clone());
            self.quiet();
            self.relabel();
            ctx.audio.play(MenuSfx::Scroll);
            return BrowserAction::Stay;
        }
        if input.refresh && listing {
            self.fresh = true;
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
            let entry = f.entry.clone();
            match (f.rows.get(f.selected).cloned(), entry) {
                (Some(Choice::File(file)), Some(entry)) => self.start_install(entry, file, ctx),
                (Some(Choice::Mirror(m)), entry) => self.choose_mirror(m, entry, ctx),
                (Some(Choice::ImportLocal), entry) => {
                    self.open_local(entry);
                    ctx.audio.play(MenuSfx::Scroll);
                }
                (Some(Choice::Local(p)), entry) => self.start_import(entry, p, ctx),
                (Some(Choice::File(_)) | None, _) => {}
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
        let title = self.choosing.as_ref().map_or(tr("BAIXAR MODS - GAMEBANANA", "GET MODS - GAMEBANANA"), |f| f.title.as_str());
        let room = if self.choosing.is_none() { CATEGORY.0 - LEFT - 20.0 } else { RIGHT - LEFT };
        out.text(FontId::Ui, title, LEFT, 40.0, fit(m, title, 34.0, room), WHITE, Align::Left);
        if self.choosing.is_none() {
            self.render_top_bar(out, m);
            for ((x, y, w, h), label) in [(CATEGORY, &self.category_label), (ORDER, &self.sort_label)] {
                out.rect(x, y, w, h, 0x0000_0090);
                out.text(FontId::Ui, label, x + w / 2.0, y + 24.0, fit(m, label, 24.0, w - 16.0), ACCENT, Align::Center);
            }
        } else if self.typing.is_some() {
            self.render_search(out, m);
        }

        let (lines, selected) = self.visible();
        let first = first_line(lines.len(), selected);
        for (i, l) in lines.iter().enumerate().skip(first).take(PER_PAGE as usize) {
            render_line(out, m, l, LIST_Y + (i - first) as f32 * ROW_H, i == selected);
        }
        if lines.is_empty() {
            let msg = if self.choosing.is_some() {
                "Nenhum pacote encontrado"
            } else if self.list.is_some() || self.fetch_in.is_some() { "Carregando..." } else { "Nada por aqui. Enter: tentar de novo" };
            out.text(FontId::Ui, t(msg), VIRTUAL_W / 2.0, 360.0, 30.0, GRAY, Align::Center);
        }
        self.render_footer(out, m);
    }

    fn render_search(&self, out: &mut RenderList, m: &dyn TextMetrics) {
        let (x, y, w, h) = SEARCH;
        out.rect(x, y, w, h, 0x0000_0090);
        out.rect(x, y + h - 2.0, w, 2.0, if self.typing.is_some() { ACCENT } else { DIM });
        let color = if self.typing.is_some() || !self.query.is_empty() { WHITE } else { DIM };
        out.text(FontId::Ui, &self.search_label, x + 12.0, y + 26.0, fit(m, &self.search_label, 26.0, w - 24.0), color, Align::Left);
    }

    fn render_top_bar(&self, out: &mut RenderList, m: &dyn TextMetrics) {
        self.render_search(out, m);
        let y = PREV.1;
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
        let text = t(text);
        out.text(FontId::Ui, text, LEFT, FOOTER_Y + 32.0, fit(m, text, 26.0, RIGHT - LEFT), color, Align::Left);
        if let Some(i) = &self.install {
            let y = FOOTER_Y + 45.0;
            out.rect(LEFT, y, RIGHT - LEFT, 14.0, 0xFFFF_FF28);
            let ratio = i.progress.map_or(0.0, |p| p.ratio());
            let color = if i.progress.is_some_and(|p| p.phase != Phase::Download) { GREEN } else { ACCENT };
            out.rect(LEFT, y, (RIGHT - LEFT) * ratio, 14.0, color);
        }
        let help = match (&self.typing, &self.choosing, &self.install) {
            (Some(_), Some(_), _) => HELP_PATH,
            (Some(_), ..) => HELP_SEARCH,
            (_, Some(f), _) if f.local => HELP_LOCAL,
            (_, Some(_), _) => HELP_FILES,
            (.., Some(_)) => HELP_BUSY,
            _ => HELP_LIST,
        };
        let help = t(help);
        out.text(FontId::Ui, help, LEFT, VIRTUAL_H - 14.0, fit(m, help, 20.0, RIGHT - LEFT), DIM, Align::Left);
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
    let name = t(&l.name);
    out.text(FontId::Ui, name, LEFT, base, fit(m, name, 26.0, NAME_W), if active { WHITE } else { GRAY }, Align::Left);
    out.text(FontId::Ui, t(l.tag), LEFT + NAME_W + 20.0, base, 20.0, l.tag_color, Align::Left);
    out.text(FontId::Ui, &l.right, RIGHT, base, fit(m, &l.right, 20.0, 300.0), DIM, Align::Right);
}

fn mod_line(m: &ModEntry, installed: Option<&Meta>) -> Line {
    let (tag, tag_color) = match installed {
        Some(i) if i.outdated(m) => ("ATUALIZAR", YELLOW),
        Some(_) => ("INSTALADO", GREEN),
        None => ("", 0),
    };
    let version = if m.version.is_empty() { String::new() } else { format!("{} {}", tr("versao", "version"), m.version) };
    let likes = format!("{} {}", m.likes, tr("curtidas", "likes"));
    let by = if m.author.is_empty() { String::new() } else { format!("{} {}", tr("por", "by"), m.author) };
    let info = [by, version, likes].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" | ");
    Line { name: m.name.clone(), right: m.category.clone(), tag, tag_color, info }
}

fn choice_line(c: &Choice) -> Line {
    match c {
        Choice::File(f) => file_line(f),
        Choice::Mirror(m) => {
            let name = if m.description.is_empty() { m.host().to_string() } else { m.description.clone() };
            Line { name, right: m.host().into(), tag: "MIRROR", tag_color: ACCENT, info: format!("Enter: {} | {}", if mediafire::is_file_link(&m.url) { tr("baixar e instalar", "download and install") } else { tr("abrir no navegador", "open in the browser") }, m.url) }
        }
        Choice::ImportLocal => Line {
            name: "Importar arquivo local...".into(),
            tag: "LOCAL",
            tag_color: GREEN,
            info: "Usa um pacote que voce ja baixou (.zip, .7z, .rar ou pasta do jogo)".into(),
            ..Line::default()
        },
        Choice::Local(p) => {
            let mut right = String::new();
            if p.size > 0 {
                write_size(&mut right, p.size);
            } else {
                right.push_str(tr("pasta", "folder"));
            }
            let clean = crate::mod_download::api::clean;
            Line { name: clean(&p.name), right, info: clean(&p.path.to_string_lossy()), ..Line::default() }
        }
    }
}

fn file_line(f: &RemoteFile) -> Line {
    let tool = archive::can_open(&f.name).err();
    let (tag, tag_color) = match f.blocked.as_ref().or(tool.as_ref()) {
        None if f.unscanned => ("SEM ANTIVIRUS", YELLOW),
        None => ("", 0),
        Some(DlError::Unsupported(_)) => ("FORMATO", YELLOW),
        Some(DlError::NeedsTool(_)) => ("FALTA PROGRAMA", YELLOW),
        Some(_) => ("BLOQUEADO", RED),
    };
    let mut right = String::new();
    write_size(&mut right, f.size);
    let info = match f.blocked.as_ref().or(tool.as_ref()) {
        Some(why) => phrase(&why.to_string()).into_owned(),
        None if f.unscanned => "O site nao passou o antivirus (arquivo grande). So os assets sao usados; nenhum programa e executado.".into(),
        None if f.version.is_empty() => f.description.clone(),
        None if f.description.is_empty() => format!("{} {}", tr("versao", "version"), f.version),
        None => format!("{} | {} {}", f.description, tr("versao", "version"), f.version),
    };
    Line { name: f.name.clone(), right, tag, tag_color, info }
}

fn write_size(out: &mut String, bytes: u64) {
    let mb = bytes as f64 / (1024.0 * 1024.0);
    let _ = if mb >= 1.0 { write!(out, "{mb:.1} MB") } else { write!(out, "{:.0} KB", bytes as f64 / 1024.0) };
}

fn write_progress(out: &mut String, name: &str, p: Progress) {
    let verb = match p.phase {
        Phase::Download => tr("Baixando", "Downloading"),
        Phase::Extract => tr("Extraindo", "Extracting"),
        Phase::Import => tr("Importando", "Importing"),
    };
    let _ = write!(out, "{verb} {name}: ");
    if p.phase == Phase::Import {
        let _ = write!(out, "{} {} {} {}", p.done, tr("de", "of"), p.total, tr("arquivos", "files"));
        return;
    }
    write_size(out, p.done);
    if p.total > 0 {
        out.push_str(tr(" de ", " of "));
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
        exec: AtomicBool,
    }

    fn zip() -> Vec<u8> {
        make_zip(&[("Mod/pack.json", br#"{"name":"Alfa"}"#, 0), ("Mod/images/a.png", b"png", 0)])
    }

    /// Pacote que só aponta para outro site, como o do Mario's Madness.
    fn links() -> Vec<u8> {
        make_zip(&[("LINKS/Mediafire.txt", b"https://www.mediafire.com/file/s8/x.zip/file", 0)])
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
            } else if url.contains("/Mod/4/") {
                let mirror = r#"{"url":"https://drive.google.com/file/d/1/view","description":"Mirror"}"#;
                format!(r#"{{"_aFiles":[{}],"_aAlternateFileSources":[{mirror}]}}"#, clean(40, "links.zip", links().len())).into_bytes()
            } else if url.contains("/Mod/") && url.contains("DownloadPage") {
                br#"{"_aFiles":[]}"#.to_vec()
            } else if url.contains("/dl/") {
                let z = if url.ends_with("/dl/40") { links() } else { zip() };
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
                if url.contains("=3827&") {
                    // Só há "Executables" quando a tela pede essa categoria sozinha.
                    let one = r#"{"_idRow":4,"_sName":"Jogo Completo","_nLikeCount":1}"#;
                    let alone = self.exec.load(Ordering::Relaxed);
                    let body = format!(r#"{{"_aMetadata":{{"_nRecordCount":{}}},"_aRecords":[{}]}}"#, if alone { 32697 } else { 0 }, if alone { one } else { "" });
                    return sink(body.as_bytes(), None);
                }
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
        assert_eq!(r.b.names().collect::<Vec<_>>(), ["b.7z", "b.zip", "Importar arquivo local..."]);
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
        assert_eq!(r.requests(), n + 2, "folhear depressa = um pedido por fatia");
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

    fn letter(c: char) -> impl FnOnce(&mut MenuInput) {
        move |i| i.text.typed.push(c)
    }

    #[test]
    fn category_and_order_reach_the_request() {
        let mut r = Rig::new("categoria");
        r.fake.exec.store(true, Ordering::Relaxed);
        r.step(letter('c'));
        r.until(|b| b.names().count() == 1);
        assert_eq!((r.b.category, r.b.names().next(), r.b.pages), (Category::Executables, Some("Jogo Completo"), 2180));
        assert!(r.last_url().contains("=3827&"));
        // Página muito além de 1.000 mods.
        r.b.request_page(2180, 0.0);
        r.until(|b| b.names().count() == 1);
        assert!(r.last_url().contains("_nPage=2180&"));
        r.step(|i| i.pointer = pointer(ORDER.0 + 5.0, ORDER.1 + 5.0, true));
        assert_eq!((r.b.page(), r.b.sort), (1, Sort::Newest));
        r.until(|b| b.names().count() == 1);
        assert!(r.last_url().ends_with("_sSort=Generic_Newest"), "{}", r.last_url());
    }

    #[test]
    fn link_only_mods_offer_mirrors_and_a_local_file() {
        let mut r = Rig::new("mirror");
        r.fake.exec.store(true, Ordering::Relaxed);
        r.step(letter('c'));
        r.until(|b| b.names().count() == 1);
        r.step(|i| i.accept = true);
        r.until(|b| b.choosing.is_some());
        assert_eq!(r.b.names().collect::<Vec<_>>(), ["links.zip", "Mirror", "Importar arquivo local..."]);
        // O "pacote" só tem links: eles viram as opções.
        r.step(|i| i.accept = true);
        assert!(r.until(|b| !b.is_installing()).is_none());
        assert!(r.b.status().contains("so traz links"), "{}", r.b.status());
        assert_eq!(r.b.names().collect::<Vec<_>>(), ["Mediafire", "Importar arquivo local..."]);
        // A página não traz o botão: abre no navegador, como os outros mirrors.
        r.step(|i| i.accept = true);
        assert!(r.b.is_installing() && r.until(|b| !b.is_installing()).is_none());
        assert!(r.b.status().contains("Aberto no navegador: mediafire.com"), "{}", r.b.status());
        assert_eq!(r.b.names().collect::<Vec<_>>(), ["Mediafire", "Importar arquivo local..."]);
        assert!(!r.dir.join("mods/.staging").exists());
        // Com o arquivo baixado, ele aparece na lista e fica ligado ao mod.
        std::fs::create_dir_all(r.dir.join("import")).expect("pasta");
        let game = make_zip(&[("J/assets/images/a.png", b"x", 0), ("J/a.exe", b"MZ", 0)]);
        std::fs::write(r.dir.join("import/baixado.zip"), game).expect("zip");
        r.step(|i| i.down = true);
        r.step(|i| i.accept = true);
        assert_eq!(r.b.names().collect::<Vec<_>>(), ["baixado.zip"]);
        r.step(|i| i.accept = true);
        let got = r.until(|b| !b.is_installing()).expect("importado");
        assert_eq!((got.meta.id, got.folder.as_str()), (4, "jogo-completo"));
        assert!(r.dir.join("mods/jogo-completo/meta.json").is_file());
        assert_eq!(r.b.lines[0].tag, "INSTALADO");
    }

    #[test]
    fn a_typed_path_is_imported() {
        let mut r = Rig::new("caminho");
        r.step(letter('i'));
        assert!(r.b.choosing.as_ref().is_some_and(|f| f.local) && r.b.status().contains("Nenhum pacote"));
        r.step(|i| i.tab = true);
        let zip_at = r.dir.join("Meu Mod.zip");
        std::fs::write(&zip_at, zip()).expect("zip");
        for c in zip_at.to_string_lossy().chars() {
            r.step(letter(c));
        }
        // As letras são texto: nenhuma mudou a categoria.
        assert_eq!(r.b.category, Category::default());
        r.step(|i| i.text.enter = true);
        let got = r.until(|b| !b.is_installing()).expect("importado");
        assert_eq!((got.folder.as_str(), got.meta.source.as_str()), ("meu-mod", "local"));
        // Um caminho errado avisa e continua a editar.
        r.step(letter('i'));
        r.step(|i| i.tab = true);
        r.step(letter('x'));
        r.step(|i| i.text.enter = true);
        assert!(r.b.is_typing() && r.b.status().contains("Nao achei"));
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
