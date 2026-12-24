//! Ponto de entrada: abre a janela e roda a máquina de estados
//! `Title` -> `MainMenu` -> `StoryMenu` | `Freeplay` | `Online` | `Mods` | `Options` -> `Gameplay`
//! -> `Results` (Esc/Backspace volta). No Story Mode as músicas da semana
//! tocam em sequência, a soma vira o recorde da semana e a tela de
//! resultados aparece no fim da semana.
//!
//! Uso:
//!   cargo run --release                                    (menu completo)
//!   cargo run --release -- assets/songs/bopeebo            (direto no gameplay)
//!   cargo run --release -- assets/songs/bopeebo hard       (dificuldade)
//!   cargo run --release -- caminho/para/chart.json         (chart direto)
//!
//! Sem chart encontrado, o gameplay roda um chart de demonstração com
//! relógio de fallback, para testar o scroll logo de cara.

use moonlua_engine::assets;
use moonlua_engine::gfx::TexTracker;
use moonlua_engine::mods_menu::ModsState;
use moonlua_engine::noteskin::NoteSkin2D;
use moonlua_engine::online_menu::OnlineState;
use moonlua_engine::options::OptionsState;
use moonlua_engine::play::{load_song_from, load_song_pick, player_id, KeyFrame, PlayCtx, PlayExit, PlayFrame, PlayState, SongPick, CLEAR_COLOR};
use moonlua_engine::settings::{SaveData, Settings};
use moonlua_engine::song::Difficulty;
use moonlua_engine::story::{StoryMenuState, StoryRun};
use moonlua_engine::menu::{draw_transition, FreeplayState, LoadCaps, MainMenuState, MenuContext, MenuInput, TitleState, Transition};
use moonlua_engine::online::Online;
use moonlua_engine::online::protocol::Progress;
use moonlua_engine::render;
use moonlua_engine::rival_hud;
use moonlua_engine::results::{ResultsParams, ResultsState, Tallies, RESULTS_OUT_ENV};
use moonlua_engine::select_adapter::{Resume, SelectScreen, SelectStep};
use moonlua_engine::window_mode::{WindowMode, WINDOWED};
use macroquad::prelude::*;
use std::path::Path;
use std::time::Instant;

fn window_conf(fullscreen: bool) -> Conf {
    Conf {
        window_title: "MoonLua Engine".to_owned(),
        window_width: WINDOWED.0 as i32,
        window_height: WINDOWED.1 as i32,
        high_dpi: false,
        fullscreen,
        ..Default::default()
    }
}

enum Screen {
    Title,
    MainMenu,
    StoryMenu,
    /// Freeplay antigo (só com `MOONLUA_LEGACY_FREEPLAY=1`).
    Freeplay,
    /// Character Select + Freeplay do V-Slice (`moonz_select`).
    Select,
    Online,
    Mods,
    Options,
    Gameplay,
    Results,
}

/// Telas de menu + skin das notas: tudo que fica carregado o jogo todo e depende dos mods ativos.
struct Menus {
    noteskin: NoteSkin2D,
    title: TitleState,
    main_menu: MainMenuState,
    freeplay: FreeplayState,
    story: StoryMenuState,
    online: OnlineState,
    mods: ModsState,
    options: OptionsState,
}

impl Menus {
    /// Carrega tudo (e os gráficos do `ctx`) no painter macroquad, devolvendo antes o que `tex` tiver anotado.
    /// Precisa da janela.
    fn load(tex: &mut TexTracker, ctx: &mut MenuContext) -> Option<Self> {
        moonlua_engine::gfx::mq::with_global(|p| {
            tex.release_all(p);
            tex.track(p, |s| {
                ctx.load_graphics(s);
                Self {
                    // Sprites das setas carregados uma vez e reaproveitados em todas as músicas.
                    noteskin: NoteSkin2D::load_with(s),
                    title: TitleState::load_with(s, LoadCaps::MQ),
                    main_menu: MainMenuState::load_with(s),
                    freeplay: FreeplayState::load_with(s, assets::songs_dir()),
                    story: StoryMenuState::load_with(s, assets::songs_dir()),
                    online: OnlineState::load_with(s),
                    mods: ModsState::load_with(s),
                    options: OptionsState::load_with(s),
                }
            })
        })
    }

    /// Outro conjunto de mods: recarrega tudo, mantendo onde o jogador estava em cada tela.
    fn reload(&mut self, tex: &mut TexTracker, ctx: &mut MenuContext) {
        ctx.reload_audio();
        let Some(mut new) = Self::load(tex, ctx) else { return };
        new.title.intro_done = self.title.intro_done;
        new.main_menu.selected = self.main_menu.selected;
        new.mods.selected = self.mods.selected;
        new.options.selected = self.options.selected;
        *self = new;
    }
}

/// Limiar padrão do log de picos (ms).
const SPIKE_MS: f32 = 40.0;
/// Liga o log `[frame]`: `1` usa [`SPIKE_MS`]; um número > 1 vira o limiar em ms.
const FRAME_LOG_ENV: &str = "MOONLUA_FRAME_LOG";

/// Lê [`FRAME_LOG_ENV`]: `None` = log desligado, `Some(limiar)` = ligado.
fn frame_log_threshold() -> Option<f32> {
    let v = std::env::var(FRAME_LOG_ENV).ok()?;
    let v = v.trim();
    match v {
        "" | "0" | "false" | "off" => None,
        "1" | "true" | "on" => Some(SPIKE_MS),
        _ => match v.parse::<f32>() {
            Ok(ms) if ms.is_finite() && ms > 1.0 => Some(ms),
            _ => Some(SPIKE_MS),
        },
    }
}
/// Tamanho do anel de amostras de frame.
const FRAME_RING: usize = 600;

/// Tempos de um frame, em ms. `upd` inclui `aud`.
#[derive(Debug, Clone, Copy, Default)]
struct FrameSample {
    total: f32,
    upd: f32,
    rend: f32,
    aud: f32,
    present: f32,
    /// Tempo da música; `None` fora do gameplay (frame não entra no log).
    song_ms: Option<f64>,
}

/// Medição de frame time do laço principal: anel de 600 frames e
/// `eprintln!` só com [`FRAME_LOG_ENV`] ligado, nos frames do gameplay acima do limiar.
struct FrameProbe {
    ring: Vec<FrameSample>,
    next: usize,
    start: Instant,
    prev_start: Option<Instant>,
    cur: FrameSample,
    spikes: u32,
    /// Amostras válidas no anel (satura em [`FRAME_RING`]).
    len: usize,
    /// Frames de gameplay gravados desde o último `reset_song()`.
    song_frames: usize,
    /// Maior `total` de gameplay desde o último `reset_song()` (sobrevive ao wrap do anel).
    song_worst: f32,
    /// `None` = log desligado (release normal).
    spike_ms: Option<f32>,
}

fn ms_since(t: Instant) -> f32 {
    t.elapsed().as_secs_f32() * 1000.0
}

impl FrameProbe {
    fn new() -> Self {
        Self {
            ring: vec![FrameSample::default(); FRAME_RING],
            next: 0,
            start: Instant::now(),
            prev_start: None,
            cur: FrameSample::default(),
            spikes: 0,
            len: 0,
            song_frames: 0,
            song_worst: 0.0,
            spike_ms: frame_log_threshold(),
        }
    }

    /// Início do frame: fecha o anterior (total = início a início).
    fn begin(&mut self) {
        let now = Instant::now();
        if let Some(prev) = self.prev_start {
            self.cur.total = now.duration_since(prev).as_secs_f32() * 1000.0;
            if let Some(slot) = self.ring.get_mut(self.next) {
                *slot = self.cur;
            }
            self.next = (self.next + 1) % FRAME_RING;
            self.len = (self.len + 1).min(FRAME_RING);
            if self.cur.song_ms.is_some() {
                self.song_frames = self.song_frames.saturating_add(1);
                self.song_worst = self.song_worst.max(self.cur.total);
            }
            if let (Some(t), Some(lim)) = (self.cur.song_ms, self.spike_ms)
                && self.cur.total > lim
            {
                self.spikes += 1;
                let c = &self.cur;
                eprintln!(
                    "[frame] t={t:.0} ms | total {:.1} | upd {:.1} | rend {:.1} | aud {:.1} | present {:.1}",
                    c.total, c.upd, c.rend, c.aud, c.present
                );
            }
        }
        self.prev_start = Some(now);
        self.start = now;
        self.cur = FrameSample::default();
    }

    /// Tempo de áudio medido pelo `PlayState::step` (`PlayFrame::audio_ms`).
    fn add_audio(&mut self, ms: f32) {
        self.cur.aud += ms;
    }

    /// Fim da lógica do gameplay (começa o desenho).
    fn end_update(&mut self, song_ms: f64) {
        self.cur.upd = ms_since(self.start);
        self.cur.song_ms = Some(song_ms);
    }

    /// Antes de `next_frame().await`.
    fn end_render(&mut self) {
        self.cur.rend = (ms_since(self.start) - self.cur.upd).max(0.0);
    }

    fn set_present(&mut self, ms: f32) {
        self.cur.present = ms;
    }

    /// Resumo da música e zera a contagem (música nova, reinício ou saída).
    fn end_song(&mut self, why: &str) {
        if let Some(lim) = self.spike_ms {
            let worst = self.song_worst.max(self.ring_song_worst());
            eprintln!(
                "[frame] {why}: {} picos > {lim} ms (pior da música: {worst:.1} ms)",
                self.spikes
            );
        }
        self.reset_song();
    }

    /// Pior `total` de gameplay entre as amostras válidas do anel desta música
    /// (as mais recentes, voltando a partir de `next` com wrap).
    fn ring_song_worst(&self) -> f32 {
        let n = self.len.min(self.song_frames).min(FRAME_RING);
        (1..=n)
            .filter_map(|k| self.ring.get((self.next + FRAME_RING - k) % FRAME_RING))
            .filter(|s| s.song_ms.is_some())
            .map(|s| s.total)
            .fold(0.0, f32::max)
    }

    /// Música nova: zera a contagem; o frame do carregamento não entra no log.
    fn reset_song(&mut self) {
        self.spikes = 0;
        self.song_frames = 0;
        self.song_worst = 0.0;
        self.cur.song_ms = None;
    }
}

/// Um frame do gameplay no macroquad: teclado -> [`PlayState::step`] -> mundo + HUD num único
/// (com o placar do rival por cima, numa partida Online) `gfx::mq::draw_now` (o mesmo `RenderList` que o host wgpu pode desenhar). A saída
/// ([`PlayExit::Finished`]) é aplicada pelo laço depois do quadro desenhado; com [`PlayExit::Back`] nada é desenhado.
fn gameplay_frame(
    state: &mut PlayState,
    skin: &NoteSkin2D,
    settings: &Settings,
    story: Option<&StoryRun>,
    show_debug: &mut bool,
    probe: &mut FrameProbe,
    frame: &mut PlayFrame,
    online: &mut Online,
) -> PlayExit {
    let input = KeyFrame::from_macroquad();
    let mut pc = PlayCtx { skin, settings, story, fps: get_fps(), show_debug: *show_debug };
    let exit = state.step(get_frame_time(), &input, &pc, frame);
    if exit == PlayExit::Back {
        return exit;
    }
    if frame.restarted {
        probe.end_song("reinício");
    }
    if frame.toggle_debug {
        *show_debug = !*show_debug;
        pc.show_debug = *show_debug;
    }
    probe.add_audio(frame.audio_ms);
    if online.in_match() {
        let me = Progress { done: exit == PlayExit::Finished, ..Progress::of(state, frame.song_ms) };
        online.play_tick(get_frame_time(), me, state.audio.length_ms());
    }

    // --- desenho ---
    probe.end_update(frame.song_ms);
    clear_background(CLEAR_COLOR);
    let frame = &*frame;
    moonlua_engine::gfx::mq::draw_now(
        |out, m| {
            state.render(out, m, frame, &pc);
            if let Some(g) = online.game() {
                rival_hud::render(out, m, g, state, frame);
            }
        },
        |_, _| {},
    );
    exit
}

/// Duração da transição em degradê entre telas (estilo FNF).
const FADE_TIME: f32 = 0.45;

/// Ponto de entrada. **Padrão: jogo completo em macroquad** (Title, menu principal, opções, gameplay e
/// resultados), com ou sem `--features wgpu-backend`. O Select em winit + wgpu (`wgpu_host`) só abre quando é
/// pedido de forma explícita (`--select` ou `MOONLUA_SELECT=1`, ver `moonlua_engine::startup`), antes de qualquer
/// janela do macroquad existir; a música escolhida roda neste mesmo executável como jogo macroquad.
/// `MOONLUA_BACKEND=macroquad` sempre vence e mantém o jogo completo.
fn main() {
    moonlua_engine::newgrounds::init();
    let decision = moonlua_engine::startup::decide_from_env();
    if let Some(why) = decision.ignored {
        eprintln!("[moonlua] Select em wgpu ignorado ({why}); abrindo o jogo completo.");
    }
    #[cfg(feature = "wgpu-backend")]
    if let Some(code) = moonlua_engine::wgpu_host::dispatch() {
        moonlua_engine::newgrounds::shutdown();
        std::process::exit(code);
    }
    #[cfg(not(feature = "wgpu-backend"))]
    if decision.start == moonlua_engine::startup::Start::Select {
        eprintln!("[moonlua] Select em wgpu indisponível neste build (compile com --features wgpu-backend); abrindo o jogo completo.");
    }
    let fullscreen = Settings::load().fullscreen;
    macroquad::Window::from_config(window_conf(fullscreen), game(WindowMode::new(fullscreen)));
    moonlua_engine::newgrounds::shutdown();
}

async fn game(mut window: WindowMode) {
    // Caminhos da linha de comando ficam absolutos antes de trocar de pasta.
    // `--select` só vale para o host wgpu; aqui nunca é uma pasta de música.
    let args: Vec<String> = moonlua_engine::startup::game_args(std::env::args().skip(1))
        .into_iter()
        .map(|a| match Path::new(&a).exists().then(|| std::path::absolute(&a).ok()).flatten() {
            Some(abs) => abs.to_string_lossy().into_owned(),
            None => a,
        })
        .collect();
    assets::init_base_dir();

    let mut settings = Settings::load();
    let mut save = SaveData::load();
    let mut ctx = MenuContext::load_audio();
    let mut menu_textures = TexTracker::default();
    let Some(mut menus) = Menus::load(&mut menu_textures, &mut ctx) else {
        eprintln!("[main] painter macroquad indisponível; encerrando");
        return;
    };
    // Letras do HUD geradas já no primeiro frame (sem upload da fonte no gameplay).
    render::warm_hud_glyphs();
    // Character Select + Freeplay do V-Slice: carregado ao entrar, descarregado ao sair.
    let legacy_freeplay = std::env::var_os("MOONLUA_LEGACY_FREEPLAY").is_some_and(|v| !v.is_empty() && v != "0");
    // Iniciado pelo host wgpu (`MOONLUA_WGPU_HOST=1`): depois dos resultados (ou de Esc) encerra, e o Select
    // wgpu retoma, em vez de abrir o Freeplay do macroquad.
    let host_child = std::env::var_os("MOONLUA_WGPU_HOST").is_some_and(|v| !v.is_empty() && v != "0");
    let mut select: Option<SelectScreen> = None;
    // Personagem/skin da última partida iniciada pelo Select: ao voltar do gameplay, cai no Freeplay dele.
    let mut select_resume: Option<Resume> = None;
    let mut play: Option<PlayState> = None;
    // Semana do Story Mode em andamento.
    let mut story: Option<StoryRun> = None;
    // Soma dos julgamentos da semana (resultados no fim dela).
    let mut week_tallies = Tallies::default();
    let mut results: Option<ResultsState> = None;
    // Debug desligado por padrão (F1 liga): ele cobria o placar.
    let mut show_debug = false;
    let mut fade = FADE_TIME;
    let mut probe = FrameProbe::new();
    // Saída do `PlayState::step`, reaproveitada entre frames.
    let mut play_frame = PlayFrame::default();

    // Host wgpu (`MOONLUA_STORY_WEEK`): joga direto uma semana do Story e encerra depois dos resultados dela.
    let story_start = std::env::var(moonlua_engine::story::STORY_WEEK_ENV).ok().filter(|w| !w.trim().is_empty()).and_then(|w| {
        let d = std::env::var(moonlua_engine::story::STORY_DIFFICULTY_ENV)
            .ok()
            .and_then(|d| Difficulty::parse(&d))
            .unwrap_or(Difficulty::Normal);
        let run = moonlua_engine::story::story_run_for(&menus.story.weeks, w.trim(), d);
        if run.is_none() {
            eprintln!("[story] semana `{w}` sem músicas em disco (ou inexistente); abrindo o jogo normal");
        }
        run
    });

    // Com argumentos: direto no gameplay (como antes); Esc volta ao Freeplay.
    let mut screen = match (args.first(), story_start) {
        (None, Some(run)) => {
            let first = run.current_song().map(Path::to_path_buf).unwrap_or_default();
            let d = run.difficulty;
            probe.reset_song();
            play = Some(PlayState::new(load_song_from(&first, Some(d.as_str())), Some(d), &settings));
            story = Some(run);
            Screen::Gameplay
        }
        (Some(arg), _) => {
            let difficulty = args.get(1).and_then(|d| Difficulty::parse(d));
            probe.reset_song();
            // Filho do host wgpu: a variação e o personagem escolhidos lá vêm no ambiente.
            let pick = if host_child { SongPick::from_env() } else { SongPick::default() };
            let src = load_song_pick(Path::new(arg), args.get(1).map(String::as_str), &pick);
            play = Some(PlayState::new(src, difficulty, &settings).with_pick(&pick));
            Screen::Gameplay
        }
        (None, None) => {
            menus.title.on_enter(&mut ctx);
            Screen::Title
        }
    };

    loop {
        probe.begin();
        if is_key_pressed(KeyCode::F11) {
            settings.fullscreen = !settings.fullscreen;
            settings.save();
        }
        window.sync(settings.fullscreen);
        let dt = get_frame_time().min(0.1);
        ctx.flashing_lights = settings.flashing_lights;
        ctx.online.configure(&settings.online);
        ctx.audio.set_master_volume(settings.volume_linear());

        if let Screen::Gameplay = screen {
            let exit = match play.as_mut() {
                Some(state) => {
                    gameplay_frame(state, &menus.noteskin, &settings, story.as_ref(), &mut show_debug, &mut probe, &mut play_frame, &mut ctx.online)
                }
                None => PlayExit::Back,
            };
            match exit {
                PlayExit::Stay => {}
                PlayExit::Finished => {
                    probe.end_song("fim da música");
                    let new_record = play.as_mut().is_some_and(|state| state.save_score(&mut save));
                    let mut params: Option<ResultsParams> = None;
                    if let (Some(run), Some(state)) = (story.as_mut(), play.as_ref()) {
                        let stats = &state.gameplay.stats;
                        week_tallies = week_tallies.combine(&state.tallies());
                        if run.finish_song(stats.score, stats.misses) {
                            let next = run.current_song().map(Path::to_path_buf).unwrap_or_default();
                            let d = run.difficulty;
                            drop(play.take()); // libera o áudio antes de carregar a próxima
                            probe.reset_song();
                            play = Some(PlayState::new(load_song_from(&next, Some(d.as_str())), Some(d), &settings));
                            fade = FADE_TIME;
                        } else {
                            let new_week_record = save.submit_week(&run.week_id, run.difficulty, run.score);
                            if new_week_record {
                                save.save();
                            }
                            let title = menus.story
                                .weeks
                                .iter()
                                .find(|w| w.week.id == run.week_id)
                                .map(|w| w.week.name.clone())
                                .unwrap_or_else(|| run.week_id.clone());
                            params = Some(ResultsParams {
                                story_mode: true,
                                title,
                                difficulty_id: run.difficulty.as_str().into(),
                                character_id: player_id(&state.chart),
                                score: run.score,
                                tallies: week_tallies,
                                new_highscore: new_week_record,
                            });
                            story = None;
                        }
                    } else if let Some(state) = play.as_ref() {
                        params = Some(state.results_params(new_record));
                    }
                    if let Some(p) = params {
                        play = None; // derruba o áudio da música
                        // Host wgpu: o Results roda lá, no contrato. Grava os parâmetros e encerra; se não der,
                        // abre o Results aqui mesmo (comportamento antigo).
                        if let Some(out) = std::env::var_os(RESULTS_OUT_ENV).filter(|v| host_child && !v.is_empty()) {
                            match p.write_json(Path::new(&out)) {
                                Ok(()) => break,
                                Err(e) => eprintln!("[results] não consegui passar o Results ao host ({e}); abrindo aqui"),
                            }
                        }
                        results = Some(ResultsState::new(p));
                        screen = Screen::Results;
                        fade = 0.0;
                    }
                }
                PlayExit::Back => {
                    probe.end_song("saída da música");
                    play = None; // derruba o áudio da música
                    if host_child {
                        break;
                    }
                    if ctx.online.in_match() {
                        menus.online.on_enter(&mut ctx);
                        screen = Screen::Online;
                    } else if story.take().is_some() {
                        menus.story.on_enter(&mut ctx);
                        screen = Screen::StoryMenu;
                    } else if !legacy_freeplay {
                        ctx.audio.start_music();
                        select = Some(SelectScreen::open(&save, settings.volume_linear(), select_resume.take()));
                        screen = Screen::Select;
                    } else {
                        menus.freeplay.on_enter(&mut ctx);
                        screen = Screen::Freeplay;
                    }
                    fade = FADE_TIME;
                }
            }
        } else {
            let input = MenuInput::from_keyboard();
            let beat = ctx.tick(dt);
            set_camera(&render::virtual_camera(1.0));
            let transition = match screen {
                Screen::Title => {
                    let t = menus.title.update(&input, dt, &mut ctx, beat);
                    menus.title.draw(&ctx);
                    t
                }
                Screen::MainMenu => {
                    let t = menus.main_menu.update(&input, dt, &mut ctx);
                    menus.main_menu.draw(&ctx);
                    t
                }
                Screen::StoryMenu => {
                    let t = menus.story.update(&input, dt, &mut ctx, beat, &save);
                    menus.story.draw(&ctx);
                    t
                }
                Screen::Freeplay => {
                    let t = menus.freeplay.update(&input, dt, &mut ctx);
                    menus.freeplay.draw(&ctx);
                    t
                }
                Screen::Select => match select.as_mut() {
                    Some(sel) => match sel.step(dt, &mut ctx, settings.volume_linear()) {
                        SelectStep::Stay => Transition::Stay,
                        SelectStep::Exit => Transition::MainMenu,
                        SelectStep::Play { dir, difficulty, pick } => Transition::StartSong { dir, difficulty, pick },
                    },
                    None => Transition::MainMenu,
                },
                Screen::Online => {
                    let t = menus.online.update(&input, dt, &mut ctx, &mut settings, &save);
                    if menus.online.take_changed() {
                        settings.save();
                    }
                    moonlua_engine::gfx::mq::with_global(|p| menus.online.sync_avatars(p, matches!(t, Transition::Stay)));
                    menus.online.draw(&ctx);
                    t
                }
                Screen::Mods => {
                    let t = menus.mods.update(&input, dt, &mut ctx);
                    moonlua_engine::gfx::mq::with_global(|p| menus.mods.sync_thumbs(p, true));
                    menus.mods.draw(&ctx);
                    t
                }
                Screen::Options => {
                    let t = menus.options.update(&input, dt, &mut ctx, &mut settings);
                    menus.options.draw(&ctx);
                    if !matches!(t, Transition::Stay) && menus.options.changed {
                        settings.save();
                    }
                    t
                }
                Screen::Results => match results.as_mut() {
                    Some(r) => {
                        ctx.online.wait_tick(dt);
                        let t = r.update(&input, dt, &mut ctx);
                        r.draw();
                        match ctx.online.game() {
                            Some(g) => {
                                set_camera(&render::virtual_camera(1.0));
                                moonlua_engine::gfx::mq::draw_now(|out, m| rival_hud::render_result(out, m, g), |_, _| {});
                                // A partida Online volta para a sala dela.
                                if matches!(t, Transition::Stay) { t } else { Transition::Online }
                            }
                            None => t,
                        }
                    }
                    None => Transition::Freeplay,
                },
                // Gameplay é tratado acima; se cair aqui, volta ao menu sem derrubar o jogo.
                Screen::Gameplay => {
                    eprintln!("[main] estado de gameplay inesperado no despacho de menus");
                    Transition::MainMenu
                }
            };

            let changed = !matches!(transition, Transition::Stay);
            if changed && matches!(screen, Screen::Results) {
                results = None;
            }
            if changed && matches!(screen, Screen::Select) {
                if let Some(sel) = select.take() {
                    // Só uma partida iniciada pelo Select retoma o Freeplay depois.
                    select_resume = matches!(transition, Transition::StartSong { .. }).then(|| sel.last_choice()).flatten();
                    sel.close(&mut ctx);
                }
            }
            if changed && matches!(screen, Screen::Mods) {
                moonlua_engine::gfx::mq::with_global(|p| menus.mods.sync_thumbs(p, false));
                if menus.mods.changed() {
                    menus.reload(&mut menu_textures, &mut ctx);
                    // Os índices de personagem são do catálogo antigo.
                    select_resume = None;
                }
            }
            match transition {
                Transition::Stay => {}
                Transition::Quit => break,
                Transition::Title => {
                    menus.title.on_enter(&mut ctx);
                    screen = Screen::Title;
                }
                Transition::MainMenu => {
                    menus.main_menu.on_enter(&mut ctx);
                    screen = Screen::MainMenu;
                }
                Transition::Freeplay if host_child => break,
                Transition::Freeplay if !legacy_freeplay => {
                    ctx.audio.start_music();
                    select = Some(SelectScreen::open(&save, settings.volume_linear(), select_resume.take()));
                    screen = Screen::Select;
                }
                Transition::Freeplay => {
                    menus.freeplay.on_enter(&mut ctx);
                    screen = Screen::Freeplay;
                }
                // Semana jogada a pedido do host wgpu: o Story é dele.
                Transition::StoryMenu if host_child => break,
                Transition::StoryMenu => {
                    menus.story.on_enter(&mut ctx);
                    screen = Screen::StoryMenu;
                }
                Transition::Online => {
                    menus.online.on_enter(&mut ctx);
                    screen = Screen::Online;
                }
                Transition::Mods => {
                    menus.mods.on_enter(&mut ctx);
                    screen = Screen::Mods;
                }
                Transition::Options => {
                    menus.options.on_enter(&mut ctx);
                    screen = Screen::Options;
                }
                Transition::StartSong { dir, difficulty, pick } => {
                    ctx.audio.pause_music();
                    story = None;
                    let src = load_song_pick(&dir, Some(difficulty.as_str()), &pick);
                    play = Some(PlayState::new(src, Some(difficulty), &settings).with_pick(&pick));
                    screen = Screen::Gameplay;
                }
                Transition::StartRival { dir, difficulty } => {
                    ctx.audio.pause_music();
                    story = None;
                    // A música comum, a mesma que a sala conferiu.
                    let pick = SongPick { variation: Some("default".into()), ..SongPick::default() };
                    let mut state = PlayState::new(load_song_pick(&dir, Some(difficulty.as_str()), &pick), Some(difficulty), &settings);
                    state.start_rival(ctx.online.game().map_or(0.0, |g| g.wait_ms(Instant::now())));
                    play = Some(state);
                    screen = Screen::Gameplay;
                }
                Transition::StartWeek { week_id, songs, difficulty } => {
                    week_tallies = Tallies::default();
                    if let Some(run) = StoryRun::new(week_id, songs, difficulty) {
                        ctx.audio.pause_music();
                        let first = run.current_song().map(Path::to_path_buf).unwrap_or_default();
                        play = Some(PlayState::new(load_song_from(&first, Some(difficulty.as_str())), Some(difficulty), &settings));
                        story = Some(run);
                        screen = Screen::Gameplay;
                    }
                }
            }
            if changed {
                fade = FADE_TIME;
            }
        }

        if fade > 0.0 {
            set_camera(&render::virtual_camera(1.0));
            draw_transition(1.0 - fade / FADE_TIME);
            fade -= get_frame_time();
        }

        set_default_camera();
        probe.end_render();
        let present = Instant::now();
        next_frame().await;
        probe.set_present(ms_since(present));
    }
}
