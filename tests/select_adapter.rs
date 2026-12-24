//! Testes do adaptador `moonz_select` ⇄ engine que não precisam de janela nem de áudio:
//! overlay de pastas, catálogo montado de dados reais (com Vfs falso), scores e relógio.

use std::fs;
use std::path::{Path, PathBuf};

use moonlua_engine::select_adapter::audio::{EngineClock, KiraPreview, SharedVolume};
use moonlua_engine::select_adapter::catalog;
use moonlua_engine::select_adapter::scores::{resolve_play, SaveScores};
use moonlua_engine::select_adapter::vfs::Roots;
use moonlua_engine::settings::SaveData;
use moonlua_engine::song::Difficulty;
use moonz_select::assets::AssetBank;
use moonz_select::engine::{AudioClock, PreviewRequest, SpriteFrame, Vfs};
use moonz_select::ids::{FontId, SoundId, TextureId};
use moonz_select::state::data::ScoreStore;
use moonz_select::state::preview::PreviewBackend;

/// Vfs sem janela: nada carrega (tudo cai em fallback), sons resolvem pelo disco.
#[derive(Default)]
struct FakeVfs {
    sounds: Vec<PathBuf>,
    roots: Option<Roots>,
}

impl Vfs for FakeVfs {
    fn load_texture(&mut self, _: &str) -> Option<TextureId> { None }
    fn load_frames(&mut self, _: &str, _: &str) -> Option<Box<[SpriteFrame]>> { None }
    fn load_font(&mut self, _: &str) -> Option<FontId> { None }
    fn resolve_sound(&mut self, logical: &str) -> Option<SoundId> {
        let p = self.roots.as_ref()?.sound(logical)?;
        self.sounds.push(p);
        Some(SoundId(self.sounds.len() as u32 - 1))
    }
    fn release_texture(&mut self, _: TextureId) {}
    fn release_font(&mut self, _: FontId) {}
    fn placeholder_texture(&mut self) -> TextureId { TextureId(0) }
    fn default_font(&mut self) -> FontId { FontId(0) }
    fn texture_size(&self, _: TextureId) -> (f32, f32) { (8.0, 8.0) }
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("moonlua-sel-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn write(p: impl AsRef<Path>, text: &str) {
    let p = p.as_ref();
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

fn roots_of(base: &Path) -> Roots {
    Roots { mods: vec![], deps: vec![], fallback: vec![base.join("assets"), base.join("assets/preload"), base.join("assets/shared")] }
}

const BF: &str = r#"{"name":"Boyfriend","ownedChars":["bf"],"showUnownedChars":true,"unlocked":true,"freeplayStyle":"bf","charSelect":{"position":4}}"#;
const PICO: &str = r#"{"name":"Pico","ownedChars":["pico-playable"],"showUnownedChars":false,"unlocked":true,"freeplayStyle":"pico","charSelect":{"position":3}}"#;
const META: &str = r#"{"songName":"Bopeebo","playData":{"difficulties":["easy","normal","hard","erect"],"characters":{"player":"bf","opponent":"dad"},"ratings":{"easy":1,"normal":2,"hard":3}},"timeChanges":[{"t":0,"bpm":100}]}"#;

fn song(base: &Path, id: &str, meta: Option<&str>) {
    write(base.join(format!("assets/songs/{id}/Inst.ogg")), "x");
    match meta {
        // v0.8: chart + metadata em data/songs/<id>/.
        Some(m) => {
            write(base.join(format!("assets/preload/data/songs/{id}/{id}-chart.json")), r#"{"notes":{}}"#);
            write(base.join(format!("assets/preload/data/songs/{id}/{id}-metadata.json")), m);
        }
        // Formato antigo: <id>.json ao lado do áudio, sem metadata.
        None => write(base.join(format!("assets/songs/{id}/{id}.json")), r#"{"song":{}}"#),
    }
}

#[test]
fn overlay_prefers_mod_then_deps_then_fallback() {
    let b = tmp("overlay");
    write(b.join("assets/images/x.png"), "fallback");
    write(b.join("deps/d1/images/x.png"), "dep");
    write(b.join("mods/m1/images/x.png"), "mod");
    write(b.join("assets/images/only_fallback.png"), "f");
    let mut r = roots_of(&b);
    r.deps = vec![b.join("deps/d1")];
    r.mods = vec![b.join("mods/m1")];
    assert_eq!(fs::read_to_string(r.image("x").unwrap()).unwrap(), "mod");
    r.mods.clear();
    assert_eq!(fs::read_to_string(r.image("x").unwrap()).unwrap(), "dep");
    r.deps.clear();
    assert_eq!(fs::read_to_string(r.image("x").unwrap()).unwrap(), "fallback");
    assert!(r.image("only_fallback").is_some());
    assert!(r.image("nao_existe").is_none(), "ausente = None, sem panic");
    let _ = fs::remove_dir_all(b);
}

#[test]
fn catalog_reads_codename_songs() {
    let b = tmp("catcne");
    let d = b.join("assets/songs/philly nice");
    write(d.join("charts/hard.json"), "{}");
    write(d.join("song/Inst.ogg"), "x");
    write(d.join("meta.json"), r#"{"displayName": "Philly Nice!", "bpm": 175, "icon": "pico"}"#);
    let roots = roots_of(&b);
    let mut vfs = FakeVfs { roots: Some(roots.clone()), ..Default::default() };
    let mut bank = AssetBank::new(&mut vfs);
    let (cat, rep) = catalog::build(&mut bank, &mut vfs, &roots, &b.join("assets/songs"));
    assert!(rep.songs_without_metadata.is_empty() && rep.songs_skipped.is_empty());
    let s = cat.songs.iter().find(|s| &*s.key == "philly nice").unwrap();
    assert_eq!(&*s.title, "Philly Nice!");
    assert_eq!(s.entries.len(), 1);
    assert_eq!(cat.diff_name(s.entries[0].diff), "hard");
    assert!((s.entries[0].bpm - 175.0).abs() < 1e-3);
    assert!(s.entries[0].preview.sound != SoundId::NONE, "song/Inst.ogg como preview");
    let _ = fs::remove_dir_all(b);
}

#[test]
fn catalog_from_real_style_data() {
    let b = tmp("cat");
    write(b.join("assets/preload/data/players/bf.json"), BF);
    write(b.join("assets/preload/data/players/pico.json"), PICO);
    song(&b, "bopeebo", Some(META));
    song(&b, "mystery", None); // sem metadata
    fs::create_dir_all(b.join("assets/songs/vazia")).unwrap(); // pasta sem chart
    let roots = roots_of(&b);
    let mut vfs = FakeVfs { roots: Some(roots.clone()), ..Default::default() };
    let mut bank = AssetBank::new(&mut vfs);
    let (cat, rep) = catalog::build(&mut bank, &mut vfs, &roots, &b.join("assets/songs"));

    assert_eq!(rep.characters, 2);
    assert_eq!(cat.grid[4].idx(), 0, "bf no slot 4 (charSelect.position)");
    assert_eq!(cat.grid[3].idx(), 1, "pico no slot 3");
    assert_eq!(rep.songs, 2);
    assert_eq!(rep.songs_without_metadata, vec!["mystery".to_string()]);
    assert_eq!(rep.songs_skipped, vec!["vazia".to_string()]);

    let bop = cat.songs.iter().find(|s| &*s.key == "bopeebo").unwrap();
    assert_eq!(&*bop.title, "Bopeebo");
    // "erect" não é uma dificuldade que o loader toca: fica de fora.
    assert_eq!(bop.entries.len(), 3);
    assert_eq!(bop.entries.iter().map(|e| e.stars).collect::<Vec<_>>(), vec![1, 2, 3]);
    assert!(bop.entries.iter().all(|e| (e.bpm - 100.0).abs() < 1e-3));
    assert!(bop.entries.iter().all(|e| e.preview.sound != SoundId::NONE), "Inst.ogg registrado como preview");

    let mys = cat.songs.iter().find(|s| &*s.key == "mystery").unwrap();
    assert_eq!(&*mys.title, "Mystery");
    assert_eq!(mys.entries.len(), 1, "sem metadata: só as dificuldades com chart exato (normal)");
    assert_eq!(cat.diff_name(mys.entries[0].diff), "normal");
    assert!((mys.entries[0].bpm - 100.0).abs() < 1e-3, "BPM padrão");

    // Pico só possui `pico-playable`: não veria nada -> passa a mostrar todas.
    assert_eq!(rep.chars_forced_show_all, vec!["pico".to_string()]);
    assert!(bank.fallbacks_used() > 0, "assets ausentes contam como fallback");
    let _ = fs::remove_dir_all(b);
}

#[test]
fn empty_disk_never_panics_and_keeps_a_character() {
    let b = tmp("empty");
    let roots = roots_of(&b);
    let mut vfs = FakeVfs::default();
    let mut bank = AssetBank::new(&mut vfs);
    let (cat, rep) = catalog::build(&mut bank, &mut vfs, &roots, &b.join("assets/songs"));
    assert!(rep.used_builtin_player);
    assert_eq!(cat.chars.len(), 1);
    assert!(cat.songs.is_empty());
    let _ = fs::remove_dir_all(b);
}

#[test]
fn scores_mirror_save_and_play_resolution() {
    let b = tmp("scores");
    write(b.join("assets/preload/data/players/bf.json"), BF);
    song(&b, "bopeebo", Some(META));
    let roots = roots_of(&b);
    let mut vfs = FakeVfs::default();
    let mut bank = AssetBank::new(&mut vfs);
    let (cat, _) = catalog::build(&mut bank, &mut vfs, &roots, &b.join("assets/songs"));

    let mut save = SaveData::default();
    assert!(save.submit_song("bopeebo", Difficulty::Hard, 12345));
    let mut sc = SaveScores::default();
    sc.rebuild(&cat, &save);
    let s = &cat.songs[0];
    let hard = s.entries.iter().find(|e| cat.diff_name(e.diff) == "hard").unwrap();
    let rec = sc.get(moonz_select::state::data::ScoreKey { song: s.id, variation: hard.variation, diff: hard.diff }).unwrap();
    assert_eq!(rec.score, 12345);
    let easy = s.entries.iter().find(|e| cat.diff_name(e.diff) == "easy").unwrap();
    assert!(sc.get(moonz_select::state::data::ScoreKey { song: s.id, variation: easy.variation, diff: easy.diff }).is_none());

    let (key, d) = resolve_play(&cat, s.id, hard.variation, hard.diff).unwrap();
    assert_eq!((key.as_str(), d), ("bopeebo", Difficulty::Hard));
    assert!(resolve_play(&cat, moonz_select::ids::SongId(99), hard.variation, hard.diff).is_none());
    let _ = fs::remove_dir_all(b);
}

#[test]
fn preview_backend_fails_soft_without_audio_or_file() {
    use std::sync::{Arc, Mutex};
    let table = Arc::new(Mutex::new(vec![PathBuf::from("/nao/existe.ogg")]));
    let mut p = KiraPreview::new(table, SharedVolume::new(1.0), EngineClock::new());
    let req = |sound| PreviewRequest { token: 1, sound, start_ms: 0, end_ms: 1000, volume: 0.7, fade_in: 0.1, fade_out: 0.1, looped: true };
    assert!(!p.prepare(&req(SoundId(0))), "arquivo ausente: false, sem panic");
    assert!(!p.prepare(&req(SoundId(7))), "id não registrado: false, sem panic");
    p.stop(0.1); // sem handle: no-op
}

#[test]
fn clock_is_monotonic_and_volume_is_shared() {
    let c = EngineClock::new();
    let (a, b) = (c.now(), c.now());
    assert!(b >= a && a >= 0.0);
    let v = SharedVolume::new(0.5);
    let w = v.clone();
    w.set(2.0);
    assert_eq!(v.get(), 1.0, "clamp em 1.0 e visível no outro clone");
}

#[test]
fn dependency_with_official_library_layout_is_found() {
    use moonlua_engine::select_adapter::vfs::AtlasSource;
    let base = tmp("deps-layout");
    // Clone do funkin.assets em dependencies/<nome>/ (com preload/ dentro), mod por cima.
    write(base.join("dependencies/funkin-assets/preload/images/charSelect/charSelectBG.png"), "png");
    write(base.join("dependencies/funkin-assets/preload/images/charSelect/bfChill/Animation.json"), "{}");
    write(base.join("dependencies/funkin-assets/preload/images/freeplay/favHeart.xml"), "<x/>");
    write(base.join("dependencies/funkin-assets/preload/sounds/CS_locked.ogg"), "ogg");
    write(base.join("mods/meu-mod/images/charSelect/bfChill.xml"), "<x/>");
    write(base.join("assets/fonts/vcr.ttf"), "ttf");
    let roots = Roots::from_base(&base);
    let dep = base.join("dependencies/funkin-assets/preload");
    assert_eq!(roots.image("charSelect/charSelectBG"), Some(dep.join("images/charSelect/charSelectBG.png")));
    assert_eq!(roots.sound("CS_locked"), Some(dep.join("sounds/CS_locked.ogg")));
    assert_eq!(roots.font_file("fonts/vcr"), Some(base.join("assets/fonts/vcr.ttf")));
    // Mod com Sparrow vence o Animate da dependência; sem mod, vale o Animate.
    assert_eq!(roots.atlas("charSelect/bfChill"), Some(AtlasSource::Sparrow(base.join("mods/meu-mod/images/charSelect/bfChill.xml"))));
    let _ = fs::remove_dir_all(base.join("mods"));
    let roots = Roots::from_base(&base);
    assert_eq!(roots.atlas("charSelect/bfChill"), Some(AtlasSource::Animate(dep.join("images/charSelect/bfChill"))));
    assert_eq!(roots.atlas("freeplay/favHeart"), Some(AtlasSource::Sparrow(dep.join("images/freeplay/favHeart.xml"))));
    assert_eq!(roots.atlas("freeplay/nada"), None);
    let _ = fs::remove_dir_all(base);
}

#[test]
fn freeplay_style_json_is_read() {
    use moonlua_engine::select_adapter::catalog::{load_style, parse_hex_color, FreeplayStyleData};
    let base = tmp("styles");
    write(
        base.join("assets/preload/data/ui/freeplay/styles/pico.json"),
        r##"{"version":"1.0.0","bgAsset":"freeplay/freeplayBGweek1-pico","selectorAsset":"freeplay/freeplaySelector/freeplaySelector_pico",
            "numbersAsset":"digital_numbers_pico","capsuleAsset":"freeplay/freeplayCapsule/capsule/freeplayCapsule_pico",
            "capsuleTextColors":["#CC6600","#CC9900"],"startDelay":1.45}"##,
    );
    let roots = roots_of(&base);
    let st = load_style(&roots, "pico").unwrap();
    assert_eq!(st.bg, "freeplay/freeplayBGweek1-pico");
    assert_eq!(st.capsule, "freeplay/freeplayCapsule/capsule/freeplayCapsule_pico");
    assert_eq!(st.text_color, 0xCC6600FF);
    assert!((st.start_delay - 1.45).abs() < 1e-6);
    assert!(load_style(&roots, "bf").is_none());
    assert_eq!(FreeplayStyleData::vslice_default().text_color, 0x00CCFFFF);
    assert_eq!(parse_hex_color("#00ccff"), Some(0x00CCFFFF));
    assert_eq!(parse_hex_color("0x11223344"), Some(0x11223344));
    assert_eq!(parse_hex_color("#abc"), None);
    let _ = fs::remove_dir_all(base);
}
