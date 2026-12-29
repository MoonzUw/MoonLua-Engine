mod common;

use common::*;
use moonz_select::assets::AssetBank;
use moonz_select::engine::Vfs;
use moonz_select::ids::*;
use moonz_select::state::input::{Action, InputTracker};
use moonz_select::state::machine::Screen;
use moonz_select::view::{DrawCmd, DrawList};

fn is_visible(c: &DrawCmd, w: f32, h: f32) -> bool {
    let (x, y, cw, ch) = match c {
        DrawCmd::Rect { r, .. } => (r.x, r.y, r.w, r.h),
        DrawCmd::Sprite { dst, .. } => (dst.x, dst.y, dst.w, dst.h),
        DrawCmd::Quad { p, .. } => (p[0][0], p[0][1], p[1][0] - p[0][0], p[2][1] - p[0][1]),
        DrawCmd::Text { x, y, .. } => (*x, *y, 1.0, 1.0),
        DrawCmd::Clip(_) => return true,
    };
    x < w + 80.0 && y < h + 80.0 && x + cw > -80.0 && y + ch > -80.0
}

#[test]
fn long_list_is_culled_to_a_handful_of_commands() {
    let mut h = Harness::new(MockVfs::all_present(), 12000);
    h.m.start_at_freeplay(CharId(0), 0, &h.scores, &mut h.favs, &mut h.audio, &h.clock);
    h.wait(1.5);
    // Rola ~200 itens.
    h.held.set(Action::Down, true);
    h.wait(3.0);
    h.held.set(Action::Down, false);
    h.wait(1.0);
    assert!(h.m.flow.fp.list.len() > 1000);
    let list = h.m.build_draw_list();
    assert!(list.len() < 250, "{} comandos para ~2000 cápsulas", list.len());
    assert!(list.cmds().iter().all(|c| is_visible(c, 1280.0, 720.0)), "nada fora da viewport foi emitido");
}

#[test]
fn capsule_positions_follow_the_song_column() {
    let mut h = Harness::new(MockVfs::all_present(), 60);
    h.m.start_at_freeplay(CharId(0), 0, &h.scores, &mut h.favs, &mut h.audio, &h.clock);
    h.wait(3.0); // jump-in terminou e o lerp assentou
    let list = h.m.build_draw_list();
    // Cápsulas = sprites 585×131 (trim do atlas) × 0.8 = 468×104.8.
    let caps: Vec<_> = list
        .cmds()
        .iter()
        .filter_map(|c| match c {
            DrawCmd::Sprite { dst, .. } if (dst.w - 468.0).abs() < 0.5 && (dst.h - 104.8).abs() < 0.5 => Some(*dst),
            _ => None,
        })
        .collect();
    assert!(caps.len() >= 4, "linhas visíveis: {}", caps.len());

    // Origem do grupo (x,y) -> posição do quad: x + 306 + (14-306)*0.8 ; y + 66 + (1-66)*0.8
    let quad = |gx: f32, gy: f32| (gx + 306.0 + (14.0 - 306.0) * 0.8, gy + 66.0 + (1.0 - 66.0) * 0.8);
    let pitch = 132.0 * 0.8 + 10.0;
    // Selecionada = ci 1; a de cima = ci 0 (y=120); +5 px de offset nas não-selecionadas.
    let sel = quad(340.0 + 14.0 * 1f32.sin(), pitch + 120.0);
    let above = quad(340.0 + 5.0, 120.0);
    let below = quad(340.0 + 14.0 * 2f32.sin() + 5.0, 2.0 * pitch + 120.0);
    for (name, (ex, ey)) in [("selecionada", sel), ("acima", above), ("abaixo", below)] {
        assert!(
            caps.iter().any(|d| (d.x - ex).abs() < 1.5 && (d.y - ey).abs() < 1.5),
            "{name}: esperado ({ex:.1},{ey:.1}), veio {:?}",
            caps.iter().map(|d| (d.x.round(), d.y.round())).collect::<Vec<_>>()
        );
    }
}

#[test]
fn missing_assets_fall_back_without_panicking_in_both_screens() {
    let mut h = Harness::new(MockVfs::all_missing(), 12);
    h.wait(1.0);
    let n = h.m.build_draw_list().len();
    assert!(n > 5, "mesmo sem assets desenha fallback (texto/formas): {n}");
    assert!(h.m.bank.fallbacks_used() > 10);
    h.tap(Action::Accept);
    h.wait(3.0);
    assert_eq!(h.m.flow.screen, Screen::Freeplay);
    let list = h.m.build_draw_list();
    let texts = list.cmds().iter().filter(|c| matches!(c, DrawCmd::Text { .. })).count();
    assert!(texts >= 10, "títulos/labels em texto quando faltam sprites: {texts}");
    // Preview inexistente (sound não resolvido) => nenhum pedido ao áudio, sem crash.
    h.wait(1.0);
    assert!(h.audio.requests.is_empty());
}

#[test]
fn partially_missing_mod_assets_use_default_then_placeholder() {
    // Só o personagem "bf" tem ícone/retrato; "pico" cai no padrão (bf) por fallback encadeado.
    let vfs = MockVfs::new(|p| !p.contains("pico") && !p.contains("dad"));
    let mut h = Harness::new(vfs, 4);
    h.wait(1.0);
    h.m.build_draw_list();
    assert!(h.m.bank.fallbacks_used() < 40);
}

#[test]
fn unload_returns_every_texture_and_stops_audio() {
    let mut h = Harness::new(MockVfs::all_present(), 12);
    h.m.start_at_freeplay(CharId(0), 0, &h.scores, &mut h.favs, &mut h.audio, &h.clock);
    h.wait(1.5);
    assert!(h.vfs.loads > 10 && !h.vfs.live.is_empty());
    h.m.unload(&mut h.vfs, &h.scores, &mut h.favs, &mut h.audio, &h.clock);
    assert!(h.vfs.live.is_empty(), "vazaram {} texturas", h.vfs.live.len());
    assert_eq!(h.vfs.double_release, 0);
    assert_eq!(h.vfs.loads, h.vfs.releases);
    assert!(h.m.flow.fp.list.is_empty());
    assert!(h.audio.playing.is_none());
}

#[test]
fn invalid_anim_handles_are_harmless() {
    let mut vfs = MockVfs::all_missing();
    let bank = AssetBank::new(&mut vfs);
    assert!(bank.frames(AnimId::NONE).is_empty());
    assert!(bank.frame_at(AnimId(9999), 1.0, 24.0, true).is_none());
    let _ = vfs.default_font();
}

#[test]
fn touch_drag_scrolls_and_tap_selects() {
    let mut h = Harness::new(MockVfs::all_present(), 60);
    h.m.start_at_freeplay(CharId(0), 0, &h.scores, &mut h.favs, &mut h.audio, &h.clock);
    h.wait(3.0);
    let start = h.m.flow.fp.cur;

    // Arrasta o dedo 3 linhas para cima dentro da lista (x≈700): a lista avança ~3.
    let mut tr = InputTracker::default();
    let mut y = 500.0;
    let dt = 1.0 / 60.0;
    let mut frames = Vec::new();
    frames.push(tr.feed(dt, h.held, (true, 700.0, y), 0.0));
    for _ in 0..30 {
        y -= 346.8 / 30.0; // 3 × ROW_PITCH (115.6)
        frames.push(tr.feed(dt, h.held, (true, 700.0, y), 0.0));
    }
    // solta devagar (velocidade baixa) para não gerar inércia grande
    for _ in 0..10 {
        frames.push(tr.feed(dt, h.held, (true, 700.0, y), 0.0));
    }
    frames.push(tr.feed(dt, h.held, (false, 700.0, y), 0.0));
    for f in frames {
        h.m.update(dt, &f, &h.scores, &mut h.favs, &mut h.audio, &h.clock);
    }
    h.wait(1.5);
    let moved = h.m.flow.fp.cur as i32 - start as i32;
    assert!((2..=4).contains(&moved), "arrasto de 3 linhas moveu {moved}");
    assert!(h.m.flow.fp.scroll.fract().abs() < 1e-3, "assenta no item inteiro");
}

#[test]
fn draw_list_capacity_is_stable_after_warmup() {
    let mut h = Harness::new(MockVfs::all_present(), 200);
    h.m.start_at_freeplay(CharId(0), 0, &h.scores, &mut h.favs, &mut h.audio, &h.clock);
    h.wait(2.0);
    let c0 = {
        let l: &DrawList = h.m.build_draw_list();
        l.capacities()
    };
    for i in 0..600 {
        h.held.set(Action::Down, i % 90 < 45);
        h.frame();
    }
    let c1 = h.m.build_draw_list().capacities();
    assert_eq!(c0, c1, "buffers do render loop cresceram depois do aquecimento");
}

#[test]
fn rotated_sparrow_frame_draws_display_sized_quad() {
    use moonz_select::engine::{Rect, SpriteFrame};
    use moonz_select::tuning::layout::ScreenMetrics;
    use moonz_select::view::painter::Blend;
    let mut list = DrawList::default();
    list.begin(ScreenMetrics::HD);
    // Recorte 30×40 guardado girado: na tela vira 40×30, dentro de um quadro lógico 44×34.
    let f = SpriteFrame { tex: TextureId(7), src: Rect::new(10.0, 20.0, 30.0, 40.0), off: [-1.0, -2.0], full: [44.0, 34.0], rotated: true };
    list.frame(&f, 100.0, 200.0, 1.0, 1.0, 0.0, 0xFFFFFFFF, Blend::Alpha);
    match list.cmds()[0] {
        DrawCmd::Sprite { src, dst, rotated, .. } => {
            assert!(rotated);
            assert_eq!(src, Rect::new(10.0, 20.0, 30.0, 40.0));
            assert_eq!(dst, Rect::new(101.0, 202.0, 40.0, 30.0));
        }
        ref c => panic!("esperava Sprite, veio {c:?}"),
    }
}

#[test]
fn official_paths_match_vslice_names() {
    use moonz_select::state::catalog::paths;
    assert_eq!(paths::nametag("bf"), "charSelect/boyfriendNametag");
    assert_eq!(paths::nametag("pico"), "charSelect/picoNametag");
    assert_eq!(paths::cs_icon("pico"), "freeplay/icons/picopixel");
    assert_eq!(paths::portrait("bf"), "charSelect/bfChill");
    assert_eq!(paths::diff_label("erect"), "freeplay/freeplayerect");
}

fn cs_sprites(h: &mut Harness) -> Vec<(TextureId, moonz_select::engine::Rect, u32)> {
    h.m.build_draw_list()
        .cmds()
        .iter()
        .filter_map(|c| match c {
            DrawCmd::Sprite { tex, dst, color, .. } => Some((*tex, *dst, *color)),
            _ => None,
        })
        .collect()
}

#[test]
fn gf_is_drawn_only_when_the_package_has_its_atlas() {
    // Com `charSelect/gfChill`: a GF do bf entra e vira exatamente 1 sprite a mais.
    let mut with = Harness::new(MockVfs::all_present(), 4);
    assert!(with.m.cat.chars[0].gf.is_some());
    with.wait(2.0);
    let n_with = with.m.build_draw_list().len();

    // Sem o atlas: nada de placeholder, a camada simplesmente não existe.
    let mut without = Harness::new(MockVfs::new(|p| !p.contains("gfChill")), 4);
    assert!(without.m.cat.chars.iter().all(|c| c.gf.is_none()));
    without.wait(2.0);
    let n_without = without.m.build_draw_list().len();
    assert_eq!(n_with, n_without + 1, "GF = 1 comando; ausente = 0");
    // Personagens sem `gf_asset` (pico/dad/newbie no catálogo de teste) não ganham GF deduzida.
    assert!(with.m.cat.chars[1..].iter().all(|c| c.gf.is_none()));
}

#[test]
fn entrance_lights_up_in_layers_with_clean_fallback() {
    // Só a luz existe: os únicos sprites com textura real são as duas luzes.
    // (As cortinas do mock têm 32 px e ficam fora do recorte em y = -99; o deslize delas
    // segue o mesmo `dy` já coberto pelos tweens de entrada.)
    let mut h = Harness::new(MockVfs::new(|p| p == "charSelect/charLight"), 4);
    h.frame();
    let real = |v: &[(TextureId, moonz_select::engine::Rect, u32)]| v.iter().filter(|(t, ..)| t.0 != 0).count();
    assert_eq!(real(&cs_sprites(&mut h)), 0, "no 1º frame as luzes ainda estão apagadas");

    h.wait(0.36); // GF acende antes do player
    assert_eq!(real(&cs_sprites(&mut h)), 1, "luz da GF primeiro");

    h.wait(2.0);
    let late = cs_sprites(&mut h);
    let lights: Vec<_> = late.iter().filter(|(t, ..)| t.0 != 0).collect();
    assert_eq!(lights.len(), 2, "duas luzes acesas: {lights:?}");
    assert!(lights.iter().all(|(_, _, c)| c & 0xFF == 0xFF), "luzes em opacidade total no fim");
    // Backing/blur/título sem atlas: nenhum quad placeholder no lugar deles (só retângulo/texto).
    let ph_near_title = late.iter().filter(|(t, d, _)| t.0 == 0 && d.y < 100.0 && d.x > 400.0 && d.x < 900.0).count();
    assert_eq!(ph_near_title, 0, "título usa fallback em texto/retângulo, não placeholder");
}

#[test]
fn try_anim_never_registers_a_placeholder() {
    let mut vfs = MockVfs::all_missing();
    let mut bank = AssetBank::new(&mut vfs);
    assert!(bank.try_anim(&mut vfs, &[("charSelect/gfChill", "idle")]).is_none());
    let ph = bank.anim(&mut vfs, &[("charSelect/gfChill", "idle")], [10.0, 10.0]);
    assert!(bank.is_placeholder(ph));
    assert_eq!(bank.duration(AnimId(999), 24.0), 0.0);
}

#[test]
fn gf_and_nene_fit_the_corner_without_covering_grid_or_portrait() {
    use moonz_select::tuning::layout::{ScreenMetrics, char_select as L};
    use moonz_select::view::CharSelectView;
    let m = ScreenMetrics::HD;
    // Borda esquerda do cursor no slot 0 (centro do ícone − meio cursor).
    let (icon_cx, _) = CharSelectView::icon_center(0, &m);
    let grid_left = icon_cx - L::CURSOR_W * 0.5;
    // Borda esquerda do retrato mais largo medido no pacote (bfChill idle 318 px a s = 1).
    let portrait_left = L::PORTRAIT_CENTER.0 - 318.0 * 0.5;
    // Células assadas reais (idle, confirm, deselect) de gfChill e neneChill.
    for (idle, others) in [([447.0, 359.0], [[447.0, 373.0], [442.0, 359.0]]), ([558.0, 439.0], [[558.0, 439.0], [558.0, 435.0]])] {
        let (s0, r0) = CharSelectView::gf_rect(idle, idle, 0.0);
        for f in std::iter::once(idle).chain(others) {
            let (s, r) = CharSelectView::gf_rect(idle, f, 0.0);
            assert_eq!(s, s0, "escala fixa por atlas (sem pulo entre rótulos)");
            assert!(r.x >= 0.0 && r.y >= 0.0 && r.y + r.h <= 720.0, "GF cortada: {r:?}");
            assert!(r.x + r.w < grid_left, "GF tapa a grade: {r:?} vs {grid_left}");
            assert!(r.x + r.w < portrait_left, "GF tapa o retrato: {r:?}");
        }
        assert!(r0.w >= 380.0, "GF não ficou minúscula: {r0:?}");
    }
}

#[test]
fn locked_slot_shows_locked_chill_portrait_when_package_has_it() {
    // Só o atlas `lockedChill` existe: é o único sprite com textura real.
    let mut h = Harness::new(MockVfs::new(|p| p == "charSelect/lockedChill"), 4);
    h.wait(1.5);
    let real = |h: &mut Harness| cs_sprites(h).iter().filter(|(t, ..)| t.0 != 0).count();
    assert_eq!(real(&mut h), 0, "no slot do bf não aparece o retrato trancado");
    assert!(h.m.ui.cs_locked_portrait.is_some());
    h.tap(Action::Left); // slot 3 = dad (Locked)
    h.wait(1.0);
    assert_eq!(real(&mut h), 1, "slot trancado mostra o lockedChill");

    // Sem o atlas: cai no cadeado da grade ampliado, sem panic.
    let mut h = Harness::new(MockVfs::all_missing(), 4);
    assert!(h.m.ui.cs_locked_portrait.is_none());
    h.tap(Action::Left);
    h.wait(1.0);
    assert!(h.m.build_draw_list().len() > 5);
}

/// Com muitas músicas, o que é da lista sai dentro do recorte dela, e nada depois herda o recorte.
#[test]
fn the_song_list_is_drawn_inside_its_clip() {
    let mut h = Harness::new(MockVfs::all_present(), 3000);
    h.m.start_at_freeplay(CharId(0), 0, &h.scores, &mut h.favs, &mut h.audio, &h.clock);
    h.wait(3.0);
    h.held.set(Action::Down, true);
    h.wait(1.0);
    let list = h.m.build_draw_list();
    let mut clip = None;
    let (mut capsules, mut last) = (0, None);
    for c in list.cmds() {
        match c {
            DrawCmd::Clip(r) => clip = *r,
            DrawCmd::Sprite { dst, .. } if (dst.w - 468.0).abs() < 0.5 && (dst.h - 104.8).abs() < 0.5 => {
                let r = clip.expect("cápsula fora do recorte da lista");
                assert!(r.x > 370.0 && r.y > 100.0, "{r:?}");
                capsules += 1;
            }
            _ => {}
        }
        last = Some(clip);
    }
    assert!((3..12).contains(&capsules), "{capsules}");
    assert_eq!(last, Some(None), "o recorte não vaza para o resto da tela");
}
