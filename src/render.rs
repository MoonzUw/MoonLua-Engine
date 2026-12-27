//! Playfield e HUD do gameplay, em resolução virtual 1280x720, desenhados no contrato [`crate::gfx`]
//! (uma [`RenderList`]): o build padrão entrega a lista ao `MqPainter2D` (`gfx::mq::draw_now`) e o host wgpu
//! ao `WgpuPainter`, então os dois desenham o mesmo quadro.
//!
//! As setas usam os sprites oficiais via [`NoteSkin2D`] (notas, receptoras e
//! sustains); qualquer parte sem sprite cai nas formas geométricas de
//! [`arrow_2d`]. Posição, escala e scroll são os mesmos nos dois casos.

use crate::chart::{Direction, Side};
use crate::gfx::{Align, FontId, RenderList, TextMetrics, View, LOGICAL_HD};
use crate::healthicon::HealthIcons2D;
use crate::noteskin::{anim_frame, NoteSkin2D};
use crate::rhythm::{GameEvent, Gameplay, Judgement, LaneInput, NoteState, Stats, MAX_HEALTH};
use macroquad::prelude::*;
use std::fmt::Write as _;

pub const VIRTUAL_W: f32 = 1280.0;
pub const VIRTUAL_H: f32 = 720.0;

/// Tamanho de uma seta (FNF: 160 * 0.7 = 112 de espaçamento).
pub const NOTE_SIZE: f32 = 100.0;
pub const NOTE_SPACING: f32 = 112.0;
pub const STRUM_Y: f32 = 110.0;
/// Pixels por ms com speed 1.0 (fórmula do FNF: 0.45 * speed).
pub const SCROLL_PX_PER_MS: f32 = 0.45;

const CONFIRM_TIME: f32 = 0.15;
const POPUP_TIME: f32 = 0.6;

pub fn lane_color(dir: Direction) -> Color {
    match dir {
        Direction::Left => Color::from_rgba(194, 75, 153, 255),
        Direction::Down => Color::from_rgba(0, 255, 255, 255),
        Direction::Up => Color::from_rgba(18, 250, 5, 255),
        Direction::Right => Color::from_rgba(249, 57, 63, 255),
    }
}

const OPPONENT_BAR: Color = Color::new(1.0, 0.0, 0.0, 1.0);
const PLAYER_BAR: Color = Color::new(0.4, 1.0, 0.2, 1.0);

/// Câmera que mapeia 1280x720 virtuais para a janela. `zoom` > 1 aproxima
/// (usado no bump da HUD a cada compasso).
pub fn virtual_camera(zoom: f32) -> Camera2D {
    world_camera(vec2(VIRTUAL_W / 2.0, VIRTUAL_H / 2.0), zoom)
}

/// Câmera do mundo: `center` no meio da tela, zoom em torno do centro (como
/// a `FlxCamera`). A visão tem 1280x720 unidades com zoom 1.
pub fn world_camera(center: Vec2, zoom: f32) -> Camera2D {
    Camera2D {
        target: center,
        zoom: vec2(2.0 / VIRTUAL_W * zoom, 2.0 / VIRTUAL_H * zoom),
        ..Default::default()
    }
}

pub fn strum_x(side: Side, dir: Direction) -> f32 {
    let base = match side {
        Side::Opponent => 100.0,
        Side::Player => VIRTUAL_W / 2.0 + 100.0,
    };
    base + NOTE_SIZE / 2.0 + dir.index() as f32 * NOTE_SPACING
}

/// Disposição do playfield (opções Downscroll e Middlescroll).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Layout {
    pub downscroll: bool,
    pub middlescroll: bool,
}

impl Layout {
    /// Altura das receptoras.
    pub fn strum_y(self) -> f32 {
        if self.downscroll { VIRTUAL_H - STRUM_Y } else { STRUM_Y }
    }

    /// +1 com as notas subindo até a receptora (padrão), -1 no downscroll.
    pub fn scroll_sign(self) -> f32 {
        if self.downscroll { -1.0 } else { 1.0 }
    }

    /// `None` quando o lado fica escondido (oponente no middlescroll).
    pub fn strum_x(self, side: Side, dir: Direction) -> Option<f32> {
        if !self.middlescroll {
            return Some(strum_x(side, dir));
        }
        match side {
            Side::Opponent => None,
            Side::Player => Some(VIRTUAL_W / 2.0 + (dir.index() as f32 - 1.5) * NOTE_SPACING),
        }
    }

    /// Altura da barra de vida (vai para o topo no downscroll, como no FNF).
    pub fn health_bar_y(self) -> f32 {
        if self.downscroll { VIRTUAL_H * 0.11 } else { VIRTUAL_H * 0.89 }
    }
}

/// Efeitos visuais temporários (brilho das receptoras e popup de julgamento).
#[derive(Debug, Default)]
pub struct PlayfieldFx {
    /// Downscroll/middlescroll (das opções).
    pub layout: Layout,
    /// Desliga o flash vermelho do miss (opção Flashing Lights desligada).
    pub reduce_flashing: bool,
    confirm: [[f32; 4]; 2],
    popup: Option<(Judgement, f32)>,
    miss_flash: f32,
    /// Segundos desde que a tecla de cada direção do jogador foi apertada.
    press_age: [f32; 4],
    /// Houve acerto desde o último aperto (a receptora fica em confirm).
    hit_while_held: [bool; 4],
    hud: HudText,
    /// Deslocamento e giro das receptoras que o script da música pede ([`crate::song_fx`]).
    pub strums: crate::song_fx::StrumShift,
}

/// Textos da HUD reaproveitados entre quadros: só são refeitos (sem nova
/// alocação) quando o valor muda.
#[derive(Debug, Default)]
struct HudText {
    key: Option<(i64, u32, i64)>,
    info: String,
    info_w: f32,
    combo_key: Option<u32>,
    combo: String,
    combo_w: f32,
    judge_w: [f32; 4],
}

impl HudText {
    fn refresh(&mut self, stats: &Stats, info_size: f32, combo_size: f32, measure: &dyn Fn(&str, f32) -> f32) {
        // Capacidade reservada uma vez: o placar crescer (score com mais dígitos) não realoca no meio da música.
        if self.info.capacity() < 96 {
            self.info.reserve(96);
        }
        if self.combo.capacity() < 16 {
            self.combo.reserve(16);
        }
        let acc = stats.accuracy();
        let key = (stats.score, stats.misses, (acc * 100.0).round() as i64);
        if self.key != Some(key) {
            self.key = Some(key);
            self.info.clear();
            let _ = write!(self.info, "Score: {} | Misses: {} | Accuracy: {:.2}%", stats.score, stats.misses, acc);
            self.info_w = measure(&self.info, info_size);
        }
        if self.combo_key != Some(stats.combo) {
            self.combo_key = Some(stats.combo);
            self.combo.clear();
            let _ = write!(self.combo, "{:03}", stats.combo);
            self.combo_w = measure(&self.combo, combo_size);
        }
    }

    fn judge_width(&mut self, j: Judgement, size: f32, measure: &dyn Fn(&str, f32) -> f32) -> f32 {
        let i = judge_index(j);
        if self.judge_w[i] <= 0.0 {
            self.judge_w[i] = measure(j.label(), size);
        }
        self.judge_w[i]
    }
}

fn judge_index(j: Judgement) -> usize {
    match j {
        Judgement::Sick => 0,
        Judgement::Good => 1,
        Judgement::Bad => 2,
        Judgement::Shit => 3,
    }
}

fn side_index(side: Side) -> usize {
    match side {
        Side::Opponent => 0,
        Side::Player => 1,
    }
}

impl PlayfieldFx {
    pub fn on_event(&mut self, ev: &GameEvent) {
        match *ev {
            GameEvent::PlayerHit { direction, judgement, .. } => {
                self.confirm[1][direction.index()] = CONFIRM_TIME;
                self.hit_while_held[direction.index()] = true;
                self.popup = Some((judgement, 0.0));
            }
            GameEvent::OpponentHit { direction } => {
                self.confirm[0][direction.index()] = CONFIRM_TIME;
            }
            GameEvent::PlayerMiss { .. }
            | GameEvent::SustainDropped { .. }
            | GameEvent::GhostMiss { .. } => {
                self.miss_flash = 0.2;
            }
        }
    }

    pub fn tick(&mut self, dt: f32) {
        for side in &mut self.confirm {
            for t in side.iter_mut() {
                *t = (*t - dt).max(0.0);
            }
        }
        if let Some((_, age)) = &mut self.popup {
            *age += dt;
            if *age > POPUP_TIME {
                self.popup = None;
            }
        }
        self.miss_flash = (self.miss_flash - dt).max(0.0);
        for age in &mut self.press_age {
            *age += dt;
        }
    }

    /// Mantém a receptora acesa enquanto um sustain está sendo segurado.
    fn keep_lit(&mut self, side: Side, dir: Direction) {
        let t = &mut self.confirm[side_index(side)][dir.index()];
        *t = t.max(CONFIRM_TIME * 0.5);
    }
}

fn rotate(p: Vec2, angle: f32) -> Vec2 {
    let (s, c) = angle.sin_cos();
    vec2(p.x * c - p.y * s, p.x * s + p.y * c)
}

fn arrow_angle(dir: Direction) -> f32 {
    use std::f32::consts::{FRAC_PI_2, PI};
    match dir {
        Direction::Left => -FRAC_PI_2,
        Direction::Down => PI,
        Direction::Up => 0.0,
        Direction::Right => FRAC_PI_2,
    }
}

/// Triângulos da seta geométrica centrada em `center` (cabeça + 2 da haste).
pub fn arrow_tris(center: Vec2, size: f32, dir: Direction) -> [[Vec2; 3]; 3] {
    let a = arrow_angle(dir);
    let p = |x: f32, y: f32| center + rotate(vec2(x, y) * size, a);
    [
        // Cabeça
        [p(0.0, -0.48), p(-0.46, 0.02), p(0.46, 0.02)],
        // Haste
        [p(-0.18, 0.0), p(0.18, 0.0), p(0.18, 0.46)],
        [p(-0.18, 0.0), p(0.18, 0.46), p(-0.18, 0.46)],
    ]
}

/// Seta geométrica centrada em `center`.
pub fn arrow_2d(out: &mut RenderList, center: Vec2, size: f32, dir: Direction, color: u32) {
    for [a, b, c] in arrow_tris(center, size, dir) {
        out.tri([a.x, a.y], [b.x, b.y], [c.x, c.y], color);
    }
}

/// Setas da receptora geométrica (fallback sem sprites): até 2 camadas `(tamanho, cor)`.
fn receptor_shape(dir: Direction, held: bool, confirm: f32) -> [Option<(f32, Color)>; 2] {
    let base = lane_color(dir);
    if confirm > 0.0 {
        let k = confirm / CONFIRM_TIME;
        let glow = Color::new(
            base.r + (1.0 - base.r) * 0.5 * k,
            base.g + (1.0 - base.g) * 0.5 * k,
            base.b + (1.0 - base.b) * 0.5 * k,
            1.0,
        );
        [Some((NOTE_SIZE * (1.0 + 0.1 * k), glow)), None]
    } else if held {
        [Some((NOTE_SIZE * 0.9, Color::new(base.r * 0.6, base.g * 0.6, base.b * 0.6, 1.0))), None]
    } else {
        [
            Some((NOTE_SIZE, Color::from_rgba(135, 163, 173, 255))),
            Some((NOTE_SIZE * 0.72, Color::from_rgba(40, 50, 60, 255))),
        ]
    }
}

/// Estado visual de uma receptora num quadro.
#[derive(Debug, Clone, Copy, PartialEq)]
enum StrumState {
    Static,
    /// Tecla apertada sem acerto; segundos desde o aperto.
    Press(f32),
    /// Acerto recente; segundos desde o acerto.
    Confirm(f32),
    /// Sustain sendo segurado (loop); fase em segundos.
    ConfirmHold(f32),
}

fn strum_state(confirm: f32, holding: bool, held: bool, hit_while_held: bool, press_age: f32, song_s: f32) -> StrumState {
    if holding {
        StrumState::ConfirmHold(song_s)
    } else if confirm > 0.0 {
        StrumState::Confirm(CONFIRM_TIME - confirm)
    } else if held && hit_while_held {
        StrumState::Confirm(CONFIRM_TIME) // segura o último quadro do confirm
    } else if held {
        StrumState::Press(press_age)
    } else {
        StrumState::Static
    }
}

/// Quadro do atlas de receptoras para `state` (`None` = sem sprite: geometria).
fn receptor_frame(skin: &NoteSkin2D, dir: Direction, state: StrumState) -> Option<usize> {
    if !skin.has_strum(dir) {
        return None;
    }
    let lane = skin.frames.lane(dir);
    match state {
        StrumState::Static => None,
        StrumState::Press(t) => anim_frame(&lane.press, t, false),
        StrumState::Confirm(t) => anim_frame(&lane.confirm, t, false),
        StrumState::ConfirmHold(t) => anim_frame(&lane.confirm_hold, t, true).or_else(|| anim_frame(&lane.confirm, t, false)),
    }
    .or(lane.strum_static)
}

fn receptor_2d(out: &mut RenderList, skin: &NoteSkin2D, center: Vec2, dir: Direction, s: &StrumDraw) {
    if let Some(i) = receptor_frame(skin, dir, s.state)
        && skin.strum_frame_2d(out, i, center)
    {
        return;
    }
    for (size, color) in receptor_shape(dir, s.held, s.confirm).into_iter().flatten() {
        arrow_2d(out, center, size, dir, c32(color));
    }
}

#[inline]
fn c32(c: Color) -> u32 {
    crate::gfx::mq::color_u32(c)
}

/// Uma receptora a desenhar neste quadro.
#[derive(Debug, Clone, Copy, PartialEq)]
struct StrumDraw {
    x: f32,
    /// Deslocamento vertical e giro em torno do centro.
    shift: (f32, f32),
    state: StrumState,
    held: bool,
    confirm: f32,
}

/// Uma nota visível neste quadro (posições já com scroll/downscroll).
#[derive(Debug, Clone, Copy, PartialEq)]
struct NoteDraw {
    dir: Direction,
    x: f32,
    head_y: f32,
    /// Sustain a desenhar: (início já recortado pela receptora, fim).
    hold: Option<(f32, f32)>,
    /// Desenhar a cabeça (pendente ou perdida).
    head: bool,
    missed: bool,
}

/// Um elemento do playfield, na ordem de desenho.
#[derive(Debug, Clone, Copy, PartialEq)]
enum FieldItem {
    Strum(Direction, StrumDraw),
    Note(NoteDraw),
}

/// Atualiza o estado das receptoras (`fx`) e chama `emit` para cada receptora visível e depois cada nota na
/// tela, na ordem de desenho.
fn walk_playfield(
    gameplay: &Gameplay,
    song_ms: f64,
    speed: f64,
    input: &LaneInput,
    fx: &mut PlayfieldFx,
    mut emit: impl FnMut(FieldItem),
) {
    let layout = fx.layout;
    let strum_y = layout.strum_y();
    let px_per_ms = SCROLL_PX_PER_MS * speed as f32 * layout.scroll_sign();
    let y_of = |t: f64| strum_y + (t - song_ms) as f32 * px_per_ms;
    // Distâncias (a partir da receptora, no sentido do scroll) que ainda aparecem.
    let far = VIRTUAL_H - STRUM_Y + NOTE_SIZE;
    let near = STRUM_Y + NOTE_SIZE;
    let ahead = |y: f32| (y - strum_y) * layout.scroll_sign();

    // Sustains sendo segurados acendem a receptora.
    let mut holding = [[false; 4]; 2];
    for live in &gameplay.notes {
        if live.state == NoteState::Holding {
            fx.keep_lit(live.note.side, live.note.direction);
            holding[side_index(live.note.side)][live.note.direction.index()] = true;
        }
    }
    for d in 0..4 {
        if input.pressed[d] {
            fx.press_age[d] = 0.0;
            fx.hit_while_held[d] = false;
        } else if !input.held[d] {
            fx.hit_while_held[d] = false;
        }
    }

    let song_s = (song_ms / 1000.0) as f32;
    for side in [Side::Opponent, Side::Player] {
        let si = side_index(side);
        for dir in Direction::ALL {
            let d = dir.index();
            let is_player = side == Side::Player;
            let held = is_player && input.held[d];
            let confirm = fx.confirm[si][d];
            let state = strum_state(
                confirm,
                holding[si][d],
                held,
                is_player && fx.hit_while_held[d],
                fx.press_age[d],
                song_s,
            );
            if let Some(x) = layout.strum_x(side, dir) {
                emit(FieldItem::Strum(dir, StrumDraw { x, shift: fx.strums[si][d], state, held, confirm }));
            }
        }
    }

    for live in &gameplay.notes {
        let n = &live.note;
        let head_y = y_of(n.time_ms);
        if ahead(head_y) > far {
            break; // notas ordenadas por tempo: o resto está fora da tela
        }
        let tail_y = y_of(n.end_ms());
        if ahead(tail_y) < -near {
            continue;
        }
        let Some(x) = layout.strum_x(n.side, n.direction) else { continue };
        let mut hold = None;
        if n.is_sustain() && live.state != NoteState::Done {
            let start = if live.state == NoteState::Holding { strum_y } else { head_y };
            if ahead(tail_y) > ahead(start) {
                hold = Some((start, tail_y));
            }
        }
        let head = live.state == NoteState::Pending || live.state == NoteState::Missed;
        emit(FieldItem::Note(NoteDraw { dir: n.direction, x, head_y, hold, head, missed: live.state == NoteState::Missed }));
    }
}

/// Cor da faixa e tinta do sprite de uma nota (perdida = 30% de alfa).
fn note_colors(n: &NoteDraw) -> (Color, Color) {
    let mut color = lane_color(n.dir);
    let mut tint = WHITE;
    if n.missed {
        color.a = 0.3;
        tint.a = 0.3;
    }
    (color, tint)
}

/// Receptoras, notas e sustains. `song_ms` é o relógio mestre do áudio.
/// `skin`: sprites das setas ([`NoteSkin2D::fallback`] desenha só geometria).
pub fn render_playfield(
    out: &mut RenderList,
    gameplay: &Gameplay,
    song_ms: f64,
    speed: f64,
    input: &LaneInput,
    fx: &mut PlayfieldFx,
    skin: &NoteSkin2D,
) {
    let strum_y = fx.layout.strum_y();
    let o = out;
    walk_playfield(gameplay, song_ms, speed, input, fx, |item| match item {
        FieldItem::Strum(dir, s) => {
            let (start, center) = (o.len(), vec2(s.x, strum_y + s.shift.0));
            receptor_2d(o, skin, center, dir, &s);
            o.rotate_since(start, center.into(), s.shift.1);
        }
        FieldItem::Note(mut n) => {
            let anchor = skin.strum_anchor(n.dir);
            n.x += anchor.x;
            n.head_y += anchor.y;
            n.hold = n.hold.map(|(start, tail)| (start + anchor.y, tail + anchor.y));
            let (color, tint) = note_colors(&n);
            if let Some((start, tail_y)) = n.hold {
                let mut hold_tint = tint;
                hold_tint.a *= 0.75;
                let drawn = skin.has_hold(n.dir) && skin.hold_2d(o, n.dir, n.x, start, tail_y, c32(hold_tint));
                if !drawn {
                    let w = NOTE_SIZE * 0.3;
                    let mut c = color;
                    c.a *= 0.75;
                    o.rect(n.x - w / 2.0, start.min(tail_y), w, (tail_y - start).abs(), c32(c));
                }
            }
            if n.head && !skin.note_2d(o, n.dir, vec2(n.x, n.head_y), c32(tint)) {
                arrow_2d(o, vec2(n.x, n.head_y), NOTE_SIZE, n.dir, c32(color));
            }
        }
    });
}

const INFO_SIZE: f32 = 26.0;
const JUDGE_SIZE: f32 = 56.0;
const COMBO_SIZE: f32 = 44.0;
/// Barra de vida: largura e altura.
const BAR_W: f32 = 600.0;
const BAR_H: f32 = 18.0;
/// Contorno preto da barra.
pub const BAR_BORDER: f32 = 4.0;

/// Textos do HUD por tamanho, para gerar as letras antes do gameplay.
const HUD_GLYPHS: [(&str, f32); 4] = [
    ("Score: | Misses: Accuracy: 0123456789.%-", 26.0),
    ("0123456789", 44.0),
    ("Sick!! Good! Bad Shit", 56.0),
    ("3 Ready? Set Go!", 90.0),
];

/// Desenha (transparente e fora da tela) as letras do HUD nos tamanhos
/// usados, para a textura da fonte não ser reenviada no meio da música.
/// Chamar uma vez, depois de abrir a janela.
pub fn warm_hud_glyphs() {
    let clear = Color::new(0.0, 0.0, 0.0, 0.0);
    for (text, size) in HUD_GLYPHS {
        draw_text(text, -10_000.0, -10_000.0, size, clear);
    }
}

/// Texto da contagem em `song_ms` (`None` a partir do tempo 0, ou com `crochet_ms` 0: contagem parada).
pub fn countdown_text(song_ms: f64, crochet_ms: f64) -> Option<&'static str> {
    if song_ms >= 0.0 || crochet_ms <= 0.0 {
        return None;
    }
    let beats_left = (-song_ms / crochet_ms).ceil() as i64;
    Some(match beats_left {
        4.. => "3",
        3 => "Ready?",
        2 => "Set",
        _ => "Go!",
    })
}

/// Popup de julgamento com `age` segundos: (linha de base, alfa, cor).
fn popup_style(judgement: Judgement, age: f32) -> (f32, f32, Color) {
    let k = (age / POPUP_TIME).clamp(0.0, 1.0);
    let alpha = if k < 0.5 { 1.0 } else { 1.0 - (k - 0.5) * 2.0 };
    let y = VIRTUAL_H * 0.45 - k * 20.0;
    let color = match judgement {
        Judgement::Sick => Color::new(0.4, 0.9, 1.0, alpha),
        Judgement::Good => Color::new(0.4, 1.0, 0.4, alpha),
        Judgement::Bad => Color::new(1.0, 0.8, 0.3, alpha),
        Judgement::Shit => Color::new(0.8, 0.4, 0.3, alpha),
    };
    (y, alpha, color)
}

// ---------------------------------------------------------------- HUD
//
// Zero alocação por frame depois do aquecimento: os textos do placar são refeitos só quando o valor muda
// (`HudText`), e a lista mantém a capacidade.

/// Texto com sombra projetada e contorno preto grosso (proporcional ao tamanho), legível sobre áreas claras do
/// cenário e sobre os ícones: sombra + 8 contornos + "negrito" (duas passadas do preenchimento, que engrossam o
/// traço fino da fonte padrão). `x0` = borda esquerda (já centralizada pelo chamador); posições inteiras deixam a
/// fonte nítida.
pub fn text_shadowed_2d(out: &mut RenderList, text: &str, x0: f32, y: f32, size: f32, color: Color) {
    let (x0, y) = (x0.round(), y.round());
    let bold = (size / 40.0).round().max(1.0);
    let o = (size / 16.0).clamp(2.0, 4.0).round() + bold;
    let a = color.a;
    let t = |out: &mut RenderList, x: f32, y: f32, c: Color| out.text(FontId::Ui, text, x, y, size, c32(c), Align::Left);
    t(out, x0 + o * 0.9, y + o * 1.3, Color::new(0.0, 0.0, 0.0, a * 0.5));
    let outline = Color::new(0.0, 0.0, 0.0, a);
    let d = (o * std::f32::consts::FRAC_1_SQRT_2).round();
    for (dx, dy) in [(-o, 0.0), (o, 0.0), (0.0, -o), (0.0, o), (-d, -d), (d, d), (-d, d), (d, -d)] {
        t(out, x0 + dx, y + dy, outline);
    }
    t(out, x0, y, color);
    t(out, x0 + bold, y, color);
}

/// Barra de vida, pontuação e popup de julgamento/combo. `icons`: ícones de vida dos personagens; `None` desenha
/// círculos simples. `m` = métricas do backend (as mesmas que o desenho usa).
pub fn render_hud(out: &mut RenderList, m: &dyn TextMetrics, stats: &Stats, fx: &mut PlayfieldFx, icons: Option<&HealthIcons2D>) {
    let measure = |s: &str, size: f32| m.measure(FontId::Ui, size, s);
    let (bw, bh) = (BAR_W, BAR_H);
    let bx = (VIRTUAL_W - bw) / 2.0;
    let by = fx.layout.health_bar_y();
    out.rect(bx - BAR_BORDER, by - BAR_BORDER, bw + 2.0 * BAR_BORDER, bh + 2.0 * BAR_BORDER, c32(BLACK));
    let player_w = bw * (stats.health / MAX_HEALTH) as f32;
    out.rect(bx, by, bw - player_w, bh, c32(OPPONENT_BAR));
    out.rect(bx + bw - player_w, by, player_w, bh, c32(PLAYER_BAR));
    let split = bx + bw - player_w;
    match icons {
        Some(icons) => icons.draw_2d(out, split, by + bh / 2.0, (stats.health / MAX_HEALTH) as f32),
        None => {
            out.circle([split - 30.0, by + bh / 2.0], 26.0, c32(Color::from_rgba(175, 102, 206, 255)));
            out.circle([split + 30.0, by + bh / 2.0], 26.0, c32(Color::from_rgba(49, 176, 209, 255)));
        }
    }

    fx.hud.refresh(stats, INFO_SIZE, COMBO_SIZE, &measure);
    let hud = &fx.hud;
    text_shadowed_2d(out, &hud.info, VIRTUAL_W / 2.0 - hud.info_w / 2.0, by + 58.0, INFO_SIZE, WHITE);

    if let Some((judgement, age)) = fx.popup {
        let (y, alpha, color) = popup_style(judgement, age);
        let jw = fx.hud.judge_width(judgement, JUDGE_SIZE, &measure);
        text_shadowed_2d(out, judgement.label(), VIRTUAL_W / 2.0 - jw / 2.0, y, JUDGE_SIZE, color);
        if stats.combo >= 10 {
            let hud = &fx.hud;
            text_shadowed_2d(out, &hud.combo, VIRTUAL_W / 2.0 - hud.combo_w / 2.0, y + 52.0, COMBO_SIZE,
                Color::new(1.0, 1.0, 1.0, alpha));
        }
    }

    if fx.miss_flash > 0.0 && !fx.reduce_flashing {
        out.rect(0.0, 0.0, VIRTUAL_W, VIRTUAL_H, c32(Color::new(0.6, 0.0, 0.0, fx.miss_flash * 0.4)));
    }
}

/// Contagem do FNF ("3", "Ready?", "Set", "Go!") durante o tempo negativo (4 beats antes do tempo 0).
pub fn render_countdown(out: &mut RenderList, m: &dyn TextMetrics, song_ms: f64, crochet_ms: f64) {
    if let Some(text) = countdown_text(song_ms, crochet_ms) {
        let w = m.measure(FontId::Ui, 90.0, text);
        text_shadowed_2d(out, text, VIRTUAL_W / 2.0 - w / 2.0, VIRTUAL_H / 2.0, 90.0, WHITE);
    }
}

/// Texto de depuração (F1) no canto esquerdo, acima da barra de vida, com fundo escuro para ler sobre o cenário.
pub fn render_debug(out: &mut RenderList, m: &dyn TextMetrics, lines: &[String]) {
    const SIZE: f32 = 18.0;
    const LINE: f32 = 18.0;
    let bottom = VIRTUAL_H * 0.89 - 16.0;
    let top = bottom - lines.len() as f32 * LINE;
    let width = lines.iter().map(|l| m.measure(FontId::Ui, SIZE, l)).fold(0.0, f32::max);
    out.rect(4.0, top - 4.0, width + 12.0, bottom - top + 8.0, c32(Color::new(0.0, 0.0, 0.0, 0.55)));
    for (i, line) in lines.iter().enumerate() {
        out.text(FontId::Ui, line, 10.0, top + (i as f32 + 1.0) * LINE - 4.0, SIZE, c32(Color::new(1.0, 1.0, 1.0, 0.85)), Align::Left);
    }
}

/// Faixa escura com título e subtítulo (Pausado / Game Over).
pub fn render_banner(out: &mut RenderList, title: &str, subtitle: &str) {
    out.rect(0.0, 0.0, VIRTUAL_W, VIRTUAL_H, c32(Color::new(0.0, 0.0, 0.0, 0.6)));
    out.text(FontId::Ui, title, VIRTUAL_W / 2.0, VIRTUAL_H / 2.0 - 10.0, 72.0, c32(WHITE), Align::Center);
    out.text(FontId::Ui, subtitle, VIRTUAL_W / 2.0, VIRTUAL_H / 2.0 + 40.0, 28.0, c32(LIGHTGRAY), Align::Center);
}

/// O que o HUD do gameplay precisa num quadro.
pub struct HudFrame<'a> {
    pub gameplay: &'a Gameplay,
    pub song_ms: f64,
    pub speed: f64,
    pub input: &'a LaneInput,
    pub skin: &'a NoteSkin2D,
    pub icons: Option<&'a HealthIcons2D>,
    /// Duração de um beat no tempo 0 (contagem).
    pub crochet_ms: f64,
    /// Zoom da câmera da HUD (bump do compasso: `PlayScene::hud_zoom`).
    pub hud_zoom: f32,
    /// Giro da câmera da HUD, em radianos.
    pub hud_angle: f32,
    /// Painel de depuração (F1), desenhado com a câmera da HUD; `None` = desligado.
    pub debug: Option<&'a [String]>,
}

/// HUD inteiro do gameplay: câmera da HUD com zoom, receptoras e notas, barra/placar/popup, contagem e debug,
/// voltando para a câmera da tela no fim.
pub fn render_gameplay_hud(out: &mut RenderList, m: &dyn TextMetrics, f: &HudFrame<'_>, fx: &mut PlayfieldFx) {
    out.view(View { angle: f.hud_angle, ..View::hud(LOGICAL_HD, f.hud_zoom) });
    render_playfield(out, f.gameplay, f.song_ms, f.speed, f.input, fx, f.skin);
    render_hud(out, m, &f.gameplay.stats, fx, f.icons);
    render_countdown(out, m, f.song_ms, f.crochet_ms);
    if let Some(lines) = f.debug {
        render_debug(out, m, lines);
    }
    out.view(View::screen(LOGICAL_HD));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hud_glyphs_cover_judgement_labels() {
        let (warm, _) = HUD_GLYPHS[2];
        for j in [Judgement::Sick, Judgement::Good, Judgement::Bad, Judgement::Shit] {
            assert!(j.label().chars().all(|c| warm.contains(c)), "faltam letras de {}", j.label());
        }
    }

    // ------------------------------------------------------------ contrato (Lote 1 do port wgpu)

    use crate::chart::Chart;
    use crate::gfx::{RenderCmd, Tex, TexId};
    use crate::sparrow::SparrowAtlas;

    const CHART: &str = include_str!("../tests/fixtures/base_chart.json");
    const NOTES_XML: &str = r#"<TextureAtlas imagePath="notes.png">
      <SubTexture name="noteDown0001" x="0" y="0" width="157" height="154"/>
      <SubTexture name="noteLeft0001" x="157" y="0" width="154" height="157"/>
      <SubTexture name="noteRight0001" x="0" y="154" width="154" height="157"/>
      <SubTexture name="noteUp0001" x="154" y="157" width="157" height="154"/>
    </TextureAtlas>"#;
    const NOTES_TEX: Tex = Tex { id: TexId(5), w: 311.0, h: 311.0 };
    const GRID_TEX: Tex = Tex { id: TexId(6), w: 800.0, h: 200.0 };

    struct Mono;
    impl TextMetrics for Mono {
        fn measure(&self, _: FontId, size: f32, s: &str) -> f32 {
            s.chars().count() as f32 * size * 0.5
        }
    }

    fn gameplay() -> Gameplay {
        Gameplay::new(&Chart::from_json_str(CHART).expect("fixture"))
    }

    fn skin() -> NoteSkin2D {
        NoteSkin2D::from_parts(Some((SparrowAtlas::parse(NOTES_XML).expect("xml"), NOTES_TEX)), None, None, Some(GRID_TEX))
    }

    fn quads(l: &RenderList, tex: TexId) -> Vec<[[f32; 2]; 4]> {
        l.cmds()
            .iter()
            .filter_map(|c| match c {
                RenderCmd::Quad { tex: t, pos, .. } if *t == tex => Some(*pos),
                _ => None,
            })
            .collect()
    }

    fn tris(l: &RenderList) -> usize {
        l.cmds().iter().filter(|c| matches!(c, RenderCmd::Tri { .. })).count()
    }

    #[test]
    fn contract_fallback_receptors_are_geometry() {
        let mut g = gameplay();
        g.notes.clear();
        let mut out = RenderList::default();
        let mut fx = PlayfieldFx::default();
        render_playfield(&mut out, &g, 0.0, 1.0, &LaneInput::default(), &mut fx, &NoteSkin2D::fallback());
        // 8 receptoras paradas = 2 setas (borda + miolo) de 3 triângulos.
        assert_eq!(tris(&out), 8 * 2 * 3);

        out.begin(LOGICAL_HD);
        fx.layout.middlescroll = true;
        render_playfield(&mut out, &g, 0.0, 1.0, &LaneInput::default(), &mut fx, &NoteSkin2D::fallback());
        assert_eq!(tris(&out), 4 * 2 * 3, "middlescroll esconde o oponente");
    }

    /// O recorte da receptora parada no atlas oficial não é simétrico: nota e sustain seguem o desenho dela, não o quadro.
    #[test]
    fn notes_and_holds_line_up_with_the_drawn_receptor() {
        // Medidas do `noteStrumline` oficial (v0.8), uma direção por linha.
        let strums = r#"<TextureAtlas>
          <SubTexture name="staticLeft0001" x="0" y="0" width="154" height="157" frameX="-37" frameY="-38" frameWidth="232" frameHeight="236"/>
          <SubTexture name="staticDown0001" x="0" y="0" width="157" height="154" frameX="-37" frameY="-37" frameWidth="235" frameHeight="230"/>
          <SubTexture name="staticUp0001" x="0" y="0" width="158" height="154" frameX="-38" frameY="-38" frameWidth="238" frameHeight="235"/>
          <SubTexture name="staticRight0001" x="0" y="0" width="155" height="157" frameX="-37" frameY="-40" frameWidth="233" frameHeight="236"/>
        </TextureAtlas>"#;
        let strum_tex = Tex { id: TexId(7), w: 2048.0, h: 1024.0 };
        let skin = NoteSkin2D::from_parts(
            Some((SparrowAtlas::parse(NOTES_XML).expect("xml"), NOTES_TEX)),
            Some((SparrowAtlas::parse(strums).expect("xml"), strum_tex)),
            None,
            Some(GRID_TEX),
        );
        let mid = |q: &[[f32; 2]; 4]| [(q[0][0] + q[2][0]) / 2.0, (q[0][1] + q[2][1]) / 2.0];
        // Uma nota longa por faixa do jogador, exatamente na receptora.
        let notes: Vec<String> = (0..4).map(|d| format!("[1000,{d},400]")).collect();
        let json = format!(r#"{{"song":{{"song":"x","bpm":150,"speed":1,"notes":[{{"mustHitSection":true,"lengthInSteps":16,"sectionNotes":[{}]}}]}}}}"#, notes.join(","));
        let g = Gameplay::new(&Chart::from_json_str(&json).expect("chart"));
        for (downscroll, middlescroll) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut fx = PlayfieldFx { layout: Layout { downscroll, middlescroll }, ..Default::default() };
            let mut out = RenderList::default();
            render_playfield(&mut out, &g, 1000.0, 1.0, &LaneInput::default(), &mut fx, &skin);
            let (receptors, heads, holds) = (quads(&out, strum_tex.id), quads(&out, NOTES_TEX.id), quads(&out, GRID_TEX.id));
            let receptors = &receptors[receptors.len() - 4..];
            assert_eq!((heads.len(), holds.len()), (4, 8), "cabeça, corpo e ponta por faixa");
            for (i, (r, h)) in receptors.iter().zip(&heads).enumerate() {
                let (r, h) = (mid(r), mid(h));
                assert!((r[0] - h[0]).abs() < 0.01 && (r[1] - h[1]).abs() < 0.01, "faixa {i}: nota {h:?}, receptora {r:?}");
                for part in &holds[i * 2..i * 2 + 2] {
                    assert!((mid(part)[0] - r[0]).abs() < 0.01, "faixa {i}: sustain fora do eixo da receptora");
                }
            }
            // Nota depois da receptora, no sentido do scroll, e sempre no eixo da faixa.
            out.begin(LOGICAL_HD);
            render_playfield(&mut out, &g, 500.0, 1.0, &LaneInput::default(), &mut fx, &skin);
            for (r, h) in receptors.iter().zip(quads(&out, NOTES_TEX.id)) {
                let (r, h) = (mid(r), mid(&h));
                let travel = 500.0 * SCROLL_PX_PER_MS * if downscroll { -1.0 } else { 1.0 };
                assert!((r[0] - h[0]).abs() < 0.01 && (h[1] - r[1] - travel).abs() < 0.01, "nota {h:?}, receptora {r:?}");
            }
        }
    }

    #[test]
    fn contract_note_heads_use_the_skin_centered_on_the_strum() {
        let g = gameplay();
        let mut out = RenderList::default();
        let mut fx = PlayfieldFx::default();
        render_playfield(&mut out, &g, 0.0, 1.1, &LaneInput::default(), &mut fx, &skin());
        let heads = quads(&out, NOTES_TEX.id);
        // Notas em 0, 600 e 1200 ms cabem na tela com speed 1.1 (a de 2400 ainda não).
        assert_eq!(heads.len(), 3);
        let c = |q: &[[f32; 2]; 4]| [(q[0][0] + q[2][0]) / 2.0, (q[0][1] + q[2][1]) / 2.0];
        let first = c(&heads[0]);
        assert!((first[0] - strum_x(Side::Opponent, Direction::Left)).abs() < 1e-3);
        assert!((first[1] - STRUM_Y).abs() < 1e-3);
        // Mesmo tamanho do macroquad: quadro 154×157 na escala 0,7.
        assert!(((heads[0][1][0] - heads[0][0][0]) - 154.0 * 0.7).abs() < 1e-3);
    }

    #[test]
    fn contract_hold_body_and_end_follow_scroll_direction() {
        let g = gameplay();
        let (song_ms, speed) = (2000.0, 1.0);
        let mut out = RenderList::default();
        let mut fx = PlayfieldFx::default();
        render_playfield(&mut out, &g, song_ms, speed, &LaneInput::default(), &mut fx, &skin());
        let parts = quads(&out, GRID_TEX.id);
        assert_eq!(parts.len(), 2, "corpo + ponta do sustain de 2400 ms");
        let px = SCROLL_PX_PER_MS * speed as f32;
        let head = STRUM_Y + (2400.0 - song_ms as f32) * px;
        let tail = STRUM_Y + (2400.0 + 450.0 - song_ms as f32) * px;
        let end_h = 200.0 * crate::noteskin::NOTE_SCALE;
        let (body, end) = (parts[0], parts[1]);
        // `SustainTrail`: metade da ponta antes do fim do sustain, e ela passa dele até o corte em 90% da altura.
        assert!((body[0][1] - head).abs() < 1e-3 && (body[3][1] - (tail - end_h * 0.5)).abs() < 1e-3);
        assert!((end[0][1] - body[3][1]).abs() < 1e-3 && (end[3][1] - (tail + end_h * 0.4)).abs() < 1e-2);

        out.begin(LOGICAL_HD);
        fx.layout.downscroll = true;
        render_playfield(&mut out, &g, song_ms, speed, &LaneInput::default(), &mut fx, &skin());
        let parts = quads(&out, GRID_TEX.id);
        assert_eq!(parts.len(), 2);
        // Downscroll: peça espelhada (flip_y), o canto do topo do recorte fica embaixo.
        assert!(parts[0][0][1] > parts[0][3][1]);
        // E a ponta passa do fim do sustain para cima, na mesma medida.
        let tail = VIRTUAL_H - STRUM_Y - (2400.0 + 450.0 - song_ms as f32) * px;
        assert!((parts[1][3][1] - (tail - end_h * 0.4)).abs() < 1e-2);
    }

    #[test]
    fn contract_hud_text_bar_and_countdown() {
        let g = gameplay();
        let mut out = RenderList::default();
        let mut fx = PlayfieldFx::default();
        let frame = HudFrame {
            gameplay: &g,
            song_ms: -1000.0,
            speed: 1.0,
            input: &LaneInput::default(),
            skin: &NoteSkin2D::fallback(),
            icons: None,
            crochet_ms: 600.0,
            hud_zoom: 1.03,
            hud_angle: 0.0,
            debug: None,
        };
        render_gameplay_hud(&mut out, &Mono, &frame, &mut fx);
        let cmds = out.cmds();
        assert!(matches!(cmds.first(), Some(RenderCmd::SetView(v)) if (v.zoom - 1.03).abs() < 1e-6));
        assert!(matches!(cmds.last(), Some(RenderCmd::SetView(v)) if *v == View::screen(LOGICAL_HD)));
        let count = |want: &str| {
            cmds.iter()
                .filter(|c| matches!(c, RenderCmd::Text { start, len, .. } if out.text_of(*start, *len) == want))
                .count()
        };
        // Sombra + 8 contornos + preenchimento + "negrito".
        assert_eq!(count("Score: 0 | Misses: 0 | Accuracy: 100.00%"), 11);
        assert_eq!(count("Set"), 11, "1000 ms antes com beat de 600 ms = \"Set\"");
        assert_eq!(countdown_text(10.0, 600.0), None);
    }

    #[test]
    fn contract_popup_and_miss_flash() {
        let mut stats = Stats::default();
        for _ in 0..12 {
            stats.register_hit(Judgement::Sick);
        }
        let mut fx = PlayfieldFx::default();
        fx.on_event(&GameEvent::PlayerHit { direction: Direction::Up, judgement: Judgement::Sick, diff_ms: 0.0 });
        fx.on_event(&GameEvent::PlayerMiss { direction: Direction::Up });
        let mut out = RenderList::default();
        render_hud(&mut out, &Mono, &stats, &mut fx, None);
        let texts: Vec<&str> = out
            .cmds()
            .iter()
            .filter_map(|c| match c {
                RenderCmd::Text { start, len, .. } => Some(out.text_of(*start, *len)),
                _ => None,
            })
            .collect();
        assert!(texts.contains(&"Sick!!") && texts.contains(&"012"));
        // Flash do miss = retângulo da tela inteira por último.
        assert!(matches!(out.cmds().last(), Some(RenderCmd::Quad { pos, .. }) if pos[2] == [VIRTUAL_W, VIRTUAL_H]));
        fx.reduce_flashing = true;
        out.begin(LOGICAL_HD);
        render_hud(&mut out, &Mono, &stats, &mut fx, None);
        assert!(!matches!(out.cmds().last(), Some(RenderCmd::Quad { pos, .. }) if pos[2] == [VIRTUAL_W, VIRTUAL_H]));
    }

}
