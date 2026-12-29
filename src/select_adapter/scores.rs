//! `ScoreStore` sobre o `SaveData` da engine (`scores.json`).
//!
//! O módulo só consulta scores ao trocar de seleção/dificuldade; por isso o espelho é um
//! `HashMap` reconstruído **fora do hot path** (ao abrir a tela e depois de cada música).

use moonz_select::state::data::{Catalog, MemScores, Rank, ScoreKey, ScoreRecord, ScoreStore};
use moonz_select::ids::{CharId, DiffId, SongId, VariationId};

use crate::play::{PlayerChoice, SongPick};
use crate::settings::SaveData;
use crate::song::Difficulty;

#[derive(Default)]
pub struct SaveScores {
    mem: MemScores,
}

impl SaveScores {
    pub fn rebuild(&mut self, cat: &Catalog, save: &SaveData) {
        self.mem = MemScores::default();
        for song in &cat.songs {
            for e in song.entries.iter() {
                let id = crate::play::song_score_id(&song.key, Some(cat.variation_name(e.variation)));
                let score = save.song_score_named(&id, cat.diff_name(e.diff));
                let accuracy = save.song_details(&id, cat.diff_name(e.diff)).map_or(0.0, |d| d.accuracy);
                let rank = save.song_rank(&id, cat.diff_name(e.diff)).and_then(rank_of);
                if score > 0 {
                    let key = ScoreKey { song: song.id, variation: e.variation, diff: e.diff };
                    self.mem.set(key, ScoreRecord { score: score.clamp(0, u32::MAX as i64) as u32, completion: (accuracy / 100.0).clamp(0.0, 1.0) as f32, rank });
                }
            }
        }
    }
}

/// O rank gravado ([`crate::results::Rank::id`]) no Freeplay.
fn rank_of(id: &str) -> Option<Rank> {
    Some(match id {
        "loss" => Rank::Shit,
        "good" => Rank::Good,
        "great" => Rank::Great,
        "excellent" => Rank::Excellent,
        "perfect" => Rank::Perfect,
        "perfect-gold" => Rank::PerfectGold,
        _ => return None,
    })
}

impl ScoreStore for SaveScores {
    fn get(&self, key: ScoreKey) -> Option<ScoreRecord> {
        self.mem.get(key)
    }
}

/// Variação e personagem escolhidos no módulo -> o que o gameplay precisa para respeitá-los.
pub fn song_pick(cat: &Catalog, players: &[PlayerChoice], variation: VariationId, ch: CharId) -> SongPick {
    SongPick { variation: Some(cat.variation_name(variation).to_string()), player: players.get(ch.idx()).cloned(), difficulty: None }
}

/// Nome da dificuldade escolhida quando ela não é Easy/Normal/Hard ([`SongPick::difficulty`]).
pub fn custom_difficulty(cat: &Catalog, diff: DiffId) -> Option<String> {
    Some(cat.diff_name(diff)).filter(|n| !n.is_empty() && Difficulty::parse(n).is_none()).map(str::to_owned)
}

/// Dificuldade/música escolhidas no módulo (a variação e o personagem vão em [`song_pick`]) -> o que o `main` precisa para iniciar a partida.
/// Uma dificuldade especial vira `Hard` aqui; o nome dela vai em [`custom_difficulty`].
pub fn resolve_play(cat: &Catalog, song: SongId, _variation: VariationId, diff: DiffId) -> Option<(String, Difficulty)> {
    let s = cat.songs.get(song.idx())?;
    let name = cat.diff_names.get(diff.idx())?;
    let d = Difficulty::parse(name).unwrap_or(Difficulty::Hard);
    Some((s.key.to_string(), d))
}
