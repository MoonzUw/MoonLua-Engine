//! Backend winit + wgpu no binário principal (`--features wgpu-backend`).
//!
//! É o caminho padrão do `moonlua-engine` nesse build: o jogo inteiro (Title, menus, Select, gameplay e Results) numa janela só.
//! `--select` (ou `MOONLUA_SELECT=1`) começa direto no Character Select, uma pasta de música começa direto nela e
//! `MOONLUA_BACKEND=macroquad` não passa por aqui. A decisão vive em [`crate::startup`]. Se a janela ou a GPU não abrirem,
//! [`dispatch`] devolve `None` e o `main` segue no macroquad.
//!
//! O `WgpuPainter` escolhe o adaptador Vulkan -> Metal -> DX12 -> GL e respeita `WGPU_BACKEND`, `WGPU_PRESENT` e `MOONLUA_FONT`.
//! Ao escolher uma música, o gameplay roda na mesma janela e no mesmo processo ([`crate::play::PlayState`] montado com
//! `from_parts` + `step` + `render`) e, no fim, o Results abre ali mesmo; ao sair dele o Select retoma sem recarregar o catálogo.
//!
//! **Gameplay no wgpu** ([`Mode::Play`]): cena (stage, personagens, ícones) carregada com
//! `PlayScene::load_with` no próprio `WgpuPainter` (como `TextureStore`), skin das notas carregada 1× com o
//! painter, teclado lido por [`WinitInput::poll_play`] (faixas, R, F1, Enter, Esc/Backspace) e um frame =
//! `PlayState::step` + `PlayState::render` numa **única** `RenderList` (mundo + HUD + FPS + linha do Story +
//! banner + fade). Ao trocar de música, sair ou fechar, as texturas voltam ao painter com `PlayState::release`.
//! Uma semana do Story toca as músicas em sequência no mesmo processo (soma dos julgamentos e recorde da
//! semana como no `main.rs`).
//!
//! **Fallback macroquad** (`MOONLUA_WGPU_GAMEPLAY=child`, ver [`GAMEPLAY_ENV`]): a música/semana roda no próprio
//! executável como jogo macroquad num processo filho (`MOONLUA_BACKEND=macroquad`), que grava os
//! `ResultsParams` em JSON (`MOONLUA_RESULTS_OUT`, ver [`crate::results::RESULTS_OUT_ENV`]) e sai; o host abre o
//! Results no contrato. Só esse caminho usa `MOONLUA_RESULTS_OUT`, `MOONLUA_STORY_WEEK`/`MOONLUA_STORY_DIFFICULTY`
//! e `MOONLUA_WGPU_RELOAD`. Se o filho não conseguir gravar o arquivo, ele mesmo abre o Results antigo.
//!
//! **Menus no wgpu** (contrato [`crate::gfx`], [`crate::host_flow`]): Esc no Select abre o MainMenu na mesma
//! janela; dali Title, Mods, Options e Story rodam aqui, e "Freeplay" volta ao Select. Elementos sem paridade nos
//! menus (GF sem `gfDanceTitle`) são marcadores pulados e contados, nunca desenho inventado.
//!
//! Input: um único `poll` por frame vai para **uma** tela (Select ou menus); a tela nova só lê no frame seguinte.
//! Teclas sintéticas (reenviadas pelo SO ao ganhar foco) são ignoradas, perder o foco solta tudo e o gamepad
//! só conta com a janela em foco ([`WinitInput`]). Vários `Resized` no mesmo frame viram um `resize` só, e um
//! tamanho igual não reconfigura o swapchain.
//!
//! Variáveis:
//!
//! * `WGPU_BACKEND=vulkan|gl|dx12|metal` (ou lista `vulkan,gl`): só esses; sem ela, Vulkan -> Metal -> DX12 -> GL;
//! * `WGPU_PRESENT=fifo|mailbox|immediate` (padrão: `mailbox` em janela Wayland, `fifo` no resto e onde não houver o pedido);
//! * `MOONLUA_FONT=<arquivo .ttf/.otf>` (senão `fonts/vcr.ttf` nas raízes; sem ela, ProggyClean embutida);
//! * `WGPU_SCREEN=charselect|freeplay` (padrão `charselect`);
//! * `--select` / `MOONLUA_SELECT=1`: começa no Character Select em vez do Title;
//! * `MOONLUA_BACKEND=macroquad`: sempre abre o jogo no macroquad e ignora o pedido de Select (é o que o
//!   host define no processo filho que roda a música);
//! * `MOONLUA_GAME_BIN=<executável>`: roda esse executável no lugar do próprio (padrão: `current_exe`);
//! * `MOONLUA_REQUIRE_ASSETS=1`: sai com código 3 se faltar fonte ou imagens do Select (nada de fallback);
//! * `MOONLUA_FPS_CAP=<fps>`: teto de frames por segundo (`0` = sem teto). Padrão: a taxa do monitor com
//!   `mailbox`/`immediate` (não esperam o vsync e, sem teto, rodam a milhares de fps) e o dobro dela com `fifo`;
//! * `MOONLUA_WGPU_GAMEPLAY=child` (ou `macroquad`/`0`/`off`): gameplay no processo filho macroquad (fallback);
//!   sem ela (ou `wgpu`), o gameplay roda aqui;
//! * `MOONLUA_WGPU_RELOAD=1`: só no fallback, fecha o Select ao jogar e reabre depois (como o exemplo antigo);
//! * `MOONLUA_FRAME_STATS=1`: imprime fps médio e maior `dt` ao fechar cada sessão e a linha `[pacing]`
//!   ([`crate::gfx::pacing`]: p50/p95/p99 do tempo de frame, 1%/0,1% low, maior `dt` real sem teto e o tempo de
//!   upload de textura).
//!
//! Tempo: a animação anda pelo `dt` **medido** (relógio de parede), nunca por um piso fixo (o antigo
//! `clamp(1/500, ..)` fazia tudo correr de 4x a 20x mais rápido a partir de 500 fps). Ver [`FrameClock`].

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::frame_log::{Frame, FrameLog};
use crate::gfx::pacing::FramePacing;
use crate::gfx::{Painter2D, RenderList, TexTracker, LOGICAL_HD};
use crate::online::protocol::Progress;
use crate::rival_hud;
use crate::host_flow::{FlowAction, HostScreen, MenuFlow};
use crate::menu::{MenuContext, MenuInput, Transition};
use crate::noteskin::NoteSkin2D;
use crate::play::{self, PlayCtx, PlayExit, PlayFrame, PlayState, SongPick, SongSource, SONG_PICK_ENV};
use crate::results::{ResultsParams, ResultsState, Tallies, RESULTS_OUT_ENV};
use crate::scene::PlayScene;
use crate::song::Difficulty;
use crate::startup::{Backend, Decision, Start};
use crate::story::StoryRun;
use crate::select_adapter::cpu_vfs::CpuVfs;
use crate::select_adapter::input::WinitInput;
use crate::select_adapter::vfs::Roots;
use crate::select_adapter::wgpu_painter::{find_select_font, PresentChoice, WgpuPainter};
use crate::select_adapter::{select_roots, Resume, SelectScreen, SelectStep};
use crate::settings::{SaveData, Settings};
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::{ElementState, KeyEvent, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::platform::pump_events::{EventLoopExtPumpEvents, PumpStatus};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Fullscreen, Window, WindowId};

// -----------------------------------------------------------------------
// Verificação de assets (roda 1×, na inicialização; aloca à vontade).
// -----------------------------------------------------------------------

/// Pastas de imagens que o Select precisa para não cair em textura placeholder.
const SELECT_IMAGE_DIRS: [&str; 2] = ["images/charSelect", "images/freeplay"];

#[derive(Debug)]
pub struct AssetCheck {
    pub label: String,
    pub ok: bool,
    pub detail: String,
}

fn dir_has_files(p: &Path) -> bool {
    std::fs::read_dir(p).is_ok_and(|mut rd| rd.next().is_some())
}

/// `assets/fonts/vcr.ttf` e `images/{charSelect,freeplay}` em mods/ -> dependencies/<nome>/ -> assets/
/// (cada raiz já expandida com `preload/` e `shared/`).
pub fn check_assets(roots: &Roots) -> Vec<AssetCheck> {
    let mut v = Vec::new();
    match find_select_font(roots) {
        Some(p) => v.push(AssetCheck { label: "fonte vcr".to_owned(), ok: true, detail: p.display().to_string() }),
        None => v.push(AssetCheck {
            label: "fonte vcr".to_owned(),
            ok: false,
            detail: "fonts/vcr.ttf ausente: usando a ProggyClean embutida. Copie assets/fonts/vcr.ttf do funkin.assets \
                     (ou dependencies/<nome>/fonts/vcr.ttf, ou MOONLUA_FONT=<arquivo>)"
                .to_owned(),
        }),
    }
    for dir in SELECT_IMAGE_DIRS {
        match roots.all().map(|r| r.join(dir)).find(|p| dir_has_files(p)) {
            Some(p) => v.push(AssetCheck { label: dir.to_owned(), ok: true, detail: p.display().to_string() }),
            None => v.push(AssetCheck {
                label: dir.to_owned(),
                ok: false,
                detail: format!(
                    "pasta ausente ou vazia: texturas placeholder. Copie assets/preload/{dir}/ do funkin.assets \
                     (ou dependencies/<nome>/{dir}/)"
                ),
            }),
        }
    }
    v
}

/// Imprime o relatório; devolve `true` se tudo estiver presente.
fn report_assets(checks: &[AssetCheck]) -> bool {
    for c in checks {
        eprintln!("[assets] {} {}: {}", if c.ok { "OK   " } else { "FALTA" }, c.label, c.detail);
    }
    let all = checks.iter().all(|c| c.ok);
    if all {
        eprintln!("[assets] tudo presente: o Select roda sem fallback");
    } else {
        eprintln!("[assets] AVISO: faltam assets; o Select usa fallback (fonte embutida / texturas placeholder)");
    }
    all
}

// -----------------------------------------------------------------------
// Janela winit bombeada de dentro do laço (um EventLoop por processo).
// -----------------------------------------------------------------------

#[derive(Default)]
struct App {
    window: Option<Arc<Window>>,
    closed: bool,
    resized: Option<PhysicalSize<u32>>,
    error: Option<String>,
    input: WinitInput,
    /// F11 apertado desde o último frame.
    toggle_fullscreen: bool,
    /// Modo já pedido à janela.
    fullscreen: bool,
}

impl ApplicationHandler for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        // Nasce oculta: `run_select` a mostra quando a tela já abriu (a carga dos assets bloqueia ~segundos
        // sem bombear eventos, e uma janela visível e travada vira "não está respondendo").
        self.fullscreen = Settings::load().fullscreen;
        let attrs = Window::default_attributes()
            .with_title("MoonLua Engine (wgpu)")
            .with_inner_size(PhysicalSize::new(1280u32, 720u32))
            .with_fullscreen(self.fullscreen.then_some(Fullscreen::Borderless(None)))
            .with_visible(false);
        match el.create_window(attrs) {
            Ok(w) => self.window = Some(Arc::new(w)),
            Err(e) => self.error = Some(format!("create_window: {e}")),
        }
    }

    fn window_event(&mut self, _el: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        self.input.on_event(&event);
        match event {
            WindowEvent::CloseRequested => self.closed = true,
            WindowEvent::Resized(s) => self.resized = Some(s),
            WindowEvent::KeyboardInput { event: KeyEvent { physical_key: PhysicalKey::Code(KeyCode::F11), state: ElementState::Pressed, repeat: false, .. }, is_synthetic: false, .. } => {
                self.toggle_fullscreen = true;
            }
            _ => {}
        }
    }
}

struct Host {
    el: EventLoop<()>,
    app: App,
}

impl Host {
    fn new() -> Result<Self, String> {
        let mut b = EventLoop::builder();
        #[cfg(target_os = "linux")]
        {
            winit::platform::x11::EventLoopBuilderExtX11::with_any_thread(&mut b, true);
            winit::platform::wayland::EventLoopBuilderExtWayland::with_any_thread(&mut b, true);
        }
        let el = b.build().map_err(|e| format!("event loop: {e}"))?;
        let mut h = Self { el, app: App::default() };
        for _ in 0..200 {
            h.pump();
            if h.app.window.is_some() {
                return Ok(h);
            }
            if let Some(e) = h.app.error.take() {
                return Err(e);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        Err("a janela winit não abriu".to_owned())
    }

    /// `false` = janela fechada.
    fn pump(&mut self) -> bool {
        match self.el.pump_app_events(Some(Duration::ZERO), &mut self.app) {
            PumpStatus::Exit(_) => false,
            PumpStatus::Continue => !self.app.closed,
        }
    }

    /// `wanted`: o modo de `WGPU_PRESENT`; `None` = o padrão para esta janela.
    fn painter(&self, wanted: Option<PresentChoice>, font: Option<PathBuf>) -> Result<WgpuPainter, String> {
        let window = self.app.window.clone().ok_or("sem janela")?;
        let system = window_system(&window);
        let choice = wanted.unwrap_or_else(|| PresentChoice::default_for(is_wayland(&window)));
        // Sem contexto GL do macroquad no processo: qualquer backend do wgpu serve (WGPU_BACKEND restringe).
        let painter = WgpuPainter::new(window, self.el.owned_display_handle(), choice, font.as_deref(), wgpu::Backends::all())?;
        let used = painter.present_choice();
        let why = match wanted {
            _ if used != choice => format!("{choice:?} não suportado"),
            Some(_) => "WGPU_PRESENT".to_owned(),
            None => "padrão".to_owned(),
        };
        eprintln!("[tela] backend: wgpu, {} | {system} | apresentação: {used:?} ({why})", painter.adapter_info);
        Ok(painter)
    }

    fn show(&self, visible: bool) {
        if let Some(w) = &self.app.window {
            if visible {
                w.set_minimized(false);
                w.set_visible(true);
                w.focus_window();
            } else {
                w.set_visible(false);
                w.set_minimized(true);
            }
        }
    }
}

// -----------------------------------------------------------------------
// Relógio de frames: dt medido, teto contra soluços e ritmo (frame pacing)
// -----------------------------------------------------------------------

/// `dt` dos frames de aquecimento (veja [`WARMUP_FRAMES`]).
const NOMINAL_DT: f32 = 1.0 / 60.0;
/// Teto do `dt`: um soluço (subida de texturas, janela arrastada, SO ocupado) avança a animação no
/// máximo isto, em vez de dar um salto de 0,1 s (6 frames de uma vez).
const MAX_DT: f32 = 1.0 / 20.0;
/// Os primeiros frames de uma sessão pagam a subida de todas as texturas e o primeiro `present`;
/// o `dt` deles não é o de um frame normal. Usam `NOMINAL_DT`; o `dt` real só começa depois.
const WARMUP_FRAMES: u32 = 2;
/// Nos últimos instantes do ritmo, em vez de `sleep` (granularidade de ~1 ms ou pior) gira-se a CPU.
const SPIN_MARGIN: Duration = Duration::from_micros(1500);

fn is_wayland(window: &Window) -> bool {
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    window.window_handle().is_ok_and(|h| matches!(h.as_raw(), RawWindowHandle::Wayland(_)))
}

/// Por onde a janela aparece, para o log.
fn window_system(window: &Window) -> &'static str {
    match is_wayland(window) {
        true => "janela Wayland",
        false if cfg!(target_os = "linux") => "janela X11",
        false => "janela do sistema",
    }
}

/// Taxa de atualização do monitor da janela (Hz), ou 60 se o SO não disser.
fn monitor_hz(window: &Window) -> f32 {
    let mhz = window.current_monitor().and_then(|m| m.refresh_rate_millihertz()).unwrap_or(60_000);
    (mhz as f32 / 1000.0).clamp(24.0, 1000.0)
}

/// Teto de fps. `env` = `MOONLUA_FPS_CAP`: número > 0 = esse teto, `0` = sem teto, vazio/inválido = padrão.
/// Padrão: `fifo` espera o vsync sozinho (teto só como rede de segurança: 2× o monitor);
/// `mailbox`/`immediate` não esperam nada: a taxa do monitor.
fn resolve_cap(choice: PresentChoice, refresh_hz: f32, env: Option<&str>) -> Option<f32> {
    if let Some(v) = env.map(str::trim).filter(|v| !v.is_empty()) {
        match v.parse::<f32>() {
            Ok(h) if h.is_finite() && h <= 0.0 => return None,
            Ok(h) if h.is_finite() => return Some(h.clamp(10.0, 5000.0)),
            _ => eprintln!("[frame] MOONLUA_FPS_CAP={v:?} inválido; usando o padrão"),
        }
    }
    Some(match choice {
        PresentChoice::Fifo => refresh_hz * 2.0,
        PresentChoice::Mailbox | PresentChoice::Immediate => refresh_hz,
    })
}

/// Mede o `dt` de cada frame e segura o ritmo. Nunca **infla** o `dt`: tempo de animação = tempo de parede.
struct FrameClock {
    /// Início do frame anterior.
    last: Instant,
    frames: u32,
    period: Option<Duration>,
    max_dt: f32,
    started: Instant,
}

impl FrameClock {
    fn new(now: Instant, cap_hz: Option<f32>) -> Self {
        Self { last: now, frames: 0, period: cap_hz.map(|h| Duration::from_secs_f32(1.0 / h.max(1.0))), max_dt: 0.0, started: now }
    }

    /// Troca o teto de fps (ex.: o present mode mudou no meio da sessão).
    fn set_cap(&mut self, cap_hz: Option<f32>) {
        self.period = cap_hz.map(|h| Duration::from_secs_f32(1.0 / h.max(1.0)));
    }

    /// `dt` (s) do frame que começa em `now`: tempo real desde o início do anterior, com teto `MAX_DT`.
    fn tick(&mut self, now: Instant) -> f32 {
        let dt = if self.frames < WARMUP_FRAMES { NOMINAL_DT } else { now.saturating_duration_since(self.last).as_secs_f32().min(MAX_DT) };
        self.last = now;
        self.frames = self.frames.saturating_add(1);
        self.max_dt = self.max_dt.max(dt);
        dt
    }

    /// Quanto falta (a partir de `now`, fim do trabalho do frame) para o próximo frame poder começar.
    fn wait_time(&self, now: Instant) -> Option<Duration> {
        let next = self.last + self.period?;
        next.checked_duration_since(now).filter(|d| !d.is_zero())
    }

    /// Segura o ritmo do teto de fps. Não acumula dívida: se o frame estourou o prazo, segue direto.
    fn pace(&self) {
        let Some(left) = self.wait_time(Instant::now()) else { return };
        let end = Instant::now() + left;
        if left > SPIN_MARGIN {
            std::thread::sleep(left - SPIN_MARGIN);
        }
        while Instant::now() < end {
            std::hint::spin_loop();
        }
    }

    /// (fps médio, maior dt em ms) desde o início.
    fn summary(&self, now: Instant) -> (f64, f64) {
        let secs = now.saturating_duration_since(self.started).as_secs_f64().max(1e-9);
        (f64::from(self.frames) / secs, f64::from(self.max_dt) * 1e3)
    }
}

// -----------------------------------------------------------------------
// Uma sessão do Select (continua viva enquanto o jogo roda)
// -----------------------------------------------------------------------

/// O que o Select pede ao laço principal.
enum Outcome {
    Quit,
    Play { dir: PathBuf, difficulty: Difficulty, pick: SongPick },
    /// Semana do Story (escolhida nos menus wgpu).
    Week { week_id: String, songs: Vec<PathBuf>, difficulty: Difficulty },
    /// Partida Rival do Online: sempre neste processo, que é o dono da conexão.
    Rival { dir: PathBuf, difficulty: Difficulty },
}

/// Qual tela o laço está rodando.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Select,
    Menus,
    /// Gameplay no próprio processo ([`HostPlay`]).
    Play,
    /// Tela de resultados no contrato (`ResultsState::new_contract`), depois de uma música/semana.
    Results,
}

/// Variável que manda o gameplay para o processo filho macroquad (fallback). Sem ela, roda no host.
pub const GAMEPLAY_ENV: &str = "MOONLUA_WGPU_GAMEPLAY";

/// `true` = gameplay no processo filho (`child`, `macroquad`, `0`, `off`, `false`; maiúsculas tanto faz).
/// Vazio, `wgpu` ou qualquer outro valor: no host.
fn gameplay_in_child(v: Option<&str>) -> bool {
    let v = v.map(str::trim).unwrap_or_default();
    ["child", "macroquad", "0", "off", "false"].iter().any(|k| v.eq_ignore_ascii_case(k))
}

/// Uma música (ou semana do Story) tocando no próprio processo.
struct HostPlay {
    state: PlayState,
    /// Semana do Story em andamento (`None` = música avulsa do Freeplay).
    story: Option<StoryRun>,
    /// Soma dos julgamentos da semana (Results no fim dela).
    week_tallies: Tallies,
    /// Saída do `step`, reaproveitada entre frames.
    frame: PlayFrame,
    /// Painel F1 (desligado por padrão, como no `main.rs`).
    show_debug: bool,
}

/// Para onde o Results volta.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AfterResults {
    /// Freeplay do Select (retoma o personagem da última música).
    Select,
    /// Story Mode dos menus (fim de uma semana).
    Story,
    /// Sala do Online (fim de uma partida Rival).
    Online,
}

/// Tudo que a tela do Select mantém aberto: catálogo, texturas (CPU e GPU), fonte e áudio de menu.
/// Ao tocar uma música ela só é **suspensa** (`SelectScreen::suspend`) e depois **retomada**
/// (`SelectScreen::resume`): o catálogo não é reconstruído nem duplicado entre as telas.
struct Live {
    /// `None` enquanto os menus estão abertos (o Select fechado devolve as texturas da CPU).
    select: Option<SelectScreen<CpuVfs>>,
    painter: WgpuPainter,
    ctx: MenuContext,
    vol: f32,
    choice: PresentChoice,
    /// Menus no contrato (carregados 1× com o painter como `TextureStore`).
    flow: MenuFlow,
    /// Lista do frame dos menus (reaproveitada).
    list: RenderList,
    /// Lista da transição por adesivos ([`crate::stickers`]), por cima de qualquer tela.
    over: RenderList,
    mode: Mode,
    /// Personagem/skin da última música do Select (retomar o Freeplay dele).
    resume: Option<Resume>,
    /// Results aberto ([`Mode::Results`]) e para onde ele volta.
    results: Option<(ResultsState, AfterResults)>,
    /// Skin das notas (carregada 1× no painter; serve a todas as músicas).
    skin: NoteSkin2D,
    /// Texturas dos menus, da GF, do alfabeto e da skin (devolvidas juntas ao trocar os mods).
    menu_textures: TexTracker,
    /// Gameplay aberto ([`Mode::Play`]).
    play: Option<HostPlay>,
    /// O vigia do present não troca mais de modo: `WGPU_PRESENT` foi definido (escolha do usuário) ou já não há
    /// outro modo para tentar.
    present_locked: bool,
}

/// Abre o Select na CPU (catálogo + texturas decodificadas). Lento: segundos com todos os assets.
fn open_select(save: &SaveData, vol: f32, resume: Option<Resume>) -> SelectScreen<CpuVfs> {
    let t_open = Instant::now();
    let select = SelectScreen::open_cpu(save, vol, resume);
    let cat = select.catalog();
    eprintln!(
        "[select] aberto (CPU) em {:.1} ms: {} personagem(ns), {} música(s), {} fallback(s) de asset",
        t_open.elapsed().as_secs_f64() * 1e3,
        cat.chars.len(),
        cat.songs.len(),
        select.fallbacks
    );
    if select.fallbacks > 0 {
        eprintln!("[assets] AVISO: {} asset(s) do Select caíram em fallback (veja as linhas [assets] acima)", select.fallbacks);
    }
    select
}

/// Cria o painter wgpu, carrega os menus nele e, com `with_select`, o Select (CPU). É a parte lenta. Sem o Select, começa no
/// Title.
fn open_live(host: &mut Host, wanted: Option<PresentChoice>, resume: Option<Resume>, with_select: bool) -> Result<Live, String> {
    // Recarrega config e placar: o jogo pode ter salvo recordes.
    let settings = Settings::load();
    let save = SaveData::load();
    if !with_select {
        crate::preload::begin("menus", &[]);
    }
    let mut ctx = MenuContext::load_audio();
    let vol = settings.volume_linear();
    let select = with_select.then(|| open_select(&save, vol, resume));

    let font = find_select_font(&select_roots()).or_else(|| select.as_ref()?.font_path().map(Path::to_path_buf));
    match host.painter(wanted, font) {
        Ok(mut painter) => {
            let t = Instant::now();
            let mut menu_textures = TexTracker::default();
            crate::preload::begin("menus", &[]);
            let scope = crate::preload::scope("menus");
            let (flow, skin) = menu_textures.track(&mut painter, |s| {
                ctx.load_contract(s);
                (MenuFlow::load_with(s, crate::assets::songs_dir()), NoteSkin2D::load_with(s))
            });
            drop(scope);
            crate::preload::end();
            eprintln!("[menus] carregados no wgpu em {:.1} ms ({} textura(s))", t.elapsed().as_secs_f64() * 1e3, painter.g2d_live());
            let mut live = Live {
                mode: if select.is_some() { Mode::Select } else { Mode::Menus },
                select,
                choice: painter.present_choice(),
                painter,
                ctx,
                vol,
                flow,
                list: RenderList::default(),
                over: RenderList::default(),
                resume,
                results: None,
                skin,
                menu_textures,
                play: None,
                present_locked: wanted.is_some(),
            };
            if live.select.is_none() {
                live.flow.enter(HostScreen::Title, &mut live.ctx);
            }
            Ok(live)
        }
        Err(e) => {
            if let Some(select) = select {
                select.close(&mut ctx);
            }
            Err(format!("sem wgpu: {e}"))
        }
    }
}

fn close_live(live: Live) {
    let Live { select, mut painter, mut ctx, results, mut menu_textures, play, .. } = live;
    if let Some((mut r, _)) = results {
        r.release_contract(&mut painter);
    }
    if let Some(mut p) = play {
        p.state.release(&mut painter);
    }
    crate::stickers::release(&mut painter);
    menu_textures.release_all(&mut painter);
    drop(painter); // devolve a GPU antes de descarregar as texturas
    if let Some(select) = select {
        select.close(&mut ctx);
    }
}

/// Select -> MainMenu (Esc no Character Select): fecha o Select e abre os menus na mesma janela.
fn enter_menus(live: &mut Live, screen: HostScreen) {
    if let Some(sel) = live.select.take() {
        sel.close(&mut live.ctx);
    }
    live.flow.enter(screen, &mut live.ctx);
    live.mode = Mode::Menus;
}

/// Saiu do menu de mods com outro conjunto ativo: recarrega menus, skin e sons. O Select já está fechado e relê o
/// catálogo ao abrir. Refaz a lista do frame, que ainda apontava para as texturas devolvidas.
fn reload_mods(live: &mut Live) {
    let t = Instant::now();
    live.ctx.reload_audio();
    let audio_ms = t.elapsed().as_secs_f64() * 1e3;
    // Só o que os mods trocaram é lido outra vez, e já se decodifica nas outras threads.
    let moved: Vec<_> = live.menu_textures.files().filter_map(crate::assets::moved).collect();
    crate::preload::want_images(&moved);
    let (ctx, flow) = (&mut live.ctx, &mut live.flow);
    let (skin, done) = live.menu_textures.retrack(&mut live.painter, |s| {
        ctx.load_contract(s);
        flow.reload_with(s, crate::assets::songs_dir(), ctx);
        NoteSkin2D::load_with(s)
    });
    live.skin = skin;
    crate::preload::end();
    // Os índices de personagem são do catálogo antigo.
    live.resume = None;
    live.list.begin(LOGICAL_HD);
    live.flow.render(&live.ctx, &mut live.list, &live.painter);
    Painter2D::submit(&mut live.painter, &live.list);
    eprintln!(
        "[mods] menus recarregados em {:.1} ms ({} textura(s): {} aproveitada(s), {} lida(s), {} devolvida(s); sons {audio_ms:.1} ms)",
        t.elapsed().as_secs_f64() * 1e3,
        live.painter.g2d_live(),
        done.kept,
        done.loaded,
        done.dropped
    );
}

/// Menus -> Select ("Freeplay"). Reabre o catálogo (lento: bombeia eventos antes e depois para a janela
/// não parecer travada e para nada da carga virar input).
fn enter_select(host: &mut Host, live: &mut Live) {
    host.pump();
    live.vol = live.flow.settings.volume_linear();
    live.ctx.audio.start_music();
    live.select = Some(open_select(&live.flow.save, live.vol, live.resume));
    host.pump();
    host.app.input = WinitInput::default();
    live.mode = Mode::Select;
}

/// Jogo -> Results no contrato (o filho gravou os parâmetros). A volta (Select/Story) fica para
/// [`leave_results`], quando o jogador sair da tela.
fn enter_results(live: &mut Live, params: ResultsParams, after: AfterResults) {
    live.ctx.audio.pause_music();
    let t = Instant::now();
    let r = ResultsState::new_contract(params, &mut live.painter);
    eprintln!(
        "[results] aberto no wgpu em {:.1} ms (rank {:?}, {} asset(s), {} personagem(ns))",
        t.elapsed().as_secs_f64() * 1e3,
        r.rank(),
        r.contract_assets(),
        r.contract_characters()
    );
    live.results = Some((r, after));
    live.mode = Mode::Results;
}

/// Results -> Freeplay (Select) ou Story: devolve as texturas e faz o que o retorno do jogo fazia antes.
fn leave_results(live: &mut Live) {
    let Some((mut r, after)) = live.results.take() else {
        live.mode = Mode::Select;
        return;
    };
    r.release_contract(&mut live.painter);
    drop(r);
    if !matches!(after, AfterResults::Online) && back_to_hub(live) {
        return;
    }
    match after {
        AfterResults::Select => {
            // O jogo pode ter gravado recordes e mudado o volume.
            live.vol = Settings::load().volume_linear();
            if let Some(sel) = live.select.as_mut() {
                sel.resume(&SaveData::load());
            }
            live.mode = Mode::Select;
        }
        AfterResults::Online => enter_menus(live, HostScreen::Online),
        AfterResults::Story => {
            live.flow.back_from_game(&mut live.ctx);
            live.ctx.audio.start_music();
            live.mode = Mode::Menus;
        }
    }
}

// -----------------------------------------------------------------------
// Gameplay no próprio processo (from_parts + step + render)
// -----------------------------------------------------------------------

/// Roda `f`; se der panic (mod ou script quebrado), loga um aviso e devolve `None` em vez de derrubar o host.
/// A mensagem do panic já saiu pelo hook padrão; aqui só fica o contexto. Não aloca no caminho feliz.
fn guarded<T>(what: &str, f: impl FnOnce() -> T) -> Option<T> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(v) => Some(v),
        Err(e) => {
            let msg = e
                .downcast_ref::<&str>()
                .map(|s| (*s).to_string())
                .or_else(|| e.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "sem mensagem".into());
            eprintln!("[mods] aviso: {what} falhou ({msg}); voltando ao menu. Confira o mod/script acima.");
            None
        }
    }
}

/// [`load_play_raw`] protegido: `None` = a música (ou um mod dela) quebrou na carga.
fn load_play(painter: &mut WgpuPainter, settings: &Settings, src: SongSource, difficulty: Option<Difficulty>) -> Option<PlayState> {
    let label = src.label.clone();
    guarded(&format!("carga de {label}"), || load_play_raw(painter, settings, src, difficulty))
}

/// Áudio + cena no painter (como `TextureStore`) + `PlayState::from_parts` (começa a contagem). Lento: decodifica
/// o áudio e sobe as texturas do stage/personagens/ícones.
fn load_play_raw(painter: &mut WgpuPainter, settings: &Settings, src: SongSource, difficulty: Option<Difficulty>) -> PlayState {
    let t = Instant::now();
    let before = painter.g2d_live();
    let mut src = src;
    play::set_modifiers(&mut src, settings);
    // O áudio decodifica nas outras threads enquanto esta monta a cena.
    play::preload_song(&src);
    let scene = PlayScene::load_with(painter, &src.chart);
    let audio = play::load_audio(&src.chart, &src.audio_dir);
    for w in audio.warnings() {
        eprintln!("[audio] WARN: {w}");
    }
    crate::preload::end();
    eprintln!(
        "[play] {} carregada no wgpu em {:.1} ms ({} textura(s) da cena)",
        src.label,
        t.elapsed().as_secs_f64() * 1e3,
        painter.g2d_live().saturating_sub(before)
    );
    PlayState::from_parts(src, difficulty, settings, scene, audio)
}

/// Select/Story -> gameplay na mesma janela. Bombeia eventos antes e depois da carga (janela não parece
/// travada, nada da carga vira input). Semana sem músicas: volta ao Story.
fn start_play(host: &mut Host, live: &mut Live, job: GameJob<'_>) {
    host.pump();
    // A música do menu não toca por cima da música (o filho antigo tinha o próprio processo).
    live.ctx.audio.pause_music();
    let pick = if let GameJob::Song { pick, .. } = &job { (*pick).clone() } else { SongPick::default() };
    let (src, difficulty, story) = match job {
        GameJob::Song { dir, difficulty, pick } => (play::load_song_pick(dir, Some(difficulty.as_str()), pick), difficulty, None),
        GameJob::Week { week_id, songs, difficulty } => {
            let Some(run) = StoryRun::new(week_id.to_owned(), songs.to_vec(), difficulty) else {
                eprintln!("[story] semana `{week_id}` sem músicas em disco; voltando ao Story");
                live.flow.back_from_game(&mut live.ctx);
                live.ctx.audio.start_music();
                live.mode = Mode::Menus;
                return;
            };
            let first = run.current_song().map(Path::to_path_buf).unwrap_or_default();
            (play::load_song_from(&first, Some(difficulty.as_str())), difficulty, Some(run))
        }
    };
    open_play(host, live, src, Some(difficulty), story, &pick);
}

/// Uma pasta (ou chart) da linha de comando: direto no gameplay. Sair dela volta ao Freeplay.
fn start_song_arg(host: &mut Host, live: &mut Live, args: &[String]) {
    let Some(song) = args.first() else { return };
    host.pump();
    live.ctx.audio.pause_music();
    let asked = args.get(1).map(String::as_str);
    let pick = SongPick::default();
    let src = play::load_song_pick(Path::new(song), asked, &pick);
    live.resume = Some(Resume { ch: moonz_select::ids::CharId::NONE, skin: 0 });
    open_play(host, live, src, asked.and_then(Difficulty::parse), None, &pick);
}

/// Monta a cena e começa a música. Se ela (ou um mod dela) quebrar, volta ao menu.
fn open_play(host: &mut Host, live: &mut Live, src: SongSource, difficulty: Option<Difficulty>, story: Option<StoryRun>, pick: &SongPick) {
    let is_story = story.is_some();
    let Some(state) = load_play(&mut live.painter, &live.flow.settings, src, difficulty) else {
        return_from_game(live, is_story);
        host.pump();
        host.app.input = WinitInput::default();
        return;
    };
    let mut state = state.with_pick(pick);
    if is_story {
        state = state.with_story_videos();
    } else if live.ctx.online.game().is_none() {
        state = state.with_dialogues();
    }
    if let Some(g) = live.ctx.online.game() {
        state.start_rival(g.wait_ms(Instant::now()));
    }
    live.play = Some(HostPlay { state, story, week_tallies: Tallies::default(), frame: PlayFrame::default(), show_debug: false });
    live.mode = Mode::Play;
    host.pump();
    host.app.input = WinitInput::default();
}

/// Um frame do gameplay: `step` com o teclado do frame e, se a música não foi abandonada, `render` numa única
/// `RenderList` entregue ao painter. Não aloca depois do aquecimento.
/// `t_list` recebe o instante em que a lógica acabou e a lista começou (medição por etapa).
fn play_frame(live: &mut Live, dt: f32, keys: &play::KeyFrame, t_list: &mut Option<Instant>) -> PlayExit {
    // Panic no meio da música (script/mod): aviso no terminal e volta ao menu, como um Esc.
    guarded("frame do gameplay", || play_frame_raw(live, dt, keys, t_list)).unwrap_or(PlayExit::Back)
}

fn play_frame_raw(live: &mut Live, dt: f32, keys: &play::KeyFrame, t_list: &mut Option<Instant>) -> PlayExit {
    let Some(p) = live.play.as_mut() else { return PlayExit::Back };
    // Mesmo número do `get_fps()` do macroquad: 1 / tempo do frame.
    let fps = (1.0 / dt.max(1e-4)).round() as i32;
    let mut pc = PlayCtx { skin: &live.skin, settings: &live.flow.settings, story: p.story.as_ref(), fps, show_debug: p.show_debug };
    let exit = p.state.step(dt, keys, &pc, &mut p.frame);
    if exit == PlayExit::Back {
        keep_settings(live);
        return exit; // como no macroquad: o frame da saída não é desenhado
    }
    if p.frame.toggle_debug {
        p.show_debug = !p.show_debug;
        pc.show_debug = p.show_debug;
    }
    if live.ctx.online.in_match() {
        let me = Progress { done: exit == PlayExit::Finished, ..Progress::of(&p.state, p.frame.song_ms) };
        live.ctx.online.play_tick(dt, me, p.state.audio.length_ms());
    }
    *t_list = Some(Instant::now());
    p.state.sync_video(&mut live.painter);
    live.list.begin(LOGICAL_HD);
    live.list.clear(crate::menu::c32(play::CLEAR_COLOR));
    p.state.render(&mut live.list, &live.painter, &p.frame, &pc);
    if let Some(g) = live.ctx.online.game() {
        rival_hud::render(&mut live.list, &live.painter, g, &p.state, &p.frame);
    }
    Painter2D::submit(&mut live.painter, &live.list);
    keep_settings(live);
    exit
}

/// As opções mudadas na pausa passam a ser as do jogo.
fn keep_settings(live: &mut Live) {
    if let Some(s) = live.play.as_mut().and_then(|p| p.state.take_settings()) {
        s.save();
        live.vol = s.volume_linear();
        live.flow.settings = s;
    }
}

/// A dificuldade escolhida na pausa: a cena de agora volta ao painter e a mesma música abre nela.
fn change_difficulty(host: &mut Host, live: &mut Live, choice: &crate::pause::Choice) {
    let Some(HostPlay { mut state, story, week_tallies, show_debug, .. }) = live.play.take() else { return };
    let song = state.changed_song(choice);
    guarded("liberar a música", || state.release(&mut live.painter));
    host.pump();
    let loaded = song.and_then(|(src, difficulty, pick)| Some(load_play(&mut live.painter, &live.flow.settings, src, difficulty)?.with_pick(&pick)));
    let is_story = story.is_some();
    match loaded {
        Some(mut next) => {
            state.carry_to(&mut next);
            live.play = Some(HostPlay { state: next, story, week_tallies, frame: PlayFrame::default(), show_debug });
        }
        None => return_from_game(live, is_story),
    }
    host.pump();
    host.app.input = WinitInput::default();
}

/// Fim de uma música (`PlayExit::Finished`): recorde, próxima música da semana ou Results (como o `main.rs`).
fn finish_play(host: &mut Host, live: &mut Live) {
    let Some(HostPlay { mut state, mut story, mut week_tallies, show_debug, .. }) = live.play.take() else {
        live.mode = Mode::Select;
        return;
    };
    let new_record = state.save_score(&mut live.flow.save);
    let (score, misses) = (state.gameplay.stats.score, state.gameplay.stats.misses);
    let (params, after) = match story.as_mut() {
        Some(run) => {
            week_tallies = week_tallies.combine(&state.tallies());
            if run.finish_song(score, misses) {
                // Próxima música da semana: devolve as texturas e derruba o áudio antes de carregar a seguinte.
                let next = run.current_song().map(Path::to_path_buf).unwrap_or_default();
                let d = run.difficulty;
                state.release(&mut live.painter);
                drop(state);
                host.pump();
                let loaded = load_play(&mut live.painter, &live.flow.settings, play::load_song_from(&next, Some(d.as_str())), Some(d));
                host.pump();
                match loaded {
                    Some(state) => live.play = Some(HostPlay { state: state.with_story_videos(), story, week_tallies, frame: PlayFrame::default(), show_debug }),
                    None => return_from_game(live, true),
                }
                return;
            }
            let new_week_record = live.flow.save.submit_week(&run.week_id, run.difficulty, run.score);
            if new_week_record {
                live.flow.save.save();
            }
            let title = live
                .flow
                .story
                .weeks
                .iter()
                .find(|w| w.week.id == run.week_id)
                .map_or_else(|| run.week_id.clone(), |w| w.week.name.clone());
            let params = ResultsParams {
                story_mode: true,
                title,
                difficulty_id: run.difficulty.as_str().into(),
                character_id: play::player_id(&state.chart),
                score: run.score,
                tallies: week_tallies,
                new_highscore: new_week_record,
            };
            (params, AfterResults::Story)
        }
        None => {
            let after = if live.ctx.online.in_match() { AfterResults::Online } else { AfterResults::Select };
            (state.results_params(new_record), after)
        }
    };
    state.release(&mut live.painter);
    drop(state); // derruba o áudio da música antes do Results
    enter_results(live, params, after);
}

/// Quadro preto (ou o fundo dos adesivos) no lugar do último da tela que saiu. O painter reapresenta a lista que tem, e as texturas dela já foram
/// devolvidas: sem isto o cenário piscava branco (ou com pedaços) antes da tela seguinte. Também volta a câmera à tela.
fn blank_frame(live: &mut Live) {
    live.list.begin(LOGICAL_HD);
    live.list.clear(crate::menu::c32(macroquad::color::BLACK));
    Painter2D::submit(&mut live.painter, &live.list);
}

/// Esc/Backspace no gameplay: devolve as texturas e volta ao Freeplay do Select ou ao Story.
fn leave_play(live: &mut Live) {
    let story = match live.play.take() {
        Some(HostPlay { mut state, story, .. }) => {
            // Protegido: um panic no meio da música pode deixar o estado pela metade.
            guarded("liberar a música", || state.release(&mut live.painter));
            story.is_some()
        }
        None => false,
    };
    return_from_game(live, story);
}

/// A música foi aberta pelos menus de um mod: volta para eles, com os recordes de agora. `false` = não foi.
fn back_to_hub(live: &mut Live) -> bool {
    if !live.flow.mods.resume_hub() {
        return false;
    }
    live.flow.save = SaveData::load();
    live.ctx.audio.start_music();
    enter_menus(live, HostScreen::Mods);
    true
}

/// Volta do gameplay (ou de uma carga que falhou) à sala do Online, ao Story (`story`) ou ao Freeplay do Select.
fn return_from_game(live: &mut Live, story: bool) {
    if live.ctx.online.in_match() {
        enter_menus(live, HostScreen::Online);
    } else if back_to_hub(live) {
        // Já está nos menus do mod.
    } else if story {
        live.flow.back_from_game(&mut live.ctx);
        live.ctx.audio.start_music();
        live.mode = Mode::Menus;
    } else {
        live.ctx.audio.start_music();
        live.vol = live.flow.settings.volume_linear();
        if let Some(sel) = live.select.as_mut() {
            sel.resume(&live.flow.save);
        }
        live.mode = Mode::Select;
    }
}

// -----------------------------------------------------------------------
// Medição por etapa do laço e vigia do present (FIFO preso pelo compositor/driver)
// -----------------------------------------------------------------------

/// Etapas do laço de [`run_frames`], na ordem em que acontecem.
const STAGES: [&str; 9] = ["pump", "input", "lógica", "lista", "upload", "acquire", "encode+submit", "present", "ritmo"];
const ST_PUMP: usize = 0;
const ST_INPUT: usize = 1;
const ST_LOGIC: usize = 2;
const ST_LIST: usize = 3;
const ST_UPLOAD: usize = 4;
const ST_ACQUIRE: usize = 5;
const ST_ENCODE: usize = 6;
const ST_PRESENT: usize = 7;
const ST_PACE: usize = 8;
/// De quanto em quanto tempo a linha `[etapas]` sai (com `MOONLUA_FRAME_STATS=1`).
const STAGE_REPORT_EVERY: Duration = Duration::from_secs(2);

/// Soma e pior caso (ms) de cada etapa numa janela de frames. Campos fixos: medir não aloca; só a linha do
/// relatório ([`StageTimes::line`]) aloca, fora do hot path e só com `MOONLUA_FRAME_STATS=1`.
#[derive(Clone, Copy, Debug, Default)]
struct StageTimes {
    sum: [f64; STAGES.len()],
    max: [f32; STAGES.len()],
    frame_sum: f64,
    frame_max: f32,
    frames: u32,
}

impl StageTimes {
    fn add(&mut self, stage: usize, d: Duration) {
        let ms = d.as_secs_f32() * 1e3;
        if let (Some(s), Some(m)) = (self.sum.get_mut(stage), self.max.get_mut(stage)) {
            *s += f64::from(ms);
            *m = m.max(ms);
        }
    }

    /// Fecha um frame (`total` = início a início, ritmo incluído).
    fn end_frame(&mut self, total: Duration) {
        let ms = total.as_secs_f32() * 1e3;
        self.frame_sum += f64::from(ms);
        self.frame_max = self.frame_max.max(ms);
        self.frames += 1;
    }

    /// Soma outra janela nesta (resumo da sessão).
    fn merge(&mut self, o: &Self) {
        for i in 0..STAGES.len() {
            self.sum[i] += o.sum[i];
            self.max[i] = self.max[i].max(o.max[i]);
        }
        self.frame_sum += o.frame_sum;
        self.frame_max = self.frame_max.max(o.frame_max);
        self.frames += o.frames;
    }

    /// Média de uma etapa (ms).
    fn avg(&self, stage: usize) -> f64 {
        self.sum.get(stage).map_or(0.0, |s| s / f64::from(self.frames.max(1)))
    }

    /// `[etapas] 20 fps | pump 0.1 | ... | present 47.9 (máx 50.2) | ... | frame 50.0 ms (máx 51.3)`.
    fn line(&self, mode: Mode, present: PresentChoice) -> String {
        use std::fmt::Write as _;
        let n = f64::from(self.frames.max(1));
        let frame_avg = self.frame_sum / n;
        let mut out = format!("[etapas] {mode:?} {present:?} {:.0} fps |", 1e3 / frame_avg.max(1e-3));
        for (i, name) in STAGES.iter().enumerate() {
            let (avg, max) = (self.avg(i), self.max.get(i).copied().unwrap_or(0.0));
            let _ = write!(out, " {name} {avg:.2}");
            if f64::from(max) > avg * 2.0 && max > 2.0 {
                let _ = write!(out, " (máx {max:.1})");
            }
            out.push_str(" |");
        }
        let accounted: f64 = (0..STAGES.len()).map(|i| self.avg(i)).sum();
        let _ = write!(out, " resto {:.2} | frame {frame_avg:.2} ms (máx {:.1})", (frame_avg - accounted).max(0.0), self.frame_max);
        out
    }
}

/// Frames da janela do [`PresentWatch`].
const WATCH_FRAMES: u32 = 60;
/// Fração dos frames da janela que precisam estar presos para o veredito.
const WATCH_SLOW_SHARE: f32 = 0.9;

/// O que o vigia concluiu numa janela.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Verdict {
    /// O swapchain segura o frame bem além do vsync com a CPU folgada: `(espera média, CPU média)` em ms.
    Throttled { wait_ms: f32, cpu_ms: f32 },
    Fine,
}

/// Vigia do present: com FIFO o `acquire`/`present` deveria esperar no máximo ~1 vsync. Se ele segura quase
/// todo frame muito mais que isso (ex.: 50 ms num monitor de 60 Hz) e a CPU está folgada, quem trava não é o
/// jogo: é o compositor/driver não devolvendo as imagens do swapchain no ritmo do monitor.
#[derive(Clone, Copy, Debug, Default)]
struct PresentWatch {
    frames: u32,
    slow: u32,
    wait_sum: f32,
    cpu_sum: f32,
}

impl PresentWatch {
    /// `wait` = acquire + encode/submit + present; `cpu` = o resto do frame sem o ritmo; `period` = 1 vsync (ms).
    fn observe(&mut self, wait_ms: f32, cpu_ms: f32, period_ms: f32) -> Option<Verdict> {
        // Preso = espera de mais de 1,5 vsync (e pelo menos 8 ms além dele) com a CPU usando menos de meio vsync.
        let stuck = wait_ms > (period_ms * 1.5).max(period_ms + 8.0) && cpu_ms < period_ms * 0.5;
        self.frames += 1;
        self.slow += u32::from(stuck);
        self.wait_sum += wait_ms;
        self.cpu_sum += cpu_ms;
        if self.frames < WATCH_FRAMES {
            return None;
        }
        let n = self.frames as f32;
        let v = if self.slow as f32 >= n * WATCH_SLOW_SHARE {
            Verdict::Throttled { wait_ms: self.wait_sum / n, cpu_ms: self.cpu_sum / n }
        } else {
            Verdict::Fine
        };
        *self = Self::default();
        Some(v)
    }
}

/// Para onde sair do FIFO preso: Mailbox (sem tearing) se a superfície aceitar, senão Immediate.
fn escape_present(supports: impl Fn(PresentChoice) -> bool) -> Option<PresentChoice> {
    [PresentChoice::Mailbox, PresentChoice::Immediate].into_iter().find(|c| supports(*c))
}

/// Laço de frames do Select até escolher uma música, sair ou fechar a janela.
fn run_frames(host: &mut Host, live: &mut Live, stats: bool, allocs: Option<fn() -> u64>) -> Outcome {
    // Sessão (ou retomada) = estado novo. Durante o jogo (processo filho) esta janela ficou oculta e pode
    // ter perdido o fim de uma tecla (a soltura vai para a janela do jogo) e guardado um `Resized` velho:
    // sem isto, "Enter" fica preso e o Freeplay passa a se repetir sozinho.
    host.app.input = WinitInput::default();
    host.app.resized = None;
    let size = live.painter.window().inner_size();
    live.painter.resize(size.width, size.height);
    host.show(true); // só agora: a carga não bombeia eventos (janela visível seria "travada")

    // O painter pode ter caído em FIFO (modo pedido sem suporte) ou trocado de modo antes: vale o que está em uso.
    live.choice = live.painter.present_choice();
    let hz = monitor_hz(live.painter.window());
    let period_ms = 1e3 / hz;
    let cap_env = std::env::var("MOONLUA_FPS_CAP").ok();
    let choice_cap = resolve_cap(live.choice, hz, cap_env.as_deref());
    eprintln!(
        "[frame] ritmo: {:?} a {hz:.0} Hz, {}; dt medido, teto {:.0} ms",
        live.choice,
        choice_cap.map_or_else(|| "sem teto de fps".to_owned(), |h| format!("teto {h:.0} fps")),
        MAX_DT * 1e3
    );
    let mut clock = FrameClock::new(Instant::now(), choice_cap);
    // Métricas de pacing da sessão (o anel nasce cheio aqui: nada aloca no laço).
    let mut pacing = FramePacing::default();
    let mut stages = StageTimes::default();
    let mut stages_session = StageTimes::default();
    let mut last_report = Instant::now();
    let mut watch = PresentWatch::default();
    let system = window_system(live.painter.window());
    let log_name = |c: PresentChoice| format!("wgpu ({system}) | {c:?} | monitor {hz:.0} Hz");
    let mut log = FrameLog::from_env(log_name(live.choice));

    let mut outcome = Outcome::Quit;
    let (mut frame, mut with_alloc, mut skipped) = (0u64, 0u64, 0u64);
    // Frames desde a última troca de tela/música (a carga aloca; o contador só olha depois de 60).
    let mut settled = 0u64;
    let allocs_now = || allocs.map_or(0, |f| f());
    let mut frame_start = Instant::now();
    loop {
        let t_pump = Instant::now();
        if !host.pump() {
            break;
        }
        if std::mem::take(&mut host.app.toggle_fullscreen) {
            live.flow.settings.fullscreen = !live.flow.settings.fullscreen;
            live.flow.settings.save();
        }
        let full = live.flow.settings.fullscreen;
        if host.app.fullscreen != full {
            host.app.fullscreen = full;
            live.painter.window().set_fullscreen(full.then_some(Fullscreen::Borderless(None)));
        }
        // Todos os `Resized` deste pump viraram um só (o último); tamanho igual não reconfigura.
        if let Some(s) = host.app.resized.take() {
            live.painter.resize(s.width, s.height);
        }
        // --- hot path: nada abaixo aloca (medido com MOONLUA_FRAME_STATS=1 no exemplo) ---
        let now = Instant::now();
        stages.add(ST_PUMP, now - t_pump);
        pacing.frame_start(now);
        let dt = clock.tick(now);
        let size = live.painter.window().inner_size();
        let a0 = allocs_now();
        // O único `poll` do frame: vai para uma tela só. O teclado do gameplay fecha junto (fora do gameplay é
        // descartado: nenhum aperto velho atravessa para a música seguinte).
        let inp = host.app.input.poll(dt, (size.width as f32, size.height as f32));
        let keys = host.app.input.poll_play();
        let text = host.app.input.take_text();
        let t_logic = Instant::now();
        stages.add(ST_INPUT, t_logic - now);
        let beat = live.ctx.tick(dt);
        let mut next: Option<Outcome> = None;
        let mode_before = live.mode;
        let mut switched = false;
        // `t_list` = fim da lógica / começo da montagem da lista (o Select faz as duas no `step_frame`).
        let mut t_list = None;
        match (live.mode, live.select.as_mut()) {
            (Mode::Select, Some(sel)) => {
                let step = sel.step_frame(dt, &mut live.ctx, live.vol, &inp, &mut live.painter);
                let t_up = Instant::now();
                stages.add(ST_LOGIC, t_up - t_logic);
                let upload_before = live.painter.upload_time;
                let sent = live.painter.sync_cpu_textures(sel.cpu_gfx_mut());
                pacing.record_upload(live.painter.upload_time.saturating_sub(upload_before), sent);
                stages.add(ST_UPLOAD, t_up.elapsed());
                match step {
                    SelectStep::Stay => {}
                    // Antes o Esc no Character Select fechava o programa; agora abre o MainMenu (como no jogo).
                    SelectStep::Exit => enter_menus(live, HostScreen::MainMenu),
                    SelectStep::Play { dir, difficulty, pick } => next = Some(Outcome::Play { dir, difficulty, pick }),
                }
            }
            // Volta de uma música aberta pela linha de comando: o Freeplay ainda não foi carregado.
            (Mode::Select, None) => enter_select(host, live),
            (Mode::Menus, _) => {
                let action = live.flow.step(&MenuInput::from_frame(&inp).with_text(text), dt, &mut live.ctx, beat);
                live.flow.sync_thumbs(&mut live.painter);
                t_list = Some(Instant::now());
                live.list.begin(LOGICAL_HD);
                live.flow.render(&live.ctx, &mut live.list, &live.painter);
                Painter2D::submit(&mut live.painter, &live.list);
                match action {
                    FlowAction::Stay => {}
                    FlowAction::Quit => next = Some(Outcome::Quit),
                    FlowAction::OpenSelect => enter_select(host, live),
                    FlowAction::ReloadMods => reload_mods(live),
                    FlowAction::StartWeek { week_id, songs, difficulty } => {
                        next = Some(Outcome::Week { week_id, songs, difficulty });
                    }
                    FlowAction::StartSong { dir, difficulty, pick } => {
                        live.ctx.audio.pause_music();
                        next = Some(Outcome::Play { dir, difficulty, pick });
                    }
                    FlowAction::StartRival { dir, difficulty } => next = Some(Outcome::Rival { dir, difficulty }),
                }
            }
            (Mode::Play, _) => match play_frame(live, dt, &keys, &mut t_list) {
                PlayExit::Stay if live.play.as_ref().is_some_and(|p| p.state.wants_quit()) => next = Some(Outcome::Quit),
                PlayExit::Stay => {
                    if let Some(c) = live.play.as_mut().and_then(|p| p.state.take_change()) {
                        switched = true;
                        change_difficulty(host, live, &c);
                        blank_frame(live);
                    }
                }
                PlayExit::Finished => {
                    switched = true;
                    finish_play(host, live);
                    blank_frame(live);
                }
                PlayExit::Back => {
                    leave_play(live);
                    blank_frame(live);
                }
            },
            (Mode::Results, _) => {
                let done = match live.results.as_mut() {
                    Some((r, _)) => {
                        live.ctx.online.wait_tick(dt);
                        let t = r.update(&MenuInput::from_frame(&inp), dt, &mut live.ctx);
                        t_list = Some(Instant::now());
                        live.list.begin(LOGICAL_HD);
                        r.render(&mut live.list);
                        if let Some(g) = live.ctx.online.game() {
                            rival_hud::render_result(&mut live.list, &live.painter, g);
                        }
                        Painter2D::submit(&mut live.painter, &live.list);
                        t != Transition::Stay
                    }
                    None => true,
                };
                if done {
                    // A tela seguinte só lê input no próximo frame (o Enter não atravessa).
                    leave_results(live);
                    blank_frame(live);
                }
            }
        }
        if crate::stickers::active() {
            live.over.begin(LOGICAL_HD);
            crate::stickers::on_frame(&mut live.over, &mut live.painter);
            if !live.over.is_empty() {
                live.painter.submit_over(&live.over);
            }
        }
        let a1 = allocs_now();
        let song_ms = live.play.as_ref().map(|p| (p.frame.song_ms, p.frame.audio_ms, p.frame.restarted));
        let built = Instant::now();
        if let Some(tl) = t_list {
            stages.add(ST_LOGIC, tl - t_logic);
            stages.add(ST_LIST, tl.elapsed());
        } else if mode_before != Mode::Select {
            stages.add(ST_LOGIC, t_logic.elapsed());
        }
        let p = live.painter.present();
        stages.add(ST_ACQUIRE, p.acquire);
        stages.add(ST_ENCODE, p.encode_submit);
        stages.add(ST_PRESENT, p.present);
        // --- fim do hot path ---
        frame += 1;
        switched |= live.mode != mode_before;
        settled = if switched { 0 } else { settled.saturating_add(1) };
        if settled > 60 && a1 != a0 && matches!(live.mode, Mode::Select | Mode::Play) {
            with_alloc += 1;
        }
        let work_end = Instant::now();
        if p.presented {
            clock.pace();
        } else {
            skipped += 1;
            std::thread::sleep(Duration::from_millis(8)); // janela oculta/coberta: não gira a CPU
        }
        let frame_end = Instant::now();
        stages.add(ST_PACE, frame_end - work_end);
        stages.end_frame(frame_end - frame_start);
        if log.is_on() && mode_before == Mode::Play {
            match (song_ms, t_list) {
                (Some((song_ms, aud, restarted)), Some(tl)) if !switched => {
                    if restarted {
                        log.end_song("reinício");
                    }
                    let ms = |d: Duration| d.as_secs_f32() * 1e3;
                    log.push(Frame {
                        song_ms,
                        total: ms(frame_end - frame_start),
                        upd: ms(tl - t_pump),
                        rend: ms(built - tl),
                        aud,
                        gl: ms(p.encode_submit),
                        gpu: ms(p.gpu),
                        acquire: ms(p.acquire),
                        present: ms(p.present),
                        pace: ms(frame_end - work_end),
                    });
                }
                _ => log.end_song("fim da música"),
            }
        }

        // Vigia do FIFO (fora das cargas). Ver `PresentWatch`: troca o modo uma vez, se não foi forçado.
        if p.presented && settled > 30 && !live.present_locked {
            let wait = p.total().as_secs_f32() * 1e3;
            let cpu = (work_end - frame_start).as_secs_f32() * 1e3 - wait;
            if let Some(Verdict::Throttled { wait_ms, cpu_ms }) = watch.observe(wait, cpu.max(0.0), period_ms) {
                let using = live.painter.present_choice();
                let target = (using == PresentChoice::Fifo).then(|| escape_present(|c| live.painter.supports_present(c))).flatten();
                match target {
                    Some(to) if live.painter.set_present(to) => {
                        live.choice = to;
                        let cap = resolve_cap(to, hz, cap_env.as_deref());
                        clock.set_cap(cap);
                        log.set_what(log_name(to));
                        eprintln!(
                            "[wgpu] {using:?} preso: {wait_ms:.1} ms por frame esperando o swapchain (vsync {period_ms:.1} ms, CPU \
                             {cpu_ms:.1} ms). O compositor/driver não devolve as imagens no ritmo do monitor; trocando para \
                             {to:?} com ritmo pelo teto de {}. (WGPU_PRESENT=fifo mantém o FIFO.)",
                            cap.map_or_else(|| "nenhum".to_owned(), |h| format!("{h:.0} fps"))
                        );
                    }
                    _ => {
                        live.present_locked = true;
                        eprintln!(
                            "[wgpu] o swapchain ({using:?}) segura {wait_ms:.1} ms por frame (vsync {period_ms:.1} ms, CPU {cpu_ms:.1} \
                             ms) e não há outro modo para tentar: o gargalo está no compositor/driver, fora do jogo."
                        );
                    }
                }
            }
        }
        frame_start = frame_end;

        // Linha `[etapas]` a cada 2 s (só com MOONLUA_FRAME_STATS=1; formatar aloca, fora do hot path).
        if frame_end.duration_since(last_report) >= STAGE_REPORT_EVERY {
            if stats {
                eprintln!("{}", stages.line(live.mode, live.painter.present_choice()));
            }
            stages_session.merge(&stages);
            stages = StageTimes::default();
            last_report = frame_end;
        }
        if let Some(o) = next {
            outcome = o;
            break;
        }
    }
    log.end_song("saída");
    if stats {
        stages_session.merge(&stages);
        if stages_session.frames > 0 {
            eprintln!("{} (sessão)", stages_session.line(live.mode, live.painter.present_choice()));
        }
        if allocs.is_some() {
            eprintln!(
                "[wgpu] hot path: {frame} frames, {with_alloc} com alocação (Select/gameplay, após 60 de aquecimento), {skipped} sem present"
            );
        }
        let (fps, max_dt_ms) = clock.summary(Instant::now());
        eprintln!("[frame] {fps:.0} fps médios, maior dt {max_dt_ms:.1} ms");
        eprintln!("[pacing] {}", pacing.report());
        let st = live.painter.last_stats();
        if st.legacy > 0 {
            eprintln!("[menus] {} elemento(s) sem paridade no wgpu no último frame (fallback macroquad pulado)", st.legacy);
        }
    }
    outcome
}

// -----------------------------------------------------------------------
// Jogo (macroquad) como processo filho: o próprio executável
// -----------------------------------------------------------------------

/// Comando que roda o jogo normal para `dir`/`difficulty`.
/// `MOONLUA_GAME_BIN` manda; senão o próprio executável (`moonlua-engine`); no exemplo, `cargo run`.
fn game_command(self_is_game: bool) -> Result<Command, String> {
    if let Some(bin) = std::env::var_os("MOONLUA_GAME_BIN").filter(|v| !v.is_empty()) {
        return Ok(Command::new(bin));
    }
    if self_is_game {
        let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
        return Ok(Command::new(exe));
    }
    let mut c = Command::new("cargo");
    c.args(["run", "--release", "--"]);
    Ok(c)
}

/// O que tocar (no host ou no processo filho).
enum GameJob<'a> {
    Song { dir: &'a Path, difficulty: Difficulty, pick: &'a SongPick },
    /// Semana do Story. No host: `songs` em sequência. No filho: ele relê `data/levels` pelo `week_id`, filtra as
    /// músicas existentes e joga em sequência (`songs` não vai junto).
    Week { week_id: &'a str, songs: &'a [PathBuf], difficulty: Difficulty },
}

/// Variáveis que mandam o filho jogar uma semana do Story direto (lidas no `main.rs`).
use crate::story::{STORY_DIFFICULTY_ENV, STORY_WEEK_ENV};

/// Onde o filho grava os [`ResultsParams`] (um por processo do host).
fn results_path() -> PathBuf {
    std::env::temp_dir().join(format!("moonlua-results-{}.json", std::process::id()))
}

/// Fallback ([`GAMEPLAY_ENV`]): `true` = voltar ao launcher; `false` = janela do launcher fechada (encerrar).
/// No fim de uma música/semana o filho grava os resultados em [`results_path`] e sai: quem abre o Results
/// é o host (no contrato), não o macroquad do filho.
fn run_game(host: &mut Host, job: GameJob<'_>, self_is_game: bool) -> Result<bool, String> {
    let mut cmd = game_command(self_is_game)?;
    let out = results_path();
    let _ = std::fs::remove_file(&out); // nada velho de uma partida anterior
    cmd.env(RESULTS_OUT_ENV, &out);
    match job {
        GameJob::Song { dir, difficulty, pick } => {
            cmd.env(SONG_PICK_ENV, pick.to_env());
            cmd.arg(dir).arg(difficulty.as_str()).env_remove(STORY_WEEK_ENV);
        }
        GameJob::Week { week_id, difficulty, .. } => {
            cmd.env(STORY_WEEK_ENV, week_id).env(STORY_DIFFICULTY_ENV, difficulty.as_str()).env_remove(SONG_PICK_ENV);
        }
    }
    cmd.stdin(Stdio::null())
        // Com argumentos o executável já cai no jogo macroquad; as variáveis deixam isso explícito e fazem
        // o jogo encerrar depois dos resultados (ou de Esc) em vez de abrir o Freeplay dele.
        .env("MOONLUA_BACKEND", "macroquad")
        .env_remove(crate::startup::SELECT_ENV)
        .env("MOONLUA_WGPU_HOST", "1");
    eprintln!("[game] {:?}", cmd);
    let mut child = cmd.spawn().map_err(|e| format!("não consegui iniciar o jogo: {e}"))?;
    host.show(false);
    let keep_going = loop {
        match child.try_wait() {
            Ok(Some(st)) => {
                eprintln!("[game] terminou: {st}");
                break true;
            }
            Ok(None) => {}
            Err(e) => {
                eprintln!("[game] erro ao aguardar: {e}");
                break true;
            }
        }
        if !host.pump() {
            let _ = child.kill();
            let _ = child.wait();
            break false;
        }
        std::thread::sleep(Duration::from_millis(30));
    };
    // A janela do Select volta a aparecer em `run_frames`, já com a tela retomada.
    Ok(keep_going)
}

// -----------------------------------------------------------------------
// Entrada
// -----------------------------------------------------------------------

/// Opções de quem chama o host.
#[derive(Clone, Default)]
pub struct RunOptions {
    /// Contador de alocações do laço (só o exemplo instala um alocador contador; `None` = não mede).
    pub allocs: Option<fn() -> u64>,
    /// O próprio executável sabe rodar o jogo (`moonlua-engine`); no exemplo é `false` (usa `cargo run`).
    pub self_is_game: bool,
    pub start: HostStart,
}

/// Por onde o host começa.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum HostStart {
    #[default]
    Select,
    Title,
    /// Argumentos da linha de comando: música e, se houver, dificuldade.
    Song(Vec<String>),
}

/// Chamada no início do `main` do `moonlua-engine`: roda o host e devolve o código de saída. `None` = seguir no macroquad, por
/// escolha ou porque a janela wgpu não abriu.
pub fn dispatch(decision: Decision) -> Option<i32> {
    if decision.backend != Backend::Wgpu {
        return None;
    }
    let args = crate::startup::song_args();
    let start = match decision.start {
        Start::Select => HostStart::Select,
        Start::Game if args.is_empty() => HostStart::Title,
        Start::Game => HostStart::Song(args),
    };
    match try_run(&RunOptions { allocs: None, self_is_game: true, start }) {
        Ok(code) => Some(code),
        Err(e) => {
            eprintln!("[tela] o wgpu não abriu ({e}); usando o macroquad");
            None
        }
    }
}

/// [`try_run`] para quem não tem outro backend: não abrir = código 1.
pub fn run(opts: &RunOptions) -> i32 {
    try_run(opts).unwrap_or_else(|e| {
        eprintln!("[moonlua_wgpu] {e}");
        1
    })
}

/// Abre a janela winit + wgpu e roda o jogo nela até sair (o gameplay vai para o processo filho macroquad com
/// [`GAMEPLAY_ENV`]). `Err` = a janela ou a GPU não abriram; nada ficou aberto.
fn try_run(opts: &RunOptions) -> Result<i32, String> {
    crate::assets::init_base_dir();
    let require = std::env::var("MOONLUA_REQUIRE_ASSETS").is_ok_and(|v| !v.trim().is_empty() && v.trim() != "0");
    let stats = std::env::var("MOONLUA_FRAME_STATS").is_ok_and(|v| !v.trim().is_empty() && v.trim() != "0");
    // `MOONLUA_WGPU_RELOAD=1`: comportamento antigo (fecha o Select ao jogar e reabre depois); útil se o
    // dispositivo de áudio não puder ficar aberto nos dois processos ao mesmo tempo.
    let reload = std::env::var("MOONLUA_WGPU_RELOAD").is_ok_and(|v| !v.trim().is_empty() && v.trim() != "0");
    let wanted = PresentChoice::requested("WGPU_PRESENT");
    let child_gameplay = gameplay_in_child(std::env::var(GAMEPLAY_ENV).ok().as_deref());
    eprintln!(
        "[game] gameplay {}",
        if child_gameplay { "no processo filho macroquad (MOONLUA_WGPU_GAMEPLAY)" } else { "no wgpu (mesmo processo)" }
    );

    if !report_assets(&check_assets(&select_roots())) && require {
        eprintln!("[assets] MOONLUA_REQUIRE_ASSETS=1: abortando");
        return Ok(3);
    }

    let mut host = Host::new()?;
    let mut resume = std::env::var("WGPU_SCREEN")
        .is_ok_and(|v| v.trim().eq_ignore_ascii_case("freeplay"))
        .then_some(Resume { ch: moonz_select::ids::CharId::NONE, skin: 0 });
    let mut live = open_live(&mut host, wanted, resume, opts.start == HostStart::Select)?;
    if let HostStart::Song(args) = &opts.start {
        start_song_arg(&mut host, &mut live, args);
    }
    loop {
        let outcome = run_frames(&mut host, &mut live, stats, opts.allocs);
        let job = match &outcome {
            Outcome::Quit => break,
            Outcome::Play { dir, difficulty, pick } => {
                resume = live.select.as_ref().and_then(|s| s.last_choice());
                live.resume = resume;
                // Libera o preview (e, no modo `reload`, tudo) antes de o jogo abrir o áudio.
                if let Some(sel) = live.select.as_mut() {
                    sel.suspend();
                }
                GameJob::Song { dir, difficulty: *difficulty, pick }
            }
            Outcome::Rival { dir, difficulty } => {
                // A música comum, a mesma que a sala conferiu.
                let pick = SongPick { variation: Some("default".into()), ..SongPick::default() };
                start_play(&mut host, &mut live, GameJob::Song { dir, difficulty: *difficulty, pick: &pick });
                continue;
            }
            Outcome::Week { week_id, songs, difficulty } => {
                live.ctx.audio.pause_music();
                GameJob::Week { week_id, songs, difficulty: *difficulty }
            }
        };
        if !child_gameplay {
            // Gameplay e Results na mesma janela; o laço de frames segue no `Mode::Play`.
            start_play(&mut host, &mut live, job);
            continue;
        }
        let from_menus = matches!(outcome, Outcome::Week { .. });
        let reopened = if reload && !from_menus {
            close_live(live);
            None
        } else {
            Some(live)
        };
        let res = run_game(&mut host, job, opts.self_is_game);
        // Fim de música/semana: o filho deixou os resultados. Esc no gameplay: não há arquivo.
        let finished = ResultsParams::take_json(&results_path());
        let again = match res {
            Ok(true) => true,
            Ok(false) => false,
            Err(e) => {
                eprintln!("[moonlua_wgpu] {e}");
                host.show(true);
                true
            }
        };
        live = match reopened {
            Some(mut l) => {
                if !again {
                    close_live(l);
                    return Ok(0);
                }
                if let Some(p) = finished {
                    // Results no wgpu; a volta (Story ou Freeplay) acontece ao sair dele.
                    enter_results(&mut l, p, if from_menus { AfterResults::Story } else { AfterResults::Select });
                } else if from_menus {
                    // Esc na semana: volta ao Story com recordes e config relidos.
                    l.flow.back_from_game(&mut l.ctx);
                    l.ctx.audio.start_music();
                } else if let Some(sel) = l.select.as_mut() {
                    // O jogo pode ter gravado recordes e mudado o volume.
                    l.vol = Settings::load().volume_linear();
                    sel.resume(&SaveData::load());
                }
                l
            }
            None if again => match open_live(&mut host, wanted, resume, true) {
                Ok(mut l) => {
                    if let Some(p) = finished {
                        enter_results(&mut l, p, AfterResults::Select);
                    }
                    l
                }
                Err(e) => {
                    eprintln!("[moonlua_wgpu] {e}");
                    return Ok(1);
                }
            },
            None => return Ok(0),
        };
    }
    close_live(live);
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Simula `secs` de relógio de parede com frames de duração `frame` (fonte de tempo sintética).
    /// Devolve a soma dos `dt` entregues à animação.
    fn animated_time(cap: Option<f32>, frame: Duration, secs: f64) -> f64 {
        let t0 = Instant::now();
        let mut clock = FrameClock::new(t0, cap);
        let (mut now, mut total) = (t0, 0.0f64);
        while now.duration_since(t0).as_secs_f64() < secs {
            let dt = clock.tick(now);
            if clock.frames > WARMUP_FRAMES {
                total += f64::from(dt);
            }
            // O frame dura `frame`; o ritmo (se houver) só alonga, nunca encurta.
            let done = now + frame;
            now = done + clock.wait_time(done).unwrap_or_default();
        }
        total
    }

    #[test]
    fn animation_time_equals_wall_time_even_at_thousands_of_fps() {
        // Regressão do clamp(1/500): `mailbox` sem vsync = frames de 0,2 ms. O dt entregue tem que somar
        // ~1 s por segundo de parede (o piso antigo entregava ~10 s).
        let secs = 2.0;
        let uncapped = animated_time(None, Duration::from_micros(200), secs);
        assert!((uncapped - secs).abs() < 0.02, "sem teto: {uncapped}");
        let capped = animated_time(Some(60.0), Duration::from_micros(200), secs);
        assert!((capped - secs).abs() < 0.05, "teto 60: {capped}");
        // O mesmo laço com o piso antigo inflaria o tempo ~10x: prova de que o teste pega o bug.
        let t0 = Instant::now();
        let old: f64 = (0..10_000).map(|i| f64::from((t0 + Duration::from_micros(200 * (i + 1))).duration_since(t0 + Duration::from_micros(200 * i)).as_secs_f32().clamp(1.0 / 500.0, 0.1))).sum();
        assert!(old > 5.0 * secs, "{old}");
    }

    #[test]
    fn pacing_holds_the_cap_and_does_not_accumulate_debt() {
        let t0 = Instant::now();
        let mut c = FrameClock::new(t0, Some(100.0));
        c.tick(t0);
        // Frame de 2 ms com período de 10 ms: faltam 8 ms.
        assert_eq!(c.wait_time(t0 + Duration::from_millis(2)), Some(Duration::from_millis(8)));
        // Frame que estourou o prazo: nenhuma espera (e nenhuma "dívida" para o próximo).
        assert_eq!(c.wait_time(t0 + Duration::from_millis(25)), None);
        assert_eq!(FrameClock::new(t0, None).wait_time(t0), None);
    }

    #[test]
    fn hitches_are_clamped_and_warmup_frames_use_the_nominal_dt() {
        let t0 = Instant::now();
        let mut c = FrameClock::new(t0, None);
        // Carga de 4,7 s antes do primeiro frame + subida de texturas no 2º: nada disso vira dt.
        assert_eq!(c.tick(t0 + Duration::from_millis(4700)), NOMINAL_DT);
        assert_eq!(c.tick(t0 + Duration::from_millis(5200)), NOMINAL_DT);
        let a = c.tick(t0 + Duration::from_millis(5217));
        assert!((a - 0.017).abs() < 1e-4, "{a}");
        // Soluço de 3 s: avança no máximo MAX_DT.
        assert_eq!(c.tick(t0 + Duration::from_millis(8217)), MAX_DT);
        // Depois volta ao normal, sem resto.
        let b = c.tick(t0 + Duration::from_millis(8233));
        assert!((b - 0.016).abs() < 1e-4, "{b}");
    }

    #[test]
    fn cap_defaults_follow_the_present_mode() {
        let cap = |c, env| resolve_cap(c, 144.0, env);
        assert_eq!(cap(PresentChoice::Fifo, None), Some(288.0));
        assert_eq!(cap(PresentChoice::Mailbox, None), Some(144.0));
        assert_eq!(cap(PresentChoice::Immediate, Some("  ")), Some(144.0));
        assert_eq!(cap(PresentChoice::Mailbox, Some("0")), None);
        assert_eq!(cap(PresentChoice::Mailbox, Some("240")), Some(240.0));
        assert_eq!(cap(PresentChoice::Mailbox, Some("1")), Some(10.0));
        assert_eq!(cap(PresentChoice::Mailbox, Some("abc")), Some(144.0));
    }

    #[test]
    fn present_watch_flags_a_fifo_stuck_at_50_ms_but_not_a_normal_vsync() {
        let period = 1000.0 / 60.0;
        // 20 fps: 50 ms no swapchain, 1 ms de CPU (o caso da GTX 970).
        let mut w = PresentWatch::default();
        let mut verdict = None;
        for _ in 0..WATCH_FRAMES {
            verdict = w.observe(49.0, 1.0, period).or(verdict);
        }
        assert!(matches!(verdict, Some(Verdict::Throttled { wait_ms, .. }) if (wait_ms - 49.0).abs() < 0.01), "{verdict:?}");
        // FIFO saudável: espera ~1 vsync.
        let mut w = PresentWatch::default();
        let v = (0..WATCH_FRAMES).filter_map(|_| w.observe(15.5, 1.0, period)).last();
        assert_eq!(v, Some(Verdict::Fine));
        // CPU pesada (o jogo é o gargalo): não culpa o present.
        let mut w = PresentWatch::default();
        let v = (0..WATCH_FRAMES).filter_map(|_| w.observe(40.0, 12.0, period)).last();
        assert_eq!(v, Some(Verdict::Fine));
        // Soluços isolados (menos de 90% dos frames) também não.
        let mut w = PresentWatch::default();
        let v = (0..WATCH_FRAMES).filter_map(|i| w.observe(if i % 5 == 0 { 15.0 } else { 50.0 }, 1.0, period)).last();
        assert_eq!(v, Some(Verdict::Fine));
        // Monitor de 144 Hz: 20 ms já é mais que 1,5 vsync + 8 ms? (6,9 * 1,5 = 10,4; 6,9 + 8 = 14,9): sim.
        let mut w = PresentWatch::default();
        let v = (0..WATCH_FRAMES).filter_map(|_| w.observe(20.0, 1.0, 1000.0 / 144.0)).last();
        assert!(matches!(v, Some(Verdict::Throttled { .. })));
    }

    #[test]
    fn escape_prefers_mailbox_then_immediate() {
        assert_eq!(escape_present(|_| true), Some(PresentChoice::Mailbox));
        assert_eq!(escape_present(|c| c == PresentChoice::Immediate), Some(PresentChoice::Immediate));
        assert_eq!(escape_present(|c| c == PresentChoice::Fifo), None);
    }

    #[test]
    fn set_cap_changes_the_pacing_period() {
        let t0 = Instant::now();
        let mut c = FrameClock::new(t0, Some(120.0));
        c.tick(t0);
        assert!(c.wait_time(t0).is_some_and(|d| (d.as_secs_f64() - 1.0 / 120.0).abs() < 1e-4));
        c.set_cap(Some(60.0));
        assert!(c.wait_time(t0).is_some_and(|d| (d.as_secs_f64() - 1.0 / 60.0).abs() < 1e-4));
        c.set_cap(None);
        assert_eq!(c.wait_time(t0), None);
    }

    #[test]
    fn stage_times_average_and_report_line() {
        let mut s = StageTimes::default();
        for _ in 0..4 {
            s.add(ST_PRESENT, Duration::from_millis(48));
            s.add(ST_LOGIC, Duration::from_millis(1));
            s.end_frame(Duration::from_millis(50));
        }
        assert!((s.avg(ST_PRESENT) - 48.0).abs() < 1e-3);
        let mut total = StageTimes::default();
        total.merge(&s);
        total.merge(&s);
        assert_eq!(total.frames, 8);
        let line = s.line(Mode::Play, PresentChoice::Fifo);
        assert!(line.starts_with("[etapas] Play Fifo 20 fps"), "{line}");
        assert!(line.contains("present 48.00") && line.contains("frame 50.00 ms"), "{line}");
    }

    #[test]
    fn gameplay_runs_in_host_unless_child_is_asked() {
        assert!(!gameplay_in_child(None), "padrão: gameplay no wgpu");
        for v in ["", "  ", "wgpu", "1", "host"] {
            assert!(!gameplay_in_child(Some(v)), "{v:?}");
        }
        for v in ["child", " CHILD ", "macroquad", "Macroquad", "0", "off", "false"] {
            assert!(gameplay_in_child(Some(v)), "{v:?}");
        }
    }

    #[test]
    fn check_assets_reports_missing_and_present() {
        let base = std::env::temp_dir().join(format!("moonlua_assets_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let roots = Roots::from_base(&base);
        let c = check_assets(&roots);
        assert_eq!(c.len(), 3);
        assert!(c.iter().all(|x| !x.ok));
        for d in ["assets/preload/images/charSelect", "assets/preload/images/freeplay", "assets/fonts"] {
            std::fs::create_dir_all(base.join(d)).expect("mkdir");
        }
        std::fs::write(base.join("assets/preload/images/charSelect/a.png"), b"x").expect("write");
        std::fs::write(base.join("assets/preload/images/freeplay/a.png"), b"x").expect("write");
        let c = check_assets(&Roots::from_base(&base));
        assert!(c.iter().filter(|x| x.label.starts_with("images")).all(|x| x.ok), "{c:?}");
        let _ = std::fs::remove_dir_all(&base);
    }
}
