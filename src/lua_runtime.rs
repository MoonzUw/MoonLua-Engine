//! Runtime Lua (API da Psych Engine) em sandbox, via `mlua` (Lua 5.4 vendorizado).
//!
//! - Uma VM por script (como a Psych): ~80 µs e ~28 KB cada (release), e
//!   ~0,6 µs/frame por VM sem callbacks; não compensa compartilhar. Libs: base, `string`, `table`, `math`,
//!   `utf8` e um `os` mínimo (`clock`/`time`). Sem `io`, `package`, `debug`,
//!   `coroutine`, `load*`, `dofile`, `require`, `string.dump`; só texto.
//! - Limites por VM ([`LuaLimits`]): memória (alocador do mlua) e tempo por
//!   chamada (hook a cada 1000 instruções). `pcall`/`xpcall` não engolem o
//!   estouro de tempo.
//! - Fallback seguro: erro vira log; estouro de tempo/memória ou erros demais
//!   desligam só aquele script. Nada aqui entra em pânico.
//! - Descoberta ([`LuaScripts::discover`]): `scripts/*.lua` (via [`crate::mods::ModManager::global_scripts`]:
//!   base primeiro, mods da menor para a maior prioridade), `data/<song>/*.lua`
//!   (inclui `script.lua`), `songs/<musica>/scripts/` (Codename), `custom_events/`/`data/events/` dos eventos
//!   do chart, `custom_notetypes/`/`data/notes/` dos tipos de nota do chart e
//!   os hooks do stage. O código é lido uma vez; `restart` não volta ao disco.
//! - Timers da Psych (`runTimer`/`cancelTimer` -> `onTimerCompleted`) e
//!   `close()` são nativos; o resto sem suporte fica em [`STUBS`]. `.hx`/`.hxc` passam por [`script_entry::open`] (no-op + log).

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use mlua::{ChunkMode, HookTriggers, IntoLuaMulti, Lua, LuaOptions, StdLib, Value, Variadic, VmState};

use crate::assets;
use crate::chart::{Chart, SongEvent};
use crate::rhythm::GameEvent;
use crate::mods::{ModManager, ScriptFile};
use crate::script_entry;
use crate::stage_script::Target;

#[derive(Debug, Clone, Copy)]
pub struct LuaLimits {
    pub memory_bytes: usize,
    /// Tempo por callback (`onUpdate`, `onBeatHit`...).
    pub call_budget: Duration,
    /// Tempo do corpo do script + `onCreate`/`onCreatePost`.
    pub create_budget: Duration,
    /// Erros comuns antes de desligar o script.
    pub max_errors: u32,
    pub max_scripts: usize,
}

impl Default for LuaLimits {
    fn default() -> Self {
        Self {
            memory_bytes: 16 << 20,
            call_budget: Duration::from_millis(8),
            create_budget: Duration::from_millis(250),
            max_errors: 16,
            max_scripts: 64,
        }
    }
}

/// O que os scripts pedem à cena.
#[derive(Debug, Clone, PartialEq)]
pub enum LuaAction {
    CharAnim { target: Target, anim: String, force: bool },
    /// Nome em `sounds/<nome>.ogg` (já validado).
    Sound(String),
    /// `triggerEvent(nome, v1, v2)`.
    Event { name: String, v1: String, v2: String },
}

/// Valores globais da música expostos aos scripts.
#[derive(Debug, Clone, Default)]
pub struct SongGlobals {
    pub song_name: String,
    pub bpm: f64,
}

/// Eventos tratados pela engine (não procuram `custom_events/`).
const NATIVE_EVENTS: &[&str] = &["FocusCamera", "ZoomCamera", "PlayAnimation", "Hey!", "Play Animation"];

/// Funções da Psych sem suporte ainda: existem (não quebram o script) e logam
/// uma vez por script.
const STUBS: &[&str] = &[
    "setProperty", "getProperty", "setPropertyFromClass", "getPropertyFromClass", "makeLuaSprite",
    "makeAnimatedLuaSprite", "addLuaSprite", "removeLuaSprite", "addAnimationByPrefix", "objectPlayAnimation",
    "setObjectCamera", "scaleObject", "setScrollFactor", "setGraphicSize", "doTweenX", "doTweenY", "doTweenAlpha",
    "doTweenZoom", "doTweenAngle", "doTweenColor", "cancelTween", "cameraShake", "cameraFlash", "makeLuaText",
    "addLuaText", "setTextString", "playMusic", "setHealth", "addHealth", "getHealth",
];

/// Sem efeito visível nesta engine: no-op calado.
const SILENT: &[&str] = &["precacheImage", "precacheSound", "precacheMusic", "addCharacterToList"];

const MAX_PRINTS: u32 = 200;
const MAX_ACTIONS: usize = 1024;
const MAX_TIMERS: usize = 256;
const TIMEOUT_MSG: &str = "moonlua: tempo esgotado";

/// `runTimer` da Psych (FlxTimer): `loops == 0` repete para sempre.
struct Timer {
    tag: String,
    period: f64,
    left: f64,
    loops: u32,
    done: u32,
}

#[derive(Default)]
struct Shared {
    actions: Vec<LuaAction>,
    prints: u32,
    timers: Vec<Timer>,
    /// `close()`: o script desliga ao fim do callback atual.
    closed: bool,
}

impl Shared {
    fn push(&mut self, a: LuaAction) {
        if self.actions.len() < MAX_ACTIONS {
            self.actions.push(a);
        }
    }
}

struct Vm {
    name: String,
    lua: Lua,
    deadline: Rc<Cell<Option<Instant>>>,
    aborted: Rc<Cell<bool>>,
    shared: Rc<RefCell<Shared>>,
    errors: u32,
    dead: bool,
}

pub struct LuaScripts {
    /// (nome, código) lidos uma vez em [`LuaScripts::from_paths`].
    sources: Vec<(String, String)>,
    vms: Vec<Vm>,
    limits: LuaLimits,
    globals: SongGlobals,
}

/// `Paths.formatToSongPath` da Psych: minúsculas, espaço vira `-`.
pub fn song_folder(name: &str) -> String {
    name.trim().to_lowercase().replace(' ', "-")
}

/// Nome do evento como a Psych o vê (`Hey!` vira `PlayAnimation` no chart).
fn event_name(ev: &SongEvent) -> &str {
    ev.value.get("psych").and_then(serde_json::Value::as_str).unwrap_or(&ev.kind)
}

/// `value1`/`value2` da Psych; outros formatos viram JSON em `v1`.
pub fn event_values(ev: &SongEvent) -> (String, String) {
    let s = |k: &str| ev.value.get(k).and_then(serde_json::Value::as_str).map(str::to_string);
    match (s("value1"), s("value2")) {
        (None, None) if ev.value.get("psych").is_none() => (ev.value.to_string(), String::new()),
        (a, b) => (a.unwrap_or_default(), b.unwrap_or_default()),
    }
}

fn parse_target(who: &str) -> Option<Target> {
    match who.trim().to_ascii_lowercase().as_str() {
        "bf" | "boyfriend" | "player" | "0" => Some(Target::Boyfriend),
        "dad" | "opponent" | "1" => Some(Target::Opponent),
        "gf" | "girlfriend" | "2" => Some(Target::Girlfriend),
        _ => None,
    }
}

/// Nome de som aceito: relativo, sem `..`, sem controle.
fn safe_sound(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('/')
        && !name.contains('\\')
        && !name.split('/').any(|p| p.is_empty() || p == "..")
        && !name.chars().any(char::is_control)
}

fn lua_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.to_string_lossy(),
        Value::Integer(i) => i.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Boolean(b) => b.to_string(),
        Value::Nil => "nil".into(),
        other => other.type_name().into(),
    }
}

impl Vm {
    fn new(name: String, limits: &LuaLimits, g: &SongGlobals) -> mlua::Result<Self> {
        let libs = StdLib::STRING | StdLib::TABLE | StdLib::MATH | StdLib::UTF8;
        let lua = Lua::new_with(libs, LuaOptions::default())?;
        lua.set_memory_limit(limits.memory_bytes)?;
        let deadline: Rc<Cell<Option<Instant>>> = Rc::new(Cell::new(None));
        let aborted = Rc::new(Cell::new(false));
        let (dl, ab) = (deadline.clone(), aborted.clone());
        lua.set_hook(HookTriggers::new().every_nth_instruction(1000), move |_, _| {
            if ab.get() || dl.get().is_some_and(|d| Instant::now() >= d) {
                ab.set(true);
                return Err(mlua::Error::runtime(TIMEOUT_MSG));
            }
            Ok(VmState::Continue)
        })?;
        let vm = Self { name, lua, deadline, aborted, shared: Rc::default(), errors: 0, dead: false };
        vm.install_api(g)?;
        Ok(vm)
    }

    fn install_api(&self, g: &SongGlobals) -> mlua::Result<()> {
        let lua = &self.lua;
        let globals = lua.globals();
        for k in ["dofile", "loadfile", "load", "loadstring", "require", "collectgarbage", "print"] {
            globals.raw_remove(k)?;
        }
        if let Ok(string) = globals.get::<mlua::Table>("string") {
            string.raw_remove("dump")?;
        }
        let os = lua.create_table()?;
        let t0 = Instant::now();
        os.set("clock", lua.create_function(move |_, ()| Ok(t0.elapsed().as_secs_f64()))?)?;
        os.set(
            "time",
            lua.create_function(|_, ()| {
                Ok(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64))
            })?,
        )?;
        globals.set("os", os)?;

        let name = self.name.clone();
        let sh = self.shared.clone();
        globals.set(
            "debugPrint",
            lua.create_function(move |_, args: Variadic<Value>| {
                let mut s = sh.borrow_mut();
                s.prints += 1;
                if s.prints <= MAX_PRINTS {
                    let line: Vec<String> = args.iter().map(lua_str).collect();
                    eprintln!("[lua] {name}: {}", line.join(" "));
                }
                Ok(())
            })?,
        )?;
        globals.set("print", globals.get::<Value>("debugPrint")?)?;

        for api in ["playAnim", "characterPlayAnim"] {
            let sh = self.shared.clone();
            globals.set(
                api,
                lua.create_function(move |_, (who, anim, force): (String, String, Option<bool>)| {
                    if let Some(target) = parse_target(&who).filter(|_| !anim.is_empty() && anim.len() <= 128) {
                        sh.borrow_mut().push(LuaAction::CharAnim { target, anim, force: force.unwrap_or(false) });
                    }
                    Ok(())
                })?,
            )?;
        }
        let sh = self.shared.clone();
        globals.set(
            "playSound",
            lua.create_function(move |_, (snd, _vol): (String, Option<f64>)| {
                if safe_sound(&snd) {
                    sh.borrow_mut().push(LuaAction::Sound(snd));
                }
                Ok(())
            })?,
        )?;
        let sh = self.shared.clone();
        globals.set(
            "triggerEvent",
            lua.create_function(move |_, (n, a, b): (String, Option<Value>, Option<Value>)| {
                let v = |x: Option<Value>| x.as_ref().map_or_else(String::new, lua_str);
                if !n.is_empty() && n.len() <= 128 {
                    sh.borrow_mut().push(LuaAction::Event { name: n, v1: v(a), v2: v(b) });
                }
                Ok(())
            })?,
        )?;
        let sh = self.shared.clone();
        globals.set(
            "runTimer",
            lua.create_function(move |_, (tag, time, loops): (Option<String>, Option<f64>, Option<i64>)| {
                let tag = tag.unwrap_or_default();
                let period = time.filter(|t| t.is_finite()).unwrap_or(1.0).clamp(0.0, 3600.0);
                let loops = loops.unwrap_or(1).clamp(0, u32::MAX as i64) as u32;
                let mut s = sh.borrow_mut();
                s.timers.retain(|t| t.tag != tag);
                if tag.len() <= 128 && s.timers.len() < MAX_TIMERS {
                    s.timers.push(Timer { tag, period, left: period, loops, done: 0 });
                }
                Ok(())
            })?,
        )?;
        let sh = self.shared.clone();
        globals.set(
            "cancelTimer",
            lua.create_function(move |_, tag: Option<String>| {
                let tag = tag.unwrap_or_default();
                sh.borrow_mut().timers.retain(|t| t.tag != tag);
                Ok(())
            })?,
        )?;
        let sh = self.shared.clone();
        globals.set(
            "close",
            lua.create_function(move |_, _: Variadic<Value>| {
                sh.borrow_mut().closed = true;
                Ok(true)
            })?,
        )?;
        globals.set("luaSpriteExists", lua.create_function(|_, _: Variadic<Value>| Ok(false))?)?;
        for f in SILENT {
            globals.set(*f, lua.create_function(|_, _: Variadic<Value>| Ok(Value::Nil))?)?;
        }
        for stub in STUBS {
            let (name, logged) = (format!("{}:{stub}", self.name), Cell::new(false));
            globals.set(
                *stub,
                lua.create_function(move |_, _: Variadic<Value>| {
                    if !logged.replace(true) {
                        eprintln!("[lua] {name}: sem suporte ainda (no-op)");
                    }
                    Ok(Value::Nil)
                })?,
            )?;
        }

        globals.set("scriptName", self.name.as_str())?;
        globals.set("songName", g.song_name.as_str())?;
        globals.set("bpm", g.bpm)?;
        let crochet = if g.bpm > 0.0 { 60_000.0 / g.bpm } else { 500.0 };
        globals.set("crochet", crochet)?;
        globals.set("stepCrochet", crochet / 4.0)?;
        globals.set("curBeat", 0)?;
        globals.set("curStep", 0)?;
        globals.set("songPosition", 0.0)?;
        globals.set("screenWidth", 1280)?;
        globals.set("screenHeight", 720)?;
        globals.set("downscroll", false)?;
        globals.set("Function_Continue", 0)?;
        globals.set("Function_Stop", 1)?;
        globals.set("Function_StopLua", 2)?;

        // pcall/xpcall relançam o estouro de tempo.
        let ab = self.aborted.clone();
        globals.set("__moon_aborted", lua.create_function(move |_, ()| Ok(ab.get()))?)?;
        lua.load(
            r#"local aborted, p0, x0, e0 = __moon_aborted, pcall, xpcall, error
            __moon_aborted = nil
            local function chk(...) if aborted() then e0("moonlua: tempo esgotado", 0) end return ... end
            pcall = function(...) return chk(p0(...)) end
            xpcall = function(...) return chk(x0(...)) end"#,
        )
        .set_name("=moonlua_prelude")
        .exec()
    }

    fn run<A: IntoLuaMulti>(&mut self, what: &str, budget: Duration, f: impl FnOnce(&Lua) -> mlua::Result<A>) {
        if self.dead {
            return;
        }
        self.aborted.set(false);
        self.deadline.set(Some(Instant::now() + budget));
        let r = f(&self.lua);
        self.deadline.set(None);
        if let Err(e) = r {
            self.fail(what, &e);
        }
        if !self.dead && self.shared.borrow().closed {
            self.dead = true;
            eprintln!("[lua] {}: close()", self.name);
        }
    }

    /// Avança os timers `dt` segundos; devolve `(tag, loops, loopsLeft)` dos
    /// que venceram (no máximo um disparo por timer por frame).
    fn tick_timers(&self, dt: f64) -> Vec<(String, i64, i64)> {
        let mut fired = Vec::new();
        if self.dead {
            return fired;
        }
        let mut s = self.shared.borrow_mut();
        s.timers.retain_mut(|t| {
            t.left -= dt;
            if t.left > 0.0 {
                return true;
            }
            t.done = t.done.saturating_add(1);
            t.left = (t.left + t.period).max(t.period.min(1e-3));
            let finished = t.loops > 0 && t.done >= t.loops;
            let left = if t.loops == 0 { 0 } else { t.loops.saturating_sub(t.done) };
            fired.push((t.tag.clone(), t.loops as i64, left as i64));
            !finished
        });
        fired
    }

    fn call(&mut self, cb: &str, budget: Duration, max_errors: u32, args: impl IntoLuaMulti) {
        if self.dead {
            return;
        }
        let Ok(Value::Function(f)) = self.lua.globals().get::<Value>(cb) else { return };
        self.run(cb, budget, |_| f.call::<()>(args));
        if self.errors >= max_errors && !self.dead {
            self.dead = true;
            eprintln!("[lua] {}: erros demais; script desligado", self.name);
        }
    }

    fn fail(&mut self, what: &str, e: &mlua::Error) {
        self.errors += 1;
        let msg = e.to_string();
        let hard = self.aborted.get() || matches!(e, mlua::Error::MemoryError(_)) || msg.contains("not enough memory");
        let first = msg.lines().next().unwrap_or_default();
        let short: String = first.chars().take(300).collect();
        if self.errors <= 8 || hard {
            eprintln!("[lua] {} ({what}): {short}", self.name);
        }
        if hard {
            self.dead = true;
            eprintln!("[lua] {}: limite de tempo/memória; script desligado", self.name);
        }
    }

    fn set<V: mlua::IntoLua>(&self, k: &str, v: V) {
        if !self.dead {
            let _ = self.lua.globals().set(k, v);
        }
    }
}

impl LuaScripts {
    pub fn empty() -> Self {
        Self { sources: Vec::new(), vms: Vec::new(), limits: LuaLimits::default(), globals: SongGlobals::default() }
    }

    /// Descobre e inicia os scripts da música.
    pub fn load(chart: &Chart, stage_hooks: &[PathBuf]) -> Self {
        let g = SongGlobals { song_name: chart.name.clone(), bpm: chart.bpm };
        Self::from_paths(Self::discover(chart, stage_hooks), g, LuaLimits::default())
    }

    /// Lê cada caminho uma vez; cria uma VM por script e roda o corpo,
    /// `onCreate` e `onCreatePost`.
    pub fn from_paths(mut paths: Vec<PathBuf>, globals: SongGlobals, limits: LuaLimits) -> Self {
        paths.truncate(limits.max_scripts);
        let sources = paths.iter().filter_map(|p| read_script(p)).collect();
        let mut s = Self { sources, vms: Vec::new(), limits, globals };
        s.start();
        s
    }

    fn start(&mut self) {
        self.vms.clear();
        for (name, src) in &self.sources {
            let mut vm = match Vm::new(name.clone(), &self.limits, &self.globals) {
                Ok(vm) => vm,
                Err(e) => {
                    eprintln!("[lua] {name}: VM falhou ({e})");
                    continue;
                }
            };
            let chunk = format!("@{}", vm.name);
            vm.run("load", self.limits.create_budget, |lua| {
                lua.load(src.trim_start_matches('\u{feff}')).set_name(chunk).set_mode(ChunkMode::Text).exec()
            });
            for cb in ["onCreate", "onCreatePost"] {
                vm.call(cb, self.limits.create_budget, self.limits.max_errors, ());
            }
            self.vms.push(vm);
        }
    }

    /// Reinicia todas as VMs do zero (reinício da música), sem reler o disco.
    pub fn restart(&mut self) {
        self.start();
    }

    /// Caminhos `.lua` da música (sem repetição, na ordem de prioridade), com os mods de [`assets::mods`].
    pub fn discover(chart: &Chart, stage_hooks: &[PathBuf]) -> Vec<PathBuf> {
        Self::discover_with(&assets::mods(), chart, stage_hooks)
    }

    /// Como [`discover`](Self::discover), com um [`ModManager`] explícito. Ordem: `scripts/` globais,
    /// `data/<song>/`, `custom_events/` dos eventos do chart, `custom_notetypes/` dos tipos de nota do chart e os
    /// hooks do stage. `.hx`/`.hxc` passam por [`script_entry::open`] (no-op + log) e ficam de fora.
    pub fn discover_with(mods: &ModManager, chart: &Chart, stage_hooks: &[PathBuf]) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = Vec::new();
        let lua_of = |s: &ScriptFile, ctx: &str| s.open(ctx).lua_path().map(Path::to_path_buf);
        out.extend(mods.global_scripts().iter().filter_map(|s| lua_of(s, "scripts")));
        let song = song_folder(&chart.name);
        if script_entry::safe_name(&song) {
            let d = format!("data/{song}");
            for root in mods.roots() {
                if let Some(dir) = assets::find_case_insensitive(&root, &d).filter(|p| p.is_dir()) {
                    out.extend(lua_files_in(&dir, &d));
                }
            }
        }
        // Codename: `songs/<musica>/scripts/` (ids minúsculo e kebab-case).
        // O nome exibido (`displayName`) pode não ser o da pasta: vale a pasta.
        let folder = chart.codename.as_ref().map(|c| c.folder.as_str()).filter(|f| !f.is_empty());
        for id in crate::song::song_ids(folder.unwrap_or(&chart.name)) {
            let ctx = format!("songs/{id}/scripts");
            out.extend(mods.song_scripts(&id).iter().filter_map(|s| lua_of(s, &ctx)));
        }
        let mut kinds: Vec<&str> = chart.events.iter().map(event_name).collect();
        kinds.sort_unstable();
        kinds.dedup();
        for k in kinds.into_iter().filter(|k| script_entry::safe_name(k) && !NATIVE_EVENTS.contains(k)) {
            let ctx = format!("evento {k}");
            out.extend(mods.custom_event(k).iter().filter_map(|s| lua_of(s, &ctx)));
        }
        let mut note_kinds: Vec<&str> = chart.notes.iter().filter_map(|n| n.kind.as_deref()).collect();
        note_kinds.sort_unstable();
        note_kinds.dedup();
        for k in note_kinds.into_iter().filter(|k| script_entry::safe_name(k)) {
            let ctx = format!("tipo de nota {k}");
            out.extend(mods.custom_notetype(k).iter().filter_map(|s| lua_of(s, &ctx)));
        }
        out.extend(stage_hooks.iter().cloned());
        let mut seen = std::collections::HashSet::new();
        out.retain(|p| seen.insert(std::fs::canonicalize(p).unwrap_or_else(|_| p.clone())));
        out
    }

    pub fn len(&self) -> usize {
        self.vms.len()
    }

    pub fn is_empty(&self) -> bool {
        self.vms.is_empty()
    }

    /// Scripts ainda ligados.
    pub fn active(&self) -> usize {
        self.vms.iter().filter(|v| !v.dead).count()
    }

    fn each(&mut self, cb: &str, args: impl IntoLuaMulti + Clone, set: impl Fn(&Vm)) {
        let (budget, max) = (self.limits.call_budget, self.limits.max_errors);
        for vm in &mut self.vms {
            set(vm);
            vm.call(cb, budget, max, args.clone());
        }
    }

    pub fn on_beat(&mut self, beat: i64) {
        self.each("onBeatHit", (), |vm| vm.set("curBeat", beat));
    }

    pub fn on_step(&mut self, step: i64) {
        self.each("onStepHit", (), |vm| vm.set("curStep", step));
    }

    /// Timers (`onTimerCompleted`), depois `onUpdate`/`onUpdatePost`.
    pub fn on_update(&mut self, dt: f32, song_ms: f64) {
        let (budget, max) = (self.limits.call_budget, self.limits.max_errors);
        for vm in &mut self.vms {
            for (tag, loops, left) in vm.tick_timers(dt as f64) {
                vm.call("onTimerCompleted", budget, max, (tag, loops, left));
            }
        }
        self.each("onUpdate", dt as f64, |vm| vm.set("songPosition", song_ms));
        self.each("onUpdatePost", dt as f64, |_| {});
    }

    /// `onEvent(nome, v1, v2)` (eventos do chart e `triggerEvent`).
    pub fn on_event(&mut self, name: &str, v1: &str, v2: &str) {
        self.each("onEvent", (name.to_string(), v1.to_string(), v2.to_string()), |_| {});
    }

    pub fn on_chart_event(&mut self, ev: &SongEvent) {
        let (v1, v2) = event_values(ev);
        self.on_event(event_name(ev), &v1, &v2);
    }

    /// `goodNoteHit` / `opponentNoteHit` / `noteMiss` / `noteMissPress`.
    pub fn on_note(&mut self, ev: &GameEvent) {
        let (cb, dir) = match *ev {
            GameEvent::PlayerHit { direction, .. } => ("goodNoteHit", direction),
            GameEvent::OpponentHit { direction } => ("opponentNoteHit", direction),
            GameEvent::PlayerMiss { direction } | GameEvent::SustainDropped { direction } => ("noteMiss", direction),
            GameEvent::GhostMiss { direction } => {
                self.each("noteMissPress", direction.index() as i64, |_| {});
                return;
            }
        };
        self.each(cb, (0i64, dir.index() as i64, String::new(), false), |_| {});
    }

    /// Ações pedidas desde a última chamada.
    pub fn take_actions(&mut self) -> Vec<LuaAction> {
        self.vms.iter().flat_map(|vm| std::mem::take(&mut vm.shared.borrow_mut().actions)).collect()
    }
}

/// (nome, código) de um `.lua`; grande demais ou ilegível vira log.
fn read_script(path: &Path) -> Option<(String, String)> {
    let name = path.file_name().map_or_else(|| "?".into(), |n| n.to_string_lossy().into_owned());
    let src = match std::fs::metadata(path) {
        Ok(m) if m.len() <= script_entry::MAX_SCRIPT_BYTES => std::fs::read_to_string(path),
        Ok(_) => Err(std::io::Error::other("tamanho")),
        Err(e) => Err(e),
    };
    match src {
        Ok(s) => Some((name, s)),
        Err(e) => {
            eprintln!("[lua] {}: não li ({e})", path.display());
            None
        }
    }
}

/// `.lua` de uma pasta (não recursivo, ordenado); `.hx`/`.hxc` só logam.
fn lua_files_in(dir: &Path, ctx: &str) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_file()).take(256).collect();
    files.sort();
    files.into_iter().filter_map(|p| script_entry::open(&p, ctx).lua_path().map(Path::to_path_buf)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("moonlua_lua_{tag}_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&d);
        d
    }

    fn scripts(tag: &str, files: &[(&str, &str)], limits: LuaLimits) -> (LuaScripts, PathBuf) {
        let d = dir(tag);
        let paths = files
            .iter()
            .map(|(n, src)| {
                let p = d.join(n);
                let _ = std::fs::write(&p, src);
                p
            })
            .collect();
        (LuaScripts::from_paths(paths, SongGlobals { song_name: "Test".into(), bpm: 120.0 }, limits), d)
    }

    fn fast() -> LuaLimits {
        LuaLimits { call_budget: Duration::from_millis(20), create_budget: Duration::from_millis(50), ..Default::default() }
    }

    #[test]
    fn callbacks_produce_actions() {
        let src = r#"
            local n = 0
            function onCreate() n = 1 end
            function onBeatHit() if curBeat % 4 == 0 then playAnim('boyfriend', 'hey', true) end end
            function onStepHit() if curStep == 3 then playSound('thunder_1') end end
            function onEvent(name, a, b) if name == 'Boom' then characterPlayAnim('gf', a, false) end end
            function goodNoteHit(id, dir, t, sus) triggerEvent('Hey!', 'bf', '') end
            function onUpdate(e) if songName ~= 'Test' or crochet ~= 500 then error('globals') end end
            playSound('../../etc/passwd')"#;
        let (mut s, d) = scripts("cb", &[("script.lua", src)], fast());
        s.on_beat(4);
        s.on_step(3);
        s.on_event("Boom", "cheer", "");
        s.on_update(0.016, 10.0);
        s.on_note(&GameEvent::PlayerHit {
            direction: crate::chart::Direction::Up,
            judgement: crate::rhythm::Judgement::Sick,
            diff_ms: 0.0,
        });
        assert_eq!(
            s.take_actions(),
            vec![
                LuaAction::CharAnim { target: Target::Boyfriend, anim: "hey".into(), force: true },
                LuaAction::Sound("thunder_1".into()),
                LuaAction::CharAnim { target: Target::Girlfriend, anim: "cheer".into(), force: false },
                LuaAction::Event { name: "Hey!".into(), v1: "bf".into(), v2: String::new() },
            ]
        );
        assert_eq!(s.active(), 1);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn sandbox_has_no_escape_hatches() {
        let src = r#"
            assert(io == nil and package == nil and debug == nil and require == nil)
            assert(load == nil and loadfile == nil and dofile == nil and string.dump == nil)
            assert(os.execute == nil and os.remove == nil and type(os.clock()) == 'number')
            makeLuaSprite('x', 'y', 0, 0); setProperty('a.b', 1)
            function onBeatHit() playAnim('dad', 'ok') end"#;
        let (mut s, d) = scripts("sb", &[("s.lua", src)], fast());
        s.on_beat(1);
        assert_eq!(s.take_actions().len(), 1);
        assert_eq!(s.active(), 1);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn infinite_loops_and_pcall_are_cut() {
        let files = [
            ("loop.lua", "function onBeatHit() while true do end end"),
            ("pc.lua", "function onBeatHit() while true do pcall(function() while true do end end) end end"),
            ("body.lua", "while true do end"),
            ("ok.lua", "function onBeatHit() playAnim('bf', 'idle') end"),
        ];
        let (mut s, d) = scripts("loop", &files, fast());
        let t = Instant::now();
        s.on_beat(1);
        s.on_beat(2);
        assert!(t.elapsed() < Duration::from_secs(2));
        assert_eq!(s.active(), 1);
        assert_eq!(s.take_actions().len(), 2);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn memory_limit_and_errors_disable_script() {
        let limits = LuaLimits { memory_bytes: 2 << 20, max_errors: 3, ..fast() };
        let files = [
            ("mem.lua", "function onBeatHit() local t = {} for i = 1, 1e8 do t[i] = string.rep('x', 64) .. i end end"),
            ("err.lua", "function onBeatHit() error('boom') end"),
            ("syntax.lua", "function ( end"),
        ];
        let (mut s, d) = scripts("mem", &files, limits);
        for b in 0..5 {
            s.on_beat(b);
        }
        assert_eq!(s.active(), 1); // syntax.lua: carregou com erro, sem callbacks
        s.restart();
        assert_eq!(s.len(), 3);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn missing_and_oversized_files_are_skipped() {
        let d = dir("big");
        let big = d.join("big.lua");
        let _ = std::fs::write(&big, vec![b'-'; (script_entry::MAX_SCRIPT_BYTES + 1) as usize]);
        let s = LuaScripts::from_paths(vec![big, d.join("nao.lua")], SongGlobals::default(), fast());
        assert!(s.is_empty());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn timers_close_and_cached_restart() {
        let src = r#"
            fired = ''
            function onCreate() runTimer('a', 0.1, 2); runTimer('b', 0.05, 0); runTimer('x', 0.01) cancelTimer('x') end
            function onTimerCompleted(tag, loops, left)
                fired = fired .. tag .. left
                if tag == 'b' and left == 0 and fired:find('a0') then playSound('done') end
            end
            function onBeatHit() if luaSpriteExists('s') == false then precacheImage('i') close() end end"#;
        let (mut s, d) = scripts("tm", &[("t.lua", src)], fast());
        for _ in 0..4 {
            s.on_update(0.06, 0.0);
        }
        // a: dispara aos 0.12 (left 1) e 0.24 (left 0); b: a cada frame.
        assert_eq!(s.take_actions(), vec![LuaAction::Sound("done".into())]);
        s.on_beat(1);
        assert_eq!(s.active(), 0);
        let _ = std::fs::remove_dir_all(&d);
        s.restart();
        assert_eq!((s.len(), s.active()), (1, 1));
    }

    #[test]
    fn helpers() {
        assert_eq!(song_folder("Dad Battle"), "dad-battle");
        assert!(safe_sound("thunder_1") && safe_sound("week2/thunder"));
        for bad in ["", "../x", "/etc/x", "a//b", "a\\b", "a\nb"] {
            assert!(!safe_sound(bad), "{bad:?}");
        }
        let ev = SongEvent { time_ms: 0.0, kind: "Boom".into(), value: serde_json::json!({"value1": "1", "value2": "x"}) };
        assert_eq!(event_values(&ev), ("1".into(), "x".into()));
        let hey = SongEvent { time_ms: 0.0, kind: "PlayAnimation".into(), value: serde_json::json!({"anim": "hey", "psych": "Hey!"}) };
        assert_eq!(event_name(&hey), "Hey!");
        assert_eq!(parse_target("Dad"), Some(Target::Opponent));
        assert_eq!(parse_target("sprite"), None);
    }

    #[test]
    fn discover_with_mods_finds_scripts_events_and_notetypes() {
        let root = dir("modscan");
        let _ = std::fs::remove_dir_all(&root);
        let w = |rel: &str| {
            let p = root.join(rel);
            let _ = std::fs::create_dir_all(p.parent().unwrap_or(&root));
            let _ = std::fs::write(&p, "-- x");
            p
        };
        let base_global = w("assets/scripts/base.lua");
        let mod_global = w("mods/meu/scripts/global.lua");
        w("mods/meu/scripts/ignorado.hxc");
        let song = w("mods/meu/data/test-psych/script.lua");
        let ev = w("mods/meu/custom_events/Boom.lua");
        w("mods/meu/custom_events/Boom.hx");
        let nt = w("mods/meu/custom_notetypes/Hurt Note.lua");
        w("mods/off/scripts/nunca.lua");
        let _ = std::fs::write(root.join("modsList.txt"), "meu|1\noff|0\n");
        let json = r#"{"song":{"song":"Test Psych","bpm":120,"needsVoices":false,
            "events":[[0,[["Boom","1","2"]]]],
            "notes":[{"sectionBeats":4,"mustHitSection":true,"sectionNotes":[[0,0,0,"Hurt Note"],[100,1,0]]}]}}"#;
        let chart = Chart::from_json_str(json).expect("chart");
        let mods = ModManager::discover(&root);
        let found = LuaScripts::discover_with(&mods, &chart, &[]);
        assert_eq!(found, [base_global, mod_global, song, ev, nt]);
        // Sem mods/: só o base, sem pânico.
        let _ = std::fs::remove_dir_all(root.join("mods"));
        let found = LuaScripts::discover_with(&ModManager::discover(&root), &chart, &[]);
        assert_eq!(found.len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

}
