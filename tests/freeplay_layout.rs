//! Layout do Freeplay sobre o `moonz_select` de verdade: cápsulas em coluna reta, nome da semana sem encostar em
//! DIFFICULTY, painel lateral recortado e o DJ de um personagem cujo atlas não tem o rótulo `Idle`. Igual nos dois builds.

use std::path::Path;

use moonlua_engine::select_adapter::catalog;
use moonlua_engine::select_adapter::freeplay_layout::{FreeplayLayout, COLUMN_X};
use moonlua_engine::select_adapter::vfs::Roots;
use moonz_select::assets::AssetBank;
use moonz_select::engine::{ManualClock, NullAudio, Rect, SpriteFrame, Vfs};
use moonz_select::ids::{CharId, DiffId, FontId, SoundId, TextureId};
use moonz_select::module::SelectModule;
use moonz_select::state::catalog::{CatalogBuilder, CharSpec, EntrySpec, SongSpec, StyleSpec};
use moonz_select::state::char_select::CsConfig;
use moonz_select::state::data::{Favorites, MemScores, StyleDef, Unlock};
use moonz_select::state::input::{Action, ActionSet, InputTracker};
use moonz_select::tuning::layout::freeplay as L;
use moonz_select::view::painter::{DrawCmd, DrawList};
use moonz_select::view::UiAssets;

const DJ: &str = "freeplay/freeplay-nene";
const CAPSULE: &str = "freeplay/freeplayCapsule/capsule/freeplayCapsule";
const PANEL: TextureId = TextureId(9000);

/// Tudo existe, menos o rótulo `Idle` no atlas do DJ. O corpo da cápsula tem as medidas reais.
#[derive(Default)]
struct Fake(u32);
impl Vfs for Fake {
    fn load_texture(&mut self, logical: &str) -> Option<TextureId> {
        if logical == DJ {
            return None;
        }
        self.0 += 1;
        Some(TextureId(self.0))
    }
    fn load_frames(&mut self, atlas: &str, prefix: &str) -> Option<Box<[SpriteFrame]>> {
        if atlas == DJ && prefix != "nene freeplay idle" {
            return None;
        }
        self.0 += 1;
        let tex = TextureId(self.0);
        let f = if atlas == CAPSULE {
            SpriteFrame { tex, src: Rect::new(0.0, 0.0, 585.0, 131.0), off: [-14.0, -1.0], full: [612.0, 132.0], rotated: false }
        } else {
            SpriteFrame::whole(tex, 32.0, 32.0)
        };
        Some(Box::new([f]))
    }
    fn load_font(&mut self, _: &str) -> Option<FontId> { Some(FontId(1)) }
    fn resolve_sound(&mut self, _: &str) -> Option<SoundId> { None }
    fn release_texture(&mut self, _: TextureId) {}
    fn release_font(&mut self, _: FontId) {}
    fn placeholder_texture(&mut self) -> TextureId { TextureId(0) }
    fn default_font(&mut self) -> FontId { FontId(0) }
    fn texture_size(&self, _: TextureId) -> (f32, f32) { (32.0, 32.0) }
}

/// `x` do grupo de cada cápsula (desfazendo trim e escala) na ordem do desenho.
fn capsule_xs(list: &DrawList, style: &StyleDef) -> Vec<f32> {
    list.cmds()
        .iter()
        .filter_map(|c| match c {
            DrawCmd::Sprite { tex, dst, .. } if *tex == style.capsule_selected.tex || *tex == style.capsule_unselected.tex => {
                let sx = dst.w / 585.0;
                let x = dst.x + (-14.0 + 306.0) * sx - 306.0;
                Some(if *tex == style.capsule_selected.tex { x } else { x + L::UNSELECTED_OFFSET_X })
            }
            _ => None,
        })
        .collect()
}

struct Screen {
    m: SelectModule,
    favs: Favorites,
    tracker: InputTracker,
}

impl Screen {
    fn open(weeks: &[&str]) -> Self {
        let mut vfs = Fake::default();
        let mut bank = AssetBank::new(&mut vfs);
        let ui = UiAssets::load(&mut bank, &mut vfs);
        let mut b = CatalogBuilder::new();
        b.style(&mut bank, &mut vfs, &StyleSpec { key: "bf", bg: "bg", capsule_atlas: CAPSULE, text_color: 0xFFFF_FFFF, start_delay: 0.0 });
        b.difficulty(&mut bank, &mut vfs, "normal");
        let bf = CharSpec { key: "bf", name: "BF", unlock: Unlock::Open, grid_slot: 4, plays: &[], show_unowned: false, dj_asset: "", gf_asset: "", skins: &[] };
        b.character(&mut bank, &mut vfs, &bf).expect("personagem");
        for (i, week) in weeks.iter().enumerate() {
            let entries = [EntrySpec { variation: "default", diff: "normal", stars: 3, bpm: 100.0, players: &["bf"], preview: None }];
            let key = format!("s{i}");
            b.song(&mut bank, &mut vfs, &SongSpec { key: &key, title: &key, week_label: week, icon_key: "dad", is_new: false, entries: &entries });
        }
        let cat = b.finish();
        let mut favs = Favorites::with_capacity(cat.songs.len());
        let mut m = SelectModule::new(bank, ui, cat, CharId(0), DiffId(0), CsConfig::default(), 7);
        m.start_at_freeplay(CharId(0), 0, &MemScores::default(), &mut favs, &mut NullAudio, &ManualClock(0.0));
        Self { m, favs, tracker: InputTracker::default() }
    }

    fn frame(&mut self, held: ActionSet) {
        let inp = self.tracker.feed(1.0 / 60.0, held, (false, 0.0, 0.0), 0.0);
        self.m.update(1.0 / 60.0, &inp, &MemScores::default(), &mut self.favs, &mut NullAudio, &ManualClock(0.0));
    }

    fn style(&self) -> StyleDef {
        self.m.cat.style(self.m.cat.chars[0].skin(0).style).cloned().expect("estilo")
    }

    fn wait(&mut self, frames: usize) {
        (0..frames).for_each(|_| self.frame(ActionSet::EMPTY));
    }
}

#[test]
fn capsules_stay_in_a_straight_column_even_while_scrolling() {
    let mut s = Screen::open(&["WEEK 1"; 12]);
    let mut layout = FreeplayLayout::new(Some((PANEL, [524.0, 760.0])));
    s.wait(240);
    let style = s.style();
    // O módulo, sozinho, faz a escada (o que este ajuste corrige).
    let raw = capsule_xs(s.m.build_draw_list(), &style);
    assert!(raw.len() >= 4 && raw.iter().any(|x| (x - raw[0]).abs() > 40.0), "{raw:?}");
    let mut down = ActionSet::EMPTY;
    down.set(Action::Down, true);
    for i in 0..180 {
        s.frame(if i % 30 < 2 { down } else { ActionSet::EMPTY });
        let xs = capsule_xs(layout.apply(s.m.build_draw_list(), &style), &style);
        assert!(xs.len() >= 4);
        assert!(xs.iter().all(|x| (x - COLUMN_X).abs() < 0.1), "quadro {i}: {xs:?}");
    }
}

#[test]
fn capsules_still_slide_in_from_the_right() {
    let mut s = Screen::open(&["WEEK 1"; 6]);
    let mut layout = FreeplayLayout::new(None);
    let style = s.style();
    let mut far = f32::MIN;
    for _ in 0..240 {
        s.frame(ActionSet::EMPTY);
        let xs = capsule_xs(layout.apply(s.m.build_draw_list(), &style), &style);
        far = xs.iter().copied().fold(far, f32::max);
        assert!(xs.iter().all(|x| *x > COLUMN_X - 0.1), "{xs:?}");
    }
    assert!(far > COLUMN_X + 300.0, "a entrada pela direita continua ({far})");
}

#[test]
fn week_name_never_reaches_the_difficulty_label() {
    let weeks = ["PICO", "MOMMY MUST MURDER", "HATING SIMULATOR FT. MOAWLING"];
    let mut s = Screen::open(&weeks);
    let mut layout = FreeplayLayout::new(None);
    s.wait(240);
    let style = s.style();
    let list = layout.apply(s.m.build_draw_list(), &style);
    let (left, right) = (COLUMN_X + L::WEEK_LABEL.0, COLUMN_X + L::DIFF_LABEL.0);
    for week in weeks {
        let (size, x, clip) = list
            .cmds()
            .iter()
            .find_map(|c| match *c {
                DrawCmd::Text { size, x, clip_w, start, len, .. } if list.text_of(start, len) == week => Some((size, x, clip_w)),
                _ => None,
            })
            .unwrap_or_else(|| panic!("{week} não foi desenhada"));
        assert!((x - left).abs() < 0.1, "{week}: acompanha a cápsula ({x})");
        let mut width = week.chars().count() as f32 * size * 0.6;
        if clip > 0.0 {
            width = width.min(clip);
        }
        assert!(x + width < right, "{week}: vai até {} e DIFFICULTY começa em {right}", x + width);
        assert!(size >= 10.0, "{week}: ilegível ({size})");
    }
}

#[test]
fn side_panel_covers_the_background_art_with_its_own_shape() {
    let mut s = Screen::open(&["WEEK 1"; 3]);
    s.wait(120);
    let style = s.style();
    let place = |list: &DrawList, id: TextureId| {
        list.cmds().iter().enumerate().find_map(|(i, c)| match c {
            DrawCmd::Sprite { tex, dst, color, .. } if *tex == id => Some((i, *dst, *color)),
            _ => None,
        })
    };
    let is_card = |c: &DrawCmd| matches!(c, DrawCmd::Rect { r, .. } if r.w == L::BACKING_W);

    let mut layout = FreeplayLayout::new(Some((PANEL, [524.0, 760.0])));
    let list = layout.apply(s.m.build_draw_list(), &style);
    let (bg_at, bg, _) = place(list, style.bg.tex).expect("fundo");
    let (panel_at, panel, color) = place(list, PANEL).expect("painel");
    assert!((bg.x - 524.0 * 0.74).abs() < 0.1, "a arte começa a 74% do painel: {bg:?}");
    assert!(panel_at > bg_at, "o painel fica por cima da arte");
    assert_eq!((panel.x, panel.y, panel.w, panel.h), (0.0, 0.0, 524.0, 760.0));
    assert_eq!(color, moonz_select::tuning::layout::colors::PINK_BACK);
    assert!(!list.cmds().iter().any(is_card), "o retângulo reto some");

    // Sem a imagem do painel, o fundo do módulo fica como era.
    let raw = place(s.m.build_draw_list(), style.bg.tex).expect("fundo").1;
    let mut layout = FreeplayLayout::new(None);
    let list = layout.apply(s.m.build_draw_list(), &style);
    assert_eq!(place(list, style.bg.tex).expect("fundo").1, raw);
    assert!(list.cmds().iter().any(is_card));
}

#[test]
fn dj_uses_the_idle_named_in_the_player_json() {
    let root = std::env::temp_dir().join(format!("moonlua-dj-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let players = root.join("data/players");
    std::fs::create_dir_all(&players).expect("pasta");
    let json = |anims: &str| format!(r#"{{"name": "N", "ownedChars": ["n"], "freeplayDJ": {{"assetPath": "{DJ}", "animations": [{anims}]}}}}"#);
    std::fs::write(players.join("a.json"), json(r#"{"name": "intro", "prefix": "x"}, {"name": "idle", "prefix": "nene freeplay idle"}"#)).expect("json");
    std::fs::write(players.join("b.json"), json("")).expect("json");
    let mut vfs = Fake::default();
    let mut bank = AssetBank::new(&mut vfs);
    let roots = Roots { mods: vec![root.clone()], ..Roots::from_base(Path::new("nao-existe")) };
    let (cat, _) = catalog::build(&mut bank, &mut vfs, &roots, Path::new("nao-existe"));
    let dj = |key: &str| cat.chars.iter().find(|c| &*c.key == key).map(|c| bank.is_placeholder(c.dj_idle));
    assert_eq!(dj("a"), Some(false), "o símbolo do JSON é achado");
    assert_eq!(dj("b"), Some(true), "sem o nome, continua pedindo `Idle`, que este atlas não tem");
    let _ = std::fs::remove_dir_all(root);
}
