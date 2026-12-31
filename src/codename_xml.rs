//! Personagens e cenários da Codename Engine: `data/characters/<nome>.xml` e `data/stages/<nome>.xml`, lidos para as mesmas
//! estruturas dos outros formatos ([`CharacterData`] e [`StageData`]). Nada aqui sabe de que mod o arquivo é.
//!
//! Diferenças que importam no desenho:
//!
//! - a escala de um sprite cresce em volta do meio dele, a menos que o XML peça `updateHitbox="true"`;
//! - o `offset` de uma animação é multiplicado pela escala;
//! - a ordem dos nós é a ordem de desenho, personagens incluídos;
//! - `isPlayer="true"` diz que o personagem foi feito para o lado do jogador. No outro lado, os offsets espelham.
//!
//! Um campo estragado fica no padrão. Um arquivo que não é XML é um `WARN`, e a busca segue nos outros formatos.

use crate::character::{AnimDef, CharacterData};
use crate::stage::{CharSlot, CharSlots, LayerAnim, StageData, StageLayer};
use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;
use std::path::PathBuf;

/// Lugar de um personagem extra de uma strumline: ele não ocupa nenhum dos três lugares da cena.
pub const EXTRA: usize = 3;
/// Nós de um arquivo de verdade: o maior cenário conhecido tem 40.
const MAX_NODES: usize = 4000;

/// Um elemento e os atributos dele.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Node {
    pub name: String,
    attrs: Vec<(String, String)>,
    pub children: Vec<Node>,
}

impl Node {
    fn of(e: &BytesStart) -> Self {
        let name = e.name().as_ref().to_lowercase();
        let text = |a: &quick_xml::events::attributes::Attribute| {
            let raw = a.value.to_string();
            a.normalized_value(quick_xml::XmlVersion::Implicit1_0).map(|v| v.into_owned()).unwrap_or(raw)
        };
        let attrs = e.html_attributes().with_checks(false).flatten().map(|a| (a.key.as_ref().to_lowercase(), text(&a))).collect();
        Self { name, attrs, children: Vec::new() }
    }

    /// Raiz do documento. `None` = não é XML, ou não tem elemento nenhum.
    pub fn parse(text: &str) -> Option<Self> {
        let mut r = Reader::from_str(text.trim_start_matches('\u{feff}'));
        r.config_mut().check_end_names = false;
        r.config_mut().allow_dangling_amp = true;
        let (mut open, mut count): (Vec<Self>, usize) = (Vec::new(), 0);
        let close = |open: &mut Vec<Self>, n: Self| match open.last_mut() {
            Some(p) => {
                p.children.push(n);
                None
            }
            None => Some(n),
        };
        loop {
            count += 1;
            if count > MAX_NODES * 4 {
                return None;
            }
            match r.read_event() {
                Ok(Event::Start(e)) => open.push(Self::of(&e)),
                Ok(Event::Empty(e)) => {
                    if let Some(root) = close(&mut open, Self::of(&e)) {
                        return Some(root);
                    }
                }
                Ok(Event::End(_)) => {
                    let n = open.pop()?;
                    if let Some(root) = close(&mut open, n) {
                        return Some(root);
                    }
                }
                // Arquivo cortado: vale o que já foi lido.
                Ok(Event::Eof) | Err(_) => {
                    while open.len() > 1 {
                        let n = open.pop()?;
                        close(&mut open, n);
                    }
                    return open.pop();
                }
                _ => {}
            }
        }
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.attrs.iter().find(|a| a.0 == key).map(|a| a.1.trim()).filter(|v| !v.is_empty())
    }

    fn num(&self, key: &str) -> Option<f32> {
        self.get(key)?.parse::<f32>().ok().filter(|n| n.is_finite() && n.abs() < 1e6)
    }

    fn flag(&self, key: &str) -> Option<bool> {
        self.get(key).map(|v| v.eq_ignore_ascii_case("true"))
    }

    /// `<k>x`/`<k>y`, ou `<k>` nos dois.
    fn pair(&self, key: &str) -> Option<[f32; 2]> {
        let both = self.num(key);
        let (x, y) = (self.num(&format!("{key}x")), self.num(&format!("{key}y")));
        (both.is_some() || x.is_some() || y.is_some()).then(|| [x.or(both).unwrap_or(1.0), y.or(both).unwrap_or(1.0)])
    }

    /// `#RRGGBB`, `0xFFRRGGBB` ou `RRGGBB`.
    fn color(&self, key: &str) -> Option<[u8; 3]> {
        let hex = self.get(key)?.trim_start_matches('#').trim_start_matches("0x");
        let n = u32::from_str_radix(hex, 16).ok()?;
        Some([(n >> 16) as u8, (n >> 8) as u8, n as u8])
    }

    /// `indices="0..5"` ou `"1,2,4..7"`.
    fn indices(&self) -> Vec<u32> {
        let part = |p: &str| -> Vec<u32> {
            let p = p.trim();
            match p.split_once("..") {
                Some((a, b)) => match (a.trim().parse::<u32>(), b.trim().trim_start_matches('.').parse::<u32>()) {
                    (Ok(a), Ok(b)) if a <= b => (a..=b.min(a + 2000)).collect(),
                    (Ok(a), Ok(b)) => (b..=a.min(b + 2000)).rev().collect(),
                    _ => Vec::new(),
                },
                None => p.parse().into_iter().collect(),
            }
        };
        self.get("indices").map(|v| v.split(',').flat_map(part).take(4000).collect()).unwrap_or_default()
    }
}

// ------------------------------------------------------------------------------------------------ personagem

/// O que um personagem da Codename tem a mais que o da Psych.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CneCharacter {
    /// Feito para o lado do jogador (`isPlayer`): os offsets são os dele nesse lado.
    pub for_player: bool,
}

/// `data/characters/<name>.xml`.
pub fn character(name: &str, text: &str) -> Option<CharacterData> {
    let root = Node::parse(text).filter(|n| n.name == "character")?;
    let sprite = root.get("sprite").unwrap_or(name);
    if sprite.contains("..") {
        return None;
    }
    let mut d = CharacterData::of_codename(&format!("characters/{sprite}"), root.get("icon").unwrap_or(name));
    d.scale = root.num("scale").filter(|s| *s > 0.0).unwrap_or(1.0);
    d.position = [root.num("x").unwrap_or(0.0), root.num("y").unwrap_or(0.0)];
    d.camera_position = [root.num("camx").unwrap_or(0.0), root.num("camy").unwrap_or(0.0)];
    d.flip_x = root.flag("flipx").unwrap_or(false);
    d.sing_duration = root.num("holdtime").filter(|t| *t > 0.0).unwrap_or(4.0);
    d.no_antialiasing = root.flag("antialiasing") == Some(false);
    d.icon_pixel = d.no_antialiasing;
    if let Some(c) = root.color("color") {
        d.healthbar_colors = c;
    }
    d.dance_every = root.num("interval").map(|n| (n.round() as i64).clamp(1, 64));
    d.codename = Some(CneCharacter { for_player: root.flag("isplayer").unwrap_or(false) });
    d.animations = root
        .children
        .iter()
        .filter(|n| n.name == "anim")
        .filter_map(|n| {
            Some(AnimDef {
                anim: n.get("name")?.to_owned(),
                name: n.get("anim")?.to_owned(),
                fps: n.num("fps").filter(|f| *f > 0.0).unwrap_or(24.0),
                looped: n.flag("loop").unwrap_or(false),
                indices: n.indices(),
                // A Codename desenha o quadro já deslocado e só depois aplica a escala.
                offsets: [n.num("x").unwrap_or(0.0) * d.scale, n.num("y").unwrap_or(0.0) * d.scale],
                sheet: None,
            })
        })
        .collect();
    Some(d)
}

// ------------------------------------------------------------------------------------------------ cenário

/// Um personagem que o cenário põe em algum lugar.
fn slot(n: &Node, z: i32) -> CharSlot {
    CharSlot {
        z,
        scroll: n.pair("scroll").unwrap_or([1.0; 2]),
        scale: n.num("scale").filter(|s| *s > 0.0).unwrap_or(1.0),
        alpha: n.num("alpha").unwrap_or(1.0).clamp(0.0, 1.0),
        angle: n.num("angle").unwrap_or(0.0),
    }
}

/// `find(imagem)`: a imagem tem uma folha (`.xml`) ao lado?
pub fn stage(text: &str, sheet: &dyn Fn(&str) -> bool) -> Option<StageData> {
    let root = Node::parse(text).filter(|n| n.name == "stage")?;
    let folder = root.get("folder").unwrap_or_default().trim_end_matches('/').to_owned();
    let mut d = StageData { layers: Vec::new(), ..StageData::builtin_stage() };
    // Sem `zoom`, a Codename usa o da câmera do jogo.
    d.default_zoom = root.num("zoom").filter(|z| *z > 0.0).unwrap_or(1.05).clamp(0.05, 10.0);
    d.girlfriend_scroll = [0.95; 2];
    // Quem o XML não cita entra depois de tudo.
    let last = i32::MAX - 4;
    let mut slots = CharSlots { girlfriend: CharSlot { z: last, scroll: [0.95; 2], ..Default::default() }, opponent: CharSlot { z: last + 1, ..Default::default() }, boyfriend: CharSlot { z: last + 2, ..Default::default() } };
    let mut nodes: Vec<&Node> = Vec::new();
    for n in &root.children {
        match n.name.as_str() {
            "high-memory" | "highmemory" => nodes.extend(&n.children),
            "low-memory" | "lowmemory" => {}
            _ => nodes.push(n),
        }
    }
    for (i, n) in nodes.into_iter().take(MAX_NODES).enumerate() {
        let z = i as i32 * 10;
        let spot = |home: [f32; 2]| [n.num("x").unwrap_or(home[0]), n.num("y").unwrap_or(home[1])];
        let camera = [n.num("camxoffset").unwrap_or(0.0), n.num("camyoffset").unwrap_or(0.0)];
        match n.name.as_str() {
            "boyfriend" | "bf" | "player" => {
                (d.boyfriend, d.camera_boyfriend, slots.boyfriend) = (spot([770.0, 100.0]), camera, slot(n, z));
            }
            "girlfriend" | "gf" => {
                let mut s = slot(n, z);
                if n.pair("scroll").is_none() {
                    s.scroll = [0.95; 2];
                }
                (d.girlfriend, d.camera_girlfriend, slots.girlfriend) = (spot([400.0, 130.0]), camera, s);
            }
            "dad" | "opponent" => {
                (d.opponent, d.camera_opponent, slots.opponent) = (spot([100.0, 100.0]), camera, slot(n, z));
            }
            "sprite" | "spr" | "sparrow" => d.layers.extend(layer(n, &folder, z, sheet)),
            "box" | "solid" => d.layers.extend(solid(n, z)),
            _ => {}
        }
    }
    d.slots = Some(slots);
    d.codename = true;
    d.first_look = root.num("startcamposx").zip(root.num("startcamposy")).map(|(x, y)| [x, y]);
    Some(d)
}

fn layer(n: &Node, folder: &str, z: i32, sheet: &dyn Fn(&str) -> bool) -> Option<StageLayer> {
    let sprite = n.get("sprite").or_else(|| n.get("name"))?;
    if sprite.contains("..") {
        return None;
    }
    let image = if folder.is_empty() { sprite.to_owned() } else { format!("{folder}/{sprite}") };
    let mut l = StageLayer::blank(&image);
    l.name = n.get("name").unwrap_or(sprite).to_owned();
    (l.x, l.y, l.z) = (n.num("x").unwrap_or(0.0), n.num("y").unwrap_or(0.0), z);
    l.scroll = n.pair("scroll").unwrap_or([1.0; 2]);
    l.scale = n.pair("scale").unwrap_or([1.0; 2]);
    l.alpha = n.num("alpha").unwrap_or(1.0).clamp(0.0, 1.0);
    l.angle = n.num("angle").unwrap_or(0.0);
    (l.flip_x, l.flip_y) = (n.flag("flipx").unwrap_or(false), n.flag("flipy").unwrap_or(false));
    l.pixel = n.flag("antialiasing") == Some(false);
    if let Some(c) = n.color("color") {
        l.color = c;
    }
    l.motion.from_center = n.flag("updatehitbox") != Some(true);
    let kind = n.get("type").unwrap_or("none").to_lowercase();
    let anims: Vec<LayerAnim> = n
        .children
        .iter()
        .filter(|a| a.name == "anim")
        .filter_map(|a| {
            let scale = l.scale;
            Some(LayerAnim {
                name: a.get("name")?.to_owned(),
                prefix: a.get("anim").unwrap_or_default().to_owned(),
                looped: a.flag("loop").unwrap_or(kind == "loop"),
                frame_indices: a.indices(),
                frame_rate: Some(a.num("fps").filter(|f| *f > 0.0).unwrap_or(24.0)),
                offsets: Some([a.num("x").unwrap_or(0.0), a.num("y").unwrap_or(0.0)]).filter(|o| *o != [0.0; 2] && scale[0] != 0.0),
            })
        })
        .collect();
    if !anims.is_empty() || sheet(&image) {
        l.anim_type = Some("sparrow".into());
        // Sem animação nenhuma, a folha inteira é uma só (`idle`), que o tipo diz quando toca.
        l.animations = if anims.is_empty() {
            vec![LayerAnim { name: "idle".into(), prefix: String::new(), looped: kind != "beat", frame_indices: Vec::new(), frame_rate: Some(24.0), offsets: None }]
        } else {
            anims
        };
        if kind == "beat" {
            l.dance_every = n.num("beatinterval").unwrap_or(1.0).clamp(1.0, 64.0);
        }
    }
    Some(l)
}

fn solid(n: &Node, z: i32) -> Option<StageLayer> {
    let mut l = StageLayer::blank("");
    l.name = n.get("name").unwrap_or_default().to_owned();
    (l.x, l.y, l.z) = (n.num("x")?, n.num("y")?, z);
    let size = [n.num("width")?, n.num("height")?].map(|v| v.max(0.0));
    l.fallback = Some(crate::stage::LayerFallback::Solid { w: size[0], h: size[1], color: n.color("color").unwrap_or([255; 3]) });
    l.scroll = n.pair("scroll").unwrap_or([1.0; 2]);
    l.alpha = n.num("alpha").unwrap_or(1.0).clamp(0.0, 1.0);
    Some(l)
}

// ------------------------------------------------------------------------------------------------ disco

/// O XML de `dir/<name>.xml` nas raízes em uso, sem diferenciar maiúsculas.
fn read(dir: &str, name: &str) -> Option<(PathBuf, String)> {
    if name.trim().is_empty() || !crate::script_entry::safe_name(name) {
        return None;
    }
    let path = crate::assets::find_asset(&format!("{dir}/{name}.xml"))?;
    match crate::assets::read_text(&path) {
        Ok(t) => Some((path, t)),
        Err(e) => {
            crate::song::warn_once(format!("[codename] WARN {}: {e}", path.display()));
            None
        }
    }
}

pub fn find_character(name: &str) -> Option<CharacterData> {
    let (path, text) = read("data/characters", name)?;
    let mut found = character(name, &text);
    if let Some(d) = &mut found {
        locate_sheet(d);
    }
    if found.is_none() {
        crate::song::warn_once(format!("[codename] WARN {}: não é um personagem da Codename", path.display()));
    }
    found
}

/// `images/characters/<sprite>` pode ser uma folha comum, uma pasta com um atlas do Animate ou uma pasta de folhas numeradas
/// (`1.png`, `2.png`...), que juntas são uma só.
fn locate_sheet(d: &mut CharacterData) {
    if crate::assets::find_image(&d.image).is_some() {
        return;
    }
    if crate::assets::find_asset(&format!("images/{}/Animation.json", d.image)).is_some() {
        d.render = crate::character::RenderKind::AnimateAtlas;
        return;
    }
    let parts: Vec<String> = (1..=64).map(|i| format!("{}/{i}", d.image)).take_while(|p| crate::assets::find_image(p).is_some()).collect();
    if !parts.is_empty() {
        d.image = parts.join(",");
    }
}

pub fn find_stage(name: &str) -> Option<StageData> {
    let (path, text) = read("data/stages", name)?;
    let sheet = |image: &str| crate::stage::find_layer_image(image, None).is_some_and(|p| p.with_extension("xml").is_file());
    let found = stage(&text, &sheet);
    if found.is_none() {
        // Há pacotes com a folha de um sprite largada na pasta dos cenários.
        crate::song::warn_once(format!("[codename] WARN {}: não é um cenário da Codename", path.display()));
    }
    found
}

/// `images/icons/<id>/`: `data.xml` diz que animação de `icon.xml` é a normal (`neutral`) e qual é a de quem está perdendo.
pub fn icon(id: &str) -> Option<crate::stage_setup::IconArt> {
    let dir = format!("icons/{id}");
    let data = crate::script_entry::safe_name(id).then(|| crate::assets::find_asset(&format!("images/{dir}/data.xml"))).flatten()?;
    let root = Node::parse(&crate::assets::read_text(data).ok()?)?;
    let anim = |name: &str| root.children.iter().find(|n| n.name == "anim" && n.get("name") == Some(name)).and_then(|n| n.get("anim")).map(str::to_owned);
    Some(crate::stage_setup::IconArt { image: format!("{dir}/icon"), idle: anim("neutral"), losing: anim("lose").or_else(|| anim("losing")), clip: None })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_character_keeps_its_place_and_scales_its_offsets() {
        let xml = r##"<!DOCTYPE codename-engine-character>
<character sprite="Hypno Phase 1 Sheet" x="10" y="-20" camx="100" camy="30" scale="0.5" icon="icon-hypno" color="#F9DF44" antialiasing="false" isPlayer="true">
	<anim name="idle" anim="Hypno Idle 1"/>
	<anim name="singDOWN" anim="Down" x="-97" y="-100" fps="12" loop="true" indices="0..2,7"/>
	<anim anim="sem nome"/>
</character>"##;
        let d = character("Hypno", xml).expect("lê");
        assert_eq!((d.image.as_str(), d.scale, d.position, d.camera_position), ("characters/Hypno Phase 1 Sheet", 0.5, [10.0, -20.0], [100.0, 30.0]));
        assert_eq!((d.healthicon.as_str(), d.healthbar_colors, d.no_antialiasing), ("icon-hypno", [0xF9, 0xDF, 0x44], true));
        assert_eq!(d.codename, Some(CneCharacter { for_player: true }));
        assert_eq!(d.animations.len(), 2);
        let down = &d.animations[1];
        assert_eq!((down.offsets, down.fps, down.looped, down.indices.clone()), ([-48.5, -50.0], 12.0, true, vec![0, 1, 2, 7]));
        // Sem `sprite`, vale o nome do arquivo.
        assert_eq!(character("dawn", "<character/>").expect("lê").image, "characters/dawn");
        assert!(character("x", "<TextureAtlas/>").is_none() && character("x", "nada").is_none() && character("x", r#"<character sprite="../../x"/>"#).is_none());
    }

    #[test]
    fn a_stage_draws_in_the_order_of_its_nodes() {
        let xml = r#"<!DOCTYPE codename-engine-stage>
<stage folder="stages/hell/images/" zoom="0.8" name="hell">
	<sprite x="1" y="2" sprite="wall" type="none" scale="1.5" scrollx="0.7" name="wall"/>
	<girlfriend x="5"/>
	<dad camxoffset="-350" x="2400" camyoffset="40" y="-623"/>
	<sprite sprite="lava" name="lava" type="beat" updateHitbox="true"/>
	<boyfriend scroll="0.5" flipX="false"/>
</stage>"#;
        let d = stage(xml, &|i| i.ends_with("lava")).expect("lê");
        let s = d.slots.expect("ordem");
        assert_eq!((d.default_zoom, d.opponent, d.camera_opponent, d.boyfriend), (0.8, [2400.0, -623.0], [-350.0, 40.0], [770.0, 100.0]));
        let (wall, lava) = (&d.layers[0], &d.layers[1]);
        assert!(wall.z < s.girlfriend.z && s.girlfriend.z < s.opponent.z && s.opponent.z < lava.z && lava.z < s.boyfriend.z);
        assert_eq!((wall.image.as_str(), wall.scroll, wall.scale, wall.motion.from_center), ("stages/hell/images/wall", [0.7, 1.0], [1.5; 2], true));
        assert!(wall.animations.is_empty() && lava.animations[0].name == "idle" && lava.dance_every == 1.0 && !lava.motion.from_center);
        assert_eq!((s.boyfriend.scroll, s.girlfriend.scroll), ([0.5; 2], [0.95; 2]));
        assert!(stage("<TextureAtlas/>", &|_| false).is_none());
    }

    #[test]
    fn a_cut_file_keeps_what_was_read() {
        let d = stage("<stage><sprite sprite='a'/><sprite sprite='b'/><dad x='1'", &|_| false).expect("lê");
        assert_eq!(d.layers.len(), 2);
    }
}
