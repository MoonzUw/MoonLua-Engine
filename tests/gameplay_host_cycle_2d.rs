//! Ciclo do gameplay como o host wgpu roda (Lote 5): skin carregada 1× no store, cada música montada com
//! `PlayScene::load_with` + `PlayState::from_parts`, frames de `step` + `render` numa única `RenderList` até o
//! `Finished` (semana de duas músicas: a primeira passa direto, a segunda escurece e termina), e no fim
//! `release(store)` de cada cena e da skin. Sem GPU: o store conta as texturas e acusa liberação dupla ou
//! de id desconhecido. Nenhum marcador `Legacy` no caminho.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use moonlua_engine::audio::SongAudio;
use moonlua_engine::chart::Chart;
use moonlua_engine::gfx::{Filter, FontId, GfxError, RenderList, Tex, TexId, TextMetrics, TextureStore, LOGICAL_HD};
use moonlua_engine::noteskin::NoteSkin2D;
use moonlua_engine::play::{KeyFrame, PlayCtx, PlayExit, PlayFrame, PlayState, SongSource};
use moonlua_engine::results::Tallies;
use moonlua_engine::scene::PlayScene;
use moonlua_engine::settings::Settings;
use moonlua_engine::song::Difficulty;
use moonlua_engine::story::StoryRun;

/// Store de mentira: ids novos a cada carga, lista do que está vivo e tudo que foi devolvido errado.
#[derive(Default)]
struct CountingStore {
    next: u32,
    live: HashSet<u32>,
    loads: u32,
    bad_releases: u32,
}

impl CountingStore {
    fn issue(&mut self, w: u32, h: u32) -> Tex {
        self.next += 1;
        self.loads += 1;
        self.live.insert(self.next);
        Tex { id: TexId(self.next), w: w as f32, h: h as f32 }
    }
}

impl TextureStore for CountingStore {
    fn load_image(&mut self, path: &Path, _: Filter) -> Result<Tex, GfxError> {
        // Só "carrega" o que existe em disco (sem assets: tudo cai em fallback, como no host sem funkin.assets).
        if path.is_file() { Ok(self.issue(64, 64)) } else { Err(GfxError::Size { w: 0, h: 0, reason: "ausente" }) }
    }
    fn upload_rgba(&mut self, w: u32, h: u32, _: &[u8], _: Filter) -> Result<Tex, GfxError> {
        Ok(self.issue(w, h))
    }
    fn release(&mut self, id: TexId) {
        if !self.live.remove(&id.0) {
            self.bad_releases += 1;
        }
    }
}

struct Mono;
impl TextMetrics for Mono {
    fn measure(&self, _: FontId, size: f32, s: &str) -> f32 {
        s.chars().count() as f32 * size * 0.5
    }
}

/// 1200 BPM: contagem de 200 ms, 8 notas a cada 50 ms (o relógio de fallback é o tempo real).
fn quick_chart(name: &str) -> Chart {
    let notes: Vec<String> = (0..8).map(|i| format!("[{},{},0]", 50 + i * 50, i % 8)).collect();
    let json = format!(
        r#"{{"song":{{"song":"{name}","bpm":1200,"speed":1,"needsVoices":false,"notes":[
            {{"lengthInSteps":16,"mustHitSection":true,"sectionNotes":[{}]}}]}}}}"#,
        notes.join(",")
    );
    Chart::from_json_str(&json).expect("chart")
}

/// O que o `load_play` do host faz, com áudio silencioso no lugar do `load_audio`.
fn load_play(store: &mut CountingStore, settings: &Settings, name: &str) -> PlayState {
    let chart = quick_chart(name);
    let audio = SongAudio::silent(chart.end_ms() + 150.0);
    let scene = PlayScene::load_with(store, &chart);
    let src = SongSource { chart, audio_dir: PathBuf::from(name), label: name.into() };
    PlayState::from_parts(src, Some(Difficulty::Hard), settings, scene, audio)
}

/// Frames de `step` + `render` (como o `play_frame` do host) até a música terminar. Devolve quantos frames.
fn play_until_finished(state: &mut PlayState, skin: &NoteSkin2D, settings: &Settings, story: &StoryRun, list: &mut RenderList) -> u32 {
    let mut frame = PlayFrame::default();
    let mut show_debug = false;
    let (start, mut n) = (Instant::now(), 0u32);
    loop {
        assert!(start.elapsed() < Duration::from_secs(10), "a música não terminou");
        std::thread::sleep(Duration::from_millis(4));
        let mut pc = PlayCtx { skin, settings, story: Some(story), fps: 250, show_debug };
        // F1 no 5º frame: o painel entra na mesma lista.
        let keys = KeyFrame { toggle_debug: n == 5, ..Default::default() };
        let exit = state.step(0.004, &keys, &pc, &mut frame);
        assert_ne!(exit, PlayExit::Back);
        if frame.toggle_debug {
            show_debug = !show_debug;
            pc.show_debug = show_debug;
        }
        list.begin(LOGICAL_HD);
        list.clear(0x14141eff);
        state.render(list, &Mono, &frame, &pc);
        assert_eq!(list.legacy_count(), 0, "gameplay sem marcador Legacy no wgpu");
        assert!(!list.is_empty());
        n += 1;
        if exit == PlayExit::Finished {
            return n;
        }
    }
}

/// Pasta de jogo temporária com `assets/images/icons/icon-{bf,dad,face}.png` (bytes falsos: o store não
/// decodifica) e o processo dentro dela. Este binário de teste só tem este teste, então trocar a pasta de
/// trabalho não atrapalha mais ninguém (nem pega os assets reais de quem roda os testes).
fn enter_fake_game_dir() -> PathBuf {
    let base = std::env::temp_dir().join(format!("moonlua_host_cycle_{}", std::process::id()));
    let icons = base.join("assets/images/icons");
    std::fs::create_dir_all(&icons).expect("mkdir");
    for id in ["bf", "dad", "face"] {
        std::fs::write(icons.join(format!("icon-{id}.png")), b"png").expect("write");
    }
    std::env::set_current_dir(&base).expect("cd");
    base
}

#[test]
fn story_week_loads_plays_and_releases_every_texture() {
    let base = enter_fake_game_dir();
    let settings = Settings::default();
    let mut store = CountingStore::default();
    let skin = NoteSkin2D::load_with(&mut store);
    let skin_textures = store.live.len();

    let mut run = StoryRun::new("semana".into(), vec![PathBuf::from("um"), PathBuf::from("dois")], Difficulty::Hard).expect("semana");
    let mut list = RenderList::default();
    let mut tallies = Tallies::default();
    let mut fades = 0;
    for name in ["um", "dois"] {
        let mut state = load_play(&mut store, &settings, name);
        let frames = play_until_finished(&mut state, &skin, &settings, &run, &mut list);
        assert!(frames > 0);
        tallies = tallies.combine(&state.tallies());
        let stats = &state.gameplay.stats;
        let more = run.finish_song(stats.score, stats.misses);
        if state.ending.is_some() {
            fades += 1; // só a última música escurece antes do Results
        }
        assert_eq!(more, name == "um");
        state.release(&mut store);
        drop(state);
        assert_eq!(store.live.len(), skin_textures, "{name}: a cena devolveu tudo que pegou");
    }
    assert_eq!(fades, 1);
    let per_song = quick_chart("x").player_notes().count() as u32;
    assert_eq!(tallies.total_notes, 2 * per_song, "julgamentos das duas músicas somados");

    skin.release(&mut store);
    assert!(store.live.is_empty(), "sobrou textura: {:?}", store.live);
    assert_eq!(store.bad_releases, 0, "liberação dupla ou de id desconhecido");
    assert!(store.loads >= 4, "os ícones das duas músicas passaram pelo store ({} carga(s))", store.loads);
    let _ = std::fs::remove_dir_all(&base);
}
