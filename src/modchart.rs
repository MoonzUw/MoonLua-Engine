//! Modchart da Codename (`modchart.ease('alpha', ...)`): onde cada receptora e as notas dela estão, por tempo da música.
//!
//! Os scripts são lidos na carga ([`crate::stage_setup::codename`]) e deixam uma lista de [`ModCue`]; aqui ela vira, a cada quadro,
//! um [`Lane`] por coluna. Só depende do tempo da música: pausar e recomeçar não precisam de nada, e avaliar não aloca.
//!
//! Os modificadores que movem, giram, escondem, aceleram ou trocam as colunas valem, com as contas do FunkinModchart, a biblioteca que a
//! Codename usa. Os de profundidade (`z`) viram tamanho e distância do meio da tela. Os que não se conhecem são ignorados, com um aviso na
//! carga; os de uma coluna que este campo de quatro não tem (`x4`), também, sem aviso ([`Unused`]).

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
    /// Quantas vezes mais longe da receptora as notas dela estão: 1 = na velocidade da música.
    pub speed: f32,
    /// Opacidade só da receptora: as notas da coluna continuam à vista.
    pub strum_alpha: f32,
    /// Largura e altura da receptora e das notas, em volta do meio delas.
    pub size: [f32; 2],
}

impl Default for Lane {
    fn default() -> Self {
        Self { dx: 0.0, dy: 0.0, alpha: 1.0, angle: 0.0, reverse: 0.0, depth: 1.0, speed: 1.0, strum_alpha: 1.0, size: [1.0; 2] }
    }
}

impl Lane {
    /// Altura `y` na coluna, com a receptora em `strum_y` e a tela de `height`.
    pub fn place(&self, y: f32, strum_y: f32, height: f32) -> f32 {
        let home = strum_y + (height - 2.0 * strum_y) * self.reverse;
        let flat = home + (y - strum_y) * self.speed * (1.0 - 2.0 * self.reverse) + self.dy;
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
    /// Graus somados.
    Spin,
    /// Graus por beat.
    Confusion,
    Tipsy(Axis),
    TipsySpeed,
    TipsyOffset,
    Drunk(Axis),
    DrunkSpeed,
    DrunkOffset,
    Vibrate,
    Bounce(Axis),
    Beat(Axis),
    /// Multiplica a distância das notas. `true` = o de uma coluna, que soma ao do lado inteiro.
    Speed(bool),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Axis {
    X,
    Y,
    Z,
}

/// O que um nome de modificador quer dizer.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Named {
    Known(Mod, Option<usize>),
    /// Existe, mas de uma coluna que este campo não tem.
    NoLane,
    Unknown,
}

/// Os modificadores de uma música que não mudam nada aqui.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Unused {
    pub unknown: BTreeSet<String>,
    pub no_lane: BTreeSet<String>,
}

/// Valor de repouso de um modificador.
pub fn rest_of(name: &str) -> f64 {
    if name.starts_with("alpha") || name == "xmod" { 1.0 } else { 0.0 }
}

/// `x`, `x2`: o modificador e a coluna, se for de uma só.
fn parse(name: &str) -> Named {
    let base = name.trim_end_matches(|c: char| c.is_ascii_digit());
    let lane = name[base.len()..].parse::<usize>().ok();
    let which = match base {
        "alpha" => Mod::Alpha,
        "x" => Mod::X,
        "y" => Mod::Y,
        "z" => Mod::Z,
        "opponentswap" => Mod::Swap,
        "reverse" => Mod::Reverse,
        "confusionoffset" | "confusionoffsetz" => Mod::Spin,
        "confusion" | "confusionz" => Mod::Confusion,
        "tipsy" | "tipsyy" | "wiggle" => Mod::Tipsy(Axis::Y),
        "tipsyx" => Mod::Tipsy(Axis::X),
        "tipsyz" => Mod::Tipsy(Axis::Z),
        "tipsyspeed" => Mod::TipsySpeed,
        "tipsyoffset" => Mod::TipsyOffset,
        "drunk" | "drunkx" => Mod::Drunk(Axis::X),
        "drunky" => Mod::Drunk(Axis::Y),
        "drunkz" => Mod::Drunk(Axis::Z),
        "drunkspeed" => Mod::DrunkSpeed,
        "drunkoffset" => Mod::DrunkOffset,
        "vibrate" => Mod::Vibrate,
        "bounce" | "bouncey" => Mod::Bounce(Axis::Y),
        "bouncex" => Mod::Bounce(Axis::X),
        "bouncez" => Mod::Bounce(Axis::Z),
        "beat" | "beatx" => Mod::Beat(Axis::X),
        "beaty" => Mod::Beat(Axis::Y),
        "beatz" => Mod::Beat(Axis::Z),
        "xmod" => Mod::Speed(lane.is_some()),
        _ => return Named::Unknown,
    };
    if lane.is_some_and(|l| l > 3) { Named::NoLane } else { Named::Known(which, lane) }
}

/// O empurrão do `beat` neste instante, de -20 a 20: cresce em um quinto de beat antes da batida, some em meio, e troca de lado a cada uma.
fn beat_push(beat: f64) -> f32 {
    let b = beat + 0.2;
    if b <= 0.0 {
        return 0.0;
    }
    let side = if b.rem_euclid(2.0) >= 1.0 { -20.0 } else { 20.0 };
    let k = b.rem_euclid(1.0) as f32;
    side * if k >= 0.5 { 0.0 } else if k < 0.2 { (k * 5.0).powi(2) } else { 1.0 - (k * 2.0).powi(2) }
}

/// Largura de uma seta, a unidade dos balanços.
const ARROW: f32 = 112.0;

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
    if matches!(m, Mod::Alpha | Mod::Speed(false)) { 1.0 } else { 0.0 }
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
    /// `side_of(linha)`: o lado em que a strumline joga. Devolve também os que não mudam nada aqui.
    pub fn new(cues: &[ModCue], side_of: &dyn Fn(usize) -> Option<Side>) -> (Self, Unused) {
        let mut order: Vec<&ModCue> = cues.iter().filter(|c| c.at_ms.is_finite() && c.to.is_finite()).collect();
        order.sort_by(|a, b| a.at_ms.total_cmp(&b.at_ms));
        let (mut out, mut unused) = (Self::default(), Unused::default());
        for c in order {
            let (which, lane) = match parse(&c.name) {
                Named::Known(which, lane) => (which, lane),
                other => {
                    let list = if other == Named::NoLane { &mut unused.no_lane } else { &mut unused.unknown };
                    if c.to != 0.0 {
                        list.insert(c.name.clone());
                    }
                    continue;
                }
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
        (out, unused)
    }

    pub fn is_empty(&self) -> bool {
        self.channels.is_empty() && self.home == [0.0; 2]
    }

    /// Um valor que um script pôs agora ([`crate::stage_setup::live`]).
    pub fn put(&mut self, cue: &ModCue, now_ms: f64) {
        let (line, to) = (cue.line, cue.to);
        let Named::Known(which, lane) = parse(&cue.name) else { return };
        if !to.is_finite() || !cue.ms.is_finite() {
            return;
        }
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

    /// A música voltou para `now_ms`: os valores que um script pôs na partida continuam, já no fim do caminho deles.
    pub fn come_back(&mut self, now_ms: f64) {
        for (_, _, _, l) in &mut self.live {
            *l = Live { at: now_ms, ms: 0.0, from: l.to, ..*l };
        }
    }

    /// O valor de `c` agora: o que um script pôs na partida, se for mais novo que a última mudança marcada.
    fn value(&self, c: &Channel, song_ms: f64) -> f32 {
        let marked = c.keys[..c.keys.partition_point(|k| k.0 <= song_ms)].last().map_or(f64::NEG_INFINITY, |k| k.0);
        let live = self.live.iter().find(|l| (l.0, l.1, l.2) == (c.which, c.side, c.lane) && l.3.at >= marked);
        live.map_or_else(|| c.at(song_ms), |l| l.3.value(song_ms))
    }

    /// Onde está cada coluna. `calm`: sem tremores (opção das luzes piscantes desligada).
    pub fn lanes(&self, song_ms: f64, beat: f64, calm: bool) -> Lanes {
        let mut out = Lanes::default();
        for (side, x) in out.iter_mut().zip(self.home) {
            side.iter_mut().for_each(|l| l.dx = x);
        }
        let t = (song_ms / 1000.0) as f32;
        // Os que só mudam o passo de outro.
        let of = |which: Mod, side: usize| self.channels.iter().filter(|c| c.which == which && c.side == side && c.lane.is_none()).map(|c| self.value(c, song_ms)).sum::<f32>();
        // Profundidade somada de cada coluna, e quanto as notas dela andam.
        let mut z = [[0.0f32; 4]; 2];
        let mut speed = [[1.0f32; 4]; 2];
        for c in &self.channels {
            let v = self.value(c, song_ms);
            if v == rest(c.which) {
                continue;
            }
            for lane in (0..4).filter(|l| c.lane.is_none_or(|o| o == *l)) {
                let l = &mut out[c.side][lane];
                let i = lane as f32;
                let mut push = |axis: Axis, by: f32| match axis {
                    Axis::X => l.dx += by,
                    Axis::Y => l.dy += by,
                    Axis::Z => z[c.side][lane] += by,
                };
                match c.which {
                    Mod::Alpha => l.alpha *= v.clamp(0.0, 1.0),
                    Mod::X => push(Axis::X, v),
                    Mod::Y => push(Axis::Y, v),
                    Mod::Z => push(Axis::Z, v),
                    Mod::Swap => push(Axis::X, if c.side == 0 { SIDE_GAP } else { -SIDE_GAP } * v),
                    Mod::Reverse => l.reverse = (l.reverse + v).clamp(0.0, 1.0),
                    Mod::Spin => l.angle += v.to_radians(),
                    Mod::Confusion => l.angle -= ((beat * f64::from(v)) % 360.0).to_radians() as f32,
                    Mod::Tipsy(axis) => {
                        let (fast, apart) = (of(Mod::TipsySpeed, c.side), of(Mod::TipsyOffset, c.side));
                        push(axis, (t * 1.2 * (1.0 + fast) + i * 1.8 * (1.0 + apart)).cos() * ARROW * 0.4 * v);
                    }
                    Mod::Drunk(axis) => {
                        let (fast, apart) = (of(Mod::DrunkSpeed, c.side), of(Mod::DrunkOffset, c.side));
                        push(axis, (t * (1.0 + fast) + i * 0.2 * (1.0 + apart)).cos() * ARROW * 0.5 * v);
                    }
                    Mod::TipsySpeed | Mod::TipsyOffset | Mod::DrunkSpeed | Mod::DrunkOffset => {}
                    Mod::Vibrate if !calm => {
                        // Sorteio que só depende do quadro da música: pausado, para.
                        let seed = |k: f32| (((song_ms / 16.0).floor() as f32 * 12.9898 + i * 78.233 + k).sin() * 43_758.547).fract();
                        (l.dx, l.dy) = (l.dx + seed(0.0) * 20.0 * v.min(4.0), l.dy + seed(7.0) * 20.0 * v.min(4.0));
                    }
                    Mod::Vibrate => {}
                    Mod::Bounce(axis) => push(axis, (beat * std::f64::consts::PI).sin().abs() as f32 * 60.0 * v),
                    Mod::Beat(axis) => push(axis, beat_push(beat) * v),
                    Mod::Speed(_) => speed[c.side][lane] += v - rest(c.which),
                }
            }
        }
        for (l, (z, speed)) in out.iter_mut().flatten().zip(z.iter().flatten().zip(speed.iter().flatten())) {
            if *z != 0.0 {
                l.depth = (1.0 / (1.0 - z / 1000.0).max(0.1)).clamp(0.4, 2.0);
            }
            l.speed = speed.clamp(-10.0, 10.0);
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
        let (m, unused) = Modchart::new(&cues, &side);
        assert_eq!(unused, Unused::default());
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
        let cues = [cue("x4", -1, 0.0, 0.0, -260.0), cue("opponentswap", -1, 0.0, 0.0, 1.0), cue("schmovin", -1, 0.0, 0.0, 1.0), cue("nada", -1, 0.0, 0.0, 0.0), cue("x", 2, 0.0, 0.0, 99.0), cue("x", -1, 0.0, 0.0, f32::NAN)];
        let (m, unused) = Modchart::new(&cues, &side);
        assert_eq!((unused.unknown.into_iter().collect::<Vec<_>>(), unused.no_lane.into_iter().collect::<Vec<_>>()), (vec!["schmovin".to_owned()], vec!["x4".to_owned()]));
        let l = m.lanes(1.0, 0.0, true);
        assert_eq!((l[0][0].dx, l[1][3].dx), (640.0, -640.0));
        assert!(Modchart::new(&[], &side).0.is_empty());
    }

    #[test]
    fn the_rest_of_the_family_follows_the_library() {
        let lanes = |cues: &[ModCue], ms: f64, beat: f64| {
            let (m, unused) = Modchart::new(cues, &side);
            assert_eq!(unused, Unused::default());
            m.lanes(ms, beat, true)
        };
        // `confusion`: graus por beat, para trás.
        let l = lanes(&[cue("confusion", 1, 0.0, 0.0, 10.0), cue("confusion2", 1, 0.0, 0.0, 5.0)], 1.0, 4.0);
        assert!((l[1][0].angle + 40f32.to_radians()).abs() < 1e-5 && (l[1][2].angle + 60f32.to_radians()).abs() < 1e-5 && l[0][0].angle == 0.0);
        // `tipsyspeed` só muda o passo do `tipsy`; sozinho, nada.
        assert_eq!(lanes(&[cue("tipsyspeed", -1, 0.0, 0.0, 3.0)], 700.0, 0.0), Lanes::default());
        let slow = lanes(&[cue("tipsy", -1, 0.0, 0.0, 1.0)], 2800.0, 0.0);
        let fast = lanes(&[cue("tipsy", -1, 0.0, 0.0, 1.0), cue("tipsyspeed", -1, 0.0, 0.0, 3.0)], 700.0, 0.0);
        assert!((slow[0][1].dy - fast[0][1].dy).abs() < 1e-3 && slow[0][1].dy != 0.0);
        // Profundidade: sai do plano da tela, sem mexer no lugar.
        let l = lanes(&[cue("tipsyz", 1, 0.0, 0.0, 0.5)], 1.0, 0.0)[1][0];
        assert!(l.depth > 1.0 && (l.dx, l.dy) == (0.0, 0.0));
        // `beat`: no auge um quinto de beat antes... de sumir em meio beat, um lado de cada vez.
        let l = |beat: f64| lanes(&[cue("beaty0", -1, 0.0, 0.0, 1.5), cue("beaty1", -1, 0.0, 0.0, -1.5), cue("beatz", 1, 0.0, 0.0, 1.4)], 1.0, beat);
        assert!((l(1.0)[0][0].dy + 25.2).abs() < 0.01 && (l(1.0)[0][1].dy - 25.2).abs() < 0.01 && (l(2.0)[0][0].dy - 25.2).abs() < 0.01);
        assert!(l(2.0)[1][3].depth > 1.0 && l(2.0)[0][3].depth == 1.0);
        assert_eq!(l(1.5), Lanes::default());
        assert_eq!(l(-3.0), Lanes::default(), "antes da música, nada");
        // `xmod`: 1 + o da coluna; a receptora não sai do lugar.
        let l = lanes(&[cue("xmod0", -1, 0.0, 0.0, 0.65), cue("xmod", 0, 0.0, 0.0, 0.5)], 1.0, 0.0);
        assert!([l[1][0].speed, l[1][1].speed, l[0][0].speed, l[0][3].speed].iter().zip([1.65, 1.0, 1.15, 0.5]).all(|(a, b)| (a - b).abs() < 1e-6));
        assert_eq!((l[1][0].place(50.0, 50.0, 720.0), l[1][0].place(150.0, 50.0, 720.0)), (50.0, 215.0));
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
