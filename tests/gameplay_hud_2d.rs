//! HUD do gameplay no contrato `gfx` (Lote 1 do port para wgpu): **zero alocação por frame** depois do
//! aquecimento, com a skin, os ícones e a câmera da HUD. Não precisa de GPU nem de janela.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use macroquad::color::Color;
use moonlua_engine::chart::{Chart, Direction};
use moonlua_engine::gfx::{FontId, RenderList, Tex, TexId, TextMetrics, LOGICAL_HD, Filter, GfxError, TextureStore};
use moonlua_engine::healthicon::{HealthIcon2D, HealthIcons2D};
use moonlua_engine::noteskin::NoteSkin2D;
use moonlua_engine::render::{render_banner, render_gameplay_hud, HudFrame, PlayfieldFx};
use moonlua_engine::rhythm::{GameEvent, Gameplay, Judgement, LaneInput};
use moonlua_engine::sparrow::SparrowAtlas;

struct CountingAlloc;

thread_local! {
    static ALLOCS: Cell<u64> = const { Cell::new(0) };
}

fn allocs_now() -> u64 {
    ALLOCS.try_with(Cell::get).unwrap_or(0)
}

// SAFETY: só repassa ao `System` e incrementa um contador `const` thread-local (não aloca).
unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let _ = ALLOCS.try_with(|c| c.set(c.get().wrapping_add(1)));
        unsafe { System.alloc(l) }
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        let _ = ALLOCS.try_with(|c| c.set(c.get().wrapping_add(1)));
        unsafe { System.alloc_zeroed(l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        let _ = ALLOCS.try_with(|c| c.set(c.get().wrapping_add(1)));
        unsafe { System.realloc(p, l, n) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
}

#[global_allocator]
static GLOBAL: CountingAlloc = CountingAlloc;

struct Mono;
impl TextMetrics for Mono {
    fn measure(&self, _: FontId, size: f32, s: &str) -> f32 {
        s.chars().count() as f32 * size * 0.5
    }
}

const NOTES_XML: &str = r#"<TextureAtlas imagePath="notes.png">
  <SubTexture name="noteDown0001" x="0" y="0" width="157" height="154"/>
  <SubTexture name="noteLeft0001" x="157" y="0" width="154" height="157"/>
  <SubTexture name="noteRight0001" x="0" y="154" width="154" height="157"/>
  <SubTexture name="noteUp0001" x="154" y="157" width="157" height="154"/>
</TextureAtlas>"#;

const STRUMS_XML: &str = r#"<TextureAtlas>
  <SubTexture name="staticLeft0001" x="0" y="0" width="10" height="10"/>
  <SubTexture name="pressLeft0001" x="0" y="0" width="10" height="10"/>
  <SubTexture name="confirmLeft0001" x="0" y="0" width="10" height="10"/>
  <SubTexture name="staticDown0001" x="0" y="0" width="10" height="10"/>
  <SubTexture name="staticUp0001" x="0" y="0" width="10" height="10"/>
  <SubTexture name="staticRight0001" x="0" y="0" width="10" height="10"/>
</TextureAtlas>"#;

/// Aceita qualquer textura.
struct Ids(u32);

impl TextureStore for Ids {
    fn load_image(&mut self, _: &std::path::Path, f: Filter) -> Result<Tex, GfxError> {
        self.upload_rgba(1, 1, &[], f)
    }
    fn upload_rgba(&mut self, w: u32, h: u32, _: &[u8], _: Filter) -> Result<Tex, GfxError> {
        self.0 += 1;
        Ok(tex(self.0, w as f32, h as f32))
    }
    fn release(&mut self, _: TexId) {}
}

fn tex(id: u32, w: f32, h: f32) -> Tex {
    Tex { id: TexId(id), w, h }
}

#[test]
fn gameplay_hud_zero_alloc_per_frame_after_warmup() {
    let chart = Chart::from_json_str(include_str!("fixtures/base_chart.json")).expect("fixture");
    let mut gameplay = Gameplay::new(&chart);
    let skin = NoteSkin2D::from_parts(
        Some((SparrowAtlas::parse(NOTES_XML).expect("xml"), tex(2, 311.0, 311.0))),
        Some((SparrowAtlas::parse(STRUMS_XML).expect("xml"), tex(3, 10.0, 10.0))),
        None,
        Some(tex(4, 800.0, 200.0)),
    );
    let icons = HealthIcons2D {
        player: HealthIcon2D::placeholder("bf", Color::new(0.2, 0.7, 0.8, 1.0)),
        opponent: HealthIcon2D::placeholder("dad", Color::new(0.7, 0.4, 0.8, 1.0)),
    };
    let notes = moonlua_engine::note_kinds::NoteBook::default();
    let effects = moonlua_engine::note_fx::NoteFx::with(&mut Ids(9), &Default::default());
    let mut fx = PlayfieldFx::default();
    let mut out = RenderList::default();
    let mut input = LaneInput::default();

    let frame = |i: u32, out: &mut RenderList, fx: &mut PlayfieldFx, gameplay: &mut Gameplay, input: &mut LaneInput| {
        let song_ms = -2400.0 + f64::from(i) * 16.0;
        input.held[0] = i % 30 < 10;
        input.pressed[0] = i % 30 == 0;
        if i % 20 == 0 {
            fx.on_event(&GameEvent::PlayerHit { direction: Direction::Left, judgement: Judgement::Sick, diff_ms: 0.0 });
            gameplay.stats.register_hit(Judgement::Sick);
        }
        if i % 45 == 0 {
            fx.on_event(&GameEvent::PlayerMiss { direction: Direction::Down });
            gameplay.stats.register_miss();
        }
        fx.tick(1.0 / 60.0);
        out.begin(LOGICAL_HD);
        let f = HudFrame {
            gameplay,
            song_ms,
            speed: 1.1,
            input,
            skin: &skin,
            notes: &notes,
            effects: Some(&effects),
            look: Default::default(), bar_frame: None, theme: None,
            icons: Some(&icons),
            crochet_ms: 600.0,
            hud_zoom: 1.0 + (i % 8) as f32 * 0.005,
            hud_angle: 0.0,
            debug: None, over_notes: None,
        };
        render_gameplay_hud(out, &Mono, &f, fx);
        if i % 100 == 50 {
            render_banner(out, "Game Over", "R para tentar de novo | Esc para voltar", true);
        }
    };

    // Aquecimento: todos os textos, popups e capacidades já vistos uma vez.
    for i in 0..300 {
        frame(i, &mut out, &mut fx, &mut gameplay, &mut input);
    }
    let before = allocs_now();
    assert!(before > 0, "o contador de alocações precisa estar ativo");
    for i in 300..900 {
        frame(i, &mut out, &mut fx, &mut gameplay, &mut input);
    }
    let allocs = allocs_now() - before;
    assert!(!out.is_empty());
    assert_eq!(out.legacy_count(), 0, "o HUD não usa nenhum fallback Legacy");
    assert_eq!(allocs, 0, "alocações no laço do HUD (600 frames)");
}
