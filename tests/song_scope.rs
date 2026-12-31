//! Camadas de mods durante uma música, skins do jogador e o que fica na placa depois. A cwd é do processo: um teste só.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use moonlua_engine::assets;
use moonlua_engine::gfx::{Filter, GfxError, Tex, TexId, TextureStore};
use moonlua_engine::play::{load_song_pick, set_modifiers, SongPick, SongSource};
use moonlua_engine::scene::PlayScene;
use moonlua_engine::settings::Settings;
use moonlua_engine::skins;

/// Uma placa que sabe de que arquivo é cada textura viva.
#[derive(Default)]
struct Store {
    next: u32,
    live: Vec<(TexId, PathBuf)>,
    seen: BTreeSet<PathBuf>,
}

impl TextureStore for Store {
    fn load_image(&mut self, p: &Path, _: Filter) -> Result<Tex, GfxError> {
        if std::fs::read(p).is_ok_and(|b| b == b"ruim") {
            return Err(GfxError::Size { w: 0, h: 0, reason: "imagem de teste estragada" });
        }
        self.next += 1;
        self.live.push((TexId(self.next), p.to_path_buf()));
        self.seen.insert(p.to_path_buf());
        Ok(Tex { id: TexId(self.next), w: 64.0, h: 64.0 })
    }
    fn upload_rgba(&mut self, w: u32, h: u32, _: &[u8], _: Filter) -> Result<Tex, GfxError> {
        self.next += 1;
        self.live.push((TexId(self.next), PathBuf::new()));
        Ok(Tex { id: TexId(self.next), w: w as f32, h: h as f32 })
    }
    fn release(&mut self, id: TexId) {
        self.live.retain(|l| l.0 != id);
    }
}

impl Store {
    fn saw(&self, p: &str) -> bool {
        self.seen.iter().any(|s| s.ends_with(p))
    }
}

fn write(rel: &str, body: impl AsRef<[u8]>) {
    let p = Path::new(rel);
    std::fs::create_dir_all(p.parent().expect("pai")).expect("pasta");
    std::fs::write(p, body).expect("arquivo");
}

const XML: &str = r#"<TextureAtlas><SubTexture name="parado0000" x="0" y="0" width="10" height="20"/></TextureAtlas>"#;

fn character(root: &str, id: &str) {
    write(
        &format!("{root}/characters/{id}.json"),
        format!(r#"{{"image":"characters/{id}","healthicon":"{id}","position":[0,0],"scale":1,"animations":[{{"anim":"idle","name":"parado","fps":24,"loop":false,"indices":[],"offsets":[0,0]}}]}}"#),
    );
    write(&format!("{root}/images/characters/{id}.png"), root);
    write(&format!("{root}/images/characters/{id}.xml"), XML);
}

fn arrows(root: &str, name: &str) {
    let mut xml = String::from("<TextureAtlas>");
    for (color, dir) in [("purple", "LEFT"), ("blue", "DOWN"), ("green", "UP"), ("red", "RIGHT")] {
        let low = dir.to_lowercase();
        for n in [format!("{color}0"), format!("arrow{dir}"), format!("{low} press"), format!("{low} confirm"), format!("{color} hold piece"), format!("{color} hold end")] {
            xml += &format!(r#"<SubTexture name="{n}0000" x="0" y="0" width="10" height="10"/>"#);
        }
    }
    write(&format!("{root}/images/{name}.png"), root);
    write(&format!("{root}/images/{name}.xml"), xml + "</TextureAtlas>");
}

fn song(root: &str, id: &str, opponent: &str) {
    write(
        &format!("{root}/data/{id}/{id}-hard.json"),
        format!(r#"{{"song":{{"song":"{id}","bpm":120,"speed":2,"needsVoices":false,"stage":"palco","player1":"bf","player2":"{opponent}","gfVersion":"gf",
            "events":[[900,[["Change Character","bf","bf"]]]],"notes":[{{"mustHitSection":true,"sectionBeats":4,"sectionNotes":[[600,0,0]]}}]}}}}"#),
    );
    write(&format!("{root}/songs/{id}/Inst.ogg"), "x");
}

fn open(id: &str, s: &Settings) -> SongSource {
    let mut src = load_song_pick(&Path::new("assets/songs").join(id), Some("hard"), &SongPick::default());
    assert_eq!(src.chart.name, id);
    set_modifiers(&mut src, s);
    src
}

#[test]
fn a_song_sees_its_mod_first_and_leaves_nothing_behind() {
    let root = std::env::temp_dir().join(format!("moonlua-escopo-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("pasta");
    let root = root.canonicalize().expect("raiz");
    std::env::set_current_dir(&root).expect("cwd");
    // SAFETY: ainda não há outra thread neste processo de teste.
    unsafe { std::env::set_var("MOONLUA_CONFIG_DIR", root.join("config")) };

    for c in ["bf", "gf", "dad"] {
        character("assets", c);
    }
    arrows("assets", "NOTE_assets");
    song("assets", "comum", "dad");
    // `dono` está abaixo do `vizinho`, e os dois têm o mesmo vilão e as mesmas setas.
    write("modsList.txt", "vizinho|1\ndono|1\n");
    for m in ["mods/dono", "mods/vizinho"] {
        character(m, "vilao");
        arrows(m, "NOTE_assets");
    }
    song("mods/dono", "tema", "vilao");
    // Duas skins com o mesmo id de personagem de um mod: cada uma usa os próprios arquivos.
    write("skins/neon/skin.json", r#"{"skins":[{"id":"bf","slot":"bf","character":"vilao"},{"id":"setas","slot":"notes","strums":"noteSkins/N"}]}"#);
    character("skins/neon", "vilao");
    arrows("skins/neon", "noteSkins/N");

    let vilao = |p: Option<PathBuf>| p.map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    let now = || vilao(assets::find_asset("images/characters/vilao.png"));
    assert!(now().contains("mods/vizinho"));

    // Sem skin: a música do `dono` usa o que é dele, e a cena não deixa nada.
    let mut gpu = Store::default();
    let mut settings = Settings::default();
    let src = open("tema", &settings);
    let mut scene = PlayScene::load_with(&mut gpu, &src.chart);
    assert!(gpu.saw("mods/dono/images/characters/vilao.png") && !gpu.saw("mods/vizinho/images/characters/vilao.png"));
    assert!(gpu.saw("mods/dono/images/NOTE_assets.png") && scene.note_skin.is_some());
    assert!(now().contains("mods/dono"));
    // A próxima abre antes de a anterior sair: a saída da velha não desfaz a nova.
    let mut other = PlayScene::load_with(&mut gpu, &open("comum", &settings).chart);
    scene.release(&mut gpu);
    drop(scene);
    assert!(now().contains("mods/vizinho"), "música do jogo: a ordem do menu");
    other.release(&mut gpu);
    drop(other);
    assert!(gpu.live.is_empty(), "{:?}", gpu.live);

    // Com skins numa música do jogo. As setas do mod de cima vencem a skin, até o jogador forçar.
    skins::refresh();
    assert_eq!(skins::catalog().len(), 2);
    (settings.skins.bf, settings.skins.notes) = ("skins/neon:bf".into(), "skins/neon:setas".into());
    for force in [false, true] {
        settings.skins.force = force;
        let mut gpu = Store::default();
        let mut scene = PlayScene::load_with(&mut gpu, &open("comum", &settings).chart);
        assert_eq!((scene.boyfriend.name.as_str(), scene.opponent.name.as_str()), ("vilao", "dad"));
        assert!(gpu.saw("skins/neon/images/characters/vilao.png") && !gpu.saw("mods/vizinho/images/characters/vilao.png"));
        // O `Change Character` para o `bf` é a própria skin: o comum nem é carregado.
        assert!(!gpu.saw("assets/images/characters/bf.png"));
        assert_eq!(gpu.saw("skins/neon/images/noteSkins/N.png"), force);
        scene.release(&mut gpu);
        drop(scene);
        assert!(gpu.live.is_empty(), "{:?}", gpu.live);
        assert!(now().contains("mods/vizinho"));
    }

    // Um mod que troca o `bf` vence a skin; forçada, ela vence.
    character("mods/dono", "bf");
    assets::clear_listing_cache();
    for (force, who) in [(false, "bf"), (true, "vilao")] {
        settings.skins.force = force;
        let mut gpu = Store::default();
        let mut scene = PlayScene::load_with(&mut gpu, &open("tema", &settings).chart);
        assert_eq!(scene.boyfriend.name, who);
        scene.release(&mut gpu);
        assert!(gpu.live.is_empty(), "{:?}", gpu.live);
    }

    // A arte da skin não abre: fica quem ela vestia, sem textura perdida.
    write("skins/neon/images/characters/vilao.png", "ruim");
    let mut gpu = Store::default();
    let mut scene = PlayScene::load_with(&mut gpu, &open("comum", &settings).chart);
    assert_eq!(scene.boyfriend.name, "bf");
    assert!(scene.boyfriend.has_sprite());
    scene.release(&mut gpu);
    drop(scene);
    assert!(gpu.live.is_empty(), "{:?}", gpu.live);
    let _ = std::env::set_current_dir("/");
    let _ = std::fs::remove_dir_all(&root);
}
