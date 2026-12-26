//! A luta de Blazin': cada nota é um golpe, e os dois personagens reagem juntos.
//!
//! No V-Slice isto fica nos scripts dos lutadores (`pico-blazin.hxc`, `darnell-blazin.hxc`), que não são executados aqui.
//! Vale para qualquer par de personagens com as animações de luta ([`Fight::between`]), do jogo ou de um mod. Lógica pura:
//! devolve [`Moves`], que a cena aplica.
//!
//! - `weekend-1-*`: o golpe marcado no chart ([`HIT`], [`MISS`]);
//! - qualquer outro tipo de nota: uma troca de golpes sorteada, como a "Blazin Punch (Randomize)" dos mods;
//! - nota comum: nada, cada um fica onde está.

use crate::chart::Side;
use crate::rhythm::Judgement;
use crate::stage_script::Rng;

/// Uma animação de luta; o nome final sai de [`Pose::anim`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pose {
    Idle,
    Block,
    Dodge,
    PunchHigh,
    PunchLow,
    HitHigh,
    HitLow,
    HitSpin,
    UppercutPrep,
    Uppercut,
    UppercutHit,
    /// Finge que apanhou.
    Fakeout,
    Cringe,
    /// Provoca, se o outro caiu na finta; senão fica parado.
    Taunt,
    TauntForce,
    /// Continua no que estava.
    Keep,
}
use Pose::*;

impl Pose {
    /// Nomes a tentar, em ordem: os do Pico e os do Darnell nem sempre são os mesmos.
    pub fn anims(self, second: bool) -> &'static [&'static str] {
        match self {
            Idle => &["idle"],
            Block => &["block"],
            Dodge => &["dodge"],
            PunchHigh if second => &["punchHigh2", "punchHigh1"],
            PunchHigh => &["punchHigh1"],
            PunchLow if second => &["punchLow2", "punchLow1"],
            PunchLow => &["punchLow1"],
            HitHigh => &["hitHigh"],
            HitLow => &["hitLow"],
            HitSpin => &["hitSpin"],
            UppercutPrep => &["uppercutPrep"],
            Uppercut => &["uppercut"],
            UppercutHit => &["uppercutHit"],
            Fakeout => &["fakeout"],
            Cringe => &["cringe", "flinch"],
            Taunt | TauntForce => &["pissed", "thisGuy", "taunt"],
            Keep => &[],
        }
    }

    /// Quem bate passa para a frente.
    fn attacks(self) -> bool {
        matches!(self, PunchHigh | PunchLow | UppercutPrep | Uppercut)
    }

    /// `(força, segundos)` do tremor de quem apanha.
    fn shake(self) -> Option<(f32, f32)> {
        match self {
            Block => Some((0.002, 0.1)),
            HitHigh | HitLow | HitSpin => Some((0.0025, 0.15)),
            UppercutHit => Some((0.005, 0.25)),
            _ => None,
        }
    }
}

/// `(tipo sem o prefixo, jogador, oponente)` quando a nota é acertada.
const HIT: [(&str, Pose, Pose); 24] = [
    ("punchlow", PunchLow, HitLow),
    ("punchlowblocked", PunchLow, Block),
    ("punchlowdodged", PunchLow, Dodge),
    ("punchlowspin", PunchLow, HitSpin),
    ("punchhigh", PunchHigh, HitHigh),
    ("punchhighblocked", PunchHigh, Block),
    ("punchhighdodged", PunchHigh, Dodge),
    ("punchhighspin", PunchHigh, HitSpin),
    ("blockhigh", Block, PunchHigh),
    ("blocklow", Block, PunchLow),
    ("blockspin", Block, PunchHigh),
    ("dodgehigh", Dodge, PunchHigh),
    ("dodgelow", Dodge, PunchLow),
    ("dodgespin", Dodge, PunchHigh),
    ("hithigh", HitHigh, PunchHigh),
    ("hitlow", HitLow, PunchLow),
    ("hitspin", HitSpin, PunchHigh),
    ("picouppercutprep", UppercutPrep, Keep),
    ("picouppercut", Uppercut, UppercutHit),
    ("darnelluppercutprep", Idle, UppercutPrep),
    ("darnelluppercut", UppercutHit, Uppercut),
    ("idle", Idle, Idle),
    ("fakeout", Fakeout, Cringe),
    ("tauntforce", TauntForce, TauntForce),
];

/// O mesmo quando ela passa: o jogador tenta e apanha.
const MISS: [(&str, Pose, Pose); 21] = [
    ("punchlow", HitLow, PunchLow),
    ("punchlowblocked", HitLow, PunchLow),
    ("punchlowdodged", HitLow, PunchLow),
    ("punchlowspin", HitSpin, PunchLow),
    ("punchhigh", HitHigh, PunchHigh),
    ("punchhighblocked", HitHigh, PunchHigh),
    ("punchhighdodged", HitHigh, PunchHigh),
    ("punchhighspin", HitSpin, PunchHigh),
    ("blockhigh", HitHigh, PunchHigh),
    ("blocklow", HitLow, PunchLow),
    ("blockspin", HitSpin, PunchHigh),
    ("dodgehigh", HitHigh, PunchHigh),
    ("dodgelow", HitLow, PunchLow),
    ("dodgespin", HitSpin, PunchHigh),
    ("hithigh", HitHigh, PunchHigh),
    ("hitlow", HitLow, PunchLow),
    ("hitspin", HitSpin, PunchHigh),
    ("picouppercutprep", PunchHigh, HitHigh),
    ("picouppercut", Uppercut, Dodge),
    ("darnelluppercutprep", Idle, UppercutPrep),
    ("darnelluppercut", UppercutHit, Uppercut),
];

/// O que aconteceu com uma nota.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Blow {
    Hit(Side, Option<Judgement>),
    Miss,
    /// Tecla sem nota.
    Ghost,
}

/// Como a luta está no momento da nota.
#[derive(Debug, Clone, Copy)]
pub struct Ring<'a> {
    /// Vida do jogador, 0..=2, já com o efeito da nota.
    pub health: f64,
    pub player_anim: &'a str,
    pub opponent_anim: &'a str,
}

/// O que cada um faz.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Moves {
    pub player: &'static [&'static str],
    pub opponent: &'static [&'static str],
    /// Quem fica na frente. `None` = como estava.
    pub front: Option<Side>,
    pub shake: Option<(f32, f32)>,
}

#[derive(Debug, Clone)]
pub struct Fight {
    rng: Rng,
    /// Alterna os dois socos de cada um: jogador, oponente.
    second: [bool; 2],
    /// O jogador errou a preparação do gancho.
    cant_uppercut: bool,
    last: [usize; 2],
}

const PREFIX: &str = "weekend-1-";
/// Vida baixa: 30%.
const LOW_HEALTH: f64 = 0.6;

impl Fight {
    pub fn new(seed: u64) -> Self {
        Self { rng: Rng::new(seed), second: [false; 2], cant_uppercut: false, last: [usize::MAX; 2] }
    }

    /// Há luta se os dois sabem bater, defender e apanhar. `has(jogador?, animação)`.
    pub fn between(seed: u64, has: impl Fn(bool, &str) -> bool) -> Option<Self> {
        let fighter = |player| ["idle", "punchHigh1", "punchLow1", "block", "dodge", "hitHigh", "hitLow"].iter().all(|a| has(player, a));
        (fighter(true) && fighter(false)).then(|| Self::new(seed))
    }

    pub fn reset(&mut self) {
        (self.second, self.cant_uppercut) = ([false; 2], false);
    }

    /// Reação a uma nota do tipo `kind`.
    pub fn react(&mut self, blow: Blow, kind: Option<&str>, ring: Ring) -> Option<Moves> {
        if blow == Blow::Ghost {
            let guard = if self.rng.chance(50.0) { Dodge } else { Block };
            let (p, o) = if ring.health <= 0.0 { (HitLow, PunchLow) } else { (PunchHigh, guard) };
            return Some(self.moves(p, o));
        }
        let kind = kind?;
        match kind.strip_prefix(PREFIX) {
            Some(k) => self.scripted(blow, k, ring),
            None => Some(self.random(blow)),
        }
    }

    fn scripted(&mut self, blow: Blow, kind: &str, ring: Ring) -> Option<Moves> {
        let find = |t: &[(&str, Pose, Pose)]| t.iter().find(|m| m.0 == kind).map(|m| (m.1, m.2));
        let lethal = ring.health <= 0.0;
        let (player, opponent) = if let Blow::Hit(_, judgement) = blow {
            let poor = matches!(judgement, Some(Judgement::Bad | Judgement::Shit)) && ring.health <= LOW_HEALTH;
            if poor && self.rng.chance(30.0) {
                (PunchHigh, UppercutPrep)
            } else {
                let (mut p, o) = match kind {
                    "taunt" => {
                        let ok = |anim: &str, cue: &[&str]| if cue.contains(&anim) { TauntForce } else { Idle };
                        (ok(ring.player_anim, Fakeout.anims(false)), ok(ring.opponent_anim, Cringe.anims(false)))
                    }
                    "reversefakeout" => (Cringe, Fakeout),
                    _ => find(&HIT)?,
                };
                if std::mem::take(&mut self.cant_uppercut) {
                    p = Block;
                }
                (p, o)
            }
        } else {
            // O oponente estava armando o gancho e o jogador errou.
            if ring.opponent_anim == "uppercutPrep" {
                return Some(self.moves(UppercutHit, Uppercut));
            }
            if lethal {
                return Some(self.moves(HitLow, PunchLow));
            }
            let (mut p, o) = match find(&MISS) {
                Some(m) => m,
                None => match kind {
                    "fakeout" => (HitHigh, Cringe),
                    "reversefakeout" => (Cringe, Fakeout),
                    _ => find(&HIT)?,
                },
            };
            if self.cant_uppercut {
                p = HitHigh;
            }
            self.cant_uppercut = kind == "picouppercutprep";
            (p, o)
        };
        Some(self.moves(player, opponent))
    }

    /// Um bate, o outro defende ou apanha. Nunca o mesmo golpe duas vezes seguidas.
    fn random(&mut self, blow: Blow) -> Moves {
        const PUNCHES: [&[&str]; 4] = [&["punchHigh1"], &["punchHigh2", "punchHigh1"], &["punchLow1"], &["punchLow2", "punchLow1"]];
        const DEFENSES: [&[&str]; 5] = [&["block"], &["dodge"], &["dodge2", "dodge"], &["hitHigh"], &["hitLow"]];
        const RARE: [&[&str]; 3] = [&["hitSpin", "hitHigh"], &["cringe", "hitHigh"], &["thisGuy", "block"]];
        let mut pick = |n: usize, slot: usize| {
            let mut i = self.rng.range(0, n as i64 - 1) as usize;
            if i == self.last[slot] {
                i = (i + 1) % n;
            }
            self.last[slot] = i;
            i
        };
        let (punch, defense) = (pick(PUNCHES.len(), 0), pick(DEFENSES.len(), 1));
        let low = punch >= 2;
        let mut reaction = if self.rng.chance(10.0) { RARE[self.rng.range(0, 2) as usize] } else { DEFENSES[defense] };
        if low {
            reaction = &["hitLow"];
        }
        let attacker = match blow {
            Blow::Hit(side, _) if self.rng.chance(50.0) => side,
            // Quem tinha a nota só se defende.
            Blow::Hit(side, _) => {
                reaction = if self.rng.chance(50.0) { &["block"] } else { &["dodge"] };
                other(side)
            }
            _ => {
                reaction = match (low, self.rng.chance(90.0)) {
                    (true, _) => &["hitLow"],
                    (_, true) => &["hitHigh"],
                    _ => &["hitSpin", "hitHigh"],
                };
                Side::Opponent
            }
        };
        let shake = match reaction[0] {
            "block" => Block.shake(),
            a if a.starts_with("hit") => HitHigh.shake(),
            _ => None,
        };
        let (player, opponent) = if attacker == Side::Player { (PUNCHES[punch], reaction) } else { (reaction, PUNCHES[punch]) };
        Moves { player, opponent, front: Some(attacker), shake }
    }

    fn moves(&mut self, player: Pose, opponent: Pose) -> Moves {
        let mut anims = |pose: Pose, who: usize| {
            if matches!(pose, PunchHigh | PunchLow) {
                self.second[who] = !self.second[who];
            }
            pose.anims(!self.second[who])
        };
        Moves {
            player: anims(player, 0),
            opponent: anims(opponent, 1),
            front: match (player.attacks(), opponent.attacks()) {
                (_, true) if !player.attacks() => Some(Side::Opponent),
                (true, _) => Some(Side::Player),
                _ => None,
            },
            shake: player.shake().or(opponent.shake()),
        }
    }
}

fn other(side: Side) -> Side {
    match side {
        Side::Player => Side::Opponent,
        Side::Opponent => Side::Player,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CALM: Ring = Ring { health: 1.0, player_anim: "idle", opponent_anim: "idle" };
    const SICK: Blow = Blow::Hit(Side::Player, Some(Judgement::Sick));

    #[test]
    fn each_note_kind_is_a_blow() {
        let mut f = Fight::new(3);
        let m = f.react(SICK, Some("weekend-1-punchlow"), CALM).unwrap();
        assert_eq!((m.player[0], m.opponent[0], m.front), ("punchLow1", "hitLow", Some(Side::Player)));
        assert_eq!(m.shake, Some((0.0025, 0.15)));
        let m = f.react(SICK, Some("weekend-1-punchhigh"), CALM).unwrap();
        assert_eq!(m.player[0], "punchHigh2", "alterna os braços");
        let m = f.react(SICK, Some("weekend-1-blockhigh"), CALM).unwrap();
        assert_eq!((m.player[0], m.opponent[0], m.front), ("block", "punchHigh1", Some(Side::Opponent)));
        let m = f.react(Blow::Miss, Some("weekend-1-blocklow"), CALM).unwrap();
        assert_eq!((m.player[0], m.opponent[0]), ("hitLow", "punchLow2"));
        for (kind, ..) in HIT.iter().chain(&MISS) {
            assert!(f.react(SICK, Some(&format!("{PREFIX}{kind}")), CALM).is_some(), "{kind}");
        }
        assert_eq!(f.react(SICK, None, CALM), None, "nota comum");
        assert_eq!(f.react(SICK, Some("weekend-1-outra"), CALM), None);
    }

    #[test]
    fn a_missed_uppercut_leaves_the_player_open() {
        let mut f = Fight::new(3);
        assert_eq!(f.react(Blow::Miss, Some("weekend-1-picouppercutprep"), CALM).unwrap().player[0], "punchHigh1");
        assert_eq!(f.react(SICK, Some("weekend-1-picouppercut"), CALM).unwrap().player[0], "block");
        assert_eq!(f.react(SICK, Some("weekend-1-picouppercut"), CALM).unwrap().player[0], "uppercut");
        let armed = Ring { opponent_anim: "uppercutPrep", ..CALM };
        assert_eq!(f.react(Blow::Miss, Some("weekend-1-punchlow"), armed).unwrap().player[0], "uppercutHit");
        let fooled = Ring { player_anim: "fakeout", opponent_anim: "cringe", ..CALM };
        assert_eq!(f.react(SICK, Some("weekend-1-taunt"), fooled).unwrap().opponent[0], "pissed");
        assert_eq!(f.react(SICK, Some("weekend-1-taunt"), CALM).unwrap().opponent[0], "idle");
    }

    #[test]
    fn other_kinds_trade_random_blows() {
        let mut f = Fight::new(11);
        let (mut player_front, mut last) = (0, "");
        for i in 0..400 {
            let side = if i % 2 == 0 { Side::Player } else { Side::Opponent };
            let m = f.react(Blow::Hit(side, None), Some("soco"), CALM).unwrap();
            let front = m.front.unwrap();
            let (hit, got) = if front == Side::Player { (m.player, m.opponent) } else { (m.opponent, m.player) };
            assert!(hit[0].starts_with("punch") && !got[0].starts_with("punch"));
            assert_ne!(hit[0], last, "nunca o mesmo golpe seguido");
            last = hit[0];
            player_front += (front == Side::Player) as i32;
        }
        assert!((120..280).contains(&player_front));
        let m = f.react(Blow::Miss, Some("soco"), CALM).unwrap();
        assert!(m.front == Some(Side::Opponent) && m.player[0].starts_with("hit"));
    }

    #[test]
    fn only_fighters_fight() {
        assert!(Fight::between(1, |_, _| true).is_some());
        assert!(Fight::between(1, |p, a| p || a != "block").is_none());
        assert!(Fight::between(1, |_, a| a == "idle").is_none());
    }
}
