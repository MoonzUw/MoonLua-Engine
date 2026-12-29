//! Um mirror do MediaFire, passo a passo, com o diagnóstico ligado. Sem `--save`, lê só a página e diz se achou o link direto.
//!
//! ```sh
//! cargo run --release --example net_diag -- <link do MediaFire> [--save <arquivo.zip>]
//! ```

use moonlua_engine::mod_download::{diag, mediafire, net::HttpClient, Cancel};
use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let (url, save) = match args[..] {
        [url] => (url, None),
        [url, "--save", to] => (url, Some(to)),
        _ => {
            eprintln!("use: net_diag <link do MediaFire> [--save <arquivo.zip>]");
            return ExitCode::FAILURE;
        }
    };
    if !mediafire::is_file_link(url) {
        eprintln!("não é o link de um arquivo do MediaFire");
        return ExitCode::FAILURE;
    }
    if let Some(to) = save.filter(|to| Path::new(to).exists()) {
        eprintln!("{to} já existe");
        return ExitCode::FAILURE;
    }
    diag::enable();
    let (http, cancel) = (HttpClient::default(), Cancel::default());
    let done = match save {
        None => mediafire::resolve(&http, url, &cancel).map(|_| println!("link direto encontrado")),
        Some(to) => {
            let mut last = 0;
            mediafire::download(&http, url, Path::new(to), 4 << 30, &cancel, &mut |p| {
                let pct = if p.total > 0 { p.done * 100 / p.total } else { 0 };
                if pct >= last + 10 {
                    last = pct;
                    println!("{pct}%");
                }
            })
            .map(|()| println!("gravado em {to}"))
        }
    };
    println!("log: {}", diag::log_path().display());
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
