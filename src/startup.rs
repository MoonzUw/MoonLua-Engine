//! Decisão de abertura do `moonlua-engine`: jogo completo (padrão) ou Select em wgpu (só sob pedido).
//!
//! **Padrão**: sem argumentos o executável abre o **jogo completo** em macroquad (Title, menu principal,
//! Story, Freeplay, Opções, gameplay e resultados), com ou sem `--features wgpu-backend`.
//!
//! O Character Select / Freeplay em winit + wgpu só abre quando é pedido de forma explícita:
//!
//! * argumento `--select` (sozinho, sem pasta de música);
//! * variável `MOONLUA_SELECT=1` (qualquer valor não vazio diferente de `0`);
//! * botão dedicado do launcher (que usa um dos dois acima).
//!
//! Precedência (da mais forte para a mais fraca):
//!
//! 1. `MOONLUA_BACKEND=macroquad` sempre vence: jogo completo, o pedido de Select é ignorado (com aviso).
//!    É também o que o host wgpu define no processo filho que roda a música;
//! 2. uma pasta de música na linha de comando (`moonlua-engine <pasta> [dificuldade]`): vai direto ao
//!    gameplay, como sempre; `--select` junto dela é ignorado;
//! 3. `--select` ou `MOONLUA_SELECT=1`: Select em wgpu (precisa do build com `wgpu-backend`; sem ele o
//!    jogo completo abre e avisa);
//! 4. o resto: jogo completo.
//!
//! A lógica é pura ([`decide`]) para ser testada sem janela, sem GPU e sem a feature `wgpu-backend`.

use std::ffi::{OsStr, OsString};

/// Argumento que pede o Select em wgpu.
pub const SELECT_FLAG: &str = "--select";
/// Variável que pede o Select em wgpu (`1`); `0` ou vazia = não pede.
pub const SELECT_ENV: &str = "MOONLUA_SELECT";
/// Variável que escolhe o backend; `macroquad` força o jogo completo.
pub const BACKEND_ENV: &str = "MOONLUA_BACKEND";

/// O que abrir.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    /// Jogo completo em macroquad (padrão).
    Game,
    /// Character Select / Freeplay em winit + wgpu (pedido explícito).
    Select,
}

/// Resultado de [`decide`]: o que abrir e, se um pedido de Select foi ignorado, por quê.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Decision {
    pub start: Start,
    /// Motivo de um pedido de Select ignorado (para o log); `None` se não houve pedido ou ele foi atendido.
    pub ignored: Option<&'static str>,
}

/// `true` para um valor de variável "ligado": não vazio e diferente de `0`.
fn truthy(v: Option<&str>) -> bool {
    v.is_some_and(|v| {
        let v = v.trim();
        !v.is_empty() && v != "0"
    })
}

/// `true` se `arg` é exatamente `--select`.
pub fn is_select_flag(arg: &OsStr) -> bool {
    arg == OsStr::new(SELECT_FLAG)
}

/// Decide a abertura. `args` são os argumentos **sem** o nome do programa; `backend` e `select_env` são os
/// valores de `MOONLUA_BACKEND` e `MOONLUA_SELECT` (`None` = não definida).
pub fn decide(args: &[OsString], backend: Option<&str>, select_env: Option<&str>) -> Decision {
    let flag = args.iter().any(|a| is_select_flag(a));
    let requested = flag || truthy(select_env);
    if !requested {
        return Decision { start: Start::Game, ignored: None };
    }
    if backend.is_some_and(|b| b.trim().eq_ignore_ascii_case("macroquad")) {
        return Decision { start: Start::Game, ignored: Some("MOONLUA_BACKEND=macroquad") };
    }
    if args.iter().any(|a| !is_select_flag(a)) {
        return Decision { start: Start::Game, ignored: Some("pasta de música informada") };
    }
    Decision { start: Start::Select, ignored: None }
}

/// [`decide`] com o ambiente e a linha de comando reais do processo.
pub fn decide_from_env() -> Decision {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let backend = std::env::var(BACKEND_ENV).ok();
    let select = std::env::var(SELECT_ENV).ok();
    decide(&args, backend.as_deref(), select.as_deref())
}

/// Atalho: o que abrir neste processo.
pub fn start_mode() -> Start {
    decide_from_env().start
}

/// Argumentos do jogo: a linha de comando sem `--select` (que nunca é uma pasta de música).
pub fn game_args<I: IntoIterator<Item = String>>(args: I) -> Vec<String> {
    args.into_iter().filter(|a| !is_select_flag(OsStr::new(a))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(v: &[&str]) -> Vec<OsString> {
        v.iter().map(OsString::from).collect()
    }

    #[test]
    fn no_arguments_opens_the_full_game() {
        let d = decide(&a(&[]), None, None);
        assert_eq!(d, Decision { start: Start::Game, ignored: None });
        // Variáveis vazias ou "0" não pedem o Select.
        for v in ["", " ", "0", " 0 "] {
            assert_eq!(decide(&a(&[]), None, Some(v)).start, Start::Game, "{v:?}");
        }
    }

    #[test]
    fn select_only_when_asked_explicitly() {
        assert_eq!(decide(&a(&["--select"]), None, None), Decision { start: Start::Select, ignored: None });
        assert_eq!(decide(&a(&[]), None, Some("1")).start, Start::Select);
        assert_eq!(decide(&a(&[]), None, Some("true")).start, Start::Select);
        assert_eq!(decide(&a(&["--select"]), None, Some("1")).start, Start::Select);
        // Outros backends não mudam nada.
        assert_eq!(decide(&a(&[]), Some("vulkan"), None).start, Start::Game);
        assert_eq!(decide(&a(&["--select"]), Some("vulkan"), None).start, Start::Select);
        // Parecido com a flag, mas não é.
        assert_eq!(decide(&a(&["--selected"]), None, None).start, Start::Game);
        assert_eq!(decide(&a(&["select"]), None, None).start, Start::Game);
    }

    #[test]
    fn macroquad_backend_always_wins() {
        for b in ["macroquad", " MacroQuad ", "MACROQUAD"] {
            assert_eq!(decide(&a(&[]), Some(b), None), Decision { start: Start::Game, ignored: None });
            let d = decide(&a(&["--select"]), Some(b), None);
            assert_eq!((d.start, d.ignored), (Start::Game, Some("MOONLUA_BACKEND=macroquad")), "{b:?}");
            assert_eq!(decide(&a(&[]), Some(b), Some("1")).start, Start::Game, "{b:?}");
        }
    }

    #[test]
    fn a_song_folder_goes_straight_to_gameplay() {
        let d = decide(&a(&["/songs/bopeebo", "hard"]), None, None);
        assert_eq!(d, Decision { start: Start::Game, ignored: None });
        // Com Select pedido, a música manda e o motivo vai para o log.
        let d = decide(&a(&["--select", "/songs/bopeebo"]), None, None);
        assert_eq!((d.start, d.ignored), (Start::Game, Some("pasta de música informada")));
        let d = decide(&a(&["/songs/bopeebo"]), None, Some("1"));
        assert_eq!((d.start, d.ignored), (Start::Game, Some("pasta de música informada")));
    }

    #[test]
    fn the_wgpu_host_child_never_reopens_the_select() {
        // O host roda `<exe> <pasta> <dificuldade>` com MOONLUA_BACKEND=macroquad (e, mesmo que MOONLUA_SELECT
        // vaze para o filho, o backend vence).
        let d = decide(&a(&["/songs/bopeebo", "hard"]), Some("macroquad"), Some("1"));
        assert_eq!(d.start, Start::Game);
    }

    #[test]
    fn game_args_drop_the_select_flag_only() {
        let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(game_args(v(&["--select"])).is_empty());
        assert_eq!(game_args(v(&["--select", "/p", "hard"])), ["/p", "hard"]);
        assert_eq!(game_args(v(&["/p", "--select"])), ["/p"]);
        assert_eq!(game_args(v(&["/p", "hard"])), ["/p", "hard"]);
        assert_eq!(game_args(v(&["--selected"])), ["--selected"]);
    }
}
