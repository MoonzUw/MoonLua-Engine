//! Servidor de lobby do modo Online: tudo em memória, só com `std` + `serde_json`.
//!
//! ```fish
//! cargo run --example online_server            # http://127.0.0.1:8787
//! cargo build --release --locked --example online_server   # target/release/examples/online_server
//! ```
//!
//! Para testar neste computador, no `settings.json` do jogo: `"online": { "server": "http://127.0.0.1:8787" }`, ou
//! `"local_fallback": true` para usá-lo só quando o servidor oficial não responder.
//!
//! Em produção fica atrás de um proxy com TLS (o jogo só aceita `https://` fora deste computador). Variáveis, todas
//! opcionais:
//!
//! | Variável | Padrão | |
//! |---|---|---|
//! | `ONLINE_BIND` | `127.0.0.1:8787` | onde escutar |
//! | `ONLINE_SESSION_TTL` | `90` | segundos sem pedidos até a sessão acabar (mínimo 45) |
//! | `ONLINE_ROOM_TTL` | `1800` | segundos sem atividade até a sala fechar (mínimo 60) |
//! | `ONLINE_TRUSTED_PROXIES` | vazio | IPs de proxy cujo `X-Forwarded-For` vale; com o Caddy ao lado, `127.0.0.1,::1` |
//! | `ONLINE_RATE_IP` | `20` | pedidos por segundo de cada IP (0 = sem limite) |
//! | `ONLINE_RATE_SESSION` | `5` | pedidos por segundo de cada sessão (0 = sem limite) |
//! | `ONLINE_MAX_SESSIONS` | `5000` | sessões ao mesmo tempo |
//! | `ONLINE_SESSIONS_PER_IP` | `20` | sessões ao mesmo tempo de cada IP (0 = sem limite) |
//!
//! `GET /health` responde `{"status":"ok","protocol":1}`. `SIGTERM` e `SIGINT` encerram depois dos pedidos em andamento; um
//! segundo sinal encerra na hora.
//!
//! **O que ele não faz:** provar que a conta do Newgrounds é de quem diz (o jogo não envia a sessão), julgar se um placar
//! dentro dos limites é honesto, e guardar algo em disco (reiniciar apaga salas e amizades).

#[path = "online_server/config.rs"]
pub mod config;
#[path = "online_server/http.rs"]
pub mod http;
#[path = "online_server/lobby.rs"]
pub mod lobby;

use std::net::TcpListener;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};

static STOP: AtomicBool = AtomicBool::new(false);

/// Sem a crate `libc`: `signal` já está na biblioteca C com que a `std` é ligada.
#[cfg(unix)]
mod signals {
    use super::{Ordering, STOP};

    const SIGINT: i32 = 2;
    const SIGTERM: i32 = 15;
    const DEFAULT: usize = 0;

    unsafe extern "C" {
        fn signal(number: i32, handler: usize) -> usize;
    }

    extern "C" fn on_signal(number: i32) {
        STOP.store(true, Ordering::SeqCst);
        // SAFETY: `signal` pode ser chamada dentro de um tratador (POSIX). O próximo sinal encerra na hora.
        unsafe { signal(number, DEFAULT) };
    }

    pub fn watch() {
        let handler = on_signal as *const () as usize;
        for number in [SIGINT, SIGTERM] {
            // SAFETY: `on_signal` tem a assinatura que `signal` espera e só faz operações permitidas num tratador.
            unsafe { signal(number, handler) };
        }
    }
}

#[cfg(not(unix))]
mod signals {
    pub fn watch() {}
}

fn run() -> Result<(), String> {
    let mut cfg = config::Config::read(|name| std::env::var(name).ok())?;
    if let Some(port) = std::env::args().nth(1) {
        cfg.bind.set_port(port.parse().map_err(|_| format!("porta invalida: {port}"))?);
    }
    signals::watch();
    let listener = TcpListener::bind(cfg.bind).map_err(|e| format!("{}: {e}", cfg.bind))?;
    println!("[lobby] escutando em http://{} (protocolo {})", cfg.bind, moonlua_engine::online::protocol::VERSION);
    if cfg.trusted.is_empty() {
        println!("[lobby] X-Forwarded-For ignorado. Atras de um proxy, defina ONLINE_TRUSTED_PROXIES: sem isso todos contam como um IP so.");
    }
    if !cfg.bind.ip().is_loopback() {
        println!("[lobby] aviso: aceitando conexoes de fora deste computador, e aqui nao ha TLS.");
    }
    http::serve(listener, cfg, &|| STOP.load(Ordering::SeqCst)).map_err(|e| e.to_string())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("[lobby] {e}");
            ExitCode::FAILURE
        }
    }
}
