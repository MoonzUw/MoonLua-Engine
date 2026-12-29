//! Qual animação um personagem toca de verdade: o `playAnimation` do script dele pode trocar o nome que o jogo pediu (`singLEFT`
//! -> `singLEFT` + uma expressão, ou outra pose num trecho da música) e pode continuar do quadro em que a anterior estava. Aqui a
//! função é perguntada com cada nome; o que ela passa ao `super.playAnimation` é a resposta. Nenhum nome é conhecido de antemão.

use super::*;

/// Nomes que o jogo pede a qualquer personagem. Os do Game Over ficam de fora: o script deles monta a tela.
pub const ASKED: [&str; 11] = [
    "idle", "danceLeft", "danceRight", "singLEFT", "singDOWN", "singUP", "singRIGHT", "singLEFTmiss", "singDOWNmiss", "singUPmiss", "singRIGHTmiss",
];

/// O que o script muda no pedido.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Voice {
    /// `(pedida, tocada)`, só as que mudam.
    pub names: Vec<(String, String)>,
    /// Pedidas que seguem do quadro em que a anterior estava (um ciclo de corrida que não recomeça a cada nota).
    pub carried: Vec<String>,
    /// Passos de quem tem um `dance` próprio (`idleLeft`, `idleRight`), na ordem.
    pub dances: Vec<String>,
}

impl Voice {
    pub fn played<'a>(&'a self, asked: &'a str) -> &'a str {
        self.names.iter().find(|n| n.0 == asked).map_or(asked, |n| n.1.as_str())
    }

    /// Nome que o jogo pede quando `played` está tocando.
    pub fn asked<'a>(&'a self, played: &'a str) -> &'a str {
        self.names.iter().find(|n| n.1 == played).map_or(played, |n| n.0.as_str())
    }

    pub fn carries(&self, asked: &str) -> bool {
        self.carried.iter().any(|c| c == asked)
    }
}

/// O que a pergunta em andamento ouviu.
#[derive(Debug, Default)]
pub(super) struct Heard {
    pub name: Option<Rc<str>>,
    /// Quadro que o `animation.play` recebeu.
    pub frame: Option<f64>,
}

/// Quadro que se finge que a animação de antes está.
const AT: f64 = 5.0;

/// A voz do personagem do `script` antes de a música começar.
pub fn voice(script: &str, id: &str, player: bool, art: &dyn Art) -> Voice {
    if !script.contains("playAnimation(") {
        return Voice::default();
    }
    let Some(class) = Class::parse(script).filter(speaks) else { return Voice::default() };
    let mut w = World::new(art, None, "", 1.0, &Cast::default());
    let who = w.owner(class, id, player);
    w.init_vars();
    w.wake(who);
    w.voice_of(who)
}

/// O script decide alguma animação?
fn speaks(c: &Class) -> bool {
    c.funcs.contains_key("playAnimation") || c.funcs.contains_key("dance")
}

impl World<'_> {
    /// Faz `f` sem deixar rastro na fila de eventos nem no que está em cena.
    pub(super) fn quietly<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        let (timers, added, fades, tweens, effects) = (self.timers.len(), self.added.len(), self.fades.len(), self.tweens.len(), self.effects.len());
        let (faded, acts, budget) = (self.faded.len(), self.acts.len(), self.budget);
        self.budget = EVENT_BUDGET;
        let out = f(self);
        self.budget = budget;
        self.timers.truncate(timers);
        self.added.truncate(added);
        self.fades.truncate(fades);
        self.tweens.truncate(tweens);
        self.effects.truncate(effects);
        self.faded.truncate(faded);
        self.acts.truncate(acts);
        out
    }

    /// O `onCreate` do personagem, só para as variáveis dele.
    fn wake(&mut self, who: usize) {
        let e = self.event(0);
        self.quietly(|w| w.call_script(who, "onCreate", vec![e]));
        // A `animation` do personagem de mentira está sempre no mesmo quadro.
        let anim = self.object(Kind::Plain, vec![("curFrame", Num(AT)), ("name", text(""))]);
        self.objs[anim].fields.insert("curAnim".into(), Value::Obj(anim));
        let f = &mut self.objs[who].fields;
        f.insert("animation".into(), Value::Obj(anim));
        f.insert("canPlayOtherAnims".into(), Value::Bool(true));
    }

    pub(super) fn voice_of(&mut self, who: usize) -> Voice {
        let mut out = Voice::default();
        for asked in ASKED {
            self.heard = Some(Heard::default());
            self.quietly(|w| w.call_script(who, "playAnimation", vec![text(asked), Value::Bool(true), Value::Bool(false)]));
            let Some(heard) = self.heard.take() else { continue };
            if let Some(name) = heard.name.filter(|n| &**n != asked && !n.is_empty() && !n.contains("null")) {
                out.names.push((asked.into(), name.to_string()));
            }
            if heard.frame.is_some_and(|f| f > 0.0) {
                out.carried.push(asked.into());
            }
        }
        // O `dance` de quem não o tem não toca nada.
        for _ in 0..4 {
            self.heard = Some(Heard::default());
            self.quietly(|w| w.call_script(who, "dance", vec![Value::Bool(true)]));
            let name = self.heard.take().and_then(|h| h.name).map(|n| n.to_string()).filter(|n| !n.is_empty() && !n.contains("null"));
            match name {
                Some(n) if !out.dances.contains(&n) => out.dances.push(n),
                _ => break,
            }
        }
        // Por qual ele ia começar não importa: a ordem é a mesma.
        if let Some(i) = (0..out.dances.len()).min_by(|a, b| out.dances[*a].cmp(&out.dances[*b])) {
            out.dances.rotate_left(i);
        }
        out
    }

    /// Vozes do elenco que mudaram desde a última vez, por causa do que a música já fez.
    pub(super) fn ask_voices(&mut self) {
        for who in [PLAYER, OPPONENT] {
            let Some(id) = self.cast[who] else { continue };
            let Some(name) = self.sprite_of(id).and_then(|s| Some(s.character.as_ref()?.0.clone())) else { continue };
            let known = match self.voices.get(&name) {
                Some(k) => k.clone(),
                None => {
                    let class = self.art.script(&name).as_deref().and_then(Class::parse).filter(speaks);
                    let made = class.map(|c| {
                        let s = self.owner(c, &name, who == PLAYER);
                        self.init_of(s);
                        self.wake(s);
                        (s, voice(&self.art.script(&name).unwrap_or_default(), &name, who == PLAYER, self.art))
                    });
                    self.voices.insert(name.clone(), made.clone());
                    made
                }
            };
            let Some((script, last)) = known else { continue };
            let now = self.voice_of(script);
            if now != last {
                self.voices.insert(name, Some((script, now.clone())));
                self.act(id, Act::Voice(now));
            }
        }
    }
}
