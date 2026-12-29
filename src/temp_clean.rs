//! Limpeza de sobras, só quando alguém pede (exemplo `clean_temp`): o jogo nunca chama isto.
//!
//! O que conta como sobra é fixo: o que está em `target/tmp/`, pacotes e pedaços soltos direto em `target/` ([`LOOSE`]) e tarefas
//! velhas em `mods/.staging/`. Builds, mods, overlays, saves e qualquer outra pasta ficam de fora, e links são desfeitos, não seguidos.

use crate::mod_download::install::STAGING;
use crate::mods::MODS_DIR;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Extensões de arquivos soltos em `target/` que são pacotes ou pedaços de transferência.
const LOOSE: [&str; 6] = ["tgz", "part", "tmp", "b64", "partial", "download"];
/// Uma tarefa mais nova que isto pode estar em uso.
const STALE: Duration = Duration::from_secs(60 * 60);

#[derive(Debug, Clone, PartialEq)]
pub struct Leftover {
    pub path: PathBuf,
    pub bytes: u64,
}

fn real_dir(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir())
}

fn size(p: &Path) -> u64 {
    match std::fs::symlink_metadata(p) {
        Ok(m) if m.is_dir() => std::fs::read_dir(p).into_iter().flatten().flatten().map(|e| size(&e.path())).sum(),
        Ok(m) => m.len(),
        Err(_) => 0,
    }
}

/// As sobras da raiz do jogo `game`. Não muda nada.
pub fn find(game: &Path) -> Vec<Leftover> {
    let inside = |dir: PathBuf| -> Vec<PathBuf> {
        if !real_dir(&dir) {
            return Vec::new();
        }
        std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect()
    };
    let target = game.join("target");
    if !real_dir(&target) {
        return Vec::new();
    }
    let loose = |p: &PathBuf| {
        let name = p.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
        let known = name.rsplit('.').next().is_some_and(|e| LOOSE.contains(&e)) || name.contains(".part.") || name.ends_with(".tar.gz");
        known && !real_dir(p)
    };
    let old = |p: &PathBuf| std::fs::symlink_metadata(p).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|a| a > STALE);
    let mut all: Vec<PathBuf> = inside(target.join("tmp"));
    all.extend(inside(target).into_iter().filter(loose));
    if real_dir(&game.join(MODS_DIR)) {
        all.extend(inside(game.join(MODS_DIR).join(STAGING)).into_iter().filter(old));
    }
    all.sort();
    all.into_iter().map(|path| Leftover { bytes: size(&path), path }).collect()
}

/// Apaga o que [`find`] achou. Devolve o que não deu para apagar.
pub fn remove(list: &[Leftover]) -> Vec<(PathBuf, std::io::Error)> {
    let gone = |p: &Path| if real_dir(p) { std::fs::remove_dir_all(p) } else { std::fs::remove_file(p) };
    list.iter().filter_map(|l| gone(&l.path).err().map(|e| (l.path.clone(), e))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::tests::Tmp;

    #[test]
    fn only_known_leftovers_go() {
        let t = Tmp::new("limpa", &[
            ("target/tmp/mm.part.aa", "x"), ("target/tmp/pasta/a", "yy"), ("target/publicar.tgz", "z"), ("target/release/moonlua-engine", "jogo"),
            ("target/publicar-release.log", "log"), ("mods/.staging/1-0/pacote.zip", "novo"), ("mods/m/a.part", "do mod"), ("fora/a.tgz", "x"),
        ]);
        #[cfg(unix)]
        std::os::unix::fs::symlink(t.0.join("fora"), t.0.join("target/tmp/link")).expect("link");
        let found = find(&t.0);
        let names: Vec<String> = found.iter().map(|l| l.path.strip_prefix(&t.0).expect("dentro").to_string_lossy().replace('\\', "/")).filter(|n| !n.ends_with("link")).collect();
        assert_eq!(names, ["target/publicar.tgz", "target/tmp/mm.part.aa", "target/tmp/pasta"], "uma tarefa nova pode estar em uso");
        assert_eq!(found.iter().find(|l| l.path.ends_with("pasta")).map(|l| l.bytes), Some(2));
        assert!(remove(&found).is_empty() && find(&t.0).is_empty());
        for kept in ["target/release/moonlua-engine", "target/publicar-release.log", "mods/.staging/1-0/pacote.zip", "mods/m/a.part", "fora/a.tgz"] {
            assert!(t.0.join(kept).is_file(), "{kept}");
        }
    }
}
