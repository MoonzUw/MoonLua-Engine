//! Os `update()` dos scripts da Codename que dependem de quem joga: a precisão mínima de uma música, uma barra de vida que o mod
//! desenha, um placar próprio, setas presas ao cenário.
//!
//! Uma thread à parte tem um mundo só dela, igual ao da carga ([`codename`]), que ouve a música junto com a partida. O laço do jogo
//! manda o estado ([`Sense`]) e recolhe o que sobrou ([`Reply`]) no quadro seguinte, sem esperar por ela em nenhum momento: se ela
//! atrasar, o estado do meio se perde; se ela travar, cair ou for lenta demais, é desligada com um aviso e a música segue sem ela.
//!
//! Só sai daqui o que veio de um `update()` (ou de um temporizador que ele criou); o resto já está na lista da carga.

use super::codename::{assemble, fx_moved, Input, Set};
use super::*;
use crate::chart::Chart;
use crate::gimmicks::HudNames;
use crate::modchart::ModCue;
use crate::screen_fx::{Cover, ScreenFx, SpriteFx};
use crate::script_keys::{Keys, Taps};
use std::collections::BTreeSet;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TryRecvError, TrySendError};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// O mundo da thread é avaliado por recursão.
const STACK: usize = 64 << 20;
/// Um quadro dos scripts não pode passar disto; tantos seguidos, e eles são desligados.
const SLOW: Duration = Duration::from_millis(12);
const STRIKES: u32 = 30;
/// O mundo não recolhe o que larga: passou disto, para.
const MAX_OBJECTS: usize = 400_000;
/// Quadros por segundo dos scripts: as contas deles são por quadro, pensadas para 60.
const FRAME: f64 = 1000.0 / 60.0;
/// Voltar mais que isto é recomeçar.
const REWIND_MS: f64 = 500.0;
/// O que um `update()` lê e que só existe com alguém jogando.
const LIVE_WORDS: [&str; 5] = ["accuracy", "misses", "songScore", "combo", "health"];
const LIVE_PATHS: [&str; 3] = ["camera.scroll", "camGame.scroll", AMPLITUDE];
/// O volume da música a cada instante.
const AMPLITUDE: &str = "inst.amplitude";

/// Tudo o que os scripts de uma música precisam, sem emprestar nada.
pub struct Pack {
    pub chart: Chart,
    pub stage_name: String,
    pub stage: crate::stage::StageData,
    pub scripts: Vec<(String, String)>,
    pub global: Option<String>,
    pub library: fn(&str) -> Option<String>,
    pub shader: fn(&str) -> Option<String>,
    pub character: fn(&str) -> Option<crate::character::CharacterData>,
    pub mechanics: bool,
    pub crowd: bool,
    pub replaced: BTreeSet<String>,
    pub hud: HudNames,
    pub still: BTreeSet<String>,
    pub statics: Vec<(String, bool)>,
    /// Scripts que perguntam teclas, e quais.
    pub keys: Vec<(String, Keys)>,
    /// `(script, gancho)` que mudam com o teclado: só rodam aqui, e não na carga.
    pub own: Vec<(String, &'static str)>,
}

impl Pack {
    pub fn input(&self, frames: bool) -> Input<'_> {
        Input {
            chart: &self.chart,
            stage_name: &self.stage_name,
            stage: &self.stage,
            scripts: self.scripts.clone(),
            global: self.global.clone(),
            library: &self.library,
            shader: &self.shader,
            character: &self.character,
            mechanics: self.mechanics,
            crowd: self.crowd,
            replaced: &self.replaced,
            hud: &self.hud,
            still: &self.still,
            statics: &self.statics,
            keys: &self.keys,
            own: &self.own,
            listening: false,
            frames,
            screen: None,
        }
    }

    fn hears_volume(&self) -> bool {
        self.scripts.iter().any(|(p, t)| t.contains(AMPLITUDE) && wants(t) && !self.still.contains(p) && !self.replaced.contains(p))
    }
}

/// O estado da partida num quadro.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Sense {
    pub ms: f64,
    pub health: f64,
    /// 0 a 1; negativo antes da primeira nota.
    pub accuracy: f64,
    pub misses: u32,
    pub score: i64,
    pub combo: u32,
    /// Canto da câmera no mundo, e o zoom dela.
    pub scroll: [f32; 2],
    pub zoom: f32,
    /// Conta os recomeços: o que ficou de outra vida não vale.
    pub life: u32,
    pub keys: Taps,
    /// O volume da música agora, 0 a 1.
    pub amplitude: f64,
}

/// O que um script mudou.
#[derive(Debug, Clone, PartialEq)]
pub enum Reply {
    Health { by: f32, floor: f32 },
    Kill,
    Sound(String),
    Scroll([f32; 2]),
    Zoom(f32),
    /// Quanto a barra do prop está cheia, e o texto dele.
    Bar(usize, f32),
    Text(usize, String),
    /// Um modificador do modchart, a partir de agora.
    Lane(ModCue),
    /// Quem toca sozinho: `[oponente, jogador]`.
    Hands([bool; 2]),
    /// O jogador pode perder?
    Mortal(bool),
    /// O shader de um prop.
    PropFx(usize, SpriteFx),
    /// Força de um efeito de tela.
    Screen(Cover, ScreenFx, f32),
}

/// O script tem um `update()` que depende da partida?
pub fn wants(text: &str) -> bool {
    let word = |w: &str| {
        text.match_indices(w).any(|(i, _)| {
            let edge = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric() && c != '_');
            edge(text[..i].chars().next_back()) && edge(text[i + w.len()..].chars().next())
        })
    };
    ["function update", "function postUpdate"].iter().any(|f| text.contains(f)) && (LIVE_WORDS.iter().any(|w| word(w)) || LIVE_PATHS.iter().any(|p| text.contains(p)))
}

/// A ponta do laço do jogo.
pub struct Live {
    tx: SyncSender<Sense>,
    rx: Receiver<(u32, Vec<Reply>)>,
    title: String,
    life: u32,
    sent_ms: f64,
    /// As teclas que algum script pergunta, e as que ainda não couberam num envio.
    asked: Keys,
    taps: Taps,
    volume: bool,
}

impl Live {
    /// `ids`: o prop de cada objeto da montagem ([`codename::Output::ids`]). `None` = não deu para criar a thread.
    pub fn start(pack: Arc<Pack>, ids: Vec<(usize, usize)>, art: impl Fn() -> Box<dyn Art> + Send + 'static) -> Option<Self> {
        let (tx, senses) = sync_channel(1);
        let (replies, rx) = std::sync::mpsc::channel();
        let title = pack.chart.name.clone();
        let (asked, volume) = (pack.keys.iter().fold(Keys::NONE, |k, s| k.and(s.1)).only(Keys::shared()), pack.hears_volume());
        let run = move || {
            let art = art();
            let why = catch_unwind(AssertUnwindSafe(|| listen(&pack, &ids, &*art, &senses, &replies))).unwrap_or(Some("um script caiu".into()));
            if let Some(why) = why {
                crate::song::warn_once(format!("[codename] WARN música=\"{}\" hook=\"update/postUpdate\" motivo=\"{why}\" ação=\"desligados até a música ser aberta de novo\"", pack.chart.name));
            }
        };
        std::thread::Builder::new().name("scripts ao vivo".into()).stack_size(STACK).spawn(run).ok()?;
        Some(Self { tx, rx, title, life: 0, sent_ms: f64::NEG_INFINITY, asked, taps: Taps::default(), volume })
    }

    /// A música recomeçou.
    pub fn restart(&mut self) {
        (self.life, self.sent_ms, self.taps) = (self.life.wrapping_add(1), f64::NEG_INFINITY, Taps::default());
        while self.rx.try_recv().is_ok() {}
    }

    /// Manda o estado, no máximo 60 vezes por segundo, e devolve em `out` o que os scripts já responderam. Nunca espera.
    /// `false` = a thread acabou.
    pub fn exchange(&mut self, sense: Sense, out: &mut Vec<Reply>) -> bool {
        let mut open = true;
        loop {
            match self.rx.try_recv() {
                Ok((life, all)) if life == self.life => out.extend(all),
                Ok(_) => {}
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    open = false;
                    break;
                }
            }
        }
        // De tudo o que se aperta, só o que foi perguntado sai daqui.
        self.taps = sense.keys.only(self.asked).after(self.taps);
        // Meio quadro de folga: a 60 por segundo exatos nenhum se perde.
        if open && sense.ms - self.sent_ms >= FRAME * 0.5 {
            match self.tx.try_send(Sense { life: self.life, keys: self.taps, ..sense }) {
                Ok(()) => (self.sent_ms, self.taps) = (sense.ms, Taps::default()),
                Err(TrySendError::Full(_)) => {}
                Err(TrySendError::Disconnected(_)) => open = false,
            }
        }
        open
    }

    pub fn wants_amplitude(&self) -> bool {
        self.volume
    }

    pub fn title(&self) -> &str {
        &self.title
    }
}

/// O laço da thread. Volta com o motivo de ter desistido, ou `None` se a partida acabou.
fn listen(pack: &Pack, ids: &[(usize, usize)], art: &dyn Art, senses: &Receiver<Sense>, replies: &std::sync::mpsc::Sender<(u32, Vec<Reply>)>) -> Option<String> {
    let mut scene: Option<Player> = None;
    let mut slow = 0;
    while let Ok(mut now) = senses.recv() {
        while let Ok(s) = senses.try_recv() {
            // Um estado do meio se perde; um aperto, não.
            now = Sense { keys: if s.life == now.life { s.keys.after(now.keys) } else { s.keys }, ..s };
        }
        if scene.as_ref().is_none_or(|p| p.life != now.life || now.ms < p.last_ms - REWIND_MS) {
            // Do mundo antigo não se aproveita nada.
            drop(scene.take());
            scene = Player::new(pack, ids, art, now.life);
            slow = 0;
        }
        let Some(p) = scene.as_mut() else { return Some("os scripts não puderam ser montados".into()) };
        let started = Instant::now();
        let first = p.last_ms == f64::NEG_INFINITY;
        let out = p.step(&now);
        if !out.is_empty() && replies.send((now.life, out)).is_err() {
            return None;
        }
        // O primeiro quadro alcança a música.
        slow = if started.elapsed() > SLOW && !first { slow + 1 } else { 0 };
        if slow >= STRIKES {
            return Some(format!("{STRIKES} quadros seguidos com mais de {} ms", SLOW.as_millis()));
        }
        if p.set.w.objs.len() > MAX_OBJECTS {
            return Some("objetos demais criados por quadro".into());
        }
    }
    None
}

/// Uma vida da música nos scripts.
struct Player<'a> {
    input: Input<'a>,
    set: Set<'a>,
    run: codename::Runner<'a>,
    life: u32,
    last_ms: f64,
    /// Scripts com um `update()` que interessa.
    wanted: Vec<usize>,
    /// `(objeto, prop, última barra, último texto)`.
    shown: Vec<(usize, usize, f32, String)>,
    /// `(objeto, prop, último shader)`, com um script que segue o volume da música.
    shaded: Vec<(usize, usize, SpriteFx)>,
    forces: [[f32; ScreenFx::COUNT]; Cover::COUNT],
    volume: bool,
    hands: [bool; 2],
    mortal: bool,
}

impl<'a> Player<'a> {
    fn new(pack: &'a Pack, ids: &[(usize, usize)], art: &'a dyn Art, life: u32) -> Option<Self> {
        let input = Input { listening: true, ..pack.input(false) };
        let mut set = assemble(&input, art)?;
        let run = codename::Runner::new(&set.w, &input);
        let texts: Vec<&str> = pack.scripts.iter().filter(|(p, t)| (wants(t) || pack.keys.iter().any(|k| k.0 == *p)) && !pack.still.contains(p)).map(|(p, _)| p.as_str()).collect();
        let l = set.w.free();
        let wanted = l.paths.iter().filter(|(_, p)| texts.contains(&p.as_str())).map(|(i, _)| *i).collect();
        let mut shown: Vec<(usize, usize, f32, String)> = Vec::new();
        for (id, prop) in ids {
            let w = &set.w;
            if *id < w.objs.len() && (w.objs[*id].fields.contains_key("@bar") || w.sprite_of(*id).is_some_and(|s| s.text.is_some())) {
                // Um texto que mudou é outro prop: vale o último.
                shown.retain(|s| s.0 != *id);
                shown.push((*id, *prop, -1.0, String::new()));
            }
        }
        let volume = pack.hears_volume();
        let shaded = if volume { ids.iter().filter(|(id, _)| *id < set.w.objs.len() && matches!(set.w.field(*id, "shader"), Value::Obj(_))).map(|(id, prop)| (*id, *prop, SpriteFx::NONE)).collect() } else { Vec::new() };
        set.w.tell("onSongStart", &[]);
        // O que a montagem deixou na fila já está na lista da carga.
        set.w.clear_queue();
        Some(Self { input, set, run, life, last_ms: f64::NEG_INFINITY, wanted, shown, shaded, forces: Default::default(), volume, hands: crate::rhythm::USUAL_HANDS, mortal: true })
    }

    /// Leva a música até `now` e roda um quadro com o estado de verdade.
    fn step(&mut self, now: &Sense) -> Vec<Reply> {
        let mut out = Vec::new();
        self.feel(now);
        for _ in 0..100_000 {
            let Some((at, what)) = self.run.next(&self.set.w, &self.input, &self.set.clock).filter(|n| n.0 <= now.ms) else { break };
            self.set.w.free().live = false;
            self.run.fire(&mut self.set.w, &self.input, &self.set.people, &self.set.clock, at, what);
            if self.set.w.free().live {
                self.collect(&mut out);
            } else {
                // Fica só o que saiu dos ganchos que são daqui.
                self.set.w.clear_queue();
                self.collect(&mut out);
            }
        }
        self.last_ms = now.ms;
        self.set.w.now = Some(now.ms.max(self.run.now));
        self.set.w.clock_at(now.ms, &self.set.clock, self.input.chart.codename.as_ref());
        self.feel(now);
        self.set.w.free().live = true;
        let wanted = &self.wanted;
        self.set.w.keys = now.keys;
        self.set.w.frame(FRAME / 1000.0, &|s| wanted.contains(&s));
        self.set.w.keys = Taps::default();
        self.collect(&mut out);
        self.set.w.free().live = false;
        self.feel_sides(&mut out);
        self.feel_shaders(&mut out);
        let w = &self.set.w;
        if let Value::Obj(game) = w.field(w.play, "camGame") {
            if let Value::Obj(p) = w.field(game, "scroll") {
                let at = [w.number(p, "x") as f32, w.number(p, "y") as f32];
                if (0..2).any(|i| (at[i] - now.scroll[i]).abs() > 0.01) {
                    out.push(Reply::Scroll(at));
                }
            }
            let zoom = w.number(game, "zoom") as f32;
            if (zoom - now.zoom).abs() > 0.0005 {
                out.push(Reply::Zoom(zoom));
            }
        }
        for (id, prop, bar, text) in &mut self.shown {
            if w.objs[*id].fields.contains_key("@bar") {
                let v = (w.number(*id, "percent") / 100.0).clamp(0.0, 1.0) as f32;
                if (v - *bar).abs() > 0.001 {
                    *bar = v;
                    out.push(Reply::Bar(*prop, v));
                }
            } else if let Some(t) = w.field(*id, "text").text().filter(|t| **t != **text) {
                *text = t.chars().take(200).collect();
                out.push(Reply::Text(*prop, text.clone()));
            }
        }
        out
    }

    /// Quem os scripts deixaram tocando cada lado.
    fn feel_sides(&mut self, out: &mut Vec<Reply>) {
        let w = &self.set.w;
        let auto = |line: &str, usual: bool| if let Value::Obj(g) = w.field(w.play, line) { w.field(g, "cpu").truth() } else { usual };
        let hands = [auto("cpu", true), auto("player", false)];
        if std::mem::replace(&mut self.hands, hands) != hands {
            out.push(Reply::Hands(hands));
        }
        let mortal = w.field(w.play, "canDie").truth();
        if std::mem::replace(&mut self.mortal, mortal) != mortal {
            out.push(Reply::Mortal(mortal));
        }
    }

    /// Os shaders que seguem o volume da música.
    fn feel_shaders(&mut self, out: &mut Vec<Reply>) {
        if !self.volume {
            return;
        }
        for (id, prop, last) in &mut self.shaded {
            let fx = self.set.w.sprite_fx(*id, &self.input);
            if fx_moved(last, &fx) {
                *last = fx;
                out.push(Reply::PropFx(*prop, fx));
            }
        }
        let now = self.set.w.screen_effects(&self.input);
        for (c, f) in Cover::ALL.into_iter().flat_map(|c| ScreenFx::ALL.map(|f| (c, f))) {
            let (k, last) = (now[c as usize][f as usize].0, &mut self.forces[c as usize][f as usize]);
            if (k - *last).abs() > 0.004 {
                *last = k;
                out.push(Reply::Screen(c, f, k));
            }
        }
    }

    /// Os scripts veem a partida como ela está.
    fn feel(&mut self, s: &Sense) {
        let w = &mut self.set.w;
        for (k, v) in [("health", s.health), ("accuracy", s.accuracy), ("misses", f64::from(s.misses)), ("songScore", s.score as f64), ("combo", f64::from(s.combo))] {
            w.put(w.play, k, v);
        }
        if let Value::Obj(inst) = w.field(w.play, "inst") {
            w.put(inst, "amplitude", s.amplitude);
        }
        if let Value::Obj(game) = w.field(w.play, "camGame") {
            w.put(game, "zoom", f64::from(s.zoom));
            if let Value::Obj(p) = w.field(game, "scroll") {
                w.put(p, "x", f64::from(s.scroll[0]));
                w.put(p, "y", f64::from(s.scroll[1]));
            }
        }
    }

    fn collect(&mut self, out: &mut Vec<Reply>) {
        let w = &mut self.set.w;
        w.take_kept();
        for c in std::mem::take(&mut w.faded) {
            match c.change {
                Change::Health { by, floor } => out.push(Reply::Health { by, floor }),
                Change::Sound(s) => out.push(Reply::Sound(s)),
                _ => {}
            }
        }
        let now = w.time();
        let (over, lanes) = w.free().take_live(now);
        if over {
            out.push(Reply::Kill);
        }
        out.extend(lanes.into_iter().map(Reply::Lane));
        w.clear_queue();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_frame_hook_that_reads_the_match_goes_live() {
        assert!(wants("function update(e) { if (accuracy < 0.85) gameOver(); }"));
        assert!(wants("function postUpdate() modchart.setPercent('x', 1550 - camera.scroll.x, 0);"));
        assert!(!wants("function update() { accuracyTxt.y = 5; healthBar.x = 1; }"), "só palavras inteiras");
        assert!(!wants("function beatHit(b) health -= 0.1;"), "sem update não há quadro");
        assert!(!wants(""));
    }
}
