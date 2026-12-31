//! A transição por adesivos de ponta a ponta, sem janela: menu -> música -> menu, com o pacote que a música pede. A cwd é do processo:
//! um teste só. O relógio dela é o tempo real, por isso os laços dormem.

use std::path::{Path, PathBuf};
use std::time::Duration;

use moonlua_engine::audio::{MenuAudio, SongAudio};
use moonlua_engine::chart::Chart;
use moonlua_engine::gfx::{Filter, GfxError, RenderList, Tex, TexId, TextureStore, LOGICAL_HD};
use moonlua_engine::menu::{FreeplayState, MenuContext, MenuInput, Transition};
use moonlua_engine::noteskin::NoteSkin2D;
use moonlua_engine::play::{KeyFrame, PlayCtx, PlayExit, PlayFrame, PlayState, SongSource};
use moonlua_engine::scene::PlayScene;
use moonlua_engine::settings::Settings;
use moonlua_engine::song::Difficulty;
use moonlua_engine::stickers;

#[derive(Default)]
struct Store {
    next: u32,
    live: Vec<TexId>,
    seen: Vec<PathBuf>,
}

impl TextureStore for Store {
    fn load_image(&mut self, p: &Path, _: Filter) -> Result<Tex, GfxError> {
        self.next += 1;
        self.live.push(TexId(self.next));
        self.seen.push(p.to_path_buf());
        Ok(Tex { id: TexId(self.next), w: 320.0, h: 280.0 })
    }
    fn upload_rgba(&mut self, w: u32, h: u32, _: &[u8], _: Filter) -> Result<Tex, GfxError> {
        Err(GfxError::Size { w, h, reason: "não usado" })
    }
    fn release(&mut self, id: TexId) {
        self.live.retain(|l| *l != id);
    }
}

fn write(rel: &str, body: &str) {
    let p = Path::new(rel);
    std::fs::create_dir_all(p.parent().expect("pai")).expect("pasta");
    std::fs::write(p, body).expect("arquivo");
}

/// Um quadro: `true` = algum adesivo foi desenhado.
fn frame(gpu: &mut Store) -> bool {
    let mut out = RenderList::default();
    out.begin(LOGICAL_HD);
    stickers::on_frame(&mut out, gpu);
    std::thread::sleep(Duration::from_millis(15));
    !out.is_empty()
}

fn uncover(gpu: &mut Store) {
    assert!(frame(gpu), "a tela nova começa coberta");
    for _ in 0..400 {
        if !stickers::active() {
            break;
        }
        frame(gpu);
    }
    assert!(!stickers::active() && gpu.live.is_empty(), "{:?}", gpu.live);
}

#[test]
fn stickers_cover_the_way_into_a_song_and_out_of_it() {
    let root = std::env::temp_dir().join(format!("moonlua-adesivos-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("pasta");
    std::env::set_current_dir(&root).expect("cwd");
    // SAFETY: ainda não há outra thread neste processo de teste.
    unsafe { std::env::set_var("MOONLUA_CONFIG_DIR", root.join("config")) };
    let pack = |id: &str| {
        write(&format!("assets/data/stickerpacks/{id}.json"), &format!(r#"{{"name":"{id}","stickers":["transitionSwag/{id}/a","transitionSwag/{id}/b"]}}"#));
        write(&format!("assets/images/transitionSwag/{id}/a.png"), "x");
        write(&format!("assets/images/transitionSwag/{id}/b.png"), "x");
    };
    ["default", "do-tema", "da-raposa"].into_iter().for_each(pack);
    write("assets/data/songs/tema/tema-metadata.json", r#"{"songName":"Tema","playData":{"stickerPack":"do-tema","characters":{"player":"raposa"}}}"#);
    write("assets/data/players/raposa.json", r#"{"ownedChars":["raposa"],"stickerPack":"da-raposa"}"#);
    write("assets/songs/tema/tema.json", "{}");
    write("assets/songs/zz/zz.json", "{}");

    let mut ctx = MenuContext::new(MenuAudio::silent());
    let mut gpu = Store::default();
    let mut free = FreeplayState::new("assets/songs".into());
    let accept = MenuInput { accept: true, ..Default::default() };
    // Desligada: a música abre na hora.
    stickers::configure(stickers::OFF);
    assert!(matches!(free.update(&accept, 0.016, &mut ctx), Transition::StartSong { .. }));

    stickers::configure("");
    assert_eq!(free.update(&accept, 0.016, &mut ctx), Transition::Stay);
    let mut go = Transition::Stay;
    for _ in 0..400 {
        frame(&mut gpu);
        // O que se aperta com a tela sendo coberta não vale.
        go = free.update(&MenuInput { back: true, ..Default::default() }, 0.016, &mut ctx);
        if go != Transition::Stay {
            break;
        }
    }
    assert!(matches!(&go, Transition::StartSong { dir, .. } if dir.ends_with("tema")), "{go:?}");
    assert!(stickers::covering() && gpu.live.len() == 2 && gpu.seen.iter().all(|p| p.starts_with("./assets/images/transitionSwag/do-tema")), "{:?}", gpu.seen);
    uncover(&mut gpu);

    // Sair da música: parada e coberta antes do `Back`. Sem pacote próprio, vale o do personagem.
    let chart = r#"{"song":{"song":"Outra","bpm":120,"speed":1,"player1":"raposa","needsVoices":false,"notes":[{"mustHitSection":true,"sectionNotes":[[600,0,0]]}]}}"#;
    let mut chart = Chart::from_json_str(chart).expect("chart");
    chart.files.song = Some("outra".into());
    let (settings, skin) = (Settings::default(), NoteSkin2D::fallback());
    let scene = PlayScene::placeholder(&chart);
    let src = SongSource { chart, audio_dir: PathBuf::from("outra"), label: "teste".into() };
    let mut play = PlayState::from_parts(src, Some(Difficulty::Normal), &settings, scene, SongAudio::silent(60_000.0));
    let pc = PlayCtx { skin: &skin, settings: &settings, story: None, fps: 60, show_debug: false };
    let mut f = PlayFrame::default();
    let step = |play: &mut PlayState, f: &mut PlayFrame, k: KeyFrame| play.step(0.016, &k, &pc, f);
    step(&mut play, &mut f, KeyFrame::default());
    assert_eq!(step(&mut play, &mut f, KeyFrame { back: true, ..Default::default() }), PlayExit::Stay);
    assert!(f.paused);
    // "Sair" é a última linha do menu de pausa.
    let mut up = KeyFrame::default();
    up.lanes.pressed[2] = true;
    step(&mut play, &mut f, up);
    gpu.seen.clear();
    assert_eq!(step(&mut play, &mut f, KeyFrame { pause: true, ..Default::default() }), PlayExit::Stay);
    let at = f.song_ms;
    let mut quads = 0;
    let exit = (0..400).find_map(|_| {
        quads += usize::from(frame(&mut gpu));
        let e = step(&mut play, &mut f, KeyFrame { restart: true, ..Default::default() });
        assert!(!f.restarted && (f.song_ms - at).abs() < 40.0, "a música fica parada");
        (e != PlayExit::Stay).then_some(e)
    });
    assert_eq!(exit, Some(PlayExit::Back));
    assert!(quads > 20 && gpu.seen.iter().all(|p| p.starts_with("./assets/images/transitionSwag/da-raposa")), "{:?}", gpu.seen);
    drop(play);
    uncover(&mut gpu);

    let _ = std::env::set_current_dir("/");
    let _ = std::fs::remove_dir_all(&root);
}
