//! Notas com tipo (`"k": "ugh"`): qual animação elas pedem, e que tipo tinha a nota de um evento do gameplay.
//!
//! No V-Slice cada personagem trata os tipos dele no `onNoteHit` do script. Ele não é executado: [`parse`] lê o
//! `switch (event.note.kind)` e a primeira animação de cada `case`, também dentro de uma função do próprio script.

use crate::chart::{Direction, Side};
use crate::rhythm::{GameEvent, Gameplay, NoteState};
use crate::script_entry::quoted;

/// O que o personagem faz numa nota de certo tipo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoteAnim {
    /// Toca esta animação no lugar de cantar.
    Play(String),
    /// Canta com este sufixo (`alt` -> `singLEFT-alt`).
    Suffix(String),
}

/// `(tipo, animação)` do script de `character`.
pub fn of_character(character: &str) -> Vec<(String, NoteAnim)> {
    crate::script_entry::character_script(character).map(|s| parse(&s)).unwrap_or_default()
}

pub fn parse(script: &str) -> Vec<(String, NoteAnim)> {
    let mut out = Vec::new();
    let Some((_, body)) = script.split_once("function onNoteHit(") else { return out };
    let body = &body[..body.find("function ").unwrap_or(body.len())];
    let mut waiting: Vec<String> = Vec::new();
    for line in body.lines().map(str::trim).filter(|l| !l.starts_with("//")) {
        if let Some(label) = line.strip_prefix("case ") {
            // `case "a", "b":` e dois `case` seguidos dividem o mesmo corpo.
            let mut rest = label;
            while let Some((kind, after)) = rest.find(['"', '\'']).and_then(|i| quoted(&rest[i..])) {
                waiting.push(kind.into());
                rest = after;
            }
        } else if line.starts_with("default") {
            waiting.clear();
        } else if let Some(anim) = anim_in(line).or_else(|| called(line).and_then(|f| anim_in_function(script, f))) {
            out.extend(waiting.drain(..).map(|k| (k, anim.clone())));
        } else if line.starts_with("return") || line.starts_with("break") {
            waiting.clear();
        }
    }
    out
}

/// As animações que o script de `character` toca numa nota e que nenhuma outra interrompe até acabarem.
pub fn held_by(character: &str) -> Vec<String> {
    crate::script_entry::character_script(character).map(|s| held(&s)).unwrap_or_default()
}

/// `playAnimation('hey', true, true)`: o terceiro valor é o `ignoreOther` do V-Slice, que segura as outras.
fn held(script: &str) -> Vec<String> {
    let Some((_, body)) = script.split_once("function onNoteHit(") else { return Vec::new() };
    let body = &body[..body.find("function ").unwrap_or(body.len())];
    let of = |line: &str| {
        let (name, rest) = quoted(line.split_once("playAnimation(")?.1.trim_start())?;
        let mut args = rest.split_once(')')?.0.split(',').skip(1).map(str::trim);
        (args.nth(1) == Some("true")).then(|| name.to_owned())
    };
    body.lines().map(str::trim).filter(|l| !l.starts_with("//")).filter_map(of).collect()
}

/// Animação constante que a linha toca.
fn anim_in(line: &str) -> Option<NoteAnim> {
    if let Some((_, args)) = line.split_once("playSingAnimation(") {
        let suffix = args.rsplit(',').next().and_then(|a| quoted(a.trim()))?.0;
        return Some(NoteAnim::Suffix(suffix.into()));
    }
    let (_, args) = line.split_once("playAnimation(")?;
    let (name, rest) = quoted(args.trim_start())?;
    // `'punch' + lado`: não é constante.
    rest.trim_start().starts_with([',', ')']).then(|| NoteAnim::Play(name.into()))
}

/// `playKickCanAnim();` -> `playKickCanAnim`.
fn called(line: &str) -> Option<&str> {
    let name = line.trim_start_matches("this.").strip_suffix("();")?;
    (!name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_')).then_some(name)
}

fn anim_in_function(script: &str, name: &str) -> Option<NoteAnim> {
    let (_, body) = script.split_once(&format!("function {name}("))?;
    let body = &body[..body.find("function ").unwrap_or(body.len())];
    body.lines().map(str::trim).filter(|l| !l.starts_with("//")).find_map(anim_in)
}

/// Tipo da nota que gerou `ev` em `song_ms`. `None` = nota comum ou evento sem nota.
pub fn kind_of<'a>(gameplay: &'a Gameplay, ev: &GameEvent, song_ms: f64) -> Option<&'a str> {
    let usual = if matches!(ev, GameEvent::OpponentHit { .. }) { Side::Opponent } else { Side::Player };
    kind_on(gameplay, ev, usual, song_ms)
}

/// [`kind_of`] para uma nota do lado `side`, que pode não ser o de sempre ([`Gameplay::take_sides`]).
pub fn kind_on<'a>(gameplay: &'a Gameplay, ev: &GameEvent, side: Side, song_ms: f64) -> Option<&'a str> {
    let notes = |side: Side, dir: Direction| gameplay.notes.iter().filter(move |n| n.note.side == side && n.note.direction == dir);
    let live = match *ev {
        GameEvent::PlayerHit { direction, diff_ms, .. } | GameEvent::TrapHit { direction, diff_ms } => {
            let trap = matches!(ev, GameEvent::TrapHit { .. });
            let at = song_ms + diff_ms;
            notes(side, direction)
                .filter(|n| n.traits.avoid == trap && !matches!(n.state, NoteState::Pending | NoteState::Passed))
                .min_by(|a, b| (a.note.time_ms - at).abs().total_cmp(&(b.note.time_ms - at).abs()))
        }
        GameEvent::PlayerMiss { direction } => notes(side, direction).rfind(|n| n.state == NoteState::Missed),
        GameEvent::OpponentHit { direction } => {
            notes(side, direction).rfind(|n| n.state != NoteState::Pending && n.note.time_ms <= song_ms)
        }
        GameEvent::SustainDropped { .. } | GameEvent::GhostMiss { .. } => None,
    };
    live?.note.kind.as_deref()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chart::Chart;
    use crate::rhythm::LaneInput;

    #[test]
    fn reads_the_note_switch() {
        let s = r#"class T extends C {
  function onNoteHit(event) {
    super.onNoteHit(event);
    switch (event.note.kind) {
      case "ugh":
        holdTimer = 0;
        this.playAnimation('ugh', true, true);
        return;
      case "a", "b":
        // this.playAnimation('nao');
        playCan();
      case "mom":
        this.playSingAnimation(event.note.noteData.getDirection(), false, 'alt');
        return;
      case "dir":
        this.playAnimation('punch' + postfix, true);
        return;
      default:
        this.playAnimation('outra', true);
    }
  }
  function playCan():Void { trace('x');
    this.playAnimation('kickCan', true, false);
  }
}"#;
        let play = |a: &str| NoteAnim::Play(a.into());
        let want = [("ugh", play("ugh")), ("a", play("kickCan")), ("b", play("kickCan")), ("mom", NoteAnim::Suffix("alt".into()))];
        assert_eq!(parse(s), want.map(|(k, a)| (k.to_string(), a)));
        assert!(parse("").is_empty() && parse("function onNoteHit(").is_empty());
    }

    #[test]
    fn only_the_third_argument_holds_a_pose() {
        let s = "function onNoteHit(e) { switch (k) { case 'hey':\n this.playAnimation('hey', true, true);\n case 'b':\n this.playAnimation('b', true);\n // playAnimation('c', true, true);\n case 'd':\n playAnimation('d', true, false);\n } }";
        assert_eq!(held(s), ["hey"]);
        assert!(held("").is_empty());
    }

    #[test]
    fn finds_the_kind_of_each_event() {
        let meta = r#"{"songName":"T","timeChanges":[{"t":0,"bpm":100}],"playData":{"characters":{"player":"bf","opponent":"dad"},"stage":"x"}}"#;
        let notes = r#"{"scrollSpeed":{"normal":1},"events":[],"notes":{"normal":[
            {"t":1000,"d":0,"k":"a"},{"t":1100,"d":0,"k":"b"},{"t":1000,"d":4,"k":"op"},{"t":2000,"d":1},{"t":2000,"d":2,"k":"c"}]}}"#;
        let c = Chart::from_vslice(notes, meta, None).unwrap();
        let mut g = Gameplay::new(&c);
        let mut seen = Vec::new();
        for i in 0..150 {
            let t = i as f64 * 20.0;
            let mut l = LaneInput::default();
            l.pressed[0] = i == 50 || i == 54;
            for e in g.update(t, &l) {
                seen.push(kind_of(&g, &e, t).map(str::to_owned));
            }
        }
        let s = |k: &str| Some(k.to_string());
        assert_eq!(seen, [s("op"), s("a"), s("b"), None, s("c")]);
    }
}
