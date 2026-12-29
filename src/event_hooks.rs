//! Eventos do chart que um mod faz no próprio código (o ataque com aviso, a lava que sobe), descritos em `data/eventhooks.json`.
//!
//! O código não conhece nome de mod, música ou evento: quem diz o que cada um faz é o arquivo, do mod ou do overlay dele
//! (`mods/.overlay/<mod>/data/eventhooks.json`). São três peças:
//!
//! - [`Attack`]: avisos, um golpe com hora marcada e a janela em que a esquiva protege. Vira uma [`Window`] de
//!   [`crate::mechanics`], com o mesmo aviso na tela, as mesmas teclas e a mesma opção que desliga as mecânicas.
//! - [`Slide`]: uma imagem presa à tela que o evento leva até uma altura. Vira um prop e mudanças com hora marcada.
//!   `layer` escolhe o lado das notas, e `downscroll` a altura com as setas embaixo.
//! - `leap`, dentro de `attack`: o oponente salta no golpe. É só desenho: a janela da esquiva não muda.
//! - `byStage`: o evento é outro, conforme o cenário.
//!
//! Falta uma imagem, uma animação ou um som, ou o efeito pede um shader (que a engine não tem): um `WARN` por música, e a música
//! segue sem aquela peça. Sem o arquivo, nada disto existe e o evento continua na lista dos ignorados.

use crate::chart::{Chart, SongEvent};
use crate::encounter::{Asset, Clip, Harm};
use crate::lua_runtime::BEFORE_MS;
use crate::rhythm::Conductor;
use crate::scene::Ease;
use crate::stage_setup::{Act, Change, Cue, Effect, Mirror, Moves, Repeat, SetupAnim, SetupProp, StageSetup, Timed, Window, OPPONENT, PLAYER};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

/// Arquivo do mod (`data/eventhooks.json`), só o nome.
pub const FILE: &str = "eventhooks.json";
/// Janelas por música: um chart estragado não enche a memória.
const MAX_WINDOWS: usize = 512;
const MAX_CUES: usize = 4000;

/// Quando algo acontece, a partir do evento.
#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct When {
    pub beats: f64,
    pub ms: f64,
}

impl When {
    fn after(self, start: f64, crochet: f64) -> f64 {
        start + self.beats * crochet + self.ms
    }

    fn is_sane(self) -> bool {
        self.beats.is_finite() && self.ms.is_finite() && self.beats.abs() <= 64.0 && self.ms.abs() <= 60_000.0
    }
}

/// Aviso ou pose antes do golpe.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Beat {
    pub at: When,
    /// Nome em `sounds/`, sem extensão.
    pub sound: String,
    /// Pose do oponente.
    pub opponent_anim: String,
    /// Força e segundos.
    pub shake: [f32; 2],
}

/// Golpe com aviso. Quem aperta a esquiva até `holdMs` antes dele não se machuca.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Attack {
    pub cues: Vec<Beat>,
    pub hit: When,
    pub hold_ms: f64,
    pub dodge_anim: String,
    pub dodge_sound: String,
    /// O que ele faz com quem não esquivou.
    pub harm: Harm,
    pub leap: Option<Leap>,
}

/// Salto do oponente. Só o desenho anda.
#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Leap {
    pub at: When,
    /// Quanto sobe, em pixels do mundo.
    pub rise: f32,
    pub up_ms: f64,
    pub down_ms: f64,
}

impl Leap {
    fn is_sane(self) -> bool {
        self.at.is_sane() && self.rise.abs() <= 3000.0 && [self.up_ms, self.down_ms].iter().all(|ms| (1.0..=10_000.0).contains(ms))
    }

    /// Sobe freando e cai acelerando, sempre a partir do evento.
    fn cues(self, start: f64, crochet: f64) -> [Cue; 2] {
        let up = self.at.after(start, crochet).max(start);
        let hop = |at_ms, ms: f64, ease: &str, y| Cue { at_ms, seconds: (ms / 1000.0) as f32, ease: Ease::parse(ease, ""), repeat: Repeat::Once, from: None, change: Change::Hop(OPPONENT, y) };
        [hop(up, self.up_ms, "quadOut", -self.rise), hop(up + self.up_ms, self.down_ms, "quadIn", 0.0)]
    }
}

impl Default for Attack {
    fn default() -> Self {
        Self { cues: Vec::new(), hit: When::default(), hold_ms: 400.0, dodge_anim: "dodge".into(), dodge_sound: String::new(), harm: Harm::default(), leap: None }
    }
}

/// Como a imagem anda, escolhido pelo segundo valor do evento.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Motion {
    pub seconds: f32,
    pub ease: String,
    /// Vai e volta até a próxima ordem.
    pub ping_pong: bool,
    /// Para onde está.
    pub stop: bool,
}

impl Default for Motion {
    fn default() -> Self {
        Self { seconds: 0.25, ease: "quadOut".into(), ping_pong: false, stop: false }
    }
}

/// Imagem presa à tela que o evento leva até a altura do primeiro valor.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Slide {
    pub image: String,
    /// Vazia = a imagem inteira, parada.
    pub clip: Clip,
    /// Canto superior esquerdo no começo da música (tela de 1280x720).
    pub at: [f32; 2],
    pub scale: f32,
    pub pixel: bool,
    /// Altura quando o evento não diz uma.
    pub rest: f32,
    /// Pelo segundo valor (`"0"`, `"1"`...). Vazio ou sem número: `"0"`.
    pub motions: BTreeMap<String, Motion>,
    /// Shader do mod nesta imagem. A engine não roda shaders: só o aviso.
    pub shader: String,
    pub layer: Layer,
    /// Com as setas embaixo. Sem isto, a imagem fica igual nos dois sentidos.
    pub downscroll: Option<Downscroll>,
}

/// De que lado das notas a imagem fica.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Layer {
    /// Por cima do mundo e por baixo de notas e HUD.
    #[default]
    UnderNotes,
    /// Por cima das notas e por baixo da barra de vida.
    OverNotes,
}

/// A altura `y` vira `mirror - y`.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Downscroll {
    pub mirror: f32,
    /// Altura no começo da música, se não sai da mesma conta.
    #[serde(default)]
    pub at: Option<f32>,
    /// Vira a imagem de cabeça para baixo.
    #[serde(default = "yes")]
    pub flip_y: bool,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Hook {
    /// `{cenário: evento}`: vale a regra do outro evento.
    pub by_stage: HashMap<String, String>,
    pub attack: Option<Attack>,
    pub slide: Option<Slide>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct EventHooks {
    pub rings: Option<crate::rings::RingRules>,
    pub events: BTreeMap<String, Hook>,
    /// De onde os números saíram ([`crate::drift`]).
    pub from: Vec<crate::drift::Origin>,
}

/// O que os eventos de uma música viram.
#[derive(Debug, Default, PartialEq)]
pub struct Built {
    pub windows: Vec<Window>,
    /// Com os índices contados a partir do primeiro destes.
    pub props: Vec<SetupProp>,
    pub cues: Vec<Cue>,
    /// Eventos do chart que ficaram com alguma regra.
    pub handled: BTreeSet<String>,
    /// Uma linha por peça que falta.
    pub warnings: Vec<String>,
    /// Anéis no lugar da vida, neste cenário.
    pub rings: Option<crate::rings::RingRules>,
}

fn number(s: &str) -> Option<f32> {
    s.trim().parse::<f32>().ok().filter(|n| n.is_finite() && n.abs() < 1e5)
}

fn sound(name: &str) -> Effect {
    Effect::Sound(format!("sounds/{name}.ogg"), 1.0)
}

fn pose(who: usize, anim: &str) -> Effect {
    Effect::Look(Change::Act(who, Act::Play(anim.into(), true)))
}

impl EventHooks {
    pub fn parse(text: &str) -> Option<Self> {
        serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| eprintln!("[hooks] WARN: data/{FILE} ignorado: {e}")).ok()
    }

    /// Do mod em `root`, com o overlay na frente.
    pub fn of_mod(root: &Path) -> Self {
        let rel = format!("data/{FILE}");
        let found = crate::mods::data_file(root, &rel).and_then(|p| Self::parse(&std::fs::read_to_string(p).ok()?)).unwrap_or_default();
        crate::drift::check(root, &rel, &found.from);
        found
    }

    /// A regra de `event` neste cenário. Um desvio leva a outro evento uma vez só: dois que se citam não travam a carga.
    fn rule(&self, event: &str, stage: &str) -> Option<&Hook> {
        let h = self.events.get(event)?;
        if let Some(other) = h.by_stage.get(stage) {
            return self.events.get(other);
        }
        (h.attack.is_some() || h.slide.is_some()).then_some(h)
    }

    /// Os eventos de `chart` que têm regra, prontos para a cena. `has`: o mod tem esta peça? `mechanics` = `false`: os golpes não
    /// acontecem, mas o evento é conhecido.
    pub fn build(&self, chart: &Chart, stage: &str, mechanics: bool, has: &dyn Fn(Asset) -> bool) -> Built {
        let mut out = Built { rings: self.rings.clone().filter(|r| mechanics && r.stages.iter().any(|s| s == stage)), ..Default::default() };
        if self.events.is_empty() {
            return out;
        }
        let conductor = Conductor::new(chart);
        let mut lists: BTreeMap<&str, Vec<&SongEvent>> = BTreeMap::new();
        for e in chart.events.iter().filter(|e| self.events.contains_key(&e.kind)) {
            lists.entry(e.kind.as_str()).or_default().push(e);
        }
        for (name, events) in lists {
            let Some(rule) = self.rule(name, stage) else { continue };
            let warn = |what: &str, action: &str| format!("[hooks] WARN evento=\"{name}\" música=\"{}\" falta={what} ação={action}", chart.name);
            if let Some(a) = &rule.attack {
                if a.hit.is_sane() && a.hold_ms.is_finite() && a.cues.iter().all(|c| c.at.is_sane()) {
                    out.handled.insert(name.into());
                    let used = a.cues.iter().map(|c| &c.sound).chain(&a.harm.sounds).chain([&a.dodge_sound]);
                    let lost: BTreeSet<&String> = used.filter(|s| !s.is_empty() && !has(Asset::Sound(s))).collect();
                    out.warnings.extend(lost.iter().map(|s| warn(&format!("\"som {s}\""), "sem o som")));
                    if let Some(leap) = a.leap.filter(|_| mechanics) {
                        if leap.is_sane() {
                            out.cues.extend(events.iter().flat_map(|e| leap.cues(e.time_ms, conductor.crochet_at(e.time_ms))));
                        } else {
                            out.warnings.push(warn("\"salto válido\"", "sem o salto"));
                        }
                    }
                    if mechanics {
                        out.windows.extend(events.iter().map(|e| a.window(e.time_ms, conductor.crochet_at(e.time_ms), &|s| !s.is_empty() && has(Asset::Sound(s)))));
                    }
                } else {
                    out.warnings.push(warn("\"tempo válido\"", "ignorado"));
                }
            }
            if let Some(s) = &rule.slide {
                let clip = &s.clip.prefix;
                if !has(Asset::Image(&s.image)) {
                    out.warnings.push(warn(&format!("\"imagem {}\"", s.image), "ignorado"));
                } else if !clip.is_empty() && !has(Asset::Clip(&s.image, clip)) {
                    out.warnings.push(warn(&format!("\"animação {clip} de {}\"", s.image), "ignorado"));
                } else {
                    if !s.shader.is_empty() {
                        out.warnings.push(warn(&format!("\"shader {}\"", s.shader), "sem o efeito"));
                    }
                    out.handled.insert(name.into());
                    let i = out.props.len();
                    out.props.push(s.prop());
                    s.cues(i, &events, &mut out.cues);
                }
            }
        }
        out.windows.sort_by(|a, b| a.close_ms.total_cmp(&b.close_ms));
        out.windows.truncate(MAX_WINDOWS);
        out.cues.sort_by(|a, b| a.at_ms.total_cmp(&b.at_ms));
        out.cues.truncate(MAX_CUES);
        out
    }
}

impl Attack {
    fn window(&self, start: f64, crochet: f64, plays: &dyn Fn(&str) -> bool) -> Window {
        let close_ms = self.hit.after(start, crochet).max(start + 1.0);
        let mut always: Vec<Timed> = Vec::new();
        for c in &self.cues {
            // O aviso nunca vem antes do evento.
            let ms = c.at.after(start, crochet).max(start);
            let mut add = |effect| always.push(Timed { ms, effect });
            if plays(&c.sound) {
                add(sound(&c.sound));
            }
            if !c.opponent_anim.is_empty() {
                add(pose(OPPONENT, &c.opponent_anim));
            }
            if c.shake[0] > 0.0 {
                add(Effect::Shake(c.shake[0].min(0.2), c.shake[1].clamp(0.0, 10.0)));
            }
        }
        always.sort_by(|a, b| a.ms.total_cmp(&b.ms));
        let at = |ms: f64, effect: Effect| Timed { ms, effect };
        let mut press = Vec::new();
        if !self.dodge_anim.is_empty() {
            press.push(at(0.0, pose(PLAYER, &self.dodge_anim)));
        }
        if plays(&self.dodge_sound) {
            press.push(at(0.0, sound(&self.dodge_sound)));
        }
        let mut fail: Vec<Timed> = self.harm.sounds.iter().filter(|s| plays(s)).map(|s| at(close_ms, sound(s))).collect();
        if !self.harm.anim.is_empty() {
            fail.push(at(close_ms, pose(PLAYER, &self.harm.anim)));
        }
        if self.harm.shake[0] > 0.0 {
            fail.push(at(close_ms, Effect::Shake(self.harm.shake[0].min(0.2), self.harm.shake[1].clamp(0.0, 10.0))));
        }
        if self.harm.health > 0.0 {
            fail.push(at(close_ms, Effect::Health(-self.harm.health.min(2.0))));
        }
        let open_ms = (close_ms - self.hold_ms.clamp(50.0, 5000.0)).max(start);
        Window { open_ms, close_ms, lead_ms: open_ms - start, always, press, safe: Vec::new(), fail }
    }
}

impl Slide {
    fn prop(&self) -> SetupProp {
        let scale = if self.scale.is_finite() && self.scale > 0.0 { self.scale.min(20.0) } else { 1.0 };
        let anim = SetupAnim { prefix: self.clip.prefix.clone(), fps: self.clip.fps.unwrap_or(24.0).clamp(0.0, 240.0), looped: true, indices: Vec::new() };
        SetupProp {
            image: self.image.clone(),
            pos: self.at,
            scale: [scale; 2],
            pixel: self.pixel,
            playing: true,
            screen: true,
            over_notes: self.layer == Layer::OverNotes,
            mirror: self.downscroll.map(|d| Mirror { from: d.mirror, rest: d.at, flip_y: d.flip_y }),
            z: crate::lua_runtime::BOARD_FRONT,
            anims: if self.clip.prefix.is_empty() { Vec::new() } else { vec![("idle".into(), anim)] },
            ..SetupProp::blank()
        }
    }

    fn motion(&self, value: &str) -> Motion {
        let key = number(value).map_or_else(|| "0".to_owned(), |n| (n as i64).to_string());
        self.motions.get(&key).or_else(|| self.motions.get("0")).cloned().unwrap_or_default()
    }

    fn cues(&self, prop: usize, events: &[&SongEvent], out: &mut Vec<Cue>) {
        let x = self.at[0];
        // De onde a última ordem saiu, para saber onde parar no meio dela.
        let mut last: Option<(Cue, f32, f32)> = None;
        for e in events {
            let (v1, v2) = crate::lua_runtime::event_values(e);
            let m = self.motion(&v2);
            let now = last.as_ref().map_or(self.at[1], |(c, from, to)| from + (to - from) * c.progress(e.time_ms));
            let to = if m.stop { now } else { number(&v1).unwrap_or(self.rest) };
            let cue = Cue {
                at_ms: e.time_ms,
                seconds: if m.stop { 0.0 } else { m.seconds.clamp(0.0, 600.0) },
                ease: Ease::parse(&m.ease, ""),
                repeat: if m.ping_pong && !m.stop { Repeat::PingPong } else { Repeat::Once },
                from: None,
                change: Change::PropPos(prop, [x, to]),
            };
            out.push(cue.clone());
            last = Some((cue, now, to));
        }
    }
}

impl Built {
    /// Junta tudo ao que os scripts da música já montam.
    pub fn add_to(self, board: &mut Option<StageSetup>) {
        if self.props.is_empty() && self.windows.is_empty() {
            return;
        }
        let b = board.get_or_insert_with(StageSetup::default);
        let first = b.props.len();
        b.props.extend(self.props);
        b.cues.extend(self.cues.into_iter().map(|mut c| {
            if let Change::PropPos(i, _) = &mut c.change {
                *i += first;
            }
            c
        }));
        debug_assert!(b.cues.iter().all(|c| c.at_ms >= BEFORE_MS));
        b.cues.sort_by(|a, b| a.at_ms.total_cmp(&b.at_ms));
        if !self.windows.is_empty() {
            let m = b.moves.get_or_insert_with(Moves::default);
            m.windows.extend(self.windows);
            m.windows.sort_by(|a, b| a.close_ms.total_cmp(&b.close_ms));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mechanics::Mechanics;

    const FILE_TEXT: &str = r#"{"events":{
        "Pulo":{"attack":{"cues":[{"sound":"aviso"},{"at":{"beats":1},"sound":"aviso","opponentAnim":"preattack"}],"hit":{"beats":3,"ms":50},"holdMs":400,
            "harm":{"health":1.2,"anim":"hurt","shake":[0.03,0.2]}}},
        "Salto":{"attack":{"hit":{"ms":480},"holdMs":480,"harm":{"health":1.2},"leap":{"at":{"ms":240},"rise":800,"upMs":240,"downMs":240}}},
        "Golpe":{"byStage":{"castelo":"Pulo","volta":"Volta"}},
        "Volta":{"byStage":{"volta":"Golpe"}},
        "Lava":{"slide":{"image":"lava","clip":{"prefix":"Lava","fps":12},"at":[-18,750],"scale":1.3,"rest":730,"shader":"calor",
            "motions":{"0":{},"1":{"seconds":2,"ease":"linear","pingPong":true},"2":{"seconds":5},"3":{"stop":true}}}}}}"#;

    fn chart(events: &str) -> Chart {
        // 120 BPM: um beat a cada 500 ms.
        Chart::from_json_str(&format!(r#"{{"song":{{"song":"T","bpm":120,"events":{events},"notes":[{{"mustHitSection":true,"sectionNotes":[[0,1,0],[9000,1,0]]}}]}}}}"#)).expect("chart")
    }

    fn hooks() -> EventHooks {
        EventHooks::parse(FILE_TEXT).expect("arquivo")
    }

    fn life(list: &[Timed]) -> f32 {
        list.iter().map(|t| if let Effect::Health(h) = t.effect { h } else { 0.0 }).sum()
    }

    #[test]
    fn a_telegraphed_attack_warns_on_the_beat_and_spares_whoever_dodges() {
        let c = chart(r#"[[1000,[["Pulo","",""]]]]"#);
        let b = hooks().build(&c, "x", true, &|_| true);
        let [w] = &b.windows[..] else { panic!("{b:?}") };
        assert_eq!((w.open_ms, w.close_ms, w.lead_ms), (2150.0, 2550.0, 1150.0));
        assert!(w.wants_press() && b.warnings.is_empty() && b.handled.contains("Pulo"));
        let mut board = None;
        b.add_to(&mut board);
        let moves = board.and_then(|b| b.moves).expect("janelas");
        for dt in [4.0, 16.0, 90.0] {
            let run = |press: Option<f64>| {
                let (mut m, mut out, mut heard, mut t) = (Mechanics::default(), Vec::new(), Vec::new(), 0.0);
                while t < 4000.0 {
                    m.step(&moves, t, press.is_some_and(|p| p > t - dt && p <= t), false, &mut out);
                    heard.extend(out.drain(..).map(|e| (t, e)));
                    t += dt;
                }
                heard
            };
            let missed = run(None);
            let of = |l: &[(f64, Timed)]| life(&l.iter().map(|e| e.1.clone()).collect::<Vec<_>>());
            // Os avisos saem no tempo deles, antes de a janela abrir.
            let sounds: Vec<_> = missed.iter().filter(|e| matches!(e.1.effect, Effect::Sound(..))).collect();
            assert_eq!(sounds.len(), 2);
            assert!(sounds.iter().zip([1000.0, 1500.0]).all(|(s, at)| s.1.ms == at && (0.0..=dt).contains(&(s.0 - at))), "{sounds:?}");
            assert_eq!((of(&missed), of(&run(Some(2300.0))), of(&run(Some(1500.0)))), (-1.2, 0.0, -1.2), "cedo demais não protege");
        }
    }

    #[test]
    fn the_stage_picks_the_attack_and_a_loop_ends() {
        let c = chart(r#"[[1000,[["Golpe","",""]]]]"#);
        let at = |stage: &str| hooks().build(&c, stage, true, &|_| true);
        assert_eq!(at("castelo").windows.len(), 1);
        for stage in ["outro", "volta"] {
            let b = at(stage);
            assert!(b.windows.is_empty() && b.warnings.is_empty(), "{stage}");
        }
        assert!(at("outro").handled.is_empty(), "sem regra neste cenário, continua na lista dos ignorados");
    }

    #[test]
    fn mechanics_off_keeps_the_song_but_not_the_attack() {
        let b = hooks().build(&chart(r#"[[1000,[["Pulo","",""]]]]"#), "x", false, &|_| true);
        assert!(b.windows.is_empty() && b.handled.contains("Pulo"));
    }

    #[test]
    fn the_lava_rises_swings_and_stops_where_it_is() {
        let c = chart(r#"[[1000,[["Lava","600",""]]],[2000,[["Lava","700","1"]]],[5000,[["Lava","1","3"]]],[6000,[["Lava","","2"]]]]"#);
        let b = hooks().build(&c, "x", true, &|_| true);
        let ys: Vec<_> = b.cues.iter().map(|c| if let Change::PropPos(0, p) = c.change { (c.at_ms, c.seconds, c.repeat, p[1]) } else { panic!("{c:?}") }).collect();
        // Vai e volta em 2 s: aos 3 s está no meio da volta.
        assert_eq!(ys, [(1000.0, 0.25, Repeat::Once, 600.0), (2000.0, 2.0, Repeat::PingPong, 700.0), (5000.0, 0.0, Repeat::Once, 650.0), (6000.0, 5.0, Repeat::Once, 730.0)]);
        assert!(b.props[0].screen && b.props[0].pos == [-18.0, 750.0] && b.props[0].anims[0].1.prefix == "Lava");
        assert_eq!(b.warnings.len(), 1, "o shader só avisa: {:?}", b.warnings);
        assert!(b.warnings[0].contains("WARN") && b.warnings[0].contains("shader calor"));
        // Os índices contam depois do que os scripts já puseram.
        let mut board = Some(StageSetup { props: vec![SetupProp::blank(); 3], ..Default::default() });
        b.add_to(&mut board);
        let s = board.expect("cenário");
        assert!(s.props.len() == 4 && s.cues.iter().all(|c| matches!(c.change, Change::PropPos(3, _))));
    }

    #[test]
    fn a_leap_is_only_a_drawing_and_leaves_the_window_alone() {
        let c = chart(r#"[[1000,[["Salto","",""]]],[3000,[["Salto","",""]]]]"#);
        let with = hooks().build(&c, "x", true, &|_| true);
        let mut plain = hooks();
        plain.events.get_mut("Salto").and_then(|h| h.attack.as_mut()).expect("regra").leap = None;
        let without = plain.build(&c, "x", true, &|_| true);
        assert!(with.windows == without.windows && with.windows.len() == 2 && without.cues.is_empty(), "a esquiva é a mesma");
        let hops: Vec<_> = with.cues.iter().map(|c| if let Change::Hop(OPPONENT, y) = c.change { (c.at_ms, c.seconds, y) } else { panic!("{c:?}") }).collect();
        assert_eq!(hops, [(1240.0, 0.24, -800.0), (1480.0, 0.24, 0.0), (3240.0, 0.24, -800.0), (3480.0, 0.24, 0.0)]);
        // Sem as mecânicas, ninguém salta; um salto absurdo é só um aviso, e o golpe fica.
        assert!(hooks().build(&c, "x", false, &|_| true).cues.is_empty());
        plain.events.get_mut("Salto").and_then(|h| h.attack.as_mut()).expect("regra").leap = Some(Leap { rise: 800.0, ..Leap::default() });
        let odd = plain.build(&c, "x", true, &|_| true);
        assert!(odd.cues.is_empty() && odd.windows == with.windows && odd.warnings.iter().any(|w| w.contains("salto válido")));
    }

    #[test]
    fn the_layer_and_the_downscroll_side_come_from_the_file() {
        let c = chart(r#"[[1000,[["Lava","600",""]]]]"#);
        let of = |extra: &str| {
            let h = EventHooks::parse(&format!(r#"{{"events":{{"Lava":{{"slide":{{"image":"lava","at":[0,750]{extra}}}}}}}}}"#))?;
            Some(h.build(&c, "x", true, &|_| true).props.remove(0))
        };
        let plain = of("").expect("regra");
        assert!(!plain.over_notes && plain.mirror.is_none(), "sem dizer nada, por baixo das notas e sem inverter");
        let p = of(r#","layer":"overNotes","downscroll":{"mirror":350,"at":-440}"#).expect("regra");
        assert_eq!((p.over_notes, p.mirror), (true, Some(Mirror { from: 350.0, rest: Some(-440.0), flip_y: true })));
        assert!(of(r#","layer":"emCima""#).is_none() && of(r#","downscroll":{}"#).is_none(), "um lado que não existe não passa calado");
    }

    #[test]
    fn a_missing_piece_is_a_warning_and_nothing_else() {
        let c = chart(r#"[[1000,[["Lava","600",""]]],[1500,[["Pulo","",""]]]]"#);
        let none = hooks().build(&c, "x", true, &|_| false);
        assert!(none.props.is_empty() && none.cues.is_empty() && !none.handled.contains("Lava"));
        assert!(none.warnings.iter().any(|w| w.contains("imagem lava") && w.contains("ação=ignorado")), "{:?}", none.warnings);
        assert_eq!(none.warnings.iter().filter(|w| w.contains("som aviso")).count(), 1, "uma vez por som");
        // Sem o som, o golpe continua.
        assert!(none.windows.len() == 1 && !none.windows[0].always.iter().any(|t| matches!(t.effect, Effect::Sound(..))));
        let still = hooks().build(&c, "x", true, &|a| !matches!(a, Asset::Clip(..)));
        assert!(still.props.is_empty() && still.warnings.iter().any(|w| w.contains("animação Lava")));
    }

    #[test]
    fn broken_files_and_absurd_times_are_ignored() {
        assert_eq!(EventHooks::parse("{"), None);
        assert_eq!(EventHooks::parse(r#"{"events":{"X":{"atack":{}}}}"#), None, "um campo com erro de digitação não passa calado");
        let odd = EventHooks::parse(r#"{"events":{"X":{"attack":{"hit":{"beats":1e9}}}}}"#).expect("json");
        let b = odd.build(&chart(r#"[[1000,[["X","",""]]]]"#), "x", true, &|_| true);
        assert!(b.windows.is_empty() && b.handled.is_empty() && b.warnings.len() == 1);
        let many: Vec<String> = (0..700).map(|i| format!(r#"[{},[["Pulo","",""]]]"#, i * 10)).collect();
        assert_eq!(hooks().build(&chart(&format!("[{}]", many.join(","))), "x", true, &|_| true).windows.len(), MAX_WINDOWS);
    }
}
