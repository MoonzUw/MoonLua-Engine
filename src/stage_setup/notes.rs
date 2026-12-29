//! O que os scripts dizem de um tipo de nota (`"k": "..."` no chart): a arte dela, se deixá-la passar é o certo, e o que acontece
//! ao tocá-la ou perdê-la. Os scripts rodam no mundo de faz de conta com uma nota de mentira de cada tipo; o que sair diferente de
//! uma nota comum é do tipo. Nenhum nome de tipo, de mod ou de função dele está aqui.

use super::*;

/// Folha e animação de cada direção (esquerda, baixo, cima, direita).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NoteLook {
    pub image: String,
    pub prefixes: [String; 4],
    pub fps: f32,
}

/// O script do próprio tipo (`scripts/notekinds/*.hxc`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NoteScript {
    /// Conta no placar.
    pub scoreable: bool,
    /// Perder a nota não é erro: o script cancela o evento.
    pub forgives: bool,
    /// Com as receptoras em cima e embaixo.
    pub looks: [Option<NoteLook>; 2],
}

/// O que um tipo faz além de uma nota comum.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Reaction {
    pub hit: Vec<Effect>,
    pub miss: Vec<Effect>,
}

/// O tipo com que o script se registra: `super("ink", ...)`.
pub fn kind_of_script(src: &str) -> Option<String> {
    let (_, rest) = src.split_once("super(")?;
    crate::script_entry::quoted(rest.trim_start()).map(|q| q.0.to_owned())
}

/// Lê o script de um tipo de nota. `None` = não é uma classe.
pub fn note_script(src: &str, kind: &str, art: &dyn Art) -> Option<NoteScript> {
    let mut w = World::new(art, None, "", 1.0, &Cast::default());
    let me = w.script(Class::parse(src)?);
    w.objs[me].fields.insert("scoreable".into(), Value::Bool(true));
    w.init_vars();
    w.call_script(me, "new", vec![text(kind)]);
    let scoreable = w.field(me, "scoreable").truth();

    let look = |w: &mut World, down: bool| -> Option<NoteLook> {
        if let Some(Value::Obj(p)) = w.globals.get("Preferences").cloned() {
            w.objs[p].fields.insert("downscroll".into(), Value::Bool(down));
        }
        let mut found = NoteLook::default();
        for lane in 0..4 {
            let id = w.sprite(0.0, 0.0);
            let data = Value::Obj(w.object(Kind::Plain, vec![("data", Num(f64::from(lane))), ("kind", text(kind))]));
            for (n, v) in [("noteData", data), ("direction", Num(f64::from(lane))), ("kind", text(kind))] {
                w.objs[id].fields.insert(n.into(), v);
            }
            let event = Value::Obj(w.object(Kind::Plain, vec![("note", Value::Obj(id))]));
            w.budget = EVENT_BUDGET;
            w.call_script(me, "onNoteIncoming", vec![event]);
            let s = w.sprite_of(id)?;
            let (_, a) = s.anims.iter().find(|a| Some(&a.0) == s.playing.as_ref())?;
            (found.image, found.fps) = (s.image.clone(), a.fps);
            found.prefixes[lane as usize].clone_from(&a.prefix);
        }
        (!found.image.is_empty()).then_some(found)
    };
    let looks = [look(&mut w, false), look(&mut w, true)];
    let event = w.object(Kind::Plain, Vec::new());
    w.call_script(me, "onNoteMiss", vec![Value::Obj(event)]);
    let forgives = w.field(event, "cancelled").truth();
    Some(NoteScript { scoreable, forgives, looks })
}

impl World<'_> {
    /// Efeitos de tocar (ou perder) uma nota do jogador de tipo `kind`, em todos os scripts que ouvem notas.
    fn effects_of_note(&mut self, listeners: &[usize], kind: &str, call: &str) -> Vec<Effect> {
        let (timers, added, fades, tweens) = (self.timers.len(), self.added.len(), self.fades.len(), self.tweens.len());
        let before = std::mem::take(&mut self.effects);
        let acts = std::mem::take(&mut self.acts);
        for id in listeners {
            let data = Value::Obj(self.object(Kind::Note { player: true }, vec![("kind", text(kind))]));
            let note = Value::Obj(self.object(Kind::Plain, vec![("noteData", data), ("kind", text(kind)), ("direction", Num(0.0))]));
            let event = Value::Obj(self.object(Kind::Plain, vec![("note", note), ("judgement", text("good")), ("healthChange", Num(0.0))]));
            self.budget = EVENT_BUDGET;
            self.call_script(*id, call, vec![event]);
        }
        self.timers.truncate(timers);
        self.added.truncate(added);
        self.fades.truncate(fades);
        self.tweens.truncate(tweens);
        self.acts = acts;
        std::mem::replace(&mut self.effects, before).into_iter().map(|e| e.1).filter(|e| !matches!(e, Effect::Look(_) | Effect::Music(_))).collect()
    }

    /// Por último numa volta pela música: as chamadas mexem no mundo.
    pub(super) fn reactions(&mut self, listeners: &[usize], kinds: &[String]) -> Vec<(String, Reaction)> {
        if kinds.is_empty() {
            return Vec::new();
        }
        self.now = Some(self.time());
        let plain = [self.effects_of_note(listeners, "", "onNoteHit"), self.effects_of_note(listeners, "", "onNoteMiss")];
        let own = |all: Vec<Effect>, plain: &[Effect]| {
            let mut rest = plain.to_vec();
            all.into_iter().filter(|e| rest.iter().position(|p| p == e).map(|i| rest.remove(i)).is_none()).collect::<Vec<_>>()
        };
        let mut out = Vec::new();
        for k in kinds {
            let hit = self.effects_of_note(listeners, k, "onNoteHit");
            let miss = self.effects_of_note(listeners, k, "onNoteMiss");
            let r = Reaction { hit: own(hit, &plain[0]), miss: own(miss, &plain[1]) };
            if r != Reaction::default() {
                out.push((k.clone(), r));
            }
        }
        out
    }
}

/// [`note_script`] sem medidas: a arte só é lida, não procurada.
#[cfg(test)]
pub(crate) fn note_script_plain(src: &str, kind: &str) -> Option<NoteScript> {
    struct Nothing;
    impl Art for Nothing {
        fn image(&self, _: &str) -> Option<[f32; 2]> {
            None
        }
        fn sheet(&self, _: &str, _: Option<&str>) -> Option<[f32; 2]> {
            None
        }
        fn frames(&self, _: &str, _: &str) -> usize {
            1
        }
        fn character(&self, _: &str) -> Option<CharFacts> {
            None
        }
    }
    note_script(src, kind, &Nothing)
}
