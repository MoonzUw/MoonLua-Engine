//! MoonLua Engine: núcleo de uma engine nativa de Friday Night Funkin' em Rust.
//!
//! Módulos atuais:
//! - [`chart`]: parser dos `.json` reais (base / Psych Engine).
//! - [`audio`]: `Inst.ogg` + `Voices.ogg` via kira, relógio mestre em ms,
//!   e o áudio dos menus ([`audio::MenuAudio`]).
//! - [`rhythm`]: condutor, julgamentos, pontuação, combo, vida e notas.
//! - [`render`]: receptoras, notas, sustains e HUD com macroquad.
//! - [`noteskin`]: sprites oficiais das setas (`notes`, `noteStrumline`,
//!   `NOTE_hold_assets`), com fallback geométrico.
//! - [`sparrow`]: spritesheets Sparrow v2 (`.png` + `.xml`) e animações.
//! - [`animate`]: texture atlas do Adobe Animate (formato BTA do FNF v0.8).
//! - [`song`]: dificuldades, busca de charts e listagem de `assets/songs/`.
//! - [`assets`]: resolução de caminhos (`assets/`, `preload/`, `shared/`).
//! - [`mods`]: pasta `mods/` (descoberta, `modsList.txt`/`pack.json`, override de `assets/`, scripts);
//!   [`mod_engine`]: engine/formato de cada mod pelo conteúdo; [`mods_menu`]: menu de mods (ativar, prioridade);
//!   [`mod_thumb`]: miniatura de cada mod.
//! - [`mods_browser`]: downloader de mods do GameBanana dentro do menu de mods; [`mod_download`]: rede, `.zip` e
//!   instalação, sempre em threads próprias.
//! - [`newgrounds`]: medalhas e placares do Newgrounds.io, ligadas por padrão (`newgrounds.json` muda ou desliga), sempre em thread própria.
//!   [`medals_menu`]: lista de medalhas, aberta pelo Options.
//! - [`online`]: modo Online (servidor de lobby, identidade opcional do Newgrounds, conferência dos arquivos), sempre em
//!   thread própria; [`online_menu`]: a tela do lobby (criar, buscar, amigos);
//!   [`rival_hud`]: placar do rival durante a música e o resultado no fim.
//! - [`button_text`]: botões "MODS" e "ONLINE" do menu principal, montados com as letras dos botões oficiais.
//! - [`menu`]: telas `Title`, `MainMenu` e `Freeplay`.
//! - [`story`]: Story Mode (semanas de `data/levels`, recordes por semana).
//!   [`story_mix`]: com quem se joga cada semana, quando o mod deixa escolher.
//! - [`options`]: tela de opções; [`settings`]: preferências e recordes em JSON.
//! - [`alphabet`]: texto com a fonte Sparrow do FNF (`images/alphabet`).
//! - [`character`]: personagens (JSON da Psych ou embutidos), idle/sing/miss.
//! - [`stage`]: cenário com camadas/parallax e câmera no estilo FlxCamera.
//! - [`healthicon`]: ícones de vida (`images/icons/icon-<id>.png`).
//! - [`stage_script`]: comportamentos nativos de stage (tabela `NATIVE`) + scripts do mod.
//! - [`merge`]: pasta `_merge/` dos mods (JSON Patch do Polymod) por cima de um JSON da base ou de outro mod.
//! - [`dialogue_lang`]: o idioma das falas dos mods e os pacotes de tradução (`translations/`).
//! - [`week_order`]: o lugar que um mod pede para a semana dele no Story e no Freeplay.
//! - [`cutscene`]: cenas que o `.hxc` da música monta no cenário antes e depois dela (falas, câmera, sons).
//! - [`script_entry`]: entrypoint de scripts (`.lua` = hook, `.hx`/`.hxc` = no-op + log).
//! - [`lua_runtime`]: scripts `.lua` da Psych em sandbox (mlua), com limites de memória/tempo.
//! - [`skins`]: skins escolhidas pelo jogador (`data/skins.json` dos mods e a pasta `skins/`).
//! - [`spectrum`]: espectro leve do `Inst` (FFT própria) ou da batida; [`visualizer`]: barras de áudio presas ao apoio de um
//!   personagem ([`support`]).
//! - [`scene`]: stage + BF + GF + oponente ligados aos eventos do gameplay.
//! - [`mechanics`]: esquiva e ataque que o script de um mod pede; [`event_hooks`]: os que o `data/eventhooks.json` dele descreve.
//! - [`play`]: o gameplay de uma música ([`play::PlayState`]): `step(dt, input, out)` com o [`play::KeyFrame`]
//!   do frame e `render` (mundo + HUD) numa única lista do contrato `gfx`.
//! - [`select_adapter`]: liga o crate `moonz_select` (Character Select + Freeplay
//!   do V-Slice) ao macroquad/kira/VFS da engine.
//! - [`startup`]: decide a abertura: wgpu nos builds com `wgpu-backend` (`MOONLUA_BACKEND=macroquad` força o outro) e
//!   macroquad nos demais; jogo completo, música da linha de comando ou o Select (`--select` / `MOONLUA_SELECT=1`).
//! - `wgpu_host` (feature `wgpu-backend`): o jogo inteiro em winit + wgpu; se a janela não abrir, segue no macroquad.
//! - [`results`]: tela de resultados do FNF v0.8 (rank, contagem, personagem).
//! - [`gfx`]: contrato interno de desenho independente de backend ([`gfx::RenderCmd`], [`gfx::RenderList`],
//!   [`gfx::Painter2D`]), backend macroquad ([`gfx::mq::MqPainter2D`]) e métricas de frame pacing
//!   ([`gfx::pacing::FramePacing`]: p50/p95/p99, 1%/0,1% low, maior dt, upload de textura).
//!
//! Próximas etapas previstas: sprites/tweens da API Lua.

/// A versão que o jogo mostra e grava: a da release, e não a do `Cargo.toml`, que fica em `0.1.0`. Trocar a cada release.
macro_rules! version {
    () => {
        "0.1.7-alpha"
    };
}
pub(crate) use version;
pub const VERSION: &str = version!();

pub mod alphabet;
pub mod animate;
pub mod assets;
pub mod audio;
pub mod cast_plan;
pub mod character;
pub mod branding;
pub mod button_text;
pub mod cans;
pub mod chart;
pub mod codename_xml;
pub mod compat;
pub mod drift;
pub mod color_adjust;
pub mod cutscene;
pub mod dialogue;
pub mod dialogue_lang;
pub mod fight;
pub mod frame_log;
pub mod encounter;
pub mod event_hooks;
pub mod game_over;
pub mod gfx;
pub mod gimmicks;
pub mod host_flow;
pub mod hud_look;
pub mod hud_theme;
pub mod screen_fx;
pub mod rings;
pub mod healthicon;
mod hx_read;
pub mod debug_overlay;
pub mod json;
pub mod lua_runtime;
pub mod menu;
pub mod merge;
pub mod mechanics;
pub mod medals_menu;
pub mod i18n;
pub mod modchart;
pub mod mod_download;
pub mod mod_engine;
pub mod mod_hub;
pub mod mod_identity;
pub mod mod_thumb;
pub mod modifiers;
pub mod mods;
pub mod mods_browser;
pub mod mods_menu;
pub mod note_anims;
pub mod note_fx;
pub mod note_kinds;
pub mod newgrounds;
pub mod noteskin;
pub mod online;
pub mod overlay_store;
pub mod online_menu;
pub mod options;
pub mod pause;
pub mod play;
pub mod preload;
pub mod prop_rain;
pub mod render;
pub mod results;
pub mod rhythm;
pub mod rival_hud;
pub mod scene;
pub mod script_entry;
pub mod script_keys;
pub mod select_adapter;
pub mod save;
pub mod session;
pub mod settings;
pub mod storage;
pub mod skins;
pub mod skins_menu;
pub mod song;
pub mod song_cast;
pub mod song_fx;
pub mod sparrow;
pub mod stage;
pub mod stickers;
pub mod stage_script;
pub mod startup;
pub mod story;
pub mod story_mix;
pub mod spectrum;
pub mod stage_look;
pub mod stage_motion;
pub mod stage_setup;
pub mod support;
pub mod temp_clean;
pub mod video;
pub mod visualizer;
pub mod week_order;
pub mod window_mode;
/// Backend winit + wgpu no binário principal (só com `--features wgpu-backend`).
#[cfg(feature = "wgpu-backend")]
pub mod wgpu_host;

/// Pastas de mentira dos testes.
#[cfg(test)]
pub(crate) mod testing {
    use std::path::PathBuf;

    pub struct Tmp(pub PathBuf);

    impl Tmp {
        pub fn new(tag: &str, files: &[(&str, &str)]) -> Self {
            let p = std::env::temp_dir().join(format!("moonlua-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).expect("pasta");
            for (rel, body) in files {
                let f = p.join(rel);
                std::fs::create_dir_all(f.parent().expect("pai")).expect("pasta");
                std::fs::write(f, body).expect("arquivo");
            }
            Self(p)
        }
    }

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}
