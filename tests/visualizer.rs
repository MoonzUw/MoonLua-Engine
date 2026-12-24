//! Visualizador de áudio preso ao apoio de um personagem, na pasta de jogo de verdade (cwd): ordem de desenho, alturas,
//! folha trocada por um mod e falha isolada (sem a folha o apoio aparece igual). Um teste só: a cwd é do processo.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use moonlua_engine::assets;
use moonlua_engine::audio::SongAudio;
use moonlua_engine::chart::Chart;
use moonlua_engine::gfx::{Filter, GfxError, RenderCmd, RenderList, Tex, TexId, TextureStore, LOGICAL_HD};
use moonlua_engine::mods::ModManager;
use moonlua_engine::play::{demo_chart, KeyFrame, PlayCtx, PlayFrame, PlayState, SongSource};
use moonlua_engine::noteskin::NoteSkin2D;
use moonlua_engine::scene::PlayScene;
use moonlua_engine::settings::Settings;
use moonlua_engine::song::Difficulty;

#[derive(Default)]
struct Store {
    next: u32,
    live: HashMap<u32, PathBuf>,
}
impl TextureStore for Store {
    fn load_image(&mut self, path: &Path, _: Filter) -> Result<Tex, GfxError> {
        if !path.is_file() {
            return Err(GfxError::Size { w: 0, h: 0, reason: "ausente" });
        }
        self.next += 1;
        self.live.insert(self.next, path.to_path_buf());
        Ok(Tex { id: TexId(self.next), w: 700.0, h: 300.0 })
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

/// `(arquivo, x na folha, posição na tela)` de cada quad do mundo, na ordem.
fn drawn(s: &PlayScene, store: &Store) -> Vec<(String, f32, f32)> {
    let mut out = RenderList::default();
    out.begin(LOGICAL_HD);
    s.render_world(&mut out);
    let min = |p: &[[f32; 2]; 4]| p.iter().map(|p| p[0]).fold(f32::MAX, f32::min);
    out.cmds()
        .iter()
        .filter_map(|c| match c {
            RenderCmd::Quad { tex, uv, pos, .. } => {
                Some((store.live.get(&tex.0)?.file_stem()?.to_string_lossy().into_owned(), min(uv), min(pos)))
            }
            _ => None,
        })
        .collect()
}

const SCRIPT: &str = r#"class X extends BaseCharacter {
    function onCreate() {
        body = new FunkinSprite(0, 0, Paths.image('characters/body'));
        back = new FunkinSprite(0, 0, Paths.image('characters/back'));
        viz = new ABotVis(FlxG.sound.music, false);
        body.x = this.x - 40;
        body.y = this.y + 50;
        body.zIndex = this.zIndex - 10;
        viz.x = body.x + 200;
        viz.y = body.y + 80;
        viz.zIndex = body.zIndex - 1;
        back.x = body.x;
        back.y = body.y;
        back.zIndex = body.zIndex - 8;
    }"#;

/// Folha com 6 quadros por barra: o quadro `q` da barra `b` fica em x = 60·q + b.
fn viz_sheet(root: &str) {
    let frames: String = (1..=7)
        .flat_map(|b| (0..6).map(move |q| format!(r#"<SubTexture name="viz{b}000{q}" x="{}" y="0" width="50" height="200"/>"#, 60 * q + b)))
        .collect();
    write(&format!("{root}/images/characters/abot/aBotViz.xml"), &format!("<TextureAtlas>{frames}</TextureAtlas>"));
    write(&format!("{root}/images/characters/abot/aBotViz.png"), "x");
}

fn chart() -> Chart {
    Chart { gf: Some("sitter".into()), ..demo_chart() }
}

#[test]
fn visualizer_reacts_and_fails_alone() {
    let root = std::env::temp_dir().join(format!("moonlua-viz-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("raiz");
    std::env::set_current_dir(&root).expect("cwd");
    write("assets/data/characters/sitter.json", r#"{"assetPath":"characters/sitter","animations":[{"name":"idle","prefix":"idle"}]}"#);
    write("assets/images/characters/sitter.xml", r#"<TextureAtlas><SubTexture name="idle0000" x="0" y="0" width="200" height="300"/></TextureAtlas>"#);
    for f in ["sitter", "body", "back"] {
        write(&format!("assets/images/characters/{f}.png"), "x");
    }
    write("assets/scripts/characters/sitter.hxc", SCRIPT);
    assets::set_mods(ModManager::discover("."));

    // ---- sem a folha: o apoio aparece inteiro, só as barras faltam.
    let mut store = Store::default();
    let mut s = PlayScene::load_with(&mut store, &chart());
    s.set_visualizer(&[1.0; 7]);
    assert!(!s.has_visualizer());
    assert_eq!(drawn(&s, &store).iter().map(|d| d.0.as_str()).collect::<Vec<_>>(), ["back", "body", "sitter"]);
    s.release(&mut store);
    assert!(store.live.is_empty(), "{:?}", store.live);

    // ---- com a folha: entre o fundo e o corpo, uma barra ao lado da outra.
    viz_sheet("assets");
    assets::clear_listing_cache();
    let mut s = PlayScene::load_with(&mut store, &chart());
    assert!(s.has_visualizer());
    assert_eq!(drawn(&s, &store).len(), 3, "apagadas até a música tocar");
    s.set_visualizer(&[1.0; 7]);
    let d = drawn(&s, &store);
    assert_eq!((d[0].0.as_str(), d[8].0.as_str(), d[9].0.as_str()), ("back", "body", "sitter"));
    let bars = &d[1..8];
    assert!(bars.iter().all(|b| b.0 == "aBotViz") && bars.windows(2).all(|w| w[0].2 < w[1].2), "{bars:?}");
    // Quadro 0 = cheia, 5 = a menor; altura 0 e valores inválidos apagam.
    s.set_visualizer(&[1.0, 0.84, 0.5, 0.17, 0.0, f32::NAN, 99.0]);
    let x: Vec<f32> = drawn(&s, &store).iter().filter(|d| d.0 == "aBotViz").map(|d| d.1).collect();
    assert_eq!(x, [1.0, 62.0, 183.0, 304.0, 7.0]);
    s.set_visualizer(&[0.0; 7]);
    assert_eq!(drawn(&s, &store).len(), 3);

    // ---- pelo `PlayState`, sem áudio: segue a batida só depois da contagem.
    let settings = Settings::default();
    let src = SongSource { chart: chart(), audio_dir: PathBuf::new(), label: String::new() };
    let mut state = PlayState::from_parts(src, Some(Difficulty::Hard), &settings, s, SongAudio::silent(60_000.0));
    let skin = NoteSkin2D::default();
    let ctx = PlayCtx { skin: &skin, settings: &settings, story: None, fps: 60, show_debug: false };
    let mut frame = PlayFrame::default();
    let lit = |state: &PlayState| drawn(&state.scene, &store).iter().filter(|d| d.0 == "aBotViz").count();
    state.step(0.016, &KeyFrame::default(), &ctx, &mut frame);
    assert_eq!(lit(&state), 0, "contagem");
    state.audio.start(0.0);
    state.step(0.1, &KeyFrame::default(), &ctx, &mut frame);
    assert_eq!(lit(&state), 7);
    state.release(&mut store);
    assert!(store.live.is_empty(), "{:?}", store.live);

    // ---- um mod troca a folha como qualquer outro asset.
    viz_sheet("mods/qualquer");
    assets::set_mods(ModManager::discover("."));
    let mut s = PlayScene::load_with(&mut store, &chart());
    assert!(store.live.values().any(|p| p.to_string_lossy().contains("mods/qualquer/")), "{:?}", store.live);
    s.release(&mut store);

    std::env::set_current_dir(std::env::temp_dir()).expect("cwd");
    let _ = std::fs::remove_dir_all(root);
}
