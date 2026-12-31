//! Parser de charts `.json` reais do Friday Night Funkin'.
//!
//! Suporta o formato base (v0.2.x) e o formato da Psych Engine:
//!
//! ```json
//! { "song": { "song": "Bopeebo", "bpm": 100, "speed": 1.1, "needsVoices": true,
//!   "notes": [ { "mustHitSection": true, "lengthInSteps": 16,
//!                "sectionNotes": [[strumTime, noteData, sustainLength, "tipo?"]] } ] } }
//! ```
//!
//! Também lê o formato **v2.0 do FNF v0.8** (`<musica>-chart.json` +
//! `<musica>-metadata.json`): notas `{"t": ms, "d": 0..7, "l": sustain, "k": tipo}`
//! por dificuldade (`d` 0..=3 jogador, 4..=7 oponente), `scrollSpeed` por
//! dificuldade, `timeChanges` (BPM) e eventos (`FocusCamera`, `PlayAnimation`...).
//!
//! E o formato da **Codename Engine** (`songs/<musica>/charts/<dif>.json`, marcado com
//! `codenameChart: true`): `strumLines` com `type` (0 oponente, 1 jogador, 2 adicional),
//! `characters` e notas `{"time", "id", "sLen", "type"}`; BPM no `meta.json` e eventos
//! `{"name", "time", "params"}` no chart e no `events.json`. Na mesma pasta `charts/` a
//! Codename aceita charts antigos/Psych, por isso o formato sai do conteúdo e não do caminho.
//!
//! Regra das lanes (igual ao FNF original): dentro de uma seção com
//! `mustHitSection = true`, `noteData` 0..=3 é do **jogador** e 4..=7 do
//! **oponente**. Com `mustHitSection = false` é o contrário, menos no Psych 1.0
//! (`"format": "psych_v1"`), em que a faixa já diz o lado.

use serde::Deserialize;
use serde_json::Value;
use std::path::Path;
use thiserror::Error;

use crate::mods::SongMeta;
use crate::song::{self, CodenameSite};

#[derive(Debug, Error)]
pub enum ChartError {
    #[error("falha ao ler o arquivo de chart: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON de chart inválido: {0}")]
    Json(#[from] serde_json::Error),
    #[error("chart inválido: {0}")]
    Invalid(String),
}

/// De quem é a nota.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    Opponent,
    Player,
}

/// Direção da lane (0..=3), na ordem do FNF: esquerda, baixo, cima, direita.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Direction {
    Left = 0,
    Down = 1,
    Up = 2,
    Right = 3,
}

impl Direction {
    pub const ALL: [Direction; 4] = [Self::Left, Self::Down, Self::Up, Self::Right];

    pub fn from_lane(lane: u8) -> Self {
        Self::ALL[(lane % 4) as usize]
    }

    pub fn index(self) -> usize {
        self as usize
    }
}

/// Uma nota já resolvida (tempo absoluto em ms, lado e direção definidos).
#[derive(Debug, Clone, PartialEq)]
pub struct Note {
    pub time_ms: f64,
    pub direction: Direction,
    pub side: Side,
    pub sustain_ms: f64,
    /// Tipo da nota (Psych: "Hurt Note", "Alt Animation"...). `None` = normal.
    pub kind: Option<String>,
    /// Índice da seção de origem (útil para câmera e animações alternativas).
    pub section: usize,
}

impl Note {
    pub fn end_ms(&self) -> f64 {
        self.time_ms + self.sustain_ms
    }
    pub fn is_sustain(&self) -> bool {
        self.sustain_ms > 0.0
    }
}

/// Mudança de BPM em um ponto absoluto da música.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BpmChange {
    pub time_ms: f64,
    pub step: f64,
    pub bpm: f64,
}

/// Informação de seção já com tempo absoluto (para câmera/foco no próximo passo).
#[derive(Debug, Clone, PartialEq)]
pub struct SectionInfo {
    pub start_ms: f64,
    pub beats: f64,
    pub must_hit: bool,
    pub bpm: f64,
}

/// Número, ou texto com um número: o editor do v0.8 às vezes grava `"char": "1"` (quase toda a Lit Up).
fn lenient_num(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str()?.trim().parse().ok()).filter(|n| n.is_finite())
}

/// Evento do chart (v0.8: `FocusCamera`, `PlayAnimation`, `ZoomCamera`...).
#[derive(Debug, Clone, PartialEq)]
pub struct SongEvent {
    pub time_ms: f64,
    pub kind: String,
    pub value: Value,
}

impl SongEvent {
    /// Alvo do `FocusCamera`: 0 = jogador, 1 = oponente, 2 = GF, -1 = um ponto fixo.
    pub fn focus_target(&self) -> Option<i64> {
        if self.kind != "FocusCamera" {
            return None;
        }
        self.value.as_i64().or_else(|| self.value.get("char").and_then(lenient_num).map(|c| c as i64))
    }

    /// Deslocamento `x`/`y` do `FocusCamera`, em pixels do mundo, somado ao ponto do alvo (alvo -1: o próprio ponto).
    pub fn focus_offset(&self) -> [f32; 2] {
        ["x", "y"].map(|k| self.value.get(k).and_then(lenient_num).unwrap_or(0.0) as f32)
    }
}

/// Chart pronto para gameplay.
#[derive(Debug, Clone)]
pub struct Chart {
    pub name: String,
    /// Artista (metadata do FNF v0.8). Aparece na tela de resultados.
    pub artist: Option<String>,
    pub bpm: f64,
    pub speed: f64,
    pub needs_voices: bool,
    pub player1: Option<String>,
    pub player2: Option<String>,
    /// `None` = não disse (vale a `gf` padrão); vazio = a música não tem ([`has_girlfriend`](Self::has_girlfriend)).
    pub gf: Option<String>,
    pub stage: Option<String>,
    /// Notas ordenadas por tempo.
    pub notes: Vec<Note>,
    pub sections: Vec<SectionInfo>,
    pub bpm_changes: Vec<BpmChange>,
    /// Eventos ordenados por tempo. Psych: `kind` = nome do evento e
    /// `value` = `{"value1", "value2"}` (`Hey!`/`Play Animation` viram `PlayAnimation`).
    pub events: Vec<SongEvent>,
    /// Variação do v0.8 (`erect`, `pico`...) pelo nome `*-chart-<var>.json`. Na Codename, o
    /// sufixo dos arquivos de áudio (`Inst-<var>.ogg`), se existir.
    pub variation: Option<String>,
    /// Voz do jogador quando não é a do `player1` (personagem trocado pelo escolhido no Select): o id original.
    pub player_voice: Option<String>,
    /// `playData.noteStyle` do v0.8 (`funkin`, `pixel`...).
    pub note_style: Option<String>,
    /// Só em músicas no layout/formato da Codename Engine.
    pub codename: Option<CodenameInfo>,
    pub files: SongFiles,
}

/// Que dificuldade tocou de verdade e que arquivos de áudio são dela.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SongFiles {
    /// Pasta da música: o id dela nos scripts (`Chart::name` é o nome exibido).
    pub song: Option<String>,
    /// Dificuldade do chart carregado, em minúsculas. Pode não ser a pedida, se ela faltar.
    pub difficulty: Option<String>,
    /// Sufixo do `Inst-<x>.ogg` (`playData.characters.instrumental`). `""` = o `Inst.ogg` comum, dito pela metadata;
    /// `None` = a metadata não diz (vale a variação).
    pub inst: Option<String>,
    /// `playerVocals`/`opponentVocals`: donos das vozes, em ordem.
    pub player_voices: Vec<String>,
    pub opponent_voices: Vec<String>,
    /// O que o chart pede para o Game Over (`gameOverChar`... da Psych).
    pub death: DeathFiles,
    /// Limites de munição que o chart declara (`"ammo"`).
    pub ammo: AmmoLimits,
    /// Folha de setas que o chart pede (`arrowSkin`).
    pub arrow_skin: Option<String>,
    /// Luzes piscantes desligadas nas opções: os scripts da Psych perguntam. Também é de quem abre a música.
    pub calm: bool,
    /// Pasta do mod de onde a música saiu. `None` = do jogo, ou montada sem [`load_song_pick`](crate::play::load_song_pick).
    pub owner: Option<std::path::PathBuf>,
    /// As skins do jogador. Como as regras, quem abre a música põe.
    pub skins: crate::skins::Worn,
    /// As regras com que a partida é montada. Não vem do chart: quem abre a música põe.
    pub modifiers: crate::modifiers::ModifierSet,
    /// O que foi pedido a [`load_song_pick`](crate::play::load_song_pick): serve para abrir a música noutra dificuldade.
    pub opened: Option<Box<Opened>>,
}

/// De onde uma música foi aberta.
#[derive(Debug, Clone, PartialEq)]
pub struct Opened {
    pub arg: std::path::PathBuf,
    pub pick: crate::play::SongPick,
}

/// `"ammo": 3` (todo tipo de nota que tem munição) ou `"ammo": {"Bullet": 3}`: quantas notas do tipo podem passar.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AmmoLimits {
    pub all: Option<u32>,
    pub kinds: std::collections::BTreeMap<String, u32>,
}

impl AmmoLimits {
    /// Mais que isto é o mesmo que não ter limite.
    pub const MAX: u32 = 999;

    /// Um valor que não é um número inteiro de 0 a [`MAX`](Self::MAX) é ignorado, com aviso: vale o limite do mod.
    fn parse(v: Option<&Value>, song: &str) -> Self {
        let mut out = Self::default();
        let count = |v: &Value| v.as_u64().and_then(|n| u32::try_from(n).ok()).filter(|n| *n <= Self::MAX);
        let bad = |what: &str, v: &Value| eprintln!("[chart] WARN: ammo{what} inválido em {song}: {v}; vale o limite do mod");
        match v {
            None | Some(Value::Null) => {}
            Some(Value::Object(map)) => {
                for (kind, v) in map {
                    match count(v) {
                        Some(n) => drop(out.kinds.insert(kind.clone(), n)),
                        None => bad(&format!(".{kind}"), v),
                    }
                }
            }
            Some(v) => match count(v) {
                Some(n) => out.all = Some(n),
                None => bad("", v),
            },
        }
        out
    }
}

/// Campos `gameOver*` de um chart da Psych. Vazios = os comuns.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DeathFiles {
    pub character: Option<String>,
    pub sound: Option<String>,
    pub music: Option<String>,
    pub end: Option<String>,
}

/// O que uma música da Codename tem a mais que os outros formatos.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CodenameInfo {
    /// Pasta da música (`songs/<folder>`): id do recorde e dos scripts. `Chart::name` é o nome exibido.
    pub folder: String,
    /// `vocalsSuffix` da strumline do jogador, sem o `-` (`Voices-<voz>.ogg`).
    pub player_voice: Option<String>,
    pub opponent_voice: Option<String>,
    /// As strumlines, na ordem do chart: os scripts as chamam pelo número.
    pub lines: Vec<Strumline>,
    /// Notas de uma quinta tecla do jogador, a de mecânica (barra de espaço): tempos, em ordem.
    pub extra_key: Vec<f64>,
    /// Mudanças de compasso: `(step em que começa, beats por compasso)`, em ordem. Vazio = 4/4 do começo ao fim.
    pub measures: Vec<(f64, f64)>,
    /// O que a escolha de personagem do mod deixa nos scripts: `(variável, valor)`.
    pub statics: Vec<(String, bool)>,
    /// Com o jogador noutra linha: o ponto do cenário em que fica quem ocupa cada lugar.
    pub spots: Option<[usize; 3]>,
}

impl CodenameInfo {
    /// Compasso em que `step` está, com fração, e em que step ele começa.
    pub fn measure_at(&self, step: f64) -> (f64, f64) {
        let (mut done, mut from, mut beats) = (0.0, 0.0, 4.0);
        for &(at, next) in self.measures.iter().take_while(|m| m.0 <= step) {
            // Um compasso cortado pela mudança conta inteiro.
            done += ((at - from) / (beats * 4.0)).ceil().max(0.0);
            (from, beats) = (at, next);
        }
        let k = (step - from) / (beats * 4.0);
        (done + k, from + k.floor() * beats * 4.0)
    }
}

/// Uma strumline da Codename: quem está nela e as notas que não couberam no playfield de dois lados.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Strumline {
    /// Lugar do primeiro personagem: [`PLAYER`](crate::stage_setup::PLAYER), `OPPONENT`, `GIRLFRIEND` ou
    /// [`EXTRA`](crate::codename_xml::EXTRA).
    pub seat: usize,
    /// Ponto do cenário em que os personagens dela ficam (os mesmos números).
    pub spot: usize,
    pub characters: Vec<String>,
    /// Onde o meio das setas dela fica na largura da tela, 0..=1.
    pub across: f32,
    /// Quem joga é o jogador.
    pub player: bool,
    /// `(ms, coluna, duração, tipo)` das linhas adicionais.
    pub notes: Vec<(f64, u8, f64, Option<String>)>,
}

// ----------------------------------------------------------------------------
// Estruturas cruas (espelham o JSON)
// ----------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct RawWrapper {
    song: RawSong,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawSong {
    #[serde(default)]
    song: String,
    /// Seções cruas: uma seção inválida vira uma vazia de 4 beats.
    #[serde(default)]
    notes: Vec<Value>,
    /// Eventos da Psych: `[[tempo, [[nome, v1, v2], ...]], ...]`.
    #[serde(default)]
    events: Vec<Value>,
    bpm: f64,
    #[serde(default = "default_speed")]
    speed: f64,
    #[serde(default = "default_true")]
    needs_voices: bool,
    #[serde(default)]
    player1: Option<String>,
    #[serde(default)]
    player2: Option<String>,
    #[serde(default, rename = "arrowSkin")]
    arrow_skin: Option<Value>,
    #[serde(default, alias = "player3")]
    gf_version: Option<String>,
    #[serde(default)]
    stage: Option<String>,
    /// `gameOverChar`, `gameOverSound`, `gameOverLoop` e `gameOverEnd`: opcionais, e um valor estragado não derruba a música.
    #[serde(default)]
    game_over_char: Option<Value>,
    #[serde(default)]
    game_over_sound: Option<Value>,
    #[serde(default)]
    game_over_loop: Option<Value>,
    #[serde(default)]
    game_over_end: Option<Value>,
    /// [`AmmoLimits`].
    #[serde(default)]
    ammo: Option<Value>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawSection {
    #[serde(default)]
    section_notes: Vec<Value>,
    #[serde(default)]
    must_hit_section: bool,
    #[serde(default, rename = "changeBPM")]
    change_bpm: bool,
    #[serde(default)]
    bpm: Option<f64>,
    /// Formato base: duração em steps (normalmente 16).
    #[serde(default)]
    length_in_steps: Option<f64>,
    /// Formato Psych: duração em beats (normalmente 4).
    #[serde(default)]
    section_beats: Option<f64>,
}

// ---- formato v2.0 (FNF v0.8)

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VChart {
    #[serde(default)]
    scroll_speed: std::collections::HashMap<String, f64>,
    #[serde(default)]
    notes: std::collections::HashMap<String, Vec<Value>>,
    #[serde(default)]
    events: Vec<Value>,
}

#[derive(Debug, Deserialize)]
struct VNote {
    t: f64,
    d: i64,
    #[serde(default)]
    l: f64,
    #[serde(default)]
    k: Option<String>,
}

#[derive(Debug, Deserialize)]
struct VEvent {
    t: f64,
    e: String,
    #[serde(default)]
    v: Value,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VMeta {
    #[serde(default)]
    song_name: String,
    #[serde(default)]
    artist: Option<String>,
    #[serde(default)]
    time_changes: Vec<VTimeChange>,
    #[serde(default)]
    play_data: VPlayData,
}

#[derive(Debug, Clone, Deserialize)]
struct VTimeChange {
    #[serde(default)]
    t: f64,
    bpm: f64,
}

#[derive(Debug, Default, Deserialize)]
struct VPlayData {
    #[serde(default)]
    characters: VCharacters,
    #[serde(default)]
    stage: Option<String>,
    #[serde(default, rename = "noteStyle")]
    note_style: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct VCharacters {
    #[serde(default)]
    player: Option<String>,
    #[serde(default)]
    girlfriend: Option<String>,
    #[serde(default)]
    opponent: Option<String>,
    // `Value`: um tipo errado aqui não derruba a música.
    #[serde(default)]
    instrumental: Value,
    #[serde(default, rename = "playerVocals")]
    player_vocals: Value,
    #[serde(default, rename = "opponentVocals")]
    opponent_vocals: Value,
}

/// Ids de `playerVocals`/`opponentVocals`.
fn voice_ids(v: &Value) -> Vec<String> {
    let ids = v.as_array().into_iter().flatten().filter_map(Value::as_str).map(str::trim);
    ids.filter(|s| !s.is_empty()).map(str::to_owned).collect()
}

/// O que tocar no lugar de `difficulty` quando o chart não a tem, da mais parecida para a menos.
pub fn similar_difficulties(difficulty: &str) -> &'static [&'static str] {
    match difficulty {
        "nightmare" => &["erect", "hard", "normal"],
        "erect" => &["nightmare", "hard", "normal"],
        _ => &["normal"],
    }
}

fn default_speed() -> f64 {
    1.0
}
fn default_true() -> bool {
    true
}

impl RawSection {
    fn beats(&self) -> f64 {
        match (self.section_beats, self.length_in_steps) {
            (Some(b), _) if b > 0.0 => b,
            (_, Some(s)) if s > 0.0 => s / 4.0,
            _ => 4.0,
        }
    }
}

// ----------------------------------------------------------------------------
// API pública
// ----------------------------------------------------------------------------

/// Personagem que o chart diz que não existe: vazio ou `none`. Não é arte faltando: o lugar fica vazio de propósito.
pub fn is_nobody(name: &str) -> bool {
    let n = name.trim();
    n.is_empty() || n.eq_ignore_ascii_case("none")
}

impl Chart {
    /// Formato antigo/Psych. Junta o `events.json` da Psych ao lado, se houver.
    pub fn from_file(path: impl AsRef<Path>) -> Result<Self, ChartError> {
        let path = path.as_ref();
        let root = crate::json::read(&crate::assets::read_text(path)?, &path.display())?;
        Self::from_legacy_file(path, root)
    }

    fn from_legacy_file(path: &Path, root: Value) -> Result<Self, ChartError> {
        let mut chart = Self::from_legacy_value(root)?;
        let events_path = path.with_file_name("events.json");
        if events_path != path {
            if let Ok(t) = crate::assets::read_text(&events_path) {
                match Self::psych_events_file(&t) {
                    Some(evs) => {
                        chart.events.extend(evs);
                        chart.events.sort_by(|a, b| a.time_ms.total_cmp(&b.time_ms));
                    }
                    None => eprintln!("[chart] {}: events.json inválido", events_path.display()),
                }
            }
        }
        Ok(chart)
    }

    /// `events.json` da Psych (`{"song": {"events": [...]}}` ou `{"events": [...]}`).
    pub fn psych_events_file(text: &str) -> Option<Vec<SongEvent>> {
        let root: Value = crate::json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
        let song = match root.get("song") {
            Some(s @ Value::Object(_)) => s,
            _ => &root,
        };
        let mut out = Vec::new();
        for entry in song.get("events").and_then(Value::as_array).into_iter().flatten() {
            out.extend(psych_events(entry));
        }
        // Eventos antigos dentro das seções (`noteData` -1).
        for sec in song.get("notes").and_then(Value::as_array).into_iter().flatten() {
            for e in sec.get("sectionNotes").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_array) {
                out.extend(legacy_psych_event(e).into_iter().flatten());
            }
        }
        Some(out)
    }

    /// Aceita `{"song": {...}}` (padrão) ou o objeto da música direto.
    pub fn from_json_str(text: &str) -> Result<Self, ChartError> {
        Self::from_legacy_value(parse_root(text)?)
    }

    fn from_legacy_value(root: Value) -> Result<Self, ChartError> {
        // Psych 1.0 (`psych_v1`, `psych_v1_convert`): 0..=3 é sempre do jogador, seja qual for o `mustHitSection`.
        let format = match root.get("song") {
            Some(s @ Value::Object(_)) => s.get("format"),
            _ => root.get("format"),
        };
        let absolute_lanes = format.and_then(Value::as_str).is_some_and(|f| f.starts_with("psych_v1"));
        // Só um objeto com cara de música é consertado: um diálogo continua a não ser um chart.
        let mut root = root;
        let song = root.get("song").filter(|s| s.is_object()).unwrap_or(&root);
        if song.get("notes").is_some_and(Value::is_array) {
            crate::compat::repair_song(&mut root);
        }
        let raw: RawSong = match root.get("song") {
            Some(Value::Object(_)) => serde_json::from_value::<RawWrapper>(root)?.song,
            _ => serde_json::from_value(root)?,
        };
        Self::from_raw(raw, absolute_lanes)
    }

    fn from_raw(raw: RawSong, absolute_lanes: bool) -> Result<Self, ChartError> {
        if !(raw.bpm.is_finite() && raw.bpm > 0.0) {
            return Err(ChartError::Invalid(format!("bpm inválido: {}", raw.bpm)));
        }

        let mut notes = Vec::new();
        let mut sections = Vec::with_capacity(raw.notes.len());
        let mut bpm_changes = vec![BpmChange { time_ms: 0.0, step: 0.0, bpm: raw.bpm }];

        let mut cur_bpm = raw.bpm;
        let mut cur_time = 0.0;
        let mut cur_step = 0.0;

        let mut events = Vec::new();
        let mut bad_sections = 0usize;
        for (index, section_v) in raw.notes.into_iter().enumerate() {
            let section: RawSection = serde_json::from_value(section_v).unwrap_or_else(|_| {
                bad_sections += 1;
                RawSection::default()
            });
            if section.change_bpm {
                if let Some(bpm) = section.bpm.filter(|b| *b > 0.0 && *b != cur_bpm) {
                    cur_bpm = bpm;
                    bpm_changes.push(BpmChange { time_ms: cur_time, step: cur_step, bpm });
                }
            }
            let beats = section.beats();
            sections.push(SectionInfo {
                start_ms: cur_time,
                beats,
                must_hit: section.must_hit_section,
                bpm: cur_bpm,
            });

            for entry in section.section_notes.iter().filter_map(Value::as_array) {
                if let Some(note) = parse_note(entry, absolute_lanes || section.must_hit_section, index) {
                    notes.push(note);
                } else if let Some(ev) = legacy_psych_event(entry) {
                    events.extend(ev);
                }
            }

            cur_time += beats * 60_000.0 / cur_bpm;
            cur_step += beats * 4.0;
        }

        if bad_sections > 0 {
            eprintln!("[chart] {bad_sections} seção(ões) inválida(s) tratadas como vazias");
        }
        notes.sort_by(|a, b| a.time_ms.total_cmp(&b.time_ms));
        dedupe_stacked(&mut notes);
        events.extend(raw.events.iter().flat_map(psych_events));
        events.sort_by(|a, b| a.time_ms.total_cmp(&b.time_ms));

        let text = |v: Option<Value>| v.and_then(|v| v.as_str().map(str::trim).filter(|t| !t.is_empty()).map(str::to_owned));
        let death = DeathFiles {
            character: text(raw.game_over_char),
            sound: text(raw.game_over_sound),
            music: text(raw.game_over_loop),
            end: text(raw.game_over_end),
        };

        let ammo = AmmoLimits::parse(raw.ammo.as_ref(), &raw.song);
        let arrow_skin = raw.arrow_skin.as_ref().and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);

        Ok(Chart {
            name: raw.song,
            artist: None,
            bpm: raw.bpm,
            speed: if raw.speed > 0.0 { raw.speed } else { 1.0 },
            needs_voices: raw.needs_voices,
            player1: raw.player1,
            player2: raw.player2,
            gf: raw.gf_version.filter(|g| !g.trim().is_empty()),
            stage: raw.stage,
            notes,
            sections,
            bpm_changes,
            events,
            variation: None,
            player_voice: None,
            note_style: None,
            codename: None,
            files: SongFiles { death, ammo, arrow_skin, ..Default::default() },
        })
    }

    /// Carrega o formato certo pelo nome do arquivo: `*-chart*.json` é o
    /// v2.0 do FNF v0.8 (com o `*-metadata*.json` ao lado). O resto sai do
    /// conteúdo: Codename ou formato antigo/Psych. Em `<musica>/charts/` da
    /// Codename também valem o `meta.json` e o `events.json` da música.
    pub fn from_file_difficulty(path: impl AsRef<Path>, difficulty: Option<&str>) -> Result<Self, ChartError> {
        let path = path.as_ref();
        let file = path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
        if let Some((meta_file, variation)) = vslice_meta_name(&file) {
            let (meta, merges) = song::vslice_meta(path).unwrap_or_else(|| (path.with_file_name(meta_file), Vec::new()));
            let chart_text = crate::assets::read_text(path)?;
            let meta_text = crate::assets::read_text(&meta)?;
            let mut c = if merges.is_empty() {
                Self::from_vslice(&chart_text, &meta_text, difficulty)?
            } else {
                // `_merge/` dos mods ativos, na ordem do menu de mods; remendo que estraga a metadata é ignorado.
                crate::merge::merge_json(parse_root(&meta_text)?, &merges, |v| {
                    Self::from_vslice(&chart_text, &v.to_string(), difficulty)
                })?
            };
            c.variation = variation;
            return Ok(c);
        }
        let root = crate::json::read(&crate::assets::read_text(path)?, &path.display())?;
        let is_codename = is_codename_chart(&root);
        match CodenameSite::of(path).filter(|s| is_codename || s.is_confirmed()) {
            Some(site) => {
                let rules = crate::gimmicks::GimmickFile::of_song(&site.song_dir);
                let role = rules.as_ref().and_then(|r| r.song(&site.folder())?.role(&difficulty.unwrap_or(&site.difficulty).to_lowercase()));
                Self::from_codename_site(root, &site, role)
            }
            None if is_codename => Self::from_codename_value(root, SongMeta::default(), "", None, None),
            None => Self::from_legacy_file(path, root),
        }
    }

    /// Chart numa música da Codename, com o `meta*.json`, o `events*.json` e o áudio dela.
    fn from_codename_site(root: Value, site: &CodenameSite, role: Option<(&str, &crate::gimmicks::Role)>) -> Result<Self, ChartError> {
        let (variant, dif) = (site.variant.as_deref(), site.difficulty.as_str());
        let inline = root.get("meta").map(SongMeta::from_value).unwrap_or_default();
        let meta = inline.or(song::codename_meta(&site.song_dir, variant, Some(dif)).unwrap_or_default());
        let events = site.events_file().and_then(|p| {
            let v = crate::assets::read_text(&p).ok().and_then(|t| parse_root(&t).ok());
            if v.is_none() {
                eprintln!("[chart] {} inválido; ignorado", p.display());
            }
            v
        });
        let mut chart = Self::from_codename_value(root, meta.clone(), &site.folder(), events.as_ref(), role)?;
        let info = chart.codename.clone().unwrap_or_default();
        let stems: Vec<&str> = [&info.player_voice, &info.opponent_voice].into_iter().flatten().map(String::as_str).collect();
        chart.variation = song::codename_audio_variation(&song::codename_audio_dir(&site.song_dir), &meta, dif, &stems);
        Ok(chart)
    }

    /// Música da Codename a partir dos textos: `charts/<dif>.json` (Codename, antigo ou Psych),
    /// `meta.json` e `events.json`. `folder` = pasta da música.
    pub fn from_codename(chart: &str, meta: Option<&str>, events: Option<&str>, folder: &str) -> Result<Self, ChartError> {
        let root = parse_root(chart)?;
        let inline = root.get("meta").map(SongMeta::from_value).unwrap_or_default();
        let file = meta.map(parse_root).transpose()?.map(|v| SongMeta::from_value(&v)).unwrap_or_default();
        let events = events.map(parse_root).transpose()?;
        Self::from_codename_value(root, inline.or(file), folder, events.as_ref(), None)
    }

    fn from_codename_value(root: Value, meta: SongMeta, folder: &str, extra: Option<&Value>, role: Option<(&str, &crate::gimmicks::Role)>) -> Result<Self, ChartError> {
        let extra = extra.and_then(|v| v.get("events").or_else(|| v.get("song")?.get("events")));
        let extra = extra.and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]);
        let display = meta.display_name.clone().filter(|n| !n.trim().is_empty());
        if !is_codename_chart(&root) {
            if root.get("scrollSpeed").is_some_and(Value::is_object) {
                return Err(ChartError::Invalid("chart do V-Slice em charts/ (nem a Codename o lê): use <musica>-chart.json".into()));
            }
            return Self::from_codename_legacy(root, display, folder, extra);
        }
        let mut raw: CneChart = serde_json::from_value(root)?;
        // Outra linha passa a ser a do jogador, e a dele é da CPU.
        let chosen = role.and_then(|r| r.1.line).filter(|l| raw.strum_lines.get(*l).is_some_and(|l| l.kind != LINE_PLAYER));
        if let Some(chosen) = chosen {
            raw.strum_lines.iter_mut().filter(|l| l.kind == LINE_PLAYER).for_each(|l| l.kind = LINE_OPPONENT);
            raw.strum_lines[chosen].kind = LINE_PLAYER;
        }
        let roles = CneRoles::new(&raw.strum_lines);

        let mut bpm = BpmMap::new(meta.bpm.unwrap_or(100.0));
        let mut events: Vec<SongEvent> = Vec::new();
        for e in raw.events.iter().chain(extra) {
            events.extend(cne_event(e, &roles.targets, &mut bpm));
        }
        // A câmera da Codename começa na primeira strumline; o padrão da cena é o oponente.
        if let Some(&first) = roles.targets.first().filter(|t| **t != FOCUS_OPPONENT) {
            events.push(SongEvent { time_ms: 0.0, kind: "FocusCamera".into(), value: serde_json::json!({"char": first}) });
            events.rotate_right(1);
        }
        events.sort_by(|a, b| a.time_ms.total_cmp(&b.time_ms));
        let bpm_changes = bpm.build();
        let measures = cne_measures(&mut events, &bpm_changes);
        let sections = focus_sections(&events, &bpm_changes);

        let mut notes = Vec::new();
        let spots = chosen.map(|_| roles.spots(&raw.strum_lines));
        let (mut folded, mut extra_key, mut lines) = (0usize, Vec::new(), Vec::new());
        for (i, line) in raw.strum_lines.iter().enumerate() {
            let side = match line.kind {
                // Com o jogador noutra linha, podem sobrar duas da CPU no mesmo lado: a que não tem lugar só canta.
                LINE_OPPONENT if chosen.is_some() && roles.seat(i) == crate::codename_xml::EXTRA => None,
                LINE_OPPONENT => Some(Side::Opponent),
                LINE_PLAYER => Some(Side::Player),
                // Linhas adicionais (GF, dançarinos): sempre CPU e sem lugar no playfield de dois lados.
                _ => None,
            };
            let mut own = Strumline {
                seat: roles.seat(i),
                spot: match &spots {
                    // Os lugares do cenário trocaram de dono: o de cada linha é o que o ponto dela virou.
                    Some(s) => spot_of(&raw.strum_lines[i]).and_then(|p| s.iter().position(|o| *o == p)).unwrap_or(roles.targets[i] as usize),
                    None => roles.targets[i] as usize,
                },
                characters: line.characters.clone(),
                across: line.across,
                player: line.kind == LINE_PLAYER,
                notes: Vec::new(),
            };
            for n in &line.notes {
                let Some((time_ms, id, sustain_ms, kind)) = cne_note(n) else { continue };
                let lane = id % line.key_count;
                let kind = kind.checked_sub(1).and_then(|i| raw.note_types.get(i)?.as_str()).map(str::trim)
                    .filter(|k| !k.is_empty() && *k != "Default Note").map(str::to_owned);
                let Some(side) = side else {
                    own.notes.push((time_ms, (lane % 4) as u8, sustain_ms, kind));
                    continue;
                };
                // A quinta coluna do jogador é a tecla de mecânica: não é uma seta, e dobrada viraria uma nota impossível.
                if side == Side::Player && line.key_count == 5 && lane == 4 {
                    extra_key.push(time_ms);
                    continue;
                }
                folded += usize::from(lane > 3);
                notes.push(Note {
                    time_ms,
                    direction: Direction::from_lane((lane % 4) as u8),
                    side,
                    sustain_ms,
                    // Outra linha da CPU no lugar da GF: é ela quem canta.
                    kind: kind.or_else(|| (Some(i) == roles.gf).then(|| crate::scene::GF_SING.to_owned())),
                    section: sections.partition_point(|s| s.start_ms <= time_ms).saturating_sub(1),
                });
            }
            own.notes.sort_by(|a, b| a.0.total_cmp(&b.0));
            lines.push(own);
        }
        extra_key.sort_by(f64::total_cmp);
        if folded > 0 {
            eprintln!("[chart] {folder}: {folded} nota(s) fora das 4 lanes dobradas em 0..=3");
        }
        notes.sort_by(|a, b| a.time_ms.total_cmp(&b.time_ms));
        dedupe_stacked(&mut notes);

        let line = |i: Option<usize>| i.and_then(|i| raw.strum_lines.get(i));
        let character = |i| line(i).and_then(|l| l.characters.first().cloned());
        let voice = |i| line(i).and_then(|l| l.vocals_suffix.as_deref()?.trim().strip_prefix('-')).filter(|v| !v.is_empty()).map(str::to_owned);
        let statics = role.iter().flat_map(|r| r.1.set.iter().map(|(k, v)| (k.clone(), *v))).collect();
        let info = CodenameInfo { folder: folder.into(), player_voice: voice(roles.player), opponent_voice: voice(roles.opponent), lines, extra_key, measures, spots, statics };
        Ok(Chart {
            name: display.unwrap_or_else(|| folder.to_string()),
            artist: None,
            bpm: bpm_changes[0].bpm,
            speed: raw.scroll_speed.filter(|s| s.is_finite() && *s > 0.0).unwrap_or(1.0),
            // `needsVoices` só desliga o `Voices.ogg` geral; as vozes por strumline tocam sempre.
            needs_voices: meta.needs_voices.unwrap_or(true) || info.player_voice.is_some() || info.opponent_voice.is_some(),
            player1: character(roles.player),
            player2: character(roles.opponent),
            // Sem uma linha para ela, a Codename não põe GF nenhuma em cena.
            gf: Some(character(roles.gf).unwrap_or_default()),
            stage: raw.stage,
            notes,
            sections,
            bpm_changes,
            events,
            variation: None,
            player_voice: None,
            note_style: None,
            codename: Some(info),
            files: SongFiles::default(),
        })
    }

    /// Chart antigo/Psych dentro do layout da Codename, com o `events.json` da música.
    fn from_codename_legacy(root: Value, display: Option<String>, folder: &str, extra: &[Value]) -> Result<Self, ChartError> {
        let mut chart = Self::from_legacy_value(root)?;
        // Strumlines que a Codename monta para um chart antigo: oponente, jogador, GF.
        let targets = [FOCUS_OPPONENT, FOCUS_PLAYER, FOCUS_GF];
        let mut bpm = BpmMap::new(chart.bpm);
        let mut events: Vec<SongEvent> = extra.iter().flat_map(|e| cne_event(e, &targets, &mut bpm)).collect();
        if !bpm.changes.is_empty() {
            bpm.changes.extend(chart.bpm_changes.iter().skip(1).map(|c| (c.time_ms, c.bpm, None)));
            chart.bpm_changes = bpm.build();
        }
        // Com um evento de foco a cena deixa de olhar as seções: passa o foco delas para eventos.
        if events.iter().any(|e| e.focus_target().is_some()) {
            let mut last = None;
            for s in chart.sections.iter().filter(|s| last.replace(s.must_hit) != Some(s.must_hit)) {
                let target = if s.must_hit { FOCUS_PLAYER } else { FOCUS_OPPONENT };
                events.push(SongEvent { time_ms: s.start_ms, kind: "FocusCamera".into(), value: serde_json::json!({"char": target}) });
            }
        }
        chart.events.extend(events);
        chart.events.sort_by(|a, b| a.time_ms.total_cmp(&b.time_ms));
        if let Some(d) = display {
            chart.name = d;
        } else if chart.name.trim().is_empty() {
            chart.name = folder.to_string();
        }
        chart.codename = Some(CodenameInfo { folder: folder.into(), ..Default::default() });
        Ok(chart)
    }

    /// Dificuldades presentes num chart v2.0.
    pub fn vslice_difficulties(chart_text: &str) -> Vec<String> {
        /// Só as chaves de `notes`: o Select lê muitos charts de uma vez.
        #[derive(Deserialize)]
        struct Keys {
            notes: std::collections::HashMap<String, serde::de::IgnoredAny>,
        }
        crate::json::from_str::<Keys>(chart_text.trim_start_matches('\u{feff}'))
            .map(|k| k.notes.into_keys().collect())
            .unwrap_or_default()
    }

    /// Formato v2.0 do FNF v0.8.
    pub fn from_vslice(chart_text: &str, meta_text: &str, difficulty: Option<&str>) -> Result<Self, ChartError> {
        let chart: VChart = crate::json::from_str(chart_text.trim_start_matches('\u{feff}'))?;
        let meta: VMeta = crate::json::from_str(meta_text.trim_start_matches('\u{feff}'))?;

        let wanted = difficulty.unwrap_or("normal").to_lowercase();
        let similar = similar_difficulties(&wanted).iter().find(|d| chart.notes.contains_key(**d));
        let diff = if chart.notes.contains_key(&wanted) {
            wanted
        } else if let Some(d) = similar {
            (*d).to_string()
        } else {
            let mut keys: Vec<_> = chart.notes.keys().cloned().collect();
            keys.sort();
            keys.into_iter().next().ok_or_else(|| ChartError::Invalid("chart sem notas".into()))?
        };

        let mut changes = meta.time_changes.clone();
        changes.retain(|c| c.bpm.is_finite() && c.bpm > 0.0);
        changes.sort_by(|a, b| a.t.total_cmp(&b.t));
        if changes.is_empty() {
            return Err(ChartError::Invalid("metadata sem timeChanges com bpm".into()));
        }
        let mut bpm_changes = Vec::with_capacity(changes.len());
        let mut step = 0.0;
        for (i, c) in changes.iter().enumerate() {
            if i > 0 {
                let prev = &changes[i - 1];
                step += (c.t - prev.t) / (60_000.0 / prev.bpm / 4.0);
            }
            bpm_changes.push(BpmChange { time_ms: c.t.max(0.0), step, bpm: c.bpm });
        }

        let mut events: Vec<SongEvent> = chart
            .events
            .into_iter()
            .filter_map(|e| serde_json::from_value::<VEvent>(e).ok())
            .filter(|e| e.t.is_finite())
            .map(|e| SongEvent { time_ms: e.t, kind: e.e, value: e.v })
            .collect();
        events.sort_by(|a, b| a.time_ms.total_cmp(&b.time_ms));

        let sections = focus_sections(&events, &bpm_changes);

        let mut notes: Vec<Note> = chart.notes.get(&diff).map(Vec::as_slice).unwrap_or(&[])
            .iter()
            .filter_map(vnote)
            .filter(|n| n.t.is_finite() && n.d >= 0)
            .map(|n| {
                let lane = (n.d % 8) as u8;
                let section = sections.iter().rposition(|s| s.start_ms <= n.t).unwrap_or(0);
                Note {
                    time_ms: n.t,
                    direction: Direction::from_lane(lane),
                    side: if lane < 4 { Side::Player } else { Side::Opponent },
                    sustain_ms: n.l.max(0.0),
                    kind: n.k.clone().filter(|k| !k.is_empty() && k != "normal"),
                    section,
                }
            })
            .collect();
        notes.sort_by(|a, b| a.time_ms.total_cmp(&b.time_ms));
        dedupe_stacked(&mut notes);

        if let Some(asked) = difficulty.filter(|d| !d.eq_ignore_ascii_case(&diff)) {
            eprintln!("[chart] {}: sem a dificuldade `{asked}`; tocando `{diff}`", meta.song_name);
        }
        let speed = chart
            .scroll_speed
            .get(&diff)
            .or_else(|| chart.scroll_speed.get("default"))
            .copied()
            .filter(|s| *s > 0.0)
            .unwrap_or(1.0);
        let chars = meta.play_data.characters;
        let files = SongFiles {
            song: None,
            difficulty: Some(diff.to_lowercase()),
            inst: chars.instrumental.as_str().map(|s| s.trim().to_owned()),
            player_voices: voice_ids(&chars.player_vocals),
            opponent_voices: voice_ids(&chars.opponent_vocals),
            ..Default::default()
        };
        Ok(Chart {
            name: meta.song_name,
            artist: meta.artist.filter(|a| !a.trim().is_empty()),
            bpm: bpm_changes[0].bpm,
            speed,
            needs_voices: true,
            player1: chars.player,
            player2: chars.opponent,
            // No V-Slice não há padrão: música sem `girlfriend` toca sem ela.
            gf: Some(chars.girlfriend.unwrap_or_default()),
            stage: meta.play_data.stage,
            notes,
            sections,
            bpm_changes,
            events,
            variation: None,
            player_voice: None,
            note_style: meta.play_data.note_style.filter(|n| !n.trim().is_empty()),
            codename: None,
            files,
        })
    }

    /// Falso só quando a música, do V-Slice, não declara Girlfriend. Alguns mods desenham a deles no cenário.
    pub fn has_girlfriend(&self) -> bool {
        self.gf.as_deref().is_none_or(|g| !is_nobody(g))
    }

    pub fn player_notes(&self) -> impl Iterator<Item = &Note> {
        self.notes.iter().filter(|n| n.side == Side::Player)
    }

    pub fn opponent_notes(&self) -> impl Iterator<Item = &Note> {
        self.notes.iter().filter(|n| n.side == Side::Opponent)
    }

    /// Tempo (ms) em que a última nota termina.
    pub fn end_ms(&self) -> f64 {
        self.notes.iter().map(Note::end_ms).fold(0.0, f64::max)
    }
}

fn parse_root(text: &str) -> Result<Value, serde_json::Error> {
    crate::compat::parse_chart(text)
}

/// Seções derivadas do `FocusCamera` (v2.0 e Codename não têm seções).
fn focus_sections(events: &[SongEvent], bpm_changes: &[BpmChange]) -> Vec<SectionInfo> {
    let first_bpm = bpm_changes.first().map_or(100.0, |c| c.bpm);
    let bpm_at = |t: f64| bpm_changes.iter().rev().find(|c| c.time_ms <= t).map_or(first_bpm, |c| c.bpm);
    let mut sections: Vec<SectionInfo> = events
        .iter()
        .filter_map(|e| Some((e.time_ms, e.focus_target()?)))
        .map(|(t, target)| SectionInfo { start_ms: t, beats: 4.0, must_hit: target == FOCUS_PLAYER, bpm: bpm_at(t) })
        .collect();
    if sections.first().is_none_or(|s| s.start_ms > 0.0) {
        sections.insert(0, SectionInfo { start_ms: 0.0, beats: 4.0, must_hit: false, bpm: first_bpm });
    }
    sections
}

// ----------------------------------------------------------------------------
// Codename Engine
// ----------------------------------------------------------------------------

/// Alvos do `FocusCamera` ([`SongEvent::focus_target`]).
const FOCUS_PLAYER: i64 = 0;
const FOCUS_OPPONENT: i64 = 1;
const FOCUS_GF: i64 = 2;

/// `type` de uma strumline (2 = adicional).
const LINE_OPPONENT: i64 = 0;
const LINE_PLAYER: i64 = 1;

/// Divisões de um `Continuous BPM Change` muito longo.
const MAX_BPM_RAMP: f64 = 1024.0;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CneChart {
    #[serde(deserialize_with = "cne_lines")]
    strum_lines: Vec<CneLine>,
    #[serde(default, deserialize_with = "lenient_list")]
    events: Vec<Value>,
    #[serde(default, deserialize_with = "lenient_list")]
    note_types: Vec<Value>,
    #[serde(default)]
    scroll_speed: Option<f64>,
    #[serde(default)]
    stage: Option<String>,
}

#[derive(Debug)]
struct CneLine {
    kind: i64,
    position: Option<String>,
    characters: Vec<String>,
    notes: Vec<Value>,
    /// Sempre >= 1.
    key_count: i64,
    vocals_suffix: Option<String>,
    across: f32,
}

/// `null` ou tipo errado = lista vazia.
fn lenient_list<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Value>, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Array(a) => a,
        _ => Vec::new(),
    })
}

/// Strumlines tolerantes por campo. Uma entrada inválida vira uma linha vazia: os eventos
/// apontam para elas pelo índice, que não pode andar.
fn cne_lines<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<CneLine>, D::Error> {
    let lines = Vec::<Value>::deserialize(d)?;
    Ok(lines
        .into_iter()
        .map(|mut v| {
            let text = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
            let int = |k: &str| v.get(k).and_then(Value::as_f64).map(|n| n as i64);
            let characters = v.get("characters").and_then(Value::as_array).into_iter().flatten();
            CneLine {
                kind: int("type").unwrap_or(LINE_OPPONENT),
                position: text("position").map(|p| p.trim().to_lowercase()),
                characters: characters.filter_map(Value::as_str).filter(|c| !c.is_empty()).map(str::to_owned).collect(),
                key_count: int("keyCount").filter(|k| *k > 0).unwrap_or(4),
                vocals_suffix: text("vocalsSuffix"),
                across: v.get("strumLinePos").and_then(Value::as_f64).filter(|p| p.is_finite()).unwrap_or(0.5).clamp(-2.0, 3.0) as f32,
                notes: match v.get_mut("notes").map(Value::take) {
                    Some(Value::Array(a)) => a,
                    _ => Vec::new(),
                },
            }
        })
        .collect())
}

/// `codenameChart: true` (ou `"true"`), como a Codename detecta.
fn is_codename_chart(root: &Value) -> bool {
    match root.get("codenameChart") {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => s == "true",
        _ => false,
    }
}

/// Qual strumline faz cada papel da cena, e o alvo de câmera/animação de cada uma.
struct CneRoles {
    player: Option<usize>,
    opponent: Option<usize>,
    gf: Option<usize>,
    targets: Vec<i64>,
}

impl CneRoles {
    fn new(lines: &[CneLine]) -> Self {
        let is_gf = |l: &CneLine| l.position.as_deref() == Some("girlfriend");
        let first = |f: &dyn Fn(&CneLine) -> bool| lines.iter().position(f);
        let player = first(&|l| l.kind == LINE_PLAYER);
        // A GF só é a oponente quando não há outro (Tutorial).
        let opponent = first(&|l| l.kind == LINE_OPPONENT && !is_gf(l)).or_else(|| first(&|l| l.kind == LINE_OPPONENT));
        let free = |i: &usize| Some(*i) != player && Some(*i) != opponent;
        let gf = (0..lines.len())
            .filter(free)
            .find(|i| is_gf(&lines[*i]))
            .or_else(|| (0..lines.len()).filter(free).find(|i| !matches!(lines[*i].kind, LINE_OPPONENT | LINE_PLAYER) && lines[*i].position.is_none()));
        let target = |(i, l): (usize, &CneLine)| match l.position.as_deref() {
            _ if Some(i) == player => FOCUS_PLAYER,
            _ if Some(i) == opponent => FOCUS_OPPONENT,
            _ if Some(i) == gf => FOCUS_GF,
            Some("boyfriend") => FOCUS_PLAYER,
            Some("dad") => FOCUS_OPPONENT,
            Some("girlfriend") => FOCUS_GF,
            _ => match l.kind {
                LINE_PLAYER => FOCUS_PLAYER,
                LINE_OPPONENT => FOCUS_OPPONENT,
                _ => FOCUS_GF,
            },
        };
        let targets = lines.iter().enumerate().map(target).collect();
        Self { player, opponent, gf, targets }
    }

    /// O ponto do cenário de quem ocupa cada lugar. Os três são sempre diferentes.
    fn spots(&self, lines: &[CneLine]) -> [usize; 3] {
        let of = |i: Option<usize>| i.and_then(|i| spot_of(lines.get(i)?));
        let mut out = [None; 3];
        for (seat, line) in [self.player, self.opponent, self.gf].into_iter().enumerate() {
            let want = of(line);
            if !out.contains(&want) {
                out[seat] = want;
            }
        }
        for seat in 0..3 {
            if out[seat].is_none() {
                out[seat] = [seat, 0, 1, 2].into_iter().find(|s| !out.contains(&Some(*s)));
            }
        }
        out.map(|s| s.unwrap_or_default())
    }

    /// O lugar da cena que a linha `i` ocupa.
    fn seat(&self, i: usize) -> usize {
        use crate::stage_setup::{GIRLFRIEND, OPPONENT, PLAYER};
        let i = Some(i);
        [(self.player, PLAYER), (self.opponent, OPPONENT), (self.gf, GIRLFRIEND)].iter().find(|s| s.0 == i).map_or(crate::codename_xml::EXTRA, |s| s.1)
    }
}

/// O ponto do cenário que a linha pede pelo nome.
fn spot_of(l: &CneLine) -> Option<usize> {
    use crate::stage_setup::{GIRLFRIEND, OPPONENT, PLAYER};
    match l.position.as_deref()? {
        "boyfriend" => Some(PLAYER),
        "dad" => Some(OPPONENT),
        "girlfriend" => Some(GIRLFRIEND),
        _ => None,
    }
}

/// `(tempo, id, sustain, tipo)` de uma nota; `None` se malformada.
fn cne_note(v: &Value) -> Option<(f64, i64, f64, usize)> {
    let time = v.get("time").and_then(Value::as_f64).unwrap_or(0.0);
    let id = v.get("id")?.as_f64().filter(|d| *d >= 0.0)?;
    let sustain = v.get("sLen").and_then(Value::as_f64).unwrap_or(0.0).max(0.0);
    let kind = v.get("type").and_then(Value::as_f64).unwrap_or(0.0);
    Some((time, id as i64, sustain, kind as usize))
}

/// Mudanças de BPM por tempo: `(ms, bpm, duração em steps se for gradual)`.
struct BpmMap {
    base: f64,
    changes: Vec<(f64, f64, Option<f64>)>,
}

impl BpmMap {
    fn new(base: f64) -> Self {
        Self { base, changes: Vec::new() }
    }

    /// Resolve os steps como o `Conductor` da Codename: mudança para o mesmo BPM ou no meio de
    /// uma gradual não conta. A gradual (BPM linear por step) vira um degrau por step, com o BPM
    /// médio exato de cada um.
    fn build(mut self) -> Vec<BpmChange> {
        self.changes.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut map = vec![BpmChange { time_ms: 0.0, step: 0.0, bpm: self.base }];
        let mut cur = map[0];
        let mut busy_until = 0.0;
        let mut push = |c: BpmChange| match map.last_mut() {
            Some(last) if last.time_ms == c.time_ms => *last = c,
            _ => map.push(c),
        };
        for (t, bpm, ramp) in self.changes {
            let t = t.max(0.0);
            if t < busy_until || bpm == cur.bpm {
                continue;
            }
            let from = cur.bpm;
            cur = BpmChange { time_ms: t, step: cur.step + (t - cur.time_ms) * cur.bpm / 15_000.0, bpm };
            if let Some(steps) = ramp {
                let n = steps.ceil().clamp(1.0, MAX_BPM_RAMP);
                let len = steps / n;
                for i in 0..n as usize {
                    let at = |k: f64| from + (bpm - from) * k / n;
                    let (a, b) = (at(i as f64), at(i as f64 + 1.0));
                    let mean = (b - a) / (b / a).ln();
                    push(BpmChange { bpm: mean, ..cur });
                    cur.time_ms += len * 15_000.0 / mean;
                    cur.step += len;
                }
                busy_until = cur.time_ms;
            }
            push(cur);
        }
        map
    }
}

/// Compassos dos `Time Signature Change`, e o pulso da câmera contado neles: com um compasso que não é 4/4, a Codename pulsa uma vez
/// por compasso em vez de a cada quatro beats.
fn cne_measures(events: &mut Vec<SongEvent>, bpm: &[BpmChange]) -> Vec<(f64, f64)> {
    let clock = crate::rhythm::Conductor::from_changes(bpm.to_vec());
    let step_of = |ms: f64| (clock.step_at(ms.max(0.0)) * 100.0).round() / 100.0;
    let mut out: Vec<(f64, f64)> = Vec::new();
    for e in events.iter().filter(|e| e.kind == "Time Signature Change") {
        let num = |i: usize| e.value.get("params").and_then(|p| p.get(i)?.as_f64()).filter(|v| (1.0..=64.0).contains(v));
        let (Some(above), below) = (num(0), num(1).unwrap_or(4.0)) else { continue };
        // Um beat daqui é uma semínima.
        out.push((step_of(e.time_ms), above * 4.0 / below));
    }
    if out.iter().all(|m| m.1 == 4.0) {
        // Os que a música não tem continuam contados em 4/4.
        events.iter_mut().for_each(|e| drop(e.value.as_object_mut().and_then(|o| o.remove("measures"))));
        return Vec::new();
    }
    // `(compassos, força)`, enquanto o pulso é contado em compassos.
    let mut pulse = Some((1.0, 1.0));
    let (mut beats, mut from, mut extra) = (4.0, 0.0, Vec::new());
    for e in events.iter_mut() {
        if e.kind == "SetCameraBop" {
            let force = e.value.get("intensity").and_then(Value::as_f64).unwrap_or(1.0);
            pulse = e.value.get("measures").and_then(Value::as_f64).map(|n| (n, force));
            if let Some((n, _)) = pulse {
                (e.value["rate"], e.value["offset"]) = ((n * beats).into(), (-from / 4.0).into());
            }
        } else if e.kind == "Time Signature Change" {
            let at = step_of(e.time_ms);
            let Some(m) = out.iter().find(|m| m.0 == at) else { continue };
            (from, beats) = *m;
            if let Some((n, force)) = pulse {
                let value = serde_json::json!({"rate": n * beats, "intensity": force, "offset": -from / 4.0});
                extra.push(SongEvent { time_ms: e.time_ms, kind: "SetCameraBop".into(), value });
            }
        }
    }
    events.extend(extra);
    events.sort_by(|a, b| a.time_ms.total_cmp(&b.time_ms));
    out
}

/// Como a câmera vai até o alvo de um evento da Codename: `suave?`, steps, curva e direção. `CLASSIC` é a perseguição comum.
fn cne_glide(v: &mut Value, smooth: Option<bool>, steps: Option<f64>, ease: Option<&str>, dir: Option<&str>) {
    if smooth == Some(false) {
        v["glide"] = 0.0.into();
    } else if let Some(e) = ease.filter(|e| !e.is_empty() && *e != "CLASSIC") {
        v["glide"] = steps.filter(|s| s.is_finite()).unwrap_or(4.0).clamp(0.0, 4096.0).into();
        (v["glideEase"], v["glideDir"]) = (e.into(), dir.unwrap_or("In").into());
    }
}

/// Evento da Codename (`{"name", "time", "params"}`), ou da Psych (lista) num `events.json`
/// convertido. O que a cena entende sai no nome dela, com o original em `psych` para os scripts;
/// o resto passa com os `params` e `value1`/`value2` (os dois primeiros). BPM vai para `bpm`.
fn cne_event(e: &Value, targets: &[i64], bpm: &mut BpmMap) -> Vec<SongEvent> {
    if e.is_array() {
        return psych_events(e);
    }
    let Some(time_ms) = e.get("time").and_then(Value::as_f64) else { return Vec::new() };
    let old_type = e.get("type").and_then(Value::as_i64);
    let name = match (old_type, e.get("name").and_then(Value::as_str)) {
        // Charts antigos da Codename numeravam os eventos.
        (Some(-1), _) => "HScript Call",
        (Some(1), _) => "Camera Movement",
        (Some(2), _) => "BPM Change",
        (Some(3), _) => "Alt Animation Toggle",
        (_, Some(n)) if !n.trim().is_empty() && n != "Unknown" => n,
        _ => return Vec::new(),
    };
    let params = e.get("params").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]);
    let num = |i: usize| params.get(i).and_then(Value::as_f64);
    let text = |i: usize| params.get(i).and_then(Value::as_str);
    let flag = |i: usize| params.get(i).and_then(Value::as_bool);
    let target = || num(0).filter(|i| *i >= 0.0).and_then(|i| targets.get(i as usize)).copied();

    let native = match name {
        // `[strumline, suave?, steps, curva, direção, x, y]`
        "Camera Movement" => target().map(|t| {
            let mut v = serde_json::json!({"char": t});
            if let (x, y) = (num(5).unwrap_or(0.0), num(6).unwrap_or(0.0))
                && (x, y) != (0.0, 0.0)
            {
                (v["x"], v["y"]) = (x.into(), y.into());
            }
            cne_glide(&mut v, flag(1), num(2), text(3), text(4));
            ("FocusCamera", v)
        }),
        "Play Animation" => target().zip(text(1)).map(|(t, anim)| {
            let who = match t {
                FOCUS_PLAYER => "bf",
                FOCUS_OPPONENT => "dad",
                _ => "gf",
            };
            ("PlayAnimation", serde_json::json!({"anim": anim, "target": who}))
        }),
        // Só a câmera do jogo; sem `mode`, a Codename usa o do stage. O último valor: multiplica o zoom de agora.
        "Camera Zoom" if text(2) != Some("camHUD") => num(1).map(|zoom| {
            let ease = text(4).unwrap_or("linear");
            let instant = flag(0) == Some(false) || ease == "CLASSIC";
            let duration = if instant { 0.0 } else { num(3).unwrap_or(4.0) };
            let mode = if text(6) == Some("direct") { "direct" } else { "stage" };
            ("ZoomCamera", serde_json::json!({"zoom": zoom, "duration": duration, "ease": ease, "easeDir": text(5).unwrap_or("In"), "mode": mode, "times": flag(7) == Some(true)}))
        }),
        // `[suave?, velocidade, steps, curva, direção, multiplica a do chart?]`
        "Scroll Speed Change" => num(1).filter(|v| *v > 0.0).map(|v| {
            let ease = text(3).unwrap_or("linear");
            let duration = if flag(0) == Some(false) { 0.0 } else { num(2).unwrap_or(4.0).max(0.0) };
            ("ScrollSpeed", serde_json::json!({"scroll": v, "duration": duration, "ease": ease, "easeDir": text(4).unwrap_or("In"), "absolute": flag(5) != Some(true)}))
        }),
        // `[x, y, suave?, steps, curva, direção, soma ao ponto de agora?]`: a cena resolve a soma, porque é ela que sabe o ponto.
        "Camera Position" => num(0).zip(num(1)).map(|(x, y)| {
            let mut v = serde_json::json!({"char": -1, "x": x, "y": y});
            if flag(6) == Some(true) {
                v["by"] = true.into();
            }
            cne_glide(&mut v, flag(2), num(3), text(4), text(5));
            ("FocusCamera", v)
        }),
        // `[a cada quantos, força, unidade, atraso]`
        "Camera Modulo Change" => num(0).map(|every| {
            let beats = match text(2) {
                Some("STEP") => 0.25,
                Some("MEASURE") => 4.0,
                _ => 1.0,
            };
            let mut v = serde_json::json!({"rate": every * beats, "intensity": num(1).unwrap_or(1.0), "offset": num(3).unwrap_or(0.0) * beats});
            if text(2) == Some("MEASURE") {
                v["measures"] = every.into();
            }
            ("SetCameraBop", v)
        }),
        "Camera Bop" => num(0).map(|force| ("Camera Bop", serde_json::json!({"force": force}))),
        // `[some?, cor, steps, câmera]`
        "Camera Flash" => {
            let color = num(1).unwrap_or(-1.0) as i64 as u32 & 0xFF_FFFF;
            Some(("Camera Flash", serde_json::json!({"out": flag(0).unwrap_or(false), "color": color, "steps": num(2).unwrap_or(4.0), "hud": text(3) == Some("camHUD")})))
        }
        // `[ao cantar, parado, strumline]`
        "Alt Animation Toggle" => num(2).filter(|i| *i >= 0.0).and_then(|i| targets.get(i as usize)).map(|t| {
            let who = ["bf", "dad", "gf"][(*t).clamp(0, 2) as usize];
            ("Alt Animation Toggle", serde_json::json!({"target": who, "sing": flag(0).unwrap_or(false), "idle": flag(1).unwrap_or(false)}))
        }),
        // `[strumline, personagem, qual da linha, troca o ícone?]`: só o primeiro de cada linha tem lugar na cena.
        "Change Character" if num(2).unwrap_or(0.0) == 0.0 => target().zip(text(1)).map(|(t, id)| {
            let who = ["bf", "dad", "gf"][t.clamp(0, 2) as usize];
            ("Change Character", serde_json::json!({"who": who, "id": id}))
        }),
        "BPM Change" | "Continuous BPM Change" => {
            if let Some(b) = num(0).filter(|b| *b > 0.0) {
                let ramp = (name != "BPM Change").then(|| num(1).unwrap_or(4.0)).filter(|s| *s > 0.0);
                bpm.changes.push((time_ms, b, ramp));
            }
            None
        }
        _ => None,
    };
    let (kind, mut value) = match native {
        Some((kind, mut value)) => {
            value["psych"] = name.into();
            (kind, value)
        }
        None => (name, serde_json::json!({})),
    };
    // `Change Character` já é um evento da cena: os valores saem na ordem dela (quem, por quem).
    let swap = value.get("who").cloned().zip(value.get("id").cloned());
    (value["value1"], value["value2"]) = swap.unwrap_or_else(|| (ev_str(params.first()).into(), ev_str(params.get(1)).into()));
    value["params"] = params.into();
    vec![SongEvent { time_ms, kind: kind.to_string(), value }]
}

/// Nota do v2.0, aceitando `d`/`t` como número qualquer.
fn vnote(v: &Value) -> Option<VNote> {
    Some(VNote {
        t: v.get("t")?.as_f64()?,
        d: v.get("d")?.as_f64().filter(|d| d.is_finite())? as i64,
        l: v.get("l").and_then(Value::as_f64).filter(|l| l.is_finite()).unwrap_or(0.0),
        k: v.get("k").and_then(Value::as_str).map(str::to_owned),
    })
}

/// `bopeebo-chart.json` -> (`bopeebo-metadata.json`, None);
/// `bopeebo-chart-erect.json` -> (`bopeebo-metadata-erect.json`, Some("erect")).
pub fn vslice_meta_name(file: &str) -> Option<(String, Option<String>)> {
    let stem = file.strip_suffix(".json")?;
    if let Some(base) = stem.strip_suffix("-chart") {
        return Some((format!("{base}-metadata.json"), None));
    }
    let i = stem.rfind("-chart-")?;
    let (base, var) = (&stem[..i], &stem[i + "-chart-".len()..]);
    (!base.is_empty() && !var.is_empty() && !var.contains('-'))
        .then(|| (format!("{base}-metadata-{var}.json"), Some(var.to_string())))
}

/// Valor de evento da Psych como texto (`"0.6"`, `1` -> `"1"`).
fn ev_str(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

/// Um evento da Psych, normalizado para o que a cena entende quando dá.
pub fn psych_event(time_ms: f64, name: &str, v1: String, v2: String) -> Vec<SongEvent> {
    // Psych `Hey!`: bf/0 = BF, gf/1 = GF, o resto = os dois.
    let hey_target = |s: &str| match s.trim().to_lowercase().as_str() {
        "bf" | "boyfriend" | "0" => Some("bf"),
        "gf" | "girlfriend" | "1" => Some("gf"),
        _ => None,
    };
    let play = |anim: &str, who: &str| SongEvent {
        time_ms,
        kind: "PlayAnimation".into(),
        value: serde_json::json!({"anim": anim, "target": who, "psych": name}),
    };
    match name {
        "Hey!" => match hey_target(&v1) {
            Some("bf") => vec![play("hey", "bf")],
            Some(_) => vec![play("cheer", "gf")],
            None => vec![play("hey", "bf"), play("cheer", "gf")],
        },
        "Play Animation" if !v1.trim().is_empty() => {
            // Psych: value2 = "BF"/"GF"/"Dad" ou 0/1/2 (0 = dad aqui).
            let who = match v2.trim().to_lowercase().as_str() {
                "bf" | "boyfriend" | "1" => "bf",
                "gf" | "girlfriend" | "2" => "gf",
                _ => "dad",
            };
            vec![play(v1.trim(), who)]
        }
        _ => vec![SongEvent { time_ms, kind: name.to_string(), value: serde_json::json!({"value1": v1, "value2": v2}) }],
    }
}

/// `[tempo, [[nome, v1, v2], ...]]` (Psych 0.6+) ou `[tempo, nome, v1, v2]` (0.5).
fn psych_events(entry: &Value) -> Vec<SongEvent> {
    let Some(a) = entry.as_array() else { return Vec::new() };
    let Some(t) = a.first().and_then(Value::as_f64).filter(|t| t.is_finite()) else { return Vec::new() };
    match a.get(1) {
        Some(Value::Array(list)) => list
            .iter()
            .filter_map(Value::as_array)
            .filter_map(|e| Some((e.first()?.as_str()?.to_string(), e)))
            .flat_map(|(n, e)| psych_event(t, &n, ev_str(e.get(1)), ev_str(e.get(2))))
            .collect(),
        Some(Value::String(n)) => psych_event(t, n, ev_str(a.get(2)), ev_str(a.get(3))),
        _ => Vec::new(),
    }
}

/// Evento antigo dentro de `sectionNotes`: `[tempo, -1, nome, v1, v2]`.
fn legacy_psych_event(entry: &[Value]) -> Option<Vec<SongEvent>> {
    let t = entry.first()?.as_f64().filter(|t| t.is_finite())?;
    if entry.get(1)?.as_f64()? >= 0.0 {
        return None;
    }
    let i = (2..entry.len()).find(|&i| entry[i].as_str().is_some_and(|s| !s.is_empty()))?;
    let name = entry[i].as_str()?;
    Some(psych_event(t, name, ev_str(entry.get(i + 1)), ev_str(entry.get(i + 2))))
}

/// Converte `[strumTime, noteData, sustainLength, tipo?]` em `Note`.
/// Entradas com `noteData < 0` (eventos antigos da Psych) ou malformadas são ignoradas.
fn parse_note(entry: &[Value], must_hit: bool, section: usize) -> Option<Note> {
    let time_ms = entry.first()?.as_f64()?;
    let data = entry.get(1)?.as_f64()?;
    if !time_ms.is_finite() || data < 0.0 {
        return None;
    }
    let data = data as i64;
    let sustain_ms = entry.get(2).and_then(Value::as_f64).unwrap_or(0.0).max(0.0);
    let kind = entry.get(3).and_then(|v| match v {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        _ => None,
    });

    let lane = (data % 8) as u8;
    let first_half = lane < 4;
    let side = match (must_hit, first_half) {
        (true, true) | (false, false) => Side::Player,
        _ => Side::Opponent,
    };

    Some(Note {
        time_ms,
        direction: Direction::from_lane(lane),
        side,
        sustain_ms,
        kind,
        section,
    })
}

/// Remove notas empilhadas (mesmo lado, mesma direção, < 1 ms de diferença),
/// assim como o FNF/Psych fazem ao carregar.
fn dedupe_stacked(notes: &mut Vec<Note>) {
    let mut kept: Vec<Note> = Vec::with_capacity(notes.len());
    for note in notes.drain(..) {
        let dup = kept.iter().rev().take_while(|k| note.time_ms - k.time_ms < 1.0).any(|k| {
            k.side == note.side && k.direction == note.direction
        });
        if !dup {
            kept.push(note);
        }
    }
    *notes = kept;
}

#[cfg(test)]
mod tests {
    use super::*;

    const V_CHART: &str = r#"{"version": "2.0.0", "scrollSpeed": {"easy": 1.2, "normal": 1.3},
        "events": [{"t": 2400, "e": "FocusCamera", "v": 0}, {"t": 0, "e": "FocusCamera", "v": {"char": 1}},
                   {"t": 4200, "e": "PlayAnimation", "v": {"anim": "hey", "target": "bf"}}],
        "notes": {"easy": [{"t": 0, "d": 6}],
                  "normal": [{"t": 600, "d": 7, "l": 525}, {"t": 0, "d": 6}, {"t": 3000, "d": 1, "k": "normal"}]}}"#;
    const V_META: &str = r#"{"version": "2.2.4", "songName": "Bopeebo",
        "playData": {"difficulties": ["easy", "normal"],
                     "characters": {"player": "bf", "girlfriend": "gf", "opponent": "dad"}, "stage": "mainStage"},
        "timeChanges": [{"t": 0, "b": 0, "bpm": 100}, {"t": 2400, "bpm": 200}]}"#;

    #[test]
    fn psych_events_and_lenient_sections() {
        let json = r#"{"song": {"song": "X", "bpm": 120,
            "events": [[500, [["Hey!", "GF", ""], ["Play Animation", "scared", "2"], ["Camera Follow Pos", 10, ""]]],
                       [0, "Hey!", "", ""]],
            "notes": [{"mustHitSection": null}, {"sectionNotes": [[0, 1, 0], "lixo", [100, -1, "Change Character", "dad", "pico"]]}]}}"#;
        let c = Chart::from_json_str(json).unwrap();
        assert_eq!(c.sections.len(), 2);
        assert_eq!(c.sections[1].start_ms, 2000.0);
        assert_eq!(c.notes.len(), 1);
        let kinds: Vec<_> = c.events.iter().map(|e| (e.time_ms, e.kind.as_str())).collect();
        assert_eq!(kinds[..2], [(0.0, "PlayAnimation"), (0.0, "PlayAnimation")]);
        let cc = c.events.iter().find(|e| e.kind == "Change Character").unwrap();
        assert_eq!(cc.value["value1"], "dad");
        assert_eq!(cc.value["value2"], "pico");
        let gf = c.events.iter().find(|e| e.time_ms == 500.0 && e.value["anim"] == "cheer").unwrap();
        assert_eq!(gf.value["target"], "gf");
        assert!(c.events.iter().any(|e| e.value["anim"] == "scared" && e.value["target"] == "gf"));
        assert_eq!(c.events.iter().find(|e| e.kind == "Camera Follow Pos").unwrap().value["value1"], "10");
        let evs = Chart::psych_events_file(r#"{"song": {"events": [[1, [["Hey!", "BF", ""]]]], "notes": []}}"#).unwrap();
        assert_eq!(evs[0].value["target"], "bf");
    }

    #[test]
    fn vslice_variation_names_and_bad_notes() {
        assert_eq!(vslice_meta_name("bopeebo-chart.json"), Some(("bopeebo-metadata.json".into(), None)));
        assert_eq!(
            vslice_meta_name("dad-battle-chart-erect.json"),
            Some(("dad-battle-metadata-erect.json".into(), Some("erect".into())))
        );
        assert_eq!(vslice_meta_name("x-chart-y-chart.json"), Some(("x-chart-y-metadata.json".into(), None)));
        assert_eq!(vslice_meta_name("bopeebo.json"), None);
        let chart = r#"{"notes": {"hard": [{"t": 0, "d": 2.0}, {"t": "x", "d": 1}, {"d": 3}]}, "events": [{"t": 0}, {"t": 1, "e": "FocusCamera", "v": 0}]}"#;
        let c = Chart::from_vslice(chart, V_META, Some("hard")).unwrap();
        assert_eq!(c.notes.len(), 1);
        assert_eq!(c.events.len(), 1);
    }

    #[test]
    fn parses_vslice_chart_and_metadata() {
        let c = Chart::from_vslice(V_CHART, V_META, Some("normal")).unwrap();
        assert_eq!(c.name, "Bopeebo");
        assert_eq!((c.bpm, c.speed), (100.0, 1.3));
        assert_eq!(c.player2.as_deref(), Some("dad"));
        assert_eq!(c.stage.as_deref(), Some("mainStage"));
        assert_eq!(c.notes.len(), 3);
        assert_eq!(c.notes[0].side, Side::Opponent);
        assert_eq!(c.notes[0].direction, Direction::Up);
        assert_eq!(c.notes[1].sustain_ms, 525.0);
        assert_eq!(c.notes[1].direction, Direction::Right);
        assert_eq!(c.notes[2].side, Side::Player);
        assert_eq!(c.notes[2].kind, None);
        // BPM 100 -> 150 ms por step; 2400 ms = 16 steps.
        assert_eq!(c.bpm_changes[1].step, 16.0);
        // Seções do FocusCamera: 0 oponente, 2400 jogador.
        assert_eq!(c.sections.iter().map(|s| (s.start_ms, s.must_hit)).collect::<Vec<_>>(), [(0.0, false), (2400.0, true)]);
        assert_eq!(c.notes[2].section, 1);
        assert_eq!(c.events.len(), 3);
        assert_eq!(c.events[0].focus_target(), Some(1));
        // Dificuldade ausente cai no normal.
        assert_eq!(Chart::from_vslice(V_CHART, V_META, Some("hard")).unwrap().notes.len(), 3);
        assert_eq!(Chart::from_vslice(V_CHART, V_META, Some("easy")).unwrap().speed, 1.2);
        let mut d = Chart::vslice_difficulties(V_CHART);
        d.sort();
        assert_eq!(d, ["easy", "normal"]);
    }

    const BASE: &str = include_str!("../tests/fixtures/base_chart.json");
    const PSYCH: &str = include_str!("../tests/fixtures/psych_chart.json");

    #[test]
    fn parses_base_chart_metadata() {
        let c = Chart::from_json_str(BASE).unwrap();
        assert_eq!(c.name, "Bopeebo");
        assert_eq!(c.bpm, 100.0);
        assert_eq!(c.speed, 1.1);
        assert!(c.needs_voices);
        assert_eq!(c.player1.as_deref(), Some("bf"));
        assert_eq!(c.player2.as_deref(), Some("dad"));
        assert_eq!(c.sections.len(), 3);
    }

    #[test]
    fn maps_lanes_by_must_hit_section() {
        let c = Chart::from_json_str(BASE).unwrap();
        // Seção 0: mustHitSection=false -> 0..3 oponente, 4..7 jogador
        let n0 = c.notes.iter().find(|n| n.time_ms == 0.0).unwrap();
        assert_eq!((n0.side, n0.direction), (Side::Opponent, Direction::Left));
        let n1 = c.notes.iter().find(|n| n.time_ms == 600.0).unwrap();
        assert_eq!((n1.side, n1.direction), (Side::Player, Direction::Right));
        // Seção 1: mustHitSection=true -> 0..3 jogador, 4..7 oponente
        let n2 = c.notes.iter().find(|n| n.time_ms == 2400.0).unwrap();
        assert_eq!((n2.side, n2.direction), (Side::Player, Direction::Down));
        let n3 = c.notes.iter().find(|n| n.time_ms == 3000.0).unwrap();
        assert_eq!((n3.side, n3.direction), (Side::Opponent, Direction::Up));
    }

    #[test]
    fn psych_v1_lanes_ignore_must_hit_section() {
        let sides = |format: &str, wrapped: bool| {
            let song = format!(
                r#"{{{format}"song": "X", "bpm": 120, "notes": [{{"mustHitSection": false, "sectionNotes": [[0, 0, 0], [100, 5, 0]]}}, {{"mustHitSection": true, "sectionNotes": [[2000, 0, 0], [2100, 5, 0]]}}]}}"#
            );
            let text = if wrapped { format!(r#"{{"song": {song}}}"#) } else { song };
            let c = Chart::from_json_str(&text).unwrap();
            // A câmera continua pela seção.
            assert_eq!(c.sections.iter().map(|s| s.must_hit).collect::<Vec<_>>(), [false, true]);
            c.notes.iter().map(|n| n.side).collect::<Vec<_>>()
        };
        use Side::{Opponent, Player};
        for wrapped in [false, true] {
            for format in [r#""format": "psych_v1", "#, r#""format": "psych_v1_convert", "#] {
                assert_eq!(sides(format, wrapped), [Player, Opponent, Player, Opponent]);
            }
            for format in ["", r#""format": "psych_legacy", "#, r#""format": 1, "#] {
                assert_eq!(sides(format, wrapped), [Opponent, Player, Player, Opponent]);
            }
        }
    }

    #[test]
    fn notes_are_sorted_and_keep_sustain() {
        let c = Chart::from_json_str(BASE).unwrap();
        assert!(c.notes.windows(2).all(|w| w[0].time_ms <= w[1].time_ms));
        let held = c.notes.iter().find(|n| n.time_ms == 2400.0).unwrap();
        assert_eq!(held.sustain_ms, 450.0);
        assert!(held.is_sustain());
        assert_eq!(c.player_notes().count(), 4);
        assert_eq!(c.opponent_notes().count(), 2);
    }

    #[test]
    fn section_timing_and_bpm_change() {
        let c = Chart::from_json_str(BASE).unwrap();
        // 100 BPM, 16 steps = 4 beats = 2400 ms
        assert_eq!(c.sections[1].start_ms, 2400.0);
        // Seção 2 muda para 150 BPM
        assert_eq!(c.bpm_changes.len(), 2);
        assert_eq!(c.bpm_changes[1].bpm, 150.0);
        assert_eq!(c.bpm_changes[1].time_ms, 4800.0);
        assert_eq!(c.bpm_changes[1].step, 32.0);
    }

    #[test]
    fn parses_psych_chart_with_types_and_events() {
        let c = Chart::from_json_str(PSYCH).unwrap();
        assert_eq!(c.name, "Test Psych");
        assert_eq!(c.gf.as_deref(), Some("gf"));
        assert_eq!(c.stage.as_deref(), Some("stage"));
        // nota com noteData -1 (evento antigo) é ignorada, duplicata removida
        assert_eq!(c.notes.len(), 3);
        let hurt = c.notes.iter().find(|n| n.kind.is_some()).unwrap();
        assert_eq!(hurt.kind.as_deref(), Some("Hurt Note"));
        // sectionBeats = 2 a 120 BPM -> 1000 ms
        assert_eq!(c.sections[1].start_ms, 1000.0);
    }

    #[test]
    fn accepts_unwrapped_song_object() {
        let json = r#"{"song":"Solo","bpm":120,"speed":2,"notes":[
            {"mustHitSection":true,"sectionNotes":[[500,1,0]]}]}"#;
        let c = Chart::from_json_str(json).unwrap();
        assert_eq!(c.name, "Solo");
        assert_eq!(c.notes[0].side, Side::Player);
        assert_eq!(c.notes[0].direction, Direction::Down);
    }

    #[test]
    fn rejects_invalid_bpm() {
        let json = r#"{"song":{"song":"x","bpm":0,"notes":[]}}"#;
        assert!(matches!(Chart::from_json_str(json), Err(ChartError::Invalid(_))));
    }

    const CNE: &str = r#"{"codenameChart": true, "stage": "tank", "scrollSpeed": 2.6, "noteTypes": ["Hurt Note", null],
        "strumLines": [
            {"type": 0, "position": "dad", "characters": ["tankman"], "vocalsSuffix": "-Opponent",
             "notes": [{"time": 500, "id": 3, "sLen": 200, "type": 1}, {"time": 0, "id": 2, "sLen": 0, "type": 0}]},
            {"type": 1, "position": "boyfriend", "characters": ["bf"], "keyCount": 4,
             "notes": [{"time": 1000, "id": 0, "sLen": -5, "type": 9}, {"id": null}, "lixo", {"time": 1100, "id": -1}]},
            {"type": 2, "position": "girlfriend", "characters": ["pico-speakers"], "notes": [{"time": 0, "id": 1}]}],
        "events": [{"name": "Camera Movement", "time": 1000, "params": [1]},
                   {"name": "Camera Movement", "time": 0, "params": [0]},
                   {"name": "Camera Movement", "time": 1500, "params": [2]}]}"#;

    #[test]
    fn codename_strumlines_notes_and_meta() {
        let c = Chart::from_codename(CNE, Some(r#"{"displayName": "Stress!", "bpm": 178}"#), None, "stress").unwrap();
        assert_eq!((c.name.as_str(), c.bpm, c.speed), ("Stress!", 178.0, 2.6));
        assert_eq!(
            (c.player1.as_deref(), c.player2.as_deref(), c.gf.as_deref(), c.stage.as_deref()),
            (Some("bf"), Some("tankman"), Some("pico-speakers"), Some("tank"))
        );
        // Ordenadas; linha adicional e entradas malformadas de fora; tipo pelo índice (1 = o primeiro).
        let n: Vec<_> = c.notes.iter().map(|n| (n.time_ms, n.side, n.direction, n.sustain_ms, n.kind.as_deref())).collect();
        assert_eq!(
            n,
            [
                (0.0, Side::Opponent, Direction::Up, 0.0, None),
                (500.0, Side::Opponent, Direction::Right, 200.0, Some("Hurt Note")),
                (1000.0, Side::Player, Direction::Left, 0.0, None),
            ]
        );
        assert_eq!(c.events.iter().filter_map(SongEvent::focus_target).collect::<Vec<_>>(), [1, 0, 2]);
        assert_eq!(c.sections.iter().map(|s| s.must_hit).collect::<Vec<_>>(), [false, true, false]);
        assert_eq!(c.notes[2].section, 1);
        let info = c.codename.unwrap();
        assert_eq!((info.folder.as_str(), info.player_voice.as_deref(), info.opponent_voice.as_deref()), ("stress", None, Some("Opponent")));
        // `meta` dentro do chart vence o meta.json; sem nenhum, padrões e o nome da pasta.
        let inline = CNE.replacen('{', r#"{"meta": {"bpm": 90, "needsVoices": false},"#, 1);
        let c = Chart::from_codename(&inline, Some(r#"{"bpm": 178, "displayName": "S"}"#), None, "stress").unwrap();
        assert_eq!((c.bpm, c.name.as_str()), (90.0, "S"));
        assert!(c.needs_voices, "voz própria da strumline toca mesmo com needsVoices: false");
        let c = Chart::from_codename(CNE, None, None, "stress").unwrap();
        assert_eq!((c.bpm, c.name.as_str()), (100.0, "stress"));
    }

    #[test]
    fn codename_roles_without_opponent_and_camera_start() {
        // Tutorial: a GF é a oponente e não há linha separada para ela.
        let tut = r#"{"codenameChart": "true", "strumLines": [
            {"type": 0, "position": "girlfriend", "characters": ["gf"], "notes": []},
            {"type": 1, "characters": ["bf"], "notes": []}], "events": null, "noteTypes": null}"#;
        let c = Chart::from_codename(tut, None, None, "tutorial").unwrap();
        assert_eq!((c.player2.as_deref(), c.gf.as_deref()), (Some("gf"), Some("")));
        assert!(c.events.is_empty());
        // Primeira strumline = jogador: a câmera começa nele, e os índices dos eventos seguem as
        // linhas do arquivo mesmo com uma inválida no meio.
        let swapped = r#"{"codenameChart": true, "strumLines": [
            {"type": 1, "characters": ["bf"], "notes": []}, null, {"type": 0, "characters": ["dad"], "notes": []}],
            "events": [{"name": "Play Animation", "time": 5, "params": [2, "hey"]},
                       {"name": "Camera Movement", "time": 9, "params": [7]}]}"#;
        let c = Chart::from_codename(swapped, None, None, "x").unwrap();
        assert_eq!((c.events[0].time_ms, c.events[0].focus_target()), (0.0, Some(0)));
        assert_eq!(c.events[1].value["target"], "dad");
        assert_eq!(c.events[2].kind, "Camera Movement", "índice inexistente: passa cru");
    }

    #[test]
    fn codename_events_and_bpm() {
        let extra = r#"{"events": [
            {"name": "Play Animation", "time": 600, "params": [1, "hey", true]},
            {"name": "BPM Change", "time": 1200, "params": [200]},
            {"name": "BPM Change", "time": 1300, "params": [200]},
            {"name": "BPM Change", "time": 1400, "params": ["x"]},
            {"type": 1, "time": 700, "params": [1]},
            {"name": "Camera Zoom", "time": 800, "params": [true, 1.2, "camGame", 8, "quart", "Out", "direct", false]},
            {"name": "Camera Zoom", "time": 801, "params": [false, 1.1]},
            {"name": "Camera Zoom", "time": 802, "params": [true, 1.2, "camHUD", 8, "quart", "Out", "direct", false]},
            {"name": "Meu Evento", "time": 900, "params": ["a", 2, "c"]},
            {"name": "sem tempo"}, 3, [950, [["Hey!", "BF", ""]]]]}"#;
        let c = Chart::from_codename(CNE, Some(r#"{"bpm": 100}"#), Some(extra), "x").unwrap();
        // 1200 ms a 100 BPM = 8 steps; BPM repetido ou inválido não conta.
        assert_eq!(c.bpm_changes, [BpmChange { time_ms: 0.0, step: 0.0, bpm: 100.0 }, BpmChange { time_ms: 1200.0, step: 8.0, bpm: 200.0 }]);
        let at = |t: f64| c.events.iter().find(|e| e.time_ms == t).unwrap();
        assert_eq!((at(600.0).kind.as_str(), &at(600.0).value["anim"], &at(600.0).value["target"]), ("PlayAnimation", &"hey".into(), &"bf".into()));
        assert_eq!(at(600.0).value["psych"], "Play Animation");
        assert_eq!(at(700.0).focus_target(), Some(0));
        let z = &at(800.0).value;
        assert_eq!((&z["zoom"], &z["duration"], &z["ease"], &z["easeDir"], &z["mode"]), (&1.2.into(), &8.0.into(), &"quart".into(), &"Out".into(), &"direct".into()));
        assert_eq!((&at(801.0).value["duration"], &at(801.0).value["mode"]), (&0.0.into(), &"stage".into()));
        assert_eq!(at(802.0).kind, "Camera Zoom");
        let raw = at(900.0);
        assert_eq!((raw.kind.as_str(), &raw.value["value1"], &raw.value["value2"], &raw.value["params"][2]), ("Meu Evento", &"a".into(), &"2".into(), &"c".into()));
        assert_eq!(at(950.0).value["anim"], "hey", "evento da Psych num events.json convertido");
    }

    #[test]
    fn codename_continuous_bpm_keeps_steps_exact() {
        let extra = r#"{"events": [{"name": "Continuous BPM Change", "time": 600, "params": [200, 8]},
                                   {"name": "BPM Change", "time": 700, "params": [50]}]}"#;
        let c = Chart::from_codename(CNE, Some(r#"{"bpm": 100}"#), Some(extra), "x").unwrap();
        assert_eq!(c.bpm_changes.len(), 1 + 8 + 1, "a mudança no meio da gradual é descartada");
        let end = c.bpm_changes.last().unwrap();
        // Fórmula do Conductor da Codename: steps / (novo - antigo) * ln(novo / antigo) * 15000.
        let want = 600.0 + 8.0 / 100.0 * 2f64.ln() * 15_000.0;
        assert!((end.time_ms - want).abs() < 1e-6 && (end.step - 12.0).abs() < 1e-9 && end.bpm == 200.0);
        assert!(c.bpm_changes.windows(2).all(|w| w[0].time_ms < w[1].time_ms && w[0].bpm < w[1].bpm));
    }

    #[test]
    fn legacy_and_psych_v1_charts_inside_codename_layout() {
        let old = r#"{"song": {"song": "Blammed", "bpm": 120, "player2": "pico", "notes": [
            {"mustHitSection": false, "sectionNotes": [[0, 0, 0]]}, {"mustHitSection": true, "sectionNotes": [[2000, 0, 0]]}]}}"#;
        let c = Chart::from_codename(old, Some(r#"{"displayName": "BLAMMED", "bpm": 999}"#), None, "blammed").unwrap();
        assert_eq!((c.name.as_str(), c.bpm, c.player2.as_deref()), ("BLAMMED", 120.0, Some("pico")));
        assert_eq!(c.notes.iter().map(|n| n.side).collect::<Vec<_>>(), [Side::Opponent, Side::Player]);
        assert!(c.events.is_empty(), "sem events.json a câmera continua pelas seções");
        // Um foco no events.json não apaga o das seções.
        let extra = r#"{"events": [{"name": "Camera Movement", "time": 3000, "params": [2]}, {"name": "BPM Change", "time": 4000, "params": [60]}]}"#;
        let c = Chart::from_codename(old, None, Some(extra), "blammed").unwrap();
        let focus: Vec<_> = c.events.iter().filter_map(|e| Some((e.time_ms, e.focus_target()?))).collect();
        assert_eq!(focus, [(0.0, 1), (2000.0, 0), (3000.0, 2)]);
        assert_eq!(c.bpm_changes[1], BpmChange { time_ms: 4000.0, step: 32.0, bpm: 60.0 });
        // psych_v1: 0..=3 é sempre do jogador.
        let v1 = r#"{"format": "psych_v1_convert", "song": "X", "bpm": 120, "notes": [{"mustHitSection": false, "sectionNotes": [[0, 0, 0], [0, 5, 0]]}]}"#;
        let c = Chart::from_codename(v1, None, None, "x").unwrap();
        assert_eq!(c.notes.iter().map(|n| n.side).collect::<Vec<_>>(), [Side::Player, Side::Opponent]);
    }

    #[test]
    fn codename_invalid_charts_are_errors() {
        assert!(matches!(Chart::from_codename("{ nao", None, None, "x"), Err(ChartError::Json(_))));
        assert!(Chart::from_codename(r#"{"codenameChart": true}"#, None, None, "x").is_err(), "sem strumLines");
        assert!(matches!(Chart::from_codename(V_CHART, None, None, "x"), Err(ChartError::Invalid(_))));
    }
}
