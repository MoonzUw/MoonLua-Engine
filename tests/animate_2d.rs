//! Atlas do Animate no contrato (`AnimateSprite2D`), com os assets oficiais do FNF v0.8 quando existem.
//! Sem eles (clone limpo), cada teste só retorna. Não precisa de GPU: o `TextureStore` aqui é falso.

use moonlua_engine::animate::{Affine, AnimateSprite2D};
use moonlua_engine::audio::MenuAudio;
use moonlua_engine::gfx::{Blend, Filter, FontId, GfxError, RenderCmd, RenderList, Tex, TexId, TextMetrics, TextureStore, LOGICAL_HD};
use moonlua_engine::menu::{legacy, LoadCaps, MenuContext, MenuInput, TitleState};
use moonlua_engine::results::{Rank, ResultsParams, ResultsState, Tallies};
use std::path::{Path, PathBuf};

fn present(rel: &str) -> Option<PathBuf> {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets").join(rel);
    if p.exists() {
        Some(p)
    } else {
        eprintln!("(pulado: {rel} não existe)");
        None
    }
}

/// Store sem GPU: dá ids a partir de 100, guarda o que foi liberado.
#[derive(Default)]
struct FakeStore {
    next: u32,
    loaded: Vec<PathBuf>,
    released: Vec<TexId>,
}

impl TextureStore for FakeStore {
    fn load_image(&mut self, path: &Path, _: Filter) -> Result<Tex, GfxError> {
        if !path.exists() {
            return Err(GfxError::Io { path: path.display().to_string(), source: std::io::ErrorKind::NotFound.into() });
        }
        // Tamanho real da imagem (só CPU: decodificar não precisa de janela).
        let (w, h) = std::fs::read(path)
            .ok()
            .and_then(|b| macroquad::texture::Image::from_file_with_format(&b, None).ok())
            .map_or((2048.0, 2048.0), |i| (f32::from(i.width), f32::from(i.height)));
        self.next += 1;
        self.loaded.push(path.to_path_buf());
        Ok(Tex { id: TexId(100 + self.next), w, h })
    }
    fn upload_rgba(&mut self, w: u32, h: u32, _: &[u8], _: Filter) -> Result<Tex, GfxError> {
        self.next += 1;
        Ok(Tex { id: TexId(100 + self.next), w: w as f32, h: h as f32 })
    }
    fn release(&mut self, id: TexId) {
        self.released.push(id);
    }
}

struct Mono;
impl TextMetrics for Mono {
    fn measure(&self, _: FontId, size: f32, s: &str) -> f32 {
        s.chars().count() as f32 * size * 0.5
    }
}

fn quads_with(l: &RenderList, tex: TexId) -> usize {
    l.cmds().iter().filter(|c| matches!(c, RenderCmd::Quad { tex: t, .. } if *t == tex)).count()
}

#[test]
fn results_atlases_bake_and_draw_every_frame_without_alloc() {
    for rel in [
        "shared/images/resultScreen/results-bf/resultsEXCELLENT",
        "shared/images/resultScreen/results-bf/resultsSHIT",
        "shared/images/resultScreen/results-bf/resultsPERFECT/bed",
    ] {
        let Some(dir) = present(rel) else { continue };
        let mut store = FakeStore::default();
        let spr = AnimateSprite2D::load(&mut store, &dir).unwrap_or_else(|| panic!("{rel}: não carregou"));
        assert_eq!(spr.textures.len(), store.loaded.len());
        let main = spr.baked_main();
        assert_eq!(main.len(), spr.atlas.main.length, "{rel}");
        // Cada quadro assado = o achatamento do macroquad (mesma contagem de pedaços com sprite).
        let src = spr.atlas.main_source();
        for f in [0, main.len() / 2, main.len() - 1] {
            let expect = spr.atlas.collect(&src, f).iter().filter(|p| spr.atlas.sprites.contains_key(&p.sprite)).count();
            assert_eq!(main.frame(f).len(), expect, "{rel} quadro {f}");
        }
        // Desenha todos os quadros (como o Results) e confere zero alocação depois do aquecimento.
        let tex = spr.textures[0].id;
        let t = Affine([0.8, 0.0, 0.0, 0.8, 100.0, 50.0]);
        let mut l = RenderList::default();
        let mut biggest = 0;
        for f in 0..main.len() {
            l.begin(LOGICAL_HD);
            spr.draw_main_frame(&mut l, f, t, 0xFFFF_FFFF);
            assert_eq!(l.skipped(), 0, "{rel} quadro {f}");
            biggest = biggest.max(quads_with(&l, tex));
        }
        assert!(biggest > 0, "{rel}: nenhum quad");
        let caps = l.capacities();
        for f in 0..main.len() {
            l.begin(LOGICAL_HD);
            spr.draw_main_frame(&mut l, f, t, 0xFFFF_FFFF);
        }
        assert_eq!(l.capacities(), caps, "{rel}: alocou depois do aquecimento");
        let mut spr = spr;
        spr.release(&mut store);
        assert_eq!(store.released.len(), store.loaded.len());
    }
}

#[test]
fn title_press_enter_uses_contract_atlas_in_wgpu_mode() {
    let Some(_) = present("preload/images/title-screen-text/Animation.json") else { return };
    if present("preload/images/titleEnter.xml").is_some() {
        // Assets 0.2.x: o "Press Enter" é Sparrow e o atlas nem é usado.
        return;
    }
    let mut store = FakeStore::default();
    let mut title = TitleState::load_with(&mut store, LoadCaps::CONTRACT);
    assert!(title.has_sprites());
    let atlas_png = store.loaded.iter().position(|p| p.ends_with("title-screen-text/spritemap1.png"));
    let tex = TexId(101 + atlas_png.expect("spritemap do title-screen-text não subiu") as u32);

    let mut ctx = MenuContext::new(MenuAudio::silent());
    title.on_enter(&mut ctx);
    title.skip_intro();
    let mut l = RenderList::default();
    l.begin(LOGICAL_HD);
    title.render(&ctx, &mut l, &Mono);
    assert!(quads_with(&l, tex) > 0, "o atlas não foi desenhado pelo contrato");
    assert!(
        !l.cmds().iter().any(|c| matches!(c, RenderCmd::Legacy { slot: legacy::TITLE_ENTER_ATLAS, .. })),
        "no wgpu não pode sobrar o marcador do macroquad"
    );
    assert_eq!(l.skipped(), 0);
}

fn params(t: Tallies) -> ResultsParams {
    ResultsParams {
        story_mode: false,
        title: "Bopeebo by Kawai Sprite".into(),
        difficulty_id: "normal".into(),
        character_id: "bf".into(),
        score: 123_456,
        tallies: t,
        new_highscore: false,
    }
}

fn tallies(sick: u32, good: u32, missed: u32) -> Tallies {
    let hit = sick + good;
    Tallies { sick, good, missed, max_combo: hit, total_notes_hit: hit, total_notes: hit + missed, ..Default::default() }
}

#[test]
fn results_character_draws_through_contract_without_macroquad() {
    // (rank, julgamentos, pastas que precisam existir, personagens esperados)
    let cases: [(Rank, Tallies, &[&str], usize); 3] = [
        (Rank::Excellent, tallies(90, 5, 2), &["shared/images/resultScreen/results-bf/resultsEXCELLENT"], 1),
        (Rank::Shit, tallies(10, 0, 30), &["shared/images/resultScreen/results-bf/resultsSHIT"], 1),
        (
            Rank::Good,
            tallies(60, 5, 15),
            &["shared/images/resultScreen/results-bf/resultsGOOD/bf", "shared/images/resultScreen/results-bf/resultsGOOD/resultGirlfriendGOOD.xml"],
            2,
        ),
    ];
    if present("preload/data/players/bf.json").is_none() {
        return;
    }
    for (rank, t, needs, expected) in cases {
        if needs.iter().any(|n| present(n).is_none()) {
            continue;
        }
        let mut store = FakeStore::default();
        let mut st = ResultsState::new_contract(params(t), &mut store);
        assert_eq!(st.rank(), rank);
        assert_eq!(st.contract_characters(), expected, "{rank:?}");

        let mut ctx = MenuContext::new(MenuAudio::silent());
        let mut out = RenderList::with_capacity(16_384, 64);
        // Antes do atraso do rank o personagem não aparece.
        out.begin(LOGICAL_HD);
        st.render_characters(&mut out);
        assert!(out.is_empty(), "{rank:?}: apareceu antes da hora");
        // ~4,5 s a 60 fps: passa do `bf_delay` (95/24 s) e anima.
        let caps = out.capacities();
        let mut drew = 0;
        for _ in 0..270 {
            st.update(&MenuInput::default(), 1.0 / 60.0, &mut ctx);
            out.begin(LOGICAL_HD);
            st.render_characters(&mut out);
            assert_eq!(out.skipped(), 0, "{rank:?}");
            assert_eq!(out.legacy_count(), 0, "{rank:?}");
            drew = drew.max(out.len());
        }
        assert!(drew > 0, "{rank:?}: personagem não desenhou");
        assert_eq!(out.capacities(), caps, "{rank:?}: alocou por frame");
        let ids: Vec<TexId> = (1..=store.next).map(|i| TexId(100 + i)).collect();
        assert!(out.cmds().iter().all(|c| matches!(c, RenderCmd::Quad { tex, .. } if ids.contains(tex))));
        st.release_contract(&mut store);
        assert_eq!(store.released.len(), store.loaded.len(), "{rank:?}");
    }
}

#[test]
fn whole_results_screen_renders_in_contract() {
    if present("preload/data/players/bf.json").is_none() || present("shared/images/resultScreen/results.xml").is_none() {
        return;
    }
    for (rank, t) in [(Rank::Excellent, tallies(90, 5, 2)), (Rank::Shit, tallies(10, 0, 30))] {
        let mut store = FakeStore::default();
        let mut p = params(t);
        p.new_highscore = true;
        let mut st = ResultsState::new_contract(p, &mut store);
        // 7 imagens + 4 Sparrow de números + 5 animações + placar digital = 17.
        assert_eq!(st.contract_assets(), 17, "{rank:?}: faltou asset da tela");
        assert!(st.contract_characters() >= 1, "{rank:?}");

        let mut ctx = MenuContext::new(MenuAudio::silent());
        let mut out = RenderList::with_capacity(16_384, 64);
        let (mut silhouette, mut rotated_scroll, mut max_quads) = (false, false, 0);
        let mut caps = None;
        // 9 s a 60 fps: passa pelo flash da porcentagem (~4 s), pelo personagem e pelo texto do rank.
        for frame in 0..540 {
            st.update(&MenuInput::default(), 1.0 / 60.0, &mut ctx);
            out.begin(LOGICAL_HD);
            st.render(&mut out);
            assert_eq!(out.skipped(), 0, "{rank:?} frame {frame}");
            assert_eq!(out.legacy_count(), 0, "{rank:?} frame {frame}: sobrou marcador do macroquad");
            assert!(matches!(out.cmds().first(), Some(RenderCmd::Clear { color: 0xFF00_FFFF })), "{rank:?}");
            for c in out.cmds() {
                if let RenderCmd::Quad { blend, pos, .. } = c {
                    silhouette |= *blend == Blend::Silhouette;
                    // Faixa girada -3,8°: os cantos de cima não ficam na mesma altura.
                    rotated_scroll |= (pos[0][1] - pos[1][1]).abs() > 1.0 && pos[0][1] > 0.0;
                }
            }
            max_quads = max_quads.max(out.len());
            if frame == 300 {
                caps = Some(out.capacities());
            }
        }
        assert!(silhouette, "{rank:?}: flash branco (PureColor) da porcentagem não apareceu");
        assert!(rotated_scroll, "{rank:?}: texto do rank girado não apareceu");
        assert!(max_quads > 50, "{rank:?}: tela quase vazia ({max_quads})");
        assert_eq!(Some(out.capacities()), caps, "{rank:?}: render alocou depois do aquecimento");
        st.release_contract(&mut store);
        assert_eq!(store.released.len(), store.loaded.len(), "{rank:?}: textura vazou");
    }
}
