//! Cenas que o script de uma música monta dentro do cenário: antes da contagem (`onCountdownStart` com `event.cancel()`) e depois da última
//! nota (`onSongEnd`), com falas, câmera, sons e sprites próprios.
//!
//! O V-Slice não tem um formato para isso: cada mod escreve a cena, e até o sistema de diálogo dela, em `.hxc`. Aqui rodam só essas funções
//! da música e as classes que elas criam ([`eval`]), sobre peças da engine ([`native`]); as falas vêm do JSON que o próprio script lê. O resto do
//! `.hxc` (notas, menus) continua sem ser executado; as batidas, os steps e o cenário têm a vez deles em [`live`]. Nenhum nome de mod, música ou personagem está no código.
//!
//! Enter é o `CUTSCENE_ADVANCE` do script. Esc é o `BACK` dele; quando o script não faz nada com ele, a cena inteira é pulada.
//!
//! Script que falha, gasta contas demais ou para sem nada marcado para acontecer não prende o jogo: a cena acaba e a música começa.

mod eval;
mod live;
mod native;
mod source;
mod sprite;

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

use kira::sound::static_sound::{StaticSoundData, StaticSoundHandle};
use kira::sound::PlaybackState;
use macroquad::prelude::{vec2, Vec2};

use crate::audio::linear_to_db;
use crate::color_adjust::AdjustStore;
use crate::gfx::{Filter, RenderList, Tex, TextMetrics, TextureStore, MOD_FONTS};
use crate::scene::PlayScene;
use crate::stage::LayerState;
use eval::{Id, Kind, Machine, V};
pub use native::Ask;
use native::{actor, Cx, Fade, Glide, Play, Stagehand};
use sprite::{Cam, Gfx, Look, Sprite, H, W};

/// Um quadro mais comprido que isto conta como isto.
const MAX_DT: f32 = 0.1;
/// Sem nada marcado para acontecer por este tempo, a cena acabou sozinha.
const STUCK: f32 = 4.0;
/// O que sobra da cena por cima da música não passa disto.
const MAX_TAIL: f32 = 20.0;
/// Quanto se espera por uma imagem que está sendo lida noutra thread antes de lê-la aqui.
const PATIENCE: f32 = 1.5;
/// O escuro de uma cena pulada se abre neste tempo.
const REOPEN: f64 = 0.4;

// ------------------------------------------------------------------------------------------------ peças que andam sozinhas

/// Os beats de uma música de fundo (`Conductor`).
#[derive(Default)]
struct Beats {
    /// `(ms, bpm)`.
    changes: Vec<(f64, f64)>,
    beat: f64,
}

/// `IntervalShake`: sacode um sprite em volta do lugar dele.
#[derive(Default)]
struct Shake {
    target: Option<Id>,
    /// `None` = até mandarem parar.
    left: Option<f32>,
    every: f32,
    timer: f32,
    /// Fração da largura do sprite.
    force: f32,
}

struct SoundFade {
    from: f64,
    to: f64,
    at: f64,
    secs: f64,
    then: V,
}

struct Sound {
    /// `None` = o arquivo não existe.
    path: Option<PathBuf>,
    volume: f64,
    pitch: f64,
    looped: bool,
    playing: bool,
    /// Pediram para tocar, e o arquivo ainda está sendo lido.
    wanted: bool,
    handle: Option<StaticSoundHandle>,
    /// Segundos desde que começou, para quando não há saída de som.
    clock: f64,
    length: f64,
    fade: Option<SoundFade>,
}

fn quick() -> kira::Tween {
    kira::Tween { duration: Duration::from_millis(10), ..Default::default() }
}

impl Sound {
    fn new(path: Option<PathBuf>, volume: f64, looped: bool) -> Self {
        Self { path, volume: volume.clamp(0.0, 1.0), pitch: 1.0, looped, playing: false, wanted: false, handle: None, clock: 0.0, length: 0.0, fade: None }
    }

    /// `data`: o som, se já foi lido (`Some(None)` = está estragado).
    fn play(&mut self, again: bool, data: Option<Option<StaticSoundData>>, play: Play) {
        if self.playing && !again {
            return;
        }
        self.stop();
        match data {
            None => self.wanted = self.path.is_some(),
            Some(None) => {}
            Some(Some(d)) => {
                (self.playing, self.clock, self.length) = (true, 0.0, d.duration().as_secs_f64());
                let d = d.volume(linear_to_db(self.volume as f32)).playback_rate(self.pitch);
                self.handle = play(if self.looped { d.loop_region(..) } else { d });
            }
        }
    }

    fn stop(&mut self) {
        if let Some(mut h) = self.handle.take() {
            h.stop(kira::Tween { duration: Duration::from_millis(20), ..Default::default() });
        }
        (self.playing, self.wanted) = (false, false);
    }

    fn pause(&mut self, on: bool) {
        if let Some(h) = &mut self.handle {
            if on { h.pause(quick()) } else { h.resume(quick()) }
        }
    }

    fn set_volume(&mut self, v: f64) {
        self.volume = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
        if let Some(h) = &mut self.handle {
            h.set_volume(linear_to_db(self.volume as f32), quick());
        }
    }

    fn set_pitch(&mut self, v: f64) {
        self.pitch = if v.is_finite() { v.clamp(0.1, 4.0) } else { 1.0 };
        if let Some(h) = &mut self.handle {
            h.set_playback_rate(self.pitch, quick());
        }
    }

    fn fade(&mut self, from: f64, to: f64, secs: f64, then: V) {
        self.set_volume(from);
        self.fade = Some(SoundFade { from, to, at: 0.0, secs: secs.max(0.001), then });
    }

    /// Segundos do som já tocados.
    fn position(&self) -> f64 {
        match self.handle.as_ref().map(StaticSoundHandle::position) {
            Some(at) if at > 0.0 => at,
            _ => self.clock,
        }
    }

    /// O que chamar quando um volume chegou aonde ia.
    fn tick(&mut self, dt: f64) -> Option<V> {
        if self.playing {
            self.clock += dt * self.pitch;
            if self.looped && self.length > 0.0 {
                self.clock %= self.length;
            }
            let over = self.handle.as_ref().map_or(!self.looped && self.clock >= self.length, |h| h.state() == PlaybackState::Stopped);
            self.playing = !over;
        }
        let f = self.fade.as_mut()?;
        f.at += dt;
        let k = (f.at / f.secs).min(1.0);
        let (v, over) = (f.from + (f.to - f.from) * k, k >= 1.0);
        self.set_volume(v);
        if over { self.fade.take().map(|f| f.then) } else { None }
    }
}

impl<T: Copy> Glide<T> {
    /// Anda `dt`: `(quanto do caminho, chegou)`.
    fn step(&mut self, dt: f32) -> (f32, bool) {
        self.at += dt;
        let k = if self.secs > 0.0 { self.at / self.secs } else { 1.0 };
        (self.ease.apply(k), k >= 1.0)
    }
}

// ------------------------------------------------------------------------------------------------ a cena

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Antes da contagem, que espera.
    Intro,
    /// A contagem já corre, e a cena ainda termina por cima.
    Tail,
    /// Guardada até a última nota.
    Rest,
    Outro,
    Over,
    /// Não é uma cena: o script roda com a música andando ([`live`]).
    Song,
}

/// Um sprite logo depois do `onCreate`.
struct Born {
    at: [f64; 2],
    alpha: f64,
    visible: bool,
    added: bool,
    anim: Option<String>,
}

/// A cena de uma música.
pub struct Show {
    m: Machine,
    st: Stagehand,
    title: String,
    phase: Phase,
    /// O script tem algo para o fim.
    has_outro: bool,
    /// Por arquivo e ajuste de cor ([`ColorAdjust::pack`], 0 = nenhum).
    textures: HashMap<(PathBuf, u32), Option<Tex>>,
    asked: HashSet<PathBuf>,
    fonts_open: usize,
    /// Falta uma imagem que já devia aparecer, e há quanto tempo.
    waiting: Option<f32>,
    /// Alguma vez já se mostrou inteira.
    opened: bool,
    /// Sprites à vista, do fundo para a frente: os do mundo, com a altura, e os das câmeras da tela.
    world: Vec<(i32, Id)>,
    screen: Vec<Id>,
    /// Como estavam o elenco e os props.
    cast: [(Vec2, f32); 3],
    props: Vec<LayerState>,
    /// Os sprites que o script cria com a música, como ele os deixou: é assim que a cena do fim os espera.
    born: Vec<Born>,
    idle: f32,
    tail: f32,
    /// Onde o tremor da câmera de cima está.
    jolt: Vec2,
    /// O que só o script que roda com a música tem.
    live: live::Hooks,
}

impl Show {
    /// A cena que o script da música abre no Story Mode, com o que ela já pediu. `None` = ele não monta nenhuma.
    pub fn open(scene: &mut PlayScene, play: Play, song: &str, variation: Option<&str>, difficulty: &str) -> Option<(Box<Self>, Ask)> {
        let text = crate::script_entry::song_script_for(song, variation).filter(|t| builds_a_scene(t))?;
        let class = source::parse(&text)?;
        crate::dialogue_lang::refresh();
        let has_outro = class.funcs.contains_key("onSongEnd");
        let mut m = Machine::default();
        let variation = variation.filter(|v| !v.is_empty()).unwrap_or("default");
        let st = Stagehand::new(&mut m, scene, difficulty, variation);
        let sounds: Vec<PathBuf> = source::literals(&text, "Paths.sound").iter().filter_map(|n| sprite::find(&format!("sounds/{n}.ogg"))).collect();
        crate::preload::want_sounds(&sounds);
        let mut show = Box::new(Self::blank(m, st, song, scene, has_outro));
        let Show { m, st, .. } = &mut *show;
        let cx = &mut Cx { scene, play, stage: st };
        m.refuel();
        let id = m.instance(class.into(), Vec::new(), cx);
        m.put(cx.stage.play, "@song", V::Obj(id));
        let event = m.add(Kind::Event(false));
        m.event(id, "onCreate", vec![V::Obj(event)], cx);
        let born = born(m);
        cx.stage.eager = true;
        m.refuel();
        let held = m.countdown(cx);
        show.born = born;
        if let Some(why) = show.m.broken {
            eprintln!("[cena] WARN música=\"{song}\" motivo=\"{why}\" ação=\"sem a cena do script\"");
            show.leave(scene);
            return None;
        }
        if !held {
            // Nada antes da música: fica guardada para o fim, se há um.
            show.phase = Phase::Rest;
            show.st.eager = false;
            show.restore(scene);
            return has_outro.then(|| (show, Ask::default()));
        }
        eprintln!("[cena] música=\"{song}\" variação=\"{variation}\": cena do script antes da contagem");
        let ask = std::mem::take(&mut show.st.ask);
        Some((show, ask))
    }

    /// Sem nada em cena, com o elenco e os props como estão.
    fn blank(m: Machine, st: Stagehand, title: &str, scene: &mut PlayScene, has_outro: bool) -> Self {
        let cast = std::array::from_fn(|who| actor(scene, who).map_or((Vec2::ZERO, 1.0), |c| (c.pos, c.alpha)));
        let mut show = Self {
            m,
            st,
            title: title.to_owned(),
            phase: Phase::Intro,
            has_outro,
            textures: HashMap::new(),
            asked: HashSet::new(),
            fonts_open: 0,
            waiting: None,
            opened: false,
            world: Vec::new(),
            screen: Vec::new(),
            cast,
            props: scene.stage.states.clone(),
            born: Vec::new(),
            idle: 0.0,
            tail: 0.0,
            jolt: Vec2::ZERO,
            live: Default::default(),
        };
        for who in 0..3 {
            show.st.cast[who] = (f64::from(cast[who].1), true);
        }
        show
    }

    /// O jogo espera por ela?
    pub fn blocks(&self) -> bool {
        matches!(self.phase, Phase::Intro | Phase::Outro)
    }

    pub fn is_outro(&self) -> bool {
        self.phase == Phase::Outro
    }

    fn visible(&self) -> bool {
        self.blocks() || self.phase == Phase::Tail || self.phase == Phase::Song && !self.live.hidden
    }

    /// A última nota passou. `true` = há uma cena de fim, e ela começou.
    pub fn start_outro(&mut self, scene: &mut PlayScene, play: Play) -> bool {
        if self.phase == Phase::Tail {
            self.settle(scene);
        }
        if self.phase != Phase::Rest || !self.has_outro {
            return false;
        }
        (self.st.pos, self.st.zoom) = (scene.camera.pos, scene.camera.zoom);
        (self.st.pan, self.st.zooming, self.st.eager) = (None, None, true);
        self.st.hud_alpha = f64::from(scene.hud_alpha);
        let Show { m, st, .. } = self;
        let cx = &mut Cx { scene, play, stage: st };
        m.refuel();
        if !m.held("onSongEnd", cx) || m.broken.is_some() {
            self.has_outro = false;
            return false;
        }
        (self.phase, self.opened, self.idle) = (Phase::Outro, false, 0.0);
        true
    }

    /// O que ela pediu ao começar o fim.
    pub fn take_ask(&mut self) -> Ask {
        self.obey()
    }

    /// O vídeo que ela pediu acabou (ou foi pulado).
    pub fn video_over(&mut self, ending: bool, scene: &mut PlayScene, play: Play) -> Ask {
        let Show { m, st, .. } = self;
        let cx = &mut Cx { scene, play, stage: st };
        if ending {
            cx.stage.ask.end = true;
        } else {
            m.refuel();
            if !m.countdown(cx) {
                cx.stage.ask.countdown = Some(false);
            }
        }
        self.obey()
    }

    /// Os pedidos deste quadro, com o que eles mudam na própria cena.
    fn obey(&mut self) -> Ask {
        let ask = std::mem::take(&mut self.st.ask);
        if ask.countdown.is_some() && self.phase == Phase::Intro {
            (self.phase, self.tail) = (Phase::Tail, 0.0);
        }
        if ask.end {
            self.phase = Phase::Over;
        }
        ask
    }

    /// Um quadro. `keys`: passar a fala e voltar. `song_ms`: onde a música está, negativo na contagem.
    pub fn tick(&mut self, dt: f32, keys: [bool; 2], song_ms: f64, scene: &mut PlayScene, play: Play) -> Ask {
        if !self.visible() {
            return Ask::default();
        }
        // Falta imagem: a cena espera por ela parada, para os sons não se adiantarem.
        if self.blocks() && self.waiting.is_some() {
            if keys[1] {
                self.abort(scene);
                return self.obey();
            }
            self.apply(scene, song_ms);
            return Ask::default();
        }
        let dt = dt.min(MAX_DT);
        let before = self.st.begun;
        self.st.keys = if self.blocks() { keys } else { [false; 2] };
        self.run(dt, scene, play);
        let silent = self.st.begun == before && self.st.ask == Ask::default();
        if let Some(why) = self.m.broken {
            eprintln!("[cena] WARN música=\"{}\" motivo=\"{why}\" ação=\"a cena acaba aqui\"", self.title);
            self.abort(scene);
        } else if self.blocks() {
            let typing = self.m.objs.iter().any(|o| matches!(&o.kind, Kind::Sprite(s) if matches!(&s.gfx, Gfx::Text(t) if t.typing.is_some())));
            let busy = typing || !(self.st.timers.is_empty() && self.st.tweens.is_empty() && self.st.updated.is_empty()) || !silent;
            self.idle = if busy { 0.0 } else { self.idle + dt };
            if self.idle > STUCK {
                eprintln!("[cena] WARN música=\"{}\" motivo=\"o script parou sem começar a música\" ação=\"a cena acaba aqui\"", self.title);
                self.abort(scene);
            } else if keys[1] && silent {
                self.abort(scene);
            }
        } else {
            self.tail += dt;
            let moving = self.st.pan.is_some() || self.st.zooming.is_some() || self.st.fades.iter().flatten().any(|f| !f.over);
            if self.tail > MAX_TAIL || self.st.timers.is_empty() && self.st.tweens.is_empty() && !moving {
                self.apply(scene, song_ms);
                self.settle(scene);
                return self.obey();
            }
        }
        self.apply(scene, song_ms);
        self.sort();
        self.obey()
    }

    /// Tudo o que anda sozinho, e as funções que isso chama.
    fn run(&mut self, dt: f32, scene: &mut PlayScene, play: Play) {
        let Show { m, st, .. } = self;
        let cx = &mut Cx { scene, play, stage: st };
        let secs = f64::from(dt);

        // Animações de valores.
        for t in &mut cx.stage.tweens {
            t.at += secs;
        }
        let ids: Vec<Id> = cx.stage.tweens.iter().filter(|t| t.at >= 0.0).map(|t| t.id).collect();
        for id in ids {
            // Uma pode ter cancelado a outra.
            let Some(i) = cx.stage.tweens.iter().position(|t| t.id == id) else { continue };
            let t = &cx.stage.tweens[i];
            let k = if t.secs > 0.0 { (t.at / t.secs).min(1.0) } else { 1.0 };
            let eased = f64::from(t.ease.apply(k as f32));
            let (target, update, then) = (t.target, t.update.clone(), t.then.clone());
            let values: Vec<_> = t.fields.iter().map(|(n, a, b)| (n.clone(), a + (b - a) * eased)).collect();
            if k >= 1.0 {
                cx.stage.tweens.remove(i);
            }
            m.refuel();
            for (name, v) in &values {
                if let Some(target) = target {
                    m.set(target, name, V::Num(*v), cx);
                }
            }
            if !update.is_null() {
                let arg = if target.is_none() { values.first().map_or(V::Null, |v| V::Num(v.1)) } else { V::Obj(id) };
                m.callback(&update, vec![arg], cx);
            }
            if k >= 1.0 {
                m.callback(&then, vec![V::Obj(id)], cx);
            }
        }

        // Temporizadores, na ordem em que vencem.
        cx.stage.timers.iter_mut().for_each(|t| t.left -= secs);
        let mut due: Vec<(f64, Id, usize)> = cx.stage.timers.iter().enumerate().filter(|(_, t)| t.left <= 1e-6).map(|(i, t)| (t.left, t.id, i)).collect();
        due.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.2.cmp(&b.2)));
        let mut ready = Vec::with_capacity(due.len());
        for &(_, id, i) in &due {
            let t = &mut cx.stage.timers[i];
            ready.push((id, t.of, t.then.clone()));
            t.left += t.every;
            // `0` no pedido é para sempre.
            let last = t.loops == 1;
            t.loops = t.loops.saturating_sub(1);
            if last {
                t.then = V::Null;
            }
        }
        let gone: HashSet<usize> = due.iter().map(|d| d.2).filter(|&i| cx.stage.timers[i].then.is_null()).collect();
        let mut i = 0;
        cx.stage.timers.retain(|_| {
            i += 1;
            !gone.contains(&(i - 1))
        });
        for (id, _, then) in ready {
            m.callback(&then, vec![V::Obj(id)], cx);
        }

        // Os objetos do script e a própria música.
        for id in cx.stage.updated.clone() {
            if cx.stage.updated.contains(&id) {
                m.event(id, "update", vec![V::Num(secs)], cx);
            }
        }
        cx.stage.elapsed = secs;
        let tick = cx.stage.tick;
        m.put(tick, "elapsed", V::Num(secs));
        for script in [self.live.stage, m.raw(cx.stage.play, "@song").id()].into_iter().flatten() {
            m.event(script, "onUpdate", vec![V::Obj(tick)], cx);
        }

        // Sprites, textos e sons.
        for id in 0..m.objs.len() {
            m.refuel();
            // `velocity`, em pontos por segundo.
            if matches!(m.objs[id].kind, Kind::Sprite(_) | Kind::Prop(_)) && let Some(v) = m.raw(id, "velocity").id() {
                for (axis, by) in ["x", "y"].map(|k| (k, m.raw(v, k).num() * secs)) {
                    if by != 0.0 {
                        let at = m.get(&V::Obj(id), axis, cx).num();
                        m.set(id, axis, V::Num(at + by), cx);
                    }
                }
            }
            match &mut m.objs[id].kind {
                Kind::Sprite(s) => {
                    let ended = match &mut s.gfx {
                        Gfx::Text(t) if t.typing.is_some() => {
                            let (letter, done) = t.update(dt);
                            if letter {
                                chirp(m, id, cx);
                            }
                            if done {
                                let then = m.raw(id, "completeCallback");
                                m.callback(&then, Vec::new(), cx);
                            }
                            false
                        }
                        g => {
                            g.update(dt);
                            let now = g.finished();
                            now && !std::mem::replace(&mut s.was_finished, now)
                        }
                    };
                    if ended && let Some(anim) = m.raw(id, "animation").id() {
                        let name = m.sprite(id).and_then(|s| s.gfx.current()).map_or(V::Null, V::str);
                        m.dispatch(anim, "onFinish", &[name], cx);
                    }
                }
                Kind::Sound(s) => {
                    let then = s.tick(secs);
                    if let Some(p) = s.path.clone().filter(|_| s.wanted) {
                        if !cx.stage.sounds.contains_key(&p) && !crate::preload::pending(&p) {
                            let data = crate::preload::sound(&p).map_err(|e| eprintln!("[cena] {}: {e}", p.display())).ok();
                            cx.stage.sounds.insert(p.clone(), data);
                        }
                        if let Some(d) = cx.stage.sounds.get(&p) {
                            s.play(true, Some(d.clone()), cx.play);
                        }
                    }
                    if let Some(then) = then {
                        m.callback(&then, Vec::new(), cx);
                    }
                }
                Kind::Shake(s) => {
                    s.timer += dt;
                    s.left = s.left.map(|l| l - dt);
                    let Some(target) = s.target.filter(|_| s.timer >= s.every) else { continue };
                    s.timer = 0.0;
                    let still = s.left.is_some_and(|l| l <= 0.0);
                    let force = if still { 0.0 } else { f64::from(s.force) };
                    if still {
                        s.target = None;
                    }
                    let [x, y] = m.pair(id, "initialOffset");
                    let [w, h] = [cx.stage.rng.next_f32(), cx.stage.rng.next_f32()].map(|r| f64::from(r) * 2.0 - 1.0);
                    if let Some(t) = m.sprite_mut(target) {
                        let size = if let Gfx::Text(b) = &t.gfx { [b.width, b.height()] } else { t.size };
                        (t.x, t.y) = (x + w * force * f64::from(size[0]), y + h * force * f64::from(size[1]));
                    }
                }
                _ => {}
            }
        }

        // Câmeras.
        for i in 0..3 {
            let Some(f) = cx.stage.fades[i].as_mut().filter(|f| !f.over) else { continue };
            f.at += secs;
            if f.at >= f.secs {
                f.over = true;
                let then = std::mem::replace(&mut f.then, V::Null);
                m.callback(&then, Vec::new(), cx);
            }
        }
        if let Some(g) = &mut cx.stage.pan {
            let (k, over) = g.step(dt);
            cx.stage.pos = g.from + (g.to - g.from) * k;
            if over {
                cx.stage.pan = None;
            }
        }
        if let Some(g) = &mut cx.stage.zooming {
            let (k, over) = g.step(dt);
            cx.stage.zoom = (g.from + (g.to - g.from) * k).max(0.01);
            if over {
                cx.stage.zooming = None;
            }
        }
        cx.stage.shake.1 -= dt;
        let (force, left) = cx.stage.shake;
        self.jolt = if left > 0.0 { vec2(st.rng.next_f32() * 2.0 - 1.0, st.rng.next_f32() * 2.0 - 1.0) * force * vec2(W, H) } else { Vec2::ZERO };
    }

    /// Leva para a partida o que a cena mudou nela.
    fn apply(&mut self, scene: &mut PlayScene, song_ms: f64) {
        for who in 0..3 {
            let (alpha, on) = self.st.cast[who];
            if let Some(c) = actor(scene, who) {
                c.alpha = if on { alpha as f32 } else { 0.0 };
            }
        }
        scene.hud_alpha = self.st.hud_alpha as f32;
        // Com a música andando, a câmera é dos eventos dela.
        let free = self.phase == Phase::Tail;
        if free && song_ms >= 0.0 {
            if let Some(g) = self.st.zooming.take() {
                scene.camera.default_zoom = g.to;
            }
            self.st.pan = None;
        }
        if !free || self.st.pan.is_some() {
            scene.camera.pos = self.st.pos;
        }
        if !free || self.st.zooming.is_some() {
            (scene.camera.zoom, scene.camera.default_zoom) = (self.st.zoom, self.st.zoom);
        }
    }

    /// Acaba já, com o que estiver no meio: a música começa, ou a semana segue.
    fn abort(&mut self, scene: &mut PlayScene) {
        let outro = self.phase == Phase::Outro;
        self.hush();
        self.restore(scene);
        for who in 0..3 {
            if let Some(c) = actor(scene, who) {
                c.dance();
            }
        }
        scene.camera.default_zoom = scene.stage.data.default_zoom;
        self.st.fades[Cam::Cutscene as usize] = Some(Fade { color: 0x0000_00FF, at: 0.0, secs: REOPEN, clears: true, then: V::Null, over: false });
        self.waiting = None;
        if outro {
            self.st.ask = Ask { end: true, ..Ask::default() };
        } else {
            self.st.ask = Ask { countdown: Some(false), ..Ask::default() };
        }
    }

    /// Cala os sons e esquece o que estava marcado.
    fn hush(&mut self) {
        self.st.timers.clear();
        self.st.tweens.clear();
        self.st.updated.clear();
        self.st.fades = [None, None, None];
        (self.st.pan, self.st.zooming, self.st.shake) = (None, None, (0.0, 0.0));
        self.world.clear();
        self.screen.clear();
        for (id, o) in self.m.objs.iter_mut().enumerate() {
            match &mut o.kind {
                Kind::Sound(s) => {
                    s.stop();
                    s.fade = None;
                }
                Kind::Shake(s) => s.target = None,
                Kind::Sprite(s) => {
                    let Some(b) = self.born.get(id) else {
                        s.added = false;
                        continue;
                    };
                    ([s.x, s.y], s.alpha, s.visible, s.added) = (b.at, b.alpha, b.visible, b.added);
                    if let Some(a) = &b.anim {
                        s.gfx.play(a, true);
                    }
                    if let Gfx::Text(t) = &mut s.gfx {
                        // Um texto que se escreve começa vazio.
                        (t.typing, t.shown) = (None, if t.shown == usize::MAX && t.prefix.is_empty() { usize::MAX } else { 0 });
                        t.prefix.clear();
                    }
                }
                _ => {}
            }
        }
    }

    /// O elenco, os props e o HUD como a música os espera.
    fn restore(&mut self, scene: &mut PlayScene) {
        for who in 0..3 {
            if let Some(c) = actor(scene, who) {
                (c.pos, c.alpha) = self.cast[who];
            }
            self.st.cast[who] = (f64::from(self.cast[who].1), true);
        }
        for &i in self.st.props.keys() {
            if let (Some(now), Some(old)) = (scene.stage.states.get_mut(i), self.props.get(i)) {
                *now = old.clone();
            }
        }
        self.st.hud_alpha = 1.0;
        scene.hud_alpha = 1.0;
    }

    /// A cena de antes acabou: guarda-se para o fim da música, ou acaba de vez.
    fn settle(&mut self, scene: &mut PlayScene) {
        self.hush();
        self.restore(scene);
        self.st.eager = false;
        self.phase = if self.has_outro { Phase::Rest } else { Phase::Over };
    }

    fn leave(&mut self, scene: &mut PlayScene) {
        self.hush();
        self.restore(scene);
        self.phase = Phase::Over;
    }

    /// A música recomeçou: a cena de antes não volta, como no jogo.
    pub fn retry(&mut self, scene: &mut PlayScene) {
        match self.phase {
            Phase::Intro | Phase::Tail => self.settle(scene),
            Phase::Outro => self.leave(scene),
            Phase::Rest | Phase::Over | Phase::Song => {}
        }
    }

    // -------------------------------------------------------------------------------------------- imagens

    /// O que o grupo de um sprite muda nele: `(opacidade, à vista, altura e ordem de quem manda na pilha)`.
    fn place(&self, s: &Sprite) -> (f64, bool, f64, u32) {
        let (mut alpha, mut on, mut z, mut turn) = (s.alpha, s.visible && s.added, s.z, s.turn);
        let mut up = s.group;
        for _ in 0..4 {
            let Some(g) = up.and_then(|g| self.m.sprite(g)) else { break };
            (alpha, on, z, turn, up) = (alpha * g.alpha, on && g.visible && g.added, g.z, g.turn, g.group);
        }
        (alpha, on, z, turn)
    }

    fn sort(&mut self) {
        self.world.clear();
        self.screen.clear();
        let mut all: Vec<(Cam, f64, u32, f64, u32, Id)> = Vec::new();
        for id in 0..self.m.objs.len() {
            let Some(s) = self.m.sprite(id).filter(|s| s.added && !matches!(s.gfx, Gfx::None | Gfx::Group(_))) else { continue };
            let (alpha, on, z, turn) = self.place(s);
            if on && alpha > 0.0 {
                all.push((s.cam, z, turn, s.z, s.turn, id));
            }
        }
        all.sort_by(|a, b| {
            let cam = (a.0 as u8).cmp(&(b.0 as u8));
            let then = |o: Ordering, n: Ordering| o.then(n);
            then(then(then(then(cam, a.1.total_cmp(&b.1)), a.2.cmp(&b.2)), a.3.total_cmp(&b.3)), a.4.cmp(&b.4))
        });
        for (cam, z, .., id) in all {
            if cam == Cam::World { self.world.push((z as i32, id)) } else { self.screen.push(id) }
        }
    }

    /// Abre as imagens que vão aparecer e larga as que sobraram. Uma vez por quadro, fora do desenho.
    pub fn sync(&mut self, dt: f32, store: &mut dyn TextureStore) {
        if !self.visible() {
            return self.release(store);
        }
        while let Some(f) = self.st.fonts.get(self.fonts_open) {
            store.load_font((MOD_FONTS - 1 - self.fonts_open) as u8, Some(&f.1));
            self.fonts_open += 1;
        }
        let mut lacking = false;
        // Com a música andando, tudo o que o script pôs em cena é lido logo, uma imagem por quadro: mostrar depois não custa nada.
        let (early, mut room) = (self.phase == Phase::Song, 1);
        for id in 0..self.m.objs.len() {
            let Some(s) = self.m.sprite(id).filter(|s| s.added && !s.gfx.missing().is_empty()) else { continue };
            let (alpha, on, ..) = self.place(s);
            if !early && (!on || alpha <= 0.0) {
                continue;
            }
            let adjust = native::adjust_of(&self.m, &self.m.raw(id, "shader")).filter(|a| !a.is_neutral());
            let look = adjust.map_or(0, |a| a.pack());
            let paths = s.gfx.missing().to_vec();
            for p in &paths {
                let key = (p.clone(), look);
                if self.textures.contains_key(&key) {
                    continue;
                }
                if self.asked.insert(p.clone()) {
                    crate::preload::want_images(std::slice::from_ref(p));
                }
                let late = !early && self.waiting.unwrap_or(0.0) >= PATIENCE;
                if room == 0 || crate::preload::pending(p) && !late {
                    lacking = true;
                    continue;
                }
                room -= usize::from(early);
                let tex = AdjustStore::new(store, adjust).load_image(p, Filter::Linear).map_err(|e| eprintln!("[cena] {}: {e}", p.display())).ok();
                self.textures.insert(key, tex);
            }
            if paths.iter().all(|p| self.textures.contains_key(&(p.clone(), look))) {
                let textures = &self.textures;
                if let Some(s) = self.m.sprite_mut(id) {
                    s.gfx.fill(&|p| textures.get(&(p.to_path_buf(), look)).copied().flatten());
                }
            }
        }
        self.waiting = lacking.then(|| self.waiting.unwrap_or(0.0) + dt.min(MAX_DT));
        if !lacking && !std::mem::replace(&mut self.opened, true) {
            self.sort();
        }
    }

    pub fn release(&mut self, store: &mut dyn TextureStore) {
        if self.textures.is_empty() {
            return;
        }
        for t in self.textures.drain().filter_map(|t| t.1) {
            store.release(t.id);
        }
        self.asked.clear();
        for o in &mut self.m.objs {
            if let Kind::Sprite(s) = &mut o.kind {
                s.gfx.empty();
            }
        }
    }

    // -------------------------------------------------------------------------------------------- desenho

    /// Quebra as linhas dos textos à vista: precisa das medidas da fonte.
    pub fn layout(&mut self, m: &dyn TextMetrics) {
        for id in self.world.iter().map(|w| w.1).chain(self.screen.iter().copied()) {
            if let Some(Gfx::Text(t)) = self.m.sprite_mut(id).map(|s| &mut s.gfx) {
                t.layout(m);
            }
        }
    }

    /// Os sprites do mundo entre duas alturas do cenário, em ordem, como em [`crate::stage_setup::guests::Guests::world`].
    pub fn between(&self, from: Option<(i32, bool)>, to: (i32, bool)) -> impl Iterator<Item = (i32, usize)> + '_ {
        self.world.iter().copied().filter(move |w| (w.0, true) <= to && from.is_none_or(|f| (w.0, true) > f))
    }

    /// Desenha um sprite de [`between`](Self::between), com a câmera do mundo na lista.
    pub fn draw_world(&self, out: &mut RenderList, id: usize, scene: &PlayScene) {
        let [sx, sy] = self.m.pair(id, "scrollFactor");
        self.draw(out, id, 1.0, &|p| scene.camera.parallax(p, vec2(sx as f32, sy as f32)));
    }

    fn draw(&self, out: &mut RenderList, id: Id, dim: f32, at: &dyn Fn(Vec2) -> Vec2) {
        let Some(s) = self.m.sprite(id) else { return };
        let ([kx, ky], [ox, oy]) = (self.m.pair(id, "scale"), self.m.pair(id, "offset"));
        let scale = vec2(kx as f32, ky as f32);
        let size = Vec2::from(s.size);
        // Sem `updateHitbox()`, a escala é em volta do meio do quadro.
        let shift = if s.fitted { Vec2::ZERO } else { size * (Vec2::ONE - scale) / 2.0 };
        let corner = vec2((s.x - ox) as f32, (s.y - oy) as f32) + shift;
        if !(corner.is_finite() && scale.is_finite()) {
            return;
        }
        let alpha = (self.place(s).0 as f32 * dim).clamp(0.0, 1.0);
        let bar = native::bar_clip(&self.m, id, s.size);
        let clip = bar.or_else(|| self.m.raw(id, "clipRect").id().map(|c| ["x", "y", "width", "height"].map(|k| self.m.raw(c, k).num() as f32)));
        let look = Look { at: at(corner), scale, flip_x: s.flip_x, angle: s.angle as f32, color: s.color & 0xFFFF_FF00 | (alpha * 255.0).round() as u32, blend: s.blend, size: s.size, clip };
        s.gfx.draw(out, &look);
    }

    fn cover(&self, out: &mut RenderList, cam: Cam) {
        let Some(f) = &self.st.fades[cam as usize] else { return };
        let k = (f.at / f.secs).clamp(0.0, 1.0) as f32;
        let a = (f.color & 0xFF) as f32 * if f.clears { 1.0 - k } else { k };
        out.fade(f.color & 0xFFFF_FF00 | a.round() as u32);
    }

    /// O escuro (ou clarão) da câmera do mundo, com ele pronto e a câmera da tela na lista.
    pub fn render_over_world(&self, out: &mut RenderList) {
        if self.visible() {
            self.filter(out, &self.st.filters[Cam::World as usize]);
            self.cover(out, Cam::World);
        }
    }

    /// Os sprites das câmeras da tela, por cima do HUD.
    pub fn render_screen(&self, out: &mut RenderList) {
        if !self.visible() {
            return;
        }
        for &id in &self.screen {
            if self.goes_under(id) {
                continue;
            }
            let hud = self.m.sprite(id).is_some_and(|s| s.cam == Cam::Hud);
            let (dim, jolt) = if hud { (self.st.hud_alpha as f32, Vec2::ZERO) } else { (1.0, self.jolt) };
            self.draw(out, id, dim, &|p| p + jolt);
        }
        self.cover(out, Cam::Hud);
        self.cover(out, Cam::Cutscene);
        self.filter(out, &self.st.filters[3]);
        if self.blocks() && !self.opened {
            // Ainda se leem as primeiras imagens.
            out.rect(0.0, 0.0, W, H, 0x0000_00FF);
        }
    }
}

impl Drop for Show {
    fn drop(&mut self) {
        self.hush();
    }
}

/// Como cada sprite está agora: é assim que a cena do fim, ou o reinício, os espera.
fn born(m: &Machine) -> Vec<Born> {
    let of = |o: &eval::Obj| match &o.kind {
        Kind::Sprite(s) => Born { at: [s.x, s.y], alpha: s.alpha, visible: s.visible, added: s.added, anim: s.gfx.current().map(str::to_owned) },
        _ => Born { at: [0.0; 2], alpha: 1.0, visible: true, added: false, anim: None },
    };
    m.objs.iter().map(of).collect()
}

/// O valor de fábrica de uma opção que um mod guarda (`save.data.<field>`). `None` = nenhum a tem, ou ela não é sim ou não.
pub(crate) fn saved_flag(field: &str) -> Option<bool> {
    source::saved().iter().find(|s| s.1 == field)?.2.as_bool()
}

/// O som de uma letra: um dos de `sounds`, no lugar do anterior.
fn chirp(m: &mut Machine, id: Id, cx: &mut Cx) {
    let V::List(all) = m.raw(id, "sounds") else { return };
    let all = all.borrow().clone();
    for s in all.iter().filter_map(V::id) {
        if let Some(s) = m.sound_mut(s) {
            s.stop();
        }
    }
    let pick = (cx.stage.rng.next_f32() * all.len() as f32) as usize;
    if let Some(s) = all.get(pick.min(all.len().saturating_sub(1))) {
        m.method(s, "play", vec![V::Bool(true)], cx);
    }
}

/// O script monta uma cena por conta própria? (`startConversation` e os vídeos sozinhos são do [`crate::dialogue`] e do [`crate::video`].)
fn builds_a_scene(script: &str) -> bool {
    let calls = script.contains("new Sequence(") && !script.contains("startConversation(");
    calls && ["onCountdownStart", "onSongEnd"].iter().any(|f| script.contains(f))
}

