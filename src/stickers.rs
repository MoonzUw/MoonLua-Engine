//! Transição por adesivos do V-Slice (`StickerSubState`): eles cobrem a tela ao sair de uma, e a descobrem na seguinte.
//!
//! Vale entre os menus e as músicas, nos dois backends. Nada aqui sabe de personagem nem de mod; tudo vem do disco:
//!
//! - `data/stickerpacks/<id>.json` (V-Slice 0.7 em diante): `{"name", "artist", "stickers": ["transitionSwag/set/figura", ...]}`;
//! - `images/transitionSwag/<set>/stickers.json` (V-Slice até o 0.6): `stickers` é um mapa de listas e `stickerPacks` diz quais delas
//!   formam cada pacote (`<set>/<pacote>`);
//! - `sounds/stickersounds/<pasta>/*.ogg`: um estalo por adesivo.
//!
//! São lidos dos mods ativos, dos `assets/`, dos pacotes de `dependencies/` e de `skins/<pasta>/`, nessa ordem; o primeiro com um id
//! fica com ele. Uma figura com um `.xml` do Sparrow ao lado vira um adesivo por quadro.
//!
//! Quem troca de tela segura o pedido num [`Gate`] até a tela estar coberta. Sem pacote, sem imagem que abra ou sem ninguém
//! desenhando, o pedido passa na hora e vale o degradê de sempre. As texturas só existem durante a transição.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use kira::sound::static_sound::StaticSoundData;
use serde_json::Value;

use crate::assets;
use crate::gfx::{Blend, Filter, RenderList, SpriteParams, Tex, TextureStore, View};
use crate::mods::ModManager;
use crate::song::warn_once;
use crate::sparrow::SparrowAtlas;

/// Valor da opção que desliga a transição; vazio = automático.
pub const OFF: &str = "off";
/// O pacote do V-Slice para quando nem a música nem o personagem pedem um (`Constants.DEFAULT_STICKER_PACK`).
const DEFAULT_PACK: &str = "default";
const PACKS_DIR: &str = "data/stickerpacks";
const SETS_DIR: &str = "images/transitionSwag";
const SET_FILE: &str = "stickers.json";
const SOUNDS_DIR: &str = "sounds/stickersounds";

/// Segundos para cobrir (ou descobrir) a tela.
const SPREAD: f32 = 0.9;
/// Um quadro do desenho original: o adesivo "assenta" até dois deles depois de aparecer.
const POP: f32 = 1.0 / 24.0;
const MAX_BYTES: u64 = 256 * 1024;
const MAX_PACKS: usize = 256;
/// Figuras de um pacote que vão para a placa (as de um pacote maior são sorteadas).
const MAX_ARTS: usize = 48;
const MAX_STICKERS: usize = 1200;
const MAX_CLICKS: usize = 16;
/// Lado maior de um adesivo na tela: menor não cobre, maior tapa os outros.
const SIDE: [f32; 2] = [180.0, 520.0];
/// Quanto de um quadro a carga pode tomar.
const LOAD_BUDGET: Duration = Duration::from_millis(6);
/// Consultas sem nenhum quadro desenhado até o pedido passar sozinho.
const STARVED: u8 = 10;
/// Segundos coberta sem ninguém trocar de tela.
const STUCK: f32 = 5.0;

// ---------------------------------------------------------------- pacotes

/// Um pacote de adesivos.
#[derive(Debug, Clone, PartialEq)]
pub struct Pack {
    pub id: String,
    pub name: String,
    /// De onde veio (nome do mod, ou vazio para o jogo).
    pub source: String,
    /// Caminhos em `images/`, sem extensão.
    images: Vec<String>,
    /// Onde procurá-los antes do resto.
    roots: Arc<[PathBuf]>,
}

/// `"shared:images/x.png"` -> `"x"`. `None` = sai da pasta.
fn clean(path: &str) -> Option<String> {
    let p = crate::character::strip_library(path.trim()).replace('\\', "/");
    let p = p.trim_start_matches('/');
    let p = p.strip_prefix("images/").unwrap_or(p);
    let p = assets::IMAGE_TYPES.iter().find_map(|e| p.strip_suffix(&format!(".{e}"))).unwrap_or(p);
    (!p.is_empty() && !p.split('/').any(|s| s == "..")).then(|| p.to_owned())
}

fn texts(v: &Value) -> impl Iterator<Item = &str> {
    v.as_array().into_iter().flatten().filter_map(Value::as_str)
}

fn read_json(path: &Path) -> Result<Value, String> {
    if std::fs::metadata(path).is_ok_and(|m| m.len() > MAX_BYTES) {
        return Err("arquivo grande demais".into());
    }
    let text = assets::read_text(path).map_err(|e| e.to_string())?;
    crate::json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| e.to_string())
}

fn warn(path: &Path, why: &str) {
    warn_once(format!("[stickers] WARN arquivo=\"{}\" motivo=\"{why}\" ação=ignorado", path.display()));
}

/// Os pacotes de um arquivo do formato antigo, em `<set>/stickers.json`.
fn from_set(v: &Value, set: &str) -> Vec<(String, String, Vec<String>)> {
    let folder = format!("{}/{set}", SETS_DIR.trim_start_matches("images/"));
    let name = v["name"].as_str().unwrap_or(set);
    let of = |list: &Value| texts(list).filter_map(|s| clean(&format!("{folder}/{s}"))).collect::<Vec<_>>();
    let all = || v["stickers"].as_object().into_iter().flatten().flat_map(|(_, l)| of(l)).collect::<Vec<_>>();
    let Some(packs) = v["stickerPacks"].as_object().filter(|p| !p.is_empty()) else { return vec![(set.to_owned(), name.to_owned(), all())] };
    let images = |keys: &Value| texts(keys).flat_map(|k| of(&v["stickers"][k])).collect();
    packs.iter().map(|(id, keys)| (format!("{set}/{id}"), format!("{name} ({id})"), images(keys))).collect()
}

/// `(origem, raízes)` de cada lugar, do mais forte para o mais fraco.
fn places(mods: &ModManager) -> Vec<(String, Vec<PathBuf>)> {
    let mut out: Vec<(String, Vec<PathBuf>)> = Vec::new();
    for m in mods.active() {
        // A pasta `mods/` inteira também conta como um mod, sem os de dentro dela.
        let roots = if m.global { vec![m.path.clone()] } else { crate::mods::roots_of(&m.path) };
        out.push((m.display_name().to_owned(), roots));
    }
    out.push((String::new(), mods.base_roots()));
    out.push((String::new(), assets::dependency_roots()));
    for dir in assets::visible_dirs(&mods.game_root().join(crate::skins::DIR)) {
        let folder = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        out.push((folder, crate::skins::loose_roots(&dir)));
    }
    out
}

/// Todos os pacotes com pelo menos uma figura no disco. O primeiro com um id fica com ele.
pub fn discover(mods: &ModManager) -> Vec<Pack> {
    let mut out: Vec<Pack> = Vec::new();
    for (source, roots) in places(mods) {
        let roots: Arc<[PathBuf]> = roots.into();
        let mut add = |file: &Path, found: Vec<(String, String, Vec<String>)>| {
            for (id, name, mut images) in found {
                images.retain(|i| image_file(&roots, i).is_some());
                if images.is_empty() {
                    warn(file, &format!("o pacote `{id}` não tem nenhuma imagem no disco"));
                } else if out.len() < MAX_PACKS && !out.iter().any(|p| p.id == id) {
                    out.push(Pack { id, name, source: source.clone(), images, roots: roots.clone() });
                }
            }
        };
        for root in roots.iter() {
            let dir = assets::find_case_insensitive(root, PACKS_DIR);
            for file in dir.iter().flat_map(|d| files(d, "json")) {
                let id = file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                match read_json(&file) {
                    Ok(v) if v["stickers"].is_array() => {
                        let name = v["name"].as_str().filter(|n| !n.trim().is_empty()).unwrap_or(&id).to_owned();
                        add(&file, vec![(id, name, texts(&v["stickers"]).filter_map(clean).collect())]);
                    }
                    Ok(_) => warn(&file, "sem a lista `stickers`"),
                    Err(e) => warn(&file, &e),
                }
            }
            let sets = assets::find_case_insensitive(root, SETS_DIR);
            for set in sets.iter().flat_map(|d| assets::visible_dirs(d)) {
                let Some(file) = assets::find_case_insensitive(&set, SET_FILE).filter(|p| p.is_file()) else { continue };
                match read_json(&file) {
                    Ok(v) => add(&file, from_set(&v, &set.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())),
                    Err(e) => warn(&file, &e),
                }
            }
        }
    }
    out
}

/// Os arquivos `.ext` de `dir`, em ordem alfabética.
fn files(dir: &Path, ext: &str) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path());
    let mut v: Vec<PathBuf> = entries.filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case(ext)) && p.is_file()).collect();
    v.sort();
    v
}

fn image_file(roots: &[PathBuf], name: &str) -> Option<PathBuf> {
    let rel = |e: &str| format!("images/{name}.{e}");
    let own = assets::IMAGE_TYPES.iter().find_map(|e| assets::find_in(roots, &rel(e)));
    own.or_else(|| assets::IMAGE_TYPES.iter().find_map(|e| assets::find_common(&rel(e))))
}

static CATALOG: Mutex<Option<(u64, Arc<[Pack]>)>> = Mutex::new(None);

/// Os pacotes de agora. Relidos quando os mods mudam ([`refresh`] = quando se quer).
pub fn catalog() -> Arc<[Pack]> {
    let now = assets::mods_generation();
    if let Some((at, list)) = CATALOG.lock().unwrap_or_else(PoisonError::into_inner).as_ref()
        && *at == now
    {
        return list.clone();
    }
    let list: Arc<[Pack]> = discover(&assets::installed_mods()).into();
    *CATALOG.lock().unwrap_or_else(PoisonError::into_inner) = Some((now, list.clone()));
    list
}

pub fn refresh() {
    assets::clear_listing_cache();
    *CATALOG.lock().unwrap_or_else(PoisonError::into_inner) = None;
}

/// O próximo valor da opção: automático, desligado e cada pacote, dando a volta.
pub fn shift(now: &str, delta: i32, list: &[Pack]) -> String {
    let all: Vec<&str> = ["", OFF].into_iter().chain(list.iter().map(|p| p.id.as_str())).collect();
    let at = all.iter().position(|k| *k == now).unwrap_or(0) as i32;
    all[(at + delta).rem_euclid(all.len() as i32) as usize].to_owned()
}

// ---------------------------------------------------------------- que pacote

/// De que música é a transição.
#[derive(Debug, Clone, Default)]
struct Song {
    id: String,
    variation: Option<String>,
    player: Option<String>,
}

thread_local! {
    /// A opção do jogador. `None` = ninguém a leu ainda (testes, ferramentas): sem transição.
    static CHOICE: RefCell<Option<String>> = const { RefCell::new(None) };
    static SONG: RefCell<Song> = RefCell::new(Song::default());
    static SHOW: RefCell<Show> = RefCell::new(Show::default());
    static ACTIVE: Cell<bool> = const { Cell::new(false) };
}

/// Passa a valer a opção `choice` (`settings.json`, `stickers`).
pub fn configure(choice: &str) {
    CHOICE.with_borrow_mut(|c| {
        if c.as_deref() != Some(choice) {
            *c = Some(choice.to_owned());
        }
    });
}

/// A música em que se entra, ou de que se sai: ela e o personagem dela podem ter um pacote próprio.
pub fn about_song(id: &str, variation: Option<&str>, player: Option<&str>) {
    let own = |s: Option<&str>| s.map(str::trim).filter(|s| !s.is_empty() && *s != "default").map(str::to_owned);
    SONG.set(Song { id: id.to_owned(), variation: own(variation), player: own(player) });
}

/// [`about_song`] para a pasta que um menu manda abrir.
pub fn about_dir(dir: &Path, pick: &crate::play::SongPick) {
    let id = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let player = pick.player.as_ref().filter(|p| !p.keeps_chart_player).and_then(|p| p.owned.first());
    about_song(&id, pick.variation.as_deref(), player.map(String::as_str));
}

/// Os pacotes que a música e o personagem pedem (`playData.stickerPack` da metadata, `stickerPack` de `data/players/`).
fn asked(song: &Song) -> Vec<String> {
    let mut out = Vec::new();
    let mut player = song.player.clone();
    let id = &song.id;
    let names = song.variation.iter().map(|v| format!("{id}-metadata-{v}")).chain([format!("{id}-metadata")]);
    for name in names.filter(|_| crate::script_entry::safe_name(id)) {
        let Some(v) = assets::find_common(&format!("data/songs/{id}/{name}.json")).and_then(|p| read_json(&p).ok()) else { continue };
        out.extend(v["playData"]["stickerPack"].as_str().map(str::to_owned));
        player = player.or_else(|| v["playData"]["characters"]["player"].as_str().map(str::to_owned));
    }
    if let Some(who) = player {
        let roots = assets::installed_mods().roots().into_iter().chain(assets::dependency_roots());
        let of = |file: PathBuf| {
            let v = read_json(&file).ok()?;
            texts(&v["ownedChars"]).any(|c| c.eq_ignore_ascii_case(&who)).then(|| v["stickerPack"].as_str().map(str::to_owned))
        };
        let owner = roots.filter_map(|r| assets::find_case_insensitive(&r, "data/players")).flat_map(|d| files(&d, "json")).find_map(of);
        out.extend(owner.flatten());
    }
    out
}

/// Os pacotes a tentar, do pedido ao que servir.
fn order<'a>(choice: &str, asked: &[String], list: &'a [Pack]) -> Vec<&'a Pack> {
    let find = |id: &str| list.iter().find(|p| p.id == id);
    if !choice.is_empty() && find(choice).is_none() {
        warn_once(format!("[stickers] WARN pacote=\"{choice}\" motivo=\"não existe mais ou o mod dele está desligado\" ação=\"escolha automática\""));
    }
    let wanted = [choice].into_iter().chain(asked.iter().map(String::as_str)).chain([DEFAULT_PACK]);
    let mut out: Vec<&Pack> = Vec::new();
    for p in wanted.filter_map(find).chain(list) {
        if !out.iter().any(|o| o.id == p.id) {
            out.push(p);
        }
    }
    out
}

// ---------------------------------------------------------------- a transição

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Idle,
    Loading,
    Cover,
    /// Coberta, à espera da outra tela.
    Held,
    Reveal,
}

/// Uma figura na placa: a textura, o recorte dela e o tamanho na tela.
#[derive(Debug, Clone, Copy)]
struct Art {
    tex: Tex,
    src: Option<[f32; 4]>,
    size: [f32; 2],
}

#[derive(Debug, Clone, Copy)]
struct Sticker {
    art: usize,
    at: [f32; 2],
    angle: f32,
    /// Quando aparece (e, depois, some).
    timing: f32,
    /// Quando assenta, e com que tamanho.
    pop: f32,
    scale: f32,
    on: bool,
}

/// Sorteio comum (xorshift), sem dependência nova.
struct Dice(u64);

impl Default for Dice {
    fn default() -> Self {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64);
        Self(now | 1)
    }
}

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn range(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * ((self.next() >> 40) as f32 / (1u64 << 24) as f32)
    }

    /// `len` maior que zero.
    fn below(&mut self, len: usize) -> usize {
        (self.next() >> 16) as usize % len.max(1)
    }

    fn shuffle<T>(&mut self, v: &mut [T]) {
        for i in (1..v.len()).rev() {
            v.swap(i, self.below(i + 1));
        }
    }
}

#[derive(Default)]
struct Show {
    phase: Phase,
    t: f32,
    /// Pacotes que restam tentar, e as figuras do de agora por carregar.
    packs: Vec<Pack>,
    queue: Vec<PathBuf>,
    sounds: Vec<PathBuf>,
    arts: Vec<Art>,
    held: Vec<Tex>,
    list: Vec<Sticker>,
    clicks: Vec<StaticSoundData>,
    /// Um adesivo apareceu ou sumiu e ainda ninguém tocou o estalo.
    click: bool,
    clock: Option<Instant>,
    waited: u8,
    dice: Dice,
}

impl Show {
    fn set(&mut self, phase: Phase) {
        (self.phase, self.t) = (phase, 0.0);
        ACTIVE.set(phase != Phase::Idle);
    }

    /// Começa a cobrir. `false` = não há com quê.
    fn start(&mut self, packs: Vec<Pack>) -> bool {
        match self.phase {
            Phase::Idle if packs.is_empty() => return false,
            Phase::Idle => {
                self.packs = packs;
                self.packs.reverse();
                self.sounds = click_files(&mut self.dice);
                self.next_pack();
                self.set(Phase::Loading);
            }
            // Ainda descobrindo a anterior: os que já saíram voltam.
            Phase::Reveal => self.set(Phase::Cover),
            _ => {}
        }
        (self.waited, self.clock) = (0, None);
        true
    }

    fn next_pack(&mut self) -> bool {
        let Some(p) = self.packs.pop() else { return false };
        self.queue = p.images.iter().filter_map(|i| image_file(&p.roots, i)).collect();
        self.dice.shuffle(&mut self.queue);
        self.queue.truncate(MAX_ARTS);
        true
    }

    /// Um pedaço da carga. `false` = nenhum pacote abriu.
    fn load(&mut self, store: &mut dyn TextureStore) -> bool {
        let start = Instant::now();
        while start.elapsed() < LOAD_BUDGET {
            if let Some(p) = self.queue.pop() {
                self.open(store, &p);
            } else if self.arts.is_empty() {
                if !self.next_pack() {
                    warn_once("[stickers] WARN motivo=\"nenhuma imagem de adesivo abriu\" ação=\"vale a transição comum\"".into());
                    return false;
                }
            } else if let Some(p) = self.sounds.pop() {
                match crate::preload::sound(&p) {
                    Ok(s) => self.clicks.push(s),
                    Err(e) => warn(&p, &e),
                }
            } else {
                self.lay();
                self.set(Phase::Cover);
                break;
            }
        }
        true
    }

    fn open(&mut self, store: &mut dyn TextureStore, path: &Path) {
        let tex = match store.load_image(path, Filter::Linear) {
            Ok(t) => t,
            Err(e) => return warn(path, &e.to_string()),
        };
        self.held.push(tex);
        let xml = path.with_extension("xml");
        let frames: Vec<[f32; 4]> = match xml.is_file().then(|| SparrowAtlas::from_file(&xml)) {
            Some(Ok(a)) => a.frames.iter().filter(|f| !f.rotated).map(|f| [f.x, f.y, f.width, f.height]).collect(),
            Some(Err(e)) => {
                warn(&xml, &e.to_string());
                Vec::new()
            }
            None => Vec::new(),
        };
        let fits = |[x, y, w, h]: &[f32; 4]| *w >= 1.0 && *h >= 1.0 && *x >= 0.0 && *y >= 0.0 && x + w <= tex.w && y + h <= tex.h;
        let mut seen: Vec<[f32; 4]> = Vec::new();
        for f in frames.into_iter().filter(fits) {
            if !seen.contains(&f) {
                seen.push(f);
            }
        }
        seen.truncate(MAX_ARTS);
        if seen.is_empty() {
            self.arts.push(Art { tex, src: None, size: fit(tex.w, tex.h) });
        }
        self.arts.extend(seen.into_iter().map(|s| Art { tex, src: Some(s), size: fit(s[2], s[3]) }));
    }

    /// O `regenStickers` do V-Slice: fileiras de adesivos sobrepostos, em ordem sorteada, e um reto no meio por último.
    fn lay(&mut self) {
        let [w, h] = crate::gfx::LOGICAL_HD;
        let d = &mut self.dice;
        self.list.clear();
        let (mut x, mut y) = (-100.0f32, -100.0f32);
        // Passos do original, encurtados se as figuras forem finas: girado, um adesivo só garante o círculo que cabe nele.
        let thin = |a: &Art| a.size[0].min(a.size[1]);
        let low = self.arts.iter().map(thin).fold(f32::MAX, f32::min);
        while x <= w && self.list.len() < MAX_STICKERS {
            let art = d.below(self.arts.len());
            let at = [x, y];
            x += (self.arts[art].size[0] * 0.5).min(thin(&self.arts[art]) * 0.7).max(8.0);
            if x >= w && y <= h {
                x = -100.0;
                y += d.range(70.0, 120.0).min(low * 0.6).max(8.0);
            }
            self.list.push(Sticker { art, at, angle: d.range(-60.0, 70.0).to_radians(), timing: 0.0, pop: 0.0, scale: 1.0, on: false });
        }
        d.shuffle(&mut self.list);
        let art = d.below(self.arts.len());
        let [sw, sh] = self.arts[art].size;
        self.list.push(Sticker { art, at: [(w - sw) / 2.0, (h - sh) / 2.0], angle: 0.0, timing: 0.0, pop: 0.0, scale: 1.0, on: false });
        let n = self.list.len();
        for (i, s) in self.list.iter_mut().enumerate() {
            s.timing = i as f32 / n as f32 * SPREAD;
            s.pop = s.timing + POP * if i + 1 == n { 2.0 } else { d.below(3) as f32 };
            s.scale = d.range(0.97, 1.02);
        }
    }

    fn advance(&mut self, dt: f32, store: &mut dyn TextureStore) {
        self.waited = 0;
        self.t += dt;
        match self.phase {
            Phase::Idle => {}
            Phase::Loading => {
                if !self.load(store) {
                    self.finish(store);
                }
            }
            Phase::Cover => {
                for s in self.list.iter_mut().filter(|s| !s.on && self.t >= s.timing) {
                    (s.on, self.click) = (true, true);
                }
                if self.t >= SPREAD + 2.0 * POP {
                    self.set(Phase::Held);
                }
            }
            Phase::Held => {
                if self.t >= STUCK {
                    self.set(Phase::Reveal);
                }
            }
            Phase::Reveal => {
                for s in self.list.iter_mut().filter(|s| s.on && self.t >= s.timing) {
                    (s.on, self.click) = (false, true);
                }
                if self.t >= SPREAD {
                    self.finish(store);
                }
            }
        }
    }

    /// Devolve as texturas e esquece tudo.
    fn finish(&mut self, store: &mut dyn TextureStore) {
        for t in self.held.drain(..) {
            store.release(t.id);
        }
        self.arts.clear();
        self.list.clear();
        self.clicks.clear();
        self.packs.clear();
        self.queue.clear();
        self.sounds.clear();
        self.click = false;
        self.set(Phase::Idle);
    }

    /// Ninguém está desenhando: desiste, e devolve as texturas no próximo quadro que vier.
    fn abort(&mut self) {
        self.list.clear();
        self.set(if self.held.is_empty() { Phase::Idle } else { Phase::Reveal });
        self.t = SPREAD;
    }

    fn render(&self, out: &mut RenderList) {
        if self.list.iter().all(|s| !s.on) {
            return;
        }
        out.clip(None);
        out.view(View::screen(out.logical()));
        for s in self.list.iter().filter(|s| s.on) {
            let a = &self.arts[s.art];
            let k = if self.phase == Phase::Cover && self.t < s.pop { 1.0 } else { s.scale };
            let size = a.size.map(|v| v * k);
            let p = SpriteParams { src: a.src, dest_size: Some(size), rotation: s.angle, ..Default::default() };
            out.sprite(a.tex, s.at[0] + (a.size[0] - size[0]) / 2.0, s.at[1] + (a.size[1] - size[1]) / 2.0, 0xFFFF_FFFF, &p, Blend::Alpha);
        }
    }
}

/// O tamanho na tela, com o lado maior dentro de [`SIDE`].
fn fit(w: f32, h: f32) -> [f32; 2] {
    let side = w.max(h).max(1.0);
    let k = side.clamp(SIDE[0], SIDE[1]) / side;
    [w * k, h * k]
}

/// Uma das pastas de estalos, sorteada.
fn click_files(dice: &mut Dice) -> Vec<PathBuf> {
    let Some(dir) = places(&assets::installed_mods()).iter().flat_map(|p| &p.1).find_map(|r| assets::find_case_insensitive(r, SOUNDS_DIR)) else { return Vec::new() };
    let sets = assets::visible_dirs(&dir);
    let mut all = if sets.is_empty() { files(&dir, "ogg") } else { files(&sets[dice.below(sets.len())], "ogg") };
    all.truncate(MAX_CLICKS);
    all
}

/// Há adesivos na tela (ou a caminho).
pub fn active() -> bool {
    ACTIVE.get()
}

/// A tela está sendo coberta ou descoberta por eles: o degradê comum fica de fora.
pub fn covering() -> bool {
    active() && SHOW.with_borrow(|s| matches!(s.phase, Phase::Cover | Phase::Held | Phase::Reveal))
}

/// Por último em cada quadro: anda, carrega ou devolve as texturas, e desenha por cima de `out`. Parada, não faz nada.
pub fn on_frame(out: &mut RenderList, store: &mut dyn TextureStore) {
    if !active() {
        return;
    }
    SHOW.with_borrow_mut(|s| {
        let now = Instant::now();
        // Uma carga demorada não come a animação.
        let dt = s.clock.replace(now).map_or(0.0, |c| (now - c).as_secs_f32().min(0.1));
        s.advance(dt, store);
        s.render(out);
    });
}

/// O estalo deste quadro, para o áudio de quem está na tela.
pub fn take_click() -> Option<StaticSoundData> {
    if !active() {
        return None;
    }
    SHOW.with_borrow_mut(|s| {
        if !std::mem::take(&mut s.click) || s.clicks.is_empty() {
            return None;
        }
        let i = s.dice.below(s.clicks.len());
        Some(s.clicks[i].clone())
    })
}

/// Devolve já o que estiver na placa (fim do jogo, troca de painter).
pub fn release(store: &mut dyn TextureStore) {
    SHOW.with_borrow_mut(|s| s.finish(store));
}

/// Começa a cobrir a tela. `false` = desligada, ou sem pacote nenhum.
fn cover() -> bool {
    let Some(choice) = CHOICE.with_borrow(Clone::clone).filter(|c| c != OFF) else { return false };
    let list = catalog();
    let asked = if choice.is_empty() { SONG.with_borrow(asked) } else { Vec::new() };
    let packs = order(&choice, &asked, &list).into_iter().cloned().collect();
    SHOW.with_borrow_mut(|s| s.start(packs))
}

/// Uma troca de tela que espera a cobertura.
#[derive(Debug)]
pub struct Gate<T>(Option<T>);

impl<T> Default for Gate<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<T> Gate<T> {
    /// Segura `go` e começa a cobrir. Devolve-o na hora se não houver transição.
    pub fn hold(&mut self, go: T) -> Option<T> {
        if !cover() {
            return Some(go);
        }
        self.0 = Some(go);
        None
    }

    /// `None` = nada seguro. `Some(None)` = ainda cobrindo. `Some(Some(go))` = pode ir.
    pub fn poll(&mut self) -> Option<Option<T>> {
        self.0.as_ref()?;
        let go = SHOW.with_borrow_mut(|s| {
            s.waited += 1;
            match s.phase {
                Phase::Held => {
                    s.set(Phase::Reveal);
                    s.clock = None;
                    true
                }
                Phase::Idle | Phase::Reveal => true,
                _ if s.waited > STARVED => {
                    s.abort();
                    true
                }
                _ => false,
            }
        });
        Some(if go { self.0.take() } else { None })
    }
}

/// O nome do pacote escolhido, se ele ainda existe.
pub fn label(choice: &str, list: &[Pack]) -> Option<String> {
    list.iter().find(|p| p.id == choice).map(|p| p.name.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gfx::{GfxError, RenderCmd, TexId, LOGICAL_HD};
    use crate::testing::Tmp;

    /// Uma placa que recusa os arquivos com `ruim` no nome.
    #[derive(Default)]
    struct Card(u32, Vec<u32>);
    impl TextureStore for Card {
        fn load_image(&mut self, p: &Path, _: Filter) -> Result<Tex, GfxError> {
            if p.to_string_lossy().contains("ruim") {
                return Err(GfxError::Size { w: 0, h: 0, reason: "teste" });
            }
            self.0 += 1;
            self.1.push(self.0);
            Ok(Tex { id: TexId(self.0), w: 300.0, h: 260.0 })
        }
        fn upload_rgba(&mut self, w: u32, h: u32, _: &[u8], _: Filter) -> Result<Tex, GfxError> {
            Err(GfxError::Size { w, h, reason: "não usado" })
        }
        fn release(&mut self, id: TexId) {
            self.1.retain(|t| *t != id.0);
        }
    }

    fn sample(tag: &str) -> Tmp {
        Tmp::new(
            &format!("stickers-{tag}"),
            &[
                ("assets/preload/data/stickerpacks/default.json", r#"{"version":"1.0.0","name":"Default","artist":"x","stickers":["transitionSwag/s1/a","shared:transitionSwag/s1/b.png"]}"#),
                ("assets/preload/data/stickerpacks/vazio.json", r#"{"name":"V","stickers":["transitionSwag/s1/sumiu","../../fora"]}"#),
                ("assets/preload/data/stickerpacks/quebrado.json", "{ não"),
                ("assets/preload/data/stickerpacks/outro.json", r#"{"stickers":{"a":["b"]}}"#),
                ("assets/shared/images/transitionSwag/s1/a.png", "x"),
                ("assets/shared/images/transitionSwag/s1/b.png", "x"),
                ("mods/M/pack.json", r#"{"name":"Meu Mod"}"#),
                ("mods/M/data/stickerpacks/default.json", r#"{"name":"Do mod","stickers":["transitionSwag/m/c",3]}"#),
                ("mods/M/images/transitionSwag/m/c.png", "x"),
                ("mods/M/images/transitionSwag/velho/stickers.json", r#"{"name":"Velho","artist":"y","stickers":{"q":["q1","q2"],"w":["w1"]},"stickerPacks":{"all":["q","w"],"so-w":["w"]}}"#),
                ("mods/M/images/transitionSwag/velho/q1.png", "x"),
                ("mods/M/images/transitionSwag/velho/w1.png", "x"),
                ("mods/off/data/stickerpacks/z.json", r#"{"stickers":["transitionSwag/s1/a"]}"#),
                ("modsList.txt", "off|0\nM|1\n"),
                ("skins/solta/data/stickerpacks/minha.json", r#"{"name":"Minha","stickers":["transitionSwag/n/d"]}"#),
                ("skins/solta/images/transitionSwag/n/d.png", "x"),
            ],
        )
    }

    #[test]
    fn finds_both_formats_and_the_strongest_place_wins_an_id() {
        let t = sample("acha");
        let list = discover(&ModManager::discover(&t.0));
        let ids: Vec<(&str, &str, usize)> = list.iter().map(|p| (p.id.as_str(), p.source.as_str(), p.images.len())).collect();
        assert_eq!(ids, [("default", "Meu Mod", 1), ("velho/all", "Meu Mod", 2), ("velho/so-w", "Meu Mod", 1), ("minha", "solta", 1)]);
        assert_eq!((list[0].name.as_str(), list[1].name.as_str()), ("Do mod", "Velho (all)"));
        assert!(discover(&ModManager::discover(t.0.join("nada"))).is_empty());
    }

    #[test]
    fn the_option_goes_around_and_the_order_ends_in_whatever_exists() {
        let t = sample("ordem");
        let list = discover(&ModManager::discover(&t.0));
        let mut at = String::new();
        let mut seen = Vec::new();
        for _ in 0..list.len() + 2 {
            seen.push(at.clone());
            at = shift(&at, 1, &list);
        }
        assert_eq!((at.as_str(), seen[1].as_str(), seen[2].as_str()), ("", OFF, "default"));
        assert_eq!(shift("sumiu", -1, &list), "minha");
        let ids = |c: &str, a: &[&str]| order(c, &a.iter().map(|s| s.to_string()).collect::<Vec<_>>(), &list).iter().map(|p| p.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids("", &["não-há", "minha"])[..2], ["minha", "default"]);
        assert_eq!(ids("velho/all", &["minha"])[0], "velho/all");
        assert_eq!(ids("sumiu", &[])[0], "default");
        assert_eq!(ids("", &[]).len(), list.len());
    }

    fn pack(images: &[&str]) -> Pack {
        Pack { id: "p".into(), name: "P".into(), source: String::new(), images: images.iter().map(|s| s.to_string()).collect(), roots: Arc::new([]) }
    }

    /// Anda até a fase, no máximo 5 s.
    fn run(s: &mut Show, c: &mut Card, to: Phase) {
        for _ in 0..300 {
            if s.phase == to {
                return;
            }
            s.advance(1.0 / 60.0, c);
        }
        panic!("não chegou a {to:?}: {:?}", s.phase);
    }

    fn drawn(s: &Show) -> RenderList {
        let mut out = RenderList::default();
        out.begin(LOGICAL_HD);
        s.render(&mut out);
        out
    }

    #[test]
    fn it_covers_the_whole_screen_then_uncovers_it_and_gives_every_texture_back() {
        let (mut s, mut c) = (Show::default(), Card::default());
        assert!(!s.start(Vec::new()), "sem pacote, a troca é a comum");
        assert!(s.start(vec![pack(&[])]));
        s.queue = vec!["a.png".into(), "ruim.png".into(), "b.png".into()];
        run(&mut s, &mut c, Phase::Cover);
        assert_eq!((c.1.len(), drawn(&s).len()), (2, 0));
        s.advance(SPREAD / 2.0, &mut c);
        let half = s.list.iter().filter(|x| x.on).count();
        assert!(half > 10 && half < s.list.len());
        run(&mut s, &mut c, Phase::Held);
        // Cada ponto da tela, numa grade de 20 px, está embaixo de algum adesivo.
        let out = drawn(&s);
        let quads: Vec<[[f32; 2]; 4]> = out.cmds().iter().filter_map(|c| if let RenderCmd::Quad { pos, .. } = c { Some(*pos) } else { None }).collect();
        let inside = |q: &[[f32; 2]; 4], p: [f32; 2]| {
            let side = |a: [f32; 2], b: [f32; 2]| (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]);
            let s: Vec<f32> = (0..4).map(|i| side(q[i], q[(i + 1) % 4])).collect();
            s.iter().all(|v| *v >= 0.0) || s.iter().all(|v| *v <= 0.0)
        };
        for x in (0..=64).map(|i| i as f32 * 20.0) {
            for y in (0..=36).map(|i| i as f32 * 20.0) {
                assert!(quads.iter().any(|q| inside(q, [x, y])), "buraco em {x},{y}");
            }
        }
        s.set(Phase::Reveal);
        s.advance(SPREAD / 2.0, &mut c);
        assert!(!c.1.is_empty() && drawn(&s).len() < out.len());
        // Outra troca no meio: volta a cobrir com os mesmos.
        assert!(s.start(vec![pack(&["x"])]) && s.phase == Phase::Cover);
        run(&mut s, &mut c, Phase::Held);
        assert!(s.list.iter().all(|x| x.on));
        s.set(Phase::Reveal);
        run(&mut s, &mut c, Phase::Idle);
        assert!(c.1.is_empty() && s.list.is_empty() && drawn(&s).is_empty() && !active());
    }

    #[test]
    fn a_pack_that_does_not_open_gives_way_to_the_next_and_then_to_the_common_fade() {
        let t = Tmp::new("stickers-cede", &[("images/ruim.png", "x"), ("images/bom.png", "x")]);
        let roots: Arc<[PathBuf]> = vec![t.0.clone()].into();
        let of = |i: &str| Pack { roots: roots.clone(), ..pack(&[i]) };
        let (mut s, mut c) = (Show::default(), Card::default());
        s.start(vec![of("ruim"), of("bom")]);
        run(&mut s, &mut c, Phase::Cover);
        assert_eq!(c.1.len(), 1);
        s.finish(&mut c);
        s.start(vec![of("ruim")]);
        run(&mut s, &mut c, Phase::Idle);
        assert!(c.1.is_empty() && !active());
    }

    #[test]
    fn a_gate_waits_for_the_cover_and_never_hangs() {
        // Ninguém leu as opções, ou está desligada: passa na hora.
        let mut g = Gate::default();
        assert_eq!(g.hold(1), Some(1));
        configure(OFF);
        assert_eq!((g.hold(2), g.poll()), (Some(2), None));
        let begin = |g: &mut Gate<i32>, n| {
            SHOW.with_borrow_mut(|s| {
                s.start(vec![pack(&[])]);
                s.queue = vec!["a.png".into()];
            });
            g.0 = Some(n);
        };
        // Sem quem desenhe, o pedido passa sozinho.
        begin(&mut g, 3);
        let n = (0..100).take_while(|_| g.poll() == Some(None)).count();
        assert_eq!((n, g.poll(), active()), (usize::from(STARVED), None, false));
        // Com quem desenhe, só depois de coberta; e a volta devolve tudo.
        let mut c = Card::default();
        begin(&mut g, 4);
        assert_eq!(g.poll(), Some(None));
        SHOW.with_borrow_mut(|s| run(s, &mut c, Phase::Held));
        assert!(covering());
        assert_eq!((g.poll(), g.poll()), (Some(Some(4)), None));
        SHOW.with_borrow_mut(|s| run(s, &mut c, Phase::Idle));
        assert!(c.1.is_empty() && !active());
        // Quem segurava o pedido sumiu: a tela não fica coberta para sempre.
        begin(&mut g, 5);
        SHOW.with_borrow_mut(|s| {
            run(s, &mut c, Phase::Held);
            s.advance(STUCK, &mut c);
            run(s, &mut c, Phase::Idle);
        });
        assert!(c.1.is_empty());
    }

    #[test]
    fn a_sheet_gives_one_sticker_for_each_frame() {
        let xml = r#"<TextureAtlas><SubTexture name="a0000" x="0" y="0" width="100" height="90"/><SubTexture name="a0001" x="0" y="0" width="100" height="90"/>
            <SubTexture name="b0000" x="100" y="0" width="60" height="60"/><SubTexture name="fora0000" x="290" y="0" width="60" height="60"/></TextureAtlas>"#;
        let t = Tmp::new("stickers-folha", &[("f.png", "x"), ("f.xml", xml)]);
        let (mut s, mut c) = (Show::default(), Card::default());
        s.open(&mut c, &t.0.join("f.png"));
        assert_eq!(s.arts.iter().map(|a| a.src).collect::<Vec<_>>(), [Some([0.0, 0.0, 100.0, 90.0]), Some([100.0, 0.0, 60.0, 60.0])]);
        assert_eq!(s.arts[1].size, [180.0, 180.0], "pequeno demais para cobrir: cresce");
        s.finish(&mut c);
        assert!(c.1.is_empty());
    }
}
