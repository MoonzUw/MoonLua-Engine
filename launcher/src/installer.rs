//! Cross-platform (Linux and Windows) installer of the MoonLua Launcher.
//!
//! Runs on its own thread and talks to the UI only through [`Msg`] (live log, state of each step).
//! Outside the tests nothing here uses `unsafe`, `unwrap` or `expect`: every failure becomes an
//! `Err(String)` shown in the console and written to `moonlua-launcher.log`.
//! All user-facing text is available in English, Portuguese and Spanish (`Request::lang`).
//!
//! Project safety rules:
//!
//! * the installer **never writes** to `src/audio.rs`, `src/select_adapter/vfs.rs`, `src/main.rs`,
//!   the root `Cargo.toml` or `moonz_select/`: every destination goes through [`is_protected_dest`];
//! * before starting it hashes those files and, at the end, checks that they are identical;
//! * installing inside the project folder needs explicit confirmation (`allow_in_project`), and then the
//!   protected files are copied to `backup-protegidos-<unix>/` before anything else.

use crate::check_assets;
use crate::engine_dl::{Cancel, DlError};
use crate::funkin_assets::{self, FUNKIN_ASSETS_URL, Fetch};
use crate::i18n::Lang;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Name of the game binary (package `moonlua-engine`).
pub const GAME_BIN: &str = "moonlua-engine";
/// Name of the launcher binary (package `moonlua-launcher`).
pub const LAUNCHER_BIN: &str = "moonlua-launcher";
/// Opens the launcher in its own folder, where its `launcher.toml` is (Linux package only).
const LAUNCHER_SH: &str = "moonlua-launcher.sh";
/// `rust-version` of the engine.
pub const MIN_RUST: (u32, u32) = (1, 85);

/// Icons embedded in the launcher and copied next to the installed game.
pub const ICON_PNG: &[u8] = include_bytes!("../assets/icon.png");
pub const ICON_ICO: &[u8] = include_bytes!("../assets/icon.ico");
pub const ICON_PNG_NAME: &str = "moonlua.png";
pub const ICON_ICO_NAME: &str = "moonlua.ico";

pub const STEP_COUNT: usize = 10;

pub fn step_name(l: Lang, i: usize) -> &'static str {
    match i {
        0 => ts!(l, "Target and paths", "Alvo e caminhos", "Destino y rutas"),
        1 => ts!(l, "Toolchain (rustc/cargo)", "Toolchain (rustc/cargo)", "Toolchain (rustc/cargo)"),
        2 => ts!(l, "Graphics and audio libraries", "Bibliotecas gráficas e de áudio", "Bibliotecas gráficas y de audio"),
        3 => ts!(l, "Protected files guard", "Guarda dos arquivos protegidos", "Guarda de los archivos protegidos"),
        4 => ts!(l, "Build the engine (wgpu backend included)", "Compilar a engine (com o backend wgpu)", "Compilar el motor (con el backend wgpu)"),
        5 => ts!(l, "Check the wgpu backend", "Conferir o backend wgpu", "Comprobar el backend wgpu"),
        6 => ts!(l, "Install binaries", "Instalar binários", "Instalar binarios"),
        7 => ts!(l, "Install assets", "Instalar assets", "Instalar assets"),
        8 => ts!(l, "Scripts, icons and shortcut", "Scripts, ícones e atalho", "Scripts, iconos y acceso directo"),
        _ => ts!(l, "Revalidate and finish", "Revalidar e fechar", "Revalidar y terminar"),
    }
}

// ───────────────────────────── public types ─────────────────────────────

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Target {
    Linux,
    Windows,
}

impl Target {
    pub const ALL: [Target; 2] = [Target::Linux, Target::Windows];

    /// The system the launcher is running on.
    pub fn host() -> Target {
        if cfg!(windows) { Target::Windows } else { Target::Linux }
    }
    pub fn id(self) -> &'static str {
        match self {
            Target::Linux => "linux",
            Target::Windows => "windows",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Target::Linux => "Linux",
            Target::Windows => "Windows",
        }
    }
    /// Executable file name on that platform.
    pub fn exe(self, name: &str) -> String {
        match self {
            Target::Windows => format!("{name}.exe"),
            Target::Linux => name.to_owned(),
        }
    }
    /// cargo's `--target` when the target is not the current OS (`None` = native build).
    pub fn cross_triple(self, host: Target) -> Option<&'static str> {
        if self == host {
            return None;
        }
        Some(match self {
            Target::Windows => "x86_64-pc-windows-gnu",
            Target::Linux => "x86_64-unknown-linux-gnu",
        })
    }
    /// `target/<triple>/` folders where already built binaries for this target may be.
    fn built_triples(self) -> &'static [&'static str] {
        match self {
            Target::Windows => &["x86_64-pc-windows-gnu", "x86_64-pc-windows-msvc"],
            Target::Linux => &["x86_64-unknown-linux-gnu", "x86_64-unknown-linux-musl"],
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lv {
    Cmd,
    Out,
    Warn,
    Err,
    Sys,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StepState {
    Pending,
    Running,
    Ok,
    Warn,
    Skipped,
    Failed,
}

pub enum Msg {
    Log(Lv, String),
    Step(usize, StepState),
    Detail(String),
}

pub type Sink = Arc<dyn Fn(Msg) + Send + Sync>;

#[derive(Clone, Debug)]
pub struct Request {
    pub lang: Lang,
    pub target: Target,
    pub host: Target,
    /// Root of the engine (where its `Cargo.toml` is).
    pub project: PathBuf,
    pub install_dir: PathBuf,
    /// `funkin.assets` (or equivalent folder) chosen by the user; `None` = detect.
    pub pack_src: Option<PathBuf>,
    /// Name in `dependencies/<name>/` when the full pack is copied.
    pub pack_name: String,
    pub full_pack: bool,
    pub project_assets: bool,
    pub build_wgpu: bool,
    pub shortcut: bool,
    pub allow_in_project: bool,
    /// Only check requirements (steps 1 to 3).
    pub check_only: bool,
    /// The launcher's `MOONLUA_FONT`, used in the revalidation.
    pub font_env: String,
    /// Clean release ([`crate::package`]): no fallback binaries, no backup, nothing from `mods/` and no leftovers.
    pub package: bool,
    /// Download of the official `funkin.assets` into `<install_dir>/assets/`.
    pub fetch: Fetch,
    /// Only the assets step (repair/update): no project, toolchain or build involved.
    pub assets_only: bool,
    /// A complete `assets/` to copy instead of downloading again (the previous release).
    pub reuse_assets: Option<PathBuf>,
    /// `project` is an already built release ([`is_prebuilt`]): copy its files instead of building.
    pub prebuilt: bool,
}

/// An already built release: the game executable is there and the source code is not.
pub fn is_prebuilt(dir: &Path, host: Target) -> bool {
    dir.join(host.exe(GAME_BIN)).is_file() && !dir.join("Cargo.toml").exists()
}

/// The game's source code is in `dir`. The launcher has a `Cargo.toml` of its own: running `cargo run` there would open
/// another launcher instead of the game.
pub fn has_source(dir: &Path) -> bool {
    std::fs::read_to_string(dir.join("Cargo.toml")).is_ok_and(|t| !t.lines().any(|l| l.split_whitespace().collect::<String>() == "name=\"moonlua-launcher\""))
}

/// The game is in `dir`, as source code or already built.
pub fn is_game_dir(dir: &Path, host: Target) -> bool {
    has_source(dir) || is_prebuilt(dir, host)
}

/// Where the installation comes from, and whether it is a prebuilt release. The source code in `project` wins; then
/// the release next to the launcher (it may have been opened from another folder), then a release in `project`.
pub fn install_source(project: PathBuf, launcher_dir: Option<&Path>, host: Target) -> (PathBuf, bool) {
    if has_source(&project) {
        return (project, false);
    }
    if let Some(d) = launcher_dir.filter(|d| is_prebuilt(d, host)) {
        return (d.to_path_buf(), true);
    }
    let prebuilt = is_prebuilt(&project, host);
    (project, prebuilt)
}

#[derive(Clone, Debug, Default)]
pub struct Outcome {
    pub ok: bool,
    pub cancelled: bool,
    pub check_only: bool,
    pub assets_only: bool,
    pub target: Option<Target>,
    pub install_dir: PathBuf,
    /// File name of the game inside `install_dir`.
    pub game_bin: Option<String>,
    /// File name of the wgpu runner inside `install_dir`.
    pub wgpu_bin: Option<String>,
    /// wgpu was requested but did not get installed: the launcher should use macroquad mode.
    pub wgpu_fallback: bool,
    /// Font/images of the Select are still missing after trying every source: the Select uses its built-in fallback.
    pub assets_fallback: bool,
    pub summary: String,
}

// ───────────────────────────── paths ─────────────────────────────

pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Accepts `~/`, `~\` and `%LOCALAPPDATA%` at the start of a typed path.
pub fn expand_user_path(s: &str) -> PathBuf {
    let s = s.trim();
    if s == "~" {
        return home_dir().unwrap_or_else(|| PathBuf::from(s));
    }
    if let Some(rest) = s.strip_prefix("~/").or_else(|| s.strip_prefix("~\\")) {
        if let Some(h) = home_dir() {
            return h.join(rest);
        }
    }
    for var in ["%LOCALAPPDATA%", "%APPDATA%", "%USERPROFILE%"] {
        if let Some(rest) = s.strip_prefix(var) {
            let name = var.trim_matches('%');
            if let Some(v) = std::env::var_os(name).filter(|v| !v.is_empty()) {
                return PathBuf::from(v).join(rest.trim_start_matches(['/', '\\']));
            }
        }
    }
    PathBuf::from(s)
}

/// Default destination: Linux `~/.local/share/moonlua-engine`, Windows `%LOCALAPPDATA%\MoonLua`;
/// when preparing the *other* OS, `<launcher>/dist/<os>`.
pub fn default_install_dir(target: Target, host: Target, base: &Path) -> PathBuf {
    if target != host {
        return base.join("dist").join(target.id());
    }
    match target {
        Target::Linux => {
            let data = std::env::var_os("XDG_DATA_HOME")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .or_else(|| home_dir().map(|h| h.join(".local").join("share")));
            data.map(|d| d.join("moonlua-engine")).unwrap_or_else(|| base.join("dist").join("linux"))
        }
        Target::Windows => {
            let local = std::env::var_os("LOCALAPPDATA")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .or_else(|| home_dir().map(|h| h.join("AppData").join("Local")));
            local.map(|d| d.join("MoonLua")).unwrap_or_else(|| base.join("dist").join("windows"))
        }
    }
}

/// Absolute and "resolved" path even if the end does not exist yet (canonicalizes the ancestor that does).
fn norm(p: &Path) -> PathBuf {
    let abs = if p.is_absolute() { p.to_path_buf() } else { std::env::current_dir().unwrap_or_default().join(p) };
    let mut rest: Vec<std::ffi::OsString> = Vec::new();
    let mut cur = abs.clone();
    loop {
        if let Ok(c) = fs::canonicalize(&cur) {
            let mut out = c;
            for r in rest.iter().rev() {
                out.push(r);
            }
            return out;
        }
        match (cur.file_name().map(|s| s.to_owned()), cur.parent().map(Path::to_path_buf)) {
            (Some(n), Some(par)) => {
                rest.push(n);
                cur = par;
            }
            _ => return abs,
        }
    }
}

/// Files and folders the installer must never touch (relative to the project).
pub const PROTECTED: [&str; 5] = ["src/audio.rs", "src/select_adapter/vfs.rs", "src/main.rs", "Cargo.toml", "moonz_select"];

fn protected_paths(project: &Path) -> Vec<PathBuf> {
    PROTECTED.iter().map(|r| project.join(r)).collect()
}

/// `true` if writing to `dst` would touch a protected file/folder of the project.
pub fn is_protected_dest(project: &Path, dst: &Path) -> bool {
    let d = norm(dst);
    protected_paths(project).iter().any(|p| {
        let p = norm(p);
        d.starts_with(&p) || (p.starts_with(&d) && d != norm(project))
    })
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn walk_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut v: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    v.sort();
    for p in v {
        if p.file_name().is_some_and(|n| n == "target" || n == ".git") {
            continue;
        }
        if p.is_dir() {
            walk_files(&p, out);
        } else if p.is_file() {
            out.push(p);
        }
    }
}

/// Hash (FNV-1a) of every protected file, keyed by the path relative to the project.
pub fn fingerprint(project: &Path) -> BTreeMap<String, u64> {
    let mut files = Vec::new();
    for p in protected_paths(project) {
        if p.is_dir() {
            walk_files(&p, &mut files);
        } else if p.is_file() {
            files.push(p);
        }
    }
    let mut m = BTreeMap::new();
    for f in files {
        if let Ok(bytes) = fs::read(&f) {
            let key = f.strip_prefix(project).unwrap_or(&f).display().to_string();
            m.insert(key, fnv1a(&bytes));
        }
    }
    m
}

/// Differences between two [`fingerprint`]s (empty = everything intact).
pub fn diff_fingerprint(l: Lang, before: &BTreeMap<String, u64>, after: &BTreeMap<String, u64>) -> Vec<String> {
    let mut v = Vec::new();
    for (k, h) in before {
        match after.get(k) {
            None => v.push(tr!(l, "{k}: removed", "{k}: removido", "{k}: eliminado")),
            Some(h2) if h2 != h => v.push(tr!(l, "{k}: content changed", "{k}: conteúdo mudou", "{k}: el contenido cambió")),
            Some(_) => {}
        }
    }
    for k in after.keys() {
        if !before.contains_key(k) {
            v.push(tr!(l, "{k}: appeared", "{k}: apareceu", "{k}: apareció"));
        }
    }
    v
}

// ───────────────────────────── scripts and shortcuts (plain text, testable) ─────────────────────────────

/// Quoting of the `Exec=` argument of a `.desktop` file (freedesktop spec).
pub fn exec_quote(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' | '`' | '$' | '\\' => {
                o.push('\\');
                o.push(c);
            }
            '%' => o.push_str("%%"),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// `.desktop` do menu de aplicativos. O item principal abre o **jogo completo**; com `select_script`
/// (build com o backend wgpu) o menu de contexto ganha a ação "Character Select (wgpu)".
pub fn desktop_entry(install_dir: &Path, script: &Path, select_script: Option<&Path>, icon: Option<&Path>) -> String {
    let dir = install_dir.display().to_string().replace(['\n', '\r'], " ");
    let icon_line = icon.map(|i| format!("Icon={}\n", i.display().to_string().replace(['\n', '\r'], " "))).unwrap_or_default();
    let (actions_line, action) = match select_script {
        Some(sel) => (
            "Actions=Select;\n".to_owned(),
            format!(
                "\n[Desktop Action Select]\nName=Character Select (wgpu)\nName[pt]=Character Select (wgpu)\nName[es]=Character Select (wgpu)\nExec={}\n",
                exec_quote(&sel.display().to_string())
            ),
        ),
        None => (String::new(), String::new()),
    };
    format!(
        "[Desktop Entry]\nType=Application\nName=MoonLua Engine\nComment=Friday Night Funkin' engine in Rust (by moonzuw)\nComment[pt]=Engine de Friday Night Funkin' em Rust (by moonzuw)\nComment[es]=Motor de Friday Night Funkin' en Rust (by moonzuw)\nExec={}\n{icon_line}Path={}\nTerminal=false\nCategories=Game;\nStartupNotify=true\n{actions_line}{action}",
        exec_quote(&script.display().to_string()),
        dir
    )
}

/// Script de início: abre o **jogo completo** (menu principal, opções, gameplay e resultados). O padrão do
/// `moonlua-engine` sem argumentos já é esse, com ou sem `--features wgpu-backend`; o Select em wgpu só abre
/// pelo script `moonlua-select.sh` ([`linux_select_script`]).
pub fn linux_script() -> String {
    format!("#!/bin/sh\n# Generated by the MoonLua Launcher installer.\ncd \"$(dirname \"$0\")\" || exit 1\nexec \"$PWD/{GAME_BIN}\" \"$@\"\n")
}

pub fn windows_script() -> String {
    format!("@echo off\r\nrem Generated by the MoonLua Launcher installer.\r\ncd /d \"%~dp0\"\r\nstart \"\" \"%~dp0{GAME_BIN}.exe\" %*\r\n")
}

/// Script do Character Select em wgpu (só instalado com o backend wgpu): pede o Select de forma explícita
/// com `--select`. `MOONLUA_BACKEND=macroquad` no ambiente ainda vence e mantém o jogo completo.
pub fn linux_select_script() -> String {
    format!("#!/bin/sh\n# Generated by the MoonLua Launcher installer. Opens the wgpu Character Select.\ncd \"$(dirname \"$0\")\" || exit 1\nexec \"$PWD/{GAME_BIN}\" --select \"$@\"\n")
}

pub fn windows_select_script() -> String {
    format!("@echo off\r\nrem Generated by the MoonLua Launcher installer. Opens the wgpu Character Select.\r\ncd /d \"%~dp0\"\r\nstart \"\" \"%~dp0{GAME_BIN}.exe\" --select %*\r\n")
}

fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// PowerShell script that creates the `.lnk` on the Desktop and in the Start Menu (with the `.ico` when given).
pub fn lnk_script(target_cmd: &Path, work_dir: &Path, icon: Option<&Path>) -> String {
    let icon_stmt = icon.map(|i| format!(" $s.IconLocation = {};", ps_quote(&i.display().to_string()))).unwrap_or_default();
    format!(
        "$ws = New-Object -ComObject WScript.Shell; \
         $dirs = @([Environment]::GetFolderPath('Desktop'), (Join-Path $env:APPDATA 'Microsoft\\Windows\\Start Menu\\Programs')); \
         foreach ($d in $dirs) {{ if (Test-Path $d) {{ $s = $ws.CreateShortcut((Join-Path $d 'MoonLua Engine.lnk')); \
         $s.TargetPath = {}; $s.WorkingDirectory = {};{icon_stmt} $s.WindowStyle = 7; $s.Save() }} }}",
        ps_quote(&target_cmd.display().to_string()),
        ps_quote(&work_dir.display().to_string())
    )
}

// ───────────────────────────── tools and requirements ─────────────────────────────

fn cargo_home_bin(name: &str) -> Option<PathBuf> {
    let home = std::env::var_os("CARGO_HOME").filter(|v| !v.is_empty()).map(PathBuf::from).or_else(|| home_dir().map(|h| h.join(".cargo")))?;
    let file = if cfg!(windows) { format!("{name}.exe") } else { name.to_owned() };
    Some(home.join("bin").join(file))
}

fn capture(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program).args(args).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Looks for `name` in PATH and, failing that, in `~/.cargo/bin` (a launcher opened from the desktop menu
/// often does not inherit the shell PATH). Returns the program to run and the 1st line of `--version`.
fn find_tool(name: &str) -> Option<(String, String)> {
    let mut cands = vec![name.to_owned()];
    if let Some(p) = cargo_home_bin(name) {
        cands.push(p.display().to_string());
    }
    cands.into_iter().find_map(|c| capture(&c, &["--version"]).map(|v| (c, v.lines().next().unwrap_or("").trim().to_owned())))
}

/// `"rustc 1.97.0 (abc 2026-06-30)"` or `"release: 1.97.0"` -> `(1, 97)`.
pub fn parse_rust_version(s: &str) -> Option<(u32, u32)> {
    let tok = s.split_whitespace().find(|t| t.chars().next().is_some_and(|c| c.is_ascii_digit()) && t.contains('.'))?;
    let mut it = tok.split('.');
    let major = it.next()?.parse().ok()?;
    let minor = it.next()?.trim_end_matches(|c: char| !c.is_ascii_digit()).parse().ok()?;
    Some((major, minor))
}

fn host_triple(rustc: &str) -> Option<String> {
    capture(rustc, &["-vV"])?.lines().find_map(|l| l.strip_prefix("host:").map(|h| h.trim().to_owned()))
}

fn has_target(rustc: &str, triple: &str) -> bool {
    capture(rustc, &["--print", "sysroot"]).is_some_and(|s| has_files(&Path::new(s.trim()).join("lib").join("rustlib").join(triple).join("lib")))
}

struct LinuxLib {
    name: &'static str,
    pc: &'static str,
    apt: &'static str,
    pacman: &'static str,
    dnf: &'static str,
}

const LINUX_BUILD_LIBS: [LinuxLib; 1] = [LinuxLib { name: "ALSA (kira/cpal)", pc: "alsa", apt: "libasound2-dev", pacman: "alsa-lib", dnf: "alsa-lib-devel" }];

const LINUX_OPTIONAL_LIBS: [LinuxLib; 4] = [
    LinuxLib { name: "libudev (gamepad)", pc: "libudev", apt: "libudev-dev", pacman: "systemd-libs", dnf: "systemd-devel" },
    LinuxLib { name: "xkbcommon (winit)", pc: "xkbcommon", apt: "libxkbcommon-dev", pacman: "libxkbcommon", dnf: "libxkbcommon-devel" },
    LinuxLib { name: "wayland-client", pc: "wayland-client", apt: "libwayland-dev", pacman: "wayland", dnf: "wayland-devel" },
    LinuxLib { name: "X11", pc: "x11", apt: "libx11-dev", pacman: "libx11", dnf: "libX11-devel" },
];

fn pc_exists(pc: &str) -> Option<bool> {
    Command::new("pkg-config").args(["--exists", pc]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().ok().map(|s| s.success())
}

fn ldconfig_text() -> Option<String> {
    capture("ldconfig", &["-p"]).or_else(|| capture("/sbin/ldconfig", &["-p"])).or_else(|| capture("/usr/sbin/ldconfig", &["-p"]))
}

fn install_hints(l: Lang, missing: &[&LinuxLib]) -> Vec<String> {
    if missing.is_empty() {
        return Vec::new();
    }
    let join = |f: fn(&LinuxLib) -> &'static str| missing.iter().map(|m| f(m)).collect::<Vec<_>>().join(" ");
    let (pac, apt, dnf) = (join(|m| m.pacman), join(|m| m.apt), join(|m| m.dnf));
    vec![
        tr!(l, "  Arch/CachyOS: sudo pacman -S {pac}", "  Arch/CachyOS: sudo pacman -S {pac}", "  Arch/CachyOS: sudo pacman -S {pac}"),
        tr!(l, "  Debian/Ubuntu: sudo apt install {apt}", "  Debian/Ubuntu: sudo apt install {apt}", "  Debian/Ubuntu: sudo apt install {apt}"),
        tr!(l, "  Fedora: sudo dnf install {dnf}", "  Fedora: sudo dnf install {dnf}", "  Fedora: sudo dnf install {dnf}"),
    ]
}

// ───────────────────────────── file copying ─────────────────────────────

fn has_files(p: &Path) -> bool {
    fs::read_dir(p).is_ok_and(|mut rd| rd.next().is_some())
}

fn lv_of(line: &str) -> Lv {
    let l = line.trim_start().to_lowercase();
    if l.starts_with("error") || l.contains("panicked") || l.contains("could not compile") {
        Lv::Err
    } else if l.starts_with("warning") {
        Lv::Warn
    } else {
        Lv::Out
    }
}

fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[cfg(unix)]
fn make_executable(p: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(meta) = fs::metadata(p) {
        let mut perm = meta.permissions();
        perm.set_mode(perm.mode() | 0o111);
        let _ = fs::set_permissions(p, perm);
    }
}

#[cfg(not(unix))]
fn make_executable(_p: &Path) {}

// ───────────────────────────── execution context ─────────────────────────────

struct Cx {
    req: Request,
    sink: Sink,
    cancel: Arc<AtomicBool>,
}

#[derive(Default)]
struct Work {
    cargo: String,
    rustc: String,
    host_triple: String,
    triple: Option<&'static str>,
    cross_ok: bool,
    before: BTreeMap<String, u64>,
    out: Outcome,
}

type StepResult = Result<StepState, String>;

impl Cx {
    fn lang(&self) -> Lang {
        self.req.lang
    }
    fn log(&self, lv: Lv, t: impl Into<String>) {
        (self.sink)(Msg::Log(lv, t.into()));
    }
    fn st(&self, i: usize, s: StepState) {
        (self.sink)(Msg::Step(i, s));
    }
    fn detail(&self, t: impl Into<String>) {
        (self.sink)(Msg::Detail(t.into()));
    }
    fn cancelled_msg(&self) -> String {
        ts!(self.lang(), "cancelled by the user", "cancelado pelo usuário", "cancelado por el usuario").to_owned()
    }
    fn check_cancel(&self) -> Result<(), String> {
        if self.cancel.load(Ordering::Relaxed) { Err(self.cancelled_msg()) } else { Ok(()) }
    }

    fn run_step(&self, i: usize, f: impl FnOnce(&Self) -> StepResult) -> StepResult {
        self.check_cancel()?;
        let name = step_name(self.lang(), i);
        self.log(Lv::Sys, format!("── [{}/{}] {name}", i + 1, STEP_COUNT));
        self.detail(name);
        self.st(i, StepState::Running);
        match f(self) {
            Ok(s) => {
                self.st(i, s);
                Ok(s)
            }
            Err(e) => {
                self.st(i, StepState::Failed);
                Err(e)
            }
        }
    }

    /// Runs a command showing stdout/stderr live. `Ok(true)` = exited successfully.
    fn run_logged(&self, program: &str, args: &[&str], cwd: &Path, envs: &[(&str, &str)]) -> Result<bool, String> {
        let l = self.lang();
        self.log(Lv::Cmd, format!("$ cd {}", cwd.display()));
        self.log(Lv::Cmd, format!("$ {program} {}", args.join(" ")));
        let mut cmd = Command::new(program);
        cmd.args(args).current_dir(cwd).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        for (k, v) in envs {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn().map_err(|e| tr!(l, "failed to start `{program}`: {e}", "falha ao iniciar `{program}`: {e}", "no se pudo iniciar `{program}`: {e}"))?;
        let mut readers = Vec::new();
        if let Some(o) = child.stdout.take() {
            readers.push(self.pump(o));
        }
        if let Some(e) = child.stderr.take() {
            readers.push(self.pump(e));
        }
        loop {
            match child.try_wait() {
                Ok(Some(st)) => {
                    for r in readers {
                        let _ = r.join();
                    }
                    self.log(Lv::Sys, tr!(l, "── `{program}` finished: {st}", "── `{program}` terminou: {st}", "── `{program}` terminó: {st}"));
                    return Ok(st.success());
                }
                Ok(None) => {
                    if self.cancel.load(Ordering::Relaxed) {
                        let _ = child.kill();
                        let _ = child.wait();
                        for r in readers {
                            let _ = r.join();
                        }
                        return Err(self.cancelled_msg());
                    }
                    thread::sleep(Duration::from_millis(100));
                }
                Err(e) => return Err(tr!(l, "error waiting for `{program}`: {e}", "erro ao aguardar `{program}`: {e}", "error al esperar `{program}`: {e}")),
            }
        }
    }

    fn pump<R: std::io::Read + Send + 'static>(&self, r: R) -> thread::JoinHandle<()> {
        let sink = Arc::clone(&self.sink);
        thread::spawn(move || {
            for line in BufReader::new(r).lines() {
                let Ok(line) = line else { break };
                sink(Msg::Log(lv_of(&line), line));
            }
        })
    }

    /// Fails if `dst` is a protected file of the project.
    fn guard(&self, dst: &Path) -> Result<(), String> {
        if is_protected_dest(&self.req.project, dst) {
            let d = dst.display();
            Err(tr!(
                self.lang(),
                "REFUSED: {d} is a protected file/folder of the project",
                "RECUSADO: {d} é um arquivo/pasta protegido do projeto",
                "RECHAZADO: {d} es un archivo/carpeta protegido del proyecto"
            ))
        } else {
            Ok(())
        }
    }

    fn mkdir(&self, p: &Path) -> Result<(), String> {
        let l = self.lang();
        fs::create_dir_all(p).map_err(|e| tr!(l, "create {}: {e}", "criar {}: {e}", "crear {}: {e}", p.display()))
    }

    /// Copies a file, keeping the old one as `.old` (on Windows a running `.exe` cannot be overwritten).
    fn install_file(&self, src: &Path, dst: &Path) -> Result<(), String> {
        let l = self.lang();
        self.guard(dst)?;
        // Moving `dst` out of the way would remove the source itself.
        if dst.exists() && norm(src) == norm(dst) {
            self.log(Lv::Out, tr!(l, "  {} is already in place", "  {} já está no lugar", "  {} ya está en su lugar", dst.display()));
            return Ok(());
        }
        if let Some(p) = dst.parent() {
            self.mkdir(p)?;
        }
        if dst.exists() {
            let old = PathBuf::from(format!("{}.old", dst.display()));
            let _ = fs::remove_file(&old);
            if fs::rename(dst, &old).is_err() {
                let _ = fs::remove_file(dst);
            }
        }
        let n = fs::copy(src, dst).map_err(|e| tr!(l, "copy {} -> {}: {e}", "copiar {} -> {}: {e}", "copiar {} -> {}: {e}", src.display(), dst.display()))?;
        make_executable_if_bin(dst);
        self.log(Lv::Out, format!("  {} -> {} ({} KiB)", src.display(), dst.display(), n / 1024));
        Ok(())
    }

    /// Writes bytes (scripts, icons) after the protection check.
    fn write_file(&self, dst: &Path, bytes: &[u8]) -> Result<(), String> {
        let l = self.lang();
        self.guard(dst)?;
        if let Some(p) = dst.parent() {
            self.mkdir(p)?;
        }
        fs::write(dst, bytes).map_err(|e| tr!(l, "write {}: {e}", "gravar {}: {e}", "escribir {}: {e}", dst.display()))
    }

    /// Copies a tree (not following symlinks). `count` accumulates the files copied.
    fn copy_tree(&self, src: &Path, dst: &Path, count: &mut usize) -> Result<(), String> {
        let l = self.lang();
        self.check_cancel()?;
        self.guard(dst)?;
        self.mkdir(dst)?;
        let rd = fs::read_dir(src).map_err(|e| tr!(l, "read {}: {e}", "ler {}: {e}", "leer {}: {e}", src.display()))?;
        let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        entries.sort();
        for p in entries {
            let Some(name) = p.file_name() else { continue };
            if self.req.package && is_junk(&name.to_string_lossy()) {
                continue;
            }
            let to = dst.join(name);
            let Ok(meta) = fs::symlink_metadata(&p) else { continue };
            if meta.file_type().is_symlink() {
                self.log(Lv::Warn, tr!(l, "  symlink ignored: {}", "  symlink ignorado: {}", "  symlink ignorado: {}", p.display()));
            } else if meta.is_dir() {
                self.copy_tree(&p, &to, count)?;
            } else if meta.is_file() {
                self.guard(&to)?;
                fs::copy(&p, &to).map_err(|e| tr!(l, "copy {} -> {}: {e}", "copiar {} -> {}: {e}", "copiar {} -> {}: {e}", p.display(), to.display()))?;
                *count += 1;
                if *count % 200 == 0 {
                    let c = *count;
                    self.detail(tr!(l, "{c} files copied…", "{c} arquivos copiados…", "{c} archivos copiados…"));
                }
            }
        }
        Ok(())
    }
}

/// Saved adjustments of the mods, beside `mods/` (`src/overlay_store.rs` in the engine).
pub const OVERLAYS: &str = "overlays";

/// Dialogue translations that come with the engine (`src/dialogue_lang.rs`): `translations/<language>/<pack>.json`.
pub const TRANSLATIONS: &str = "translations";

/// Hidden files, logs, patches, backups and editor/system leftovers: never go into a release.
pub fn is_junk(name: &str) -> bool {
    const EXT: [&str; 11] = ["patch", "diff", "log", "orig", "rej", "bak", "old", "tmp", "part", "partial", "swp"];
    let n = name.to_ascii_lowercase();
    n.starts_with('.')
        || n.ends_with('~')
        || ["thumbs.db", "desktop.ini", "__macosx"].contains(&n.as_str())
        || n.rsplit_once('.').is_some_and(|(_, e)| EXT.contains(&e))
}

fn make_executable_if_bin(p: &Path) {
    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if !name.contains('.') || name.ends_with(".sh") {
        make_executable(p);
    }
}

// ───────────────────────────── asset sources ─────────────────────────────

/// Search roots of a pack: itself, `preload/`, `shared/` and the variant inside `assets/`.
fn pack_roots(base: &Path) -> Vec<PathBuf> {
    [
        base.to_path_buf(),
        base.join("preload"),
        base.join("shared"),
        base.join("assets"),
        base.join("assets").join("preload"),
        base.join("assets").join("shared"),
    ]
    .into_iter()
    .filter(|p| p.is_dir())
    .collect()
}

fn find_font(base: &Path) -> Option<PathBuf> {
    pack_roots(base).into_iter().find_map(|root| {
        let mut hits: Vec<PathBuf> = fs::read_dir(root.join("fonts"))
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
        hits.into_iter().next()
    })
}

fn find_image_dir(base: &Path, name: &str) -> Option<PathBuf> {
    pack_roots(base).into_iter().map(|r| r.join("images").join(name)).find(|p| has_files(p))
}

#[derive(Clone, Debug)]
struct Source {
    path: PathBuf,
    /// The project's `assets/`: good for looking up items, but not a "pack" to copy whole.
    is_project_assets: bool,
}

/// Where to look for `fonts/vcr.ttf` and `images/{charSelect,freeplay}`, in priority order.
fn source_candidates(req: &Request) -> Vec<Source> {
    let mut v: Vec<Source> = Vec::new();
    let mut push = |p: PathBuf, is_project_assets: bool| {
        let n = norm(&p);
        if p.is_dir() && !v.iter().any(|s| norm(&s.path) == n) {
            v.push(Source { path: p, is_project_assets });
        }
    };
    if let Some(p) = &req.pack_src {
        push(p.clone(), false);
    }
    let subdirs = |dir: PathBuf| -> Vec<PathBuf> {
        let Ok(rd) = fs::read_dir(dir) else { return Vec::new() };
        let mut s: Vec<PathBuf> = rd.flatten().filter(|e| !e.file_name().to_string_lossy().starts_with('.')).map(|e| e.path()).filter(|p| p.is_dir()).collect();
        s.sort();
        s.reverse();
        s
    };
    // A release never takes art from the installed mods.
    if !req.package {
        for p in subdirs(req.project.join("mods")) {
            push(p, false);
        }
    }
    for p in subdirs(req.project.join("dependencies")) {
        push(p, false);
    }
    push(req.project.join("assets"), true);
    if let Some(h) = home_dir() {
        push(h.join("funkin-assets-partial"), false);
        push(h.join("funkin.assets"), false);
    }
    v
}

// ───────────────────────────── steps ─────────────────────────────

/// Step 1 for a release: it only has the executables of one system, and is never copied into itself.
fn prebuilt_paths(cx: &Cx) -> StepResult {
    let r = &cx.req;
    let l = cx.lang();
    let (tl, src) = (r.target.label(), r.project.display());
    cx.log(Lv::Out, tr!(l, "  prebuilt release: {src} (nothing to build)", "  release pré-compilada: {src} (nada a compilar)", "  release precompilada: {src} (nada que compilar)"));
    if !r.project.join(r.target.exe(GAME_BIN)).is_file() {
        return Err(tr!(
            l,
            "this release has no {GAME_BIN} for {tl}: download the {tl} package",
            "esta release não tem o {GAME_BIN} para {tl}: baixe o pacote de {tl}",
            "esta release no tiene {GAME_BIN} para {tl}: descarga el paquete de {tl}"
        ));
    }
    cx.log(Lv::Out, tr!(l, "  destination: {}", "  destino: {}", "  destino: {}", r.install_dir.display()));
    let d = norm(&r.install_dir);
    if ["assets", "mods", OVERLAYS].iter().any(|sub| d.starts_with(norm(&r.project.join(sub)))) {
        return Err(ts!(
            l,
            "the destination is inside the release's assets/ or mods/: choose another folder",
            "o destino está dentro de assets/ ou mods/ da release: escolha outra pasta",
            "el destino está dentro de assets/ o mods/ de la release: elige otra carpeta"
        )
        .to_owned());
    }
    Ok(StepState::Ok)
}

/// Files of a release besides the game: the launcher (so the installed game can be repaired) and the mods guide.
fn copy_prebuilt_extras(cx: &Cx) -> Result<(), String> {
    let r = &cx.req;
    for rel in [PathBuf::from(r.target.exe(LAUNCHER_BIN)), PathBuf::from(LAUNCHER_SH), Path::new("mods").join("README.md")] {
        let src = r.project.join(&rel);
        if src.is_file() {
            cx.install_file(&src, &r.install_dir.join(&rel))?;
        }
    }
    for (src, dst) in new_overlays(&r.project.join(OVERLAYS), &r.install_dir.join(OVERLAYS)) {
        cx.copy_tree(&src, &dst, &mut 0)?;
    }
    let packs = r.project.join(TRANSLATIONS);
    if packs.is_dir() {
        cx.copy_tree(&packs, &r.install_dir.join(TRANSLATIONS), &mut 0)?;
    }
    Ok(())
}

/// Adjustments for mods that come with the engine (`overlays/<id>/`): from where, to where. The ones the player already has stay as
/// they are.
pub fn new_overlays(from: &Path, to: &Path) -> Vec<(PathBuf, PathBuf)> {
    let ids = fs::read_dir(from).into_iter().flatten().flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir()));
    let mut all: Vec<_> = ids.map(|e| (e.path(), to.join(e.file_name()))).filter(|(_, dst)| fs::symlink_metadata(dst).is_err()).collect();
    all.sort();
    all
}

fn step_paths(cx: &Cx, w: &mut Work) -> StepResult {
    let r = &cx.req;
    let l = cx.lang();
    if !r.prebuilt && !has_source(&r.project) {
        let p = r.project.display();
        return Err(tr!(
            l,
            "Cargo.toml not found in {p} (adjust project_dir in Options)",
            "Cargo.toml não encontrado em {p} (ajuste project_dir em Opções)",
            "Cargo.toml no encontrado en {p} (ajusta project_dir en Opciones)"
        ));
    }
    if r.install_dir.as_os_str().is_empty() {
        return Err(ts!(l, "empty install folder", "pasta de instalação vazia", "carpeta de instalación vacía").to_owned());
    }
    if r.prebuilt {
        return prebuilt_paths(cx);
    }
    w.triple = r.target.cross_triple(r.host);
    let (tl, hl) = (r.target.label(), r.host.label());
    cx.log(Lv::Out, tr!(l, "  target: {tl} (current OS: {hl})", "  alvo: {tl} (SO atual: {hl})", "  destino: {tl} (SO actual: {hl})"));
    match w.triple {
        None => cx.log(Lv::Out, ts!(l, "  native build", "  build nativo", "  compilación nativa")),
        Some(t) => cx.log(
            Lv::Warn,
            tr!(
                l,
                "  cross build for {t}: needs the rustup target and the linker of the destination",
                "  build cruzado para {t}: exige o target do rustup e o linker do destino",
                "  compilación cruzada para {t}: requiere el target de rustup y el linker del destino"
            ),
        ),
    }
    cx.log(Lv::Out, tr!(l, "  project: {}", "  projeto: {}", "  proyecto: {}", r.project.display()));
    cx.log(Lv::Out, tr!(l, "  destination: {}", "  destino: {}", "  destino: {}", r.install_dir.display()));
    let (p, d) = (norm(&r.project), norm(&r.install_dir));
    let inside = d.starts_with(&p) || p.starts_with(&d);
    if inside && !r.allow_in_project {
        return Err(ts!(
            l,
            "the destination is inside (or contains) the project folder: explicitly confirm \"Allow installing inside the project\" (creates a backup of the protected files) or choose another folder",
            "o destino está dentro (ou contém) a pasta do projeto: confirme explicitamente em \"Permitir instalar dentro do projeto\" (cria backup dos arquivos protegidos) ou escolha outra pasta",
            "el destino está dentro de (o contiene) la carpeta del proyecto: confirma explícitamente \"Permitir instalar dentro del proyecto\" (crea copia de los archivos protegidos) o elige otra carpeta"
        )
        .to_owned());
    }
    if inside && !r.package {
        cx.log(
            Lv::Warn,
            ts!(
                l,
                "  destination inside the project allowed by the user: protected files will be backed up first",
                "  destino dentro do projeto liberado pelo usuário: os arquivos protegidos serão copiados para backup antes",
                "  destino dentro del proyecto permitido por el usuario: los archivos protegidos se copiarán antes como respaldo"
            ),
        );
        return Ok(StepState::Warn);
    }
    Ok(StepState::Ok)
}

fn missing_rust_msg(l: Lang, host: Target) -> String {
    match host {
        Target::Linux => tr!(
            l,
            "rustc/cargo not found (PATH and ~/.cargo/bin). Install with: curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh",
            "rustc/cargo não encontrados (PATH e ~/.cargo/bin). Instale com: curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh",
            "rustc/cargo no encontrados (PATH y ~/.cargo/bin). Instala con: curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh"
        ),
        Target::Windows => tr!(
            l,
            "rustc/cargo not found (PATH and %USERPROFILE%\\.cargo\\bin). Install rustup from https://rustup.rs (rustup-init.exe)",
            "rustc/cargo não encontrados (PATH e %USERPROFILE%\\.cargo\\bin). Instale o rustup em https://rustup.rs (rustup-init.exe)",
            "rustc/cargo no encontrados (PATH y %USERPROFILE%\\.cargo\\bin). Instala rustup desde https://rustup.rs (rustup-init.exe)"
        ),
    }
}

fn step_toolchain(cx: &Cx, w: &mut Work) -> StepResult {
    let l = cx.lang();
    let (Some((cargo, cargo_v)), Some((rustc, rustc_v))) = (find_tool("cargo"), find_tool("rustc")) else {
        return Err(missing_rust_msg(l, cx.req.host));
    };
    w.cargo = cargo;
    w.rustc = rustc;
    cx.log(Lv::Out, format!("  {cargo_v}"));
    cx.log(Lv::Out, format!("  {rustc_v}"));
    if let Some(v) = parse_rust_version(&rustc_v) {
        if v < MIN_RUST {
            let (a, b, c, d) = (v.0, v.1, MIN_RUST.0, MIN_RUST.1);
            return Err(tr!(
                l,
                "rustc {a}.{b} is too old: the engine needs {c}.{d} or newer (rustup update)",
                "rustc {a}.{b} é antigo: a engine pede {c}.{d} ou mais novo (rustup update)",
                "rustc {a}.{b} es antiguo: el motor pide {c}.{d} o más nuevo (rustup update)"
            ));
        }
    }
    w.host_triple = host_triple(&w.rustc).unwrap_or_default();
    if !w.host_triple.is_empty() {
        cx.log(Lv::Out, format!("  host: {}", w.host_triple));
    }
    let mut state = StepState::Ok;
    w.cross_ok = true;
    if let Some(triple) = w.triple {
        let mut missing = Vec::new();
        let installed = capture("rustup", &["target", "list", "--installed"]).or_else(|| cargo_home_bin("rustup").and_then(|p| capture(&p.display().to_string(), &["target", "list", "--installed"])));
        match installed {
            Some(t) if t.lines().any(|x| x.trim() == triple) => cx.log(Lv::Out, tr!(l, "  rustup target {triple}: installed", "  target rustup {triple}: instalado", "  target de rustup {triple}: instalado")),
            // Rust from the distro (or a target added by hand) is not in rustup's list, but works the same.
            _ if has_target(&w.rustc, triple) => cx.log(Lv::Out, tr!(l, "  target {triple}: found in the sysroot", "  target {triple}: encontrado no sysroot", "  target {triple}: encontrado en el sysroot")),
            Some(_) => missing.push(format!("rustup target add {triple}")),
            None => missing.push(tr!(
                l,
                "rustup not found (needs `rustup target add {triple}`)",
                "rustup não encontrado (precisa de `rustup target add {triple}`)",
                "rustup no encontrado (necesita `rustup target add {triple}`)"
            )),
        }
        match (cx.req.host, cx.req.target) {
            (Target::Linux, Target::Windows) => {
                if capture("x86_64-w64-mingw32-gcc", &["--version"]).is_some() {
                    cx.log(Lv::Out, ts!(l, "  linker x86_64-w64-mingw32-gcc: found", "  linker x86_64-w64-mingw32-gcc: encontrado", "  linker x86_64-w64-mingw32-gcc: encontrado"));
                } else {
                    missing.push("mingw-w64 (Arch/CachyOS: sudo pacman -S mingw-w64-gcc | Debian/Ubuntu: sudo apt install gcc-mingw-w64-x86-64)".to_owned());
                }
            }
            _ => missing.push(
                ts!(
                    l,
                    "building for Linux from Windows is not supported: build on Linux (or WSL)",
                    "compilar para Linux a partir do Windows não é suportado: compile num Linux (ou WSL)",
                    "compilar para Linux desde Windows no está soportado: compila en Linux (o WSL)"
                )
                .to_owned(),
            ),
        }
        if !missing.is_empty() {
            w.cross_ok = false;
            state = StepState::Warn;
            cx.log(Lv::Warn, ts!(l, "  cross build unavailable; missing:", "  build cruzado indisponível; falta:", "  compilación cruzada no disponible; falta:"));
            for m in &missing {
                cx.log(Lv::Warn, format!("    - {m}"));
            }
            if cx.req.package {
                return Err(tr!(l, "missing for the release: {}", "falta para o release: {}", "falta para el release: {}", missing.join("; ")));
            }
            cx.log(
                Lv::Warn,
                ts!(
                    l,
                    "  the installer will only prepare folders, assets, scripts and launcher.toml; the binaries must be built on the destination OS (or already exist in target/<triple>/release/)",
                    "  o instalador só prepara pastas, assets, scripts e launcher.toml; os binários precisam ser compilados no SO de destino (ou já existir em target/<triple>/release/)",
                    "  el instalador solo prepara carpetas, assets, scripts y launcher.toml; los binarios deben compilarse en el SO de destino (o ya existir en target/<triple>/release/)"
                ),
            );
        }
    } else if cx.req.host == Target::Windows {
        if w.host_triple.contains("msvc") {
            if Command::new("where").arg("link.exe").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success()) {
                cx.log(Lv::Out, ts!(l, "  MSVC linker (link.exe): found", "  linker MSVC (link.exe): encontrado", "  linker MSVC (link.exe): encontrado"));
            } else {
                state = StepState::Warn;
                cx.log(
                    Lv::Warn,
                    ts!(
                        l,
                        "  link.exe not in PATH: install the Visual Studio Build Tools (\"Desktop development with C++\") or open the launcher from the Developer Command Prompt",
                        "  link.exe fora do PATH: instale o Visual Studio Build Tools (carga \"Desenvolvimento para desktop com C++\") ou abra o launcher pelo \"Developer Command Prompt\"",
                        "  link.exe fuera del PATH: instala Visual Studio Build Tools (\"Desarrollo para el escritorio con C++\") o abre el launcher desde el \"Developer Command Prompt\""
                    ),
                );
            }
        } else if capture("gcc", &["--version"]).is_none() {
            state = StepState::Warn;
            cx.log(
                Lv::Warn,
                ts!(
                    l,
                    "  gcc not found: the gnu host needs MinGW-w64 (mlua vendored builds Lua in C)",
                    "  gcc não encontrado: o host gnu precisa do MinGW-w64 (mlua vendored compila Lua em C)",
                    "  gcc no encontrado: el host gnu necesita MinGW-w64 (mlua vendored compila Lua en C)"
                ),
            );
        }
    }
    Ok(state)
}

fn step_libs(cx: &Cx, _w: &mut Work) -> StepResult {
    let l = cx.lang();
    let (host, target) = (cx.req.host, cx.req.target);
    if host != target {
        let t = target.label();
        cx.log(
            Lv::Warn,
            tr!(
                l,
                "  {t} libraries can only be checked on {t} itself: skipped",
                "  bibliotecas de {t} só podem ser verificadas no próprio {t}: pulado",
                "  las bibliotecas de {t} solo se pueden verificar en el propio {t}: omitido"
            ),
        );
        return Ok(StepState::Skipped);
    }
    match target {
        Target::Linux if cx.req.prebuilt => libs_linux_runtime(cx, StepState::Ok),
        Target::Linux => libs_linux(cx),
        Target::Windows => libs_windows(cx),
    }
}

fn libs_linux(cx: &Cx) -> StepResult {
    let l = cx.lang();
    let mut state = StepState::Ok;
    // C compiler: required (mlua "vendored" builds Lua 5.4 in C).
    if ["cc", "gcc", "clang"].iter().any(|c| capture(c, &["--version"]).is_some()) {
        cx.log(Lv::Out, ts!(l, "  C compiler: found", "  compilador C: encontrado", "  compilador C: encontrado"));
    } else {
        return Err(ts!(
            l,
            "no C compiler (cc/gcc/clang): the engine builds Lua in C (mlua vendored). Arch/CachyOS: sudo pacman -S base-devel | Debian/Ubuntu: sudo apt install build-essential",
            "nenhum compilador C (cc/gcc/clang): a engine compila o Lua em C (mlua vendored). Arch/CachyOS: sudo pacman -S base-devel | Debian/Ubuntu: sudo apt install build-essential",
            "ningún compilador C (cc/gcc/clang): el motor compila Lua en C (mlua vendored). Arch/CachyOS: sudo pacman -S base-devel | Debian/Ubuntu: sudo apt install build-essential"
        )
        .to_owned());
    }
    let mut missing: Vec<&LinuxLib> = Vec::new();
    let mut pkgconfig = true;
    for lib in LINUX_BUILD_LIBS.iter().chain(LINUX_OPTIONAL_LIBS.iter()) {
        let name = lib.name;
        match pc_exists(lib.pc) {
            Some(true) => cx.log(Lv::Out, format!("  OK     {name}")),
            Some(false) => {
                let required = LINUX_BUILD_LIBS.iter().any(|b| b.pc == lib.pc);
                let note = if required { ts!(l, " (required to build)", " (necessária para compilar)", " (necesaria para compilar)") } else { "" };
                cx.log(Lv::Warn, tr!(l, "  MISSING  {name}{note}", "  FALTA  {name}{note}", "  FALTA  {name}{note}"));
                missing.push(lib);
            }
            None => {
                pkgconfig = false;
                break;
            }
        }
    }
    if !pkgconfig {
        cx.log(
            Lv::Warn,
            ts!(
                l,
                "  pkg-config not found: cannot check the -dev packages; cargo will complain if one is missing (Arch/CachyOS: sudo pacman -S pkgconf)",
                "  pkg-config não encontrado: não consigo conferir os pacotes -dev; o cargo avisará se faltar algum (Arch/CachyOS: sudo pacman -S pkgconf)",
                "  pkg-config no encontrado: no puedo comprobar los paquetes -dev; cargo avisará si falta alguno (Arch/CachyOS: sudo pacman -S pkgconf)"
            ),
        );
        state = StepState::Warn;
    }
    if !missing.is_empty() {
        state = StepState::Warn;
        for h in install_hints(l, &missing) {
            cx.log(Lv::Warn, h);
        }
    }
    libs_linux_runtime(cx, state)
}

/// Run-time graphics and audio libraries: warning only.
fn libs_linux_runtime(cx: &Cx, mut state: StepState) -> StepResult {
    let l = cx.lang();
    match ldconfig_text() {
        Some(t) => {
            let items: [(&str, &str, &str); 3] = [
                ("libvulkan.so.1", ts!(l, "Vulkan loader (preferred wgpu backend)", "loader Vulkan (backend wgpu preferido)", "loader Vulkan (backend wgpu preferido)"), "Arch/CachyOS: vulkan-icd-loader + driver (nvidia-utils / vulkan-radeon / vulkan-intel) | Debian/Ubuntu: libvulkan1 + mesa-vulkan-drivers"),
                ("libGL.so.1", ts!(l, "OpenGL (macroquad and wgpu fallback)", "OpenGL (macroquad e reserva do wgpu)", "OpenGL (macroquad y reserva de wgpu)"), "Arch/CachyOS: libglvnd | Debian/Ubuntu: libgl1"),
                ("libasound.so.2", ts!(l, "ALSA at run time", "ALSA em tempo de execução", "ALSA en tiempo de ejecución"), "Arch/CachyOS: alsa-lib | Debian/Ubuntu: libasound2"),
            ];
            for (lib, what, pkgs) in items {
                if t.contains(lib) {
                    cx.log(Lv::Out, format!("  OK     {what}"));
                } else {
                    state = StepState::Warn;
                    cx.log(Lv::Warn, tr!(l, "  MISSING  {what} ({lib}) -> {pkgs}", "  FALTA  {what} ({lib}) -> {pkgs}", "  FALTA  {what} ({lib}) -> {pkgs}"));
                }
            }
        }
        None => {
            state = StepState::Warn;
            cx.log(
                Lv::Warn,
                ts!(
                    l,
                    "  ldconfig unavailable: could not check Vulkan/GL at run time",
                    "  ldconfig indisponível: não consegui conferir Vulkan/GL em tempo de execução",
                    "  ldconfig no disponible: no pude comprobar Vulkan/GL en tiempo de ejecución"
                ),
            );
        }
    }
    Ok(state)
}

fn libs_windows(cx: &Cx) -> StepResult {
    let l = cx.lang();
    let sys = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("C:\\Windows")).join("System32");
    let mut state = StepState::Ok;
    let vk = sys.join("vulkan-1.dll").is_file();
    let dx = sys.join("d3d12.dll").is_file();
    if vk {
        cx.log(Lv::Out, ts!(l, "  OK     Vulkan (vulkan-1.dll): video driver installed", "  OK     Vulkan (vulkan-1.dll): driver de vídeo instalado", "  OK     Vulkan (vulkan-1.dll): driver de vídeo instalado"));
    } else {
        cx.log(
            Lv::Warn,
            ts!(
                l,
                "  MISSING  vulkan-1.dll: update the GPU driver (NVIDIA/AMD/Intel); without Vulkan wgpu uses DX12 and macroquad uses OpenGL",
                "  FALTA  vulkan-1.dll: atualize o driver da GPU (NVIDIA/AMD/Intel); sem Vulkan o wgpu usa DX12 e o macroquad usa OpenGL",
                "  FALTA  vulkan-1.dll: actualiza el driver de la GPU (NVIDIA/AMD/Intel); sin Vulkan wgpu usa DX12 y macroquad usa OpenGL"
            ),
        );
    }
    if dx {
        cx.log(Lv::Out, "  OK     DirectX 12 (d3d12.dll)");
    } else {
        cx.log(
            Lv::Warn,
            ts!(
                l,
                "  MISSING  d3d12.dll: the wgpu DX12 backend does not exist on this Windows",
                "  FALTA  d3d12.dll: o backend DX12 do wgpu não existe neste Windows",
                "  FALTA  d3d12.dll: el backend DX12 de wgpu no existe en este Windows"
            ),
        );
    }
    if !vk && !dx {
        state = StepState::Warn;
        cx.log(
            Lv::Warn,
            ts!(
                l,
                "  neither Vulkan nor DX12: use the macroquad (OpenGL) mode in the launcher",
                "  sem Vulkan nem DX12: use o modo macroquad (OpenGL) no launcher",
                "  sin Vulkan ni DX12: usa el modo macroquad (OpenGL) en el launcher"
            ),
        );
    }
    if sys.join("opengl32.dll").is_file() {
        cx.log(Lv::Out, "  OK     OpenGL (opengl32.dll)");
    } else {
        state = StepState::Warn;
        cx.log(Lv::Warn, ts!(l, "  MISSING  opengl32.dll: the macroquad game needs it", "  FALTA  opengl32.dll: o jogo macroquad precisa dele", "  FALTA  opengl32.dll: el juego macroquad lo necesita"));
    }
    cx.log(Lv::Out, ts!(l, "  audio: WASAPI ships with Windows (nothing to install)", "  áudio: WASAPI vem com o Windows (nada a instalar)", "  audio: WASAPI viene con Windows (nada que instalar)"));
    Ok(state)
}

fn step_guard(cx: &Cx, w: &mut Work) -> StepResult {
    let l = cx.lang();
    w.before = fingerprint(&cx.req.project);
    let n = w.before.len();
    cx.log(Lv::Out, tr!(l, "  {n} protected file(s) recorded (hash before the installation)", "  {n} arquivo(s) protegidos registrados (hash antes da instalação)", "  {n} archivo(s) protegidos registrados (hash antes de la instalación)"));
    for r in PROTECTED {
        if !cx.req.project.join(r).exists() {
            cx.log(Lv::Warn, tr!(l, "  protected path missing in the project: {r}", "  protegido ausente no projeto: {r}", "  protegido ausente en el proyecto: {r}"));
        }
    }
    let (p, d) = (norm(&cx.req.project), norm(&cx.req.install_dir));
    // A release only writes to its own folder in dist/ (checked by `package`): nothing to back up.
    if !cx.req.package && (d.starts_with(&p) || p.starts_with(&d)) {
        let backup = cx.req.project.join(format!("backup-protegidos-{}", now_unix()));
        let mut n = 0usize;
        for r in PROTECTED {
            let src = cx.req.project.join(r);
            let dst = backup.join(r);
            if src.is_dir() {
                cx.copy_tree(&src, &dst, &mut n)?;
            } else if src.is_file() {
                if let Some(par) = dst.parent() {
                    cx.mkdir(par)?;
                }
                fs::copy(&src, &dst).map_err(|e| tr!(l, "backup of {}: {e}", "backup de {}: {e}", "copia de {}: {e}", src.display()))?;
                n += 1;
            }
        }
        cx.log(Lv::Warn, tr!(l, "  backup of {n} protected file(s) in {}", "  backup de {n} arquivo(s) protegidos em {}", "  copia de {n} archivo(s) protegidos en {}", backup.display()));
        return Ok(StepState::Warn);
    }
    Ok(StepState::Ok)
}

fn cargo_build(cx: &Cx, w: &Work, extra: &[&str]) -> Result<bool, String> {
    let mut args: Vec<&str> = vec!["build", "--release"];
    args.extend_from_slice(extra);
    if let Some(t) = w.triple {
        args.push("--target");
        args.push(t);
    }
    if cx.req.package {
        args.push("--locked");
        let env = release_env(&cx.req.project);
        let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
        return cx.run_logged(&w.cargo, &args, &cx.req.project, &env);
    }
    cx.run_logged(&w.cargo, &args, &cx.req.project, &[("CARGO_TERM_COLOR", "never")])
}

/// Release build: no symbols and no paths of this computer (home folder, user name) inside the executables.
fn release_env(project: &Path) -> Vec<(&'static str, String)> {
    let mut from: Vec<(PathBuf, &str)> = Vec::new();
    from.extend(home_dir().map(|h| (h, "/home")));
    from.extend(std::env::var_os("CARGO_HOME").filter(|v| !v.is_empty()).map(PathBuf::from).or_else(|| home_dir().map(|h| h.join(".cargo"))).map(|c| (c, "/cargo")));
    from.push((project.to_path_buf(), "/moonlua"));
    // The last match wins in rustc, so the most specific folder comes last. 0x1f separates the flags (paths may have spaces).
    let mut flags: Vec<String> = std::env::var("RUSTFLAGS").unwrap_or_default().split_whitespace().map(str::to_owned).collect();
    flags.extend(from.iter().map(|(p, to)| format!("--remap-path-prefix={}={to}", p.display())));
    let mut env = vec![("CARGO_TERM_COLOR", "never".to_owned()), ("CARGO_PROFILE_RELEASE_STRIP", "symbols".to_owned()), ("CARGO_ENCODED_RUSTFLAGS", flags.join("\u{1f}"))];
    // The same for the C code (Lua, ring). `cc` splits CFLAGS on spaces: a folder with a space stays out.
    let c: Vec<String> = from.iter().map(|(p, to)| format!("-ffile-prefix-map={}={to}", p.display())).filter(|f| !f.contains(' ')).collect();
    // Fixed, so a CARGO_TARGET_DIR of the user cannot make the release pick up an old executable.
    env.push(("CARGO_TARGET_DIR", project.join("target").display().to_string()));
    env.push(("CFLAGS_x86_64_pc_windows_gnu", c.join(" ")));
    env
}

fn package_cx(project: &Path, lang: Lang, sink: &Sink) -> Cx {
    let req = Request {
        lang,
        target: Target::Windows,
        host: Target::host(),
        project: project.to_path_buf(),
        install_dir: PathBuf::new(),
        pack_src: None,
        pack_name: String::new(),
        full_pack: false,
        project_assets: false,
        build_wgpu: false,
        shortcut: false,
        allow_in_project: true,
        check_only: false,
        font_env: String::new(),
        package: true,
        fetch: Fetch::Off,
        assets_only: false,
        reuse_assets: None,
        prebuilt: false,
    };
    Cx { req, sink: Arc::clone(sink), cancel: Arc::new(AtomicBool::new(false)) }
}

/// Another binary of the release (the launcher itself), with the same target and flags as the game.
pub fn build_for_package(project: &Path, lang: Lang, sink: &Sink, extra: &[&str]) -> Result<(), String> {
    let cx = package_cx(project, lang, sink);
    let Some((cargo, _)) = find_tool("cargo") else { return Err(missing_rust_msg(lang, cx.req.host)) };
    let w = Work { cargo, triple: Target::Windows.cross_triple(cx.req.host), ..Work::default() };
    if cargo_build(&cx, &w, extra)? { Ok(()) } else { Err(ts!(lang, "cargo build of the launcher failed", "cargo build do launcher falhou", "cargo build del launcher falló").to_owned()) }
}

/// Copies a tree with the release filter ([`is_junk`]).
pub fn copy_for_package(project: &Path, src: &Path, dst: &Path, lang: Lang, sink: &Sink) -> Result<usize, String> {
    let mut n = 0;
    package_cx(project, lang, sink).copy_tree(src, dst, &mut n)?;
    Ok(n)
}

fn step_build_game(cx: &Cx, w: &mut Work) -> StepResult {
    let l = cx.lang();
    if w.triple.is_some() && !w.cross_ok {
        cx.log(Lv::Warn, ts!(l, "  cross build unavailable: skipped", "  build cruzado indisponível: pulado", "  compilación cruzada no disponible: omitido"));
        return Ok(StepState::Skipped);
    }
    let game_failed = || {
        Err(tr!(
            l,
            "cargo build of the game ({GAME_BIN}) failed: see the errors above",
            "cargo build do jogo ({GAME_BIN}) falhou: veja os erros acima",
            "cargo build del juego ({GAME_BIN}) falló: mira los errores de arriba"
        ))
    };
    // The wgpu backend lives in the main binary (`--features wgpu-backend`): one build, one executable.
    if cx.req.build_wgpu {
        let args = ["--features", "wgpu-backend", "--bin", GAME_BIN];
        for attempt in 1..=2 {
            if cargo_build(cx, w, &args)? {
                return Ok(StepState::Ok);
            }
            if cx.req.package {
                return game_failed();
            }
            if attempt == 1 {
                cx.log(
                    Lv::Warn,
                    ts!(
                        l,
                        "  build with the wgpu backend failed; revalidating with another attempt (already built artifacts are reused)",
                        "  build com o backend wgpu falhou; revalidando com uma nova tentativa (artefatos já compilados são reaproveitados)",
                        "  la compilación con el backend wgpu falló; revalidando con otro intento (los artefactos ya compilados se reutilizan)"
                    ),
                );
            }
        }
        cx.log(
            Lv::Warn,
            ts!(
                l,
                "  FALLBACK: the wgpu backend did not build. Building only the macroquad game; the launcher switches to macroquad mode.",
                "  FALLBACK: o backend wgpu não compilou. Compilo só o jogo macroquad e o launcher passa para o modo macroquad.",
                "  FALLBACK: el backend wgpu no compiló. Compilo solo el juego macroquad y el launcher pasa al modo macroquad."
            ),
        );
        w.out.wgpu_fallback = true;
        return if cargo_build(cx, w, &["--bin", GAME_BIN])? { Ok(StepState::Warn) } else { game_failed() };
    }
    if cargo_build(cx, w, &["--bin", GAME_BIN])? { Ok(StepState::Ok) } else { game_failed() }
}

/// The wgpu backend is built into the main binary by the previous step: this one only reports it.
fn step_build_wgpu(cx: &Cx, w: &mut Work) -> StepResult {
    let l = cx.lang();
    if !cx.req.build_wgpu {
        cx.log(Lv::Out, ts!(l, "  wgpu backend off: only the macroquad game will be installed", "  backend wgpu desligado: só o jogo macroquad será instalado", "  backend wgpu desactivado: solo se instalará el juego macroquad"));
        w.out.wgpu_fallback = false;
        return Ok(StepState::Skipped);
    }
    if w.triple.is_some() && !w.cross_ok {
        cx.log(Lv::Warn, ts!(l, "  cross build unavailable: skipped", "  build cruzado indisponível: pulado", "  compilación cruzada no disponible: omitido"));
        return Ok(StepState::Skipped);
    }
    if w.out.wgpu_fallback {
        cx.log(Lv::Warn, ts!(l, "  wgpu backend not available in this build (fallback active)", "  backend wgpu indisponível neste build (fallback ativo)", "  backend wgpu no disponible en esta compilación (fallback activo)"));
        return Ok(StepState::Warn);
    }
    cx.log(
        Lv::Out,
        ts!(
            l,
            "  wgpu backend is part of the main binary (--features wgpu-backend); no separate target is needed",
            "  o backend wgpu faz parte do binário principal (--features wgpu-backend); nenhum alvo separado é necessário",
            "  el backend wgpu forma parte del binario principal (--features wgpu-backend); no hace falta un destino aparte"
        ),
    );
    Ok(StepState::Ok)
}

fn find_built(project: &Path, target: Target, host: Target, name: &str) -> Option<PathBuf> {
    let file = target.exe(name);
    let sub = |base: PathBuf| -> PathBuf { base.join("release").join(&file) };
    let mut cands = Vec::new();
    if target == host {
        cands.push(sub(project.join("target")));
    }
    for t in target.built_triples() {
        cands.push(sub(project.join("target").join(t)));
    }
    cands.into_iter().find(|p| p.is_file())
}

fn step_install_bins(cx: &Cx, w: &mut Work) -> StepResult {
    let r = &cx.req;
    let l = cx.lang();
    cx.mkdir(&r.install_dir)?;
    let mut state = StepState::Ok;
    let built = if r.prebuilt { Some(r.project.join(r.target.exe(GAME_BIN))) } else { find_built(&r.project, r.target, r.host, GAME_BIN) };
    match built {
        Some(src) => {
            let name = r.target.exe(GAME_BIN);
            cx.install_file(&src, &r.install_dir.join(&name))?;
            w.out.game_bin = Some(name);
        }
        None if r.target == r.host => {
            return Err(tr!(
                l,
                "binary {GAME_BIN} not found in target/release/: the game build did not produce the file",
                "binário {GAME_BIN} não encontrado em target/release/: o build do jogo não gerou o arquivo",
                "binario {GAME_BIN} no encontrado en target/release/: la compilación del juego no generó el archivo"
            ));
        }
        None => {
            state = StepState::Warn;
            let (tl, dir) = (r.target.label(), r.install_dir.display());
            cx.log(
                Lv::Warn,
                tr!(
                    l,
                    "  {GAME_BIN} not built for {tl}: build it on {tl} and copy it to {dir}",
                    "  {GAME_BIN} não compilado para {tl}: compile no {tl} e copie para {dir}",
                    "  {GAME_BIN} no compilado para {tl}: compílalo en {tl} y cópialo a {dir}"
                ),
            );
        }
    }
    // One executable: built with `--features wgpu-backend`, it is also the wgpu target.
    if r.prebuilt {
        copy_prebuilt_extras(cx)?;
    }
    let has_wgpu = !r.prebuilt || r.project.join(select_script(r.target)).is_file();
    if r.build_wgpu && has_wgpu && !w.out.wgpu_fallback {
        w.out.wgpu_bin = w.out.game_bin.clone();
    }
    Ok(state)
}

/// Start script of the wgpu Select: only exists when the game was built with that backend.
fn select_script(target: Target) -> &'static str {
    if target == Target::Windows { "MoonLua-Select.cmd" } else { "moonlua-select.sh" }
}

fn copy_project_assets(cx: &Cx) -> Result<usize, String> {
    let l = cx.lang();
    let (src, dst) = (cx.req.project.join("assets"), cx.req.install_dir.join("assets"));
    let mut k = 0usize;
    if src.is_dir() && norm(&src) != norm(&dst) {
        cx.detail(ts!(l, "copying the project assets/…", "copiando assets/ do projeto…", "copiando assets/ del proyecto…"));
        cx.copy_tree(&src, &dst, &mut k)?;
        cx.log(Lv::Out, tr!(l, "  project assets/: {k} file(s)", "  assets/ do projeto: {k} arquivo(s)", "  assets/ del proyecto: {k} archivo(s)"));
    }
    Ok(k)
}

/// Official `funkin.assets` in `assets/`, downloaded only when something is missing or a repair was requested.
/// Returns whether `assets/` is complete. A failed download leaves the current files as they were.
fn official_assets(cx: &Cx) -> Result<(bool, StepState), String> {
    let r = &cx.req;
    let l = cx.lang();
    let assets = r.install_dir.join("assets");
    cx.guard(&assets)?;
    cx.mkdir(&r.install_dir)?;
    if r.fetch == Fetch::Missing {
        let previous = r.reuse_assets.as_ref().filter(|p| !funkin_assets::missing(&assets).is_empty() && funkin_assets::missing(p).is_empty());
        if let Some(p) = previous {
            let mut k = 0usize;
            cx.copy_tree(p, &assets, &mut k)?;
            cx.log(Lv::Out, tr!(l, "  {k} file(s) reused from {}", "  {k} arquivo(s) reaproveitados de {}", "  {k} archivo(s) reutilizados de {}", p.display()));
        }
        if funkin_assets::missing(&assets).is_empty() {
            cx.log(Lv::Out, ts!(l, "  assets/ is already complete: nothing to download", "  assets/ já está completa: nada a baixar", "  assets/ ya está completa: nada que descargar"));
            return Ok((true, StepState::Ok));
        }
    }
    cx.log(Lv::Cmd, format!("GET {FUNKIN_ASSETS_URL}"));
    let mut lines = funkin_assets::progress_lines(l);
    let done = funkin_assets::install_official(&r.install_dir, &Cancel(Arc::clone(&cx.cancel)), &mut |p| {
        if let Some((text, logged)) = lines(p) {
            if logged {
                cx.log(Lv::Out, format!("  {text}"));
            }
            cx.detail(text);
        }
    });
    match done {
        Ok(()) => {
            cx.log(Lv::Out, tr!(l, "  official assets installed in {}", "  assets oficiais instalados em {}", "  assets oficiales instalados en {}", assets.display()));
            Ok((true, StepState::Ok))
        }
        Err(DlError::Cancelled) => Err(cx.cancelled_msg()),
        Err(e) if r.package || r.assets_only => Err(funkin_assets::explain(&e, l)),
        Err(e) => {
            let e = funkin_assets::explain(&e, l);
            cx.log(Lv::Warn, tr!(l, "  FALLBACK: could not download funkin.assets ({e}); using the assets of this computer", "  FALLBACK: não consegui baixar o funkin.assets ({e}); usando os assets deste computador", "  FALLBACK: no pude descargar funkin.assets ({e}); usando los assets de este equipo"));
            Ok((funkin_assets::missing(&assets).is_empty(), StepState::Warn))
        }
    }
}

fn step_assets(cx: &Cx, _w: &mut Work) -> StepResult {
    let r = &cx.req;
    let l = cx.lang();
    let mut n = 0usize;
    let mut state = StepState::Ok;
    if r.fetch != Fetch::Off {
        // The project's files count for "already complete".
        if r.project_assets {
            n += copy_project_assets(cx)?;
        }
        let (complete, st) = official_assets(cx)?;
        state = st;
        if r.assets_only || (complete && !r.full_pack) {
            return Ok(state);
        }
    }
    if r.package && !r.project_assets {
        // The game finds its folder by looking for `assets/`, so it exists even when empty.
        cx.mkdir(&r.install_dir.join("assets"))?;
        cx.log(Lv::Warn, ts!(l, "  release without assets: assets/ is empty", "  release sem assets: assets/ vai vazia", "  release sin assets: assets/ va vacía"));
        return Ok(StepState::Skipped);
    }
    let cands = source_candidates(r);
    if cands.is_empty() {
        cx.log(Lv::Warn, ts!(l, "  no asset source found (give the funkin.assets folder)", "  nenhuma fonte de assets encontrada (informe a pasta do funkin.assets)", "  no se encontró ninguna fuente de assets (indica la carpeta de funkin.assets)"));
    }
    for c in &cands {
        cx.log(Lv::Out, tr!(l, "  candidate source: {}", "  fonte candidata: {}", "  fuente candidata: {}", c.path.display()));
    }
    let assets_dir = r.install_dir.join("assets");
    let mut missing: Vec<String> = Vec::new();

    // fonts/vcr.ttf: the first source that has it, otherwise the next one (automatic fallback between sources).
    match cands.iter().find_map(|c| find_font(&c.path).map(|f| (c, f))) {
        Some((c, f)) => {
            let dst = assets_dir.join("fonts").join(f.file_name().unwrap_or_else(|| std::ffi::OsStr::new("vcr.ttf")));
            cx.install_file(&f, &dst)?;
            cx.log(Lv::Out, tr!(l, "  fonts/vcr.ttf <- {}", "  fonts/vcr.ttf <- {}", "  fonts/vcr.ttf <- {}", c.path.display()));
        }
        None => missing.push("fonts/vcr.ttf".to_owned()),
    }
    for name in ["charSelect", "freeplay"] {
        match cands.iter().find_map(|c| find_image_dir(&c.path, name).map(|d| (c, d))) {
            Some((c, d)) => {
                let dst = assets_dir.join("preload").join("images").join(name);
                let mut k = 0usize;
                cx.copy_tree(&d, &dst, &mut k)?;
                n += k;
                cx.log(Lv::Out, tr!(l, "  preload/images/{name}: {k} file(s) <- {}", "  preload/images/{name}: {k} arquivo(s) <- {}", "  preload/images/{name}: {k} archivo(s) <- {}", c.path.display()));
            }
            None => missing.push(format!("preload/images/{name}")),
        }
    }

    if r.full_pack {
        match cands.iter().find(|c| !c.is_project_assets) {
            Some(c) => {
                let dst = r.install_dir.join("dependencies").join(&r.pack_name);
                if norm(&c.path) == norm(&dst) {
                    cx.log(Lv::Out, ts!(l, "  the full pack is already at the destination", "  pacote completo já está no destino", "  el paquete completo ya está en el destino"));
                } else {
                    let mut k = 0usize;
                    cx.detail(ts!(l, "copying the full pack…", "copiando o pacote completo…", "copiando el paquete completo…"));
                    cx.copy_tree(&c.path, &dst, &mut k)?;
                    n += k;
                    let pn = &r.pack_name;
                    cx.log(Lv::Out, tr!(l, "  dependencies/{pn}: {k} file(s) <- {}", "  dependencies/{pn}: {k} arquivo(s) <- {}", "  dependencies/{pn}: {k} archivo(s) <- {}", c.path.display()));
                }
            }
            None => cx.log(
                Lv::Warn,
                ts!(
                    l,
                    "  full pack requested, but no funkin.assets folder was found",
                    "  pacote completo pedido, mas nenhuma pasta de funkin.assets foi encontrada",
                    "  se pidió el paquete completo, pero no se encontró ninguna carpeta funkin.assets"
                ),
            ),
        }
    }
    if r.project_assets && r.fetch == Fetch::Off {
        n += copy_project_assets(cx)?;
    }
    if missing.is_empty() {
        cx.log(Lv::Out, tr!(l, "  {n} asset file(s) installed", "  {n} arquivo(s) de assets instalados", "  {n} archivo(s) de assets instalados"));
        Ok(state)
    } else {
        let m = missing.join(", ");
        cx.log(Lv::Warn, tr!(l, "  not found in any source: {m}", "  não achei em nenhuma fonte: {m}", "  no se encontró en ninguna fuente: {m}"));
        Ok(StepState::Warn)
    }
}

fn step_shortcut(cx: &Cx, w: &mut Work) -> StepResult {
    let r = &cx.req;
    let l = cx.lang();
    let with_wgpu = w.out.wgpu_bin.is_some();
    let mut state = StepState::Ok;
    let script_name = if r.target == Target::Windows { "MoonLua.cmd" } else { "moonlua.sh" };
    let select_name = select_script(r.target);
    let script = r.install_dir.join(script_name);
    let select_script = r.install_dir.join(select_name);
    let body = if r.target == Target::Windows { windows_script() } else { linux_script() };
    cx.write_file(&script, body.as_bytes())?;
    make_executable(&script);
    cx.log(Lv::Out, tr!(l, "  start script (full game): {}", "  script de início (jogo completo): {}", "  script de inicio (juego completo): {}", script.display()));
    // O Select em wgpu tem script próprio e só existe com o backend wgpu instalado; sem ele, nada é criado.
    if with_wgpu {
        let sel_body = if r.target == Target::Windows { windows_select_script() } else { linux_select_script() };
        cx.write_file(&select_script, sel_body.as_bytes())?;
        make_executable(&select_script);
        cx.log(Lv::Out, tr!(l, "  wgpu Select script: {}", "  script do Select em wgpu: {}", "  script del Select en wgpu: {}", select_script.display()));
    }
    if w.out.game_bin.is_none() {
        cx.log(Lv::Warn, ts!(l, "  the script points to binaries that do not exist in this destination yet", "  o script aponta para binários que ainda não existem neste destino", "  el script apunta a binarios que aún no existen en este destino"));
    }
    // Icons (embedded in the launcher): .png for the .desktop, .ico for the Windows shortcut.
    let png = r.install_dir.join(ICON_PNG_NAME);
    let ico = r.install_dir.join(ICON_ICO_NAME);
    cx.write_file(&png, ICON_PNG)?;
    cx.write_file(&ico, ICON_ICO)?;
    cx.log(Lv::Out, tr!(l, "  icons: {} and {}", "  ícones: {} e {}", "  iconos: {} y {}", png.display(), ico.display()));
    if !r.shortcut {
        cx.log(Lv::Out, ts!(l, "  shortcut off: only the script and the icons were created", "  atalho desligado: só o script e os ícones foram criados", "  acceso directo desactivado: solo se crearon el script y los iconos"));
        return Ok(state);
    }
    match (r.target, r.host) {
        (Target::Linux, Target::Linux) => {
            let apps = std::env::var_os("XDG_DATA_HOME")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .or_else(|| home_dir().map(|h| h.join(".local").join("share")))
                .map(|d| d.join("applications"));
            match apps {
                Some(dir) => {
                    let file = dir.join("moonlua-engine.desktop");
                    cx.write_file(&file, desktop_entry(&r.install_dir, &script, with_wgpu.then_some(select_script.as_path()), Some(&png)).as_bytes())?;
                    make_executable(&file);
                    cx.log(Lv::Out, tr!(l, "  menu shortcut: {}", "  atalho do menu: {}", "  acceso del menú: {}", file.display()));
                }
                None => {
                    state = StepState::Warn;
                    cx.log(Lv::Warn, ts!(l, "  HOME is not set: .desktop shortcut not created", "  HOME indefinido: atalho .desktop não criado", "  HOME sin definir: acceso .desktop no creado"));
                }
            }
        }
        (Target::Windows, Target::Windows) => {
            let ps = lnk_script(&script, &r.install_dir, Some(&ico));
            match cx.run_logged("powershell", &["-NoProfile", "-NonInteractive", "-Command", &ps], &r.install_dir, &[]) {
                Ok(true) => cx.log(Lv::Out, ts!(l, "  shortcuts created on the Desktop and in the Start Menu", "  atalhos criados na Área de Trabalho e no Menu Iniciar", "  accesos directos creados en el Escritorio y en el menú Inicio")),
                Ok(false) | Err(_) => {
                    state = StepState::Warn;
                    cx.log(Lv::Warn, tr!(l, "  could not create the .lnk; use {} directly", "  não consegui criar o .lnk; use {} diretamente", "  no pude crear el .lnk; usa {} directamente", script.display()));
                }
            }
        }
        (Target::Linux, Target::Windows) => {
            let file = r.install_dir.join("moonlua-engine.desktop");
            cx.write_file(&file, desktop_entry(Path::new("/opt/moonlua-engine"), Path::new("/opt/moonlua-engine/moonlua.sh"), with_wgpu.then_some(Path::new("/opt/moonlua-engine/moonlua-select.sh")), Some(Path::new("/opt/moonlua-engine/moonlua.png"))).as_bytes())?;
            cx.log(
                Lv::Warn,
                tr!(
                    l,
                    "  shortcut template in {}: adjust Exec=/Path=/Icon= to wherever the folder ends up on Linux",
                    "  modelo de atalho em {}: ajuste Exec=/Path=/Icon= para onde a pasta ficar no Linux",
                    "  plantilla de acceso en {}: ajusta Exec=/Path=/Icon= a donde quede la carpeta en Linux",
                    file.display()
                ),
            );
            state = StepState::Warn;
        }
        (Target::Windows, Target::Linux) => {
            cx.log(
                Lv::Out,
                ts!(
                    l,
                    "  the .lnk is created on Windows; use MoonLua.cmd (right click > Create shortcut) and moonlua.ico as its icon",
                    "  o .lnk é criado no Windows; use MoonLua.cmd (clique direito > Criar atalho) e moonlua.ico como ícone",
                    "  el .lnk se crea en Windows; usa MoonLua.cmd (clic derecho > Crear acceso directo) y moonlua.ico como icono"
                ),
            );
        }
    }
    Ok(state)
}

fn step_revalidate(cx: &Cx, w: &mut Work) -> StepResult {
    let r = &cx.req;
    let l = cx.lang();
    let mut state = StepState::Ok;
    let present = |name: &Option<String>| name.as_ref().is_some_and(|n| r.install_dir.join(n).is_file());
    if w.out.game_bin.is_some() && !present(&w.out.game_bin) {
        return Err(ts!(l, "the installed game vanished from the destination", "o jogo instalado sumiu do destino", "el juego instalado desapareció del destino").to_owned());
    }
    if w.out.wgpu_bin.is_some() && !present(&w.out.wgpu_bin) {
        cx.log(Lv::Warn, ts!(l, "  wgpu runner is not in the destination: fallback to macroquad", "  runner wgpu não está no destino: fallback para macroquad", "  el runner wgpu no está en el destino: fallback a macroquad"));
        w.out.wgpu_bin = None;
        w.out.wgpu_fallback = true;
        state = StepState::Warn;
    }
    if w.out.wgpu_bin.is_none() && r.build_wgpu && r.target == r.host {
        w.out.wgpu_fallback = true;
    }
    cx.log(Lv::Out, ts!(l, "  revalidating the assets in the destination (same rule as the launcher):", "  revalidando assets no destino (mesma regra do launcher):", "  revalidando los assets en el destino (misma regla que el launcher):"));
    let items = check_assets(&r.install_dir, &r.font_env, l);
    let mut missing = 0;
    for a in &items {
        if a.ok {
            cx.log(Lv::Out, format!("    OK     {}  {}", a.label, a.detail));
        } else {
            missing += 1;
            cx.log(Lv::Warn, format!("    {}  {}  {}", ts!(l, "MISSING", "FALTA", "FALTA"), a.label, a.detail));
        }
    }
    if missing > 0 {
        w.out.assets_fallback = true;
        state = StepState::Warn;
        cx.log(
            Lv::Warn,
            tr!(
                l,
                "  {missing} asset(s) in fallback: the Select uses rectangles/built-in font (require_assets will be turned off).",
                "  {missing} asset(s) em fallback: o Select usa retângulos/fonte embutida (require_assets será desligado).",
                "  {missing} asset(s) en fallback: el Select usa rectángulos/fuente integrada (require_assets se desactivará)."
            ),
        );
    }
    if r.prebuilt {
        return Ok(state);
    }
    let after = fingerprint(&r.project);
    let diff = diff_fingerprint(l, &w.before, &after);
    if diff.is_empty() {
        let n = after.len();
        cx.log(Lv::Out, tr!(l, "  protected files intact ({n} checked)", "  arquivos protegidos intactos ({n} conferidos)", "  archivos protegidos intactos ({n} comprobados)"));
    } else {
        for d in &diff {
            cx.log(Lv::Err, tr!(l, "  PROTECTED FILE CHANGED: {d}", "  PROTEGIDO ALTERADO: {d}", "  PROTEGIDO MODIFICADO: {d}"));
        }
        return Err(ts!(
            l,
            "protected files changed during the installation (restore them from the backup/git)",
            "arquivos protegidos foram alterados durante a instalação (restaure pelo backup/git)",
            "los archivos protegidos cambiaron durante la instalación (restáuralos desde la copia/git)"
        )
        .to_owned());
    }
    Ok(state)
}

// ───────────────────────────── entry point ─────────────────────────────

/// Runs the installer (blocking; call from a thread). Never panics.
pub fn run(req: Request, sink: Sink, cancel: Arc<AtomicBool>) -> Outcome {
    let cx = Cx { req, sink, cancel };
    let l = cx.lang();
    let mut w = Work::default();
    w.out.target = Some(cx.req.target);
    w.out.install_dir = cx.req.install_dir.clone();
    w.out.check_only = cx.req.check_only;
    w.out.assets_only = cx.req.assets_only;
    let (tl, dir) = (cx.req.target.label(), cx.req.install_dir.display());
    cx.log(
        Lv::Sys,
        if cx.req.check_only {
            tr!(l, "══ requirements check for {tl} in {dir}", "══ verificação de requisitos para {tl} em {dir}", "══ verificación de requisitos para {tl} en {dir}")
        } else {
            tr!(l, "══ installation for {tl} in {dir}", "══ instalação para {tl} em {dir}", "══ instalación para {tl} en {dir}")
        },
    );
    let result = pipeline(&cx, &mut w);
    let mut out = std::mem::take(&mut w.out);
    match result {
        Ok(()) => {
            out.ok = true;
            out.summary = if out.check_only {
                ts!(l, "Requirements checked.", "Requisitos verificados.", "Requisitos verificados.")
            } else if out.assets_only {
                ts!(l, "Official assets installed.", "Assets oficiais instalados.", "Assets oficiales instalados.")
            } else if out.wgpu_fallback || out.assets_fallback {
                ts!(l, "Installed with fallback (see the warnings in the console).", "Instalado com fallback (veja os avisos no console).", "Instalado con fallback (mira los avisos en la consola).")
            } else {
                ts!(l, "Installation finished.", "Instalação concluída.", "Instalación terminada.")
            }
            .to_owned();
            cx.log(Lv::Sys, format!("══ {}", out.summary));
        }
        Err(e) => {
            out.ok = false;
            out.cancelled = cx.cancel.load(Ordering::Relaxed);
            out.summary = tr!(l, "Failed: {e}", "Falhou: {e}", "Falló: {e}");
            cx.log(Lv::Err, format!("══ {}", out.summary));
            // Even after a failure, confirm that the protected files did not change.
            if !w.before.is_empty() {
                let diff = diff_fingerprint(l, &w.before, &fingerprint(&cx.req.project));
                if diff.is_empty() {
                    cx.log(Lv::Out, ts!(l, "   protected files intact", "   arquivos protegidos intactos", "   archivos protegidos intactos"));
                } else {
                    for d in diff {
                        cx.log(Lv::Err, tr!(l, "   PROTECTED FILE CHANGED: {d}", "   PROTEGIDO ALTERADO: {d}", "   PROTEGIDO MODIFICADO: {d}"));
                    }
                }
            }
        }
    }
    cx.detail(out.summary.clone());
    out
}

fn pipeline(cx: &Cx, w: &mut Work) -> Result<(), String> {
    if cx.req.assets_only {
        for i in 0..STEP_COUNT {
            cx.st(i, StepState::Skipped);
        }
        cx.run_step(7, |cx| step_assets(cx, w))?;
        return Ok(());
    }
    cx.run_step(0, |cx| step_paths(cx, w))?;
    if cx.req.prebuilt {
        // No Rust and no source code: nothing to check, protect or build.
        for i in [1, 3, 4, 5] {
            cx.st(i, StepState::Skipped);
        }
    } else {
        cx.run_step(1, |cx| step_toolchain(cx, w))?;
    }
    cx.run_step(2, |cx| step_libs(cx, w))?;
    if cx.req.check_only {
        for i in 3..STEP_COUNT {
            cx.st(i, StepState::Skipped);
        }
        return Ok(());
    }
    if !cx.req.prebuilt {
        cx.run_step(3, |cx| step_guard(cx, w))?;
        cx.run_step(4, |cx| step_build_game(cx, w))?;
        cx.run_step(5, |cx| step_build_wgpu(cx, w))?;
    }
    cx.run_step(6, |cx| step_install_bins(cx, w))?;
    cx.run_step(7, |cx| step_assets(cx, w))?;
    cx.run_step(8, |cx| step_shortcut(cx, w))?;
    cx.run_step(9, |cx| step_revalidate(cx, w))?;
    Ok(())
}

// ───────────────────────────── tests ─────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    type Logs = Arc<Mutex<Vec<(Lv, String)>>>;
    type Steps = Arc<Mutex<BTreeMap<usize, StepState>>>;

    fn tmp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("moonlua_inst_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).expect("mkdir");
        p
    }

    fn collect() -> (Sink, Logs, Steps) {
        let logs = Arc::new(Mutex::new(Vec::new()));
        let steps = Arc::new(Mutex::new(BTreeMap::new()));
        let (l2, s2) = (Arc::clone(&logs), Arc::clone(&steps));
        let sink: Sink = Arc::new(move |m| match m {
            Msg::Log(lv, t) => l2.lock().expect("lock").push((lv, t)),
            Msg::Step(i, s) => {
                s2.lock().expect("lock").insert(i, s);
            }
            Msg::Detail(_) => {}
        });
        (sink, logs, steps)
    }

    fn base_req(lang: Lang, project: PathBuf, install_dir: PathBuf) -> Request {
        Request {
            lang,
            target: Target::Linux,
            host: Target::Linux,
            project,
            install_dir,
            pack_src: None,
            pack_name: "funkin.assets".into(),
            full_pack: false,
            project_assets: false,
            build_wgpu: false,
            shortcut: false,
            allow_in_project: false,
            check_only: false,
            font_env: String::new(),
            package: false,
            fetch: Fetch::Off,
            assets_only: false,
            reuse_assets: None,
            prebuilt: false,
        }
    }

    /// What a published package has. `wgpu` = with the script of the Select.
    fn toy_release(name: &str, wgpu: bool) -> PathBuf {
        let p = tmp(name);
        for d in ["assets", "mods"] {
            fs::create_dir_all(p.join(d)).expect("mkdir");
        }
        fs::write(p.join(Target::host().exe(GAME_BIN)), b"game v2").expect("w");
        fs::write(p.join(Target::host().exe(LAUNCHER_BIN)), b"launcher v2").expect("w");
        fs::write(p.join(LAUNCHER_SH), b"#!/bin/sh").expect("w");
        fs::write(p.join("mods/README.md"), b"guide").expect("w");
        fs::create_dir_all(p.join("overlays/gb-1/1/files")).expect("mkdir");
        fs::write(p.join("overlays/gb-1/1/files/a.json"), b"novo").expect("w");
        if wgpu {
            fs::write(p.join(select_script(Target::host())), b"").expect("w");
        }
        p
    }

    fn release_req(rel: &Path, dst: &Path) -> Request {
        let mut req = base_req(Lang::Pt, rel.to_path_buf(), dst.to_path_buf());
        (req.host, req.target) = (Target::host(), Target::host());
        (req.prebuilt, req.project_assets, req.build_wgpu, req.fetch) = (true, true, true, Fetch::Missing);
        req
    }

    #[test]
    fn detects_a_prebuilt_release() {
        let h = Target::host();
        let (rel, src, none) = (toy_release("det_rel", true), tmp("det_src"), PathBuf::from("/nao/existe"));
        fs::write(src.join("Cargo.toml"), b"").expect("w");
        assert_eq!(install_source(rel.clone(), None, h), (rel.clone(), true));
        // The launcher may be opened with another current folder.
        assert_eq!(install_source(none.clone(), Some(&rel), h), (rel.clone(), true));
        // The source code always wins, even with an executable beside it.
        assert_eq!(install_source(src.clone(), Some(&rel), h), (src.clone(), false));
        fs::write(src.join(h.exe(GAME_BIN)), b"x").expect("w");
        assert_eq!(install_source(src.clone(), None, h), (src.clone(), false));
        assert_eq!(install_source(none.clone(), None, h), (none, false));
        for d in [rel, src] {
            let _ = fs::remove_dir_all(d);
        }
    }

    /// The reported bug: "Install" in a release folder, without `Cargo.toml`, cargo or a compiler.
    #[test]
    fn installs_from_a_prebuilt_release_without_cargo_toml() {
        let (rel, dst) = (toy_release("pre_rel", true), tmp("pre_dst"));
        funkin_assets::tests::fill(&rel.join("assets"));
        let inst = dst.join("moonlua");
        for round in 0..2 {
            let (sink, logs, steps) = collect();
            let o = run(release_req(&rel, &inst), sink, Arc::new(AtomicBool::new(false)));
            let text: Vec<String> = logs.lock().expect("lock").iter().map(|(_, t)| t.clone()).collect();
            let text = text.join("\n");
            assert!(o.ok && !o.wgpu_fallback && !o.assets_fallback, "{round}: {}\n{text}", o.summary);
            assert!(!text.contains("cargo") && !text.contains("GET "), "{text}");
            let game = Target::host().exe(GAME_BIN);
            assert_eq!((o.game_bin.as_deref(), o.wgpu_bin.as_deref()), (Some(game.as_str()), Some(game.as_str())));
            assert_eq!(fs::read(inst.join(&game)).ok().as_deref(), Some(&b"game v2"[..]));
            assert!(inst.join(Target::host().exe(LAUNCHER_BIN)).is_file() && inst.join("mods/README.md").is_file());
            assert!(inst.join(LAUNCHER_SH).is_file());
            // The second round finds the player's own copy, and keeps it.
            let overlay = inst.join("overlays/gb-1/1/files/a.json");
            assert_eq!(fs::read(&overlay).ok().as_deref(), Some(if round == 0 { &b"novo"[..] } else { b"meu" }));
            fs::write(&overlay, b"meu").expect("w");
            assert!(inst.join(select_script(Target::host())).is_file());
            assert!(funkin_assets::missing(&inst.join("assets")).is_empty());
            let steps = steps.lock().expect("lock");
            for i in [1, 3, 4, 5] {
                assert_eq!(steps.get(&i), Some(&StepState::Skipped), "step {i}");
            }
            assert_eq!(steps.get(&6), Some(&StepState::Ok));
        }
        for d in [rel, dst] {
            let _ = fs::remove_dir_all(d);
        }
    }

    /// Installing over the release itself keeps its executables.
    #[test]
    fn a_release_can_be_installed_in_place() {
        let rel = toy_release("pre_same", false);
        funkin_assets::tests::fill(&rel.join("assets"));
        let (sink, _l, _s) = collect();
        let o = run(release_req(&rel, &rel), sink, Arc::new(AtomicBool::new(false)));
        assert!(o.ok && o.wgpu_fallback && o.wgpu_bin.is_none(), "{}", o.summary);
        let game = rel.join(Target::host().exe(GAME_BIN));
        assert_eq!(fs::read(&game).ok().as_deref(), Some(&b"game v2"[..]));
        assert!(!PathBuf::from(format!("{}.old", game.display())).exists());
        let _ = fs::remove_dir_all(&rel);
    }

    #[test]
    fn a_release_refuses_the_other_system_and_a_destination_inside_its_assets() {
        let rel = toy_release("pre_bad", true);
        let mut other = release_req(&rel, &rel.join("x"));
        other.target = if Target::host() == Target::Linux { Target::Windows } else { Target::Linux };
        for req in [other, release_req(&rel, &rel.join("assets/x"))] {
            let (sink, _l, steps) = collect();
            assert!(!run(req, sink, Arc::new(AtomicBool::new(false))).ok);
            assert_eq!(steps.lock().expect("lock").get(&0), Some(&StepState::Failed));
        }
        assert!(!rel.join("assets/x").exists() && !rel.join("x").exists());
        let _ = fs::remove_dir_all(&rel);
    }

    /// A complete `assets/` never goes to the network, in the game folder or in the previous release.
    #[test]
    fn complete_assets_are_not_downloaded_again() {
        let p = tmp("assets_ok");
        let (game, previous) = (p.join("game"), p.join("previous/assets"));
        funkin_assets::tests::fill(&previous);
        for _ in 0..2 {
            let (sink, logs, steps) = collect();
            let mut req = base_req(Lang::Pt, p.join("no-project"), game.clone());
            req.fetch = Fetch::Missing;
            req.assets_only = true;
            // Only the first run finds the folder empty.
            req.reuse_assets = Some(previous.clone());
            let o = run(req, sink, Arc::new(AtomicBool::new(false)));
            assert!(o.ok && o.assets_only, "{}", o.summary);
            assert!(!logs.lock().expect("lock").iter().any(|(_, t)| t.contains("GET ")));
            assert_eq!(steps.lock().expect("lock").get(&4), Some(&StepState::Skipped));
            assert!(funkin_assets::missing(&game.join("assets")).is_empty());
        }
        let _ = fs::remove_dir_all(&p);
    }

    #[test]
    fn package_skips_mods_and_leftovers() {
        for bad in [".DS_Store", "MoonLua-http-nativo.patch", "moonlua-launcher.log", "launcher.toml.bak", "main.rs.orig", "a.txt~", "Thumbs.db"] {
            assert!(is_junk(bad), "{bad}");
        }
        for ok in ["Inst.ogg", "vcr.ttf", "numbers small0001.png", "FUNKIN-ASSETS-LICENSE.md", "log", "Animation.json"] {
            assert!(!is_junk(ok), "{ok}");
        }
        let p = tmp("pkg_src");
        fs::create_dir_all(p.join("mods/terceiro/images/freeplay")).expect("mkdir");
        fs::create_dir_all(p.join("assets")).expect("mkdir");
        let mut req = base_req(Lang::Pt, p.clone(), p.join("dist/x"));
        assert!(source_candidates(&req).iter().any(|s| s.path.ends_with("terceiro")));
        req.package = true;
        assert!(!source_candidates(&req).iter().any(|s| s.path.ends_with("terceiro")));
        let _ = fs::remove_dir_all(&p);
    }

    #[test]
    fn target_triples_and_names() {
        assert_eq!(Target::Linux.cross_triple(Target::Linux), None);
        assert_eq!(Target::Windows.cross_triple(Target::Linux), Some("x86_64-pc-windows-gnu"));
        assert_eq!(Target::Linux.cross_triple(Target::Windows), Some("x86_64-unknown-linux-gnu"));
        assert_eq!(Target::Windows.exe("moonlua-engine"), "moonlua-engine.exe");
        assert_eq!(Target::Linux.exe("moonlua-engine"), "moonlua-engine");
        assert_eq!(Target::host(), if cfg!(windows) { Target::Windows } else { Target::Linux });
    }

    #[test]
    fn default_dirs() {
        let base = Path::new("/x/launcher");
        assert_eq!(default_install_dir(Target::Windows, Target::Linux, base), base.join("dist").join("windows"));
        assert_eq!(default_install_dir(Target::Linux, Target::Windows, base), base.join("dist").join("linux"));
        let d = default_install_dir(Target::host(), Target::host(), base);
        assert!(d.ends_with("moonlua-engine") || d.ends_with("MoonLua"), "{d:?}");
    }

    #[test]
    fn rust_version_parse() {
        assert_eq!(parse_rust_version("rustc 1.97.0 (c980f4866 2026-06-30)"), Some((1, 97)));
        assert_eq!(parse_rust_version("cargo 1.85.1 (abc 2025-01-01)"), Some((1, 85)));
        assert_eq!(parse_rust_version("rustc 1.99.0-nightly (x)"), Some((1, 99)));
        assert_eq!(parse_rust_version("nada"), None);
        assert!((1, 84) < MIN_RUST && (1, 85) >= MIN_RUST);
    }

    #[test]
    fn desktop_and_scripts() {
        assert_eq!(exec_quote("/a b/$c\"d%"), "\"/a b/\\$c\\\"d%%\"");
        let d = desktop_entry(Path::new("/home/u/moon lua"), Path::new("/home/u/moon lua/moonlua.sh"), None, Some(Path::new("/home/u/moon lua/moonlua.png")));
        assert!(d.contains("Exec=\"/home/u/moon lua/moonlua.sh\"\n"));
        assert!(!d.contains("Actions=") && !d.contains("Desktop Action"), "sem backend wgpu não há ação de Select");
        assert!(d.contains("Icon=/home/u/moon lua/moonlua.png\n"));
        assert!(d.contains("Path=/home/u/moon lua\n") && d.contains("Categories=Game;"));
        assert!(!desktop_entry(Path::new("/a"), Path::new("/a/s.sh"), None, None).contains("Icon="));
        // Com o backend wgpu o menu de contexto ganha a ação do Select; o item principal segue sendo o jogo completo.
        let d = desktop_entry(Path::new("/a b"), Path::new("/a b/moonlua.sh"), Some(Path::new("/a b/moonlua-select.sh")), None);
        assert!(d.contains("Exec=\"/a b/moonlua.sh\"\n") && d.contains("Actions=Select;\n"), "{d}");
        assert!(d.contains("[Desktop Action Select]\n") && d.contains("Exec=\"/a b/moonlua-select.sh\"\n"), "{d}");
        assert!(d.find("Exec=\"/a b/moonlua.sh\"") < d.find("[Desktop Action Select]"), "o Exec principal vem antes da ação");
        // Scripts: o de início abre o jogo completo (sem --select e sem forçar variáveis); o do Select pede `--select`.
        let s = linux_script();
        assert!(s.starts_with("#!/bin/sh") && s.contains("moonlua-engine") && !s.contains("--select") && !s.contains("MOONLUA_"), "{s}");
        let ss = linux_select_script();
        assert!(ss.starts_with("#!/bin/sh") && ss.contains("moonlua-engine\" --select \"$@\""), "{ss}");
        let c = windows_script();
        assert!(c.contains("\r\n") && c.contains("moonlua-engine.exe") && !c.contains("--select") && !c.contains("MOONLUA_"), "{c}");
        let cs = windows_select_script();
        assert!(cs.contains("\r\n") && cs.contains("moonlua-engine.exe\" --select %*"), "{cs}");
        let ps = lnk_script(Path::new("C:\\a'b\\MoonLua.cmd"), Path::new("C:\\a'b"), Some(Path::new("C:\\a'b\\moonlua.ico")));
        assert!(ps.contains("'C:\\a''b\\MoonLua.cmd'") && ps.contains("IconLocation = 'C:\\a''b\\moonlua.ico'"));
        assert!(!lnk_script(Path::new("a"), Path::new("b"), None).contains("IconLocation"));
    }

    #[test]
    fn embedded_icons_are_valid() {
        assert_eq!(&ICON_PNG[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&ICON_ICO[..4], &[0, 0, 1, 0], "cabeçalho ICO");
        let n = u16::from_le_bytes([ICON_ICO[4], ICON_ICO[5]]);
        assert!(n >= 4, "o .ico deve ter vários tamanhos");
    }

    #[test]
    fn every_step_has_a_name_in_every_language() {
        for l in Lang::ALL {
            for i in 0..STEP_COUNT {
                assert!(!step_name(l, i).is_empty());
            }
        }
        assert_ne!(step_name(Lang::En, 4), step_name(Lang::Pt, 4));
        assert_eq!(step_name(Lang::Es, 4), "Compilar el motor (con el backend wgpu)");
    }

    #[test]
    fn protected_paths_are_refused() {
        let p = tmp("prot");
        fs::create_dir_all(p.join("src/select_adapter")).expect("mkdir");
        fs::create_dir_all(p.join("moonz_select/src")).expect("mkdir");
        for f in ["src/audio.rs", "src/main.rs", "src/select_adapter/vfs.rs", "Cargo.toml", "moonz_select/src/lib.rs"] {
            fs::write(p.join(f), b"x").expect("w");
        }
        for f in ["src/audio.rs", "src/main.rs", "src/select_adapter/vfs.rs", "Cargo.toml", "moonz_select/src/novo.rs", "moonz_select"] {
            assert!(is_protected_dest(&p, &p.join(f)), "{f}");
        }
        assert!(!is_protected_dest(&p, &p.join("src/menu.rs")));
        assert!(!is_protected_dest(&p, &p.join("assets/fonts/vcr.ttf")));
        assert!(!is_protected_dest(&p, &tmp("outro").join("moonlua-engine")));
        let _ = fs::remove_dir_all(&p);
    }

    #[test]
    fn fingerprint_detects_changes() {
        let p = tmp("fp");
        fs::create_dir_all(p.join("moonz_select/src")).expect("mkdir");
        fs::write(p.join("Cargo.toml"), b"[package]").expect("w");
        fs::write(p.join("moonz_select/src/lib.rs"), b"a").expect("w");
        let a = fingerprint(&p);
        assert_eq!(a.len(), 2);
        assert!(diff_fingerprint(Lang::En, &a, &fingerprint(&p)).is_empty());
        fs::write(p.join("moonz_select/src/lib.rs"), b"b").expect("w");
        fs::write(p.join("moonz_select/src/novo.rs"), b"c").expect("w");
        let d = diff_fingerprint(Lang::En, &a, &fingerprint(&p));
        assert_eq!(d.len(), 2, "{d:?}");
        assert!(d[0].contains("content changed") && diff_fingerprint(Lang::Pt, &a, &fingerprint(&p))[0].contains("conteúdo mudou"));
        let _ = fs::remove_dir_all(&p);
    }

    #[test]
    fn copy_tree_refuses_protected_destination() {
        let p = tmp("guard");
        fs::create_dir_all(p.join("moonz_select")).expect("mkdir");
        let src = tmp("guard_src");
        fs::write(src.join("a.txt"), b"x").expect("w");
        let (sink, _l, _s) = collect();
        let cx = Cx { req: base_req(Lang::En, p.clone(), tmp("guard_dst")), sink, cancel: Arc::new(AtomicBool::new(false)) };
        let mut n = 0;
        assert!(cx.copy_tree(&src, &p.join("moonz_select"), &mut n).is_err());
        assert!(cx.install_file(&src.join("a.txt"), &p.join("Cargo.toml")).is_err());
        assert!(cx.write_file(&p.join("src/main.rs"), b"x").is_err());
        assert!(!p.join("Cargo.toml").exists());
        let e = cx.install_file(&src.join("a.txt"), &p.join("Cargo.toml")).err().unwrap_or_default();
        assert!(e.starts_with("REFUSED"), "{e}");
        assert!(cx.copy_tree(&src, &p.join("saida"), &mut n).is_ok() && n == 1);
        for d in [&p, &src] {
            let _ = fs::remove_dir_all(d);
        }
    }

    #[test]
    fn assets_fall_back_across_sources() {
        let a = tmp("srcA");
        let b = tmp("srcB");
        // A only has the images; B only the font: each item comes from the first source that has it.
        for d in ["preload/images/charSelect", "preload/images/freeplay"] {
            fs::create_dir_all(a.join(d)).expect("mkdir");
            fs::write(a.join(d).join("x.png"), b"p").expect("w");
        }
        fs::create_dir_all(b.join("fonts")).expect("mkdir");
        fs::write(b.join("fonts/vcr.ttf"), b"f").expect("w");
        assert!(find_font(&a).is_none() && find_font(&b).is_some());
        assert!(find_image_dir(&a, "charSelect").is_some() && find_image_dir(&b, "charSelect").is_none());
        for d in [&a, &b] {
            let _ = fs::remove_dir_all(d);
        }
    }

    #[test]
    fn rejects_install_inside_project_without_confirmation_in_every_language() {
        let p = tmp("inside");
        fs::write(p.join("Cargo.toml"), b"[package]\nname=\"x\"").expect("w");
        for (lang, word) in [(Lang::En, "inside"), (Lang::Pt, "dentro"), (Lang::Es, "dentro")] {
            let (sink, _l, steps) = collect();
            let o = run(base_req(lang, p.clone(), p.join("dist")), sink, Arc::new(AtomicBool::new(false)));
            assert!(!o.ok && o.summary.contains(word), "{}", o.summary);
            assert_eq!(steps.lock().expect("lock").get(&0), Some(&StepState::Failed));
        }
        assert!(!p.join("dist").exists());
        let _ = fs::remove_dir_all(&p);
    }

    fn toy_project(name: &str, wgpu_ok: bool) -> PathBuf {
        let proj = tmp(name);
        for d in ["src/select_adapter", "moonz_select/src", "examples"] {
            fs::create_dir_all(proj.join(d)).expect("mkdir");
        }
        fs::write(proj.join("Cargo.toml"), "[package]\nname = \"moonlua-engine\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[features]\nwgpu-backend = []\n").expect("w");
        // `--features wgpu-backend` compiles the same binary; the broken variant refuses to build with it.
        let main = if wgpu_ok { "fn main() { println!(\"jogo\"); }\n" } else { "#[cfg(feature = \"wgpu-backend\")]\ncompile_error!(\"wgpu quebrado\");\nfn main() { println!(\"jogo\"); }\n" };
        fs::write(proj.join("src/main.rs"), main).expect("w");
        fs::write(proj.join("src/audio.rs"), "// audio\n").expect("w");
        fs::write(proj.join("src/select_adapter/vfs.rs"), "// vfs\n").expect("w");
        fs::write(proj.join("moonz_select/src/lib.rs"), "// select\n").expect("w");
        proj
    }

    /// Full end-to-end flow with a toy project (no dependencies) and the real cargo:
    /// one build with the wgpu backend, binaries, assets from two sources, scripts, icons, revalidation and hashes.
    #[test]
    #[cfg(unix)]
    fn end_to_end_native_install() {
        if find_tool("cargo").is_none() {
            eprintln!("cargo ausente: teste ignorado");
            return;
        }
        let proj = toy_project("e2e_proj", true);
        let before = fingerprint(&proj);
        let pack = tmp("e2e_pack");
        for d in ["preload/images/charSelect", "preload/images/freeplay", "fonts"] {
            fs::create_dir_all(pack.join(d)).expect("mkdir");
        }
        fs::write(pack.join("preload/images/charSelect/a.png"), b"p").expect("w");
        fs::write(pack.join("preload/images/freeplay/a.png"), b"p").expect("w");
        fs::write(pack.join("fonts/vcr.ttf"), b"f").expect("w");
        let dst = tmp("e2e_dst");
        let (sink, logs, steps) = collect();
        let mut req = base_req(Lang::Es, proj.clone(), dst.join("moonlua"));
        req.pack_src = Some(pack.clone());
        req.full_pack = true;
        req.build_wgpu = true;
        let o = run(req.clone(), sink, Arc::new(AtomicBool::new(false)));
        let text: Vec<String> = logs.lock().expect("lock").iter().map(|(_, t)| t.clone()).collect();
        assert!(o.ok, "{}\n{}", o.summary, text.join("\n"));
        assert!(text.iter().any(|t| t.contains("archivos protegidos intactos")), "log em espanhol");
        assert_eq!(o.game_bin.as_deref(), Some("moonlua-engine"));
        assert_eq!(o.wgpu_bin.as_deref(), Some("moonlua-engine"), "o backend wgpu está no binário principal");
        assert!(!o.wgpu_fallback && !o.assets_fallback, "{}", text.join("\n"));
        let inst = dst.join("moonlua");
        for f in [
            "moonlua-engine",
            "moonlua.sh",
            "moonlua-select.sh",
            "moonlua.png",
            "moonlua.ico",
            "assets/fonts/vcr.ttf",
            "assets/preload/images/charSelect/a.png",
            "assets/preload/images/freeplay/a.png",
            "dependencies/funkin.assets/fonts/vcr.ttf",
        ] {
            assert!(inst.join(f).exists(), "falta {f}");
        }
        assert_eq!(fs::read(inst.join("moonlua.png")).unwrap_or_default(), ICON_PNG);
        // Padrão novo: o script de início abre o jogo completo; só o script do Select pede `--select`.
        let start = fs::read_to_string(inst.join("moonlua.sh")).unwrap_or_default();
        let select = fs::read_to_string(inst.join("moonlua-select.sh")).unwrap_or_default();
        assert!(!start.contains("--select") && !start.contains("MOONLUA_"), "{start}");
        assert!(select.contains("--select"), "{select}");
        assert_eq!(fingerprint(&proj), before, "arquivos protegidos mudaram");
        assert_eq!(steps.lock().expect("lock").get(&9), Some(&StepState::Ok));
        // Installing over it works (old binary becomes .old).
        let (sink2, _l2, _s2) = collect();
        let mut req2 = req;
        req2.install_dir = inst.clone();
        req2.full_pack = false;
        assert!(run(req2, sink2, Arc::new(AtomicBool::new(false))).ok);
        assert!(inst.join("moonlua-engine.old").exists());
        for d in [&proj, &pack, &dst] {
            let _ = fs::remove_dir_all(d);
        }
    }

    /// wgpu build failure -> automatic fallback to macroquad (the `wgpu-backend` build does not compile).
    #[test]
    #[cfg(unix)]
    fn wgpu_build_failure_falls_back_to_macroquad() {
        if find_tool("cargo").is_none() {
            return;
        }
        let proj = toy_project("fb_proj", false);
        let dst = tmp("fb_dst");
        let (sink, _l, steps) = collect();
        let mut req = base_req(Lang::Pt, proj.clone(), dst.join("i"));
        req.build_wgpu = true;
        let o = run(req, sink, Arc::new(AtomicBool::new(false)));
        assert!(o.ok && o.wgpu_fallback && o.wgpu_bin.is_none() && o.game_bin.is_some(), "{}", o.summary);
        assert!(o.summary.contains("fallback"));
        assert_eq!(steps.lock().expect("lock").get(&4), Some(&StepState::Warn));
        assert_eq!(steps.lock().expect("lock").get(&5), Some(&StepState::Warn));
        assert!(dst.join("i/moonlua-engine").exists());
        // Sem o backend wgpu só existe o script do jogo completo; nenhum script de Select é criado.
        let start = fs::read_to_string(dst.join("i/moonlua.sh")).unwrap_or_default();
        assert!(start.contains("moonlua-engine") && !start.contains("--select"), "{start}");
        assert!(!dst.join("i/moonlua-select.sh").exists());
        for d in [&proj, &dst] {
            let _ = fs::remove_dir_all(d);
        }
    }
}
