//! Os menus próprios de um mod: abrir, comprar, tocar, voltar, e o que acontece quando falta uma peça. Um teste só: a cwd e os mods são
//! do processo. Com o Codename Lullaby em `mods/`, as telas dele também são abertas.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use moonlua_engine::assets::ModOwner;
use moonlua_engine::audio::MenuAudio;
use moonlua_engine::gfx::{Filter, FontId, GfxError, RenderCmd, RenderList, Tex, TexId, TextMetrics, TextureStore};
use moonlua_engine::host_flow::{FlowAction, HostScreen, MenuFlow};
use moonlua_engine::menu::{MenuContext, MenuInput};
use moonlua_engine::mod_hub::data::{song_finished, Book, Content, Unlock};
use moonlua_engine::mod_hub::{HubAction, ModHub, Page};

const REAL: &str = "mods/codename-lullaby-v1-0";

#[derive(Default)]
struct Store {
    next: u32,
    live: HashSet<u32>,
    bad: u32,
    biggest: u64,
}

fn side(b: &[u8], i: usize) -> u32 {
    u32::from_be_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

impl TextureStore for Store {
    fn load_image(&mut self, path: &Path, f: Filter) -> Result<Tex, GfxError> {
        let none = GfxError::Size { w: 0, h: 0, reason: "não abre" };
        let Some((w, h)) = std::fs::read(path).ok().filter(|b| b.starts_with(b"\x89PNG")).map(|b| (side(&b, 16), side(&b, 20))) else { return Err(none) };
        self.upload_rgba(w, h, &[], f)
    }
    fn upload_rgba(&mut self, w: u32, h: u32, _: &[u8], _: Filter) -> Result<Tex, GfxError> {
        self.next += 1;
        self.live.insert(self.next);
        self.biggest = self.biggest.max(u64::from(w) * u64::from(h) * 4);
        Ok(Tex { id: TexId(self.next), w: w as f32, h: h as f32 })
    }
    fn release(&mut self, id: TexId) {
        self.bad += u32::from(!self.live.remove(&id.0));
    }
}

struct Mono;
impl TextMetrics for Mono {
    fn measure(&self, _: FontId, size: f32, s: &str) -> f32 {
        s.chars().count() as f32 * size * 0.5
    }
}

fn write(rel: &str, body: impl AsRef<[u8]>) {
    std::fs::create_dir_all(Path::new(rel).parent().expect("pai")).expect("pasta");
    std::fs::write(rel, body).expect("arquivo");
}

fn png(rel: &str) {
    std::fs::create_dir_all(Path::new(rel).parent().expect("pai")).expect("pasta");
    macroquad::texture::Image::gen_image_color(32, 32, macroquad::color::RED).export_png(rel);
}

fn key(f: impl FnOnce(&mut MenuInput)) -> MenuInput {
    let mut i = MenuInput::default();
    f(&mut i);
    i
}

const UP: fn(&mut MenuInput) = |i| i.up = true;
const DOWN: fn(&mut MenuInput) = |i| i.down = true;
const RIGHT: fn(&mut MenuInput) = |i| i.right = true;
const OK: fn(&mut MenuInput) = |i| i.accept = true;
const BACK: fn(&mut MenuInput) = |i| i.back = true;
const HUB: fn(&mut MenuInput) = |i| i.text.typed.push('m');

const SCREENS: &str = r#"{"title": "Mod", "difficulty": "hard", "earn": 100, "back": "nada",
  "weeks": {"folder": "data/weeks", "art": {"image": "semanas/{}"}, "list": [{"id": "um", "name": "Um", "owned": true}, {"id": "dois", "name": "Dois", "after": "fim"}, {"id": "oculta", "hidden": true}]},
  "shop": {"items": "data/itens", "lines": "data/falas.json", "art": {"image": "itens/{}"}, "gifts": {"2caro": {"weeks": ["dois"]}}},
  "songs": {"list": "data/lista.txt", "art": {"image": "capas/{}"}},
  "dex": {"folder": "images/fichas", "songs": {"1": "fim"}}}"#;

fn item(name: &str, price: i64, song: &str) -> String {
    format!(r#"{{"itemDetail": {{"name": "{name}", "price": {price}, "animName": "", "songUnlock": "{song}", "songDescription": "leva"}}}}"#)
}

/// Desenha a tela e confere que nada aponta para uma textura que já saiu.
fn draw(hub: &mut ModHub, store: &mut Store) -> usize {
    // O recorte é feito noutra thread.
    for _ in 0..3000 {
        hub.sync(store);
        if !hub.loading() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    hub.sync(store);
    let mut out = RenderList::default();
    hub.render(&mut out, &Mono);
    let used: Vec<TexId> = out.cmds().iter().filter_map(|c| if let RenderCmd::Quad { tex, .. } = c { Some(*tex) } else { None }).filter(|t| *t != TexId::WHITE).collect();
    assert!(used.iter().all(|t| store.live.contains(&t.0)));
    used.len()
}

fn the_real_one(ctx: &mut MenuContext) {
    let root = PathBuf::from(REAL);
    let Some(content) = Content::load(&root) else { return eprintln!("sem o pacote em {REAL}: só o mod de mentira") };
    assert_eq!((content.weeks.len(), content.items.len(), content.songs.len(), content.entries.len()), (3, 10, 18, 24));
    assert!(content.entries.iter().enumerate().all(|(i, e)| e.number as usize == i + 1 && e.song.is_some()));
    let all = content.songs.iter().map(|s| (s.0.clone(), Unlock::Open)).collect();
    let weeks = content.weeks.iter().map(|w| w.rule.id.clone()).collect();
    assert!(content.songs.iter().all(|s| content.song_dir(&s.0).is_some()), "toda música da lista existe");
    let book = Book { money: 700, songs: all, weeks, ..Default::default() };
    let mut hub = ModHub::detached(content, book);
    let mut store = Store::default();
    let mut peak = 0;
    let mut go = |hub: &mut ModHub, f: fn(&mut MenuInput)| hub.update(&key(f), 0.1, ctx);
    for (n, page) in [Page::Weeks, Page::Shop, Page::Songs, Page::Dex].into_iter().enumerate() {
        go(&mut hub, OK);
        assert_eq!(hub.page(), page);
        if page == Page::Shop {
            assert!(draw(&mut hub, &mut store) > 0, "o vendedor");
            go(&mut hub, OK);
        }
        let rows = [3, 10, 18, 24][n];
        for i in 0..rows {
            assert!(draw(&mut hub, &mut store) > 0, "{page:?} {i}");
            peak = peak.max(hub.bytes());
            go(&mut hub, if page == Page::Shop { RIGHT } else { DOWN });
        }
        while hub.page() != Page::Home {
            go(&mut hub, BACK);
        }
        go(&mut hub, DOWN);
    }
    hub.release(&mut store);
    assert_eq!((store.live.len(), store.bad), (0, 0));
    assert!(peak <= 60 << 20 && store.biggest <= 24 << 20, "pico {} MB, maior textura {} MB", peak >> 20, store.biggest >> 20);
    eprintln!("menus do Codename Lullaby: pico {} MB, maior textura {} MB", peak >> 20, store.biggest >> 20);
}

#[test]
fn a_mod_menu_opens_sells_plays_and_never_takes_the_engine_down() {
    let mut ctx = MenuContext::new(MenuAudio::silent());
    the_real_one(&mut ctx);

    let root = std::env::temp_dir().join(format!("moonlua-hub-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("raiz");
    // SAFETY: único teste deste binário, e nenhuma thread dele lê o ambiente agora.
    unsafe { std::env::set_var("MOONLUA_CONFIG_DIR", root.join("cfg")) };
    std::env::set_current_dir(&root).expect("cwd");
    write("mods/m/data/config/modpack.ini", "[Common]\nNAME=\"m\"\n");
    write("mods/.overlay/m/data/screens.json", SCREENS);
    write("mods/m/data/weeks/um.xml", "<week name=\"Um\"><song>comeco</song><song>fim</song></week>");
    write("mods/m/data/weeks/dois.xml", "<week name=\"Dois\"><song>extra</song></week>");
    write("mods/m/data/weeks/oculta.xml", "<week name=\"Oculta\"><song>sumida</song></week>");
    write("mods/m/data/itens/1disco.json", item("Disco", 60, "extra"));
    write("mods/m/data/itens/2caro.json", item("Caro", 5000, ""));
    write("mods/m/data/itens/3quebrado.json", "{ cortado");
    write("mods/m/data/falas.json", r#"{"shopLines": {"idleLines": ["oi"], "buyLines": ["o que vai ser"], "poorLines": ["sem dinheiro"]}}"#);
    write("mods/m/data/lista.txt", "comeco\nfim\nextra\n");
    write("mods/m/images/fichas/Um/info.json", r#"{"info": {"name": "Um", "dex": 1, "height": "1", "weight": "2", "offset": {"x": 1, "y": 2}, "scale": 1, "tagline": "o um", "desc": "texto"}}"#);
    png("mods/m/images/fichas/Um/char.png");
    png("mods/m/images/semanas/um.png");
    for s in ["comeco", "fim", "extra"] {
        write(&format!("mods/m/songs/{s}/meta.json"), r#"{"bpm": 100}"#);
        write(&format!("mods/m/songs/{s}/charts/hard.json"), r#"{"codenameChart": true, "strumLines": [], "events": []}"#);
    }

    let mut store = Store::default();
    let mut flow = MenuFlow::load_with(&mut store, PathBuf::from("songs"));
    flow.persist = false;
    let loaded = store.live.len();
    flow.enter(HostScreen::Mods, &mut ctx);
    let mut go = |flow: &mut MenuFlow, f: fn(&mut MenuInput)| flow.step(&key(f), 0.016, &mut ctx, false);

    // Desligado, o mod não abre os menus dele.
    go(&mut flow, OK);
    go(&mut flow, HUB);
    assert!(flow.mods.hub().is_none());
    go(&mut flow, OK);
    go(&mut flow, HUB);
    assert_eq!(flow.mods.hub().map(ModHub::page), Some(Page::Home));

    // Loja: sem dinheiro nada muda, e o item estragado não está na vitrine.
    go(&mut flow, DOWN);
    go(&mut flow, OK);
    go(&mut flow, OK);
    let hub = flow.mods.hub().expect("aberto");
    assert_eq!((hub.page(), hub.content().items.len(), hub.book().money), (Page::Shop, 2, 0));
    go(&mut flow, OK);
    go(&mut flow, OK);
    assert!(!flow.mods.hub().expect("aberto").book().has_song("extra"));
    go(&mut flow, BACK);
    go(&mut flow, BACK);

    // A semana aberta.
    go(&mut flow, UP);
    go(&mut flow, OK);
    assert_eq!(flow.mods.hub().map(ModHub::page), Some(Page::Weeks));
    go(&mut flow, OK);
    let mut start = FlowAction::Stay;
    for _ in 0..200 {
        start = go(&mut flow, |_| {});
        if start != FlowAction::Stay {
            break;
        }
    }
    let FlowAction::StartWeek { week_id, songs, .. } = start else { panic!("{start:?}") };
    assert_eq!((week_id.as_str(), songs.len()), ("um", 2));

    // Uma música terminada rende, abre-se na lista e dá a semana seguinte; os menus veem isso quando voltam.
    let song = &moonlua_engine::assets::find_song_dir(&moonlua_engine::assets::songs_dir(), "fim");
    assert_eq!(song_finished(song, 0.9), Some(90));
    assert_eq!(song_finished(Path::new("songs/base"), 1.0), None, "a base não tem loja");
    // De volta da partida: a mesma tela, com o progresso novo.
    assert!(flow.mods.resume_hub());
    flow.enter(HostScreen::Mods, &mut ctx);
    let hub = flow.mods.hub().expect("retomado");
    assert_eq!((hub.page(), hub.book().money, hub.book().has_song("fim"), hub.book().weeks.contains("dois")), (Page::Weeks, 90, true, true));
    assert!(!flow.mods.resume_hub(), "só uma vez");
    let mut go = |flow: &mut MenuFlow, f: fn(&mut MenuInput)| flow.step(&key(f), 0.016, &mut ctx, false);

    // Agora dá para comprar; e fica gravado.
    go(&mut flow, BACK);
    for f in [DOWN, OK, OK, OK, OK] {
        go(&mut flow, f);
    }
    let book = flow.mods.hub().expect("aberto").book().clone();
    assert_eq!((book.money, book.has_song("extra")), (30, true));
    go(&mut flow, OK);
    go(&mut flow, OK);
    assert_eq!(flow.mods.hub().expect("aberto").book().money, 30, "o que já é seu não se paga de novo");

    // Uma música só, pela lista: trancada não abre.
    for f in [BACK, BACK, DOWN, OK] {
        go(&mut flow, f);
    }
    assert_eq!(flow.mods.hub().map(|h| (h.page(), h.selected())), Some((Page::Songs, 0)));
    go(&mut flow, OK);
    assert!((0..100).all(|_| go(&mut flow, |_| {}) == FlowAction::Stay), "`comeco` ainda está trancada");
    go(&mut flow, DOWN);
    go(&mut flow, OK);
    let mut dir = None;
    for _ in 0..200 {
        if let FlowAction::StartSong { dir: d, .. } = go(&mut flow, |_| {}) {
            dir = Some(d);
            break;
        }
    }
    assert!(dir.is_some_and(|d| d.ends_with("songs/fim")));

    // Sair dos menus do mod cai no menu de mods, e dele no principal.
    flow.mods.resume_hub();
    flow.enter(HostScreen::Mods, &mut ctx);
    let mut go = |flow: &mut MenuFlow, f: fn(&mut MenuInput)| flow.step(&key(f), 0.016, &mut ctx, false);
    go(&mut flow, BACK);
    assert_eq!(flow.mods.hub().map(ModHub::page), Some(Page::Home));
    go(&mut flow, BACK);
    assert!(flow.mods.hub().is_none() && flow.screen == HostScreen::Mods);
    go(&mut flow, BACK);
    assert_eq!(flow.screen, HostScreen::MainMenu);
    assert!(store.live.len() >= loaded);

    // Outra sessão lê o mesmo progresso; sem as imagens, cada tela ainda se desenha.
    let owner = ModOwner { dir: "./mods/m".into(), folder: "m".into(), name: "m".into(), gb_id: None };
    let mut hub = ModHub::open(&owner).expect("abre");
    assert_eq!((hub.book().money, hub.book().has_song("extra")), (30, true));
    let mut store = Store::default();
    for (n, page) in [Page::Weeks, Page::Shop, Page::Songs, Page::Dex].into_iter().enumerate() {
        for _ in 0..n {
            hub.update(&key(DOWN), 0.1, &mut ctx);
        }
        hub.update(&key(OK), 0.1, &mut ctx);
        assert_eq!(hub.page(), page);
        draw(&mut hub, &mut store);
        if page == Page::Dex {
            hub.update(&key(OK), 0.1, &mut ctx);
            assert!(draw(&mut hub, &mut store) > 0, "a ficha aberta");
            hub.update(&key(BACK), 0.1, &mut ctx);
        }
        hub.update(&key(BACK), 0.1, &mut ctx);
        assert_eq!(hub.page(), Page::Home);
        for _ in 0..n {
            hub.update(&key(UP), 0.1, &mut ctx);
        }
    }
    assert_eq!(hub.update(&key(BACK), 0.1, &mut ctx), HubAction::Close);
    hub.release(&mut store);
    assert_eq!((store.live.len(), store.bad), (0, 0));

    // Progresso estragado: vale a cópia de segurança; sem ela, começa do zero. `screens.json` estragado: o mod fica sem menu, e a engine segue.
    write("cfg/mod-progress.json", "{ cortado");
    assert_eq!(ModHub::open(&owner).map(|h| h.book().money), Some(30));
    write("mods/.overlay/m/data/screens.json", "{ cortado");
    assert!(ModHub::open(&owner).is_none());
    flow.enter(HostScreen::Mods, &mut ctx);
    flow.step(&key(HUB), 0.016, &mut ctx, false);
    assert!(flow.mods.hub().is_none() && flow.screen == HostScreen::Mods);
    write("mods/.overlay/m/data/screens.json", "{}");
    assert!(ModHub::open(&owner).is_none_or(|h| h.page() == Page::Home));

    let _ = std::env::set_current_dir(std::env::temp_dir());
    let _ = std::fs::remove_dir_all(root);
}
