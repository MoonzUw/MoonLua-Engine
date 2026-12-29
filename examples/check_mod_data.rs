//! Confere os arquivos da engine para um mod (`encounters.json`, `notekinds.json`, `modifiers.json`): JSON, arte, sons e se os
//! scripts de onde os números saíram mudaram.
//!
//! O mod não precisa estar ligado no jogo: a arte e os sons são procurados nas pastas dele.
//!
//! `cargo run --example check_mod_data -- mods/<mod> [--update]`, na pasta do jogo. `--update` regrava os resumos, depois de
//! alguém conferir os números.

use moonlua_engine::drift;
use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let write = args.iter().any(|a| a == "--update");
    let Some(root) = args.iter().find(|a| !a.starts_with("--")).map(PathBuf::from).filter(|p| p.is_dir()) else {
        eprintln!("uso: check_mod_data <mods/pasta-do-mod> [--update]");
        return ExitCode::from(2);
    };
    let mut bad = 0;
    for c in drift::check_mod(&root, &|a| drift::mod_has(&root, a)) {
        println!("{} {}", if c.problems.is_empty() && c.changed.is_empty() { "ok   " } else { "AVISO" }, c.path.display());
        for p in &c.problems {
            println!("      {p}");
        }
        for (o, now) in &c.changed {
            println!("      {} {} mudou: {} -> {now}", o.file, o.function, o.hash);
        }
        bad += c.problems.len();
        if write && !c.changed.is_empty() {
            match drift::update(&c) {
                Ok(()) => println!("      resumos regravados"),
                Err(e) => {
                    println!("      não regravei: {e}");
                    bad += 1;
                }
            }
        } else {
            bad += c.changed.len();
        }
    }
    if bad == 0 { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}
