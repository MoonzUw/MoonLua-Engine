//! Arquivos do jogador (opções, recordes, mods, favoritos, sessão) gravados sem risco de ficar pela metade.
//!
//! Cada gravação vai para um `.tmp`, é levada ao disco (`fsync`) e toma o lugar do arquivo com um `rename`; a versão anterior fica em
//! `<arquivo>.bak` e a de antes dela em `<arquivo>.bak2`. Um arquivo que não dá para ler é guardado em `<arquivo>.corrompido` e a
//! cópia boa mais nova assume.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

fn beside(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

/// Grava `text` em `path`. Igual ao que já está lá: não faz nada.
pub fn write(path: &Path, text: &str) -> std::io::Result<()> {
    let old = fs::read(path).ok();
    if old.as_deref() == Some(text.as_bytes()) {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = beside(path, ".tmp");
    let mut f = fs::File::create(&tmp)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()?;
    drop(f);
    // Um arquivo vazio ou cortado não empurra as cópias boas para fora.
    if old.is_some_and(|o| serde_json::from_slice::<serde::de::IgnoredAny>(&o).is_ok()) {
        let bak = beside(path, ".bak");
        let _ = fs::rename(&bak, beside(path, ".bak2"));
        let _ = fs::copy(path, &bak);
    }
    fs::rename(&tmp, path)
}

/// Lê `path` com `parse` (`None` = ilegível). Sem o arquivo: `None`, sem procurar cópias (quem o apaga quer recomeçar).
pub fn read<T>(path: &Path, parse: impl Fn(&str) -> Option<T>) -> Option<T> {
    let load = |p: &Path| fs::read(p).ok().and_then(|b| parse(&String::from_utf8_lossy(&b)));
    if !path.is_file() {
        return None;
    }
    if let Some(v) = load(path) {
        return Some(v);
    }
    let kept = beside(path, ".corrompido");
    let _ = fs::copy(path, &kept);
    let good = [".bak", ".bak2"].iter().map(|s| beside(path, s)).find_map(|p| load(&p).map(|v| (v, p)));
    let from = good.as_ref().map_or("usando o padrão".to_string(), |(_, p)| format!("usando a cópia {}", p.display()));
    eprintln!("[save] WARN: {} ilegível (guardado em {}); {from}", path.display(), kept.display());
    let (v, p) = good?;
    let _ = fs::copy(p, path);
    Some(v)
}

/// [`write`] com o aviso no log. `false` = não gravou.
pub fn save(path: &Path, text: &str) -> bool {
    write(path, text).map_err(|e| eprintln!("[save] não foi possível gravar {}: {e}", path.display())).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_damaged_file_comes_back_from_the_newest_good_copy() {
        let dir = std::env::temp_dir().join(format!("moonlua-storage-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let p = dir.join("x.json");
        let parse = |t: &str| serde_json::from_str::<Vec<i32>>(t).ok();
        assert_eq!(read(&p, parse), None);
        for t in ["[1]", "[2]", "[3]", "[3]"] {
            write(&p, t).expect("grava");
        }
        assert_eq!((read(&p, parse), fs::read_to_string(dir.join("x.json.bak")).unwrap()), (Some(vec![3]), "[2]".into()));
        assert!(!dir.join("x.json.tmp").exists());
        // Cortado no meio, como numa queda de energia.
        fs::write(&p, "[3, 4").unwrap();
        assert_eq!(read(&p, parse), Some(vec![2]));
        assert_eq!(fs::read_to_string(dir.join("x.json.corrompido")).unwrap(), "[3, 4");
        assert_eq!(read(&p, parse), Some(vec![2]), "e o arquivo voltou a ser bom");
        // O cortado nunca vira cópia de segurança.
        fs::write(&p, "").unwrap();
        write(&p, "[9]").unwrap();
        assert_eq!(fs::read_to_string(dir.join("x.json.bak")).unwrap(), "[2]");
        // As duas cópias ruins: o padrão.
        for f in ["x.json", "x.json.bak", "x.json.bak2"] {
            fs::write(dir.join(f), "lixo").unwrap();
        }
        assert_eq!(read(&p, parse), None);
        fs::remove_dir_all(&dir).unwrap();
    }
}
