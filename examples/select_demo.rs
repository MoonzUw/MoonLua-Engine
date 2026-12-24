//! Abre só o Character Select + Freeplay (sem passar pelo Title/MainMenu).
//!
//!   cargo run --release --example select_demo
//!
//! Variáveis: `SELECT_SHOTS=60,180` salva `select_shot_<frame>.png` nesses frames e
//! `SELECT_QUIT_AFTER=300` encerra depois de N frames (para testes automatizados).

use macroquad::prelude::*;
use moonlua_engine::menu::MenuContext;
use moonlua_engine::render;
use moonlua_engine::select_adapter::{SelectScreen, SelectStep};
use moonlua_engine::settings::{SaveData, Settings};

fn window_conf() -> Conf {
    Conf { window_title: "MoonLua Engine: Select demo".to_owned(), window_width: 1280, window_height: 720, high_dpi: false, ..Default::default() }
}

#[macroquad::main(window_conf)]
async fn main() {
    let settings = Settings::load();
    let save = SaveData::load();
    let mut ctx = MenuContext::load();
    ctx.audio.start_music();
    let mut select = Some(SelectScreen::open(&save, settings.volume_linear(), None));
    let shots: Vec<u64> = std::env::var("SELECT_SHOTS").ok().map(|v| v.split(',').filter_map(|x| x.trim().parse().ok()).collect()).unwrap_or_default();
    let quit_after: Option<u64> = std::env::var("SELECT_QUIT_AFTER").ok().and_then(|v| v.parse().ok());
    let mut frame = 0u64;
    loop {
        let dt = get_frame_time().min(0.1);
        ctx.tick(dt);
        set_camera(&render::virtual_camera(1.0));
        let step = match select.as_mut() {
            Some(s) => s.step(dt, &mut ctx, settings.volume_linear()),
            None => break,
        };
        match step {
            SelectStep::Stay => {}
            SelectStep::Exit => {
                eprintln!("[demo] Exit");
                break;
            }
            SelectStep::Play { dir, difficulty, pick } => {
                eprintln!("[demo] Play {} {:?} {:?}", dir.display(), difficulty, pick);
                break;
            }
        }
        set_default_camera();
        if shots.contains(&frame) {
            get_screen_data().export_png(&format!("select_shot_{frame}.png"));
        }
        frame += 1;
        if quit_after.is_some_and(|n| frame >= n) {
            break;
        }
        next_frame().await;
    }
    if let Some(s) = select.take() {
        s.close(&mut ctx);
    }
}
