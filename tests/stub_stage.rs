//! Cenário de rascunho (JSON sem props, tudo no `.hxc`), do disco até a cena montada: preset, GF opcional, imagem que falta
//! e flags lidas do script. Um teste só: a cwd é do processo.

use std::path::Path;

use moonlua_engine::chart::Chart;
use moonlua_engine::gfx::{Filter, GfxError, Tex, TexId, TextureStore};
use moonlua_engine::scene::PlayScene;

#[derive(Default)]
struct Store(u32);
impl TextureStore for Store {
    fn load_image(&mut self, _: &Path, _: Filter) -> Result<Tex, GfxError> {
        self.0 += 1;
        Ok(Tex { id: TexId(self.0), w: 64.0, h: 64.0 })
    }
    fn upload_rgba(&mut self, w: u32, h: u32, _: &[u8], _: Filter) -> Result<Tex, GfxError> {
        Err(GfxError::Size { w, h, reason: "não usado" })
    }
    fn release(&mut self, _: TexId) {}
}

fn write(rel: &str, body: &str) {
    let p = Path::new(rel);
    std::fs::create_dir_all(p.parent().expect("pai")).expect("pasta");
    std::fs::write(p, body).expect("arquivo");
}

fn draft(name: &str) {
    write(
        &format!("assets/data/stages/{name}.json"),
        r#"{"props": [], "cameraZoom": 0.85, "characters": {"bf": {"zIndex": 300, "position": [770, 450]},
            "dad": {"zIndex": 200, "position": [100, 100]}, "gf": {"zIndex": 400, "position": [100, 100]}}}"#,
    );
}

fn scene(stage: &str, gf: Option<&str>) -> PlayScene {
    let gf = gf.map_or(String::new(), |g| format!(r#","gfVersion":"{g}""#));
    let json = format!(r#"{{"song":{{"song":"T","bpm":120,"speed":1,"stage":"{stage}","player1":"bf","player2":"foe"{gf},"notes":[]}}}}"#);
    let mut chart = Chart::from_json_str(&json).expect("chart");
    if gf.is_empty() {
        chart.gf = None; // como na metadata do V-Slice sem `girlfriend`
    }
    PlayScene::load_with(&mut Store::default(), &chart)
}

#[test]
fn draft_stage_from_disk_to_scene() {
    let root = std::env::temp_dir().join(format!("moonlua-stub-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("pasta");
    std::env::set_current_dir(&root).expect("cwd");
    for name in ["bf", "foe"] {
        write(
            &format!("assets/data/characters/{name}.json"),
            &format!(r#"{{"assetPath":"characters/{name}","animations":[{{"name":"idle","prefix":"idle"}}]}}"#),
        );
        write(&format!("assets/images/characters/{name}.png"), "x");
        write(
            &format!("assets/images/characters/{name}.xml"),
            r#"<TextureAtlas><SubTexture name="idle0000" x="0" y="0" width="10" height="20"/></TextureAtlas>"#,
        );
    }
    ["papyrus", "hall", "field", "outro"].iter().for_each(|n| draft(n));
    write("assets/shared/images/bonusSongs/Papyrus_BG.png", "x");
    write("assets/images/cup/BG-01.png", "x");
    write("assets/scripts/stages/outro.hxc", "class O extends Stage { function onCreate(e) { hideGirlfriend = true; defaultCamZoom = 0.5; } }");

    // Preset inteiro: canto superior esquerdo (o JSON daria pés), fundo no lugar, sem GF.
    let s = scene("papyrus", None);
    assert!(s.girlfriend.is_none());
    assert_eq!((s.boyfriend.pos.to_array(), s.opponent.pos.to_array()), ([770.0, 415.0], [-384.4, 75.0]));
    assert_eq!((s.stage.data.layers.len(), s.stage.loaded_textures()), (1, 1));
    assert_eq!((s.stage.data.layers[0].x, s.stage.data.default_zoom), (-882.0, 0.85));

    // A música declara a GF: ela entra e o oponente abre espaço.
    let s = scene("papyrus", Some("gf"));
    assert!(s.girlfriend.is_some());
    assert_eq!(s.opponent.pos.x, -384.4 + 250.0);

    // Imagens faltando, todas ou parte: o preset continua valendo, sem cair no stage padrão.
    let s = scene("hall", None);
    assert_eq!((s.stage.name.as_str(), s.stage.data.layers.len(), s.boyfriend.pos.x), ("hall", 0, 616.3));
    let s = scene("field", None);
    assert_eq!(s.stage.data.layers.iter().map(|l| l.image.as_str()).collect::<Vec<_>>(), ["cup/BG-01"]);

    // Rascunho sem preset: fica como no JSON, e só as flags do script valem.
    let s = scene("outro", Some("gf"));
    assert!(s.girlfriend.is_none() && s.stage.data.feet_positions);
    assert_eq!(s.stage.data.default_zoom, 0.5);

    // Os outros cenários continuam com a GF padrão.
    assert!(scene("stage", None).girlfriend.is_some());

    let _ = std::env::set_current_dir(std::env::temp_dir());
    let _ = std::fs::remove_dir_all(&root);
}
