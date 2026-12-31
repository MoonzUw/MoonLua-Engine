//! O mapa, o encontro com o vendedor, a venda de itens, a regra das fichas e a volta de uma música no build macroquad, num mod de mentira. Um
//! teste só: a cwd e os mods são do processo. Com o Codename Lullaby em `mods/`, o mapa dele também é percorrido.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use moonlua_engine::assets::ModOwner;
use moonlua_engine::audio::MenuAudio;
use moonlua_engine::gfx::{Filter, FontId, GfxError, RenderCmd, RenderList, Tex, TexId, TextMetrics, TextureStore};
use moonlua_engine::menu::{MainMenuState, MenuContext, MenuInput, Transition};
use moonlua_engine::mod_hub::data::{song_finished, Book, Content};
use moonlua_engine::mod_hub::{HubAction, ModHub, Page};
use moonlua_engine::mods_menu::ModsState;
use moonlua_engine::settings::SaveData;
use moonlua_engine::story::StoryMenuState;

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

const DOWN: fn(&mut MenuInput) = |i| i.down = true;
const RIGHT: fn(&mut MenuInput) = |i| i.right = true;
const OK: fn(&mut MenuInput) = |i| i.accept = true;
const BACK: fn(&mut MenuInput) = |i| i.back = true;
const HUB: fn(&mut MenuInput) = |i| i.text.typed.push('m');

const LEFT: fn(&mut MenuInput) = |i| i.left = true;
const NONE: fn(&mut MenuInput) = |_| {};

const SCREENS: &str = r#"{"title": "Mod", "difficulty": "hard", "earn": 100,
  "weeks": {"folder": "data/weeks", "list": [{"id": "um", "name": "Um", "owned": true}, {"id": "dois", "name": "Dois"}, {"id": "oculta", "hidden": true}]},
  "shop": {"items": "data/itens", "lines": "data/falas.json", "sell": {"rate": 0.5}},
  "songs": {"list": "data/lista.txt"},
  "dex": {"folder": "images/fichas", "songs": {"1": "extra"}, "reveal": "finish"},
  "encounter": {"name": "Vendedor", "after": "fim", "lines": ["Ola", "Quer um jogo?"], "yes": "Boa sorte.", "no": "Pena.", "gift": {"weeks": ["dois"]}},
  "map": {"image": "mapa", "start": [2, 2], "speed": 5, "walls": [[0, 0, 9, 1]],
    "spots": [{"at": [4, 2, 1, 1], "step": true, "open": "weeks"}, {"at": [2, 4, 1, 1], "text": "Uma placa"}, {"at": [1, 2, 1, 1], "open": "shop"},
              {"at": [3, 1, 1, 1], "step": true, "week": "oculta", "wait": 2}, {"at": [2, 1, 1, 1], "step": true, "open": "talk"}]}}"#;

fn draw(hub: &mut ModHub, store: &mut Store) -> usize {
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

/// Leva o cursor da lista de telas até `page` e a abre.
fn open(hub: &mut ModHub, page: Page, ctx: &mut MenuContext) {
    while hub.page() != Page::Home {
        hub.update(&key(BACK), 0.1, ctx);
    }
    for _ in 0..8 {
        hub.update(&key(OK), 0.1, ctx);
        if hub.page() == page {
            return;
        }
        // Em "Voltar", nada abre.
        while hub.page() != Page::Home {
            hub.update(&key(BACK), 0.1, ctx);
        }
        hub.update(&key(DOWN), 0.1, ctx);
    }
    panic!("não achei {page:?}");
}

/// Os passos (cima, baixo, esquerda, direita) do começo do mapa até esbarrar em `goal`, sem pisar em nada que abra outra tela.
fn way_to(map: &moonlua_engine::mod_hub::map::Map, goal: [i32; 2]) -> Option<Vec<usize>> {
    let mut seen = HashSet::from([map.start]);
    let mut queue = std::collections::VecDeque::from([(map.start, Vec::new())]);
    while let Some((p, way)) = queue.pop_front() {
        for (i, d) in [[0, -1], [0, 1], [-1, 0], [1, 0]].into_iter().enumerate() {
            let next = [p[0] + d[0], p[1] + d[1]];
            let way: Vec<usize> = way.iter().copied().chain([i]).collect();
            if next == goal {
                return Some(way);
            }
            if !map.blocked(next) && seen.len() < 5000 && seen.insert(next) {
                queue.push_back((next, way));
            }
        }
    }
    None
}

/// O mapa do pacote de verdade: do começo até a loja, a placa e a ponte.
fn the_real_map(ctx: &mut MenuContext) {
    let Some(content) = Content::load(&PathBuf::from(REAL)) else { return eprintln!("sem o pacote em {REAL}: só o mod de mentira") };
    let map = content.file.map.clone().expect("mapa");
    let guy = content.file.encounter.clone().expect("vendedor de cartuchos");
    for i in [&map.image, &map.under, &map.panel, &map.hero.image, &guy.art.image, &guy.asking.image, &guy.panel] {
        assert!(content.find(&format!("images/{i}.png")).is_some(), "{i}");
    }
    assert!([&map.spots[1].sound, &guy.yes_sound, &guy.no_sound].iter().all(|s| content.find(&format!("sounds/{s}.ogg")).is_some()));
    assert!(!map.blocked(map.start));
    let mut book = Book::default();
    book.weeks.insert("HypnoWeek".into());
    let mut hub = ModHub::detached(content.clone(), book.clone());
    let mut store = Store::default();
    open(&mut hub, Page::Map, ctx);
    assert!(draw(&mut hub, &mut store) > 100, "o mar em volta, a ilha e quem anda");
    let mut hold = |hub: &mut ModHub, way: usize, steps: usize| {
        for _ in 0..steps {
            hub.update(&key(|i| i.held[way] = true), 0.25, ctx);
        }
        hub.standing()
    };
    // Para o norte, pela ponte: a primeira semana.
    assert_eq!(hold(&mut hub, 2, 1), [11, 9]);
    hold(&mut hub, 0, 9);
    assert_eq!(hub.page(), Page::Weeks);
    hub.update(&key(BACK), 0.1, ctx);
    assert_eq!((hub.page(), hub.standing()), (Page::Map, [11, 4]), "volta para antes da ponte");
    assert!(draw(&mut hub, &mut store) > 100);
    hub.release(&mut store);
    // As casas de créditos e de opções: dá para chegar à porta delas, e ela abre o que diz.
    for (door, page) in [("credits", Some(Page::Credits)), ("options", None)] {
        let at = map.spots.iter().find(|s| s.open == door).expect(door).at;
        let mut hub = ModHub::detached(content.clone(), book.clone());
        open(&mut hub, Page::Map, ctx);
        let way = way_to(&map, [at[0], at[1]]).unwrap_or_else(|| panic!("sem caminho até {door}"));
        for step in way {
            hub.update(&key(|i| i.held[step] = true), 0.25, ctx);
            hub.update(&key(NONE), 0.25, ctx);
        }
        let mut opened = hub.update(&key(OK), 0.1, ctx);
        for _ in 0..20 {
            if matches!(opened, HubAction::Start(_)) {
                break;
            }
            opened = hub.update(&key(NONE), 0.1, ctx);
        }
        match page {
            Some(p) => assert_eq!((hub.page(), hub.content().credits.len() > 10), (p, true)),
            None => assert!(matches!(opened, HubAction::Start(Transition::Options)), "{:?}", hub.standing()),
        }
        hub.release(&mut store);
    }
    // Quem termina a música do encontro o vê ao voltar.
    let mut book = Book::default();
    book.finish(&content.file, &guy.after, 1.0);
    let mut hub = ModHub::detached(content, book);
    assert_eq!((hub.page(), hub.said()), (Page::Talk, guy.lines[0].as_str()));
    assert!(draw(&mut hub, &mut store) > 0);
    hub.release(&mut store);
    assert_eq!(store.bad, 0);
}

#[test]
fn the_map_the_visitor_the_sale_and_the_way_back() {
    let mut ctx = MenuContext::new(MenuAudio::silent());
    the_real_map(&mut ctx);

    let root = std::env::temp_dir().join(format!("moonlua-hub-map-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("raiz");
    // SAFETY: único teste deste binário, e nenhuma thread dele lê o ambiente agora.
    unsafe { std::env::set_var("MOONLUA_CONFIG_DIR", root.join("cfg")) };
    std::env::set_current_dir(&root).expect("cwd");
    write("mods/m/data/config/modpack.ini", "[Common]\nNAME=\"m\"\n");
    write("mods/.overlay/m/data/screens.json", SCREENS);
    for (w, s) in [("um", "fim"), ("dois", "outra"), ("oculta", "sumida")] {
        write(&format!("mods/m/data/weeks/{w}.xml"), format!("<week name=\"{w}\"><song>{s}</song></week>"));
        write(&format!("mods/m/songs/{s}/meta.json"), r#"{"bpm": 100}"#);
        write(&format!("mods/m/songs/{s}/charts/hard.json"), r#"{"codenameChart": true, "strumLines": [], "events": []}"#);
    }
    write("mods/m/songs/extra/meta.json", r#"{"bpm": 100}"#);
    write("mods/m/songs/extra/charts/hard.json", r#"{"codenameChart": true, "strumLines": [], "events": []}"#);
    write("mods/m/data/itens/1disco.json", r#"{"itemDetail": {"name": "Disco", "price": 60, "songUnlock": "extra", "songDescription": "leva"}}"#);
    write("mods/m/data/falas.json", r#"{"shopLines": {"idleLines": ["oi"], "buyLines": ["o que vai ser"], "sellLines": ["vende o que?"]}}"#);
    write("mods/m/data/lista.txt", "fim\nextra\n");
    write("mods/m/images/fichas/Um/info.json", r#"{"info": {"name": "Um", "dex": 1}}"#);
    png("mods/m/images/fichas/Um/char.png");
    png("mods/m/images/mapa.png");

    let owner = ModOwner { dir: "./mods/m".into(), folder: "m".into(), name: "m".into(), gb_id: None };
    let mut store = Store::default();
    let mut hub = ModHub::open(&owner).expect("abre");
    assert_eq!(hub.page(), Page::Home, "ninguém espera por ele ainda");

    // Loja: nada comprado, nada a vender.
    open(&mut hub, Page::Shop, &mut ctx);
    let mut go = |hub: &mut ModHub, f: fn(&mut MenuInput)| hub.update(&key(f), 0.1, &mut ctx);
    go(&mut hub, DOWN);
    go(&mut hub, OK);
    go(&mut hub, BACK);
    assert_eq!(hub.page(), Page::Home, "a vitrine de venda nem abriu");

    // Terminada a música dele, o vendedor aparece na volta, uma vez; recusado, fica na lista.
    let songs = |s: &str| moonlua_engine::assets::find_song_dir(&moonlua_engine::assets::songs_dir(), s);
    assert_eq!(song_finished(&songs("fim"), 1.0), Some(100));
    hub.refresh();
    assert_eq!((hub.page(), hub.said()), (Page::Talk, "Ola"));
    draw(&mut hub, &mut store);
    let mut go = |hub: &mut ModHub, f: fn(&mut MenuInput)| hub.update(&key(f), 0.1, &mut ctx);
    // O primeiro Enter mostra a fala inteira; o segundo passa.
    go(&mut hub, OK);
    go(&mut hub, OK);
    assert_eq!(hub.said(), "Quer um jogo?");
    go(&mut hub, OK);
    go(&mut hub, RIGHT);
    go(&mut hub, OK);
    assert_eq!((hub.said(), hub.book().met, hub.book().weeks.contains("dois")), ("Pena.", true, false));
    draw(&mut hub, &mut store);
    go(&mut hub, OK);
    go(&mut hub, OK);
    assert_eq!(hub.page(), Page::Home);
    hub.refresh();
    assert_eq!(hub.page(), Page::Home, "não insiste");
    // Pelo mapa: um passo para cima, até ele.
    open(&mut hub, Page::Map, &mut ctx);
    assert!(draw(&mut hub, &mut store) > 0);
    let mut hold = |hub: &mut ModHub, way: usize, dt: f32| hub.update(&key(|i| i.held[way] = true), dt, &mut ctx);
    hold(&mut hub, 0, 0.3);
    assert_eq!(hub.page(), Page::Talk);
    let mut go = |hub: &mut ModHub, f: fn(&mut MenuInput)| hub.update(&key(f), 0.1, &mut ctx);
    for f in [OK, OK, OK, OK, OK, OK] {
        go(&mut hub, f);
    }
    assert!(hub.book().weeks.contains("dois") && hub.page() == Page::Weeks, "aceito, mostra o que ganhou");
    go(&mut hub, BACK);
    assert_eq!((hub.page(), hub.standing()), (Page::Map, [2, 2]));
    // Já deu o que tinha: o lugar fica vazio.
    let mut hold = |hub: &mut ModHub, way: usize, dt: f32| hub.update(&key(|i| i.held[way] = true), dt, &mut ctx);
    hold(&mut hub, 0, 0.3);
    assert_eq!((hub.page(), hub.standing()), (Page::Map, [2, 2]));

    // A loja fica à esquerda: a parede responde ao confirmar de frente.
    let mut go = |hub: &mut ModHub, f: fn(&mut MenuInput)| hub.update(&key(f), 0.1, &mut ctx);
    go(&mut hub, NONE);
    go(&mut hub, LEFT);
    go(&mut hub, OK);
    assert_eq!(hub.page(), Page::Shop);
    // Compra por 60 e revende por 30; a música volta a ficar trancada e a ficha dela nunca abriu.
    for f in [OK, OK, OK] {
        go(&mut hub, f);
    }
    assert_eq!((hub.book().money, hub.book().has_song("extra")), (40, true));
    let rule = hub.content().file.dex.as_ref().map(|d| d.reveal).unwrap_or_default();
    assert!(!hub.book().reveals(rule, Some("extra")), "comprar não revela a ficha");
    for f in [BACK, DOWN, OK] {
        go(&mut hub, f);
    }
    assert_eq!(hub.said(), "vende o que?");
    draw(&mut hub, &mut store);
    for f in [OK, OK] {
        go(&mut hub, f);
    }
    assert_eq!((hub.book().money, hub.book().has_song("extra")), (70, false));
    for f in [OK, OK] {
        go(&mut hub, f);
    }
    assert_eq!(hub.book().money, 70, "só uma vez");
    for f in [BACK, BACK] {
        go(&mut hub, f);
    }
    assert_eq!(hub.page(), Page::Map, "aberta pelo mapa, a loja volta para ele");
    // A placa.
    go(&mut hub, |i| i.held[1] = true);
    for _ in 0..5 {
        go(&mut hub, |i| i.held[1] = true);
    }
    go(&mut hub, OK);
    assert_eq!((hub.said(), hub.standing()), ("Uma placa", [2, 3]));
    draw(&mut hub, &mut store);
    go(&mut hub, OK);
    go(&mut hub, OK);
    go(&mut hub, BACK);
    assert_eq!(hub.page(), Page::Home);

    // Terminar a música revela a ficha, e o que se ganhou jogando não se perde.
    song_finished(&songs("extra"), 0.5);
    hub.refresh();
    assert!(hub.book().reveals(rule, Some("extra")));
    open(&mut hub, Page::Dex, &mut ctx);
    hub.update(&key(OK), 0.1, &mut ctx);
    assert!(draw(&mut hub, &mut store) > 0);
    hub.release(&mut store);
    assert_eq!((store.live.len(), store.bad), (0, 0));

    // O build macroquad: a música sai do menu de mods, acaba no Story (ou no Results, ou no Select), e a volta cai na mesma tela.
    let mut mods = ModsState::load_with(&mut store);
    mods.on_enter(&mut ctx);
    let mut story = StoryMenuState::new(Vec::new(), PathBuf::from("songs"));
    let mut main = MainMenuState::empty();
    let save = SaveData::default();
    assert_eq!(story.update(&key(NONE), 0.1, &mut ctx, false, &save), Transition::Stay, "sem música de mod, nada muda");
    let start = |mods: &mut ModsState, ctx: &mut MenuContext| {
        for f in [OK, NONE] {
            mods.update(&key(f), 0.1, ctx);
        }
        (0..100).map(|_| mods.update(&key(NONE), 0.1, ctx)).find(|t| *t != Transition::Stay).expect("começa")
    };
    mods.update(&key(HUB), 0.1, &mut ctx);
    for f in [DOWN, DOWN, OK] {
        mods.update(&key(f), 0.1, &mut ctx);
    }
    assert_eq!(mods.hub().map(ModHub::page), Some(Page::Songs));
    assert!(matches!(start(&mut mods, &mut ctx), Transition::StartSong { .. }));
    assert_eq!(main.update(&key(NONE), 0.1, &mut ctx), Transition::Stay, "a música ainda toca");
    assert_eq!(story.update(&key(NONE), 0.1, &mut ctx, false, &save), Transition::Mods);
    // Se a volta passar pelo menu principal, ele a leva adiante.
    assert_eq!(main.update(&key(NONE), 0.1, &mut ctx), Transition::Mods);
    mods.on_enter(&mut ctx);
    assert_eq!(mods.hub().map(ModHub::page), Some(Page::Songs));
    assert_eq!((main.update(&key(NONE), 0.1, &mut ctx), story.update(&key(NONE), 0.1, &mut ctx, false, &save)), (Transition::Stay, Transition::Stay), "só uma vez");
    // Os menus recarregaram durante a música (outros mods ligados): abre de novo no mesmo lugar.
    start(&mut mods, &mut ctx);
    assert_eq!(story.update(&key(NONE), 0.1, &mut ctx, false, &save), Transition::Mods);
    let mut other = ModsState::load_with(&mut store);
    other.on_enter(&mut ctx);
    assert_eq!(other.hub().map(|h| (h.page(), h.selected())), Some((Page::Songs, 0)));
    // Sem o mod, sobra o menu de mods.
    start(&mut other, &mut ctx);
    story.update(&key(NONE), 0.1, &mut ctx, false, &save);
    std::fs::rename("mods/m", "guardado").expect("tira o mod");
    let mut gone = ModsState::load_with(&mut store);
    gone.on_enter(&mut ctx);
    assert!(gone.hub().is_none());
    std::fs::rename("guardado", "mods/m").expect("devolve o mod");

    // Peças que faltam: sem a imagem do mapa não há mapa, sem o presente não há encontro; o resto continua.
    std::fs::remove_file("mods/m/images/mapa.png").expect("apaga");
    write("mods/.overlay/m/data/screens.json", SCREENS.replace(r#""gift": {"weeks": ["dois"]}"#, r#""gift": {}"#));
    let mut hub = ModHub::open(&owner).expect("abre sem o mapa");
    assert!(hub.content().file.map.is_none() && hub.content().file.encounter.is_none());
    open(&mut hub, Page::Weeks, &mut ctx);
    hub.update(&key(BACK), 0.1, &mut ctx);
    for _ in 0..5 {
        hub.update(&key(DOWN), 0.1, &mut ctx);
    }
    let closes = (0..8).any(|_| {
        let a = hub.update(&key(BACK), 0.1, &mut ctx);
        a == HubAction::Close
    });
    assert!(closes);

    let _ = std::env::set_current_dir(std::env::temp_dir());
    let _ = std::fs::remove_dir_all(root);
}
