//! Em que trechos da música cada prop e cada personagem aparece, pelas mudanças com hora marcada que os scripts deixaram. É o que
//! diz ao [`Residency`](crate::gfx::stream::Residency) o que precisa estar na placa.

use crate::gfx::stream::{intersect, merge, Span};
use crate::stage_setup::{Change, Cue, Repeat, StageSetup};
use std::collections::HashMap;

/// A música inteira, contagem e fim incluídos.
pub const ALWAYS: Span = (f64::NEG_INFINITY, f64::INFINITY);
/// A hora de uma troca que depende de quem joga.
pub const ANY_TIME: f64 = f64::INFINITY;
/// Opacidade que ainda pinta alguma coisa (1 de 255 arredonda para zero abaixo disto).
const SEEN: f32 = 0.5 / 255.0;

/// Trechos em que uma opacidade que começa em `first` fica acima de zero. `pick`: a opacidade a que uma mudança leva.
fn visible(first: f32, cues: &[Cue], pick: impl Fn(&Change) -> Option<f32>) -> Vec<Span> {
    let mut out = Vec::new();
    let mut since = (first > SEEN).then_some(f64::NEG_INFINITY);
    for c in cues {
        let Some(a) = pick(&c.change) else { continue };
        let back = c.repeat != Repeat::Once;
        if a > SEEN || back {
            since.get_or_insert(c.at_ms);
        } else if let Some(from) = since.take() {
            // Um sumiço aos poucos ainda se vê até o fim dele.
            out.push((from, c.at_ms + f64::from(c.seconds) * 1000.0));
        }
    }
    out.extend(since.map(|f| (f, f64::INFINITY)));
    merge(out)
}

/// Um por prop, na ordem deles.
pub fn props(s: &StageSetup) -> Vec<Vec<Span>> {
    // Uma passada só: há cenários com milhares de mudanças e centenas de props.
    let mut of: Vec<Vec<Cue>> = vec![Vec::new(); s.props.len()];
    for c in &s.cues {
        if let Change::PropAlpha(i, _) = c.change
            && let Some(l) = of.get_mut(i)
        {
            l.push(c.clone());
        }
    }
    s.props.iter().zip(&of).map(|(p, cues)| visible(p.alpha, cues, |c| if let Change::PropAlpha(_, a) = c { Some(*a) } else { None })).collect()
}

/// Quando o lugar `who` se vê.
pub fn slot(who: usize, cues: &[Cue]) -> Vec<Span> {
    visible(1.0, cues, |c| if let Change::CharAlpha(w, a) = c { (*w == who).then_some(*a) } else { None })
}

/// De quem é o lugar em cada trecho: `first` começa, e cada `(quando, id)` o troca. Os ids saem em minúsculas. `seen`: quando o
/// lugar se vê. Uma troca em [`ANY_TIME`] pode vir a qualquer hora: ele fica à mão a música inteira.
pub fn cast(first: &str, swaps: &[(f64, String)], seen: &[Span]) -> HashMap<String, Vec<Span>> {
    let (whenever, mut swaps): (Vec<_>, Vec<_>) = swaps.iter().partition(|s| s.0 == ANY_TIME);
    swaps.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out: HashMap<String, Vec<Span>> = HashMap::new();
    let (mut now, mut since) = (first.trim().to_lowercase(), f64::NEG_INFINITY);
    for (at, id) in swaps {
        let id = id.trim().to_lowercase();
        if id != now {
            out.entry(std::mem::replace(&mut now, id)).or_default().push((since, *at));
            since = *at;
        }
    }
    out.entry(now).or_default().push((since, f64::INFINITY));
    let mut out: HashMap<String, Vec<Span>> = out.into_iter().map(|(id, s)| (id, intersect(&s, seen))).collect();
    out.extend(whenever.into_iter().map(|w| (w.1.trim().to_lowercase(), vec![ALWAYS])));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lua_runtime::BEFORE_MS;
    use crate::scene::Ease;
    use crate::stage_setup::{SetupProp, GIRLFRIEND, OPPONENT};

    fn cue(at_ms: f64, seconds: f32, change: Change) -> Cue {
        Cue { at_ms, seconds, ease: Ease::Linear, repeat: Repeat::Once, from: None, change }
    }

    const START: f64 = f64::NEG_INFINITY;
    const END: f64 = f64::INFINITY;

    #[test]
    fn each_act_only_asks_for_its_own_layers() {
        let prop = |alpha| SetupProp { alpha, ..SetupProp::blank() };
        let s = StageSetup {
            props: vec![prop(1.0), prop(0.0), prop(0.0), prop(1.0)],
            cues: vec![
                cue(1000.0, 0.0, Change::PropAlpha(0, 0.0)),
                cue(1000.0, 0.0, Change::PropAlpha(1, 1.0)),
                // Um "quase zero" do Flixel não conta como visível.
                cue(1500.0, 0.0, Change::PropAlpha(2, 0.000_01)),
                cue(5000.0, 2.0, Change::PropAlpha(1, 0.0)),
                cue(9000.0, 0.0, Change::PropAlpha(1, 0.5)),
                cue(9500.0, 0.0, Change::PropAlpha(77, 0.5)),
            ],
            ..Default::default()
        };
        assert_eq!(props(&s), [vec![(START, 1000.0)], vec![(1000.0, 7000.0), (9000.0, END)], vec![], vec![(START, END)]]);
    }

    #[test]
    fn a_character_is_needed_while_in_the_slot_and_seen() {
        let cues = [cue(BEFORE_MS, 0.0, Change::CharAlpha(GIRLFRIEND, 0.0)), cue(300.0, 0.0, Change::CharAlpha(OPPONENT, 0.0)), cue(400.0, 0.0, Change::CharAlpha(OPPONENT, 1.0))];
        assert_eq!(slot(GIRLFRIEND, &cues), [(START, BEFORE_MS)], "escondida a música inteira");
        let c = cast("Mario", &[(100.0, "omega".into()), (200.0, "MARIO".into()), (500.0, "gx ".into())], &slot(OPPONENT, &cues));
        assert_eq!(c["mario"], [(START, 100.0), (200.0, 300.0), (400.0, 500.0)]);
        assert_eq!((c["omega"].as_slice(), c["gx"].as_slice()), (&[(100.0, 200.0)][..], &[(500.0, END)][..]));
        assert_eq!(cast("a", &[], &[ALWAYS])["a"], [ALWAYS]);
        let c = cast("a", &[(9.0, "b".into()), (ANY_TIME, "Ferido".into())], &[(0.0, 20.0)]);
        assert_eq!((c["a"].as_slice(), c["b"].as_slice(), c["ferido"].as_slice()), (&[(0.0, 9.0)][..], &[(9.0, 20.0)][..], &[ALWAYS][..]));
    }
}
