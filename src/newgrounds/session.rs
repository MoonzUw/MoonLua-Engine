//! A sessão do jogador guardada em disco, para ele não precisar entrar a cada abertura do jogo.
//!
//! Só o `session_id` que o Newgrounds devolve, o nome para a tela e o projeto a que ela pertence. A senha nunca passa pelo jogo:
//! é digitada no site. O id vale como uma senha temporária, então o arquivo é só do dono (0600 no Unix) e nada daqui vai para o
//! log.
//!
//! O caminho vem de quem cria o [`SessionFile`] (na prática [`crate::settings::config_dir`], que aceita `MOONLUA_CONFIG_DIR`),
//! e só `std::fs` é usado. Nada aqui é erro para o jogo: arquivo ausente, estragado, de outro projeto ou ilegível = deslogado.

use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

const VERSION: u32 = 1;
/// Um arquivo de verdade tem uns 200 bytes.
const MAX_BYTES: u64 = 4096;
const MAX_ID: usize = 512;
const MAX_USER: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Saved {
    pub session_id: String,
    /// Só para mostrar enquanto a sessão é conferida.
    #[serde(default)]
    pub user: String,
}

#[derive(Serialize, Deserialize)]
struct Stored {
    version: u32,
    app_id: String,
    #[serde(flatten)]
    session: Saved,
}

/// Um id que o site pode ter criado: o arquivo pode ter sido mexido.
fn valid_id(id: &str) -> bool {
    (1..=MAX_ID).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_graphic())
}

/// Nome sem caracteres de controle e curto.
pub(super) fn clean_name(name: &str) -> String {
    name.chars().filter(|c| !c.is_control()).take(MAX_USER).collect()
}

enum Found {
    Session(Saved),
    /// Sem arquivo, ou de outro projeto (que pode voltar a ser usado).
    Nothing,
    Broken,
}

pub(super) struct SessionFile {
    path: PathBuf,
    app_id: String,
}

impl SessionFile {
    pub(super) fn new(path: PathBuf, app_id: &str) -> Self {
        Self { path, app_id: app_id.trim().into() }
    }

    /// Versões antigas guardavam só o id, sem extensão no nome.
    fn legacy(&self) -> PathBuf {
        self.path.with_extension("")
    }

    fn temporary(&self) -> PathBuf {
        self.path.with_extension("json.tmp")
    }

    /// A sessão guardada. Arquivo estragado é apagado: não serve para mais nada.
    pub(super) fn load(&self) -> Option<Saved> {
        match self.read() {
            Found::Session(s) => return Some(s),
            Found::Nothing => {}
            Found::Broken => remove(&self.path),
        }
        let old = self.legacy();
        let id = read_small(&old).ok()?;
        let saved = Saved { session_id: id.trim().into(), user: String::new() };
        if !valid_id(&saved.session_id) {
            remove(&old);
            return None;
        }
        // Só larga o antigo com o novo no lugar.
        if self.save(&saved) {
            remove(&old);
        }
        Some(saved)
    }

    fn read(&self) -> Found {
        let text = match read_small(&self.path) {
            Ok(t) => t,
            Err(e) if e.kind() == ErrorKind::InvalidData => return Found::Broken,
            Err(_) => return Found::Nothing,
        };
        match serde_json::from_str::<Stored>(&text) {
            Ok(s) if s.version != VERSION || !valid_id(&s.session.session_id) => Found::Broken,
            Ok(s) if s.app_id != self.app_id => Found::Nothing,
            Ok(s) => Found::Session(Saved { user: clean_name(&s.session.user), ..s.session }),
            Err(_) => Found::Broken,
        }
    }

    /// Escreve ao lado e renomeia: fechar o jogo no meio não deixa um arquivo pela metade. `false` = não deu (com aviso).
    pub(super) fn save(&self, session: &Saved) -> bool {
        if !valid_id(&session.session_id) {
            return false;
        }
        let stored = Stored { version: VERSION, app_id: self.app_id.clone(), session: session.clone() };
        let done = serde_json::to_string_pretty(&stored).map_err(std::io::Error::other).and_then(|t| self.write(&t));
        if let Err(e) = &done {
            let _ = fs::remove_file(self.temporary());
            eprintln!("[newgrounds] sessão não salva: {e}");
        }
        done.is_ok()
    }

    fn write(&self, text: &str) -> std::io::Result<()> {
        if let Some(dir) = self.path.parent().filter(|d| !d.as_os_str().is_empty()) {
            fs::create_dir_all(dir)?;
        }
        let tmp = self.temporary();
        // Sobra de uma queda pode ter outra permissão.
        let _ = fs::remove_file(&tmp);
        let mut open = fs::OpenOptions::new();
        open.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
        let mut f = open.open(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, &self.path)
    }

    /// Apaga tudo o que guarda a sessão, também o de versões antigas.
    pub(super) fn forget(&self) {
        for f in [self.path.clone(), self.legacy(), self.temporary()] {
            remove(&f);
        }
    }
}

/// Texto de um arquivo pequeno. `InvalidData` = grande demais ou não é texto.
fn read_small(path: &Path) -> std::io::Result<String> {
    let mut text = String::new();
    fs::File::open(path)?.take(MAX_BYTES + 1).read_to_string(&mut text)?;
    if text.len() as u64 > MAX_BYTES { Err(ErrorKind::InvalidData.into()) } else { Ok(text) }
}

/// Se o arquivo não puder ser apagado, pelo menos fica vazio: sair da conta não pode deixar a credencial.
fn remove(path: &Path) {
    match fs::remove_file(path) {
        Err(e) if e.kind() != ErrorKind::NotFound && fs::OpenOptions::new().write(true).truncate(true).open(path).is_err() => {
            eprintln!("[newgrounds] não foi possível apagar {}: {e}", path.display());
        }
        _ => {}
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// Pasta própria de um teste, apagada no fim.
    pub(in crate::newgrounds) struct Dir(pub PathBuf);

    impl Dir {
        pub(in crate::newgrounds) fn new(name: &str) -> Self {
            let d = std::env::temp_dir().join(format!("moonlua-ng-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&d);
            Self(d)
        }

        pub(in crate::newgrounds) fn file(&self) -> PathBuf {
            self.0.join("config").join("newgrounds-session.json")
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn moon() -> Saved {
        Saved { session_id: "abc.123".into(), user: "moonz".into() }
    }

    #[test]
    fn a_saved_session_comes_back_and_holds_nothing_else() {
        let dir = Dir::new("salva");
        let f = SessionFile::new(dir.file(), "1:a");
        assert_eq!(f.load(), None, "sem arquivo");
        assert!(f.save(&moon()), "cria a pasta de configuração se ela faltar");
        assert_eq!(SessionFile::new(dir.file(), "1:a").load(), Some(moon()));
        let v: serde_json::Value = serde_json::from_str(&fs::read_to_string(dir.file()).unwrap()).unwrap();
        assert_eq!(v, serde_json::json!({"version": 1, "app_id": "1:a", "session_id": "abc.123", "user": "moonz"}));
        assert_eq!(fs::read_dir(dir.file().parent().unwrap()).unwrap().count(), 1, "sem `.tmp` sobrando");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(dir.file()).unwrap().permissions().mode() & 0o777, 0o600);
        }
        // Outra conta por cima.
        let other = Saved { session_id: "z".into(), user: "outro".into() };
        assert!(f.save(&other) && f.load() == Some(other));
        // A sessão de um projeto não vai para outro, mas continua lá para quando ele voltar.
        assert_eq!(SessionFile::new(dir.file(), "2:b").load(), None);
        assert!(f.load().is_some());
    }

    #[test]
    fn a_broken_file_means_logged_out_and_is_dropped() {
        let dir = Dir::new("estragada");
        let f = SessionFile::new(dir.file(), "1:a");
        let with = |id: &str| format!(r#"{{"version":1,"app_id":"1:a","session_id":{id},"user":"x"}}"#);
        let broken: [Vec<u8>; 9] = [
            Vec::new(),
            b"{\"version\":1,\"app_id\":\"1:a\",\"sess".to_vec(),
            b"[]".to_vec(),
            vec![0xFF, 0xFE, 0x00, 0x80],
            with("\"\"").into_bytes(),
            with("5").into_bytes(),
            with("\"a b\\n\"").into_bytes(),
            with(&format!("\"{}\"", "a".repeat(9000))).into_bytes(),
            with("\"abc\"").replace("\"version\":1", "\"version\":99").into_bytes(),
        ];
        assert!(f.save(&moon()));
        for (i, bytes) in broken.iter().enumerate() {
            fs::write(dir.file(), bytes).unwrap();
            assert_eq!(f.load(), None, "caso {i}");
            assert!(!dir.file().exists(), "caso {i}");
        }
        // Uma pasta no lugar do arquivo também não derruba nada.
        fs::create_dir_all(dir.file()).unwrap();
        assert!(f.load().is_none() && !f.save(&moon()));
        assert!(!f.save(&Saved { session_id: "com espaço".into(), user: String::new() }));
    }

    #[test]
    fn the_file_of_older_versions_is_converted() {
        let dir = Dir::new("antiga");
        let f = SessionFile::new(dir.file(), "1:a");
        fs::create_dir_all(dir.file().parent().unwrap()).unwrap();
        fs::write(f.legacy(), "abc.123\n").unwrap();
        assert_eq!(f.load(), Some(Saved { session_id: "abc.123".into(), user: String::new() }));
        assert!(dir.file().exists() && !f.legacy().exists());
        assert!(f.load().is_some());
        fs::remove_file(dir.file()).unwrap();
        fs::write(f.legacy(), "").unwrap();
        assert!(f.load().is_none() && !f.legacy().exists());
    }

    #[test]
    fn forgetting_leaves_no_copy() {
        let dir = Dir::new("esquecida");
        let f = SessionFile::new(dir.file(), "1:a");
        assert!(f.save(&moon()));
        fs::write(f.legacy(), "abc.123").unwrap();
        fs::write(f.temporary(), "abc.123").unwrap();
        f.forget();
        assert_eq!(fs::read_dir(dir.file().parent().unwrap()).unwrap().count(), 0);
        f.forget();
        assert_eq!(f.load(), None);
    }

    #[test]
    fn names_from_the_site_are_cleaned() {
        assert_eq!(clean_name("moo\u{1b}n\nz"), "moonz");
        assert_eq!(clean_name(&"é".repeat(200)).chars().count(), MAX_USER);
    }
}
