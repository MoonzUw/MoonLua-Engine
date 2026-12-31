//! Carga adiantada: imagens e músicas decodificadas em outras threads enquanto a principal monta a tela.
//!
//! Decodificar PNG e Ogg era a maior parte da espera. Quem carrega continua pedindo arquivo por arquivo ([`image`],
//! [`sound`]): o que já estiver pronto sai na hora, o que estiver na fila é decodificado ali mesmo.
//!
//! Para saber o que adiantar, cada parte da carga (um cenário, um personagem, uma tela) anota as imagens que usou
//! ([`scope`]) e a lista fica em `load-order.json`, na pasta de configuração. Uma lista velha ou errada só faz decodificar
//! uma imagem à toa.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock, PoisonError};

use kira::sound::static_sound::StaticSoundData;
use macroquad::texture::Image;

/// Imagens prontas e ainda não usadas: acima disto as threads esperam.
const MAX_READY_BYTES: usize = 384 << 20;
/// Imagens lembradas por parte.
const MAX_LISTED: usize = 400;
/// Partes lembradas.
const MAX_SCOPES: usize = 600;
const FILE: &str = "load-order.json";

enum Slot {
    Queued,
    Running,
    Image(Result<Image, String>),
    Sound(Result<StaticSoundData, String>),
}

struct Entry {
    slot: Slot,
    /// Quantas vezes ainda vão pedir (a mesma folha pode servir a dois props).
    uses: u32,
}

#[derive(Default)]
struct Pool {
    entries: HashMap<PathBuf, Entry>,
    queue: VecDeque<(PathBuf, bool)>,
    ready_bytes: usize,
    workers: usize,
}

struct Shared {
    pool: Mutex<Pool>,
    changed: Condvar,
}

fn shared() -> &'static Shared {
    static S: OnceLock<Shared> = OnceLock::new();
    S.get_or_init(|| Shared { pool: Mutex::default(), changed: Condvar::new() })
}

fn lock() -> MutexGuard<'static, Pool> {
    shared().pool.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Decodifica já, sem passar pela fila; um arquivo que derruba o decodificador vira erro.
pub fn decode_file(path: &Path) -> Result<Image, String> {
    guarded(|| decode_image(path))
}

fn decode_image(path: &Path) -> Result<Image, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    decode(&bytes)
}

/// Imagem na memória. O que o macroquad não abre (WebP, JPEG...) passa pelo `ffmpeg` do sistema, como os vídeos.
pub fn decode(bytes: &[u8]) -> Result<Image, String> {
    let other = match bytes {
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => "WebP",
        [0xFF, 0xD8, 0xFF, ..] => "JPEG",
        _ => return Image::from_file_with_format(bytes, None).map_err(|e| e.to_string()),
    };
    let png = crate::video::to_png(bytes).ok_or_else(|| format!("imagem {other}: instale o `ffmpeg` para vê-la"))?;
    Image::from_file_with_format(&png, None).map_err(|e| e.to_string())
}

/// Roda `f`; um arquivo que derruba o decodificador vira erro, e quem espera por ele não fica preso.
fn guarded<T>(f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or_else(|_| Err("o decodificador falhou".into()))
}

fn work() {
    let s = shared();
    let mut pool = lock();
    loop {
        let full = pool.ready_bytes >= MAX_READY_BYTES;
        // Com a memória cheia, só músicas (quem espera por elas já vai usá-las).
        let next = pool.queue.iter().position(|(_, sound)| *sound || !full).and_then(|i| pool.queue.remove(i));
        let Some((path, is_sound)) = next else {
            pool = s.changed.wait(pool).unwrap_or_else(PoisonError::into_inner);
            continue;
        };
        match pool.entries.get_mut(&path) {
            Some(e) if matches!(e.slot, Slot::Queued) => e.slot = Slot::Running,
            _ => continue,
        }
        drop(pool);
        let done = if is_sound {
            Slot::Sound(guarded(|| crate::audio::decode_tolerant(&path)))
        } else {
            Slot::Image(guarded(|| decode_image(&path)))
        };
        pool = lock();
        let bytes = if let Slot::Image(Ok(i)) = &done { i.bytes.len() } else { 0 };
        // `clear` pode ter esquecido o pedido no meio.
        if let Some(e) = pool.entries.get_mut(&path).filter(|e| matches!(e.slot, Slot::Running)) {
            e.slot = done;
            pool.ready_bytes += bytes;
        }
        s.changed.notify_all();
    }
}

fn enqueue(paths: impl Iterator<Item = PathBuf>, sound: bool) {
    let mut order: Vec<(PathBuf, u32)> = Vec::new();
    let mut place: HashMap<PathBuf, usize> = HashMap::new();
    for p in paths {
        let i = *place.entry(p.clone()).or_insert(order.len());
        match order.get_mut(i) {
            Some(o) => o.1 += u32::from(!sound),
            None => order.push((p, 1)),
        }
    }
    let mut pool = lock();
    let mut at = 0;
    for (p, uses) in order {
        // Já pedido e ainda não usado (a mesma música, adiantada na confirmação): serve.
        if let Some(e) = pool.entries.get_mut(&p) {
            e.uses = e.uses.max(uses);
            continue;
        }
        pool.entries.insert(p.clone(), Entry { slot: Slot::Queued, uses });
        // Músicas primeiro: são as mais demoradas.
        if sound {
            pool.queue.insert(at, (p, true));
            at += 1;
        } else {
            pool.queue.push_back((p, false));
        }
    }
    let wanted = std::thread::available_parallelism().map_or(2, |n| n.get()).saturating_sub(1).clamp(1, 6);
    while pool.workers < wanted.min(pool.queue.len()) {
        if std::thread::Builder::new().name("preload".into()).spawn(work).is_err() {
            break;
        }
        pool.workers += 1;
    }
    if pool.workers == 0 {
        // Sem thread nenhuma: esquece os pedidos, e cada um é decodificado na hora.
        pool.entries.clear();
        pool.queue.clear();
    }
    shared().changed.notify_all();
}

/// Tira `path` da carga adiantada. `None` = não estava lá, ou ainda não tinha começado: decodifique agora.
fn take(path: &Path) -> Option<Slot> {
    let mut pool = lock();
    loop {
        match &pool.entries.get(path)?.slot {
            Slot::Running => pool = shared().changed.wait(pool).unwrap_or_else(PoisonError::into_inner),
            Slot::Queued => {
                pool.entries.remove(path);
                return None;
            }
            Slot::Image(_) | Slot::Sound(_) => break,
        }
    }
    let e = pool.entries.get_mut(path)?;
    e.uses = e.uses.saturating_sub(1);
    if e.uses > 0
        && let Slot::Image(Ok(i)) = &e.slot
    {
        return Some(Slot::Image(Ok(i.clone())));
    }
    let e = pool.entries.remove(path)?;
    if let Slot::Image(Ok(i)) = &e.slot {
        pool.ready_bytes = pool.ready_bytes.saturating_sub(i.bytes.len());
        shared().changed.notify_all();
    }
    Some(e.slot)
}

/// A imagem de `path` em RGBA, pronta ou decodificada agora. Anotada na parte aberta ([`scope`]).
pub fn image(path: &Path) -> Result<Image, String> {
    note(path);
    match take(path) {
        Some(Slot::Image(i)) => i,
        _ => decode_image(path),
    }
}

/// O som de `path`, pronto ou decodificado agora.
pub fn sound(path: &Path) -> Result<StaticSoundData, String> {
    match take(path) {
        Some(Slot::Sound(s)) => s,
        _ => crate::audio::decode_tolerant(path),
    }
}

/// Começa a decodificar as imagens de `paths`.
pub fn want_images(paths: &[PathBuf]) {
    enqueue(paths.iter().cloned(), false);
}

/// `path` foi pedida e ainda não está pronta?
pub fn pending(path: &Path) -> bool {
    lock().entries.get(path).is_some_and(|e| matches!(e.slot, Slot::Queued | Slot::Running))
}

/// Começa a decodificar os sons de `paths`.
pub fn want_sounds(paths: &[PathBuf]) {
    enqueue(paths.iter().cloned(), true);
}

/// Joga fora o que foi adiantado e ninguém usou.
pub fn clear() {
    let mut pool = lock();
    pool.queue.clear();
    pool.entries.clear();
    pool.ready_bytes = 0;
    shared().changed.notify_all();
}

// ---------------------------------------------------------------- o que cada parte usou

#[derive(Default)]
struct Lists {
    by_scope: HashMap<String, Vec<PathBuf>>,
    dirty: bool,
}

fn lists() -> MutexGuard<'static, Lists> {
    static L: OnceLock<Mutex<Lists>> = OnceLock::new();
    let load = || {
        let text = std::fs::read_to_string(crate::settings::config_dir().join(FILE)).ok();
        let by_scope = text.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        Mutex::new(Lists { by_scope, dirty: false })
    };
    L.get_or_init(load).lock().unwrap_or_else(PoisonError::into_inner)
}

thread_local! {
    static OPEN: RefCell<Vec<(String, Vec<PathBuf>)>> = const { RefCell::new(Vec::new()) };
}

/// Enquanto viver, as imagens pedidas por esta thread são anotadas em `key` (e nas partes de fora, se houver).
#[must_use]
pub struct Scope(());

pub fn scope(key: impl Into<String>) -> Scope {
    OPEN.with(|o| o.borrow_mut().push((key.into(), Vec::new())));
    Scope(())
}

fn note(path: &Path) {
    OPEN.with(|o| {
        for (_, list) in o.borrow_mut().iter_mut().filter(|(_, l)| l.len() < MAX_LISTED) {
            list.push(path.to_path_buf());
        }
    });
}

impl Drop for Scope {
    fn drop(&mut self) {
        let Some((key, list)) = OPEN.with(|o| o.borrow_mut().pop()) else { return };
        let mut l = lists();
        if l.by_scope.get(&key) != Some(&list) {
            if l.by_scope.len() >= MAX_SCOPES && !l.by_scope.contains_key(&key) {
                l.by_scope.clear();
            }
            l.by_scope.insert(key, list);
            l.dirty = true;
        }
    }
}

/// Adianta as imagens que `whole` usou da última vez. Se ela nunca foi carregada, as das `parts` já vistas (um personagem ou
/// cenário de outra música).
pub fn begin(whole: &str, parts: &[String]) {
    let l = lists();
    let list = |k: &str| l.by_scope.get(k).cloned();
    let mut images = list(whole).unwrap_or_else(|| parts.iter().filter_map(|k| list(k)).flatten().collect());
    drop(l);
    images.retain(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("png")));
    if !images.is_empty() {
        enqueue(images.into_iter(), false);
    }
}

/// Fim de uma carga: esquece as sobras e, se alguma lista mudou, grava todas.
pub fn end() {
    clear();
    let mut l = lists();
    if !std::mem::take(&mut l.dirty) {
        return;
    }
    let text = serde_json::to_string(&l.by_scope);
    drop(l);
    let path = crate::settings::config_dir().join(FILE);
    let _ = path.parent().map(std::fs::create_dir_all);
    if let Err(e) = text.map_err(std::io::Error::from).and_then(|t| std::fs::write(&path, t)) {
        eprintln!("[preload] não gravei {}: {e}", path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fila é uma só para o processo: um teste por vez.
    fn alone() -> MutexGuard<'static, ()> {
        static ONE: Mutex<()> = Mutex::new(());
        ONE.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn png(dir: &Path, name: &str, side: u16) -> PathBuf {
        let p = dir.join(name);
        Image::gen_image_color(side, 2, macroquad::color::RED).export_png(&p.to_string_lossy());
        p
    }

    #[test]
    fn learned_images_come_ready_and_leftovers_are_dropped() {
        let _g = alone();
        let dir = std::env::temp_dir().join(format!("moonlua-preload-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b, broken) = (png(&dir, "a.png", 3), png(&dir, "b.png", 5), dir.join("c.png"));
        std::fs::write(&broken, "nada").unwrap();
        {
            let _s = scope("teste:fora");
            image(&b).unwrap();
            {
                let _i = scope("teste:dentro");
                image(&a).unwrap();
                image(&a).unwrap();
                assert!(image(&broken).is_err());
            }
        }
        assert_eq!(lists().by_scope["teste:dentro"], [a.clone(), a.clone(), broken.clone()]);
        assert_eq!(lists().by_scope["teste:fora"], [b.clone(), a.clone(), a.clone(), broken.clone()]);
        begin("não existe", &["teste:dentro".into(), "também não".into()]);
        begin("teste:fora", &[]);
        // Duas vezes a mesma folha, uma quebrada e uma que ninguém pediu.
        assert_eq!((image(&a).unwrap().width, image(&a).unwrap().width), (3, 3));
        assert!(image(&broken).is_err());
        assert!(image(&dir.join("sumiu.png")).is_err());
        clear();
        assert!(lock().entries.is_empty() && lock().ready_bytes == 0);
        assert_eq!(image(&b).unwrap().width, 5);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_sound_is_an_error_not_a_wait() {
        let _g = alone();
        let p = PathBuf::from("/nao/existe.ogg");
        want_sounds(std::slice::from_ref(&p));
        assert!(sound(&p).is_err());
        assert!(sound(&p).is_err());
    }

    #[test]
    fn webp_is_read_by_its_content() {
        let webp: [u8; 36] = [0x52, 0x49, 0x46, 0x46, 0x1C, 0x00, 0x00, 0x00, 0x57, 0x45, 0x42, 0x50, 0x56, 0x50, 0x38, 0x4C, 0x0F, 0x00, 0x00, 0x00, 0x2F, 0x03, 0x40, 0x00, 0x00, 0x07, 0x10, 0xF5, 0x8F, 0xFE, 0x07, 0x22, 0xA2, 0xFF, 0x01, 0x00];
        match decode(&webp) {
            Ok(i) => assert_eq!((i.width, i.height), (4, 2)),
            Err(e) => assert!(e.contains("ffmpeg"), "sem ffmpeg o aviso diz o que falta: {e}"),
        }
    }
}
