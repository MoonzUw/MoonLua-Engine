//! MoonLua Launcher — launcher da MoonLua Engine (eframe/egui), binário separado.
//!
//! Lê e salva `launcher.toml` (padrão: diretório atual; ou 1º argumento; ou `MOONLUA_LAUNCHER_CONFIG`).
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
    self, Align, Color32, CornerRadius, FontId, Frame, Layout, Margin, RichText, Sense, Stroke, TextStyle, Vec2,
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
mod package;

use funkin_assets::Fetch;
use i18n::Lang;

use ready::Ready;

use installer::{Lv, Msg, Outcome, Request, StepState, Target};

/// Official MoonLua Engine logo (embedded; decoded with `eframe::icon_data`, no new dependency).
const LOGO_PNG: &[u8] = include_bytes!("../assets/logo.png");

// ───────────────────────────── paleta ─────────────────────────────

const BG: Color32 = Color32::from_rgb(0x07, 0x06, 0x0d); // fundo profundo
const SURFACE: Color32 = Color32::from_rgb(0x0e, 0x0c, 0x18); // barras
const CARD: Color32 = Color32::from_rgb(0x15, 0x13, 0x22); // cards
const CARD_HI: Color32 = Color32::from_rgb(0x1d, 0x19, 0x31); // card selecionado / hover
const BORDER: Color32 = Color32::from_rgb(0x2b, 0x26, 0x44);
const TEXT: Color32 = Color32::from_rgb(0xec, 0xea, 0xf8);
const MUTED: Color32 = Color32::from_rgb(0x8d, 0x88, 0xa8);
const PURPLE: Color32 = Color32::from_rgb(0xa8, 0x55, 0xf7);
const CYAN: Color32 = Color32::from_rgb(0x22, 0xd3, 0xee);
const GREEN: Color32 = Color32::from_rgb(0x4a, 0xde, 0x80);
const AMBER: Color32 = Color32::from_rgb(0xfb, 0xbf, 0x24);
const RED: Color32 = Color32::from_rgb(0xf8, 0x71, 0x71);

const LOG_CAP: usize = 4000;
const LOG_FILE: &str = "moonlua-launcher.log";
/// Jogo completo (macroquad): comando do botão PLAY (e do modo `macroquad`). Abre Title, menu principal,
/// opções, gameplay e resultados, sem passar pelo Select em wgpu.
const DEFAULT_COMMAND: &str = "cargo run --release";
/// Backend wgpu no binário principal, **só** para o botão dedicado do Character Select:
/// `moonlua-engine --features wgpu-backend` com `MOONLUA_SELECT=1` abre o Select em winit + wgpu e, ao escolher
/// uma música, roda o jogo normal (o mesmo executável) e volta ao Select.
const WGPU_COMMAND: &str = "cargo run --release --features wgpu-backend";
/// Comando antigo (exemplo separado), migrado para `WGPU_COMMAND`.
const OLD_WGPU_EXAMPLE: &str = "--example moonlua_wgpu";

// ───────────────────────────── config ─────────────────────────────

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
enum Mode {
    /// Select em wgpu com fallback automático (padrão).
    #[default]
    Auto,
    /// `WGPU_BACKEND=vulkan`.
    Vulkan,
    /// `WGPU_BACKEND=vulkan,gl`.
    Fallback,
    /// Sem Select em wgpu: só o jogo completo (macroquad).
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
    fn desc(self, l: Lang) -> &'static str {
        match self {
            Mode::Auto => ts!(l, "Character Select (wgpu): Vulkan, Metal, DX12 and GL, in that order. Only affects the dedicated Select button.", "Character Select (wgpu): Vulkan, Metal, DX12 e GL nessa ordem. Só afeta o botão dedicado do Select.", "Character Select (wgpu): Vulkan, Metal, DX12 y GL en ese orden. Solo afecta al botón dedicado del Select."),
            Mode::Vulkan => ts!(l, "Select with WGPU_BACKEND=vulkan, no fallback. Only affects the dedicated Select button.", "Select com WGPU_BACKEND=vulkan, sem fallback. Só afeta o botão dedicado do Select.", "Select con WGPU_BACKEND=vulkan, sin fallback. Solo afecta al botón dedicado del Select."),
            Mode::Fallback => ts!(l, "Select with WGPU_BACKEND=vulkan,gl (Vulkan, then OpenGL). Only affects the dedicated Select button.", "Select com WGPU_BACKEND=vulkan,gl (Vulkan, depois OpenGL). Só afeta o botão dedicado do Select.", "Select con WGPU_BACKEND=vulkan,gl (Vulkan, luego OpenGL). Solo afecta al botón dedicado del Select."),
            Mode::Macroquad => ts!(l, "No wgpu Select (its button is disabled). PLAY always opens the full game; never sends WGPU_*; the safest for old GPUs.", "Sem Select em wgpu (o botão dele fica desativado). O JOGAR sempre abre o jogo completo; nunca envia WGPU_*; o mais seguro para GPUs antigas.", "Sin Select en wgpu (su botón queda desactivado). JUGAR siempre abre el juego completo; nunca envía WGPU_*; el más seguro para GPUs antiguas."),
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
    /// Não define `WGPU_PRESENT` (a engine usa fifo).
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
            Present::Default => ts!(l, "default (fifo)", "padrão (fifo)", "predeterminado (fifo)"),
            Present::Fifo => "fifo",
            Present::Mailbox => "mailbox",
            Present::Immediate => "immediate",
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
    /// Comando do botão dedicado do Character Select em wgpu (modos auto / vulkan / fallback).
    wgpu_command: String,
    /// Comando do PLAY: o jogo completo em macroquad (também o do modo macroquad).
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
    /// Comando de cada execução: `select = false` é o PLAY (jogo completo, macroquad); `select = true` é o
    /// botão do Character Select em wgpu.
    fn command_for(&self, select: bool) -> &str {
        if select { &self.wgpu_command } else { &self.macroquad_command }
    }

    /// O Select em wgpu está disponível: modo wgpu **e** alvo compilado com `wgpu-backend`
    /// (o jogo padrão, `cargo run --release`, é macroquad e ignora `WGPU_*` / `MOONLUA_SELECT`).
    fn target_uses_wgpu(&self) -> bool {
        if !self.mode.uses_wgpu() {
            return false;
        }
        // `cargo run`: só se compilado com `wgpu-backend`. Executável instalado: o instalador já o compilou
        // com o backend (ou caiu para macroquad, que ignora as variáveis), então elas sempre vão.
        let cmd = self.command_for(true);
        match split_args(cmd).first().map(|p| Path::new(p).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()) {
            Some(prog) if prog.eq_ignore_ascii_case("cargo") => cmd.contains("wgpu-backend"),
            Some(_) => true,
            None => false,
        }
    }

    /// Variáveis de ambiente do filho: `Some` define, `None` remove (herdaria do launcher).
    ///
    /// * PLAY (`select = false`): jogo completo. Nunca envia `WGPU_*`, `MOONLUA_FONT`, `MOONLUA_SELECT` etc. e
    ///   fixa `MOONLUA_BACKEND=macroquad` (vale mesmo para um executável antigo que abria o Select sozinho);
    /// * Select (`select = true`): só se o alvo usa `wgpu-backend`; envia `MOONLUA_SELECT=1` e as variáveis
    ///   `WGPU_*` / `MOONLUA_FONT`, e nunca `MOONLUA_BACKEND=macroquad` (que vence o pedido de Select).
    fn env(&self, select: bool) -> Vec<(&'static str, Option<String>)> {
        let mut v: Vec<(&'static str, Option<String>)> = vec![("CARGO_TERM_COLOR", Some("never".to_owned()))];
        if select && self.target_uses_wgpu() {
            v.push(("WGPU_BACKEND", self.mode.backend_env().map(str::to_owned)));
            v.push(("WGPU_PRESENT", self.present.env().map(str::to_owned)));
            let font = self.font.trim();
            v.push(("MOONLUA_FONT", (!font.is_empty()).then(|| font.to_owned())));
            v.push(("MOONLUA_REQUIRE_ASSETS", self.require_assets.then(|| "1".to_owned())));
            let game = self.game_bin.trim();
            v.push(("MOONLUA_GAME_BIN", (!game.is_empty()).then(|| game.to_owned())));
            v.push(("MOONLUA_SELECT", Some("1".to_owned())));
            v.push(("MOONLUA_BACKEND", None));
        } else {
            v.push(("WGPU_BACKEND", None));
            v.push(("WGPU_PRESENT", None));
            v.push(("MOONLUA_FONT", None));
            v.push(("MOONLUA_REQUIRE_ASSETS", None));
            v.push(("MOONLUA_GAME_BIN", None));
            v.push(("MOONLUA_SELECT", None));
            // O mesmo executável (build com `wgpu-backend`) abre o jogo completo, nunca o host wgpu.
            v.push(("MOONLUA_BACKEND", Some("macroquad".to_owned())));
        }
        v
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

    /// Texto exibido no log/preview: `VAR=valor ... comando` (PLAY ou Select).
    fn command_line(&self, select: bool) -> String {
        let mut s = String::new();
        for (k, v) in self.env(select) {
            if k == "CARGO_TERM_COLOR" {
                continue;
            }
            if let Some(v) = v {
                s.push_str(&format!("{k}={v} "));
            }
        }
        s.push_str(self.command_for(select && self.target_uses_wgpu()).trim());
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

fn save_config(path: &Path, cfg: &Config) -> Result<(), String> {
    let text = toml::to_string_pretty(cfg).map_err(|e| tr!(cfg.language, "serialize: {e}", "serializar: {e}", "serializar: {e}"))?;
    let head = ts!(cfg.language, "# MoonLua Launcher — generated by the launcher. PLAY opens the full game (macroquad_command). Modes auto | vulkan | fallback | macroquad choose the backend of the dedicated wgpu Select button (wgpu_command); macroquad disables it.", "# MoonLua Launcher — gerado pelo launcher. JOGAR abre o jogo completo (macroquad_command). Os modos auto | vulkan | fallback | macroquad escolhem o backend do botão dedicado do Select em wgpu (wgpu_command); macroquad o desativa.", "# MoonLua Launcher — generado por el launcher. JUGAR abre el juego completo (macroquad_command). Los modos auto | vulkan | fallback | macroquad eligen el backend del botón dedicado del Select en wgpu (wgpu_command); macroquad lo desactiva.");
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
    session: String,
}

fn run_capture(cmd: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(cmd).args(args).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn probe_gpu() -> Probe {
    let mut p = Probe { session: std::env::var("XDG_SESSION_TYPE").unwrap_or_default(), ..Probe::default() };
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

#[derive(Clone, Default)]
struct Runtime {
    backend: String,
    adapter: String,
    note: String,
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
            Level::Info => CYAN,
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
    logo: Option<(egui::TextureHandle, Vec2)>,
    icon: Option<(egui::TextureHandle, Vec2)>,
    /// O jogo em `ready_dir` está pronto para abrir. Conferido ao abrir, ao trocar de pasta e depois de instalar.
    ready: Ready,
    ready_dir: PathBuf,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, cfg_path: PathBuf) -> Self {
        apply_theme(&cc.egui_ctx);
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
                    (Level::Info, ts!(lang0, "Select (wgpu) command updated to the main binary (cargo run --release --features wgpu-backend). PLAY keeps opening the full game with cargo run --release. Click Save Config to write it.", "Comando do Select (wgpu) atualizado para o binário principal (cargo run --release --features wgpu-backend). O JOGAR segue abrindo o jogo completo com cargo run --release. Clique em Salvar Config para gravar.", "Comando del Select (wgpu) actualizado al binario principal (cargo run --release --features wgpu-backend). JUGAR sigue abriendo el juego completo con cargo run --release. Haz clic en Guardar config para guardarlo.").to_owned())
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
            logo: load_tex(&cc.egui_ctx, "moonlua-logo", LOGO_PNG),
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

    /// Extrai backend/adaptador escolhidos pela engine e erros de superfície do log.
    fn inspect_line(&mut self, text: &str) {
        if let Some(rest) = text.split("[wgpu] backend escolhido:").nth(1) {
            let mut it = rest.split(" | ").map(str::trim);
            self.runtime = Some(Runtime {
                backend: it.next().unwrap_or_default().to_owned(),
                adapter: it.next().unwrap_or_default().to_owned(),
                note: it.next().unwrap_or_default().to_owned(),
            });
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

    /// `select = false`: PLAY (jogo completo). `select = true`: Character Select em wgpu (botão dedicado).
    fn play(&mut self, ctx: &egui::Context, select: bool) {
        if self.running() {
            return;
        }
        if self.installing() {
            self.notice = Some((Level::Warn, ts!(self.cfg.language, "Installation in progress: wait for it to finish (or cancel) before playing.", "Instalação em andamento: espere terminar (ou cancele) antes de jogar.", "Instalación en curso: espera a que termine (o cancela) antes de jugar.").to_owned()));
            return;
        }
        if select && !self.cfg.target_uses_wgpu() {
            self.notice = Some((Level::Warn, ts!(self.cfg.language, "The wgpu Select needs a wgpu mode (auto / vulkan / fallback) and a command with --features wgpu-backend (or the installed binary). PLAY opens the full game.", "O Select em wgpu precisa de um modo wgpu (auto / vulkan / fallback) e de um comando com --features wgpu-backend (ou do binário instalado). O JOGAR abre o jogo completo.", "El Select en wgpu necesita un modo wgpu (auto / vulkan / fallback) y un comando con --features wgpu-backend (o el binario instalado). JUGAR abre el juego completo.").to_owned()));
            return;
        }
        self.refresh_assets();
        if !self.ready.can_play() {
            let l = self.cfg.language;
            self.notice = Some((Level::Warn, self.ready.explain(l)));
            return;
        }
        let dir = self.project_path();
        let line = self.cfg.command_line(select);
        let args = split_args(self.cfg.command_for(select));
        let run_mode = if select { self.cfg.mode } else { Mode::Macroquad };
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
        for (k, v) in self.cfg.env(select) {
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
        if !game.join("Cargo.toml").is_file() {
            req.install_dir = game;
        }
        req.fetch = Fetch::Repair;
        req.assets_only = true;
        req.project_assets = false;
        self.start_request(req, ctx);
    }

    fn start_request(&mut self, req: Request, ctx: &egui::Context) {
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
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_max_width(560.0);
                ui.label(RichText::new(tr!(l, "{} in {}", "{} em {}", "{} en {}", req.target.label(), req.install_dir.display())).strong());
                ui.label(muted(tr!(l, "project: {}", "projeto: {}", "proyecto: {}", req.project.display())));
                if req.prebuilt {
                    ui.label(muted(ts!(l, "Prebuilt release: copies the game and the launcher, installs the assets, creates scripts/shortcut and updates launcher.toml (copy in launcher.toml.bak). Rust is not needed.", "Release pré-compilada: copia o jogo e o launcher, instala os assets, cria scripts/atalho e atualiza o launcher.toml (cópia em launcher.toml.bak). Não precisa do Rust.", "Release precompilada: copia el juego y el launcher, instala los assets, crea scripts/acceso directo y actualiza launcher.toml (copia en launcher.toml.bak). No necesita Rust.")));
                } else {
                    ui.label(muted(ts!(l, "Will run cargo build --release (game and, if checked, the wgpu target), copy binaries and assets, create scripts/shortcut and update launcher.toml (copy in launcher.toml.bak).", "Vai rodar cargo build --release (jogo e, se marcado, o alvo wgpu), copiar binários e assets, criar scripts/atalho e atualizar o launcher.toml (cópia em launcher.toml.bak).", "Ejecutará cargo build --release (juego y, si está marcado, el destino wgpu), copiará binarios y assets, creará scripts/acceso directo y actualizará launcher.toml (copia en launcher.toml.bak).")));
                    ui.label(RichText::new(ts!(l, "Never writes to: src/audio.rs, src/select_adapter/vfs.rs, src/main.rs, Cargo.toml and moonz_select/ (hash checked before and after).", "Nunca grava em: src/audio.rs, src/select_adapter/vfs.rs, src/main.rs, Cargo.toml e moonz_select/ (hash conferido antes e depois).", "Nunca escribe en: src/audio.rs, src/select_adapter/vfs.rs, src/main.rs, Cargo.toml y moonz_select/ (hash comprobado antes y después).")).color(GREEN).size(13.0));
                }
                if req.target != req.host && !req.prebuilt {
                    ui.label(RichText::new(ts!(l, "Other OS: cross build only if the rustup target + linker exist; otherwise it only prepares the folder, the assets and its launcher.toml.", "Outro SO: build cruzado só se rustup target + linker existirem; senão só prepara a pasta, os assets e o launcher.toml dela.", "Otro SO: compilación cruzada solo si existen el target de rustup y el linker; si no, solo prepara la carpeta, los assets y su launcher.toml.")).color(AMBER).size(13.0));
                }
                if inside {
                    ui.label(RichText::new(ts!(l, "The destination is inside the project folder. The protected files will be copied to backup-protegidos-<unix>/ first, and you must confirm below.", "O destino está dentro da pasta do projeto. Os arquivos protegidos serão copiados para backup-protegidos-<unix>/ antes, e você precisa confirmar abaixo.", "El destino está dentro de la carpeta del proyecto. Los archivos protegidos se copiarán antes a backup-protegidos-<unix>/ y debes confirmar abajo.")).color(AMBER).size(13.0));
                    ui.checkbox(&mut allow, ts!(l, "Allow installing inside the project (backup of the protected files)", "Permitir instalar dentro do projeto (backup dos protegidos)", "Permitir instalar dentro del proyecto (copia de los protegidos)"));
                }
                ui.horizontal(|ui| {
                    let ok = !inside || allow;
                    if ui.add_enabled(ok, egui::Button::new(RichText::new(ts!(l, "Install", "Instalar", "Instalar")).strong())).clicked() {
                        go = true;
                    }
                    if ui.button(ts!(l, "Cancel", "Cancelar", "Cancelar")).clicked() {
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
        show_tex(&self.logo, ui, 84.0);
        ui.label(RichText::new(ts!(l, "Install", "Instalar", "Instalar")).size(20.0).strong());
        ui.label(muted(ts!(l, "Installs the engine on this PC (or prepares the other OS's folder): checks rustc/cargo and libraries, builds, copies binaries and assets and updates launcher.toml. Progress and the log appear in the console below and in moonlua-launcher.log.", "Instala a engine neste PC (ou prepara a pasta do outro SO): verifica rustc/cargo e bibliotecas, compila, copia binários e assets e atualiza o launcher.toml. O progresso e o log aparecem no console abaixo e em moonlua-launcher.log.", "Instala el motor en este PC (o prepara la carpeta del otro SO): comprueba rustc/cargo y bibliotecas, compila, copia binarios y assets y actualiza launcher.toml. El progreso y el log aparecen en la consola de abajo y en moonlua-launcher.log.")));

        let cw = ((ui.available_width() - 20.0) / 2.0).max(260.0);
        ui.horizontal_top(|ui| {
            for t in Target::ALL {
                let is_sel = sel == t;
                let resp = ui
                    .allocate_ui_with_layout(Vec2::new(cw, 0.0), Layout::top_down(Align::LEFT), |ui| {
                        card_frame(if is_sel { CARD_HI } else { CARD }, if is_sel { PURPLE } else { BORDER })
                            .show(ui, |ui| {
                                ui.set_width(cw - 34.0);
                                ui.set_min_height(92.0);
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(t.label()).size(18.0).strong().color(if is_sel { CYAN } else { TEXT }));
                                    if t == host {
                                        pill(ui, GREEN, ts!(l, "CURRENT OS", "SO ATUAL", "SO ACTUAL"));
                                    } else {
                                        pill(ui, AMBER, ts!(l, "PREPARE (CROSS BUILD)", "PREPARAR (BUILD CRUZADO)", "PREPARAR (COMPILACIÓN CRUZADA)"));
                                    }
                                });
                                ui.label(muted(match t {
                                    Target::Linux => ts!(l, "rustc/cargo, ALSA, Vulkan/GL; installs to ~/.local/share/moonlua-engine; .desktop shortcut (application menu).", "rustc/cargo, ALSA, Vulkan/GL; instala em ~/.local/share/moonlua-engine; atalho .desktop (menu de aplicativos).", "rustc/cargo, ALSA, Vulkan/GL; instala en ~/.local/share/moonlua-engine; acceso .desktop (menú de aplicaciones)."),
                                    Target::Windows => ts!(l, "rustc/cargo, linker, Vulkan/DX12 driver; installs to %LOCALAPPDATA%\\MoonLua; .lnk shortcut (Desktop and Start Menu).", "rustc/cargo, linker, driver Vulkan/DX12; instala em %LOCALAPPDATA%\\MoonLua; atalho .lnk (Área de Trabalho e Menu Iniciar).", "rustc/cargo, linker, driver Vulkan/DX12; instala en %LOCALAPPDATA%\\MoonLua; acceso .lnk (Escritorio y menú Inicio)."),
                                }));
                            })
                            .response
                    })
                    .inner
                    .interact(Sense::click());
                if resp.clicked() && !busy {
                    self.cfg.install_target = Some(t);
                }
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(muted(tr!(l, "target: {} ({})", "alvo: {} ({})", "destino: {} ({})", sel.label(), if self.cfg.install_target.is_none() { ts!(l, "detected automatically", "detectado automaticamente", "detectado automáticamente") } else { ts!(l, "chosen by you", "escolhido por você", "elegido por ti") })));
            if self.cfg.install_target.is_some() && ui.small_button(ts!(l, "detect automatically", "detectar automaticamente", "detectar automáticamente")).clicked() && !busy {
                self.cfg.install_target = None;
            }
        });

        let default_dir = installer::default_install_dir(sel, host, &self.base_dir()).display().to_string();
        card_frame(CARD, BORDER).show(ui, |ui| {
            ui.set_width(ui.available_width() - 34.0);
            caption(ui, PURPLE, ts!(l, "Destination and options", "Destino e opções", "Destino y opciones"));
            ui.label(ts!(l, "Install folder", "Pasta de instalação", "Carpeta de instalación"));
            ui.horizontal(|ui| {
                ui.add_enabled(!busy, egui::TextEdit::singleline(&mut self.cfg.install_dir).desired_width(ui.available_width() - 90.0).hint_text(default_dir.as_str()));
                if ui.add_enabled(!busy, egui::Button::new(ts!(l, "Default", "Padrão", "Predeterminado"))).clicked() {
                    self.cfg.install_dir.clear();
                }
            });
            ui.add_enabled_ui(!busy, |ui| {
                ui.checkbox(&mut self.cfg.install_wgpu, ts!(l, "Build with the wgpu backend (--features wgpu-backend); if it fails, it falls back to the macroquad build on its own", "Compilar com o backend wgpu (--features wgpu-backend); se falhar, cai sozinho para o build macroquad", "Compilar con el backend wgpu (--features wgpu-backend); si falla, vuelve solo al build macroquad"));
                ui.checkbox(&mut self.cfg.install_shortcut, ts!(l, "Create a shortcut (.desktop on Linux, .lnk on Windows) in addition to the start script", "Criar atalho (.desktop no Linux, .lnk no Windows) além do script de início", "Crear acceso directo (.desktop en Linux, .lnk en Windows) además del script de inicio"));
                ui.checkbox(&mut self.cfg.install_fetch_assets, ts!(l, "Download the official funkin.assets from GitHub to assets/ if it is incomplete (about 1.3 GB)", "Baixar o funkin.assets oficial do GitHub para assets/ se ela estiver incompleta (cerca de 1,3 GB)", "Descargar el funkin.assets oficial de GitHub a assets/ si está incompleta (cerca de 1,3 GB)"));
                ui.checkbox(&mut self.cfg.install_full_pack, ts!(l, "Copy the full funkin.assets pack to dependencies/<name>/ (needed to play the FNF songs)", "Copiar o pacote funkin.assets completo para dependencies/<nome>/ (necessário para jogar as músicas do FNF)", "Copiar el paquete funkin.assets completo a dependencies/<nombre>/ (necesario para jugar las canciones de FNF)"));
                ui.checkbox(&mut self.cfg.install_project_assets, ts!(l, "Also copy the project's assets/", "Copiar também o assets/ do projeto", "Copiar también el assets/ del proyecto"));
                ui.label(ts!(l, "funkin.assets folder (empty = detect in dependencies/, assets/ and ~/funkin-assets-partial)", "Pasta do funkin.assets (vazio = detectar em dependencies/, assets/ e ~/funkin-assets-partial)", "Carpeta de funkin.assets (vacío = detectar en dependencies/, assets/ y ~/funkin-assets-partial)"));
                ui.add(egui::TextEdit::singleline(&mut self.cfg.pack_src).desired_width(f32::INFINITY).hint_text("/caminho/para/funkin.assets"));
                ui.horizontal(|ui| {
                    ui.label(ts!(l, "name in dependencies/", "nome em dependencies/", "nombre en dependencies/"));
                    ui.add(egui::TextEdit::singleline(&mut self.cfg.pack_name).desired_width(200.0));
                });
            });
        });

        ui.horizontal(|ui| {
            if busy {
                if ui.add(big_button(ts!(l, "CANCEL", "CANCELAR", "CANCELAR"), RED, Color32::BLACK)).clicked() {
                    self.cancel_install();
                }
            } else {
                if ui.add_enabled(!playing, big_button(ts!(l, "INSTALL", "INSTALAR", "INSTALAR"), PURPLE, Color32::WHITE)).clicked() {
                    self.inst_confirm = true;
                }
                if ui.add_enabled(!playing, big_button(ts!(l, "CHECK REQUIREMENTS", "VERIFICAR REQUISITOS", "VERIFICAR REQUISITOS"), CARD_HI, TEXT)).clicked() {
                    self.start_install(true, ctx);
                }
                if ui.add_enabled(!playing, big_button(ts!(l, "REPAIR ASSETS", "REPARAR ASSETS", "REPARAR ASSETS"), CARD_HI, TEXT)).on_hover_text(ts!(l, "Downloads the official funkin.assets again (about 1.3 GB) and replaces the files in assets/", "Baixa de novo o funkin.assets oficial (cerca de 1,3 GB) e troca os arquivos em assets/", "Descarga de nuevo el funkin.assets oficial (cerca de 1,3 GB) y reemplaza los archivos en assets/")).clicked() {
                    self.repair_assets(ctx);
                }
            }
        });
        if playing {
            ui.label(RichText::new(ts!(l, "Close the game before installing (a running .exe cannot be replaced).", "Feche o jogo antes de instalar (o .exe em uso não pode ser substituído).", "Cierra el juego antes de instalar (un .exe en uso no se puede reemplazar).")).color(AMBER).size(13.0));
        }

        let done = self.inst_steps.iter().filter(|s| !matches!(s, StepState::Pending | StepState::Running)).count();
        let frac = done as f32 / installer::STEP_COUNT as f32;
        card_frame(CARD, BORDER).show(ui, |ui| {
            ui.set_width(ui.available_width() - 34.0);
            ui.horizontal(|ui| {
                caption(ui, CYAN, ts!(l, "Steps", "Etapas", "Etapas"));
                if !self.inst_detail.is_empty() {
                    ui.label(muted(&self.inst_detail));
                }
            });
            ui.add(egui::ProgressBar::new(frac).show_percentage().animate(busy));
            for i in 0..installer::STEP_COUNT {
                let name = installer::step_name(l, i);
                let st = self.inst_steps.get(i).copied().unwrap_or(StepState::Pending);
                let (txt, col) = match st {
                    StepState::Pending => ("·", MUTED),
                    StepState::Running => (ts!(l, "RUNNING", "EM CURSO", "EN CURSO"), CYAN),
                    StepState::Ok => ("OK", GREEN),
                    StepState::Warn => (ts!(l, "WARNING", "AVISO", "AVISO"), AMBER),
                    StepState::Skipped => (ts!(l, "SKIPPED", "PULADO", "OMITIDO"), MUTED),
                    StepState::Failed => (ts!(l, "FAILED", "FALHOU", "FALLÓ"), RED),
                };
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{txt:<9}")).monospace().strong().color(col));
                    ui.label(RichText::new(format!("{}. {name}", i + 1)).color(if st == StepState::Pending { MUTED } else { TEXT }));
                });
            }
            if let Some(o) = &self.inst_last {
                let c = if !o.ok { RED } else if o.wgpu_fallback || o.assets_fallback { AMBER } else { GREEN };
                ui.label(RichText::new(&o.summary).color(c).strong());
            }
            if let (Some(t), Some(r)) = (self.cfg.last_install_unix, &self.cfg.last_install_result) {
                ui.label(muted(tr!(l, "last installation {}: {r}", "última instalação {}: {r}", "última instalación {}: {r}", ago(t, l))));
            }
        });
    }

    /// Estado do cartão de compatibilidade GL.
    fn gl_status(&self) -> (Level, String, String) {
        let l = self.cfg.language;
        if let Some(err) = &self.surface_error {
            return (
                Level::Bad,
                ts!(l, "GL/surface incompatible", "GL/superfície incompatível", "GL/superficie incompatible").to_owned(),
                tr!(l, "The current driver rejected the surface on the last run. Try vulkan or macroquad mode. Log: {err}", "O driver atual recusou a superfície na última execução. Tente o modo vulkan ou macroquad. Log: {err}", "El driver actual rechazó la superficie en la última ejecución. Prueba el modo vulkan o macroquad. Log: {err}"),
            );
        }
        if self.cfg.mode.uses_wgpu() && !self.cfg.target_uses_wgpu() {
            return (
                Level::Warn,
                ts!(l, "wgpu Select unavailable", "Select em wgpu indisponível", "Select en wgpu no disponible").to_owned(),
                ts!(l, "The Select command does not use wgpu-backend and does not read WGPU_*, so the wgpu Select button is disabled; PLAY opens the full game with macroquad's OpenGL. To test the wgpu Select, add --features wgpu-backend to the Select command (Options).", "O comando do Select não usa wgpu-backend e não lê WGPU_*, então o botão do Select em wgpu fica desativado; o JOGAR abre o jogo completo com o OpenGL do macroquad. Para testar o Select em wgpu, ponha --features wgpu-backend no comando do Select (Opções).", "El comando del Select no usa wgpu-backend y no lee WGPU_*, así que el botón del Select en wgpu queda desactivado; JUGAR abre el juego completo con el OpenGL de macroquad. Para probar el Select en wgpu, añade --features wgpu-backend al comando del Select (Opciones).").to_owned(),
            );
        }
        let gl_in_use = self.runtime.as_ref().is_some_and(|r| {
            let b = r.backend.to_lowercase();
            b == "gl" || b.contains("opengl") || b.contains(" gl") || b.starts_with("gl")
        });
        if gl_in_use {
            return (Level::Ok, ts!(l, "GL in use and working", "GL em uso e funcionando", "GL en uso y funcionando").to_owned(), ts!(l, "The engine opened the window with the GL backend on this run.", "A engine abriu a janela com o backend GL nesta execução.", "El motor abrió la ventana con el backend GL en esta ejecución.").to_owned());
        }
        let wants_gl = matches!(self.cfg.mode, Mode::Fallback);
        let vulkan_ok = !self.probe.vulkan.is_empty();
        if wants_gl && self.probe.done && !vulkan_ok {
            let mut msg = ts!(l, "Vulkan not detected: WGPU_BACKEND=vulkan,gl will fall back to GL, and surface compatibility is only confirmed when the window opens.", "Vulkan não detectado: WGPU_BACKEND=vulkan,gl vai cair no GL, e a compatibilidade com a superfície só é confirmada ao abrir a janela.", "Vulkan no detectado: WGPU_BACKEND=vulkan,gl caerá en GL, y la compatibilidad con la superficie solo se confirma al abrir la ventana.").to_owned();
            if self.probe.gl_renderer.is_none() {
                msg.push_str(ts!(l, " glxinfo missing/no GL: could not check the GL driver.", " glxinfo ausente/sem GL: não consegui verificar o driver GL.", " glxinfo ausente/sin GL: no pude comprobar el driver GL."));
            }
            if self.probe.session.eq_ignore_ascii_case("wayland") {
                msg.push_str(ts!(l, " Wayland session: GL depends on the driver's EGL.", " Sessão Wayland: o GL depende do EGL do driver.", " Sesión Wayland: GL depende del EGL del driver."));
            }
            return (Level::Warn, ts!(l, "GL may not be compatible", "GL pode não ser compatível", "GL puede no ser compatible").to_owned(), msg);
        }
        if wants_gl {
            return (
                Level::Info,
                ts!(l, "GL only as a reserve", "GL só como reserva", "GL solo como reserva").to_owned(),
                ts!(l, "Vulkan detected; GL only kicks in if Vulkan fails. If GL is not compatible with the surface, the log will warn here.", "Vulkan detectado; o GL só entra se o Vulkan falhar. Se o GL não for compatível com a superfície, o log avisará aqui.", "Vulkan detectado; GL solo entra si Vulkan falla. Si GL no es compatible con la superficie, el log avisará aquí.").to_owned(),
            );
        }
        if matches!(self.cfg.mode, Mode::Macroquad) {
            return (Level::Info, ts!(l, "Not applicable", "Não se aplica", "No aplica").to_owned(), ts!(l, "The default game (macroquad) uses its own OpenGL and does not receive WGPU_BACKEND.", "O jogo padrão (macroquad) usa o próprio OpenGL e não recebe WGPU_BACKEND.", "El juego predeterminado (macroquad) usa su propio OpenGL y no recibe WGPU_BACKEND.").to_owned());
        }
        (Level::Info, ts!(l, "No warning", "Sem aviso", "Sin aviso").to_owned(), ts!(l, "This mode does not ask for GL; no surface conflict recorded.", "Este modo não pede GL; nenhum conflito de superfície registrado.", "Este modo no pide GL; ningún conflicto de superficie registrado.").to_owned())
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
    if o.wgpu_fallback && cfg.mode != Mode::Macroquad {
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

fn apply_theme(ctx: &egui::Context) {
    let mut v = egui::Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = CARD;
    v.extreme_bg_color = Color32::from_rgb(0x05, 0x04, 0x0a);
    v.faint_bg_color = SURFACE;
    v.override_text_color = Some(TEXT);
    v.hyperlink_color = CYAN;
    v.selection.bg_fill = PURPLE.gamma_multiply(0.45);
    v.selection.stroke = Stroke::new(1.0_f32, CYAN);
    let r = CornerRadius::same(8);
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.corner_radius = r;
    }
    v.widgets.inactive.bg_fill = CARD_HI;
    v.widgets.inactive.weak_bg_fill = CARD_HI;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    v.widgets.hovered.bg_fill = Color32::from_rgb(0x2a, 0x23, 0x4a);
    v.widgets.hovered.weak_bg_fill = Color32::from_rgb(0x2a, 0x23, 0x4a);
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, PURPLE);
    v.widgets.active.bg_stroke = Stroke::new(1.0_f32, CYAN);
    ctx.set_visuals(v);
    ctx.style_mut(|s| {
        s.interaction.selectable_labels = false;
        s.spacing.item_spacing = Vec2::new(10.0, 10.0);
        s.spacing.button_padding = Vec2::new(12.0, 7.0);
        s.text_styles.insert(TextStyle::Heading, FontId::proportional(22.0));
        s.text_styles.insert(TextStyle::Body, FontId::proportional(15.0));
        s.text_styles.insert(TextStyle::Button, FontId::proportional(15.0));
        s.text_styles.insert(TextStyle::Small, FontId::proportional(12.5));
        s.text_styles.insert(TextStyle::Monospace, FontId::monospace(13.0));
    });
}

fn card_frame(fill: Color32, stroke: Color32) -> Frame {
    Frame::new().fill(fill).stroke(Stroke::new(1.0_f32, stroke)).corner_radius(CornerRadius::same(12)).inner_margin(Margin::same(16))
}

fn muted(t: impl Into<String>) -> RichText {
    RichText::new(t.into()).color(MUTED).size(13.0)
}

fn caption(ui: &mut egui::Ui, accent: Color32, t: &str) {
    ui.label(RichText::new(t.to_uppercase()).color(accent).size(12.0).strong());
}

fn pill(ui: &mut egui::Ui, color: Color32, text: &str) {
    Frame::new()
        .fill(color.gamma_multiply(0.16))
        .stroke(Stroke::new(1.0_f32, color.gamma_multiply(0.7)))
        .corner_radius(CornerRadius::same(20))
        .inner_margin(Margin::symmetric(10, 3))
        .show(ui, |ui| {
            ui.label(RichText::new(text).color(color).size(12.5).strong());
        });
}

fn big_button(text: &str, fill: Color32, fg: Color32) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text).size(18.0).strong().color(fg))
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, fill.gamma_multiply(1.3)))
        .corner_radius(CornerRadius::same(12))
        .min_size(Vec2::new(200.0, 54.0))
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain_events(ctx);
        let l = self.cfg.language;
        let mut new_lang: Option<Lang> = None;
        let running = self.running();
        let dirty = self.cfg != self.saved;

        // ── barra superior ──
        egui::TopBottomPanel::top("top")
            .exact_height(52.0)
            .frame(Frame::new().fill(SURFACE).stroke(Stroke::new(1.0_f32, BORDER)).inner_margin(Margin::symmetric(18, 8)))
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    show_tex(&self.icon, ui, 30.0);
                    ui.label(RichText::new("MOONLUA").size(22.0).strong().color(PURPLE));
                    ui.label(RichText::new("LAUNCHER").size(22.0).strong().color(CYAN));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        // Language selector (applies immediately, saved in launcher.toml).
                        for lg in Lang::ALL.iter().rev() {
                            let sel = self.cfg.language == *lg;
                            if ui.selectable_label(sel, RichText::new(lg.short()).strong().color(if sel { CYAN } else { TEXT })).on_hover_text(lg.name()).clicked() {
                                new_lang = Some(*lg);
                            }
                        }
                        ui.add_space(8.0);
                        if self.installing() {
                            pill(ui, CYAN, ts!(l, "INSTALLING", "INSTALANDO", "INSTALANDO"));
                        } else if running {
                            pill(ui, GREEN, ts!(l, "RUNNING", "EM EXECUÇÃO", "EN EJECUCIÓN"));
                        } else {
                            pill(ui, MUTED, ts!(l, "STOPPED", "PARADO", "DETENIDO"));
                        }
                        if dirty {
                            pill(ui, AMBER, ts!(l, "UNSAVED CHANGES", "ALTERAÇÕES NÃO SALVAS", "CAMBIOS SIN GUARDAR"));
                        }
                    });
                });
            });

        if let Some(lg) = new_lang {
            self.set_language(lg);
        }

        // ── barra lateral ──
        egui::SidePanel::left("side")
            .exact_width(170.0)
            .resizable(false)
            .frame(Frame::new().fill(SURFACE).stroke(Stroke::new(1.0_f32, BORDER)).inner_margin(Margin::same(14)))
            .show(ctx, |ui| {
                for (p, name) in [(Page::Home, ts!(l, "Home", "Início", "Inicio")), (Page::Install, ts!(l, "Install", "Instalar", "Instalar")), (Page::Options, ts!(l, "Options", "Opções", "Opciones"))] {
                    let sel = self.page == p;
                    let b = egui::Button::new(RichText::new(name).size(16.0).strong().color(if sel { CYAN } else { TEXT }))
                        .fill(if sel { CARD_HI } else { Color32::TRANSPARENT })
                        .stroke(Stroke::new(1.0_f32, if sel { PURPLE } else { Color32::TRANSPARENT }))
                        .min_size(Vec2::new(ui.available_width(), 38.0));
                    if ui.add(b).clicked() {
                        self.page = p;
                    }
                }
                ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                    ui.label(muted("by moonzuw"));
                    ui.label(muted(tr!(l, "current mode: {}", "modo atual: {}", "modo actual: {}", self.cfg.mode.id())));
                });
            });

        // ── console (log em tempo real) ──
        egui::TopBottomPanel::bottom("console")
            .resizable(true)
            .default_height(190.0)
            .min_height(120.0)
            .frame(Frame::new().fill(Color32::from_rgb(0x05, 0x04, 0x0a)).stroke(Stroke::new(1.0_f32, BORDER)).inner_margin(Margin::same(12)))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    caption(ui, CYAN, "Console");
                    ui.label(muted(tr!(l, "{} lines", "{} linhas", "{} líneas", self.log.len())));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.small_button(ts!(l, "Clear", "Limpar", "Limpiar")).clicked() {
                            self.log.clear();
                        }
                    });
                });
                egui::ScrollArea::vertical().stick_to_bottom(true).auto_shrink([false, false]).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    if self.log.is_empty() {
                        ui.label(muted(ts!(l, "Nothing has run yet. The command and its output appear here.", "Nada executado ainda. O comando e a saída aparecem aqui.", "Nada ejecutado todavía. El comando y su salida aparecen aquí.")));
                    }
                    for (k, t) in &self.log {
                        let c = match k {
                            Kind::Cmd => CYAN,
                            Kind::Out => TEXT,
                            Kind::Warn => AMBER,
                            Kind::Err => RED,
                            Kind::Sys => PURPLE,
                        };
                        ui.label(RichText::new(t).monospace().color(c));
                    }
                });
            });

        self.confirm_window(ctx);

        // ── conteúdo ──
        egui::CentralPanel::default().frame(Frame::new().fill(BG).inner_margin(Margin::same(20))).show(ctx, |ui| {
            if let Some((lvl, msg)) = self.notice.clone() {
                Frame::new()
                    .fill(lvl.color().gamma_multiply(0.12))
                    .stroke(Stroke::new(1.0_f32, lvl.color().gamma_multiply(0.6)))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(&msg).color(lvl.color()));
                            if ui.small_button(ts!(l, "close", "fechar", "cerrar")).clicked() {
                                self.notice = None;
                            }
                        });
                    });
            }
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| match self.page {
                Page::Home => self.home(ui, ctx),
                Page::Install => self.install_page(ui, ctx),
                Page::Options => self.options(ui),
            });
        });

        if running || self.installing() {
            ctx.request_repaint_after(Duration::from_millis(500));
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

impl App {
    fn home(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let l = self.cfg.language;
        card_frame(CARD, BORDER).show(ui, |ui| {
            ui.set_width(ui.available_width() - 34.0);
            ui.horizontal(|ui| {
                show_tex(&self.logo, ui, 110.0);
                ui.vertical(|ui| {
                    ui.label(RichText::new("MoonLua Launcher").size(26.0).strong().color(CYAN));
                    ui.label(muted(ts!(l, "Friday Night Funkin' engine in Rust · by moonzuw", "Engine de Friday Night Funkin' em Rust · by moonzuw", "Motor de Friday Night Funkin' en Rust · by moonzuw")));
                    ui.label(muted(ts!(l, "PLAY opens the full game (main menu, options, gameplay and results). The wgpu Character Select only opens from its own button. Open Install to set the engine up on this PC.", "JOGAR abre o jogo completo (menu principal, opções, gameplay e resultados). O Character Select em wgpu só abre pelo botão dele. Abra Instalar para configurar a engine neste PC.", "JUGAR abre el juego completo (menú principal, opciones, gameplay y resultados). El Character Select en wgpu solo se abre con su propio botón. Abre Instalar para configurar el motor en este PC.")));
                });
            });
        });
        ui.label(RichText::new(ts!(l, "Status", "Status", "Estado")).size(20.0).strong());
        let (gl_lvl, gl_title, gl_msg) = self.gl_status();
        let probe = self.probe.clone();
        let runtime = self.runtime.clone();
        let cfg = self.cfg.clone();
        let w = ((ui.available_width() - 20.0) / 3.0).max(180.0);

        ui.horizontal_top(|ui| {
            // Card 1: GPU / backend
            ui.allocate_ui_with_layout(Vec2::new(w, 0.0), Layout::top_down(Align::LEFT), |ui| {
                card_frame(CARD, BORDER).show(ui, |ui| {
                    ui.set_width(w - 34.0);
                    ui.set_min_height(150.0);
                    caption(ui, PURPLE, "GPU / backend");
                    let name = runtime
                        .as_ref()
                        .filter(|r| !r.adapter.is_empty())
                        .map(|r| r.adapter.clone())
                        .or_else(|| probe.vulkan.first().cloned())
                        .or_else(|| probe.pci.first().cloned());
                    match name {
                        Some(n) => ui.label(RichText::new(n).size(17.0).strong()),
                        None if !probe.done => ui.label(muted(ts!(l, "detecting…", "detectando…", "detectando…"))),
                        None => ui.label(RichText::new(ts!(l, "GPU not detected", "GPU não detectada", "GPU no detectada")).size(17.0).strong().color(AMBER)),
                    };
                    if let Some(r) = &runtime {
                        ui.label(RichText::new(format!("backend: {}", r.backend)).color(CYAN));
                        if !r.note.is_empty() {
                            ui.label(muted(&r.note));
                        }
                    } else {
                        if cfg.target_uses_wgpu() {
                            ui.label(muted(ts!(l, "backend: set when the engine opens", "backend: definido ao abrir a engine", "backend: se define al abrir el motor")));
                        } else {
                            ui.label(RichText::new("backend: OpenGL (macroquad)").color(CYAN));
                            ui.label(muted(ts!(l, "The default game ignores WGPU_*", "O jogo padrão ignora WGPU_*", "El juego predeterminado ignora WGPU_*")));
                        }
                    }
                    if probe.done {
                        if !probe.vulkan.is_empty() {
                            ui.label(RichText::new(tr!(l, "Vulkan: OK ({} device(s))", "Vulkan: OK ({} dispositivo(s))", "Vulkan: OK ({} dispositivo(s))", probe.vulkan.len())).color(GREEN).size(13.0));
                        } else if probe.vulkan_tool {
                            ui.label(RichText::new(ts!(l, "Vulkan: no devices", "Vulkan: sem dispositivos", "Vulkan: sin dispositivos")).color(AMBER).size(13.0));
                        } else {
                            ui.label(RichText::new(ts!(l, "Vulkan: vulkaninfo missing", "Vulkan: vulkaninfo ausente", "Vulkan: vulkaninfo ausente")).color(AMBER).size(13.0));
                        }
                        match &probe.gl_renderer {
                            Some(g) => ui.label(muted(format!("GL: {g}"))),
                            None => ui.label(muted(ts!(l, "GL: not checked (glxinfo)", "GL: não verificado (glxinfo)", "GL: no comprobado (glxinfo)"))),
                        };
                    }
                });
            });

            // Card 2: último modo
            ui.allocate_ui_with_layout(Vec2::new(w, 0.0), Layout::top_down(Align::LEFT), |ui| {
                card_frame(CARD, BORDER).show(ui, |ui| {
                    ui.set_width(w - 34.0);
                    ui.set_min_height(150.0);
                    caption(ui, CYAN, ts!(l, "Last mode run", "Último modo executado", "Último modo ejecutado"));
                    match cfg.last_mode {
                        Some(m) => {
                            ui.label(RichText::new(m.id().to_uppercase()).size(26.0).strong().color(CYAN));
                            if let Some(t) = cfg.last_run_unix {
                                ui.label(muted(ago(t, l)));
                            }
                            if let Some(r) = &cfg.last_result {
                                let ok = r.contains("exit status: 0") || r.contains("exit code: 0");
                                let c = if r == "running" || r == "em execução" { CYAN } else if ok { GREEN } else { AMBER };
                                let shown = if r == "running" || r == "em execução" { ts!(l, "running", "em execução", "en ejecución").to_owned() } else { r.clone() };
                                ui.label(RichText::new(tr!(l, "result: {shown}", "resultado: {shown}", "resultado: {shown}")).color(c).size(13.0));
                            }
                        }
                        None => {
                            ui.label(RichText::new("—").size(26.0).strong());
                            ui.label(muted(ts!(l, "not run by this launcher yet", "ainda não executou por este launcher", "aún no se ejecutó con este launcher")));
                        }
                    }
                });
            });

            // Card 3: compatibilidade GL
            ui.allocate_ui_with_layout(Vec2::new(w, 0.0), Layout::top_down(Align::LEFT), |ui| {
                card_frame(CARD, gl_lvl.color().gamma_multiply(0.55)).show(ui, |ui| {
                    ui.set_width(w - 34.0);
                    ui.set_min_height(150.0);
                    caption(ui, gl_lvl.color(), "WGPU_BACKEND=gl");
                    ui.label(RichText::new(gl_title).size(17.0).strong().color(gl_lvl.color()));
                    ui.label(muted(gl_msg));
                });
            });
        });

        let assets = self.assets.clone();
        let missing = assets.iter().filter(|a| !a.ok).count();
        let acc = if missing == 0 { GREEN } else { AMBER };
        card_frame(CARD, acc.gamma_multiply(0.5)).show(ui, |ui| {
            ui.set_width(ui.available_width() - 34.0);
            ui.horizontal(|ui| {
                caption(ui, acc, ts!(l, "Select assets", "Assets do Select", "Assets del Select"));
                if missing == 0 {
                    pill(ui, GREEN, ts!(l, "NO FALLBACK", "SEM FALLBACK", "SIN FALLBACK"));
                } else {
                    pill(ui, AMBER, &tr!(l, "{missing} MISSING: FALLBACK ACTIVE", "{missing} FALTANDO: FALLBACK ATIVO", "{missing} FALTAN: FALLBACK ACTIVO"));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.small_button(ts!(l, "Recheck", "Reverificar", "Reverificar")).clicked() {
                        self.refresh_assets();
                    }
                });
            });
            for a in &assets {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(if a.ok { "OK" } else { ts!(l, "MISSING", "FALTA", "FALTA") }).strong().color(if a.ok { GREEN } else { AMBER }).monospace());
                    ui.label(RichText::new(&a.label).strong());
                    ui.label(muted(&a.detail));
                });
            }
        });

        ui.add_space(6.0);
        ui.label(RichText::new(ts!(l, "Character Select backend (wgpu)", "Backend do Character Select (wgpu)", "Backend del Character Select (wgpu)")).size(20.0).strong());
        let cw = ((ui.available_width() - 30.0) / 4.0).max(150.0);
        ui.horizontal_top(|ui| {
            for m in Mode::ALL {
                let sel = self.cfg.mode == m;
                let resp = ui
                    .allocate_ui_with_layout(Vec2::new(cw, 0.0), Layout::top_down(Align::LEFT), |ui| {
                        card_frame(if sel { CARD_HI } else { CARD }, if sel { PURPLE } else { BORDER })
                            .show(ui, |ui| {
                                ui.set_width(cw - 34.0);
                                ui.set_min_height(104.0);
                                ui.label(RichText::new(m.id()).size(18.0).strong().color(if sel { CYAN } else { TEXT }));
                                ui.label(muted(m.desc(l)));
                            })
                            .response
                    })
                    .inner
                    .interact(Sense::click());
                if resp.clicked() {
                    self.cfg.mode = m;
                }
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
            }
        });

        ui.add_space(6.0);
        if self.ready_dir != self.project_path() {
            self.refresh_assets();
        }
        let start = ready::start_button(&self.ready, self.installing());
        if start != ready::Start::Shown && !self.running() {
            self.not_ready(ui, ctx, start);
        }
        ui.horizontal(|ui| {
            let running = self.running();
            if running {
                let label = if self.stop_requested { ts!(l, "FORCE", "FORÇAR", "FORZAR") } else { ts!(l, "STOP", "PARAR", "DETENER") };
                if ui.add(big_button(label, RED, Color32::BLACK)).clicked() {
                    self.stop();
                }
            } else if start == ready::Start::Shown {
                if ui.add(big_button(ts!(l, "PLAY", "JOGAR", "JUGAR"), PURPLE, Color32::WHITE)).clicked() {
                    self.play(ctx, false);
                }
                // O Select em wgpu só abre por este botão (ou por `--select` / `MOONLUA_SELECT=1` na engine).
                let select_ok = self.cfg.target_uses_wgpu();
                let resp = ui.add_enabled(select_ok, big_button(ts!(l, "CHARACTER SELECT (WGPU)", "CHARACTER SELECT (WGPU)", "CHARACTER SELECT (WGPU)"), CARD_HI, CYAN));
                let resp = if select_ok {
                    resp
                } else {
                    resp.on_disabled_hover_text(ts!(l, "Needs a wgpu mode (auto / vulkan / fallback) and a command with --features wgpu-backend.", "Precisa de um modo wgpu (auto / vulkan / fallback) e de um comando com --features wgpu-backend.", "Necesita un modo wgpu (auto / vulkan / fallback) y un comando con --features wgpu-backend."))
                };
                if resp.clicked() {
                    self.play(ctx, true);
                }
            }
            if ui.add(big_button(ts!(l, "SAVE CONFIG", "SALVAR CONFIG", "GUARDAR CONFIG"), CYAN, Color32::BLACK)).clicked() {
                self.save();
            }
            if ui.add(big_button(ts!(l, "OPEN LOGS", "ABRIR LOGS", "ABRIR LOGS"), CARD_HI, TEXT)).clicked() {
                self.open_logs();
            }
        });

        card_frame(Color32::from_rgb(0x0a, 0x09, 0x14), BORDER).show(ui, |ui| {
            ui.set_width(ui.available_width() - 34.0);
            caption(ui, MUTED, ts!(l, "Command", "Comando", "Comando"));
            ui.label(RichText::new(format!("{}: {}", ts!(l, "PLAY", "JOGAR", "JUGAR"), self.cfg.command_line(false))).monospace().color(CYAN));
            if self.cfg.target_uses_wgpu() {
                ui.label(RichText::new(format!("SELECT: {}", self.cfg.command_line(true))).monospace().color(CYAN));
            }
            ui.label(muted(tr!(l, "in {}", "em {}", "en {}", self.project_path().display())));
            if self.cfg.mode.uses_wgpu() && !self.cfg.target_uses_wgpu() {
                ui.label(
                    RichText::new(ts!(l, "Target without wgpu-backend: the wgpu Select button is disabled and WGPU_BACKEND, WGPU_PRESENT and MOONLUA_FONT are not sent. PLAY still opens the full game.", "Alvo sem wgpu-backend: o botão do Select em wgpu fica desativado e WGPU_BACKEND, WGPU_PRESENT e MOONLUA_FONT não são enviados. O JOGAR continua abrindo o jogo completo.", "Destino sin wgpu-backend: el botón del Select en wgpu queda desactivado y WGPU_BACKEND, WGPU_PRESENT y MOONLUA_FONT no se envían. JUGAR sigue abriendo el juego completo."))
                        .color(AMBER)
                        .size(13.0),
                );
            }
            let game = self.project_path();
            if !game.join("Cargo.toml").exists() && !installer::is_prebuilt(&game, Target::host()) {
                ui.label(RichText::new(ts!(l, "Cargo.toml not found in that folder: adjust project_dir in Options.", "Cargo.toml não encontrado nessa pasta: ajuste project_dir em Opções.", "Cargo.toml no encontrado en esa carpeta: ajusta project_dir en Opciones.")).color(AMBER).size(13.0));
            }
        });
    }

    /// No lugar do JOGAR enquanto o jogo não está pronto: o que falta e como resolver, ou o progresso.
    fn not_ready(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, start: ready::Start) {
        let l = self.cfg.language;
        let working = start == ready::Start::Working;
        card_frame(CARD, if working { CYAN } else { AMBER }).show(ui, |ui| {
            ui.set_width(ui.available_width() - 34.0);
            if working {
                caption(ui, CYAN, ts!(l, "Installing", "Instalando", "Instalando"));
                let done = self.inst_steps.iter().filter(|s| !matches!(s, StepState::Pending | StepState::Running)).count();
                ui.add(egui::ProgressBar::new(done as f32 / installer::STEP_COUNT as f32).show_percentage().animate(true));
                ui.label(muted(&self.inst_detail));
                if ui.add(big_button(ts!(l, "CANCEL", "CANCELAR", "CANCELAR"), RED, Color32::BLACK)).clicked() {
                    self.cancel_install();
                }
                return;
            }
            caption(ui, AMBER, ts!(l, "Not ready to play", "Ainda não está pronto para jogar", "Aún no está listo para jugar"));
            ui.label(RichText::new(self.ready.explain(l)).color(AMBER));
            ui.horizontal(|ui| {
                if ui.add(big_button(ts!(l, "INSTALL", "INSTALAR", "INSTALAR"), PURPLE, Color32::WHITE)).clicked() {
                    self.page = Page::Install;
                    self.inst_confirm = true;
                }
                // Sem o jogo, os assets sozinhos não resolvem.
                if self.ready.game && ui.add(big_button(ts!(l, "REPAIR ASSETS", "REPARAR ASSETS", "REPARAR ASSETS"), CARD_HI, TEXT)).clicked() {
                    self.repair_assets(ctx);
                }
            });
        });
    }

    fn options(&mut self, ui: &mut egui::Ui) {
        let l = self.cfg.language;
        ui.label(RichText::new(ts!(l, "Options", "Opções", "Opciones")).size(20.0).strong());

        card_frame(CARD, BORDER).show(ui, |ui| {
            ui.set_width(ui.available_width() - 34.0);
            caption(ui, PURPLE, "WGPU_PRESENT");
            ui.label(muted(ts!(l, "wgpu presentation mode. Empty = default (fifo). Only sent if the command has --features wgpu-backend; the default game (cargo run --release) ignores it.", "Modo de apresentação do wgpu. Vazio = padrão (fifo). Só é enviado se o comando tiver --features wgpu-backend; o jogo padrão (cargo run --release) ignora.", "Modo de presentación de wgpu. Vacío = predeterminado (fifo). Solo se envía si el comando tiene --features wgpu-backend; el juego predeterminado (cargo run --release) lo ignora.")));
            ui.horizontal_wrapped(|ui| {
                for p in Present::ALL {
                    ui.selectable_value(&mut self.cfg.present, p, p.label(l));
                }
            });
        });

        card_frame(CARD, BORDER).show(ui, |ui| {
            ui.set_width(ui.available_width() - 34.0);
            caption(ui, PURPLE, ts!(l, "MOONLUA_FONT (optional)", "MOONLUA_FONT (opcional)", "MOONLUA_FONT (opcional)"));
            ui.label(muted(ts!(l, ".ttf/.otf file. Empty = the variable is not set. Only sent with wgpu-backend in the command.", "Arquivo .ttf/.otf. Vazio = não define a variável. Só é enviado com wgpu-backend no comando.", "Archivo .ttf/.otf. Vacío = no define la variable. Solo se envía con wgpu-backend en el comando.")));
            ui.add(egui::TextEdit::singleline(&mut self.cfg.font).desired_width(f32::INFINITY).hint_text("/caminho/para/fonte.ttf"));
            let f = self.cfg.font.trim();
            if !f.is_empty() && !Path::new(f).exists() {
                ui.label(RichText::new(ts!(l, "file does not exist", "arquivo não existe", "el archivo no existe")).color(AMBER).size(13.0));
            }
            ui.checkbox(&mut self.cfg.require_assets, ts!(l, "Require assets (MOONLUA_REQUIRE_ASSETS=1): the wgpu target aborts instead of using the fallback", "Exigir assets (MOONLUA_REQUIRE_ASSETS=1): o alvo wgpu aborta em vez de usar fallback", "Exigir assets (MOONLUA_REQUIRE_ASSETS=1): el destino wgpu aborta en lugar de usar el fallback"));
        });

        card_frame(CARD, BORDER).show(ui, |ui| {
            ui.set_width(ui.available_width() - 34.0);
            caption(ui, PURPLE, ts!(l, "Project and commands", "Projeto e comandos", "Proyecto y comandos"));
            ui.label(muted(ts!(l, "Engine folder (relative to launcher.toml) and the command of each run. PLAY: the full game (macroquad). Character Select (wgpu) button: wgpu backend in the main binary, started with MOONLUA_SELECT=1 (modes auto/vulkan/fallback; macroquad mode disables it). WGPU_*, MOONLUA_FONT and MOONLUA_REQUIRE_ASSETS are only sent to the Select, and only with --features wgpu-backend in its command.", "Pasta da engine (relativa ao launcher.toml) e o comando de cada execução. JOGAR: o jogo completo (macroquad). Botão do Character Select (wgpu): backend wgpu no binário principal, iniciado com MOONLUA_SELECT=1 (modos auto/vulkan/fallback; o modo macroquad o desativa). WGPU_*, MOONLUA_FONT e MOONLUA_REQUIRE_ASSETS só vão para o Select, e só com --features wgpu-backend no comando dele.", "Carpeta del motor (relativa a launcher.toml) y el comando de cada ejecución. JUGAR: el juego completo (macroquad). Botón del Character Select (wgpu): backend wgpu en el binario principal, iniciado con MOONLUA_SELECT=1 (modos auto/vulkan/fallback; el modo macroquad lo desactiva). WGPU_*, MOONLUA_FONT y MOONLUA_REQUIRE_ASSETS solo van al Select, y solo con --features wgpu-backend en su comando.")));
            ui.label("project_dir");
            ui.add(egui::TextEdit::singleline(&mut self.cfg.project_dir).desired_width(f32::INFINITY));
            ui.label(ts!(l, "Command for the wgpu Select button (auto / vulkan / fallback modes)", "Comando do botão do Select em wgpu (modos auto / vulkan / fallback)", "Comando del botón del Select en wgpu (modos auto / vulkan / fallback)"));
            ui.add(egui::TextEdit::singleline(&mut self.cfg.wgpu_command).desired_width(f32::INFINITY).font(TextStyle::Monospace));
            ui.label(ts!(l, "Command for PLAY (full game, macroquad)", "Comando do JOGAR (jogo completo, macroquad)", "Comando de JUGAR (juego completo, macroquad)"));
            ui.add(egui::TextEdit::singleline(&mut self.cfg.macroquad_command).desired_width(f32::INFINITY).font(TextStyle::Monospace));
            ui.horizontal(|ui| {
                if ui.button(ts!(l, "Restore default commands", "Restaurar comandos padrão", "Restaurar comandos predeterminados")).clicked() {
                    let d = Config::default();
                    self.cfg.wgpu_command = d.wgpu_command;
                    self.cfg.macroquad_command = d.macroquad_command;
                }
            });
        });

        ui.horizontal(|ui| {
            if ui.add(big_button(ts!(l, "SAVE CONFIG", "SALVAR CONFIG", "GUARDAR CONFIG"), CYAN, Color32::BLACK)).clicked() {
                self.save();
            }
            ui.label(muted(tr!(l, "file: {}", "arquivo: {}", "archivo: {}", self.cfg_path.display())));
        });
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
        .unwrap_or_else(|| PathBuf::from("launcher.toml"));
    let mut viewport = egui::ViewportBuilder::default().with_title("MoonLua Launcher").with_inner_size([1120.0, 780.0]).with_min_inner_size([900.0, 620.0]);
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

    fn get(c: &Config, select: bool, k: &str) -> Option<String> {
        c.env(select).into_iter().find(|(n, _)| *n == k).and_then(|(_, v)| v)
    }

    const WGPU_VARS: [&str; 6] = ["WGPU_BACKEND", "WGPU_PRESENT", "MOONLUA_FONT", "MOONLUA_REQUIRE_ASSETS", "MOONLUA_GAME_BIN", "MOONLUA_SELECT"];

    #[test]
    fn play_always_opens_the_full_game_in_every_mode() {
        // O padrão novo: o PLAY nunca recebe WGPU_* nem MOONLUA_SELECT e fixa MOONLUA_BACKEND=macroquad,
        // seja qual for o modo e mesmo com tudo configurado.
        for mode in Mode::ALL {
            let c = Config { mode, present: Present::Mailbox, font: "/tmp/f.ttf".into(), require_assets: true, game_bin: "x".into(), ..Config::default() };
            for k in WGPU_VARS {
                assert_eq!(get(&c, false, k), None, "{mode:?} {k}");
            }
            assert_eq!(get(&c, false, "MOONLUA_BACKEND").as_deref(), Some("macroquad"), "{mode:?}");
            assert_eq!(c.command_for(false), "cargo run --release", "{mode:?}");
            let line = c.command_line(false);
            assert!(line.starts_with("MOONLUA_BACKEND=macroquad cargo run --release"), "{line}");
            assert!(!line.contains("MOONLUA_SELECT") && !line.contains("WGPU_") && !line.contains("--features"), "{line}");
        }
    }

    #[test]
    fn select_button_sends_the_wgpu_env_and_asks_for_the_select_explicitly() {
        let mut c = Config::default();
        assert_eq!(c.command_for(true), "cargo run --release --features wgpu-backend");
        assert!(c.target_uses_wgpu());
        // Auto: pede o Select, sem forçar backend; nunca MOONLUA_BACKEND=macroquad (ele venceria o pedido).
        assert_eq!(get(&c, true, "MOONLUA_SELECT").as_deref(), Some("1"));
        assert_eq!(get(&c, true, "MOONLUA_BACKEND"), None);
        assert_eq!(get(&c, true, "WGPU_BACKEND"), None);
        c.mode = Mode::Vulkan;
        assert_eq!(get(&c, true, "WGPU_BACKEND").as_deref(), Some("vulkan"));
        c.mode = Mode::Fallback;
        c.present = Present::Mailbox;
        c.font = " /tmp/f.ttf ".into();
        c.require_assets = true;
        assert_eq!(get(&c, true, "WGPU_BACKEND").as_deref(), Some("vulkan,gl"));
        assert_eq!(get(&c, true, "WGPU_PRESENT").as_deref(), Some("mailbox"));
        assert_eq!(get(&c, true, "MOONLUA_FONT").as_deref(), Some("/tmp/f.ttf"));
        assert_eq!(get(&c, true, "MOONLUA_REQUIRE_ASSETS").as_deref(), Some("1"));
        assert!(c.command_line(true).starts_with("WGPU_BACKEND=vulkan,gl WGPU_PRESENT=mailbox "), "{}", c.command_line(true));
        assert!(c.command_line(true).contains("MOONLUA_SELECT=1") && c.command_line(true).ends_with("cargo run --release --features wgpu-backend"));
        // O PLAY da mesma configuração continua sem nada disso.
        assert_eq!(get(&c, false, "MOONLUA_SELECT"), None);
        assert_eq!(get(&c, false, "WGPU_BACKEND"), None);
    }

    #[test]
    fn select_is_unavailable_in_macroquad_mode_or_without_the_wgpu_feature() {
        let mut c = Config { mode: Mode::Macroquad, ..Config::default() };
        assert!(!c.target_uses_wgpu());
        // Mesmo pedindo o Select, o ambiente enviado é o do jogo completo.
        assert_eq!(get(&c, true, "MOONLUA_SELECT"), None);
        assert_eq!(get(&c, true, "MOONLUA_BACKEND").as_deref(), Some("macroquad"));
        assert_eq!(c.command_line(true), c.command_line(false));
        // Modo wgpu, mas com um comando sem `wgpu-backend` (cargo run --release): também sem Select.
        c.mode = Mode::Vulkan;
        c.wgpu_command = "cargo run --release".into();
        assert!(!c.target_uses_wgpu());
        assert_eq!(get(&c, true, "WGPU_BACKEND"), None);
        assert_eq!(get(&c, true, "MOONLUA_SELECT"), None);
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
        assert!(c.target_uses_wgpu(), "o runner instalado precisa receber WGPU_* no botão do Select");
        // Botão do Select: pede o Select de forma explícita e não força o backend macroquad.
        assert_eq!(get(&c, true, "WGPU_BACKEND").as_deref(), Some("vulkan"));
        assert_eq!(get(&c, true, "MOONLUA_SELECT").as_deref(), Some("1"));
        assert_eq!(get(&c, true, "MOONLUA_BACKEND"), None, "o Select não força o backend macroquad");
        // PLAY com o mesmo executável instalado: jogo completo, sem variáveis do wgpu.
        assert_eq!(get(&c, false, "MOONLUA_BACKEND").as_deref(), Some("macroquad"));
        for k in WGPU_VARS {
            assert_eq!(get(&c, false, k), None, "PLAY {k}");
        }
        assert!(c.require_assets && c.mode == Mode::Vulkan);
        c.mode = Mode::Macroquad;
        assert_eq!(get(&c, true, "MOONLUA_GAME_BIN"), None, "macroquad nunca envia variáveis do wgpu");
        assert_eq!(get(&c, true, "WGPU_BACKEND"), None);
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
    fn embedded_logo_and_icon_decode() {
        let logo = eframe::icon_data::from_png_bytes(LOGO_PNG).map(|d| (d.width, d.height)).ok();
        assert_eq!(logo, Some((383, 328)));
        let icon = eframe::icon_data::from_png_bytes(installer::ICON_PNG).map(|d| (d.width, d.height)).ok();
        assert_eq!(icon, Some((256, 256)));
    }
}
