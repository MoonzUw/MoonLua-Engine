//! Modelo de dados: personagens, estilos, músicas, scores, favoritos e filtros.
//! Tudo é indexado por IDs `u32`; as strings só servem para exibição (borrow, sem clone).

use std::collections::HashMap;

use crate::engine::SpriteFrame;
use crate::ids::*;

pub const MAX_CHARS: usize = 64;
pub const GRID_SLOTS: usize = 9;
pub const MAX_DIFFS: usize = 32;

// ---------------------------------------------------------------------------
// Personagens
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unlock {
    Open,
    Locked,
    /// Acabou de ser desbloqueado: toca a animação de cadeado quebrando uma vez.
    NewlyUnlocked,
}

#[derive(Clone, Debug)]
pub struct SkinDef {
    pub name: Box<str>,
    pub style: StyleId,
    pub portrait_idle: AnimId,
}

/// GF/parceira do Character Select (`charSelect.gf.assetPath` do `data/players/<k>.json`,
/// ex.: `charSelect/gfChill`, `charSelect/neneChill`). Atlas do Animate com rótulos
/// `idle`, `confirm`, `deselect`; os dois últimos caem no `idle` se faltarem.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GfAnims {
    pub idle: AnimId,
    pub confirm: AnimId,
    pub deselect: AnimId,
}

#[derive(Clone, Debug)]
pub struct CharacterDef {
    pub id: CharId,
    pub key: Box<str>,
    pub name: Box<str>,
    pub unlock: Unlock,
    /// Posição na grade 3×3 (0..9, linha-major).
    pub grid_slot: u8,
    pub icon_idle: AnimId,
    pub icon_confirm: AnimId,
    pub nametag: SpriteFrame,
    pub portrait_idle: AnimId,
    pub portrait_select: AnimId,
    pub portrait_deselect: AnimId,
    /// Rótulo `slidein` do retrato (entrada/troca de personagem). `None` = fade simples.
    pub portrait_slidein: Option<AnimId>,
    /// `None` = o pacote/JSON não traz GF para este personagem: nada é desenhado.
    pub gf: Option<GfAnims>,
    pub dj_idle: AnimId,
    /// Bitmask de `CharId` cujas músicas este personagem pode jogar (inclui ele mesmo).
    pub owned_mask: u64,
    /// `showUnownedChars` do V-Slice: mostra músicas de outros personagens também.
    pub show_unowned: bool,
    /// `skins[0]` é a padrão. Nunca vazio.
    pub skins: Box<[SkinDef]>,
}

impl CharacterDef {
    #[inline]
    pub fn can_play(&self, players_mask: u64) -> bool {
        self.show_unowned || (self.owned_mask & players_mask) != 0
    }
    #[inline]
    pub fn skin(&self, i: u8) -> &SkinDef {
        let n = self.skins.len();
        &self.skins[(i as usize).min(n.saturating_sub(1))]
    }
}

/// `FreeplayStyle` do V-Slice.
#[derive(Clone, Debug)]
pub struct StyleDef {
    pub bg: SpriteFrame,
    pub capsule_selected: SpriteFrame,
    pub capsule_unselected: SpriteFrame,
    /// RGBA do texto do capsule (`capsuleTextColors[0]`).
    pub text_color: u32,
    pub start_delay: f32,
}

// ---------------------------------------------------------------------------
// Músicas
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PreviewSpec {
    pub sound: SoundId,
    pub start_ms: u32,
    pub end_ms: u32,
}

impl PreviewSpec {
    pub const NONE: Self = Self { sound: SoundId::NONE, start_ms: 0, end_ms: 0 };
    #[inline] pub fn is_valid(&self) -> bool { !self.sound.is_none() && self.end_ms > self.start_ms }
}

/// Uma combinação (variação/mix × dificuldade) de uma música.
#[derive(Clone, Copy, Debug)]
pub struct DiffEntry {
    pub variation: VariationId,
    pub diff: DiffId,
    /// 0..=15 (`DifficultyStars` do V-Slice).
    pub stars: u8,
    pub bpm: f32,
    /// Quais personagens jogam esta variação (bitmask de `CharId`).
    pub players_mask: u64,
    pub preview: PreviewSpec,
}

#[derive(Clone, Debug)]
pub struct SongDef {
    pub id: SongId,
    pub key: Box<str>,
    pub title: Box<str>,
    /// Texto do selo "WEEK 1" etc. Vazio = sem selo.
    pub week_label: Box<str>,
    /// Ícone do oponente (pixel icon).
    pub icon: AnimId,
    pub is_new: bool,
    /// Inicial maiúscula do título (A–Z) ou `b'#'` — usada nos filtros por letra.
    pub initial: u8,
    pub entries: Box<[DiffEntry]>,
}

// ---------------------------------------------------------------------------
// Catálogo
// ---------------------------------------------------------------------------

pub struct Catalog {
    pub chars: Vec<CharacterDef>,
    pub songs: Vec<SongDef>,
    pub styles: Vec<StyleDef>,
    pub diff_names: Vec<Box<str>>,
    /// Sprite do rótulo da dificuldade (EASY/NORMAL/HARD...) — pode ser placeholder.
    pub diff_sprites: Vec<AnimId>,
    pub variation_names: Vec<Box<str>>,
    pub default_style: StyleId,
    /// Slot da grade -> personagem (`CharId::NONE` = vazio).
    pub grid: [CharId; GRID_SLOTS],
}

impl Catalog {
    pub fn empty() -> Self {
        Self {
            chars: Vec::new(),
            songs: Vec::new(),
            styles: Vec::new(),
            diff_names: Vec::new(),
            diff_sprites: Vec::new(),
            variation_names: Vec::new(),
            default_style: StyleId(0),
            grid: [CharId::NONE; GRID_SLOTS],
        }
    }
    #[inline] pub fn character(&self, id: CharId) -> Option<&CharacterDef> { self.chars.get(id.idx()) }
    #[inline] pub fn song(&self, id: SongId) -> Option<&SongDef> { self.songs.get(id.idx()) }
    /// Estilo com fallback para o padrão; `None` só se o catálogo não tem estilo algum.
    pub fn style(&self, id: StyleId) -> Option<&StyleDef> {
        self.styles.get(id.idx()).or_else(|| self.styles.get(self.default_style.idx()))
    }
    pub fn diff_name(&self, d: DiffId) -> &str { self.diff_names.get(d.idx()).map_or("?", |s| s) }
    pub fn variation_name(&self, v: VariationId) -> &str { self.variation_names.get(v.idx()).map_or("", |s| s) }
}

// ---------------------------------------------------------------------------
// Rank / score / favoritos
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum Rank {
    Shit = 0,
    Good,
    Great,
    Excellent,
    Perfect,
    PerfectGold,
}

impl Rank {
    pub const COUNT: usize = 6;
    #[inline] pub fn idx(self) -> usize { self as usize }
    /// Texto de fallback quando o sprite do badge não existe.
    pub fn label(self) -> &'static str {
        match self {
            Rank::Shit => "LOSS",
            Rank::Good => "GOOD",
            Rank::Great => "GREAT",
            Rank::Excellent => "EXCELLENT",
            Rank::Perfect | Rank::PerfectGold => "PERFECT",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ScoreRecord {
    pub score: u32,
    /// 0.0..=1.0
    pub completion: f32,
    pub rank: Option<Rank>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ScoreKey {
    pub song: SongId,
    pub variation: VariationId,
    pub diff: DiffId,
}

/// Fonte de scores locais (save). Só é consultada em troca de seleção/dificuldade/entrada.
pub trait ScoreStore {
    fn get(&self, key: ScoreKey) -> Option<ScoreRecord>;
}

#[derive(Default)]
pub struct MemScores {
    map: HashMap<ScoreKey, ScoreRecord>,
}
impl MemScores {
    pub fn set(&mut self, key: ScoreKey, rec: ScoreRecord) { self.map.insert(key, rec); }
}
impl ScoreStore for MemScores {
    fn get(&self, key: ScoreKey) -> Option<ScoreRecord> { self.map.get(&key).copied() }
}

/// Favoritos como bitset (pré-dimensionado: `toggle` não aloca se `song < capacity`).
#[derive(Default, Clone)]
pub struct Favorites {
    bits: Vec<u64>,
}
impl Favorites {
    pub fn with_capacity(song_count: usize) -> Self { Self { bits: vec![0; song_count.div_ceil(64).max(1)] } }
    #[inline]
    pub fn is_fav(&self, s: SongId) -> bool {
        let (w, b) = (s.idx() / 64, s.idx() % 64);
        self.bits.get(w).is_some_and(|x| (x >> b) & 1 == 1)
    }
    pub fn set(&mut self, s: SongId, on: bool) {
        let (w, b) = (s.idx() / 64, s.idx() % 64);
        if w >= self.bits.len() {
            self.bits.resize(w + 1, 0);
        }
        if on { self.bits[w] |= 1 << b } else { self.bits[w] &= !(1 << b) }
    }
    /// Devolve o novo estado.
    pub fn toggle(&mut self, s: SongId) -> bool {
        let n = !self.is_fav(s);
        self.set(s, n);
        n
    }
}

// ---------------------------------------------------------------------------
// Filtros (LetterSort)
// ---------------------------------------------------------------------------

/// Índices de filtro: 0 = FAV, 1 = ALL, 2.. = grupos de letras, último = `#`.
/// \[est\] Os grupos exatos do V-Slice vêm do atlas `FreeplayLetter`; ajuste aqui.
pub const FILTER_LABELS: [&str; 11] = ["FAV", "ALL", "A-B", "C-D", "E-H", "I-L", "M-N", "O-R", "S-T", "U-Z", "#"];
pub const FILTER_FAV: u8 = 0;
pub const FILTER_ALL: u8 = 1;
const GROUPS: [(u8, u8); 8] = [
    (b'A', b'B'), (b'C', b'D'), (b'E', b'H'), (b'I', b'L'),
    (b'M', b'N'), (b'O', b'R'), (b'S', b'T'), (b'U', b'Z'),
];

pub fn filter_matches(filter: u8, song: &SongDef, favs: &Favorites) -> bool {
    match filter {
        FILTER_FAV => favs.is_fav(song.id),
        FILTER_ALL => true,
        f if (f as usize) < FILTER_LABELS.len() - 1 => {
            let (lo, hi) = GROUPS[f as usize - 2];
            (lo..=hi).contains(&song.initial)
        }
        _ => !song.initial.is_ascii_uppercase(), // '#'
    }
}

#[inline]
pub fn initial_of(title: &str) -> u8 {
    title.bytes().next().map(|b| b.to_ascii_uppercase()).filter(u8::is_ascii_uppercase).unwrap_or(b'#')
}
