//! Áudio da música com `kira`: `Inst.ogg` + vozes sincronizadas.
//!
//! Vozes aceitas: `Voices.ogg` (FNF antigo), ou separadas por personagem
//! como no FNF v0.8 (`Voices-bf.ogg` + `Voices-dad.ogg`) e na Psych 1.0
//! (`Voices-Player.ogg` + `Voices-Opponent.ogg`). Só as vozes do jogador
//! são silenciadas no miss.
//!
//! A posição real de reprodução do `Inst` é o **relógio mestre** em ms.
//! O `kira` só atualiza a posição a cada bloco de áudio (~5-20 ms), então o
//! relógio anda com o tempo real do frame e só é puxado aos poucos para a
//! posição do áudio ([`SmoothClock`]); assim o scroll das notas não treme.
//!
//! Sem dispositivo de áudio ou sem os `.ogg`, cai num relógio de fallback
//! baseado em `Instant`, para a janela abrir e o scroll funcionar mesmo assim.

use kira::clock::{ClockHandle, ClockSpeed};
use kira::sound::static_sound::{StaticSoundData, StaticSoundHandle};
use kira::sound::PlaybackState;
use kira::{AudioManager, AudioManagerSettings, Decibels, DefaultBackend, Tween};
use crate::spectrum::{beat_levels, Analyzer, Levels, BARS};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

/// Diferença máxima entre Voices e Inst antes de ressincronizar (FNF usa 20 ms).
const RESYNC_THRESHOLD_S: f64 = 0.020;
/// Quanto tempo a estimativa da posição do áudio pode extrapolar desde a
/// última mudança (um pouco mais que um bloco de áudio).
const MAX_EXTRAPOLATION_MS: f64 = 30.0;
/// Erro (relógio x áudio) acima do qual o relógio pula direto para o áudio.
const HARD_RESYNC_MS: f64 = 60.0;
/// Fração do erro corrigida por frame (filtro que esconde os blocos do áudio).
const DRIFT_CORRECTION: f64 = 0.08;
/// Intervalo mínimo entre dois resyncs das vozes: a posição do kira só anda
/// de bloco em bloco, então logo depois de um seek ela ainda pode ler o valor
/// antigo e disparar outro seek (tranco).
const RESYNC_COOLDOWN: Duration = Duration::from_millis(250);
/// Frames seguidos com desvio acima do limite antes do seek: uma leitura
/// desatualizada (callback de áudio entre as leituras) dura um frame só.
const RESYNC_STRIKES: u8 = 3;
/// Uma voz que continua a desviar depois de tantos seeks não vai alinhar: cada seek é um estalo, então ela para de ser mexida.
const MAX_SEEKS: u8 = 8;
/// Não ressincroniza no começo (posições perto de 0 ainda instáveis).
const RESYNC_MIN_POS_S: f64 = 0.1;
/// Stem que acaba antes do Inst: perto do fim dele não há seek nem resync.
const STEM_END_MARGIN_S: f64 = 0.05;
/// Atraso de agendamento para Inst e Voices começarem no mesmo tick.
const START_DELAY_TICKS: u64 = 30; // clock de 1000 ticks/s -> 30 ms

/// De onde vem o tempo da música.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClockSource {
    /// Posição real do `Inst.ogg` no kira.
    Audio,
    /// Sem áudio: relógio de parede.
    Fallback,
}

struct KiraTracks {
    manager: AudioManager<DefaultBackend>,
    inst_data: StaticSoundData,
    /// (dados, é do jogador?)
    voices_data: Vec<(StaticSoundData, bool)>,
    inst: Option<StaticSoundHandle>,
    voices: Vec<(StaticSoundHandle, bool)>,
    /// Duração (s) de cada voz tocando, na ordem de `voices`.
    voice_lens: Vec<f64>,
    /// Frames seguidos com desvio, por voz (mesma ordem de `voices`).
    drift_strikes: Vec<u8>,
    /// Seeks já feitos em cada voz nesta partida.
    seeks: Vec<u8>,
    last_resync: Option<Instant>,
    clock: Option<ClockHandle>,
}

/// Efeito sonoro no cache: pronto (`None` = arquivo ruim) ou sendo
/// decodificado numa thread; o `bool` pede para tocar quando ficar pronto.
enum Sfx {
    Ready(Option<StaticSoundData>),
    Loading(Receiver<Option<StaticSoundData>>, bool),
}

/// Decodifica `path` numa thread separada. Sem thread, decodifica na hora
/// (comportamento antigo) em vez de falhar.
fn spawn_decode(path: &Path) -> Sfx {
    let decode = |p: &Path| decode_tolerant(p).map_err(|e| eprintln!("[audio] {}: {e}", p.display())).ok();
    let (tx, rx) = mpsc::channel();
    let p = path.to_path_buf();
    let spawned = std::thread::Builder::new().name("sfx-decode".into()).spawn(move || {
        let _ = tx.send(decode(&p));
    });
    match spawned {
        Ok(_) => Sfx::Loading(rx, false),
        Err(e) => {
            eprintln!("[audio] sem thread de decodificação ({e}): decodificando na hora");
            Sfx::Ready(decode(path))
        }
    }
}

/// Uma voz precisa de seek para alcançar o Inst? Nunca para uma stem que já
/// acabou (ou está no fim): o FNF v0.8 tem vozes mais curtas que o Inst.
pub fn needs_resync(voice_s: f64, inst_s: f64, voice_len_s: f64) -> bool {
    voice_s.is_finite()
        && inst_s.is_finite()
        && inst_s < voice_len_s - STEM_END_MARGIN_S
        && (voice_s - inst_s).abs() > RESYNC_THRESHOLD_S
}

/// Posição segura para seek numa stem: `None` se `pos_s` já passou do fim dela.
pub fn stem_seek_target(pos_s: f64, len_s: f64) -> Option<f64> {
    (pos_s.is_finite() && pos_s < len_s - STEM_END_MARGIN_S).then_some(pos_s.max(0.0))
}

/// Nomes de personagem para o arquivo de voz: o id e, se tiver sufixo, a
/// base (`bf-car` -> `bf-car`, `bf`), como o `playerVocals` padrão do v0.8.
fn voice_names(id: &str) -> Vec<String> {
    let id = id.trim();
    let mut v = vec![id.to_string()];
    if let Some((base, _)) = id.split_once('-') {
        if !base.is_empty() {
            v.push(base.to_string());
        }
    }
    v.retain(|n| !n.is_empty() && !n.contains('/') && !n.contains(".."));
    v
}

/// Grupos de vozes com alternativas por papel: `(arquivos, é do jogador?)`.
/// Com variação (`erect`), as stems `Voices-<char>-<var>.ogg` vêm primeiro.
pub fn voice_groups(player: Option<&str>, opponent: Option<&str>, variation: Option<&str>) -> Vec<Vec<(Vec<String>, bool)>> {
    let var = variation.map(str::trim).filter(|v| !v.is_empty() && !v.contains('/'));
    let mut groups = Vec::new();
    let suffixes: Vec<String> = var.map(|v| format!("-{v}")).into_iter().chain([String::new()]).collect();
    for suf in &suffixes {
        groups.push(vec![(vec![format!("Voices{suf}.ogg")], true)]);
        if player.is_some() || opponent.is_some() {
            let mut g = Vec::new();
            if let Some(p) = player {
                g.push((voice_names(p).iter().map(|n| format!("Voices-{n}{suf}.ogg")).collect(), true));
            }
            if let Some(o) = opponent {
                g.push((voice_names(o).iter().map(|n| format!("Voices-{n}{suf}.ogg")).collect(), false));
            }
            groups.push(g);
        }
    }
    groups.push(vec![(vec!["Voices-Player.ogg".to_string()], true), (vec!["Voices-Opponent.ogg".to_string()], false)]);
    groups
}

/// `dir/file` exato ou ignorando maiúsculas, em Ogg ou noutro formato de som.
pub(crate) fn audio_file(dir: &Path, file: &str) -> Option<std::path::PathBuf> {
    crate::assets::find_song_sound(dir, file)
}

/// Arquivos de voz a procurar: `(arquivo, é do jogador?)`, em grupos; o
/// primeiro grupo com algum arquivo existente é usado.
/// (Vista simples de [`voice_groups`] sem variação: primeira alternativa de cada papel.)
pub fn voice_candidates(player: Option<&str>, opponent: Option<&str>) -> Vec<Vec<(String, bool)>> {
    voice_groups(player, opponent, None)
        .into_iter()
        .map(|g| g.into_iter().filter_map(|(alts, p)| alts.into_iter().next().map(|f| (f, p))).collect())
        .collect()
}

/// Que arquivos formam a música.
#[derive(Debug, Clone, Copy, Default)]
pub struct Stems<'a> {
    /// Donos das vozes (`Voices-<x>.ogg`).
    pub player: Option<&'a str>,
    pub opponent: Option<&'a str>,
    /// Sufixo do `Inst-<x>.ogg`; `None` = `Inst.ogg`.
    pub inst: Option<&'a str>,
    /// Sufixo das vozes (`Voices-<dono>-<x>.ogg`).
    pub voices: Option<&'a str>,
    /// As vozes sem sufixo servem para este `Inst`? Se não, faltando as da variação a música toca só com o instrumental:
    /// as vozes da música comum ficariam fora de tempo.
    pub common_voices: bool,
}

/// Grupos de vozes que combinam com o `Inst` que vai tocar. `own_inst` = achou o da variação.
fn matching_voices(s: &Stems, own_inst: bool) -> Vec<Vec<(Vec<String>, bool)>> {
    let fell_back = s.inst.is_some() && !own_inst;
    let suffix = s.voices.filter(|_| s.common_voices || !fell_back);
    let mut groups = voice_groups(s.player, s.opponent, suffix);
    if let Some(v) = suffix.filter(|_| own_inst && !s.common_voices) {
        let end = format!("-{v}.ogg");
        groups.retain(|g| g.iter().all(|(files, _)| files.iter().all(|f| f.ends_with(&end))));
    }
    groups
}

/// Abre as vozes do primeiro grupo que tem alguma que toque. Um arquivo estragado não cala a música: tenta o nome alternativo e,
/// se o grupo inteiro falhar, o grupo seguinte. Devolve também os avisos.
fn open_voices<S>(dir: &Path, groups: Vec<Vec<(Vec<String>, bool)>>, open: &mut dyn FnMut(&Path) -> Result<S, String>) -> (Vec<(S, bool)>, Vec<String>) {
    let (mut warnings, mut tried): (Vec<String>, Vec<PathBuf>) = (Vec::new(), Vec::new());
    // Se nada abrir, o aviso que conta é o dos arquivos que a música pediu, não o dos substitutos.
    let mut asked = None;
    for g in groups {
        let (mut found, mut missing) = (Vec::new(), Vec::new());
        for (alts, is_player) in g {
            let files: Vec<PathBuf> = alts.iter().filter_map(|f| audio_file(dir, f)).filter(|p| !tried.contains(p)).collect();
            if files.is_empty() {
                missing.push(format!("sem {}", dir.join(alts.first().map_or("Voices.ogg", String::as_str)).display()));
            }
            for path in files {
                let opened = open(&path);
                tried.push(path.clone());
                match opened {
                    Ok(d) => {
                        found.push((d, is_player));
                        break;
                    }
                    Err(e) => warnings.push(format!("erro ao decodificar {}: {e}", path.display())),
                }
            }
        }
        if !found.is_empty() {
            warnings.extend(missing);
            return (found, warnings);
        }
        if asked.is_none() && !warnings.is_empty() {
            asked = Some(warnings.len());
        }
    }
    warnings.truncate(asked.unwrap_or(0));
    (Vec::new(), warnings)
}

enum Phase {
    Idle,
    /// Contagem antes da música: tempo negativo até 0.
    CountIn { started: Instant, lead_in_ms: f64 },
    Playing,
    Finished,
}

/// Relógio da música que anda com o tempo real e corrige devagar o erro em
/// relação à posição do áudio. A posição do `kira` só muda de bloco em bloco
/// (512 amostras = ~10,7 ms); usá-la direto faz as notas andarem aos trancos
/// (0, 13, 26, 40 px por frame em vez de um passo constante).
#[derive(Debug, Clone, Copy)]
pub struct SmoothClock {
    value_ms: f64,
    last_frame: Instant,
}

impl SmoothClock {
    pub fn new(value_ms: f64, now: Instant) -> Self {
        Self { value_ms, last_frame: now }
    }

    pub fn value_ms(&self) -> f64 {
        self.value_ms
    }

    /// Avança até `now` e puxa o valor na direção de `audio_ms`.
    pub fn advance(&mut self, now: Instant, audio_ms: f64) -> f64 {
        let dt = now.duration_since(self.last_frame).as_secs_f64() * 1000.0;
        self.last_frame = now;
        self.step(dt, audio_ms)
    }

    /// Mesmo que [`advance`](Self::advance), com o `dt` em ms (testes).
    pub fn step(&mut self, dt_ms: f64, audio_ms: f64) -> f64 {
        let predicted = self.value_ms + dt_ms.max(0.0);
        let err = audio_ms - predicted;
        self.value_ms = if err.abs() > HARD_RESYNC_MS {
            audio_ms // travada, seek ou o áudio pulou: confia no áudio
        } else {
            // Nunca volta no tempo por causa da correção.
            (predicted + err * DRIFT_CORRECTION).max(self.value_ms)
        };
        self.value_ms
    }
}

pub struct SongAudio {
    tracks: Option<KiraTracks>,
    phase: Phase,
    source: ClockSource,
    /// Duração da música em ms (do Inst ou, no fallback, estimada pelo chart).
    length_ms: f64,
    voices_muted: bool,
    // Suavização do relógio
    last_audio_ms: f64,
    last_audio_at: Instant,
    smoothed_ms: f64,
    /// Relógio suave que acompanha o áudio.
    clock: SmoothClock,
    /// Quando o Inst foi agendado (para a contagem emendar sem pausa).
    playback_started: Instant,
    // Fallback
    fallback_start: Option<Instant>,
    paused_at_ms: Option<f64>,
    warnings: Vec<String>,
    /// Efeitos já decodificados (trovão, trem...).
    sfx_cache: std::collections::HashMap<std::path::PathBuf, Sfx>,
    /// Volume geral no zero.
    silenced: bool,
    /// Espectro do `Inst` para props reativos; criado no primeiro pedido.
    analyzer: Option<Box<Analyzer>>,
}

impl SongAudio {
    /// Carrega `Inst.ogg` e `Voices.ogg` de `song_dir`. Nunca falha: em caso de
    /// erro usa o relógio de fallback e registra o motivo em `warnings()`.
    /// `fallback_length_ms` é usado quando não há áudio (ex.: fim do chart + 2 s).
    pub fn load(song_dir: impl AsRef<Path>, needs_voices: bool, fallback_length_ms: f64) -> Self {
        Self::load_for(song_dir, needs_voices, fallback_length_ms, None, None)
    }

    /// Como [`load`](Self::load), procurando também `Voices-<jogador>.ogg` e
    /// `Voices-<oponente>.ogg` (FNF v0.8).
    pub fn load_for(
        song_dir: impl AsRef<Path>,
        needs_voices: bool,
        fallback_length_ms: f64,
        player: Option<&str>,
        opponent: Option<&str>,
    ) -> Self {
        Self::load_variant(song_dir, needs_voices, fallback_length_ms, player, opponent, None)
    }

    /// Como [`load_for`](Self::load_for), com a variação do v0.8 (`erect`...):
    /// `Inst-<var>.ogg` e `Voices-<char>-<var>.ogg`, caindo nos arquivos sem sufixo.
    pub fn load_variant(
        song_dir: impl AsRef<Path>,
        needs_voices: bool,
        fallback_length_ms: f64,
        player: Option<&str>,
        opponent: Option<&str>,
        variation: Option<&str>,
    ) -> Self {
        let stems = Stems { player, opponent, inst: variation, voices: variation, common_voices: true };
        Self::load_stems(song_dir, needs_voices, fallback_length_ms, &stems)
    }

    /// Como [`load`](Self::load), com os arquivos de `stems`. O que faltar vira aviso, nunca erro.
    pub fn load_stems(song_dir: impl AsRef<Path>, needs_voices: bool, fallback_length_ms: f64, stems: &Stems) -> Self {
        let dir = song_dir.as_ref();
        let mut warnings = Vec::new();
        let tracks = match Self::load_tracks(dir, needs_voices, stems, &mut warnings) {
            Ok(t) => Some(t),
            Err(e) => {
                warnings.push(e);
                None
            }
        };
        let (source, length_ms) = match &tracks {
            Some(t) => (ClockSource::Audio, t.inst_data.duration().as_secs_f64() * 1000.0),
            None => (ClockSource::Fallback, fallback_length_ms),
        };
        Self {
            tracks,
            phase: Phase::Idle,
            source,
            length_ms,
            voices_muted: false,
            last_audio_ms: 0.0,
            last_audio_at: Instant::now(),
            smoothed_ms: 0.0,
            clock: SmoothClock::new(0.0, Instant::now()),
            playback_started: Instant::now(),
            fallback_start: None,
            paused_at_ms: None,
            warnings,
            sfx_cache: Default::default(),
            silenced: false,
            analyzer: None,
        }
    }

    /// Toca um efeito sonoro solto (sem sincronia com a música). Sem áudio
    /// ou sem o arquivo, não faz nada.
    /// Na primeira vez o arquivo é decodificado numa thread (sem travar o
    /// frame) e toca assim que ficar pronto, em [`poll_sounds`](Self::poll_sounds).
    pub fn play_sound(&mut self, path: &Path) {
        let Some(t) = self.tracks.as_mut() else { return };
        match self.sfx_cache.entry(path.to_path_buf()).or_insert_with(|| spawn_decode(path)) {
            Sfx::Loading(_, want) => *want = true,
            Sfx::Ready(Some(d)) => {
                if let Err(e) = t.manager.play(d.clone()) {
                    eprintln!("[audio] falha ao tocar {}: {e}", path.display());
                }
            }
            Sfx::Ready(None) => {}
        }
    }

    /// Há saída de som?
    pub fn is_audible(&self) -> bool {
        self.tracks.is_some()
    }

    /// A música desta partida, sem as vozes, a partir de `from_ms`, em laço. `None` = não há saída de som.
    pub fn inst_from(&self, from_ms: f64) -> Option<StaticSoundData> {
        let data = &self.tracks.as_ref()?.inst_data;
        let from = (from_ms / 1000.0).max(0.0);
        let from = if from < data.duration().as_secs_f64() { from } else { 0.0 };
        Some(data.clone().start_position(from).loop_region(..))
    }

    /// Toca um som já decodificado (o de uma cutscene), fora do relógio da música.
    pub fn play_clip(&mut self, data: StaticSoundData) -> Option<StaticSoundHandle> {
        let t = self.tracks.as_mut()?;
        t.manager.play(data).map_err(|e| eprintln!("[audio] falha ao tocar a cutscene: {e}")).ok()
    }

    /// Recolhe os efeitos que terminaram de decodificar e toca os pedidos.
    fn poll_sounds(&mut self) {
        let Some(t) = self.tracks.as_mut() else { return };
        for (path, s) in self.sfx_cache.iter_mut() {
            let Sfx::Loading(rx, want) = s else { continue };
            let done = match rx.try_recv() {
                Ok(d) => d,
                Err(TryRecvError::Empty) => continue,
                Err(TryRecvError::Disconnected) => None,
            };
            if let (true, Some(d)) = (*want, done.as_ref()) {
                if let Err(e) = t.manager.play(d.clone()) {
                    eprintln!("[audio] falha ao tocar {}: {e}", path.display());
                }
            }
            *s = Sfx::Ready(done);
        }
    }

    /// Volume geral linear (0..=1) aplicado na trilha principal do kira.
    /// Não mexe no relógio nem na sincronia das trilhas.
    pub fn set_master_volume(&mut self, linear: f32) {
        self.silenced = linear <= 0.001;
        if let Some(t) = self.tracks.as_mut() {
            t.manager.main_track().set_volume(linear_to_db(linear), Tween::default());
        }
    }

    /// Só relógio, sem tentar abrir áudio (útil em testes/headless).
    pub fn silent(length_ms: f64) -> Self {
        let mut s = Self::load(Path::new(""), false, length_ms);
        s.tracks = None;
        s.source = ClockSource::Fallback;
        s.warnings.clear();
        s
    }

    /// Arquivos de voz que [`load_tracks`](Self::load_tracks) vai abrir.
    fn voice_files(dir: &Path, needs_voices: bool, stems: &Stems, found_own: bool) -> Vec<PathBuf> {
        let groups = if needs_voices { matching_voices(stems, found_own) } else { Vec::new() };
        let files = |g: &Vec<(Vec<String>, bool)>| g.iter().filter_map(|(alts, _)| alts.iter().find_map(|f| audio_file(dir, f))).collect::<Vec<_>>();
        groups.iter().map(files).find(|f| !f.is_empty()).unwrap_or_default()
    }

    /// Os arquivos que [`load_stems`](Self::load_stems) vai abrir com os mesmos dados: `(Inst, vozes)`.
    pub fn stem_files(dir: &Path, needs_voices: bool, stems: &Stems) -> (Option<PathBuf>, Vec<PathBuf>) {
        let clean = |s: Option<&str>| s.map(str::trim).filter(|v| !v.is_empty() && !v.contains('/')).map(str::to_owned);
        let (inst, voices) = (clean(stems.inst), clean(stems.voices));
        let stems = Stems { inst: inst.as_deref(), voices: voices.as_deref(), ..*stems };
        let own = stems.inst.and_then(|v| audio_file(dir, &format!("Inst-{v}.ogg")));
        let found_own = own.is_some();
        (own.or_else(|| audio_file(dir, "Inst.ogg")), Self::voice_files(dir, needs_voices, &stems, found_own))
    }

    /// Começa a decodificar o que [`load_stems`](Self::load_stems) vai pedir com os mesmos dados.
    pub fn preload_stems(dir: &Path, needs_voices: bool, stems: &Stems) {
        let (inst, voices) = Self::stem_files(dir, needs_voices, stems);
        let wanted: Vec<PathBuf> = inst.into_iter().chain(voices).collect();
        crate::preload::want_sounds(&wanted);
    }

    fn load_tracks<'a>(
        dir: &Path,
        needs_voices: bool,
        stems: &Stems<'a>,
        warnings: &mut Vec<String>,
    ) -> Result<KiraTracks, String> {
        let clean = |s: Option<&'a str>| s.map(str::trim).filter(|v| !v.is_empty() && !v.contains('/'));
        let stems = Stems { inst: clean(stems.inst), voices: clean(stems.voices), ..*stems };
        let own_inst = stems.inst.and_then(|v| audio_file(dir, &format!("Inst-{v}.ogg")));
        let found_own = own_inst.is_some();
        if let Some(v) = stems.inst.filter(|_| !found_own) {
            warnings.push(format!("{} não encontrado: usando o Inst.ogg comum", dir.join(format!("Inst-{v}.ogg")).display()));
        }
        let inst_path = own_inst
            .or_else(|| audio_file(dir, "Inst.ogg"))
            .ok_or_else(|| format!("{} não encontrado: usando relógio de fallback", dir.join("Inst.ogg").display()))?;
        let mut wanted = vec![inst_path.clone()];
        wanted.extend(Self::voice_files(dir, needs_voices, &stems, found_own));
        crate::preload::want_sounds(&wanted);
        let inst_data =
            crate::preload::sound(&inst_path).map_err(|e| format!("erro ao decodificar {}: {e}", inst_path.display()))?;

        let mut voices_data: Vec<(StaticSoundData, bool)> = Vec::new();
        if needs_voices {
            let (found, notes) = open_voices(dir, matching_voices(&stems, found_own), &mut |p| crate::preload::sound(p));
            voices_data = found;
            let none = notes.is_empty() && voices_data.is_empty();
            warnings.extend(notes);
            if none {
                match stems.voices.filter(|_| found_own && !stems.common_voices) {
                    Some(v) => warnings.push(format!("sem vozes `-{v}` em {}: só o instrumental", dir.display())),
                    None => warnings.push(format!("nenhum arquivo de vozes em {}", dir.display())),
                }
            }
        }

        let manager = AudioManager::<DefaultBackend>::new(AudioManagerSettings::default())
            .map_err(|e| format!("sem dispositivo de áudio ({e}): usando relógio de fallback"))?;

        Ok(KiraTracks {
            manager,
            inst_data,
            voices_data,
            inst: None,
            voices: Vec::new(),
            voice_lens: Vec::new(),
            drift_strikes: Vec::new(),
            seeks: Vec::new(),
            last_resync: None,
            clock: None,
        })
    }

    pub fn source(&self) -> ClockSource {
        self.source
    }

    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    pub fn length_ms(&self) -> f64 {
        self.length_ms
    }

    pub fn has_voices(&self) -> bool {
        self.tracks.as_ref().is_some_and(|t| !t.voices_data.is_empty())
    }

    /// Começa com uma contagem de `lead_in_ms` (tempo negativo), como o
    /// countdown "3, 2, 1, Go!" do FNF.
    pub fn start(&mut self, lead_in_ms: f64) {
        self.paused_at_ms = None;
        self.smoothed_ms = -lead_in_ms;
        self.phase = Phase::CountIn { started: Instant::now(), lead_in_ms };
        if lead_in_ms <= 0.0 {
            self.begin_playback();
        }
    }

    /// Volta a tocar a partir de `to_ms`, sem decodificar nada de novo nem contagem. Uma pausa acaba.
    pub fn rewind(&mut self, to_ms: f64) {
        let to_ms = if to_ms.is_finite() { to_ms.clamp(0.0, self.length_ms) } else { 0.0 };
        if let Some(t) = self.tracks.as_mut() {
            let now = Tween { duration: Duration::from_millis(5), ..Default::default() };
            if let Some(mut h) = t.inst.take() {
                h.stop(now);
            }
            t.voices.drain(..).for_each(|(mut h, _)| h.stop(now));
        }
        (self.paused_at_ms, self.voices_muted, self.fallback_start) = (None, false, None);
        self.smoothed_ms = 0.0;
        self.begin_playback();
        if to_ms <= 0.0 {
            return;
        }
        self.smoothed_ms = to_ms;
        self.clock = SmoothClock::new(to_ms, Instant::now());
        match self.tracks.as_mut() {
            Some(t) => {
                t.inst.iter_mut().for_each(|h| h.seek_to(to_ms / 1000.0));
                for ((h, _), len) in t.voices.iter_mut().zip(&t.voice_lens) {
                    if let Some(p) = stem_seek_target(to_ms / 1000.0, *len) {
                        h.seek_to(p);
                    }
                }
            }
            None => self.fallback_start = Instant::now().checked_sub(Duration::from_secs_f64(to_ms / 1000.0)),
        }
    }

    fn begin_playback(&mut self) {
        self.phase = Phase::Playing;
        self.last_audio_ms = 0.0;
        self.last_audio_at = Instant::now();
        self.smoothed_ms = self.smoothed_ms.min(0.0);
        self.playback_started = Instant::now();
        self.clock = SmoothClock::new(self.smoothed_ms, self.playback_started);

        match self.tracks.as_mut() {
            Some(t) => {
                if let Err(e) = Self::play_synced(t) {
                    self.warnings.push(format!("falha ao tocar ({e}): usando relógio de fallback"));
                    self.tracks = None;
                    self.source = ClockSource::Fallback;
                    self.fallback_start = Some(Instant::now());
                }
            }
            None => self.fallback_start = Some(Instant::now()),
        }
    }

    /// Agenda Inst e Voices no mesmo tick de um clock do kira, garantindo
    /// que os dois comecem na mesma amostra.
    fn play_synced(t: &mut KiraTracks) -> Result<(), String> {
        let mut clock = t
            .manager
            .add_clock(ClockSpeed::TicksPerSecond(1000.0))
            .map_err(|e| e.to_string())?;
        let start = clock.time() + START_DELAY_TICKS;

        let inst = t
            .manager
            .play(t.inst_data.start_time(start))
            .map_err(|e| e.to_string())?;
        let mut voices = Vec::new();
        let mut lens = Vec::new();
        for (v, is_player) in &t.voices_data {
            voices.push((t.manager.play(v.start_time(start)).map_err(|e| e.to_string())?, *is_player));
            lens.push(v.duration().as_secs_f64());
        }
        clock.start();

        t.inst = Some(inst);
        t.drift_strikes = vec![0; voices.len()];
        t.seeks = vec![0; voices.len()];
        t.voices = voices;
        t.voice_lens = lens;
        t.last_resync = None;
        t.clock = Some(clock);
        Ok(())
    }

    /// Chame uma vez por frame antes de ler `position_ms()`.
    pub fn update(&mut self) {
        self.poll_sounds();
        let now = Instant::now();
        match self.phase {
            Phase::Idle | Phase::Finished => {}
            Phase::CountIn { .. } if self.paused_at_ms.is_some() => {}
            Phase::CountIn { started, lead_in_ms } => {
                let t = now.duration_since(started).as_secs_f64() * 1000.0 - lead_in_ms;
                self.smoothed_ms = t.min(0.0);
                // Com áudio, o Inst é agendado START_DELAY_TICKS ms à frente:
                // dispara antes para o tempo 0 cair no fim da contagem.
                let delay = if self.tracks.is_some() { START_DELAY_TICKS as f64 } else { 0.0 };
                if t >= -delay {
                    self.begin_playback();
                }
            }
            Phase::Playing => {
                if self.paused_at_ms.is_some() {
                    return;
                }
                match self.tracks.as_mut() {
                    Some(t) => {
                        let Some(inst) = t.inst.as_ref() else { return };
                        let audio_ms = inst.position() * 1000.0;
                        if inst.state() == PlaybackState::Stopped {
                            self.phase = Phase::Finished;
                            self.smoothed_ms = self.length_ms;
                            return;
                        }
                        if audio_ms <= 0.0 {
                            // Ainda no atraso de agendamento: segue o tempo real até 0.
                            let since = now.duration_since(self.playback_started).as_secs_f64() * 1000.0;
                            self.smoothed_ms = (since - START_DELAY_TICKS as f64).min(0.0);
                            self.clock = SmoothClock::new(self.smoothed_ms, now);
                            return;
                        }
                        if (audio_ms - self.last_audio_ms).abs() > f64::EPSILON {
                            self.last_audio_ms = audio_ms;
                            self.last_audio_at = now;
                        }
                        let extra = (now.duration_since(self.last_audio_at).as_secs_f64() * 1000.0)
                            .min(MAX_EXTRAPOLATION_MS);
                        self.smoothed_ms = self.clock.advance(now, self.last_audio_ms + extra);

                        // Ressincroniza Voices se derivar por RESYNC_STRIKES frames
                        // seguidos (com intervalo mínimo e nunca numa stem que já
                        // acabou). Usa a mesma leitura do Inst que o relógio usou.
                        let inst_pos = audio_ms / 1000.0;
                        let cooled = t.last_resync.is_none_or(|at| now.duration_since(at) >= RESYNC_COOLDOWN);
                        let inst_ok = inst_pos > RESYNC_MIN_POS_S && inst.state() == PlaybackState::Playing;
                        let mut did = false;
                        for (i, (v, _)) in t.voices.iter_mut().enumerate() {
                            let len = t.voice_lens.get(i).copied().unwrap_or(f64::INFINITY);
                            let Some(strikes) = t.drift_strikes.get_mut(i) else { continue };
                            let drift = inst_ok
                                && v.state() == PlaybackState::Playing
                                && needs_resync(v.position(), inst_pos, len);
                            *strikes = if drift { strikes.saturating_add(1) } else { 0 };
                            let Some(seeks) = t.seeks.get_mut(i).filter(|n| **n < MAX_SEEKS) else { continue };
                            if cooled && *strikes >= RESYNC_STRIKES {
                                *seeks += 1;
                                if *seeks == MAX_SEEKS {
                                    eprintln!("[audio] WARN: a voz {i} não fica junto do Inst nem reposicionada; segue como está");
                                }
                                v.seek_to(inst_pos);
                                *strikes = 0;
                                did = true;
                            }
                        }
                        if did {
                            t.last_resync = Some(now);
                        }
                    }
                    None => {
                        let start = *self.fallback_start.get_or_insert(now);
                        self.smoothed_ms = now.duration_since(start).as_secs_f64() * 1000.0;
                        if self.smoothed_ms >= self.length_ms {
                            self.smoothed_ms = self.length_ms;
                            self.phase = Phase::Finished;
                        }
                    }
                }
            }
        }
    }

    /// Tempo da música em ms (negativo durante a contagem).
    pub fn position_ms(&self) -> f64 {
        self.smoothed_ms
    }

    /// Alturas de um visualizador neste frame, para props reativos. Só lê as amostras já decodificadas do `Inst` na posição
    /// do relógio: não mexe na reprodução nem na sincronia. Sem áudio, as barras seguem a batida (`beat`, em batidas desde
    /// o começo). Antes da música e com o volume no zero ficam apagadas, como no V-Slice.
    /// Não aloca depois do primeiro pedido.
    pub fn spectrum(&mut self, dt: f32, beat: f64) -> Levels {
        if self.silenced || !matches!(self.phase, Phase::Playing) {
            return [0.0; BARS];
        }
        let at_s = self.smoothed_ms / 1000.0;
        let analyzer = self.analyzer.get_or_insert_with(Default::default);
        match &self.tracks {
            Some(t) => analyzer.update(&t.inst_data.frames, t.inst_data.sample_rate, at_s, dt),
            None => analyzer.approach(beat_levels(beat), dt),
        }
    }

    /// O volume do `Inst` neste instante, 0 a 1 (o `amplitude` de um `FlxSound`): o pico dos últimos 23 ms. Só lê as amostras já
    /// decodificadas. Sem áudio, na contagem e com o volume no zero: 0.
    pub fn amplitude(&self) -> f32 {
        const WINDOW: usize = 1024;
        let Some(t) = self.tracks.as_ref().filter(|_| !self.silenced && matches!(self.phase, Phase::Playing)) else { return 0.0 };
        let end = (self.smoothed_ms.max(0.0) / 1000.0 * f64::from(t.inst_data.sample_rate)) as usize;
        let all = &t.inst_data.frames;
        let end = end.min(all.len());
        let peak = |f: &kira::Frame| (f.left.abs() + f.right.abs()) * 0.5;
        all[end.saturating_sub(WINDOW)..end].iter().map(peak).filter(|v| v.is_finite()).fold(0.0, f32::max).min(1.0)
    }

    pub fn is_playing(&self) -> bool {
        matches!(self.phase, Phase::Playing | Phase::CountIn { .. }) && self.paused_at_ms.is_none()
    }

    pub fn is_finished(&self) -> bool {
        matches!(self.phase, Phase::Finished)
    }

    /// Muta/desmuta `Voices.ogg` (miss do jogador muta, igual ao FNF).
    pub fn set_voices_muted(&mut self, muted: bool) {
        if self.voices_muted == muted {
            return;
        }
        self.voices_muted = muted;
        if let Some(t) = self.tracks.as_mut() {
            let vol = if muted { Decibels::SILENCE } else { Decibels::IDENTITY };
            for (v, _) in t.voices.iter_mut().filter(|(_, p)| *p) {
                v.set_volume(vol, Tween { duration: Duration::from_millis(5), ..Default::default() });
            }
        }
    }

    pub fn voices_muted(&self) -> bool {
        self.voices_muted
    }

    pub fn toggle_pause(&mut self) {
        if let Phase::CountIn { started, lead_in_ms } = &mut self.phase {
            // A contagem é só o relógio: ao voltar, ela segue de onde estava.
            match self.paused_at_ms.take() {
                None => self.paused_at_ms = Some(self.smoothed_ms),
                Some(at) => *started = Instant::now().checked_sub(Duration::from_secs_f64((at + *lead_in_ms).max(0.0) / 1000.0)).unwrap_or(*started),
            }
            return;
        }
        if !matches!(self.phase, Phase::Playing) {
            return;
        }
        let tween = Tween::default();
        match self.paused_at_ms.take() {
            None => {
                self.paused_at_ms = Some(self.smoothed_ms);
                if let Some(t) = self.tracks.as_mut() {
                    t.inst.iter_mut().chain(t.voices.iter_mut().map(|(h, _)| h)).for_each(|h| h.pause(tween));
                }
            }
            Some(at) => {
                match self.tracks.as_mut() {
                    Some(t) => {
                        let pos = (at / 1000.0).max(0.0);
                        for h in t.inst.iter_mut() {
                            h.seek_to(pos);
                            h.resume(tween);
                        }
                        // Stem curta que já acabou: sem seek além do fim.
                        for (i, (h, _)) in t.voices.iter_mut().enumerate() {
                            let len = t.voice_lens.get(i).copied().unwrap_or(f64::INFINITY);
                            if let Some(p) = stem_seek_target(pos, len) {
                                h.seek_to(p);
                            }
                            h.resume(tween);
                        }
                        t.last_resync = Some(Instant::now());
                        t.drift_strikes.iter_mut().for_each(|s| *s = 0);
                        self.last_audio_ms = at;
                        self.last_audio_at = Instant::now();
                        self.clock = SmoothClock::new(at, Instant::now());
                    }
                    None => {
                        self.fallback_start =
                            Some(Instant::now() - Duration::from_secs_f64(at.max(0.0) / 1000.0));
                    }
                }
            }
        }
    }

    pub fn is_paused(&self) -> bool {
        self.paused_at_ms.is_some()
    }
}

/// CRC-32 do Ogg (polinômio 0x04C11DB7, sem reflexão, início 0).
pub fn ogg_crc(data: &[u8]) -> u32 {
    let mut crc = 0u32;
    for &byte in data {
        crc ^= (byte as u32) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 { (crc << 1) ^ 0x04C1_1DB7 } else { crc << 1 };
        }
    }
    crc
}

/// Cópia do arquivo Ogg com o flag de fim de stream (EOS) ligado na última
/// página e o CRC dela recalculado. `None` se não achar uma página válida
/// no fim ou se ela já tiver EOS.
pub fn ogg_mark_eos(bytes: &[u8]) -> Option<Vec<u8>> {
    let start = bytes.windows(4).rposition(|w| w == b"OggS")?;
    let header = bytes.get(start..start + 27)?;
    if header[5] & 0x04 != 0 {
        return None;
    }
    let nseg = header[26] as usize;
    let body: usize = bytes.get(start + 27..start + 27 + nseg)?.iter().map(|&b| b as usize).sum();
    let end = start + 27 + nseg + body;
    if end > bytes.len() {
        return None;
    }
    let mut out = bytes[..end].to_vec();
    out[start + 5] |= 0x04;
    out[start + 22..start + 26].fill(0);
    let crc = ogg_crc(&out[start..end]);
    out[start + 22..start + 26].copy_from_slice(&crc.to_le_bytes());
    Some(out)
}

/// Decodifica um `.ogg` tolerando a última página sem o flag EOS (caso do
/// `songs/spookeez/Voices-spooky.ogg` do FNF v0.8: o arquivo está completo,
/// mas o symphonia 0.6 acusa "unexpected end of file"). O arquivo em disco
/// não é alterado: a correção é feita numa cópia em memória.
pub fn decode_tolerant(path: &Path) -> Result<StaticSoundData, String> {
    let first = match StaticSoundData::from_file(path) {
        Ok(d) => return Ok(d),
        Err(e) => e.to_string(),
    };
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let (kind, why) = diagnose(&bytes);
    match ogg_mark_eos(&bytes).map(|fixed| StaticSoundData::from_cursor(std::io::Cursor::new(fixed))) {
        Some(Ok(d)) => {
            eprintln!("[audio] {}: última página Ogg sem EOS, corrigido em memória", path.display());
            Ok(d)
        }
        // Outro formato com extensão `.ogg`, ou um arquivo cortado: o `ffmpeg` do sistema ainda tira o que há nele.
        _ => match kind.and_then(|k| crate::video::read_audio(path, k)) {
            Some(d) => {
                let s = d.duration().as_secs_f64();
                crate::song::warn_once(format!("[audio] WARN arquivo=\"{}\" motivo=\"{why}\" ação=lido pelo ffmpeg ({s:.1}s)", path.display()));
                Ok(d)
            }
            None => Err(format!("{why} ({first})")),
        },
    }
}

/// O que há num arquivo de som que não abriu: o formato para o `ffmpeg`, se é um conhecido, e o motivo em palavras.
fn diagnose(bytes: &[u8]) -> (Option<&'static str>, &'static str) {
    match bytes {
        [] => (None, "arquivo vazio"),
        [b'O', b'g', b'g', b'S', ..] if bytes.len() < 64 * 1024 && !bytes.windows(7).any(|w| w == b"\x01vorbis") => (Some("ogg"), "Ogg sem Vorbis"),
        [b'O', b'g', b'g', b'S', ..] => (Some("ogg"), "Ogg cortado ou corrompido"),
        [b'I', b'D', b'3', ..] | [0xFF, 0xE0..=0xFF, ..] => (Some("mp3"), "é MP3, não Ogg"),
        [b'R', b'I', b'F', b'F', ..] => (Some("wav"), "é WAV, não Ogg"),
        [b'f', b'L', b'a', b'C', ..] => (Some("flac"), "é FLAC, não Ogg"),
        [_, _, _, _, b'f', b't', b'y', b'p', ..] => (Some("mov"), "é M4A, não Ogg"),
        _ if bytes.trim_ascii_start().starts_with(b"<") => (None, "é uma página HTML, não um som (download incompleto?)"),
        _ if bytes.starts_with(b"version https://git-lfs") => (None, "é um ponteiro do Git LFS, sem o som"),
        _ => (None, "formato desconhecido ou arquivo corrompido"),
    }
}

/// Efeitos sonoros do menu (`assets/sounds/*.ogg` no FNF).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MenuSfx {
    Scroll,
    Confirm,
    Cancel,
}

impl MenuSfx {
    pub const ALL: [MenuSfx; 3] = [Self::Scroll, Self::Confirm, Self::Cancel];

    pub fn file_stem(self) -> &'static str {
        match self {
            Self::Scroll => "scrollMenu",
            Self::Confirm => "confirmMenu",
            Self::Cancel => "cancelMenu",
        }
    }
}

/// Áudio dos menus: efeitos + `freakyMenu.ogg` em loop. Totalmente opcional:
/// sem arquivos (ou sem dispositivo) vira um objeto silencioso, e o relógio
/// do beat cai no relógio de parede. O `AudioManager` só é criado se existir
/// ao menos um `.ogg`, então os testes nunca abrem o dispositivo.
pub struct MenuAudio {
    manager: Option<AudioManager<DefaultBackend>>,
    sfx: [Option<StaticSoundData>; 3],
    music_data: Option<StaticSoundData>,
    music: Option<StaticSoundHandle>,
    music_paused: bool,
    /// A música de uma tela, no lugar da dos menus enquanto ela está aberta.
    theme: Option<StaticSoundHandle>,
    warnings: Vec<String>,
    volume: f32,
    /// Músicas saindo (tela de resultados): handle + segundos desde o início do fade.
    leaving: Vec<(StaticSoundHandle, f32)>,
}

/// Volume linear (0..=1) em decibéis (0 = silêncio).
pub fn linear_to_db(linear: f32) -> Decibels {
    if linear <= 0.001 {
        Decibels::SILENCE
    } else {
        Decibels(20.0 * linear.min(1.0).log10())
    }
}

impl MenuAudio {
    pub fn silent() -> Self {
        Self {
            manager: None,
            sfx: [None, None, None],
            music_data: None,
            music: None,
            music_paused: false,
            theme: None,
            warnings: Vec::new(),
            volume: 1.0,
            leaving: Vec::new(),
        }
    }

    /// `sfx_paths` na ordem de [`MenuSfx::ALL`].
    pub fn load(sfx_paths: [Option<std::path::PathBuf>; 3], music_path: Option<std::path::PathBuf>) -> Self {
        let mut s = Self::silent();
        let decode = |p: &Path, warnings: &mut Vec<String>| match decode_tolerant(p) {
            Ok(d) => Some(d),
            Err(e) => {
                warnings.push(format!("erro ao decodificar {}: {e}", p.display()));
                None
            }
        };
        for (slot, path) in s.sfx.iter_mut().zip(sfx_paths) {
            *slot = path.as_deref().and_then(|p| decode(p, &mut s.warnings));
        }
        s.music_data = music_path.as_deref().and_then(|p| decode(p, &mut s.warnings)).map(|d| d.loop_region(..));
        if s.sfx.iter().any(Option::is_some) || s.music_data.is_some() {
            match AudioManager::<DefaultBackend>::new(AudioManagerSettings::default()) {
                Ok(m) => s.manager = Some(m),
                Err(e) => s.warnings.push(format!("sem dispositivo de áudio para o menu: {e}")),
            }
        }
        s
    }

    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// Volume geral linear (0..=1). Só fala com o kira quando o valor muda.
    pub fn set_master_volume(&mut self, linear: f32) {
        let linear = linear.clamp(0.0, 1.0);
        if (linear - self.volume).abs() < 1e-4 {
            return;
        }
        self.volume = linear;
        if let Some(m) = self.manager.as_mut() {
            m.main_track().set_volume(linear_to_db(linear), Tween::default());
        }
    }

    pub fn play(&mut self, sfx: MenuSfx) {
        let idx = MenuSfx::ALL.iter().position(|s| *s == sfx).unwrap_or(0);
        if let (Some(m), Some(data)) = (self.manager.as_mut(), self.sfx[idx].as_ref()) {
            if let Err(e) = m.play(data.clone()) {
                self.warnings.push(format!("falha ao tocar {}: {e}", sfx.file_stem()));
            }
        }
    }

    /// Cria o `AudioManager` se ainda não existir (sem `.ogg` de menu ele
    /// não é aberto no `load`). `false` sem dispositivo de áudio.
    fn ensure_manager(&mut self) -> bool {
        if self.manager.is_none() {
            match AudioManager::<DefaultBackend>::new(AudioManagerSettings::default()) {
                Ok(mut m) => {
                    m.main_track().set_volume(linear_to_db(self.volume), Tween::default());
                    self.manager = Some(m);
                }
                Err(e) => self.warnings.push(format!("sem dispositivo de áudio: {e}")),
            }
        }
        self.manager.is_some()
    }

    /// Toca um som já decodificado na trilha principal (respeita o volume geral).
    pub fn play_data(&mut self, data: StaticSoundData) -> Option<StaticSoundHandle> {
        if !self.ensure_manager() {
            return None;
        }
        match self.manager.as_mut()?.play(data) {
            Ok(h) => Some(h),
            Err(e) => {
                self.warnings.push(format!("falha ao tocar som: {e}"));
                None
            }
        }
    }

    /// Saída da tela de resultados, como no `ResultState.hx`: volume vai a 0
    /// em 0,8 s, o pitch sobe para 3 em 0,1 s e desce para 0,5 em 0,4 s.
    pub fn fade_out(&mut self, handle: StaticSoundHandle) {
        self.leaving.push((handle, 0.0));
    }

    /// Avança os fades de [`fade_out`](Self::fade_out). Chamado todo frame.
    pub fn update(&mut self, dt: f32) {
        const FADE: f32 = 0.8;
        self.leaving.retain_mut(|(h, t)| {
            *t += dt;
            if *t >= FADE {
                h.stop(Tween::default());
                return false;
            }
            let rate = if *t < 0.1 { 1.0 + 20.0 * *t } else { (3.0 - 2.5 * (*t - 0.1) / 0.4).max(0.5) };
            let instant = Tween { duration: Duration::ZERO, ..Default::default() };
            h.set_volume(linear_to_db(1.0 - *t / FADE), instant);
            h.set_playback_rate(rate as f64, instant);
            true
        });
    }

    /// Começa a música do menu (não reinicia se já estiver tocando).
    pub fn start_music(&mut self) {
        if self.music.is_some() {
            self.resume_music();
            return;
        }
        if let (Some(m), Some(data)) = (self.manager.as_mut(), self.music_data.as_ref()) {
            match m.play(data.clone()) {
                Ok(h) => self.music = Some(h),
                Err(e) => self.warnings.push(format!("falha ao tocar música do menu: {e}")),
            }
        }
    }

    /// Para a música dos menus e toca `data` no lugar dela, do começo.
    pub fn start_theme(&mut self, data: StaticSoundData) {
        self.stop_theme(0.0);
        self.pause_music();
        self.theme = self.play_data(data);
    }

    /// A de [`start_theme`](Self::start_theme) some em `secs`. A dos menus só volta com [`resume_music`](Self::resume_music).
    pub fn stop_theme(&mut self, secs: f32) {
        if let Some(mut h) = self.theme.take() {
            h.stop(Tween { duration: Duration::from_secs_f32(secs.max(0.0)), ..Default::default() });
        }
    }

    /// Toca o som de um vídeo, no volume dos menus.
    pub fn play_clip(&mut self, data: StaticSoundData) -> Option<StaticSoundHandle> {
        if !self.ensure_manager() {
            return None;
        }
        self.manager.as_mut()?.play(data).map_err(|e| eprintln!("[audio] falha ao tocar o vídeo: {e}")).ok()
    }

    pub fn pause_music(&mut self) {
        if let Some(h) = self.music.as_mut() {
            h.pause(Tween::default());
            self.music_paused = true;
        }
    }

    pub fn resume_music(&mut self) {
        if let Some(h) = self.music.as_mut().filter(|_| self.music_paused) {
            h.resume(Tween::default());
            self.music_paused = false;
        }
    }

    /// Abaixa pitch e volume da música do menu (Character Select ao confirmar:
    /// `FlxTween` do pitch/volume). `pitch` e `volume` são os valores finais. Com a música de uma tela tocando, é a dela.
    pub fn duck_music(&mut self, pitch: f32, volume: f32, pitch_secs: f32, volume_secs: f32) {
        let tw = |secs: f32| Tween { duration: Duration::from_secs_f32(secs.max(0.0)), ..Default::default() };
        if let Some(h) = self.theme.as_mut().or(self.music.as_mut()) {
            h.set_playback_rate(pitch.max(0.05) as f64, tw(pitch_secs));
            h.set_volume(linear_to_db(volume), tw(volume_secs));
        }
    }

    /// Desfaz [`duck_music`](Self::duck_music): pitch 1 e volume cheio em `secs`.
    pub fn restore_music(&mut self, secs: f32) {
        self.duck_music(1.0, 1.0, secs, secs);
    }

    /// Posição da música do menu em ms, se ela estiver tocando de verdade.
    pub fn music_position_ms(&self) -> Option<f64> {
        let h = self.music.as_ref()?;
        (!self.music_paused && h.state() == PlaybackState::Playing).then(|| h.position() * 1000.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smooth_clock_hides_audio_blocks() {
        // Áudio a 48 kHz em blocos de 512 amostras, entregues aos pares
        // (callback de ~21 ms), e frames de 60 fps: a posição crua anda aos
        // trancos, o relógio suave anda ~16,7 ms por frame.
        let block = 512.0 / 48.0;
        let frame = 1000.0 / 60.0;
        let mut c = SmoothClock::new(0.0, std::time::Instant::now());
        let mut steps = Vec::new();
        let mut prev = 0.0;
        for i in 1..600 {
            let real = i as f64 * frame;
            let audio = (real / (2.0 * block)).floor() * 2.0 * block;
            let v = c.step(frame, audio);
            if i > 120 {
                steps.push(v - prev);
                assert!((v - real).abs() < 25.0, "erro {} no frame {i}", v - real);
            }
            prev = v;
        }
        let (min, max) = steps.iter().fold((f64::MAX, f64::MIN), |(a, b), s| (a.min(*s), b.max(*s)));
        assert!(min > 14.0 && max < 19.5, "passos entre {min} e {max}");
    }

    #[test]
    fn smooth_clock_resyncs_on_big_jump() {
        let mut c = SmoothClock::new(0.0, std::time::Instant::now());
        c.step(16.0, 16.0);
        assert_eq!(c.step(16.0, 5000.0), 5000.0);
    }

    #[test]
    fn ogg_eos_patch_keeps_crc_valid() {
        // Página mínima: cabeçalho + 1 segmento de 3 bytes, sem EOS.
        let mut page = b"OggS".to_vec();
        page.extend_from_slice(&[0, 0]); // versão, flags
        page.extend_from_slice(&[0; 8 + 4 + 4]); // granule, serial, seq
        page.extend_from_slice(&[0; 4]); // crc
        page.push(1); // nseg
        page.push(3); // tamanho
        page.extend_from_slice(b"abc");
        let crc = ogg_crc(&page);
        page[22..26].copy_from_slice(&crc.to_le_bytes());

        let fixed = ogg_mark_eos(&page).unwrap();
        assert_eq!(fixed[5] & 0x04, 0x04);
        let mut check = fixed.clone();
        check[22..26].fill(0);
        assert_eq!(u32::from_le_bytes(fixed[22..26].try_into().unwrap()), ogg_crc(&check));
        // Já com EOS: nada a fazer.
        assert!(ogg_mark_eos(&fixed).is_none());
        assert!(ogg_mark_eos(b"lixo").is_none());
    }

    #[test]
    fn voice_file_groups() {
        let g = voice_candidates(Some("bf"), Some("dad"));
        assert_eq!(g[0], [("Voices.ogg".to_string(), true)]);
        assert_eq!(g[1], [("Voices-bf.ogg".to_string(), true), ("Voices-dad.ogg".to_string(), false)]);
        assert_eq!(g[2][1], ("Voices-Opponent.ogg".to_string(), false));
        assert_eq!(voice_candidates(None, None).len(), 2);
    }

    #[test]
    fn variant_stems_and_safe_resync() {
        let g = voice_groups(Some("bf-car"), Some("mom-car"), Some("erect"));
        assert_eq!(g[0][0].0, ["Voices-erect.ogg"]);
        assert_eq!(g[1][0].0, ["Voices-bf-car-erect.ogg", "Voices-bf-erect.ogg"]);
        assert_eq!(g[1][1].0, ["Voices-mom-car-erect.ogg", "Voices-mom-erect.ogg"]);
        assert_eq!(g[3][0].0, ["Voices-bf-car.ogg", "Voices-bf.ogg"]);
        assert_eq!(g.last().unwrap()[0].0, ["Voices-Player.ogg"]);
        assert_eq!(voice_groups(None, None, Some("../x")).len(), 2);
        // Stem de 10 s com o Inst em 12 s: nada de seek.
        assert!(!needs_resync(10.0, 12.0, 10.0));
        assert!(needs_resync(4.0, 5.0, 10.0));
        assert!(!needs_resync(5.01, 5.0, 10.0));
        assert!(!needs_resync(f64::NAN, 5.0, 10.0));
        assert_eq!(stem_seek_target(12.0, 10.0), None);
        assert_eq!(stem_seek_target(3.0, 10.0), Some(3.0));
        assert_eq!(stem_seek_target(-1.0, 10.0), Some(0.0));
    }

    #[test]
    fn spectrum_without_audio_follows_the_beat_only_while_playing() {
        let mut a = SongAudio::silent(60_000.0);
        assert_eq!(a.spectrum(0.016, 0.0), [0.0; BARS], "parada");
        a.start(500.0);
        assert_eq!(a.spectrum(0.016, 0.0), [0.0; BARS], "contagem");
        a.start(0.0);
        assert!(a.spectrum(0.1, 0.0)[0] > 0.5);
        a.set_master_volume(0.0);
        assert_eq!(a.spectrum(0.1, 1.0), [0.0; BARS], "mudo");
    }

    #[test]
    fn voices_always_match_the_inst() {
        let own = Stems { player: Some("bf"), opponent: Some("dad"), inst: Some("erect"), voices: Some("erect"), common_voices: false };
        let first = |s: &Stems, own_inst| matching_voices(s, own_inst).iter().map(|g| g[0].0[0].clone()).collect::<Vec<_>>();
        // Com o Inst da variação, nada de vozes comuns; sem ele, nada das vozes da variação.
        assert_eq!(first(&own, true), ["Voices-erect.ogg", "Voices-bf-erect.ogg"]);
        assert_eq!(first(&own, false), ["Voices.ogg", "Voices-bf.ogg", "Voices-Player.ogg"]);
        // A variação usa o Inst comum (ou o formato mistura os dois): as dela primeiro, depois as comuns.
        let shared = Stems { common_voices: true, ..own };
        assert_eq!(first(&shared, true).len(), 5);
        assert_eq!(first(&Stems { inst: None, ..shared }, false)[0], "Voices-erect.ogg");
    }

    #[test]
    fn variant_inst_is_found() {
        let dir = std::env::temp_dir().join(format!("moonlua-audio-var-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("inst-ERECT.ogg"), b"nao e ogg").unwrap();
        let mut w = Vec::new();
        // Acha o arquivo (ignorando maiúsculas) e falha só na decodificação.
        let erect = Stems { inst: Some("erect"), ..Default::default() };
        let e = SongAudio::load_tracks(&dir, false, &erect, &mut w).err().unwrap_or_default();
        assert!(e.contains("decodificar"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn menu_audio_without_files_is_silent() {
        let mut a = MenuAudio::load([None, None, None], None);
        a.play(MenuSfx::Confirm);
        a.start_music();
        a.pause_music();
        assert!(a.music_position_ms().is_none());
        assert!(a.warnings().is_empty());
        let mut b = MenuAudio::load([Some("nao/existe.ogg".into()), None, None], None);
        b.play(MenuSfx::Scroll);
        assert_eq!(b.warnings().len(), 1);
    }

    #[test]
    fn a_broken_stem_falls_back_and_says_why() {
        let dir = std::env::temp_dir().join(format!("moonlua-stems-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for f in ["Voices-bf-car.ogg", "Voices-bf.ogg", "Voices-dad.ogg", "Voices-Player.ogg"] {
            std::fs::write(dir.join(f), f).unwrap();
        }
        let groups = || voice_groups(Some("bf-car"), Some("dad"), None);
        let run = |bad: &[&str]| {
            open_voices(&dir, groups(), &mut |p: &Path| {
                let n = p.file_name().unwrap().to_string_lossy().into_owned();
                if bad.contains(&n.as_str()) { Err("estragado".into()) } else { Ok(n) }
            })
        };
        assert_eq!(run(&[]), (vec![("Voices-bf-car.ogg".into(), true), ("Voices-dad.ogg".into(), false)], vec![]));
        // O nome alternativo entra no lugar.
        let (v, w) = run(&["Voices-bf-car.ogg"]);
        assert_eq!((v[0].0.as_str(), w.len()), ("Voices-bf.ogg", 1));
        assert!(w[0].contains("Voices-bf-car.ogg") && w[0].contains("estragado"), "{w:?}");
        // O grupo todo falhou: o seguinte.
        let (v, w) = run(&["Voices-bf-car.ogg", "Voices-bf.ogg", "Voices-dad.ogg"]);
        assert_eq!((v.len(), v[0].0.as_str(), w.len()), (1, "Voices-Player.ogg", 4));
        std::fs::remove_dir_all(&dir).unwrap();
        // O motivo em palavras.
        for (bytes, why) in [(&b""[..], "vazio"), (b"ID3xx", "MP3"), (b"RIFFxxxxWAVE", "WAV"), (b"<!doctype html>", "HTML"), (b"OggSxx", "Ogg"), (b"zzz", "desconhecido")] {
            assert!(diagnose(bytes).1.contains(why), "{why}");
        }
    }

    #[test]
    fn sfx_decode_runs_off_thread_and_tolerates_bad_files() {
        let Sfx::Loading(rx, want) = spawn_decode(Path::new("nao/existe.ogg")) else {
            return; // sem thread: caiu na decodificação na hora, também válido
        };
        assert!(!want);
        assert!(matches!(rx.recv_timeout(Duration::from_secs(5)), Ok(None)));
    }

    #[test]
    fn missing_files_fall_back_to_wall_clock() {
        let a = SongAudio::load("caminho/que/nao/existe", true, 5000.0);
        assert_eq!(a.source(), ClockSource::Fallback);
        assert_eq!(a.length_ms(), 5000.0);
        assert!(!a.warnings().is_empty());
    }

    #[test]
    fn fallback_clock_counts_in_then_advances() {
        let mut a = SongAudio::silent(10_000.0);
        a.start(50.0);
        a.update();
        assert!(a.position_ms() < 0.0);
        std::thread::sleep(Duration::from_millis(80));
        a.update(); // inicia a música
        std::thread::sleep(Duration::from_millis(20));
        a.update();
        assert!(a.position_ms() > 0.0);
        assert!(a.is_playing());
    }
}
