use super::*;

/// Tamanhos inventados: imagens de 1000x500 e folhas de 200x100 (animação `p2`: 100x100).
struct Fake;

impl Art for Fake {
    fn image(&self, path: &str) -> Option<[f32; 2]> {
        (path != "falta").then_some([1000.0, 500.0])
    }

    fn sheet(&self, _: &str, prefix: Option<&str>) -> Option<[f32; 2]> {
        Some(if prefix == Some("p2") { [100.0, 100.0] } else { [200.0, 100.0] })
    }

    fn frames(&self, _: &str, prefix: &str) -> usize {
        if prefix.starts_with("trecho") { 12 } else { 6 }
    }

    fn pose(&self, _: &str, _: &str) -> Option<(usize, f32, bool)> {
        Some((6, 12.0, false))
    }

    fn video(&self, name: &str) -> Option<(PathBuf, [f32; 2])> {
        (name != "x").then(|| (PathBuf::from(format!("{name}.mp4")), [1920.0, 1080.0]))
    }

    fn character(&self, id: &str) -> Option<CharFacts> {
        let base = CharFacts {
            scale: 1.0,
            offsets: [0.0; 2],
            camera: [0.0; 2],
            sheet_frame: [300.0, 400.0],
            idle_frame: [200.0, 400.0],
            frozen_hitbox: false,
            zero_offset: false,
        };
        Some(match id {
            "bf" | "bf2" => base,
            "gelado" => CharFacts { scale: 2.0, frozen_hitbox: true, ..base },
            "zerado" => CharFacts { scale: 2.0, zero_offset: true, ..base },
            "grande" => CharFacts { scale: 2.0, offsets: [10.0, 20.0], camera: [1.0, 2.0], ..base },
            _ => return None,
        })
    }
}

fn setup(stage: &str, song: Option<&str>, modules: &[(&str, &str)], title: &str, opponent: &str) -> Option<StageSetup> {
    setup_with(stage, song, modules, &[], title, opponent)
}

fn setup_with(stage: &str, song: Option<&str>, modules: &[(&str, &str)], library: &[(&str, &str)], title: &str, opponent: &str) -> Option<StageSetup> {
    let owned = |l: &[(&str, &str)]| l.iter().map(|(n, t)| (n.to_string(), t.to_string())).collect();
    let scripts = Scripts { stage, song, modules: owned(modules), library: owned(library) };
    let draft = Draft {
        name: "sala",
        zoom: 0.5,
        characters: [([770.0, 450.0], [0.0; 2], [1.0; 2]), ([100.0, 100.0], [5.0, 0.0], [1.0; 2]), ([100.0, 100.0], [0.0; 2], [1.0; 2])],
    };
    let cast = Cast { title: title.into(), song: title.to_lowercase(), names: [Some("bf".into()), Some(opponent.into()), None], end_ms: 60_000.0, ..Default::default() };
    with_deep_stack(|| run(&scripts, &draft, &cast, &Fake))
}

/// Mudança na hora, num step a 100 BPM.
fn cue(step: i64, change: Change) -> Cue {
    Cue { at_ms: step as f64 * 150.0, seconds: 0.0, ease: Ease::Linear, repeat: Repeat::Once, from: None, change }
}

const STAGE: &str = r#"
class Sala extends Stage {
  var fundo:FlxSprite; public var luz:FlxSprite = null; var grupo:FlxTypedGroup<FlxSprite>; var lista:Array<Int> = [1, 2];
  function new() { super('sala'); }
  override function onCreate(event:ScriptEvent):Void {
    super.onCreate(event);
    var moldura = new FlxSprite(0, FlxG.height * 0.5).loadGraphic(Paths.image('moldura'));
    moldura.screenCenter(0x01); moldura.cameras = [PlayState.instance.camHUD]; PlayState.instance.add(moldura);
    if (PlayState.instance.currentChart.songName.toLowerCase() == 'noite') {
      this._data.cameraZoom = 0.8;
      fundo = new FlxSprite(0, 0).loadGraphic(Paths.image('noite', "shared"));
      fundo.setGraphicSize(Std.int(fundo.width * 2)); fundo.updateHitbox();
      fundo.x = (1280 - fundo.width) / 2; fundo.y -= -25;
      if (!Save.instance.modOptions["semfundo"]) PlayState.instance.currentStage.add(fundo);
      fundo.zIndex = 99;
      luz = new FlxSprite(10, 20); luz.frames = Paths.getSparrowAtlas('luz');
      luz.animation.addByPrefix('a', 'p2', 12, false); luz.alpha = 0.0001; luz.blend = 0; luz.zIndex = 300;
      luz.setGraphicSize(Std.int(luz.width * 3));
      add(luz);
      grupo = new FlxTypedSpriteGroup(); grupo.zIndex = 5; add(grupo);
      for (i in 0...2) { var g = new FlxSprite(i * 100, 0).loadGraphic(Paths.image('g')); grupo.add(g); }
      var some = new FlxSprite().loadGraphic(Paths.image('nunca')); some.alpha = 0.0001; add(some);
    } else {
      var dia = new FlxSprite(1, 2).loadGraphic(Paths.image('dia')); add(dia);
      var x = new FlxSprite().loadGraphic(Paths.image('falta')); add(x);
    }
    new FlxTimer().start(1, function(t:FlxTimer) { fundo.x = 9999; });
  }
  function onSongLoaded(event):Void {
    getDad().x = 100 + getDad().globalOffsets[0]; getDad().y = 100;
    getBoyfriend().setPosition(700, 300);
    switch (getDad().characterId) {
      case 'gelado': getDad().x -= 50;
      case 'zerado' | 'outro': getDad().y += 7;
      default: getDad().y += 1000;
    }
    if (DadExists()) getDad().scrollFactor.set(0.9, 0.8);
    getDad().alpha = coisaDesconhecida.valor;
    getDad().y += naoSei;
  }
  function onStepHit(event) {
    if (event.step == 64) { PlayState.instance.currentCameraZoom = 1.2; luz.alpha = 1; luz.visible = true; }
    if (event.step == 32) FlxTween.tween(fundo, {x: fundo.x - 100}, 0.5, {ease: FlxEase.quadOut});
  }
  function onBeatHit(event) { if (event.beat % 2 == 0 && luz != null) luz.animation.play('a', true); }
  function quebrada() { this is not ( haxe }
  function DadExists() { PlayState.instance.currentStage.getDad() != null; }
}"#;

const CAMERA: &str = r#"class Cam extends Module { function new() { super('Cam'); }
  var pos:Array<Float> = [0, 0]; var folga = 0;
  function onUpdate(e) { getDad().cameraFocusPoint.x = 1; var m = dad.getMidpoint(); }
  function margem() { switch (PlayState.instance.currentChart.stage) { case('sala'): folga = -200; } }
  function calcula() {
    var dad = PlayState.instance.currentStage.getDad();
    pos[0] = dad.getMidpoint().x + 10; pos[1] = dad.getMidpoint().y + folga;
    dad.cameraFocusPoint.x = pos[0]; dad.cameraFocusPoint.y = pos[1];
  } }"#;

#[test]
fn each_song_gets_its_own_background_zoom_and_changes() {
    let s = setup(STAGE, None, &[], "Noite", "gelado").unwrap();
    assert_eq!(s.zoom, 0.8);
    let images: Vec<&str> = s.props.iter().map(|p| p.image.as_str()).collect();
    assert_eq!(images, ["g", "g", "shared:noite", "luz"], "por zIndex, sem o que nunca aparece nem o HUD");
    let (bg, light) = (&s.props[2], &s.props[3]);
    assert_eq!((bg.pos, bg.scale, bg.z), ([-360.0, 25.0], [2.0, 2.0], 99), "o temporizador não roda na montagem");
    // Sem `updateHitbox`, a escala cresce em volta do meio: 10 - 100 * 2.
    assert_eq!((light.pos, light.scale, light.alpha, light.blend), ([-190.0, -80.0], [3.0, 3.0], 0.0, Blend::Additive));
    assert_eq!((light.dance_every, light.anims.first().map(|a| a.1.fps)), (2.0, Some(12.0)));
    assert_eq!(s.hud.len(), 1);
    assert_eq!(s.hud[0].pos, [140.0, 360.0]);
    let want = [
        Cue { seconds: 0.5, ease: Ease::parse("quadOut", ""), from: Some([-360.0, 25.0]), ..cue(32, Change::PropPos(2, [-460.0, 25.0])) },
        cue(64, Change::Zoom(1.2)),
        cue(64, Change::PropAlpha(3, 1.0)),
    ];
    assert_eq!(s.cues, want);

    let s = setup(STAGE, None, &[], "Dia", "gelado").unwrap();
    assert_eq!((s.zoom, s.props.len(), s.props[0].image.as_str(), s.props[0].pos), (0.5, 1, "dia", [1.0, 2.0]));
}

#[test]
fn characters_follow_the_flixel_box_rules() {
    let dad = |id: &str| setup(STAGE, None, &[], "Noite", id).unwrap().characters[OPPONENT].clone().unwrap();
    // Caixa congelada no primeiro quadro da folha (300x400), escala 2 em volta do meio dele.
    let frozen = dad("gelado");
    assert_eq!((frozen.pos, frozen.scale, frozen.scroll, frozen.alpha), ([50.0 - 150.0, 100.0 - 200.0], 2.0, [0.9, 0.8], 1.0));
    // `offset` zerado: em volta do meio do idle (200x400).
    assert_eq!(dad("zerado").pos, [0.0, 107.0 - 200.0]);
    // Comum: o canto da caixa já escalada, com os offsets globais.
    assert_eq!(dad("grande").pos, [110.0, 1100.0]);
    assert_eq!(setup(STAGE, None, &[], "Noite", "grande").unwrap().characters[PLAYER].as_ref().unwrap().pos, [700.0, 300.0]);
}

#[test]
fn camera_comes_from_the_module_and_follows_its_list() {
    let song = "class S extends Song { function onStepHit(event) { if (event.step == 10) {
        var m = ModuleHandler.getModule('Cam'); m.scriptGet('pos')[1] = 50 + m.scriptGet('folga'); } } }";
    let s = setup(STAGE, Some(song), &[("Cam", CAMERA)], "Dia", "gelado").unwrap();
    // x = 50 + 300/2 + 10; y = 100 + 400/2: a folga só vale com a música andando.
    assert_eq!(s.characters[OPPONENT].as_ref().unwrap().camera, [210.0, 300.0]);
    let [Cue { at_ms: 1500.0, change: Change::Character(OPPONENT, p), .. }, ..] = s.cues.as_slice() else { panic!("{:?}", s.cues) };
    assert_eq!(p.camera, [210.0, -150.0]);
}

#[test]
fn a_song_can_swap_a_character() {
    let song = "class S extends Song { function onStepHit(event) { if (event.step == 8) {
        var novo = CharacterDataParser.fetchCharacter('bf2');
        if (novo != null) PlayState.instance.currentStage.addCharacter(novo, CharacterType.BF);
        PlayState.instance.currentStage.getBoyfriend().x = 5; } } }";
    let s = setup(STAGE, Some(song), &[], "Dia", "gelado").unwrap();
    let swap = s.cues.iter().find_map(|c| if let Change::Character(PLAYER, p) = &c.change { Some((c.at_ms, p.id.as_str(), p.pos)) } else { None });
    assert_eq!(swap, Some((1200.0, "bf2", [5.0, 300.0])));
}

#[test]
fn what_cannot_be_followed_leaves_the_presets() {
    for bad in ["", "class", "class A {", "class A extends Stage { function new() {} }", "{{{{", "class A { function onCreate( { }"] {
        assert_eq!(setup(bad, None, &[], "Dia", "bf"), None, "{bad}");
    }
    assert_eq!(setup(STAGE, None, &[], "Dia", "desconhecido"), None, "sem as medidas de um cantor");
    // Laços e recursão sem fim param no limite.
    let deep = format!("class A {{ function onCreate(e) {{ var x = {}1; }} }}", "(".repeat(5000));
    assert_eq!(setup(&deep, None, &[], "Dia", "bf"), None);
    let endless = "class A { function onCreate(e) { for (i in 0...1000) for (j in 0...1000) for (k in 0...1000) f(); } function f() { f(); f(); } }";
    assert_eq!(setup(endless, None, &[], "Dia", "bf"), None);
}

#[test]
fn quirks_are_read_from_the_character_script() {
    let quirks = disk::script_quirks;
    assert_eq!(quirks("class A { public override function updateHitbox():Void { return; super.updateHitbox(); } }"), (true, false));
    assert_eq!(quirks("class A { function onUpdate(e) { super.onUpdate(e); this.offset.x = 0; this.offset.y = 0; } }"), (false, true));
    assert_eq!(quirks("class A { function updateHitbox() { super.updateHitbox(); } }"), (false, false));
}

/// Corredor feito de trechos: quando um acaba, o `onUpdate` sorteia outro. No step 40 uma cortina passa e, 0,6 s depois, entra
/// a escada, que sobe sem parar com a câmera presa.
const TUNNEL: &str = r#"
class Tunel extends Stage {
  var trechos = []; var atual = 0; var cortina; var escada; var naEscada = false;
  function new() { super('tunel'); }
  function onSongLoaded(event) {
    getDad().setPosition(0, 0); getBoyfriend().setPosition(700, 300);
    for (i in 0...3) {
      var t = new FlxSprite(0, 0); t.frames = Paths.getSparrowAtlas('corredor');
      t.animation.addByPrefix('vai', 'trecho' + i, 24, false); t.animation.play('vai');
      t.alpha = i == 0 ? 1 : 0; trechos.push(t); add(t);
    }
    cortina = new FlxSprite(0, 0); cortina.frames = Paths.getSparrowAtlas('cortina');
    cortina.animation.addByPrefix('passa', 'cort', 12, false); cortina.alpha = 0.0001;
    cortina.cameras = [PlayState.instance.camHUD]; PlayState.instance.add(cortina);
  }
  function onUpdate(event) {
    super.onUpdate(event);
    if (trechos[atual].animation.curAnim.finished) {
      trechos[atual].alpha = 0; atual = FlxG.random.int(0, trechos.length - 1);
      trechos[atual].alpha = 1; trechos[atual].animation.play('vai', true);
    }
    if (naEscada) { PlayState.instance.cameraFollowPoint.x = 500; PlayState.instance.cameraFollowPoint.y = 400; }
  }
  function onStepHit(event) {
    if (event.step == 40) {
      cortina.alpha = 1; cortina.animation.play('passa', true);
      cortina.animation.finishCallback = function(nome) { cortina.alpha = 0; };
      new FlxTimer().start(0.6, function(t:FlxTimer) {
        naEscada = true;
        escada = new FlxSprite(10, 0).loadGraphic(Paths.image('escada')); escada.zIndex = 900; add(escada);
        FlxTween.tween(escada, {y: 100}, 2, {type: 2});
      });
    }
  }
}"#;

#[test]
fn a_background_made_of_stretches_goes_on_until_the_song_ends() {
    let s = setup(TUNNEL, None, &[], "Corrida", "gelado").unwrap();
    assert_eq!(s, setup(TUNNEL, None, &[], "Corrida", "gelado").unwrap(), "o sorteio é da música: sempre o mesmo");
    assert_eq!(s.start_ms, -2400.0, "quatro beats de contagem a 100 BPM");
    // Cada trecho dura 12 quadros a 24 fps e o seguinte começa quando ele acaba.
    let starts: Vec<f64> = s.cues.iter().filter(|c| matches!(c.change, Change::PropPlay(0..=2, ..))).map(|c| c.at_ms).collect();
    assert!(starts.len() > 120, "o corredor parou: {}", starts.len());
    assert!(starts.windows(2).all(|w| (w[1] - w[0] - 500.0).abs() < 1e-6), "{starts:?}");
    assert!(starts.last().unwrap() + 500.0 > 60_000.0, "vai até o fim da música");
    let used: std::collections::HashSet<usize> = s.cues.iter().filter_map(|c| if let Change::PropPlay(i @ 0..=2, ..) = c.change { Some(i) } else { None }).collect();
    assert_eq!(used.len(), 3, "todos os trechos aparecem");
    // Só um aceso por vez.
    let mut lit = [true, false, false];
    let mut cues = s.cues.iter().peekable();
    while let Some(c) = cues.next() {
        if let Change::PropAlpha(i @ 0..=2, a) = c.change {
            lit[i] = a > 0.0;
        }
        if cues.peek().is_none_or(|n| n.at_ms > c.at_ms) {
            assert_eq!(lit.iter().filter(|l| **l).count(), 1, "em {} ms", c.at_ms);
        }
    }
}

#[test]
fn timers_callbacks_and_looping_tweens_run_on_song_time() {
    let s = setup(TUNNEL, None, &[], "Corrida", "gelado").unwrap();
    let at = |want: &dyn Fn(&Change) -> bool| s.cues.iter().filter(|c| want(&c.change)).map(|c| c.at_ms).collect::<Vec<_>>();
    let curtain = s.props.iter().position(|p| p.screen).unwrap();
    let stairs = s.props.iter().position(|p| p.image == "escada").unwrap();
    // Step 40 a 100 BPM = 6 s; a cortina tem 6 quadros a 12 fps.
    assert_eq!(at(&|c| *c == Change::PropAlpha(curtain, 1.0)), [6000.0]);
    assert_eq!(at(&|c| *c == Change::PropAlpha(curtain, 0.0)), [6500.0]);
    assert_eq!(at(&|c| *c == Change::PropAlpha(stairs, 1.0)), [6600.0], "o temporizador de 0,6 s");
    assert_eq!(at(&|c| *c == Change::Camera(Some([500.0, 400.0]))), [6600.0]);
    assert_eq!(s.props[stairs].alpha, 0.0, "carregada com a cena, mas apagada até entrar");
    let climb = s.cues.iter().find(|c| matches!(c.change, Change::PropPos(i, _) if i == stairs)).unwrap();
    assert_eq!((climb.from, climb.repeat, climb.change.clone()), (Some([10.0, 0.0]), Repeat::Loop, Change::PropPos(stairs, [10.0, 100.0])));
    assert_eq!([6600.0, 7600.0, 8600.0, 9600.0].map(|t| climb.progress(t)), [0.0, 0.5, 0.0, 0.5]);
    assert!(!climb.is_over(1e9));
}

/// O cenário de [`TUNNEL`], para os testes da cena.
pub(crate) fn tunnel() -> StageSetup {
    setup(TUNNEL, None, &[], "Corrida", "gelado").unwrap()
}

#[test]
fn the_health_icon_comes_from_the_character_script() {
    let script = "class B extends C { public override function initHealthIcon(isOpponent:Bool):Void {
        super.initHealthIcon(isOpponent);
        if (this.characterType == CharacterType.DAD) {
            PlayState.instance.iconP2.frames = Paths.getSparrowAtlas('NovosIcones');
            PlayState.instance.iconP2.animation.addByPrefix('idle', 'Tinta instance 1', 24, true);
            PlayState.instance.iconP2.animation.addByPrefix('losing', 'Tinta brava', 24, true); }
        if (this.characterType == CharacterType.BF) PlayState.instance.iconP1.loadGraphic(Paths.image('IconeSolto')); } }";
    let icon = |s: &str, player: bool| super::character::icon(s, player, &Fake);
    let sheet = IconArt { image: "NovosIcones".into(), idle: Some("Tinta instance 1".into()), losing: Some("Tinta brava".into()), clip: None };
    assert_eq!(icon(script, false), Some(sheet));
    assert_eq!(icon(script, true), Some(IconArt { image: "IconeSolto".into(), idle: None, losing: None, clip: None }));
    for nothing in ["", "class A { function initHealthIcon(o) { super.initHealthIcon(o); } }", "class A { function initHealthIcon( }"] {
        assert_eq!(icon(nothing, false), None, "{nothing}");
    }
}

#[test]
fn death_suffixes_and_overlay_come_from_the_scripts() {
    let hero = "class H extends C { var tela:FlxSprite;
        function onCreate(e) { if (Save.instance.modOptions.get('morte') == 'x') muda('-x'); else muda('-sala'); }
        function muda(m:String) { GameOverSubState.blueBallSuffix = m; GameOverSubState.animationSuffix = m; }
        override function getDeathCameraOffsets():Array<Float> { return [-300, 5]; }
        override function playAnimation(nome, r, i) {
            if (nome == 'firstDeath') {
                var preto = new FlxSprite().makeGraphic(FlxG.width * 2, FlxG.height * 2, 0xFF000000); GameOverSubState.instance.add(preto);
                tela = new FlxSprite(); tela.frames = Paths.getSparrowAtlas('fim'); tela.alpha = 0;
                tela.animation.addByPrefix('entra', 'Res', 24, false); tela.animation.addByPrefix('fica', 'Loop', 24, true);
                GameOverSubState.instance.add(tela);
            }
            if (nome == 'deathLoop') { tela.alpha = 1; tela.animation.play('fica', true); }
            if (nome == 'deathConfirm') { tela.animation.play('entra', true); FlxTimer.wait(0.5, function() { tela.alpha = 0; }); }
            super.playAnimation(nome, r, i); } }";
    let module = "class M extends Module { function onSongLoaded(e) { GameOverSubState.musicSuffix = '-mod';
        if (PlayState.instance.currentStageId == 'outra') GameOverSubState.musicSuffix = null; } }";
    let cast = |p: &str| Cast { names: [Some(p.into()), Some("bf2".into()), None], ..Default::default() };
    let d = super::character::death(Some(hero), &[module.into()], "sala", &cast("bf"), &Fake);
    assert_eq!((d.music.as_deref(), d.sound.as_deref(), d.anim.as_deref(), d.camera), (Some("-mod"), Some("-sala"), Some("-sala"), Some([-300.0, 5.0])));
    let o = d.overlay.unwrap();
    assert_eq!((o.props.len(), o.props[0].solid.is_some(), o.props[1].image.as_str()), (2, true, "fim"));
    let brief = |i: usize| o.cues[i].iter().map(|c| (c.at_ms, c.change.clone())).collect::<Vec<_>>();
    assert_eq!(brief(0), [(0.0, Change::PropAlpha(0, 1.0))]);
    assert_eq!(brief(1), [(0.0, Change::PropPlay(1, "fica".into(), 0)), (0.0, Change::PropAlpha(1, 1.0))]);
    assert_eq!(brief(2), [(0.0, Change::PropPlay(1, "entra".into(), 0)), (500.0, Change::PropAlpha(1, 0.0))]);
    // Sem script, ou com um estragado: o Game Over comum.
    assert_eq!(super::character::death(None, &[], "outra", &cast("bf"), &Fake), DeathScript::default());
    assert_eq!(super::character::death(Some("class {{{"), &[module.into()], "outra", &cast("?"), &Fake), DeathScript::default());
}

/// No step 40 o oponente se transforma: 1 s depois a tela escurece em 1 s, e só com ela preta ele troca de lugar e de jeito de
/// cantar. No step 80 clareia de uma vez.
const CHANGE: &str = r#"class M extends Song { var outro = false; var fila = 0;
  function onStepHit(event) {
    var dad = PlayState.instance.currentStage.getDad();
    if (event.step == 40) {
      dad.playAnimation('muda', true, false); dad.danceEvery = 0;
      new FlxTimer().start(1, function(t:FlxTimer) {
        PlayState.instance.camHUD.fade(0xFF102030, 1, false, function() {
          dad.y -= 250; dad.idleSuffix = '-alt'; dad.danceEvery = 1; outro = true;
        });
        // Já há um andando: sem forçar, não conta, nem a função dele.
        PlayState.instance.camHUD.fade(0xFFFFFFFF, 5, true, function() { dad.y = 9999; });
      });
    }
    if (event.step == 80) PlayState.instance.camHUD.fade(0xFF000000, 0, true);
    if (event.step == 90) {
      FlxG.camera.fade(0xFFFF0000, 9, false, function() { dad.y = 9999; });
      FlxG.camera.fade(0xFF00FF00, 0.5, false, null, true);
    }
    if (event.step == 100) PlayState.instance.currentStage.getBoyfriend().playAnimation('singUPmiss', true);
  }
  function onNoteHit(event) {
    if (!event.note.noteData.getMustHitNote() && outro) {
      PlayState.instance.currentStage.getDad().playSingAnimation(event.note.noteData.getDirection(), false, 'alt');
      new FlxTimer().start(1, function(t) { fila = 1; });
    }
  } }"#;

/// Uma sala com a transformação de [`CHANGE`], para os testes da cena e da partida.
pub(crate) fn changing() -> StageSetup {
    setup(STAGE, Some(CHANGE), &[], "Dia", "gelado").unwrap()
}

#[test]
fn a_camera_fade_calls_back_when_it_ends() {
    let s = changing();
    let all = |want: &dyn Fn(&Change) -> bool| s.cues.iter().filter(|c| want(&c.change)).map(|c| (c.at_ms, c.seconds, c.change.clone())).collect::<Vec<_>>();
    let fade = |screen, color, clears| Change::Fade { screen, color, clears };
    // Step 40 a 100 BPM = 6 s, mais 1 s do temporizador.
    assert_eq!(all(&|c| matches!(c, Change::Fade { .. })), [
        (7000.0, 1.0, fade(true, [0x10, 0x20, 0x30], false)),
        (12_000.0, 0.0, fade(true, [0; 3], true)),
        (13_500.0, 9.0, fade(false, [255, 0, 0], false)),
        (13_500.0, 0.5, fade(false, [0, 255, 0], false)),
    ]);
    let y = s.characters[OPPONENT].as_ref().unwrap().pos[1];
    let moved = all(&|c| matches!(c, Change::Character(OPPONENT, _)));
    let [(8000.0, _, Change::Character(_, p))] = moved.as_slice() else { panic!("uma vez, ao fim do fade: {moved:?}") };
    assert_eq!(p.pos[1], y - 250.0);
    let act = |ms: f64, who, a| (ms, 0.0, Change::Act(who, a));
    assert_eq!(all(&|c| matches!(c, Change::Act(..))), [
        act(6000.0, OPPONENT, Act::Play("muda".into(), true)),
        act(6000.0, OPPONENT, Act::DanceEvery(0)),
        act(8000.0, OPPONENT, Act::IdleSuffix("-alt".into())),
        act(8000.0, OPPONENT, Act::DanceEvery(1)),
        act(8000.0, OPPONENT, Act::SingSuffix("-alt".into())),
    ], "a pose de erro do jogador é de uma mecânica que não existe");
}

#[test]
fn the_mold_of_a_video_is_never_shown() {
    let song = "class V extends Song { var tela; var video;
        function onSongLoaded(e) { tela = new FlxSprite().makeGraphic(1280, 720, 0xFFFFFFFF); tela.alpha = 0.0001; PlayState.instance.currentStage.add(tela);
            video = new FunkinVideoSprite(0, 0); if (video.load(Paths.videos('x'))) video.play(); }
        function onStepHit(event) { if (event.step == 8) { tela.alpha = 1; if (video != null) tela.loadGraphic(video.bitmap.bitmapData); } } }";
    let s = setup(STAGE, Some(song), &[], "Dia", "gelado").unwrap();
    assert!(s.props.iter().all(|p| p.solid.is_none()) && !s.cues.iter().any(|c| matches!(c.change, Change::PropAlpha(..))), "{:?}", s.cues);
}

/// O vídeo aparece no lugar do molde quando o script o acende, com o tempo contado dali e repetindo como o script pede.
#[test]
fn a_video_takes_the_place_of_its_mold() {
    let song = |options: &str| format!("class V extends Song {{ var tela; var video;
        function onSongLoaded(e) {{ tela = new FlxSprite(5, 6).makeGraphic(1280, 720, 0xFFFFFFFF); tela.alpha = 0.0001; PlayState.instance.currentStage.add(tela);
            video = new FunkinVideoSprite(0, 0); if (video.load(Paths.videos('fundo'){options})) video.play(); }}
        function onStepHit(event) {{ if (event.step == 8) {{ tela.alpha = 1; tela.loadGraphic(video.bitmap.bitmapData); }} }} }}");
    let shown = |options: &str| {
        let s = setup(STAGE, Some(&song(options)), &[], "Dia", "gelado").unwrap();
        let i = s.props.iter().position(|p| p.video.is_some()).unwrap();
        assert!(s.props[i].solid.is_none() && s.props[i].alpha == 0.0 && s.cues.contains(&cue(8, Change::PropAlpha(i, 1.0))));
        (s.props[i].pos, s.props[i].video.clone().unwrap())
    };
    let video = |looped| SetupVideo { file: "fundo.mp4".into(), size: [1920.0, 1080.0], start_ms: 1200.0, looped };
    assert_eq!(shown(", [':input-repeat=65535']"), ([5.0, 6.0], video(true)));
    assert_eq!(shown(""), ([5.0, 6.0], video(false)));
}

/// Módulo no formato que os mods usam, com nomes inventados: esquiva com janela, armadilha, ataque com espera, balanço e duas
/// telas de derrota.
const RULES: &str = r#"class Regras extends Module { function new() { super('Regras'); }
  var pos:Array<Float> = [0, 0]; var OPCAO = 'MinhaTeclaDodge'; var OPCAO2 = 'MinhaTeclaAttack';
  var pode = false; var apertou = false; var tipo = ''; var espera = 0; var luta = false; var boia = false; var base = 0; var vida = null;
  function calcula() { var dad = getDad(); dad.cameraFocusPoint.x = dad.getMidpoint().x; }
  function onSongLoaded(e) { vida = new FlxSprite(0, 0); PlayState.instance.add(vida); }
  function golpe(?qual:String = 'soco') {
    pode = true; apertou = false; tipo = qual;
    FlxG.sound.play(Paths.sound('aviso'));
    new FlxTimer().start(0.6, function(t) {
      if (apertou) { if (tipo == 'soco') PlayState.instance.currentStage.getBoyfriend().playAnimation('dodge', true, true); }
      else if (tipo == 'soco') { muda(-0.5); PlayState.instance.currentStage.getBoyfriend().playAnimation('singUPmiss', true, false); }
      else if (tipo == 'fim') morre();
      pode = false;
    });
  }
  function muda(n:Float, por:String = 'x') { PlayState.instance.health += n; }
  function morre() { var tela = ScriptedMusicBeatSubState.init('TelaFim'); FlxG.state.openSubState(tela); }
  function onUpdate(e) {
    super.onUpdate(e);
    if (espera != 0) { if (Math.floor(FlxG.sound.music.time) > ultimo + 500) { espera--; } }
    if (pode && (FlxG.keys.anyJustPressed(Save.instance.modOptions[OPCAO]) && vida.alpha > 0.001) && !PlayState.instance.isBotPlayMode) {
      apertou = true; pode = false;
      if (tipo == 'isca') muda(-0.25);
      FlxG.sound.play(Paths.sound('tecla'), 0.5);
    }
    if (luta) {
      if (FlxG.keys.anyJustPressed(Save.instance.modOptions[OPCAO2]) && espera == 0) {
        espera = 4; PlayState.instance.currentStage.getBoyfriend().playAnimation('attack', true, true);
        new FlxTimer().start(0.3, function(t) { muda(0.2); });
      }
    }
    if (boia) { var dad = PlayState.instance.currentStage.getDad(); dad.y = base + Math.sin((Conductor.instance.songPosition / 1000) * (Conductor.instance.bpm / 60) * 2.0) * 10; }
    if (luta) { if (PlayState.instance.health < Constants.HEALTH_MIN) morre(); }
  }
  function onGameOver(e) { if (!luta) { FlxG.switchState(ScriptedMusicBeatState.init('Susto')); } } }"#;

const SONG: &str = "class S extends Song { function onStepHit(event) { var r = ModuleHandler.getModule('Regras');
    if (event.step == 20) r.scriptCall('golpe', []);
    if (event.step == 40) r.scriptCall('golpe', ['isca']);
    if (event.step == 60) r.scriptCall('golpe', ['fim']);
    if (event.step == 80) r.scriptSet('luta', true);
    if (event.step == 100) r.scriptSet('luta', false);
    if (event.step == 120) { r.scriptSet('base', PlayState.instance.currentStage.getDad().y + 3); r.scriptSet('boia', true); }
    if (event.step == 160) r.scriptSet('boia', false); } }";

const SCREENS: [(&str, &str); 2] = [
    ("TelaFim", r#"class TelaFim extends MusicBeatSubState { var itens = []; var i = 0; var canAccept = false; var saindo = false; var fala; var n = 0.0; var frase = 'quase la';
      public function new() { super();
        FlxG.sound.play(Paths.sound('fim'));
        var fundo = new FlxSprite().loadGraphic(Paths.image('fundo')); add(fundo);
        for (k in 0...2) { var b = new FlxSprite(10, k * 100); b.frames = Paths.getSparrowAtlas('botao');
          b.animation.addByPrefix('idle', 'apagado', 24); b.animation.addByPrefix('selected', 'aceso', 24); b.animation.play('idle'); add(b); itens.push(b); }
        PlayState.instance.currentStage.getBoyfriend().alpha = 0;
        escolhe(0);
        new FlxTimer().start(1.5, function(t) { canAccept = true; FlxG.sound.playMusic(Paths.music('triste', 'shared'), 1, true);
          fala = new FlxText(200, 400, 500, 'nada'); fala.setFormat(Paths.font('x.ttf'), 30, 0xFF102030, 'center'); add(fala); }); }
      function escolhe(k) { i = k; if (i > 1) i = 0; for (j in 0...itens.length) itens[j].animation.play(j == i ? 'selected' : 'idle', true); }
      override function update(elapsed) { super.update(elapsed);
        if (fala != null) { n += elapsed * 10; if (n > frase.length) n = frase.length; var c = 0; while (c < Math.floor(n)) { c++; } fala.text = frase.substr(0, c); }
        if (PlayerSettings.player1.controls.ACCEPT_P) sai();
        if (FlxG.keys.justPressed.DOWN) escolhe(i + 1); }
      function sai() { if (canAccept && !saindo) { saindo = true; FlxG.sound.play(Paths.sound('escolheu'));
        PlayState.instance.camCutscene.fade(0xFF000000, 0.4, false, function() { if (i == 0) { PlayState.instance.needsReset = true; close(); } else openSubState(new StickerSubState({})); }); } } }"#),
    ("Susto", r#"class Susto extends MusicBeatState { var accepted = false; override function create() { super.create(); FlxG.sound.playMusic(Paths.music('grito')); }
      override function update(e) { if (PlayerSettings.player1.controls.ACCEPT_P) { accepted = true; FlxG.camera.fade(0xFF000000, 1, false, function() { FlxG.switchState(new PlayState()); }); } } }"#),
];

fn ruled() -> StageSetup {
    setup_with(STAGE, Some(SONG), &[("Regras", RULES)], &SCREENS, "Dia", "grande").unwrap()
}

#[test]
fn dodges_and_attacks_come_from_whoever_asks_for_the_key() {
    let s = ruled();
    let m = s.moves.as_ref().unwrap();
    let spans: Vec<_> = m.windows.iter().map(|w| (w.open_ms, w.close_ms, w.wants_press())).collect();
    assert_eq!(spans, [(3000.0, 3600.0, true), (6000.0, 6600.0, false), (9000.0, 9600.0, true)], "o temporizador do script fecha a janela");
    let brief = |l: &[Timed]| l.iter().map(|t| (t.ms, t.effect.clone())).collect::<Vec<_>>();
    let act = |n: &str| Effect::Look(Change::Act(PLAYER, Act::Play(n.into(), true)));
    let punch = &m.windows[0];
    assert_eq!(brief(&punch.always), [(3000.0, Effect::Sound("sounds/aviso.ogg".into(), 1.0))]);
    assert_eq!(brief(&punch.press), [(0.0, Effect::Sound("sounds/tecla.ogg".into(), 0.5))]);
    assert_eq!(brief(&punch.safe), [(3600.0, act("dodge"))]);
    assert_eq!(punch.fail.iter().map(|t| &t.effect).filter(|e| matches!(e, Effect::Health(_))).collect::<Vec<_>>(), [&Effect::Health(-0.5)]);
    assert!(m.windows[1].press.iter().any(|t| t.effect == Effect::Health(-0.25)) && m.windows[1].fail.is_empty());
    assert_eq!(brief(&m.windows[2].fail), [(9600.0, Effect::Kill)], "abrir a tela de derrota no meio da música é morrer");
    // A pose do erro é de quem errou, não da música.
    assert!(!s.cues.iter().any(|c| matches!(&c.change, Change::Act(PLAYER, Act::Play(..)))));

    let a = m.strike.as_ref().unwrap();
    assert_eq!((a.open.as_slice(), a.cooldown_ms), (&[[12_000.0, 15_000.0]][..], 2000.0), "4 passos de 500 ms");
    assert_eq!(brief(&a.effects), [(0.0, act("attack")), (300.0, Effect::Health(0.2))]);
    // Sem quem pergunte teclas, ou sem evento nenhum, não há mecânica.
    assert_eq!(setup(STAGE, Some(SONG), &[], "Dia", "grande").unwrap().moves, None);
    assert_eq!(setup(STAGE, None, &[("Regras", RULES)], "Dia", "grande").unwrap().moves, None);
}

#[test]
fn preparing_the_module_moves_nobody() {
    let (with, without) = (ruled(), setup(STAGE, Some(SONG), &[], "Dia", "grande").unwrap());
    assert_eq!((with.characters.clone(), with.zoom, with.hud.clone()), (without.characters, without.zoom, without.hud));
    assert_eq!(with.props, without.props);
}

#[test]
fn a_sway_is_read_from_the_sine_of_the_song() {
    let s = ruled();
    let sways: Vec<_> = s.cues.iter().filter_map(|c| if let Change::Sway(who, s) = c.change { Some((c.at_ms, who, s)) } else { None }).collect();
    let [(18_000.0, OPPONENT, Some(sway)), (24_000.0, OPPONENT, None)] = sways.as_slice() else { panic!("{sways:?}") };
    // 100 BPM: seno de t * 100/60 * 2, com 10 px para cada lado, em volta de 3 px abaixo.
    for ms in [18_000.0, 18_123.0, 21_000.0, 23_999.0f64] {
        let want = 3.0 + (ms / 1000.0 * (100.0 / 60.0) * 2.0).sin() * 10.0;
        let [x, y] = sway.at(ms);
        assert!(x == 0.0 && (f64::from(y) - want).abs() < 0.01, "{ms}: {y} {want}");
    }
    assert_eq!(sway.at(f64::NAN), [0.0; 2]);
    let wild = Sway { reach: [0.0, 1e9], ..*sway };
    assert!((0..100).all(|i| wild.at(f64::from(i) * 77.0)[1].abs() <= MAX_SWAY));
}

#[test]
fn each_moment_has_its_own_defeat_screen() {
    let s = ruled();
    let name = |ms: f64| s.defeat_in(ms).map(|i| s.defeats[i].name.as_str());
    assert_eq!([1000.0, 13_000.0, 20_000.0].map(name), [Some("Susto"), Some("TelaFim"), Some("Susto")]);
    let end = &s.defeats[s.defeat_in(13_000.0).unwrap()];
    assert_eq!((end.accept_ms, end.over_scene, end.hides_player), (1500.0, true, true));
    assert_eq!(end.sounds, [(0.0, "sounds/fim.ogg".to_string(), 1.0)]);
    assert_eq!(end.music, Some((1500.0, "music/triste.ogg".to_string())));
    assert_eq!(end.props.iter().map(|p| p.image.as_str()).collect::<Vec<_>>(), ["fundo", "botao", "botao", ""]);
    let t = end.props[3].text.as_ref().unwrap();
    assert_eq!((t.text.as_str(), t.size, t.color, t.centered, t.since_ms, t.typing), ("quase la", 30.0, [0x10, 0x20, 0x30], true, 1500.0, 10.0));
    let lit = |i: usize, n: &str| Change::PropPlay(i, n.into(), 0);
    let choices: Vec<_> = end.choices.iter().map(|c| (c.cues.iter().map(|c| c.change.clone()).collect::<Vec<_>>(), c.sounds[0].0.as_str(), c.fade, c.leaves)).collect();
    assert_eq!(choices, [
        (vec![lit(1, "selected"), lit(2, "idle")], "sounds/escolheu.ogg", 0.4, false),
        (vec![lit(1, "idle"), lit(2, "selected")], "sounds/escolheu.ogg", 0.4, true),
    ]);
    let scare = &s.defeats[s.defeat_in(1000.0).unwrap()];
    assert_eq!((scare.over_scene, scare.props.len(), scare.music.clone(), scare.choices.len()), (false, 0, Some((0.0, "music/grito.ogg".into())), 1));
    assert_eq!((scare.choices[0].leaves, scare.choices[0].fade, scare.accept_ms), (false, 1.0, 0.0));
    // Tela que não está no mod: o Game Over comum.
    let s = setup(STAGE, Some(SONG), &[("Regras", RULES)], "Dia", "grande").unwrap();
    assert!(s.defeats.is_empty() && s.defeat_in(1000.0).is_none());
}

#[test]
fn a_death_can_bring_a_video_or_a_talk() {
    let hero = |body: &str| format!("class H extends C {{ function playAnimation(n, r, i) {{ if (n == 'firstDeath') {{ {body} }} super.playAnimation(n, r, i); }} }}");
    let cast = Cast { names: [Some("bf".into()), Some("bf2".into()), None], ..Default::default() };
    let read = |body: &str| super::character::death(Some(&hero(body)), &[], "sala", &cast, &Fake);
    let video = |n: &str| format!("var v = new FunkinVideoSprite(0, 0); if (v.load(Paths.videos('{n}'))) v.play(); GameOverSubState.instance.add(v);");
    assert_eq!(read(&video("honk")).video, Some(PathBuf::from("honk.mp4")));
    assert_eq!(read(&video("x")).video, None, "vídeo que falta");
    let talk = "PlayState.instance.currentConversation = ConversationRegistry.instance.fetchEntry('adeus');
        if (PlayState.instance.currentConversation == null) return; GameOverSubState.instance.add(PlayState.instance.currentConversation);";
    let d = read(talk);
    assert_eq!((d.talk.as_deref(), d.video), (Some("adeus"), None));
}

const SINGER: &str = "class Cantor extends C { public static var jeito:String = '';
    function onCreate(e) { super.onCreate(e); jeito = 'A'; }
    override function playAnimation(name:String, r:Bool = false, i:Bool = false) {
        var outro = name; if (outro == 'singLEFT') outro = 'singLEFT' + jeito;
        var m = ModuleHandler.getModule('Regra'); if (m != null && m.scriptGet('bravo') && name == 'singUP') outro = 'gritaUP';
        if (name == 'firstDeath') monta();
        super.playAnimation(outro, r, i); }
    function monta() { GameOverSubState.instance.add(new FlxSprite()); } }";

/// O Boyfriend ficava parado: o script dele canta com outros nomes de animação.
#[test]
fn a_character_script_chooses_the_animation_of_each_request() {
    let v = super::voice(SINGER, "bf", true, &Fake);
    assert_eq!(v.names, [("singLEFT".to_string(), "singLEFTA".to_string())]);
    assert_eq!((v.played("singLEFT"), v.played("idle"), v.asked("singLEFTA")), ("singLEFTA", "idle", "singLEFT"));
    let runner = "class R extends C { function playAnimation(name, r, i) {
        var f = this.animation.curAnim != null ? this.animation.curAnim.curFrame : 0; super.playAnimation(name, r, i);
        if (!StringTools.contains(name, 'miss')) this.animation.play(name, r, false, f + 1); } }";
    let v = super::voice(runner, "bf", true, &Fake);
    assert!(v.names.is_empty() && v.carries("singUP") && v.carries("idle") && !v.carries("singUPmiss"));
    let two = "class S extends C { var foi = false; function dance(f) { super.dance(f); if (!f) { if (isSinging()) return; } foi = !foi;
        if (foi) { if (this.animation != null) playAnimation('idleRight'); } else playAnimation('idleLeft'); } }";
    assert_eq!(super::voice(two, "bf2", false, &Fake).dances, ["idleLeft", "idleRight"]);
    // Quem bloqueia o pedido, não mexe nele ou está estragado fica com os nomes comuns.
    for s in ["", "class A { function playAnimation(n, r, i) { if (true) return; super.playAnimation(n, r, i); } }", "class A { function playAnimation(n { }",
        "class A { function playAnimation(n, r, i) { super.playAnimation(n + naoSei, r, i); } }"] {
        assert_eq!(super::voice(s, "bf", true, &Fake), Voice::default(), "{s}");
    }
}

const TITLE: &str = "class Tela extends Module { var qual = null; var posto = false; var logo;
    override function onStateChangeEnd(e) { qual = e.targetState; posto = false; }
    override function onUpdate(e) { if (Std.isOfType(qual, TitleState)) { if (qual.skippedIntro && !posto) { posto = true;
        qual.add(new FlxSprite().makeGraphic(FlxG.width, FlxG.height, 0xFF000000));
        var roda = new FlxSprite(0, 0).loadGraphic(Paths.image('title/roda')); roda.screenCenter(); qual.add(roda); roda.shader = qual.nada.shader;
        FlxTween.angle(roda, 0, 360, 10, {type: 2});
        logo = new FlxSprite(5, 6); logo.frames = Paths.getSparrowAtlas('title/logo'); logo.animation.addByPrefix('bump', 'l', 24, false); logo.animation.play('bump'); qual.add(logo);
    } } }
    override function onBeatHit(e) { if (Std.isOfType(qual, TitleState)) { if (qual.skippedIntro && posto) logo.animation.play('bump', true); } } }";

/// A tela de título de [`TITLE`], para o teste do menu.
pub(crate) fn mod_title() -> TitleScreen {
    super::title(&[TITLE.to_string()], &Fake).unwrap()
}

#[test]
fn a_title_screen_comes_from_the_module_that_draws_over_it() {
    let t = mod_title();
    assert_eq!(t.props.iter().map(|p| (p.image.as_str(), p.screen, p.dance_every)).collect::<Vec<_>>(), [("", true, 0.0), ("title/roda", true, 0.0), ("title/logo", true, 1.0)]);
    assert_eq!((t.props[1].pos, t.props[2].pos), ([140.0, 110.0], [5.0, 6.0]));
    let spin: Vec<_> = t.cues.iter().filter(|c| matches!(c.change, Change::PropAngle(..))).collect();
    let [c] = spin.as_slice() else { panic!("{:?}", t.cues) };
    assert_eq!((c.change.clone(), c.seconds, c.repeat), (Change::PropAngle(1, 360.0), 10.0, Repeat::Loop));
    // Módulo que não põe nada, de outra tela, ou estragado: a comum.
    for s in ["", "class A extends Module { function onUpdate(e) { if (Std.isOfType(x, TitleState)) y.add(z); } }", "class A extends Module { TitleState {{{",
        "class A extends Module { var q; function onStateChangeEnd(e) { q = e.targetState; } function onUpdate(e) { if (Std.isOfType(q, FreeplayState)) q.add(new FlxSprite().loadGraphic(Paths.image('a'))); /* TitleState */ } }"] {
        assert_eq!(super::title(&[s.to_string()], &Fake), None, "{s}");
    }
}

/// Módulo com dois projéteis: um reto, que some ao longe, e um que volta, com uma segunda janela aberta pelo fim da pose do oponente.
const GUNNER: &str = r#"class Armas extends Module { var OPCAO = 'TeclaDodge'; var balas = []; var pode = false; var apertou = false;
  function calcula() { var dad = getDad(); dad.cameraFocusPoint.x = dad.getMidpoint().x; }
  function onCountdownStart(e) { balas[0] = ScriptedFlxSprite.init('Bala', 'reta', 3, 4); PlayState.instance.currentStage.add(balas[0]);
    balas[1] = ScriptedFlxSprite.init('Bala', 'volta', 0, 0); PlayState.instance.currentStage.add(balas[1]); balas[1].zIndex = 7; }
  function atira(qual, ?volta = false) { var dad = PlayState.instance.currentStage.getDad(); pode = true; apertou = false;
    if (!volta) { dad.playAnimation('mira', true, true);
      if (qual == 'volta') dad.animation.finishCallback = function(n) { if (dad.animation.curAnim.name == 'mira') new FlxTimer().start(0.5, function(t) { atira('volta', true); }); dad.dance(); };
      for (b in balas) if (b.scriptGet('tipo') == qual) { b.x = 100; b.y = 50; b.scriptSet('estado', 'voa'); b.scriptSet('tempo', 0); b.scriptSet('dx', 0); } }
    new FlxTimer().start(0.6, function(t) { if (!apertou) PlayState.instance.health -= 0.5; pode = false; }); }
  function onUpdate(e) { if (pode && FlxG.keys.anyJustPressed(Save.instance.modOptions[OPCAO])) { apertou = true; pode = false; } } }"#;
const BULLET: (&str, &str) = ("Bala", r#"class Bala extends FlxSprite { public var tipo = ''; public var estado = 'espera'; public var tempo = 0; public var dx = 0;
  public function new(t, sx, sy) { super(sx, sy); tipo = t; frames = Paths.getSparrowAtlas('bala'); animation.addByPrefix('fogo', 'p2', 24, true); alpha = 0.0001; updateHitbox(); }
  override function update(elapsed) { var k = elapsed * 60;
    if (estado == 'espera') alpha = 0.0001; else { alpha = 1; animation.play('fogo'); tempo += k; }
    if (estado == 'voa') { if (tipo == 'reta') dx = 20; else if (tempo < 20) dx = 10; else dx -= k; }
    x += dx * k; super.update(elapsed); } }"#);
const SHOTS: &str = "class S extends Song { function onStepHit(event) { var a = ModuleHandler.getModule('Armas');
    if (event.step == 20) a.scriptCall('atira', ['reta']); if (event.step == 120) a.scriptCall('atira', ['volta']); } }";

/// Projéteis de verdade, para os testes da cena.
pub(crate) fn shooting() -> StageSetup {
    setup_with(STAGE, Some(SHOTS), &[("Armas", GUNNER)], &[BULLET], "Dia", "bf2").unwrap()
}

#[test]
fn projectiles_fly_on_song_time_and_every_window_of_a_returning_one_opens() {
    let s = shooting();
    let shots: Vec<usize> = (0..s.props.len()).filter(|i| s.props[*i].image == "bala").collect();
    let [straight, back] = shots[..] else { panic!("{:?}", s.props) };
    assert_eq!((s.props[straight].alpha, s.props[back].alpha), (0.0, 0.0), "esperam apagados");
    let at = |i: usize, ms: f64| {
        let mut pos = s.props[i].pos;
        for c in s.cues.iter().filter(|c| c.at_ms <= ms) {
            if let Change::PropPos(j, to) = c.change && j == i {
                let from = c.from.unwrap_or(to);
                pos = std::array::from_fn(|k| mix(from[k], to[k], c.progress(ms)));
            }
        }
        pos
    };
    // Step 20 a 100 BPM = 3 s; 20 px por quadro de 60 fps.
    for ms in [3100.0, 3500.0, 4000.0] {
        assert!((f64::from(at(straight, ms)[0]) - (100.0 + (ms - 3000.0) * 1.2)).abs() < 45.0, "{ms}: {:?}", at(straight, ms));
    }
    assert!(s.cues.iter().filter(|c| matches!(c.change, Change::PropPos(i, _) if i == straight)).count() < 8, "voar reto é uma mudança só");
    let path: Vec<f32> = (0..30).map(|i| at(back, 18_000.0 + f64::from(i) * 100.0)[0]).collect();
    let far = path.iter().copied().fold(f32::MIN, f32::max);
    assert!(far > 300.0 && path[29] < path[0], "vai e volta: {path:?}");
    // Duas janelas: a do tiro e a da volta, que só abre porque a pose do oponente acaba (6 quadros a 12 fps) e passa meio segundo.
    let spans: Vec<_> = s.moves.as_ref().unwrap().windows.iter().map(|w| (w.open_ms, w.close_ms)).collect();
    assert_eq!(spans, [(3000.0, 3600.0), (18_000.0, 18_600.0), (19_000.0, 19_600.0)]);
    // Sem a classe no mod, as janelas continuam e nada aparece.
    let none = setup(STAGE, Some(SHOTS), &[("Armas", GUNNER)], "Dia", "bf2").unwrap();
    assert_eq!((none.moves.unwrap().windows.len(), none.props.len()), (3, 1));
}

#[test]
fn a_rain_the_script_lights_on_the_hud_is_part_of_the_stage() {
    let song = "class C extends Song { var chuva; var placar; function onSongLoaded(e) { chuva = new FlxSprite(); chuva.frames = Paths.getSparrowAtlas('chuva');
          chuva.animation.addByPrefix('cai', 'p', 30, true); chuva.alpha = 0.0001; chuva.cameras = [PlayState.instance.camHUD]; PlayState.instance.add(chuva);
          placar = new FlxSprite(); placar.frames = Paths.getSparrowAtlas('placar'); placar.animation.addByPrefix('fica', 'p', 24, true); placar.animation.play('fica'); placar.cameras = [PlayState.instance.camHUD]; PlayState.instance.add(placar); }
        function onStepHit(event) { if (event.step == 20) { chuva.animation.play('cai', true); FlxTween.tween(chuva, {alpha: 0.8}, 1); } if (event.step == 60) FlxTween.tween(chuva, {alpha: 0}, 1); } }";
    let s = setup(STAGE, Some(song), &[], "Dia", "gelado").unwrap();
    let i = s.props.iter().position(|p| p.image == "chuva").expect("a chuva é um prop");
    assert!(s.props[i].screen && s.props[i].alpha == 0.0 && !s.props.iter().any(|p| p.image == "placar"), "o que já está aceso no HUD é do jogo");
    let alphas: Vec<_> = s.cues.iter().filter_map(|c| if let Change::PropAlpha(j, a) = c.change { (j == i).then_some((c.at_ms, c.seconds, a)) } else { None }).collect();
    assert_eq!(alphas, [(3000.0, 1.0, 0.8), (9000.0, 1.0, 0.0)]);
}

#[test]
fn a_defeat_screen_knows_how_far_the_song_went_and_keeps_it_playing_slowly() {
    let screen = "class Longe extends MusicBeatSubState { var som; var ritmo = 1; public function new() { super(); var p = Conductor.instance.songPosition / FlxG.sound.music.length;
          som = new FlxSound().loadEmbedded(Paths.inst('dia'), true); som.fadeOut(2, 0.4); som.play(false, Conductor.instance.songPosition);
          FlxTween.num(ritmo, 0.5, 3, {}, function(v) { ritmo = v; });
          var corre = new FlxSprite(0, 100).loadGraphic(Paths.image('corredor')); add(corre); new FlxTimer().start(1, function(t) { FlxTween.tween(corre, {x: 400 * p, y: 100 - 50 * p}, 2); }); }
        function update(e) { som.pitch = ritmo; if (PlayerSettings.player1.controls.ACCEPT_P) som.fadeOut(0.3); } }";
    let module = "class M extends Module { function onUpdate(e) { if (pode && FlxG.keys.anyJustPressed(Save.instance.modOptions['TeclaDodge'])) x = 1; }
        function calcula() { getDad().cameraFocusPoint.x = getDad().getMidpoint().x; }
        function onGameOver(e) { FlxG.state.openSubState(ScriptedMusicBeatSubState.init('Longe')); } }";
    let s = setup_with(STAGE, None, &[("M", module)], &[("Longe", screen)], "Dia", "gelado").unwrap();
    let d = &s.defeats[s.defeat_in(5000.0).unwrap()];
    assert_eq!(d.tune, Some(Tune { volume: 0.4, fade: 2.0, pitch: 0.5, slow: 3.0 }));
    let goal = |p: f32| d.cues_at(p).iter().find_map(|c| if let Change::PropPos(0, to) = c.change { Some(to) } else { None }).unwrap();
    for (p, want) in [(0.0, [0.0, 100.0]), (0.5, [200.0, 75.0]), (1.0, [400.0, 50.0]), (9.0, [400.0, 50.0]), (f32::NAN, [100.0, 87.5])] {
        assert!(goal(p).iter().zip(want).all(|(a, b)| (a - b).abs() < 0.01), "{p}: {:?}", goal(p));
    }
    // As telas que não olham a música não guardam nada a mais.
    assert!(ruled().defeats.iter().all(|d| d.far.is_empty() && d.tune.is_none()));
}

#[test]
fn a_defeat_video_can_ask_to_close_the_game() {
    let cast = Cast { names: [Some("bf".into()), Some("bf2".into()), None], ..Default::default() };
    let hero = |file: &str, end: &str| format!("class H extends C {{ var v; function playAnimation(n, r, i) {{ if (n == 'firstDeath') {{ v = new FunkinVideoSprite(0, 0);
        if (v.load(Paths.videos('{file}'))) v.play(); v.bitmap.onEndReached.add(acabou); GameOverSubState.instance.add(v); }} super.playAnimation(n, r, i); }}
        public function acabou() {{ {end} }} }}");
    let quits = |file: &str, end: &str| super::character::death(Some(&hero(file, end)), &[], "sala", &cast, &Fake).quits;
    assert!(quits("honk", "System.exit(0); return;"));
    assert!(!quits("honk", "v.stop();"), "um vídeo comum volta para o Game Over");
    assert!(!quits("x", "System.exit(0);"), "vídeo que falta não fecha nada");
}

/// A mesma música em dois rumos: com a variável mudada no step 60, entra outra sala e outro oponente.
const FORK: &str = "class S extends Song { function onStepHit(event) { var m = ModuleHandler.getModule('Cam'); var r = ModuleHandler.getModule('Regras');
    if (event.step == 30) PlayState.instance.currentCameraZoom = 0.9;
    if (event.step == 60) { if (r.scriptGet('escuro')) { var sala = new FlxSprite(7, 8).loadGraphic(Paths.image('sala2')); sala.zIndex = -5; PlayState.instance.currentStage.add(sala);
        var novo = CharacterDataParser.fetchCharacter('bf2'); PlayState.instance.currentStage.addCharacter(novo, CharacterType.DAD); }
      else PlayState.instance.currentCameraZoom = 0.4; } } }";

/// Uma cena com dois rumos, para o teste dela.
pub(crate) fn forked() -> StageSetup {
    let owned = |n: &str, t: &str| (n.to_string(), t.to_string());
    let scripts = Scripts { stage: STAGE, song: Some(FORK), modules: vec![owned("Regras", &RULES.replace("var luta", "var escuro = false; var luta"))], library: Vec::new() };
    let feet = ([100.0, 100.0], [0.0; 2], [1.0; 2]);
    let draft = Draft { name: "sala", zoom: 0.5, characters: [feet; 3] };
    let turn = Turn { at_ms: 9000.0, set: vec![("escuro".into(), serde_json::Value::Bool(true))] };
    let cast = Cast { title: "Dia".into(), song: "dia".into(), names: [Some("bf".into()), Some("grande".into()), None], end_ms: 60_000.0, turn: Some(turn), ..Default::default() };
    with_deep_stack(|| run(&scripts, &draft, &cast, &Fake)).unwrap()
}

#[test]
fn a_song_can_take_another_turn() {
    let s = forked();
    let (at, other) = s.branch.as_ref().unwrap();
    assert_eq!(*at, 9000.0);
    let before = |l: &[Cue]| l.iter().filter(|c| c.at_ms < 9000.0).cloned().collect::<Vec<_>>();
    assert_eq!(before(&s.cues), before(other), "até ali é a mesma música");
    assert!(s.cues.contains(&cue(60, Change::Zoom(0.4))) && !other.iter().any(|c| c.change == Change::Zoom(0.4)));
    let room = s.props.iter().position(|p| p.image == "sala2").unwrap();
    assert_eq!((s.props[room].alpha, room), (0.0, 0), "carregada com a cena, apagada, na altura dela");
    assert!(other.contains(&cue(60, Change::PropAlpha(room, 1.0))) && !s.cues.iter().any(|c| matches!(c.change, Change::PropAlpha(i, _) if i == room)));
    assert!(other.iter().any(|c| matches!(&c.change, Change::Character(OPPONENT, p) if p.id == "bf2")));
    // Variável que não muda nada: não há outro rumo.
    assert!(ruled().branch.is_none());
}

#[test]
fn what_a_module_moves_every_frame_does_not_stay_frozen_on_screen() {
    let song = "class S extends Song { function onStepHit(event) { if (event.step == 20) { var s = StageRegistry.instance.fetchEntry('sala'); s.scriptGet('luz').alpha = 1; } } }";
    let lit = |module: &str| {
        let s = setup(STAGE, Some(song), &[("Regras", module)], "Noite", "grande").unwrap();
        s.cues.iter().any(|c| matches!(c.change, Change::PropAlpha(i, a) if a > 0.0 && s.props[i].image == "luz" && c.at_ms == 3000.0))
    };
    assert!(lit(RULES));
    let led = |n: usize| RULES.replace("super.onUpdate(e);", &format!("super.onUpdate(e); if (luta) {{ {} }}", "StageRegistry.instance.fetchEntry('sala').scriptGet('luz').x = 5; ".repeat(n)));
    assert!(lit(&led(1)), "o que dá para acompanhar aparece");
    assert!(!lit(&led(400)), "o que é grande demais para rodar 30 vezes por segundo fica fora de cena");
}

#[test]
fn a_module_leads_a_sprite_until_it_fades() {
    // Entra apagado e longe; o módulo o traz e depois o leva embora, como um chefe que atravessa a tela.
    let song = "class S extends Song { function onStepHit(event) { if (event.step == 20) { var l = StageRegistry.instance.fetchEntry('sala').scriptGet('luz'); l.x = 0; l.alpha = 1; } } }";
    let module = RULES.replace("super.onUpdate(e);", "super.onUpdate(e); var s = StageRegistry.instance.fetchEntry('sala'); if (s.scriptGet('luz').alpha > 0) { if (s.scriptGet('luz').x < 300) s.scriptGet('luz').x += 300 * event.elapsed; else s.scriptGet('luz').alpha -= event.elapsed; }");
    let module = if module.contains("onUpdate(e)") { module.replace("event.elapsed", "e.elapsed") } else { module };
    let s = setup(STAGE, Some(song), &[("Regras", &module)], "Noite", "grande").unwrap();
    let light = s.props.iter().position(|p| p.image == "luz").unwrap();
    let xs: Vec<(f64, f32)> = s.cues.iter().filter_map(|c| if let Change::PropPos(i, p) = c.change { (i == light).then_some((c.at_ms, p[0])) } else { None }).collect();
    assert!(xs.len() > 15 && xs.windows(2).all(|w| w[1].1 >= w[0].1), "anda sempre para o mesmo lado: {xs:?}");
    let last = xs.last().unwrap();
    assert!((last.0 - 4000.0).abs() < 150.0, "300 px a 300 px/s = 1 s: {last:?}");
    let gone = s.cues.iter().filter(|c| matches!(c.change, Change::PropAlpha(i, a) if i == light && a <= 0.01) && c.at_ms > 3000.0).map(|c| c.at_ms).fold(f64::MAX, f64::min);
    assert!((gone - 5000.0).abs() < 200.0, "e some em mais 1 s: {gone} {:?}", s.cues.iter().filter(|c| matches!(c.change, Change::PropAlpha(i, _) if i == light)).collect::<Vec<_>>());
}
