//! Partida Rival em andamento: os dois tocam a mesma música, cada um na sua máquina, e trocam só números
//! ([`Progress`], uma vez por segundo). Quem venceu é decidido aqui, pelos mesmos números nos dois lados.
//!
//! A rede nunca muda o andamento da música: sem resposta, o placar do rival fica marcado como sem sinal e a partida segue.

use super::protocol::{Progress, RivalState, RivalStatus};
use crate::i18n::t;
use crate::play::PlayState;
use crate::settings::tr;
use std::cmp::Ordering;
use std::fmt::Write as _;
use std::time::{Duration, Instant};

/// Segundos entre dois envios.
pub const REPORT_EVERY: f32 = 1.0;
/// Sem resposta por este tempo, o placar do rival é marcado como velho.
const STALE: Duration = Duration::from_secs(6);
/// Com a música acabada e sem resposta por este tempo, o resultado sai sem o rival.
const GIVE_UP: Duration = Duration::from_secs(20);

impl Progress {
    /// Meu estado agora.
    pub fn of(play: &PlayState, song_ms: f64) -> Self {
        let s = &play.gameplay.stats;
        let ms = song_ms.clamp(0.0, play.audio.length_ms().max(0.0)) as u32;
        Self { score: s.score, combo: s.combo, accuracy: s.accuracy(), misses: s.misses, ms, done: false }.cleaned()
    }
}

/// Milissegundos de `now` até `at`; negativo = já passou.
pub(super) fn until_ms(at: Instant, now: Instant) -> f64 {
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    ms(at.saturating_duration_since(now)) - ms(now.saturating_duration_since(at))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Falta alguém terminar.
    Waiting,
    Win,
    Lose,
    Draw,
    /// O rival saiu antes do fim.
    WalkOver,
    /// Não deu para saber o placar final do rival.
    Unknown,
}

/// `lost` = não há mais como receber o resto do placar.
pub fn verdict(me: &Progress, rival: &RivalState, lost: bool) -> Verdict {
    if !me.done {
        return Verdict::Waiting;
    }
    match rival.status {
        RivalStatus::Left => Verdict::WalkOver,
        RivalStatus::Done => match compare(me, &rival.progress) {
            Ordering::Greater => Verdict::Win,
            Ordering::Less => Verdict::Lose,
            Ordering::Equal => Verdict::Draw,
        },
        RivalStatus::Playing if lost => Verdict::Unknown,
        RivalStatus::Playing => Verdict::Waiting,
    }
}

/// Pontuação; empatada, precisão; empatada, menos erros.
fn compare(a: &Progress, b: &Progress) -> Ordering {
    a.score.cmp(&b.score).then(a.accuracy.total_cmp(&b.accuracy)).then(b.misses.cmp(&a.misses))
}

/// Última resposta do servidor. Só números: a cópia por segundo não aloca.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Live {
    pub game: u64,
    pub state: RivalState,
    /// Muda a cada resposta.
    pub replies: u64,
    /// A resposta foi ao meu placar final.
    pub done: bool,
    /// O servidor não conhece mais esta partida.
    pub gone: bool,
}

/// Textos prontos, refeitos só quando os números mudam.
#[derive(Debug, Default)]
pub struct Texts {
    pub name: String,
    /// `12345 | 97.50%`.
    pub score: String,
    /// `combo 12 | erros 3`, ou por que o placar parou.
    pub detail: String,
    /// Minha vantagem, com sinal.
    pub lead: String,
    pub title: &'static str,
    /// `voce 12345 x 12000 ana`.
    pub result: String,
}

pub struct Match {
    pub id: u64,
    pub nick: String,
    /// Quando começa a contagem da música, neste relógio.
    start: Instant,
    pub me: Progress,
    pub rival: RivalState,
    /// Duração da música, para as barras.
    pub length_ms: u32,
    gone: bool,
    replies: u64,
    heard: Instant,
    timer: f32,
    /// Meu placar final chegou ao servidor.
    acked: bool,
    stale: bool,
    pub text: Texts,
}

impl Match {
    pub(super) fn new(id: u64, nick: String, start: Instant, now: Instant) -> Self {
        let mut m = Self {
            id,
            text: Texts { name: format!("RIVAL {nick}"), ..Texts::default() },
            nick,
            start,
            me: Progress::default(),
            rival: RivalState::default(),
            length_ms: 0,
            gone: false,
            replies: 0,
            heard: now,
            timer: 0.0,
            acked: false,
            stale: false,
        };
        m.write();
        m
    }

    /// Milissegundos até o começo; negativo = já passou.
    pub fn wait_ms(&self, now: Instant) -> f64 {
        until_ms(self.start, now)
    }

    /// Meu estado neste frame. Depois do final nada mais muda. `true` = hora de mandar.
    pub(super) fn step(&mut self, dt: f32, me: Progress) -> bool {
        self.timer -= dt;
        let last = me.done && !self.me.done;
        if !self.me.done {
            let changed = Progress { ms: 0, ..me } != Progress { ms: 0, ..self.me };
            self.me = me;
            if changed {
                self.write();
            }
        }
        let settled = self.acked && self.rival.status != RivalStatus::Playing;
        if self.gone || settled || (self.timer > 0.0 && !last) {
            return false;
        }
        self.timer = REPORT_EVERY;
        true
    }

    pub(super) fn hear(&mut self, live: Live, now: Instant) {
        if live.game == self.id && (live.replies != self.replies || live.gone != self.gone) {
            (self.replies, self.gone, self.heard) = (live.replies, live.gone, now);
            // Um rival que já terminou ou saiu não volta a tocar.
            if self.rival.status == RivalStatus::Playing {
                self.rival = live.state;
            }
            self.acked |= live.done;
            self.write();
        }
        let stale = now.saturating_duration_since(self.heard) >= if self.me.done { GIVE_UP } else { STALE };
        if stale != self.stale {
            self.stale = stale;
            self.write();
        }
    }

    pub fn verdict(&self) -> Verdict {
        verdict(&self.me, &self.rival, self.gone || self.stale)
    }

    /// O placar do rival parou de chegar.
    pub fn is_stale(&self) -> bool {
        self.rival.status == RivalStatus::Playing && (self.gone || self.stale)
    }

    fn write(&mut self) {
        let (stale, verdict) = (self.is_stale(), self.verdict());
        let (x, r, me) = (&mut self.text, &self.rival.progress, &self.me);
        for s in [&mut x.score, &mut x.detail, &mut x.lead, &mut x.result] {
            s.clear();
        }
        let _ = write!(x.score, "{} | {:.2}%", r.score, r.accuracy);
        let _ = match self.rival.status {
            RivalStatus::Left => write!(x.detail, "{}", t("saiu da partida")),
            RivalStatus::Done => write!(x.detail, "{} {}", tr("terminou | erros", "finished | misses"), r.misses),
            RivalStatus::Playing if self.gone => write!(x.detail, "{}", t("partida encerrada no servidor")),
            RivalStatus::Playing if stale => write!(x.detail, "{}", t("sem sinal")),
            RivalStatus::Playing => write!(x.detail, "combo {} | {} {}", r.combo, tr("erros", "misses"), r.misses),
        };
        let _ = write!(x.lead, "{:+}", me.score - r.score);
        x.title = title(verdict);
        write_result(&mut x.result, verdict, me, r, &self.nick);
    }
}

pub fn title(v: Verdict) -> &'static str {
    match v {
        Verdict::Waiting => "ESPERANDO O RIVAL TERMINAR...",
        Verdict::Win => "VOCE VENCEU!",
        Verdict::Lose => "O RIVAL VENCEU",
        Verdict::Draw => "EMPATE",
        Verdict::WalkOver => "VOCE VENCEU: O RIVAL SAIU",
        Verdict::Unknown => "SEM O PLACAR FINAL DO RIVAL",
    }
}

/// `voce 12345 x 12000 ana`, com o critério de desempate quando ele decidiu.
pub fn write_result(out: &mut String, v: Verdict, me: &Progress, rival: &Progress, nick: &str) {
    let _ = write!(out, "{} {} x {} {nick}", tr("voce", "you"), me.score, rival.score);
    if matches!(v, Verdict::Win | Verdict::Lose) && me.score == rival.score {
        let _ = if me.accuracy != rival.accuracy {
            write!(out, " | {} {:.2}% x {:.2}%", tr("precisao", "accuracy"), me.accuracy, rival.accuracy)
        } else {
            write!(out, " | {} {} x {}", tr("erros", "misses"), me.misses, rival.misses)
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(score: i64, accuracy: f64, misses: u32, done: bool) -> Progress {
        Progress { score, accuracy, misses, done, ..Progress::default() }
    }

    fn rival(status: RivalStatus, progress: Progress) -> RivalState {
        RivalState { status, progress }
    }

    #[test]
    fn both_sides_agree_on_who_won() {
        let cases = [
            (p(100, 90.0, 3, true), p(90, 99.0, 0, true), Verdict::Win),
            (p(100, 90.0, 3, true), p(100, 91.0, 9, true), Verdict::Lose),
            (p(100, 90.0, 3, true), p(100, 90.0, 4, true), Verdict::Win),
            (p(100, 90.0, 3, true), p(100, 90.0, 3, true), Verdict::Draw),
            (p(-50, 0.0, 9, true), p(0, 100.0, 0, true), Verdict::Lose),
        ];
        for (a, b, says) in cases {
            let other = match says {
                Verdict::Win => Verdict::Lose,
                Verdict::Lose => Verdict::Win,
                v => v,
            };
            assert_eq!(verdict(&a, &rival(RivalStatus::Done, b), false), says);
            assert_eq!(verdict(&b, &rival(RivalStatus::Done, a), false), other);
        }
    }

    #[test]
    fn there_is_no_winner_before_the_end() {
        let (mine, theirs) = (p(10, 90.0, 0, true), p(5, 90.0, 0, false));
        assert_eq!(verdict(&p(10, 90.0, 0, false), &rival(RivalStatus::Done, p(5, 90.0, 0, true)), false), Verdict::Waiting);
        assert_eq!(verdict(&mine, &rival(RivalStatus::Playing, theirs), false), Verdict::Waiting);
        // O placar parcial nunca vira resultado.
        assert_eq!(verdict(&mine, &rival(RivalStatus::Playing, theirs), true), Verdict::Unknown);
        assert_eq!(verdict(&mine, &rival(RivalStatus::Left, theirs), true), Verdict::WalkOver);
    }

    #[test]
    fn a_match_goes_from_live_score_to_the_result() {
        let t = Instant::now();
        let secs = Duration::from_secs;
        let mut m = Match::new(4, "ana".into(), t + secs(2), t);
        assert_eq!((m.wait_ms(t), m.wait_ms(t + secs(3))), (2000.0, -1000.0));
        // Manda na hora, depois uma vez por segundo.
        assert!(m.step(0.0, p(100, 95.0, 0, false)));
        assert!(!m.step(0.5, p(200, 95.0, 0, false)));
        assert!(m.step(0.6, p(300, 95.0, 0, false)));
        let live = |replies, state| Live { game: 4, state, replies, done: replies >= 3, gone: false };
        m.hear(live(1, rival(RivalStatus::Playing, p(120, 91.5, 2, false))), t);
        assert_eq!((m.text.score.as_str(), m.text.detail.as_str(), m.text.lead.as_str()), ("120 | 91.50%", "combo 0 | erros 2", "+180"));
        // Resposta de outra partida não conta.
        m.hear(Live { game: 3, state: rival(RivalStatus::Left, p(0, 0.0, 0, false)), replies: 9, done: false, gone: true }, t);
        assert_eq!(m.rival.status, RivalStatus::Playing);
        // Sem sinal, e de volta.
        m.hear(live(1, m.rival), t + secs(7));
        assert!(m.is_stale() && m.text.detail == "sem sinal");
        m.hear(live(2, rival(RivalStatus::Playing, p(400, 91.5, 2, false))), t + secs(8));
        assert!(!m.is_stale() && m.verdict() == Verdict::Waiting);
        // O placar final sai na hora e congela.
        assert!(m.step(0.0, p(500, 95.0, 0, true)));
        m.step(0.0, p(0, 0.0, 9, false));
        assert_eq!((m.me.score, m.verdict(), m.text.title), (500, Verdict::Waiting, title(Verdict::Waiting)));
        // Continua perguntando até o rival terminar.
        assert!(m.step(1.1, m.me));
        m.hear(live(3, rival(RivalStatus::Done, p(480, 91.0, 3, true))), t + secs(9));
        assert_eq!((m.verdict(), m.text.result.as_str()), (Verdict::Win, "voce 500 x 480 ana"));
        assert!(!m.step(9.0, m.me));
    }

    #[test]
    fn a_dead_connection_ends_without_a_made_up_winner() {
        let t = Instant::now();
        let mut m = Match::new(1, "ana".into(), t, t);
        m.step(0.0, p(500, 95.0, 0, true));
        m.hear(Live::default(), t + Duration::from_secs(10));
        assert_eq!(m.verdict(), Verdict::Waiting);
        m.hear(Live::default(), t + Duration::from_secs(21));
        assert_eq!((m.verdict(), m.text.title), (Verdict::Unknown, title(Verdict::Unknown)));
        // O servidor esqueceu a partida: não insiste.
        let mut m = Match::new(1, "ana".into(), t, t);
        m.hear(Live { game: 1, gone: true, ..Live::default() }, t);
        assert!(m.is_stale() && !m.step(5.0, p(1, 1.0, 0, false)));
        assert!(!m.step(5.0, p(1, 1.0, 0, true)) && m.verdict() == Verdict::Unknown);
    }

    #[test]
    fn ties_say_what_decided() {
        let text = |a: Progress, b: Progress| {
            let mut s = String::new();
            write_result(&mut s, verdict(&a, &rival(RivalStatus::Done, b), false), &a, &b, "ana");
            s
        };
        assert_eq!(text(p(9, 91.0, 0, true), p(9, 90.0, 0, true)), "voce 9 x 9 ana | precisao 91.00% x 90.00%");
        assert_eq!(text(p(9, 90.0, 0, true), p(9, 90.0, 2, true)), "voce 9 x 9 ana | erros 0 x 2");
        assert_eq!(text(p(9, 90.0, 0, true), p(9, 90.0, 0, true)), "voce 9 x 9 ana");
    }
}
