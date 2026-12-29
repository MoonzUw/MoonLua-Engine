//! `data/eventhooks.json`, `data/songcast.json`, a munição do `data/notekinds.json` e as trocas de personagem pedidas por Lua, do overlay de um mod da Psych no disco até a cena. Um teste só: a cwd
//! é do processo.

use std::path::Path;

use moonlua_engine::gfx::{Filter, GfxError, Tex, TexId, TextureStore};
use moonlua_engine::modifiers::Mechanics;
use moonlua_engine::play::{load_song_pick, SongPick};
use moonlua_engine::rhythm::Conductor;
use moonlua_engine::scene::PlayScene;
use moonlua_engine::stage_setup::{Change, Effect, OPPONENT};

#[derive(Default)]
struct Store(u32);
impl TextureStore for Store {
    fn load_image(&mut self, _: &Path, _: Filter) -> Result<Tex, GfxError> {
        self.0 += 1;
        Ok(Tex { id: TexId(self.0), w: 64.0, h: 64.0 })
    }
    fn upload_rgba(&mut self, w: u32, h: u32, _: &[u8], _: Filter) -> Result<Tex, GfxError> {
        Err(GfxError::Size { w, h, reason: "não usado" })
    }
    fn release(&mut self, _: TexId) {}
}

fn write(rel: &str, body: impl AsRef<[u8]>) {
    let p = Path::new("mods").join(rel);
    std::fs::create_dir_all(p.parent().expect("pai")).expect("pasta");
    std::fs::write(p, body).expect("arquivo");
}

fn load(level: Mechanics) -> PlayScene {
    let mut src = load_song_pick(Path::new("mods/amostra/songs/teste"), Some("hard"), &SongPick::default());
    assert_eq!(src.chart.name, "Teste", "{}", src.label);
    src.chart.files.modifiers.mechanics = level;
    PlayScene::load_with(&mut Store::default(), &src.chart)
}

#[test]
fn the_overlay_teaches_the_events_of_a_psych_mod() {
    let root = std::env::temp_dir().join(format!("moonlua-hooks-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("pasta");
    std::env::set_current_dir(&root).expect("cwd");
    write("amostra/pack.json", r#"{"name":"Amostra"}"#);
    write("amostra/songs/teste/Inst.ogg", "x");
    write(
        "amostra/data/teste/teste-hard.json",
        r#"{"song":{"song":"Teste","bpm":120,"stage":"palco","player1":"bf","player2":"dad","ammo":{"Bala":2},
            "events":[[1000,[["Ataque","",""]]],[3000,[["Sobe","600",""]]],[3500,[["Sobe Sem Arte","600",""]]]],
            "notes":[{"mustHitSection":true,"sectionNotes":[[100,0,0,"Bala"],[8000,1,0]]}]}}"#,
    );
    write("amostra/stages/palco.lua", "function onCreate()\n makeLuaSprite('ceu', 'ceu', -100, -50)\n addLuaSprite('ceu', false)\nend");
    // Cabeçalho de PNG: 64x64.
    let png = [b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".as_slice(), &64u32.to_be_bytes(), &64u32.to_be_bytes(), &[8, 6, 0, 0, 0]].concat();
    write("amostra/images/ceu.png", &png);
    write("amostra/images/lava.png", &png);
    write("amostra/sounds/aviso.ogg", "x");
    write(
        ".overlay/amostra/data/eventhooks.json",
        r#"{"events":{
            "Ataque":{"byStage":{"palco":"Salto"}},
            "Salto":{"attack":{"cues":[{"sound":"aviso"}],"hit":{"beats":2},"harm":{"health":1.2}}},
            "Sobe":{"slide":{"image":"lava","at":[0,750]}},
            "Sobe Sem Arte":{"slide":{"image":"nao-existe","at":[0,750]}}}}"#,
    );
    write(".overlay/amostra/data/notekinds.json", r#"{"kinds":{"Bala":{"ammo":{"limit":9}}}}"#);
    let songs = root.join("mods/amostra/songs");
    // SAFETY: único teste deste binário; nenhuma outra thread lê o ambiente agora.
    unsafe { std::env::set_var("MOONLUA_CONFIG_DIR", root.join("cfg")) };
    // Aqui vale o caminho de quem não troca as folhas durante a música: o que os scripts pedem tem um teto.
    // SAFETY: idem.
    unsafe { std::env::set_var("MOONLUA_STREAM", "0") };
    assert!(songs.is_dir());

    let s = load(Mechanics::default());
    let setup = s.stage.data.setup.as_ref().expect("montado");
    let moves = setup.moves.as_ref().expect("a janela do ataque");
    assert_eq!(moves.windows.iter().map(|w| w.close_ms).collect::<Vec<_>>(), [2000.0]);
    assert!(moves.windows[0].always.iter().any(|t| matches!(&t.effect, Effect::Sound(p, _) if p == "sounds/aviso.ogg")));
    // O sprite do script e a imagem do evento; a que falta não entra nem derruba as outras.
    assert_eq!(setup.props.iter().map(|p| p.image.as_str()).collect::<Vec<_>>(), ["ceu", "lava"]);
    assert!(setup.cues.iter().any(|c| c.at_ms == 3000.0 && c.change == Change::PropPos(1, [0.0, 600.0])));
    assert_eq!(s.notes.magazine().rounds().iter().map(|r| r.limit).collect::<Vec<_>>(), [2], "o chart vence o arquivo do mod");

    // Mecânicas desligadas: sem golpe, com a lava.
    let s = load(Mechanics::Off);
    let setup = s.stage.data.setup.as_ref().expect("montado");
    assert!(setup.moves.is_none() && setup.props.len() == 2);

    // Trocas pedidas pelo script do cenário, e a GF que o mod usa de verdade.
    let frame = r#"<TextureAtlas imagePath="x.png"><SubTexture name="idle0000" x="0" y="0" width="64" height="64"/></TextureAtlas>"#;
    for (id, scale) in [("vilao", 0.5), ("vilaoV2", 2.0), ("gfcerta", 1.0)] {
        write(&format!("amostra/images/characters/{id}.png"), &png);
        write(&format!("amostra/images/characters/{id}.xml"), frame);
        let json = format!(r#"{{"image":"characters/{id}","scale":{scale},"position":[10,20],"healthicon":"{id}","sing_duration":4,
            "animations":[{{"anim":"idle","name":"idle","fps":24,"loop":false,"indices":[],"offsets":[0,0]}}]}}"#);
        write(&format!("amostra/characters/{id}.json"), json);
    }
    // Uma folha que não cabe na placa de ninguém.
    write("amostra/images/characters/gigante.png", [b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".as_slice(), &30000u32.to_be_bytes(), &30000u32.to_be_bytes(), &[8, 6, 0, 0, 0]].concat());
    write("amostra/images/characters/gigante.xml", frame);
    let small = std::fs::read_to_string("mods/amostra/characters/vilao.json").expect("json");
    write("amostra/characters/gigante.json", small.replace("vilao", "gigante"));
    let chart = std::fs::read_to_string("mods/amostra/data/teste/teste-hard.json").expect("chart");
    write("amostra/data/teste/teste-hard.json", chart.replace(r#""player2":"dad""#, r#""player2":"vilao","gfVersion":"gf""#));
    write(
        ".overlay/amostra/stages/palco.lua",
        "function onEvent(n)
           if n == 'Sobe' then triggerEvent('Change Character', '1', 'vilaoV2') end
           if n == 'Sobe Sem Arte' then triggerEvent('Change Character', '1', 'fantasma'); triggerEvent('Change Character', '1', 'gigante') end
         end",
    );
    write(".overlay/amostra/data/songcast.json", r#"{"girlfriend":{"teste":"gfcerta"}}"#);
    let mut src = load_song_pick(Path::new("mods/amostra/songs/teste"), Some("hard"), &SongPick::default());
    assert_eq!(src.chart.gf.as_deref(), Some("gfcerta"));
    src.chart.files.modifiers.mechanics = Mechanics::Off;
    let mut s = PlayScene::load_with(&mut Store::default(), &src.chart);
    // Folha de 64: na Psych a escala cresce em volta do meio dela, e a caixa não sai do lugar.
    let (at, corner) = (s.opponent.pos, s.opponent.anim_rect(s.opponent.pos).0);
    assert_eq!((corner.x - at.x, corner.y - at.y), (16.0, 16.0));
    let c = Conductor::new(&src.chart);
    let mut names = Vec::new();
    for i in 0..300 {
        s.update(1.0 / 60.0, f64::from(i) * 1000.0 / 60.0, &c, &src.chart, false, false);
        if names.last() != Some(&s.opponent.name) {
            names.push(s.opponent.name.clone());
        }
    }
    assert_eq!(names, ["vilao", "vilaoV2"], "quem não existe ou não cabe não entra, e a música segue");
    let corner = s.opponent.anim_rect(s.opponent.pos).0;
    assert_eq!((corner.x - at.x, corner.y - at.y), (-32.0, -32.0));
    assert_eq!(s.drift()[OPPONENT].y, 0.0);
    s.reset();
    assert_eq!(s.opponent.name, "vilao");
    // Sem a arte da GF pedida, fica a do chart.
    write(".overlay/amostra/data/songcast.json", r#"{"girlfriend":{"teste":"naotem"}}"#);
    let src = load_song_pick(Path::new("mods/amostra/songs/teste"), Some("hard"), &SongPick::default());
    assert_eq!(src.chart.gf.as_deref(), Some("gf"));

    // Arquivo estragado: a música abre como antes.
    std::fs::remove_file("mods/.overlay/amostra/stages/palco.lua").expect("o do mod volta");
    write(".overlay/amostra/data/eventhooks.json", "{ isto não é json");
    let s = load(Mechanics::default());
    let setup = s.stage.data.setup.as_ref().expect("montado");
    assert!(setup.moves.is_none() && setup.props.len() == 1);
    let _ = std::fs::remove_dir_all(&root);
}
