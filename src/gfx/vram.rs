//! Quanto cabe na placa. O gatilho do streaming ([`super::stream`]) precisa saber a memória total e o que os outros programas já
//! usam; nem o macroquad nem o wgpu dizem isso, então a pergunta é feita ao sistema: `sysfs` nas AMD, `nvidia-smi` nas NVIDIA.
//!
//! Tudo numa thread à parte, e a carga usa a última resposta que chegou. Sem resposta, vale só o teto fixo de sempre.

use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Memória da placa, em bytes. `used` conta todos os programas, este também.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Card {
    pub total: u64,
    pub used: u64,
}

/// Guardado para o quadro, as cópias dele e o que o driver aloca por conta própria.
pub const RESERVE: u64 = 256 << 20;

static LAST: Mutex<Option<Card>> = Mutex::new(None);
static ASKING: AtomicBool = AtomicBool::new(false);

/// A última resposta do sistema.
pub fn last() -> Option<Card> {
    *LAST.lock().unwrap_or_else(|e| e.into_inner())
}

/// Pergunta de novo, sem esperar. Um pedido por vez.
pub fn refresh() {
    if ASKING.swap(true, Ordering::AcqRel) {
        return;
    }
    let ask = || {
        let card = amd(Path::new("/sys/class/drm")).or_else(nvidia);
        if let Some(c) = card {
            *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some(c);
        }
        ASKING.store(false, Ordering::Release);
    };
    if std::thread::Builder::new().name("memória de vídeo".into()).spawn(ask).is_err() {
        ASKING.store(false, Ordering::Release);
    }
}

/// O que ainda cabe para uma cena, com `ours` bytes já em texturas deste jogo.
pub fn free_for(card: Card, ours: u64) -> u64 {
    // O resto da memória é dos outros. `used` pode ser de antes de a cena anterior sair: nunca passa do que ela tinha.
    let others = card.used.saturating_sub(ours);
    card.total.saturating_sub(others + ours + RESERVE)
}

/// A placa AMD com mais memória.
fn amd(drm: &Path) -> Option<Card> {
    let read = |p: &Path, f: &str| std::fs::read_to_string(p.join("device").join(f)).ok()?.trim().parse::<u64>().ok();
    let cards = std::fs::read_dir(drm).ok()?.flatten().filter_map(|e| {
        let p = e.path();
        Some(Card { total: read(&p, "mem_info_vram_total")?, used: read(&p, "mem_info_vram_used").unwrap_or(0) })
    });
    cards.max_by_key(|c| c.total).filter(|c| c.total > 0)
}

fn nvidia() -> Option<Card> {
    let mut c = Command::new("nvidia-smi");
    c.args(["--query-gpu=memory.total,memory.used", "--format=csv,noheader,nounits"]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(NO_WINDOW);
    }
    let mut child = c.spawn().ok()?;
    let started = Instant::now();
    // Um driver travado não segura a thread para sempre.
    while child.try_wait().ok()?.is_none() {
        if started.elapsed() > Duration::from_secs(5) {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let out = child.wait_with_output().ok().filter(|o| o.status.success())?;
    parse_smi(&String::from_utf8_lossy(&out.stdout))
}

/// `4096, 812` por linha, em MB: a placa com mais memória.
fn parse_smi(text: &str) -> Option<Card> {
    let line = |l: &str| {
        let (total, used) = l.split_once(',')?;
        Some(Card { total: total.trim().parse::<u64>().ok()? << 20, used: used.trim().parse::<u64>().ok()? << 20 })
    };
    text.lines().filter_map(line).max_by_key(|c| c.total).filter(|c| c.total > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1 << 20;

    #[test]
    fn the_biggest_card_answers_and_garbage_does_not() {
        assert_eq!(parse_smi("4096, 812\n"), Some(Card { total: 4096 * MB, used: 812 * MB }));
        assert_eq!(parse_smi("2048, 1\n8192, 5\n").map(|c| c.total), Some(8192 * MB));
        assert_eq!((parse_smi(""), parse_smi("[N/A], [N/A]"), parse_smi("0, 0")), (None, None, None));
        assert_eq!(amd(Path::new("/nao/existe")), None);
    }

    #[test]
    fn what_is_left_counts_the_session_and_the_other_programs() {
        let card = Card { total: 4096 * MB, used: 1000 * MB };
        assert_eq!(free_for(card, 400 * MB), (4096 - 600 - 400 - 256) * MB);
        assert_eq!(free_for(card, 3000 * MB), (4096 - 3000 - 256) * MB, "a resposta é mais velha que a sessão");
        assert_eq!(free_for(Card { total: 512 * MB, used: 500 * MB }, 0), 0);
    }
}
