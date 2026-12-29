//! Modchart da Codename (`modchart.ease('alpha', ...)`): onde cada receptora e as notas dela estão, por tempo da música.
//!
//! Os scripts são lidos na carga ([`crate::stage_setup::codename`]) e deixam uma lista de [`ModCue`]; aqui ela vira, a cada quadro,
//! um [`Lane`] por coluna. Só depende do tempo da música: pausar e recomeçar não precisam de nada, e avaliar não aloca.
//!
//! Os modificadores que movem, giram, escondem ou trocam as colunas valem. Os de profundidade (`z`) viram tamanho e distância do meio da
//! tela. Os de distorção são ignorados, com um aviso na carga.

use crate::chart::Side;
use crate::scene::Ease;
use std::collections::BTreeSet;

/// Uma mudança com hora marcada.
#[derive(Debug, Clone, PartialEq)]
pub struct ModCue {
    /// Em minúsculas.
    pub name: String,
    /// Strumline, na ordem do chart; -1 = todas.
    pub line: i8,
    pub at_ms: f64,
    pub ms: f64,
    pub to: f32,
    pub ease: Ease,
}

/// Uma coluna: somado ao lugar de sempre dela.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lane {
    pub dx: f32,
    pub dy: f32,
    pub alpha: f32,
    /// Radianos.
    pub angle: f32,
    /// Quanto do caminho até o outro lado da tela (na vertical) a receptora andou, 0..=1.
    pub reverse: f32,
    /// Tamanho pela profundidade: 1 = no plano da tela.
    pub depth: f32,
}

impl Default for Lane {
    fn default() -> Self {
        Self { dx: 0.0, dy: 0.0, alpha: 1.0, angle: 0.0, reverse: 0.0, depth: 1.0 }
    }
}

impl Lane {
    /// Altura `y` na coluna, com a receptora em `strum_y` e a tela de `height`.
    pub fn place(&self, y: f32, strum_y: f32, height: f32) -> f32 {
        let home = strum_y + (height - 2.0 * strum_y) * self.reverse;
        let flat = home + (y - strum_y) * (1.0 - 2.0 * self.reverse) + self.dy;
        height / 2.0 + (flat - height / 2.0) * self.depth
    }

    /// O meio da coluna `x`, numa tela de `width`.
    pub fn place_x(&self, x: f32, width: f32) -> f32 {
        width / 2.0 + (x + self.dx - width / 2.0) * self.depth
    }
}

/// `[oponente, jogador][coluna]`.
pub type Lanes = [[Lane; 4]; 2];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mod {
    Alpha,
    X,
    Y,
    Z,
    Swap,
    Reverse,
    Spin,
    Tipsy,
    Drunk,
    Vibrate,
    Bounce,
    Beat,
}

/// Valor de repouso de um modificador.
pub fn rest_of(name: &str) -> f64 {
    if name.starts_with("alpha") { 1.0 } else { 0.0 }
}

/// `x`, `x2`: o modificador e a coluna, se for de uma só.
fn parse(name: &str) -> Option<(Mod, Option<usize>)> {
    let base = name.trim_end_matches(|c: char| c.is_ascii_digit());
    let lane = name[base.len()..].parse::<usize>().ok();
    let which = match base {
        "alpha" => Mod::Alpha,
        "x" => Mod::X,
        "y" => Mod::Y,
        "z" => Mod::Z,
        "opponentswap" => Mod::Swap,
        "reverse" => Mod::Reverse,
        "confusionoffset" => Mod::Spin,
        "tipsy" | "tipsyy" | "wiggle" => Mod::Tipsy,
        "drunk" | "tipsyx" | "drunkx" => Mod::Drunk,
        "vibrate" => Mod::Vibrate,
        "bounce" => Mod::Bounce,
        "beat" | "beatx" => Mod::Beat,
        _ => return None,
    };
    if lane.is_some_and(|l| l > 3) { None } else { Some((which, lane)) }
}

/// Mudanças de um modificador num lado e numa coluna, por tempo.
#[derive(Debug, Clone, PartialEq)]
struct Channel {
    which: Mod,
    side: usize,
    lane: Option<usize>,
    /// `(início, duração, de, até, curva)`
    keys: Vec<(f64, f64, f32, f32, Ease)>,
}

impl Channel {
    fn at(&self, ms: f64) -> f32 {
        let i = self.keys.partition_point(|k| k.0 <= ms);
        let Some((start, len, from, to, ease)) = i.checked_sub(1).map(|i| self.keys[i]) else { return rest(self.which) };
        if len <= 0.0 || ms >= start + len { to } else { from + (to - from) * ease.apply(((ms - start) / len) as f32) }
    }
}

fn rest(m: Mod) -> f32 {
    if m == Mod::Alpha { 1.0 } else { 0.0 }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Modchart {
    channels: Vec<Channel>,
    /// Valores que um script pôs com a partida andando: valem até a próxima mudança marcada.
    live: Vec<(Mod, usize, Option<usize>, Live)>,
    /// Quanto as setas de cada lado estão fora do lugar de sempre, antes de qualquer mudança.
    pub home: [f32; 2],
    /// O lado de cada strumline.
    sides: Vec<Option<Side>>,
}

/// Um valor posto com a partida andando: quando, em quanto tempo ele chega, de onde sai e até onde vai.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Live {
    at: f64,
    ms: f64,
    from: f32,
    to: f32,
    ease: Ease,
}

impl Live {
    fn value(&self, now: f64) -> f32 {
        let k = if self.ms > 0.0 { ((now - self.at) / self.ms).clamp(0.0, 1.0) } else { 1.0 };
        if k >= 1.0 { self.to } else { self.from + (self.to - self.from) * self.ease.apply(k as f32) }
    }
}

/// Do lado de um jogador até o outro.
const SIDE_GAP: f32 = 640.0;

impl Modchart {
    /// `side_of(linha)`: o lado em que a strumline joga. Devolve também os modificadores que não se conhecem.
    pub fn new(cues: &[ModCue], side_of: &dyn Fn(usize) -> Option<Side>) -> (Self, BTreeSet<String>) {
        let mut order: Vec<&ModCue> = cues.iter().filter(|c| c.at_ms.is_finite() && c.to.is_finite()).collect();
        order.sort_by(|a, b| a.at_ms.total_cmp(&b.at_ms));
        let (mut out, mut unknown) = (Self::default(), BTreeSet::new());
        for c in order {
            let Some((which, lane)) = parse(&c.name) else {
                if c.to != 0.0 {
                    unknown.insert(c.name.clone());
                }
                continue;
            };
            let sides = match usize::try_from(c.line) {
                Err(_) => [true, true],
                Ok(l) => match side_of(l) {
                    Some(s) => [s == Side::Opponent, s == Side::Player],
                    None => continue,
                },
            };
            for side in (0..2).filter(|s| sides[*s]) {
                let i = out.channels.iter().position(|k| k.which == which && k.side == side && k.lane == lane).unwrap_or_else(|| {
                    out.channels.push(Channel { which, side, lane, keys: Vec::new() });
                    out.channels.len() - 1
                });
                let from = out.channels[i].at(c.at_ms);
                out.channels[i].keys.push((c.at_ms, c.ms.max(0.0), from, c.to, c.ease));
            }
        }
        out.sides = (0..8).map(side_of).collect();
        // Um canal que nunca sai do repouso não custa nada.
        out.channels.retain(|c| c.keys.iter().any(|k| k.3 != rest(c.which)));
        (out, unknown)
    }

    pub fn is_empty(&self) -> bool {
        self.channels.is_empty() && self.home == [0.0; 2]
    }

    /// Um valor que um script pôs agora ([`crate::stage_setup::live`]).
    pub fn put(&mut self, cue: &ModCue, now_ms: f64) {
        let (line, to) = (cue.line, cue.to);
        let Some((which, lane)) = parse(&cue.name).filter(|_| to.is_finite() && cue.ms.is_finite()) else { return };
        for side in 0..2 {
            let of = if side == 0 { Side::Opponent } else { Side::Player };
            if usize::try_from(line).is_ok_and(|l| self.sides.get(l).copied().flatten() != Some(of)) {
                continue;
            }
            // Sai de onde a coluna está agora.
            let at = self.live.iter().position(|l| (l.0, l.1, l.2) == (which, side, lane));
            let marked = self.channels.iter().find(|c| (c.which, c.side, c.lane) == (which, side, lane)).map_or(rest(which), |c| c.at(now_ms));
            let from = at.map_or(marked, |i| self.live[i].3.value(now_ms));
            let new = Live { at: now_ms, ms: cue.ms.max(0.0), from, to, ease: cue.ease };
            match at {
                Some(i) => self.live[i].3 = new,
                None => self.live.push((which, side, lane, new)),
            }
            if !self.channels.iter().any(|c| (c.which, c.side, c.lane) == (which, side, lane)) {
                self.channels.push(Channel { which, side, lane, keys: Vec::new() });
            }
        }
    }

    /// Esquece os valores de [`put`](Self::put).
    pub fn restart(&mut self) {
        self.live.clear();
    }

    /// Onde está cada coluna. `calm`: sem tremores (opção das luzes piscantes desligada).
    pub fn lanes(&self, song_ms: f64, beat: f64, calm: bool) -> Lanes {
        let mut out = Lanes::default();
        for (side, x) in out.iter_mut().zip(self.home) {
            side.iter_mut().for_each(|l| l.dx = x);
        }
        let t = (song_ms / 1000.0) as f32;
        for c in &self.channels {
            let marked = c.keys[..c.keys.partition_point(|k| k.0 <= song_ms)].last().map_or(f64::NEG_INFINITY, |k| k.0);
            let live = self.live.iter().find(|l| (l.0, l.1, l.2) == (c.which, c.side, c.lane) && l.3.at >= marked);
            let v = live.map_or_else(|| c.at(song_ms), |l| l.3.value(song_ms));
            if v == rest(c.which) {
                continue;
            }
            for lane in (0..4).filter(|l| c.lane.is_none_or(|o| o == *l)) {
                let l = &mut out[c.side][lane];
                let i = lane as f32;
                match c.which {
                    Mod::Alpha => l.alpha *= v.clamp(0.0, 1.0),
                    Mod::X => l.dx += v,
                    Mod::Y => l.dy += v,
                    Mod::Z => l.depth *= (1.0 / (1.0 - v / 1000.0).max(0.1)).clamp(0.4, 2.0),
                    Mod::Swap => l.dx += if c.side == 0 { SIDE_GAP } else { -SIDE_GAP } * v,
                    Mod::Reverse => l.reverse = (l.reverse + v).clamp(0.0, 1.0),
                    Mod::Spin => l.angle += v.to_radians(),
                    Mod::Tipsy => l.dy += (t * 1.2 + i * 1.8).cos() * 44.8 * v,
                    Mod::Drunk => l.dx += (t + i * 0.2).cos() * 56.0 * v,
                    Mod::Vibrate if !calm => {
                        // Sorteio que só depende do quadro da música: pausado, para.
                        let seed = |k: f32| (((song_ms / 16.0).floor() as f32 * 12.9898 + i * 78.233 + k).sin() * 43_758.547).fract();
                        (l.dx, l.dy) = (l.dx + seed(0.0) * 20.0 * v.min(4.0), l.dy + seed(7.0) * 20.0 * v.min(4.0));
                    }
                    Mod::Vibrate => {}
                    Mod::Bounce => l.dy += (beat * std::f64::consts::PI).sin().abs() as f32 * 60.0 * v,
                    Mod::Beat => {
                        // Um empurrão que some ao longo do beat, para um lado de cada vez.
                        let (k, side) = (1.0 - beat.rem_euclid(1.0) as f32, if beat.rem_euclid(2.0) < 1.0 { 1.0 } else { -1.0 });
                        l.dx += k * k * k * 30.0 * side * v;
                    }
                }
            }
        }
        // Longe da tela não faz diferença, e um valor absurdo não vira um quad infinito.
        out.iter_mut().flatten().for_each(|l| (l.dx, l.dy) = (l.dx.clamp(-4000.0, 4000.0), l.dy.clamp(-4000.0, 4000.0)));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cue(name: &str, line: i8, at_ms: f64, ms: f64, to: f32) -> ModCue {
        ModCue { name: name.into(), line, at_ms, ms, to, ease: Ease::Linear }
    }

    fn side(l: usize) -> Option<Side> {
        [Some(Side::Opponent), Some(Side::Player), None].get(l).copied().flatten()
    }

    #[test]
    fn eases_start_where_the_last_one_was() {
        let cues = [cue("alpha", 1, 0.0, 0.0, 0.0), cue("alpha", 1, 1000.0, 1000.0, 1.0), cue("alpha", 1, 1500.0, 500.0, 0.0), cue("x2", -1, 0.0, 0.0, 30.0)];
        let (m, unknown) = Modchart::new(&cues, &side);
        assert!(unknown.is_empty());
        let at = |ms: f64| m.lanes(ms, 0.0, true);
        assert_eq!([at(-5.0)[1][0].alpha, at(500.0)[1][0].alpha, at(1250.0)[1][0].alpha, at(1500.0)[1][0].alpha, at(1750.0)[1][0].alpha, at(9000.0)[1][0].alpha], [1.0, 0.0, 0.25, 0.5, 0.25, 0.0]);
        assert_eq!(at(1250.0)[0][0].alpha, 1.0, "o outro lado não muda");
        assert_eq!((at(10.0)[0][2].dx, at(10.0)[1][2].dx, at(10.0)[1][1].dx), (30.0, 30.0, 0.0));
    }

    #[test]
    fn a_live_value_leaves_from_where_the_lane_is_and_a_restart_forgets_it() {
        let mut m = Modchart::new(&[cue("x", 0, 0.0, 0.0, 100.0)], &side).0;
        let x = |m: &Modchart, ms: f64| m.lanes(ms, 0.0, true)[0][0].dx;
        m.put(&cue("x", 0, 0.0, 1000.0, 200.0), 1000.0);
        assert_eq!([x(&m, 1000.0), x(&m, 1500.0), x(&m, 3000.0)], [100.0, 150.0, 200.0]);
        // Outro no meio do caminho.
        m.put(&cue("x", 0, 0.0, 1000.0, 0.0), 1500.0);
        assert_eq!([x(&m, 1500.0), x(&m, 2000.0)], [150.0, 75.0]);
        m.put(&cue("nada", 0, 0.0, 0.0, 9.0), 1500.0);
        m.put(&cue("x", 0, 0.0, 0.0, f32::NAN), 1500.0);
        m.restart();
        assert_eq!(x(&m, 2000.0), 100.0);
    }

    #[test]
    fn depth_shrinks_towards_the_middle() {
        let l = Modchart::new(&[cue("z", 0, 0.0, 0.0, -1000.0), cue("z", 1, 0.0, 0.0, 1e9)], &side).0.lanes(1.0, 0.0, true);
        assert_eq!((l[0][0].depth, l[0][0].place_x(0.0, 1280.0), l[0][0].place(0.0, 0.0, 720.0)), (0.5, 320.0, 180.0));
        assert_eq!(l[1][0].depth, 2.0, "não vira do avesso");
        let still = Lane::default();
        assert_eq!((still.place_x(77.0, 1280.0), still.place(55.0, 50.0, 720.0)), (77.0, 55.0));
    }

    #[test]
    fn sides_trade_places_and_the_unknown_is_only_reported() {
        let cues = [cue("opponentswap", -1, 0.0, 0.0, 1.0), cue("schmovin", -1, 0.0, 0.0, 1.0), cue("nada", -1, 0.0, 0.0, 0.0), cue("x", 2, 0.0, 0.0, 99.0), cue("x", -1, 0.0, 0.0, f32::NAN)];
        let (m, unknown) = Modchart::new(&cues, &side);
        assert_eq!(unknown.into_iter().collect::<Vec<_>>(), ["schmovin"]);
        let l = m.lanes(1.0, 0.0, true);
        assert_eq!((l[0][0].dx, l[1][3].dx), (640.0, -640.0));
        assert!(Modchart::new(&[], &side).0.is_empty());
    }

    #[test]
    fn shaking_stops_with_the_flashing_lights_off() {
        let (m, _) = Modchart::new(&[cue("vibrate", -1, 0.0, 0.0, 90.0)], &side);
        assert_eq!(m.lanes(500.0, 0.0, true), Lanes::default());
        let l = m.lanes(500.0, 0.0, false);
        assert!(l != Lanes::default() && l.iter().flatten().all(|l| l.dx.abs() <= 80.0 && l.dy.abs() <= 80.0));
        assert_eq!(l, m.lanes(500.0, 0.0, false));
    }
}
