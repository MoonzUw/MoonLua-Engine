//! Tela de título de um mod: um módulo que, quando a tela aberta é a `TitleState`, põe os sprites dele por cima
//! (`state.add(...)`). O módulo roda no mesmo mundo de faz de conta da montagem, com uma `TitleState` de mentira que já passou da
//! abertura. Sem um módulo assim, ou se ele não puser nada, `None`: vale a tela comum.

use super::*;

#[derive(Debug, Clone, PartialEq)]
pub struct TitleScreen {
    pub props: Vec<SetupProp>,
    /// Em ms desde que ela abre.
    pub cues: Vec<Cue>,
}

const CLASS: &str = "TitleState";
/// Quanto dela é acompanhado: o resto são laços.
const SPAN: f64 = 20_000.0;

/// `scripts`: os módulos de um mod.
pub fn title(scripts: &[String], art: &dyn Art) -> Option<TitleScreen> {
    scripts.iter().filter(|s| s.contains(CLASS) && s.contains("Module")).find_map(|s| of_module(s, art))
}

fn of_module(script: &str, art: &dyn Art) -> Option<TitleScreen> {
    let class = Class::parse(script).filter(|c| c.funcs.contains_key("onUpdate"))?;
    let mut w = World::new(art, None, "", 1.0, &Cast::default());
    let kind = w.object(Kind::Plain, vec![("class", text(CLASS))]);
    w.globals.insert(CLASS, Value::Obj(kind));
    // `add` de quem não é o `PlayState`: os sprites são da própria tela.
    let state = w.object(Kind::Death, vec![("class", text(CLASS)), ("skippedIntro", Value::Bool(true)), ("initialized", Value::Bool(true))]);
    let m = w.script(class);
    w.init_vars();
    w.now = Some(0.0);
    let e = Value::Obj(w.object(Kind::Plain, vec![("targetState", Value::Obj(state)), ("elapsed", Num(1.0 / 60.0))]));
    for call in ["onStateChangeEnd", "onUpdate"] {
        w.budget = BUDGET;
        w.call_script(m, call, vec![e.clone()]);
    }
    let (mut entries, mut cues) = (Vec::new(), Vec::new());
    let empty = Shot::take(&w, &entries, None);
    let before = settle(&mut w, &mut entries, empty, None, &mut cues);
    // Quem recomeça a animação no beat.
    let count = |w: &World| -> Vec<u32> { entries.iter().map(|e| w.sprite_of(e.id).map_or(0, |s| s.plays)).collect() };
    let first = count(&w);
    let beat = w.event(1);
    w.quietly(|w| w.call_script(m, "onBeatHit", vec![beat]));
    let bumped: Vec<bool> = count(&w).iter().zip(&first).map(|(a, b)| a > b).collect();
    // A conta de vezes do beat não é da linha do tempo.
    let before = Shot { props: Shot::take(&w, &entries, None).props, ..before };
    let (rest, _) = timeline(&mut w, None, &[], &Conductor::from_changes(Vec::new()), (0.0, SPAN), &mut entries, before, &mut Watch::nothing());
    cues.extend(rest);
    cues.retain(|c| matches!(c.change, Change::PropPos(..) | Change::PropAlpha(..) | Change::PropAngle(..) | Change::PropPlay(..)));
    // Quem dança tem o relógio do beat; o resto toca desde o começo.
    cues.retain(|c| !matches!(c.change, Change::PropPlay(i, ..) if bumped.get(i) == Some(&true)));
    for (e, bumps) in entries.iter_mut().zip(bumped) {
        e.prop.screen = true;
        e.prop.dance_every = if bumps { 1.0 } else { 0.0 };
    }
    let props = shown_props(entries, &mut [&mut cues], &mut Moves::default());
    // Um fundo liso sozinho não é uma tela.
    props.iter().any(|p| !p.image.is_empty()).then_some(TitleScreen { props, cues })
}
