//! As casas de um mapa que levam às opções da engine e aos créditos do mod, nos dois laços: o do macroquad (que só vê `Transition`s) e o do
//! host wgpu (`MenuFlow`). Um teste só: a cwd e os mods são do processo.

use std::collections::HashSet;
use std::path::Path;

use moonlua_engine::audio::MenuAudio;
use moonlua_engine::gfx::{Filter, FontId, GfxError, RenderCmd, RenderList, Tex, TexId, TextMetrics, TextureStore};
use moonlua_engine::host_flow::{FlowAction, HostScreen, MenuFlow};
use moonlua_engine::menu::{MenuContext, MenuInput, Transition};
use moonlua_engine::mod_hub::{ModHub, Page};
use moonlua_engine::mods_menu::ModsState;
use moonlua_engine::options::OptionsState;
use moonlua_engine::settings::{SaveData, Settings};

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

const OK: fn(&mut MenuInput) = |i| i.accept = true;
const DOWN: fn(&mut MenuInput) = |i| i.down = true;
const BACK: fn(&mut MenuInput) = |i| i.back = true;
const NONE: fn(&mut MenuInput) = |_| {};
const HUB: fn(&mut MenuInput) = |i| i.text.typed.push('m');

/// Em pé entre as duas casas: opções à esquerda, créditos à direita.
const SCREENS: &str = r#"{"title": "Mod", "difficulty": "hard",
  "weeks": {"folder": "data/weeks", "list": [{"id": "um", "name": "Um", "owned": true}]},
  "credits": {"file": "data/config/credits.xml", "people": [{"name": "Overlay"}]},
  "map": {"image": "mapa", "start": [2, 2], "speed": 5,
    "spots": [{"at": [1, 2, 1, 1], "open": "options"}, {"at": [3, 2, 1, 1], "open": "credits"}]}}"#;

fn texts(hub: &ModHub) -> Vec<String> {
    let mut out = RenderList::default();
    hub.render(&mut out, &Mono);
    out.cmds().iter().filter_map(|c| if let RenderCmd::Text { start, len, .. } = c { Some(out.text_of(*start, *len).to_owned()) } else { None }).collect()
}

/// Do menu de mods até a casa das opções, e entra nela.
fn to_options(mods: &mut ModsState, ctx: &mut MenuContext) -> Transition {
    mods.update(&key(|i| i.left = true), 0.1, ctx);
    mods.update(&key(OK), 0.1, ctx);
    (0..30).map(|_| mods.update(&key(NONE), 0.1, ctx)).find(|t| *t != Transition::Stay).expect("a casa abre")
}

#[test]
fn the_houses_open_the_real_options_and_the_credits_and_lead_back_to_the_map() {
    let root = std::env::temp_dir().join(format!("moonlua-houses-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("raiz");
    // SAFETY: único teste deste binário, e nenhuma thread dele lê o ambiente agora.
    unsafe { std::env::set_var("MOONLUA_CONFIG_DIR", root.join("cfg")) };
    std::env::set_current_dir(&root).expect("cwd");
    write("mods/m/data/config/modpack.ini", "[Common]\nNAME=\"m\"\n");
    write("mods/m/data/config/credits.xml", r#"<credit name="Ana" desc="Desenhou o mapa inteiro."/><menu name="Obrigado"><credit name="Bia" url="https://exemplo.org"/></menu>"#);
    write("mods/.overlay/m/data/screens.json", SCREENS);
    write("mods/m/data/weeks/um.xml", "<week name=\"um\"><song>fim</song></week>");
    write("mods/m/songs/fim/charts/hard.json", r#"{"codenameChart": true, "strumLines": [], "events": []}"#);
    png("mods/m/images/mapa.png");

    let mut ctx = MenuContext::new(MenuAudio::silent());
    let mut store = Store::default();

    // ---- macroquad: o laço troca de tela pelo que cada uma devolve.
    let mut mods = ModsState::load_with(&mut store);
    mods.on_enter(&mut ctx);
    mods.update(&key(HUB), 0.1, &mut ctx);
    while mods.hub().map(ModHub::page) == Some(Page::Home) {
        // `Mapa` é a segunda tela da lista.
        mods.update(&key(DOWN), 0.1, &mut ctx);
        mods.update(&key(OK), 0.1, &mut ctx);
    }
    assert_eq!(mods.hub().map(ModHub::page), Some(Page::Map));

    // Os créditos: os do mod, na ordem, e os do overlay no fim.
    mods.update(&key(|i| i.right = true), 0.1, &mut ctx);
    mods.update(&key(OK), 0.1, &mut ctx);
    let hub = mods.hub().expect("aberto");
    assert_eq!(hub.page(), Page::Credits, "e não a lista de fichas");
    let shown = texts(hub);
    for t in ["Ana", "Obrigado", "Bia", "Overlay", "Desenhou o mapa inteiro."] {
        assert!(shown.iter().any(|s| s == t), "{t}: {shown:?}");
    }
    for _ in 0..2 {
        mods.update(&key(DOWN), 0.1, &mut ctx);
    }
    assert!(texts(mods.hub().expect("aberto")).iter().any(|s| s == "https://exemplo.org"));
    mods.update(&key(BACK), 0.1, &mut ctx);
    assert_eq!(mods.hub().map(|h| (h.page(), h.standing())), Some((Page::Map, [2, 2])));

    // As opções: a tela de sempre, com o que muda valendo, e a volta para o mesmo lugar do mapa.
    assert_eq!(to_options(&mut mods, &mut ctx), Transition::Options);
    mods.sync_thumbs(&mut store, false);
    let (mut options, mut settings) = (OptionsState::new(), Settings::default());
    options.on_enter(&mut ctx);
    for f in [OK, OK, BACK] {
        assert_eq!(options.update(&key(f), 0.1, &mut ctx, &mut settings), Transition::Stay);
    }
    assert!(options.changed && settings != Settings::default());
    assert_eq!(options.update(&key(BACK), 0.1, &mut ctx, &mut settings), Transition::Mods);
    mods.on_enter(&mut ctx);
    assert_eq!(mods.hub().map(|h| (h.page(), h.standing())), Some((Page::Map, [2, 2])));
    // Abertas pelo menu principal, elas voltam para ele.
    options.on_enter(&mut ctx);
    assert_eq!(options.update(&key(BACK), 0.1, &mut ctx, &mut settings), Transition::MainMenu);
    mods.sync_thumbs(&mut store, false);

    // ---- o host wgpu.
    let mut flow = MenuFlow::new(Settings::default(), SaveData::default(), root.join("songs"));
    flow.mods = ModsState::load_with(&mut store);
    flow.enter(HostScreen::Mods, &mut ctx);
    let mut step = |flow: &mut MenuFlow, f: fn(&mut MenuInput)| assert_eq!(flow.step(&key(f), 0.1, &mut ctx, false), FlowAction::Stay);
    for f in [HUB, DOWN, OK] {
        step(&mut flow, f);
    }
    assert_eq!(flow.mods.hub().map(ModHub::page), Some(Page::Map));
    step(&mut flow, |i| i.left = true);
    step(&mut flow, OK);
    for _ in 0..10 {
        step(&mut flow, NONE);
    }
    assert_eq!(flow.screen, HostScreen::Options);
    step(&mut flow, BACK);
    assert_eq!((flow.screen, flow.mods.hub().map(ModHub::page)), (HostScreen::Mods, Some(Page::Map)));
    flow.mods.sync_thumbs(&mut store, false);

    // Sem arquivo e sem nomes, a tela abre e diz isso.
    std::fs::remove_file("mods/m/data/config/credits.xml").expect("apaga");
    write("mods/.overlay/m/data/screens.json", SCREENS.replace(r#", "people": [{"name": "Overlay"}]"#, ""));
    let owner = moonlua_engine::assets::ModOwner { dir: "./mods/m".into(), folder: "m".into(), name: "m".into(), gb_id: None };
    let mut hub = ModHub::open(&owner).expect("abre");
    for f in [DOWN, DOWN, OK] {
        hub.update(&key(f), 0.1, &mut ctx);
    }
    assert_eq!(hub.page(), Page::Credits);
    hub.sync(&mut store);
    let said = texts(&hub);
    assert!(said.iter().any(|s| s.contains("nao traz os creditos") || s.contains("does not list its credits")), "{said:?}");
    hub.update(&key(OK), 0.1, &mut ctx);
    hub.release(&mut store);
    assert_eq!(store.bad, 0);

    let _ = std::env::set_current_dir(std::env::temp_dir());
    let _ = std::fs::remove_dir_all(root);
}
