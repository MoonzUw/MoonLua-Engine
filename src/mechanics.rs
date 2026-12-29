//! Esquiva e ataque durante a música: as regras vêm de [`Moves`], lidas do script do mod; aqui fica o que o jogador fez.
//!
//! - **Esquiva**: cada [`Window`] abre e fecha no tempo da música. Um aperto dentro dela basta, e só o primeiro conta. Ao fechar
//!   sai o resultado de quem apertou ou o de quem não apertou.
//! - **Ataque**: vale nos trechos em que o script o aceita e depois espera o tempo dele.
//!
//! Tudo é medido em ms da música: pausar para tudo, e o resultado não depende do tamanho dos quadros. Sem [`Moves`] nada
//! acontece e nada aparece.

use crate::gfx::{Align, FontId, RenderList};
use crate::render::{Layout, VIRTUAL_H, VIRTUAL_W};
use crate::stage_setup::{Moves, Timed, Window};
use serde::{Deserialize, Deserializer, Serialize};

// ------------------------------------------------------------------------------------------------ teclas

/// Teclas que podem ser escolhidas para a esquiva e o ataque: as que o jogo não usa durante a música.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ActionKey {
    Space,
    LeftShift,
    RightShift,
    LeftControl,
    RightControl,
    Q,
    E,
    F,
    Z,
    X,
    C,
    V,
    J,
    K,
    L,
}

impl ActionKey {
    pub const ALL: [Self; 15] = [
        Self::Space,
        Self::LeftShift,
        Self::RightShift,
        Self::LeftControl,
        Self::RightControl,
        Self::Q,
        Self::E,
        Self::F,
        Self::Z,
        Self::X,
        Self::C,
        Self::V,
        Self::J,
        Self::K,
        Self::L,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Space => "ESPACO",
            Self::LeftShift => "SHIFT ESQ",
            Self::RightShift => "SHIFT DIR",
            Self::LeftControl => "CTRL ESQ",
            Self::RightControl => "CTRL DIR",
            Self::Q => "Q",
            Self::E => "E",
            Self::F => "F",
            Self::Z => "Z",
            Self::X => "X",
            Self::C => "C",
            Self::V => "V",
            Self::J => "J",
            Self::K => "K",
            Self::L => "L",
        }
    }

    /// A tecla seguinte (ou anterior) da lista que não seja `taken`.
    pub fn next(self, delta: i32, taken: Self) -> Self {
        let n = Self::ALL.len() as i32;
        let mut i = self as i32;
        loop {
            i = (i + delta.signum()).rem_euclid(n);
            let k = Self::ALL[i as usize];
            if k != taken || delta == 0 {
                return k;
            }
        }
    }

    pub fn macroquad(self) -> macroquad::prelude::KeyCode {
        use macroquad::prelude::KeyCode as K;
        match self {
            Self::Space => K::Space,
            Self::LeftShift => K::LeftShift,
            Self::RightShift => K::RightShift,
            Self::LeftControl => K::LeftControl,
            Self::RightControl => K::RightControl,
            Self::Q => K::Q,
            Self::E => K::E,
            Self::F => K::F,
            Self::Z => K::Z,
            Self::X => K::X,
            Self::C => K::C,
            Self::V => K::V,
            Self::J => K::J,
            Self::K => K::K,
            Self::L => K::L,
        }
    }

    /// Aceita só nomes conhecidos: outro valor no arquivo fica com `or`, sem perder as outras opções.
    fn lenient<'de, D: Deserializer<'de>>(d: D, or: Self) -> Result<Self, D::Error> {
        let v = serde_json::Value::deserialize(d)?;
        Ok(serde_json::from_value(v).unwrap_or(or))
    }

    pub fn dodge<'de, D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Self::lenient(d, Self::Space)
    }

    pub fn attack<'de, D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Self::lenient(d, Self::LeftShift)
    }
}

/// Teclas de [`ActionKey`] apertadas num quadro, um bit por tecla.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Taps(u32);

impl Taps {
    pub const NONE: Self = Self(0);

    pub fn add(&mut self, k: ActionKey) {
        self.0 |= 1 << k as u32;
    }

    pub fn has(self, k: ActionKey) -> bool {
        self.0 & (1 << k as u32) != 0
    }
}

// ------------------------------------------------------------------------------------------------ a partida

/// Como a última janela acabou.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Safe,
    Hurt,
}

/// O que o jogador já fez nesta partida.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Mechanics {
    /// Janela atual ou próxima.
    next: usize,
    /// Primeira janela cujos avisos ainda não foram marcados.
    warned: usize,
    opened: bool,
    pressed: bool,
    /// Último resultado e quando ele saiu.
    outcome: Option<(Outcome, f64)>,
    /// A música mudou de rumo: o ataque não vale mais.
    pub disarmed: bool,
    /// Ataques usados nesta partida.
    pub strikes: u32,
    /// Ataques que saíram, e quantos foram esquivados.
    pub fired: u32,
    pub dodged: u32,
    /// O ataque volta a valer aqui.
    ready_at: Option<f64>,
    /// Efeitos marcados, em tempo da música.
    queue: Vec<Timed>,
}

/// Quanto tempo o resultado fica na tela.
const OUTCOME_MS: f64 = 700.0;

impl Mechanics {
    /// Volta ao começo da música: nada marcado, nada esperando.
    pub fn reset(&mut self) {
        self.queue.clear();
        *self = Self { queue: std::mem::take(&mut self.queue), ..Self::default() };
    }

    /// Avança até `now` (ms da música) e põe em `out`, em ordem, os efeitos que acontecem neste quadro.
    pub fn step(&mut self, moves: &Moves, now: f64, dodge: bool, attack: bool, out: &mut Vec<Timed>) {
        let from = |list: &[Timed], at: f64| list.iter().map(|t| Timed { ms: t.ms + at, effect: t.effect.clone() }).collect::<Vec<_>>();
        // Os avisos podem vir bem antes de a janela abrir, até com a anterior ainda aberta.
        while let Some(w) = moves.windows.get(self.warned).filter(|w| w.open_ms - w.lead_ms <= now) {
            self.warned += 1;
            self.queue.extend(w.always.iter().cloned());
        }
        let mut dodge = dodge;
        while let Some(w) = moves.windows.get(self.next).filter(|w| w.open_ms <= now) {
            if !self.opened {
                self.opened = true;
                self.fired += 1;
            }
            // Só o primeiro aperto conta, e só com a janela aberta.
            if std::mem::take(&mut dodge) && now < w.close_ms && !self.pressed {
                self.pressed = true;
                self.queue.extend(from(&w.press, now));
            }
            if now < w.close_ms {
                break;
            }
            self.queue.extend(if self.pressed { &w.safe } else { &w.fail }.iter().cloned());
            // Numa armadilha, quem apertou é quem se machucou.
            let good = self.pressed == w.wants_press();
            self.dodged += u32::from(good && self.pressed);
            self.outcome = Some((if good { Outcome::Safe } else { Outcome::Hurt }, now));
            (self.next, self.opened, self.pressed) = (self.next + 1, false, false);
        }
        if let Some(s) = moves.strike.as_ref().filter(|_| attack && self.can_attack(moves, now)) {
            self.strikes += 1;
            self.ready_at = Some(now + s.cooldown_ms);
            self.queue.extend(from(&s.effects, now));
        }
        if !self.queue.is_empty() {
            let at = out.len();
            self.queue.retain(|t| {
                if t.ms <= now {
                    out.push(t.clone());
                }
                t.ms > now
            });
            out[at..].sort_by(|a, b| a.ms.total_cmp(&b.ms));
        }
    }

    /// Janela aberta agora, se o jogador ainda não apertou.
    pub fn open_window<'a>(&self, moves: &'a Moves, now: f64) -> Option<&'a Window> {
        moves.windows.get(self.next).filter(|w| w.open_ms <= now && now < w.close_ms && !self.pressed)
    }

    pub fn can_attack(&self, moves: &Moves, now: f64) -> bool {
        self.attack_allowed(moves, now) && self.ready_at.is_none_or(|t| now >= t)
    }

    /// O script aceita o ataque neste trecho da música (ele pode ainda estar esperando)?
    fn attack_allowed(&self, moves: &Moves, now: f64) -> bool {
        !self.disarmed && moves.strike.as_ref().is_some_and(|s| s.open.iter().any(|o| o[0] <= now && now < o[1]))
    }

    /// Quanto falta para atacar de novo, de 1 (acabou de usar) a 0 (pronto).
    pub fn cooldown(&self, moves: &Moves, now: f64) -> f32 {
        let (Some(t), Some(s)) = (self.ready_at, &moves.strike) else { return 0.0 };
        if s.cooldown_ms > 0.0 { ((t - now) / s.cooldown_ms).clamp(0.0, 1.0) as f32 } else { 0.0 }
    }

    pub fn outcome(&self, now: f64) -> Option<Outcome> {
        self.outcome.filter(|o| (0.0..OUTCOME_MS).contains(&(now - o.1))).map(|o| o.0)
    }

    /// A esquiva está perto o bastante para mostrar a tecla dela?
    fn dodge_near(&self, moves: &Moves, now: f64) -> bool {
        moves.windows.get(self.next).is_some_and(|w| now >= w.open_ms - HEADS_UP_MS && now < w.close_ms)
    }

    /// As teclas que valem agora, o aviso com a janela aberta e o resultado dela, na coluna `slot`. Longe de uma janela a tecla da
    /// esquiva não aparece. Não aloca.
    pub fn render(&self, out: &mut RenderList, moves: &Moves, now: f64, keys: [ActionKey; 2], calm: bool, slot: Slot) {
        let window = self.open_window(moves, now);
        if self.attack_allowed(moves, now) {
            slot.badge(out, 0, "ATAQUE", keys[1], GOLD, self.cooldown(moves, now));
        }
        if self.dodge_near(moves, now) {
            slot.badge(out, 1, "ESQUIVA", keys[0], if window.is_some() { GREEN } else { BLUE }, 0.0);
        }
        if let Some(w) = window {
            let left = ((w.close_ms - now) / (w.close_ms - w.open_ms)).clamp(0.0, 1.0) as f32;
            let (text, color) = if w.wants_press() { ("ESQUIVE!", RED) } else { ("NAO APERTE!", BLUE) };
            slot.warn(out, text, color, left, calm || (now / 90.0) as i64 % 2 == 0);
        } else if let Some(o) = self.outcome(now) {
            let (text, color) = if o == Outcome::Safe { ("ESQUIVOU!", GREEN) } else { ("ACERTOU!", RED) };
            slot.say(out, text, color);
        }
    }
}

/// Quanto antes de uma janela a tecla aparece.
const HEADS_UP_MS: f64 = 2000.0;

pub const WHITE: u32 = 0xFFFF_FFFF;
pub const GREEN: u32 = 0x6BFF_8CFF;
pub const RED: u32 = 0xFF5A_5AFF;
pub const BLUE: u32 = 0x5AB4_FFFF;
pub const GOLD: u32 = 0xFFD2_4AFF;

/// Coluna livre do HUD para os avisos: nunca passa por cima de uma pista de notas nem da barra de vida.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Slot {
    x: f32,
    top: f32,
}

/// Largura dela.
const SLOT_W: f32 = 168.0;

impl Slot {
    pub fn of(layout: Layout) -> Self {
        // Entre as duas pistas; com as notas no meio, no canto que elas deixam livre.
        let x = if layout.middlescroll { 24.0 } else { (VIRTUAL_W - SLOT_W) / 2.0 };
        Self { x, top: if layout.downscroll { VIRTUAL_H * 0.6 } else { 40.0 } }
    }

    fn label(out: &mut RenderList, text: &str, x: f32, y: f32, size: f32, color: u32, align: Align) {
        let text = crate::i18n::t(text);
        out.text(FontId::Ui, text, x + 2.0, y + 2.0, size, 0x0000_00C0, align);
        out.text(FontId::Ui, text, x, y, size, color, align);
    }

    /// Tecla na linha `row` (0 ou 1). `wait`: quanto falta para ela voltar a valer, de 1 a 0.
    pub fn badge(self, out: &mut RenderList, row: usize, name: &str, key: ActionKey, color: u32, wait: f32) {
        let (x, y) = (self.x, self.top + row as f32 * 56.0);
        out.rect(x, y, SLOT_W, 50.0, 0x0000_0099);
        out.rect(x, y, 5.0, 50.0, color);
        // O que falta esperar escurece o quadro da esquerda para a direita.
        if wait > 0.0 {
            out.rect(x + 5.0, y, (SLOT_W - 5.0) * wait, 50.0, 0xFFFF_FF30);
        }
        let text = if wait > 0.0 { 0xFFFF_FF80 } else { WHITE };
        Self::label(out, name, x + 14.0, y + 21.0, 22.0, text, Align::Left);
        Self::label(out, key.label(), x + 14.0, y + 42.0, 18.0, if wait > 0.0 { text } else { color }, Align::Left);
    }

    /// Aviso com o tempo que resta, de 1 a 0.
    pub fn warn(self, out: &mut RenderList, text: &str, color: u32, left: f32, lit: bool) {
        self.say(out, text, if lit { color } else { WHITE });
        let y = self.top + 154.0;
        out.rect(self.x, y, SLOT_W, 14.0, 0x0000_00B0);
        out.rect(self.x + 2.0, y + 2.0, (SLOT_W - 4.0) * left, 10.0, color);
    }

    pub fn say(self, out: &mut RenderList, text: &str, color: u32) {
        Self::label(out, text, self.x + SLOT_W / 2.0, self.top + 144.0, 32.0, color, Align::Center);
    }

    /// A caixa inteira: `[x, y, largura, altura]`.
    pub fn area(self) -> [f32; 4] {
        [self.x, self.top, SLOT_W, 168.0]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stage_setup::{Effect, Strike};

    fn health(ms: f64, h: f32) -> Timed {
        Timed { ms, effect: Effect::Health(h) }
    }

    /// Janela de 1000 a 1500 que tira 1 de vida, uma armadilha de 3000 a 3400 e um ataque com 2 s de espera.
    fn moves() -> Moves {
        let sound = |ms: f64, n: &str| Timed { ms, effect: Effect::Sound(n.into(), 1.0) };
        Moves {
            windows: vec![
                Window {
                    open_ms: 1000.0,
                    close_ms: 1500.0,
                    lead_ms: 0.0,
                    always: vec![sound(1000.0, "aviso"), sound(1500.0, "golpe")],
                    press: vec![sound(0.0, "tecla")],
                    safe: vec![sound(1580.0, "chao")],
                    fail: vec![health(1500.0, -1.0)],
                },
                Window { open_ms: 3000.0, close_ms: 3400.0, press: vec![health(0.0, -1.0)], ..Default::default() },
            ],
            strike: Some(Strike { open: vec![[500.0, 9000.0]], cooldown_ms: 2000.0, effects: vec![health(375.0, 0.2)] }),
        }
    }

    /// Toca de `from` a `to` em quadros de `dt` com os apertos dados: `(ms, efeito)`.
    fn play(m: &mut Mechanics, [from, to]: [f64; 2], dt: f64, dodge: &[f64], attack: &[f64]) -> Vec<Timed> {
        let (all, mut out, mut t) = (moves(), Vec::new(), from);
        while t < to {
            let hit = |l: &[f64]| l.iter().any(|p| *p > t - dt && *p <= t);
            m.step(&all, t, hit(dodge), hit(attack), &mut out);
            t += dt;
        }
        out
    }

    fn life(list: &[Timed]) -> f32 {
        list.iter().map(|t| if let Effect::Health(h) = t.effect { h } else { 0.0 }).sum()
    }

    #[test]
    fn a_window_punishes_only_whoever_misses_it() {
        for dt in [1000.0 / 240.0, 1000.0 / 60.0, 1000.0 / 20.0] {
            let dodged = |at: &[f64]| life(&play(&mut Mechanics::default(), [0.0, 2500.0], dt, at, &[]));
            assert_eq!(dodged(&[]), -1.0);
            assert_eq!(dodged(&[1250.0]), 0.0);
            // Cedo ou tarde demais não vale; apertar várias vezes vale uma.
            assert_eq!((dodged(&[900.0]), dodged(&[1700.0]), dodged(&[900.0, 1100.0, 1200.0])), (-1.0, -1.0, 0.0));
        }
        let names = |l: &[Timed]| l.iter().filter_map(|t| if let Effect::Sound(n, _) = &t.effect { Some(n.clone()) } else { None }).collect::<Vec<_>>();
        assert_eq!(names(&play(&mut Mechanics::default(), [0.0, 2500.0], 16.0, &[1200.0, 1300.0], &[])), ["aviso", "tecla", "golpe", "chao"]);
        assert_eq!(names(&play(&mut Mechanics::default(), [0.0, 2500.0], 16.0, &[], &[])), ["aviso", "golpe"]);
    }

    #[test]
    fn a_trap_punishes_whoever_presses() {
        let run = |at: &[f64]| life(&play(&mut Mechanics::default(), [2000.0, 4000.0], 16.0, at, &[]));
        // Um quadro que pula a primeira janela inteira ainda a cobra, uma vez.
        assert_eq!((run(&[]), run(&[3200.0])), (-1.0, -2.0));
        assert!(moves().windows[0].wants_press() && !moves().windows[1].wants_press());
    }

    #[test]
    fn the_attack_waits_and_only_works_where_the_script_allows() {
        let used = |at: &[f64]| (life(&play(&mut Mechanics::default(), [4000.0, 12_000.0], 16.0, &[], at)) + 1.0) / 0.2;
        let near = |a: f32, b: f32| assert!((a - b).abs() < 1e-3, "{a} {b}");
        near(used(&[]), 0.0);
        near(used(&[5000.0, 5500.0, 6900.0]), 1.0);
        near(used(&[5000.0, 7100.0]), 2.0);
        near(used(&[9500.0]), 0.0);
        let mut m = Mechanics::default();
        play(&mut m, [4000.0, 5016.0], 16.0, &[], &[5000.0]);
        assert!(!m.can_attack(&moves(), 5100.0) && m.can_attack(&moves(), 7100.0));
        assert!((m.cooldown(&moves(), 6000.0) - 0.5).abs() < 0.01);
    }

    #[test]
    fn restarting_forgets_everything_and_no_moves_do_nothing() {
        let mut m = Mechanics::default();
        play(&mut m, [0.0, 1400.0], 16.0, &[1100.0], &[1200.0]);
        assert_ne!(m, Mechanics::default());
        m.reset();
        assert_eq!(m, Mechanics::default(), "nem o ataque marcado nem a espera passam para a outra partida");
        assert_eq!(life(&play(&mut m, [0.0, 2500.0], 16.0, &[], &[])), -1.0);
        let (none, mut out) = (Moves::default(), Vec::new());
        let mut m = Mechanics::default();
        m.step(&none, 5000.0, true, true, &mut out);
        let mut list = RenderList::default();
        list.begin([1280.0, 720.0]);
        m.render(&mut list, &none, 5000.0, [ActionKey::Space, ActionKey::LeftShift], false, Slot::of(Layout::default()));
        assert!(out.is_empty() && list.is_empty());
    }

    #[test]
    fn the_prompt_follows_the_window() {
        let texts = |m: &Mechanics, now: f64| {
            let mut out = RenderList::default();
            out.begin([1280.0, 720.0]);
            m.render(&mut out, &moves(), now, [ActionKey::Q, ActionKey::E], true, Slot::of(Layout::default()));
            let all = out.cmds().iter().filter_map(|c| if let crate::gfx::RenderCmd::Text { start, len, .. } = c { Some(out.text_of(*start, *len).to_owned()) } else { None });
            all.collect::<Vec<_>>()
        };
        let mut m = Mechanics::default();
        assert!(!texts(&m, 100.0).iter().any(|t| t == "ESQUIVE!" || t == "ATAQUE"));
        play(&mut m, [0.0, 1200.0], 16.0, &[], &[]);
        assert!(["ESQUIVE!", "Q", "ATAQUE", "E"].iter().all(|w| texts(&m, 1200.0).iter().any(|t| t == w)));
        play(&mut m, [1200.0, 1600.0], 16.0, &[1300.0], &[]);
        assert!(texts(&m, 1600.0).iter().any(|t| t == "ESQUIVOU!"));
        assert_eq!(m.outcome(3000.0), None);
    }

    /// A tecla ficava a música inteira por cima da pista da esquerda.
    #[test]
    fn the_keys_only_show_near_a_window_and_never_over_a_lane() {
        use crate::chart::{Direction, Side};
        use crate::render::NOTE_SIZE;
        let late = Moves { windows: vec![Window { open_ms: 100_000.0, close_ms: 100_700.0, fail: vec![health(100_700.0, -1.0)], ..Default::default() }], strike: None };
        let shown = |m: &Mechanics, now: f64| {
            let mut out = RenderList::default();
            m.render(&mut out, &late, now, [ActionKey::Q, ActionKey::E], true, Slot::of(Layout::default()));
            !out.is_empty()
        };
        let mut m = Mechanics::default();
        assert!(!shown(&m, -2000.0) && !shown(&m, 30_000.0) && !shown(&m, 97_900.0), "longe da janela não há nada na tela");
        assert!(shown(&m, 98_100.0) && shown(&m, 100_300.0));
        m.step(&late, 100_300.0, true, false, &mut Vec::new());
        m.step(&late, 101_000.0, false, false, &mut Vec::new());
        assert!(shown(&m, 101_100.0) && !shown(&m, 102_000.0), "o resultado some e não sobra nada");
        for (downscroll, middlescroll) in [(false, false), (true, false), (false, true), (true, true)] {
            let l = Layout { downscroll, middlescroll };
            let [x, y, w, h] = Slot::of(l).area();
            for x0 in [Side::Opponent, Side::Player].into_iter().flat_map(|s| Direction::ALL.map(|d| l.strum_x(s, d))).flatten() {
                assert!(x0 + NOTE_SIZE / 2.0 <= x || x0 - NOTE_SIZE / 2.0 >= x + w, "{l:?}: aviso por cima da pista em {x0}");
            }
            let bar = l.health_bar_y();
            assert!(y + h < bar - 30.0 || y > bar + 70.0, "{l:?}: aviso por cima da barra");
        }
    }

    #[test]
    fn keys_never_collide() {
        let k = ActionKey::Space.next(1, ActionKey::LeftShift);
        assert_eq!((k, ActionKey::Space.next(-1, ActionKey::LeftShift)), (ActionKey::RightShift, ActionKey::L));
        let mut t = Taps::default();
        t.add(ActionKey::L);
        assert!(t.has(ActionKey::L) && !t.has(ActionKey::Space));
    }
}
