//! Baixa o `funkin.assets` oficial do GitHub e o instala em `assets/`.
//!
//! `<jogo>/.funkin-assets/` guarda o trabalho: `funkin.assets.zip.part` → `.zip` (só com 2xx e corpo completo) → `x/`
//! (extraído e com o CRC conferido) → `assets/`. Até esse último passo a pasta atual não é tocada.
//!
//! Sem janela: `moonlua-launcher --fetch-assets <pasta do jogo> [--repair]`.

/// De onde vem o pacote. O GitHub aceita, no fim do endereço:
/// - um ramo: `archive/refs/heads/main.zip` (sempre o mais novo);
/// - uma tag: `archive/refs/tags/<tag>.zip`;
/// - um commit, que nunca muda: `archive/<sha>.zip`.
pub const FUNKIN_ASSETS_URL: &str = "https://github.com/FunkinCrew/funkin.assets/archive/refs/heads/main.zip";

/// Semanas que precisam existir para `assets/` contar como completa, com as músicas de cada uma.
const WEEKS: [(&str, &[&str]); 9] = [
    ("tutorial", &["tutorial"]),
    ("week1", &["bopeebo", "fresh", "dadbattle"]),
    ("week2", &["spookeez", "south", "monster"]),
    ("week3", &["pico", "philly-nice", "blammed"]),
    ("week4", &["satin-panties", "high", "milf"]),
    ("week5", &["cocoa", "eggnog", "winter-horrorland"]),
    ("week6", &["senpai", "roses", "thorns"]),
    ("week7", &["ugh", "guns", "stress"]),
    ("weekend1", &["darnell", "lit-up", "2hot", "blazin"]),
];

/// O resto do que o jogo usa: menus, elenco, cenários e Select.
const REQUIRED: [&str; 16] = [
    "fonts/vcr.ttf",
    "preload/data/characters",
    "preload/data/stages",
    "preload/images/alphabet.png",
    "preload/images/charSelect",
    "preload/images/freeplay",
    "preload/images/icons",
    "preload/images/logoBumpin.png",
    "preload/music/freakyMenu/freakyMenu.ogg",
    "shared/images/characters",
    "week2/images",
    "week3/images",
    "week4/images",
    "week5/images",
    "week6/images",
    "week7/images",
];

/// Fica de fora da instalação: arquivos do repositório e conteúdo que o jogo não suporta, mas mostraria nos menus.
/// Nomes ocultos (`.github`, `.gitignore`) também ficam.
const SKIP: [&str; 8] = [
    "README.md",
    "exclude",
    "sserafim",
    "preload/data/levels/sserafim.json",
    "preload/data/songs/spaghetti",
    "preload/data/songs/test",
    "songs/spaghetti",
    "songs/test",
];

const WORK: &str = ".funkin-assets";
/// Existe em `assets/` enquanto os arquivos são trocados: se algo parar no meio, a pasta conta como incompleta.
const BUSY: &str = ".moonlua-incomplete";
/// Lista do que o último download instalou, um caminho por linha: qualquer arquivo que suma depois é notado.
const LIST: &str = "moonlua-assets.txt";
const MB: u64 = 1024 * 1024;

pub const FLAG: &str = "--fetch-assets";

use crate::engine_dl::net::{Http, HttpClient};
use crate::engine_dl::{Cancel, DlError, Result, unzip};
use crate::i18n::Lang;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Fetch {
    /// Não usa a rede.
    #[default]
    Off,
    /// Baixa só se `assets/` estiver incompleta.
    Missing,
    /// Baixa sempre (reparar ou atualizar).
    Repair,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Progress {
    /// Bytes recebidos. O GitHub gera o `.zip` na hora e não anuncia o tamanho.
    Download(u64),
    Extract(u64, u64),
    Install,
}

fn has(p: &Path) -> bool {
    match fs::metadata(p) {
        Ok(m) if m.is_dir() => fs::read_dir(p).is_ok_and(|mut d| d.next().is_some()),
        Ok(m) => m.len() > 0,
        Err(_) => false,
    }
}

/// O que falta em `assets` (vazio = completa).
pub fn missing(assets: &Path) -> Vec<String> {
    missing_in(&[assets.to_path_buf()])
}

/// O mesmo, com cada arquivo em qualquer uma das pastas: o jogo também lê `dependencies/<nome>/`.
pub fn missing_in(roots: &[PathBuf]) -> Vec<String> {
    let mut want: Vec<String> = REQUIRED.iter().map(|s| (*s).to_owned()).collect();
    for (week, songs) in WEEKS {
        want.push(format!("preload/data/levels/{week}.json"));
        for s in songs {
            want.push(format!("preload/data/songs/{s}/{s}-metadata.json"));
            want.push(format!("preload/data/songs/{s}/{s}-chart.json"));
            want.push(format!("songs/{s}/Inst.ogg"));
        }
    }
    want.retain(|r| !roots.iter().any(|root| has(&root.join(r))));
    for root in roots {
        if root.join(BUSY).exists() {
            want.push(BUSY.to_owned());
        }
        let list = fs::read_to_string(root.join(LIST)).unwrap_or_default();
        want.extend(list.lines().filter(|l| !l.is_empty() && !root.join(l).is_file()).map(str::to_owned));
    }
    want.sort();
    want.dedup();
    want
}

/// Caminhos dos arquivos de `dir`, relativos a `root` e com `/`.
fn list_files(root: &Path, dir: &Path, out: &mut Vec<String>) -> Result<()> {
    for e in fs::read_dir(dir)? {
        let p = e?.path();
        if p.is_dir() {
            list_files(root, &p, out)?;
        } else if let Ok(rel) = p.strip_prefix(root) {
            out.push(rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/"));
        }
    }
    Ok(())
}

/// Baixa `url` e instala em `<game>/assets/`. Arquivos que não são do pacote ficam onde estão.
pub fn install(http: &dyn Http, url: &str, game: &Path, cancel: &Cancel, report: &mut dyn FnMut(Progress)) -> Result<()> {
    let assets = game.join("assets");
    // Trocar arquivos através de um link mudaria uma pasta de fora do jogo.
    if fs::symlink_metadata(&assets).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(DlError::Io(format!("{}: link", assets.display())));
    }
    let work = game.join(WORK);
    clear(&work)?;
    fs::create_dir_all(&work)?;
    let done = run(http, url, &work, &assets, cancel, report);
    let cleared = clear(&work);
    done.and(cleared)
}

fn clear(dir: &Path) -> Result<()> {
    if dir.exists() { Ok(fs::remove_dir_all(dir)?) } else { Ok(()) }
}

fn run(http: &dyn Http, url: &str, work: &Path, assets: &Path, cancel: &Cancel, report: &mut dyn FnMut(Progress)) -> Result<()> {
    let (part, zip, out) = (work.join("funkin.assets.zip.part"), work.join("funkin.assets.zip"), work.join("x"));
    download(http, url, &part, cancel, report)?;
    fs::rename(&part, &zip)?;
    fs::create_dir_all(&out)?;
    unzip::extract(&zip, &out, cancel, &mut |done, total| report(Progress::Extract(done, total)))?;
    fs::remove_file(&zip)?;
    let root = single_root(&out)?;
    drop_skipped(&root)?;
    // Um endereço errado (ou um repositório reorganizado) para aqui, antes de mexer em `assets/`.
    if !missing(&root).is_empty() {
        return Err(DlError::BadZip("faltam arquivos do jogo no pacote"));
    }
    let mut files = Vec::new();
    list_files(&root, &root, &mut files)?;
    files.sort();
    cancel.check()?;
    report(Progress::Install);
    fs::create_dir_all(assets)?;
    let busy = assets.join(BUSY);
    fs::write(&busy, b"")?;
    merge(&root, assets)?;
    fs::write(assets.join(LIST), files.join("\n") + "\n")?;
    Ok(fs::remove_file(busy)?)
}

/// Só volta `Ok` com resposta 2xx, corpo completo e tudo gravado.
fn download(http: &dyn Http, url: &str, part: &Path, cancel: &Cancel, report: &mut dyn FnMut(Progress)) -> Result<()> {
    let mut file = File::create(part)?;
    let (mut got, mut want) = (0u64, None);
    http.get(url, cancel, &mut |chunk, total| {
        file.write_all(chunk)?;
        got += chunk.len() as u64;
        want = total;
        report(Progress::Download(got));
        Ok(())
    })?;
    if got == 0 || want.is_some_and(|w| w != got) {
        return Err(DlError::BadResponse);
    }
    Ok(file.sync_all()?)
}

/// A pasta extra do GitHub (`funkin.assets-main/`), seja qual for o nome dela.
fn single_root(dir: &Path) -> Result<PathBuf> {
    let mut entries = fs::read_dir(dir)?;
    match (entries.next().transpose()?, entries.next()) {
        (Some(e), None) if e.path().is_dir() => Ok(e.path()),
        _ => Err(DlError::BadZip("sem a pasta raiz do GitHub")),
    }
}

fn drop_skipped(root: &Path) -> Result<()> {
    let hidden = fs::read_dir(root)?.flatten().filter(|e| e.file_name().to_string_lossy().starts_with('.')).map(|e| e.path());
    for p in SKIP.iter().map(|s| root.join(s)).chain(hidden) {
        if p.is_dir() {
            fs::remove_dir_all(p)?;
        } else if p.exists() {
            fs::remove_file(p)?;
        }
    }
    Ok(())
}

/// Move arquivo por arquivo (mesmo disco), por cima dos que já existem.
fn merge(from: &Path, to: &Path) -> Result<()> {
    for e in fs::read_dir(from)? {
        let e = e?;
        let (src, dst) = (e.path(), to.join(e.file_name()));
        if src.is_dir() {
            fs::create_dir_all(&dst)?;
            merge(&src, &dst)?;
        } else {
            fs::rename(&src, &dst).map_err(|e| DlError::Io(format!("{}: {e}", dst.display())))?;
        }
    }
    Ok(())
}

/// Cliente e endereço de verdade.
pub fn install_official(game: &Path, cancel: &Cancel, report: &mut dyn FnMut(Progress)) -> Result<()> {
    install(&HttpClient::default(), FUNKIN_ASSETS_URL, game, cancel, report)
}

pub fn explain(e: &DlError, l: Lang) -> String {
    match e {
        DlError::Cancelled => ts!(l, "cancelled by the user", "cancelado pelo usuário", "cancelado por el usuario").to_owned(),
        DlError::Http(s) => tr!(l, "GitHub answered HTTP {s} for {FUNKIN_ASSETS_URL}", "o GitHub respondeu HTTP {s} para {FUNKIN_ASSETS_URL}", "GitHub respondió HTTP {s} para {FUNKIN_ASSETS_URL}"),
        DlError::Api(m) => format!("GitHub: {m}"),
        DlError::RateLimited(s) => tr!(l, "too many requests to GitHub: wait {s} s", "muitos pedidos ao GitHub: aguarde {s} s", "demasiadas solicitudes a GitHub: espera {s} s"),
        DlError::Timeout => ts!(l, "the connection stopped responding", "a conexão parou de responder", "la conexión dejó de responder").to_owned(),
        DlError::Network(m) => tr!(l, "network failure: {m}", "falha de rede: {m}", "fallo de red: {m}"),
        DlError::Tls(m) => tr!(l, "secure connection (TLS) refused: {m}", "conexão segura (TLS) recusada: {m}", "conexión segura (TLS) rechazada: {m}"),
        DlError::BadResponse => ts!(l, "incomplete or unexpected response from GitHub", "resposta incompleta ou inesperada do GitHub", "respuesta incompleta o inesperada de GitHub").to_owned(),
        DlError::BadZip(m) => tr!(l, "invalid package: {m}", "pacote inválido: {m}", "paquete no válido: {m}"),
        DlError::UnsafePath(p) => tr!(l, "package refused, unsafe path: {p}", "pacote recusado, caminho inseguro: {p}", "paquete rechazado, ruta insegura: {p}"),
        DlError::TooBig => ts!(l, "package too big", "pacote grande demais", "paquete demasiado grande").to_owned(),
        DlError::Io(m) => tr!(l, "disk error: {m}", "erro de disco: {m}", "error de disco: {m}"),
        DlError::Worker => ts!(l, "the download stopped unexpectedly", "o download parou de forma inesperada", "la descarga se detuvo de forma inesperada").to_owned(),
    }
}

/// Transforma os avisos em linhas: `(texto, vale registrar no log)`. Só quando o número mostrado muda.
pub fn progress_lines(l: Lang) -> impl FnMut(Progress) -> Option<(String, bool)> {
    let mut last = (0u8, u64::MAX);
    move |p| {
        let (key, text, step) = match p {
            Progress::Download(n) => {
                let mb = n / MB;
                ((0, mb), tr!(l, "downloading funkin.assets: {mb} MB", "baixando funkin.assets: {mb} MB", "descargando funkin.assets: {mb} MB"), 100)
            }
            Progress::Extract(done, total) => {
                let pct = done.saturating_mul(100) / total.max(1);
                ((1, pct), tr!(l, "extracting funkin.assets: {pct}%", "extraindo funkin.assets: {pct}%", "extrayendo funkin.assets: {pct}%"), 25)
            }
            Progress::Install => ((2, 0), ts!(l, "moving the files to assets/", "movendo os arquivos para assets/", "moviendo los archivos a assets/").to_owned(), 1),
        };
        if key == last {
            return None;
        }
        last = key;
        Some((text, key.1 % step == 0))
    }
}

/// `--fetch-assets <pasta> [--repair]`: código de saída do processo.
pub fn main(args: impl Iterator<Item = OsString>, l: Lang) -> i32 {
    let (mut game, mut repair, mut bad) = (None, false, false);
    for a in args {
        if a == "--repair" {
            repair = true;
        } else if game.is_none() && !a.to_string_lossy().starts_with("--") {
            game = Some(PathBuf::from(a));
        } else {
            bad = true;
        }
    }
    let Some(game) = game.filter(|g| !bad && g.is_dir()) else {
        eprintln!("{FLAG} {}", ts!(l, "<existing game folder> [--repair]", "<pasta do jogo, já existente> [--repair]", "<carpeta del juego, ya existente> [--repair]"));
        return 2;
    };
    let gone = missing(&game.join("assets"));
    if gone.is_empty() && !repair {
        println!("{}", ts!(l, "assets/ is already complete (use --repair to download again)", "assets/ já está completa (use --repair para baixar de novo)", "assets/ ya está completa (usa --repair para descargar de nuevo)"));
        return 0;
    }
    println!("{FUNKIN_ASSETS_URL}");
    let mut lines = progress_lines(l);
    let r = install_official(&game, &Cancel::default(), &mut |p| {
        if let Some((t, true)) = lines(p) {
            println!("{t}");
        }
    });
    match r {
        Ok(()) => {
            println!("{}", ts!(l, "assets/ installed", "assets/ instalada", "assets/ instalada"));
            0
        }
        Err(e) => {
            eprintln!("{}", explain(&e, l));
            1
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::engine_dl::net::Sink;
    use crate::engine_dl::unzip::tests::make_zip;
    use std::io::Read;
    use std::net::TcpListener;

    /// Responde sempre com o mesmo resultado, em pedaços.
    struct Fake(Vec<u8>, Option<DlError>);

    impl Http for Fake {
        fn get(&self, _: &str, cancel: &Cancel, sink: Sink) -> Result<()> {
            for c in self.0.chunks(1000) {
                cancel.check()?;
                sink(c, None)?;
            }
            self.1.clone().map_or(Ok(()), Err)
        }
    }

    fn tmp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("moonlua_fa_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).expect("mkdir");
        p
    }

    /// Tudo que [`missing`] cobra, com conteúdo `body`.
    fn full_list() -> Vec<String> {
        let dirs = |s: &String| if s.rsplit('/').next().is_some_and(|n| n.contains('.')) { s.clone() } else { format!("{s}/a.png") };
        missing(Path::new("/nao/existe")).iter().map(dirs).collect()
    }

    pub fn fill(assets: &Path) {
        for f in full_list() {
            let p = assets.join(f);
            fs::create_dir_all(p.parent().expect("pai")).expect("mkdir");
            fs::write(p, b"velho").expect("w");
        }
    }

    /// Como o GitHub entrega: tudo dentro de `funkin.assets-main/`.
    fn package(without: &str) -> Vec<u8> {
        let mut names: Vec<String> = full_list().into_iter().filter(|f| f != without).collect();
        names.extend([".gitignore", ".github/x.yml", "README.md", "LICENSE.md", "exclude/a.txt", "songs/test/Inst.ogg", "preload/data/levels/sserafim.json"].map(String::from));
        let names: Vec<String> = names.iter().map(|n| format!("funkin.assets-main/{n}")).collect();
        make_zip(&names.iter().map(|n| (n.as_str(), &b"novo"[..], 0)).collect::<Vec<_>>())
    }

    fn go(http: &dyn Http, game: &Path) -> Result<()> {
        install(http, "https://x/", game, &Cancel::default(), &mut |_| {})
    }

    #[test]
    fn installs_without_the_github_root_and_keeps_other_files() {
        let g = tmp("ok");
        fs::create_dir_all(g.join("assets/songs/minha")).expect("mkdir");
        fs::write(g.join("assets/songs/minha/Inst.ogg"), b"meu").expect("w");
        assert!(!missing(&g.join("assets")).is_empty());
        go(&Fake(package(""), None), &g).expect("instalar");
        let a = g.join("assets");
        assert_eq!(missing(&a), Vec::<String>::new());
        assert_eq!(fs::read(a.join("songs/bopeebo/Inst.ogg")).ok().as_deref(), Some(&b"novo"[..]));
        assert_eq!(fs::read(a.join("songs/minha/Inst.ogg")).ok().as_deref(), Some(&b"meu"[..]));
        assert!(a.join("LICENSE.md").is_file());
        for gone in ["funkin.assets-main", ".gitignore", ".github", "README.md", "exclude", "songs/test", "preload/data/levels/sserafim.json", BUSY] {
            assert!(!a.join(gone).exists(), "{gone}");
        }
        assert!(!g.join(WORK).exists());
        let _ = fs::remove_dir_all(&g);
    }

    #[test]
    fn a_failure_never_touches_the_current_assets() {
        let g = tmp("falha");
        fill(&g.join("assets"));
        let zip = package("");
        let cut = zip[..zip.len() / 2].to_vec();
        let mut bad_crc = zip.clone();
        // Primeiro byte do primeiro arquivo.
        let at = bad_crc.windows(4).position(|w| w == b"novo").expect("dados");
        bad_crc[at] = b'N';
        for (name, http) in [
            ("404", Fake(Vec::new(), Some(DlError::Http(404)))),
            ("queda no meio", Fake(cut.clone(), Some(DlError::Timeout))),
            ("zip cortado", Fake(cut, None)),
            ("CRC", Fake(bad_crc, None)),
            ("vazio", Fake(Vec::new(), None)),
            ("html", Fake(b"<html>".to_vec(), None)),
            ("sem uma semana", Fake(package("songs/blazin/Inst.ogg"), None)),
            ("sem raiz", Fake(make_zip(&[("a.txt", b"1", 0), ("b.txt", b"1", 0)]), None)),
        ] {
            assert!(go(&http, &g).is_err(), "{name}");
            assert!(!g.join(WORK).exists(), "{name}");
            assert_eq!(fs::read(g.join("assets/songs/bopeebo/Inst.ogg")).ok().as_deref(), Some(&b"velho"[..]), "{name}");
            assert!(missing(&g.join("assets")).is_empty(), "{name}");
        }
        let stop = Cancel::default();
        stop.cancel();
        assert_eq!(install(&Fake(zip, None), "https://x/", &g, &stop, &mut |_| {}), Err(DlError::Cancelled));
        let _ = fs::remove_dir_all(&g);
    }

    #[test]
    fn an_interrupted_move_counts_as_incomplete() {
        let g = tmp("meio");
        let a = g.join("assets");
        fill(&a);
        fs::write(a.join(BUSY), b"").expect("w");
        assert_eq!(missing(&a), [BUSY]);
        fs::remove_file(a.join(BUSY)).expect("rm");
        fs::write(a.join("songs/ugh/Inst.ogg"), b"").expect("w");
        assert_eq!(missing(&a), ["songs/ugh/Inst.ogg"], "arquivo vazio");
        let _ = fs::remove_dir_all(&g);
    }

    #[test]
    fn a_file_that_disappears_later_is_noticed() {
        let g = tmp("lista");
        go(&Fake(package(""), None), &g).expect("instalar");
        let a = g.join("assets");
        assert!(missing(&a).is_empty());
        // Não está em `REQUIRED`: só a lista do download sabe dele.
        fs::remove_file(a.join("LICENSE.md")).expect("rm");
        assert_eq!(missing(&a), ["LICENSE.md"]);
        go(&Fake(package(""), None), &g).expect("reparar");
        assert!(missing(&a).is_empty());
        // Metade em cada pasta também serve.
        let dep = g.join("dependencies/funkin");
        fs::create_dir_all(dep.join("songs")).expect("mkdir");
        fs::rename(a.join("songs/ugh"), dep.join("songs/ugh")).expect("mv");
        fs::remove_file(a.join(LIST)).expect("rm");
        assert_eq!(missing(&a), ["songs/ugh/Inst.ogg"]);
        assert!(missing_in(&[a, dep]).is_empty());
        let _ = fs::remove_dir_all(&g);
    }

    /// Cliente nativo de verdade contra um servidor local: `chunked`, como o GitHub, e corpos cortados no meio.
    #[test]
    fn native_client_streams_the_archive() {
        let zip = package("");
        let l = TcpListener::bind("127.0.0.1:0").expect("porta");
        let url = format!("http://{}/main.zip", l.local_addr().expect("endereço"));
        let body = zip.clone();
        let server = std::thread::spawn(move || {
            for ok in [true, false, false] {
                let (mut s, _) = l.accept().expect("conexão");
                let _ = s.read(&mut [0u8; 4096]);
                let mut out = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n".to_vec();
                for c in body.chunks(700) {
                    out.extend(format!("{:x}\r\n", c.len()).bytes());
                    out.extend(c);
                    out.extend(b"\r\n");
                }
                if ok { out.extend(b"0\r\n\r\n") } else { out.truncate(out.len() / 2) }
                let _ = s.write_all(&out);
            }
        });
        let http = HttpClient::local();
        let g = tmp("rede");
        install(&http, &url, &g, &Cancel::default(), &mut |_| {}).expect("instalar");
        assert!(missing(&g.join("assets")).is_empty());
        for _ in 0..2 {
            assert!(install(&http, &url, &g, &Cancel::default(), &mut |_| {}).is_err(), "corpo cortado");
        }
        server.join().expect("servidor");
        let _ = fs::remove_dir_all(&g);
    }

    #[test]
    fn the_url_is_the_official_https_archive() {
        assert!(FUNKIN_ASSETS_URL.starts_with("https://github.com/FunkinCrew/funkin.assets/archive/") && FUNKIN_ASSETS_URL.ends_with(".zip"));
    }
}
