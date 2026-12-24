//! Apoio em que a GF se senta (caixa de som de um mod, robô de várias peças como a A-Bot): lugar, escala e z-order em relação aos cantores e à barra de vida, no
//! `spookyMansionErect` (com as duas luzes) e em cenários comuns; GF sem caixa e mod desligado não ganham nada. Um teste
//! só: cwd e mods são do processo.
//!
//! Os arquivos são fictícios, com as medidas dos oficiais. No fim, confere as músicas reais: os mixes do Pico, com o
//! `funkin.assets` em `dependencies/`, e o NENEMIXES, se estiver em `mods/`.

use std::collections::HashMap;
use std::path::Path;

use moonlua_engine::assets;
use moonlua_engine::chart::Chart;
use moonlua_engine::gfx::{Filter, GfxError, RenderCmd, RenderList, Tex, TexId, TextureStore, LOGICAL_HD};
use moonlua_engine::healthicon::ICON_SIZE;
use moonlua_engine::mods::ModManager;
use moonlua_engine::render::{Layout, BAR_BORDER, VIRTUAL_H};
use moonlua_engine::rhythm::Conductor;
use moonlua_engine::scene::{Focus, PlayScene};
use moonlua_engine::settings::{ModPref, ModPrefs};
use moonlua_engine::song::find_song;
use moonlua_engine::stage::StageCamera;
use moonlua_engine::stage_script::{SupportLayout, AMBIENT_LIGHT};
use moonlua_engine::support::{parts_of, Art};

#[derive(Default)]
struct Store {
    next: u32,
    live: HashMap<u32, String>,
}
impl TextureStore for Store {
    fn load_image(&mut self, path: &Path, _: Filter) -> Result<Tex, GfxError> {
        self.next += 1;
        // Atlas do Animate: todos se chamam `spritemap1`, então vale o nome da pasta.
        let name = |p: &Path| p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let own = name(path);
        let own = if own == "spritemap1" { path.parent().map(name).unwrap_or_default() } else { own };
        // Imagem solta usa o tamanho da textura: o do cabeçalho do PNG, ou um fixo nos arquivos fictícios.
        let png = std::fs::read(path).ok().filter(|b| b.len() > 24 && b.starts_with(b"\x89PNG"));
        let side = |b: &[u8], i: usize| u32::from_be_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]) as f32;
        let fake = if own == "panel" { (500.0, 250.0) } else { (4096.0, 4096.0) };
        let (w, h) = png.map_or(fake, |b| (side(&b, 16), side(&b, 20)));
        self.live.insert(self.next, own);
        Ok(Tex { id: TexId(self.next), w, h })
    }
    fn upload_rgba(&mut self, _: u32, _: u32, _: &[u8], _: Filter) -> Result<Tex, GfxError> {
        Err(GfxError::Size { w: 0, h: 0, reason: "não usado" })
    }
    fn release(&mut self, id: TexId) {
        assert!(self.live.remove(&id.0).is_some(), "textura devolvida duas vezes");
    }
}

/// Quads do mundo com a mesma textura: ordem do primeiro na lista, caixa `[esquerda, topo, direita, base]`, alfa e x na textura.
#[derive(Debug, Clone, Copy)]
struct Drawn {
    order: usize,
    rect: [f32; 4],
    alpha: f32,
    u: f32,
}

fn drawn(s: &PlayScene, store: &Store) -> HashMap<String, Drawn> {
    let mut out = RenderList::default();
    out.begin(LOGICAL_HD);
    s.render_world(&mut out);
    let quads = out.cmds().iter().enumerate().filter_map(|(order, c)| match c {
        RenderCmd::Quad { tex, color, uv, pos, .. } => {
            let min = |i: usize| pos.iter().map(|p| p[i]).fold(f32::MAX, f32::min);
            let max = |i: usize| pos.iter().map(|p| p[i]).fold(f32::MIN, f32::max);
            let rect = [min(0), min(1), max(0), max(1)];
            let u = uv.iter().map(|p| p[0]).fold(f32::MAX, f32::min);
            Some((store.live.get(&tex.0)?.clone(), Drawn { order, rect, alpha: (color[0] & 0xFF) as f32 / 255.0, u }))
        }
        _ => None,
    });
    let mut all: HashMap<String, Drawn> = HashMap::new();
    for (name, d) in quads {
        all.entry(name)
            .and_modify(|a| {
                let ([l, t, r, b], n) = (a.rect, d.rect);
                a.rect = [l.min(n[0]), t.min(n[1]), r.max(n[2]), b.max(n[3])];
            })
            .or_insert(d);
    }
    all
}

fn write(rel: &str, body: &str) {
    let p = Path::new(rel);
    std::fs::create_dir_all(p.parent().expect("pai")).expect("pasta");
    std::fs::write(p, body).expect("arquivo");
}

fn sheet(root: &str, name: &str, prefixes: &[&str], (w, h): (u32, u32)) {
    write(&format!("{root}/images/characters/{name}.png"), "x");
    let frames: String = prefixes
        .iter()
        .enumerate()
        .map(|(i, p)| format!(r#"<SubTexture name="{p}0000" x="{}" y="0" width="{w}" height="{h}"/>"#, i as u32 * w))
        .collect();
    write(&format!("{root}/images/characters/{name}.xml"), &format!("<TextureAtlas>{frames}</TextureAtlas>"));
}

fn character(root: &str, name: &str, size: (u32, u32), offsets: [i32; 2], script: &str) {
    write(
        &format!("{root}/data/characters/{name}.json"),
        &format!(r#"{{"assetPath":"characters/{name}","offsets":{offsets:?},"animations":[{{"name":"idle","prefix":"idle"}}]}}"#),
    );
    sheet(root, name, &["idle"], size);
    if !script.is_empty() {
        write(&format!("{root}/scripts/characters/{name}.hxc"), script);
    }
}

fn boom_script(sheet: &str, normal: &str, dx: i32, dy: i32) -> String {
    format!(
        "{normal}\nboom.frames = Paths.getSparrowAtlas(\"characters/{sheet}\");\n\
         boom.animation.addByPrefix(\"boomLeft\", \"idle-left\", 24, false);\n\
         boom.animation.addByPrefix(\"boomRight\", \"idle-right\", 24, false);\n\
         boom.x = this.x - {dx};\nboom.y = this.y + {dy};\nboom.zIndex = this.zIndex - 3;\n\
         function dance(force:Bool) {{\nboom.animation.play(right ? \"boomRight\" : \"boomLeft\", true);\n}}\n"
    )
}

fn set_mod(id: &str, on: bool) {
    let mut m = ModManager::discover(".");
    m.apply_prefs(&ModPrefs { mods: vec![ModPref { id: format!("mods/{id}"), enabled: on }] });
    assets::set_mods(m);
}

/// Altura na tela de um ponto do mundo com a câmera parada em `focus`.
fn screen_y(s: &PlayScene, focus: Focus, zoom: f32, y: f32) -> f32 {
    (y - s.focus_point(focus).y) * zoom + VIRTUAL_H / 2.0
}

/// Vale em qualquer cenário: a caixa atrás da GF e dos dois cantores, com a base acima da barra de vida com a câmera em
/// cada um deles, no zoom do cenário com o salto do compasso.
fn check_box(s: &PlayScene, store: &Store, [boom, gf, opponent, player]: [&str; 4], when: &str) -> Drawn {
    let d = drawn(s, store);
    let get = |n: &str| *d.get(n).unwrap_or_else(|| panic!("{when}: `{n}` não foi desenhado: {:?}", d.keys()));
    let b = get(boom);
    for other in [gf, opponent, player] {
        assert!(b.order < get(other).order, "{when}: a caixa fica atrás de `{other}`");
    }
    let bar = Layout::default().health_bar_y() - BAR_BORDER;
    let zoom = s.stage.data.default_zoom + StageCamera::BUMP;
    for focus in [Focus::Opponent, Focus::Player] {
        let y = screen_y(s, focus, zoom, b.rect[3]);
        assert!(y <= bar + 0.1, "{when}, {focus:?}: base em {y} e barra em {bar}");
    }
    b
}

/// Nome das texturas das peças de trás do apoio que o script da GF pede (sem os retângulos lisos), de trás para a frente.
fn support_sheets(s: &PlayScene) -> Vec<String> {
    let gf = s.girlfriend.as_ref().expect("gf");
    let stem = |path: &str| path.rsplit('/').next().unwrap_or_default().to_owned();
    let parts = parts_of(&gf.name, gf.data.global_offset, gf.data.scale);
    let back = parts.iter().filter(|p| p.z < 0.0);
    back.filter_map(|p| match &p.art {
        Art::Image(a) | Art::Atlas(a) | Art::Sparrow(a) => Some(stem(a)),
        Art::Solid(_) => None,
    })
    .collect()
}

/// Música real: todas as peças do apoio no lugar, se o elenco inteiro estiver no disco. `false` = GF sem apoio ou pulada.
fn check_song(s: &PlayScene, store: &Store, id: &str) -> bool {
    let gf = s.girlfriend.as_ref().expect("gf");
    let cast = [gf, &s.opponent, &s.boyfriend];
    if !cast.iter().all(|c| c.has_sprite()) {
        eprintln!("({id}: elenco incompleto, pulada)");
        return false;
    }
    // Quem dança num atlas de várias folhas desenha a folha da animação atual.
    let d = drawn(s, store);
    let [g, o, p] = cast.map(|c| {
        let sheets = c.data.sheets().into_iter().map(|p| p.rsplit('/').next().unwrap_or_default().to_owned());
        sheets.into_iter().find(|n| d.contains_key(n)).unwrap_or_else(|| panic!("{id}: {} não foi desenhado", c.name))
    });
    let sheets = support_sheets(s);
    for sheet in &sheets {
        check_box(s, store, [sheet, &g, &o, &p], id);
    }
    !sheets.is_empty()
}

/// O `spookyMansionErect`, com os arquivos fictícios e com os do mod.
fn check_layout(s: &PlayScene, store: &Store, gf_sheet: &str, dark: &str, kids: &str, player: &str) {
    check_box(s, store, [dark, gf_sheet, kids, player], "spookyMansionErect");
    let d = drawn(s, store);
    let (boom, gf) = (d[dark], d[gf_sheet]);
    assert!(gf.order < d[kids].order && gf.order < d[player].order, "caixa e GF atrás dos dois cantores");
    assert!(d["bgDark"].order < boom.order && boom.order < d["stairsDark"].order, "na frente da parede, atrás do corrimão");

    // Caixa dos personagens parados: a caixa de som cabe entre os dois.
    let (left, right) = (s.opponent.pos.x + s.opponent.size().x, s.boyfriend.pos.x);
    assert!(boom.rect[0] >= left && boom.rect[2] <= right, "{:?} fora do vão {left}..{right}", boom.rect);
    // A GF continua sentada: o meio dela em cima do tampo.
    let (gf_x, boom_x) = ((gf.rect[0] + gf.rect[2]) / 2.0, (boom.rect[0] + boom.rect[2]) / 2.0);
    assert!((gf_x - boom_x).abs() < 160.0 && gf.rect[1] < boom.rect[1] && gf.rect[3] > boom.rect[1], "{gf:?} {boom:?}");

    // HUD: acima dos ícones com o zoom do cenário; com o maior zoom do chart (1,3), ainda acima da barra.
    let bar = Layout::default().health_bar_y();
    let icons = bar + 9.0 - ICON_SIZE / 2.0;
    for focus in [Focus::Opponent, Focus::Player] {
        let y = |zoom: f32| screen_y(s, focus, zoom, boom.rect[3]);
        assert!(y(1.0) < icons, "{focus:?}: base em {} e ícones em {icons}", y(1.0));
        assert!(y(1.3) < bar - 4.0, "{focus:?}: base em {} e barra em {bar}", y(1.3));
    }
}

#[test]
fn support_prop_sits_between_the_singers_and_above_the_hud() {
    let repo = std::env::current_dir().expect("cwd");
    let root = std::env::temp_dir().join(format!("moonlua-support-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("assets")).expect("pasta");
    std::env::set_current_dir(&root).expect("cwd");

    let prop = |name: &str, z: i32| {
        write(&format!("assets/images/erect/{name}.png"), "x");
        format!(r#"{{"name":"{name}","assetPath":"erect/{name}","zIndex":{z},"position":[0,0]}}"#)
    };
    let props = [prop("bgDark", -100), prop("bgLight", -99), prop("stairsDark", 400), prop("stairsLight", 401)].join(",");
    let stage = format!(
        r#"{{"cameraZoom":1,"props":[{props}],"characters":{{
        "bf":{{"zIndex":200,"position":[1250,885],"cameraOffsets":[-100,-100]}},
        "gf":{{"zIndex":100,"position":[821.5,800],"cameraOffsets":[0,0]}},
        "dad":{{"zIndex":200,"position":[382,865],"cameraOffsets":[150,-100]}}}}}}"#
    );
    write("assets/data/stages/spookyMansionErect.json", &stage);
    // Outro cenário do mix: câmera mais perto, sem relâmpago.
    let room = |zoom: f32| stage.replace(r#""cameraZoom":1,"#, &format!(r#""cameraZoom":{zoom},"#));
    write("assets/data/stages/closeRoom.json", &room(1.1));
    write("assets/data/stages/wideRoom.json", &room(0.7));
    write("mods/mix/_polymod_meta.json", r#"{"title":"mix","api_version":"0.8.0"}"#);
    character("assets", "kids", (492, 549), [0, 0], "");
    character("assets", "hero", (336, 525), [0, 0], "");
    // A GF da base tem o mesmo nome da do mod, mas sem apoio.
    character("assets", "sitter", (340, 636), [-52, -50], "");
    let lit = "normalChar = CharacterDataParser.fetchCharacter('sitter-layer');";
    character("mods/mix", "sitter", (340, 636), [-52, -50], &boom_script("dark-box", lit, 130, 263));
    character("mods/mix", "sitter-layer", (340, 636), [-52, -50], &boom_script("lit-box", "", 150, 254));
    for name in ["dark-box", "lit-box"] {
        sheet("mods/mix", name, &["idle-left", "idle-right"], (765, 459));
    }

    // Como nas outras músicas: `globalOffsets` na conta e nenhuma camada normal.
    let global = boom_script("lit-box", "", 200, 331).replace("this.x - 200;", "this.x - 200 + globalOffsets[0];");
    character("mods/mix", "rocker", (340, 636), [25, -50], &global.replace("+ 331;", "+ 331 + globalOffsets[1];"));
    // Script sem caixa (como a versão pixel) e GF sem script nenhum.
    character("mods/mix", "stander", (340, 636), [0, 0], "class Stander extends SparrowCharacter {}\n");

    let chart_for = |gf: &str, stage: &str| {
        let meta = format!(
            r#"{{"songName":"Spookeez","timeChanges":[{{"t":0,"bpm":150}}],"playData":{{"characters":{{"player":"hero",
            "girlfriend":"{gf}","opponent":"kids"}},"stage":"{stage}"}}}}"#
        );
        let notes = r#"{"scrollSpeed":{"normal":1},"notes":{"normal":[{"t":0,"d":6}]},
            "events":[{"t":0,"e":"FocusCamera","v":1},{"t":2000,"e":"FocusCamera","v":0}]}"#;
        Chart::from_vslice(notes, &meta, None).expect("chart")
    };
    let chart = |stage: &str| chart_for("sitter", stage);

    set_mod("mix", true);
    let c = chart("spookyMansionErect");
    let conductor = Conductor::new(&c);
    let mut store = Store::default();
    let mut s = PlayScene::load_with(&mut store, &c);
    check_layout(&s, &store, "sitter", "dark-box", "kids", "hero");

    // Mesma luz do cenário nas duas caixas, uma exatamente em cima da outra e as duas atrás da GF.
    let d = drawn(&s, &store);
    let light = d["bgLight"].alpha;
    assert_eq!(d["lit-box"].alpha, 1.0);
    assert!((d["dark-box"].alpha - (1.0 - light)).abs() < 0.01 && light > 0.0);
    assert_eq!(d["lit-box"].rect, d["dark-box"].rect, "o canto é o do script do personagem escuro");
    assert!(d["lit-box"].order < d["dark-box"].order && d["dark-box"].order < d["sitter-layer"].order);

    // Olha para quem canta a partir da dança seguinte; nas duas camadas.
    for (ms, right) in [(400.0, false), (800.0, false), (2000.0, false), (2400.0, true)] {
        s.update(0.016, ms, &conductor, &c, false, false);
        let d = drawn(&s, &store);
        for name in ["lit-box", "dark-box"] {
            // No relâmpago de abertura (beat 4) a caixa escura some.
            if let Some(b) = d.get(name) {
                assert_eq!(b.u > 0.0, right, "{name} em {ms} ms");
            }
        }
    }
    s.reset();
    check_layout(&s, &store, "sitter", "dark-box", "kids", "hero");
    s.release(&mut store);
    assert!(store.live.is_empty(), "sobraram texturas: {:?}", store.live);

    // Outros cenários: tamanho do script onde cabe, menor (em volta do mesmo assento) onde passaria por trás da barra.
    let mut seats = Vec::new();
    for (stage, full) in [("wideRoom", true), ("closeRoom", false)] {
        let mut s = PlayScene::load_with(&mut store, &chart_for("rocker", stage));
        let b = check_box(&s, &store, ["lit-box", "rocker", "kids", "hero"], stage);
        let (w, h) = (b.rect[2] - b.rect[0], b.rect[3] - b.rect[1]);
        assert_eq!((w - 765.0).abs() < 0.01, full, "{stage}: {w}");
        assert!((w / h - 765.0 / 459.0).abs() < 1e-3 && w > 765.0 * SupportLayout::MIN_SCALE, "{stage}: {w}x{h}");
        assert_eq!(b.alpha, 1.0, "{stage}: sem camada escura");
        if full {
            // `this.x - 200 + globalOffsets[0]`, a partir do canto da GF (que já leva os offsets dela uma vez).
            let gf = s.girlfriend.as_ref().expect("gf").pos;
            assert_eq!([b.rect[0], b.rect[1]], [gf.x - 200.0 + 25.0, gf.y + 331.0 - 50.0]);
        }
        seats.push([(b.rect[0] + b.rect[2]) / 2.0, b.rect[1] + 0.28 * h]);
        s.release(&mut store);
        assert!(store.live.is_empty(), "{stage}");
    }
    assert!(seats[0].iter().zip(seats[1]).all(|(a, b)| (a - b).abs() < 0.01), "o assento mudou de lugar: {seats:?}");

    // Sem caixa no script, ou com o mod desligado (a GF da base com o mesmo nome): nada de caixa nem de camada.
    for (gf, stage, on) in [("stander", "closeRoom", true), ("stander", "spookyMansionErect", true), ("sitter", "closeRoom", false), ("sitter", "spookyMansionErect", false)] {
        set_mod("mix", on);
        let mut s = PlayScene::load_with(&mut store, &chart_for(gf, stage));
        let d = drawn(&s, &store);
        assert!(d.contains_key(gf) && d.contains_key("kids"), "{gf} em {stage}");
        assert!(!store.live.values().any(|n| n.ends_with("-box") || n.ends_with("-layer")), "{gf} em {stage} (mod {on}): {:?}", store.live);
        s.release(&mut store);
        assert!(store.live.is_empty(), "{gf} em {stage}");
    }

    robot(&mut store, &chart_for);
    pico_mixes(&repo);
    real_mod(&repo);
    let _ = std::env::set_current_dir(std::env::temp_dir());
    let _ = std::fs::remove_dir_all(root);
}

/// Atlas do Animate sem abreviação (o formato da A-Bot): `frames` = coluna do spritemap de cada quadro.
fn atlas(name: &str, (w, h): (u32, u32), frames: &[u32]) {
    let sprites: Vec<String> = (0..3)
        .map(|i| format!(r#"{{"SPRITE":{{"name":"000{i}","x":{},"y":0,"w":{w},"h":{h},"rotated":false}}}}"#, i * w))
        .collect();
    let items: Vec<String> = frames
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let el = format!(r#"{{"ATLAS_SPRITE_instance":{{"name":"000{s}","Matrix3D":{{"m00":1,"m11":1,"m30":300,"m31":40}}}}}}"#);
            format!(r#"{{"index":{i},"duration":1,"elements":[{el}]}}"#)
        })
        .collect();
    let layers = format!(r#"{{"LAYERS":[{{"Layer_name":"a","Frames":[{}]}}]}}"#, items.join(","));
    let dir = format!("assets/images/characters/{name}");
    write(&format!("{dir}/Animation.json"), &format!(r#"{{"ANIMATION":{{"SYMBOL_name":"r","TIMELINE":{layers}}},"metadata":{{"framerate":24}}}}"#));
    write(&format!("{dir}/spritemap1.json"), &format!(r#"{{"ATLAS":{{"SPRITES":[{}]}}}}"#, sprites.join(",")));
    write(&format!("{dir}/spritemap1.png"), "x");
}

/// Apoio de várias peças do jogo base, no formato do script da A-Bot: classe base em outro arquivo, corpo numa classe de
/// sprite, olhos que viram e versão escura.
fn robot(store: &mut Store, chart_for: &dyn Fn(&str, &str) -> Chart) {
    set_mod("mix", false);
    let base = r#"class RobotBase extends SparrowCharacter {
        function onCreate() {
            panel = new FunkinSprite(0, 0, Paths.image('characters/r/panel'));
            whites = new FunkinSprite().makeSolidColor(160, 60);
            pupil = FunkinSprite.createTextureAtlas(0, 0, "characters/r/eyes", "shared");
            robo = new RobotSprite(0, 0);
            viz = new AudioBars(FlxG.sound.music, false);
        }
        override function dance(force:Bool):Void {
            if (robo?.anim != null) robo.anim.play("", true, false, 1);
        }
        function lookLeft():Void {
            pupil.anim.play('', true, false, 0);
        }
        function lookRight():Void {
            pupil.anim.play('', true, false, 17);
        }
        function setup():Void {
            robo.x = this.x - 95 - (-this.globalOffsets[0] * this.scale.x);
            robo.y = this.y + 384 - (-this.globalOffsets[1] * this.scale.y);
            robo.zIndex = this.zIndex - 10;
            viz.x = robo.x + 207;
            whites.x = robo.x + 40;
            whites.y = robo.y + 250;
            whites.zIndex = robo.zIndex - 10;
            pupil.x = robo.x + 50;
            pupil.y = robo.y + 238;
            pupil.zIndex = whites.zIndex + 5;
            panel.x = robo.x + 150;
            panel.y = robo.y + 30;
            panel.zIndex = robo.zIndex - 8;
        }
    "#;
    let dark = r#"class RobotDark extends RobotBase {
        swap = new TextureSwap();
        swap.loadSwapImage(Paths.image('characters/r/dark/robo-night/spritemap1'));
        robo.shader = swap;
        normalChar = CharacterDataParser.fetchCharacter('pal');
    "#;
    character("assets", "pal", (300, 560), [4, -89], base);
    character("assets", "pal-dark", (300, 560), [4, -89], dark);
    // Outro nome, sem nada em comum: a classe base é achada pelas pastas de scripts.
    character("assets", "cousin", (300, 560), [4, -89], "class Cousin extends RobotBase {}\n");
    write("assets/scripts/stages/props/RobotSprite.hxc", "class RobotSprite extends FunkinSprite {\n loadTextureAtlas(\"characters/r/robo\", \"shared\");\n}");
    write("assets/images/characters/r/panel.png", "x");
    atlas("r/robo", (816, 360), &[0; 16]);
    atlas("r/dark/robo-night", (816, 360), &[0; 16]);
    let look: Vec<u32> = (0..32).map(|f| if f < 16 { 0 } else if f == 16 { 1 } else { 2 }).collect();
    atlas("r/eyes", (106, 38), &look);
    assets::clear_listing_cache();

    for (gf, stage, full) in [("pal", "wideRoom", true), ("pal", "closeRoom", false), ("cousin", "closeRoom", false)] {
        let c = chart_for(gf, stage);
        let conductor = Conductor::new(&c);
        let mut s = PlayScene::load_with(store, &c);
        assert_eq!(support_sheets(&s), ["panel", "eyes", "robo"], "{gf}");
        let when = format!("{gf} em {stage}");
        let body = check_box(&s, store, ["robo", gf, "kids", "hero"], &when);
        let k = (body.rect[2] - body.rect[0]) / 816.0;
        assert_eq!((k - 1.0).abs() < 1e-3, full, "{when}: escala {k}");
        assert!((SupportLayout::MIN_SCALE..1.001).contains(&k), "{when}: escala {k}");
        // Os olhos encolhem e andam junto com o corpo, entre o fundo e ele.
        let d = drawn(&s, store);
        let eyes = d["eyes"];
        assert!(d["panel"].order < eyes.order && eyes.order < body.order, "{when}");
        for (got, want) in [(eyes.rect[0] - body.rect[0], 50.0), (eyes.rect[1] - body.rect[1], 238.0), (eyes.rect[2] - eyes.rect[0], 106.0)] {
            assert!((got - want * k).abs() < 0.05, "{when}: {got} e {}", want * k);
        }
        // Senta-se na borda de cima, que quase não sai do lugar.
        let gf_y = s.girlfriend.as_ref().expect("gf").pos.y;
        assert!((body.rect[1] - (gf_y + 384.0 - 89.0)).abs() < 10.0, "{when}: topo em {}", body.rect[1]);

        // Olha para o oponente e depois para o jogador, e fica parado no fim de cada movimento.
        let column = |s: &PlayScene, store: &Store| (drawn(s, store)["eyes"].u / 106.0).round();
        assert_eq!(column(&s, store), 0.0, "{when}: antes de alguém cantar");
        for (ms, want) in [(100.0, 1.0), (2000.0, 2.0)] {
            for _ in 0..90 {
                s.update(1.0 / 60.0, ms, &conductor, &c, false, false);
            }
            assert_eq!(column(&s, store), want, "{when} em {ms} ms");
        }
        s.release(store);
        assert!(store.live.is_empty(), "{when}: {:?}", store.live);
    }

    // Personagem escuro no cenário do relâmpago: a versão clara por baixo, a escura por cima com o resto da luz.
    let c = chart_for("pal-dark", "spookyMansionErect");
    let conductor = Conductor::new(&c);
    let mut s = PlayScene::load_with(store, &c);
    let night = check_box(&s, store, ["robo-night", "pal-dark", "kids", "hero"], "escuro");
    let d = drawn(&s, store);
    assert!((night.alpha - (1.0 - AMBIENT_LIGHT)).abs() < 0.01 && d["robo"].alpha == 1.0 && d["robo"].order < night.order);
    assert_eq!(d["robo"].rect, night.rect);
    let (left, right) = (s.opponent.pos.x + s.opponent.size().x, s.boyfriend.pos.x);
    assert!(night.rect[2] - night.rect[0] <= right - left, "cabe no vão entre os cantores");
    s.update(0.016, 1601.0, &conductor, &c, false, false);
    let d = drawn(&s, store);
    assert!(d.contains_key("robo") && !d.contains_key("robo-night"), "no relâmpago só a clara");
    s.release(store);
    assert!(store.live.is_empty());

    // Falta uma peça (olhos, versão escura ou a imagem do fundo): a GF aparece sem apoio nenhum e nada sobra carregado.
    for (gf, lost) in [("pal-dark", "r/dark/robo-night/Animation.json"), ("cousin", "r/eyes/spritemap1.json"), ("pal", "r/panel.png")] {
        std::fs::remove_file(format!("assets/images/characters/{lost}")).expect("arquivo");
        assets::clear_listing_cache();
        let mut s = PlayScene::load_with(store, &chart_for(gf, "spookyMansionErect"));
        assert!(drawn(&s, store).contains_key(gf), "{gf} sem {lost}");
        assert!(!store.live.values().any(|n| ["robo", "robo-night", "panel", "eyes"].contains(&n.as_str())), "{lost}: {:?}", store.live);
        s.release(store);
        assert!(store.live.is_empty(), "{lost}");
    }
}

/// Com o pacote oficial em `dependencies/`: a A-Bot nos mixes do Pico (GF Nene ou Otis), sem mod nenhum.
fn pico_mixes(repo: &Path) {
    let songs = Path::new("dependencies/funkin-assets/preload/data/songs");
    std::env::set_current_dir(repo).expect("cwd");
    set_mod("nenemixes", false);
    let Ok(dir) = std::fs::read_dir(songs) else {
        eprintln!("(pulado: funkin.assets não está em dependencies/)");
        return;
    };
    let (mut store, mut with_robot) = (Store::default(), 0);
    for e in dir.flatten() {
        let id = e.file_name().to_string_lossy().into_owned();
        if !e.path().join(format!("{id}-metadata-pico.json")).is_file() {
            continue;
        }
        let Some((path, _)) = find_song(&e.path(), Some("hard"), Some("pico")) else { continue };
        let c = Chart::from_file_difficulty(&path, Some("hard")).expect("chart");
        let mut s = PlayScene::load_with(&mut store, &c);
        if s.girlfriend.is_some() && check_song(&s, &store, &id) {
            with_robot += 1;
        }
        s.release(&mut store);
        assert!(store.live.is_empty(), "{id}: {:?}", store.live);
    }
    eprintln!("({with_robot} mixes do Pico com a A-Bot)");
}

/// Com o NENEMIXES e o cenário oficial no projeto: a Spookeez da Nene de verdade; sem o mod, a música comum fica limpa.
fn real_mod(repo: &Path) {
    let song = Path::new("mods/nenemixes/data/songs/spookeez");
    std::env::set_current_dir(repo).expect("cwd");
    set_mod("nenemixes", true);
    if !repo.join(song).is_dir() || assets::find_asset("data/stages/spookyMansionErect.json").is_none() {
        eprintln!("(pulado: mods/nenemixes ou o spookyMansionErect não existe)");
        return;
    }
    let mut store = Store::default();
    let (path, _) = find_song(song, Some("hard"), Some("nene")).expect("mix da Nene");
    let c = Chart::from_file_difficulty(&path, Some("hard")).expect("chart");
    let mut s = PlayScene::load_with(&mut store, &c);
    check_layout(&s, &store, "cass-dark", "dark-boom", "spooky_dark", "nene-playable-dark");
    assert!(store.live.values().any(|n| n == "base-boom"), "caixa do clarão");
    s.release(&mut store);
    assert!(store.live.is_empty());

    // As outras músicas do mix: com caixa no script, ela aparece; sem (versão pixel), nada.
    let mut with_box = 0;
    for e in std::fs::read_dir("mods/nenemixes/data/songs").expect("songs").flatten() {
        let id = e.file_name().to_string_lossy().into_owned();
        let (path, _) = find_song(&e.path(), Some("hard"), Some("nene")).expect("mix");
        let c = Chart::from_file_difficulty(&path, Some("hard")).expect("chart");
        let mut s = PlayScene::load_with(&mut store, &c);
        if check_song(&s, &store, &id) {
            with_box += 1;
        } else {
            assert!(!store.live.values().any(|n| n.contains("boom")), "{id}: {:?}", store.live);
        }
        s.release(&mut store);
        assert!(store.live.is_empty(), "{id}");
    }
    eprintln!("({with_box} músicas do mix com caixa)");

    set_mod("nenemixes", false);
    let base = ["assets/preload", "dependencies/funkin-assets/preload"].map(|r| format!("{r}/data/songs/spookeez"));
    let Some(base) = base.iter().map(Path::new).find(|p| p.is_dir()) else { return };
    let (path, _) = find_song(base, Some("hard"), None).expect("Spookeez comum");
    let c = Chart::from_file_difficulty(&path, Some("hard")).expect("chart");
    assert!(!path.to_string_lossy().contains("mods/"), "{}", path.display());
    for who in [&c.player1, &c.player2, &c.gf, &c.stage].into_iter().flatten() {
        assert!(!who.contains("nene") && !who.contains("cassandra") && !who.contains("Erect"), "vazou do mod: {who}");
    }
    eprintln!("(NENEMIXES real conferido)");
}
