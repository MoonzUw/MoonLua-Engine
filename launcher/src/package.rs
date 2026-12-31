//! Pacote de release para Windows pela linha de comando (sem abrir janela):
//!
//! `moonlua-launcher --package-windows [--project DIR] [--out DIR] [--mod NOME]... [--full-pack] [--no-assets]
//! [--fetch-assets [--repair]] [--check]`
//!
//! Reaproveita o [`installer`](crate::installer) (toolchain, build cruzado, assets, scripts, hash dos protegidos) com
//! [`Request::package`] e acrescenta o launcher, o `launcher.toml`, os mods pedidos, a conferência e o `SHA256SUMS.txt`.
//! Tudo é montado em `<out>.partial/`, que só substitui o release anterior depois de conferido. Nada aqui usa a rede,
//! além do que o cargo precisar baixar e, com `--fetch-assets`, do `funkin.assets` oficial.

use crate::funkin_assets::Fetch;
use crate::i18n::Lang;
use crate::installer::{self, LAUNCHER_BIN, Lv, Msg, Outcome, Request, Sink, Target};
use crate::{load_config, other_target_config, save_config};
use std::ffi::OsString;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

pub const FLAG: &str = "--package-windows";
pub const TRIPLE: &str = "x86_64-pc-windows-gnu";
/// Também marca a pasta como criada por este comando: sem ele, uma pasta com arquivos nunca é apagada.
const SUMS: &str = "SHA256SUMS.txt";
const DEFAULT_NAME: &str = "MoonLua-Engine-windows-x86_64";

/// DLLs do MinGW que não existem num Windows limpo (o `.exe` não pode depender delas).
const MINGW_DLLS: [&str; 4] = ["libgcc_s", "libstdc++", "libwinpthread", "libssp"];

#[derive(Debug, PartialEq, Eq)]
pub struct Opts {
    project: PathBuf,
    out: Option<PathBuf>,
    mods: Vec<String>,
    full_pack: bool,
    assets: bool,
    fetch: Fetch,
    check: bool,
}

/// Argumentos depois de [`FLAG`].
fn parse(args: impl Iterator<Item = OsString>, l: Lang) -> Result<Opts, String> {
    let mut o = Opts { project: PathBuf::from("."), out: None, mods: Vec::new(), full_pack: false, assets: true, fetch: Fetch::Off, check: false };
    let mut repair = false;
    let mut args = args;
    while let Some(a) = args.next() {
        let name = a.to_string_lossy().into_owned();
        let mut value = || args.next().filter(|v| !v.is_empty()).ok_or_else(|| tr!(l, "{name} needs a value", "{name} precisa de um valor", "{name} necesita un valor"));
        match name.as_str() {
            "--project" => o.project = value()?.into(),
            "--out" => o.out = Some(value()?.into()),
            "--mod" => o.mods.push(value()?.to_string_lossy().into_owned()),
            "--full-pack" => o.full_pack = true,
            "--no-assets" => o.assets = false,
            "--fetch-assets" => o.fetch = Fetch::Missing,
            "--repair" => repair = true,
            "--check" => o.check = true,
            _ => return Err(tr!(l, "unknown option: {name}", "opção desconhecida: {name}", "opción desconocida: {name}")),
        }
    }
    if o.full_pack && !o.assets {
        return Err(ts!(l, "--full-pack and --no-assets cannot be used together", "--full-pack e --no-assets não podem ser usados juntos", "--full-pack y --no-assets no se pueden usar juntos").to_owned());
    }
    if o.fetch != Fetch::Off && !o.assets {
        return Err(ts!(l, "--fetch-assets and --no-assets cannot be used together", "--fetch-assets e --no-assets não podem ser usados juntos", "--fetch-assets y --no-assets no se pueden usar juntos").to_owned());
    }
    if repair {
        if o.fetch == Fetch::Off {
            return Err(ts!(l, "--repair needs --fetch-assets", "--repair precisa de --fetch-assets", "--repair necesita --fetch-assets").to_owned());
        }
        o.fetch = Fetch::Repair;
    }
    Ok(o)
}

/// Um mod é o nome de uma pasta de `mods/`, nunca um caminho.
fn mod_dir(project: &Path, name: &str, l: Lang) -> Result<PathBuf, String> {
    let mut parts = Path::new(name).components();
    let plain = matches!((parts.next(), parts.next()), (Some(Component::Normal(_)), None));
    let dir = project.join("mods").join(name);
    if plain && !installer::is_junk(name) && dir.is_dir() {
        Ok(dir)
    } else {
        Err(tr!(l, "mod not found in mods/: {name}", "mod não encontrado em mods/: {name}", "mod no encontrado en mods/: {name}"))
    }
}

/// Caminho absoluto sem `.`; `..` é recusado porque o destino é apagado e recriado.
fn absolute(p: &Path, l: Lang) -> Result<PathBuf, String> {
    if p.components().any(|c| c == Component::ParentDir) {
        return Err(tr!(l, "use a path without `..`: {}", "use um caminho sem `..`: {}", "usa una ruta sin `..`: {}", p.display()));
    }
    std::path::absolute(p).map(|p| p.components().collect()).map_err(|e| format!("{}: {e}", p.display()))
}

/// O destino pode ser criado ou trocado: fora do projeto ou dentro de `dist/`, e vazio, ausente ou um release anterior.
fn check_dest(project: &Path, out: &Path, l: Lang) -> Result<(), String> {
    let dist = project.join("dist");
    if project.starts_with(out) || (out.starts_with(project) && (!out.starts_with(&dist) || out == dist)) {
        return Err(tr!(l, "inside the project, the release must be a subfolder of dist/: {}", "dentro do projeto, o release precisa ser uma subpasta de dist/: {}", "dentro del proyecto, el release debe ser una subcarpeta de dist/: {}", out.display()));
    }
    let Ok(meta) = fs::symlink_metadata(out) else { return Ok(()) };
    let empty = meta.is_dir() && fs::read_dir(out).is_ok_and(|mut d| d.next().is_none());
    if empty || (meta.is_dir() && out.join(SUMS).is_file()) {
        Ok(())
    } else {
        Err(tr!(l, "{} already exists and was not created by this command: choose another --out", "{} já existe e não foi criada por este comando: escolha outro --out", "{} ya existe y no fue creada por este comando: elige otro --out", out.display()))
    }
}

fn remove_dir(p: &Path) -> Result<(), String> {
    if p.exists() { fs::remove_dir_all(p).map_err(|e| format!("{}: {e}", p.display())) } else { Ok(()) }
}

/// Arquivos do pacote em ordem, relativos a `root`. Erro se houver um link ou algo que não deve ser distribuído.
fn audit(root: &Path, dir: &Path, out: &mut Vec<String>, l: Lang) -> Result<(), String> {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        let rel = p.strip_prefix(root).unwrap_or(&p).display().to_string();
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let link = fs::symlink_metadata(&p).is_ok_and(|m| m.file_type().is_symlink());
        if link || installer::is_junk(&name) {
            return Err(tr!(l, "should not be in the release: {rel}", "não deveria estar no release: {rel}", "no debería estar en el release: {rel}"));
        }
        if p.is_dir() {
            audit(root, &p, out, l)?;
        } else if rel != SUMS {
            out.push(rel);
        }
    }
    Ok(())
}

/// PE de 64 bits, sem DLLs do MinGW e sem a pasta pessoal de quem compilou.
fn check_exe(exe: &Path, l: Lang) -> Result<(), String> {
    let name = exe.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let bytes = fs::read(exe).map_err(|e| format!("{}: {e}", exe.display()))?;
    let pe = bytes.get(0x3c..0x40).and_then(|b| <[u8; 4]>::try_from(b).ok()).map(|b| u32::from_le_bytes(b) as usize);
    if !bytes.starts_with(b"MZ") || pe.and_then(|at| bytes.get(at..at.checked_add(6)?)) != Some(b"PE\0\0\x64\x86".as_slice()) {
        return Err(tr!(l, "{name} is not a 64-bit Windows executable", "{name} não é um executável de Windows de 64 bits", "{name} no es un ejecutable de Windows de 64 bits"));
    }
    let has = |needle: &[u8]| !needle.is_empty() && bytes.windows(needle.len()).any(|w| w == needle);
    if let Some(dll) = MINGW_DLLS.iter().find(|d| imports(exe).is_some_and(|t| t.contains(*d))) {
        return Err(tr!(l, "{name} depends on {dll}*.dll, which Windows does not have", "{name} depende de {dll}*.dll, que o Windows não tem", "{name} depende de {dll}*.dll, que Windows no tiene"));
    }
    if installer::home_dir().is_some_and(|h| has(format!("{}/", h.display()).as_bytes())) {
        return Err(tr!(l, "{name} contains the path of your home folder", "{name} contém o caminho da sua pasta pessoal", "{name} contiene la ruta de tu carpeta personal"));
    }
    Ok(())
}

/// Linhas `DLL Name:` do `objdump` do MinGW, que vem com o linker.
fn imports(exe: &Path) -> Option<String> {
    let out = Command::new("x86_64-w64-mingw32-objdump").arg("-p").arg(exe).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    out.status.success().then(|| text.lines().filter(|t| t.contains("DLL Name:")).collect())
}

fn write_sums(root: &Path, files: &[String]) -> Result<(), String> {
    let mut sums = Vec::new();
    for part in files.chunks(500) {
        let out = Command::new("sha256sum").arg("--").args(part).current_dir(root).stdin(Stdio::null()).output().map_err(|e| format!("sha256sum: {e}"))?;
        if !out.status.success() {
            return Err(format!("sha256sum: {}", String::from_utf8_lossy(&out.stderr).trim()));
        }
        sums.extend_from_slice(&out.stdout);
    }
    fs::write(root.join(SUMS), sums).map_err(|e| format!("{SUMS}: {e}"))
}

/// O que falta depois do instalador: launcher, mods, `launcher.toml`, conferência e hashes.
fn finish(project: &Path, dir: &Path, mods: &[PathBuf], o: &Outcome, sink: &Sink, l: Lang) -> Result<usize, String> {
    let manifest = project.join("launcher").join("Cargo.toml").display().to_string();
    installer::build_for_package(project, l, sink, &["--manifest-path", &manifest, "--bin", LAUNCHER_BIN])?;
    let exe = format!("{LAUNCHER_BIN}.exe");
    let built = project.join("target").join(TRIPLE).join("release").join(&exe);
    fs::copy(&built, dir.join(&exe)).map_err(|e| format!("{}: {e}", built.display()))?;

    let mods_out = dir.join("mods");
    fs::create_dir_all(&mods_out).map_err(|e| format!("{}: {e}", mods_out.display()))?;
    let guide = project.join("mods").join("README.md");
    if guide.is_file() {
        fs::copy(&guide, mods_out.join("README.md")).map_err(|e| format!("{}: {e}", guide.display()))?;
    }
    for (src, dst) in installer::new_overlays(&project.join("packaging").join(installer::OVERLAYS), &dir.join(installer::OVERLAYS)) {
        installer::copy_for_package(project, &src, &dst, l, sink)?;
    }
    let packs = project.join(installer::TRANSLATIONS);
    if packs.is_dir() {
        installer::copy_for_package(project, &packs, &dir.join(installer::TRANSLATIONS), l, sink)?;
    }
    for m in mods {
        let Some(name) = m.file_name() else { continue };
        installer::copy_for_package(project, m, &mods_out.join(name), l, sink)?;
    }
    // Config nova, com caminhos relativos: a de quem compilou (histórico, pastas) nunca vai junto.
    save_config(&dir.join("launcher.toml"), &other_target_config(o))?;

    let mut files = Vec::new();
    audit(dir, dir, &mut files, l)?;
    for e in [format!("{}.exe", installer::GAME_BIN), exe] {
        check_exe(&dir.join(e), l)?;
    }
    write_sums(dir, &files)?;
    Ok(files.len())
}

fn package(opts: Opts, l: Lang, sink: &Sink) -> Result<String, String> {
    if Target::host() != Target::Linux {
        return Err(ts!(l, "run this command on Linux", "rode este comando no Linux", "ejecuta este comando en Linux").to_owned());
    }
    let project = fs::canonicalize(&opts.project).map_err(|e| format!("{}: {e}", opts.project.display()))?;
    let out = match &opts.out {
        Some(p) => absolute(p, l)?,
        None => project.join("dist").join(DEFAULT_NAME),
    };
    let partial = PathBuf::from(format!("{}.partial", out.display()));
    check_dest(&project, &out, l)?;
    check_dest(&project, &partial, l)?;
    let mods = opts.mods.iter().map(|m| mod_dir(&project, m, l)).collect::<Result<Vec<_>, _>>()?;
    if opts.assets && opts.fetch == Fetch::Off && !project.join("assets").is_dir() {
        return Err(ts!(l, "assets/ not found in the project (or use --no-assets)", "assets/ não encontrada no projeto (ou use --no-assets)", "assets/ no encontrada en el proyecto (o usa --no-assets)").to_owned());
    }
    if !opts.check {
        remove_dir(&partial)?;
        fs::create_dir_all(&partial).and_then(|()| fs::write(partial.join(SUMS), b"")).map_err(|e| format!("{}: {e}", partial.display()))?;
    }
    let req = Request {
        lang: l,
        target: Target::Windows,
        host: Target::Linux,
        project: project.clone(),
        install_dir: partial.clone(),
        pack_src: None,
        pack_name: "funkin.assets".to_owned(),
        full_pack: opts.full_pack,
        project_assets: opts.assets,
        build_wgpu: true,
        shortcut: false,
        allow_in_project: true,
        check_only: opts.check,
        font_env: String::new(),
        package: true,
        fetch: opts.fetch,
        assets_only: false,
        reuse_assets: Some(out.join("assets")),
        prebuilt: false,
    };
    let o = installer::run(req, Arc::clone(sink), Arc::new(AtomicBool::new(false)));
    if !o.ok || opts.check {
        return if o.ok { Ok(o.summary) } else { Err(o.summary) };
    }
    let n = finish(&project, &partial, &mods, &o, sink, l)?;
    remove_dir(&out)?;
    fs::rename(&partial, &out).map_err(|e| format!("{}: {e}", out.display()))?;
    Ok(tr!(l, "Release ready ({n} files): {}", "Release pronto ({n} arquivos): {}", "Release listo ({n} archivos): {}", out.display()))
}

/// Ponto de entrada do comando. Devolve o código de saída do processo.
pub fn main(args: impl Iterator<Item = OsString>) -> i32 {
    // Só o idioma vem do launcher.toml da pasta atual.
    let l = load_config(Path::new("launcher.toml")).0.language;
    let sink: Sink = Arc::new(|m| {
        if let Msg::Log(lv, t) = m {
            if matches!(lv, Lv::Warn | Lv::Err) { eprintln!("{t}") } else { println!("{t}") }
        }
    });
    match parse(args, l).and_then(|o| package(o, l, &sink)) {
        Ok(msg) => {
            println!("{msg}");
            0
        }
        Err(e) => {
            eprintln!("{}: {e}", ts!(l, "error", "erro", "error"));
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const L: Lang = Lang::Pt;

    fn tmp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("moonlua_pkg_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).expect("mkdir");
        p
    }

    fn args(a: &[&str]) -> Result<Opts, String> {
        parse(a.iter().map(OsString::from), L)
    }

    #[test]
    fn parses_options() {
        let o = args(&["--out", "/x/y", "--mod", "a", "--mod", "b"]).expect("ok");
        assert_eq!((o.out, o.mods, o.assets), (Some(PathBuf::from("/x/y")), vec!["a".to_owned(), "b".to_owned()], true));
        assert_eq!(args(&["--repair", "--fetch-assets"]).map(|o| o.fetch), Ok(Fetch::Repair));
        for bad in [&["--out"][..], &["--nada"], &["--full-pack", "--no-assets"], &["--fetch-assets", "--no-assets"], &["--repair"]] {
            assert!(args(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn mods_are_plain_folder_names() {
        let p = tmp("mods");
        fs::create_dir_all(p.join("mods/bom")).expect("mkdir");
        fs::create_dir_all(p.join("mods/.staging")).expect("mkdir");
        fs::create_dir_all(p.join("src")).expect("mkdir");
        assert!(mod_dir(&p, "bom", L).is_ok());
        for bad in ["../src", "..", ".", "", ".staging", "falta", "/etc"] {
            assert!(mod_dir(&p, bad, L).is_err(), "{bad:?}");
        }
        let _ = fs::remove_dir_all(&p);
    }

    #[test]
    fn never_replaces_a_folder_it_did_not_create() {
        let p = tmp("dest");
        let proj = p.join("proj");
        for ok in [proj.join("dist/win"), p.join("fora")] {
            assert!(check_dest(&proj, &ok, L).is_ok(), "{ok:?}");
        }
        for bad in [p.clone(), proj.clone(), proj.join("dist"), proj.join("src"), proj.join("assets/x")] {
            assert!(check_dest(&proj, &bad, L).is_err(), "{bad:?}");
        }
        let out = p.join("fora");
        fs::create_dir_all(&out).expect("mkdir");
        assert!(check_dest(&proj, &out, L).is_ok(), "vazia");
        fs::write(out.join("foto.png"), b"x").expect("w");
        assert!(check_dest(&proj, &out, L).is_err(), "pasta de outra pessoa");
        fs::write(out.join(SUMS), b"").expect("w");
        assert!(check_dest(&proj, &out, L).is_ok(), "release anterior");
        assert!(absolute(Path::new("/a/../b"), L).is_err());
        let _ = fs::remove_dir_all(&p);
    }

    #[test]
    fn audit_refuses_leftovers() {
        let p = tmp("audit");
        fs::create_dir_all(p.join("assets")).expect("mkdir");
        fs::write(p.join("assets/a.png"), b"x").expect("w");
        fs::write(p.join(SUMS), b"").expect("w");
        let mut files = Vec::new();
        assert!(audit(&p, &p, &mut files, L).is_ok());
        assert_eq!(files, ["assets/a.png"]);
        fs::write(p.join("assets/MoonLua-http-nativo.patch"), b"x").expect("w");
        assert!(audit(&p, &p, &mut Vec::new(), L).is_err());
        let _ = fs::remove_dir_all(&p);
    }

    #[test]
    fn check_exe_rejects_other_formats() {
        let p = tmp("exe");
        for (name, bytes) in [("vazio", &b""[..]), ("elf", b"\x7fELF"), ("mz", b"MZ")] {
            fs::write(p.join(name), bytes).expect("w");
            assert!(check_exe(&p.join(name), L).is_err(), "{name}");
        }
        let _ = fs::remove_dir_all(&p);
    }
}
