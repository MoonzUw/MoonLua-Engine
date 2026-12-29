//! Um mod da Psych inteiro, com os defeitos que aparecem nos pacotes de verdade, do disco até a cena. Um teste só: a cwd é do
//! processo.

use std::path::Path;

use moonlua_engine::assets;
use moonlua_engine::rhythm::Conductor;
use moonlua_engine::gfx::{Filter, GfxError, Tex, TexId, TextureStore};
use moonlua_engine::lua_runtime::LuaScripts;
use moonlua_engine::play::{load_audio, load_song_pick, SongPick};
use moonlua_engine::scene::PlayScene;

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

fn write(rel: &str, body: &str) {
    let p = Path::new("mods/amostra").join(rel);
    std::fs::create_dir_all(p.parent().expect("pai")).expect("pasta");
    std::fs::write(p, body).expect("arquivo");
}

#[test]
fn a_flawed_psych_pack_plays_to_the_end() {
    let root = std::env::temp_dir().join(format!("moonlua-psych-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("pasta");
    std::env::set_current_dir(&root).expect("cwd");

    // Vírgula sobrando e comentário no pack.json.
    write("pack.json", "{\n  \"name\": \"Amostra\", // o nome\n  \"runsGlobally\": false,\n}");
    // `gfVersion` duas vezes, e o `player3` antigo junto; evento e nota que ninguém conhece.
    write(
        "data/teste/teste-lunatico.json",
        r#"{"song":{"song":"Teste","bpm":120,"speed":2,"needsVoices":true,"stage":"palco","player1":"heroi","player2":"vilao",
            "gfVersion":"nene","player3":null,"gfVersion":"gf",
            "events":[[500,[["Change Character","dad","vilao2"],["Evento Inventado","1","2"]]],[900,[["Hey!","",""]]]],
            "notes":[{"mustHitSection":true,"sectionBeats":4,"sectionNotes":[[600,0,0,"Nota Inventada"],[700,1,0,"Alt Animation"],[800,4,0,"GF Sing"],]}]}}"#,
    );
    // Cenário só em Lua e scripts HScript que a engine não roda.
    write("stages/palco.lua", "function onCreate()\n makeLuaSprite('ceu', 'ceu', -100, -50)\n addLuaSprite('ceu', false)\nend");
    write("images/ceu.png", "x");
    write("scripts/janela.hx", "import openfl.Lib; Lib.application.window.close(); }}} erro");
    write("data/teste/quebrado.lua", "function onUpdate( isto não é lua");
    write("scripts/bom.lua", "function onBeatHit() end");
    for (id, voice) in [("heroi", ""), ("vilao", "voz-do-vilao"), ("vilao2", "")] {
        write(
            &format!("characters/{id}.json"),
            &format!(
                r#"{{"image":"characters/{id}","vocals_file":"{voice}","healthicon":"{id}","position":[0,0],"scale":1,"sing_duration":4,
                "animations":[{{"anim":"idle","name":"parado","fps":24,"loop":false,"indices":[],"offsets":[0,0]}},
                              {{"anim":"singLEFT","name":"nao existe no xml","fps":24,"loop":false,"indices":[],"offsets":[0,0]}}]}}"#
            ),
        );
        write(&format!("images/characters/{id}.png"), "x");
        // Um quadro sem altura no meio e o arquivo cortado no fim.
        write(
            &format!("images/characters/{id}.xml"),
            r#"<TextureAtlas><SubTexture name="parado0000" x="0" y="0" width="10" height="20"/><SubTexture name="parado0001" x="0" y="0" width="10"/>
               <SubTexture name="parado0002" x="0" y="0" width="10" height="20"/><SubTexture name="par"#,
        );
    }
    // Um décimo de silêncio; as vozes são ilegíveis de propósito: o aviso diz que arquivo a engine escolheu.
    write("songs/teste/Voices-Player.ogg", "não é ogg");
    write("songs/teste/Voices-Opponent.ogg", "não é ogg");
    write("songs/teste/Voices-voz-do-vilao.ogg", "não é ogg");
    std::fs::write("mods/amostra/songs/teste/Inst.ogg", include_bytes!("fixtures/silence.ogg")).expect("inst");

    let pick = SongPick { difficulty: Some("lunatico".into()), ..Default::default() };
    let src = load_song_pick(&assets::find_song_dir(&assets::songs_dir(), "teste"), None, &pick);
    let chart = &src.chart;
    assert_eq!((chart.name.as_str(), chart.notes.len(), chart.events.len()), ("Teste", 3, 4), "não é a música de demonstração (o `Hey!` são dois)");
    assert_eq!(chart.gf.as_deref(), Some("gf"), "vale o último gfVersion com valor");
    assert_eq!(chart.stage.as_deref(), Some("palco"));

    let mut s = PlayScene::load_with(&mut Store::default(), chart);
    assert_eq!(s.opponent.name, "vilao");
    let setup = s.stage.data.setup.as_ref().expect("o cenário veio do Lua");
    assert!(setup.props.iter().any(|p| p.image == "ceu"));

    // Os scripts ruins não levam os bons.
    let lua = LuaScripts::load(chart, &[]);
    assert_eq!((lua.len(), lua.active()), (2, 2), "o do cenário e o bom");

    let audio = load_audio(chart, &src.audio_dir);
    let warned = audio.warnings().join("\n");
    assert!(warned.contains("Voices-Player.ogg") && warned.contains("Voices-voz-do-vilao.ogg"), "{warned}");
    assert!(!warned.contains("Voices-Opponent.ogg"), "o `vocals_file` do personagem vence: {warned}");

    // A troca acontece na hora do evento e desfaz no recomeço.
    let conductor = Conductor::new(chart);
    for i in 1..=60 {
        let now = f64::from(i) * 16.0;
        s.update(0.016, now, &conductor, chart, false, false);
        if now < 500.0 {
            assert_eq!(s.opponent.name, "vilao");
        }
    }
    assert_eq!(s.opponent.name, "vilao2");
    s.reset();
    assert_eq!(s.opponent.name, "vilao");

    let _ = std::env::set_current_dir(std::env::temp_dir());
    let _ = std::fs::remove_dir_all(&root);
}
