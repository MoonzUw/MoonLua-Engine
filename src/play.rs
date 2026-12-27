//! Gameplay de uma música (o antigo `PlayState` do `main.rs`), independente de janela/backend.
//!
//! Um frame tem duas metades:
//! 1. [`PlayState::step`]: lógica com o [`KeyFrame`] do frame (faixas, R, F1, Enter, Esc/Backspace), preenchendo
//!    um [`PlayFrame`] com o que o desenho e o laço principal precisam (tempo da música, banner, fade do fim,
//!    reinício, F1, tempo gasto no áudio) e devolvendo o [`PlayExit`].
//! 2. [`PlayState::render`]: mundo (stage + personagens) + HUD + FPS + linha do Story + banner + fade numa
//!    única [`RenderList`] do contrato `gfx` (o macroquad a desenha com `gfx::mq::draw_now`; o host wgpu
//!    pode desenhar a mesma lista).
//!
//! Sem alocação por frame depois do aquecimento: eventos, sons e textos (FPS, Story, debug) vivem em buffers
//! reaproveitados.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde::{Deserialize, Serialize};
use macroquad::prelude::{is_key_down, is_key_pressed, Color, KeyCode, WHITE};

use crate::dialogue::{Cue, DialogueScreen, SongDialogues};
use crate::video::{SongVideos, VideoScreen};
use crate::audio::{ClockSource, SongAudio, Stems};
use crate::character::CharacterData;
use crate::chart::{Chart, Direction, SongEvent};
use crate::gfx::{RenderList, TextMetrics, TextureStore};
use crate::menu;
use crate::noteskin::NoteSkin2D;
use crate::render::{self, PlayfieldFx};
use crate::results::{ResultsParams, Tallies};
use crate::rhythm::{Conductor, GameEvent, Gameplay, LaneInput};
use crate::scene::{Ease, PlayScene};
use crate::settings::{PlayDetails, SaveData, Settings};
use crate::song::{find_song, Difficulty};
use crate::story::StoryRun;

/// Teclas por direção: A/S/W/D e setas (padrão do FNF).
pub const KEYS: [[KeyCode; 2]; 4] = [
    [KeyCode::A, KeyCode::Left],
    [KeyCode::S, KeyCode::Down],
    [KeyCode::W, KeyCode::Up],
    [KeyCode::D, KeyCode::Right],
];

/// Contagem antes da música, em beats (3, Ready?, Set, Go!).
pub const COUNTDOWN_BEATS: f64 = 4.0;

/// Fade para preto entre o fim da música e os resultados (camTransition.fade do PlayState), em segundos.
pub const RESULTS_FADE: f32 = 0.6;

/// Cor de fundo do gameplay (antes do stage).
pub const CLEAR_COLOR: Color = Color { r: 20.0 / 255.0, g: 20.0 / 255.0, b: 30.0 / 255.0, a: 1.0 };

/// Linhas do painel de depuração (F1).
const DEBUG_LINES: usize = 7;

// ---------------------------------------------------------------------------------------------- carga

/// Chart + pasta do áudio + rótulo (caminho ou "demo embutido").
pub struct SongSource {
    pub chart: Chart,
    pub audio_dir: PathBuf,
    pub label: String,
}

/// Chart de demonstração: escala simples alternando oponente/jogador.
/// Se o JSON gerado falhar (não deveria), cai num chart vazio em vez de panic.
pub fn demo_chart() -> Chart {
    let bpm = 120.0;
    let crochet = 60_000.0 / bpm;
    let mut sections = Vec::new();
    for s in 0..16 {
        let must_hit = s % 2 == 1;
        let start = s as f64 * crochet * 4.0;
        let notes: Vec<String> = (0..8)
            .map(|i| {
                let t = start + i as f64 * crochet / 2.0;
                let lane = (i + s) % 4;
                let sustain = if i == 6 { crochet / 2.0 } else { 0.0 };
                format!("[{t},{lane},{sustain}]")
            })
            .collect();
        sections.push(format!(
            r#"{{"lengthInSteps":16,"mustHitSection":{must_hit},"sectionNotes":[{}]}}"#,
            notes.join(",")
        ));
    }
    let json = format!(
        r#"{{"song":{{"song":"Demo","bpm":{bpm},"speed":1.6,"needsVoices":false,"notes":[{}]}}}}"#,
        sections.join(",")
    );
    Chart::from_json_str(&json).unwrap_or_else(|e| {
        eprintln!("[chart] demo embutido inválido ({e}): usando chart vazio");
        Chart {
            name: "Demo".into(),
            artist: None,
            bpm,
            speed: 1.6,
            needs_voices: false,
            player1: None,
            player2: None,
            gf: None,
            stage: None,
            notes: Vec::new(),
            sections: Vec::new(),
            bpm_changes: Vec::new(),
            events: Vec::new(),
            variation: None,
            player_voice: None,
            note_style: None,
            codename: None,
            files: Default::default(),
        }
    })
}

/// Personagem jogável escolhido no Character Select (`data/players/<key>.json`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayerChoice {
    pub key: String,
    /// `ownedChars`: os personagens de gameplay dele.
    pub owned: Vec<String>,
    /// `showUnownedChars`: ele joga as músicas dos outros **com o personagem delas** (o Boyfriend do v0.8). É o
    /// bloqueio explícito da troca.
    pub keeps_chart_player: bool,
}

/// O que foi escolhido no Select além da pasta e da dificuldade.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SongPick {
    /// Variação do v0.8 (`pico`, `nene`...); `None` ou `"default"` = a música comum.
    pub variation: Option<String>,
    pub player: Option<PlayerChoice>,
    /// Dificuldade fora de Easy/Normal/Hard (`erect`, `nightmare`, `insane`...): vence a comum.
    pub difficulty: Option<String>,
}

/// Leva o [`SongPick`] (JSON) ao processo filho do host wgpu (`MOONLUA_WGPU_GAMEPLAY=child`).
pub const SONG_PICK_ENV: &str = "MOONLUA_SONG_PICK";

impl SongPick {
    pub fn to_env(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// Ausente ou inválido = nenhuma escolha.
    pub fn from_env() -> Self {
        std::env::var(SONG_PICK_ENV).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }
}

impl PlayerChoice {
    /// Personagem de gameplay para entrar no lugar de `current`: a versão com o mesmo sufixo (`bf-car` ->
    /// `nene-playable-car`), senão a `-playable`, senão a primeira. Só vale quem `exists`.
    fn stand_in(&self, current: &str, exists: impl Fn(&str) -> bool) -> Option<&str> {
        let suffix = current.rfind('-').map(|i| current[i..].to_lowercase());
        let rank = |c: &str| {
            let c = c.to_lowercase();
            if suffix.as_deref().is_some_and(|s| c.ends_with(s)) {
                0
            } else if c.ends_with("-playable") {
                1
            } else {
                2
            }
        };
        let mut order: Vec<&str> = self.owned.iter().map(String::as_str).filter(|c| !c.trim().is_empty()).collect();
        order.sort_by_key(|c| rank(c));
        order.into_iter().find(|c| exists(c))
    }

    /// Põe o personagem escolhido no chart, a não ser que o chart já seja dele ou que ele jogue com o do chart.
    /// A voz continua a gravada para a música. Sem personagem utilizável, fica o do chart (com aviso).
    pub fn apply(&self, chart: &mut Chart, exists: impl Fn(&str) -> bool) {
        let current = player_id(chart);
        if self.keeps_chart_player || self.owned.iter().any(|o| o.eq_ignore_ascii_case(&current)) {
            return;
        }
        match self.stand_in(&current, exists) {
            Some(new) => {
                eprintln!("[play] `{}` escolhido: joga com `{new}` no lugar de `{current}`", self.key);
                chart.player_voice = Some(current);
                chart.player1 = Some(new.to_string());
            }
            None => eprintln!("[play] `{}` escolhido, mas sem personagem de gameplay nos assets: fica `{current}`", self.key),
        }
    }
}

/// [`load_song_pick`] sem nada escolhido no Select (Story, linha de comando).
pub fn load_song_from(arg: &Path, difficulty: Option<&str>) -> SongSource {
    load_song_pick(arg, difficulty, &SongPick::default())
}

/// Carrega o chart de `arg` (pasta da música ou `.json`) na variação e com o personagem de `pick`; sem chart, usa o
/// demo.
pub fn load_song_pick(arg: &Path, difficulty: Option<&str>, pick: &SongPick) -> SongSource {
    let ready = PREPARED.with(|p| p.take());
    if let Some(p) = ready.filter(|p| p.arg == arg && p.difficulty.as_deref() == difficulty && p.pick == *pick) {
        return p.src;
    }
    let difficulty = pick.difficulty.as_deref().or(difficulty);
    if let Some((chart_path, audio_dir)) = find_song(arg, difficulty, pick.variation.as_deref()) {
        match Chart::from_file_difficulty(&chart_path, difficulty) {
            Ok(mut chart) => {
                let mut audio_dir = audio_dir;
                complete_variant(&mut chart, arg);
                chart.files.song = audio_dir.file_name().map(|n| n.to_string_lossy().into_owned());
                if chart.files.difficulty.is_none() && chart.codename.is_none() {
                    // Psych e base antiga: a dificuldade é o nome do arquivo, e o áudio dela pode ser próprio.
                    let played = crate::song::file_difficulty(&chart_path, difficulty);
                    if let Some((dir, inst)) = crate::song::difficulty_inst(arg, &played).filter(|_| arg.is_dir()) {
                        audio_dir = dir;
                        chart.files.inst = Some(inst);
                    }
                    chart.files.difficulty = Some(played);
                }
                if let Some(p) = &pick.player {
                    p.apply(&mut chart, |c| CharacterData::find_json(c).or_else(|| CharacterData::builtin(c)).is_some());
                }
                let label = chart_path.display().to_string();
                return SongSource { chart, audio_dir, label };
            }
            Err(e) => {
                eprintln!("[chart] {}: {e}", chart_path.display());
                // Chart de uma variação estragado: ainda dá para tocar a música comum.
                if pick.variation.as_deref().is_some_and(|v| !v.is_empty() && !v.eq_ignore_ascii_case("default")) {
                    eprintln!("[chart] {}: usando a música comum", arg.display());
                    let common = SongPick { variation: Some("default".into()), ..pick.clone() };
                    return load_song_pick(arg, difficulty, &common);
                }
            }
        }
    } else {
        eprintln!("[chart] nenhum chart em {}: usando demo", arg.display());
    }
    SongSource { chart: demo_chart(), audio_dir: arg.to_path_buf(), label: "demo embutido".into() }
}

/// Preenche o que a metadata de uma variação (`erect`...) não diz com o da música comum, e troca o cenário dela pelo comum
/// quando o dela não existe nos assets.
fn complete_variant(chart: &mut Chart, song_dir: &Path) {
    if chart.variation.is_none() || chart.codename.is_some() {
        return;
    }
    let Some(meta) = crate::song::common_meta(song_dir) else { return };
    let play = &meta["playData"];
    let common = |v: &serde_json::Value| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
    let who = &play["characters"];
    for (own, base) in [
        (&mut chart.player1, &who["player"]),
        (&mut chart.player2, &who["opponent"]),
        (&mut chart.gf, &who["girlfriend"]),
        (&mut chart.note_style, &play["noteStyle"]),
    ] {
        if own.as_deref().is_none_or(|s| s.trim().is_empty()) {
            *own = common(base);
        }
    }
    let Some(base) = common(&play["stage"]) else { return };
    let own = chart.stage.as_deref().filter(|s| !s.trim().is_empty());
    if own.is_some_and(|s| s == base || crate::stage::stage_exists(s)) || (own.is_some() && !crate::stage::stage_exists(&base)) {
        return;
    }
    if let Some(s) = own {
        eprintln!("[stage] `{s}` não existe nos assets: usando `{base}`, o da música comum");
    }
    chart.stage = Some(base);
}

/// `Inst.ogg` + vozes (`Voices.ogg` ou `Voices-<bf>.ogg`/`Voices-<dad>.ogg`), nos arquivos da variação ou da dificuldade.
pub fn load_audio(chart: &Chart, dir: &Path) -> SongAudio {
    let fallback_len = chart.end_ms() + 2000.0;
    with_stems(chart, dir, |stems| SongAudio::load_stems(dir, chart.needs_voices, fallback_len, stems))
}

/// Os arquivos de áudio que a música usa.
fn with_stems<R>(chart: &Chart, dir: &Path, f: impl FnOnce(&Stems) -> R) -> R {
    let (mut p1, mut p2, _, _) = crate::scene::scene_names(chart);
    if let Some(v) = &chart.player_voice {
        p1.clone_from(v);
    }
    // Codename: a strumline pode ter um arquivo de voz próprio, que não é o nome do personagem.
    if let Some(c) = &chart.codename {
        p1 = c.player_voice.clone().unwrap_or(p1);
        p2 = c.opponent_voice.clone().unwrap_or(p2);
    }
    let (files, variation) = (&chart.files, chart.variation.as_deref());
    if chart.codename.is_some() {
        return f(&Stems { player: Some(&p1), opponent: Some(&p2), inst: variation, voices: variation, common_voices: true });
    }
    let inst = files.inst.as_deref().or(variation).filter(|i| !i.is_empty());
    let voices = variation.or(inst);
    // `playerVocals`/`opponentVocals` só vencem o nome do personagem se o arquivo existir.
    let suffix = voices.map(|v| format!("-{v}")).unwrap_or_default();
    let owner = |listed: &[String], other: String| {
        let exists = |id: &&String| !id.contains('/') && crate::audio::audio_file(dir, &format!("Voices-{id}{suffix}.ogg")).is_some();
        listed.iter().find(exists).cloned().unwrap_or(other)
    };
    let (p1, p2) = (owner(&files.player_voices, p1), owner(&files.opponent_voices, p2));
    let stems = Stems { player: Some(&p1), opponent: Some(&p2), inst, voices, common_voices: inst.is_none() };
    f(&stems)
}

/// Música escolhida que já começou a carregar ([`prepare`]).
struct Prepared {
    arg: PathBuf,
    difficulty: Option<String>,
    pick: SongPick,
    src: SongSource,
}

thread_local! {
    static PREPARED: std::cell::RefCell<Option<Prepared>> = const { std::cell::RefCell::new(None) };
}

/// Adianta a música enquanto a animação da confirmação roda: lê o chart e põe o áudio e as imagens para decodificar em
/// outras threads. O [`load_song_pick`] com os mesmos dados aproveita tudo. Sem isto (ou com outra escolha), carrega normal.
pub fn prepare(arg: &Path, difficulty: Option<&str>, pick: &SongPick) {
    crate::preload::clear();
    PREPARED.with(|p| p.take());
    let src = load_song_pick(arg, difficulty, pick);
    preload_song(&src);
    let prepared = Prepared { arg: arg.to_path_buf(), difficulty: difficulty.map(str::to_owned), pick: pick.clone(), src };
    PREPARED.with(|p| p.replace(Some(prepared)));
}

/// Põe o áudio e as imagens da música para decodificar. O que já estiver na fila não entra de novo.
pub fn preload_song(src: &SongSource) {
    with_stems(&src.chart, &src.audio_dir, |stems| SongAudio::preload_stems(&src.audio_dir, src.chart.needs_voices, stems));
    let (own, parts) = PlayScene::load_scopes(&src.chart);
    crate::preload::begin(&own, &parts);
}

/// Chave do recorde: a pasta da música, com a variação do v0.8 à parte (`bopeebo-nene`), para um mix não disputar o
/// recorde da música comum.
pub fn song_score_id(folder: &str, variation: Option<&str>) -> String {
    match variation.filter(|v| !v.is_empty() && !v.eq_ignore_ascii_case("default")) {
        Some(v) => format!("{folder}-{v}"),
        None => folder.to_string(),
    }
}

/// Personagem do jogador para escolher a animação dos resultados.
pub fn player_id(chart: &Chart) -> String {
    chart.player1.clone().unwrap_or_else(|| "bf".into())
}

// ---------------------------------------------------------------------------------------------- input

/// Teclado de um frame do gameplay, já traduzido do backend (macroquad: [`KeyFrame::from_macroquad`]).
#[derive(Debug, Clone, Copy, Default)]
pub struct KeyFrame {
    /// Faixas (A/S/W/D e setas): seguradas e apertadas neste frame.
    pub lanes: LaneInput,
    /// R: reinicia a música.
    pub restart: bool,
    /// F1: liga/desliga o painel de depuração.
    pub toggle_debug: bool,
    /// Enter: pausa/continua.
    pub pause: bool,
    /// Esc ou Backspace: sai da música.
    pub back: bool,
}

impl KeyFrame {
    /// Lê o teclado do macroquad (`is_key_down` / `is_key_pressed`).
    pub fn from_macroquad() -> Self {
        let mut lanes = LaneInput::default();
        for dir in Direction::ALL {
            let keys = KEYS[dir.index()];
            lanes.held[dir.index()] = keys.iter().any(|k| is_key_down(*k));
            lanes.pressed[dir.index()] = keys.iter().any(|k| is_key_pressed(*k));
        }
        Self {
            lanes,
            restart: is_key_pressed(KeyCode::R),
            toggle_debug: is_key_pressed(KeyCode::F1),
            pause: is_key_pressed(KeyCode::Enter),
            back: is_key_pressed(KeyCode::Escape) || is_key_pressed(KeyCode::Backspace),
        }
    }
}

// ---------------------------------------------------------------------------------------------- frame

/// O que o `PlayState` pede ao laço principal.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PlayExit {
    #[default]
    Stay,
    Back,
    /// Música terminou (no Story Mode passa para a próxima).
    Finished,
}

/// `(música atual, total de músicas, pontos da semana)`.
pub type StoryProgress = (usize, usize, i64);

/// Tudo que o gameplay lê de fora do `PlayState`.
pub struct PlayCtx<'a> {
    pub skin: &'a NoteSkin2D,
    pub settings: &'a Settings,
    pub story: Option<&'a StoryRun>,
    /// FPS atual (contador das opções e painel F1).
    pub fps: i32,
    /// Painel de depuração (F1) ligado.
    pub show_debug: bool,
}

/// Saída de [`PlayState::step`]: o que o desenho do frame e o laço principal usam. Reaproveitável entre frames
/// (o `step` zera tudo no começo).
#[derive(Debug, Clone, Copy, Default)]
pub struct PlayFrame {
    pub exit: PlayExit,
    /// Tempo da música lido neste frame (com o offset das opções).
    pub song_ms: f64,
    /// Velocidade de scroll (opção ou a do chart).
    pub speed: f64,
    /// Faixas do frame (receptoras apertadas no HUD).
    pub lanes: LaneInput,
    /// `(título, subtítulo)` por cima do HUD: Pausado / Game Over.
    pub banner: Option<(&'static str, &'static str)>,
    /// Alfa do fade para preto antes dos resultados.
    pub end_fade: Option<f32>,
    /// Progresso da semana do Story (canto superior direito).
    pub story: Option<StoryProgress>,
    /// R reiniciou a música neste frame (o laço fecha a contagem de frames da música anterior).
    pub restarted: bool,
    /// Uma conversa está por cima da cena.
    pub talking: bool,
    /// F1 apertado: quem chama inverte o `show_debug` antes do [`PlayState::render`].
    pub toggle_debug: bool,
    /// Tempo gasto no áudio (`update` + efeitos sonoros), em ms.
    pub audio_ms: f32,
}

fn ms_since(t: Instant) -> f32 {
    t.elapsed().as_secs_f32() * 1000.0
}

// ---------------------------------------------------------------------------------------------- estado

/// Mudança de velocidade do evento `ScrollSpeed` (v0.8).
struct ScrollChange {
    start_ms: f64,
    duration_ms: f64,
    to: f64,
    ease: Ease,
}

/// `ScrollSpeed`: `{scroll, duration (steps), ease, easeDir, strumline, absolute}`; sem `absolute`, multiplica a do chart.
/// O HUD tem uma velocidade só: os eventos que mexem apenas no oponente ficam de fora.
fn scroll_changes(chart: &Chart) -> Vec<ScrollChange> {
    let conductor = Conductor::new(chart);
    let change = |ev: &SongEvent| {
        let num = |k: &str| ev.value.get(k).and_then(|v| v.as_f64().or_else(|| v.as_str()?.trim().parse().ok()));
        let text = |k: &str| ev.value.get(k).and_then(|v| v.as_str());
        let absolute = ev.value.get("absolute").and_then(|v| v.as_bool()).unwrap_or(false);
        let to = num("scroll").unwrap_or(1.0) * if absolute { 1.0 } else { chart.speed };
        let steps = if text("ease") == Some("INSTANT") { 0.0 } else { num("duration").unwrap_or(4.0) };
        (to.is_finite() && to > 0.0 && text("strumline") != Some("opponent")).then(|| ScrollChange {
            start_ms: ev.time_ms,
            duration_ms: steps * conductor.crochet_at(ev.time_ms) / 4.0,
            to,
            ease: Ease::parse(text("ease").unwrap_or("linear"), text("easeDir").unwrap_or("")),
        })
    };
    chart.events.iter().filter(|e| e.kind == "ScrollSpeed").filter_map(change).collect()
}

/// Velocidade do chart em `song_ms`. Só depende do tempo: reiniciar e pausar não precisam de nada. Não aloca.
fn scroll_speed_at(changes: &[ScrollChange], base: f64, song_ms: f64) -> f64 {
    let Some(i) = changes.iter().rposition(|c| c.start_ms <= song_ms) else { return base };
    let c = &changes[i];
    if song_ms >= c.start_ms + c.duration_ms {
        return c.to;
    }
    let from = if i > 0 { changes[i - 1].to } else { base };
    from + (c.to - from) * c.ease.apply(((song_ms - c.start_ms) / c.duration_ms) as f32) as f64
}

/// Regras de uma partida Rival: sem pausa, sem reinício e sem Game Over (a música vai até o fim nos dois lados).
#[derive(Debug, Clone, Copy, Default)]
struct RivalRules {
    /// A vida zerou: fora daqui seria Game Over, então a partida não vale recorde.
    failed: bool,
    /// Segundos em que um segundo Esc desiste.
    quitting: f32,
}

/// Vida que sobra na partida Rival quando ela zeraria.
const RIVAL_MIN_HEALTH: f64 = 0.02;
/// Contagem mínima para quem carregou a música atrasado.
const MIN_LEAD_IN_MS: f64 = 1000.0;
/// Tempo para confirmar a desistência.
const QUIT_CONFIRM: f32 = 2.5;

/// Uma música em andamento: chart, relógio, julgamentos, áudio, cena e HUD.
pub struct PlayState {
    pub chart: Chart,
    pub conductor: Conductor,
    pub gameplay: Gameplay,
    /// Eventos `ScrollSpeed` do chart, por tempo.
    scroll: Vec<ScrollChange>,
    pub audio: SongAudio,
    pub fx: PlayfieldFx,
    pub label: String,
    pub audio_dir: PathBuf,
    /// Stage + BF + GF + oponente.
    pub scene: PlayScene,
    /// Soma/quantidade das diferenças dos acertos (positivo = cedo), para o
    /// debug mostrar se o jogador está sempre adiantado ou atrasado.
    pub hit_offset: (f64, u32),
    /// Dificuldade escolhida no menu (`None` = linha de comando: sem recorde).
    pub difficulty: Option<Difficulty>,
    /// Nome da dificuldade quando ela não é Easy/Normal/Hard ([`with_pick`](Self::with_pick)): recorde e resultados.
    pub custom_difficulty: Option<String>,
    /// Recorde da música já registrado nesta partida.
    pub score_saved: bool,
    /// Segundos do fade para preto antes da tela de resultados.
    pub ending: Option<f32>,
    /// Partida contra outra pessoa ([`start_rival`](Self::start_rival)).
    rival: Option<RivalRules>,
    /// Vídeo antes ou depois da música (Story Mode).
    video: VideoScreen,
    /// Conversa antes ou depois da música.
    talk: DialogueScreen,
    /// Conversas que faltam: a de antes (depois do vídeo) e a de depois.
    cues: [Option<Cue>; 2],
    /// A próxima música da semana já começou a carregar.
    next_prepared: bool,
    /// Vídeo que falta tocar no fim.
    outro: Option<PathBuf>,
    /// O vídeo do fim já passou: sai sem mostrar a cena de novo.
    after_outro: bool,
    /// Ícones carregados no painter global do macroquad ([`PlayState::new`]): o `Drop` os devolve lá.
    global_icons: bool,
    events: Vec<GameEvent>,
    sounds: Vec<PathBuf>,
    fps_text: (i32, String),
    story_text: (Option<StoryProgress>, String),
    debug_text: [String; DEBUG_LINES],
}

impl Drop for PlayState {
    /// Os ícones de vida são texturas do painter do contrato (não se liberam sozinhas como um `Texture2D`):
    /// devolve ao trocar de música / sair do gameplay, para não acumular slots a cada partida.
    fn drop(&mut self) {
        if self.global_icons {
            let (icons, video, talk) = (&mut self.scene.icons, &mut self.video, &mut self.talk);
            let _ = crate::gfx::mq::with_global(|p| {
                icons.release(p);
                video.release(p);
                talk.release(p, true);
            });
        }
    }
}

impl PlayState {
    /// Carrega áudio e cena (painter global do macroquad: precisa da janela) e começa a contagem.
    pub fn new(src: SongSource, difficulty: Option<Difficulty>, settings: &Settings) -> Self {
        // O áudio decodifica nas outras threads enquanto esta monta a cena.
        preload_song(&src);
        let scene = PlayScene::load(&src.chart);
        let audio = load_audio(&src.chart, &src.audio_dir);
        for w in audio.warnings() {
            eprintln!("[audio] {w}");
        }
        crate::preload::end();
        let mut s = Self::from_parts(src, difficulty, settings, scene, audio);
        s.global_icons = true;
        s
    }

    /// Com cena e áudio já prontos (ex.: `PlayScene::load_with` num store do contrato, `SongAudio::silent` em
    /// testes). Começa a contagem. Quem montou a cena num store devolve as texturas com
    /// [`release`](Self::release).
    pub fn from_parts(
        src: SongSource,
        difficulty: Option<Difficulty>,
        settings: &Settings,
        scene: PlayScene,
        audio: SongAudio,
    ) -> Self {
        let mut s = Self {
            scene,
            conductor: Conductor::new(&src.chart),
            gameplay: Gameplay::new(&src.chart),
            scroll: scroll_changes(&src.chart),
            chart: src.chart,
            audio,
            fx: PlayfieldFx::default(),
            label: src.label,
            audio_dir: src.audio_dir,
            hit_offset: (0.0, 0),
            difficulty,
            custom_difficulty: None,
            score_saved: false,
            ending: None,
            rival: None,
            video: VideoScreen::default(),
            talk: DialogueScreen::default(),
            cues: [None, None],
            next_prepared: false,
            outro: None,
            after_outro: false,
            global_icons: false,
            events: Vec::with_capacity(32),
            sounds: Vec::with_capacity(8),
            fps_text: (-1, String::with_capacity(16)),
            story_text: (None, String::with_capacity(64)),
            debug_text: std::array::from_fn(|_| String::with_capacity(160)),
        };
        s.apply_settings(settings);
        let lead_in = s.conductor.crochet_at(0.0) * COUNTDOWN_BEATS;
        s.audio.start(lead_in);
        s
    }

    /// Partida Rival: a contagem da música começa daqui a `wait_ms`. Negativo = atrasado: encurta a contagem para alcançar o
    /// rival.
    pub fn start_rival(&mut self, wait_ms: f64) {
        self.rival = Some(RivalRules::default());
        let lead_in = self.conductor.crochet_at(0.0) * COUNTDOWN_BEATS;
        self.audio.start((lead_in + wait_ms).max(MIN_LEAD_IN_MS));
    }

    /// Esc apertado uma vez na partida Rival: o próximo desiste.
    pub fn is_quitting(&self) -> bool {
        self.rival.is_some_and(|r| r.quitting > 0.0) && self.ending.is_none()
    }

    /// Guarda a dificuldade especial escolhida no Select. Se o chart não a tinha e tocou outra, vale a que tocou: um recorde
    /// de Hard não pode entrar como Nightmare.
    pub fn with_pick(mut self, pick: &SongPick) -> Self {
        let Some(asked) = &pick.difficulty else { return self };
        let played = self.chart.files.difficulty.as_ref().unwrap_or(asked);
        match Difficulty::parse(played) {
            Some(d) => self.difficulty = Some(d),
            None => self.custom_difficulty = Some(played.to_lowercase()),
        }
        self
    }

    /// Devolve as texturas da cena (stage, personagens e ícones) ao `store` de onde vieram
    /// (só para cenas de [`from_parts`](Self::from_parts) com `PlayScene::load_with`).
    pub fn release(&mut self, store: &mut dyn TextureStore) {
        self.scene.release(store);
        self.video.release(store);
        self.talk.release(store, true);
    }

    /// Story Mode: os vídeos que o script da música toca antes e depois dela. A contagem espera o primeiro acabar.
    pub fn with_story_videos(mut self) -> Self {
        let videos = self.chart.files.song.as_deref().map(SongVideos::of_song).unwrap_or_default();
        self.outro = videos.outro;
        let playing = videos.intro.is_some_and(|p| self.video.start(&p));
        self.find_dialogues(true, !playing);
        self
    }

    /// Fora do Story Mode: a conversa das músicas que a mostram sempre.
    pub fn with_dialogues(mut self) -> Self {
        self.find_dialogues(false, true);
        self
    }

    /// `now`: a de antes da música começa já.
    fn find_dialogues(&mut self, story: bool, now: bool) {
        let d = self.chart.files.song.as_deref().map(|s| SongDialogues::of_song(s, self.chart.variation.as_deref(), story)).unwrap_or_default();
        self.cues = [d.intro, d.outro];
        if now && let Some(c) = self.cues[0].take() {
            self.talk.start(c, false);
        }
    }

    /// Um frame de conversa. Enter passa a frase, R pula tudo, Esc sai da música.
    fn step_talk(&mut self, dt: f32, input: &KeyFrame, out: &mut PlayFrame) -> PlayExit {
        if input.back {
            out.exit = PlayExit::Back;
            return out.exit;
        }
        let audio = &mut self.audio;
        let on = self.talk.update(dt, input.pause, input.restart, &mut |d| audio.play_clip(d));
        if !self.after_outro {
            out.song_ms = -self.conductor.crochet_at(0.0) * COUNTDOWN_BEATS;
            out.speed = self.chart.speed;
            out.talking = true;
            self.scene.idle(dt, &self.chart, &self.conductor);
            self.fx.strums = self.scene.fx.strums(out.song_ms, self.conductor.bpm_at(0.0));
        }
        if !on {
            if self.after_outro {
                out.exit = PlayExit::Finished;
            } else {
                self.audio.start(self.conductor.crochet_at(0.0) * COUNTDOWN_BEATS);
            }
        }
        out.exit
    }

    /// Leva o quadro do vídeo para a textura: o host chama uma vez por frame, antes de [`render`](Self::render).
    pub fn sync_video(&mut self, store: &mut dyn TextureStore) {
        self.video.sync(store);
        self.talk.release(store, false);
        self.talk.sync(store);
    }

    /// Um frame de cutscene. Esc sai da música; Enter pula.
    fn step_video(&mut self, dt: f32, input: &KeyFrame, out: &mut PlayFrame) -> PlayExit {
        if input.back {
            out.exit = PlayExit::Back;
            return out.exit;
        }
        out.song_ms = self.audio.position_ms();
        let audio = &mut self.audio;
        if !self.video.update(dt, input.pause, |d| audio.play_clip(d)) {
            if let Some(c) = self.cues[usize::from(self.after_outro)].take() {
                self.talk.start(c, self.after_outro);
            } else if self.after_outro {
                out.exit = PlayExit::Finished;
            } else {
                self.audio.start(self.conductor.crochet_at(0.0) * COUNTDOWN_BEATS);
            }
        }
        out.exit
    }

    /// Aplica as opções (não mexe no relógio do áudio).
    pub fn apply_settings(&mut self, settings: &Settings) {
        self.gameplay.ghost_tapping = settings.ghost_tapping;
        // Blazin': só as receptoras do jogador, no meio, como no middlescroll.
        let middlescroll = settings.middlescroll || self.scene.stage.data.centered_strums;
        self.fx.layout = render::Layout { downscroll: settings.downscroll, middlescroll };
        self.fx.reduce_flashing = !settings.flashing_lights;
        self.scene.camera_bumps = settings.camera_zoom;
        self.scene.script.calm = !settings.flashing_lights;
        self.audio.set_master_volume(settings.volume_linear());
    }

    /// Chave do recorde: nome da pasta da música ([`song_score_id`] com a variação).
    pub fn song_id(&self) -> String {
        // Codename: o áudio fica em `<musica>/song/`, então a pasta do áudio não serve de chave.
        if let Some(c) = self.chart.codename.as_ref().filter(|c| !c.folder.is_empty()) {
            return c.folder.clone();
        }
        let folder = self.audio_dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        song_score_id(&folder, self.chart.variation.as_deref())
    }

    /// Contagem da partida para a tela de resultados.
    pub fn tallies(&self) -> Tallies {
        Tallies::from_stats(&self.gameplay.stats, self.chart.player_notes().count() as u32)
    }

    /// "Música by Artista" (como o título do `ResultState`).
    pub fn results_title(&self) -> String {
        match &self.chart.artist {
            Some(artist) => format!("{} by {artist}", self.chart.name),
            None => self.chart.name.clone(),
        }
    }

    /// Parâmetros dos resultados de uma música avulsa (fora do Story Mode).
    pub fn results_params(&self, new_highscore: bool) -> ResultsParams {
        ResultsParams {
            story_mode: false,
            title: self.results_title(),
            difficulty_id: self.custom_difficulty.clone().unwrap_or_else(|| self.difficulty.unwrap_or_default().as_str().into()),
            character_id: player_id(&self.chart),
            score: self.gameplay.stats.score,
            tallies: self.tallies(),
            new_highscore,
        }
    }

    /// Registra o recorde da música (uma vez por partida, só com dificuldade).
    /// `true` se foi um recorde novo.
    pub fn save_score(&mut self, save: &mut SaveData) -> bool {
        if self.score_saved {
            return false;
        }
        self.score_saved = true;
        if self.rival.is_some_and(|r| r.failed) {
            return false;
        }
        let Some(name) = self.custom_difficulty.as_deref().or(self.difficulty.map(Difficulty::as_str)) else { return false };
        let stats = &self.gameplay.stats;
        // Toda partida, não só recorde: o site tem placares por dia, semana e mês. Só entra numa fila.
        let full_combo = stats.misses == 0 && stats.total_judged() > 0;
        crate::newgrounds::song_finished(&self.song_id(), name, stats.score, full_combo);
        let details = PlayDetails { accuracy: stats.accuracy(), misses: stats.misses };
        let new = save.submit_play(&self.song_id(), name, stats.score, details);
        if new {
            save.save();
        }
        new
    }

    /// Recomeça a música sem recarregar texturas do stage/personagens.
    pub fn restart(&mut self, settings: &Settings) {
        self.audio = load_audio(&self.chart, &self.audio_dir);
        self.gameplay = Gameplay::new(&self.chart);
        self.fx = PlayfieldFx::default();
        self.hit_offset = (0.0, 0);
        self.score_saved = false;
        self.ending = None;
        self.scene.reset();
        self.apply_settings(settings);
        let lead_in = self.conductor.crochet_at(0.0) * COUNTDOWN_BEATS;
        self.audio.start(lead_in);
    }

    /// Lógica de um frame (`dt` em segundos, sem limite: o fade do fim conta o tempo real). Preenche `out` e
    /// devolve o mesmo [`PlayExit`] que fica em `out.exit`. Com [`PlayExit::Back`] o frame não deve ser desenhado
    /// (a música acabou de ser abandonada).
    pub fn step(&mut self, dt: f32, input: &KeyFrame, ctx: &PlayCtx, out: &mut PlayFrame) -> PlayExit {
        *out = PlayFrame::default();
        if self.video.is_playing() {
            return self.step_video(dt, input, out);
        }
        if self.talk.is_playing() {
            return self.step_talk(dt, input, out);
        }
        if let Some(r) = &mut self.rival {
            r.quitting = (r.quitting - dt).max(0.0);
        }
        // Na partida Rival o primeiro Esc só avisa: um toque errado não entrega a vitória.
        let armed = self.rival.is_none_or(|r| r.quitting > 0.0);
        if let Some(r) = self.rival.as_mut().filter(|_| input.back && !armed) {
            r.quitting = QUIT_CONFIRM;
        }
        let solo = self.rival.is_none();
        if self.ending.is_none() && input.back && armed {
            out.exit = PlayExit::Back;
            return PlayExit::Back;
        }
        if input.restart && solo && self.ending.is_none() {
            out.restarted = true;
            self.restart(ctx.settings);
        }
        if input.pause && solo && !self.gameplay.stats.is_dead() && self.ending.is_none() {
            self.audio.toggle_pause();
        }
        out.toggle_debug = input.toggle_debug;

        let t = Instant::now();
        self.audio.update();
        out.audio_ms += ms_since(t);
        // Offset das opções: só desloca o tempo lido (o relógio continua igual).
        let song_ms = self.audio.position_ms() - ctx.settings.offset_ms as f64;
        let lanes = input.lanes;
        out.song_ms = song_ms;
        out.speed = ctx.settings.speed_for(scroll_speed_at(&self.scroll, self.chart.speed, song_ms));
        out.lanes = lanes;
        let dead = self.gameplay.stats.is_dead();

        if !self.audio.is_paused() && !dead {
            self.gameplay.update_into(song_ms, &lanes, &mut self.events);
            for ev in &self.events {
                if ev.mutes_voices() {
                    self.audio.set_voices_muted(true);
                } else if ev.unmutes_voices() {
                    self.audio.set_voices_muted(false);
                }
                if let GameEvent::PlayerHit { diff_ms, .. } = ev {
                    self.hit_offset.0 += diff_ms;
                    self.hit_offset.1 += 1;
                }
                self.fx.on_event(ev);
                let kind = crate::note_anims::kind_of(&self.gameplay, ev, song_ms);
                let hurt = self.scene.on_note(ev, kind, self.gameplay.stats.health);
                self.gameplay.stats.health = (self.gameplay.stats.health - hurt).clamp(0.0, crate::rhythm::MAX_HEALTH);
            }
            if let Some(r) = self.rival.as_mut().filter(|_| self.gameplay.stats.is_dead()) {
                r.failed = true;
                self.gameplay.stats.health = RIVAL_MIN_HEALTH;
            }
            if self.gameplay.stats.is_dead() {
                self.audio.toggle_pause();
            }
        }
        self.fx.tick(dt);
        if !self.audio.is_paused() {
            let player_holding = lanes.held.iter().any(|h| *h);
            let opponent_holding = PlayScene::opponent_holding(&self.gameplay, song_ms);
            self.scene.update(dt, song_ms, &self.conductor, &self.chart, player_holding, opponent_holding);
            if !self.scene.fx.is_empty() {
                self.fx.strums = self.scene.fx.strums(song_ms, self.conductor.bpm_at(song_ms));
            }
            if self.scene.has_visualizer() {
                let t = Instant::now();
                let levels = self.audio.spectrum(dt, self.conductor.beat_at(song_ms));
                out.audio_ms += ms_since(t);
                self.scene.set_visualizer(&levels);
            }
            self.scene.drain_sounds_into(&mut self.sounds);
            if !self.sounds.is_empty() {
                let t = Instant::now();
                for sound in &self.sounds {
                    self.audio.play_sound(sound);
                }
                self.sounds.clear();
                out.audio_ms += ms_since(t);
            }
        }

        // Sem mais notas: o resto da música serve para adiantar a próxima da semana.
        if self.gameplay.is_finished()
            && !self.next_prepared
            && let Some(next) = ctx.story.and_then(|run| run.songs.get(run.index + 1))
        {
            self.next_prepared = true;
            prepare(next, ctx.story.map(|run| run.difficulty.as_str()), &SongPick::default());
        }

        // O que vai por cima do HUD (a saída só acontece depois do quadro desenhado).
        let finished =
            self.audio.is_finished() || (self.gameplay.is_finished() && song_ms > self.audio.length_ms());
        if self.gameplay.stats.is_dead() {
            out.banner = Some(("Game Over", "R para tentar de novo | Esc para voltar"));
        } else if self.audio.is_paused() {
            out.banner = Some(("Pausado", "Enter para continuar | Esc para voltar"));
        } else if finished && self.outro.as_deref().is_some_and(|p| self.video.start(p)) {
            (self.outro, self.after_outro) = (None, true);
        } else if finished && let Some(c) = self.cues[1].take() {
            self.talk.start(c, true);
            self.after_outro = true;
        } else if finished {
            if ctx.story.is_some_and(|run| run.index + 1 < run.songs.len()) {
                // No meio da semana vai direto para a próxima música.
                out.exit = PlayExit::Finished;
            } else {
                // Fim: tela escurece em 0,6 s e abre os resultados.
                let t = self.ending.get_or_insert(0.0);
                *t += dt;
                out.end_fade = Some((*t / RESULTS_FADE).min(1.0));
                if *t >= RESULTS_FADE {
                    out.exit = PlayExit::Finished;
                }
            }
        }
        out.story = ctx.story.map(|run| (run.index + 1, run.songs.len(), run.score + self.gameplay.stats.score));
        out.exit
    }

    /// Desenho do frame no contrato: mundo (câmera do mundo) + HUD + FPS + linha do Story + banner + fade.
    /// Termina com a câmera da tela. Não aloca depois do aquecimento (textos em cache).
    pub fn render(&mut self, out: &mut RenderList, m: &dyn TextMetrics, frame: &PlayFrame, ctx: &PlayCtx) {
        if self.video.is_playing() || self.after_outro {
            out.view(crate::gfx::View::screen(out.logical()));
            self.video.render(out);
            return self.talk.render(out, m);
        }
        self.scene.render_world(out);
        if frame.talking && self.talk.hides_hud() {
            return self.talk.render(out, m);
        }
        if ctx.show_debug {
            self.write_debug(frame, ctx);
        }
        let hud = render::HudFrame {
            gameplay: &self.gameplay,
            song_ms: frame.song_ms,
            speed: frame.speed,
            input: &frame.lanes,
            skin: self.scene.skin_or(ctx.skin),
            icons: Some(&self.scene.icons),
            crochet_ms: if frame.talking { 0.0 } else { self.conductor.crochet_at(0.0) },
            hud_zoom: self.scene.hud_zoom(),
            hud_angle: self.scene.camera.hud_angle,
            debug: ctx.show_debug.then_some(&self.debug_text[..]),
        };
        render::render_gameplay_hud(out, m, &hud, &mut self.fx);
        if frame.talking {
            return self.talk.render(out, m);
        }
        if ctx.settings.show_fps {
            let (cached, text) = &mut self.fps_text;
            if *cached != ctx.fps {
                *cached = ctx.fps;
                text.clear();
                let _ = write!(text, "FPS: {}", ctx.fps);
            }
            menu::text_outlined(out, text, 10.0, 24.0, 22.0, WHITE, 0.0);
        }
        if let Some(progress) = frame.story {
            let (cached, text) = &mut self.story_text;
            if *cached != Some(progress) {
                *cached = Some(progress);
                text.clear();
                let (i, n, total) = progress;
                let _ = write!(text, "Semana: {i}/{n}  |  Total: {total}");
            }
            menu::text_outlined(out, text, render::VIRTUAL_W - 12.0, 28.0, 22.0, WHITE, 1.0);
        }
        if let Some((title, subtitle)) = frame.banner {
            render::render_banner(out, title, subtitle);
        }
        if let Some(alpha) = frame.end_fade {
            out.fade(menu::c32(Color::new(0.0, 0.0, 0.0, alpha)));
        }
    }

    /// Painel F1 reescrito nos mesmos `String` (antes: um `Vec` e 7 `String` novos por frame).
    fn write_debug(&mut self, frame: &PlayFrame, ctx: &PlayCtx) {
        let song_ms = frame.song_ms;
        let source = match self.audio.source() {
            ClockSource::Audio => "áudio (kira)",
            ClockSource::Fallback => "fallback (sem .ogg)",
        };
        let voices = if !self.audio.has_voices() {
            "-"
        } else if self.audio.voices_muted() {
            "mutado"
        } else {
            "ok"
        };
        let [l0, l1, l2, l3, l4, l5, l6] = &mut self.debug_text;
        for l in [&mut *l0, &mut *l1, &mut *l2, &mut *l3, &mut *l4, &mut *l5, &mut *l6] {
            l.clear();
        }
        let _ = write!(l0, "{} | {}", self.chart.name, self.label);
        let _ = write!(l1, "relógio: {source} | {song_ms:.0} ms");
        let _ = write!(
            l2,
            "BPM {:.0} | beat {:.2} | speed {:.2}",
            self.conductor.bpm_at(song_ms),
            self.conductor.beat_at(song_ms),
            frame.speed
        );
        let _ = write!(l3, "voices: {voices} | combo {} | FPS {}", self.gameplay.stats.combo, ctx.fps);
        let (sum, n) = self.hit_offset;
        if n == 0 {
            l4.push_str("acerto médio: -");
        } else {
            let avg = sum / n as f64;
            let side = if avg > 0.0 { "cedo" } else { "atrasado" };
            let _ = write!(l4, "acerto médio: {avg:+.0} ms ({side}) em {n} notas");
        }
        let _ = write!(
            l5,
            "stage {} | {} x {} | foco {:?}",
            self.scene.stage.name,
            self.scene.boyfriend.current_anim(),
            self.scene.opponent.current_anim(),
            self.scene.focus
        );
        l6.push_str(if ctx.story.is_some() {
            "Enter: pausar | R: reiniciar | F1: debug | Esc: voltar ao Story Mode"
        } else {
            "Enter: pausar | R: reiniciar | F1: debug | Esc: voltar ao Freeplay"
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chosen_character_replaces_the_chart_one_unless_blocked() {
        let nene = PlayerChoice {
            key: "neneplayer".into(),
            owned: ["nene", "nene-playable", "nene-playable-car"].map(String::from).into(),
            keeps_chart_player: false,
        };
        let run = |p: &PlayerChoice, player: Option<&str>, exists: &dyn Fn(&str) -> bool| {
            let mut c = demo_chart();
            c.player1 = player.map(String::from);
            p.apply(&mut c, exists);
            (player_id(&c), c.player_voice)
        };
        let all = |_: &str| true;
        assert_eq!(run(&nene, Some("bf"), &all), ("nene-playable".into(), Some("bf".into())));
        assert_eq!(run(&nene, None, &all).0, "nene-playable");
        assert_eq!(run(&nene, Some("bf-car"), &all).0, "nene-playable-car");
        assert_eq!(run(&nene, Some("bf"), &|c| c == "nene").0, "nene");
        // Já é dela: o chart manda na versão, e a voz não muda.
        assert_eq!(run(&nene, Some("Nene-Playable-Car"), &all), ("Nene-Playable-Car".into(), None));
        // Sem nenhum asset dela: fica o do chart.
        assert_eq!(run(&nene, Some("bf"), &|_| false), ("bf".into(), None));
        // Bloqueio explícito (`showUnownedChars`).
        let bf = PlayerChoice { key: "bf".into(), owned: vec!["bf".into()], keeps_chart_player: true };
        assert_eq!(run(&bf, Some("nene-playable"), &all).0, "nene-playable");
    }

    #[test]
    fn pick_survives_the_child_process_and_scores_are_separate() {
        let p = SongPick { variation: Some("nene".into()), player: Some(PlayerChoice { key: "n".into(), ..Default::default() }), difficulty: Some("erect".into()) };
        assert_eq!(serde_json::from_str::<SongPick>(&p.to_env()).ok(), Some(p));
        assert_eq!(song_score_id("bopeebo", Some("nene")), "bopeebo-nene");
        assert_eq!(song_score_id("bopeebo", Some("default")), "bopeebo");
        assert_eq!(song_score_id("bopeebo", None), "bopeebo");
    }

    #[test]
    fn scroll_speed_event_changes_the_speed() {
        // Os valores do Tutorial do sky-reborn, com velocidade 2 no chart (100 BPM: 4 steps = 600 ms).
        let chart = |events: &str| {
            let json = format!(r#"{{"scrollSpeed": {{"normal": 2}}, "notes": {{"normal": [{{"t": 0, "d": 0}}]}}, "events": [{events}]}}"#);
            Chart::from_vslice(&json, r#"{"songName": "T", "timeChanges": [{"t": 0, "bpm": 100}], "playData": {"characters": {}}}"#, None).unwrap()
        };
        let at = |c: &Chart, t: f64| scroll_speed_at(&scroll_changes(c), c.speed, t);
        let c = chart(
            r#"{"t": 60000, "e": "ScrollSpeed", "v": {"duration": 4, "strumline": "both", "scroll": 1.2, "ease": "expoIn", "absolute": false}},
               {"t": 70000, "e": "ScrollSpeed", "v": {"scroll": "3", "ease": "INSTANT", "absolute": true}},
               {"t": 80000, "e": "ScrollSpeed", "v": {"scroll": 9, "strumline": "opponent"}}"#,
        );
        assert_eq!((at(&c, 59_999.0), at(&c, 60_600.0), at(&c, 69_999.0), at(&c, 90_000.0)), (2.0, 2.4, 2.4, 3.0));
        let mid = at(&c, 60_300.0);
        assert!(mid > 2.0 && mid < 2.05, "expoIn: quase tudo no fim ({mid})");
        assert_eq!(at(&chart(""), 90_000.0), 2.0);
    }

    /// 1200 BPM: contagem de 200 ms, notas a cada 50 ms (o relógio de fallback é o tempo real).
    fn fast_chart() -> Chart {
        let notes: Vec<String> = (0..16).map(|i| format!("[{},{},0]", 100 + i * 50, i % 8)).collect();
        let json = format!(
            r#"{{"song":{{"song":"Rápida","bpm":1200,"speed":1,"needsVoices":false,"notes":[
                {{"lengthInSteps":16,"mustHitSection":true,"sectionNotes":[{}]}}]}}}}"#,
            notes.join(",")
        );
        Chart::from_json_str(&json).expect("chart")
    }

    fn headless(settings: &Settings) -> PlayState {
        let chart = fast_chart();
        let scene = PlayScene::placeholder(&chart);
        let audio = SongAudio::silent(chart.end_ms() + 2000.0);
        let src = SongSource { chart, audio_dir: PathBuf::from("rápida"), label: "teste".into() };
        PlayState::from_parts(src, Some(Difficulty::Normal), settings, scene, audio)
    }

    fn ctx<'a>(skin: &'a NoteSkin2D, settings: &'a Settings) -> PlayCtx<'a> {
        PlayCtx { skin, settings, story: None, fps: 60, show_debug: false }
    }

    #[test]
    fn back_leaves_before_update() {
        let (settings, skin) = (Settings::default(), NoteSkin2D::fallback());
        let mut s = headless(&settings);
        let mut f = PlayFrame::default();
        let k = KeyFrame { back: true, restart: true, ..Default::default() };
        assert_eq!(s.step(0.016, &k, &ctx(&skin, &settings), &mut f), PlayExit::Back);
        assert!(!f.restarted, "Esc vence o R no mesmo frame");
        assert_eq!(f.exit, PlayExit::Back);
    }

    #[test]
    fn restart_debug_and_pause_flags() {
        let (settings, skin) = (Settings::default(), NoteSkin2D::fallback());
        let c = ctx(&skin, &settings);
        let mut s = headless(&settings);
        let mut f = PlayFrame::default();
        s.hit_offset = (10.0, 2);
        s.step(0.016, &KeyFrame { restart: true, toggle_debug: true, ..Default::default() }, &c, &mut f);
        assert!(f.restarted && f.toggle_debug);
        assert_eq!(s.hit_offset, (0.0, 0));
        assert!(f.song_ms < 0.0, "reinício volta para a contagem");

        // Passa da contagem (200 ms) para o Enter pausar de verdade.
        let start = Instant::now();
        while f.song_ms < 0.0 && start.elapsed().as_secs() < 5 {
            std::thread::sleep(std::time::Duration::from_millis(5));
            s.step(0.005, &KeyFrame::default(), &c, &mut f);
        }
        assert!(f.song_ms >= 0.0);
        s.step(0.016, &KeyFrame { pause: true, ..Default::default() }, &c, &mut f);
        assert!(s.audio.is_paused());
        assert_eq!(f.banner.map(|b| b.0), Some("Pausado"));
        assert!(!f.restarted && !f.toggle_debug);
        s.step(0.016, &KeyFrame { pause: true, ..Default::default() }, &c, &mut f);
        assert!(!s.audio.is_paused() && f.banner.is_none());
    }

    #[test]
    fn a_rival_match_cannot_pause_restart_or_die() {
        let (settings, skin) = (Settings::default(), NoteSkin2D::fallback());
        let c = ctx(&skin, &settings);
        let mut s = headless(&settings);
        let mut f = PlayFrame::default();
        s.start_rival(2000.0);
        s.step(0.016, &KeyFrame { restart: true, pause: true, ..Default::default() }, &c, &mut f);
        assert!(!f.restarted && f.song_ms < -1500.0, "espera o rival: {}", f.song_ms);
        // Atrasado: encurta a contagem, mas não corta.
        s.start_rival(-60_000.0);
        s.gameplay.stats.health = 0.001;
        let start = Instant::now();
        while s.gameplay.stats.misses == 0 && start.elapsed().as_secs() < 5 {
            std::thread::sleep(std::time::Duration::from_millis(5));
            s.step(0.005, &KeyFrame { pause: true, ..Default::default() }, &c, &mut f);
        }
        assert!(!s.audio.is_paused() && !s.gameplay.stats.is_dead() && f.banner.is_none());
        // Quem teria morrido não ganha recorde.
        assert!(!s.save_score(&mut SaveData::default()));
        // O primeiro Esc avisa; o segundo sai; sem o segundo, a chance passa.
        let esc = KeyFrame { back: true, ..Default::default() };
        assert_eq!(s.step(0.016, &esc, &c, &mut f), PlayExit::Stay);
        assert!(s.is_quitting());
        s.step(QUIT_CONFIRM, &KeyFrame::default(), &c, &mut f);
        assert!(!s.is_quitting());
        s.step(0.016, &esc, &c, &mut f);
        assert_eq!(s.step(0.016, &esc, &c, &mut f), PlayExit::Back);
    }

    #[test]
    fn misses_reach_the_scene_and_story_line() {
        let (settings, skin) = (Settings::default(), NoteSkin2D::fallback());
        let run = StoryRun::new("w".into(), vec![PathBuf::from("a"), PathBuf::from("b")], Difficulty::Hard).expect("semana");
        let c = PlayCtx { story: Some(&run), ..ctx(&skin, &settings) };
        let mut s = headless(&settings);
        let mut f = PlayFrame::default();
        let start = Instant::now();
        // Sem apertar nada: as notas passam e viram miss.
        while s.gameplay.stats.misses == 0 && start.elapsed().as_secs() < 5 {
            std::thread::sleep(std::time::Duration::from_millis(5));
            s.step(0.005, &KeyFrame::default(), &c, &mut f);
        }
        assert!(s.gameplay.stats.misses > 0);
        assert!(s.scene.boyfriend.current_anim().ends_with("miss"));
        assert_eq!(f.story.map(|p| (p.0, p.1)), Some((1, 2)));
    }

    #[test]
    fn results_params_and_song_id() {
        let settings = Settings::default();
        let s = headless(&settings);
        let p = s.results_params(true);
        assert!(!p.story_mode && p.new_highscore);
        assert_eq!(p.title, "Rápida");
        assert_eq!(p.character_id, "bf");
        assert_eq!(s.song_id(), "rápida");
    }
}
