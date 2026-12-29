//! Cópias dos overlays de mods (`overlays/`), na raiz do jogo.
//!
//! ```sh
//! cargo run --release --example overlay_tool -- list
//! cargo run --release --example overlay_tool -- save <pasta em mods/>            # guarda o overlay agora
//! cargo run --release --example overlay_tool -- export <pasta em mods/> <destino>
//! cargo run --release --example overlay_tool -- import <origem> [pasta em mods/]
//! cargo run --release --example overlay_tool -- restore <pasta em mods/>         # só o que falta
//! ```

use moonlua_engine::mod_identity::Identity;
use moonlua_engine::{mods, overlay_store as store};
use std::path::Path;

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let game = Path::new(".");
    let who = |folder: &str| Identity::of_dir(&game.join(mods::MODS_DIR).join(folder));
    let overlay = |folder: &str| mods::overlay_of(&game.join(mods::MODS_DIR).join(folder)).ok_or_else(|| std::io::Error::other("pasta inválida"));
    let done = match args[..] {
        ["list"] => {
            for s in store::list(game) {
                let m = s.manifest;
                println!("{}  {} arquivo(s)  gb={}  {}", s.dir.display(), m.files.len(), m.gb_id.map_or("-".into(), |n| n.to_string()), m.name);
            }
            Ok(())
        }
        ["save", folder] => overlay(folder).and_then(|o| store::snapshot(game, &o, &who(folder))).map(|s| match s {
            Some(s) => println!("{} arquivo(s) em {}", s.manifest.files.len(), s.dir.display()),
            None => println!("`{folder}` não tem overlay"),
        }),
        ["export", folder, to] => store::export(game, &who(folder), Path::new(to)).map(|n| println!("{n} arquivo(s) em {to}")),
        ["import", from] => store::import(game, Path::new(from), None).map(|s| println!("{}", s.map_or("nada para guardar".into(), |s| s.dir.display().to_string()))),
        ["import", from, folder] => store::import(game, Path::new(from), Some(&who(folder))).map(|s| println!("{}", s.map_or("nada para guardar".into(), |s| s.dir.display().to_string()))),
        ["restore", folder] => match store::find(game, &who(folder)) {
            Some(s) => overlay(folder).and_then(|o| store::restore(&s, &o)).map(|n| println!("{n} arquivo(s) de volta")),
            None => Err(std::io::Error::other("nenhuma cópia deste mod")),
        },
        _ => Err(std::io::Error::other("use: list | save <mod> | export <mod> <destino> | import <origem> [mod] | restore <mod>")),
    };
    match done {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            std::process::ExitCode::FAILURE
        }
    }
}
