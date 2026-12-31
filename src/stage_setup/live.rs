//! Os `update()` dos scripts da Codename que dependem de quem joga: a precisão mínima de uma música, uma barra de vida que o mod
//! desenha, um placar próprio, setas presas ao cenário.
//!
//! Uma thread à parte tem um mundo só dela, igual ao da carga ([`codename`]), que ouve a música junto com a partida. O laço do jogo
//! manda o estado ([`Sense`]) e recolhe o que sobrou ([`Reply`]) no quadro seguinte, sem esperar por ela em nenhum momento: se ela
//! atrasar, o estado do meio se perde; se ela travar, cair ou for lenta demais, é desligada com um aviso e a música segue sem ela.
//!
//! Se algum script pergunta teclas, os sprites que ele cria, move ou apaga também saem daqui ([`Watch`], [`super::guests`]).
//!
//! Só sai daqui o que veio de um `update()` (ou de um temporizador que ele criou); o resto já está na lista da carga.

use super::codename::{assemble, fx_moved, Input, Kin, Set, Stagehand, Twin};
use super::guests::{Above, On};
use super::*;
use crate::chart::Chart;
use crate::gimmicks::HudNames;
use crate::modchart::ModCue;
use crate::screen_fx::{Cover, ScreenFx, ShaderRule, SpriteFx};
use crate::script_keys::{Keys, Taps};
use std::collections::{BTreeMap, BTreeSet};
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
/// O relógio da música: um script que escreve nele a leva para outro lugar.
const CLOCK: &str = "Conductor.songPosition";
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
    pub shaders: BTreeMap<String, ShaderRule>,
    pub statics: Vec<(String, bool)>,
    /// Scripts que perguntam teclas, e quais.
    pub keys: Vec<(String, Keys)>,
    /// `(script, gancho)` que mudam com o teclado: só rodam aqui, e não na carga.
    pub own: Vec<(String, &'static str)>,
    /// Os scripts são do NightmareVision.
    pub night: bool,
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
            shaders: &self.shaders,
            statics: &self.statics,
            keys: &self.keys,
            own: &self.own,
            listening: false,
            frames,
            screen: None,
            night: self.night,
        }
    }

    /// Algum script do NightmareVision depende de quem joga?
    pub fn follows_match(&self) -> bool {
        const WORDS: [&str; 3] = [".health ", "healthGain", "healthLoss"];
        !self.own.is_empty() || !self.keys.is_empty() || self.scripts.iter().any(|(p, t)| WORDS.iter().any(|w| t.contains(w)) && !self.replaced.contains(p) && !self.still.contains(p))
    }

    /// Alguém ouve os acertos e os erros?
    fn hears_notes(&self) -> bool {
        self.own.iter().any(|o| ["goodNoteHit", "noteMiss"].contains(&o.1))
    }

    fn hears_volume(&self) -> bool {
        self.scripts.iter().any(|(p, t)| t.contains(AMPLITUDE) && wants(t) && !self.still.contains(p) && !self.replaced.contains(p))
    }
}

/// Uma nota que o jogador acertou ou deixou passar.
#[derive(Debug, Clone, PartialEq)]
pub struct Strike {
    pub hit: bool,
    pub kind: Option<String>,
    pub dir: usize,
}

/// Quantas esperam por um envio, no máximo.
const MAX_STRIKES: usize = 256;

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
    /// Quanto cada acerto dá e cada erro tira: `[acerto, erro]`.
    Stakes([f64; 2]),
    /// O shader de um prop.
    PropFx(usize, SpriteFx),
    /// Força de um efeito de tela.
    Screen(Cover, ScreenFx, f32),
    /// A música volta para este instante, em ms, com os pontos, a vida e os scripts como estão.
    Rewind(f64),
    /// Um sprite novo, com o nome que ele tem nas outras respostas, e quem vem logo abaixo dele.
    Guest { key: usize, prop: Box<SetupProp>, above: Above },
    GuestText(usize, String),
    /// Uma mudança com o tempo dela. Num prop ou num sprite novo, o número dentro dela já é o de quem a recebe.
    Move(On, Cue),
}

/// Os props da carga que a thread sabe reconhecer no mundo dela.
#[derive(Debug, Clone, Default)]
pub struct Known {
    /// `(objeto da montagem, prop)`.
    pub ids: Vec<(usize, usize)>,
    /// Os criados no meio da música.
    pub later: Vec<(Twin, usize)>,
}

/// O script leva o relógio da música para outro lugar?
pub fn moves_the_clock(text: &str) -> bool {
    text.match_indices(CLOCK).any(|(i, _)| {
        let after = text[i + CLOCK.len()..].trim_start();
        let noted = text[..i].rsplit('\n').next().is_some_and(|l| l.contains("//"));
        !noted && after.starts_with('=') && !after.starts_with("==")
    })
}

/// Um script que faz a música recomeçar e não a deixa acabar (`onSongEnd` cancelado)?
pub fn never_ends(scripts: &[(String, String)]) -> bool {
    scripts.iter().any(|(_, t)| moves_the_clock(t) && t.split_once("function onSongEnd").is_some_and(|(_, body)| body.split("function ").next().is_some_and(|b| b.contains(".cancel()"))))
}

/// O script tem um `update()` que depende da partida?
pub fn wants(text: &str) -> bool {
    let word = |w: &str| {
        text.match_indices(w).any(|(i, _)| {
            let edge = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric() && c != '_');
            edge(text[..i].chars().next_back()) && edge(text[i + w.len()..].chars().next())
        })
    };
    moves_the_clock(text) || ["function update", "function postUpdate"].iter().any(|f| text.contains(f)) && (LIVE_WORDS.iter().any(|w| word(w)) || LIVE_PATHS.iter().any(|p| text.contains(p)))
}

/// A ponta do laço do jogo.
pub struct Live {
    tx: SyncSender<(Sense, Vec<Strike>)>,
    rx: Receiver<(u32, Vec<Reply>)>,
    title: String,
    life: u32,
    sent_ms: f64,
    /// As teclas que algum script pergunta, e as que ainda não couberam num envio.
    asked: Keys,
    taps: Taps,
    volume: bool,
    /// Alguém ouve os acertos, e os que ainda não foram.
    notes: bool,
    strikes: Vec<Strike>,
}

impl Live {
    /// `known`: o prop de cada objeto ([`codename::Output::ids`], [`codename::Output::later`]). `None` = não deu para criar a thread.
    pub fn start(pack: Arc<Pack>, known: Known, art: impl Fn() -> Box<dyn Art> + Send + 'static) -> Option<Self> {
        let (tx, senses) = sync_channel(1);
        let (replies, rx) = std::sync::mpsc::channel();
        let title = pack.chart.name.clone();
        let (asked, volume) = (pack.keys.iter().fold(Keys::NONE, |k, s| k.and(s.1)).only(Keys::shared()), pack.hears_volume());
        let notes = pack.hears_notes();
        let run = move || {
            let art = art();
            let why = catch_unwind(AssertUnwindSafe(|| listen(&pack, &known, &*art, &senses, &replies))).unwrap_or(Some("um script caiu".into()));
            if let Some(why) = why {
                crate::song::warn_once(format!("[codename] WARN música=\"{}\" hook=\"update/postUpdate\" motivo=\"{why}\" ação=\"desligados até a música ser aberta de novo\"", pack.chart.name));
            }
        };
        std::thread::Builder::new().name("scripts ao vivo".into()).stack_size(STACK).spawn(run).ok()?;
        Some(Self { tx, rx, title, life: 0, sent_ms: f64::NEG_INFINITY, asked, taps: Taps::default(), volume, notes, strikes: Vec::new() })
    }

    /// A música recomeçou.
    pub fn restart(&mut self) {
        (self.life, self.sent_ms, self.taps) = (self.life.wrapping_add(1), f64::NEG_INFINITY, Taps::default());
        self.strikes.clear();
        while self.rx.try_recv().is_ok() {}
    }

    /// O jogador acertou ou deixou passar uma nota: vai junto do próximo estado.
    pub fn strike(&mut self, hit: bool, kind: Option<&str>, dir: usize) {
        if self.notes && self.strikes.len() < MAX_STRIKES {
            self.strikes.push(Strike { hit, kind: kind.map(str::to_owned), dir });
        }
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
        // Para trás: a música voltou.
        if open && (sense.ms - self.sent_ms >= FRAME * 0.5 || sense.ms < self.sent_ms - REWIND_MS) {
            match self.tx.try_send((Sense { life: self.life, keys: self.taps, ..sense }, std::mem::take(&mut self.strikes))) {
                Ok(()) => (self.sent_ms, self.taps) = (sense.ms, Taps::default()),
                Err(TrySendError::Full((_, strikes))) => self.strikes = strikes,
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
fn listen(pack: &Pack, known: &Known, art: &dyn Art, senses: &Receiver<(Sense, Vec<Strike>)>, replies: &std::sync::mpsc::Sender<(u32, Vec<Reply>)>) -> Option<String> {
    let mut scene: Option<Player> = None;
    let mut slow = 0;
    while let Ok((mut now, mut strikes)) = senses.recv() {
        while let Ok((s, more)) = senses.try_recv() {
            // Um estado do meio se perde; um aperto ou uma nota, não.
            if s.life != now.life {
                strikes.clear();
            }
            strikes.extend(more);
            now = Sense { keys: if s.life == now.life { s.keys.after(now.keys) } else { s.keys }, ..s };
        }
        if scene.as_ref().is_none_or(|p| p.life != now.life || now.ms < p.last_ms - REWIND_MS) {
            // Do mundo antigo não se aproveita nada.
            drop(scene.take());
            scene = Player::new(pack, known, art, now.life);
            slow = 0;
        }
        // Pediu para a música voltar: até ela voltar, os quadros ainda são do fim.
        if let Some(p) = scene.as_mut() && !p.back_from(now.ms) {
            continue;
        }
        let Some(p) = scene.as_mut() else { return Some("os scripts não puderam ser montados".into()) };
        let started = Instant::now();
        let first = p.last_ms == f64::NEG_INFINITY;
        let out = p.step(&now, &strikes);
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
    stakes: [f64; 2],
    /// Scripts do NightmareVision.
    night: bool,
    /// Onde a música estava quando um script a mandou voltar, e ela ainda não voltou.
    leaving: Option<f64>,
    /// Só com algum script que pergunta teclas: compara a cena depois de cada coisa que acontece.
    watch: Option<Watch>,
}

/// De quem é cada sprite que a comparação encontra.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Place {
    /// Um prop da carga; `true` = um gancho do teclado já mexeu nele, e dali em diante só esta thread fala dele.
    Prop(usize, bool),
    /// Nasceu aqui.
    Guest,
    /// Não se sabe qual é: a carga cuida dele.
    Other,
}

/// O que as teclas fazem com os sprites.
struct Watch {
    hand: Stagehand,
    /// Por entrada de `hand`.
    places: Vec<Place>,
    kin: Kin,
    known: Known,
}

impl Watch {
    fn new(hand: Stagehand, known: &Known) -> Self {
        Self { hand, places: Vec::new(), kin: Kin::default(), known: known.clone() }
    }

    /// Vê o que mudou desde a última vez. `loud`: foi um gancho do teclado.
    fn look(&mut self, w: &mut World, input: &Input, loud: bool, out: &mut Vec<Reply>) {
        let night = input.night;
        if night && loud {
            // Trocar de personagem e mandar fazer uma pose saem na ordem em que foram pedidos.
            let rest = w.sort_ours();
            self.hand.settle(w, input);
            w.keep_ours(rest);
        } else {
            // O que não é de um sprite fica para quem já cuida disso.
            let (faded, acts) = (std::mem::take(&mut w.faded), if loud { Vec::new() } else { std::mem::take(&mut w.acts) });
            self.hand.settle(w, input);
            (w.faded, w.acts) = (faded, acts);
        }
        let born = w.free().born.clone();
        for e in &self.hand.entries[self.places.len()..] {
            let place = if born.iter().any(|b| (b.0..b.1).contains(&e.id)) {
                Place::Guest
            } else if let Some(p) = self.known.ids.iter().rev().find(|k| k.0 == e.id) {
                Place::Prop(p.1, false)
            } else {
                let name = self.kin.name(e);
                self.known.later.iter().find(|k| k.0 == name).map_or(Place::Other, |k| Place::Prop(k.1, false))
            };
            if place == Place::Guest {
                let key = self.places.len();
                let prop_of = |id: usize| self.known.ids.iter().rev().find(|k| k.0 == id).map(|k| k.1);
                out.push(Reply::Guest { key, prop: Box::new(e.prop.clone()), above: w.below(e.id, &prop_of) });
            }
            self.places.push(place);
        }
        for mut c in self.hand.cues.drain(..) {
            if let Some(i) = c.change.prop_mut() {
                let on = match &mut self.places[*i] {
                    Place::Guest => On::Guest(std::mem::replace(i, 0)),
                    Place::Prop(p, ours) if *ours || loud => {
                        *ours = true;
                        *i = *p;
                        On::Prop(*p)
                    }
                    _ => continue,
                };
                out.push(Reply::Move(on, c));
            } else if loud && (night && of_the_scene(&c.change) || matches!(c.change, Change::Move(..) | Change::CharAlpha(..) | Change::CharTint(..) | Change::CharScale(..) | Change::Hud(_) | Change::Act(..))) {
                out.push(Reply::Move(On::Scene, c));
            }
        }
        for (i, text) in self.hand.retexts.iter_mut().flat_map(std::mem::take) {
            match self.places[i] {
                Place::Guest => out.push(Reply::GuestText(i, text)),
                Place::Prop(p, ours) if ours || loud => out.push(Reply::Text(p, text)),
                _ => {}
            }
        }
    }
}

/// O que um gancho do NightmareVision muda na cena e a carga não sabe. O zoom e o ponto da câmera ficam de fora: aqui eles são os da
/// partida, e voltariam para ela.
fn of_the_scene(c: &Change) -> bool {
    !matches!(c, Change::Health { .. } | Change::Sound(_) | Change::Zoom(_) | Change::ZoomBy(_) | Change::LookBy(_) | Change::Screen(..) | Change::ScreenPace(..))
}

impl<'a> Player<'a> {
    fn new(pack: &'a Pack, known: &Known, art: &'a dyn Art, life: u32) -> Option<Self> {
        let input = Input { listening: true, ..pack.input(false) };
        let mut set = assemble(&input, art)?;
        let ids = &known.ids;
        let mut watch = (!pack.keys.is_empty() || pack.night && !pack.own.is_empty()).then(|| {
            // Do mesmo ponto que a carga: os extras viram sprites, e a primeira comparação é a montagem.
            set.w.free_extras(&input, &set.people, &mut Vec::new());
            let mut hand = Stagehand::before(&mut set.w, &input, &set.people);
            hand.retexts = Some(Vec::new());
            Watch::new(hand, known)
        });
        if let Some(watch) = &mut watch {
            watch.look(&mut set.w, &input, false, &mut Vec::new());
        }
        let texts: Vec<&str> = pack.scripts.iter().filter(|(p, t)| (wants(t) || pack.keys.iter().any(|k| k.0 == *p)) && !pack.still.contains(p)).map(|(p, _)| p.as_str()).collect();
        let l = set.w.free();
        // No NightmareVision, só quem tem um quadro que depende da partida.
        let frames = |p: &str| pack.keys.iter().any(|k| k.0 == p) || pack.own.iter().any(|o| o.0 == p && ["update", "postUpdate"].contains(&o.1));
        let wanted = l.paths.iter().filter(|(_, p)| if pack.night { frames(p) && !pack.still.contains(*p) } else { texts.contains(&p.as_str()) }).map(|(i, _)| *i).collect();
        let mut shown: Vec<(usize, usize, f32, String)> = Vec::new();
        for (id, prop) in ids {
            let w = &set.w;
            if *id < w.objs.len() && (w.objs[*id].fields.contains_key("@bar") || w.sprite_of(*id).is_some_and(|s| s.text.is_some())) {
                // Um texto que mudou é outro prop: vale o último.
                shown.retain(|s| s.0 != *id);
                shown.push((*id, *prop, -1.0, String::new()));
            }
        }
        let volume = pack.hears_volume() || pack.night && !pack.own.is_empty();
        let shaded = if volume { ids.iter().filter(|(id, _)| *id < set.w.objs.len() && matches!(set.w.field(*id, "shader"), Value::Obj(_))).map(|(id, prop)| (*id, *prop, SpriteFx::NONE)).collect() } else { Vec::new() };
        let (clock, start_ms) = (set.clock.clone(), set.start_ms);
        codename::open_song(&mut set.w, &input, &clock, start_ms, &mut |w| {
            if let Some(watch) = &mut watch {
                watch.look(w, &input, false, &mut Vec::new());
            }
        });
        // O que se ouve começa do zero, e não da montagem.
        let run = codename::Runner::new(&set.w, &input);
        // O que a montagem deixou na fila já está na lista da carga.
        set.w.clear_queue();
        Some(Self { input, set, run, life, last_ms: f64::NEG_INFINITY, wanted, shown, shaded, forces: Default::default(), volume, hands: crate::rhythm::USUAL_HANDS, mortal: true, stakes: [1.0; 2], night: pack.night, leaving: None, watch })
    }

    /// `false` = a volta pedida ainda não aconteceu.
    fn back_from(&mut self, ms: f64) -> bool {
        self.leaving = self.leaving.filter(|old| ms > old - REWIND_MS);
        self.leaving.is_none()
    }

    /// Um script mexeu no relógio da música? Só a volta é atendida: para a frente, ela continua onde está.
    fn moved_clock(&self) -> Option<f64> {
        let w = &self.set.w;
        let Value::Obj(clock) = w.field(w.play, "conductorInUse") else { return None };
        w.field(clock, "songPosition").num().filter(|to| to.is_finite() && *to < w.time() - REWIND_MS).map(|to| to.max(0.0))
    }

    /// O mundo segue como está, e a música volta para `to`.
    fn rewind(&mut self, to: f64, out: &mut Vec<Reply>) {
        let w = &mut self.set.w;
        let now = w.time();
        w.shift_clock(to - now);
        w.now = Some(to);
        w.clock_at(to, &self.set.clock, self.input.chart.codename.as_ref());
        self.run = codename::Runner::new(&self.set.w, &self.input);
        self.run.skip_to(&self.input, &self.set.clock, to);
        (self.last_ms, self.leaving) = (to, Some(now));
        out.push(Reply::Rewind(to));
    }

    /// Leva a música até `now` e roda um quadro com o estado de verdade.
    fn step(&mut self, now: &Sense, strikes: &[Strike]) -> Vec<Reply> {
        let mut out = Vec::new();
        if self.night && now.ms < 0.0 {
            // A contagem já passou neste mundo, que espera pelo zero: só sai o que a montagem pediu.
            self.collect(&mut out);
            self.feel_sides(&mut out);
            return out;
        }
        self.feel(now);
        for _ in 0..100_000 {
            let Some((at, what)) = self.run.next(&self.set.w, &self.input, &self.set.clock).filter(|n| n.0 <= now.ms) else { break };
            let l = self.set.w.free();
            (l.live, l.aloud) = (false, false);
            let before = self.set.w.objs.len();
            self.run.fire(&mut self.set.w, &self.input, &self.set.people, &self.set.clock, at, what);
            if self.set.w.free().live {
                // Um temporizador que uma tecla armou.
                self.set.w.note_born(before);
            }
            let loud = self.set.w.free().aloud;
            if let Some(watch) = &mut self.watch {
                watch.look(&mut self.set.w, &self.input, loud, &mut out);
            }
            if self.set.w.free().live {
                self.collect(&mut out);
            } else {
                // Fica só o que saiu dos ganchos que são daqui.
                self.set.w.clear_queue();
                self.collect(&mut out);
            }
            if let Some(to) = self.moved_clock() {
                self.rewind(to, &mut out);
                self.feel_sides(&mut out);
                return out;
            }
        }
        // Os quadros do NightmareVision só andam com a música, e no passo dela.
        let dt = if !self.night { FRAME } else if self.last_ms.is_finite() { (now.ms - self.last_ms.max(0.0)).clamp(0.0, 100.0) } else { 0.0 };
        self.last_ms = now.ms;
        self.set.w.now = Some(now.ms.max(self.run.now));
        self.set.w.clock_at(now.ms, &self.set.clock, self.input.chart.codename.as_ref());
        self.feel(now);
        self.set.w.free().live = true;
        for s in strikes {
            self.set.w.struck(s.hit, s.kind.as_deref(), s.dir);
        }
        let wanted = &self.wanted;
        self.set.w.keys = now.keys;
        if dt > 0.0 {
            self.set.w.frame(dt / 1000.0, &|s| wanted.contains(&s));
        }
        self.set.w.keys = Taps::default();
        if let Some(watch) = &mut self.watch {
            watch.look(&mut self.set.w, &self.input, true, &mut out);
        }
        self.collect(&mut out);
        self.set.w.free().live = false;
        if let Some(to) = self.moved_clock() {
            self.rewind(to, &mut out);
        }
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
        if self.night {
            let stakes = ["healthGain", "healthLoss"].map(|f| w.field(w.play, f).num().filter(|v| v.is_finite()).unwrap_or(1.0).clamp(0.0, 100.0));
            if std::mem::replace(&mut self.stakes, stakes) != stakes {
                out.push(Reply::Stakes(stakes));
            }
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
            let ((k, pace), last) = (now[c as usize][f as usize], &mut self.forces[c as usize][f as usize]);
            if (k - *last).abs() > 0.004 {
                if self.night && *last == 0.0 {
                    // Quem só aqui é ligado ainda não disse que variante é.
                    let change = Change::ScreenPace(c, f, Box::new(pace));
                    out.push(Reply::Move(On::Scene, Cue { at_ms: self.last_ms, seconds: 0.0, ease: Ease::Linear, repeat: Repeat::Once, from: None, change }));
                }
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
    fn a_script_that_writes_the_clock_is_heard() {
        assert!(moves_the_clock("if (m == 115) Conductor.songPosition = 0;") && wants("function measureHit(m) Conductor.songPosition = 0;"));
        for no in ["if (Conductor.songPosition == 0) x();", "shader.iTime = Conductor.songPosition / 1000;", "// Conductor.songPosition = 0;", ""] {
            assert!(!moves_the_clock(no), "{no}");
        }
        let song = |t: &str| [("a".to_owned(), t.to_owned())];
        assert!(never_ends(&song("function measureHit() Conductor.songPosition = 0;\nfunction onSongEnd(e){ e.cancel(); }")));
        assert!(!never_ends(&song("function onSongEnd(e){ e.cancel(); }")), "sem recomeço, a música acaba");
        assert!(!never_ends(&song("function measureHit() Conductor.songPosition = 0;\nfunction onSongEnd(e){}\nfunction b(e) e.cancel();")));
    }

    #[test]
    fn only_a_frame_hook_that_reads_the_match_goes_live() {
        assert!(wants("function update(e) { if (accuracy < 0.85) gameOver(); }"));
        assert!(wants("function postUpdate() modchart.setPercent('x', 1550 - camera.scroll.x, 0);"));
        assert!(!wants("function update() { accuracyTxt.y = 5; healthBar.x = 1; }"), "só palavras inteiras");
        assert!(!wants("function beatHit(b) health -= 0.1;"), "sem update não há quadro");
        assert!(!wants(""));
    }
}
