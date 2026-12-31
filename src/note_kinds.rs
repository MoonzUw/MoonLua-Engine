//! Notas com regra própria: armadilhas que não devem ser tocadas (tinta, osso azul, fogo...), notas que punem quem as perde, e a
//! arte de cada uma.
//!
//! De onde vem a regra de um tipo, da mais fraca para a mais forte:
//!
//! 0. O nome dele ([`guess`]), quando nada mais diz o que ele é: `Nota veneno` com uma folha `poison*_NOTE_assets` ao lado.
//! 1. Os tipos da própria Psych (`Hurt Note`).
//! 2. O script do tipo: `scripts/notekinds/*.hxc` (V-Slice) ou `custom_notetypes/<tipo>.lua` (Psych).
//! 3. O que os módulos do mod fazem no `onNoteHit`/`onNoteMiss` com ele ([`crate::stage_setup::Reaction`]).
//! 4. [`FILE`] do mod, para o que não dá para ler dos scripts (as manchas de tinta).
//!
//! Munição ([`Magazine`]): um tipo com limite não tira vida extra ao passar; gasta uma bala, e passar mais uma depois da última é
//! derrota. O limite é o do chart (`"ammo"`), senão o do [`FILE`]. Sem nenhum dos dois, vale o `miss` do tipo.
//!
//! Sem nenhuma, a nota é comum. Arte que falta: a seta comum, escura nas armadilhas.

use crate::chart::{AmmoLimits, Chart};
use crate::encounter::{Harm, Stain};
use crate::gfx::{Tex, TexId, TextureStore};
use crate::noteskin::NOTE_SCALE;
use crate::rhythm::{Gameplay, NoteTraits};
use crate::sparrow::{load_tex, SparrowAtlas};
use crate::stage_setup::{Effect, NoteLook, NoteScript, Reaction};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

/// Arquivo do mod (`data/notekinds.json`), só o nome.
pub const FILE: &str = "notekinds.json";
/// Vida que a `Hurt Note` da Psych tira.
const HURT: f32 = 0.3;

/// Quem canta uma nota.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Singer {
    /// O dono dela.
    #[default]
    Owner,
    Girlfriend,
    /// O dono e a GF.
    Both,
    Nobody,
}

/// O dano fora das músicas com mecânicas ([`crate::encounter::Encounter::hurt`]). Mancha só existe com elas.
pub fn harm_alone(h: &Harm, out: &mut Vec<Effect>) {
    out.extend(h.sounds.first().map(|s| Effect::Sound(format!("sounds/{s}.ogg"), 1.0)));
    if h.shake[0] > 0.0 {
        out.push(Effect::Shake(h.shake[0], h.shake[1]));
    }
    if h.health > 0.0 {
        out.push(Effect::Health(-h.health));
    }
}

/// Munição de um tipo em [`FILE`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct AmmoFile {
    /// Quando o chart não declara um.
    pub limit: Option<u32>,
    /// Sprite do cenário que mostra as balas, e o começo do nome da animação de cada quantidade (`"Bullet "` + `2`).
    pub image: String,
    pub anim: String,
}

/// Quanto resta de um tipo nesta partida.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rounds {
    pub kind: String,
    pub limit: u32,
    pub left: u32,
    /// O limite já foi passado: a derrota sai uma vez.
    over: bool,
}

/// O que uma nota perdida gastou.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spent {
    Left(u32),
    /// Já não havia nenhuma.
    Over,
}

/// A munição de uma partida. Vazia = nenhum tipo tem limite.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Magazine {
    rounds: Vec<Rounds>,
}

impl Magazine {
    pub fn new(limits: &BTreeMap<String, u32>) -> Self {
        Self { rounds: limits.iter().map(|(k, n)| Rounds { kind: k.clone(), limit: *n, left: *n, over: false }).collect() }
    }

    pub fn has(&self, kind: &str) -> bool {
        self.rounds.iter().any(|r| r.kind == kind)
    }

    pub fn rounds(&self) -> &[Rounds] {
        &self.rounds
    }

    /// Uma nota de `kind` passou. `None` = o tipo não tem munição, ou a derrota dele já saiu. Registra no log o fim da munição e a
    /// nota que passou depois dele.
    pub fn spend(&mut self, kind: &str, song: &str, song_ms: f64) -> Option<Spent> {
        let r = self.rounds.iter_mut().find(|r| r.kind == kind && !r.over)?;
        let at = song_ms / 1000.0;
        if r.left == 0 {
            r.over = true;
            eprintln!("[notes] munição nota=\"{kind}\" música=\"{song}\" limite={} tempo={at:.1}s estado=ultrapassado ação=derrota", r.limit);
            return Some(Spent::Over);
        }
        r.left -= 1;
        if r.left == 0 {
            eprintln!("[notes] munição nota=\"{kind}\" música=\"{song}\" limite={} tempo={at:.1}s estado=atingido", r.limit);
        }
        Some(Spent::Left(r.left))
    }
}

/// O limite de cada tipo de `present`: o do chart com o nome dele, o do chart para todos, o do mod.
pub fn ammo_limits<'a>(present: impl Iterator<Item = &'a str>, chart: &AmmoLimits, file: &HashMap<String, KindFile>) -> BTreeMap<String, u32> {
    let of = |k: &str| {
        let own = file.get(k).and_then(|f| f.ammo.as_ref());
        chart.kinds.get(k).copied().or_else(|| own.and_then(|a| chart.all.or(a.limit)))
    };
    present.filter_map(|k| Some((k.to_owned(), of(k)?.min(AmmoLimits::MAX)))).collect()
}

/// Regra de um tipo de nota.
#[derive(Debug, Clone, PartialEq)]
pub struct NoteRule {
    pub traits: NoteTraits,
    pub hit: Vec<Effect>,
    pub miss: Vec<Effect>,
    /// O que só o arquivo do mod diz.
    pub harm: Harm,
    /// Ao perdê-la.
    pub miss_harm: Harm,
    pub singer: Singer,
    /// Arte com as receptoras em cima e embaixo.
    pub looks: [Option<NoteLook>; 2],
}

impl Default for NoteRule {
    fn default() -> Self {
        Self { traits: NoteTraits::default(), hit: Vec::new(), miss: Vec::new(), harm: Harm::default(), miss_harm: Harm::default(), singer: Singer::Owner, looks: [None, None] }
    }
}

/// Um tipo em [`FILE`]. O que falta fica como os scripts dizem.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct KindFile {
    /// Deixar passar é o certo.
    pub avoid: Option<bool>,
    /// Tocar uma armadilha conta como erro.
    pub touch_misses: Option<bool>,
    /// Deixar passar não custa nada, e tocar vale.
    pub optional: Option<bool>,
    /// Ao tocá-la.
    pub hit: Harm,
    /// Ao perdê-la, além do erro comum.
    pub miss: Harm,
    pub singer: Option<Singer>,
    pub ammo: Option<AmmoFile>,
    /// Folha em `images/`, sem extensão, com os nomes da `NOTE_assets` (`purple0`, `blue0`, `green0`, `red0`).
    pub art: Option<String>,
}

fn psych_look(image: &str) -> [Option<NoteLook>; 2] {
    let look = NoteLook { image: image.into(), prefixes: ["purple0", "blue0", "green0", "red0"].map(String::from), fps: 24.0 };
    [Some(look.clone()), Some(look)]
}

/// Palavras que, no nome de um tipo, dizem que ele não deve ser tocado.
const TRAP_WORDS: [&str; 18] = [
    "poison", "venom", "toxic", "hurt", "bomb", "mine", "death", "kill", "spike", "trap", "virus", "danger", "veneno", "bomba", "muerte", "morte", "espinho",
    "armadilha",
];
/// O nome da nota e o da folha nem sempre estão na mesma língua.
const TRANSLATED: [(&str, &str); 9] = [
    ("veneno", "poison"), ("bomba", "bomb"), ("moneda", "coin"), ("moeda", "coin"), ("agua", "water"), ("fuego", "fire"), ("fogo", "fire"), ("bala", "bullet"),
    ("espinho", "spike"),
];

/// Regra deduzida do nome de um tipo que nenhum arquivo do mod explica: armadilha, se ele diz que é, e a folha `*NOTE_assets` cujo
/// nome combina. Errar para menos: sem nenhuma das duas coisas, `None`.
pub fn guess(kind: &str, sheets: &[String]) -> Option<NoteRule> {
    let low = kind.to_lowercase();
    let words: Vec<&str> = low.split(|c: char| !c.is_alphanumeric()).filter(|w| w.len() > 2 && !["note", "notes", "nota", "notas", "the"].contains(w)).collect();
    let avoid = words.iter().any(|w| TRAP_WORDS.contains(w));
    // `Bullet Bill` prefere a `BulletBill...`; depois, a de cada palavra e a da tradução dela.
    let joined = words.concat();
    let each = words.iter().flat_map(|w| [Some(*w), TRANSLATED.iter().find(|t| t.0 == *w).map(|t| t.1)]).flatten();
    let art = std::iter::once(joined.as_str()).chain(each).filter(|w| w.len() > 2).find_map(|w| sheets.iter().find(|s| s.to_lowercase().starts_with(w)));
    if !avoid && art.is_none() {
        return None;
    }
    let mut r = NoteRule { traits: NoteTraits { avoid, touch_misses: avoid, ..Default::default() }, ..Default::default() };
    if avoid {
        r.hit.push(Effect::Health(-HURT));
    }
    if let Some(a) = art {
        r.looks = psych_look(a);
    }
    Some(r)
}

/// Folhas `images/*NOTE_assets` dos mods e do jogo, menos a comum.
fn note_sheets() -> Vec<String> {
    let mut v: Vec<String> = crate::assets::find_all("images")
        .iter()
        .flat_map(|d| crate::compat::entries(d))
        .filter(|p| crate::compat::has_ext(p, "xml"))
        .filter_map(|p| Some(p.file_stem()?.to_string_lossy().into_owned()))
        .filter(|s| s.to_lowercase().ends_with("note_assets") && !s.eq_ignore_ascii_case("NOTE_assets"))
        .collect();
    v.sort();
    v.dedup();
    v
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct KindsFile {
    pub kinds: HashMap<String, KindFile>,
    /// As manchas que `stains` põe, quando a música não tem as dela.
    pub stain: Option<Stain>,
    /// Com as mecânicas em [`crate::modifiers::Mechanics::Hell`]. Sem ela, vale a de cima.
    pub hell_stain: Option<Stain>,
    pub from: Vec<crate::drift::Origin>,
}

impl KindsFile {
    pub fn parse(text: &str) -> Option<Self> {
        serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| eprintln!("[notes] WARN: data/{FILE} ignorado: {e}")).ok()
    }

    /// Do mod em `root`.
    pub fn of_mod(root: &Path) -> Self {
        let rel = format!("data/{FILE}");
        let found = crate::mods::data_file(root, &rel).and_then(|p| Self::parse(&std::fs::read_to_string(p).ok()?)).unwrap_or_default();
        crate::drift::check(root, &rel, &found.from);
        found
    }
}

/// Tipos que a Psych traz no código.
fn builtin(kind: &str) -> Option<NoteRule> {
    (kind == "Hurt Note").then(|| {
        // A folha dela tem os mesmos nomes da `NOTE_assets`.
        let look = NoteLook { image: "HURTNOTE_assets".into(), prefixes: ["purple0", "blue0", "green0", "red0"].map(String::from), fps: 24.0 };
        NoteRule {
            traits: NoteTraits { avoid: true, touch_misses: true, ..Default::default() },
            hit: vec![Effect::Health(-HURT)],
            looks: [Some(look.clone()), Some(look)],
            ..Default::default()
        }
    })
}

/// `setPropertyFromGroup('unspawnNotes', i, 'ignoreNote', true)` e parecidos num script de tipo da Psych.
fn from_lua(src: &str) -> Option<NoteRule> {
    let mut r = NoteRule::default();
    let mut known = false;
    for line in src.lines().map(str::trim).filter(|l| !l.starts_with("--")) {
        // `note.texture = "notes/x";` do NightmareVision vale o mesmo que `setPropertyFromGroup(..., 'texture', 'notes/x')`.
        let field = line.strip_prefix("note.").filter(|l| !l.contains("==")).and_then(|l| l.split_once('=')).map(|(n, v)| format!("note, i, '{}', {}", n.trim(), v.trim()));
        let Some(args) = field.as_deref().or_else(|| line.split_once("setPropertyFromGroup(").map(|l| l.1)) else { continue };
        let mut parts = args.trim_end_matches([')', ';']).splitn(4, ',').map(str::trim);
        let (Some(_), Some(_), Some(name), Some(value)) = (parts.next(), parts.next(), parts.next(), parts.next()) else { continue };
        let value = value.split("--").next().unwrap_or_default().trim().trim_end_matches([')', ';']);
        let text = || value.trim_matches(['"', '\'']);
        match name.trim_matches(['"', '\'']) {
            "ignoreNote" => r.traits.avoid = value == "true",
            "hitCausesMiss" => r.traits.touch_misses = value == "true",
            // Um acerto pode custar vida; uma perda, mais que a comum.
            "hitHealth" => r.hit.extend(value.trim_matches('\'').parse::<f32>().ok().filter(|h| *h < 0.0).map(Effect::Health)),
            "missHealth" if !r.traits.avoid => {
                let extra = value.trim_matches('\'').parse::<f32>().ok().map(|h| h - crate::rhythm::MISS_HEALTH as f32).filter(|h| *h > 0.0);
                r.miss.extend(extra.map(|h| Effect::Health(-h)));
            }
            "missHealth" => r.hit.extend(value.trim_matches('\'').parse::<f32>().ok().filter(|h| *h > 0.0).map(|h| Effect::Health(-h))),
            "texture" if !text().is_empty() => {
                let look = NoteLook { image: text().into(), prefixes: ["purple0", "blue0", "green0", "red0"].map(String::from), fps: 24.0 };
                r.looks = [Some(look.clone()), Some(look)];
            }
            _ => continue,
        }
        known = true;
    }
    known.then_some(r)
}

fn from_script(s: NoteScript) -> NoteRule {
    // Só a que não conta no placar e perdoa quem a deixa passar é uma armadilha.
    let traits = NoteTraits { avoid: s.forgives && !s.scoreable, ..Default::default() };
    NoteRule { traits, looks: s.looks, ..Default::default() }
}

/// Textos dos scripts do tipo `kind`: `(V-Slice, Psych)`.
fn scripts_of(kind: &str) -> (Option<String>, Option<String>) {
    if !crate::script_entry::safe_name(kind) {
        return (None, None);
    }
    let read = |p: PathBuf| std::fs::read(p).ok().map(|b| String::from_utf8_lossy(&b).into_owned());
    let named = |t: &String| crate::stage_setup::kind_of_script(t).is_some_and(|k| k == kind);
    let hxc = crate::assets::find_asset(&format!("scripts/notekinds/{kind}.hxc")).and_then(read).filter(named);
    let hxc = hxc.or_else(|| {
        let dirs = crate::assets::find_all("scripts/notekinds");
        dirs.iter().flat_map(|d| crate::compat::entries(d)).filter(|p| crate::compat::has_ext(p, "hxc")).filter_map(read).find(named)
    });
    // `.hxs` do NightmareVision: `setupNote(note)` mexe nos campos da nota pelo nome, como as linhas de um `.lua` da Psych.
    let own = ["lua", "hxs", "hx"].iter().find_map(|x| crate::assets::find_asset(&format!("custom_notetypes/{kind}.{x}")));
    (hxc, own.and_then(read))
}

/// Regra de `kind`, juntando as fontes. `None` = nota comum.
pub fn rule_of(kind: &str, script: Option<NoteScript>, lua: Option<&str>, reaction: Option<&Reaction>, file: Option<&KindFile>) -> Option<NoteRule> {
    let base = script.map(from_script).or_else(|| lua.and_then(from_lua)).or_else(|| builtin(kind));
    if base.is_none() && reaction.is_none() && file.is_none() {
        return None;
    }
    let mut r = base.unwrap_or_default();
    if let Some(x) = reaction {
        (r.hit, r.miss) = (x.hit.clone(), x.miss.clone());
    }
    if let Some(f) = file {
        r.traits.optional = f.optional.unwrap_or(r.traits.optional);
        r.singer = f.singer.unwrap_or(r.singer);
        r.miss_harm = f.miss.clone();
        if let Some(a) = f.art.as_deref().filter(|a| crate::script_entry::safe_name(&a.replace('/', "-"))) {
            r.looks = psych_look(a);
        }
        r.traits.avoid = f.avoid.unwrap_or(r.traits.avoid);
        r.traits.touch_misses = f.touch_misses.unwrap_or(r.traits.touch_misses);
        r.harm = f.hit.clone();
    }
    Some(r)
}

/// Folha de um tipo com os quadros de cada direção.
struct Sheet {
    tex: Tex,
    atlas: SparrowAtlas,
    frames: [Vec<usize>; 4],
    fps: f32,
    scale: f32,
}

/// As regras e a arte dos tipos de nota de uma música.
#[derive(Default)]
pub struct NoteBook {
    rules: HashMap<String, NoteRule>,
    sheets: Vec<Sheet>,
    /// Folha de cada tipo com as receptoras em cima e embaixo.
    art: HashMap<String, [Option<u8>; 2]>,
    /// Limite de cada tipo com munição, e o sprite do cenário que a mostra: `(imagem, animação)`.
    ammo: BTreeMap<String, u32>,
    ammo_art: HashMap<String, (String, String)>,
    /// Shader que os scripts dão às notas de um tipo.
    shaders: HashMap<String, crate::screen_fx::SpriteFx>,
}

impl NoteBook {
    pub fn set_shaders(&mut self, all: Vec<(String, crate::screen_fx::SpriteFx)>, calm: bool) {
        self.shaders = all.into_iter().filter(|(_, fx)| !(calm && fx.flashes())).collect();
    }

    /// O shader de uma nota do tipo `kind` em `song_ms`, para [`crate::gfx::Blend::Shaded`].
    pub fn shader_of(&self, kind: Option<&str>, song_ms: f64) -> Option<u32> {
        if self.shaders.is_empty() {
            return None;
        }
        let fx = self.shaders.get(kind?)?;
        fx.pack((song_ms.max(0.0) / 1000.0) as f32 * fx.pace.speed)
    }

    /// `file` = o arquivo do mod dono do cenário; `reactions` = o que os scripts dele fizeram com cada tipo.
    pub fn load(store: &mut dyn TextureStore, chart: &Chart, file: &KindsFile, reactions: &[(String, Reaction)], read: &dyn Fn(&str, &str) -> Option<NoteScript>) -> Self {
        let kinds: BTreeSet<&str> = chart.notes.iter().filter_map(|n| n.kind.as_deref()).collect();
        let mut rules = HashMap::new();
        let mut sheets: Option<Vec<String>> = None;
        let ammo = ammo_limits(kinds.iter().copied(), &chart.files.ammo, &file.kinds);
        if chart.files.ammo.all.is_some() && ammo.is_empty() {
            crate::song::warn_once(format!("[notes] WARN música=\"{}\": o chart declara munição, mas nenhum tipo de nota dele a usa (campo `ammo` em data/{FILE})", chart.name));
        }
        let shown = |k: &String| file.kinds.get(k)?.ammo.as_ref().filter(|a| !a.image.is_empty()).map(|a| (k.clone(), (a.image.clone(), a.anim.clone())));
        let ammo_art = ammo.keys().filter_map(shown).collect();
        for k in kinds {
            let (hxc, lua) = scripts_of(k);
            let reaction = reactions.iter().find(|r| r.0 == k).map(|r| &r.1);
            let known = rule_of(k, hxc.and_then(|s| read(&s, k)), lua.as_deref(), reaction, file.kinds.get(k));
            // Os que a cena já entende (`Alt Animation`...) não são adivinhados.
            let rule = known.or_else(|| {
                let r = guess(k, sheets.get_or_insert_with(note_sheets)).filter(|_| !crate::compat::NOTES.contains(&k))?;
                let art = r.looks[0].as_ref().map_or("comum", |l| l.image.as_str());
                let what = if r.traits.avoid { "armadilha" } else { "comum" };
                crate::song::warn_once(format!("[notes] WARN nota=\"{k}\" música=\"{}\" regra={what} arte={art} origem=nome (ajuste em data/{FILE})", chart.name));
                Some(r)
            });
            if let Some(r) = rule {
                rules.insert(k.to_owned(), r);
            }
        }
        Self { ammo, ammo_art, ..Self::with_rules(store, rules) }
    }

    /// A munição de uma partida nova. As notas especiais desligadas não gastam nada.
    pub fn magazine(&self) -> Magazine {
        Magazine::new(&self.ammo)
    }

    /// Imagem e animação com que o cenário mostra `left` balas de `kind`.
    pub fn ammo_look(&self, kind: &str, left: u32) -> Option<(&str, String)> {
        self.ammo_art.get(kind).map(|(image, anim)| (image.as_str(), format!("{anim}{left}")))
    }

    pub fn with_rules(store: &mut dyn TextureStore, rules: HashMap<String, NoteRule>) -> Self {
        let mut me = Self { rules, ..Self::default() };
        let mut loaded: Vec<NoteLook> = Vec::new();
        let mut kinds: Vec<String> = me.rules.keys().cloned().collect();
        kinds.sort();
        for k in kinds {
            let looks = me.rules[&k].looks.clone();
            let ids = looks.map(|l| {
                let l = l?;
                if let Some(i) = loaded.iter().position(|o| *o == l) {
                    return Some(i as u8);
                }
                let sheet = Self::sheet(store, &l)?;
                me.sheets.push(sheet);
                loaded.push(l);
                u8::try_from(loaded.len() - 1).ok()
            });
            if ids == [None, None] && me.rules[&k].looks.iter().any(Option::is_some) {
                eprintln!("[notes] WARN: `{k}`: sem a arte dela; usando a seta comum");
            }
            me.art.insert(k, ids);
        }
        me
    }

    fn sheet(store: &mut dyn TextureStore, l: &NoteLook) -> Option<Sheet> {
        let png = crate::stage::find_layer_image(&l.image, None)?;
        // `pixelUI/...` da Psych: uma grade, sem XML.
        if !png.with_extension("xml").is_file() {
            let tex = crate::sparrow::load_tex_filter(store, &png, crate::gfx::Filter::Nearest).map_err(|e| eprintln!("[notes] WARN: {e}")).ok()?;
            let atlas = crate::noteskin::grid_notes(tex);
            let frames = ["purple0", "blue0", "green0", "red0"].map(|p| atlas.frames_with_prefix(p));
            // Um quadro da grade tem um quarto da largura; na tela, o tamanho das setas da Psych.
            let scale = 102.0 / (tex.w / 4.0).max(1.0);
            return Some(Sheet { tex, atlas, frames, fps: 1.0, scale });
        }
        let atlas = SparrowAtlas::from_file(png.with_extension("xml")).map_err(|e| eprintln!("[notes] WARN: {}: {e}", l.image)).ok()?;
        let frames = l.prefixes.each_ref().map(|p| if p.is_empty() { Vec::new() } else { atlas.frames_with_prefix(p) });
        if frames.iter().all(Vec::is_empty) {
            return None;
        }
        let tex = load_tex(store, &png).map_err(|e| eprintln!("[notes] WARN: {e}")).ok()?;
        Some(Sheet { tex, atlas, frames, fps: l.fps.clamp(1.0, 120.0), scale: NOTE_SCALE })
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    pub fn rule(&self, kind: &str) -> Option<&NoteRule> {
        self.rules.get(kind)
    }

    /// Alguma nota desta música põe manchas na tela?
    pub fn stains(&self) -> bool {
        self.rules.values().any(|r| r.harm.stains > 0)
    }

    /// Marca as notas de `g`. `special` = `false`: as armadilhas saem, e as outras ficam comuns.
    pub fn mark(&self, g: &mut Gameplay, special: bool) {
        if self.rules.is_empty() {
            return;
        }
        let trap = |k: Option<&str>| k.and_then(|k| self.rules.get(k)).is_some_and(|r| r.traits.avoid);
        if !special {
            g.notes.retain(|n| !trap(n.note.kind.as_deref()));
            for n in g.notes.iter_mut().filter(|n| n.note.kind.as_deref().is_some_and(|k| self.rules.contains_key(k))) {
                n.note.kind = None;
            }
            return;
        }
        for n in &mut g.notes {
            let Some(r) = n.note.kind.as_deref().and_then(|k| self.rules.get(k)) else { continue };
            n.traits = r.traits;
            // O corpo de uma armadilha não tem o que segurar.
            if r.traits.avoid {
                n.note.sustain_ms = 0.0;
            }
        }
    }

    /// Folha do tipo `kind`, se houver.
    pub fn art_of(&self, kind: Option<&str>, downscroll: bool) -> Option<u8> {
        self.art.get(kind?)?[usize::from(downscroll)]
    }

    /// Quadro de `art` para uma nota da faixa `lane` no tempo `song_ms`.
    pub fn quad(&self, art: u8, lane: usize, song_ms: f64, center: macroquad::prelude::Vec2) -> Option<(Tex, crate::noteskin::FrameQuad)> {
        let s = self.sheets.get(usize::from(art))?;
        let frames = &s.frames[lane % 4];
        let i = (song_ms.max(0.0) / 1000.0 * f64::from(s.fps)) as usize;
        let index = *frames.get(i % frames.len().max(1))?;
        Some((s.tex, crate::noteskin::frame_centered(&s.atlas, index, center, s.scale)?))
    }

    pub fn textures(&self) -> impl Iterator<Item = TexId> + '_ {
        self.sheets.iter().map(|s| s.tex.id)
    }

    pub fn release(&mut self, store: &mut dyn TextureStore) {
        for s in self.sheets.drain(..) {
            store.release(s.tex.id);
        }
        self.art.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rhythm::{GameEvent, LaneInput, NoteState};
    use crate::stage_setup::note_script_plain;

    /// O molde dos tipos do V-Slice, com os nomes trocados.
    fn script(kind: &str, trap: bool) -> String {
        let (score, miss) = if trap {
            ("this.scoreable = false;", "public override function onNoteMiss(event:NoteScriptEvent):Void { super.onNoteMiss(event); event.cancel(); }")
        } else {
            ("", "")
        };
        format!(
            r#"class X extends NoteKind {{
  public function new(noteKind:String, description:String = "", ?noteStyleId:String) {{ super("{kind}", "X", "x", []); {score} }}
  function onNoteIncoming(event) {{
    super.onNoteIncoming(event);
    var down = Preferences.downscroll;
    event.note.frames = Paths.getSparrowAtlas('notes/FOLHA');
    if (!down) {{ event.note.animation.addByPrefix('a', 'cima alone'); }} else {{ event.note.animation.addByPrefix('a', 'baixo alone'); }}
    event.note.animation.addByPrefix('b', 'lado alone');
    var qual:String;
    if (event.note.noteData.data % 4 == 0) qual = "a";
    if (event.note.noteData.data % 4 != 0) qual = "b";
    event.note.animation.play(qual);
  }}
  {miss}
}}"#
        )
    }

    #[test]
    fn a_note_script_says_its_art_and_whether_it_is_a_trap() {
        let s = note_script_plain(&script("tinta", true), "tinta").expect("script");
        assert!(s.forgives && !s.scoreable);
        let [up, down] = s.looks.clone().map(|l| l.expect("arte"));
        assert_eq!((up.image.as_str(), up.prefixes[0].as_str(), up.prefixes[3].as_str()), ("notes/FOLHA", "cima alone", "lado alone"));
        assert_eq!(down.prefixes[0], "baixo alone");
        assert!(rule_of("tinta", Some(s), None, None, None).expect("regra").traits.avoid);
        let common = note_script_plain(&script("laranja", false), "laranja").expect("script");
        assert!(!rule_of("laranja", Some(common), None, None, None).expect("regra").traits.avoid);
        assert_eq!(rule_of("nada", None, None, None, None), None);
    }

    #[test]
    fn psych_types_are_read_from_the_lua() {
        let lua = "function onCreate()\n  for i = 0, getProperty('unspawnNotes.length')-1 do\n    if getPropertyFromGroup('unspawnNotes', i, 'noteType') == 'Bala' then\n      setPropertyFromGroup('unspawnNotes', i, 'texture', 'BALA_assets'); --folha\n      setPropertyFromGroup('unspawnNotes', i, 'ignoreNote', true);\n      setPropertyFromGroup('unspawnNotes', i, 'missHealth', '0.5');\n      setPropertyFromGroup('unspawnNotes', i, 'hitCausesMiss', true);\n";
        let r = rule_of("Bala", None, Some(lua), None, None).expect("regra");
        assert!(r.traits.avoid && r.traits.touch_misses);
        assert_eq!(r.hit, [Effect::Health(-0.5)]);
        assert_eq!(r.looks[0].as_ref().map(|l| l.image.as_str()), Some("BALA_assets"));
        assert_eq!(rule_of("x", None, Some("function onCreate() end"), None, None), None);
        assert!(rule_of("Hurt Note", None, None, None, None).expect("da Psych").traits.avoid);
    }

    #[test]
    fn an_unexplained_type_is_guessed_from_its_name() {
        let sheets = ["BulletBill_NOTE_assets", "Bullet_NOTE_assets", "bombMario_NOTE_assets", "poisonMario_NOTE_assets", "coin_NOTE_assets"].map(String::from);
        let of = |k: &str| guess(k, &sheets).map(|r| (r.traits.avoid, r.looks[0].as_ref().map(|l| l.image.clone()).unwrap_or_default()));
        assert_eq!(of("Nota veneno"), Some((true, "poisonMario_NOTE_assets".into())));
        assert_eq!(of("Bullet Bill"), Some((false, "BulletBill_NOTE_assets".into())));
        assert_eq!(of("Coin Note"), Some((false, "coin_NOTE_assets".into())));
        assert_eq!(of("Death Note"), Some((true, String::new())), "sem arte, a comum escurecida");
        // Nada no nome: nota comum.
        for k in ["Nota boo", "Determine", "The Note", "", "Bombastic"] {
            assert_eq!(of(k), None, "{k}");
        }
        assert!(guess("Nota veneno", &sheets).expect("regra").hit.contains(&Effect::Health(-HURT)));
    }

    #[test]
    fn the_file_says_who_sings_the_art_and_what_a_miss_costs() {
        let f = KindsFile::parse(r#"{"kinds":{"moeda":{"optional":true,"art":"notas/moeda"},"bala":{"miss":{"health":0.6},"singer":"nobody"}}}"#).expect("json");
        let rule = |k: &str| rule_of(k, None, None, None, f.kinds.get(k)).expect("regra");
        assert!(rule("moeda").traits.optional && !rule("moeda").traits.avoid);
        assert_eq!(rule("moeda").looks[1].as_ref().map(|l| l.image.as_str()), Some("notas/moeda"));
        assert_eq!((rule("bala").miss_harm.health, rule("bala").singer), (0.6, Singer::Nobody));
        // Um brinde que passa não é erro; tocado, vale.
        let mut g = game("moeda");
        NoteBook { rules: [("moeda".to_string(), rule("moeda"))].into(), ..Default::default() }.mark(&mut g, true);
        let ev = g.update(2600.0, &LaneInput::default());
        assert_eq!(ev.iter().filter(|e| matches!(e, GameEvent::PlayerMiss { .. })).count(), 1, "só a comum: {ev:?}");
    }

    #[test]
    fn the_mod_file_and_the_modules_complete_the_rule() {
        let f = KindsFile::parse(r#"{"kinds":{"tinta":{"hit":{"stains":1}},"x":{"avoid":true}},"stain":{"images":["a"],"killsOver":4}}"#).expect("json");
        let hurt = Reaction { hit: vec![Effect::Health(-0.8)], miss: vec![Effect::Health(-0.4)] };
        let r = rule_of("tinta", note_script_plain(&script("tinta", true), "tinta"), None, Some(&hurt), f.kinds.get("tinta")).expect("regra");
        assert!(r.traits.avoid && r.harm.stains == 1);
        assert_eq!((r.hit, r.miss), (hurt.hit, hurt.miss));
        assert!(rule_of("x", None, None, None, f.kinds.get("x")).expect("regra").traits.avoid);
        assert_eq!(KindsFile::parse(r#"{"kindz":{}}"#), None);
    }

    #[test]
    fn the_chart_limit_wins_and_the_mod_one_is_the_fallback() {
        let file = KindsFile::parse(r#"{"kinds":{"Bullet":{"miss":{"health":0.6},"ammo":{"limit":3}},"Moeda":{}}}"#).expect("json").kinds;
        let limits = |song: &str| {
            let json = format!(r#"{{"song":{{"song":"T","bpm":100,{song}"notes":[{{"mustHitSection":true,"sectionNotes":[[0,1,0,"Bullet"]]}}]}}}}"#);
            let c = Chart::from_json_str(&json).expect("chart");
            ammo_limits(["Bullet", "Moeda"].into_iter(), &c.files.ammo, &file).into_iter().collect::<Vec<_>>()
        };
        let only = |n: u32| vec![("Bullet".to_string(), n)];
        assert_eq!((limits(""), limits(r#""ammo":5,"#), limits(r#""ammo":{"Bullet":7},"#)), (only(3), only(5), only(7)));
        // Zero é um limite; lixo cai no do mod, sem derrubar a música.
        assert_eq!(limits(r#""ammo":0,"#), only(0));
        for bad in [r#""ammo":-1,"#, r#""ammo":"muita","#, r#""ammo":{"Bullet":2.5},"#, r#""ammo":[1],"#, r#""ammo":null,"#, r#""ammo":100000,"#] {
            assert_eq!(limits(bad), only(3), "{bad}");
        }
        // Só um tipo com munição é afetado por um número solto; pelo nome, qualquer um.
        assert_eq!(limits(r#""ammo":{"Moeda":2},"#), [("Bullet".to_string(), 3), ("Moeda".to_string(), 2)]);
        assert!(ammo_limits(["Bullet"].into_iter(), &AmmoLimits::default(), &HashMap::new()).is_empty(), "sem limite nenhum: vale o `miss` do tipo");
    }

    #[test]
    fn ammo_runs_out_and_the_next_miss_loses_once() {
        let mut m = Magazine::new(&[("Bullet".to_string(), 2)].into());
        let mut miss = || m.spend("Bullet", "T", 1000.0);
        assert_eq!([miss(), miss(), miss(), miss()], [Some(Spent::Left(1)), Some(Spent::Left(0)), Some(Spent::Over), None]);
        assert_eq!((m.spend("Outra", "T", 0.0), m.rounds()[0].left, m.has("Bullet")), (None, 0, true));
        let mut none = Magazine::new(&[("Bullet".to_string(), 0)].into());
        assert_eq!(none.spend("Bullet", "T", 0.0), Some(Spent::Over));
    }

    fn game(kind: &str) -> Gameplay {
        let json = format!(
            r#"{{"song":{{"song":"T","bpm":100,"notes":[{{"mustHitSection":true,"sectionNotes":[[1000,0,400,"{kind}"],[1040,0,0],[2000,1,0,"{kind}"],[1000,5,0,"{kind}"]]}}]}}}}"#
        );
        Gameplay::new(&Chart::from_json_str(&json).expect("chart"))
    }

    fn book(trap: bool) -> NoteBook {
        let traits = NoteTraits { avoid: trap, ..Default::default() };
        NoteBook { rules: [("tinta".to_string(), NoteRule { traits, ..Default::default() })].into(), ..Default::default() }
    }

    #[test]
    fn traps_are_not_missed_nor_played_by_the_opponent() {
        let mut g = game("tinta");
        book(true).mark(&mut g, true);
        let press = |lane: usize| {
            let mut i = LaneInput::default();
            (i.pressed[lane], i.held[lane]) = (true, true);
            i
        };
        // Uma nota comum por perto tem preferência sobre a armadilha.
        let ev = g.update(1000.0, &press(0));
        assert!(matches!(ev[..], [GameEvent::PlayerHit { .. }]), "{ev:?}");
        // De novo: agora só resta a armadilha.
        let ev = g.update(1010.0, &press(0));
        assert!(matches!(ev[..], [GameEvent::TrapHit { .. }]), "{ev:?}");
        assert_eq!((g.stats.score, g.stats.misses, g.stats.combo), (350, 0, 1));
        // A outra passa sem custo.
        assert!(g.update(2400.0, &LaneInput::default()).is_empty());
        assert_eq!((g.stats.misses, g.stats.health), (0, 1.0 + crate::rhythm::HIT_HEALTH));
        assert!(g.is_finished());
        assert!(g.notes.iter().any(|n| n.state == NoteState::Passed));
    }

    #[test]
    fn turning_special_notes_off_removes_only_the_traps() {
        let mut g = game("tinta");
        book(true).mark(&mut g, false);
        assert_eq!(g.notes.len(), 1);
        let mut g = game("tinta");
        book(false).mark(&mut g, false);
        assert_eq!((g.notes.len(), g.notes.iter().filter(|n| n.note.kind.is_some()).count()), (4, 0));
        // Tipo sem regra: nada muda.
        let mut g = game("outra");
        book(true).mark(&mut g, true);
        assert!(g.notes.iter().all(|n| n.traits == NoteTraits::default()));
    }
}
