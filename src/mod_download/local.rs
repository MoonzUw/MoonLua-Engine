//! Pacotes que já estão neste computador (baixados por um mirror): procurados na pasta `import/` do jogo e na de downloads do
//! usuário. A tela não tem seletor de arquivos do sistema; um caminho também pode ser digitado.

use super::archive::is_package;
use super::import::find_game;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Pasta do jogo onde o usuário pode largar um pacote.
pub const IMPORT_DIR: &str = "import";
const MAX_FOUND: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalPack {
    pub path: PathBuf,
    pub name: String,
    /// 0 = pasta.
    pub size: u64,
}

impl LocalPack {
    fn at(path: PathBuf) -> Option<(SystemTime, Self)> {
        let meta = std::fs::metadata(&path).ok()?;
        let name = path.file_name()?.to_string_lossy().into_owned();
        let good = if meta.is_dir() { find_game(&path, false).is_some() } else { is_package(&name) };
        let size = if meta.is_dir() { 0 } else { meta.len() };
        (good && !name.starts_with('.')).then(|| (meta.modified().unwrap_or(SystemTime::UNIX_EPOCH), Self { path, name, size }))
    }

    /// Um caminho digitado: pacote ou pasta de um jogo. `~` é a pasta do usuário.
    pub fn typed(text: &str) -> Option<Self> {
        let text = text.trim().trim_matches(['"', '\'']);
        let text = text.strip_prefix("file://").unwrap_or(text);
        let path = match text.strip_prefix("~/") {
            Some(rest) => home()?.join(rest),
            None => PathBuf::from(text),
        };
        (path.is_absolute()).then(|| Self::at(path))?.map(|p| p.1)
    }
}

fn home() -> Option<PathBuf> {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(var).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Pasta de downloads: no Linux ela pode ter outro nome (`user-dirs.dirs`).
pub fn downloads_dir() -> Option<PathBuf> {
    let home = home()?;
    let config = std::env::var_os("XDG_CONFIG_HOME").map_or_else(|| home.join(".config"), PathBuf::from);
    let named = std::fs::read_to_string(config.join("user-dirs.dirs")).ok().and_then(|t| xdg_download(&t, &home));
    named.or_else(|| Some(home.join("Downloads"))).filter(|p| p.is_dir())
}

fn xdg_download(text: &str, home: &Path) -> Option<PathBuf> {
    let value = text.lines().find_map(|l| l.trim().strip_prefix("XDG_DOWNLOAD_DIR="))?.trim().trim_matches('"');
    Some(match value.strip_prefix("$HOME") {
        Some(rest) => home.join(rest.trim_start_matches('/')),
        None => PathBuf::from(value),
    })
}

/// Pacotes de `dirs`, do mais novo para o mais velho.
pub fn find(dirs: &[PathBuf]) -> Vec<LocalPack> {
    let mut all: Vec<(SystemTime, LocalPack)> = Vec::new();
    for d in dirs {
        // Em `mods/` só interessam os pacotes: as pastas já são mods.
        let only_files = d.file_name().is_some_and(|n| n == crate::mods::MODS_DIR);
        all.extend(crate::compat::entries(d).into_iter().filter(|p| !only_files || p.is_file()).take(5000).filter_map(LocalPack::at));
    }
    all.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
    all.truncate(MAX_FOUND);
    all.into_iter().map(|p| p.1).collect()
}

/// Onde procurar, com o jogo em `game_root`.
pub fn places(game_root: &Path) -> Vec<PathBuf> {
    [game_root.join(IMPORT_DIR), game_root.join(crate::mods::MODS_DIR)].into_iter().chain(downloads_dir().filter(|_| !cfg!(test))).filter(|p| p.is_dir()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::tests::Tmp;

    #[test]
    fn finds_packages_and_unpacked_games() {
        let t = Tmp::new("locais", &[("import/a.zip", "PK"), ("import/b.RAR", "x"), ("import/foto.png", ""), ("import/Jogo/assets/images/a.png", ""), ("import/Outra/a.txt", ""), ("import/.oculto.zip", ""), ("mods/largado.7z", "x"), ("mods/pronto/assets/images/a.png", "")]);
        let mut names: Vec<String> = find(&places(&t.0)).into_iter().map(|p| p.name).collect();
        names.sort();
        assert_eq!(names, ["Jogo", "a.zip", "b.RAR", "largado.7z"]);
        assert!(places(&t.0.join("nada")).is_empty());
        let zip = t.0.join("import/a.zip");
        assert_eq!(LocalPack::typed(&format!(" \"{}\" ", zip.display())).map(|p| (p.path, p.size)), Some((zip, 2)));
        for bad in ["", "import/a.zip", "/nao/existe.zip"] {
            assert_eq!(LocalPack::typed(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_downloads_folder_may_have_another_name() {
        let home = Path::new("/home/x");
        assert_eq!(xdg_download("# a\nXDG_DOWNLOAD_DIR=\"$HOME/Transferências\"\n", home), Some(home.join("Transferências")));
        assert_eq!(xdg_download("XDG_DOWNLOAD_DIR=\"/dados/dl\"", home), Some("/dados/dl".into()));
        assert_eq!(xdg_download("", home), None);
    }
}
