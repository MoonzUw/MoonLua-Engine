#![allow(dead_code)]
//! Mocks e fábrica de catálogo compartilhados pelos testes de integração.

use std::collections::HashSet;

use moonz_select::assets::AssetBank;
use moonz_select::engine::*;
use moonz_select::ids::*;
use moonz_select::module::SelectModule;
use moonz_select::state::catalog::*;
use moonz_select::state::char_select::CsConfig;
use moonz_select::state::data::*;
use moonz_select::state::input::{Action, ActionSet, InputFrame, InputTracker};
use moonz_select::view::UiAssets;

/// VFS falso: contabiliza loads/releases e permite simular assets ausentes.
pub struct MockVfs {
    next: u32,
    pub live: HashSet<u32>,
    pub loads: u32,
    pub releases: u32,
    pub double_release: u32,
    /// `true` = o caminho existe.
    pub exists: Box<dyn Fn(&str) -> bool>,
    pub placeholder: TextureId,
}

impl MockVfs {
    pub fn new(exists: impl Fn(&str) -> bool + 'static) -> Self {
        Self { next: 1, live: HashSet::new(), loads: 0, releases: 0, double_release: 0, exists: Box::new(exists), placeholder: TextureId(0) }
    }
    pub fn all_present() -> Self { Self::new(|_| true) }
    pub fn all_missing() -> Self { Self::new(|_| false) }
    fn alloc(&mut self) -> TextureId {
        let id = self.next;
        self.next += 1;
        self.live.insert(id);
        self.loads += 1;
        TextureId(id)
    }
}

impl Vfs for MockVfs {
    fn load_texture(&mut self, logical: &str) -> Option<TextureId> {
        (self.exists)(logical).then(|| self.alloc())
    }
    fn load_frames(&mut self, atlas: &str, _prefix: &str) -> Option<Box<[SpriteFrame]>> {
        if !(self.exists)(atlas) {
            return None;
        }
        let tex = self.alloc();
        if atlas.contains("freeplayCapsule/capsule") {
            // Medidas reais de `freeplayCapsule.xml` do V-Slice (frame 612×132, trim -14,-1).
            return Some(Box::new([SpriteFrame { tex, src: Rect::new(0.0, 0.0, 585.0, 131.0), off: [-14.0, -1.0], full: [612.0, 132.0], rotated: false }]));
        }
        Some((0..4).map(|i| SpriteFrame { tex, src: Rect::new(i as f32 * 32.0, 0.0, 32.0, 32.0), off: [0.0; 2], full: [32.0, 32.0], rotated: false }).collect())
    }
    fn load_font(&mut self, logical: &str) -> Option<FontId> {
        (self.exists)(logical).then_some(FontId(1))
    }
    fn resolve_sound(&mut self, logical: &str) -> Option<SoundId> {
        if !(self.exists)(logical) {
            return None;
        }
        // id estável por caminho (hash simples) — suficiente para comparar nos testes
        Some(SoundId(logical.bytes().fold(7u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32)) & 0x7FFF_FFFF))
    }
    fn release_texture(&mut self, id: TextureId) {
        self.releases += 1;
        if !self.live.remove(&id.0) {
            self.double_release += 1;
        }
    }
    fn release_font(&mut self, _: FontId) {}
    fn placeholder_texture(&mut self) -> TextureId { self.placeholder }
    fn default_font(&mut self) -> FontId { FontId(0) }
    fn texture_size(&self, _: TextureId) -> (f32, f32) { (32.0, 32.0) }
}

/// Áudio que registra tudo e "toca" instantaneamente.
#[derive(Default)]
pub struct RecAudio {
    pub requests: Vec<PreviewRequest>,
    pub stops: Vec<f32>,
    pub playing: Option<PreviewPlaying>,
}
impl AudioPreview for RecAudio {
    fn request(&mut self, req: PreviewRequest) {
        self.playing = Some(PreviewPlaying { token: req.token, started_at: 0.0 });
        self.requests.push(req);
    }
    fn stop(&mut self, fade: f32) {
        self.stops.push(fade);
        self.playing = None;
    }
    fn playing(&self) -> Option<PreviewPlaying> { self.playing }
}

pub struct Songs {
    /// Mantém as strings vivas enquanto os specs as emprestam.
    pub titles: Vec<String>,
}

/// Catálogo: bf (slot 4), pico (slot 5, 2 skins), dad (slot 3, Locked), newbie (slot 0, NewlyUnlocked).
/// Músicas: `n` no total; pares → bf, ímpares → pico; a cada 3ª tem Easy/Normal/Hard, as outras só Hard.
pub fn build_catalog(bank: &mut AssetBank, vfs: &mut dyn Vfs, n_songs: usize) -> Catalog {
    let mut b = CatalogBuilder::new();
    b.style(bank, vfs, &StyleSpec { key: "bf", bg: "freeplay/freeplayBGweek1-bf", capsule_atlas: "freeplay/freeplayCapsule/capsule/freeplayCapsule", text_color: 0x00CCFFFF, start_delay: 1.0 });
    for d in ["easy", "normal", "hard"] {
        b.difficulty(bank, vfs, d);
    }
    let skins = [
        SkinSpec { name: "default", style: "", portrait_suffix: "" },
        SkinSpec { name: "erect", style: "", portrait_suffix: "Erect" },
    ];
    for (key, name, unlock, slot, sk) in [
        ("bf", "Boyfriend", Unlock::Open, 4u8, &[][..]),
        ("pico", "Pico", Unlock::Open, 5, &skins[..]),
        ("dad", "Dad", Unlock::Locked, 3, &[][..]),
        ("newbie", "Newbie", Unlock::NewlyUnlocked, 0, &[][..]),
    ] {
        b.character(bank, vfs, &CharSpec { key, name, unlock, grid_slot: slot, plays: &[], show_unowned: false, dj_asset: "", gf_asset: if key == "bf" { "charSelect/gfChill" } else { "" }, skins: sk }).unwrap();
    }
    let titles: Vec<String> = (0..n_songs).map(|i| format!("{}{:04}", (b'A' + (i % 26) as u8) as char, i)).collect();
    for (i, title) in titles.iter().enumerate() {
        let who: &[&str] = if i % 2 == 0 { &["bf"] } else { &["pico"] };
        let prev = |inst: &'static str| Some(PreviewSpecStr { sound: inst, start_ms: 1000, end_ms: 9000 });
        let full = i % 3 == 0;
        let entries_full = [
            EntrySpec { variation: "default", diff: "easy", stars: 2, bpm: 100.0, players: who, preview: prev("songs/x/Inst") },
            EntrySpec { variation: "default", diff: "normal", stars: 5, bpm: 100.0, players: who, preview: prev("songs/x/Inst") },
            EntrySpec { variation: "default", diff: "hard", stars: 9, bpm: 120.0, players: who, preview: prev("songs/x/Inst") },
        ];
        let entries_hard = [EntrySpec { variation: "default", diff: "hard", stars: 9, bpm: 150.0, players: who, preview: prev("songs/y/Inst") }];
        let entries: &[EntrySpec] = if full { &entries_full } else { &entries_hard };
        let key = format!("song{i}");
        b.song(bank, vfs, &SongSpec { key: &key, title, week_label: "WEEK 1", icon_key: "dad", is_new: i == 0, entries });
    }
    b.finish()
}

pub struct Harness {
    pub m: SelectModule,
    pub scores: MemScores,
    pub favs: Favorites,
    pub audio: RecAudio,
    pub clock: ManualClock,
    pub tracker: InputTracker,
    pub held: ActionSet,
    pub vfs: MockVfs,
    pub dt: f32,
}

impl Harness {
    pub fn new(mut vfs: MockVfs, n_songs: usize) -> Self {
        let mut bank = AssetBank::new(&mut vfs);
        let ui = UiAssets::load(&mut bank, &mut vfs);
        let cat = build_catalog(&mut bank, &mut vfs, n_songs);
        let favs = Favorites::with_capacity(cat.songs.len());
        let m = SelectModule::new(bank, ui, cat, CharId(0), DiffId(1), CsConfig::default(), 0xC0FFEE);
        Self { m, scores: MemScores::default(), favs, audio: RecAudio::default(), clock: ManualClock(0.0), tracker: InputTracker::default(), held: ActionSet::EMPTY, vfs, dt: 1.0 / 60.0 }
    }

    pub fn frame(&mut self) -> Option<moonz_select::state::FlowOutcome> {
        let inp: InputFrame = self.tracker.feed(self.dt, self.held, (false, 0.0, 0.0), 0.0);
        self.clock.0 += self.dt as f64;
        let out = self.m.update(self.dt, &inp, &self.scores, &mut self.favs, &mut self.audio, &self.clock);
        self.m.build_draw_list();
        out
    }

    pub fn wait(&mut self, secs: f32) -> Option<moonz_select::state::FlowOutcome> {
        let n = (secs / self.dt).ceil() as usize;
        let mut res = None;
        for _ in 0..n {
            if let Some(o) = self.frame() {
                res = Some(o);
            }
        }
        res
    }

    /// Aperta e solta uma ação (2 frames) + 1 frame de folga.
    pub fn tap(&mut self, a: Action) {
        self.held.set(a, true);
        self.frame();
        self.held.set(a, false);
        self.frame();
    }

    pub fn hold(&mut self, a: Action, secs: f32) {
        self.held.set(a, true);
        self.wait(secs);
        self.held.set(a, false);
        self.frame();
    }
}
