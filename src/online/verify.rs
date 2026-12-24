//! Os dois jogadores têm a mesma música? Um hash das notas (já interpretadas) e do `Inst`, calculado na thread de rede.
//!
//! O hash é das notas, não do arquivo: formatação ou metadados diferentes não separam ninguém, e um remendo de mod que
//! muda o chart separa. Serve para evitar partidas dessincronizadas, não para impedir trapaça.

use super::protocol::{Target, TargetKind};
use crate::chart::{Chart, Side};
use crate::song::Difficulty;
use std::io::Read;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum VerifyError {
    #[error("Voce nao tem esta musica instalada.")]
    Missing,
    #[error("Sua copia desta musica nao tem essa dificuldade.")]
    NoChart,
    #[error("Nao foi possivel ler os arquivos da musica.")]
    Unreadable,
}

/// FNV-1a de 64 bits: estável entre versões e plataformas.
struct Fnv(u64);

impl Fnv {
    fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }

    fn bytes(&mut self, b: &[u8]) {
        for x in b {
            self.0 = (self.0 ^ u64::from(*x)).wrapping_mul(0x0100_0000_01b3);
        }
    }

    fn int(&mut self, v: i64) {
        self.bytes(&v.to_le_bytes());
    }
}

/// Hash da música ou semana nesta máquina. `target.id` vem da rede: só é comparado com o que está instalado, nunca vira
/// caminho.
pub fn local_hash(target: &Target, difficulty: Difficulty) -> Result<String, VerifyError> {
    let dirs = match target.kind {
        TargetKind::Song => {
            let songs = crate::song::discover_songs_with_mods(&crate::assets::songs_dir());
            songs.into_iter().filter(|s| s.name.eq_ignore_ascii_case(&target.id)).map(|s| s.dir).take(1).collect()
        }
        TargetKind::Week => {
            let week = crate::story::active_story_weeks().into_iter().find(|w| w.id.eq_ignore_ascii_case(&target.id));
            let entry = crate::story::WeekEntry::new(week.ok_or(VerifyError::Missing)?, &crate::assets::songs_dir());
            entry.song_dirs.into_iter().collect::<Option<Vec<_>>>().ok_or(VerifyError::Missing)?
        }
    };
    hash_songs(&dirs, difficulty)
}

fn hash_songs(dirs: &[PathBuf], difficulty: Difficulty) -> Result<String, VerifyError> {
    if dirs.is_empty() {
        return Err(VerifyError::Missing);
    }
    let mut h = Fnv::new();
    for dir in dirs {
        let d = Some(difficulty.as_str());
        if crate::song::exact_chart(dir, d).is_none() {
            return Err(VerifyError::NoChart);
        }
        let (chart, audio) = crate::song::find_song(dir, d, Some("default")).ok_or(VerifyError::NoChart)?;
        let chart = Chart::from_file_difficulty(&chart, d).map_err(|_| VerifyError::Unreadable)?;
        hash_chart(&mut h, &chart);
        hash_file(&mut h, crate::assets::find_case_insensitive(&audio, "Inst.ogg").as_deref())?;
    }
    Ok(format!("{:016x}", h.0))
}

fn hash_chart(h: &mut Fnv, c: &Chart) {
    // Milésimos inteiros: a mesma conta em toda máquina.
    let milli = |v: f64| (v * 1000.0).round() as i64;
    h.int(milli(c.speed));
    h.int(milli(c.bpm));
    for b in &c.bpm_changes {
        h.int(milli(b.time_ms));
        h.int(milli(b.bpm));
    }
    h.int(c.notes.len() as i64);
    for n in &c.notes {
        h.int(milli(n.time_ms));
        h.int(milli(n.sustain_ms));
        h.int(n.direction.index() as i64 * 2 + i64::from(n.side == Side::Player));
        h.bytes(n.kind.as_deref().unwrap_or_default().as_bytes());
    }
}

/// Música sem `Inst` também toca (relógio de fallback): conta como "sem áudio".
fn hash_file(h: &mut Fnv, path: Option<&Path>) -> Result<(), VerifyError> {
    let Some(path) = path else {
        h.int(-1);
        return Ok(());
    };
    let mut f = std::fs::File::open(path).map_err(|_| VerifyError::Unreadable)?;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match f.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => h.bytes(&buf[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return Err(VerifyError::Unreadable),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(tag: &str, time: f64, pretty: bool, inst: &[u8]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("moonlua-hash-{tag}-{}", std::process::id())).join("teste");
        std::fs::create_dir_all(&dir).expect("pasta");
        let v = serde_json::json!({"song": {"song": "Teste", "bpm": 100, "speed": 1.5, "needsVoices": false,
            "player1": "bf", "player2": "dad",
            "notes": [{"mustHitSection": true, "sectionNotes": [[time, 0, 0], [900, 5, 120]], "lengthInSteps": 16}]}});
        let text = if pretty { serde_json::to_string_pretty(&v) } else { serde_json::to_string(&v) }.expect("json");
        std::fs::write(dir.join("teste-hard.json"), text).expect("chart");
        std::fs::write(dir.join("Inst.ogg"), inst).expect("inst");
        dir
    }

    #[test]
    fn hash_follows_the_notes_and_the_audio_not_the_formatting() {
        let of = |d: &PathBuf| hash_songs(std::slice::from_ref(d), Difficulty::Hard);
        let a = song("a", 500.0, false, b"som");
        let same = song("b", 500.0, true, b"som");
        let notes = song("c", 510.0, false, b"som");
        let audio = song("d", 500.0, false, b"outro");
        assert_eq!(of(&a), of(&same));
        assert!(of(&a).is_ok_and(|h| h.len() == 16));
        assert_ne!(of(&a), of(&notes));
        assert_ne!(of(&a), of(&audio));
        // Sem cair em silêncio na dificuldade que existe.
        assert_eq!(hash_songs(std::slice::from_ref(&a), Difficulty::Easy), Err(VerifyError::NoChart));
        assert_eq!(hash_songs(&[], Difficulty::Hard), Err(VerifyError::Missing));
        for d in [a, same, notes, audio] {
            let _ = d.parent().map(std::fs::remove_dir_all);
        }
    }

    #[test]
    fn ids_from_the_network_never_become_paths() {
        for id in ["../../etc", "/etc", "nao-existe", ""] {
            for kind in [TargetKind::Song, TargetKind::Week] {
                let t = Target { kind, id: id.into(), title: String::new() };
                assert_eq!(local_hash(&t, Difficulty::Hard), Err(VerifyError::Missing), "{id}");
            }
        }
    }
}
