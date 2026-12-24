//! `spookyMansionErect` (Spookeez da Nene): as camadas do relâmpago não ficam acesas em repouso, e a versão normal dos
//! personagens `-dark` recebe a mesma luz do cenário. Um teste só: o diretório de trabalho é do processo.

use std::collections::HashMap;
use std::path::Path;

use moonlua_engine::chart::Chart;
use moonlua_engine::gfx::{Filter, GfxError, RenderCmd, RenderList, Tex, TexId, TextureStore, LOGICAL_HD};
use moonlua_engine::rhythm::Conductor;
use moonlua_engine::scene::PlayScene;
use moonlua_engine::stage_script::AMBIENT_LIGHT;

#[derive(Default)]
struct Store {
    next: u32,
    live: HashMap<u32, String>,
}
impl TextureStore for Store {
    fn load_image(&mut self, path: &Path, _: Filter) -> Result<Tex, GfxError> {
        self.next += 1;
        self.live.insert(self.next, path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default());
        Ok(Tex { id: TexId(self.next), w: 64.0, h: 64.0 })
    }
    fn upload_rgba(&mut self, _: u32, _: u32, _: &[u8], _: Filter) -> Result<Tex, GfxError> {
        Err(GfxError::Size { w: 0, h: 0, reason: "não usado" })
    }
    fn release(&mut self, id: TexId) {
        assert!(self.live.remove(&id.0).is_some(), "textura devolvida duas vezes");
    }
}

fn write(rel: &str, body: &str) {
    let p = Path::new(rel);
    std::fs::create_dir_all(p.parent().expect("pai")).expect("pasta");
    std::fs::write(p, body).expect("arquivo");
}

fn character(name: &str, normal: Option<&str>) {
    write(
        &format!("assets/data/characters/{name}.json"),
        &format!(r#"{{"assetPath":"characters/{name}","flipX":true,"animations":[{{"name":"idle","prefix":"idle"}},{{"name":"singLEFT","prefix":"left"}}]}}"#),
    );
    write(&format!("assets/images/characters/{name}.png"), "x");
    write(
        &format!("assets/images/characters/{name}.xml"),
        r#"<TextureAtlas><SubTexture name="idle0000" x="0" y="0" width="10" height="20"/><SubTexture name="left0000" x="20" y="0" width="10" height="20"/></TextureAtlas>"#,
    );
    if let Some(n) = normal {
        write(&format!("assets/scripts/characters/{name}.hxc"), &format!("\tnormalChar = CharacterDataParser.fetchCharacter('{n}');\n"));
    }
}

/// `nome da textura -> (alfa 0..1, posição na lista, x na textura)` do quadro atual.
fn drawn(s: &PlayScene, store: &Store) -> HashMap<String, (f32, usize, f32)> {
    let mut out = RenderList::default();
    out.begin(LOGICAL_HD);
    s.render_world(&mut out);
    let quads = out.cmds().iter().enumerate().filter_map(|(i, c)| match c {
        RenderCmd::Quad { tex, color, uv, .. } => {
            let x = uv.iter().map(|p| p[0]).fold(f32::MAX, f32::min);
            Some((store.live.get(&tex.0)?.clone(), ((color[0] & 0xFF) as f32 / 255.0, i, x)))
        }
        _ => None,
    });
    quads.collect()
}

#[test]
fn room_and_characters_share_the_same_light() {
    let root = std::env::temp_dir().join(format!("moonlua-erect-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("assets")).expect("pasta");
    std::env::set_current_dir(&root).expect("cwd");
    let prop = |name: &str, z: i32| {
        write(&format!("assets/images/erect/{name}.png"), "x");
        format!(r#"{{"name":"{name}","assetPath":"erect/{name}","zIndex":{z},"position":[0,0]}}"#)
    };
    let props = [prop("bgDark", -100), prop("bgLight", -99), prop("stairsDark", 400), prop("stairsLight", 401)].join(",");
    let who = |z: i32| format!(r#"{{"zIndex":{z},"position":[300,800],"cameraOffsets":[0,0]}}"#);
    write(
        "assets/data/stages/spookyMansionErect.json",
        &format!(r#"{{"version":"1.0.0","name":"x","cameraZoom":1,"props":[{props}],"characters":{{"bf":{},"gf":{},"dad":{}}}}}"#, who(200), who(100), who(200)),
    );
    character("p-dark", Some("p-layer"));
    character("p-layer", None);
    character("o-dark", Some("o"));
    character("o", None);
    // Sem camada normal: no clarão não pode sumir.
    character("g-plain", None);

    let meta = r#"{"songName":"Spookeez (Nene Mix)","timeChanges":[{"t":0,"bpm":150}],
        "playData":{"characters":{"player":"p-dark","girlfriend":"g-plain","opponent":"o-dark"},"stage":"spookyMansionErect"}}"#;
    let notes = r#"{"scrollSpeed":{"normal":1},"notes":{"normal":[{"t":0,"d":6}]},"events":[]}"#;
    let chart = Chart::from_vslice(notes, meta, None).expect("chart");
    let mut store = Store::default();
    let mut s = PlayScene::load_with(&mut store, &chart);
    let conductor = Conductor::new(&chart);

    let check = |s: &PlayScene, light: f32, when: &str| {
        let d = drawn(s, &store);
        let alpha = |n: &str| d.get(n).map_or(0.0, |x| x.0);
        for layer in ["bgLight", "stairsLight"] {
            assert!((alpha(layer) - light).abs() < 0.01, "{when}: {layer} com alfa {} e luz {light}", alpha(layer));
        }
        for (dark, normal) in [("p-dark", "p-layer"), ("o-dark", "o")] {
            assert_eq!(alpha(normal), 1.0, "{when}: {normal} sempre atrás da escura");
            assert!((alpha(dark) - (1.0 - light)).abs() < 0.01, "{when}: {dark} com alfa {} e luz {light}", alpha(dark));
            if let Some(top) = d.get(dark) {
                assert!(d[normal].1 < top.1, "{when}: {normal} por baixo de {dark}");
                assert_eq!(d[normal].2, top.2, "{when}: mesma animação nas duas camadas");
            }
        }
        assert_eq!(alpha("g-plain"), 1.0, "{when}: quem não tem camada normal não some");
        assert_eq!((alpha("bgDark"), alpha("stairsDark")), (1.0, 1.0));
    };
    const { assert!(AMBIENT_LIGHT > 0.0 && AMBIENT_LIGHT < 0.6, "nem silhueta, nem relâmpago parado") };
    check(&s, AMBIENT_LIGHT, "antes do primeiro update");
    s.update(0.016, -500.0, &conductor, &chart, false, false);
    check(&s, AMBIENT_LIGHT, "contagem");
    s.boyfriend.sing(moonlua_engine::chart::Direction::Left, false);
    s.update(0.016, 1200.0, &conductor, &chart, true, false);
    check(&s, AMBIENT_LIGHT, "cantando");
    // Beat 4 (1600 ms a 150 BPM): relâmpago de abertura da Spookeez.
    s.update(0.016, 1601.0, &conductor, &chart, false, false);
    check(&s, 1.0, "relâmpago");
    for _ in 0..120 {
        s.update(1.0 / 60.0, 1650.0, &conductor, &chart, false, false);
    }
    check(&s, AMBIENT_LIGHT, "depois do relâmpago");
    s.update(0.016, 1601.0, &conductor, &chart, false, false);
    s.reset();
    check(&s, AMBIENT_LIGHT, "reinício");
    assert!(s.script.opening_strike, "o reinício mantém o relâmpago da abertura");

    s.release(&mut store);
    assert!(store.live.is_empty(), "sobraram texturas: {:?}", store.live);
    let _ = std::env::set_current_dir(std::env::temp_dir());
    let _ = std::fs::remove_dir_all(root);
}
