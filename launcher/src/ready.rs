//! Quando o JOGAR aparece: só com o executável e os assets inteiros no lugar.

use crate::funkin_assets;
use crate::i18n::Lang;
use crate::installer::{self, Target};
use std::path::Path;

/// O que foi conferido na pasta do jogo.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ready {
    /// Projeto com código-fonte: o `cargo run` compila o que faltar, e a pasta de assets é por conta de quem desenvolve.
    source: bool,
    pub game: bool,
    /// Arquivos dos assets oficiais que faltam.
    missing: Vec<String>,
}

/// O lugar do botão JOGAR.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    Shown,
    /// Instalando ou baixando: só o progresso.
    Working,
    /// Falta alguma coisa: só as opções de instalar e reparar.
    Hidden,
}

pub fn start_button(ready: &Ready, installing: bool) -> Start {
    match (installing, ready.can_play()) {
        (true, _) => Start::Working,
        (false, true) => Start::Shown,
        (false, false) => Start::Hidden,
    }
}

impl Ready {
    pub fn check(game_dir: &Path, host: Target) -> Self {
        if installer::has_source(game_dir) {
            return Self { source: true, game: true, missing: Vec::new() };
        }
        let mut roots = vec![game_dir.join("assets")];
        roots.extend(std::fs::read_dir(game_dir.join("dependencies")).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()));
        Self { source: false, game: installer::is_prebuilt(game_dir, host), missing: funkin_assets::missing_in(&roots) }
    }

    pub fn can_play(&self) -> bool {
        self.source || (self.game && self.missing.is_empty())
    }

    /// O que falta, em uma frase.
    pub fn explain(&self, l: Lang) -> String {
        let n = self.missing.len();
        match (self.game, n) {
            (false, _) => ts!(l, "The game is not installed in this folder yet.", "O jogo ainda não está instalado nesta pasta.", "El juego aún no está instalado en esta carpeta.").to_owned(),
            (true, 0) => ts!(l, "Everything is in place.", "Está tudo no lugar.", "Todo está en su lugar.").to_owned(),
            (true, _) => {
                let first = &self.missing[0];
                tr!(l, "The official assets are incomplete: {n} missing ({first}).", "Os assets oficiais estão incompletos: falta(m) {n} ({first}).", "Los assets oficiales están incompletos: falta(n) {n} ({first}).")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn tmp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("moonlua_ready_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).expect("mkdir");
        p
    }

    /// A pasta de uma release, do zero até ficar pronta.
    #[test]
    fn play_only_appears_with_the_game_and_every_asset() {
        let (d, host) = (tmp("fluxo"), Target::host());
        let button = |installing| start_button(&Ready::check(&d, host), installing);
        assert_eq!((button(false), button(true)), (Start::Hidden, Start::Working), "pasta vazia");
        fs::write(d.join(host.exe(installer::GAME_BIN)), b"x").expect("w");
        assert_eq!(button(false), Start::Hidden, "sem assets");
        funkin_assets::tests::fill(&d.join("assets"));
        assert_eq!(button(true), Start::Working, "completo, mas ainda instalando");
        assert_eq!(button(false), Start::Shown);
        // Um arquivo a menos, um vazio, ou uma troca interrompida: some de novo.
        let song = d.join("assets/songs/blazin/Inst.ogg");
        fs::remove_file(&song).expect("rm");
        assert_eq!(button(false), Start::Hidden);
        fs::write(&song, b"").expect("w");
        assert_eq!(button(false), Start::Hidden);
        fs::write(&song, b"x").expect("w");
        fs::write(d.join("assets/.moonlua-incomplete"), b"").expect("w");
        assert_eq!(button(false), Start::Hidden);
        fs::remove_file(d.join("assets/.moonlua-incomplete")).expect("rm");
        assert_eq!(button(false), Start::Shown);
        fs::remove_file(d.join(host.exe(installer::GAME_BIN))).expect("rm");
        assert_eq!(button(false), Start::Hidden, "só os assets");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn the_source_code_can_always_run() {
        let d = tmp("fonte");
        fs::write(d.join("Cargo.toml"), b"").expect("w");
        assert_eq!(start_button(&Ready::check(&d, Target::host()), false), Start::Shown);
        let _ = fs::remove_dir_all(&d);
    }

    /// O `cargo run` na pasta do launcher abriria outro launcher.
    #[test]
    fn the_launcher_folder_is_not_the_game() {
        let own = Path::new(env!("CARGO_MANIFEST_DIR"));
        assert!(own.join("Cargo.toml").is_file() && !installer::is_game_dir(own, Target::host()));
        assert_eq!(start_button(&Ready::check(own, Target::host()), false), Start::Hidden);
    }

    #[test]
    fn says_what_is_missing_in_every_language() {
        let game = Ready { source: false, game: true, missing: vec!["songs/ugh/Inst.ogg".into()] };
        for l in Lang::ALL {
            assert!(game.explain(l).contains("songs/ugh/Inst.ogg") && !Ready::default().explain(l).is_empty());
        }
        assert!(!Ready::default().can_play());
    }
}
