//! Sobras de downloads e transferências em `target/` e `mods/.staging/`. Sozinho, só lista.
//!
//! ```sh
//! cargo run --release --example clean_temp            # lista
//! cargo run --release --example clean_temp -- --apply # apaga o que listou
//! ```

use moonlua_engine::temp_clean;
use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let apply = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] => false,
        ["--apply"] => true,
        _ => {
            eprintln!("use: clean_temp [--apply]");
            return ExitCode::FAILURE;
        }
    };
    let found = temp_clean::find(Path::new("."));
    for l in &found {
        println!("{:>9.1} MB  {}", l.bytes as f64 / 1e6, l.path.display());
    }
    println!("{} item(ns), {:.1} MB", found.len(), found.iter().map(|l| l.bytes).sum::<u64>() as f64 / 1e6);
    if !apply {
        println!("Nada foi apagado. Para apagar: --apply");
        return ExitCode::SUCCESS;
    }
    let failed = temp_clean::remove(&found);
    for (p, e) in &failed {
        eprintln!("não apaguei {}: {e}", p.display());
    }
    if failed.is_empty() { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}
