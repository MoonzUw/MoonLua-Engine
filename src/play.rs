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

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde::{Deserialize, Serialize};
use macroquad::prelude::{is_key_down, is_key_pressed, Color, KeyCode, WHITE};

use crate::encounter::{Encounter, Flash, Hands};
use crate::cutscene::{Ask, Show};
use crate::dialogue::{Cue, DialogueScreen, SongDialogues};
use crate::video::{SongVideos, VideoScreen};
use crate::audio::{ClockSource, SongAudio, Stems};
use crate::character::CharacterData;
use crate::chart::{Chart, Direction, Side, SongEvent};
use crate::game_over::{DeathPhase, DeathStep, Front, GameOver};
use crate::gfx::{RenderList, TextMetrics, TextureStore};
use crate::pause::{Choice, PauseAction, PauseInfo, PauseMenu};
use crate::mechanics::{ActionKey, Mechanics, Slot, Taps};
use crate::menu;
use crate::noteskin::NoteSkin2D;
use crate::gimmicks::{self, Typed};
use crate::render::{self, PlayfieldFx};
use crate::results::{ResultsParams, Tallies};
use crate::rhythm::{Conductor, GameEvent, Gameplay, Handicap, LaneInput};
use crate::scene::{self, Ease, PlayScene};
use crate::settings::{tr, PlayDetails, SaveData, Settings};
use crate::song::{find_song, Difficulty};
use crate::note_kinds::{Magazine, Spent};
use crate::stage_setup::{Change, Effect, Timed};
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
const DEBUG_LINES: usize = 11;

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

/// [`load_song_pick`] sem nada escolhido no Select (Story, linha de comando). No Story, com a variação de quem joga a semana.
pub fn load_song_from(arg: &Path, difficulty: Option<&str>) -> SongSource {
    load_song_pick(arg, difficulty, &crate::story_mix::pick_for(arg))
}

/// Carrega o chart de `arg` (pasta da música ou `.json`) na variação e com o personagem de `pick`; sem chart, usa o
/// demo.
pub fn load_song_pick(arg: &Path, difficulty: Option<&str>, pick: &SongPick) -> SongSource {
    let ready = PREPARED.with(|p| p.take());
    if let Some(p) = ready.filter(|p| p.arg == arg && p.difficulty.as_deref() == difficulty && p.pick == *pick) {
        return p.src;
    }
    let named = pick.difficulty.as_deref().or(difficulty).map(|d| crate::song::on_disk(arg, d));
    let difficulty = named.as_deref();
    if let Some((chart_path, audio_dir)) = find_song(arg, difficulty, pick.variation.as_deref()) {
        match Chart::from_file_difficulty(&chart_path, difficulty) {
            Ok(mut chart) => {
                let mut audio_dir = audio_dir;
                complete_variant(&mut chart, arg);
                chart.files.opened = Some(Box::new(crate::chart::Opened { arg: arg.to_path_buf(), pick: pick.clone() }));
                chart.files.song = crate::song::folder_of_audio(&audio_dir);
                if chart.files.difficulty.is_none() && chart.codename.is_none() {
                    // Psych e base antiga: a dificuldade é o nome do arquivo, e o áudio dela pode ser próprio.
                    let played = crate::song::file_difficulty(&chart_path, difficulty);
                    if let Some((dir, inst)) = crate::song::difficulty_inst(arg, &played).filter(|_| arg.is_dir()) {
                        audio_dir = dir;
                        chart.files.inst = Some(inst);
                    }
                    chart.files.difficulty = Some(played);
                }
                chart.files.owner = [&chart_path, &audio_dir].into_iter().find_map(|p| Some(crate::assets::mod_owners().get(crate::assets::owner_of(p)?)?.dir.clone()));
                crate::song_cast::apply(&mut chart, &audio_dir);
                if let Some(p) = &pick.player {
                    p.apply(&mut chart, |c| CharacterData::find_json(c).or_else(|| CharacterData::builtin(c)).is_some());
                }
                if arg.is_dir() && let Some(why) = crate::song::missing_inst(arg) {
                    crate::song::warn_once(why);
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
        eprintln!("[chart] WARN música=\"{}\" falta=\"chart\" procurado=\"{}\" ação=\"chart de demonstração\"", arg.display(), crate::song::chart_places(arg));
    }
    SongSource { chart: demo_chart(), audio_dir: arg.to_path_buf(), label: "demo embutido".into() }
}

thread_local! {
    static RIVAL_NEXT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// A próxima música a abrir é uma partida contra outra pessoa: as regras são as padrão, para os dois lados.
pub fn rival_is_next() {
    RIVAL_NEXT.set(true);
}

/// Põe na música as regras escolhidas nas opções. Chame antes de montar a cena.
pub fn set_modifiers(src: &mut SongSource, settings: &Settings) {
    src.chart.files.calm = !settings.flashing_lights;
    src.chart.files.skins = crate::skins::Worn::of(settings);
    src.chart.files.modifiers = if RIVAL_NEXT.take() { Default::default() } else { settings.modifiers.sanitized() };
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
    with_stems(chart, dir, |stems| {
        // O que vai tocar de verdade: é o que resolve um "tocou a música errada".
        if let (Some(inst), voices) = SongAudio::stem_files(dir, chart.needs_voices, stems) {
            let voices: Vec<String> = voices.iter().map(|v| v.display().to_string()).collect();
            let voices = if voices.is_empty() { "nenhuma".to_owned() } else { voices.join("; ") };
            eprintln!("[audio] música=\"{}\" inst=\"{}\" vozes=\"{voices}\"", chart.name, inst.display());
        }
        SongAudio::load_stems(dir, chart.needs_voices, fallback_len, stems)
    })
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
    let owner = |listed: &[String], other: String, role: &str| {
        let exists = |id: &&String| !id.contains('/') && crate::audio::audio_file(dir, &format!("Voices-{id}{suffix}.ogg")).is_some();
        // `vocals_file` do personagem da Psych 0.7.
        let own = crate::character::vocals_file(&other);
        // Cada lado procura o seu: um personagem com voz própria não pode deixar o outro sem o `Voices-Player`/`-Opponent`.
        let role = role.to_owned();
        listed.iter().chain(&own).chain([&other, &role]).find(exists).unwrap_or(&other).clone()
    };
    let (p1, p2) = (owner(&files.player_voices, p1, "Player"), owner(&files.opponent_voices, p2, "Opponent"));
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
    /// Enter: abre a pausa, e nela confirma.
    pub pause: bool,
    /// Esc ou Backspace: abre a pausa, e nela volta. Num vídeo e numa cena do script, pula; numa conversa, no Game Over e numa
    /// partida Rival, sai da música.
    pub back: bool,
    /// Teclas que podem ser as da esquiva e do ataque: as opções dizem quais são.
    pub taps: Taps,
    /// Letras digitadas, para as mecânicas que pedem uma palavra.
    pub typed: Typed,
    /// O teclado para os scripts do mod, que só recebem o que perguntam ([`crate::script_keys`]).
    pub script: crate::script_keys::Taps,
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
        let mut taps = Taps::default();
        for k in ActionKey::ALL.into_iter().filter(|k| is_key_pressed(k.macroquad())) {
            taps.add(k);
        }
        let mut typed = Typed::default();
        while let Some(c) = macroquad::prelude::get_char_pressed() {
            typed.push(c);
        }
        Self {
            lanes,
            taps,
            typed,
            script: crate::script_keys::from_macroquad(),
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
    /// O menu de pausa está aberto ([`crate::pause`]).
    pub paused: bool,
    /// `(título, subtítulo)` por cima do HUD: Game Over.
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
        if ev.kind == "Change Scroll Speed" {
            // Psych: multiplicador e segundos (vazios = 1 e 0).
            let (v1, v2) = crate::lua_runtime::event_values(ev);
            let num = |s: &str, empty: f64| s.trim().parse::<f64>().ok().filter(|n| n.is_finite()).unwrap_or(empty);
            let to = chart.speed * num(&v1, 1.0);
            return (to > 0.0).then(|| ScrollChange { start_ms: ev.time_ms, duration_ms: num(&v2, 0.0).max(0.0) * 1000.0, to, ease: Ease::Linear });
        }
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
    chart.events.iter().filter(|e| ["ScrollSpeed", "Change Scroll Speed"].contains(&e.kind.as_str())).filter_map(change).collect()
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

/// Uma nota de `kind` passou: gasta a munição dela e põe em `out` o que isso faz. `false` = o tipo não tem munição.
fn spend_ammo(ammo: &mut Magazine, scene: &PlayScene, kind: &str, song: &str, song_ms: f64, out: &mut Vec<Effect>) -> bool {
    if !ammo.has(kind) {
        return false;
    }
    match ammo.spend(kind, song, song_ms) {
        Some(Spent::Over) => out.push(Effect::Kill),
        Some(Spent::Left(left)) => {
            // O sprite do cenário que mostra as balas, se ele tem um.
            let props = scene.stage.data.setup.as_ref().map(|s| &s.props[..]).unwrap_or_default();
            if let Some((image, anim)) = scene.notes.ammo_look(kind, left)
                && let Some(i) = props.iter().position(|p| p.image == image && p.anims.iter().any(|a| a.0 == anim))
            {
                out.push(Effect::Look(Change::PropPlay(i, anim, 0)));
            }
        }
        None => {}
    }
    true
}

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
    /// O multiplicador do nível de mecânica já entrou na pontuação.
    scored: bool,
    /// Vezes que um script já fez a música voltar.
    pub loops: u32,
    /// Segundos do fade para preto antes da tela de resultados.
    pub ending: Option<f32>,
    /// O jogador morreu: a tela de Game Over ([`crate::game_over`]).
    over: Option<GameOver>,
    /// Partida contra outra pessoa ([`start_rival`](Self::start_rival)).
    rival: Option<RivalRules>,
    /// Vídeo antes ou depois da música (Story Mode).
    video: VideoScreen,
    /// Foi a cena do script que pediu o vídeo; `true` = o do fim.
    show_video: Option<bool>,
    /// Esquiva e ataque desta partida, e os efeitos que saem num quadro.
    mechanics: Mechanics,
    struck: Vec<Timed>,
    /// Balas que restam dos tipos de nota com munição, e o texto delas.
    ammo: Magazine,
    ammo_text: String,
    rings: crate::rings::Rings,
    /// O que as mecânicas de [`Encounter`] fizeram neste quadro, e o tempo da música no último passo delas.
    met: Vec<Effect>,
    met_ms: f64,
    /// Sons dos efeitos, já procurados.
    move_sounds: HashMap<String, Option<PathBuf>>,
    /// Conversa antes ou depois da música.
    talk: DialogueScreen,
    /// Conversas que faltam: a de antes (depois do vídeo) e a de depois.
    cues: [Option<Cue>; 2],
    /// A próxima música da semana já começou a carregar.
    next_prepared: bool,
    /// Um script mandou fechar o jogo depois de um vídeo de derrota.
    quit: bool,
    pause: PauseMenu,
    /// Modo treino: a vida não acaba. Uma partida em que ele esteve ligado não vale recorde.
    practice: bool,
    practiced: bool,
    /// Vezes que se morreu nesta música, desde que ela foi aberta.
    deaths: u32,
    /// As opções mudadas na pausa, enquanto quem chama ainda tem as antigas.
    own: Option<Settings>,
    /// A dificuldade escolhida na pausa: quem montou a cena num store a abre ([`take_change`](Self::take_change)).
    change: Option<Choice>,
    /// A saída, à espera dos adesivos.
    leaving: crate::stickers::Gate<()>,
    /// Vídeo que falta tocar no fim.
    outro: Option<PathBuf>,
    /// O vídeo do fim já passou: sai sem mostrar a cena de novo.
    after_outro: bool,
    /// Ícones carregados no painter global do macroquad ([`PlayState::new`]): o `Drop` os devolve lá.
    global_icons: bool,
    events: Vec<GameEvent>,
    sounds: Vec<PathBuf>,
    overlay: crate::debug_overlay::DebugOverlay,
    overlay_at: Instant,
    story_text: (Option<StoryProgress>, String),
    debug_text: [String; DEBUG_LINES],
}

impl Drop for PlayState {
    /// Os ícones de vida são texturas do painter do contrato (não se liberam sozinhas como um `Texture2D`):
    /// devolve ao trocar de música / sair do gameplay, para não acumular slots a cada partida.
    fn drop(&mut self) {
        if self.global_icons {
            let (icons, show, acts) = (&mut self.scene.icons, &mut self.scene.show, &mut self.scene.acts);
            let (video, talk, pause) = (&mut self.video, &mut self.talk, &mut self.pause);
            let _ = crate::gfx::mq::with_global(|p| {
                pause.release(p);
                icons.release(p);
                video.release(p);
                show.iter_mut().chain(acts).for_each(|s| s.release(p));
                talk.release(p, true);
            });
        }
    }
}

impl PlayState {
    /// Carrega áudio e cena (painter global do macroquad: precisa da janela) e começa a contagem.
    pub fn new(src: SongSource, difficulty: Option<Difficulty>, settings: &Settings) -> Self {
        let mut src = src;
        // A pausa da música anterior pode ter mudado as opções.
        let own = crate::settings::handed(settings);
        let settings = own.as_ref().unwrap_or(settings);
        set_modifiers(&mut src, settings);
        // O áudio decodifica nas outras threads enquanto esta monta a cena.
        preload_song(&src);
        let scene = PlayScene::load(&src.chart);
        let audio = load_audio(&src.chart, &src.audio_dir);
        for w in audio.warnings() {
            eprintln!("[audio] WARN: {w}");
        }
        crate::preload::end();
        let mut s = Self::from_parts(src, difficulty, settings, scene, audio);
        s.global_icons = true;
        s.own = own;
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
            scored: false,
            loops: 0,
            ending: None,
            over: None,
            rival: None,
            video: VideoScreen::default(),
            show_video: None,
            mechanics: Mechanics::default(),
            struck: Vec::new(),
            ammo: Magazine::default(),
            ammo_text: String::new(),
            rings: Default::default(),
            met: Vec::new(),
            met_ms: 0.0,
            move_sounds: HashMap::new(),
            talk: DialogueScreen::default(),
            cues: [None, None],
            next_prepared: false,
            quit: false,
            pause: PauseMenu::default(),
            practice: false,
            practiced: false,
            deaths: 0,
            own: None,
            change: None,
            leaving: Default::default(),
            outro: None,
            after_outro: false,
            global_icons: false,
            events: Vec::with_capacity(32),
            sounds: Vec::with_capacity(8),
            overlay: Default::default(),
            overlay_at: Instant::now(),
            story_text: (None, String::with_capacity(64)),
            debug_text: std::array::from_fn(|_| String::with_capacity(160)),
        };
        if let Some(song) = &s.chart.files.song {
            crate::stickers::about_song(song, s.chart.variation.as_deref(), s.chart.player1.as_deref());
        }
        s.start_gameplay();
        s.apply_settings(settings);
        s.open_acts();
        let lead_in = s.conductor.crochet_at(0.0) * COUNTDOWN_BEATS;
        s.audio.start(lead_in);
        s
    }

    /// Notas do começo, com as regras dos tipos delas e as da partida.
    fn start_gameplay(&mut self) {
        self.gameplay = Gameplay::new(&self.chart);
        let m = self.chart.files.modifiers;
        self.scene.notes.mark(&mut self.gameplay, m.special_notes);
        self.gameplay.stats.handicap =
            Handicap { gain: m.health_gain.into(), loss: m.health_loss.into(), no_fail: m.no_fail || self.practice, sudden_death: m.sudden_death && !self.practice, ..Default::default() };
        self.practiced = self.practice;
        self.scored = false;
        self.ammo = if m.special_notes { self.scene.notes.magazine() } else { Magazine::default() };
        self.write_ammo();
        self.rings = Default::default();
    }

    /// Munição na tela, refeita só quando muda.
    /// Com anéis, a vida fica onde estava (`before`) e só acaba num erro sem nenhum.
    fn count_rings(&mut self, song_ms: f64, before: f64) {
        use crate::rings::Blow;
        let Some(rules) = &self.scene.rings else { return };
        let mut health = before;
        for ev in &self.events {
            let blow = match ev {
                GameEvent::PlayerHit { .. } if crate::note_anims::kind_of(&self.gameplay, ev, song_ms) == Some(rules.note.as_str()) => {
                    self.rings.gain();
                    self.met.push(Effect::Sound(format!("sounds/{}.ogg", rules.hit_sound), 1.0));
                    continue;
                }
                GameEvent::PlayerMiss { .. } | GameEvent::SustainDropped { .. } => self.rings.blow(song_ms, rules.safe_ms, false),
                GameEvent::GhostMiss { .. } => self.rings.blow(song_ms, rules.safe_ms, true),
                _ => continue,
            };
            match blow {
                Blow::Safe => {}
                Blow::Over => health = 0.0,
                Blow::Lost => {
                    self.met.push(Effect::Sound(format!("sounds/{}.ogg", rules.loss_sound), 1.0));
                    self.scene.boyfriend.special(&rules.anim);
                }
            }
        }
        self.gameplay.stats.health = health;
        self.scene.boyfriend.alpha = self.rings.blink(song_ms);
    }

    fn write_ammo(&mut self) {
        self.ammo_text.clear();
        for r in self.ammo.rounds() {
            let sep = if self.ammo_text.is_empty() { "" } else { "  " };
            let _ = write!(self.ammo_text, "{sep}{} {}/{}", tr("MUNICAO", "AMMO"), r.left, r.limit);
        }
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
            None => self.custom_difficulty = Some(crate::song::canonical(played)),
        }
        self
    }

    /// Devolve as texturas da cena (stage, personagens e ícones) ao `store` de onde vieram
    /// (só para cenas de [`from_parts`](Self::from_parts) com `PlayScene::load_with`).
    pub fn release(&mut self, store: &mut dyn TextureStore) {
        self.pause.release(store);
        for s in [&mut self.scene.show, &mut self.scene.acts].into_iter().flatten() {
            s.release(store);
        }
        self.scene.release(store);
        self.video.release(store);
        self.talk.release(store, true);
        store.flush();
    }

    /// Story Mode: os vídeos que o script da música toca antes e depois dela, e a cena que ele monta ([`crate::cutscene`]). A contagem
    /// espera os de antes acabarem.
    pub fn with_story_videos(mut self) -> Self {
        if let Some(acts) = &mut self.scene.acts {
            acts.in_story();
        }
        if self.open_show() {
            return self;
        }
        let videos = self.chart.files.song.as_deref().map(|s| SongVideos::of_song(s, self.chart.variation.as_deref())).unwrap_or_default();
        self.outro = videos.outro;
        let playing = videos.intro.is_some_and(|p| self.video.cutscene(&p));
        self.find_dialogues(true, !playing);
        self
    }

    /// `true` = o script monta as próprias cenas: os vídeos dele também são ela que pede.
    fn open_show(&mut self) -> bool {
        let Some(song) = self.chart.files.song.clone() else { return false };
        let difficulty = self.custom_difficulty.clone().unwrap_or_else(|| self.difficulty.unwrap_or_default().as_str().into());
        let audio = &mut self.audio;
        let opened = Show::open(&mut self.scene, &mut |d| audio.play_clip(d), &song, self.chart.variation.as_deref(), &difficulty);
        let Some((show, ask)) = opened else { return false };
        self.scene.show = Some(show);
        self.obey(ask);
        true
    }

    /// Os scripts do mod que rodam com a música ([`Show::perform`]), se ela tem algum.
    fn open_acts(&mut self) {
        let difficulty = self.custom_difficulty.clone().unwrap_or_else(|| self.difficulty.unwrap_or_default().as_str().into());
        let audio = &mut self.audio;
        self.scene.acts = Show::perform(&mut self.scene, &mut |d| audio.play_clip(d), &self.chart, &difficulty);
    }

    /// Chama os scripts que rodam com a música, com o resto da partida à mão.
    fn with_acts(&mut self, f: impl FnOnce(&mut Show, &mut PlayScene, &mut SongAudio, &Chart)) {
        if let Some(mut acts) = self.scene.acts.take() {
            f(&mut acts, &mut self.scene, &mut self.audio, &self.chart);
            self.scene.acts = Some(acts);
        }
    }

    /// Chama a cena com o resto da partida à mão e faz o que ela pedir. `None` = não há cena.
    fn with_show<R>(&mut self, f: impl FnOnce(&mut Show, &mut PlayScene, &mut SongAudio) -> R) -> Option<R> {
        let mut show = self.scene.show.take()?;
        let r = f(&mut show, &mut self.scene, &mut self.audio);
        self.scene.show = Some(show);
        Some(r)
    }

    /// `true` = a cena do fim acabou, e a música com ela.
    fn obey(&mut self, ask: Ask) -> bool {
        if let Some((file, ending)) = ask.video {
            if self.video.cutscene(&file) {
                self.show_video = Some(ending);
            } else if let Some(next) = self.with_show(|s, scene, audio| s.video_over(ending, scene, &mut |d| audio.play_clip(d))) {
                return self.obey(next);
            }
        }
        if let Some(now) = ask.countdown {
            self.audio.start(if now { 0.0 } else { self.conductor.crochet_at(0.0) * COUNTDOWN_BEATS });
        }
        ask.end
    }

    /// Um frame da cena do script. Enter passa a fala; Esc pula.
    fn step_show(&mut self, dt: f32, input: &KeyFrame, out: &mut PlayFrame) -> PlayExit {
        out.toggle_debug = input.toggle_debug;
        out.talking = true;
        out.speed = self.chart.speed;
        let outro = self.scene.show.as_ref().is_some_and(|s| s.is_outro());
        out.song_ms = if outro { self.audio.position_ms() } else { -self.conductor.crochet_at(0.0) * COUNTDOWN_BEATS };
        self.scene.idle(dt.min(0.1), &self.chart, &self.conductor);
        let keys = [input.pause, input.back];
        let ask = self.with_show(|s, scene, audio| s.tick(dt, keys, -1.0, scene, &mut |d| audio.play_clip(d))).unwrap_or_default();
        if self.obey(ask) {
            out.exit = PlayExit::Finished;
        }
        out.exit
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
        if self.scene.stream(store, self.over.is_some()) {
            // O relógio não anda enquanto a cena espera a placa.
            self.audio.start(self.conductor.crochet_at(0.0) * COUNTDOWN_BEATS);
        }
        if self.pause.is_open() && !self.audio.is_paused() {
            // A contagem recomeçou por baixo da pausa.
            self.audio.toggle_pause();
        }
        self.pause.sync(store, self.audio.is_audible());
        self.scene.stage.sync_clips(store);
        for show in [&mut self.scene.show, &mut self.scene.acts].into_iter().flatten() {
            show.sync(1.0 / 60.0, store);
        }
        self.talk.release(store, false);
        self.talk.sync(store);
    }

    /// Um frame de cutscene. Enter e Esc pulam.
    fn step_video(&mut self, dt: f32, input: &KeyFrame, out: &mut PlayFrame) -> PlayExit {
        out.song_ms = self.audio.position_ms();
        let audio = &mut self.audio;
        if !self.video.update(dt, input.pause || input.back, |d| audio.play_clip(d)) {
            if let Some(ending) = self.show_video.take() {
                let ask = self.with_show(|s, scene, audio| s.video_over(ending, scene, &mut |d| audio.play_clip(d))).unwrap_or_default();
                if self.obey(ask) {
                    self.after_outro = true;
                    out.exit = PlayExit::Finished;
                }
                return out.exit;
            }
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
        self.fx.effects = settings.note_effects;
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
        let folder = crate::song::folder_of_audio(&self.audio_dir).unwrap_or_default();
        song_score_id(&folder, self.chart.variation.as_deref())
    }

    /// Contagem da partida para a tela de resultados.
    pub fn tallies(&self) -> Tallies {
        Tallies::from_stats(&self.gameplay.stats, self.gameplay.notes.iter().filter(|n| n.note.side == Side::Player && !n.traits.avoid).count() as u32)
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
        // Os menus do mod pagam qualquer partida que chega ao fim, com ajuda ou sem.
        if let Some(c) = self.chart.codename.as_ref().filter(|_| save.is_live() && self.rival.is_none()) {
            let dir = crate::assets::find_song_dir(&crate::assets::songs_dir(), &c.folder);
            crate::mod_hub::data::song_finished(&dir, self.gameplay.stats.codename_accuracy().unwrap_or(0.0));
        }
        if self.practiced || self.rival.is_some_and(|r| r.failed) || !self.chart.files.modifiers.ranked() {
            crate::save::played_with_help();
            return false;
        }
        let Some(name) = self.custom_difficulty.as_deref().or(self.difficulty.map(Difficulty::as_str)) else { return false };
        let stats = &self.gameplay.stats;
        // Toda partida, não só recorde: o site tem placares por dia, semana e mês. Só entra numa fila.
        let full_combo = stats.misses == 0 && stats.total_judged() > 0;
        crate::newgrounds::song_finished(&self.song_id(), name, stats.score, full_combo);
        let details = PlayDetails { accuracy: stats.accuracy(), misses: stats.misses };
        let song = self.song_id();
        let rank = crate::results::Rank::calculate(&self.tallies());
        save.submit_song_play(crate::save::Play {
            song: &song,
            difficulty: name,
            score: stats.score,
            details: Some(details),
            rank: Some(rank.id().into()),
            chart: Some(crate::save::chart_print(&self.chart)),
        })
    }

    /// Recomeça a música sem recarregar texturas do stage/personagens.
    pub fn restart(&mut self, settings: &Settings) {
        // Antes do áudio: a música do Game Over para na mesma saída em que tocava.
        self.over = None;
        self.quit = false;
        self.video.cancel();
        self.talk.cancel();
        self.show_video = None;
        self.with_show(|s, scene, _| s.retry(scene));
        self.mechanics.reset();
        self.struck.clear();
        self.met.clear();
        self.events.clear();
        self.sounds.clear();
        self.audio = load_audio(&self.chart, &self.audio_dir);
        self.start_gameplay();
        self.fx = PlayfieldFx::default();
        self.hit_offset = (0.0, 0);
        self.score_saved = false;
        self.ending = None;
        self.loops = 0;
        self.scene.reset();
        self.apply_settings(settings);
        self.with_acts(|s, scene, audio, _| s.perform_again(scene, &mut |d| audio.play_clip(d)));
        let lead_in = self.conductor.crochet_at(0.0) * COUNTDOWN_BEATS;
        self.audio.start(lead_in);
    }

    /// Um script do mod pode fazer a música voltar outra vez? Numa partida Online, os dois jogam a mesma música até o fim.
    fn may_loop(&self) -> bool {
        self.rival.is_none() && self.over.is_none() && self.scene.loop_limit.is_none_or(|n| self.loops < n)
    }

    /// A música volta para `to_ms` com as notas de novo; os pontos, a vida e a munição continuam.
    fn loop_song(&mut self, to_ms: f64, settings: &Settings) {
        self.loops += 1;
        let (stats, ammo, rings) = (self.gameplay.stats.clone(), std::mem::take(&mut self.ammo), std::mem::take(&mut self.rings));
        let practiced = self.practiced;
        self.start_gameplay();
        self.practiced |= practiced;
        (self.gameplay.stats, self.ammo, self.rings) = (stats, ammo, rings);
        self.write_ammo();
        for n in self.gameplay.notes.iter_mut().take_while(|n| n.note.time_ms < to_ms) {
            n.state = crate::rhythm::NoteState::Done;
        }
        self.mechanics.reset();
        self.struck.clear();
        self.met.clear();
        self.events.clear();
        self.ending = None;
        self.audio.rewind(to_ms);
        self.scene.come_back(to_ms, &self.chart);
        self.apply_settings(settings);
        self.gameplay.take_sides(self.scene.hands);
        if self.loops == 1 {
            eprintln!("[codename] música=\"{}\" ação=\"o script do mod a fez recomeçar; Esc sai\"", self.chart.name);
        }
    }

    /// As opções mudadas na pausa, para quem as guarda. Daqui em diante valem as que vierem de fora.
    pub fn take_settings(&mut self) -> Option<Settings> {
        self.own.take()
    }

    /// A dificuldade escolhida na pausa: quem montou a cena num store devolve as texturas e abre [`changed_song`](Self::changed_song).
    pub fn take_change(&mut self) -> Option<Choice> {
        self.change.take()
    }

    /// A mesma música em `choice`, e o que se pediu para a abrir. `None` = ela não veio de uma pasta.
    pub fn changed_song(&self, choice: &Choice) -> Option<(SongSource, Option<Difficulty>, SongPick)> {
        let opened = self.chart.files.opened.as_ref()?;
        let difficulty = Difficulty::parse(&choice.difficulty);
        let src = load_song_pick(&opened.arg, Some(&choice.difficulty), &choice.pick);
        Some((src, difficulty.or(self.difficulty), choice.pick.clone()))
    }

    /// Leva para `next`, a mesma música noutra dificuldade, o que é da visita e não da partida.
    pub fn carry_to(&self, next: &mut Self) {
        next.deaths = self.deaths;
        next.set_practice(self.practice);
        next.practiced = self.practice;
    }

    /// Modo treino.
    pub fn is_practice(&self) -> bool {
        self.practice
    }

    pub fn pause_menu(&self) -> &PauseMenu {
        &self.pause
    }

    fn set_practice(&mut self, on: bool) {
        self.practice = on;
        self.practiced |= on;
        let m = self.chart.files.modifiers;
        let h = &mut self.gameplay.stats.handicap;
        (h.no_fail, h.sudden_death) = (m.no_fail || on || self.scene.immortal, m.sudden_death && !on);
    }

    /// O nome da dificuldade desta partida.
    fn difficulty_name(&self) -> String {
        let played = self.custom_difficulty.as_deref().or(self.chart.files.difficulty.as_deref()).or(self.difficulty.map(Difficulty::as_str));
        played.map(crate::song::difficulty_label).unwrap_or_default()
    }

    fn pause_info(&self, story: bool) -> PauseInfo {
        let playing = self.custom_difficulty.as_deref().or(self.chart.files.difficulty.as_deref()).or(self.difficulty.map(Difficulty::as_str));
        let playing = playing.map(crate::song::canonical).unwrap_or_default();
        // Um chart solto (`caminho/x.json`) é o que é: não há outra dificuldade para procurar.
        let opened = self.chart.files.opened.as_ref().filter(|o| o.arg.is_dir());
        let choices: Vec<Choice> = opened.map_or_else(Vec::new, |o| {
            let of = |(difficulty, variation): (String, Option<String>)| Choice {
                label: crate::song::difficulty_label(&difficulty),
                pick: SongPick { variation, difficulty: Some(difficulty.clone()).filter(|d| Difficulty::parse(d).is_none()), ..o.pick.clone() },
                difficulty,
            };
            crate::song::difficulty_choices(&o.arg, self.chart.variation.as_deref().or(o.pick.variation.as_deref())).into_iter().map(of).collect()
        });
        let locked = if story {
            Some(tr("Numa semana, a dificuldade e a escolhida no Story Mode.", "In a week, the difficulty is the one picked in Story Mode."))
        } else if choices.iter().all(|c| c.difficulty == playing) {
            Some(tr("Esta musica so tem esta dificuldade.", "This song has no other difficulty."))
        } else {
            None
        };
        PauseInfo {
            song: self.chart.name.clone(),
            artist: self.chart.artist.clone(),
            difficulty: self.difficulty_name(),
            deaths: self.deaths,
            practice: self.practice,
            current: choices.iter().position(|c| c.difficulty == playing).unwrap_or(0),
            choices,
            locked,
        }
    }

    /// Para a partida e abre o menu.
    fn open_pause(&mut self, ctx: &PlayCtx) {
        if !self.audio.is_paused() {
            self.audio.toggle_pause();
        }
        let info = self.pause_info(ctx.story.is_some());
        self.pause.open(info, ctx.settings);
    }

    fn close_pause(&mut self) {
        self.pause.close();
        if self.audio.is_paused() {
            self.audio.toggle_pause();
        }
    }

    /// Um frame com o menu de pausa aberto: só ele anda. Notas, cena, scripts e efeitos ficam como estavam.
    fn step_paused(&mut self, dt: f32, input: &KeyFrame, ctx: &PlayCtx, outside: &Settings, out: &mut PlayFrame) -> PlayExit {
        out.toggle_debug = input.toggle_debug;
        if let Some(p) = &mut self.scene.pause {
            p.tick(dt);
        }
        self.pause.follow(ctx.settings);
        let action = self.pause.step(dt, input);
        if let Some(new) = self.pause.take_changes() {
            self.apply_settings(&new);
            if self.global_icons {
                // O laço do macroquad só empresta as dele: vão por fora.
                crate::settings::hand_over(outside, &new);
                new.save();
            }
            self.own = Some(new);
        }
        match action {
            PauseAction::Stay => {}
            PauseAction::Resume => self.close_pause(),
            PauseAction::Restart => {
                self.pause.close();
                out.restarted = true;
                let settings = self.own.clone();
                self.restart(settings.as_ref().unwrap_or(ctx.settings));
            }
            PauseAction::TogglePractice => {
                self.set_practice(!self.practice);
                self.pause.set_practice(self.practice);
            }
            PauseAction::Change(choice) => {
                self.pause.close();
                if self.global_icons {
                    out.restarted = true;
                    self.reopen(&choice, outside);
                } else {
                    self.change = Some(choice);
                }
            }
            PauseAction::Exit => {
                self.pause.close();
                out.exit = PlayExit::Back;
                return out.exit;
            }
        }
        let offset = self.own.as_ref().unwrap_or(ctx.settings).offset_ms;
        out.song_ms = self.audio.position_ms() - f64::from(offset);
        out.speed = self.own.as_ref().unwrap_or(ctx.settings).speed_for(scroll_speed_at(&self.scroll, self.chart.speed, out.song_ms));
        out.paused = self.pause.is_open() || self.change.is_some();
        out.story = ctx.story.map(|run| (run.index + 1, run.songs.len(), run.score + self.gameplay.stats.score));
        out.exit
    }

    /// Troca esta partida pela mesma música noutra dificuldade, no painter global do macroquad.
    fn reopen(&mut self, choice: &Choice, settings: &Settings) {
        let Some((src, difficulty, pick)) = self.changed_song(choice) else { return };
        // A cena de agora sai da placa antes de a outra entrar.
        let hollow = || {
            let chart = demo_chart();
            let scene = PlayScene::placeholder(&chart);
            Self::from_parts(SongSource { chart, audio_dir: PathBuf::new(), label: String::new() }, None, settings, scene, SongAudio::silent(1.0))
        };
        let old = std::mem::replace(self, hollow());
        let mut visit = hollow();
        old.carry_to(&mut visit);
        drop(old);
        *self = Self::new(src, difficulty, settings).with_pick(&pick);
        visit.carry_to(self);
    }

    /// Lógica de um frame (`dt` em segundos, sem limite: o fade do fim conta o tempo real). Preenche `out` e
    /// devolve o mesmo [`PlayExit`] que fica em `out.exit`. Com [`PlayExit::Back`] o frame não deve ser desenhado
    /// (a música acabou de ser abandonada).
    ///
    /// Ao sair, a transição por adesivos cobre primeiro a música parada, e só então vem o [`PlayExit::Back`].
    pub fn step(&mut self, dt: f32, input: &KeyFrame, ctx: &PlayCtx, out: &mut PlayFrame) -> PlayExit {
        if let Some(click) = crate::stickers::take_click() {
            self.audio.play_clip(click);
        }
        if let Some(go) = self.leaving.poll() {
            return self.step_leaving(go.is_some(), ctx, out);
        }
        let exit = self.step_live(dt, input, ctx, out);
        // Na partida Rival a sala não espera.
        if exit == PlayExit::Back && self.rival.is_none() && self.leaving.hold(()).is_none() {
            return self.step_leaving(false, ctx, out);
        }
        exit
    }

    /// Tudo parado, como estava, até a tela ficar coberta.
    fn step_leaving(&mut self, covered: bool, ctx: &PlayCtx, out: &mut PlayFrame) -> PlayExit {
        if !self.audio.is_paused() {
            self.audio.toggle_pause();
        }
        let settings = self.own.as_ref().unwrap_or(ctx.settings);
        let song_ms = self.audio.position_ms() - f64::from(settings.offset_ms);
        *out = PlayFrame {
            exit: if covered { PlayExit::Back } else { PlayExit::Stay },
            song_ms,
            speed: settings.speed_for(scroll_speed_at(&self.scroll, self.chart.speed, song_ms)),
            end_fade: self.over.as_ref().map(|o| o.fade(&self.scene)).filter(|f| *f > 0.0),
            talking: self.talk.is_playing(),
            story: ctx.story.map(|run| (run.index + 1, run.songs.len(), run.score + self.gameplay.stats.score)),
            ..PlayFrame::default()
        };
        out.exit
    }

    fn step_live(&mut self, dt: f32, input: &KeyFrame, ctx: &PlayCtx, out: &mut PlayFrame) -> PlayExit {
        // As opções mudadas na pausa valem mais que as de quem chama, até ele as levar.
        let own = self.own.take();
        let exit = self.step_with(dt, input, &PlayCtx { settings: own.as_ref().unwrap_or(ctx.settings), ..*ctx }, ctx, out);
        if self.own.is_none() {
            self.own = own;
        }
        exit
    }

    /// `outside`: o que quem chama passou, com as opções dele.
    fn step_with(&mut self, dt: f32, input: &KeyFrame, ctx: &PlayCtx, outside: &PlayCtx, out: &mut PlayFrame) -> PlayExit {
        *out = PlayFrame::default();
        if let Some(acts) = &mut self.scene.acts {
            acts.pause_sounds(self.pause.is_open());
        }
        if self.pause.is_open() {
            return self.step_paused(dt, input, ctx, outside.settings, out);
        }
        if self.over.is_some() && (self.video.is_playing() || self.talk.is_playing()) {
            return self.step_over_front(dt, input, out);
        }
        if self.video.is_playing() {
            return self.step_video(dt, input, out);
        }
        if self.talk.is_playing() {
            return self.step_talk(dt, input, out);
        }
        if self.scene.show.as_ref().is_some_and(|s| s.blocks()) {
            return self.step_show(dt, input, out);
        }
        if let Some(r) = &mut self.rival {
            r.quitting = (r.quitting - dt).max(0.0);
        }
        let solo = self.rival.is_none();
        // Na partida Rival o primeiro Esc só avisa: um toque errado não entrega a vitória.
        let armed = self.rival.is_none_or(|r| r.quitting > 0.0);
        if let Some(r) = self.rival.as_mut().filter(|_| input.back && !armed) {
            r.quitting = QUIT_CONFIRM;
        }
        let pauses = (input.back || input.pause && !input.restart) && solo && self.over.is_none() && self.ending.is_none() && !self.gameplay.stats.is_dead();
        if pauses {
            self.open_pause(ctx);
            // O toque que a abriu não escolhe nada nela.
            return self.step_paused(0.0, &KeyFrame { toggle_debug: input.toggle_debug, ..KeyFrame::default() }, ctx, outside.settings, out);
        }
        if self.ending.is_none() && input.back && armed {
            out.exit = PlayExit::Back;
            return PlayExit::Back;
        }
        if self.over.is_some() {
            if self.step_game_over(dt, input, out) {
                return out.exit;
            }
            out.restarted = true;
            self.restart(ctx.settings);
        } else if input.restart && solo && self.ending.is_none() && !self.is_typing() {
            out.restarted = true;
            self.restart(ctx.settings);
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
            // Com o coração na arena, as teclas das notas o movem: apertar sem nota não é erro.
            let (ghost, health) = (self.gameplay.ghost_tapping, self.gameplay.stats.health);
            // Digitando, uma letra que também é seta não é um erro.
            self.gameplay.ghost_tapping |= self.is_typing();
            self.gameplay.ghost_tapping |= self.scene.encounter.as_ref().is_some_and(Encounter::in_arena);
            self.gameplay.update_into(song_ms, &lanes, &mut self.events);
            self.gameplay.ghost_tapping = ghost;
            if self.scene.encounter.as_ref().is_some_and(Encounter::stops_healing) {
                self.gameplay.stats.health = self.gameplay.stats.health.min(health);
            }
            let cast = self.scene.encounter_cast();
            let mut shot = false;
            for (i, ev) in self.events.iter().enumerate() {
                let usual = if matches!(ev, GameEvent::OpponentHit { .. }) { Side::Opponent } else { Side::Player };
                let side = self.gameplay.side_of(i).unwrap_or(usual);
                if ev.mutes_voices() {
                    self.audio.set_voices_muted(true);
                } else if ev.unmutes_voices() {
                    self.audio.set_voices_muted(false);
                }
                if let GameEvent::PlayerHit { diff_ms, .. } = ev {
                    self.hit_offset.0 += diff_ms;
                    self.hit_offset.1 += 1;
                }
                self.fx.on_event_at(ev, side);
                let kind = crate::note_anims::kind_on(&self.gameplay, ev, side, song_ms);
                // Com munição, quem pune a nota perdida é a contagem, não a vida extra que ela tiraria.
                let counted = matches!(ev, GameEvent::PlayerMiss { .. })
                    && kind.is_some_and(|k| spend_ammo(&mut self.ammo, &self.scene, k, &self.chart.name, song_ms, &mut self.met));
                shot |= counted;
                if let Some(rule) = kind.and_then(|k| self.scene.notes.rule(k)) {
                    // Uma nota que enche a carta já toca o som dela.
                    let charges = self.scene.encounter.as_ref().and_then(|e| e.rules.charge.as_ref()).is_some_and(|c| kind.is_some_and(|k| c.kinds.contains_key(k)));
                    match ev {
                        GameEvent::PlayerHit { .. } | GameEvent::TrapHit { .. } => {
                            self.met.extend(rule.hit.iter().filter(|e| !(charges && matches!(e, Effect::Sound(..)))).cloned());
                            if rule.harm != Default::default() {
                                match &mut self.scene.encounter {
                                    Some(e) => e.hurt(&rule.harm, 1.0, song_ms, &mut self.met),
                                    None => crate::note_kinds::harm_alone(&rule.harm, &mut self.met),
                                }
                            }
                        }
                        GameEvent::PlayerMiss { .. } => {
                            let from = self.met.len();
                            self.met.extend(rule.miss.iter().cloned());
                            if rule.miss_harm != Default::default() {
                                match &mut self.scene.encounter {
                                    Some(e) => e.hurt(&rule.miss_harm, 1.0, song_ms, &mut self.met),
                                    None => crate::note_kinds::harm_alone(&rule.miss_harm, &mut self.met),
                                }
                            }
                            if counted {
                                let mut i = 0;
                                self.met.retain(|e| {
                                    i += 1;
                                    i <= from || !matches!(e, Effect::Health(_))
                                });
                            }
                        }
                        _ => {}
                    }
                }
                if let Some(e) = &mut self.scene.encounter {
                    e.on_note(ev, kind, song_ms, &cast, &mut self.met);
                }
                // Com os lados trocados, canta quem é dono da nota, e não quem a tocou.
                let shown = match *ev {
                    _ if side == usual => Some(ev.clone()),
                    GameEvent::PlayerHit { direction, .. } => Some(GameEvent::OpponentHit { direction }),
                    GameEvent::OpponentHit { direction } => Some(GameEvent::PlayerHit { direction, judgement: crate::rhythm::Judgement::Sick, diff_ms: 0.0 }),
                    _ => None,
                };
                self.scene.strike(ev, kind);
                let hurt = shown.map_or(0.0, |ev| self.scene.on_note(&ev, kind, self.gameplay.stats.health));
                self.gameplay.stats.add_health(-hurt);
            }
            if shot {
                self.write_ammo();
            }
            self.count_rings(song_ms, health);
            self.step_mechanics(song_ms, input, ctx.settings);
            self.step_gimmicks(song_ms, input, ctx.settings);
            if self.step_scripts(song_ms, input) {
                self.gameplay.stats.kill();
            }
            if let Some(r) = self.rival.as_mut().filter(|_| self.gameplay.stats.is_dead()) {
                r.failed = true;
                self.gameplay.stats.health = RIVAL_MIN_HEALTH;
            }
        }
        if self.gameplay.stats.is_dead() {
            if !self.audio.is_paused() {
                self.audio.toggle_pause();
            }
            self.with_acts(|s, scene, audio, _| s.perform_over(scene, &mut |d| audio.play_clip(d)));
            self.over = Some(GameOver::start(&mut self.scene, &self.audio));
            self.deaths = self.deaths.saturating_add(1);
        }
        self.fx.tick(dt);
        if !self.audio.is_paused() {
            if let Some(p) = &mut self.scene.pause {
                p.rewind();
            }
            let auto = self.gameplay.auto();
            self.fx.swapped = std::array::from_fn(|i| auto[i] != crate::rhythm::USUAL_HANDS[i]);
            let player_holding = if auto[1] { PlayScene::holding(&self.gameplay, Side::Player, song_ms) } else { lanes.held.iter().any(|h| *h) };
            let opponent_holding = PlayScene::opponent_holding(&self.gameplay, song_ms);
            self.scene.lua.set_health(self.gameplay.stats.health);
            self.scene.update(dt, song_ms, &self.conductor, &self.chart, player_holding, opponent_holding);
            if let Some(ask) = self.with_show(|s, scene, audio| s.tick(dt, [false; 2], song_ms, scene, &mut |d| audio.play_clip(d))) {
                self.obey(ask);
            }
            self.with_acts(|s, scene, audio, chart| s.perform_tick(dt, song_ms, chart, scene, &mut |d| audio.play_clip(d)));
            if let Some(h) = self.scene.take_health() {
                let delta = h - self.gameplay.stats.health;
                self.gameplay.stats.add_health(delta);
            }
            let (now, rules) = (self.gameplay.stats.health, self.scene.drain_life(self.gameplay.stats.health));
            if rules != now {
                self.gameplay.stats.add_health(rules - now);
            }
            if !self.scene.fx.is_empty() {
                self.fx.strums = self.scene.fx.strums(song_ms, self.conductor.bpm_at(song_ms));
            }
            if let Some(m) = &self.scene.modchart {
                self.fx.lanes = m.lanes(song_ms, self.conductor.beat_at(song_ms), !ctx.settings.flashing_lights);
            }
            if let Some(acts) = self.scene.acts.as_ref().filter(|_| self.scene.modchart.is_none()) {
                self.fx.lanes = acts.lanes(self.fx.layout).unwrap_or_default();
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

        if let Some(to) = self.scene.take_rewind().filter(|_| self.may_loop()) {
            self.loop_song(to, ctx.settings);
            out.song_ms = to;
        } else if self.audio.is_finished() && self.scene.never_ends && self.may_loop() {
            // O script que a faria voltar não respondeu a tempo (ou foi desligado): ela volta do mesmo jeito, e ele começa outra vez.
            self.scene.restart_scripts();
            self.loop_song(0.0, ctx.settings);
            out.song_ms = 0.0;
        }

        // Sem mais notas: o resto da música serve para adiantar a próxima da semana.
        if self.gameplay.is_finished()
            && !self.next_prepared
            && let Some(next) = ctx.story.and_then(|run| run.songs.get(run.index + 1))
        {
            self.next_prepared = true;
            prepare(next, ctx.story.map(|run| run.difficulty.as_str()), &crate::story_mix::pick_for(next));
        }

        // O que vai por cima do HUD (a saída só acontece depois do quadro desenhado).
        let finished =
            self.audio.is_finished() || (self.gameplay.is_finished() && out.song_ms > self.audio.length_ms());
        if finished && self.over.is_none() && self.scene.show.as_ref().is_some_and(|s| s.has_ending()) {
            self.with_acts(|s, scene, _, _| s.perform_end(scene));
            self.fx.lanes = Default::default();
        }
        if finished && self.over.is_none() && !std::mem::replace(&mut self.scored, true) {
            let stats = &mut self.gameplay.stats;
            stats.score = (stats.score as f64 * self.scene.score_scale) as i64;
        }
        if self.over.is_some() {
            // A tela começa no próximo quadro.
        } else if finished && self.with_show(|s, scene, audio| s.start_outro(scene, &mut |d| audio.play_clip(d))) == Some(true) {
            // O script pode ter pedido só um vídeo.
            let ask = self.with_show(|s, _, _| s.take_ask()).unwrap_or_default();
            if self.obey(ask) {
                out.exit = PlayExit::Finished;
            }
        } else if finished && self.outro.as_deref().is_some_and(|p| self.video.cutscene(p)) {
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

    /// Uma mecânica espera letras agora?
    /// Os scripts da Codename com a partida andando: a vida, o teclado, e de que lado se joga. `true` = um deles encerrou a música.
    fn step_scripts(&mut self, song_ms: f64, input: &KeyFrame) -> bool {
        // Digitando uma palavra, as letras são dela.
        let keys = if self.is_typing() { Default::default() } else { input.script };
        let amplitude = if self.scene.wants_amplitude() { self.audio.amplitude() } else { 0.0 };
        let over = self.scene.step_live(song_ms, &self.gameplay.stats, keys, amplitude);
        // Numa partida Online cada um joga do seu lado.
        if self.rival.is_none() {
            self.gameplay.take_sides(self.scene.hands);
            self.gameplay.stats.handicap.stakes = self.scene.stakes;
            self.gameplay.stats.handicap.no_fail = self.chart.files.modifiers.no_fail || self.practice || self.scene.immortal;
        }
        over
    }

    fn is_typing(&self) -> bool {
        self.scene.gimmicks.as_ref().is_some_and(|g| g.wants_letters())
    }

    /// Pêndulo, palavras, frio e vida mínima deste quadro ([`crate::gimmicks`]).
    fn step_gimmicks(&mut self, song_ms: f64, input: &KeyFrame, settings: &Settings) {
        let Some(mut g) = self.scene.gimmicks.take() else { return };
        let keys = gimmicks::Input { key: input.taps.has(settings.dodge_key), typed: input.typed };
        let asked = g.step(song_ms, self.conductor.beat_at(song_ms), self.gameplay.stats.health, keys);
        if asked.health != 0.0 {
            self.gameplay.stats.add_health(asked.health);
        }
        if asked.kill {
            self.gameplay.stats.kill();
        }
        let (miss, help, anim) = g.cues();
        for (on, name) in [(asked.missed, miss), (asked.helped, help)] {
            if on && !name.is_empty() {
                self.apply_effect(&Effect::Sound(format!("sounds/{name}.ogg"), 1.0), song_ms);
            }
        }
        if asked.helped && let Some(gf) = &mut self.scene.girlfriend {
            gf.special(anim);
        }
        self.scene.gimmicks = Some(g);
    }

    /// Esquiva e ataque deste quadro, e o que eles fazem com a vida, o som e a cena.
    fn step_mechanics(&mut self, song_ms: f64, input: &KeyFrame, settings: &Settings) {
        let (dodge, attack) = (input.taps.has(settings.dodge_key), input.taps.has(settings.attack_key));
        if let Some(moves) = self.scene.stage.data.setup.as_ref().and_then(|s| s.moves.as_ref()) {
            let mut struck = std::mem::take(&mut self.struck);
            let before = (self.mechanics.strikes, self.mechanics.fired, self.mechanics.dodged);
            self.mechanics.step(moves, song_ms, dodge, attack, &mut struck);
            if let Some(e) = &mut self.scene.encounter {
                if self.mechanics.strikes > before.0 {
                    e.on_strike(song_ms);
                    e.flash(Flash::Strike, song_ms);
                }
                if self.mechanics.fired > before.1 {
                    e.flash(Flash::Attack, song_ms);
                }
                if self.mechanics.dodged > before.2 {
                    e.flash(Flash::Dodge, song_ms);
                }
            }
            for t in struck.drain(..) {
                self.apply_effect(&t.effect, t.ms);
            }
            self.struck = struck;
        }
        let cast = self.scene.encounter_cast();
        let mut met = std::mem::take(&mut self.met);
        let Some(e) = &mut self.scene.encounter else {
            for effect in met.drain(..) {
                self.apply_effect(&effect, song_ms);
            }
            self.met = met;
            return;
        };
        let hands = Hands { dodge, attack, held: input.lanes.held };
        // O passo é o da música, para o que anda não depender dos quadros nem da velocidade dela.
        let dt = (song_ms - self.met_ms).clamp(0.0, 100.0) / 1000.0;
        self.met_ms = song_ms;
        e.step(song_ms, dt as f32, hands, &cast, self.gameplay.stats.score != 0, &mut met);
        if e.takes_route(song_ms) {
            self.scene.take_turn();
            self.mechanics.disarmed = true;
        }
        for effect in met.drain(..) {
            self.apply_effect(&effect, song_ms);
        }
        self.met = met;
    }

    /// O que uma mecânica faz com a vida, o som e a cena.
    fn apply_effect(&mut self, effect: &Effect, ms: f64) {
        match effect {
            Effect::Health(h) => {
                self.gameplay.stats.add_health(f64::from(*h));
            }
            Effect::Kill => self.gameplay.stats.kill(),
            Effect::Sound(p, _) => {
                if !self.move_sounds.contains_key(p) {
                    self.move_sounds.insert(p.clone(), crate::assets::find_asset(p).or_else(|| crate::assets::find_asset(&format!("shared/{p}"))));
                }
                if let Some(Some(file)) = self.move_sounds.get(p) {
                    self.audio.play_sound(file);
                }
            }
            Effect::Shake(force, seconds) => self.scene.camera.shake(*force, *seconds),
            Effect::Look(change) => self.scene.apply_look(change, ms),
            Effect::Music(_) => {}
        }
    }

    /// Um frame do vídeo ou da conversa na frente do Game Over. Esc sai da música; Enter pula o vídeo ou passa a frase.
    fn step_over_front(&mut self, dt: f32, input: &KeyFrame, out: &mut PlayFrame) -> PlayExit {
        if input.back {
            self.video.cancel();
            self.talk.cancel();
            out.exit = PlayExit::Back;
            return out.exit;
        }
        self.audio.update();
        out.song_ms = self.audio.position_ms();
        out.speed = self.chart.speed;
        let audio = &mut self.audio;
        let (on, retry) = if self.video.is_playing() {
            let skip = input.pause || input.restart;
            let on = self.video.update(dt, skip, |d| audio.play_clip(d));
            if !on {
                self.defeat_video_over(skip);
            }
            (on, false)
        } else {
            // Uma conversa que não abre não conta como lida: volta para a tela comum.
            let open = self.talk.is_open();
            (self.talk.update(dt, input.pause, input.restart, &mut |d| audio.play_clip(d)), open)
        };
        if let Some(over) = self.over.as_mut().filter(|_| !on) {
            over.front_ended(retry, &mut self.scene);
        }
        out.exit
    }

    /// O vídeo de derrota acabou. Pulado pelo jogador, ele não fecha nada: vem a tela comum.
    fn defeat_video_over(&mut self, skipped: bool) {
        if skipped || !self.over.as_ref().is_some_and(|o| o.quits(&self.scene)) {
            return;
        }
        self.quit = true;
        // Só há o que fechar com a janela do macroquad; o host wgpu olha `wants_quit`.
        if self.global_icons {
            macroquad::miniquad::window::quit();
        }
    }

    /// O jogo deve fechar: o vídeo de derrota que pede isso acabou. Quem tem a janela decide; sem uma (testes), a partida segue no
    /// Game Over comum.
    pub fn wants_quit(&self) -> bool {
        self.quit
    }

    /// Fase da tela de Game Over, se o jogador morreu.
    pub fn death_phase(&self) -> Option<DeathPhase> {
        self.over.as_ref().map(GameOver::phase)
    }

    /// Um frame de Game Over (Esc já saiu antes daqui). `false` = é hora de recomeçar a música.
    fn step_game_over(&mut self, dt: f32, input: &KeyFrame, out: &mut PlayFrame) -> bool {
        let Some(over) = &mut self.over else { return false };
        out.toggle_debug = input.toggle_debug;
        self.audio.update();
        out.song_ms = self.audio.position_ms();
        out.speed = self.chart.speed;
        self.fx.tick(dt);
        if [Direction::Up, Direction::Down].iter().any(|d| input.lanes.pressed[d.index()]) {
            over.turn(&mut self.scene);
        }
        match over.step(dt, input.restart || input.pause, &mut self.scene, &mut self.audio) {
            DeathStep::Stay => {}
            DeathStep::Retry => return false,
            DeathStep::Leave => {
                out.exit = PlayExit::Back;
                return true;
            }
        }
        match over.take_front() {
            // Sem o vídeo ou a conversa, a tela comum segue sozinha.
            Some(Front::Video(p)) => drop(self.video.start(&p)),
            Some(Front::Talk(id)) => self.talk.start(Cue { id, opening: false, hides_hud: true }, true),
            None => {}
        }
        if !over.shows_scene() {
            // Só aparece se não houver arte para a tela própria.
            out.banner = Some(("Game Over", "R para tentar de novo | Esc para voltar"));
        }
        out.end_fade = Some(over.fade(&self.scene)).filter(|f| *f > 0.0);
        true
    }

    /// Desenho do frame no contrato: mundo (câmera do mundo) + HUD + FPS + linha do Story + banner + fade.
    /// Termina com a câmera da tela. Não aloca depois do aquecimento (textos em cache).
    pub fn render(&mut self, out: &mut RenderList, m: &dyn TextMetrics, frame: &PlayFrame, ctx: &PlayCtx) {
        if self.pause.in_options() {
            // A tela de opções cobre tudo.
            out.view(crate::gfx::View::screen(out.logical()));
            return self.pause.render(out, m, true);
        }
        let own = self.own.take();
        self.render_with(out, m, frame, &PlayCtx { settings: own.as_ref().unwrap_or(ctx.settings), ..*ctx });
        self.own = own;
        if self.pause.is_open() {
            // A pausa do mod traz o próprio escuro.
            if let Some(p) = &self.scene.pause {
                p.render(out);
            }
            out.view(crate::gfx::View::screen(out.logical()));
            self.pause.render(out, m, self.scene.pause.is_none());
        }
    }

    fn render_with(&mut self, out: &mut RenderList, m: &dyn TextMetrics, frame: &PlayFrame, ctx: &PlayCtx) {
        if self.video.is_playing() || self.after_outro {
            out.view(crate::gfx::View::screen(out.logical()));
            self.video.render(out);
            return self.talk.render(out, m);
        }
        if self.over.is_some() && self.talk.is_playing() {
            out.view(crate::gfx::View::screen(out.logical()));
            return self.talk.render(out, m);
        }
        if let Some(over) = self.over.as_ref().filter(|o| !o.shows_scene())
            && over.render(out, &self.scene)
        {
            if let Some(alpha) = frame.end_fade {
                out.fade(menu::c32(Color::new(0.0, 0.0, 0.0, alpha)));
            }
            return;
        }
        self.scene.stage.downscroll = self.fx.layout.downscroll;
        // As margens da janela são o que a limpeza pinta: a área do jogo volta à cor de sempre por cima.
        if let Some([r, g, b]) = self.scene.hud_look.margin_at(frame.song_ms).filter(|_| self.over.is_none()) {
            out.clear(u32::from_be_bytes([r, g, b, 255]));
            out.view(crate::gfx::View::screen(out.logical()));
            out.rect(0.0, 0.0, render::VIRTUAL_W, render::VIRTUAL_H, menu::c32(CLEAR_COLOR));
        }
        for s in [&mut self.scene.show, &mut self.scene.acts].into_iter().flatten() {
            s.layout(m);
        }
        self.scene.render_world(out);
        for s in [&self.scene.acts, &self.scene.show].into_iter().flatten() {
            s.render_over_world(out);
        }
        if frame.talking && self.talk.hides_hud() {
            return self.talk.render(out, m);
        }
        if ctx.show_debug {
            self.scene.render_guides(out);
            self.write_debug(frame, ctx);
        }
        let over_notes = |out: &mut RenderList| self.scene.render_over_notes(out);
        let covered = self.scene.covers_notes() && self.over.is_none();
        let hud = render::HudFrame {
            gameplay: &self.gameplay,
            song_ms: frame.song_ms,
            speed: frame.speed,
            input: &frame.lanes,
            skin: self.scene.skin_or(ctx.skin),
            notes: &self.scene.notes,
            effects: Some(&self.scene.note_fx),
            icons: Some(&self.scene.icons),
            bar_frame: self.scene.bar_frame,
            look: self.scene.hud_look,
            theme: self.scene.themed(frame.song_ms, self.audio.length_ms()).map(|t| crate::hud_theme::Themed { rings: self.rings.count, ..t }),
            crochet_ms: if frame.talking { 0.0 } else { self.conductor.crochet_at(0.0) },
            hud_zoom: self.scene.hud_zoom() * self.scene.hud.as_ref().map_or(1.0, |h| h.zoom),
            hud_angle: self.scene.camera.hud_angle,
            debug: ctx.show_debug.then_some(&self.debug_text[..]),
            over_notes: if covered { Some(&over_notes) } else { None },
        };
        // A tinta cobre a cena, não as notas.
        if let Some(e) = self.scene.encounter.as_ref().filter(|_| self.over.is_none()) {
            out.view(crate::gfx::View::screen(out.logical()));
            e.render_under(out, frame.song_ms, self.fx.layout.downscroll);
        }
        if let Some(acts) = &self.scene.acts {
            acts.render_under_hud(out, hud.hud_zoom, hud.hud_angle);
        }
        let hud_start = out.len();
        render::render_gameplay_hud(out, m, &hud, &mut self.fx);
        let (keys, calm, slot) = ([ctx.settings.dodge_key, ctx.settings.attack_key], !ctx.settings.flashing_lights, Slot::of(self.fx.layout));
        if let Some(e) = self.scene.encounter.as_ref().filter(|_| self.over.is_none() && !frame.talking) {
            e.render_hud(out, frame.song_ms, keys, calm, slot);
        }
        if let Some(moves) = self.scene.stage.data.setup.as_ref().and_then(|s| s.moves.as_ref()).filter(|_| self.over.is_none() && !frame.talking) {
            self.mechanics.render(out, moves, frame.song_ms, keys, calm, slot);
        }
        if let Some(g) = self.scene.gimmicks.as_mut().filter(|_| self.over.is_none() && !frame.talking) {
            g.render(out, frame.song_ms, self.conductor.beat_at(frame.song_ms), self.fx.layout.downscroll, ctx.settings.dodge_key.label());
        }
        if !self.ammo_text.is_empty() && self.over.is_none() && !frame.talking {
            let color = if self.ammo.rounds().iter().any(|r| r.left == 0) { crate::mechanics::RED } else { crate::mechanics::GOLD };
            let (x, y) = (render::VIRTUAL_W - 14.0, self.fx.layout.health_bar_y() + 14.0);
            for (d, c) in [(2.0, 0x0000_00C0), (0.0, color)] {
                out.text(crate::gfx::FontId::Ui, &self.ammo_text, x + d, y + d, 24.0, c, crate::gfx::Align::Right);
            }
        }
        out.dim_since(hud_start, self.scene.hud_alpha);
        if self.over.is_none() {
            self.scene.render_on_hud(out, hud_start);
        }
        if let Some(theme) = &self.scene.hud {
            theme.render_border(out);
        }
        if self.over.is_none() {
            self.scene.render_top_layers(out);
        }
        self.scene.render_screen_fade(out);
        if self.over.is_none() {
            self.scene.render_over_hud(out);
        }
        for s in [&self.scene.acts, &self.scene.show].into_iter().flatten() {
            out.view(crate::gfx::View::screen(out.logical()));
            s.render_screen(out);
        }
        if frame.talking {
            return self.talk.render(out, m);
        }
        let since = std::mem::replace(&mut self.overlay_at, Instant::now());
        self.overlay.set(since.elapsed().as_secs_f32(), ctx.fps, ctx.settings);
        self.overlay.render(out);
        if let Some(progress) = frame.story {
            let (cached, text) = &mut self.story_text;
            if *cached != Some(progress) {
                *cached = Some(progress);
                text.clear();
                let (i, n, total) = progress;
                let _ = write!(text, "{}: {i}/{n}  |  Total: {total}", tr("Semana", "Week"));
            }
            menu::text_outlined(out, text, render::VIRTUAL_W - 12.0, 28.0, 22.0, WHITE, 1.0);
        }
        if let Some((title, subtitle)) = frame.banner {
            render::render_banner(out, title, subtitle, true);
        }
        if let Some(alpha) = frame.end_fade {
            out.fade(menu::c32(Color::new(0.0, 0.0, 0.0, alpha)));
        }
    }

    /// Painel F1 reescrito nos mesmos `String` (antes: um `Vec` e 7 `String` novos por frame).
    fn write_debug(&mut self, frame: &PlayFrame, ctx: &PlayCtx) {
        let song_ms = frame.song_ms;
        let source = match self.audio.source() {
            ClockSource::Audio => tr("áudio (kira)", "audio (kira)"),
            ClockSource::Fallback => tr("fallback (sem .ogg)", "fallback (no .ogg)"),
        };
        let voices = if !self.audio.has_voices() {
            "-"
        } else if self.audio.voices_muted() {
            tr("mutado", "muted")
        } else {
            "ok"
        };
        let [l0, l1, l2, l3, l4, l5, l6, who @ ..] = &mut self.debug_text;
        for l in [&mut *l0, &mut *l1, &mut *l2, &mut *l3, &mut *l4, &mut *l5, &mut *l6].into_iter().chain(who.iter_mut()) {
            l.clear();
        }
        let _ = write!(l0, "{} | {}", self.chart.name, self.label);
        let _ = write!(l1, "{}: {source} | {song_ms:.0} ms", tr("relógio", "clock"));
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
            l4.push_str(tr("acerto médio: -", "average hit: -"));
        } else {
            let avg = sum / n as f64;
            let side = if avg > 0.0 { tr("cedo", "early") } else { tr("atrasado", "late") };
            let _ = write!(l4, "{}: {avg:+.0} ms ({side}), {n} {}", tr("acerto médio", "average hit"), tr("notas", "notes"));
        }
        let _ = write!(
            l5,
            "stage {} ({}) | {} x {} | {} {:?}",
            self.scene.stage.name,
            self.scene.layout_source(),
            self.scene.boyfriend.current_anim(),
            self.scene.opponent.current_anim(),
            tr("foco", "focus"),
            self.scene.focus
        );
        l6.push_str(if ctx.story.is_some() {
            tr("Esc/Enter: pausa | R: reiniciar | F1: debug (Story Mode)", "Esc/Enter: pause | R: restart | F1: debug (Story Mode)")
        } else {
            tr("Esc/Enter: pausa | R: reiniciar | F1: debug", "Esc/Enter: pause | R: restart | F1: debug")
        });
        let s = &self.scene;
        let cast = [
            ("BF", Some(&s.boyfriend), scene::Focus::Player),
            ("OP", Some(&s.opponent), scene::Focus::Opponent),
            ("GF", s.girlfriend.as_ref(), scene::Focus::Girlfriend),
        ];
        for (l, (tag, c, focus)) in who.iter_mut().zip(cast) {
            let Some(c) = c else {
                let _ = write!(l, "{tag} -");
                continue;
            };
            let (off, cam) = (c.data.offset_of(c.current_anim()), s.focus_point(focus));
            let _ = write!(
                l,
                "{tag} {} pos {:.0},{:.0} x{:.2} | {} off {:.0},{:.0} | cam {:.0},{:.0}",
                c.name, c.pos.x, c.pos.y, c.data.scale, c.current_anim(), off.x, off.y, cam.x, cam.y
            );
        }
        let _ = write!(who[3], "zoom {:.3} (base {:.3}) | {} {:.0},{:.0}", s.camera.zoom, s.camera.default_zoom, tr("câmera", "camera"), s.camera.pos.x, s.camera.pos.y);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pause::PauseItem;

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
        let psych = Chart::from_json_str(
            r#"{"song":{"song":"T","bpm":100,"speed":2,"notes":[],"events":[[1000,[["Change Scroll Speed","1.5","2"]]],[5000,[["Change Scroll Speed","",""]]]]}}"#,
        )
        .unwrap();
        assert_eq!((at(&psych, 999.0), at(&psych, 2000.0), at(&psych, 4000.0), at(&psych, 5000.0)), (2.0, 2.5, 3.0, 2.0));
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
    fn esc_pauses_and_exit_to_menu_leaves() {
        let (settings, skin) = (Settings::default(), NoteSkin2D::fallback());
        let c = ctx(&skin, &settings);
        let mut s = headless(&settings);
        let mut f = PlayFrame::default();
        let k = KeyFrame { back: true, restart: true, ..Default::default() };
        assert_eq!(s.step(0.016, &k, &c, &mut f), PlayExit::Stay);
        assert!(f.paused && !f.restarted, "Esc vence o R no mesmo frame");
        // O R não faz nada com o menu aberto; o Esc o fecha.
        s.step(0.016, &KeyFrame { restart: true, ..Default::default() }, &c, &mut f);
        assert!(f.paused && !f.restarted);
        s.step(0.016, &KeyFrame { back: true, ..Default::default() }, &c, &mut f);
        assert!(!f.paused && !s.audio.is_paused());
        pick(&mut s, &c, &mut f, PauseItem::Exit);
        assert_eq!(f.exit, PlayExit::Back);
    }

    fn tap(d: Direction) -> KeyFrame {
        let mut k = KeyFrame::default();
        k.lanes.pressed[d.index()] = true;
        k
    }

    const ENTER: fn() -> KeyFrame = || KeyFrame { pause: true, ..Default::default() };

    /// Abre a pausa e confirma `item`.
    fn pick(s: &mut PlayState, c: &PlayCtx, f: &mut PlayFrame, item: PauseItem) {
        if !s.pause.is_open() {
            s.step(0.016, &KeyFrame { back: true, ..Default::default() }, c, f);
        }
        for _ in 0..PauseItem::ALL.len() {
            if s.pause.selected() == Some(item) {
                break;
            }
            s.step(0.016, &tap(Direction::Down), c, f);
        }
        assert_eq!(s.pause.selected(), Some(item));
        s.step(0.016, &ENTER(), c, f);
    }

    /// Anda até `ms` da música.
    fn run_to(s: &mut PlayState, c: &PlayCtx, f: &mut PlayFrame, ms: f64) {
        let start = Instant::now();
        while s.audio.position_ms() < ms && start.elapsed().as_secs() < 5 {
            std::thread::sleep(std::time::Duration::from_millis(3));
            s.step(0.003, &KeyFrame::default(), c, f);
        }
    }

    #[test]
    fn a_pause_stops_everything_and_gives_it_back_as_it_was() {
        let (settings, skin) = (Settings::default(), NoteSkin2D::fallback());
        let c = ctx(&skin, &settings);
        let mut s = headless(&settings);
        let mut f = PlayFrame::default();
        // Primeiro na contagem, depois com a música andando.
        for at in [f64::MIN, 60.0] {
            run_to(&mut s, &c, &mut f, at);
            s.step(0.016, &ENTER(), &c, &mut f);
            assert!(f.paused && s.audio.is_paused());
            let state = |s: &PlayState| (s.audio.position_ms(), s.gameplay.stats.clone(), s.scene.camera.pos, s.scene.camera.zoom, s.scene.boyfriend.current_anim().to_owned());
            let before = state(&s);
            for _ in 0..10 {
                std::thread::sleep(std::time::Duration::from_millis(4));
                s.step(0.5, &KeyFrame::default(), &c, &mut f);
            }
            assert_eq!(state(&s), before, "parada em {}", before.0);
            assert_eq!(f.song_ms, before.0);
            s.step(0.016, &KeyFrame { back: true, ..Default::default() }, &c, &mut f);
            assert!(!f.paused && !s.audio.is_paused());
            s.step(0.0, &KeyFrame::default(), &c, &mut f);
            assert!((s.audio.position_ms() - before.0).abs() < 30.0, "{} -> {}", before.0, s.audio.position_ms());
        }
        // Recomeçar pelo menu é o mesmo que o R.
        s.hit_offset = (10.0, 2);
        pick(&mut s, &c, &mut f, PauseItem::Restart);
        assert!(f.restarted && !f.paused && s.audio.position_ms() < 0.0 && s.hit_offset == (0.0, 0));
    }

    #[test]
    fn a_practice_run_never_dies_and_never_counts() {
        let (settings, skin) = (Settings::default(), NoteSkin2D::fallback());
        let c = ctx(&skin, &settings);
        let mut s = headless(&settings);
        let mut f = PlayFrame::default();
        pick(&mut s, &c, &mut f, PauseItem::Practice);
        assert!(s.is_practice() && s.pause_menu().info().practice && f.paused);
        s.gameplay.stats.kill();
        assert!(!s.gameplay.stats.is_dead());
        // Desligado no meio, a partida continua sem valer.
        s.step(0.016, &ENTER(), &c, &mut f);
        assert!(!s.is_practice());
        s.gameplay.stats.score = 500;
        let mut save = SaveData::default();
        assert!(!s.save_score(&mut save) && save == SaveData::default());
        s.gameplay.stats.kill();
        assert!(s.gameplay.stats.is_dead());
        // Recomeçada sem ele, vale.
        s.gameplay.stats.health = 1.0;
        pick(&mut s, &c, &mut f, PauseItem::Restart);
        s.gameplay.stats.score = 500;
        assert!(s.save_score(&mut save));
        // Ligado, continua depois de recomeçar.
        pick(&mut s, &c, &mut f, PauseItem::Practice);
        pick(&mut s, &c, &mut f, PauseItem::Restart);
        s.gameplay.stats.kill();
        assert!(!s.gameplay.stats.is_dead() && !s.save_score(&mut SaveData::default()));
    }

    #[test]
    fn options_changed_in_the_pause_apply_at_once_and_reach_the_owner() {
        let (settings, skin) = (Settings::default(), NoteSkin2D::fallback());
        let c = ctx(&skin, &settings);
        let mut s = headless(&settings);
        let mut f = PlayFrame::default();
        run_to(&mut s, &c, &mut f, 20.0);
        s.step(0.016, &KeyFrame { back: true, ..Default::default() }, &c, &mut f);
        // Shift + Cima: o atraso anda um por toque, e corrido com a tecla segurada; a lista não se mexe.
        let shift = crate::script_keys::Keys::named("SHIFT");
        let mut up = tap(Direction::Up);
        up.script.down = shift;
        let at = s.audio.position_ms();
        s.step(0.016, &up, &c, &mut f);
        assert_eq!((s.pause.selected(), f.song_ms), (Some(PauseItem::Resume), at - 1.0));
        let mut held = KeyFrame::default();
        (held.script.down, held.lanes.held[Direction::Up.index()]) = (shift, true);
        for _ in 0..20 {
            s.step(0.05, &held, &c, &mut f);
        }
        let offset = s.own.as_ref().expect("mudou").offset_ms;
        assert!((10..=16).contains(&offset), "{offset}");
        // As opções de sempre: Jogo > Downscroll.
        pick(&mut s, &c, &mut f, PauseItem::Options);
        assert!(s.pause.in_options());
        for k in [tap(Direction::Down), ENTER(), ENTER()] {
            s.step(0.016, &k, &c, &mut f);
        }
        assert!(s.fx.layout.downscroll, "vale já, na cena parada");
        let back = KeyFrame { back: true, ..Default::default() };
        s.step(0.016, &back, &c, &mut f);
        s.step(0.016, &back, &c, &mut f);
        assert!(!s.pause.in_options() && f.paused, "sair das opções volta para a pausa");
        s.step(0.016, &back, &c, &mut f);
        assert!(!f.paused && s.fx.layout.downscroll);
        let new = s.take_settings().expect("para quem as guarda");
        assert_eq!(new, Settings { offset_ms: offset, downscroll: true, ..settings.clone() });
        assert!(s.take_settings().is_none());
    }

    #[test]
    fn the_pause_draws_with_whatever_the_song_has() {
        use crate::gfx::RenderCmd;
        struct Mono;
        impl TextMetrics for Mono {
            fn measure(&self, _: crate::gfx::FontId, size: f32, s: &str) -> f32 {
                s.chars().count() as f32 * size * 0.5
            }
        }
        let (settings, skin) = (Settings::default(), NoteSkin2D::fallback());
        let c = ctx(&skin, &settings);
        let mut s = headless(&settings);
        s.deaths = 3;
        let mut f = PlayFrame::default();
        s.step(0.016, &ENTER(), &c, &mut f);
        s.step(1.0, &KeyFrame::default(), &c, &mut f);
        let mut out = RenderList::default();
        out.begin(crate::gfx::LOGICAL_HD);
        s.render(&mut out, &Mono, &f, &c);
        let texts: Vec<(String, f32)> = out.cmds().iter().filter_map(|c| if let RenderCmd::Text { start, len, x, .. } = c { Some((out.text_of(*start, *len).to_owned(), *x)) } else { None }).collect();
        let at = |t: &str| texts.iter().find(|(s, _)| s == t).unwrap_or_else(|| panic!("sem {t}: {texts:?}")).1;
        assert!(at("CONTINUAR") < 200.0 && at("SAIR") < 200.0);
        for right in ["Artista: desconhecido", "Dificuldade: NORMAL", "Derrotas: 3", "Global Offset: 0 ms", "Shift + Cima/Baixo"] {
            assert!(at(right) > 1200.0, "{right}");
        }
        // Sem pasta de onde a música veio, não há para onde trocar, e a pausa diz por quê.
        pick(&mut s, &c, &mut f, PauseItem::Difficulty);
        assert!(f.paused && s.pause_menu().info().locked.is_some() && s.pause.selected() == Some(PauseItem::Difficulty));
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
        assert!(s.audio.is_paused() && f.paused && f.banner.is_none());
        assert!(!f.restarted && !f.toggle_debug);
        s.step(0.016, &KeyFrame { pause: true, ..Default::default() }, &c, &mut f);
        assert!(!s.audio.is_paused() && !f.paused, "o primeiro item é continuar");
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

    /// Morrer, esperar, tentar de novo: a música recomeça como se nada tivesse acontecido. Sem arte nem som, o ciclo é o mesmo.
    #[test]
    fn dying_leads_to_the_loop_and_a_retry_starts_clean() {
        use crate::game_over::{Death, DeathConfig, DeathPhase};
        let (settings, skin) = (Settings::default(), NoteSkin2D::fallback());
        let c = ctx(&skin, &settings);
        let mut s = headless(&settings);
        let config = DeathConfig { delay: 0.2, camera_offset: [10.0, -40.0], camera_zoom: 0.5, ..Default::default() };
        s.scene.deaths.push(Death::new("bf", config));
        let (none, mut f) = (KeyFrame::default(), PlayFrame::default());
        let die = |s: &mut PlayState, f: &mut PlayFrame| {
            let start = Instant::now();
            while s.audio.position_ms() < 50.0 && start.elapsed().as_secs() < 5 {
                std::thread::sleep(std::time::Duration::from_millis(5));
                s.step(0.005, &none, &c, f);
            }
            s.gameplay.stats.health = 0.0;
            s.step(0.005, &none, &c, f);
        };
        let phase = |s: &PlayState| s.over.as_ref().map(GameOver::phase);
        let clean = |s: &PlayState| {
            let g = &s.scene;
            assert!(s.over.is_none() && !s.audio.is_paused() && !s.gameplay.stats.is_dead());
            assert!(s.audio.position_ms() < 0.0, "volta para a contagem");
            assert_eq!((s.gameplay.stats.misses, s.hit_offset, s.ending), (0, (0.0, 0), None));
            assert_eq!((g.camera.zoom, g.camera.default_zoom, g.camera.hud_zoom), (g.stage.data.default_zoom, g.stage.data.default_zoom, 1.0));
            assert!(!g.boyfriend.current_anim().contains("eath"));
        };
        for round in 0..2 {
            die(&mut s, &mut f);
            assert_eq!(phase(&s), Some(DeathPhase::Wait), "morte {round}: a cena espera parada");
            assert!(s.audio.is_paused() && f.banner.is_none());
            let (target, zoom) = s.over.as_ref().unwrap().view_of();
            assert_eq!(target, s.scene.boyfriend.midpoint() + macroquad::prelude::vec2(10.0, -40.0));
            assert_eq!(zoom, s.scene.stage.data.default_zoom * 0.5);
            // R durante a espera não atropela a morte.
            s.step(0.1, &KeyFrame { restart: true, ..Default::default() }, &c, &mut f);
            assert!(phase(&s) == Some(DeathPhase::Wait) && !f.restarted);
            s.step(0.15, &none, &c, &mut f);
            assert_eq!(phase(&s), Some(DeathPhase::First));
            s.step(1.0, &none, &c, &mut f);
            assert_eq!(phase(&s), Some(DeathPhase::Loop));
            // Sem arte: o aviso de texto por cima da cena.
            let mut out = RenderList::default();
            out.begin(crate::gfx::LOGICAL_HD);
            assert_eq!(f.banner.map(|b| b.0), Some("Game Over"));
            assert!(!s.over.as_ref().unwrap().render(&mut out, &s.scene) && out.is_empty());
            for _ in 0..50 {
                s.step(0.1, &none, &c, &mut f);
            }
            assert!(phase(&s) == Some(DeathPhase::Loop) && !f.restarted, "espera o jogador o quanto for");
            s.step(0.016, &KeyFrame { pause: true, ..Default::default() }, &c, &mut f);
            assert!(phase(&s) == Some(DeathPhase::Confirm) && !f.restarted);
            if round == 0 {
                // Escurece sozinho e recomeça.
                s.step(1.6, &none, &c, &mut f);
                assert!(f.end_fade.is_some_and(|a| a > 0.3 && a < 0.7), "{:?}", f.end_fade);
                s.step(1.2, &none, &c, &mut f);
            } else {
                // Apertar de novo não espera.
                s.step(0.016, &KeyFrame { restart: true, pause: true, ..Default::default() }, &c, &mut f);
            }
            assert!(f.restarted && f.end_fade.is_none() && f.banner.is_none());
            clean(&s);
        }
        // Esc sai na hora, em qualquer fase.
        die(&mut s, &mut f);
        let esc = KeyFrame { back: true, restart: true, ..Default::default() };
        assert_eq!(s.step(0.016, &esc, &c, &mut f), PlayExit::Back);
        assert!(!f.restarted);
    }

    /// Morrer com a tela escurecendo: nem o fade nem o que ele ia fazer passam para a tentativa seguinte ou para outra partida.
    #[test]
    fn dying_during_a_fade_leaves_nothing_behind() {
        use crate::character::{Character, CharacterData};
        let (settings, skin) = (Settings::default(), NoteSkin2D::fallback());
        let c = ctx(&skin, &settings);
        let start = || {
            let mut s = headless(&settings);
            let ch = |n: &str, p: bool| Character::placeholder(n, CharacterData::generic(n), p);
            let mut setup = crate::stage_setup::tests::changing();
            // A música do teste é curta: a transformação cai no começo dela.
            setup.cues.iter_mut().for_each(|q| q.at_ms -= 7000.0);
            s.scene = PlayScene::assemble(crate::stage::Stage::of_setup(setup, 6), ch("bf", true), ch("gf", false), ch("gelado", false));
            s
        };
        let dark = |s: &PlayState| {
            let mut out = RenderList::default();
            s.scene.render_screen_fade(&mut out);
            !out.is_empty()
        };
        let (mut s, none, mut f) = (start(), KeyFrame::default(), PlayFrame::default());
        let y = s.scene.opponent.pos.y;
        let t = Instant::now();
        while s.audio.position_ms() < 60.0 && t.elapsed().as_secs() < 5 {
            std::thread::sleep(std::time::Duration::from_millis(5));
            s.step(0.005, &none, &c, &mut f);
        }
        assert!(dark(&s));
        s.gameplay.stats.health = 0.0;
        s.step(0.005, &none, &c, &mut f);
        // O Game Over dura mais que o fade: a música parada segura a função dele.
        for _ in 0..30 {
            s.step(0.1, &none, &c, &mut f);
        }
        assert!(s.over.is_some() && s.scene.opponent.pos.y == y);
        s.step(0.016, &KeyFrame { restart: true, ..Default::default() }, &c, &mut f);
        s.step(0.0, &KeyFrame { restart: true, ..Default::default() }, &c, &mut f);
        assert!(f.restarted && !dark(&s) && s.scene.opponent.pos.y == y);
        // Sair larga a partida inteira; a próxima começa clara.
        pick(&mut s, &c, &mut f, PauseItem::Exit);
        assert_eq!(f.exit, PlayExit::Back);
        assert!(!dark(&start()));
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

    /// Partida sem arquivos com uma janela de esquiva de 60 a 260 ms que tira 0,5 de vida e outra que mata.
    fn dodging(kill: bool) -> PlayState {
        use crate::stage_setup::{Moves, StageSetup, Window};
        let chart = Chart::from_json_str(r#"{"song":{"song":"T","bpm":1200,"notes":[{"sectionNotes":[[60000,0,0]],"mustHitSection":true}]}}"#).unwrap();
        let mut scene = PlayScene::placeholder(&chart);
        let hit = if kill { Effect::Kill } else { Effect::Health(-0.5) };
        let window = Window { open_ms: 60.0, close_ms: 260.0, fail: vec![Timed { ms: 260.0, effect: hit }], ..Default::default() };
        let setup = StageSetup { zoom: 1.0, moves: Some(Moves { windows: vec![window], strike: None }), ..Default::default() };
        scene.stage.data.setup = Some(Box::new(setup));
        let audio = SongAudio::silent(60_000.0);
        PlayState::from_parts(SongSource { chart, audio_dir: PathBuf::new(), label: String::new() }, None, &Settings::default(), scene, audio)
    }

    /// Joga até `ms` da música apertando a esquiva quando `press` manda.
    fn until(p: &mut PlayState, ms: f64, press: impl Fn(f64) -> bool) -> PlayFrame {
        let (settings, skin, mut out) = (Settings::default(), NoteSkin2D::default(), PlayFrame::default());
        let ctx = PlayCtx { skin: &skin, settings: &settings, story: None, fps: 60, show_debug: false };
        for _ in 0..4000 {
            let mut key = KeyFrame::default();
            if press(out.song_ms) {
                key.taps.add(settings.dodge_key);
            }
            p.step(0.004, &key, &ctx, &mut out);
            if out.song_ms >= ms || p.over.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(4));
        }
        out
    }

    #[test]
    fn dodging_decides_the_health_and_a_retry_starts_clean() {
        let mut p = dodging(false);
        let full = p.gameplay.stats.health;
        until(&mut p, 320.0, |ms| ms > 80.0);
        assert_eq!(p.gameplay.stats.health, full);
        p.restart(&Settings::default());
        assert_eq!(p.mechanics, Mechanics::default());
        until(&mut p, 320.0, |_| false);
        assert_eq!(p.gameplay.stats.health, full - 0.5);
        // Morrer de uma esquiva perdida abre a tela de derrota; o retry volta com a vida e a janela inteiras.
        let mut p = dodging(true);
        until(&mut p, 600.0, |_| false);
        assert!(p.death_phase().is_some() && p.audio.is_paused());
        p.restart(&Settings::default());
        assert!(p.death_phase().is_none() && !p.video.is_playing() && !p.talk.is_playing());
        assert_eq!((p.gameplay.stats.health, &p.mechanics), (full, &Mechanics::default()));
    }

    /// Partida com três notas `Bullet` que ninguém toca, e as regras de `file`.
    fn bullets(song: &str, file: &str, settings: &Settings) -> PlayState {
        let notes: Vec<String> = (0..3).map(|i| format!(r#"[{},{i},0,"Bullet"]"#, 20 + i * 10)).collect();
        let chart = Chart::from_json_str(&format!(r#"{{"song":{{"song":"T","bpm":1200,{song}"notes":[{{"mustHitSection":true,"sectionNotes":[{},[60000,0,0]]}}]}}}}"#, notes.join(","))).unwrap();
        let mut scene = PlayScene::placeholder(&chart);
        let file = crate::note_kinds::KindsFile::parse(file).unwrap();
        scene.notes = crate::note_kinds::NoteBook::load(&mut NoImages, &chart, &file, &[], &|_, _| None);
        let mut src = SongSource { chart, audio_dir: PathBuf::new(), label: String::new() };
        set_modifiers(&mut src, settings);
        PlayState::from_parts(src, None, settings, scene, SongAudio::silent(60_000.0))
    }

    struct NoImages;
    impl TextureStore for NoImages {
        fn load_image(&mut self, _: &Path, _: crate::gfx::Filter) -> Result<crate::gfx::Tex, crate::gfx::GfxError> {
            Err(crate::gfx::GfxError::Size { w: 0, h: 0, reason: "sem imagens" })
        }
        fn upload_rgba(&mut self, w: u32, h: u32, _: &[u8], _: crate::gfx::Filter) -> Result<crate::gfx::Tex, crate::gfx::GfxError> {
            Err(crate::gfx::GfxError::Size { w, h, reason: "sem imagens" })
        }
        fn release(&mut self, _: crate::gfx::TexId) {}
    }

    #[test]
    fn ammo_replaces_the_extra_damage_and_kills_after_the_last_round() {
        const FILE: &str = r#"{"kinds":{"Bullet":{"miss":{"health":0.6},"ammo":{"limit":3}}}}"#;
        const NO_LIMIT: &str = r#"{"kinds":{"Bullet":{"miss":{"health":0.1}}}}"#;
        let common = Settings::default();
        let left = |p: &PlayState| p.ammo.rounds().iter().map(|r| (r.left, r.limit)).collect::<Vec<_>>();
        let per_miss = crate::rhythm::MISS_HEALTH;
        // Três balas: três perdas só custam o erro comum.
        let mut p = bullets("", FILE, &common);
        assert_eq!((left(&p), p.ammo_text.as_str()), (vec![(3, 3)], "MUNICAO 3/3"));
        until(&mut p, 400.0, |_| false);
        assert_eq!((left(&p), p.death_phase()), (vec![(0, 3)], None));
        assert!((p.gameplay.stats.health - (1.0 - 3.0 * per_miss)).abs() < 1e-5, "{}", p.gameplay.stats.health);
        p.restart(&common);
        assert_eq!((left(&p), p.ammo_text.as_str()), (vec![(3, 3)], "MUNICAO 3/3"), "o retry recarrega");
        // O limite do chart vale mais que o do mod: a terceira perda passa dele.
        let mut p = bullets(r#""ammo":{"Bullet":2},"#, FILE, &common);
        until(&mut p, 400.0, |_| false);
        assert!(p.death_phase().is_some());
        // Sem limite em lugar nenhum, a regra antiga.
        let mut p = bullets("", NO_LIMIT, &common);
        until(&mut p, 400.0, |_| false);
        assert!(p.ammo.rounds().is_empty() && p.ammo_text.is_empty() && p.death_phase().is_none());
        assert!((p.gameplay.stats.health - (1.0 - 3.0 * (per_miss + 0.1))).abs() < 1e-5, "{}", p.gameplay.stats.health);
        // Notas especiais desligadas: a munição não existe.
        let mut off = Settings::default();
        off.modifiers.special_notes = false;
        assert!(bullets("", FILE, &off).ammo.rounds().is_empty());
    }

    /// O vídeo de derrota que fecha o jogo só avisa quem tem a janela; sem uma, a partida cai no Game Over comum.
    #[test]
    fn a_defeat_video_asks_to_close_only_when_the_script_says_so_and_it_was_watched() {
        use crate::game_over::{Death, DeathConfig, DeathPhase};
        let settings = Settings::default();
        for (quits, skipped, want) in [(true, false, true), (true, true, false), (false, false, false)] {
            let mut s = headless(&settings);
            s.scene.deaths.push(Death::new("bf", DeathConfig { camera_zoom: 1.0, quits, ..Default::default() }));
            s.defeat_video_over(false);
            assert!(!s.wants_quit(), "ninguém morreu");
            s.over = Some(GameOver::start(&mut s.scene, &s.audio));
            s.defeat_video_over(skipped);
            assert_eq!(s.wants_quit(), want, "{quits} {skipped}");
            s.over.as_mut().unwrap().front_ended(false, &mut s.scene);
            assert_eq!(s.death_phase(), Some(DeathPhase::Loop), "o Game Over comum continua lá");
            s.restart(&settings);
            assert!(!s.wants_quit() && s.death_phase().is_none());
        }
    }

    /// Tiros, dano e carta acabam com a partida: tentar de novo começa do zero.
    #[test]
    fn a_retry_clears_what_the_encounter_left() {
        let (settings, skin) = (Settings::default(), NoteSkin2D::fallback());
        let c = ctx(&skin, &settings);
        let mut s = headless(&settings);
        s.scene.encounter = crate::encounter::tests::build(r#"{"guns":[{"startSteps":[0.2],"everyMs":60,"shot":{"image":"tiro","clips":[{"prefix":"a","fps":2}],"at":[[0,0]],"hitMs":50,"harm":{"health":0.1}}}]}"#);
        assert!(s.scene.encounter.is_some());
        let clean = format!("{:?}", s.scene.encounter.as_ref().unwrap().state());
        let mut f = PlayFrame::default();
        for _ in 0..2 {
            // Só atira em quem já pontuou.
            s.gameplay.stats.score = 1;
            let start = Instant::now();
            while s.gameplay.stats.health > 0.85 && start.elapsed().as_secs() < 5 {
                std::thread::sleep(std::time::Duration::from_millis(4));
                s.step(0.004, &KeyFrame::default(), &c, &mut f);
            }
            assert!(s.gameplay.stats.health <= 0.9, "os tiros acertam");
            let mut out = RenderList::default();
            out.begin(crate::gfx::LOGICAL_HD);
            s.render(&mut out, &Wide, &f, &c);
            s.restart(&settings);
            assert_eq!(format!("{:?}", s.scene.encounter.as_ref().unwrap().state()), clean);
            assert!(s.met.is_empty() && s.gameplay.stats.health == 1.0);
        }
    }
}

#[cfg(test)]
struct Wide;

#[cfg(test)]
impl TextMetrics for Wide {
    fn measure(&self, _: crate::gfx::FontId, size: f32, s: &str) -> f32 {
        s.len() as f32 * size * 0.5
    }
}
