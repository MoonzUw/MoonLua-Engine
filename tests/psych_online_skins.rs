//! Um mod de skin do Psych Online, como vem, dentro de uma música: quem entra em cada lugar e o que fica na placa. A cwd é do processo:
//! um teste só.

use std::path::{Path, PathBuf};

use moonlua_engine::chart::Direction;
use moonlua_engine::gfx::{Filter, GfxError, Tex, TexId, TextureStore};
use moonlua_engine::play::{load_song_pick, set_modifiers, SongPick};
use moonlua_engine::scene::PlayScene;
use moonlua_engine::settings::Settings;
use moonlua_engine::skins::{self, Sample, Slot};

#[derive(Default)]
struct Store {
    next: u32,
    live: Vec<(TexId, PathBuf)>,
    seen: Vec<PathBuf>,
}

impl TextureStore for Store {
    fn load_image(&mut self, p: &Path, _: Filter) -> Result<Tex, GfxError> {
        self.next += 1;
        self.live.push((TexId(self.next), p.to_path_buf()));
        self.seen.push(p.to_path_buf());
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

fn write(rel: &str, body: impl AsRef<[u8]>) {
    let p = Path::new(rel);
    std::fs::create_dir_all(p.parent().expect("pai")).expect("pasta");
    std::fs::write(p, body).expect("arquivo");
}

fn character(root: &str, id: &str, image: &str) {
    let anim = |a: &str| format!(r#"{{"anim":"{a}","name":"p","fps":24,"loop":false,"indices":[],"offsets":[0,0]}}"#);
    let anims = ["idle", "singLEFT", "singRIGHT"].map(anim).join(",");
    write(&format!("{root}/characters/{id}.json"), format!(r#"{{"image":"characters/{image}","healthicon":"face","position":[0,0],"scale":1,"animations":[{anims}]}}"#));
    write(&format!("{root}/images/characters/{image}.png"), "x");
    write(&format!("{root}/images/characters/{image}.xml"), r#"<TextureAtlas><SubTexture name="p0000" x="0" y="0" width="10" height="20"/></TextureAtlas>"#);
}

#[test]
fn a_psych_online_skin_plays_on_both_sides_and_leaves_nothing_behind() {
    let root = std::env::temp_dir().join(format!("moonlua-po-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("pasta");
    std::env::set_current_dir(&root).expect("cwd");
    // SAFETY: ainda não há outra thread neste processo de teste.
    unsafe { std::env::set_var("MOONLUA_CONFIG_DIR", root.join("config")) };

    for c in ["bf", "gf", "dad", "pico"] {
        character("assets", c, c);
    }
    for (id, player) in [("comum", "bf"), ("ponte", "bf-pixel"), ("outra", "pico")] {
        write(
            &format!("assets/data/{id}/{id}-hard.json"),
            format!(r#"{{"song":{{"song":"{id}","bpm":120,"speed":2,"needsVoices":false,"stage":"palco","player1":"{player}","player2":"dad","gfVersion":"gf",
                "events":[],"notes":[{{"mustHitSection":true,"sectionBeats":4,"sectionNotes":[[600,0,0]]}}]}}}}"#),
        );
        write(&format!("assets/songs/{id}/Inst.ogg"), "x");
    }
    // O formato do 0.14 em diante: o nome puro é o lado do jogador.
    let m = "mods/Raposa";
    character(m, "raposa", "raposa");
    character(m, "raposa-opponent", "raposa-esq");
    character(m, "raposa-pixel", "raposa-px");

    let mut s = Settings::default();
    let key = "mods/Raposa:raposa";
    s.skins.set(Slot::Bf, key.into());
    s.skins.set(Slot::Opponent, key.into());
    assert_eq!(skins::catalog().iter().filter(|k| k.key == key).count(), 2);

    for (song, player, image) in [("comum", "raposa", "raposa.png"), ("ponte", "raposa-pixel", "raposa-px.png"), ("outra", "raposa", "raposa.png")] {
        let mut gpu = Store::default();
        let mut src = load_song_pick(&Path::new("assets/songs").join(song), Some("hard"), &SongPick::default());
        set_modifiers(&mut src, &s);
        let mut scene = PlayScene::load_with(&mut gpu, &src.chart);
        assert_eq!((scene.boyfriend.name.as_str(), scene.opponent.name.as_str()), (player, "raposa-opponent"), "{song}");
        assert!(gpu.seen.iter().any(|p| p.ends_with(image)) && !gpu.seen.iter().any(|p| p.ends_with("characters/bf.png")));
        // As poses do lado do jogador já vêm do lado certo.
        if song == "comum" {
            scene.boyfriend.sing(Direction::Left, false);
            assert_eq!(scene.boyfriend.current_anim(), "singLEFT");
        }
        scene.release(&mut gpu);
        drop(scene);
        assert!(gpu.live.is_empty(), "{:?}", gpu.live);
    }

    // A prévia do menu: a skin, a Default e nada depois.
    let mut gpu = Store::default();
    let list = skins::catalog();
    let skin = list.iter().find(|k| k.slot == Slot::Opponent);
    for (skin, name) in [(skin, "raposa-opponent"), (None, "dad")] {
        let sample = skins::sample(&mut gpu, Slot::Opponent, skin).expect("prévia");
        assert!(matches!(&sample, Sample::Character(c) if c.name == name));
        sample.release(&mut gpu);
        assert!(gpu.live.is_empty());
    }
    let _ = std::env::set_current_dir("/");
    let _ = std::fs::remove_dir_all(&root);
}
