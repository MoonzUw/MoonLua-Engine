//! Mods de skin do Psych Online lidos como vêm, sem `skin.json`.
//!
//! Um personagem é uma skin quando vem em duas versões, uma para cada lado, pelo fim do nome. São os quatro formatos do `SkinsState` dele:
//!
//! | esquerda (oponente) | direita (jogador)   | de onde é                       |
//! |---------------------|---------------------|---------------------------------|
//! | `nome`              | `nome-player`       | Psych Online até o 0.13         |
//! | `nome-opponent`     | `nome`              | Psych Online do 0.14 em diante  |
//! | `nome`              | `nome-playable`     | V-Slice e GameBanana            |
//! | `nome-left`         | `nome-right`        | UMM                             |
//!
//! `nome-pixel-player`, `-christmas`, `-car` e `-blazin` são a mesma skin nos cenários em que o personagem do jogo tem essa versão.
//! As setas são as de `images/noteSkins/` (`list.txt` e `NOTE_assets-<nome>`), e as de `images/pixelUI/noteSkins/`.
//!
//! Numa pasta de `skins/` sem nada disso, valem também os personagens sem par e uma folha `NOTE_assets` solta: quem a pôs ali já disse o
//! que ela é.

use std::path::{Path, PathBuf};

use super::{character_files, note_image, safe, Look, Skin, Slot, MAX_SKINS};
use crate::assets::{self, Pin};
use crate::hud_theme::Strums;
use crate::song::warn_once;

const LEFT: [&str; 2] = ["-opponent", "-left"];
const RIGHT: [&str; 3] = ["-player", "-playable", "-right"];
/// Versões de um personagem para um tipo de cenário.
const STAGES: [&str; 4] = ["-pixel", "-christmas", "-car", "-blazin"];
/// O personagem em branco do editor da Psych.
const BLANK: &str = "default";
const FOLDERS: [&str; 2] = ["characters", "data/characters"];
const NOTES: &str = "noteSkins";
const PIXEL_NOTES: &str = "pixelUI/noteSkins";
const SHEET: &str = "NOTE_assets";
/// Quanto a Psych aumenta a grade de pixel art.
const PIXEL_SCALE: f32 = 6.0;

/// Uma pasta onde procurar.
pub struct Place<'a> {
    pub dir: &'a Path,
    pub owner: &'a str,
    pub source: &'a str,
    pub roots: &'a [PathBuf],
    /// Uma pasta de `skins/` sem `skin.json`: aceita também o que não tem par.
    pub loose: bool,
}

impl Place<'_> {
    fn warn(&self, what: &str, why: &str) {
        warn_once(format!("[skins] WARN pasta=\"{}\" skin=\"{what}\" motivo=\"{why}\" ação=ignorada", self.dir.display()));
    }
}

/// O personagem `name` foi desenhado para o lado do jogador? Nesse caso as poses dele já estão do lado certo.
pub fn is_for_player(name: &str) -> bool {
    let low = name.to_lowercase();
    let paired = |l: &&str| FOLDERS.iter().any(|d| assets::find_asset(&format!("{d}/{name}{l}.json")).is_some());
    RIGHT.iter().any(|r| low.ends_with(r)) || (crate::script_entry::safe_name(name) && LEFT.iter().any(|l| paired(&l)))
}

/// Nomes, sem extensão, dos arquivos `.ext` em `rel` de cada raiz.
fn stems(roots: &[PathBuf], rel: &str, ext: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for dir in roots.iter().filter_map(|r| assets::find_case_insensitive(r, rel)) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            let Some(stem) = p.file_stem().and_then(|s| s.to_str()) else { continue };
            if p.extension().is_some_and(|x| x.eq_ignore_ascii_case(ext)) && !out.iter().any(|o| o.eq_ignore_ascii_case(stem)) {
                out.push(stem.to_owned());
            }
        }
    }
    out.sort_by_key(|s| s.to_lowercase());
    out
}

/// Um personagem com um lado para cada lugar.
#[derive(Debug, PartialEq)]
struct Pair {
    base: String,
    left: String,
    right: String,
}

fn pairs(names: &[String]) -> Vec<Pair> {
    let has = |n: &str| names.iter().find(|x| x.eq_ignore_ascii_case(n)).cloned();
    let cut = |n: &str| LEFT.iter().chain(&RIGHT).find_map(|s| n.to_lowercase().ends_with(s).then(|| n[..n.len() - s.len()].to_owned()));
    let mut out: Vec<Pair> = Vec::new();
    for base in names.iter().filter_map(|n| cut(n)) {
        let staged = STAGES.iter().any(|s| base.to_lowercase().ends_with(s));
        if base.is_empty() || staged || base.eq_ignore_ascii_case(BLANK) || out.iter().any(|p| p.base.eq_ignore_ascii_case(&base)) {
            continue;
        }
        let side = |ends: &[&str]| ends.iter().find_map(|s| has(&format!("{base}{s}"))).or_else(|| has(&base));
        if let (Some(left), Some(right)) = (side(&LEFT), side(&RIGHT))
            && left != right
        {
            out.push(Pair { base, left, right });
        }
    }
    out
}

/// As skins de `place`, a seguir às que já estão em `out`.
pub fn find(place: Place, out: &mut Vec<Skin>) {
    let start = out.len();
    let mut names: Vec<String> = Vec::new();
    for n in FOLDERS.iter().flat_map(|d| stems(place.roots, d, "json")) {
        if !names.iter().any(|o| o.eq_ignore_ascii_case(&n)) {
            names.push(n);
        }
    }
    let mut found = pairs(&names);
    if found.is_empty() && place.loose {
        let alone = |n: &&String| !n.eq_ignore_ascii_case(BLANK) && !n.to_lowercase().ends_with("-dead") && !STAGES.iter().any(|s| n.to_lowercase().ends_with(s));
        found = names.iter().filter(alone).map(|n| Pair { base: n.clone(), left: n.clone(), right: n.clone() }).collect();
    }
    for p in &found {
        for slot in [Slot::Bf, Slot::Opponent, Slot::Gf] {
            match of_pair(&place, p, slot, &names) {
                Ok(Some(s)) => add(&place, s, out),
                Ok(None) => {}
                Err(why) => {
                    place.warn(&p.base, &why);
                    break;
                }
            }
        }
    }
    arrows(&place, out);
    let sticks = || place.roots.iter().any(|r| assets::find_case_insensitive(r, "data/stickerpacks").is_some() || assets::find_case_insensitive(r, "images/transitionSwag").is_some());
    if place.loose && out.len() == start && found.is_empty() && !sticks() {
        place.warn("", "sem skin.json, sem personagem em characters/ e sem setas em images/noteSkins/");
    }
}

fn add(place: &Place, s: Skin, out: &mut Vec<Skin>) {
    // A mesma arte já declarada em JSON fica como foi declarada.
    let same = |o: &Skin| o.slot == s.slot && (o.key == s.key || (o.pin.roots == s.pin.roots && o.look == s.look));
    if out.iter().any(same) {
        return;
    }
    if out.len() >= MAX_SKINS {
        return place.warn(&s.name, "skins demais");
    }
    out.push(s);
}

fn title(id: &str) -> String {
    id.replace(['-', '_'], " ").trim().to_owned()
}

fn of_pair(place: &Place, p: &Pair, slot: Slot, names: &[String]) -> Result<Option<Skin>, String> {
    let (id, ends) = if slot == Slot::Bf { (&p.right, &RIGHT[..]) } else { (&p.left, &LEFT[..]) };
    let mut files = Vec::new();
    let data = character_files(place.roots, safe(id)?, &mut files, true)?;
    // No lugar da GF só quem dança como ela.
    if slot == Slot::Gf && !["danceLeft", "danceRight"].iter().all(|d| data.animations.iter().any(|a| a.anim == *d)) {
        return Ok(None);
    }
    // O outro lado do par diz de que lado este é ([`is_for_player`]).
    files.extend([&p.left, &p.right].iter().flat_map(|n| FOLDERS.map(|d| format!("{d}/{n}"))));
    let mut endings = Vec::new();
    for stage in STAGES {
        let tries = ends.iter().map(|e| format!("{}{stage}{e}", p.base)).chain([format!("{}{stage}", p.base)]);
        let Some(own) = tries.into_iter().find_map(|t| names.iter().find(|n| n.eq_ignore_ascii_case(&t))) else { continue };
        match safe(own).and_then(|n| character_files(place.roots, n, &mut files, true)) {
            Ok(_) => endings.push((stage.to_owned(), own.clone())),
            Err(why) => place.warn(own, &why),
        }
    }
    Ok(Some(Skin {
        key: format!("{}:{}", place.owner, p.base),
        name: title(&p.base),
        source: place.source.to_owned(),
        slot,
        look: Look::Character(id.clone()),
        variants: Default::default(),
        endings,
        // Como lá: no lugar de quem estiver, e não só do Boyfriend.
        replaces: vec!["*".into()],
        pin: Pin { roots: place.roots.into(), stems: files },
    }))
}

/// `Minha Skin` -> `minha_skin`, como a Psych escreve no nome do arquivo.
fn postfix(name: &str) -> String {
    name.trim().to_lowercase().replace(' ', "_")
}

fn arrows(place: &Place, out: &mut Vec<Skin>) {
    let listed: Vec<String> = place
        .roots
        .iter()
        .filter_map(|r| assets::read_text(assets::find_case_insensitive(r, &format!("images/{NOTES}/list.txt"))?).ok())
        .flat_map(|t| t.trim_start_matches('\u{feff}').lines().map(|l| l.trim().to_owned()).collect::<Vec<_>>())
        .filter(|l| !l.is_empty())
        .collect();
    let mut all: Vec<(String, String, bool)> = listed.into_iter().map(|n| (postfix(&n), n, true)).collect();
    for dir in [NOTES, PIXEL_NOTES] {
        for file in stems(place.roots, &format!("images/{dir}"), "png") {
            let low = file.to_lowercase();
            if let Some(tag) = low.strip_prefix(&format!("{}-", SHEET.to_lowercase())) {
                all.push((tag.to_owned(), title(&file[file.len() - tag.len()..]), false));
            }
        }
    }
    let mut seen: Vec<String> = Vec::new();
    for (tag, name, listed) in all {
        if tag.is_empty() || seen.contains(&tag) {
            continue;
        }
        seen.push(tag.clone());
        match strums(place, &format!("{NOTES}/{SHEET}-{tag}"), Some(&tag)) {
            Ok(look) => add(place, skin_of(place, &format!("setas-{tag}"), &name, look), out),
            Err(why) if listed => place.warn(&name, &why),
            Err(_) => {}
        }
    }
    if place.loose
        && seen.is_empty()
        && let Ok(look) = strums(place, SHEET, None)
    {
        add(place, skin_of(place, "setas", place.source, look), out);
    }
}

type Arrows = (Strums, Vec<String>);

/// A folha com XML; sem ela, a grade de pixel art da mesma skin.
fn strums(place: &Place, sheet: &str, tag: Option<&str>) -> Result<Arrows, String> {
    let mut files = Vec::new();
    let Err(why) = note_image(place.roots, sheet, true, &mut files) else { return Ok((Strums::Sheet(sheet.to_owned()), files)) };
    let Some(tag) = tag else { return Err(why) };
    let (grid, tails) = (format!("{PIXEL_NOTES}/{SHEET}-{tag}"), format!("{PIXEL_NOTES}/{SHEET}ENDS-{tag}"));
    if note_image(place.roots, &grid, false, &mut files).is_err() {
        return Err(why);
    }
    files.push(format!("images/{tails}"));
    Ok((Strums::Grid { grid, scale: PIXEL_SCALE, tail: None, tails: Some(tails) }, files))
}

fn skin_of(place: &Place, id: &str, name: &str, (look, stems): Arrows) -> Skin {
    Skin {
        key: format!("{}:{id}", place.owner),
        name: name.to_owned(),
        source: place.source.to_owned(),
        slot: Slot::Notes,
        look: Look::Strums(look),
        variants: Default::default(),
        endings: Vec::new(),
        replaces: Vec::new(),
        pin: Pin { roots: place.roots.into(), stems },
    }
}

/// Um pacote fechado em `skins/` não é lido: diz o que fazer com ele.
pub fn warn_archives(dir: &Path) {
    for p in std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()) {
        if p.extension().and_then(|e| e.to_str()).is_some_and(|e| ["zip", "7z", "rar"].contains(&e.to_lowercase().as_str())) {
            warn_once(format!("[skins] WARN arquivo=\"{}\" motivo=\"pacote fechado\" ação=\"extraia numa pasta de {}/\"", p.display(), super::DIR));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use super::{pairs, Pair};
    use crate::testing::Tmp;

    fn json(image: &str, dances: bool) -> String {
        let anims = if dances { ["danceLeft", "danceRight"] } else { ["idle", "singLEFT"] };
        let list: Vec<String> = anims.iter().map(|a| format!(r#"{{"anim":"{a}","name":"{a}","offsets":[0,0]}}"#)).collect();
        format!(r#"{{"image":"characters/{image}","healthicon":"face","animations":[{}]}}"#, list.join(","))
    }

    #[test]
    fn the_four_name_formats_make_a_pair() {
        let names = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let of = |b: &str, l: &str, r: &str| Pair { base: b.into(), left: l.into(), right: r.into() };
        assert_eq!(pairs(&names(&["a", "a-player"])), [of("a", "a", "a-player")]);
        assert_eq!(pairs(&names(&["b", "b-opponent"])), [of("b", "b-opponent", "b")]);
        assert_eq!(pairs(&names(&["C", "C-Playable"])), [of("C", "C", "C-Playable")]);
        assert_eq!(pairs(&names(&["d-left", "d-right"])), [of("d", "d-left", "d-right")]);
        // Sem o outro lado, só a versão de um cenário ou o personagem em branco: não é uma skin.
        assert!(pairs(&names(&["e-player", "f", "g-pixel", "g-pixel-player", "default", "default-player", "-player"])).is_empty());
    }

    fn sample(tag: &str) -> Tmp {
        let (cat, gf, one) = (json("cat", false), json("moca", true), json("so", false));
        Tmp::new(
            &format!("skins-po-{tag}"),
            &[
                ("mods/Gato/pack.json", r#"{"name":"Gato Skin"}"#),
                ("mods/Gato/characters/cat.json", &cat),
                ("mods/Gato/characters/cat-player.json", &cat),
                ("mods/Gato/characters/cat-pixel-player.json", &cat),
                ("mods/Gato/characters/cat-car-player.json", &json("sumiu", false)),
                ("mods/Gato/characters/quebrada.json", "{ não"),
                ("mods/Gato/characters/quebrada-player.json", "{ não"),
                ("mods/Gato/characters/vilao.json", &cat),
                ("mods/Gato/images/characters/cat.png", "x"),
                ("mods/Gato/images/noteSkins/list.txt", "Minha Seta\r\nSumiu\r\n"),
                ("mods/Gato/images/noteSkins/NOTE_assets-minha_seta.png", "x"),
                ("mods/Gato/images/noteSkins/NOTE_assets-minha_seta.xml", "x"),
                ("mods/Gato/images/pixelUI/noteSkins/NOTE_assets-bit.png", "x"),
                // Um pacote extraído com uma pasta por fora, e sem par.
                ("skins/moca/Moca v2/characters/moca.json", &gf),
                ("skins/moca/Moca v2/images/characters/moca.png", "x"),
                ("skins/setas/images/NOTE_assets.png", "x"),
                ("skins/setas/images/NOTE_assets.xml", "x"),
                ("skins/dito/skin.json", r#"{"id":"so","slot":"bf","character":"so","replaces":["bf"]}"#),
                ("skins/dito/characters/so.json", &one),
                ("skins/dito/images/characters/so.png", "x"),
                ("skins/fechado.zip", "x"),
            ],
        )
    }

    #[test]
    fn reads_the_mods_as_they_come() {
        let t = sample("le");
        let list = discover(&ModManager::discover(&t.0));
        let got: Vec<(&str, &str, Slot)> = list.iter().map(|s| (s.key.as_str(), s.name.as_str(), s.slot)).collect();
        assert_eq!(
            got,
            [
                // Declarada em JSON: vale só o que o JSON diz.
                ("skins/dito:so", "so", Slot::Bf),
                ("skins/moca:moca", "moca", Slot::Bf),
                ("skins/moca:moca", "moca", Slot::Opponent),
                ("skins/moca:moca", "moca", Slot::Gf),
                ("skins/setas:setas", "setas", Slot::Notes),
                ("mods/Gato:cat", "cat", Slot::Bf),
                ("mods/Gato:cat", "cat", Slot::Opponent),
                ("mods/Gato:setas-minha_seta", "Minha Seta", Slot::Notes),
                ("mods/Gato:setas-bit", "bit", Slot::Notes),
            ]
        );
        assert_eq!(list.iter().find(|s| s.slot == Slot::Opponent && s.name == "cat").map(|s| s.source.as_str()), Some("Gato Skin"));
    }

    #[test]
    fn each_side_wears_its_own_version_and_the_stage_one_when_there_is_one() {
        let t = sample("veste");
        let list = discover(&ModManager::discover(&t.0));
        let c = SkinChoice { bf: "mods/Gato:cat".into(), opponent: "mods/Gato:cat".into(), ..Default::default() };
        let w = Worn::pick(&c, &list);
        assert_eq!([w.wear(PLAYER, "bf"), w.wear(PLAYER, "pico"), w.wear(PLAYER, "bf-pixel")], [Some("cat-player".into()), Some("cat-player".into()), Some("cat-pixel-player".into())]);
        // A versão do carro não abre: vai a comum.
        assert_eq!([w.wear(PLAYER, "bf-car"), w.wear(OPPONENT, "dad"), w.wear(OPPONENT, "gf")], [Some("cat-player".into()), Some("cat".into()), None]);
        let pin = &w.pins()[0];
        assert!(pin.stems.iter().any(|s| s == "images/characters/cat") && !list.iter().any(|s| s.images().is_empty()));
    }
}
