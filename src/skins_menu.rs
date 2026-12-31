//! Menu Skins, aberto direto do menu principal, no espírito do `SkinsState` do Psych Online: um lugar de cada vez (Boyfriend, Girlfriend,
//! oponente, setas), a skin de agora dançando no meio da tela, e Enter para vestir.
//!
//! O laço do `main.rs` não tem uma tela para ele, e quem recebe as opções para mudar é a tela Options: ela o hospeda
//! ([`ask`] antes de ir para lá) e grava as escolhas na saída, como as dela. Para o jogador é uma tela à parte: Esc volta ao menu principal.
//!
//! Só a skin em exibição ocupa a placa. A troca espera o jogador parar de navegar ([`SETTLE`]) e as folhas decodificarem em outra
//! thread; a anterior sai antes de a nova entrar, e tudo sai com a tela.

use std::cell::Cell;
use std::sync::Arc;

use macroquad::prelude::*;

use crate::audio::MenuSfx;
use crate::character::Character;
use crate::chart::Direction;
use crate::gfx::{Blend, RenderCmd, RenderList, SpriteParams, Tex, TextMetrics, TextureStore};
use crate::menu::{c32, menu_backdrop, text_outlined, wrap_index, MenuContext, MenuInput};
use crate::mods_menu::fit;
use crate::noteskin::{anim_frame, NoteSkin2D};
use crate::render::{VIRTUAL_H, VIRTUAL_W};
use crate::settings::{tr, Settings};
use crate::skins::{self, Sample, Skin, Slot};

/// Segundos parado numa skin até ela carregar.
const SETTLE: f32 = 0.25;
/// Linhas: os quatro lugares e o Forçar.
const ROWS: usize = Slot::ALL.len() + 1;
const FORCE: usize = ROWS - 1;
const ROW_Y: f32 = 138.0;
const ROW_H: f32 = 88.0;
const COLUMN: f32 = 420.0;
const BAR: f32 = 104.0;
/// Meio do palco da prévia, chão e o espaço dela.
const STAGE_X: f32 = (COLUMN + VIRTUAL_W) / 2.0;
const FLOOR: f32 = VIRTUAL_H - BAR - 22.0;
const ROOM: [f32; 2] = [600.0, FLOOR - BAR - 30.0];
const ARROWS: [f32; 2] = [COLUMN + 48.0, VIRTUAL_W - 48.0];
const LANE_GAP: f32 = 124.0;
/// Segundos que uma nota da prévia leva até a receptora, e entre uma e a seguinte.
const NOTE_FALL: f32 = 1.4;
const NOTE_EVERY: f32 = 0.45;

thread_local! {
    static ASKED: Cell<bool> = const { Cell::new(false) };
}

/// A próxima vez que a tela Options abrir, ela mostra este menu.
pub fn ask() {
    ASKED.set(true);
}

/// Alguém pediu o menu? O pedido vale uma vez.
pub fn take_ask() -> bool {
    ASKED.take()
}

/// Canto e tamanho.
type Stand = ([f32; 2], [f32; 2]);

/// O que está no palco.
enum Preview {
    /// Espera o jogador parar, e depois as folhas.
    Waiting(f32),
    /// E o retângulo da pose parada, com o personagem na origem.
    Ready(Sample, Stand),
    Failed,
}

pub struct SkinsMenu {
    list: Arc<[Skin]>,
    row: usize,
    /// A skin que se olha em cada lugar (vazia = Default), vestida ou não.
    seen: [String; Slot::ALL.len()],
    preview: Preview,
    /// Textura que sai no próximo [`sync`](Self::sync).
    old: Vec<Sample>,
    /// Folhas pedidas às outras threads.
    wanted: Option<Vec<std::path::PathBuf>>,
    beat: i64,
    pose: usize,
    time: f32,
    /// Cor do fundo, indo para a da vida do personagem.
    tint: [f32; 3],
    nudge: [f32; 2],
    closed: bool,
}

impl SkinsMenu {
    pub fn open(settings: &Settings) -> Self {
        skins::refresh();
        Self {
            list: skins::catalog(),
            row: 0,
            seen: Slot::ALL.map(|s| settings.skins.get(s).to_owned()),
            preview: Preview::Waiting(0.0),
            old: Vec::new(),
            wanted: None,
            beat: 0,
            pose: 0,
            time: 0.0,
            tint: GRAY_TINT,
            nudge: [0.0; 2],
            closed: false,
        }
    }

    /// O lugar escolhido; `None` = a linha do Forçar.
    pub fn slot(&self) -> Option<Slot> {
        Slot::ALL.get(self.row).copied()
    }

    fn skin_of(&self, slot: Slot) -> Option<&Skin> {
        self.list.iter().find(|s| s.slot == slot && s.key == self.seen[slot as usize])
    }

    /// O lugar em exibição: no Forçar continua o último.
    fn shown(&self) -> Slot {
        self.slot().unwrap_or(Slot::Bf)
    }

    /// Outra skin (ou outro lugar) vai para o palco.
    fn change(&mut self) {
        if let Preview::Ready(s, _) = std::mem::replace(&mut self.preview, Preview::Waiting(SETTLE)) {
            self.old.push(s);
        }
        self.wanted = None;
        self.pose = 0;
    }

    fn browse(&mut self, slot: Slot, delta: i32) -> bool {
        let keys: Vec<&str> = std::iter::once("").chain(self.list.iter().filter(|s| s.slot == slot).map(|s| s.key.as_str())).collect();
        let now = keys.iter().position(|k| *k == self.seen[slot as usize]).unwrap_or(0);
        let next = keys[wrap_index(now, delta, keys.len())].to_owned();
        self.nudge[usize::from(delta > 0)] = 1.0;
        if next == self.seen[slot as usize] {
            return false;
        }
        self.seen[slot as usize] = next;
        self.change();
        true
    }

    fn go(&mut self, row: usize) {
        let before = self.shown();
        self.row = row;
        if self.shown() != before {
            self.change();
        }
    }

    /// `false` = o jogador saiu. `changed` fica ligado se uma escolha mudou.
    pub fn update(&mut self, input: &MenuInput, dt: f32, ctx: &mut MenuContext, settings: &mut Settings, changed: &mut bool) -> bool {
        self.time += dt;
        self.nudge = self.nudge.map(|n| (n - dt * 6.0).max(0.0));
        self.animate(dt, ctx);
        if input.back {
            ctx.audio.play(MenuSfx::Cancel);
            self.close();
            return false;
        }
        let (mut accept, mut h) = (input.accept, input.horizontal());
        let v = input.vertical();
        if v != 0 {
            self.go(wrap_index(self.row, v, ROWS));
            ctx.audio.play(MenuSfx::Scroll);
        }
        if input.pointer.wheel != 0 {
            h = i32::from(input.pointer.wheel);
        }
        if input.pointer.click {
            let (x, y) = (f32::from(input.pointer.x), f32::from(input.pointer.y));
            match ((y - ROW_Y) / ROW_H).floor() {
                r if x < COLUMN && (0.0..ROWS as f32).contains(&r) => {
                    if r as usize == self.row {
                        accept |= self.row == FORCE;
                    } else {
                        self.go(r as usize);
                        ctx.audio.play(MenuSfx::Scroll);
                    }
                }
                _ if x < COLUMN || !(BAR..FLOOR).contains(&y) => {}
                _ if x < ARROWS[0] + 50.0 => h = -1,
                _ if x > ARROWS[1] - 50.0 => h = 1,
                _ => accept = true,
            }
        }
        let Some(slot) = self.slot() else {
            if accept || h != 0 {
                settings.skins.force = !settings.skins.force;
                *changed = true;
                ctx.audio.play(MenuSfx::Confirm);
            }
            return true;
        };
        if h != 0 {
            self.browse(slot, h.signum());
            ctx.audio.play(MenuSfx::Scroll);
        }
        if input.remove && !self.seen[slot as usize].is_empty() {
            self.seen[slot as usize].clear();
            self.change();
        }
        if input.tab {
            self.strike_pose();
        }
        if accept || input.remove {
            let key = self.seen[slot as usize].clone();
            if settings.skins.get(slot) != key {
                settings.skins.set(slot, key);
                *changed = true;
            }
            if let Preview::Ready(Sample::Character(c), _) = &mut self.preview {
                c.special("hey");
            }
            ctx.audio.play(MenuSfx::Confirm);
        }
        if input.refresh {
            skins::refresh();
            self.list = skins::catalog();
            self.change();
        }
        true
    }

    /// Tab: a pose seguinte, uma por direção.
    fn strike_pose(&mut self) {
        if let Preview::Ready(Sample::Character(c), _) = &mut self.preview {
            c.sing(Direction::ALL[self.pose % 4], self.pose % 8 >= 4);
            self.pose += 1;
        }
    }

    fn animate(&mut self, dt: f32, ctx: &MenuContext) {
        let beat = ctx.beat_number();
        let mut goal = GRAY_TINT;
        if let Preview::Ready(Sample::Character(c), _) = &mut self.preview {
            c.update(dt, ctx.beat.crochet_ms() / 4.0, false);
            if beat != self.beat && !c.is_singing() {
                c.on_beat(beat);
            }
            let [r, g, b] = c.data.healthbar_colors.map(|v| f32::from(v) / 255.0);
            goal = [r, g, b].map(|v| 0.22 + v * 0.5);
        }
        self.beat = beat;
        let k = (dt * 4.0).min(1.0);
        self.tint = std::array::from_fn(|i| self.tint[i] + (goal[i] - self.tint[i]) * k);
        if let Preview::Waiting(t) = &mut self.preview {
            *t -= dt;
        }
    }

    /// Uma vez por frame, antes do desenho: devolve o que saiu do palco e carrega o que entra.
    pub fn sync(&mut self, store: &mut dyn TextureStore) {
        for s in self.old.drain(..) {
            s.release(store);
        }
        if self.closed || !matches!(self.preview, Preview::Waiting(t) if t <= 0.0) {
            return;
        }
        let slot = self.shown();
        let skin = self.skin_of(slot).cloned();
        let wanted = self.wanted.get_or_insert_with(|| {
            let paths = skin.as_ref().map(Skin::images).unwrap_or_default();
            crate::preload::want_images(&paths);
            paths
        });
        if wanted.iter().any(|p| crate::preload::pending(p)) {
            return;
        }
        // Uma escolhida que sumiu do disco: o jogo usa a Default, e é ela que se vê.
        self.preview = match skins::sample(store, slot, skin.as_ref()) {
            Some(s) => {
                let stand = if let Sample::Character(c) = &s { stand_of(c) } else { Default::default() };
                Preview::Ready(s, stand)
            }
            None => Preview::Failed,
        };
        self.wanted = None;
    }

    /// Sai da tela: as texturas voltam no próximo [`sync`](Self::sync).
    fn close(&mut self) {
        self.change();
        self.closed = true;
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    fn name_of(&self, slot: Slot, key: &str) -> String {
        match self.list.iter().find(|s| s.slot == slot && s.key == key) {
            Some(s) => s.name.clone(),
            None if key.is_empty() => "DEFAULT".into(),
            None => format!("DEFAULT ({})", tr("FALTA A SKIN", "SKIN MISSING")),
        }
    }

    pub fn render(&self, ctx: &MenuContext, bg: Option<Tex>, settings: &SkinsSeen, out: &mut RenderList, m: &dyn TextMetrics) {
        let [r, g, b] = self.tint;
        let tint = Color::new(r, g, b, 1.0);
        match bg {
            Some(bg) => {
                let s = (VIRTUAL_W / bg.w).max(VIRTUAL_H / bg.h) * 1.1;
                let size = vec2(bg.w, bg.h) * s;
                let p = SpriteParams { dest_size: Some([size.x, size.y]), ..Default::default() };
                out.sprite(bg, (VIRTUAL_W - size.x) / 2.0, (VIRTUAL_H - size.y) / 2.0, c32(tint), &p, Blend::Alpha);
            }
            None => menu_backdrop(out, tint, ctx.time, 0.0),
        }
        self.render_stage(out);
        self.render_column(ctx, settings, out, m);
        self.render_bars(ctx, settings, out, m);
    }

    fn render_stage(&self, out: &mut RenderList) {
        match &self.preview {
            Preview::Ready(Sample::Character(c), stand) => {
                let ([x, y], [w, h]) = *stand;
                if w >= 1.0 && h >= 1.0 {
                    let k = (ROOM[0] / w).min(ROOM[1] / h).min(1.5);
                    // Sombra no chão.
                    out.rect(STAGE_X - w * k * 0.35, FLOOR - 6.0, w * k * 0.7, 8.0, 0x0000_0055);
                    c.render(out, vec2(STAGE_X - (x + w / 2.0) * k, FLOOR - (y + h) * k), k);
                }
            }
            Preview::Ready(Sample::Arrows(a), _) => self.render_arrows(a, out),
            Preview::Waiting(_) => text_outlined(out, tr("Carregando...", "Loading..."), STAGE_X, VIRTUAL_H / 2.0, 34.0, WHITE, 0.5),
            Preview::Failed => text_outlined(out, tr("A arte desta skin não abre.", "This skin's art does not open."), STAGE_X, VIRTUAL_H / 2.0, 34.0, PINK, 0.5),
        }
        if self.slot().is_some() {
            for (i, x) in ARROWS.into_iter().enumerate() {
                let side = if i == 0 { -1.0 } else { 1.0 };
                let x = x + self.nudge[i] * 16.0 * side;
                let tri = |out: &mut RenderList, r: f32, color| out.tri([x + side * r, VIRTUAL_H / 2.0], [x - side * r * 0.7, VIRTUAL_H / 2.0 - r * 1.25], [x - side * r * 0.7, VIRTUAL_H / 2.0 + r * 1.25], color);
                tri(out, 32.0, 0x0000_00FF);
                tri(out, 22.0, 0xFFFF_FFFF);
            }
        }
    }

    /// As quatro receptoras, com notas subindo e acendendo nelas.
    fn render_arrows(&self, skin: &NoteSkin2D, out: &mut RenderList) {
        let top = BAR + 90.0;
        let cycle = NOTE_EVERY * 4.0;
        for (i, dir) in Direction::ALL.into_iter().enumerate() {
            let x = STAGE_X + (i as f32 - 1.5) * LANE_GAP;
            let lane = skin.frames.lane(dir);
            let since = (self.time - NOTE_FALL - i as f32 * NOTE_EVERY).rem_euclid(cycle);
            let lit = (self.time > NOTE_FALL && since < 0.25).then(|| anim_frame(&lane.confirm, since, false)).flatten();
            if let Some(frame) = lit.or(lane.strum_static) {
                skin.strum_frame_2d(out, frame, vec2(x, top));
            }
            let mut left = cycle - since;
            while left < NOTE_FALL {
                skin.note_2d(out, dir, vec2(x, top + left / NOTE_FALL * (FLOOR - top)), 0xFFFF_FFFF);
                left += cycle;
            }
        }
    }

    fn render_column(&self, ctx: &MenuContext, settings: &SkinsSeen, out: &mut RenderList, m: &dyn TextMetrics) {
        out.rect(0.0, 0.0, COLUMN, VIRTUAL_H, 0x0000_0077);
        let labels = ["BOYFRIEND", "GIRLFRIEND", tr("OPONENTE", "OPPONENT"), tr("SETAS", "ARROWS"), tr("FORÇAR", "FORCE")];
        for (i, label) in labels.into_iter().enumerate() {
            let (y, active) = (ROW_Y + i as f32 * ROW_H, i == self.row);
            if active {
                out.rect(0.0, y, COLUMN, ROW_H - 6.0, 0xFFFF_FF2E);
            }
            let color = Color::new(1.0, 1.0, 1.0, if active { 1.0 } else { 0.6 });
            ctx.alphabet.draw(out, m, label, 28.0, y + 8.0, 40.0, color, 0.0);
            let (value, color) = match Slot::ALL.get(i) {
                Some(s) => (settings.names[*s as usize].as_str(), Color::new(1.0, 0.9, 0.45, color.a)),
                None if settings.force => ("ON", Color::new(0.55, 1.0, 0.55, color.a)),
                None => ("OFF", Color::new(1.0, 0.55, 0.55, color.a)),
            };
            text_outlined(out, value, 30.0, y + 72.0, fit(m, value, 24.0, COLUMN - 60.0), color, 0.0);
        }
    }

    fn render_bars(&self, ctx: &MenuContext, settings: &SkinsSeen, out: &mut RenderList, m: &dyn TextMetrics) {
        out.rect(COLUMN, 0.0, VIRTUAL_W - COLUMN, BAR, 0x0000_00FF);
        out.rect(0.0, VIRTUAL_H - BAR, VIRTUAL_W, BAR, 0x0000_00FF);
        let bottom = VIRTUAL_H - BAR;
        let room = VIRTUAL_W - COLUMN - 60.0;
        let line = |out: &mut RenderList, text: &str, y: f32, size: f32, color: Color| text_outlined(out, text, VIRTUAL_W / 2.0, bottom + y, fit(m, text, size, VIRTUAL_W - 40.0), color, 0.5);
        let Some(slot) = self.slot() else {
            let title = tr("FORÇAR", "FORCE");
            ctx.alphabet.draw(out, m, title, STAGE_X, 26.0, 52.0, WHITE, 0.5);
            line(out, tr("Ligado, a skin vence também o que a música e os mods trocam.", "On, the skin also beats what the song and the mods change."), 40.0, 24.0, WHITE);
            line(out, tr("Enter ou Esq/Dir: ligar e desligar | Cima/Baixo: lugar | Esc: voltar", "Enter or Left/Right: toggle | Up/Down: slot | Esc: back"), 80.0, 20.0, LIGHTGRAY);
            return;
        };
        let title = &settings.title;
        let w = ctx.alphabet.width(m, title, 52.0).max(1.0);
        let size = 52.0 * (room / w).min(1.0);
        ctx.alphabet.draw(out, m, title, STAGE_X, BAR / 2.0 - size / 2.0, size, WHITE, 0.5);
        let worn = settings.keys[slot as usize] == self.seen[slot as usize];
        let (state, color) = if worn { (tr("Vestida!", "Equipped!"), Color::new(0.55, 1.0, 0.55, 1.0)) } else { (tr("Enter: vestir", "Enter: equip"), WHITE) };
        line(out, state, 34.0, 26.0, color);
        line(out, &settings.info, 62.0, 20.0, LIGHTGRAY);
        line(
            out,
            tr("Esq/Dir: skin | Cima/Baixo: lugar | Tab: poses | Del: Default | Esc: salvar e voltar", "Left/Right: skin | Up/Down: slot | Tab: poses | Del: Default | Esc: save and go back"),
            89.0,
            20.0,
            LIGHTGRAY,
        );
    }

    /// Os textos que dependem das opções, refeitos só quando algo muda.
    pub fn describe(&self, settings: &Settings, seen: &mut SkinsSeen) {
        let now = (self.row, settings.skins.force, crate::settings::Language::current());
        let keys = Slot::ALL.map(|s| settings.skins.get(s));
        if seen.at == Some(now) && seen.keys.iter().zip(keys).all(|(a, b)| a == b) && seen.looked == self.seen[self.shown() as usize] && seen.count == self.list.len() {
            return;
        }
        let slot = self.shown();
        let key = &self.seen[slot as usize];
        let here: Vec<&Skin> = self.list.iter().filter(|s| s.slot == slot).collect();
        let info = match here.iter().position(|s| s.key == *key) {
            Some(i) => format!("{}: {} | {}/{}", tr("De", "From"), here[i].source, i + 1, here.len()),
            None if here.is_empty() => tr("Nenhuma skin para este lugar. Ponha um mod de skin em mods/ ou skins/.", "No skin for this slot. Put a skin mod in mods/ or skins/.").into(),
            None => format!("{} ({})", tr("A do jogo, da música ou do mod", "The one from the game, song or mod"), here.len()),
        };
        *seen = SkinsSeen {
            at: Some(now),
            looked: key.clone(),
            count: self.list.len(),
            title: self.name_of(slot, key).to_uppercase(),
            info,
            names: std::array::from_fn(|i| self.name_of(Slot::ALL[i], keys[i])),
            keys: keys.map(str::to_owned),
            force: settings.skins.force,
        };
    }
}

/// O que a pose de agora ocupa de verdade: a caixa do JSON não conta os offsets nem as folhas soltas.
fn stand_of(c: &Character) -> Stand {
    let mut out = RenderList::default();
    c.render(&mut out, Vec2::ZERO, 1.0);
    let quads = out.cmds().iter().filter_map(|c| if let RenderCmd::Quad { pos, .. } = c { Some(pos) } else { None });
    let (mut low, mut high) = ([f32::MAX; 2], [f32::MIN; 2]);
    for p in quads.flatten() {
        (low, high) = ([low[0].min(p[0]), low[1].min(p[1])], [high[0].max(p[0]), high[1].max(p[1])]);
    }
    if low[0] > high[0] { Stand::default() } else { (low, [high[0] - low[0], high[1] - low[1]]) }
}

const GRAY_TINT: [f32; 3] = [0.34, 0.3, 0.46];

/// O que [`SkinsMenu::describe`] deixa pronto para o desenho.
#[derive(Debug, Default)]
pub struct SkinsSeen {
    at: Option<(usize, bool, crate::settings::Language)>,
    looked: String,
    count: usize,
    title: String,
    info: String,
    names: [String; 4],
    keys: [String; 4],
    force: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::MenuAudio;
    use crate::gfx::{Filter, FontId, GfxError, TexId, LOGICAL_HD};

    struct Mono;
    impl TextMetrics for Mono {
        fn measure(&self, _: FontId, size: f32, s: &str) -> f32 {
            s.chars().count() as f32 * size * 0.5
        }
    }

    #[derive(Default)]
    struct Card(u32, Vec<u32>);
    impl TextureStore for Card {
        fn load_image(&mut self, _: &std::path::Path, _: Filter) -> Result<Tex, GfxError> {
            self.0 += 1;
            self.1.push(self.0);
            Ok(Tex { id: TexId(self.0), w: 64.0, h: 64.0 })
        }
        fn upload_rgba(&mut self, w: u32, h: u32, _: &[u8], _: Filter) -> Result<Tex, GfxError> {
            Err(GfxError::Size { w, h, reason: "não usado" })
        }
        fn release(&mut self, id: TexId) {
            self.1.retain(|t| *t != id.0);
        }
    }

    const XML: &str = r#"<TextureAtlas><SubTexture name="p0000" x="0" y="0" width="10" height="20"/></TextureAtlas>"#;
    const CAT: &str = r#"{"image":"characters/cat","healthicon":"face","scale":1,"animations":[{"anim":"idle","name":"p","offsets":[0,0]},{"anim":"singLEFT","name":"p","offsets":[0,0]}]}"#;

    struct Rig(SkinsMenu, MenuContext, Settings, bool);
    impl Rig {
        fn new(list: Vec<Skin>) -> Self {
            let s = Settings::default();
            Self(SkinsMenu { list: list.into(), ..SkinsMenu::open(&s) }, MenuContext::new(MenuAudio::silent()), s, false)
        }
        fn send(&mut self, f: impl FnOnce(&mut MenuInput)) -> bool {
            let mut i = MenuInput::default();
            f(&mut i);
            self.0.update(&i, 0.05, &mut self.1, &mut self.2, &mut self.3)
        }
        fn texts(&self) -> Vec<String> {
            let mut seen = SkinsSeen::default();
            self.0.describe(&self.2, &mut seen);
            let mut out = RenderList::default();
            out.begin(LOGICAL_HD);
            self.0.render(&self.1, None, &seen, &mut out, &Mono);
            out.cmds().iter().filter_map(|c| if let RenderCmd::Text { start, len, .. } = c { Some(out.text_of(*start, *len).to_owned()) } else { None }).collect()
        }
    }

    fn skins_of(t: &crate::testing::Tmp) -> Vec<Skin> {
        skins::discover(&crate::mods::ModManager::discover(&t.0))
    }

    fn sample(tag: &str) -> crate::testing::Tmp {
        crate::testing::Tmp::new(
            &format!("skins-menu-{tag}"),
            &[
                ("mods/Gato/characters/cat.json", CAT),
                ("mods/Gato/characters/cat-player.json", CAT),
                ("mods/Gato/images/characters/cat.png", "x"),
                ("mods/Gato/images/characters/cat.xml", XML),
            ],
        )
    }

    #[test]
    fn browsing_only_looks_and_enter_wears() {
        let t = sample("veste");
        let mut r = Rig::new(skins_of(&t));
        r.send(|i| i.right = true);
        assert!(!r.3 && r.2.skins.bf.is_empty() && r.0.seen[0] == "mods/Gato:cat");
        assert!(r.texts().iter().any(|t| t == "De: Gato | 1/1") && r.texts().iter().any(|t| t == "Enter: vestir"));
        r.send(|i| i.accept = true);
        assert!(r.3 && r.2.skins.bf == "mods/Gato:cat" && r.texts().iter().any(|t| t == "Vestida!"));
        // A Default fica entre a última e a primeira; Delete volta direto a ela.
        r.send(|i| i.right = true);
        assert!(r.0.seen[0].is_empty() && !r.2.skins.bf.is_empty());
        r.send(|i| i.remove = true);
        assert!(r.2.skins.bf.is_empty());
        // Outro lugar tem a própria lista; a GF não tem nenhuma.
        r.send(|i| i.down = true);
        r.send(|i| i.right = true);
        assert!(r.0.slot() == Some(Slot::Gf) && r.0.seen[1].is_empty());
        r.send(|i| i.up = true);
        r.send(|i| i.up = true);
        assert_eq!((r.0.slot(), r.2.skins.force), (None, false));
        r.send(|i| i.accept = true);
        assert!(r.2.skins.force);
        assert!(!r.send(|i| i.back = true) && r.0.is_closed());
    }

    #[test]
    fn only_the_skin_on_stage_is_on_the_card_and_none_after_leaving() {
        let t = sample("placa");
        let (mut r, mut card) = (Rig::new(skins_of(&t)), Card::default());
        r.send(|i| i.right = true);
        r.0.sync(&mut card);
        assert!(card.1.is_empty(), "espera o jogador parar");
        for _ in 0..200 {
            r.send(|_| {});
            r.0.sync(&mut card);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(matches!(&r.0.preview, Preview::Ready(Sample::Character(c), _) if c.name == "cat-player"));
        assert_eq!(card.1.len(), 1);
        // Tab: canta para o lado certo, já que ela foi feita para o jogador.
        r.send(|i| i.tab = true);
        assert!(matches!(&r.0.preview, Preview::Ready(Sample::Character(c), _) if c.current_anim() == "singLEFT"));
        r.texts();
        r.send(|i| i.right = true);
        r.0.sync(&mut card);
        assert!(card.1.is_empty());
        r.send(|i| i.back = true);
        r.0.sync(&mut card);
        assert!(card.1.is_empty());
    }

    #[test]
    fn a_skin_that_is_gone_says_so_and_the_mouse_works() {
        let t = sample("mouse");
        let mut r = Rig::new(skins_of(&t));
        r.2.skins.opponent = "mods/sumiu:x".into();
        assert!(r.texts().iter().any(|t| t == "DEFAULT (FALTA A SKIN)"));
        let click = |x: f32, y: f32| move |i: &mut MenuInput| (i.pointer.click, i.pointer.x, i.pointer.y) = (true, x as i16, y as i16);
        r.send(click(100.0, ROW_Y + 2.5 * ROW_H));
        assert_eq!(r.0.slot(), Some(Slot::Opponent));
        r.send(click(ARROWS[1], 360.0));
        r.send(click(STAGE_X, 360.0));
        assert_eq!(r.2.skins.opponent, "mods/Gato:cat");
        r.send(click(100.0, ROW_Y + 4.5 * ROW_H));
        r.send(click(100.0, ROW_Y + 4.5 * ROW_H));
        assert!(r.2.skins.force);
        assert!(!ASKED.get() && !take_ask());
        ask();
        assert!(take_ask() && !take_ask());
    }
}
