//! O que o script de um personagem decide fora do cenário: o ícone de vida dele e o Game Over. O script roda no mesmo mundo de
//! faz de conta da montagem.

use super::*;

/// Folha ou imagem que o script põe no lugar do ícone comum.
#[derive(Debug, Clone, PartialEq)]
pub struct IconArt {
    pub image: String,
    /// Prefixos das animações `idle` e `losing` na folha. Os dois `None` = a imagem inteira.
    pub idle: Option<String>,
    pub losing: Option<String>,
    /// Só este retângulo `[x, y, largura, altura]` de cada quadro.
    pub clip: Option<[f32; 4]>,
}

/// O ícone que `initHealthIcon` monta: `PlayState.instance.iconP1.frames = ...` (jogador) ou `iconP2` (oponente).
pub fn icon(script: &str, player: bool, art: &dyn Art) -> Option<IconArt> {
    if !script.contains("initHealthIcon") {
        return None;
    }
    let class = Class::parse(script)?;
    let mut w = World::new(art, None, "", 1.0, &Cast::default());
    let icons = ["iconP1", "iconP2"].map(|n| {
        let id = w.sprite(0.0, 0.0);
        w.objs[w.play].fields.insert(n.into(), Value::Obj(id));
        id
    });
    let who = w.owner(class, "", player);
    w.init_vars();
    w.call_script(who, "initHealthIcon", vec![Value::Bool(!player)]);
    let s = w.sprite_of(icons[usize::from(!player)])?;
    let prefix = |n: &str| s.anims.iter().find(|a| &*a.0 == n).map(|a| a.1.prefix.clone());
    (!s.image.is_empty()).then(|| IconArt { image: s.image.clone(), idle: prefix("idle"), losing: prefix("losing"), clip: None })
}

/// Momentos do Game Over em que o script é chamado.
pub const DEATH_ANIMS: [&str; 3] = ["firstDeath", "deathLoop", "deathConfirm"];

/// O que os scripts pedem para o Game Over.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DeathScript {
    /// `GameOverSubState.musicSuffix`, `blueBallSuffix` e `animationSuffix`.
    pub music: Option<String>,
    pub sound: Option<String>,
    pub anim: Option<String>,
    /// `getDeathCameraOffsets()`.
    pub camera: Option<[f32; 2]>,
    pub overlay: Option<DeathOverlay>,
    /// Vídeo e conversa que o script põe na frente dela.
    pub video: Option<PathBuf>,
    pub talk: Option<String>,
    /// Quando o vídeo acaba, o script manda fechar o jogo.
    pub quits: bool,
}

/// Sprites que o script põe por cima da tela de Game Over (`GameOverSubState.instance.add`), e as mudanças deles em cada um dos
/// [`DEATH_ANIMS`], em ms desde o começo dele.
#[derive(Debug, Clone, PartialEq)]
pub struct DeathOverlay {
    pub props: Vec<SetupProp>,
    pub cues: [Vec<Cue>; 3],
}

/// Quanto de cada momento é acompanhado, em ms.
const DEATH_SPAN: f64 = 20_000.0;

/// Scripts do Game Over de `cast.names[PLAYER]`: o do personagem e, em ordem de chamada, os outros que mexem no
/// `GameOverSubState` (módulos, cenário, música).
pub fn death(character: Option<&str>, others: &[String], stage: &str, cast: &Cast, art: &dyn Art) -> DeathScript {
    let mut w = World::new(art, None, stage, 1.0, cast);
    let id = cast.names[PLAYER].clone().unwrap_or_default();
    let who = character.and_then(Class::parse).map(|c| w.owner(c, &id, true));
    let others: Vec<usize> = others.iter().filter_map(|s| Class::parse(s)).map(|c| w.script(c)).collect();
    w.init_vars();
    for (i, name) in cast.names.iter().enumerate() {
        w.cast[i] = name.as_deref().and_then(|n| w.character(n));
    }
    let e = w.event(0);
    for call in ["onCreate", "onSongLoaded"] {
        // Módulos e cenário primeiro; o personagem dá a última palavra.
        for s in others.iter().copied().chain(who) {
            w.budget = EVENT_BUDGET;
            w.call_script(s, call, vec![e.clone()]);
        }
    }
    w.added.clear();
    let suffix = |w: &World, n: &str| w.field(w.death, n).text().map(|t| t.to_string()).filter(|t| !t.is_empty());
    let mut out = DeathScript {
        music: suffix(&w, "musicSuffix"),
        sound: suffix(&w, "blueBallSuffix"),
        anim: suffix(&w, "animationSuffix"),
        ..Default::default()
    };
    if let Some(who) = who {
        w.budget = EVENT_BUDGET;
        if let Value::List(v) = w.call_script(who, "getDeathCameraOffsets", Vec::new())
            && let [Num(x), Num(y)] = v.borrow().as_slice()
        {
            out.camera = Some([*x as f32, *y as f32]);
        }
        out.overlay = w.death_overlay(who);
        for (_, id) in std::mem::take(&mut w.added) {
            match w.objs[id].kind {
                Kind::Video => {
                    out.video = w.field(id, "source").text().and_then(|n| art.video(&n)).map(|v| v.0);
                    let ends: Vec<Value> = w.ends.iter().filter(|e| e.0 == id).map(|e| e.1.clone()).collect();
                    for f in ends {
                        w.quietly(|w| w.call_value(&f, Vec::new()));
                    }
                    out.quits = out.video.is_some() && w.quits;
                }
                Kind::Talk => out.talk = w.field(id, "id").text().map(|t| t.to_string()).filter(|t| crate::script_entry::safe_name(t)),
                _ => {}
            }
        }
    }
    out
}

impl World<'_> {
    /// O script do personagem `id` como `this`.
    pub(super) fn owner(&mut self, class: Class, id: &str, player: bool) -> usize {
        let who = self.script(class);
        let f = &mut self.objs[who].fields;
        f.insert("characterId".into(), text(id));
        f.insert("characterType".into(), text(if player { "BF" } else { "DAD" }));
        who
    }

    /// Chama o `playAnimation` de cada momento e anota o que muda.
    fn death_overlay(&mut self, who: usize) -> Option<DeathOverlay> {
        let (mut entries, conductor) = (Vec::new(), Conductor::from_changes(Vec::new()));
        let mut before = Shot::take(self, &entries, None);
        let mut cues: [Vec<Cue>; 3] = Default::default();
        for (i, (anim, out)) in DEATH_ANIMS.iter().zip(&mut cues).enumerate() {
            // Longe o bastante para um momento não ver os temporizadores do outro.
            let start = i as f64 * DEATH_SPAN * 2.0;
            self.now = Some(start);
            self.budget = EVENT_BUDGET;
            self.timers.clear();
            self.fades.clear();
            self.tweens.clear();
            self.call_script(who, "playAnimation", vec![text(anim), Value::Bool(true), Value::Bool(false)]);
            before = settle(self, &mut entries, before, None, out);
            let (rest, after) = timeline(self, None, &[], &conductor, (start, start + DEATH_SPAN), &mut entries, before, &mut Watch::nothing());
            before = after;
            out.extend(rest);
            out.iter_mut().for_each(|c| c.at_ms -= start);
            out.sort_by(|a, b| a.at_ms.total_cmp(&b.at_ms));
        }
        let mut lists = cues.iter_mut().collect::<Vec<_>>();
        let props = shown_props(entries, &mut lists, &mut Moves::default());
        (!props.is_empty()).then_some(DeathOverlay { props, cues })
    }
}
