//! Menu de mods de ponta a ponta, na pasta de jogo de verdade (cwd) e com `mods.json` numa pasta de configuração
//! temporária: ativar/desativar e mudar a prioridade valem na hora para imagens, músicas, `_merge/` e raízes do
//! Select, e continuam valendo para quem abre o jogo depois. Um teste só: cwd e variáveis são do processo.
//! Roda igual nos dois builds; com `wgpu-backend` confere também o catálogo do Select sem macroquad.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use moonlua_engine::assets;
use moonlua_engine::audio::MenuAudio;
use moonlua_engine::character::CharacterData;
use moonlua_engine::gfx::{Filter, GfxError, Tex, TexId, TexTracker, TextureStore};
use moonlua_engine::host_flow::{FlowAction, HostScreen, MenuFlow};
use moonlua_engine::menu::{MenuContext, MenuInput};
use moonlua_engine::mod_engine::ModEngine;
use moonlua_engine::mods::ModManager;
use moonlua_engine::select_adapter::select_roots;
use moonlua_engine::settings::{config_dir, ModPrefs, MODS_FILE};
use moonlua_engine::song::discover_songs_with_mods;

#[derive(Default)]
struct CountingStore {
    next: u32,
    live: HashSet<u32>,
    bad_releases: u32,
}

impl TextureStore for CountingStore {
    fn load_image(&mut self, _: &Path, f: Filter) -> Result<Tex, GfxError> {
        self.upload_rgba(64, 64, &[], f)
    }
    fn upload_rgba(&mut self, w: u32, h: u32, _: &[u8], _: Filter) -> Result<Tex, GfxError> {
        self.next += 1;
        self.live.insert(self.next);
        Ok(Tex { id: TexId(self.next), w: w as f32, h: h as f32 })
    }
    fn release(&mut self, id: TexId) {
        if !self.live.remove(&id.0) {
            self.bad_releases += 1;
        }
    }
}

fn write(rel: &str, body: &str) {
    let p = Path::new(rel);
    std::fs::create_dir_all(p.parent().expect("pai")).expect("pasta");
    std::fs::write(p, body).expect("arquivo");
}

fn key(f: impl FnOnce(&mut MenuInput)) -> MenuInput {
    let mut i = MenuInput::default();
    f(&mut i);
    i
}

fn songs() -> Vec<String> {
    let mut v: Vec<String> = discover_songs_with_mods(&assets::songs_dir()).into_iter().map(|s| s.name).collect();
    v.sort();
    v
}

fn camera_of_bf() -> Option<String> {
    CharacterData::find_json("bf").map(|c| c.image)
}

#[cfg(feature = "wgpu-backend")]
fn select_songs() -> Vec<String> {
    use moonlua_engine::select_adapter::SelectScreen;
    let sel = SelectScreen::open_cpu(&Default::default(), 0.0, None);
    let mut v: Vec<String> = sel.catalog().songs.iter().map(|s| s.key.to_string()).collect();
    v.sort();
    v
}

#[test]
fn toggling_reflects_everywhere_and_persists() {
    let root = std::env::temp_dir().join(format!("moonlua-mods-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("raiz");
    // SAFETY: único teste deste binário; nenhuma outra thread lê o ambiente agora.
    unsafe { std::env::set_var("MOONLUA_CONFIG_DIR", root.join("cfg")) };
    std::env::set_current_dir(&root).expect("cwd");

    let chart = r#"{"song":{"song":"x","bpm":100,"speed":1,"notes":[]}}"#;
    let bf = r#"{"version":"1.0.0","name":"BF","assetPath":"characters/BASE","animations":[{"name":"idle","prefix":"i"}]}"#;
    write("assets/images/menuDesat.png", "base");
    write("assets/images/logo.png", "base");
    write("assets/songs/base/base.json", chart);
    write("assets/data/characters/bf.json", bf);
    // "zz" venceria na ordem alfabética inversa.
    write("mods/zz/pack.json", r#"{"name":"Psych Mod"}"#);
    write("mods/zz/images/logo.png", "zz");
    write("mods/zz/songs/musica-zz/musica-zz.json", chart);
    write("mods/aa/_polymod_meta.json", r#"{"title":"Slice Mod","api_version":"0.8.4"}"#);
    write("mods/aa/images/logo.png", "aa");
    write("mods/aa/songs/musica-aa/musica-aa.json", chart);
    write("mods/aa/_merge/data/characters/bf.json", r#"[{"op":"replace","path":"/assetPath","value":"characters/REMENDO"}]"#);

    let logo = || assets::find_image("logo").and_then(|p| std::fs::read_to_string(p).ok());
    assert_eq!(logo().as_deref(), Some("zz"));
    assert_eq!(songs(), ["base", "musica-aa", "musica-zz"]);
    assert_eq!(camera_of_bf().as_deref(), Some("characters/REMENDO"));

    // O host wgpu usa esta mesma máquina de telas; o macroquad chama a mesma `ModsState`.
    let mut store = CountingStore::default();
    let mut tex = TexTracker::default();
    let mut ctx = MenuContext::new(MenuAudio::silent());
    let mut flow = tex.track(&mut store, |s| MenuFlow::load_with(s, assets::songs_dir()));
    let loaded = store.live.len();
    assert!(loaded > 0);
    flow.enter(HostScreen::Mods, &mut ctx);
    assert_eq!(flow.mods.engine(0), Some(ModEngine::Psych));
    assert_eq!(flow.mods.engine(1), Some(ModEngine::VSlice));

    // Prioridade: "zz" desce, "aa" passa a vencer.
    flow.step(&key(|i| i.right = true), 0.016, &mut ctx, false);
    assert_eq!(logo().as_deref(), Some("aa"));
    // Desativa "zz" (a seleção acompanhou): some a música e a raiz dele do Select.
    flow.step(&key(|i| i.accept = true), 0.016, &mut ctx, false);
    assert_eq!(songs(), ["base", "musica-aa"]);
    let mods_of = |v: Vec<PathBuf>| v.iter().filter_map(|p| p.file_name()?.to_str().map(str::to_string)).collect::<Vec<_>>();
    assert_eq!(mods_of(select_roots().mods), ["aa"]);
    #[cfg(feature = "wgpu-backend")]
    assert_eq!(select_songs(), ["base", "musica-aa"]);
    // Desativa "aa": sem remendo do `_merge/`, imagem da base.
    flow.step(&key(|i| i.up = true), 0.016, &mut ctx, false);
    flow.step(&key(|i| i.accept = true), 0.016, &mut ctx, false);
    assert_eq!(logo().as_deref(), Some("base"));
    assert_eq!(songs(), ["base"]);
    assert_eq!(camera_of_bf().as_deref(), Some("characters/BASE"));

    // Gravado no arquivo do engine: um jogo aberto agora começa igual.
    assert!(config_dir().join(MODS_FILE).is_file());
    let state = |m: &ModManager| m.all().iter().map(|m| (m.id(), m.enabled)).collect::<Vec<_>>();
    assert_eq!(state(&ModManager::discover_cwd()), [("mods/aa".to_string(), false), ("mods/zz".to_string(), false)]);
    assert_eq!(ModPrefs::load().mods.len(), 2);

    // Reativa "aa" e sai: o host recarrega as telas sem deixar textura para trás nem devolver duas vezes.
    flow.step(&key(|i| i.accept = true), 0.016, &mut ctx, false);
    assert_eq!(camera_of_bf().as_deref(), Some("characters/REMENDO"));
    assert_eq!(flow.step(&key(|i| i.back = true), 0.016, &mut ctx, false), FlowAction::ReloadMods);
    tex.release_all(&mut store);
    tex.track(&mut store, |s| flow.reload_with(s, assets::songs_dir(), &mut ctx));
    assert_eq!((store.live.len(), store.bad_releases), (loaded, 0));
    assert_eq!(flow.screen, HostScreen::MainMenu);

    // Mod copiado com o jogo aberto: aparece ao reabrir o menu, ativo e depois dos conhecidos.
    write("mods/novo/images/logo.png", "novo");
    flow.enter(HostScreen::Mods, &mut ctx);
    let ids: Vec<String> = flow.mods.manager().all().iter().map(|m| m.id()).collect();
    assert_eq!(ids, ["mods/aa", "mods/zz", "mods/novo"]);
    assert_eq!(flow.mods.engine(2), Some(ModEngine::Unknown));

    let _ = std::env::set_current_dir(std::env::temp_dir());
    let _ = std::fs::remove_dir_all(root);
}
