//! Um pacote de tradução para os diálogos de um mod (`translations/<idioma>/<mod>.json`), com todas as falas dele à espera da
//! tradução. O formato está em `mods/README.md`.
//!
//! `cargo run --example dialogue_pack -- mods/<mod> translations/pt-BR/<mod>.json`, na pasta do jogo. Se o pacote já existe, as
//! traduções dele ficam e só entram as falas que faltam. Uma fala com a tradução vazia aparece no original.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use moonlua_engine::dialogue_lang::spoken;
use serde_json::{json, Value};

/// Os JSON de diálogo de `dir`: os que ficam numa pasta `dialogue`.
fn files(dir: &Path, inside: bool, out: &mut Vec<PathBuf>) {
    let mut all: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
    all.sort();
    for p in all {
        let name = p.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
        if p.is_dir() {
            files(&p, inside || name == "dialogue" || name == "dialogues", out);
        } else if name.ends_with(".json") && (inside || name.contains("dialogue")) {
            out.push(p);
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let [root, to] = args.as_slice() else {
        eprintln!("uso: dialogue_pack <mods/pasta-do-mod> <translations/pt-BR/nome.json>");
        return ExitCode::from(2);
    };
    let folder = root.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let mut pack = match std::fs::read_to_string(to) {
        Err(_) => json!({"name": folder, "mods": [folder], "lines": {}, "files": {}}),
        Ok(old) => match serde_json::from_str::<Value>(&old) {
            Ok(v) if v.is_object() => v,
            _ => {
                eprintln!("{} não é um pacote: nada foi gravado", to.display());
                return ExitCode::FAILURE;
            }
        },
    };
    let mut found = Vec::new();
    files(root, false, &mut found);
    if !pack["lines"].is_object() {
        pack["lines"] = json!({});
    }
    let mut new = 0;
    if let Some(lines) = pack["lines"].as_object_mut() {
        for text in found.iter().filter_map(|p| std::fs::read_to_string(p).ok()).flat_map(|t| spoken(&t)) {
            if !lines.contains_key(&text) {
                lines.insert(text, Value::from(""));
                new += 1;
            }
        }
    }
    let saved = serde_json::to_string_pretty(&pack).map_err(|e| e.to_string()).and_then(|t| {
        to.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(to, t + "\n")).map_err(|e| e.to_string())
    });
    if let Err(e) = saved {
        eprintln!("{}: {e}", to.display());
        return ExitCode::FAILURE;
    }
    println!("{}: {} arquivo(s) de diálogo, {new} fala(s) por traduzir", to.display(), found.len());
    ExitCode::SUCCESS
}
