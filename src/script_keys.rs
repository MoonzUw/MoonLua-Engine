//! Teclas para os scripts dos mods (`FlxG.keys`, `controls`).
//!
//! Só chega a um script o que o texto dele pergunta ([`Asked::of`]): as outras teclas ficam na engine. As que mandam na partida (Enter,
//! Esc, Backspace, R, F1 e F11) nunca são repassadas. O laço do jogo não espera por ninguém: [`Taps`] vai junto do estado da partida
//! ([`crate::stage_setup::live`]), e um aperto que não coube num quadro vai no seguinte.

use std::collections::BTreeSet;

/// Nomes do `FlxKey`. A posição é o bit de [`Keys`].
const NAMES: [&str; 78] = [
    "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P", "Q", "R", "S", "T", "U", "V", "W", "X", "Y", "Z", "ZERO", "ONE", "TWO",
    "THREE", "FOUR", "FIVE", "SIX", "SEVEN", "EIGHT", "NINE", "SPACE", "TAB", "SHIFT", "CONTROL", "ALT", "LEFT", "DOWN", "UP", "RIGHT", "HOME", "END",
    "PAGEUP", "PAGEDOWN", "INSERT", "DELETE", "MINUS", "PLUS", "COMMA", "PERIOD", "SLASH", "BACKSLASH", "SEMICOLON", "QUOTE", "LBRACKET", "RBRACKET",
    "GRAVEACCENT", "CAPSLOCK", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F12", "ENTER", "ESCAPE", "BACKSPACE", "F1", "F11",
];
/// As últimas da lista e o R são da engine.
const FIRST_OWN: usize = 73;
const R: usize = 17;

/// Um conjunto de teclas.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Keys(u128);

impl Keys {
    pub const NONE: Self = Self(0);

    fn bit(i: usize) -> Self {
        Self(1 << i)
    }

    /// Pelo nome do `FlxKey`, em qualquer caixa. Vazio = não se conhece.
    pub fn named(name: &str) -> Self {
        let digit = |c: &str| c.parse::<usize>().ok().filter(|_| c.len() == 1).map(|d| 26 + d);
        digit(name).or_else(|| NAMES.iter().position(|n| n.eq_ignore_ascii_case(name))).map_or(Self::NONE, Self::bit)
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub fn has(self, o: Self) -> bool {
        self.0 & o.0 != 0
    }

    pub fn and(self, o: Self) -> Self {
        Self(self.0 | o.0)
    }

    pub fn only(self, o: Self) -> Self {
        Self(self.0 & o.0)
    }

    pub fn without(self, o: Self) -> Self {
        Self(self.0 & !o.0)
    }

    /// As que a engine não divide com ninguém.
    pub fn engine() -> Self {
        (FIRST_OWN..NAMES.len()).fold(Self::bit(R), |k, i| k.and(Self::bit(i)))
    }

    /// Todas as que um script pode receber.
    pub fn shared() -> Self {
        Self((1 << NAMES.len()) - 1).without(Self::engine())
    }

    /// O nome da primeira.
    pub fn first(self) -> Option<&'static str> {
        NAMES.get(self.0.trailing_zeros() as usize).copied()
    }

    pub fn names(self) -> impl Iterator<Item = &'static str> {
        NAMES.iter().enumerate().filter(move |(i, _)| self.0 & (1 << i) != 0).map(|(_, n)| *n)
    }

    /// As teclas de uma ação da Codename (`LEFT_P`, `NOTE_UP`, `ACCEPT`), com as setas e o WASD da engine. Um nome que o mod inventou
    /// (`mechanic`) é a tecla da mecânica: a barra de espaço.
    fn of_control(name: &str) -> Self {
        let n = name.to_uppercase();
        let base = n.trim_end_matches("_P").trim_end_matches("_R").trim_start_matches("NOTE_");
        let pair = |a: &str, b: &str| Self::named(a).and(Self::named(b));
        match base {
            "LEFT" => pair("LEFT", "A"),
            "DOWN" => pair("DOWN", "S"),
            "UP" => pair("UP", "W"),
            "RIGHT" => pair("RIGHT", "D"),
            "ACCEPT" => pair("ENTER", "SPACE"),
            "BACK" => pair("ESCAPE", "BACKSPACE"),
            "PAUSE" => Self::named("ENTER"),
            "RESET" => Self::named("R"),
            "SWITCHMOD" => Self::named("TAB"),
            _ => Self::named("SPACE"),
        }
    }
}

/// O teclado num quadro.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Taps {
    pub down: Keys,
    /// Apertadas e soltas neste quadro.
    pub hit: Keys,
    pub up: Keys,
}

impl Taps {
    pub const NONE: Self = Self { down: Keys::NONE, hit: Keys::NONE, up: Keys::NONE };

    /// Este quadro com o que sobrou do anterior.
    pub fn after(self, old: Self) -> Self {
        Self { down: self.down, hit: self.hit.and(old.hit), up: self.up.and(old.up) }
    }

    pub fn only(self, k: Keys) -> Self {
        Self { down: self.down.only(k), hit: self.hit.only(k), up: self.up.only(k) }
    }

    /// `FlxG.keys.<when>`: `justPressed`, `pressed`, `justReleased`.
    pub fn state(&self, when: &str) -> Option<Keys> {
        match when {
            "justPressed" => Some(self.hit),
            // Um toque mais curto que um quadro também conta como apertada.
            "pressed" => Some(self.down.and(self.hit)),
            "justReleased" => Some(self.up),
            _ => None,
        }
    }

    /// `controls.<name>`: `LEFT` = segurada, `LEFT_P` = apertada agora, `LEFT_R` = solta agora. `ACCEPT` e companhia são do aperto.
    pub fn control(&self, name: &str) -> bool {
        let keys = Keys::of_control(name);
        let once = ["ACCEPT", "BACK", "PAUSE", "RESET"].contains(&name);
        let state = if once || name.ends_with("_P") { self.hit } else if name.ends_with("_R") { self.up } else { self.down.and(self.hit) };
        state.has(keys)
    }
}

/// O que o texto de um script pergunta ao teclado.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Asked {
    pub keys: Keys,
    /// Nomes que não se conhecem.
    pub unknown: BTreeSet<String>,
}

/// Onde começa e acaba o corpo de cada função de `text`.
fn bodies(text: &str) -> Vec<(&str, std::ops::Range<usize>)> {
    let mut out = Vec::new();
    for (i, _) in text.match_indices("function ") {
        let rest = &text[i + 9..];
        let name = rest.split(|c: char| !c.is_alphanumeric() && c != '_').next().unwrap_or_default();
        let Some(args) = rest.find('(') else { continue };
        // Fim dos parênteses dos argumentos, para um `{}` dentro deles não valer como corpo.
        let mut depth = 0;
        let Some(close) = rest[args..].char_indices().find_map(|(k, c)| {
            depth += i32::from(c == '(') - i32::from(c == ')');
            (depth == 0).then_some(args + k)
        }) else { continue };
        let from = i + 9 + close + 1;
        let tail = &text[from..];
        let first = tail.find(|c: char| !c.is_whitespace()).unwrap_or(0);
        let end = if tail[first..].starts_with('{') {
            let mut depth = 0;
            tail.char_indices().find_map(|(k, c)| {
                depth += i32::from(c == '{') - i32::from(c == '}');
                (depth == 0 && c == '}').then_some(k + 1)
            })
        } else {
            tail.find(';').map(|k| k + 1)
        };
        out.push((name, from..from + end.unwrap_or(tail.len())));
    }
    out
}

/// `text` sem os comentários de linha (o que está dentro de aspas fica como está).
pub fn bare(text: &str) -> String {
    let line = |l: &str| {
        let mut quote = None;
        let mut last = ' ';
        for (i, c) in l.char_indices() {
            match quote {
                Some(q) if c == q && last != '\\' => quote = None,
                Some(_) => {}
                None if c == '"' || c == '\'' => quote = Some(c),
                None if c == '/' && last == '/' => return l[..i - 1].to_owned(),
                None => {}
            }
            last = c;
        }
        l.to_owned()
    };
    text.lines().map(line).collect::<Vec<_>>().join("\n")
}

/// O nome que começa em `s`.
fn word(s: &str) -> &str {
    s.split(|c: char| !c.is_alphanumeric() && c != '_').next().unwrap_or_default()
}

impl Asked {
    /// O que `text` pergunta fora das funções que `covered` diz que uma mecânica da engine já faz. `covered(função, corpo)`.
    pub fn of(text: &str, covered: &dyn Fn(&str, &str) -> bool) -> Self {
        let text = bare(text);
        let done: Vec<std::ops::Range<usize>> = bodies(&text).into_iter().filter(|(n, r)| covered(n, &text[r.clone()])).map(|b| b.1).collect();
        let mut out = Self::default();
        let mut ask = |name: &str| {
            let k = Keys::named(name);
            if k.is_empty() && !name.is_empty() && !["NONE", "ANY"].contains(&name) {
                out.unknown.insert(name.to_owned());
            }
            out.keys = out.keys.and(if name == "ANY" { Keys::shared() } else { k });
        };
        let live = |i: usize| !done.iter().any(|r| r.contains(&i));
        for (i, m) in text.match_indices("FlxG.keys.").filter(|(i, _)| live(*i)) {
            let rest = &text[i + m.len()..];
            let what = word(rest);
            let after = &rest[what.len()..];
            match what {
                "justPressed" | "pressed" | "justReleased" => ask(word(after.trim_start_matches('.'))),
                "anyJustPressed" | "anyPressed" | "anyJustReleased" | "checkStatus" => {
                    let args = after.split_once('(').map_or("", |a| a.1.split(')').next().unwrap_or_default());
                    args.split([',', '[', ']', '|']).map(|a| a.trim().trim_matches(['"', '\'']).trim_start_matches("FlxKey.")).filter(|a| !a.is_empty()).for_each(&mut ask);
                }
                "firstJustPressed" | "firstPressed" | "firstJustReleased" => ask("ANY"),
                _ => {}
            }
        }
        for (i, m) in text.match_indices("controls.").filter(|(i, _)| live(*i)) {
            // `extraControls.x` é outra coisa.
            if text[..i].chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_') {
                continue;
            }
            let rest = &text[i + m.len()..];
            let what = word(rest);
            let name = if what.starts_with("get") { rest.split(['"', '\'']).nth(1).unwrap_or("mechanic") } else { what };
            if !name.is_empty() {
                out.keys = out.keys.and(Keys::of_control(name));
            }
        }
        out
    }
}

/// Os ganchos de `text` que rodam por conta do teclado: `stepHit`, `beatHit` e `measureHit` que leem o que o `update()` muda, ou que
/// chamam uma função que ele também chama. Quem aperta muda o que eles fazem, então não podem ser decididos na carga.
pub fn hooks_of_keys(text: &str) -> Vec<&'static str> {
    let text = bare(text);
    let all = bodies(&text);
    let frame: String = all.iter().filter(|b| ["update", "postUpdate"].contains(&b.0)).map(|b| &text[b.1.clone()]).collect();
    let has = |body: &str, name: &str| {
        let edge = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric() && c != '_' && c != '.');
        body.match_indices(name).any(|(i, _)| edge(body[..i].chars().next_back()) && body[i + name.len()..].chars().next().is_none_or(|c| !c.is_alphanumeric() && c != '_'))
    };
    // Variáveis do script que o quadro muda, e funções que ele chama ou entrega a um temporizador.
    let mut touched: Vec<&str> = Vec::new();
    for l in text.lines() {
        let l = l.trim_start().trim_start_matches("public ").trim_start_matches("static ");
        if let Some(name) = l.strip_prefix("var ").map(word) {
            let set = frame.match_indices(name).any(|(i, _)| {
                let after = frame[i + name.len()..].trim_start();
                let alone = !frame[..i].ends_with(|c: char| c.is_alphanumeric() || c == '_' || c == '.');
                alone && (["++", "--", "+=", "-=", "*=", "/="].iter().any(|o| after.starts_with(o)) || after.starts_with('=') && !after.starts_with("=="))
            });
            if set {
                touched.push(name);
            }
        }
    }
    touched.extend(all.iter().map(|b| b.0).filter(|n| !["update", "postUpdate", "new", ""].contains(n) && has(&frame, n)));
    let hook = |h: &str| all.iter().any(|b| b.0 == h && touched.iter().any(|t| has(&text[b.1.clone()], t)));
    ["stepHit", "beatHit", "measureHit"].into_iter().filter(|h| hook(h)).collect()
}

/// Palavras que um quadro só pergunta com alguém jogando.
const OF_THE_MATCH: [&str; 3] = ["health", "songMisses", "songScore"];

/// Os ganchos de um script do NightmareVision que dependem de quem joga, pelos nomes com que são chamados: o acerto e o erro, o quadro
/// e as batidas que usam o que eles mudam, e, com `keyed`, os que usam o que uma tecla mudou.
///
/// O quadro que só pergunta teclas fica também na carga: sem ninguém apertar, ela segue o caminho em que o script desiste de esperar.
pub fn hooks_of_night(text: &str, keyed: bool) -> Vec<&'static str> {
    const MATCH: [&str; 2] = ["goodNoteHit", "noteMiss"];
    const FRAMES: [(&str, &str); 2] = [("onUpdate", "update"), ("onUpdatePost", "postUpdate")];
    const BEATS: [(&str, &str); 3] = [("onStepHit", "stepHit"), ("onBeatHit", "beatHit"), ("onSectionHit", "measureHit")];
    let text = bare(text);
    let all = bodies(&text);
    let body = |name: &str| all.iter().filter(|b| b.0 == name).map(|b| &text[b.1.clone()]).collect::<String>();
    let mentions = |body: &str, names: &[&str]| names.iter().any(|n| {
        let part = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
        body.match_indices(n).any(|(i, _)| !part(body[..i].chars().next_back()) && !part(body[i + n.len()..].chars().next()))
    });
    let vars: Vec<&str> = text.lines().filter_map(|l| l.strip_prefix("var ").map(word)).filter(|n| !n.is_empty()).collect();
    // As variáveis do script a que `body` dá um valor.
    let sets = |body: &str| -> Vec<&str> {
        let set = |name: &str| body.match_indices(name).any(|(i, _)| {
            let alone = !body[..i].ends_with(|c: char| c.is_alphanumeric() || c == '_' || c == '.');
            let after = body[i + name.len()..].trim_start();
            let given = after.starts_with('=') && !after.starts_with("==");
            alone && (given || [".push(", "++", "--", "+=", "-=", "*=", "/="].iter().any(|o| after.starts_with(o)))
        });
        vars.iter().copied().filter(|n| set(n)).collect()
    };
    let mut out: Vec<&'static str> = MATCH.into_iter().filter(|n| !body(n).is_empty()).collect();
    let felt = sets(&MATCH.map(body).concat());
    let asks = |b: &str| b.contains("FlxG.keys.") || b.contains("controls.");
    for (theirs, ours) in FRAMES {
        let b = body(theirs);
        if mentions(&b, &felt) || mentions(&b, &OF_THE_MATCH) && !asks(&b) {
            out.push(ours);
        }
    }
    let pressed = if keyed { sets(&FRAMES.map(|f| body(f.0)).into_iter().filter(|b| asks(b)).collect::<String>()) } else { Vec::new() };
    for (theirs, ours) in BEATS {
        let b = body(theirs);
        if mentions(&b, &felt) || mentions(&b, &pressed) {
            out.push(ours);
        }
    }
    out
}

/// As teclas do macroquad de agora: seguradas e apertadas.
pub fn from_macroquad() -> Taps {
    use macroquad::prelude::{is_key_down, is_key_pressed, is_key_released, KeyCode as K};
    const MAP: [(K, &str); 75] = [
        (K::A, "A"), (K::B, "B"), (K::C, "C"), (K::D, "D"), (K::E, "E"), (K::F, "F"), (K::G, "G"), (K::H, "H"), (K::I, "I"), (K::J, "J"), (K::K, "K"),
        (K::L, "L"), (K::M, "M"), (K::N, "N"), (K::O, "O"), (K::P, "P"), (K::Q, "Q"), (K::S, "S"), (K::T, "T"), (K::U, "U"), (K::V, "V"), (K::W, "W"),
        (K::X, "X"), (K::Y, "Y"), (K::Z, "Z"), (K::Key0, "0"), (K::Key1, "1"), (K::Key2, "2"), (K::Key3, "3"), (K::Key4, "4"), (K::Key5, "5"),
        (K::Key6, "6"), (K::Key7, "7"), (K::Key8, "8"), (K::Key9, "9"), (K::Space, "SPACE"), (K::Tab, "TAB"), (K::LeftShift, "SHIFT"),
        (K::RightShift, "SHIFT"), (K::LeftControl, "CONTROL"), (K::RightControl, "CONTROL"), (K::LeftAlt, "ALT"), (K::RightAlt, "ALT"), (K::Left, "LEFT"),
        (K::Down, "DOWN"), (K::Up, "UP"), (K::Right, "RIGHT"), (K::Home, "HOME"), (K::End, "END"), (K::PageUp, "PAGEUP"), (K::PageDown, "PAGEDOWN"),
        (K::Insert, "INSERT"), (K::Delete, "DELETE"), (K::Minus, "MINUS"), (K::Equal, "PLUS"), (K::Comma, "COMMA"), (K::Period, "PERIOD"),
        (K::Slash, "SLASH"), (K::Backslash, "BACKSLASH"), (K::Semicolon, "SEMICOLON"), (K::Apostrophe, "QUOTE"), (K::LeftBracket, "LBRACKET"),
        (K::RightBracket, "RBRACKET"), (K::GraveAccent, "GRAVEACCENT"), (K::CapsLock, "CAPSLOCK"), (K::F2, "F2"), (K::F3, "F3"), (K::F4, "F4"),
        (K::F5, "F5"), (K::F6, "F6"), (K::F7, "F7"), (K::F8, "F8"), (K::F9, "F9"), (K::F10, "F10"), (K::F12, "F12"),
    ];
    let mut t = Taps::default();
    for (k, name) in MAP {
        for (on, set) in [(is_key_down(k), &mut t.down), (is_key_pressed(k), &mut t.hit), (is_key_released(k), &mut t.up)] {
            if on {
                *set = set.and(Keys::named(name));
            }
        }
    }
    t
}

/// A tecla física do winit.
#[cfg(feature = "wgpu-backend")]
pub fn of_winit(key: winit::keyboard::KeyCode) -> Keys {
    use winit::keyboard::KeyCode as K;
    let name = match key {
        K::ShiftLeft | K::ShiftRight => "SHIFT",
        K::ControlLeft | K::ControlRight => "CONTROL",
        K::AltLeft | K::AltRight => "ALT",
        K::ArrowLeft => "LEFT",
        K::ArrowDown => "DOWN",
        K::ArrowUp => "UP",
        K::ArrowRight => "RIGHT",
        K::Equal => "PLUS",
        K::BracketLeft => "LBRACKET",
        K::BracketRight => "RBRACKET",
        K::Backquote => "GRAVEACCENT",
        // `KeyA`, `Digit1`, `Space`, `F5`: o nome é o próprio.
        k => {
            let full = format!("{k:?}");
            return Keys::named(full.strip_prefix("Key").or(full.strip_prefix("Digit")).unwrap_or(&full));
        }
    };
    Keys::named(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(text: &str) -> Asked {
        Asked::of(text, &|_, _| false)
    }

    #[test]
    fn a_script_gets_only_the_keys_its_text_asks_for() {
        let a = asked("function update() {\n // FlxG.keys.justPressed.Q\n if (FlxG.keys.justPressed.TAB || FlxG.keys.pressed.SHIFT) x(); if (FlxG.keys.anyJustPressed([FlxKey.ONE, 'Z'])) y(); }");
        assert_eq!(a.keys.names().collect::<Vec<_>>(), ["Z", "ONE", "TAB", "SHIFT"]);
        assert!(a.unknown.is_empty());
        assert_eq!(asked("FlxG.keys.pressed.PRTSCR").unknown.into_iter().collect::<Vec<_>>(), ["PRTSCR"]);
        let c = asked("if (controls.LEFT_P || controls.getJustPressed('mechanic')) a(); extraControls.UP;");
        assert_eq!(c.keys.names().collect::<Vec<_>>(), ["A", "SPACE", "LEFT"]);
        assert_eq!(asked("var url = 'http://a'; FlxG.keys.pressed.B").keys, Keys::named("b"), "as aspas não são comentário");
    }

    #[test]
    fn what_a_mechanic_already_does_is_not_asked() {
        let text = "function frio(e) { if (FlxG.keys.justPressed.SPACE) { a(); } }\nfunction update(e) return frio(e);";
        assert!(Asked::of(text, &|name, _| name == "frio").keys.is_empty());
        assert_eq!(asked(text).keys, Keys::named("SPACE"));
    }

    #[test]
    fn the_engine_keeps_its_own_keys() {
        for k in ["ENTER", "escape", "BACKSPACE", "R", "F1", "F11"] {
            assert!(Keys::engine().has(Keys::named(k)) && !Keys::shared().has(Keys::named(k)), "{k}");
        }
        assert!(Keys::shared().has(Keys::named("TAB")) && Keys::named("").is_empty());
        assert_eq!((Keys::named("7"), Keys::named("SEVEN").first()), (Keys::named("SEVEN"), Some("SEVEN")));
    }

    #[test]
    fn a_tap_that_did_not_fit_goes_with_the_next_frame() {
        let tab = Keys::named("TAB");
        let lost = Taps { hit: tab, up: tab, ..Taps::default() };
        let next = Taps::default().after(lost);
        assert_eq!((next.hit, next.up, next.down), (tab, tab, Keys::NONE));
        assert!(next.state("justPressed").unwrap().has(tab) && next.state("pressed").unwrap().has(tab));
        let left = Taps { down: Keys::named("A"), ..Taps::default() };
        assert_eq!([left.control("LEFT"), left.control("LEFT_P"), left.control("NOTE_LEFT"), left.control("RIGHT")], [true, false, true, false]);
    }

    #[test]
    fn hooks_that_share_state_with_the_keys_are_found() {
        let text = "var n = 0; \nvar outro = 1;\nfunction update() { if (FlxG.keys.justPressed.TAB) { n++; new FlxTimer().start(0.1, vira); } }\nfunction vira() {}\nfunction measureHit(m) { if (n < 3) vira(); }\nfunction beatHit(b) { outro = b; }\nfunction stepHit(s) vira();";
        assert_eq!(hooks_of_keys(text), ["stepHit", "measureHit"]);
        assert!(hooks_of_keys("function update() {} function beatHit(b) { x(); }").is_empty());
    }

    #[test]
    fn a_nightmare_hook_goes_live_only_when_the_match_reaches_it() {
        let drain = "var acido = 0;\nfunction goodNoteHit(n) { acido += 1; }\nfunction onUpdate(d) { game.health -= acido * d; }\nfunction onBeatHit() { nuvem.play(); }";
        assert_eq!(hooks_of_night(drain, false), ["goodNoteHit", "update"]);
        let dodge = "var fugiu = true;\nfunction onUpdate(d) { if (FlxG.keys.justPressed.SPACE) fugiu = true; }\nfunction onBeatHit() { if (!fugiu) game.health -= 1; }";
        assert_eq!(hooks_of_night(dodge, true), ["beatHit"], "o quadro que só pergunta teclas também anda na carga");
        assert!(hooks_of_night("var x = 0;\nfunction onUpdate(d) { x += d; healthBar.y = 1; }\nfunction onBeatHit() { x = 0; }", false).is_empty());
        assert_eq!(hooks_of_night("function onUpdate(d) { overlay.alpha = 1 - game.health; }", false), ["update"]);
        assert!(hooks_of_night("", true).is_empty());
    }
}
