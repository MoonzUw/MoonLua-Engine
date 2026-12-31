//! Tela de derrota própria de um mod: uma classe do script que o módulo abre no lugar do Game Over (`openSubState` ou
//! `switchState` de um `ScriptedMusicBeat...`). O construtor dela roda no mesmo mundo de faz de conta da montagem, e o que sobra
//! são sprites, textos, sons e tempos. Sem uma tela assim, `None`: vale o Game Over comum.

use super::parse::{Class, Expr, Stmt};
use super::moves::each_in;
use super::*;
use std::collections::HashSet;

/// Uma opção da tela.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Choice {
    /// O que muda nos sprites quando ela é escolhida, em ms desde a escolha.
    pub cues: Vec<Cue>,
    /// Sons de confirmar, e em quantos segundos a tela escurece.
    pub sounds: Vec<(String, f32)>,
    pub fade: f32,
    /// Sai da música, em vez de tentar de novo.
    pub leaves: bool,
}

/// A música da partida, que continua atrás da tela, mais lenta e mais baixa.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tune {
    /// Volume e velocidade a que ela chega, e em quantos segundos.
    pub volume: f32,
    pub fade: f32,
    pub pitch: f32,
    pub slow: f32,
}

/// A tela inteira. Os tempos são em ms desde que ela abre.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DefeatScreen {
    /// Classe do script.
    pub name: String,
    pub props: Vec<SetupProp>,
    pub cues: Vec<Cue>,
    /// `(ms, caminho, volume)`.
    pub sounds: Vec<(f64, String, f32)>,
    pub music: Option<(f64, String)>,
    /// Quando o Enter passa a valer.
    pub accept_ms: f64,
    /// A primeira já vem escolhida.
    pub choices: Vec<Choice>,
    /// A cena parada continua atrás dela, com ou sem o jogador.
    pub over_scene: bool,
    pub hides_player: bool,
    pub tune: Option<Tune>,
    /// As mesmas mudanças de quem morre no fim da música (as de `cues` são de quem morre em [`EARLY`]): a tela fica na linha
    /// entre as duas, conforme o quanto já se tocou.
    /// Vazio = ela não depende disso.
    pub far: Vec<Cue>,
}

/// Parte da música em que `cues` é medido. No comecinho, algo que ainda não andou nada não teria mudança para medir.
const EARLY: f32 = 0.25;

impl DefeatScreen {
    /// As mudanças para quem morreu com `progress` (0 a 1) da música tocada.
    pub fn cues_at(&self, progress: f32) -> Vec<Cue> {
        let k = if progress.is_finite() { (progress.clamp(0.0, 1.0) - EARLY) / (1.0 - EARLY) } else { 0.0 };
        let mix2 = |a: [f32; 2], b: [f32; 2]| std::array::from_fn(|i| mix(a[i], b[i], k));
        let one = |(near, far): (&Cue, &Cue)| {
            let mut c = near.clone();
            if let (Change::PropPos(_, a), Change::PropPos(_, b)) = (&mut c.change, &far.change) {
                *a = mix2(*a, *b);
                c.from = near.from.zip(far.from).map(|(a, b)| mix2(a, b));
            }
            c
        };
        if self.far.len() == self.cues.len() { self.cues.iter().zip(&self.far).map(one).collect() } else { self.cues.clone() }
    }
}

/// Quanto da tela é acompanhado, em ms.
const SPAN: f64 = 15_000.0;
const BUDGET: u32 = 400_000;

fn opens(e: &Expr) -> bool {
    matches!(e, Expr::Field(o, n) if &**n == "init" && matches!(&**o, Expr::Name(c) if c.starts_with("ScriptedMusicBeat")))
}

/// `s` abre uma tela, direto ou por uma das funções `known`?
fn leads(s: &Stmt, known: &HashSet<Rc<str>>) -> bool {
    let mut hit = false;
    each_in(s, &mut |e| hit |= opens(e) || matches!(e, Expr::Call(f, _) if matches!(&**f, Expr::Name(n) if known.contains(n))));
    hit
}

impl World<'_> {
    /// Módulo que só existe na pasta do mod: entra em cena quando alguém o procura para montar a tela de derrota.
    pub(super) fn borrow_module(&mut self, name: &str) -> Option<usize> {
        self.screen.filter(|_| self.modules.len() < 16)?;
        let text = &self.library.iter().find(|(n, _)| n == name)?.1;
        let id = self.script(Class::parse(text)?);
        self.modules.insert(name.to_owned(), id);
        self.init_of(id);
        let e = self.event(0);
        self.call_script(id, "onSongLoaded", vec![e]);
        Some(id)
    }

    pub(super) fn init_of(&mut self, id: usize) {
        let Kind::Script(c) = &self.objs[id].kind else { return };
        for (name, e) in &c.clone().vars {
            let v = self.eval(id, e, &mut Locals::default());
            self.objs[id].fields.insert(name.clone(), v);
        }
    }

    /// `ScriptedMusicBeatSubState.init('Classe')`: o construtor já roda. Só dentro de [`defeat`](Self::defeat).
    pub(super) fn open_class(&mut self, args: &[Value]) -> Option<usize> {
        let name = args.first()?.text()?;
        if !self.defeated {
            // Uma tela aberta no meio da música é uma derrota na hora.
            self.note(Effect::Kill);
            return None;
        }
        // A primeira tela vale; outra depois dela já é a saída.
        if self.screen.is_some() {
            return None;
        }
        let text = &self.library.iter().find(|(n, _)| **n == *name)?.1;
        let id = self.script(Class::parse(text)?);
        self.screen = Some(id);
        self.init_of(id);
        self.objs[id].fields.insert("class".into(), Value::Str(name));
        self.call_script(id, "new", Vec::new());
        self.call_script(id, "create", Vec::new());
        Some(id)
    }

    /// Funções do módulo que abrem uma tela, direto ou por outra.
    fn openers(class: &Class) -> HashSet<Rc<str>> {
        let mut known: HashSet<Rc<str>> = HashSet::new();
        loop {
            let before = known.len();
            for (name, f) in &class.funcs {
                if leads(&f.body, &known) {
                    known.insert(name.clone());
                }
            }
            if known.len() == before {
                return known;
            }
        }
    }

    /// Os `if` do `onUpdate` que levam a uma tela, e os módulos que abrem uma no `onGameOver`.
    pub(super) fn defeat_doors(&self, modules: &[usize]) -> (Vec<(usize, Expr)>, Vec<usize>) {
        let (mut doors, mut late) = (Vec::new(), Vec::new());
        for m in modules {
            let Kind::Script(class) = &self.objs[*m].kind else { continue };
            let known = Self::openers(class);
            if known.contains("onGameOver") {
                late.push(*m);
            }
            let Some(Stmt::Block(all)) = class.funcs.get("onUpdate").map(|f| &f.body) else { continue };
            doors.extend(all.iter().filter(|s| leads(s, &known)).filter_map(|s| if let Stmt::If(cond, ..) = s { Some((*m, cond.clone())) } else { None }));
        }
        doors.truncate(64);
        (doors, late)
    }

    /// Pergunta aos módulos o que eles fazem quando a vida acaba.
    pub(super) fn defeat(&mut self, modules: &[usize], cast: &Cast) -> Option<DefeatScreen> {
        // Perguntada como quem morre no começo e como quem morre no fim: o que mudar entre as duas anda com a música.
        let length = cast.end_ms.max(1.0);
        let music = Value::Obj(self.object(Kind::Plain, vec![("length", Num(length))]));
        if let Some(Value::Obj(flx)) = self.globals.get("FlxG").cloned()
            && let Value::Obj(sound) = self.field(flx, "sound")
        {
            self.objs[sound].fields.insert("music".into(), music);
        }
        let (fields, rng, modules_now) = (self.objs.iter().map(|o| o.fields.clone()).collect::<Vec<_>>(), self.rng.clone(), self.modules.clone());
        let mut near = self.defeat_from(modules, cast, length * f64::from(EARLY))?;
        for (o, old) in self.objs.iter_mut().zip(fields) {
            o.fields = old;
        }
        (self.rng, self.modules, self.screen, self.accepts_at) = (rng, modules_now, None, None);
        self.tunes.clear();
        let far = self.defeat_from(modules, cast, length).filter(|f| {
            let same = |(a, b): (&Cue, &Cue)| std::mem::discriminant(&a.change) == std::mem::discriminant(&b.change) && a.at_ms == b.at_ms;
            f.cues.len() == near.cues.len() && f.cues != near.cues && f.props.len() == near.props.len() && f.cues.iter().zip(&near.cues).all(same)
        });
        near.far = far.map(|f| f.cues).unwrap_or_default();
        Some(near)
    }

    fn defeat_from(&mut self, modules: &[usize], cast: &Cast, song_ms: f64) -> Option<DefeatScreen> {
        if let Value::Obj(c) = self.field(self.play, "conductorInUse") {
            self.put(c, "songPosition", song_ms);
        }
        let start = cast.end_ms.max(0.0) + 1_000_000.0;
        self.defeated = true;
        self.updating = false;
        for m in modules {
            let Kind::Script(class) = &self.objs[*m].kind else { continue };
            let class = class.clone();
            let known = Self::openers(&class);
            if known.is_empty() {
                continue;
            }
            self.prepare(start, cast);
            if let Some(Stmt::Block(all)) = class.funcs.get("onUpdate").map(|f| &f.body) {
                let mut l = Locals::default();
                for s in all {
                    if leads(s, &known) {
                        self.budget = BUDGET;
                        self.stmt(*m, s, &mut l, &mut Null);
                    }
                    if self.screen.is_some() {
                        break;
                    }
                }
            }
            if self.screen.is_none() && known.contains("onGameOver") {
                self.prepare(start, cast);
                let e = self.event(0);
                self.call_script(*m, "onGameOver", vec![e]);
            }
            if let Some(id) = self.screen {
                return self.follow_screen(id, start);
            }
        }
        None
    }

    fn prepare(&mut self, start: f64, cast: &Cast) {
        self.now = Some(start);
        self.budget = BUDGET;
        self.put(self.play, "health", -1.0);
        self.objs[self.play].fields.insert("isPlayerDying".into(), Value::Bool(false));
        // Uma frase sorteada diferente a cada partida.
        if cast.seed != 0 {
            self.rng = Rng::new(cast.seed);
        }
        self.added.clear();
        self.timers.clear();
        self.fades.clear();
        self.faded.clear();
        self.tweens.clear();
        self.acts.clear();
        self.effects.clear();
    }

    fn follow_screen(&mut self, id: usize, start: f64) -> Option<DefeatScreen> {
        // O tremor e os sons de quem abriu a tela fazem parte dela.
        let (mut entries, mut cues) = (Vec::new(), Vec::new());
        let conductor = Conductor::from_changes(Vec::new());
        let empty = Shot::take(self, &entries, None);
        let before = settle(self, &mut entries, empty, None, &mut cues);
        let (rest, mut before) = timeline(self, None, &[], &conductor, (start, start + SPAN), &mut entries, before, &mut Watch::nothing());
        cues.extend(rest);
        let effects = std::mem::take(&mut self.effects);
        self.now = Some(start + SPAN);
        self.type_texts(id, &mut entries);
        // Lido antes de apertar Enter de mentira: daí em diante a variável muda por outro motivo.
        // Como a música fica, também antes do Enter de mentira.
        let tune = self.tunes.iter().rev().find(|t| self.number(**t, "played") > 0.0 && self.field(**t, "song").text().is_some()).map(|t| Tune {
            volume: (self.number(*t, "volume") as f32).clamp(0.0, 1.0),
            fade: (self.number(*t, "seconds") as f32).clamp(0.0, 30.0),
            pitch: (self.number(*t, "pitch") as f32).clamp(0.1, 2.0),
            slow: (self.number(self.play, "tweened") as f32).clamp(0.0, 30.0),
        });
        let accept_ms = self.accepts_at.map_or(0.0, |t| (t - start).clamp(0.0, SPAN));
        let hides_player = self.cast[PLAYER].is_some_and(|p| self.alpha(p) == 0.0);

        // O que o Enter faz com cada opção, e o que muda ao descer uma.
        let mut lists = vec![(Vec::new(), self.confirm(id))];
        for _ in 0..2 {
            let mut moved = Vec::new();
            self.effects.clear();
            self.poke(id, Key::Down);
            before = settle(self, &mut entries, before, None, &mut moved);
            moved.retain(|c| matches!(c.change, Change::PropPlay(..) | Change::PropAlpha(..)));
            if moved.is_empty() {
                break;
            }
            moved.iter_mut().for_each(|c| c.at_ms = 0.0);
            if lists.len() == 1 {
                lists.push((moved, self.confirm(id)));
            } else {
                lists[0].0 = moved;
            }
        }
        // Só faz sentido escolher entre tentar de novo e sair.
        if lists.len() == 2 && lists[0].1.leaves == lists[1].1.leaves {
            lists.truncate(1);
        }

        for e in &mut entries {
            // Sem câmera dita, é a da própria tela; a do jogo põe o sprite no mundo.
            let world = matches!(self.field(e.id, "cameras"), Value::List(l) if l.borrow().iter().any(|c| matches!(c, Value::Obj(o) if matches!(self.objs[*o].kind, Kind::Camera { world: true }))));
            e.prop.screen = !world;
        }
        cues.retain(|c| matches!(c.change, Change::PropPos(..) | Change::PropAlpha(..) | Change::PropPlay(..) | Change::PropAngle(..)));
        cues.iter_mut().for_each(|c| c.at_ms -= start);
        cues.sort_by(|a, b| a.at_ms.total_cmp(&b.at_ms));
        for (i, e) in entries.iter_mut().enumerate() {
            let shown = cues.iter().find(|c| matches!(c.change, Change::PropAlpha(j, a) if j == i && a > 0.0)).map_or(0.0, |c| c.at_ms);
            if let Some(t) = &mut e.prop.text {
                t.since_ms = shown;
            }
        }
        let props = {
            let (first, others) = lists.split_at_mut(1);
            let mut all = vec![&mut cues, &mut first[0].0];
            all.extend(others.iter_mut().map(|o| &mut o.0));
            shown_props(entries, &mut all, &mut Moves::default())
        };
        let choices = lists.into_iter().map(|(cues, c)| Choice { cues, ..c }).collect();
        let sounds: Vec<_> = effects.iter().filter_map(|(ms, e)| if let Effect::Sound(p, v) = e { Some((ms - start, p.clone(), *v)) } else { None }).collect();
        let music = effects.iter().find_map(|(ms, e)| if let Effect::Music(p) = e { Some((ms - start, p.clone())) } else { None });
        if props.is_empty() && sounds.is_empty() && music.is_none() {
            return None;
        }
        Some(DefeatScreen {
            tune,
            far: Vec::new(),
            name: self.field(id, "class").text().map_or(String::new(), |t| t.to_string()),
            props,
            cues,
            sounds,
            music,
            accept_ms,
            choices,
            // `switchState` troca a cena; `openSubState` abre por cima dela.
            over_scene: !self.field(id, "opened").truth(),
            hides_player,
        })
    }

    /// Um quadro do `update` da tela com `key` apertada.
    fn poke(&mut self, id: usize, key: Key) {
        self.budget = BUDGET;
        self.pressed = Some(key);
        self.call_script(id, "update", vec![Num(1.0 / 60.0)]);
        self.pressed = None;
    }

    /// Aperta Enter e devolve a tela como estava.
    fn confirm(&mut self, id: usize) -> Choice {
        let (screen, play) = (self.objs[id].fields.clone(), self.objs[self.play].fields.clone());
        self.effects.clear();
        self.fades.clear();
        self.faded.clear();
        self.poke(id, Key::Accept);
        let fade = self.faded.iter().find_map(|c| matches!(c.change, Change::Fade { clears: false, .. }).then_some(c.seconds)).unwrap_or(1.0);
        let sounds = std::mem::take(&mut self.effects).into_iter().filter_map(|(_, e)| if let Effect::Sound(p, v) = e { Some((p, v)) } else { None }).collect();
        let done: Vec<Value> = self.fades.drain(..).map(|f| f.done).collect();
        let switched = self.switched;
        for d in &done {
            self.call_value(d, Vec::new());
        }
        // Tentar de novo pede `needsReset` ou, numa tela que trocou o estado, um `PlayState` novo.
        let again = self.field(self.play, "needsReset").truth() || self.reborn;
        let leaves = !again && self.switched > switched;
        self.reborn = false;
        self.faded.clear();
        self.fades.clear();
        self.timers.clear();
        self.objs[id].fields = screen;
        self.objs[self.play].fields = play;
        Choice { cues: Vec::new(), sounds, fade: fade.clamp(0.1, 5.0), leaves }
    }

    /// Texto que o `update` escreve aos poucos: o que ele mostra depois de meio segundo dá o ritmo, e depois de muito tempo, o
    /// texto inteiro.
    fn type_texts(&mut self, id: usize, entries: &mut [Entry]) {
        let words = |w: &Self, e: usize| w.field(e, "text").text().map_or(String::new(), |t| t.to_string());
        let first: Vec<String> = entries.iter().map(|e| words(self, e.id)).collect();
        let wait = |w: &mut Self, seconds: f64| {
            w.budget = BUDGET;
            w.call_script(id, "update", vec![Num(seconds)]);
        };
        wait(self, 0.5);
        let some: Vec<usize> = entries.iter().map(|e| words(self, e.id).chars().count()).collect();
        wait(self, 60.0);
        for ((e, first), some) in entries.iter_mut().zip(first).zip(some) {
            let last = words(self, e.id);
            let Some(t) = &mut e.prop.text else { continue };
            t.typing = if last != first && some < last.chars().count() { some as f32 / 0.5 } else { 0.0 };
            t.text = last;
        }
    }
}
