//! Lógica de ritmo independente de janela e áudio: condutor (BPM/beat/step),
//! janelas de julgamento, pontuação, combo, vida e o estado das notas.
//!
//! Tudo aqui recebe o tempo da música em ms como parâmetro, então é
//! determinístico e fácil de testar.

use crate::chart::{BpmChange, Chart, Direction, Note, Side};

// ----------------------------------------------------------------------------
// Julgamento
// ----------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Judgement {
    Sick,
    Good,
    Bad,
    Shit,
}

impl Judgement {
    pub fn score(self) -> i64 {
        match self {
            Self::Sick => 350,
            Self::Good => 200,
            Self::Bad => 100,
            Self::Shit => 50,
        }
    }

    /// Peso para a precisão (estilo Psych: 1.0, 0.67, 0.34, 0.0).
    pub fn accuracy_weight(self) -> f64 {
        match self {
            Self::Sick => 1.0,
            Self::Good => 0.67,
            Self::Bad => 0.34,
            Self::Shit => 0.0,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Sick => "Sick!!",
            Self::Good => "Good!",
            Self::Bad => "Bad",
            Self::Shit => "Shit",
        }
    }
}

/// Janelas de acerto em ms (diferença absoluta). Fora de `shit` não é acerto:
/// a nota ainda pode ser tocada mais tarde, ou vira Miss quando passa.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct JudgementWindows {
    pub sick: f64,
    pub good: f64,
    pub bad: f64,
    pub shit: f64,
}

impl Default for JudgementWindows {
    /// Valores clássicos (Psych Engine / FNF): 45, 90, 135, 166 ms.
    /// 166 ms = `Conductor.safeZoneOffset` do FNF (10 frames a 60 fps).
    fn default() -> Self {
        Self { sick: 45.0, good: 90.0, bad: 135.0, shit: 166.0 }
    }
}

impl JudgementWindows {
    /// `diff_ms` = tempo da nota - tempo da música (positivo = cedo).
    pub fn judge(&self, diff_ms: f64) -> Option<Judgement> {
        let d = diff_ms.abs();
        if d <= self.sick {
            Some(Judgement::Sick)
        } else if d <= self.good {
            Some(Judgement::Good)
        } else if d <= self.bad {
            Some(Judgement::Bad)
        } else if d <= self.shit {
            Some(Judgement::Shit)
        } else {
            None
        }
    }

    pub fn max_window(&self) -> f64 {
        self.shit
    }
}

// ----------------------------------------------------------------------------
// Condutor
// ----------------------------------------------------------------------------

/// Converte tempo em beats/steps respeitando mudanças de BPM.
#[derive(Debug, Clone)]
pub struct Conductor {
    changes: Vec<BpmChange>,
}

impl Conductor {
    pub fn new(chart: &Chart) -> Self {
        Self::from_changes(chart.bpm_changes.clone())
    }

    pub fn from_changes(mut changes: Vec<BpmChange>) -> Self {
        if changes.is_empty() {
            changes.push(BpmChange { time_ms: 0.0, step: 0.0, bpm: 100.0 });
        }
        changes.sort_by(|a, b| a.time_ms.total_cmp(&b.time_ms));
        Self { changes }
    }

    fn change_at(&self, time_ms: f64) -> &BpmChange {
        self.changes.iter().rev().find(|c| time_ms >= c.time_ms).unwrap_or(&self.changes[0])
    }

    pub fn bpm_at(&self, time_ms: f64) -> f64 {
        self.change_at(time_ms).bpm
    }

    /// Duração de um beat (semínima) em ms.
    pub fn crochet_at(&self, time_ms: f64) -> f64 {
        60_000.0 / self.bpm_at(time_ms)
    }

    /// Step fracionário (4 steps por beat). Negativo durante a contagem.
    pub fn step_at(&self, time_ms: f64) -> f64 {
        let c = self.change_at(time_ms);
        c.step + (time_ms - c.time_ms) / step_crochet(c.bpm)
    }

    /// Tempo em que `step` começa: o inverso de [`step_at`](Self::step_at).
    pub fn ms_at_step(&self, step: f64) -> f64 {
        let c = self.changes.iter().rev().find(|c| step >= c.step).unwrap_or(&self.changes[0]);
        c.time_ms + (step - c.step) * step_crochet(c.bpm)
    }

    pub fn beat_at(&self, time_ms: f64) -> f64 {
        self.step_at(time_ms) / 4.0
    }
}

/// Duração de um step (semicolcheia) em ms.
fn step_crochet(bpm: f64) -> f64 {
    60_000.0 / bpm / 4.0
}

// ----------------------------------------------------------------------------
// Pontuação / vida
// ----------------------------------------------------------------------------

pub const MAX_HEALTH: f64 = 2.0;
pub const HIT_HEALTH: f64 = 0.023;
pub const MISS_HEALTH: f64 = 0.0475;
pub const MISS_SCORE: i64 = -10;

#[derive(Debug, Clone, PartialEq)]
pub struct Stats {
    pub score: i64,
    pub combo: u32,
    pub max_combo: u32,
    pub misses: u32,
    pub sicks: u32,
    pub goods: u32,
    pub bads: u32,
    pub shits: u32,
    /// 0.0 ..= 2.0 (1.0 = meio da barra), igual ao FNF.
    pub health: f64,
    accuracy_sum: f64,
    pub handicap: Handicap,
}

impl Default for Stats {
    fn default() -> Self {
        Self {
            score: 0,
            combo: 0,
            max_combo: 0,
            misses: 0,
            sicks: 0,
            goods: 0,
            bads: 0,
            shits: 0,
            health: 1.0,
            accuracy_sum: 0.0,
            handicap: Handicap::default(),
        }
    }
}

impl Stats {
    pub fn register_hit(&mut self, j: Judgement) {
        self.score += j.score();
        self.combo += 1;
        self.max_combo = self.max_combo.max(self.combo);
        self.accuracy_sum += j.accuracy_weight();
        match j {
            Judgement::Sick => self.sicks += 1,
            Judgement::Good => self.goods += 1,
            Judgement::Bad => self.bads += 1,
            Judgement::Shit => self.shits += 1,
        }
        // FNF original: Shit/Bad tiram vida em vez de dar.
        let delta = match j {
            Judgement::Sick | Judgement::Good => HIT_HEALTH,
            Judgement::Bad => -0.03,
            Judgement::Shit => -0.06,
        };
        self.add_health(delta * self.handicap.stakes[usize::from(delta < 0.0)]);
    }

    pub fn register_miss(&mut self) {
        self.score += MISS_SCORE;
        self.combo = 0;
        self.misses += 1;
        self.add_health(if self.handicap.sudden_death { -MAX_HEALTH } else { -MISS_HEALTH * self.handicap.stakes[1] });
    }

    /// Sustain sendo segurado: pequeno ganho por frame, como o FNF.
    pub fn register_hold(&mut self, dt_ms: f64) {
        self.add_health(HIT_HEALTH * dt_ms / 100.0 * self.handicap.stakes[0]);
    }

    /// Soma na vida, com os multiplicadores do jogador. Vale também para o que as mecânicas e os scripts fazem com ela.
    pub fn add_health(&mut self, delta: f64) {
        if !delta.is_finite() {
            return;
        }
        let times = if delta < 0.0 { self.handicap.loss } else { self.handicap.gain };
        // A morte súbita não depende de quanto cada erro custa.
        let times = if self.handicap.sudden_death && delta <= -MAX_HEALTH { 1.0 } else { times };
        self.health = (self.health + delta * times).clamp(self.floor(), MAX_HEALTH);
    }

    /// O que zera a vida de uma vez.
    pub fn kill(&mut self) {
        self.health = self.floor();
    }

    fn floor(&self) -> f64 {
        if self.handicap.no_fail { NO_FAIL_HEALTH } else { 0.0 }
    }

    pub fn total_judged(&self) -> u32 {
        self.sicks + self.goods + self.bads + self.shits + self.misses
    }

    /// Precisão em % (100 se nada foi julgado ainda).
    pub fn accuracy(&self) -> f64 {
        let n = self.total_judged();
        if n == 0 { 100.0 } else { self.accuracy_sum / n as f64 * 100.0 }
    }

    /// A precisão pela conta da Codename Engine, 0 a 1. `None` = nada foi julgado ainda.
    pub fn codename_accuracy(&self) -> Option<f64> {
        let worth = f64::from(self.sicks) + 0.75 * f64::from(self.goods) + 0.45 * f64::from(self.bads) + 0.25 * f64::from(self.shits);
        Some(worth / f64::from(self.total_judged())).filter(|a| a.is_finite())
    }

    pub fn is_dead(&self) -> bool {
        self.health <= 0.0
    }
}

// ----------------------------------------------------------------------------
// Estado das notas / gameplay
// ----------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteState {
    Pending,
    /// Armadilha que o jogador deixou passar: segue o caminho dela, sem custo.
    Passed,
    /// Acertada; se for sustain, está sendo segurada.
    Holding,
    Done,
    Missed,
}

/// O que um tipo de nota tem de diferente ([`crate::note_kinds`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NoteTraits {
    /// Armadilha: não deve ser tocada, e o oponente não a toca.
    pub avoid: bool,
    /// Tocar a armadilha conta como erro.
    pub touch_misses: bool,
    /// Um brinde: tocar vale como sempre, deixar passar não custa nada.
    pub optional: bool,
}

#[derive(Debug, Clone)]
pub struct LiveNote {
    pub note: Note,
    pub state: NoteState,
    pub traits: NoteTraits,
}

/// Regras que o jogador mudou ([`crate::modifiers::ModifierSet`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Handicap {
    pub gain: f64,
    pub loss: f64,
    pub no_fail: bool,
    pub sudden_death: bool,
    /// Quanto cada acerto dá e cada erro tira nesta música, por ordem de um script (`healthGain`, `healthLoss`). Só vale para as notas.
    pub stakes: [f64; 2],
}

impl Default for Handicap {
    fn default() -> Self {
        Self { gain: 1.0, loss: 1.0, no_fail: false, sudden_death: false, stakes: [1.0; 2] }
    }
}

/// Vida que sobra quando a partida não pode ser perdida.
const NO_FAIL_HEALTH: f64 = 0.02;

/// Algo que aconteceu no frame, para áudio, render e (futuro) personagens.
#[derive(Debug, Clone, PartialEq)]
pub enum GameEvent {
    PlayerHit { direction: Direction, judgement: Judgement, diff_ms: f64 },
    PlayerMiss { direction: Direction },
    /// Sustain solto cedo demais.
    SustainDropped { direction: Direction },
    /// Tecla apertada sem nota (só sem ghost tapping).
    GhostMiss { direction: Direction },
    OpponentHit { direction: Direction },
    /// O jogador tocou uma nota que devia deixar passar. Não pontua.
    TrapHit { direction: Direction, diff_ms: f64 },
}

/// Estado do teclado num frame, por direção.
#[derive(Debug, Clone, Copy, Default)]
pub struct LaneInput {
    pub held: [bool; 4],
    pub pressed: [bool; 4],
}

#[derive(Debug, Clone)]
pub struct Gameplay {
    pub notes: Vec<LiveNote>,
    pub windows: JudgementWindows,
    pub stats: Stats,
    /// `true` = apertar sem nota não conta como miss (Psych). `false` = FNF original.
    pub ghost_tapping: bool,
    /// Tolerância para soltar o fim de um sustain sem penalidade.
    pub sustain_release_grace_ms: f64,
    last_time_ms: Option<f64>,
    /// Quem toca sozinho: as notas do oponente e as do jogador. Um script do mod pode trocar no meio da música.
    auto: [bool; 2],
    /// De que lado é a nota de cada evento da última volta de [`update_into`](Self::update_into).
    sides: Vec<Side>,
}

/// A CPU toca o lado do oponente; o jogador, o dele.
pub const USUAL_HANDS: [bool; 2] = [true, false];

impl Gameplay {
    fn is_auto(auto: [bool; 2], side: Side) -> bool {
        auto[usize::from(side == Side::Player)]
    }

    pub fn auto(&self) -> [bool; 2] {
        self.auto
    }

    /// Muda quem toca cada lado. Um sustain segurado acaba ali: quem o pega depois não paga por ele.
    pub fn take_sides(&mut self, auto: [bool; 2]) {
        let old = std::mem::replace(&mut self.auto, auto);
        if old != auto {
            for n in self.notes.iter_mut().filter(|n| n.state == NoteState::Holding && Self::is_auto(old, n.note.side) != Self::is_auto(auto, n.note.side)) {
                n.state = NoteState::Done;
            }
        }
    }

    /// O lado da nota do evento `i` da última volta.
    pub fn side_of(&self, i: usize) -> Option<Side> {
        self.sides.get(i).copied()
    }

    pub fn new(chart: &Chart) -> Self {
        Self {
            notes: chart
                .notes
                .iter()
                .cloned()
                .map(|note| LiveNote { note, state: NoteState::Pending, traits: NoteTraits::default() })
                .collect(),
            windows: JudgementWindows::default(),
            stats: Stats::default(),
            ghost_tapping: true,
            sustain_release_grace_ms: 100.0,
            last_time_ms: None,
            auto: USUAL_HANDS,
            sides: Vec::with_capacity(16),
        }
    }

    /// Avança a lógica até `time_ms` (tempo real do áudio) com o input do frame.
    pub fn update(&mut self, time_ms: f64, input: &LaneInput) -> Vec<GameEvent> {
        let mut events = Vec::new();
        self.update_into(time_ms, input, &mut events);
        events
    }

    /// Como [`update`](Self::update), escrevendo os eventos em `events` (limpo antes): com o buffer
    /// reaproveitado entre frames, não aloca depois que ele cresceu.
    pub fn update_into(&mut self, time_ms: f64, input: &LaneInput, events: &mut Vec<GameEvent>) {
        events.clear();
        self.sides.clear();
        let (auto, sides) = (self.auto, &mut self.sides);
        // Sem nota (tecla à toa), o erro é do lado de quem joga.
        let own = if auto == [false, true] { Side::Opponent } else { Side::Player };
        let dt = self.last_time_ms.map_or(0.0, |t| (time_ms - t).max(0.0));
        self.last_time_ms = Some(time_ms);
        let max_window = self.windows.max_window();

        // 1. CPU: acerta sozinha no tempo exato.
        for live in self.notes.iter_mut().filter(|n| Self::is_auto(auto, n.note.side)) {
            match live.state {
                NoteState::Pending if time_ms >= live.note.time_ms && live.traits.avoid => live.state = NoteState::Done,
                NoteState::Pending if time_ms >= live.note.time_ms => {
                    live.state =
                        if live.note.is_sustain() { NoteState::Holding } else { NoteState::Done };
                    events.push(GameEvent::OpponentHit { direction: live.note.direction });
                    sides.push(live.note.side);
                }
                NoteState::Holding if time_ms >= live.note.end_ms() => live.state = NoteState::Done,
                _ => {}
            }
        }

        // 2. Jogador: novas teclas apertadas.
        for dir in Direction::ALL {
            if !input.pressed[dir.index()] {
                continue;
            }
            let candidate = self
                .notes
                .iter_mut()
                .filter(|n| {
                    !Self::is_auto(auto, n.note.side)
                        && n.note.direction == dir
                        && n.state == NoteState::Pending
                        && (n.note.time_ms - time_ms).abs() <= max_window
                })
                // Com uma nota comum ao alcance, o toque é dela.
                .min_by(|a, b| a.traits.avoid.cmp(&b.traits.avoid).then(a.note.time_ms.total_cmp(&b.note.time_ms)));

            match candidate {
                Some(live) if live.traits.avoid => {
                    live.state = NoteState::Done;
                    if live.traits.touch_misses {
                        let health = self.stats.health;
                        self.stats.register_miss();
                        // Quanto ela custa é a regra dela que diz.
                        if !self.stats.handicap.sudden_death {
                            self.stats.health = health;
                        }
                    }
                    events.push(GameEvent::TrapHit { direction: dir, diff_ms: live.note.time_ms - time_ms });
                    sides.push(live.note.side);
                }
                Some(live) => {
                    let diff = live.note.time_ms - time_ms;
                    // `judge` nunca falha aqui porque filtramos por max_window.
                    let judgement = self.windows.judge(diff).unwrap_or(Judgement::Shit);
                    self.stats.register_hit(judgement);
                    live.state =
                        if live.note.is_sustain() { NoteState::Holding } else { NoteState::Done };
                    events.push(GameEvent::PlayerHit { direction: dir, judgement, diff_ms: diff });
                    sides.push(live.note.side);
                }
                None if !self.ghost_tapping => {
                    self.stats.register_miss();
                    events.push(GameEvent::GhostMiss { direction: dir });
                    sides.push(own);
                }
                None => {}
            }
        }

        // 3. Jogador: sustains segurados/soltos e notas que passaram.
        let grace = self.sustain_release_grace_ms;
        for live in self.notes.iter_mut().filter(|n| !Self::is_auto(auto, n.note.side)) {
            let dir = live.note.direction;
            match live.state {
                NoteState::Holding => {
                    if time_ms >= live.note.end_ms() {
                        live.state = NoteState::Done;
                    } else if input.held[dir.index()] {
                        self.stats.register_hold(dt);
                    } else if live.note.end_ms() - time_ms > grace {
                        live.state = NoteState::Missed;
                        self.stats.register_miss();
                        events.push(GameEvent::SustainDropped { direction: dir });
                        sides.push(live.note.side);
                    } else {
                        live.state = NoteState::Done;
                    }
                }
                NoteState::Pending if time_ms - live.note.time_ms > max_window && (live.traits.avoid || live.traits.optional) => live.state = NoteState::Passed,
                NoteState::Pending if time_ms - live.note.time_ms > max_window => {
                    live.state = NoteState::Missed;
                    self.stats.register_miss();
                    events.push(GameEvent::PlayerMiss { direction: dir });
                    sides.push(live.note.side);
                }
                _ => {}
            }
        }
    }

    pub fn is_finished(&self) -> bool {
        self.notes.iter().all(|n| matches!(n.state, NoteState::Done | NoteState::Missed | NoteState::Passed))
    }
}

impl GameEvent {
    /// Eventos que mutam `Voices.ogg` no FNF original.
    pub fn mutes_voices(&self) -> bool {
        matches!(
            self,
            Self::PlayerMiss { .. } | Self::SustainDropped { .. } | Self::GhostMiss { .. } | Self::TrapHit { .. }
        )
    }

    /// Eventos que devolvem o volume de `Voices.ogg`.
    pub fn unmutes_voices(&self) -> bool {
        matches!(self, Self::PlayerHit { .. } | Self::OpponentHit { .. })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w() -> JudgementWindows {
        JudgementWindows::default()
    }

    #[test]
    fn judgement_window_boundaries() {
        let w = w();
        assert_eq!(w.judge(0.0), Some(Judgement::Sick));
        assert_eq!(w.judge(45.0), Some(Judgement::Sick));
        assert_eq!(w.judge(45.1), Some(Judgement::Good));
        assert_eq!(w.judge(90.0), Some(Judgement::Good));
        assert_eq!(w.judge(90.1), Some(Judgement::Bad));
        assert_eq!(w.judge(135.0), Some(Judgement::Bad));
        assert_eq!(w.judge(135.1), Some(Judgement::Shit));
        assert_eq!(w.judge(166.0), Some(Judgement::Shit));
        assert_eq!(w.judge(166.1), None);
    }

    #[test]
    fn judgement_is_symmetric_early_and_late() {
        let w = w();
        for d in [10.0, 60.0, 100.0, 150.0, 200.0] {
            assert_eq!(w.judge(d), w.judge(-d), "diff {d}");
        }
    }

    #[test]
    fn custom_windows_are_respected() {
        let w = JudgementWindows { sick: 20.0, good: 40.0, bad: 60.0, shit: 80.0 };
        assert_eq!(w.judge(30.0), Some(Judgement::Good));
        assert_eq!(w.judge(81.0), None);
    }

    #[test]
    fn stats_score_combo_and_health() {
        let mut s = Stats::default();
        s.register_hit(Judgement::Sick);
        s.register_hit(Judgement::Good);
        assert_eq!(s.score, 550);
        assert_eq!(s.combo, 2);
        assert!((s.health - (1.0 + 2.0 * HIT_HEALTH)).abs() < 1e-9);
        s.register_miss();
        assert_eq!(s.combo, 0);
        assert_eq!(s.max_combo, 2);
        assert_eq!(s.misses, 1);
        assert_eq!(s.score, 540);
        for _ in 0..100 {
            s.register_miss();
        }
        assert_eq!(s.health, 0.0);
        assert!(s.is_dead());
    }

    #[test]
    fn accuracy_calculation() {
        let mut s = Stats::default();
        assert_eq!(s.accuracy(), 100.0);
        s.register_hit(Judgement::Sick);
        s.register_miss();
        assert!((s.accuracy() - 50.0).abs() < 1e-9);
    }

    #[test]
    fn conductor_handles_bpm_changes() {
        let c = Conductor::from_changes(vec![
            BpmChange { time_ms: 0.0, step: 0.0, bpm: 100.0 },
            BpmChange { time_ms: 2400.0, step: 16.0, bpm: 150.0 },
        ]);
        assert_eq!(c.crochet_at(0.0), 600.0);
        assert_eq!(c.beat_at(1200.0), 2.0);
        assert_eq!(c.step_at(2400.0), 16.0);
        assert_eq!(c.crochet_at(2400.0), 400.0);
        assert_eq!(c.beat_at(2800.0), 5.0);
    }

    fn chart() -> Chart {
        Chart::from_json_str(
            r#"{"song":{"song":"t","bpm":100,"speed":1,"notes":[
            {"mustHitSection":true,"sectionNotes":[[1000,0,0],[2000,1,500],[3000,2,0],[1000,4,0]]}]}}"#,
        )
        .unwrap()
    }

    fn press(dir: usize) -> LaneInput {
        let mut i = LaneInput::default();
        i.pressed[dir] = true;
        i.held[dir] = true;
        i
    }

    #[test]
    fn gameplay_hit_hold_and_miss() {
        let mut g = Gameplay::new(&chart());
        let none = LaneInput::default();

        // Oponente acerta sozinho; jogador acerta 30 ms atrasado.
        let ev = g.update(1030.0, &press(0));
        assert!(ev.contains(&GameEvent::OpponentHit { direction: Direction::Left }));
        assert!(ev.iter().any(|e| matches!(
            e,
            GameEvent::PlayerHit { judgement: Judgement::Sick, .. }
        )));

        // Sustain: acerta e segura até o fim.
        g.update(2000.0, &press(1));
        let mut held = LaneInput::default();
        held.held[1] = true;
        g.update(2300.0, &held);
        g.update(2510.0, &held);
        assert_eq!(g.stats.misses, 0);

        // Nota em 3000 passa sem input -> Miss que muta a voz.
        let ev = g.update(3200.0, &none);
        assert_eq!(ev, vec![GameEvent::PlayerMiss { direction: Direction::Up }]);
        assert!(ev[0].mutes_voices());
        assert_eq!(g.stats.misses, 1);
        assert!(g.is_finished());
    }

    #[test]
    fn dropping_sustain_early_is_a_miss() {
        let mut g = Gameplay::new(&chart());
        g.update(2000.0, &press(1));
        let ev = g.update(2100.0, &LaneInput::default());
        assert_eq!(ev, vec![GameEvent::SustainDropped { direction: Direction::Down }]);
    }

    #[test]
    fn ghost_tapping_toggle() {
        let mut g = Gameplay::new(&chart());
        assert!(g.update(0.0, &press(3)).is_empty());
        g.ghost_tapping = false;
        let ev = g.update(10.0, &press(3));
        assert_eq!(ev, vec![GameEvent::GhostMiss { direction: Direction::Right }]);
    }

    #[test]
    fn press_too_early_does_not_consume_note() {
        let mut g = Gameplay::new(&chart());
        assert!(g.update(800.0, &press(0)).is_empty()); // 200 ms cedo: fora da janela
        let ev = g.update(990.0, &press(0));
        assert!(matches!(ev[..], [GameEvent::PlayerHit { judgement: Judgement::Sick, .. }]));
    }

    #[test]
    fn a_script_can_hand_each_side_to_someone_else() {
        let mut g = Gameplay::new(&chart());
        g.take_sides([false, true]);
        // A mesma tecla agora é a nota do oponente; a do jogador toca sozinha, e não pontua.
        let ev = g.update(1000.0, &press(0));
        let sides: Vec<_> = ev.iter().enumerate().map(|(i, e)| (g.side_of(i), matches!(e, GameEvent::PlayerHit { .. }))).collect();
        assert_eq!(sides.len(), 2);
        assert!(sides.contains(&(Some(Side::Opponent), true)) && sides.contains(&(Some(Side::Player), false)));
        assert_eq!((g.stats.sicks, g.stats.misses), (1, 0));
        // Um sustain no meio da troca acaba ali, sem erro.
        g.take_sides(USUAL_HANDS);
        g.update(2000.0, &press(1));
        g.take_sides([false, true]);
        g.update(2300.0, &LaneInput::default());
        assert_eq!(g.stats.misses, 0);
    }
}
