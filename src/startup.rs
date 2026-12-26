//! Decisão de abertura do `moonlua-engine`: qual backend de vídeo e em que tela.
//!
//! Com `--features wgpu-backend` o jogo completo abre em **winit + wgpu**. Sem a feature, em **macroquad** (OpenGL, janela X11 no
//! Linux). Precedência, da mais forte para a mais fraca:
//!
//! 1. `MOONLUA_BACKEND=macroquad`: sempre macroquad (um pedido de Select é ignorado, com aviso). É também o que o host wgpu
//!    define no processo filho que roda a música;
//! 2. uma pasta de música na linha de comando (`moonlua-engine <pasta> [dificuldade]`): direto no gameplay; `--select` junto dela
//!    é ignorado;
//! 3. `--select` ou `MOONLUA_SELECT=1`: direto no Character Select / Freeplay (precisa de `wgpu-backend`; sem ele abre o jogo
//!    completo e avisa);
//! 4. o resto: jogo completo, começando no Title.
//!
//! Se o wgpu não abrir (sem adaptador, por exemplo), o `main` segue no macroquad sozinho.
//!
//! A lógica é pura ([`decide`]) para ser testada sem janela, sem GPU e sem a feature.

use std::ffi::{OsStr, OsString};
use std::path::Path;

/// Argumento que pede o Select em wgpu.
pub const SELECT_FLAG: &str = "--select";
/// Variável que pede o Select em wgpu (`1`); `0` ou vazia = não pede.
pub const SELECT_ENV: &str = "MOONLUA_SELECT";
/// Variável que escolhe o backend: `macroquad` ou `wgpu`.
pub const BACKEND_ENV: &str = "MOONLUA_BACKEND";

/// Quem abre a janela e desenha.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    Macroquad,
    Wgpu,
}

/// O que abrir.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    /// Jogo completo, ou direto no gameplay se houver uma pasta de música.
    Game,
    /// Character Select / Freeplay (só no wgpu; pedido explícito).
    Select,
}

/// Resultado de [`decide`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Decision {
    pub backend: Backend,
    pub start: Start,
    /// Motivo de um pedido ignorado (para o log); `None` se não houve pedido ou ele foi atendido.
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

/// Decide a abertura. `args` são os argumentos **sem** o nome do programa; `backend` e `select_env` são os valores de
/// `MOONLUA_BACKEND` e `MOONLUA_SELECT` (`None` = não definida); `has_wgpu` = build com `wgpu-backend`.
pub fn decide(args: &[OsString], backend: Option<&str>, select_env: Option<&str>, has_wgpu: bool) -> Decision {
    let asks = |name: &str| backend.is_some_and(|b| b.trim().eq_ignore_ascii_case(name));
    let select = args.iter().any(|a| is_select_flag(a)) || truthy(select_env);
    let song = args.iter().any(|a| !is_select_flag(a));
    let used = if has_wgpu && !asks("macroquad") { Backend::Wgpu } else { Backend::Macroquad };
    let ignored = match (select, used) {
        (true, Backend::Macroquad) if has_wgpu => Some("MOONLUA_BACKEND=macroquad"),
        (true, _) if song => Some("pasta de música informada"),
        (true, Backend::Macroquad) => Some("build sem wgpu-backend"),
        (false, Backend::Macroquad) if asks("wgpu") => Some("build sem wgpu-backend"),
        _ => None,
    };
    let start = if select && ignored.is_none() { Start::Select } else { Start::Game };
    Decision { backend: used, start, ignored }
}

/// [`decide`] com o ambiente e a linha de comando reais do processo.
pub fn decide_from_env() -> Decision {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let backend = std::env::var(BACKEND_ENV).ok();
    let select = std::env::var(SELECT_ENV).ok();
    decide(&args, backend.as_deref(), select.as_deref(), cfg!(feature = "wgpu-backend"))
}

/// Argumentos do jogo deste processo: sem `--select` e com os caminhos absolutos (a pasta de trabalho pode mudar depois, em
/// [`crate::assets::init_base_dir`]).
pub fn song_args() -> Vec<String> {
    let absolute = |a: String| match Path::new(&a).exists().then(|| std::path::absolute(&a).ok()).flatten() {
        Some(abs) => abs.to_string_lossy().into_owned(),
        None => a,
    };
    game_args(std::env::args().skip(1)).into_iter().map(absolute).collect()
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

    const GAME: Decision = Decision { backend: Backend::Wgpu, start: Start::Game, ignored: None };
    const OLD: Decision = Decision { backend: Backend::Macroquad, start: Start::Game, ignored: None };

    #[test]
    fn the_wgpu_build_opens_the_full_game_in_wgpu() {
        assert_eq!(decide(&a(&[]), None, None, true), GAME);
        assert_eq!(decide(&a(&[]), None, None, false), OLD);
        // Variáveis vazias, "0" ou de outro uso não mudam nada.
        for v in ["", " ", "0", " 0 "] {
            assert_eq!(decide(&a(&[]), Some(v), Some(v), true), GAME, "{v:?}");
        }
        for b in ["wgpu", "vulkan"] {
            assert_eq!(decide(&a(&[]), Some(b), None, true), GAME);
        }
        assert_eq!(decide(&a(&[]), Some("wgpu"), None, false).ignored, Some("build sem wgpu-backend"));
    }

    #[test]
    fn select_only_when_asked_explicitly() {
        let select = Decision { start: Start::Select, ..GAME };
        assert_eq!(decide(&a(&["--select"]), None, None, true), select);
        assert_eq!(decide(&a(&[]), None, Some("1"), true), select);
        assert_eq!(decide(&a(&["--select"]), Some("vulkan"), Some("true"), true), select);
        assert_eq!(decide(&a(&["--select"]), None, None, false), Decision { ignored: Some("build sem wgpu-backend"), ..OLD });
        // Parecido com a flag, mas não é.
        assert_eq!(decide(&a(&["--selected"]), None, None, true).start, Start::Game);
    }

    #[test]
    fn macroquad_backend_always_wins() {
        for b in ["macroquad", " MacroQuad ", "MACROQUAD"] {
            assert_eq!(decide(&a(&[]), Some(b), None, true), OLD, "{b:?}");
            let refused = Decision { ignored: Some("MOONLUA_BACKEND=macroquad"), ..OLD };
            assert_eq!(decide(&a(&["--select"]), Some(b), None, true), refused, "{b:?}");
            // O filho do host wgpu recebe pasta + dificuldade; mesmo que MOONLUA_SELECT vaze, o backend vence.
            assert_eq!(decide(&a(&["/songs/bopeebo", "hard"]), Some(b), Some("1"), true), refused, "{b:?}");
        }
    }

    #[test]
    fn a_song_folder_goes_straight_to_gameplay() {
        assert_eq!(decide(&a(&["/songs/bopeebo", "hard"]), None, None, true), GAME);
        assert_eq!(decide(&a(&["/songs/bopeebo", "hard"]), None, None, false), OLD);
        // Com Select pedido, a música manda e o motivo vai para o log.
        let refused = Decision { ignored: Some("pasta de música informada"), ..GAME };
        assert_eq!(decide(&a(&["--select", "/songs/bopeebo"]), None, None, true), refused);
        assert_eq!(decide(&a(&["/songs/bopeebo"]), None, Some("1"), true), refused);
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
