//! Pasta `_merge/` dos mods sobre um personagem da base: animações acrescentadas em outro atlas, conflito entre mods
//! e com a base, remendo quebrado e ausência de `_merge/`.
//!
//! Um teste só: a pasta de trabalho e a lista de mods são globais do processo.

use std::collections::HashSet;
use std::fs;
use std::path::Path;

use moonlua_engine::character::{Character, CharacterData, CharSprite};
use moonlua_engine::gfx::{Filter, GfxError, RenderCmd, RenderList, Tex, TexId, TextureStore, LOGICAL_HD};

/// Não decodifica nada: guarda o caminho de cada textura e quais ainda estão vivas.
#[derive(Default)]
struct Store {
    loaded: Vec<String>,
    live: HashSet<u32>,
}

impl TextureStore for Store {
    fn load_image(&mut self, path: &Path, _: Filter) -> Result<Tex, GfxError> {
        let id = self.loaded.len() as u32 + 100;
        self.loaded.push(path.to_string_lossy().replace('\\', "/"));
        self.live.insert(id);
        Ok(Tex { id: TexId(id), w: 256.0, h: 256.0 })
    }
    fn upload_rgba(&mut self, _: u32, _: u32, _: &[u8], _: Filter) -> Result<Tex, GfxError> {
        Err(GfxError::Size { w: 0, h: 0, reason: "não usado" })
    }
    fn release(&mut self, id: TexId) {
        assert!(self.live.remove(&id.0), "textura {id:?} devolvida duas vezes");
    }
}

fn write(path: &str, text: &str) {
    let p = Path::new(path);
    fs::create_dir_all(p.parent().expect("pasta")).expect("mkdir");
    fs::write(p, text).expect("write");
}

/// `(rótulo, x, y)` do sprite naquele quadro.
type Label<'a> = (&'a str, i32, i32);

/// Atlas do Animate com um sprite de 10x20 por rótulo, um quadro cada.
fn atlas(dir: &str, labels: &[Label]) {
    let part = |f: &dyn Fn(usize, &Label) -> String| labels.iter().enumerate().map(|(i, l)| f(i, l)).collect::<Vec<_>>().join(",");
    let names = part(&|i, (n, ..)| format!(r#"{{"N": "{n}", "I": {i}, "DU": 1, "E": []}}"#));
    let art = part(&|i, (_, x, y)| format!(r#"{{"I": {i}, "DU": 1, "E": [{{"ASI": {{"N": "0", "MX": [1,0,0,1,{x},{y}]}}}}]}}"#));
    write(
        &format!("{dir}/Animation.json"),
        &format!(r#"{{"AN": {{"N": "t", "SN": "root", "TL": {{"L": [{{"LN": "labels", "FR": [{names}]}}, {{"LN": "art", "FR": [{art}]}}]}}}}, "MD": {{"V": "BTA 1.2.0", "FRT": 24}}}}"#),
    );
    write(&format!("{dir}/spritemap1.json"), r#"{"ATLAS": {"SPRITES": [{"SPRITE": {"name": "0", "x": 0, "y": 0, "w": 10, "h": 20, "rotated": false}}]}}"#);
    write(&format!("{dir}/spritemap1.png"), "png");
}

fn sparrow(path: &str, frames: &[&str]) {
    let sub: String = frames.iter().map(|n| format!(r#"<SubTexture name="{n}0000" x="0" y="0" width="30" height="40"/>"#)).collect();
    write(&format!("{path}.xml"), &format!(r#"<TextureAtlas imagePath="x.png">{sub}</TextureAtlas>"#));
    write(&format!("{path}.png"), "png");
}

/// Toca `anim` com o personagem em (1000, 500) e devolve `(textura, canto superior esquerdo)` do único quad.
fn drawn(c: &mut Character, st: &Store, anim: &str) -> (String, [f32; 2]) {
    assert!(c.play_anim(anim, true), "sem `{anim}`");
    c.pos = [1000.0, 500.0].into();
    let mut out = RenderList::default();
    out.begin(LOGICAL_HD);
    c.render_world(&mut out);
    let quads: Vec<_> = out.cmds().iter().filter_map(|q| if let RenderCmd::Quad { pos, tex, .. } = q { Some((pos, tex)) } else { None }).collect();
    assert_eq!(quads.len(), 1, "{anim}");
    let (pos, tex) = quads[0];
    let min = |k: usize| pos.iter().map(|p| p[k]).fold(f32::MAX, f32::min);
    (st.loaded[tex.0 as usize - 100].clone(), [min(0), min(1)])
}

const BASE_BF: &str = r#"{"renderType": "multianimateatlas", "assetPath": "shared:characters/bf", "flipX": true, "animations": [
    {"name": "idle", "prefix": "Idle"}, {"name": "hey", "prefix": "Hey", "offsets": [1, 1]},
    {"name": "firstDeath", "prefix": "Death", "assetPath": "shared:characters/bf-death"}]}"#;

#[test]
fn merge_folder_adds_and_overrides_character_animations() {
    let dir = std::env::temp_dir().join(format!("moonlua-char-merge-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("mkdir");
    std::env::set_current_dir(&dir).expect("chdir");

    // Base: `bf` (atlas de morte ausente, como numa instalação parcial), `gf`, `solo` e `spark` (Sparrow).
    write("assets/preload/data/characters/bf.json", BASE_BF);
    write("assets/preload/data/characters/gf.json", BASE_BF);
    write("assets/preload/data/characters/solo.json", BASE_BF);
    write("assets/preload/data/characters/broken.json", BASE_BF);
    write("assets/preload/data/characters/spark.json", r#"{"assetPath": "characters/spark", "animations": [{"name": "idle", "prefix": "idle"}]}"#);
    sparrow("assets/shared/images/characters/spark", &["idle"]);
    // Linha do tempo inteira começa em (-5, -8); o Idle em (0, 0): fica 5 e 8 px para dentro da caixa do personagem.
    atlas("assets/shared/images/characters/bf", &[("Idle", 0, 0), ("Hey", -5, -8)]);

    write("modsList.txt", "top|1\nbad|1\nlow|1\noff|0\n");
    // `low`: morte num atlas próprio (rótulo com espaço no fim, como o Vs. Vamp) e a versão dele de `hey`.
    atlas("mods/low/shared/images/characters/bf-boom", &[("Boom ", 300, 400), ("Low Hey", 310, 400)]);
    write(
        "mods/low/_merge/data/characters/bf.json",
        r#"[{"op": "add", "path": "/animations/-", "value": {"name": "firstDeath-boom", "prefix": "Boom", "assetPath": "shared:characters/bf-boom", "animType": "framelabel", "offsets": [3, 4]}},
            {"op": "add", "path": "/animations/-", "value": {"name": "deathLoop-boom", "prefix": "Boom", "assetPath": "shared:characters/bf-boom", "looped": true}},
            {"op": "add", "path": "/animations/-", "value": {"name": "hey", "prefix": "Low Hey", "assetPath": "shared:characters/bf-boom", "offsets": [2, 2]}},
            {"op": "replace", "path": "/scale", "value": 3}]"#,
    );
    // `top`: vence `low` em `hey` e `scale`; a segunda definição de `idle` aponta para um atlas que não existe.
    atlas("mods/top/shared/images/characters/bf-top", &[("Top Hey", 50, 60)]);
    write(
        "mods/top/_merge/data/characters/bf.json",
        r#"[{"op": "add", "path": "/animations/-", "value": {"name": "hey", "prefix": "Top Hey", "assetPath": "shared:characters/bf-top", "offsets": [7, 9]}},
            {"op": "add", "path": "/animations/-", "value": {"name": "idle", "prefix": "Nada", "assetPath": "shared:characters/nada", "offsets": [99, 99]}},
            {"op": "replace", "path": "$.animations[?(@.name=='firstDeath-boom')].offsets", "value": [5, 6]},
            {"op": "replace", "path": "/scale", "value": 1}]"#,
    );
    // Substitui `solo` por inteiro; o remendo de `low`, de prioridade menor, ainda entra por cima.
    write("mods/top/data/characters/solo.json", &BASE_BF.replace("\"Hey\"", "\"Idle\""));
    write("mods/low/_merge/data/characters/solo.json", r#"[{"op": "add", "path": "/startingAnimation", "value": "hey"}]"#);
    // `bad`: falha no meio / resultado que não é personagem. `off`: desativado.
    let bad = r#"[{"op": "replace", "path": "/scale", "value": 50}, {"op": "remove", "path": "/nada"}]"#;
    write("mods/bad/_merge/data/characters/bf.json", bad);
    write("mods/bad/_merge/data/characters/broken.json", r#"[{"op": "remove", "path": "/assetPath"}]"#);
    write("mods/off/_merge/data/characters/bf.json", r#"[{"op": "remove", "path": "/animations"}]"#);
    // Um personagem Sparrow recebe um gesto em atlas do Animate.
    write(
        "mods/low/_merge/data/characters/spark.json",
        r#"[{"op": "add", "path": "/animations/-", "value": {"name": "boom", "prefix": "Boom", "assetPath": "characters/bf-boom"}}]"#,
    );
    // Remendo sem base: não cria personagem.
    write("mods/low/_merge/data/characters/ghost.json", r#"[{"op": "add", "path": "/scale", "value": 1}]"#);

    let mut st = Store::default();

    // --- mesclagem: a base continua e as animações do mod entram com o atlas delas.
    let mut bf = Character::load_with(&mut st, "bf", true);
    assert!(matches!(bf.sprite, Some(CharSprite::Multi(_))));
    for a in ["idle", "hey", "firstDeath-boom", "deathLoop-boom"] {
        assert!(bf.has_anim(a), "{a}");
    }
    assert!(!bf.has_anim("firstDeath"), "o atlas de morte da base não existe");
    assert_eq!(bf.current_anim(), "idle");
    assert_eq!(bf.data.scale, 1.0);

    let main = "assets/shared/images/characters/bf/spritemap1.png";
    // `idle` do `top` não carregou: fica o da base, com os offsets da base.
    let (tex, at) = drawn(&mut bf, &st, "idle");
    assert!(tex.ends_with(main), "{tex}");
    assert_eq!(at, [1000.0 + 5.0, 500.0 + 8.0]);
    // Origem do outro atlas: o canto da caixa inteira dele (300, 400) no canto do personagem; offsets [5, 6].
    let (tex, at) = drawn(&mut bf, &st, "firstDeath-boom");
    assert!(tex.ends_with("mods/low/shared/images/characters/bf-boom/spritemap1.png"), "{tex}");
    assert_eq!(at, [1000.0 - 5.0, 500.0 - 6.0]);

    // --- conflito: `hey` existe na base, em `low` e em `top`; vale o do topo, com gráfico e offsets dele.
    let (tex, at) = drawn(&mut bf, &st, "hey");
    assert!(tex.ends_with("mods/top/shared/images/characters/bf-top/spritemap1.png"), "{tex}");
    assert_eq!(at, [1000.0 - 7.0, 500.0 - 9.0]);
    assert_eq!(bf.data.animations.iter().filter(|a| a.anim == "hey").count(), 1);
    assert_eq!(st.live.len(), 3);
    bf.release(&mut st);
    assert!(st.live.is_empty());

    // Espelhado (mesmo personagem como oponente): a troca de folha espelha pela mesma regra.
    let mut opp = Character::load_with(&mut st, "bf", false);
    assert!(opp.flipped());
    assert_eq!(drawn(&mut opp, &st, "idle").1, [1000.0, 500.0 + 8.0]);
    // As direitas coincidem (Idle e caixa inteira da base acabam em 10). A caixa do `bf-boom` tem 20 px e o sprite, no
    // lado esquerdo dela, passa para o direito (+10); depois entra o offset.
    assert_eq!(drawn(&mut opp, &st, "firstDeath-boom").1, [1000.0 + 10.0 - 5.0, 500.0 - 6.0]);
    opp.release(&mut st);

    // Determinístico: carregar de novo dá os mesmos dados.
    let again = |n: &str| CharacterData::find_json(n).unwrap_or_else(|| panic!("{n}"));
    assert_eq!(again("bf"), again("bf"));

    // --- override de arquivo + remendo: o arquivo é o de `top`, remendado por `low`.
    let solo = again("solo");
    assert_eq!(solo.starting_animation.as_deref(), Some("hey"));
    assert_eq!(solo.animations[1].name, "Idle");

    // --- sem `_merge/` (ou com um que não serve): igual ao JSON puro.
    for n in ["gf", "broken"] {
        assert_eq!(again(n), CharacterData::from_any_str(n, BASE_BF).expect("json"), "{n}");
    }
    assert!(CharacterData::find_json("ghost").is_none());

    // --- folhas de tipos diferentes no mesmo personagem.
    let mut spark = Character::load_with(&mut st, "spark", false);
    let (tex, at) = drawn(&mut spark, &st, "idle");
    assert!(tex.ends_with("spark.png") && at == [1000.0, 500.0], "{tex} {at:?}");
    let (tex, at) = drawn(&mut spark, &st, "boom");
    assert!(tex.ends_with("bf-boom/spritemap1.png") && at == [1000.0, 500.0], "{tex} {at:?}");
    spark.release(&mut st);
    assert!(st.live.is_empty());

    // Só a folha extra existe (a principal sumiu): não vira um personagem que só sabe morrer.
    fs::remove_dir_all("assets/shared/images/characters/bf").expect("rm");
    assert!(!Character::load_with(&mut st, "bf", true).has_sprite());
    assert!(st.live.is_empty());

    let _ = std::env::set_current_dir(std::env::temp_dir());
    let _ = fs::remove_dir_all(&dir);
}
