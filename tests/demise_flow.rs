//! A Demise inteira, com o script de cenário e o HUD que vão no overlay do Mario's Madness e arte de mentira: camadas, trocas de
//! elenco, cutscene, relógio que mente e a faxina no fim. Um teste só: a cwd é do processo.

use std::collections::BTreeSet;
use std::path::Path;

use moonlua_engine::gfx::{Filter, GfxError, RenderCmd, RenderList, Tex, TexId, TextureStore};
use moonlua_engine::play::{load_song_pick, SongPick};
use moonlua_engine::rhythm::Conductor;
use moonlua_engine::scene::PlayScene;

/// Conta o que está na placa.
#[derive(Default)]
struct Store {
    next: u32,
    live: BTreeSet<u32>,
}

impl TextureStore for Store {
    fn load_image(&mut self, path: &Path, _: Filter) -> Result<Tex, GfxError> {
        assert!(path.is_file(), "{}", path.display());
        self.next += 1;
        self.live.insert(self.next);
        Ok(Tex { id: TexId(self.next), w: 64.0, h: 64.0 })
    }
    fn upload_rgba(&mut self, w: u32, h: u32, _: &[u8], _: Filter) -> Result<Tex, GfxError> {
        Err(GfxError::Size { w, h, reason: "não usado" })
    }
    fn release(&mut self, id: TexId) {
        // Id repetido (folha dividida): o store o ignora, como os de verdade.
        self.live.remove(&id.0);
    }
}

fn write(rel: &str, body: impl AsRef<[u8]>) {
    let p = Path::new("mods").join(rel);
    std::fs::create_dir_all(p.parent().expect("pai")).expect("pasta");
    std::fs::write(p, body).expect("arquivo");
}

fn sheet(image: &str, prefixes: &[&str]) {
    let png = [b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".as_slice(), &64u32.to_be_bytes(), &64u32.to_be_bytes(), &[8, 6, 0, 0, 0]].concat();
    write(&format!("amostra/images/{image}.png"), png);
    if !prefixes.is_empty() {
        let frames: String = prefixes.iter().flat_map(|p| (0..16).map(move |i| format!(r#"<SubTexture name="{p}{i:04}" x="0" y="0" width="10" height="10"/>"#))).collect();
        write(&format!("amostra/images/{image}.xml"), format!("<TextureAtlas imagePath=\"a.png\">{frames}</TextureAtlas>"));
    }
}

struct Run {
    scene: PlayScene,
    store: Store,
    conductor: Conductor,
    chart: moonlua_engine::chart::Chart,
    ms: f64,
}

impl Run {
    fn new(song: &str) -> Self {
        let src = load_song_pick(Path::new(&format!("mods/amostra/songs/{song}")), Some("hard"), &SongPick::default());
        assert_eq!(src.chart.stage.as_deref(), Some("demiseport"), "{}", src.label);
        let mut store = Store::default();
        let scene = PlayScene::load_with(&mut store, &src.chart);
        Self { scene, store, conductor: Conductor::new(&src.chart), chart: src.chart, ms: 0.0 }
    }

    fn to(&mut self, seconds: f64) {
        while self.ms < seconds * 1000.0 {
            self.ms = (self.ms + 20.0).min(seconds * 1000.0);
            self.scene.update(0.02, self.ms, &self.conductor, &self.chart, false, false);
        }
    }

    /// As camadas do mundo à vista agora.
    fn shown(&self) -> Vec<&str> {
        let s = &self.scene.stage;
        (0..s.data.layers.len()).filter(|i| s.layer_now(*i).1 > 0.0).map(|i| s.data.layers[i].image.rsplit('/').next().unwrap_or_default()).collect()
    }

    fn quads(&self) -> usize {
        let mut out = RenderList::default();
        self.scene.render_world(&mut out);
        for c in out.cmds() {
            if let RenderCmd::Quad { pos, .. } = c {
                assert!(pos.iter().flatten().all(|v| v.is_finite()), "{:.0} ms", self.ms);
            }
        }
        out.cmds().len()
    }
}

#[test]
fn demise_plays_from_the_first_run_to_the_blackout() {
    let overlay = Path::new(env!("CARGO_MANIFEST_DIR")).join("mods/.overlay/friday-night-funkin-marios-madness");
    let (Ok(stage), Ok(hud)) = (std::fs::read(overlay.join("stages/demiseport.lua")), std::fs::read(overlay.join("data/hud.json"))) else {
        eprintln!("sem o overlay do Mario's Madness: nada a testar");
        return;
    };
    let root = std::env::temp_dir().join(format!("moonlua-demise-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("pasta");
    std::env::set_current_dir(&root).expect("cwd");
    write("amostra/pack.json", r#"{"name":"Amostra"}"#);
    write(".overlay/amostra/stages/demiseport.lua", stage);
    write(".overlay/amostra/data/hud.json", hud);
    write("amostra/stages/demiseport.json", r#"{"directory":"","defaultZoom":0.6,"isPixelStage":false,"boyfriend":[380,350],"girlfriend":[400,130],"opponent":[1900,100],"hide_girlfriend":true}"#);
    for (song, opponent) in [("demise", "mx_demise"), ("ninguem", "none")] {
        write(&format!("amostra/songs/{song}/Inst.ogg"), "x");
        let at = [(46.66, "11", ""), (65.61, "11", ""), (70.11, "0", ""), (125.61, "1", ""), (146.76, "3", ""), (168.0, "4", ""), (178.42, "2", ""), (182.21, "5", ""), (182.53, "9", ""), (188.21, "6", ""), (191.68, "7", ""), (191.76, "9", ""), (192.86, "8", "")];
        let mut events: Vec<String> = at.iter().map(|(t, a, b)| format!(r#"[{},[["Triggers Universal","{a}","{b}"]]]"#, t * 1000.0)).collect();
        events.push(r#"[193260,[["Timebar Gimmick","20.22",""]]]"#.into());
        write(
            &format!("amostra/data/{song}/{song}-hard.json"),
            format!(
                r#"{{"song":{{"song":"Demise","bpm":190,"stage":"demiseport","player1":"bf_demise","player2":"{opponent}","gfVersion":"none","events":[{}],
                    "notes":[{{"mustHitSection":true,"sectionNotes":[[100,0,0],[213000,1,0]]}}]}}}}"#,
                events.join(",")
            ),
        );
    }
    for (id, image, idle) in [
        ("bf_demise", "Demise_BF_Assets", "BF Running"),
        ("bf_demiseUG", "Demise_BF_Assets_Underground", "BF Running"),
        ("mx_demise", "MX_Demise_Assets", "MX Running Upper Body"),
        ("mx_demiseUG", "MX_Demise_Assets_Underground", "MX Running Upper Body"),
    ] {
        sheet(&format!("characters/{image}"), &[idle, "Canta", "BF Right Arm", "Bottom", "MX Running Legs", "MX Running Right Arm"]);
        write(
            &format!("amostra/characters/{id}.json"),
            format!(
                r#"{{"image":"characters/{image}","scale":1,"position":[-30,230],"camera_position":[0,0],"healthicon":"x","healthbar_colors":[10,20,30],"sing_duration":4,"flip_x":false,"no_antialiasing":false,
                    "animations":[{{"anim":"idle","name":"{idle}","fps":0,"loop":true,"indices":[],"offsets":[0,0]}},{{"anim":"singLEFT","name":"Canta","fps":24,"loop":false,"indices":[],"offsets":[0,0]}}]}}"#
            ),
        );
    }
    for (image, prefix) in [
        ("1/Demise_BG_BG2", ""), ("1/Demise_BG_BGCaca", ""), ("1/Demise_BG_suelo", "Floor"), ("1/Demise_BG_BG1", ""), ("1/transition", ""),
        ("1/Demise_BG_Foreground1", ""), ("1/Demise_BG_Foreground2", ""), ("1/Demise_BG_Foreground3", ""), ("1/Demise_BG_Foreground4", ""),
        ("2/Demise_BG2_Mountains.png", ""), ("2/Demise_BG2_BGLower.png", ""), ("2/Demise_BG2_BG1", ""), ("2/Demise_BG2_BG2", ""),
        ("2/Demise_BG2_suelo", "Floor"), ("2/Demise_BG2_techo", "Celling"), ("2/Demise_BG2_Foreground1", ""), ("2/Demise_BG2_Foreground2", ""),
        ("cutscene/DemiseBF_Cutscene1", "BFheadcutscene"), ("cutscene/DemiseBF_Cutscene2", "Bodies"), ("cutscene/DemiseBF_Cutscene3", "Bodies"),
        ("cutscene/DemiseBF_Cutscene4", "GFHeadcutscene"), ("cutscene/MXJump", ""),
    ] {
        let prefixes: Vec<&str> = Some(prefix).filter(|p| !p.is_empty()).into_iter().collect();
        sheet(&format!("mario/MX/demise/{image}"), &prefixes);
    }
    for image in ["healthBarNEW", "timeBar"] {
        sheet(image, &[]);
    }

    let mut run = Run::new("demise");
    assert!(run.scene.hud.is_some() && run.scene.clock_trick.is_some(), "o tema do overlay e o relógio");
    assert!(run.scene.note_skin.is_none(), "sem a folha de setas do tema, valem as comuns");

    run.to(40.0);
    let up = run.shown();
    assert!(up.contains(&"Demise_BG_suelo") && up.contains(&"Demise_BG_BG1") && !up.iter().any(|i| i.contains("BG2_")), "{up:?}");
    assert_eq!(up.iter().filter(|i| **i == "MX_Demise_Assets").count(), 2, "pernas e braço");
    assert!(run.quads() > 10);

    // O tronco segue os quadros das pernas; cantando, sai do lugar com elas.
    assert_eq!(run.scene.drift()[1].y, 0.0);
    run.scene.opponent.sing(moonlua_engine::chart::Direction::Left, false);
    let mut reach = 0.0f32;
    for _ in 0..10 {
        run.to(run.ms / 1000.0 + 0.02);
        reach = reach.min(run.scene.drift()[1].y);
    }
    assert!(reach < -20.0 && reach >= -94.8, "{reach}");

    run.to(140.0);
    let down = run.shown();
    assert!(down.contains(&"Demise_BG2_suelo") && !down.contains(&"Demise_BG_suelo"), "{down:?}");
    assert_eq!((run.scene.opponent.name.as_str(), run.scene.boyfriend.name.as_str()), ("mx_demiseUG", "bf_demiseUG"));

    run.to(150.0);
    assert_eq!((run.scene.opponent.tint(), run.scene.stage.hosts[1].tint), ([0.0; 3], [0.0; 3]), "silhuetas no vermelho, pernas também");
    run.to(171.0);
    assert_eq!(run.scene.opponent.tint(), [1.0; 3]);

    run.to(181.0);
    assert_eq!(run.scene.opponent.name, "mx_demise");
    run.to(186.0);
    assert!(run.shown().contains(&"DemiseBF_Cutscene3") && run.scene.boyfriend.alpha == 0.0 && run.scene.opponent.alpha == 0.0);
    assert!(run.scene.hud_alpha < 0.2);
    run.to(192.5);
    assert!((run.scene.hud_alpha - 1.0).abs() < 1e-3);

    run.to(195.0);
    assert!(!run.shown().contains(&"DemiseBF_Cutscene3") && run.scene.boyfriend.alpha == 1.0 && run.scene.opponent.alpha == 1.0);
    let clock = |run: &Run, ms: f64| run.scene.themed(ms, 214_000.0).expect("tema").clock;
    assert!(clock(&run, 193_000.0).left_s == 0 && clock(&run, 205_000.0).left_s == 0, "parecia o fim, e o relógio fica preso nele");
    assert!((195_000..200_000).step_by(13).any(|ms| clock(&run, f64::from(ms)).shake[0] > 6.0));
    run.to(214.0);
    run.quads();

    // Reinício: tudo como no começo, sem carregar nada de novo.
    let loaded = run.store.next;
    run.scene.reset();
    run.ms = 0.0;
    run.to(5.0);
    assert_eq!((run.scene.opponent.name.as_str(), run.scene.opponent.tint(), run.store.next), ("mx_demise", [1.0; 3], loaded));
    assert!(run.shown().contains(&"Demise_BG_suelo"));

    // Fim: nada fica na placa para a música seguinte.
    let Run { mut scene, mut store, .. } = run;
    scene.release(&mut store);
    assert_eq!(store.live.len(), 0);

    // O oponente `none`: ninguém no lugar dele, nem boneco, nem ícone, até o script pôr alguém.
    let mut run = Run::new("ninguem");
    assert!(!run.scene.opponent.has_sprite());
    let quads = run.quads();
    assert!(quads > 0);
    run.to(60.0);
    run.scene.opponent.sing(moonlua_engine::chart::Direction::Left, false);
    run.to(61.0);
    run.quads();
    assert!(!run.scene.opponent.has_sprite());
    run.to(214.0);
    run.quads();
    let Run { mut scene, mut store, .. } = run;
    scene.release(&mut store);
    assert_eq!(store.live.len(), 0);
}
