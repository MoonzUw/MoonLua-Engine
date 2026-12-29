mod common;

use common::*;
use moonz_select::ids::*;
use moonz_select::state::data::*;
use moonz_select::state::input::Action;
use moonz_select::state::machine::Screen;
use moonz_select::state::{CsPhase, Event, FlowOutcome, FpPhase, Sfx};

fn has_sfx(h: &Harness, s: Sfx) -> bool { h.m.events().iter().any(|e| e == Event::Sfx(s)) }

fn to_browse(h: &mut Harness) { h.wait(1.0); }

#[test]
fn char_select_cursor_wraps_like_vslice() {
    let mut h = Harness::new(MockVfs::all_present(), 12);
    to_browse(&mut h);
    assert_eq!((h.m.flow.cs.cx, h.m.flow.cs.cy), (0, 0), "começa no bf (centro)");
    h.tap(Action::Left); // dad (slot 3)
    h.tap(Action::Left); // wrap -> slot 5 (pico)
    assert_eq!(h.m.flow.cs.slot_index(), 5);
    h.tap(Action::Up);
    h.tap(Action::Up);
    h.tap(Action::Up); // 3 passos em Y = volta ao mesmo lugar
    assert_eq!(h.m.flow.cs.slot_index(), 5);
}

#[test]
fn locked_slot_denies_and_never_leaves_browse() {
    let mut h = Harness::new(MockVfs::all_present(), 12);
    to_browse(&mut h);
    h.tap(Action::Left); // dad: Locked
    h.m.clear_events();
    h.tap(Action::Accept);
    assert!(has_sfx(&h, Sfx::Locked));
    assert_eq!(h.m.flow.cs.phase, CsPhase::Browse);
    assert!(h.m.flow.cs.focused_char().is_none());
}

#[test]
fn confirm_waits_1_5s_then_exit_then_freeplay_and_back_cancels() {
    let mut h = Harness::new(MockVfs::all_present(), 12);
    to_browse(&mut h);

    // Cancelar durante a espera.
    h.tap(Action::Accept);
    assert!(h.m.flow.cs.is_confirmed());
    h.wait(0.5);
    h.tap(Action::Back);
    assert_eq!(h.m.flow.cs.phase, CsPhase::Browse, "Back cancela a confirmação");

    // Confirmar de verdade.
    h.tap(Action::Accept);
    h.wait(1.4);
    assert_eq!(h.m.flow.screen, Screen::CharSelect, "ainda em 1.5 s");
    h.wait(0.3);
    assert!(matches!(h.m.flow.cs.phase, CsPhase::Exiting { .. }));
    h.wait(1.0);
    assert_eq!(h.m.flow.screen, Screen::Freeplay);
    assert_eq!(h.m.flow.fp.character, CharId(0));
}

#[test]
fn freeplay_lists_only_playable_songs_with_random_first() {
    let mut h = Harness::new(MockVfs::all_present(), 12);
    to_browse(&mut h);
    h.tap(Action::Accept);
    h.wait(3.0);
    let fp = &h.m.flow.fp;
    assert!(fp.list[0].is_random());
    // 12 músicas: 6 do bf (i par), das quais só 0 e 6 têm Normal; + Random.
    assert_eq!(fp.list.len(), 1 + 2);
    for c in &fp.list[1..] {
        assert_eq!(c.song.0 % 2, 0, "bf só joga músicas pares");
    }
    assert_eq!(fp.cur, 1, "seleciona a 1ª música real, não o Random");
}

#[test]
fn freeplay_selection_wraps_and_difficulty_cycles_over_available_only() {
    let mut h = Harness::new(MockVfs::all_present(), 12);
    let (cat_ptr, fav) = (&h.m.cat as *const _, ());
    let _ = (cat_ptr, fav);
    h.m.start_at_freeplay(CharId(0), 0, &h.scores, &mut h.favs, &mut h.audio, &h.clock);
    h.wait(1.5);
    assert_eq!(h.m.flow.fp.phase, FpPhase::Browse);

    // Seleção atual: song0 (i%3==0 => easy/normal/hard). pref = normal.
    assert_eq!(h.m.flow.fp.pref_diff, DiffId(1));
    h.tap(Action::Right);
    assert_eq!(h.m.flow.fp.pref_diff, DiffId(2));
    h.tap(Action::Right);
    assert_eq!(h.m.flow.fp.pref_diff, DiffId(0), "wrap entre as disponíveis");

    // Subir do primeiro item real vai ao Random (0) e de novo ao último.
    h.tap(Action::Up);
    assert_eq!(h.m.flow.fp.cur, 0);
    h.tap(Action::Up);
    assert_eq!(h.m.flow.fp.cur, h.m.flow.fp.list.len() - 1);
    h.tap(Action::Down);
    assert_eq!(h.m.flow.fp.cur, 0);
}

#[test]
fn list_follows_the_difficulty_and_jumps_to_the_closest_song() {
    let mut h = Harness::new(MockVfs::all_present(), 12);
    h.m.start_at_freeplay(CharId(0), 0, &h.scores, &mut h.favs, &mut h.audio, &h.clock);
    h.wait(1.5);
    // song2 (i=2) só tem Hard: fora da lista em Normal, dentro em Hard.
    let has = |h: &Harness, id: u32| h.m.flow.fp.list.iter().any(|c| c.song == SongId(id));
    assert!(!has(&h, 2) && has(&h, 0));
    h.tap(Action::Right);
    assert_eq!(h.m.flow.fp.pref_diff, DiffId(2));
    assert!(has(&h, 2));
    assert!(h.m.flow.fp.no_jump, "as cápsulas não saltam de novo");
    // Parado nela e trocando para Easy, a seleção vai para a mais próxima que tenha Easy.
    h.tap(Action::Down);
    assert_eq!(h.m.flow.fp.current().map(|c| c.song), Some(SongId(2)));
    h.tap(Action::Right);
    assert_eq!(h.m.flow.fp.pref_diff, DiffId(0));
    assert_eq!(h.m.flow.fp.current().map(|c| c.song), Some(SongId(0)));
}

#[test]
fn filters_and_favorites() {
    let mut h = Harness::new(MockVfs::all_present(), 12);
    h.m.start_at_freeplay(CharId(0), 0, &h.scores, &mut h.favs, &mut h.audio, &h.clock);
    h.wait(1.5);
    let all = h.m.flow.fp.list.len();
    h.tap(Action::Favorite); // favorita a música atual
    h.tap(Action::FilterPrev); // ALL -> FAV
    assert_eq!(h.m.flow.fp.filter, FILTER_FAV);
    assert_eq!(h.m.flow.fp.list.len(), 2, "Random + 1 favorita");
    h.tap(Action::Favorite); // desfavorita -> sai do filtro
    assert_eq!(h.m.flow.fp.list.len(), 1);
    h.tap(Action::FilterNext);
    assert_eq!(h.m.flow.fp.list.len(), all);
}

#[test]
fn the_last_song_and_filter_come_back() {
    let mut h = Harness::new(MockVfs::all_present(), 12);
    let open = |h: &mut Harness, song, filter| {
        h.m.flow.fp.remember(SongId(song), filter);
        h.m.start_at_freeplay(CharId(0), 0, &h.scores, &mut h.favs, &mut h.audio, &h.clock);
        (h.m.flow.fp.current().map(|c| c.song), h.m.flow.fp.filter)
    };
    assert_eq!(open(&mut h, 6, None), (Some(SongId(6)), FILTER_ALL));
    h.favs.set(SongId(6), true);
    assert_eq!(open(&mut h, 6, Some(FILTER_FAV)), (Some(SongId(6)), FILTER_FAV));
    // Filtro vazio ou que não existe: a lista inteira, na mesma música.
    h.favs.set(SongId(6), false);
    assert_eq!(open(&mut h, 6, Some(FILTER_FAV)), (Some(SongId(6)), FILTER_ALL));
    assert_eq!(open(&mut h, 6, Some(200)), (Some(SongId(6)), FILTER_ALL));
}

/// TAB, no jogo, também é uma tecla dos scripts dos mods: no Select ela só troca de tela e não mexe na lista.
#[test]
fn tab_in_the_list_only_changes_the_screen() {
    let mut h = Harness::new(MockVfs::all_present(), 12);
    h.m.start_at_freeplay(CharId(0), 0, &h.scores, &mut h.favs, &mut h.audio, &h.clock);
    h.wait(1.5);
    h.tap(Action::Down);
    let before = (h.m.flow.fp.cur, h.m.flow.fp.pref_diff, h.m.flow.fp.filter, h.m.flow.fp.list.len());
    h.tap(Action::CharSelect);
    assert_ne!(h.m.flow.fp.phase, FpPhase::Browse, "a tela muda");
    assert_eq!((h.m.flow.fp.cur, h.m.flow.fp.pref_diff, h.m.flow.fp.filter, h.m.flow.fp.list.len()), before);
}

#[test]
fn local_scores_and_rank_are_shown_per_difficulty() {
    let mut h = Harness::new(MockVfs::all_present(), 12);
    h.scores.set(
        ScoreKey { song: SongId(0), variation: VariationId(0), diff: DiffId(1) },
        ScoreRecord { score: 123_456, completion: 0.97, rank: Some(Rank::Excellent) },
    );
    h.m.start_at_freeplay(CharId(0), 0, &h.scores, &mut h.favs, &mut h.audio, &h.clock);
    h.wait(1.5);
    let c = *h.m.flow.fp.current().unwrap();
    assert_eq!((c.score, c.rank), (123_456, Some(Rank::Excellent)));
    h.tap(Action::Right); // hard: sem registro
    let c = *h.m.flow.fp.current().unwrap();
    assert_eq!((c.score, c.rank), (0, None));
}

#[test]
fn random_capsule_picks_a_visible_song() {
    let mut h = Harness::new(MockVfs::all_present(), 12);
    h.m.start_at_freeplay(CharId(0), 0, &h.scores, &mut h.favs, &mut h.audio, &h.clock);
    h.wait(1.5);
    h.tap(Action::Up); // Random
    h.held.set(Action::Accept, true);
    h.frame();
    h.held.set(Action::Accept, false);
    let out = h.wait(3.0);
    match out {
        Some(FlowOutcome::Play { song, ch, .. }) => {
            assert_eq!(ch, CharId(0));
            assert_eq!(song.0 % 2, 0);
        }
        other => panic!("esperava Play, veio {other:?}"),
    }
}

#[test]
fn tab_returns_to_char_select_and_back_exits() {
    let mut h = Harness::new(MockVfs::all_present(), 12);
    h.m.start_at_freeplay(CharId(0), 0, &h.scores, &mut h.favs, &mut h.audio, &h.clock);
    h.wait(1.5);
    h.tap(Action::CharSelect);
    h.wait(1.2);
    assert_eq!(h.m.flow.screen, Screen::CharSelect);
    assert!(h.m.flow.fp.list.is_empty(), "lista descarregada ao sair do Freeplay");
    h.wait(1.0);
    h.tap(Action::Back);
    assert_eq!(h.wait(1.2), Some(FlowOutcome::Exit));
}

#[test]
fn hold_to_scroll_uses_vslice_timings() {
    let mut h = Harness::new(MockVfs::all_present(), 60);
    h.m.start_at_freeplay(CharId(0), 0, &h.scores, &mut h.favs, &mut h.audio, &h.clock);
    h.wait(1.5);
    let start = h.m.flow.fp.cur;
    h.held.set(Action::Down, true);
    h.wait(0.85); // < 0.9 s: só o 1º passo
    assert_eq!(h.m.flow.fp.cur, start + 1);
    h.wait(0.5); // passou de 0.9 s: ~1 passo / 0.07 s
    let moved = h.m.flow.fp.cur - start;
    assert!(moved >= 5, "auto-repeat deveria ter andado vários passos, andou {moved}");
}
