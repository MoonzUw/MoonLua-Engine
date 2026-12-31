//! Um cenário do NightmareVision (`stages/<id>.json` com os lugares, `stages/<id>.hxs` com as camadas) num mod de mentira: o que fica
//! atrás e na frente, quem entra no lugar de quem, quem canta fora do lugar, um vídeo que falta, os ícones de `data/icons.json`, as setas
//! de `noteskins/` e o tipo de nota de um `.hxs`. Um teste só: a cwd e os mods são do processo.

use std::path::Path;

use moonlua_engine::gfx::{Filter, GfxError, RenderCmd, RenderList, Tex, TexId, TextureStore, LOGICAL_HD};
use moonlua_engine::play::{load_song_pick, SongPick};
use moonlua_engine::rhythm::Conductor;
use moonlua_engine::scene::PlayScene;
use moonlua_engine::stage_setup::{Aim, Change, GIRLFRIEND, OPPONENT, PLAYER};

#[derive(Default)]
struct Store {
    next: u32,
    files: Vec<(u32, String)>,
    uploads: Vec<[u32; 2]>,
}

impl TextureStore for Store {
    fn load_image(&mut self, path: &Path, _: Filter) -> Result<Tex, GfxError> {
        self.next += 1;
        self.files.push((self.next, path.file_stem().expect("nome").to_string_lossy().into_owned()));
        Ok(Tex { id: TexId(self.next), w: 64.0, h: 64.0 })
    }
    fn upload_rgba(&mut self, w: u32, h: u32, _: &[u8], _: Filter) -> Result<Tex, GfxError> {
        self.next += 1;
        self.uploads.push([w, h]);
        Ok(Tex { id: TexId(self.next), w: w as f32, h: h as f32 })
    }
    fn release(&mut self, _: TexId) {}
}

fn write(rel: &str, body: impl AsRef<[u8]>) {
    let p = Path::new("mods/noite").join(rel);
    std::fs::create_dir_all(p.parent().expect("pai")).expect("pasta");
    std::fs::write(p, body).expect("arquivo");
}

/// Um PNG de verdade, 64×64, numa cor só: a arte dos ícones é decodificada.
fn png() -> Vec<u8> {
    let crc = |b: &[u8]| !b.iter().fold(!0u32, |c, v| (0..8).fold(c ^ u32::from(*v), |c, _| if c & 1 == 1 { c >> 1 ^ 0xEDB8_8320 } else { c >> 1 }));
    let chunk = |kind: &[u8], data: &[u8]| [&(data.len() as u32).to_be_bytes()[..], kind, data, &crc(&[kind, data].concat()).to_be_bytes()].concat();
    let raw: Vec<u8> = (0..64).flat_map(|_| std::iter::once(0).chain([200, 40, 90, 255].repeat(64))).collect();
    let (a, b) = raw.iter().fold((1u32, 0u32), |(a, b), v| ((a + u32::from(*v)) % 65521, (b + a + u32::from(*v)) % 65521));
    let n = raw.len() as u16;
    let z = [&[0x78, 1, 1][..], &n.to_le_bytes(), &(!n).to_le_bytes(), &raw, &(b << 16 | a).to_be_bytes()].concat();
    let head = [&64u32.to_be_bytes()[..], &64u32.to_be_bytes(), &[8, 6, 0, 0, 0]].concat();
    [b"\x89PNG\r\n\x1a\n".to_vec(), chunk(b"IHDR", &head), chunk(b"IDAT", &z), chunk(b"IEND", &[])].concat()
}

fn image(name: &str, prefixes: &[&str]) {
    write(&format!("images/{name}.png"), png());
    if !prefixes.is_empty() {
        let frames: String = prefixes.iter().flat_map(|p| (0..4).map(move |i| format!(r#"<SubTexture name="{p}{i:04}" x="0" y="0" width="40" height="60"/>"#))).collect();
        write(&format!("images/{name}.xml"), format!(r#"<TextureAtlas imagePath="a.png">{frames}</TextureAtlas>"#));
    }
}

fn person(id: &str, at: [i32; 2]) {
    image(&format!("characters/{id}"), &["parado", "esq", "baixo", "cima", "dir"]);
    let anims: Vec<String> = [("idle", "parado"), ("singLEFT", "esq"), ("singDOWN", "baixo"), ("singUP", "cima"), ("singRIGHT", "dir")]
        .iter()
        .map(|(a, n)| format!(r#"{{"anim":"{a}","name":"{n}","fps":24,"loop":false,"indices":[],"offsets":[0,0]}}"#))
        .collect();
    write(
        &format!("characters/{id}.json"),
        format!(r#"{{"image":"characters/{id}","healthicon":"rosto","position":[{},{}],"camera_position":[0,0],"scale":1,"sing_duration":4,"flip_x":false,"no_antialiasing":false,"healthbar_colors":[1,2,3],"animations":[{}]}}"#, at[0], at[1], anims.join(",")),
    );
}

/// O jeito de um cenário dele: variável sem `var`, vírgula esquecida numa lista, cortina que espera um vídeo e a troca no meio da música.
const STAGE: &str = r#"
addHaxeLibrary('MenuDoMod', 'meta.states');
var fundo:FlxSprite;
var cortina:FlxSprite;
var filme:PsychVideoSprite;
var amigo:Character;
var guardados = [ "vilao2"
    "amigo", ];
function onLoad() {
    for (p in guardados) Character.preload(p);
    fundo = new FlxSprite(-100, -50).loadGraphic(Paths.image("stages/noite/fundo"));
    fundo.antialiasing = ClientPrefs.globalAntialiasing;
    add(fundo);
    luz = new FlxSprite(-100, -50).loadGraphic(Paths.image("stages/noite/luz"));
    foreground.add(luz);
    sombra = new FlxSprite().loadGraphic(Paths.image("Sombra"));
    add(sombra);
    var some = new FlxSprite().loadGraphic(Paths.image("stages/noite/some"));
    add(some);
    amigo = new Character(700, 80, "Amigo");
    add(amigo);
    cortina = new FlxSprite(-200, -200).makeGraphic(FlxG.width*2, FlxG.height*2, FlxColor.BLACK);
    cortina.cameras = [game.camOther];
    add(cortina);
    filme = new PsychVideoSprite();
    filme.addCallback('onEnd', ()->{ cortina.visible = false; filme.kill(); });
    filme.load(Paths.video('transitions/nada'), [PsychVideoSprite.muted]);
    add(filme);
    PlayState.instance.useSingArrays = true;
}
function onCreatePost() {
    sombra.setPosition(game.dad.x + 10, game.dad.y + game.dad.frameHeight);
    game.hud.style = "Azul";
}
function onSongStart() { filme.play(); }
function presongCutscene() { if (PlayState.isStoryMode) add(new FlxSprite().loadGraphic(Paths.image("stages/noite/abertura"))); }
function onSectionHit() { game.defaultCamZoom = PlayState.SONG.notes[curSection].mustHitSection ? 0.9 : 0.6; }
function onEvent(name, v1, v2) {
    if (name == "Cena") switch (v1) {
        case "troca":
            dad.color = 0xFF204060;
            dad.load("vilao2");
            dad.playAnim("singUP", true);
            game.isCameraOnForcedPos = true;
            game.camFollow.set(320, 240);
        case "dupla":
            PlayState.instance.opponentSingArray = [amigo];
            fundo.alpha = 1;
            FlxTween.tween(fundo, {"alpha": 0.5}, 1);
    }
}
"#;

#[test]
fn a_nightmare_stage_is_built_by_its_script() {
    let root = std::env::temp_dir().join(format!("moonlua-nmv-stage-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("pasta");
    std::env::set_current_dir(&root).expect("cwd");
    // SAFETY: antes de qualquer outra thread deste processo.
    unsafe { std::env::set_var("MOONLUA_CONFIG_DIR", root.join("config")) };
    person("heroi", [10, 20]);
    person("vilao", [-30, 40]);
    person("vilao2", [5, 6]);
    person("amigo", [0, 0]);
    person("moca", [0, 0]);
    person("gfnova", [7, 8]);
    for i in ["stages/noite/fundo", "stages/noite/luz", "Sombra"] {
        image(i, &[]);
    }
    image("ui/barra", &["Bom", "Ruim"]);
    image("notes/papelao", &["arrowLEFT", "arrowDOWN", "arrowUP", "arrowRIGHT", "purple0", "blue0", "green0", "red0", "left press", "down press", "up press", "right press", "left confirm", "down confirm", "up confirm", "right confirm"]);
    image("notes/acida", &["purple0", "blue0", "green0", "red0"]);
    write("noteskins/papelao.hx", "// a pele\nfunction bfSkin() { return \"notes/papelao\"; }\nfunction dadSkin() { return \"notes/papelao\"; }");
    write("custom_notetypes/Acida.hxs", "function setupNote(note) {\n    note.texture = \"notes/acida\";\n    note.ignoreNote = true;\n}");
    write("data/icons.json", r#"{"heroi": {"image": "ui/barra", "idle": "Bom", "losing": "Ruim"}, "vilao": {"image": "characters/vilao", "idle": "parado", "clip": [5, 5, 30, 20]}}"#);
    write("stages/noite.json", r#"{"directory":"","defaultZoom":0.7,"isPixelStage":false,"boyfriend":[800,300],"girlfriend":[500,200],"opponent":[200,250],"hide_girlfriend":false,"camera_boyfriend":[0,0],"camera_opponent":[0,0],"camera_girlfriend":[0,0],"camera_speed":1}"#);
    write("stages/noite.hxs", STAGE);
    write("songs/canto/Inst.ogg", "");
    write(
        "data/canto/canto-hard.json",
        r#"{"song":{"song":"Canto","bpm":120,"speed":2,"needsVoices":false,"player1":"heroi","player2":"vilao","gfVersion":"moca","stage":"Noite","arrowSkin":"papelao","notes":[
            {"mustHitSection":false,"sectionBeats":4,"sectionNotes":[[1000,0,0]]},{"mustHitSection":true,"sectionBeats":4,"sectionNotes":[[2500,1,0],[2700,2,0,"Acida"]]},
            {"mustHitSection":false,"sectionBeats":4,"sectionNotes":[[5000,3,0]]}],
            "events":[[3000,[["Cena","troca",""]]],[4000,[["Cena","dupla",""]]],[5500,[["Camera Zoom","2","0.5, quadOut"]]],[6500,[["Change Character","dad","gfnova"]]]]}}"#,
    );
    let src = load_song_pick(Path::new("mods/noite/songs/canto"), Some("hard"), &SongPick::default());
    assert_eq!(src.chart.stage.as_deref(), Some("Noite"), "o arquivo se chama noite.hxs");

    let mut store = Store::default();
    let mut scene = PlayScene::load_with(&mut store, &src.chart);
    let setup = scene.stage.data.setup.clone().expect("montado pelo script");
    let named = |n: &str| setup.props.iter().position(|p| p.image.ends_with(n)).unwrap_or_else(|| panic!("falta {n}: {:?}", setup.props.iter().map(|p| &p.image).collect::<Vec<_>>()));

    // Altura: fundo < sombra < amigo < elenco < luz. O que não existe não vira nada, e a abertura do modo história não entra.
    let slots = scene.stage.data.slots.expect("cada um tem uma altura");
    let z = |n: &str| setup.props[named(n)].z;
    assert!(z("fundo") < z("Sombra") && z("Sombra") < z("amigo") && z("amigo") < slots.girlfriend.z, "{slots:?}");
    assert!(slots.girlfriend.z < slots.opponent.z && slots.opponent.z < slots.boyfriend.z && slots.boyfriend.z < z("luz"), "{slots:?}");
    assert!(setup.props.iter().all(|p| !p.image.ends_with("some") && !p.image.ends_with("abertura")));
    // O script vê o personagem onde ele é desenhado: o lugar do cenário mais o ajuste do JSON dele.
    assert_eq!(setup.props[named("Sombra")].pos, [200.0 - 30.0 + 10.0, 250.0 + 40.0 + 60.0]);
    assert_eq!((scene.opponent.pos.x, scene.opponent.pos.y), (170.0, 290.0));

    // A cortina cobre até o HUD e abre quando a música começa, porque o vídeo dela não existe.
    let curtain = setup.props.iter().position(|p| p.solid.is_some()).expect("cortina");
    assert!(setup.props[curtain].screen && setup.props[curtain].over_hud && setup.props[curtain].alpha == 1.0);
    let opens = setup.cues.iter().find(|c| c.change == Change::PropAlpha(curtain, 0.0)).expect("abre");
    assert!((0.0..500.0).contains(&opens.at_ms), "{opens:?}");

    // As trocas, a câmera e quem canta.
    let at = |c: &Change| setup.cues.iter().find(|q| q.change == *c).map(|q| q.at_ms);
    assert_eq!(at(&Change::Wear(OPPONENT, "vilao2".into())), Some(3000.0));
    assert_eq!(at(&Change::Camera(Some([320.0, 240.0]))), Some(3000.0));
    assert_eq!(at(&Change::Mute(OPPONENT, true)), Some(4000.0));
    assert!(!setup.cues.iter().any(|c| matches!(c.change, Change::Mute(PLAYER, true))));
    assert_eq!([at(&Change::Zoom(0.6)), at(&Change::Zoom(0.9))], [Some(0.0), Some(2000.0)]);
    let zoom = setup.cues.iter().find(|c| c.change == Change::Zoom(1.2)).expect("o evento de zoom é da engine de lá");
    assert_eq!((zoom.at_ms, zoom.seconds), (5500.0, 0.5));
    // Um oponente que é a GF fica no lugar dela, e ela some, como na Psych.
    let when = [Change::Move(OPPONENT, Aim::X, 500.0), Change::Move(OPPONENT, Aim::Y, 200.0), Change::CharAlpha(GIRLFRIEND, 0.0)].map(|c| at(&c));
    assert_eq!(when, [Some(6500.0); 3]);
    let friend = named("amigo");
    let sang = setup.cues.iter().find(|c| matches!(&c.change, Change::PropPlay(i, a, _) if *i == friend && a == "singRIGHT")).expect("o amigo canta pelo oponente");
    assert_eq!(sang.at_ms, 5000.0);

    // Na partida: a troca acontece, e o tween parte do valor que o script pôs.
    let (back, clock) = (named("fundo"), Conductor::new(&src.chart));
    for ms in (-1900..=4500).step_by(50) {
        scene.update(0.05, f64::from(ms), &clock, &src.chart, false, false);
    }
    assert_eq!(scene.opponent.name, "vilao2");
    assert_eq!(scene.opponent.tint().map(|v| (v * 255.0).round()), [32.0, 64.0, 96.0], "quem entra pelo `load()` herda a cor");
    let shown = scene.stage.states[back].alpha.expect("mudou");
    assert!((0.7..0.8).contains(&shown), "a meio caminho de 1 para 0.5: {shown}");

    // Ícones: os dois quadros da folha da barra, e o pedaço do personagem; quem entrou depois não tem um, e fica com o do JSON dele.
    assert_eq!((scene.icons.player.id.as_str(), scene.icons.opponent.id.as_str()), ("heroi", "rosto"));
    assert!(store.uploads.contains(&[80, 60]) && store.uploads.contains(&[60, 20]), "{:?}", store.uploads);

    // As setas e a nota especial.
    let loaded = |n: &str| store.files.iter().any(|f| f.1 == n);
    assert!(loaded("papelao") && loaded("acida"), "{:?}", store.files);
    assert!(scene.notes.rule("Acida").expect("regra").traits.avoid);

    // Desenhado: o fundo antes do oponente, e a luz depois do jogador.
    let mut out = RenderList::default();
    out.begin(LOGICAL_HD);
    scene.render_world(&mut out);
    let id = |n: &str| store.files.iter().find(|f| f.1 == n).map(|f| TexId(f.0)).expect("textura");
    let order = |t: TexId| out.cmds().iter().position(|c| matches!(c, RenderCmd::Quad { tex, .. } if *tex == t)).expect("desenhado");
    assert!(order(id("fundo")) < order(id("vilao2")) && order(id("heroi")) < order(id("luz")));

    let _ = std::env::set_current_dir(std::env::temp_dir());
    let _ = std::fs::remove_dir_all(&root);
}
