//! MoonLua Launcher — launcher da MoonLua Engine (eframe/egui), binário separado.
//!
//! Lê e salva `launcher.toml` (padrão: na pasta do jogo, achada por `default_config_path`; ou 1º argumento; ou `MOONLUA_LAUNCHER_CONFIG`).
//! Roda a engine via `std::process::Command`, mostrando o comando e stdout/stderr em tempo real
//! (o mesmo texto vai para `moonlua-launcher.log`, ao lado do `launcher.toml`).
//!
//! A página "Instalar" (módulo `installer`) instala o jogo no Linux ou no Windows (ou prepara o outro SO):
//! verifica toolchain e bibliotecas, compila, copia binários e assets, cria atalho e atualiza o `launcher.toml`.
//!
//! Uso (a partir da raiz do projeto):
//!   cargo run --release --manifest-path launcher/Cargo.toml
//! Pacote de release para Windows, sem abrir a janela (módulo `package`):
//!   cargo run --release --manifest-path launcher/Cargo.toml -- --package-windows
//! Assets oficiais numa pasta do jogo, sem abrir a janela (módulo `funkin_assets`):
//!   moonlua-launcher --fetch-assets <pasta> [--repair]

#![forbid(unsafe_code)]

use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Frame, Layout, Margin, RichText, Sense, Stroke, TextStyle, Vec2, pos2, vec2,
};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[macro_use]
mod i18n;
#[allow(dead_code)] // The launcher only uses part of the engine's client.
mod engine_dl;
mod funkin_assets;
mod ready;
mod installer;
mod look;
mod night;
mod package;

use funkin_assets::Fetch;
use i18n::Lang;

use look::{AMBER, DEEP, GREEN, LINE, MOON, MOON_HI, MUTED, NIGHT, RED, TEXT, bold, caption, card, moon_button, muted, pill, quiet_button, small};
use ready::Ready;

use installer::{Lv, Msg, Outcome, Request, StepState, Target};

const LOG_CAP: usize = 4000;
const LOG_FILE: &str = "moonlua-launcher.log";
/// Jogo no macroquad: o modo `macroquad` e o que resta quando não há um alvo com `wgpu-backend`.
const DEFAULT_COMMAND: &str = "cargo run --release";
/// Jogo em winit + wgpu: o que o JOGAR roda. A engine volta sozinha ao
/// macroquad se a janela ou a GPU não abrirem.
const WGPU_COMMAND: &str = "cargo run --release --features wgpu-backend";
/// Comando antigo (exemplo separado), migrado para `WGPU_COMMAND`.
const OLD_WGPU_EXAMPLE: &str = "--example moonlua_wgpu";

// ───────────────────────────── config ─────────────────────────────

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
enum Mode {
    /// wgpu, com a API gráfica escolhida pela engine (padrão).
    #[default]
    Auto,
    /// `WGPU_BACKEND=vulkan`.
    Vulkan,
    /// `WGPU_BACKEND=vulkan,gl`.
    Fallback,
    /// Sem wgpu: OpenGL do macroquad.
    Macroquad,
}

impl Mode {
    const ALL: [Mode; 4] = [Mode::Auto, Mode::Vulkan, Mode::Fallback, Mode::Macroquad];

    fn id(self) -> &'static str {
        match self {
            Mode::Auto => "auto",
            Mode::Vulkan => "vulkan",
            Mode::Fallback => "fallback",
            Mode::Macroquad => "macroquad",
        }
    }
    fn name(self, l: Lang) -> &'static str {
        match self {
            Mode::Auto => ts!(l, "Automatic", "Automático", "Automático"),
            Mode::Vulkan => ts!(l, "Vulkan only", "Só Vulkan", "Solo Vulkan"),
            Mode::Fallback => ts!(l, "Vulkan or OpenGL", "Vulkan ou OpenGL", "Vulkan u OpenGL"),
            Mode::Macroquad => ts!(l, "Compatibility", "Compatibilidade", "Compatibilidad"),
        }
    }
    fn desc(self, l: Lang) -> &'static str {
        match self {
            Mode::Auto => ts!(l, "Tries Vulkan, Metal, DirectX 12 and OpenGL, in that order.", "Tenta Vulkan, Metal, DirectX 12 e OpenGL, nessa ordem.", "Prueba Vulkan, Metal, DirectX 12 y OpenGL, en ese orden."),
            Mode::Vulkan => ts!(l, "Does not try any other graphics API.", "Não tenta nenhuma outra API gráfica.", "No prueba ninguna otra API gráfica."),
            Mode::Fallback => ts!(l, "OpenGL only comes in if Vulkan fails.", "O OpenGL só entra se o Vulkan falhar.", "OpenGL solo entra si Vulkan falla."),
            Mode::Macroquad => ts!(l, "Old macroquad window, for GPUs where the others do not open.", "Janela antiga do macroquad, para GPUs em que as outras não abrem.", "Ventana antigua de macroquad, para GPUs donde las otras no abren."),
        }
    }
    fn uses_wgpu(self) -> bool {
        !matches!(self, Mode::Macroquad)
    }
    fn backend_env(self) -> Option<&'static str> {
        match self {
            Mode::Vulkan => Some("vulkan"),
            Mode::Fallback => Some("vulkan,gl"),
            Mode::Auto | Mode::Macroquad => None,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
enum Present {
    /// Não define `WGPU_PRESENT`: a engine usa mailbox em janela Wayland e fifo no resto.
    #[default]
    Default,
    Fifo,
    Mailbox,
    Immediate,
}

impl Present {
    const ALL: [Present; 4] = [Present::Default, Present::Fifo, Present::Mailbox, Present::Immediate];

    fn label(self, l: Lang) -> &'static str {
        match self {
            Present::Default => ts!(l, "Automatic", "Automático", "Automático"),
            Present::Fifo => "Fifo",
            Present::Mailbox => "Mailbox",
            Present::Immediate => "Immediate",
        }
    }
    fn env(self) -> Option<&'static str> {
        match self {
            Present::Default => None,
            Present::Fifo => Some("fifo"),
            Present::Mailbox => Some("mailbox"),
            Present::Immediate => Some("immediate"),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
struct Config {
    /// UI and installer language: `en` (default), `pt` or `es`.
    language: Lang,
    mode: Mode,
    present: Present,
    /// `MOONLUA_FONT` (vazio = não define).
    font: String,
    /// `MOONLUA_REQUIRE_ASSETS=1`: o alvo wgpu aborta se faltar fonte/imagens do Select (sem fallback).
    require_assets: bool,
    /// Raiz do projeto da engine (onde está o `Cargo.toml` dela). Relativo ao diretório atual.
    project_dir: String,
    /// Comando do JOGAR nos modos auto / vulkan / fallback.
    wgpu_command: String,
    /// Comando do JOGAR no modo macroquad, ou se o comando do wgpu não servir.
    macroquad_command: String,
    /// `MOONLUA_GAME_BIN`: jogo que o runner wgpu inicia (vazio = não define; relativo = dentro de `project_dir`).
    game_bin: String,
    /// Plataforma-alvo do instalador (`None` = a do SO atual).
    install_target: Option<Target>,
    /// Pasta de instalação (vazio = padrão da plataforma).
    install_dir: String,
    install_wgpu: bool,
    install_shortcut: bool,
    /// Copia o pacote `funkin.assets` inteiro para `dependencies/<pack_name>/`.
    install_full_pack: bool,
    /// Baixa o `funkin.assets` oficial para `assets/` se ela estiver incompleta.
    install_fetch_assets: bool,
    /// Copia também o `assets/` do projeto.
    install_project_assets: bool,
    /// Pasta do `funkin.assets` (vazio = detectar).
    pack_src: String,
    pack_name: String,
    last_mode: Option<Mode>,
    last_run_unix: Option<u64>,
    last_result: Option<String>,
    last_install_unix: Option<u64>,
    last_install_result: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            language: Lang::En,
            mode: Mode::Auto,
            present: Present::Default,
            font: String::new(),
            require_assets: false,
            project_dir: ".".to_owned(),
            wgpu_command: WGPU_COMMAND.to_owned(),
            macroquad_command: DEFAULT_COMMAND.to_owned(),
            game_bin: String::new(),
            install_target: None,
            install_dir: String::new(),
            install_wgpu: true,
            install_shortcut: true,
            install_full_pack: false,
            install_fetch_assets: true,
            install_project_assets: false,
            pack_src: String::new(),
            pack_name: "funkin.assets".to_owned(),
            last_mode: None,
            last_run_unix: None,
            last_result: None,
            last_install_unix: None,
            last_install_result: None,
        }
    }
}

impl Config {
    /// Comando que o JOGAR roda.
    fn command(&self) -> &str {
        if self.target_uses_wgpu() { &self.wgpu_command } else { &self.macroquad_command }
    }

    /// O jogo abre em wgpu: modo wgpu **e** alvo compilado com `wgpu-backend`.
    fn target_uses_wgpu(&self) -> bool {
        if !self.mode.uses_wgpu() {
            return false;
        }
        let is_cargo = |cmd: &str| {
            let prog = split_args(cmd).first().and_then(|p| Path::new(p).file_stem().map(|s| s.to_string_lossy().into_owned()));
            prog.map(|p| p.eq_ignore_ascii_case("cargo"))
        };
        match is_cargo(&self.wgpu_command) {
            // Jogo instalado sem o alvo wgpu: o `cargo` do comando padrão não tem projeto para compilar ali.
            Some(true) => self.wgpu_command.contains("wgpu-backend") && is_cargo(&self.macroquad_command) != Some(false),
            // Executável instalado: o instalador já o compilou com o backend.
            Some(false) => true,
            None => false,
        }
    }

    /// Variáveis de ambiente do filho: `Some` define, `None` remove (herdaria do launcher). Com o alvo em wgpu vão as escolhas
    /// de vídeo; sem ele, só `MOONLUA_BACKEND=macroquad`.
    fn env(&self) -> Vec<(&'static str, Option<String>)> {
        let wgpu = self.target_uses_wgpu();
        let text = |s: &str| Some(s.trim().to_owned()).filter(|s| wgpu && !s.is_empty());
        let flag = |on: bool| (wgpu && on).then(|| "1".to_owned());
        vec![
            ("CARGO_TERM_COLOR", Some("never".to_owned())),
            ("WGPU_BACKEND", self.mode.backend_env().and_then(text)),
            ("WGPU_PRESENT", self.present.env().and_then(text)),
            ("MOONLUA_FONT", text(&self.font)),
            ("MOONLUA_REQUIRE_ASSETS", flag(self.require_assets)),
            ("MOONLUA_GAME_BIN", text(&self.game_bin)),
            ("MOONLUA_SELECT", None),
            ("MOONLUA_BACKEND", (!wgpu).then(|| "macroquad".to_owned())),
        ]
    }

    /// Migra comandos de versões anteriores; devolve se mudou algo:
    /// * benchmark `select_wgpu` -> alvo wgpu (modos wgpu) / jogo padrão (macroquad);
    /// * `cargo run --release` nos modos wgpu (padrão da versão anterior) e `--example moonlua_wgpu` ->
    ///   `cargo run --release --features wgpu-backend` (backend no binário principal).
    fn migrate(&mut self) -> bool {
        let mut changed = false;
        let old = |c: &str| c.contains("--example select_wgpu") && !c.contains("&&");
        let old_example = |c: &str| c.contains(OLD_WGPU_EXAMPLE) && c.contains("wgpu-backend") && !c.contains("&&");
        if old(&self.wgpu_command) || old_example(&self.wgpu_command) || self.wgpu_command.trim() == DEFAULT_COMMAND {
            self.wgpu_command = WGPU_COMMAND.to_owned();
            changed = true;
        }
        if old(&self.macroquad_command) {
            self.macroquad_command = DEFAULT_COMMAND.to_owned();
            changed = true;
        }
        changed
    }

    /// Texto exibido no log/preview: `VAR=valor ... comando` do JOGAR.
    fn command_line(&self) -> String {
        let mut s = String::new();
        for (k, v) in self.env() {
            if k == "CARGO_TERM_COLOR" {
                continue;
            }
            if let Some(v) = v {
                s.push_str(&format!("{k}={v} "));
            }
        }
        s.push_str(self.command().trim());
        s
    }
}

/// Programa de um comando: se existir dentro de `dir` (também com `.exe`), devolve o caminho completo.
/// Sem isso, um `moonlua_wgpu` instalado em `project_dir` não seria achado (o PATH não inclui a pasta).
fn resolve_program(dir: &Path, prog: &str) -> String {
    for cand in [prog.to_owned(), format!("{prog}.exe")] {
        let p = dir.join(&cand);
        if p.is_file() {
            return p.display().to_string();
        }
    }
    prog.to_owned()
}

/// Aspas para `split_args` (que não tem escapes).
fn quote_path(p: &Path) -> String {
    format!("\"{}\"", p.display())
}

fn load_config(path: &Path) -> (Config, Option<String>) {
    match std::fs::read_to_string(path) {
        Ok(text) => match toml::from_str::<Config>(&text) {
            Ok(c) => (c, None),
            Err(e) => (Config::default(), Some(tr!(Lang::En, "{} is invalid ({e}); using defaults.", "{} inválido ({e}); usando padrões.", "{} no es válido ({e}); usando valores predeterminados.", path.display()))),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Config::default(), None),
        Err(e) => (Config::default(), Some(tr!(Lang::En, "could not read {}: {e}", "não consegui ler {}: {e}", "no pude leer {}: {e}", path.display()))),
    }
}

/// O `launcher.toml` da pasta do jogo, de onde quer que o launcher seja aberto: a pasta atual, a do executável ou uma acima
/// delas (`launcher/` e `launcher/target/release/` ficam dentro do projeto). Sem jogo por perto, a pasta atual.
fn default_config_path(cwd: &Path, exe_dir: Option<&Path>, host: Target) -> PathBuf {
    let here = cwd.join("launcher.toml");
    // Um `launcher.toml` daqui que aponta para o jogo noutra pasta continua valendo.
    if here.is_file() && installer::is_game_dir(&cwd.join(load_config(&here).0.project_dir.trim()), host) {
        return here;
    }
    let above = |d: &Path| d.ancestors().skip(1).map(Path::to_path_buf).collect::<Vec<_>>();
    let mut dirs = vec![cwd.to_path_buf()];
    dirs.extend(exe_dir.map(Path::to_path_buf));
    dirs.extend(above(cwd));
    dirs.extend(exe_dir.map(above).unwrap_or_default());
    dirs.into_iter().find(|d| installer::is_game_dir(d, host)).map_or(here, |d| d.join("launcher.toml"))
}

fn save_config(path: &Path, cfg: &Config) -> Result<(), String> {
    let text = toml::to_string_pretty(cfg).map_err(|e| tr!(cfg.language, "serialize: {e}", "serializar: {e}", "serializar: {e}"))?;
    let head = ts!(cfg.language, "# MoonLua Launcher: generated by the launcher. mode = auto | vulkan | fallback opens the game in wgpu (wgpu_command); macroquad uses macroquad_command.", "# MoonLua Launcher: gerado pelo launcher. mode = auto | vulkan | fallback abre o jogo em wgpu (wgpu_command); macroquad usa macroquad_command.", "# MoonLua Launcher: generado por el launcher. mode = auto | vulkan | fallback abre el juego en wgpu (wgpu_command); macroquad usa macroquad_command.");
    let body = format!("{head}\n{text}");
    std::fs::write(path, body).map_err(|e| tr!(cfg.language, "write {}: {e}", "gravar {}: {e}", "escribir {}: {e}", path.display()))
}

/// Divide uma linha de comando respeitando aspas duplas (sem escapes).
fn split_args(s: &str) -> Vec<String> {
    let (mut out, mut cur, mut quoted, mut any) = (Vec::new(), String::new(), false, false);
    for ch in s.chars() {
        match ch {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if any || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            c => cur.push(c),
        }
    }
    if any || !cur.is_empty() {
        out.push(cur);
    }
    out
}

// ───────────────────────────── detecção de GPU ─────────────────────────────

#[derive(Default, Clone, Debug)]
struct Probe {
    done: bool,
    vulkan: Vec<String>,
    vulkan_tool: bool,
    pci: Vec<String>,
    gl_renderer: Option<String>,
}

fn run_capture(cmd: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(cmd).args(args).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn probe_gpu() -> Probe {
    let mut p = Probe::default();
    if let Some(t) = run_capture("vulkaninfo", &["--summary"]) {
        p.vulkan_tool = true;
        for l in t.lines() {
            if let Some((k, v)) = l.split_once('=') {
                if k.trim() == "deviceName" {
                    p.vulkan.push(v.trim().to_owned());
                }
            }
        }
    }
    if let Some(t) = run_capture("lspci", &["-mm"]) {
        for l in t.lines() {
            let f: Vec<&str> = l.split('"').collect();
            if f.len() > 5 {
                let class = f[1];
                if class.contains("VGA") || class.contains("3D") || class.contains("Display") {
                    p.pci.push(format!("{} {}", f[3].trim(), f[5].trim()));
                }
            }
        }
    }
    if let Some(t) = run_capture("glxinfo", &["-B"]) {
        p.gl_renderer = t
            .lines()
            .find_map(|l| l.strip_prefix("OpenGL renderer string:"))
            .map(|s| s.trim().to_owned());
    }
    p.done = true;
    p
}

// ───────────────────────────── assets do Select ─────────────────────────────

#[derive(Clone, Debug, PartialEq)]
struct AssetItem {
    label: String,
    ok: bool,
    detail: String,
}

/// `mods/*/`, `dependencies/*/` (ordem alfabética inversa: o último nome vence) e `assets/`,
/// cada uma expandida com `preload/` e `shared/` (mesma ordem do `Roots` da engine).
fn asset_roots(project: &Path) -> Vec<PathBuf> {
    let subdirs = |dir: PathBuf| -> Vec<PathBuf> {
        let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
        let mut v: Vec<PathBuf> = rd
            .flatten()
            .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        v.sort();
        v.reverse();
        v
    };
    let mut bases = subdirs(project.join("mods"));
    bases.extend(subdirs(project.join("dependencies")));
    bases.push(project.join("assets"));
    bases
        .into_iter()
        .flat_map(|b| {
            let mut v = vec![b.clone()];
            v.extend(["preload", "shared"].iter().map(|l| b.join(l)).filter(|p| p.is_dir()));
            v
        })
        .collect()
}

fn dir_has_files(p: &Path) -> bool {
    std::fs::read_dir(p).is_ok_and(|mut rd| rd.next().is_some())
}

/// Mesma regra do `examples/moonlua_wgpu.rs`: fonte `vcr` e `images/{charSelect,freeplay}`.
fn check_assets(project: &Path, font_env: &str, l: Lang) -> Vec<AssetItem> {
    if !project.is_dir() {
        return vec![AssetItem { label: ts!(l, "project", "projeto", "proyecto").to_owned(), ok: false, detail: tr!(l, "folder not found: {}", "pasta não encontrada: {}", "carpeta no encontrada: {}", project.display()) }];
    }
    let roots = asset_roots(project);
    let show = |p: &Path| p.strip_prefix(project).unwrap_or(p).display().to_string();
    let mut v = Vec::new();

    let font_env = font_env.trim();
    let font = if !font_env.is_empty() && Path::new(font_env).is_file() {
        Some(format!("MOONLUA_FONT={font_env}"))
    } else {
        roots.iter().find_map(|root| {
            let mut hits: Vec<PathBuf> = std::fs::read_dir(root.join("fonts"))
                .ok()?
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_file())
                .filter(|p| {
                    let n = p.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
                    n.starts_with("vcr") && (n.ends_with(".ttf") || n.ends_with(".otf"))
                })
                .collect();
            hits.sort();
            hits.first().map(|p| show(p))
        })
    };
    v.push(match font {
        Some(d) => AssetItem { label: "fonts/vcr.ttf".to_owned(), ok: true, detail: d },
        None => AssetItem {
            label: "fonts/vcr.ttf".to_owned(),
            ok: false,
            detail: ts!(l, "missing: built-in font (copy to assets/fonts/ or dependencies/<name>/fonts/, or set MOONLUA_FONT)", "ausente: fonte embutida (copie para assets/fonts/ ou dependencies/<nome>/fonts/, ou defina MOONLUA_FONT)", "ausente: fuente integrada (copia a assets/fonts/ o dependencies/<nombre>/fonts/, o define MOONLUA_FONT)").to_owned(),
        },
    });
    for dir in ["images/charSelect", "images/freeplay"] {
        v.push(match roots.iter().map(|r| r.join(dir)).find(|p| dir_has_files(p)) {
            Some(p) => AssetItem { label: dir.to_owned(), ok: true, detail: show(&p) },
            None => AssetItem {
                label: dir.to_owned(),
                ok: false,
                detail: tr!(l, "missing/empty: placeholder textures (copy to assets/preload/{dir}/ or dependencies/<name>/{dir}/)", "ausente/vazia: texturas placeholder (copie para assets/preload/{dir}/ ou dependencies/<nome>/{dir}/)", "ausente/vacía: texturas provisionales (copia a assets/preload/{dir}/ o dependencies/<nombre>/{dir}/)"),
            },
        });
    }
    v
}

// ───────────────────────────── processo / log ─────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Cmd,
    Out,
    Warn,
    Err,
    Sys,
}

enum Ev {
    Line(Kind, String),
    Exit(String),
    Probe(Probe),
    Step(usize, StepState),
    Detail(String),
    InstallDone(Outcome),
}

fn classify(line: &str) -> Kind {
    let l = line.to_lowercase();
    if l.starts_with("error") || l.contains("panicked") || l.contains("nenhum backend funcionou") || l.contains("create_surface") {
        Kind::Err
    } else if l.starts_with("warning") || l.contains("[wgpu]") || l.contains("falhou") || l.contains("aviso") {
        Kind::Warn
    } else {
        Kind::Out
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn ago(unix: u64, l: Lang) -> String {
    let d = now_unix().saturating_sub(unix);
    match d {
        0..=59 => ts!(l, "just now", "agora há pouco", "hace un momento").to_owned(),
        60..=3599 => tr!(l, "{} min ago", "há {} min", "hace {} min", d / 60),
        3600..=86399 => tr!(l, "{} h ago", "há {} h", "hace {} h", d / 3600),
        _ => tr!(l, "{} d ago", "há {} d", "hace {} d", d / 86400),
    }
}

fn pipe_reader<R: std::io::Read + Send + 'static>(r: R, tx: Sender<Ev>, ctx: egui::Context) {
    thread::spawn(move || {
        for line in BufReader::new(r).lines() {
            let Ok(line) = line else { break };
            if tx.send(Ev::Line(classify(&line), line)).is_err() {
                break;
            }
            ctx.request_repaint();
        }
    });
}

#[cfg(unix)]
fn signal_group(pid: u32, sig: &str) {
    // O filho é líder de grupo (`process_group(0)`): `kill -SIG -pid` pega cargo + engine.
    let _ = Command::new("kill").args([&format!("-{sig}"), "--", &format!("-{pid}")]).status();
}

#[cfg(windows)]
fn signal_group(pid: u32, sig: &str) {
    // `/T` encerra a árvore (cargo + engine); `/F` só no segundo clique (KILL).
    let mut args = vec!["/PID".to_owned(), pid.to_string(), "/T".to_owned()];
    if sig == "KILL" {
        args.push("/F".to_owned());
    }
    let _ = Command::new("taskkill").args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
}

#[cfg(not(any(unix, windows)))]
fn signal_group(_pid: u32, _sig: &str) {}

/// Comando que abre um arquivo com o programa padrão do SO.
fn opener(path: &Path) -> Command {
    #[cfg(windows)]
    {
        let mut c = Command::new("cmd");
        c.args(["/C", "start", ""]).arg(path);
        c
    }
    #[cfg(not(windows))]
    {
        let mut c = Command::new("xdg-open");
        c.arg(path);
        c
    }
}

impl Kind {
    fn color(self) -> Color32 {
        match self {
            Kind::Cmd => MOON_HI,
            Kind::Out => TEXT,
            Kind::Warn => AMBER,
            Kind::Err => RED,
            Kind::Sys => MOON,
        }
    }
}

#[derive(Clone, Default)]
struct Runtime {
    backend: String,
    adapter: String,
    /// Modo de apresentação que valeu (`Mailbox`, `Fifo`, `vsync`…).
    present: String,
}

#[derive(PartialEq, Clone, Copy)]
enum Page {
    Home,
    Install,
    Options,
}

#[derive(Clone, Copy, PartialEq)]
enum Level {
    Ok,
    Info,
    Warn,
    Bad,
}

impl Level {
    fn color(self) -> Color32 {
        match self {
            Level::Ok => GREEN,
            Level::Info => MOON_HI,
            Level::Warn => AMBER,
            Level::Bad => RED,
        }
    }
}

struct App {
    assets: Vec<AssetItem>,
    cfg: Config,
    saved: Config,
    cfg_path: PathBuf,
    notice: Option<(Level, String)>,
    page: Page,
    probe: Probe,
    tx: Sender<Ev>,
    rx: Receiver<Ev>,
    log: VecDeque<(Kind, String)>,
    log_file: Option<File>,
    child: Option<Arc<Mutex<Child>>>,
    child_pid: u32,
    stop_requested: bool,
    runtime: Option<Runtime>,
    surface_error: Option<String>,
    run_mode: Option<Mode>,
    inst_steps: Vec<StepState>,
    inst_detail: String,
    inst_cancel: Option<Arc<AtomicBool>>,
    inst_confirm: bool,
    /// Confirmação explícita (só vale para a próxima instalação) para instalar dentro da pasta do projeto.
    inst_allow_inside: bool,
    inst_last: Option<Outcome>,
    icon: Option<(egui::TextureHandle, Vec2)>,
    /// O console aparece inteiro; recolhido, o rodapé mostra só a última linha.
    console_open: bool,
    /// O jogo em `ready_dir` está pronto para abrir. Conferido ao abrir, ao trocar de pasta e depois de instalar.
    ready: Ready,
    ready_dir: PathBuf,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, cfg_path: PathBuf) -> Self {
        look::install(&cc.egui_ctx);
        let (tx, rx) = mpsc::channel();
        let (mut cfg, err) = load_config(&cfg_path);
        let migrated = cfg.migrate();
        {
            let (tx, ctx) = (tx.clone(), cc.egui_ctx.clone());
            thread::spawn(move || {
                let _ = tx.send(Ev::Probe(probe_gpu()));
                ctx.request_repaint();
            });
        }
        let assets = {
            let p = PathBuf::from(cfg.project_dir.trim());
            let base = cfg_path.parent().filter(|b| !b.as_os_str().is_empty()).map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."));
            check_assets(&if p.is_absolute() { p } else { base.join(p) }, &cfg.font, cfg.language)
        };
        let lang0 = cfg.language;
        let mut app = Self {
            assets,
            ready: Ready::default(),
            ready_dir: PathBuf::new(),
            saved: cfg.clone(),
            cfg,
            cfg_path,
            notice: err.map(|e| (Level::Warn, e)).or_else(|| {
                migrated.then(|| {
                    (Level::Info, ts!(lang0, "The game command was updated to the current one. Save to keep it.", "O comando do jogo foi atualizado para o atual. Salve para manter.", "El comando del juego se actualizó al actual. Guarda para conservarlo.").to_owned())
                })
            }),
            page: Page::Home,
            probe: Probe::default(),
            tx,
            rx,
            log: VecDeque::new(),
            log_file: None,
            child: None,
            child_pid: 0,
            stop_requested: false,
            runtime: None,
            surface_error: None,
            run_mode: None,
            inst_steps: vec![StepState::Pending; installer::STEP_COUNT],
            inst_detail: String::new(),
            inst_cancel: None,
            inst_confirm: false,
            inst_allow_inside: false,
            inst_last: None,
            console_open: false,
            icon: load_tex(&cc.egui_ctx, "moonlua-icon", installer::ICON_PNG),
        };
        app.refresh_assets();
        app
    }

    fn refresh_assets(&mut self) {
        let game = self.project_path();
        self.assets = check_assets(&game, &self.cfg.font, self.cfg.language);
        self.ready = Ready::check(&game, Target::host());
        self.ready_dir = game;
    }

    fn running(&self) -> bool {
        self.child.is_some()
    }

    fn base_dir(&self) -> PathBuf {
        self.cfg_path.parent().filter(|p| !p.as_os_str().is_empty()).map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."))
    }

    fn log_path(&self) -> PathBuf {
        self.base_dir().join(LOG_FILE)
    }

    fn project_path(&self) -> PathBuf {
        let p = PathBuf::from(self.cfg.project_dir.trim());
        if p.is_absolute() { p } else { self.base_dir().join(p) }
    }

    fn push_log(&mut self, kind: Kind, text: String) {
        if let Some(f) = self.log_file.as_mut() {
            let _ = writeln!(f, "{text}");
        }
        if kind != Kind::Cmd && kind != Kind::Sys {
            self.inspect_line(&text);
        }
        if self.log.len() >= LOG_CAP {
            self.log.pop_front();
        }
        self.log.push_back((kind, text));
    }

    /// Extrai do log o vídeo que valeu e os erros de superfície.
    fn inspect_line(&mut self, text: &str) {
        if let Some(rest) = text.split("[wgpu] backend escolhido:").nth(1) {
            let mut it = rest.split(" | ").map(str::trim);
            let backend = it.next().unwrap_or_default().to_owned();
            // `NVIDIA GeForce GTX 970 (Vulkan, DiscreteGpu)`: o último parêntese repete o backend.
            let adapter = it.next().map(|a| a.rsplit_once(" (").map_or(a, |(name, _)| name)).unwrap_or_default().to_owned();
            self.runtime = Some(Runtime { backend, adapter, present: String::new() });
            // Uma das tentativas pode ter falhado antes, mas a janela abriu.
            self.surface_error = None;
        }
        if text.contains("[tela] backend:") {
            let rt = self.runtime.get_or_insert_default();
            if text.contains("backend: macroquad") {
                *rt = Runtime { backend: "OpenGL (macroquad)".to_owned(), ..Runtime::default() };
            }
            if let Some(present) = text.split("apresentação:").nth(1) {
                rt.present = present.split('(').next().unwrap_or_default().trim().to_owned();
            }
            return;
        }
        let l = text.to_lowercase();
        let surface_problem = l.contains("nenhum backend funcionou")
            || l.contains("create_surface")
            || (l.contains("surface") && (l.contains("incompat") || l.contains("not supported") || l.contains("unsupported")))
            || l.contains("não suporta a superfície");
        if surface_problem && self.surface_error.is_none() {
            self.surface_error = Some(text.trim().to_owned());
        }
    }

    fn drain_events(&mut self, ctx: &egui::Context) {
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                Ev::Line(k, t) => self.push_log(k, t),
                Ev::Probe(p) => self.probe = p,
                Ev::Step(i, s) => {
                    if let Some(slot) = self.inst_steps.get_mut(i) {
                        *slot = s;
                    }
                }
                Ev::Detail(d) => self.inst_detail = d,
                Ev::InstallDone(o) => {
                    self.inst_cancel = None;
                    self.finish_install(o);
                    ctx.request_repaint();
                }
                Ev::Exit(result) => {
                    // Terminou mal sem ninguém pedir: o motivo está no console.
                    if !exited_well(&result) && !self.stop_requested {
                        self.console_open = true;
                    }
                    self.push_log(Kind::Sys, tr!(self.cfg.language, "── process finished: {result}", "── processo terminou: {result}", "── el proceso terminó: {result}"));
                    self.child = None;
                    self.stop_requested = false;
                    self.saved.last_result = Some(result.clone());
                    self.cfg.last_result = Some(result);
                    self.persist_last();
                    ctx.request_repaint();
                }
            }
        }
    }

    /// Grava só os campos `last_*` (não confirma edições ainda não salvas pelo usuário).
    fn persist_last(&mut self) {
        let mut s = self.saved.clone();
        s.last_mode = self.cfg.last_mode;
        s.last_run_unix = self.cfg.last_run_unix;
        s.last_result = self.cfg.last_result.clone();
        s.last_install_unix = self.cfg.last_install_unix;
        s.last_install_result = self.cfg.last_install_result.clone();
        if let Err(e) = save_config(&self.cfg_path, &s) {
            self.notice = Some((Level::Warn, e));
        }
        self.saved = s;
    }

    fn save(&mut self) {
        match save_config(&self.cfg_path, &self.cfg) {
            Ok(()) => {
                self.saved = self.cfg.clone();
                self.notice = Some((Level::Ok, tr!(self.cfg.language, "Config saved to {}", "Config salva em {}", "Config guardada en {}", self.cfg_path.display())));
            }
            Err(e) => self.notice = Some((Level::Bad, e)),
        }
    }

    fn open_logs(&mut self) {
        let path = self.log_path();
        if !path.exists() {
            if let Err(e) = std::fs::write(&path, "") {
                self.notice = Some((Level::Bad, tr!(self.cfg.language, "could not create {}: {e}", "não consegui criar {}: {e}", "no pude crear {}: {e}", path.display())));
                return;
            }
        }
        match opener(&path).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
            Ok(mut c) => {
                thread::spawn(move || {
                    let _ = c.wait();
                });
                self.notice = Some((Level::Info, tr!(self.cfg.language, "Opening {}", "Abrindo {}", "Abriendo {}", path.display())));
            }
            Err(e) => self.notice = Some((Level::Warn, tr!(self.cfg.language, "could not open the file ({e}). Log at: {}", "não consegui abrir o arquivo ({e}). Log em: {}", "no pude abrir el archivo ({e}). Log en: {}", path.display()))),
        }
    }

    fn play(&mut self, ctx: &egui::Context) {
        if self.running() {
            return;
        }
        if self.installing() {
            self.notice = Some((Level::Warn, ts!(self.cfg.language, "Installation in progress: wait for it to finish (or cancel) before playing.", "Instalação em andamento: espere terminar (ou cancele) antes de jogar.", "Instalación en curso: espera a que termine (o cancela) antes de jugar.").to_owned()));
            return;
        }
        self.refresh_assets();
        if !self.ready.can_play() {
            let l = self.cfg.language;
            self.notice = Some((Level::Warn, self.ready.explain(l)));
            return;
        }
        let dir = self.project_path();
        let line = self.cfg.command_line();
        let args = split_args(self.cfg.command());
        let run_mode = if self.cfg.target_uses_wgpu() { self.cfg.mode } else { Mode::Macroquad };
        self.log.clear();
        self.runtime = None;
        self.surface_error = None;
        self.log_file = File::create(self.log_path()).ok();
        self.run_mode = Some(run_mode);
        self.push_log(Kind::Cmd, format!("$ cd {}", dir.display()));
        self.push_log(Kind::Cmd, format!("$ {line}"));

        let Some((prog, rest)) = args.split_first() else {
            self.push_log(Kind::Err, ts!(self.cfg.language, "empty command (see Options).", "comando vazio (veja Opções).", "comando vacío (mira Opciones).").to_owned());
            return;
        };
        let mut cmd = Command::new(resolve_program(&dir, prog));
        cmd.args(rest).current_dir(&dir).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        #[cfg(unix)]
        cmd.process_group(0);
        for (k, v) in self.cfg.env() {
            match v {
                Some(v) => {
                    let v = if k == "MOONLUA_GAME_BIN" { resolve_program(&dir, &v) } else { v };
                    cmd.env(k, v);
                }
                None => {
                    cmd.env_remove(k);
                }
            }
        }
        match cmd.spawn() {
            Ok(mut child) => {
                self.child_pid = child.id();
                if let Some(o) = child.stdout.take() {
                    pipe_reader(o, self.tx.clone(), ctx.clone());
                }
                if let Some(e) = child.stderr.take() {
                    pipe_reader(e, self.tx.clone(), ctx.clone());
                }
                let shared = Arc::new(Mutex::new(child));
                self.child = Some(Arc::clone(&shared));
                self.stop_requested = false;
                let (tx, ctx2) = (self.tx.clone(), ctx.clone());
                thread::spawn(move || {
                    loop {
                        let res = match lock(&shared).try_wait() {
                            Ok(Some(st)) => Some(st.to_string()),
                            Ok(None) => None,
                            Err(e) => Some(tr!(Lang::En, "error while waiting: {e}", "erro ao aguardar: {e}", "error al esperar: {e}")),
                        };
                        if let Some(r) = res {
                            let _ = tx.send(Ev::Exit(r));
                            ctx2.request_repaint();
                            break;
                        }
                        thread::sleep(Duration::from_millis(150));
                    }
                });
                self.cfg.last_mode = Some(run_mode);
                self.cfg.last_run_unix = Some(now_unix());
                self.cfg.last_result = Some("running".to_owned());
                self.persist_last();
            }
            Err(e) => {
                self.push_log(Kind::Err, tr!(self.cfg.language, "failed to start `{prog}`: {e}", "falha ao iniciar `{prog}`: {e}", "no se pudo iniciar `{prog}`: {e}"));
                self.notice = Some((Level::Bad, tr!(self.cfg.language, "Could not start the command: {e}", "Não consegui iniciar o comando: {e}", "No pude iniciar el comando: {e}")));
            }
        }
    }

    fn stop(&mut self) {
        if !self.running() {
            return;
        }
        if self.stop_requested {
            self.push_log(Kind::Sys, ts!(self.cfg.language, "── forcing shutdown (SIGKILL)", "── forçando encerramento (SIGKILL)", "── forzando el cierre (SIGKILL)").to_owned());
            signal_group(self.child_pid, "KILL");
        } else {
            self.stop_requested = true;
            self.push_log(Kind::Sys, ts!(self.cfg.language, "── asking to stop (SIGTERM); click again to force", "── pedindo encerramento (SIGTERM); clique de novo para forçar", "── pidiendo el cierre (SIGTERM); haz clic de nuevo para forzar").to_owned());
            signal_group(self.child_pid, "TERM");
        }
    }


    // ───────────── instalador ─────────────

    /// Switches the UI language right away and stores only that choice in launcher.toml
    /// (other unsaved edits stay unsaved).
    fn set_language(&mut self, lg: Lang) {
        if self.cfg.language == lg {
            return;
        }
        self.cfg.language = lg;
        let mut s = self.saved.clone();
        s.language = lg;
        match save_config(&self.cfg_path, &s) {
            Ok(()) => self.saved = s,
            Err(e) => self.notice = Some((Level::Warn, e)),
        }
        self.refresh_assets();
    }

    fn installing(&self) -> bool {
        self.inst_cancel.is_some()
    }

    fn user_path(&self, s: &str) -> PathBuf {
        let p = installer::expand_user_path(s);
        if p.is_absolute() { p } else { self.base_dir().join(p) }
    }

    /// De onde instalar: o código-fonte ou uma release já compilada (`true`).
    fn install_source(&self) -> (PathBuf, bool) {
        let exe_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf));
        installer::install_source(self.project_path(), exe_dir.as_deref(), Target::host())
    }

    fn install_request(&self, check_only: bool) -> Request {
        let host = Target::host();
        let (project, prebuilt) = self.install_source();
        let target = self.cfg.install_target.unwrap_or(host);
        let install_dir = if self.cfg.install_dir.trim().is_empty() {
            installer::default_install_dir(target, host, &self.base_dir())
        } else {
            self.user_path(&self.cfg.install_dir)
        };
        let pack = self.cfg.pack_src.trim();
        let name = self.cfg.pack_name.trim();
        Request {
            target,
            host,
            lang: self.cfg.language,
            project,
            install_dir,
            pack_src: (!pack.is_empty()).then(|| self.user_path(pack)),
            pack_name: if name.is_empty() { "funkin.assets".to_owned() } else { name.to_owned() },
            full_pack: self.cfg.install_full_pack,
            // Os assets que já estiverem na release fazem parte do jogo.
            project_assets: self.cfg.install_project_assets || prebuilt,
            build_wgpu: self.cfg.install_wgpu,
            shortcut: self.cfg.install_shortcut,
            allow_in_project: self.inst_allow_inside,
            check_only,
            font_env: self.cfg.font.clone(),
            package: false,
            fetch: if self.cfg.install_fetch_assets { Fetch::Missing } else { Fetch::Off },
            assets_only: false,
            reuse_assets: None,
            prebuilt,
        }
    }

    fn start_install(&mut self, check_only: bool, ctx: &egui::Context) {
        if self.running() || self.installing() {
            return;
        }
        let req = self.install_request(check_only);
        self.start_request(req, ctx);
    }

    /// Repara ou atualiza só os assets: na pasta do jogo (release pronto) ou, a partir do código-fonte, na de instalação.
    fn repair_assets(&mut self, ctx: &egui::Context) {
        if self.running() || self.installing() {
            return;
        }
        let mut req = self.install_request(false);
        // A pasta que o JOGAR usa, que depois de instalar é a de instalação.
        let game = self.project_path();
        if !installer::has_source(&game) {
            req.install_dir = game;
        }
        req.fetch = Fetch::Repair;
        req.assets_only = true;
        req.project_assets = false;
        self.start_request(req, ctx);
    }

    fn start_request(&mut self, req: Request, ctx: &egui::Context) {
        self.console_open = true;
        // Acrescenta ao moonlua-launcher.log (o jogo, ao iniciar, recria o arquivo).
        self.log_file = OpenOptions::new().create(true).append(true).open(self.log_path()).ok();
        self.inst_steps = vec![StepState::Pending; installer::STEP_COUNT];
        self.inst_detail.clear();
        self.inst_last = None;
        self.surface_error = None;
        let cancel = Arc::new(AtomicBool::new(false));
        self.inst_cancel = Some(Arc::clone(&cancel));
        let (tx, ctx_a) = (self.tx.clone(), ctx.clone());
        let sink: installer::Sink = Arc::new(move |m| {
            let ev = match m {
                Msg::Log(lv, t) => Ev::Line(kind_of(lv), t),
                Msg::Step(i, s) => Ev::Step(i, s),
                Msg::Detail(d) => Ev::Detail(d),
            };
            let _ = tx.send(ev);
            ctx_a.request_repaint();
        });
        let (tx2, ctx_b) = (self.tx.clone(), ctx.clone());
        thread::spawn(move || {
            let outcome = installer::run(req, sink, cancel);
            let _ = tx2.send(Ev::InstallDone(outcome));
            ctx_b.request_repaint();
        });
    }

    fn cancel_install(&mut self) {
        if let Some(c) = &self.inst_cancel {
            c.store(true, Ordering::Relaxed);
            self.push_log(Kind::Sys, ts!(self.cfg.language, "── cancel requested: stopping the running command", "── cancelamento pedido: encerrando o comando em andamento", "── cancelación pedida: deteniendo el comando en curso").to_owned());
        }
    }

    /// O launcher copiado de uma release ganha um `launcher.toml` próprio, com caminhos relativos. Um que já exista fica.
    fn write_installed_config(&mut self, o: &Outcome) {
        let path = o.install_dir.join("launcher.toml");
        if path.exists() || !o.install_dir.join(Target::host().exe(installer::LAUNCHER_BIN)).is_file() {
            return;
        }
        let cfg = Config { language: self.cfg.language, ..other_target_config(o) };
        if let Err(e) = save_config(&path, &cfg) {
            self.push_log(Kind::Warn, e);
        }
    }

    /// Aplica o resultado: atualiza o `launcher.toml` (com backup `.bak`) no SO atual, ou grava
    /// `<destino>/launcher.toml` quando o alvo é o outro SO.
    fn finish_install(&mut self, o: Outcome) {
        self.inst_allow_inside = false;
        self.cfg.last_install_unix = Some(now_unix());
        self.cfg.last_install_result = Some(o.summary.clone());
        let level = if !o.ok { Level::Bad } else if o.wgpu_fallback || o.assets_fallback { Level::Warn } else { Level::Ok };
        let mut msg = o.summary.clone();
        if o.ok && !o.check_only && !o.assets_only {
            if o.target == Some(Target::host()) {
                self.write_installed_config(&o);
                let notes = apply_outcome(&mut self.cfg, &o);
                let bak = PathBuf::from(format!("{}.bak", self.cfg_path.display()));
                if self.cfg_path.is_file() {
                    if let Err(e) = std::fs::copy(&self.cfg_path, &bak) {
                        self.push_log(Kind::Warn, tr!(self.cfg.language, "launcher.toml backup failed: {e}", "backup do launcher.toml falhou: {e}", "la copia de launcher.toml falló: {e}"));
                    }
                }
                self.save();
                for n in &notes {
                    self.push_log(Kind::Sys, format!("── launcher.toml: {n}"));
                }
                msg = tr!(self.cfg.language, "{msg} launcher.toml updated (previous copy in launcher.toml.bak).", "{msg} launcher.toml atualizado (cópia anterior em launcher.toml.bak).", "{msg} launcher.toml actualizado (copia anterior en launcher.toml.bak).");
            } else {
                let cfg = other_target_config(&o);
                let path = o.install_dir.join("launcher.toml");
                match save_config(&path, &cfg) {
                    Ok(()) => {
                        self.push_log(Kind::Sys, tr!(self.cfg.language, "── launcher.toml for the other OS written to {}", "── launcher.toml do outro SO gravado em {}", "── launcher.toml del otro SO escrito en {}", path.display()));
                        msg = tr!(self.cfg.language, "{msg} Config for the other OS at {}.", "{msg} Config para o outro SO em {}.", "{msg} Config para el otro SO en {}.", path.display());
                        self.persist_last();
                    }
                    Err(e) => self.push_log(Kind::Err, e),
                }
            }
        } else {
            self.persist_last();
        }
        self.refresh_assets();
        self.notice = Some((level, msg));
        self.inst_last = Some(o);
    }

    fn confirm_window(&mut self, ctx: &egui::Context) {
        if !self.inst_confirm {
            return;
        }
        let l = self.cfg.language;
        let req = self.install_request(false);
        let (p, d) = (req.project.canonicalize().unwrap_or_else(|_| req.project.clone()), req.install_dir.canonicalize().unwrap_or_else(|_| req.install_dir.clone()));
        let inside = !req.prebuilt && (d.starts_with(&p) || p.starts_with(&d));
        let mut allow = self.inst_allow_inside;
        let (mut go, mut cancel) = (false, false);
        egui::Window::new(ts!(l, "Confirm installation", "Confirmar instalação", "Confirmar instalación"))
            .title_bar(false)
            .resizable(false)
            .frame(Frame::window(&ctx.style()).inner_margin(Margin::same(24)))
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_max_width(560.0);
                look::title(ui, ts!(l, "Confirm installation", "Confirmar instalação", "Confirmar instalación"));
                ui.add_space(4.0);
                ui.label(RichText::new(tr!(l, "{} in {}", "{} em {}", "{} en {}", req.target.label(), req.install_dir.display())).family(look::semi()));
                ui.label(muted(tr!(l, "project: {}", "projeto: {}", "proyecto: {}", req.project.display())));
                if req.prebuilt {
                    ui.label(muted(ts!(l, "Prebuilt release: copies the game and the launcher, installs the assets, creates scripts/shortcut and updates launcher.toml (copy in launcher.toml.bak). Rust is not needed.", "Release pré-compilada: copia o jogo e o launcher, instala os assets, cria scripts/atalho e atualiza o launcher.toml (cópia em launcher.toml.bak). Não precisa do Rust.", "Release precompilada: copia el juego y el launcher, instala los assets, crea scripts/acceso directo y actualiza launcher.toml (copia en launcher.toml.bak). No necesita Rust.")));
                } else {
                    ui.label(muted(ts!(l, "Will run cargo build --release (game and, if checked, the wgpu target), copy binaries and assets, create scripts/shortcut and update launcher.toml (copy in launcher.toml.bak).", "Vai rodar cargo build --release (jogo e, se marcado, o alvo wgpu), copiar binários e assets, criar scripts/atalho e atualizar o launcher.toml (cópia em launcher.toml.bak).", "Ejecutará cargo build --release (juego y, si está marcado, el destino wgpu), copiará binarios y assets, creará scripts/acceso directo y actualizará launcher.toml (copia en launcher.toml.bak).")));
                    ui.label(RichText::new(ts!(l, "Never writes to: src/audio.rs, src/select_adapter/vfs.rs, src/main.rs, Cargo.toml and moonz_select/ (hash checked before and after).", "Nunca grava em: src/audio.rs, src/select_adapter/vfs.rs, src/main.rs, Cargo.toml e moonz_select/ (hash conferido antes e depois).", "Nunca escribe en: src/audio.rs, src/select_adapter/vfs.rs, src/main.rs, Cargo.toml y moonz_select/ (hash comprobado antes y después).")).color(GREEN).size(14.0));
                }
                if req.target != req.host && !req.prebuilt {
                    ui.label(RichText::new(ts!(l, "Other OS: cross build only if the rustup target + linker exist; otherwise it only prepares the folder, the assets and its launcher.toml.", "Outro SO: build cruzado só se rustup target + linker existirem; senão só prepara a pasta, os assets e o launcher.toml dela.", "Otro SO: compilación cruzada solo si existen el target de rustup y el linker; si no, solo prepara la carpeta, los assets y su launcher.toml.")).color(AMBER).size(14.0));
                }
                if inside {
                    ui.label(RichText::new(ts!(l, "The destination is inside the project folder. The protected files will be copied to backup-protegidos-<unix>/ first, and you must confirm below.", "O destino está dentro da pasta do projeto. Os arquivos protegidos serão copiados para backup-protegidos-<unix>/ antes, e você precisa confirmar abaixo.", "El destino está dentro de la carpeta del proyecto. Los archivos protegidos se copiarán antes a backup-protegidos-<unix>/ y debes confirmar abajo.")).color(AMBER).size(14.0));
                    ui.checkbox(&mut allow, ts!(l, "Allow installing inside the project (backup of the protected files)", "Permitir instalar dentro do projeto (backup dos protegidos)", "Permitir instalar dentro del proyecto (copia de los protegidos)"));
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let ok = !inside || allow;
                    if ui.add_enabled_ui(ok, |ui| moon_button(ui, ts!(l, "Install", "Instalar", "Instalar"), MOON, vec2(170.0, 46.0))).inner.clicked() {
                        go = true;
                    }
                    if ui.add(quiet_button(ts!(l, "Cancel", "Cancelar", "Cancelar"))).clicked() {
                        cancel = true;
                    }
                });
            });
        self.inst_allow_inside = allow;
        if cancel {
            self.inst_confirm = false;
            self.inst_allow_inside = false;
        } else if go {
            self.inst_confirm = false;
            self.start_install(false, ctx);
        }
    }

    fn install_page(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let l = self.cfg.language;
        let host = Target::host();
        let sel = self.cfg.install_target.unwrap_or(host);
        let busy = self.installing();
        let playing = self.running();
        look::title(ui, ts!(l, "Install", "Instalar", "Instalar"));
        ui.label(muted(ts!(l, "Checks the tools, builds, copies the game and its assets and creates the shortcut.", "Confere as ferramentas, compila, copia o jogo e os assets e cria o atalho.", "Comprueba las herramientas, compila, copia el juego y los assets y crea el acceso directo.")));
        ui.add_space(6.0);

        ui.columns(2, |cols| {
            for (ui, t) in cols.iter_mut().zip(Target::ALL) {
                let is_sel = sel == t;
                let clicked = look::choice(ui, t.label(), is_sel, 74.0, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(bold(t.label()).size(18.0));
                        if t == host {
                            pill(ui, GREEN, ts!(l, "This PC", "Este PC", "Este PC"));
                        } else {
                            pill(ui, AMBER, ts!(l, "Only prepares the folder", "Só prepara a pasta", "Solo prepara la carpeta"));
                        }
                    });
                    ui.label(muted(match t {
                        Target::Linux => ts!(l, "~/.local/share/moonlua-engine, with a shortcut in the application menu.", "~/.local/share/moonlua-engine, com atalho no menu de aplicativos.", "~/.local/share/moonlua-engine, con acceso en el menú de aplicaciones."),
                        Target::Windows => ts!(l, "%LOCALAPPDATA%\\MoonLua, with shortcuts on the Desktop and Start Menu.", "%LOCALAPPDATA%\\MoonLua, com atalhos na Área de Trabalho e no Menu Iniciar.", "%LOCALAPPDATA%\\MoonLua, con accesos en el Escritorio y el menú Inicio."),
                    }));
                });
                if clicked && !busy {
                    self.cfg.install_target = Some(t);
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(muted(tr!(l, "Target: {}, {}", "Alvo: {}, {}", "Destino: {}, {}", sel.label(), if self.cfg.install_target.is_none() { ts!(l, "detected automatically", "detectado automaticamente", "detectado automáticamente") } else { ts!(l, "chosen by you", "escolhido por você", "elegido por ti") })));
            if self.cfg.install_target.is_some() && ui.small_button(ts!(l, "detect automatically", "detectar automaticamente", "detectar automáticamente")).clicked() && !busy {
                self.cfg.install_target = None;
            }
        });

        let default_dir = installer::default_install_dir(sel, host, &self.base_dir()).display().to_string();
        card(ui, false, |ui| {
            caption(ui, ts!(l, "Destination and options", "Destino e opções", "Destino y opciones"));
            ui.label(ts!(l, "Install folder", "Pasta de instalação", "Carpeta de instalación"));
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add_enabled(!busy, egui::Button::new(ts!(l, "Default", "Padrão", "Predeterminado"))).clicked() {
                        self.cfg.install_dir.clear();
                    }
                    ui.add_enabled(!busy, look::field(&mut self.cfg.install_dir).desired_width(f32::INFINITY).hint_text(default_dir.as_str()));
                });
            });
            ui.add_enabled_ui(!busy, |ui| {
                look::form(ui);
                ui.checkbox(&mut self.cfg.install_wgpu, ts!(l, "Build with the wgpu backend (--features wgpu-backend); if it fails, it falls back to the macroquad build on its own", "Compilar com o backend wgpu (--features wgpu-backend); se falhar, cai sozinho para o build macroquad", "Compilar con el backend wgpu (--features wgpu-backend); si falla, vuelve solo al build macroquad"));
                ui.checkbox(&mut self.cfg.install_shortcut, ts!(l, "Create a shortcut (.desktop on Linux, .lnk on Windows) in addition to the start script", "Criar atalho (.desktop no Linux, .lnk no Windows) além do script de início", "Crear acceso directo (.desktop en Linux, .lnk en Windows) además del script de inicio"));
                ui.checkbox(&mut self.cfg.install_fetch_assets, ts!(l, "Download the official funkin.assets from GitHub to assets/ if it is incomplete (about 1.3 GB)", "Baixar o funkin.assets oficial do GitHub para assets/ se ela estiver incompleta (cerca de 1,3 GB)", "Descargar el funkin.assets oficial de GitHub a assets/ si está incompleta (cerca de 1,3 GB)"));
                ui.checkbox(&mut self.cfg.install_full_pack, ts!(l, "Copy the full funkin.assets pack to dependencies/<name>/ (needed to play the FNF songs)", "Copiar o pacote funkin.assets completo para dependencies/<nome>/ (necessário para jogar as músicas do FNF)", "Copiar el paquete funkin.assets completo a dependencies/<nombre>/ (necesario para jugar las canciones de FNF)"));
                ui.checkbox(&mut self.cfg.install_project_assets, ts!(l, "Also copy the project's assets/", "Copiar também o assets/ do projeto", "Copiar también el assets/ del proyecto"));
                ui.label(ts!(l, "funkin.assets folder (empty = detect in dependencies/, assets/ and ~/funkin-assets-partial)", "Pasta do funkin.assets (vazio = detectar em dependencies/, assets/ e ~/funkin-assets-partial)", "Carpeta de funkin.assets (vacío = detectar en dependencies/, assets/ y ~/funkin-assets-partial)"));
                ui.add(look::field(&mut self.cfg.pack_src).desired_width(f32::INFINITY).hint_text("/caminho/para/funkin.assets"));
                ui.horizontal(|ui| {
                    ui.label(ts!(l, "name in dependencies/", "nome em dependencies/", "nombre en dependencies/"));
                    ui.add(look::field(&mut self.cfg.pack_name).desired_width(200.0));
                });
            });
        });

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if busy {
                if moon_button(ui, ts!(l, "Cancel", "Cancelar", "Cancelar"), RED, vec2(180.0, 46.0)).clicked() {
                    self.cancel_install();
                }
            } else {
                if ui.add_enabled_ui(!playing, |ui| moon_button(ui, ts!(l, "Install", "Instalar", "Instalar"), MOON, vec2(180.0, 46.0))).inner.clicked() {
                    self.inst_confirm = true;
                }
                if ui.add_enabled(!playing, quiet_button(ts!(l, "Check requirements", "Verificar requisitos", "Verificar requisitos"))).clicked() {
                    self.start_install(true, ctx);
                }
                if ui.add_enabled(!playing, quiet_button(ts!(l, "Repair assets", "Reparar assets", "Reparar assets"))).on_hover_text(ts!(l, "Downloads the official funkin.assets again (about 1.3 GB) and replaces the files in assets/", "Baixa de novo o funkin.assets oficial (cerca de 1,3 GB) e troca os arquivos em assets/", "Descarga de nuevo el funkin.assets oficial (cerca de 1,3 GB) y reemplaza los archivos en assets/")).clicked() {
                    self.repair_assets(ctx);
                }
            }
        });
        if playing {
            ui.label(RichText::new(ts!(l, "Close the game before installing (a running .exe cannot be replaced).", "Feche o jogo antes de instalar (o .exe em uso não pode ser substituído).", "Cierra el juego antes de instalar (un .exe en uso no se puede reemplazar).")).color(AMBER).size(14.0));
        }

        ui.add_space(8.0);
        let done = self.inst_steps.iter().filter(|s| !matches!(s, StepState::Pending | StepState::Running)).count();
        let frac = done as f32 / installer::STEP_COUNT as f32;
        card(ui, false, |ui| {
            ui.horizontal(|ui| {
                caption(ui, ts!(l, "Steps", "Etapas", "Etapas"));
                if !self.inst_detail.is_empty() {
                    ui.label(muted(&self.inst_detail));
                }
            });
            ui.add(egui::ProgressBar::new(frac).fill(MOON.gamma_multiply(0.7)).desired_height(8.0).animate(busy));
            for i in 0..installer::STEP_COUNT {
                let name = installer::step_name(l, i);
                let st = self.inst_steps.get(i).copied().unwrap_or(StepState::Pending);
                let (txt, col) = match st {
                    StepState::Pending => ("·", MUTED),
                    StepState::Running => (ts!(l, "Now", "Agora", "Ahora"), MOON_HI),
                    StepState::Ok => ("OK", GREEN),
                    StepState::Warn => (ts!(l, "Warning", "Aviso", "Aviso"), AMBER),
                    StepState::Skipped => (ts!(l, "Skipped", "Pulado", "Omitido"), MUTED),
                    StepState::Failed => (ts!(l, "Failed", "Falhou", "Falló"), RED),
                };
                ui.horizontal(|ui| {
                    ui.add_sized([72.0, 20.0], egui::Label::new(bold(txt).color(col).size(14.0)).halign(Align::LEFT));
                    ui.label(RichText::new(format!("{}. {name}", i + 1)).color(if st == StepState::Pending { MUTED } else { TEXT }));
                });
            }
            if let Some(o) = &self.inst_last {
                let c = if !o.ok { RED } else if o.wgpu_fallback || o.assets_fallback { AMBER } else { GREEN };
                ui.label(RichText::new(&o.summary).color(c).family(look::semi()));
            }
            if let (Some(t), Some(r)) = (self.cfg.last_install_unix, &self.cfg.last_install_result) {
                ui.label(muted(tr!(l, "last installation {}: {r}", "última instalação {}: {r}", "última instalación {}: {r}", ago(t, l))));
            }
        });
    }

    /// O que precisa de atenção no vídeo, em título e explicação.
    fn video_warning(&self) -> Option<(String, String)> {
        let l = self.cfg.language;
        if let Some(err) = &self.surface_error {
            return Some((
                ts!(l, "The driver refused the window on the last run", "O driver recusou a janela na última partida", "El driver rechazó la ventana en la última partida").to_owned(),
                tr!(l, "Try another video mode in Options. {err}", "Tente outro modo de vídeo em Opções. {err}", "Prueba otro modo de video en Opciones. {err}"),
            ));
        }
        if self.cfg.mode.uses_wgpu() && !self.cfg.target_uses_wgpu() {
            return Some((
                ts!(l, "The game will open in Compatibility", "O jogo vai abrir em Compatibilidade", "El juego se abrirá en Compatibilidad").to_owned(),
                ts!(l, "The wgpu command has no --features wgpu-backend. Restore the default commands in Options.", "O comando do wgpu não tem --features wgpu-backend. Restaure os comandos padrão em Opções.", "El comando de wgpu no tiene --features wgpu-backend. Restaura los comandos predeterminados en Opciones.").to_owned(),
            ));
        }
        if self.cfg.mode == Mode::Vulkan && self.probe.done && self.probe.vulkan_tool && self.probe.vulkan.is_empty() {
            return Some((
                ts!(l, "No Vulkan device found", "Nenhum dispositivo Vulkan encontrado", "Ningún dispositivo Vulkan encontrado").to_owned(),
                ts!(l, "Use Automatic or Vulkan or OpenGL in Options.", "Use Automático ou Vulkan ou OpenGL em Opções.", "Usa Automático o Vulkan u OpenGL en Opciones.").to_owned(),
            ));
        }
        None
    }
}

/// Decodes an embedded PNG into an egui texture (uses the `image` crate that eframe already depends on).
fn load_tex(ctx: &egui::Context, name: &str, png: &[u8]) -> Option<(egui::TextureHandle, Vec2)> {
    let d = eframe::icon_data::from_png_bytes(png).ok()?;
    let img = egui::ColorImage::from_rgba_unmultiplied([d.width as usize, d.height as usize], &d.rgba);
    Some((ctx.load_texture(name, img, egui::TextureOptions::LINEAR), Vec2::new(d.width as f32, d.height as f32)))
}

/// Draws an embedded texture with the given height, keeping the aspect ratio.
fn show_tex(tex: &Option<(egui::TextureHandle, Vec2)>, ui: &mut egui::Ui, h: f32) {
    if let Some((t, s)) = tex {
        let w = h * s.x / s.y.max(1.0);
        ui.add(egui::Image::new(egui::load::SizedTexture::new(t.id(), Vec2::new(w, h))).corner_radius(CornerRadius::same(8)));
    }
}

fn kind_of(lv: Lv) -> Kind {
    match lv {
        Lv::Cmd => Kind::Cmd,
        Lv::Out => Kind::Out,
        Lv::Warn => Kind::Warn,
        Lv::Err => Kind::Err,
        Lv::Sys => Kind::Sys,
    }
}

/// `ExitStatus` de sucesso, no texto do Linux ou no do Windows.
fn exited_well(result: &str) -> bool {
    result.contains("exit status: 0") || result.contains("exit code: 0")
}

/// Atualiza a config do launcher depois de uma instalação no SO atual. Devolve o que mudou (para o log).
fn apply_outcome(cfg: &mut Config, o: &Outcome) -> Vec<String> {
    let l = cfg.language;
    let mut notes = Vec::new();
    cfg.project_dir = o.install_dir.display().to_string();
    notes.push(format!("project_dir = {}", cfg.project_dir));
    if let Some(g) = &o.game_bin {
        let path = o.install_dir.join(g);
        cfg.macroquad_command = quote_path(&path);
        // O host wgpu roda o próprio executável: nada de MOONLUA_GAME_BIN apontando para um caminho velho.
        cfg.game_bin.clear();
        notes.push(format!("macroquad_command = {}", cfg.macroquad_command));
    }
    if let Some(w) = &o.wgpu_bin {
        cfg.wgpu_command = quote_path(&o.install_dir.join(w));
        notes.push(format!("wgpu_command = {}", cfg.wgpu_command));
    }
    // Sem o alvo wgpu instalado (falhou ou não foi pedido), o JOGAR usa o executável do macroquad.
    if o.wgpu_bin.is_none() && (o.wgpu_fallback || o.game_bin.is_some()) && cfg.mode != Mode::Macroquad {
        cfg.mode = Mode::Macroquad;
        notes.push(ts!(l, "mode = macroquad (fallback: the wgpu target did not get installed)", "mode = macroquad (fallback: o alvo wgpu não ficou instalado)", "mode = macroquad (fallback: el destino wgpu no quedó instalado)").to_owned());
    }
    if o.assets_fallback && cfg.require_assets {
        cfg.require_assets = false;
        notes.push(ts!(l, "require_assets = false (fallback: Select assets are missing)", "require_assets = false (fallback: faltam assets do Select)", "require_assets = false (fallback: faltan assets del Select)").to_owned());
    }
    notes
}

/// Config gravada em `<destino>/launcher.toml` quando o alvo é o outro SO (comandos relativos à pasta).
fn other_target_config(o: &Outcome) -> Config {
    let mut c = Config { project_dir: ".".to_owned(), install_target: o.target, ..Config::default() };
    if let Some(g) = &o.game_bin {
        c.macroquad_command = g.clone();
    }
    if let Some(w) = &o.wgpu_bin {
        c.wgpu_command = w.clone();
    }
    if o.wgpu_bin.is_none() {
        c.mode = Mode::Macroquad;
    }
    c
}

// ───────────────────────────── UI ─────────────────────────────

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain_events(ctx);
        let l = self.cfg.language;
        let mut new_lang: Option<Lang> = None;
        let running = self.running();
        let dirty = self.cfg != self.saved;

        // ── barra superior ──
        egui::TopBottomPanel::top("top").exact_height(60.0).show_separator_line(false).frame(Frame::new().fill(NIGHT).inner_margin(Margin::symmetric(28, 0))).show(ctx, |ui| {
            ui.horizontal_centered(|ui| {
                show_tex(&self.icon, ui, 32.0);
                ui.add_space(18.0);
                for (p, name) in [(Page::Home, ts!(l, "Home", "Início", "Inicio")), (Page::Install, ts!(l, "Install", "Instalar", "Instalar")), (Page::Options, ts!(l, "Options", "Opções", "Opciones"))] {
                    if tab(ui, name, self.page == p, 16.0).clicked() {
                        self.page = p;
                    }
                    ui.add_space(8.0);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    // Idioma: vale na hora e fica no launcher.toml.
                    for lg in Lang::ALL.iter().rev() {
                        if tab(ui, lg.short(), self.cfg.language == *lg, 14.0).on_hover_text(lg.name()).clicked() {
                            new_lang = Some(*lg);
                        }
                    }
                    ui.add_space(10.0);
                    if dirty && ui.add(egui::Button::new(bold(ts!(l, "Save changes", "Salvar alterações", "Guardar cambios")).color(look::INK)).fill(AMBER)).clicked() {
                        self.save();
                    }
                });
            });
        });

        if let Some(lg) = new_lang {
            self.set_language(lg);
        }

        // ── rodapé: a última linha, ou o console inteiro ──
        let footer = Frame::new().fill(DEEP).inner_margin(Margin::symmetric(28, 8));
        if self.console_open {
            egui::TopBottomPanel::bottom("console").resizable(true).default_height(230.0).min_height(130.0).frame(footer).show(ctx, |ui| {
                self.console_bar(ui);
                egui::ScrollArea::both().stick_to_bottom(true).auto_shrink([false, false]).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    if self.log.is_empty() {
                        ui.label(muted(ts!(l, "Nothing has run yet. The command and its output appear here.", "Nada executado ainda. O comando e a saída aparecem aqui.", "Nada ejecutado todavía. El comando y su salida aparecen aquí.")));
                    }
                    for (k, t) in &self.log {
                        ui.add(egui::Label::new(RichText::new(t).monospace().color(k.color())).extend());
                    }
                });
            });
        } else {
            egui::TopBottomPanel::bottom("footer").exact_height(46.0).show_separator_line(false).frame(footer).show(ctx, |ui| self.console_bar(ui));
        }

        self.confirm_window(ctx);

        // ── conteúdo ──
        egui::CentralPanel::default().frame(Frame::new().fill(NIGHT)).show(ctx, |ui| {
            if self.page == Page::Home {
                self.home(ui, ctx);
                return;
            }
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                Frame::new().inner_margin(Margin::symmetric(28, 20)).show(ui, |ui| {
                    ui.set_width(ui.available_width().min(look::COLUMN));
                    self.show_notice(ui);
                    match self.page {
                        Page::Install => self.install_page(ui, ctx),
                        Page::Home | Page::Options => self.options(ui),
                    }
                });
            });
        });

        if running || self.installing() {
            ctx.request_repaint_after(Duration::from_millis(500));
        } else if self.page == Page::Home && ctx.input(|i| i.viewport().focused.unwrap_or(false)) {
            // O céu só se mexe com o launcher em primeiro plano e o jogo fechado, para não tirar GPU de ninguém.
            ctx.request_repaint_after(Duration::from_millis(33));
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // Sem o launcher os pipes quebram e a engine pode dar panic ao escrever no stdout: encerra junto.
        if self.running() {
            signal_group(self.child_pid, "TERM");
        }
        if let Some(c) = &self.inst_cancel {
            c.store(true, Ordering::Relaxed);
        }
    }
}

/// Aba de texto; a atual fica sublinhada.
fn tab(ui: &mut egui::Ui, name: &str, selected: bool, size: f32) -> egui::Response {
    let font = FontId::new(size, look::semi());
    let w = ui.painter().layout_no_wrap(name.to_owned(), font.clone(), TEXT).size().x;
    let (rect, r) = ui.allocate_exact_size(vec2(w + 16.0, 40.0), Sense::click());
    let r = r.on_hover_cursor(egui::CursorIcon::PointingHand);
    let color = if selected || r.hovered() || r.has_focus() { TEXT } else { MUTED };
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, name, font, color);
    if selected || r.has_focus() {
        let y = rect.bottom() - 5.0;
        ui.painter().line_segment([pos2(rect.left() + 8.0, y), pos2(rect.right() - 8.0, y)], Stroke::new(2.0_f32, if selected { MOON } else { LINE }));
    }
    r.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, selected, name));
    r
}

impl App {
    /// Estado, última linha do log e os botões do console.
    fn console_bar(&mut self, ui: &mut egui::Ui) {
        let l = self.cfg.language;
        ui.horizontal(|ui| {
            let (color, state) = if self.installing() {
                (AMBER, ts!(l, "Installing", "Instalando", "Instalando"))
            } else if self.running() {
                (GREEN, ts!(l, "Game open", "Jogo aberto", "Juego abierto"))
            } else {
                (MUTED, "Console")
            };
            let (dot, _) = ui.allocate_exact_size(vec2(10.0, 30.0), Sense::hover());
            ui.painter().circle_filled(dot.center(), 4.0, color);
            ui.label(bold(state).size(14.0));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let toggle = if self.console_open { ts!(l, "Hide", "Recolher", "Ocultar") } else { ts!(l, "Show console", "Ver console", "Ver consola") };
                if ui.button(toggle).clicked() {
                    self.console_open = !self.console_open;
                }
                if ui.button(ts!(l, "Open log file", "Abrir arquivo de log", "Abrir archivo de log")).clicked() {
                    self.open_logs();
                }
                if self.console_open {
                    if !self.log.is_empty() && ui.button(ts!(l, "Clear", "Limpar", "Limpiar")).clicked() {
                        self.log.clear();
                    }
                } else if let Some((k, t)) = self.log.back() {
                    let text = RichText::new(t.trim()).monospace().color(k.color().gamma_multiply(0.85));
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| ui.add(egui::Label::new(text).truncate()));
                }
            });
        });
    }

    fn show_notice(&mut self, ui: &mut egui::Ui) {
        let Some((lvl, msg)) = self.notice.clone() else { return };
        let l = self.cfg.language;
        Frame::new().fill(NIGHT.lerp_to_gamma(lvl.color(), 0.14)).corner_radius(CornerRadius::same(12)).inner_margin(Margin::symmetric(16, 8)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button(ts!(l, "Close", "Fechar", "Cerrar")).clicked() {
                        self.notice = None;
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| ui.add(egui::Label::new(small(lvl.color(), msg)).wrap()));
                });
            });
        });
    }

    fn home(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        const FACTS: f32 = 108.0;
        const PAD: f32 = 28.0;
        let l = self.cfg.language;
        if self.ready_dir != self.project_path() {
            self.refresh_assets();
        }
        let full = ui.max_rect();
        let (scene, facts) = full.split_top_bottom_at_y((full.bottom() - FACTS).max(full.top() + full.height() * 0.6));
        let t = ctx.input(|i| i.time) as f32;
        night::paint(ui.painter(), scene, t);

        // Título e botões, apoiados no chão da cena.
        let area = scene.shrink2(vec2(PAD, 22.0));
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(area).layout(Layout::bottom_up(Align::LEFT)), |ui| {
            ui.set_max_width((scene.width() * 0.62).max(520.0));
            self.start_row(ui, ctx);
            ui.add_space(16.0);
            let word = (scene.width() * 0.066).clamp(54.0, 88.0);
            let mut job = egui::text::LayoutJob::default();
            job.append("ENGINE", 0.0, egui::TextFormat { font_id: FontId::new(word * 0.32, look::display()), color: MOON_HI, extra_letter_spacing: word * 0.18, ..Default::default() });
            ui.label(job);
            ui.add_space(-word * 0.2);
            ui.add(egui::Label::new(RichText::new("MOONLUA").font(FontId::new(word, look::display())).color(Color32::WHITE)).extend());
        });

        // Avisos no alto do céu.
        let mut top = scene.shrink2(vec2(PAD, 14.0));
        top.set_width(top.width().min(look::COLUMN));
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(top), |ui| {
            self.show_notice(ui);
            if let Some((head, why)) = self.video_warning().filter(|_| self.notice.is_none()) {
                Frame::new().fill(NIGHT.lerp_to_gamma(AMBER, 0.14)).corner_radius(CornerRadius::same(12)).inner_margin(Margin::symmetric(16, 10)).show(ui, |ui| {
                    ui.label(bold(head).color(AMBER));
                    ui.add(egui::Label::new(muted(why)).wrap());
                });
            }
        });

        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(facts.shrink2(vec2(PAD, 14.0))), |ui| self.facts(ui, l));
    }

    /// JOGAR; ou parar, instalar e o progresso, conforme o estado.
    fn start_row(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        const MAIN: Vec2 = Vec2::new(230.0, 62.0);
        let l = self.cfg.language;
        let start = ready::start_button(&self.ready, self.installing());
        if self.running() {
            let label = if self.stop_requested { ts!(l, "Force stop", "Forçar", "Forzar") } else { ts!(l, "Stop", "Parar", "Detener") };
            if moon_button(ui, label, RED, MAIN).clicked() {
                self.stop();
            }
            return;
        }
        match start {
            ready::Start::Shown => {
                if moon_button(ui, ts!(l, "Play", "Jogar", "Jugar"), MOON, MAIN).clicked() {
                    self.play(ctx);
                }
            }
            ready::Start::Working => {
                if ui.add(quiet_button(ts!(l, "Cancel", "Cancelar", "Cancelar"))).clicked() {
                    self.cancel_install();
                }
                let done = self.inst_steps.iter().filter(|s| !matches!(s, StepState::Pending | StepState::Running)).count();
                ui.label(muted(&self.inst_detail));
                ui.add(egui::ProgressBar::new(done as f32 / installer::STEP_COUNT as f32).fill(MOON).desired_width(440.0).desired_height(10.0).animate(true));
            }
            ready::Start::Hidden => {
                ui.allocate_ui_with_layout(vec2(ui.available_width(), MAIN.y), Layout::left_to_right(Align::Center), |ui| {
                    if moon_button(ui, ts!(l, "Install", "Instalar", "Instalar"), MOON, MAIN).clicked() {
                        self.page = Page::Install;
                        self.inst_confirm = true;
                    }
                    ui.add_space(8.0);
                    // Sem o jogo, os assets sozinhos não resolvem.
                    if self.ready.game && ui.add(quiet_button(ts!(l, "Repair assets", "Reparar assets", "Reparar assets"))).clicked() {
                        self.repair_assets(ctx);
                    }
                });
                ui.label(small(AMBER, self.ready.explain(l)));
            }
        }
    }

    /// Três fatos sob a cena: placa e modo de vídeo, última partida e assets.
    fn facts(&mut self, ui: &mut egui::Ui, l: Lang) {
        let fact = |ui: &mut egui::Ui, what: &str, color: Color32, value: &str, detail: &str| {
            ui.spacing_mut().item_spacing.y = 3.0;
            ui.label(muted(what));
            ui.add(egui::Label::new(bold(value).size(18.0).color(color)).truncate()).on_hover_text(value);
            ui.add(egui::Label::new(muted(detail)).truncate());
        };
        let missing = self.assets.iter().filter(|a| !a.ok).count();
        ui.columns(3, |c| {
            // O que valeu na última partida; antes dela, o que está escolhido.
            let gpu = self.runtime.as_ref().map(|r| r.adapter.clone()).filter(|a| !a.is_empty()).or_else(|| self.probe.vulkan.first().cloned()).or_else(|| self.probe.pci.first().cloned()).or_else(|| self.probe.gl_renderer.clone());
            let (color, gpu) = match gpu {
                Some(g) => (TEXT, g),
                None if !self.probe.done => (MUTED, ts!(l, "Detecting…", "Detectando…", "Detectando…").to_owned()),
                None => (MUTED, ts!(l, "Not identified", "Não identificada", "No identificada").to_owned()),
            };
            let video = match (&self.runtime, self.cfg.target_uses_wgpu()) {
                (Some(r), _) => tr!(l, "Opened with {} · {}", "Abriu com {} · {}", "Abrió con {} · {}", r.backend, r.present),
                (None, true) if self.cfg.present != Present::Default => tr!(l, "Video: {} · {}", "Vídeo: {} · {}", "Video: {} · {}", self.cfg.mode.name(l), self.cfg.present.label(l)),
                (None, true) => tr!(l, "Video: {}", "Vídeo: {}", "Video: {}", self.cfg.mode.name(l)),
                (None, false) => tr!(l, "Video: {}", "Vídeo: {}", "Video: {}", Mode::Macroquad.name(l)),
            };
            fact(&mut c[0], ts!(l, "Graphics card", "Placa de vídeo", "Tarjeta gráfica"), color, &gpu, &video);

            let last = ts!(l, "Last game", "Última partida", "Última partida");
            match (self.cfg.last_run_unix, &self.cfg.last_result) {
                (Some(at), result) => {
                    let result = result.as_deref().unwrap_or_default();
                    let (color, how) = if self.running() {
                        (GREEN, ts!(l, "Open now", "Aberta agora", "Abierta ahora").to_owned())
                    } else if exited_well(result) || result == "running" {
                        (TEXT, ts!(l, "Closed normally", "Fechou normalmente", "Se cerró normalmente").to_owned())
                    } else {
                        (AMBER, tr!(l, "Ended with: {result}", "Terminou com: {result}", "Terminó con: {result}"))
                    };
                    fact(&mut c[1], last, color, &ago(at, l), &how);
                }
                _ => fact(&mut c[1], last, MUTED, ts!(l, "None yet", "Nenhuma ainda", "Ninguna todavía"), ""),
            }

            let what = ts!(l, "Character Select assets", "Assets do Character Select", "Assets del Character Select");
            let first = self.assets.iter().find(|a| !a.ok).map(|a| a.label.clone()).unwrap_or_default();
            if missing == 0 {
                fact(&mut c[2], what, TEXT, ts!(l, "Complete", "Completos", "Completos"), ts!(l, "Font and images found", "Fonte e imagens encontradas", "Fuente e imágenes encontradas"));
            } else {
                fact(&mut c[2], what, AMBER, &tr!(l, "{missing} missing", "{missing} faltando", "{missing} sin encontrar"), &first);
            }
        });
    }

    fn options(&mut self, ui: &mut egui::Ui) {
        let l = self.cfg.language;
        look::title(ui, ts!(l, "Options", "Opções", "Opciones"));
        ui.add_space(6.0);

        caption(ui, ts!(l, "Video", "Vídeo", "Video"));
        for pair in Mode::ALL.chunks(2) {
            ui.columns(2, |cols| {
                for (ui, m) in cols.iter_mut().zip(pair) {
                    let sel = self.cfg.mode == *m;
                    if look::choice(ui, m.id(), sel, 62.0, |ui| {
                        ui.label(bold(m.name(l)).size(17.0).color(if sel { MOON_HI } else { TEXT }));
                        ui.label(muted(m.desc(l)));
                    }) {
                        self.cfg.mode = *m;
                    }
                }
            });
        }
        let wgpu = self.cfg.target_uses_wgpu();
        card(ui, false, |ui| {
            ui.add_enabled_ui(wgpu, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(bold(ts!(l, "Presentation", "Apresentação", "Presentación")));
                    ui.add_space(6.0);
                    for p in Present::ALL {
                        ui.selectable_value(&mut self.cfg.present, p, p.label(l));
                    }
                });
                ui.label(muted(match self.cfg.present {
                    Present::Default => ts!(l, "Mailbox on Wayland, Fifo elsewhere.", "Mailbox no Wayland, Fifo no resto.", "Mailbox en Wayland, Fifo en el resto."),
                    Present::Fifo => ts!(l, "Waits for every monitor refresh (classic vsync).", "Espera cada atualização do monitor (vsync clássico).", "Espera cada actualización del monitor (vsync clásico)."),
                    Present::Mailbox => ts!(l, "Always shows the newest frame, without tearing.", "Mostra sempre o quadro mais novo, sem rasgar a imagem.", "Muestra siempre el cuadro más nuevo, sin cortes en la imagen."),
                    Present::Immediate => ts!(l, "Does not wait for the monitor; the image may tear.", "Não espera o monitor; a imagem pode rasgar.", "No espera al monitor; la imagen puede cortarse."),
                }));
            });
        });

        ui.add_space(10.0);
        caption(ui, ts!(l, "Character Select assets", "Assets do Character Select", "Assets del Character Select"));
        card(ui, false, |ui| {
            for a in &self.assets {
                ui.horizontal_wrapped(|ui| {
                    ui.label(bold(if a.ok { "OK" } else { ts!(l, "Missing", "Falta", "Falta") }).color(if a.ok { GREEN } else { AMBER }));
                    ui.label(&a.label);
                    ui.label(muted(&a.detail));
                });
            }
            if ui.button(ts!(l, "Check again", "Verificar de novo", "Verificar de nuevo")).clicked() {
                self.refresh_assets();
            }
            ui.add_space(4.0);
            ui.label(ts!(l, "Font file (.ttf or .otf, optional)", "Arquivo de fonte (.ttf ou .otf, opcional)", "Archivo de fuente (.ttf u .otf, opcional)"));
            ui.add(look::field(&mut self.cfg.font).desired_width(f32::INFINITY));
            let f = self.cfg.font.trim();
            if !f.is_empty() && !Path::new(f).exists() {
                ui.label(small(AMBER, ts!(l, "This file does not exist.", "Esse arquivo não existe.", "Ese archivo no existe.")));
            }
            look::form(ui);
            ui.checkbox(&mut self.cfg.require_assets, ts!(l, "Do not open the game if any of these is missing", "Não abrir o jogo se algum destes faltar", "No abrir el juego si falta alguno de estos"));
        });

        ui.add_space(10.0);
        caption(ui, ts!(l, "Folder and commands", "Pasta e comandos", "Carpeta y comandos"));
        card(ui, false, |ui| {
            let field = |ui: &mut egui::Ui, name: &str, value: &mut String| {
                ui.label(name);
                ui.add(look::field(value).desired_width(f32::INFINITY).font(TextStyle::Monospace));
            };
            field(ui, ts!(l, "Game folder (relative to launcher.toml)", "Pasta do jogo (relativa ao launcher.toml)", "Carpeta del juego (relativa a launcher.toml)"), &mut self.cfg.project_dir);
            field(ui, ts!(l, "Command with wgpu", "Comando com wgpu", "Comando con wgpu"), &mut self.cfg.wgpu_command);
            field(ui, ts!(l, "Command for Compatibility", "Comando da Compatibilidade", "Comando de Compatibilidad"), &mut self.cfg.macroquad_command);
            let game = self.project_path();
            if !installer::is_game_dir(&game, Target::host()) {
                ui.label(small(AMBER, ts!(l, "The game is not in this folder.", "O jogo não está nessa pasta.", "El juego no está en esa carpeta.")));
            }
            if ui.button(ts!(l, "Restore default commands", "Restaurar comandos padrão", "Restaurar comandos predeterminados")).clicked() {
                let d = Config::default();
                self.cfg.wgpu_command = d.wgpu_command;
                self.cfg.macroquad_command = d.macroquad_command;
            }
            ui.add_space(4.0);
            ui.label(ts!(l, "Play runs:", "Jogar executa:", "Jugar ejecuta:"));
            ui.add(egui::Label::new(RichText::new(self.cfg.command_line()).monospace().color(MOON_HI)).wrap().selectable(true));
        });
        ui.label(muted(tr!(l, "Settings file: {}", "Arquivo de configuração: {}", "Archivo de configuración: {}", self.cfg_path.display())));
    }
}

fn main() -> eframe::Result {
    if std::env::args_os().nth(1).is_some_and(|a| a == package::FLAG) {
        std::process::exit(package::main(std::env::args_os().skip(2)));
    }
    if std::env::args_os().nth(1).is_some_and(|a| a == funkin_assets::FLAG) {
        let lang = load_config(Path::new("launcher.toml")).0.language;
        std::process::exit(funkin_assets::main(std::env::args_os().skip(2), lang));
    }
    let path = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("MOONLUA_LAUNCHER_CONFIG").map(PathBuf::from))
        .unwrap_or_else(|| {
            let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            let exe = std::env::current_exe().ok();
            default_config_path(&cwd, exe.as_deref().and_then(Path::parent), Target::host())
        });
    let mut viewport = egui::ViewportBuilder::default().with_title("MoonLua Launcher").with_inner_size([1160.0, 780.0]).with_min_inner_size([900.0, 620.0]);
    if let Ok(icon) = eframe::icon_data::from_png_bytes(installer::ICON_PNG) {
        viewport = viewport.with_icon(Arc::new(icon));
    }
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    eframe::run_native("MoonLua Launcher", options, Box::new(move |cc| Ok(Box::new(App::new(cc, path)))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_args_respects_quotes() {
        assert_eq!(split_args("cargo run --release"), ["cargo", "run", "--release"]);
        assert_eq!(split_args(r#"a "b c"  d"#), ["a", "b c", "d"]);
        assert!(split_args("   ").is_empty());
    }

    fn get(c: &Config, k: &str) -> Option<String> {
        c.env().into_iter().find(|(n, _)| *n == k).and_then(|(_, v)| v)
    }

    const WGPU_VARS: [&str; 6] = ["WGPU_BACKEND", "WGPU_PRESENT", "MOONLUA_FONT", "MOONLUA_REQUIRE_ASSETS", "MOONLUA_GAME_BIN", "MOONLUA_SELECT"];

    #[test]
    fn play_opens_the_full_game_in_wgpu() {
        let mut c = Config::default();
        assert!(c.target_uses_wgpu());
        assert_eq!(c.command_line(), WGPU_COMMAND, "sem escolhas, a engine decide backend e apresentação");
        c.mode = Mode::Fallback;
        c.present = Present::Mailbox;
        c.font = " /tmp/f.ttf ".into();
        c.require_assets = true;
        assert_eq!(get(&c, "WGPU_BACKEND").as_deref(), Some("vulkan,gl"));
        assert_eq!(get(&c, "WGPU_PRESENT").as_deref(), Some("mailbox"));
        assert_eq!(get(&c, "MOONLUA_FONT").as_deref(), Some("/tmp/f.ttf"));
        assert_eq!(get(&c, "MOONLUA_REQUIRE_ASSETS").as_deref(), Some("1"));
        assert_eq!(get(&c, "MOONLUA_BACKEND"), None);
        assert_eq!(get(&c, "MOONLUA_SELECT"), None);
    }

    #[test]
    fn without_wgpu_play_runs_macroquad() {
        let compat = Config { mode: Mode::Macroquad, ..Config::default() };
        let no_feature = Config { mode: Mode::Vulkan, wgpu_command: DEFAULT_COMMAND.into(), ..Config::default() };
        // Instalado sem o alvo wgpu por uma versão anterior: o comando padrão do wgpu não vale naquela pasta.
        let installed = Config { macroquad_command: "\"/opt/m/moonlua-engine\"".into(), ..Config::default() };
        for mut c in [compat, no_feature, installed] {
            (c.present, c.font, c.require_assets, c.game_bin) = (Present::Mailbox, "/tmp/f.ttf".into(), true, "x".into());
            assert!(!c.target_uses_wgpu());
            assert_eq!(c.command(), c.macroquad_command);
            assert_eq!(get(&c, "MOONLUA_BACKEND").as_deref(), Some("macroquad"));
            for k in WGPU_VARS {
                assert_eq!(get(&c, k), None, "{k}");
            }
        }
    }

    #[test]
    fn migrates_old_benchmark_command() {
        let mut c = Config::default();
        c.wgpu_command = "cargo run --release --features wgpu-backend --example select_wgpu".into();
        assert!(c.migrate());
        assert_eq!(c.wgpu_command, WGPU_COMMAND);
        assert!(!c.migrate());
        // padrão da versão anterior nos modos wgpu também vira o backend wgpu
        c.wgpu_command = "cargo run --release".into();
        assert!(c.migrate());
        assert_eq!(c.wgpu_command, "cargo run --release --features wgpu-backend");
        // o exemplo separado (versão anterior) vira o binário principal
        c.wgpu_command = "cargo run --release --features wgpu-backend --example moonlua_wgpu".into();
        assert!(c.migrate());
        assert_eq!(c.wgpu_command, WGPU_COMMAND);
        assert!(!c.migrate());
        assert_eq!(c.macroquad_command, "cargo run --release");
    }

    #[test]
    fn assets_check_finds_dependencies_and_reports_missing() {
        let base = std::env::temp_dir().join(format!("moonlua_launcher_assets_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).expect("mkdir");
        let c = check_assets(&base, "", Lang::En);
        assert_eq!(c.len(), 3);
        assert!(c.iter().all(|a| !a.ok));
        for d in ["dependencies/funkin.assets/preload/images/charSelect", "dependencies/funkin.assets/preload/images/freeplay", "assets/fonts"] {
            std::fs::create_dir_all(base.join(d)).expect("mkdir");
        }
        std::fs::write(base.join("dependencies/funkin.assets/preload/images/charSelect/a.png"), b"x").expect("w");
        std::fs::write(base.join("dependencies/funkin.assets/preload/images/freeplay/a.png"), b"x").expect("w");
        std::fs::write(base.join("assets/fonts/vcr.ttf"), b"x").expect("w");
        let c = check_assets(&base, "", Lang::En);
        assert!(c.iter().all(|a| a.ok), "{c:?}");
        assert!(c[1].detail.contains("dependencies"));
        assert!(!check_assets(&base.join("nao_existe"), "", Lang::En)[0].ok);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Aberto de `launcher/` (onde já havia um `launcher.toml` com `project_dir = "."`), o JOGAR abria outro launcher.
    #[test]
    fn finds_the_game_folder_from_anywhere() {
        let base = std::env::temp_dir().join(format!("moonlua_launcher_home_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (game, host) = (base.join("game"), Target::host());
        let (own, exe) = (game.join("launcher"), game.join("launcher/target/release"));
        let (away, inst) = (base.join("away"), base.join("inst"));
        for d in [&exe, &away, &inst] {
            std::fs::create_dir_all(d).expect("mkdir");
        }
        std::fs::write(game.join("Cargo.toml"), "[package]\nname = \"moonlua-engine\"\n").expect("w");
        std::fs::write(own.join("Cargo.toml"), include_str!("../Cargo.toml")).expect("w");
        std::fs::write(inst.join(host.exe(installer::GAME_BIN)), b"x").expect("w");
        for d in [&own, &exe] {
            std::fs::write(d.join("launcher.toml"), "project_dir = \".\"\n").expect("w");
        }
        for cwd in [&game, &own, &exe, &away] {
            assert_eq!(default_config_path(cwd, Some(&exe), host), game.join("launcher.toml"), "{}", cwd.display());
        }
        assert_eq!(default_config_path(&away, Some(&inst), host), inst.join("launcher.toml"), "jogo instalado");
        assert_eq!(default_config_path(&away, Some(&away), host), away.join("launcher.toml"), "sem jogo");
        std::fs::write(away.join("launcher.toml"), "project_dir = \"../inst\"\n").expect("w");
        assert_eq!(default_config_path(&away, Some(&exe), host), away.join("launcher.toml"), "aponta para o jogo");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn config_roundtrip() {
        let mut c = Config::default();
        c.mode = Mode::Fallback;
        c.present = Present::Immediate;
        c.font = "/tmp/x.ttf".into();
        c.last_mode = Some(Mode::Vulkan);
        let t = toml::to_string_pretty(&c).unwrap_or_default();
        assert!(t.contains("mode = \"fallback\""));
        assert_eq!(toml::from_str::<Config>(&t).ok(), Some(c));
        assert_eq!(toml::from_str::<Config>("mode = \"vulkan\"").map(|c| c.mode).ok(), Some(Mode::Vulkan));
    }

    #[test]
    fn resolve_program_prefers_files_inside_project() {
        let base = std::env::temp_dir().join(format!("moonlua_launcher_resolve_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).expect("mkdir");
        assert_eq!(resolve_program(&base, "cargo"), "cargo");
        std::fs::write(base.join("moonlua_wgpu"), b"x").expect("w");
        std::fs::write(base.join("moonlua-engine.exe"), b"x").expect("w");
        assert_eq!(resolve_program(&base, "moonlua_wgpu"), base.join("moonlua_wgpu").display().to_string());
        assert_eq!(resolve_program(&base, "moonlua-engine"), base.join("moonlua-engine.exe").display().to_string());
        let abs = base.join("moonlua_wgpu").display().to_string();
        assert_eq!(resolve_program(&base, &abs), abs);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn installed_commands_send_wgpu_env_and_game_bin() {
        let o = Outcome {
            ok: true,
            target: Some(Target::host()),
            install_dir: PathBuf::from("/opt/moon lua"),
            game_bin: Some("moonlua-engine".into()),
            wgpu_bin: Some("moonlua-engine".into()),
            ..Outcome::default()
        };
        let mut c = Config { mode: Mode::Vulkan, require_assets: true, ..Config::default() };
        let notes = apply_outcome(&mut c, &o);
        assert!(!notes.is_empty());
        assert_eq!(c.project_dir, "/opt/moon lua");
        assert_eq!(split_args(&c.wgpu_command), ["/opt/moon lua/moonlua-engine"]);
        assert_eq!(split_args(&c.macroquad_command), ["/opt/moon lua/moonlua-engine"]);
        assert!(c.target_uses_wgpu(), "o runner instalado precisa receber WGPU_*");
        assert_eq!(get(&c, "WGPU_BACKEND").as_deref(), Some("vulkan"));
        assert_eq!(get(&c, "MOONLUA_BACKEND"), None);
        assert!(c.require_assets && c.mode == Mode::Vulkan);
        c.mode = Mode::Macroquad;
        assert_eq!(get(&c, "MOONLUA_GAME_BIN"), None, "macroquad nunca envia variáveis do wgpu");
        assert_eq!(get(&c, "WGPU_BACKEND"), None);
    }

    #[test]
    fn fallbacks_switch_to_macroquad_and_relax_asset_requirement() {
        let o = Outcome {
            ok: true,
            target: Some(Target::host()),
            install_dir: PathBuf::from("/opt/m"),
            game_bin: Some("moonlua-engine".into()),
            wgpu_fallback: true,
            assets_fallback: true,
            ..Outcome::default()
        };
        let mut c = Config { mode: Mode::Auto, require_assets: true, ..Config::default() };
        let before_wgpu = c.wgpu_command.clone();
        let notes = apply_outcome(&mut c, &o);
        assert_eq!(c.mode, Mode::Macroquad);
        assert!(!c.require_assets);
        assert_eq!(c.wgpu_command, before_wgpu);
        assert_eq!(notes.len(), 4, "{notes:?}");
    }

    #[test]
    fn other_target_config_uses_relative_names() {
        let o = Outcome {
            ok: true,
            target: Some(Target::Windows),
            install_dir: PathBuf::from("dist/windows"),
            game_bin: Some("moonlua-engine.exe".into()),
            wgpu_bin: Some("moonlua-engine.exe".into()),
            ..Outcome::default()
        };
        let c = other_target_config(&o);
        assert_eq!(c.project_dir, ".");
        assert_eq!(c.wgpu_command, "moonlua-engine.exe");
        assert_eq!(c.macroquad_command, "moonlua-engine.exe");
        assert_eq!(c.install_target, Some(Target::Windows));
        let t = toml::to_string_pretty(&c).unwrap_or_default();
        assert_eq!(toml::from_str::<Config>(&t).ok(), Some(c));
        let no_wgpu = Outcome { wgpu_bin: None, ..o };
        assert_eq!(other_target_config(&no_wgpu).mode, Mode::Macroquad);
    }

    #[test]
    fn old_launcher_toml_without_install_fields_still_loads() {
        let c = toml::from_str::<Config>("mode = \"vulkan\"\npresent = \"mailbox\"\nproject_dir = \".\"\n").unwrap_or_default();
        assert_eq!(c.mode, Mode::Vulkan);
        assert!(c.install_wgpu && c.install_shortcut && c.install_target.is_none());
        assert_eq!(c.pack_name, "funkin.assets");
        assert_eq!(c.language, Lang::En, "idioma padrão: inglês");
    }

    #[test]
    fn language_roundtrip_and_migration_keep_existing_settings() {
        // launcher.toml antigo (sem `language`): continua carregando, com as outras configurações preservadas.
        let old = "mode = \"fallback\"\npresent = \"mailbox\"\nfont = \"/tmp/f.ttf\"\nrequire_assets = true\nproject_dir = \"/x\"\nlast_result = \"exit status: 0\"\n";
        let c = toml::from_str::<Config>(old).unwrap_or_default();
        assert_eq!((c.language, c.mode, c.present, c.require_assets, c.project_dir.as_str()), (Lang::En, Mode::Fallback, Present::Mailbox, true, "/x"));
        for lg in Lang::ALL {
            let c = Config { language: lg, ..Config::default() };
            let t = toml::to_string_pretty(&c).unwrap_or_default();
            assert!(t.contains(&format!("language = \"{}\"", lg.id())), "{t}");
            assert_eq!(toml::from_str::<Config>(&t).map(|c| c.language).ok(), Some(lg));
        }
        assert!(toml::from_str::<Config>("language = \"fr\"").is_err());
    }

    #[test]
    fn every_language_has_distinct_user_texts() {
        let (en, pt, es) = (Mode::Auto.desc(Lang::En), Mode::Auto.desc(Lang::Pt), Mode::Auto.desc(Lang::Es));
        assert!(en != pt && pt != es && en != es);
        for lg in Lang::ALL {
            for m in Mode::ALL {
                assert!(!m.desc(lg).is_empty());
            }
            for pr in Present::ALL {
                assert!(!pr.label(lg).is_empty());
            }
        }
        assert_eq!(ago(now_unix(), Lang::Pt), "agora há pouco");
        assert_eq!(ago(now_unix(), Lang::En), "just now");
        assert_eq!(ago(now_unix().saturating_sub(120), Lang::Es), "hace 2 min");
        let base = std::env::temp_dir().join(format!("moonlua_launcher_i18n_{}", std::process::id()));
        let missing = |lg| check_assets(&base.join("nao_existe"), "", lg)[0].detail.clone();
        assert!(missing(Lang::En).contains("not found") && missing(Lang::Pt).contains("não encontrada") && missing(Lang::Es).contains("no encontrada"));
    }

    #[test]
    fn install_without_wgpu_switches_to_macroquad() {
        let o = Outcome { ok: true, install_dir: PathBuf::from("/opt/m"), game_bin: Some("moonlua-engine".into()), ..Outcome::default() };
        let mut c = Config::default();
        apply_outcome(&mut c, &o);
        assert_eq!((c.mode, split_args(c.command())), (Mode::Macroquad, vec!["/opt/m/moonlua-engine".to_owned()]));
    }

    #[test]
    fn embedded_icon_decodes() {
        let icon = eframe::icon_data::from_png_bytes(installer::ICON_PNG).map(|d| (d.width, d.height)).ok();
        assert_eq!(icon, Some((256, 256)));
    }
}
