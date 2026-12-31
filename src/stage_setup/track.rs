//! Toca uma lista de [`Cue`]s pelo relógio de quem a chama, sem guardar tempo nenhum: a mesma hora dá sempre o mesmo resultado,
//! seja qual for o tamanho dos quadros.

use super::{Change, Cue, Repeat};

/// Quem sofre as mudanças.
pub trait Target {
    /// A mudança começou: faz o que é na hora e devolve de onde sai a que leva tempo. `None` = não há mais nada a fazer.
    fn start(&mut self, cue: &Cue) -> Option<[f32; 2]>;
    /// Põe `change` a `k` do caminho entre `from` e o destino.
    fn set(&mut self, change: &Change, from: [f32; 2], k: f32);
}

/// Entre `a` e `b`; em 1, exatamente `b`.
pub fn mix(a: f32, b: f32, k: f32) -> f32 {
    if k == 1.0 { b } else { a + (b - a) * k }
}

/// Mudança que leva um tempo: índice na lista e de onde saiu.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Running {
    cue: usize,
    from: [f32; 2],
}

/// Onde a lista está.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Track {
    next: usize,
    running: Vec<Running>,
}

impl Track {
    pub fn rewind(&mut self) {
        self.next = 0;
        self.running.clear();
    }

    /// Passa a seguir outra lista a partir de `now`, sem repetir o que já passou.
    pub fn jump(&mut self, cues: &[Cue], now: f64) {
        self.next = cues.partition_point(|c| c.at_ms < now);
        self.running.clear();
    }

    /// Outro passa a mandar no alvo de `change`: o que o levava para outro lugar para.
    pub fn let_go(&mut self, cues: &[Cue], change: &Change) {
        self.running.retain(|r| !same_target(&cues[r.cue].change, change));
    }

    /// A música voltou para `now`: o que começou antes dali já terminou, e o resto acontece de novo.
    pub fn come_back(&mut self, cues: &[Cue], now: f64, on: &mut impl Target) {
        self.rewind();
        while let Some(cue) = cues.get(self.next).filter(|c| c.at_ms < now) {
            self.next += 1;
            if let Some(from) = on.start(cue) {
                on.set(&cue.change, from, if cue.repeat == Repeat::Once { 1.0 } else { cue.progress(now) });
                if cue.repeat != Repeat::Once {
                    self.running.retain(|r| !same_target(&cues[r.cue].change, &cue.change));
                    self.running.push(Running { cue: self.next - 1, from });
                }
            }
        }
    }

    pub fn follow(&mut self, cues: &[Cue], now: f64, on: &mut impl Target) {
        while let Some(cue) = cues.get(self.next).filter(|c| c.at_ms <= now) {
            // O que ainda anda chega até este instante: é daqui que a mudança nova parte.
            self.advance(cues, cue.at_ms, on);
            let i = self.next;
            self.next += 1;
            let Some(from) = on.start(cue) else { continue };
            // Mudou outra coisa do personagem (a câmera, a opacidade): o tween que já o leva até ali continua.
            if cue.seconds == 0.0 && self.running.iter().any(|r| same_place(&cues[r.cue].change, &cue.change)) {
                continue;
            }
            // O mesmo alvo mudou de novo: vale a última ordem.
            self.running.retain(|r| !same_target(&cues[r.cue].change, &cue.change));
            self.running.push(Running { cue: i, from });
        }
        self.advance(cues, now, on);
    }

    /// Leva as mudanças em andamento até `now` e larga as que terminaram.
    fn advance(&mut self, cues: &[Cue], now: f64, on: &mut impl Target) {
        for r in &self.running {
            on.set(&cues[r.cue].change, r.from, cues[r.cue].progress(now));
        }
        self.running.retain(|r| !cues[r.cue].is_over(now));
    }
}

impl Cue {
    /// Quanto da mudança já aconteceu em `now` (0..=1, com a curva).
    pub fn progress(&self, now: f64) -> f32 {
        if self.seconds <= 0.0 {
            return 1.0;
        }
        let t = ((now - self.at_ms) / 1000.0 / f64::from(self.seconds)).max(0.0);
        let t = match self.repeat {
            Repeat::Once => t.min(1.0),
            Repeat::Loop => t.fract(),
            Repeat::PingPong => 1.0 - (t.rem_euclid(2.0) - 1.0).abs(),
        };
        self.ease.apply(t as f32)
    }

    /// Não há mais o que mudar depois de `now`?
    pub fn is_over(&self, now: f64) -> bool {
        self.repeat == Repeat::Once && now >= self.at_ms + f64::from(self.seconds) * 1000.0
    }
}

fn same_place(a: &Change, b: &Change) -> bool {
    matches!((a, b), (Change::Character(a, p), Change::Character(b, q)) if a == b && p.pos == q.pos)
}

/// As duas mudanças mexem na mesma coisa?
pub(crate) fn same_target(a: &Change, b: &Change) -> bool {
    match (a, b) {
        (Change::Zoom(_), Change::Zoom(_)) | (Change::Hud(_), Change::Hud(_)) => true,
        (Change::CharAlpha(a, _), Change::CharAlpha(b, _)) | (Change::Hop(a, _), Change::Hop(b, _)) => a == b,
        (Change::CharTint(a, _), Change::CharTint(b, _)) | (Change::PropTint(a, _), Change::PropTint(b, _)) => a == b,
        (Change::Camera(_), Change::Camera(_)) => true,
        (Change::PropScale(a, _), Change::PropScale(b, _)) | (Change::PropBar(a, _), Change::PropBar(b, _)) => a == b,
        (Change::PropAngle(a, _), Change::PropAngle(b, _)) => a == b,
        (Change::HudAlpha(a, _), Change::HudAlpha(b, _)) | (Change::HudMove(a, _), Change::HudMove(b, _)) | (Change::HudSize(a, _), Change::HudSize(b, _)) => a == b,
        (Change::Margin(_), Change::Margin(_)) | (Change::ZoomBy(_), Change::ZoomBy(_)) | (Change::LookBy(_), Change::LookBy(_)) => true,
        (Change::Screen(a, x, _), Change::Screen(b, y, _)) => (a, x) == (b, y),
        (Change::PropFx(a, _), Change::PropFx(b, _)) | (Change::CharFx(a, _), Change::CharFx(b, _)) => a == b,
        (Change::Move(a, x, _), Change::Move(b, y, _)) => (a, x) == (b, y),
        (Change::PropPos(a, _), Change::PropPos(b, _)) | (Change::PropAlpha(a, _), Change::PropAlpha(b, _)) => a == b,
        (Change::Character(a, _), Change::Character(b, _)) => a == b,
        (Change::Fade { screen: a, .. }, Change::Fade { screen: b, .. }) => a == b,
        _ => false,
    }
}
