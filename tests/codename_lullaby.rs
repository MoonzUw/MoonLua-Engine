//! O pacote Codename Lullaby de verdade, se estiver em `mods/`: todas as músicas carregam, tocam até o fim, reiniciam e devolvem a
//! memória, também numa placa pequena. Sem o pacote, nada a testar. Um teste só: a cwd e os mods são do processo.

use std::collections::BTreeMap;
use std::path::Path;

use moonlua_engine::gfx::stream::Ledger;
use moonlua_engine::gfx::{Filter, GfxError, RenderCmd, RenderList, Tex, TexId, TextureStore};
use moonlua_engine::audio::SongAudio;
use moonlua_engine::noteskin::NoteSkin2D;
use moonlua_engine::play::{load_song_pick, KeyFrame, PlayCtx, PlayFrame, PlayState, SongPick};
use moonlua_engine::screen_fx::{Cover, ScreenFx};
use moonlua_engine::script_keys::{Keys, Taps};
use moonlua_engine::settings::Settings;
use moonlua_engine::stage_setup::Change;
use moonlua_engine::rhythm::Conductor;
use moonlua_engine::scene::PlayScene;

const MOD: &str = "mods/codename-lullaby-v1-0";

/// Uma placa que só faz contas: bytes na memória, pico, teto e o que ela recusou.
#[derive(Default)]
struct Gpu {
    next: u32,
    /// Bytes de cada textura, e se eles estão na placa.
    live: BTreeMap<u32, (u64, bool)>,
    ledger: Ledger,
    refused: usize,
    streams: bool,
}

fn png_size(path: &Path) -> Option<(u32, u32)> {
    use std::io::Read;
    let mut h = [0; 24];
    std::fs::File::open(path).ok()?.read_exact(&mut h).ok()?;
    let side = |i: usize| u32::from_be_bytes([h[i], h[i + 1], h[i + 2], h[i + 3]]);
    h.starts_with(b"\x89PNG").then(|| (side(16), side(20)))
}

impl Gpu {
    fn new(limit_mb: Option<u64>, streams: bool) -> Self {
        Self { ledger: Ledger { limit: limit_mb.map(|m| m << 20), ..Default::default() }, streams, ..Default::default() }
    }

    fn put(&mut self, w: u32, h: u32, now: bool) -> Result<Tex, GfxError> {
        let bytes = u64::from(w) * u64::from(h) * 4;
        if now && !self.ledger.fits(bytes) {
            self.refused += 1;
            return Err(GfxError::Size { w, h, reason: "teto da placa" });
        }
        if now {
            self.ledger.add(bytes);
        }
        self.next += 1;
        self.live.insert(self.next, (bytes, now));
        Ok(Tex { id: TexId(self.next), w: w as f32, h: h as f32 })
    }
}

impl TextureStore for Gpu {
    fn load_image(&mut self, path: &Path, _: Filter) -> Result<Tex, GfxError> {
        let (w, h) = png_size(path).ok_or(GfxError::Size { w: 0, h: 0, reason: "não abre" })?;
        self.put(w, h, true)
    }
    fn upload_rgba(&mut self, w: u32, h: u32, _: &[u8], _: Filter) -> Result<Tex, GfxError> {
        self.put(w, h, true)
    }
    fn release(&mut self, id: TexId) {
        if let Some((bytes, true)) = self.live.remove(&id.0) {
            self.ledger.sub(bytes);
        }
    }
    fn reserve(&mut self, w: u32, h: u32, _: Filter) -> Option<Tex> {
        self.streams.then(|| self.put(w, h, false).ok()).flatten()
    }
    fn fill(&mut self, id: TexId, _: u32, _: &[u8]) -> bool {
        let Some(t) = self.live.get_mut(&id.0) else { return false };
        if !t.1 {
            if !self.ledger.fits(t.0) {
                self.refused += 1;
                return false;
            }
            t.1 = true;
            self.ledger.add(t.0);
        }
        true
    }
    fn evict(&mut self, id: TexId) {
        if let Some(t) = self.live.get_mut(&id.0).filter(|t| t.1) {
            t.1 = false;
            self.ledger.sub(t.0);
        }
    }
    fn ledger(&mut self) -> Option<&mut Ledger> {
        Some(&mut self.ledger)
    }
}

/// Uma música do começo ao fim, com reinício no meio, numa placa de `limit` MB. Devolve o pico, em MB, e quantas imagens não couberam.
fn play(dir: &Path, limit: Option<u64>, streams: bool) -> (u64, usize) {
    let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let chart = std::fs::read_dir(dir.join("charts")).expect("charts").flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "json")).min().expect("chart");
    let difficulty = chart.file_stem().map(|s| s.to_string_lossy().into_owned()).expect("nome");
    let src = load_song_pick(dir, Some(&difficulty), &SongPick::default());
    let mut gpu = Gpu::new(limit, streams);
    let mut scene = PlayScene::load_with(&mut gpu, &src.chart);
    let conductor = Conductor::new(&src.chart);
    let end = src.chart.end_ms();
    let loaded = gpu.next;
    let leads = [scene.boyfriend.name.clone(), scene.opponent.name.clone()];
    let run = |scene: &mut PlayScene, gpu: &mut Gpu, to: f64| {
        let mut ms = 0.0;
        while ms < to {
            ms += 40.0;
            scene.update(0.04, ms, &conductor, &src.chart, false, false);
            scene.stream(gpu, false);
            let mut out = RenderList::default();
            scene.render_world(&mut out);
            scene.stage.render_on_screen(&mut out, &scene.camera, true);
            for c in out.cmds() {
                if let RenderCmd::Quad { pos, tex, .. } = c {
                    assert!(pos.iter().flatten().all(|v| v.is_finite()), "{name} {ms}");
                    assert!(*tex == TexId::WHITE || gpu.live.contains_key(&tex.0), "{name} {ms}: textura que já saiu");
                }
            }
        }
        // Os scripts não levam a vida a um número estragado.
        assert!(scene.drain_life(1.0).is_finite());
    };
    run(&mut scene, &mut gpu, end);
    scene.reset();
    run(&mut scene, &mut gpu, 500.0);
    assert_eq!(gpu.next, loaded, "{name}: o reinício não cria texturas");
    assert_eq!([scene.boyfriend.name.clone(), scene.opponent.name.clone()], leads, "{name}: o elenco volta");
    if let Some(l) = limit {
        assert!(gpu.ledger.peak <= l << 20, "{name}: passou do teto");
    }
    scene.release(&mut gpu);
    assert_eq!((gpu.live.len(), gpu.ledger.used), (0, 0), "{name}: ficou memória na placa");
    (gpu.ledger.peak >> 20, gpu.refused)
}

#[test]
fn every_song_plays_restarts_and_gives_the_memory_back() {
    if !Path::new(MOD).is_dir() {
        eprintln!("sem o pacote em {MOD}: nada a testar");
        return;
    }
    let mut songs: Vec<_> = std::fs::read_dir(format!("{MOD}/songs")).expect("songs").flatten().map(|e| e.path()).filter(|p| p.join("charts").is_dir()).collect();
    songs.sort();
    assert!(songs.len() >= 15);
    let mut refused = 0;
    for dir in &songs {
        let (peak, none) = play(dir, None, true);
        assert_eq!(none, 0);
        // Uma placa menor que a música: o que não cabe fica transparente, e nada mais muda.
        let (small, lost) = play(dir, Some(450), true);
        assert!(lost == 0 || peak > 450, "{}: pico {peak} MB", dir.display());
        eprintln!("{}: pico {peak} MB; com teto de 450 MB, {small} MB e {lost} imagem(ns) recusada(s)", dir.file_name().unwrap_or_default().to_string_lossy());
        refused += lost;
    }
    assert!(refused > 0, "alguma música tem de passar do teto");

    // Com quem se joga a Pasta Night, e o que cada música tem de próprio.
    let songs = Path::new(MOD).join("songs");
    let rules = moonlua_engine::gimmicks::GimmickFile::of_mod(Path::new(MOD));
    assert_eq!(moonlua_engine::song::available_difficulties(&songs.join("pasta-night")), ["hard", "hypno-hard", "mx-hard"]);
    let open = |song: &str, difficulty: &str| {
        let chart = load_song_pick(&songs.join(song), Some(difficulty), &SongPick::default()).chart;
        let stage = chart.stage.clone().unwrap_or_default();
        let (out, _) = moonlua_engine::script_entry::codename_scene(&chart, &stage, true, &rules).expect("acompanhada");
        assert!(!out.warnings.iter().any(|w| w.contains("pesados demais") || w.contains("os quadros param")), "{song} pára no meio: {:?}", out.warnings);
        (chart, out)
    };
    for (difficulty, player) in [("hard", "lordx"), ("mx-hard", "mx"), ("hypno-hard", "pasta-hypno")] {
        assert_eq!(open("pasta-night", difficulty).0.player1.as_deref(), Some(player));
    }
    let brimstone = open("brimstone", "hard").1;
    assert_eq!(brimstone.setup.props.iter().filter(|p| p.bar.is_some()).count(), 2, "a barra do jogador e a do oponente");
    assert!(brimstone.live && brimstone.over.is_some() && brimstone.pause.is_some());
    assert!(open("insomnia", "hard").1.live, "a precisão mínima");
    assert!(open("mauve-macabre", "hard").1.handled.contains("Time Signature Change"));

    keys_reach_shinte(&songs);
    shinte_starts_over(&songs);
    shaders_of_one_sprite_and_of_the_hud(&open);
}

/// TAB troca o lado de verdade: o script pergunta a tecla, e a engine só obedece.
fn keys_reach_shinte(songs: &Path) {
    let src = load_song_pick(&songs.join("shinte"), Some("hard"), &SongPick::default());
    let mut gpu = Gpu::new(None, true);
    let scene = PlayScene::load_with(&mut gpu, &src.chart);
    let mut settings = Settings::default();
    let skin = NoteSkin2D::fallback();
    let audio = SongAudio::silent(src.chart.end_ms() + 2000.0);
    let mut st = PlayState::from_parts(src, None, &settings, scene, audio);
    let (mut frame, mut ms) = (PlayFrame::default(), 0.0);
    // Anda até `until` com `hit` apertada no primeiro quadro.
    let mut to = |st: &mut PlayState, until: f64, hit: Keys| {
        let mut hit = Some(hit);
        while ms < until {
            ms += 16.0;
            settings.offset_ms = (st.audio.position_ms() - ms) as _;
            let keys = KeyFrame { script: Taps { hit: hit.take().unwrap_or_default(), ..Taps::NONE }, ..Default::default() };
            let pc = PlayCtx { skin: &skin, settings: &settings, story: None, fps: 60, show_debug: false };
            st.step(0.016, &keys, &pc, &mut frame);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    };
    to(&mut st, 400.0, Keys::NONE);
    let before = st.scene.hands;
    // Uma tecla que o script não pergunta não muda nada.
    to(&mut st, 700.0, Keys::named("Q"));
    assert_eq!(st.scene.hands, before);
    to(&mut st, 1000.0, Keys::named("TAB"));
    assert_eq!(st.scene.hands, [!before[0], !before[1]], "TAB troca quem joga");
    let life = st.gameplay.stats.health;
    to(&mut st, 1300.0, Keys::named("TAB"));
    assert_eq!(st.scene.hands, before, "e destroca");
    assert!(st.gameplay.stats.health >= life && !st.gameplay.stats.is_dead());
    st.restart(&Settings::default());
    assert_eq!(st.scene.hands, [true, false], "o reinício devolve o lado");
    st.release(&mut gpu);
    assert_eq!(gpu.live.len(), 0);
}

/// No compasso 115 o script leva o relógio a zero: a música volta, com os pontos de antes, e não acaba.
fn shinte_starts_over(songs: &Path) {
    let src = load_song_pick(&songs.join("shinte"), Some("hard"), &SongPick::default());
    let mut gpu = Gpu::new(None, true);
    let scene = PlayScene::load_with(&mut gpu, &src.chart);
    assert!(scene.never_ends);
    let mut settings = Settings::default();
    let skin = NoteSkin2D::fallback();
    let audio = SongAudio::silent(154_096.0);
    let mut st = PlayState::from_parts(src, None, &settings, scene, audio);
    let (mut frame, mut ms) = (PlayFrame::default(), 0.0);
    let mut turns = Vec::new();
    while turns.len() < 2 {
        ms += 32.0;
        settings.offset_ms = (st.audio.position_ms() - ms) as _;
        // A vida não importa aqui: ninguém está tocando.
        st.gameplay.stats.health = 1.0;
        let pc = PlayCtx { skin: &skin, settings: &settings, story: None, fps: 60, show_debug: false };
        let before = st.loops;
        st.step(0.032, &KeyFrame::default(), &pc, &mut frame);
        assert!(st.ending.is_none() && ms < 154_500.0, "a música não pode acabar: {ms} ms");
        if st.loops != before {
            turns.push(ms);
            ms = 0.0;
        }
        std::thread::sleep(std::time::Duration::from_micros(700));
    }
    eprintln!("shinte: voltou em {turns:?} ms");
    assert!(turns.iter().all(|t| (153_333.0..154_100.0).contains(t)), "{turns:?}");
    st.release(&mut gpu);
    assert_eq!(gpu.live.len(), 0);
}

fn shaders_of_one_sprite_and_of_the_hud(open: &dyn Fn(&str, &str) -> (moonlua_engine::chart::Chart, moonlua_engine::stage_setup::codename::Output)) {
    // Os efeitos que cada prop recebe ao longo da música.
    let of_props = |out: &moonlua_engine::stage_setup::codename::Output| {
        let mut all: Vec<ScreenFx> = out.setup.cues.iter().filter_map(|c| if let Change::PropFx(_, fx) = &c.change { Some(fx.fx) } else { None }).collect();
        all.dedup();
        all
    };
    let covers = |out: &moonlua_engine::stage_setup::codename::Output, cover: Cover| {
        let mut all: Vec<ScreenFx> = out.setup.cues.iter().filter_map(|c| if let Change::Screen(to, fx, k) = c.change { (to == cover && k > 0.0).then_some(fx) } else { None }).collect();
        all.sort_by_key(|f| *f as usize);
        all.dedup();
        all
    };
    let amusia = open("amusia", "hard").1;
    assert!(of_props(&amusia).contains(&ScreenFx::Blocks), "{:?}", of_props(&amusia));
    assert!(covers(&amusia, Cover::All).contains(&ScreenFx::Split), "a mesma aberração na câmera do jogo e na do HUD é uma passada só");
    assert_eq!(covers(&amusia, Cover::World), [ScreenFx::Wave], "a ondulação só no jogo");
    let brimstone = open("brimstone", "hard").1;
    assert!(of_props(&brimstone).contains(&ScreenFx::Wave), "{:?}", of_props(&brimstone));
    assert!(brimstone.note_fx.iter().any(|(kind, fx)| kind == "missingno-bf" && fx.fx == ScreenFx::Blocks), "{:?}", brimstone.note_fx);
    assert!(covers(&brimstone, Cover::All).contains(&ScreenFx::Green), "o Game Boy cobre o HUD");
    let isotope = open("isotope", "hard").1;
    assert!(of_props(&isotope).contains(&ScreenFx::Gray), "{:?}", of_props(&isotope));
    assert!(isotope.live, "a cidade segue o volume");
    let pasta = open("pasta-night", "hard").1;
    assert!(covers(&pasta, Cover::World).contains(&ScreenFx::Lines), "o que espera a escolha de personagem fechar também entra");
    let toll = open("death-toll", "hard").1;
    assert!([ScreenFx::Split, ScreenFx::Blur].iter().all(|f| covers(&toll, Cover::All).contains(f)), "{:?}", covers(&toll, Cover::All));
    for (song, out) in [("amusia", &amusia), ("brimstone", &brimstone), ("isotope", &isotope), ("death-toll", &toll)] {
        eprintln!("{song}: props {:?}; mundo {:?}; tela {:?}; avisos {:#?}", of_props(out), covers(out, Cover::World), covers(out, Cover::All), out.warnings);
    }
}
