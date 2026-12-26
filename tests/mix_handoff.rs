//! Do Select ao gameplay com mixes do V-Slice, na pasta de jogo de verdade (cwd): um mod que só traz a variação
//! `nene` (como o NENEMIXES) não esconde a música comum, a escolha de personagem e de mix chega ao chart, à cena e ao
//! áudio, e o cenário que falta cai no comum. Um teste só: cwd e variáveis são do processo. Igual nos dois builds.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use moonlua_engine::assets;
use moonlua_engine::chart::Chart;
use moonlua_engine::gfx::{Filter, GfxError, Tex, TexId, TextureStore};
use moonlua_engine::mods::ModManager;
use moonlua_engine::play::{load_song_from, load_song_pick, SongPick, SongSource};
use moonlua_engine::scene::{Focus, PlayScene};
use moonlua_engine::select_adapter::catalog::{self, BuildReport};
use moonlua_engine::select_adapter::scores::song_pick;
use moonlua_engine::select_adapter::select_roots;
use moonlua_engine::select_adapter::vfs::Roots;
use moonlua_engine::settings::{ModPref, ModPrefs};
use moonlua_engine::stage::Stage;
use moonz_select::assets::AssetBank;
use moonz_select::engine::{SpriteFrame, Vfs};
use moonz_select::ids::{CharId, FontId, SoundId, TextureId};
use moonz_select::state::data::Catalog;

struct FakeVfs(Roots, u32);
impl Vfs for FakeVfs {
    fn load_texture(&mut self, _: &str) -> Option<TextureId> { None }
    fn load_frames(&mut self, _: &str, _: &str) -> Option<Box<[SpriteFrame]>> { None }
    fn load_font(&mut self, _: &str) -> Option<FontId> { None }
    fn resolve_sound(&mut self, logical: &str) -> Option<SoundId> {
        self.0.sound(logical)?;
        self.1 += 1;
        Some(SoundId(self.1))
    }
    fn release_texture(&mut self, _: TextureId) {}
    fn release_font(&mut self, _: FontId) {}
    fn placeholder_texture(&mut self) -> TextureId { TextureId(0) }
    fn default_font(&mut self) -> FontId { FontId(0) }
    fn texture_size(&self, _: TextureId) -> (f32, f32) { (8.0, 8.0) }
}

#[derive(Default)]
struct Store {
    next: u32,
    live: HashSet<u32>,
}
impl TextureStore for Store {
    fn load_image(&mut self, path: &Path, f: Filter) -> Result<Tex, GfxError> {
        if path.is_file() { self.upload_rgba(64, 64, &[], f) } else { Err(GfxError::Size { w: 0, h: 0, reason: "ausente" }) }
    }
    fn upload_rgba(&mut self, w: u32, h: u32, _: &[u8], _: Filter) -> Result<Tex, GfxError> {
        self.next += 1;
        self.live.insert(self.next);
        Ok(Tex { id: TexId(self.next), w: w as f32, h: h as f32 })
    }
    fn release(&mut self, id: TexId) {
        assert!(self.live.remove(&id.0), "textura devolvida duas vezes");
    }
}

fn write(rel: &str, body: &str) {
    let p = Path::new(rel);
    std::fs::create_dir_all(p.parent().expect("pai")).expect("pasta");
    std::fs::write(p, body).expect("arquivo");
}

fn meta(title: &str, player: &str, opponent: &str, stage: &str) -> String {
    format!(
        r#"{{"songName":"{title}","playData":{{"difficulties":["easy","normal","hard"],"songVariations":[],"stage":"{stage}",
        "characters":{{"player":"{player}","girlfriend":"gf","opponent":"{opponent}"}}}},"timeChanges":[{{"t":0,"bpm":100}}]}}"#
    )
}

/// Uma nota por dificuldade, em `t`: diz qual chart foi aberto.
fn chart(t: u32) -> String {
    format!(r#"{{"notes":{{"easy":[{{"t":{t},"d":0}}],"normal":[{{"t":{t},"d":0}}],"hard":[{{"t":{t},"d":0}}]}},"scrollSpeed":{{}},"events":[]}}"#)
}

fn sparrow_char(dir: &str, name: &str) {
    write(
        &format!("{dir}/data/characters/{name}.json"),
        &format!(r#"{{"version":"1.0.0","name":"{name}","assetPath":"characters/{name}","animations":[{{"name":"idle","prefix":"idle"}}]}}"#),
    );
    write(&format!("{dir}/images/characters/{name}.png"), "x");
    write(
        &format!("{dir}/images/characters/{name}.xml"),
        r#"<TextureAtlas><SubTexture name="idle0000" x="0" y="0" width="8" height="8"/></TextureAtlas>"#,
    );
}

fn select() -> (Catalog, BuildReport) {
    let roots = select_roots();
    let mut vfs = FakeVfs(roots.clone(), 0);
    let mut bank = AssetBank::new(&mut vfs);
    catalog::build(&mut bank, &mut vfs, &roots, &assets::songs_dir())
}

/// O que o Freeplay oferece a `ch` em `song` na dificuldade hard: a primeira entrada jogável (regra do `pick_entry`).
fn pick(cat: &Catalog, rep: &BuildReport, ch: &str, song: &str) -> Option<SongPick> {
    let i = cat.chars.iter().position(|c| &*c.key == ch)?;
    let s = cat.songs.iter().find(|s| &*s.key == song)?;
    let e = s.entries.iter().find(|e| cat.chars[i].can_play(e.players_mask) && cat.diff_name(e.diff) == "hard")?;
    Some(song_pick(cat, &rep.players, e.variation, CharId(i as _)))
}

fn play(cat: &Catalog, rep: &BuildReport, ch: &str, song: &str) -> SongSource {
    let p = pick(cat, rep, ch, song).unwrap_or_else(|| panic!("{ch} não vê {song}"));
    load_song_pick(&assets::find_song_dir(&assets::songs_dir(), song), Some("hard"), &p)
}

fn seen(s: &SongSource) -> (f64, &str, PathBuf) {
    (s.chart.notes[0].time_ms, s.chart.player1.as_deref().unwrap_or("-"), s.audio_dir.canonicalize().expect("áudio"))
}

fn set_mods(order: &[(&str, bool)]) {
    let mut m = ModManager::discover(".");
    m.apply_prefs(&ModPrefs { mods: order.iter().map(|(id, enabled)| ModPref { id: format!("mods/{id}"), enabled: *enabled }).collect() });
    assets::set_mods(m);
}

#[test]
fn chosen_character_and_mix_reach_the_gameplay() {
    let repo = std::env::current_dir().expect("cwd");
    let root = std::env::temp_dir().join(format!("moonlua-mix-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("raiz");
    // SAFETY: único teste deste binário; nenhuma outra thread lê o ambiente agora.
    unsafe { std::env::set_var("MOONLUA_CONFIG_DIR", root.join("cfg")) };
    std::env::set_current_dir(&root).expect("cwd");

    // ---- jogo: "pico" e "bopeebo" comuns (BF), mainStage com imagem.
    let players = "assets/preload/data/players";
    write(&format!("{players}/bf.json"), r#"{"name":"BF","ownedChars":["bf"],"showUnownedChars":true,"charSelect":{"position":4}}"#);
    write(&format!("{players}/pico.json"), r#"{"name":"Pico","ownedChars":["pico","pico-playable"],"charSelect":{"position":3}}"#);
    for (id, t, stage) in [("pico", 1000, "mainStage"), ("bopeebo", 2000, "mainStage"), ("fresh", 3000, "mainStage")] {
        write(&format!("assets/songs/{id}/Inst.ogg"), "x");
        write(&format!("assets/preload/data/songs/{id}/{id}-chart.json"), &chart(t));
        write(&format!("assets/preload/data/songs/{id}/{id}-metadata.json"), &meta(id, "bf", "dad", stage));
    }
    // Mix do Pico no jogo, mas sem o `Inst-pico.ogg` (pacote parcial): não pode aparecer.
    write("assets/preload/data/songs/bopeebo/bopeebo-chart-pico.json", &chart(2500));
    write("assets/preload/data/songs/bopeebo/bopeebo-metadata-pico.json", &meta("P", "pico-playable", "dad", "mainStage"));
    write("assets/preload/data/stages/mainStage.json", r#"{"cameraZoom":1.1,"props":[
        {"name":"b","assetPath":"front","position":[0,0],"zIndex":999},
        {"name":"falta","assetPath":"nao-existe","position":[0,0],"zIndex":20},
        {"name":"a","assetPath":"back","position":[0,0],"zIndex":10}],
        "characters":{"bf":{"zIndex":300,"position":[900,800]},"dad":{"zIndex":200,"position":[100,800]},"gf":{"zIndex":100,"position":[500,700]}}}"#);
    write("assets/images/back.png", "x");
    write("assets/images/front.png", "x");
    for c in ["bf", "gf", "dad", "pico"] {
        sparrow_char("assets/preload", c);
    }

    // ---- mod: só a variação `nene` (layout do NENEMIXES).
    let m = "mods/nenemixes";
    write(&format!("{m}/_polymod_meta.json"), r#"{"title":"NM"}"#);
    write(&format!("{m}/data/players/neneplayer.json"),
        r#"{"name":"N","ownedChars":["nene-playable","nene-playable-car"],"showUnownedChars":false,"charSelect":{"position":8}}"#);
    sparrow_char(m, "nene-playable");
    for (id, t, stage) in [("pico", 1111, "mainStageErect"), ("bopeebo", 2222, "vazioNene"), ("eggnog", 4444, "mainStageErect")] {
        write(&format!("{m}/songs/{id}/Inst-nene.ogg"), "x");
        write(&format!("{m}/data/songs/{id}/{id}-chart-nene.json"), &chart(t));
        write(&format!("{m}/data/songs/{id}/{id}-metadata-nene.json"), &meta("X (Nene Mix)", "nene-playable", "pico", stage));
        write(&format!("{m}/_merge/data/songs/{id}/{id}-metadata.json"), r#"[{"op":"add","path":"/playData/songVariations/-","value":"nene"}]"#);
    }
    write(&format!("{m}/data/stages/vazioNene.json"), r#"{"props":[{"name":"x","assetPath":"week6/nada","position":[0,0]}],"characters":{}}"#);
    write(&format!("{m}/_merge/data/stages/mainStage.json"), r#"[{"op":"replace","path":"/cameraZoom","value":0.7}]"#);
    // Outro mod remenda o mesmo campo: a ordem do menu de mods decide.
    write("mods/outro/_merge/data/stages/mainStage.json", r#"[{"op":"replace","path":"/cameraZoom","value":0.5}]"#);
    set_mods(&[("nenemixes", true), ("outro", true)]);

    let abs = |p: &str| root.join(p).canonicalize().expect("caminho");
    let (cat, rep) = select();
    // A música comum continua no catálogo ao lado do mix, e o mix sem áudio fica de fora.
    let bop = cat.songs.iter().find(|s| &*s.key == "bopeebo").expect("bopeebo");
    let mut names: Vec<&str> = bop.entries.iter().map(|e| cat.variation_name(e.variation)).collect();
    names.dedup();
    assert_eq!(names, ["default", "nene"]);

    // Nene joga o mix dela, com o áudio do mod; o Boyfriend continua com a música comum.
    let s = play(&cat, &rep, "neneplayer", "pico");
    assert_eq!(seen(&s), (1111.0, "nene-playable", abs("mods/nenemixes/songs/pico")));
    assert_eq!((s.chart.variation.as_deref(), s.chart.player_voice.as_deref()), (Some("nene"), None));
    assert_eq!(seen(&play(&cat, &rep, "bf", "pico")), (1000.0, "bf", abs("assets/songs/pico")));
    // Música que só existe como mix da Nene: é só dela. O Boyfriend não abre o mix (cenário e elenco) de outro.
    assert!(pick(&cat, &rep, "bf", "eggnog").is_none());
    assert_eq!(seen(&play(&cat, &rep, "neneplayer", "eggnog")).1, "nene-playable");
    // Nene não vê músicas sem mix dela.
    assert!(pick(&cat, &rep, "neneplayer", "fresh").is_none());
    // Pico não tem música com áudio próprio: vê todas e entra ele, não o Boyfriend; a voz é a gravada.
    let s = play(&cat, &rep, "pico", "fresh");
    assert_eq!((seen(&s).1, s.chart.player_voice.as_deref()), ("pico", Some("bf")));
    // Story / linha de comando: a música comum, mesmo com a pasta do mod na frente.
    for dir in ["mods/nenemixes/songs/bopeebo", "assets/songs/bopeebo"] {
        assert_eq!(seen(&load_song_from(Path::new(dir), Some("hard"))), (2000.0, "bf", abs("assets/songs/bopeebo")), "{dir}");
        assert_eq!(seen(&load_song_from(&abs(dir), Some("hard"))).0, 2000.0, "{dir} absoluto");
    }

    // ---- cena: Nene no lugar do jogador, cenário Erect ausente -> mainStage, com o remendo de maior prioridade.
    let mut store = Store::default();
    let s = play(&cat, &rep, "neneplayer", "pico");
    let mut scene = PlayScene::load_with(&mut store, &s.chart);
    assert_eq!(scene.boyfriend.name, "nene-playable");
    assert!(scene.boyfriend.has_sprite());
    assert_eq!((scene.stage.name.as_str(), scene.stage.data.default_zoom), ("mainStage", 0.7));
    // A camada sem imagem não desloca as outras: mesma ordem por zIndex, frente continua na frente.
    let order: Vec<_> = scene.stage.data.layers.iter().map(|l| (l.name.as_str(), l.front)).collect();
    assert_eq!(order, [("a", false), ("falta", false), ("b", true)]);
    assert_eq!(scene.stage.loaded_textures(), 2);
    assert_eq!(scene.hud_zoom(), 1.0);
    scene.release(&mut store);
    assert!(store.live.is_empty());
    set_mods(&[("outro", true), ("nenemixes", true)]);
    assert_eq!(Stage::load_with(&mut store, "mainStageErect").data.default_zoom, 0.5);
    // Cenário do mod sem nenhuma imagem: o palco do V-Slice, com os personagens pelos pés, e nada de fundo vazio.
    let st = Stage::load_with(&mut store, "vazioNene");
    assert_eq!((st.name.as_str(), st.data.feet_positions), ("mainStage", true));
    assert!(st.loaded_textures() > 0);
    // Oponente de um pacote que não está instalado: a câmera fica com quem está em cena.
    let mut chart = s.chart.clone();
    chart.player2 = Some("ninguem".into());
    let mut scene = PlayScene::load_with(&mut store, &chart);
    assert!(!scene.opponent.has_sprite());
    let seen = scene.focus_point(Focus::Opponent);
    let mid = (scene.girlfriend.as_ref().unwrap().midpoint() + scene.focus_point(Focus::Player)) / 2.0;
    assert_eq!(seen, mid);
    scene.release(&mut store);

    // Mod desativado: some o mix e a personagem.
    set_mods(&[("nenemixes", false)]);
    let (cat, rep) = select();
    assert!(!rep.players.iter().any(|p| p.key == "neneplayer"));
    assert!(!cat.songs.iter().any(|s| &*s.key == "eggnog"));

    real_mod(&repo);
    let _ = std::env::set_current_dir(std::env::temp_dir());
    let _ = std::fs::remove_dir_all(root);
}

/// Com o NENEMIXES instalado no projeto: cada chart abre com a Nene e o áudio do mod. Sem ele, não faz nada.
fn real_mod(repo: &Path) {
    let songs = repo.join("mods/nenemixes/data/songs");
    if !songs.is_dir() || !repo.join("assets").is_dir() {
        eprintln!("(pulado: mods/nenemixes não existe)");
        return;
    }
    std::env::set_current_dir(repo).expect("cwd");
    set_mods(&[("nenemixes", true)]);
    let (cat, rep) = select();
    for e in std::fs::read_dir(songs).expect("songs").flatten() {
        let id = e.file_name().to_string_lossy().into_owned();
        let s = play(&cat, &rep, "neneplayer", &id);
        let c: &Chart = &s.chart;
        assert!(c.player1.as_deref().is_some_and(|p| p.starts_with("nene-playable")), "{id}: {:?}", c.player1);
        assert_eq!(c.variation.as_deref(), Some("nene"), "{id}");
        assert!(s.audio_dir.join("Inst-nene.ogg").is_file(), "{id}: {}", s.audio_dir.display());
        assert!(!c.notes.is_empty(), "{id}");
        let mut store = Store::default();
        let mut scene = PlayScene::load_with(&mut store, c);
        eprintln!("{id}: {} em {} (sprite: {})", scene.boyfriend.name, scene.stage.name, scene.boyfriend.has_sprite());
        scene.release(&mut store);
        assert!(store.live.is_empty(), "{id}");
    }
}
