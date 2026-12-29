//! Teclado, gamepad (feature `gamepad`) e ponteiro (mouse/toque) -> `InputFrame` do módulo.
//! [`InputPoller`] lê do macroquad; [`WinitInput`] (feature `wgpu-backend`) lê dos eventos do winit.
//!
//! O toque usa a emulação de mouse do macroquad (`simulate_mouse_with_touch`), que não aloca
//! (`touches()` devolve um `Vec` novo a cada chamada).

use macroquad::prelude::*;
use moonz_select::state::input::{Action, ActionSet, InputFrame, InputTracker};
#[cfg(feature = "wgpu-backend")]
use crate::mechanics::{ActionKey, Taps};
#[cfg(feature = "wgpu-backend")]
use crate::menu::TextInput;

pub struct InputPoller {
    tracker: InputTracker,
    #[cfg(feature = "gamepad")]
    pad: Pad,
}

impl Default for InputPoller {
    fn default() -> Self {
        Self::new()
    }
}

/// Teclas por ação (setas/WASD como no menu antigo).
const KEYMAP: [(Action, &[KeyCode]); 11] = [
    (Action::Up, &[KeyCode::Up, KeyCode::W]),
    (Action::Down, &[KeyCode::Down, KeyCode::S]),
    (Action::Left, &[KeyCode::Left, KeyCode::A]),
    (Action::Right, &[KeyCode::Right, KeyCode::D]),
    (Action::Accept, &[KeyCode::Enter, KeyCode::KpEnter, KeyCode::Space]),
    (Action::Back, &[KeyCode::Escape, KeyCode::Backspace]),
    (Action::FilterPrev, &[KeyCode::Q]),
    (Action::FilterNext, &[KeyCode::E]),
    (Action::Favorite, &[KeyCode::F]),
    (Action::CharSelect, &[KeyCode::Tab]),
    (Action::Remove, &[KeyCode::Delete]),
];

impl InputPoller {
    pub fn new() -> Self {
        Self {
            tracker: InputTracker::default(),
            #[cfg(feature = "gamepad")]
            pad: Pad::new(),
        }
    }

    /// Lê o estado atual (1×/frame). `dt` em segundos.
    pub fn poll(&mut self, dt: f32) -> InputFrame {
        let mut held = ActionSet::EMPTY;
        for (action, keys) in KEYMAP {
            // `is_key_pressed` também conta: um toque mais curto que 1 frame (frame lento no
            // Android/GPU fraca) ainda vira 1 frame de "segurado" e gera a borda `pressed`.
            if keys.iter().any(|k| is_key_down(*k) || is_key_pressed(*k)) {
                held.set(action, true);
            }
        }
        #[cfg(feature = "gamepad")]
        {
            held = ActionSet(held.0 | self.pad.poll().0);
        }
        // Ponteiro em coordenadas lógicas 1280×720 (a câmera virtual estica para a janela).
        let (mx, my) = mouse_position();
        let (sw, sh) = (screen_width().max(1.0), screen_height().max(1.0));
        let x = mx * (crate::render::VIRTUAL_W / sw);
        let y = my * (crate::render::VIRTUAL_H / sh);
        let down = is_mouse_button_down(MouseButton::Left);
        let wheel = -mouse_wheel().1.clamp(-1.0, 1.0);
        self.tracker.feed(dt, held, (down, x, y), wheel)
    }
}

// ---------------------------------------------------------------------------
// winit (backend wgpu, sem janela do macroquad)
// ---------------------------------------------------------------------------

/// Teclado + ponteiro lidos direto dos `WindowEvent` do winit (`--features wgpu-backend`).
/// Mesmo mapa de ações do [`InputPoller`] (por tecla **física**, como o macroquad: WASD fica
/// no mesmo lugar em qualquer layout). Estado em campos fixos: `on_event`/`poll` não alocam.
#[cfg(feature = "wgpu-backend")]
pub struct WinitInput {
    tracker: InputTracker,
    /// Ações seguradas agora.
    held: ActionSet,
    /// Ações apertadas desde o último `poll` (toque mais curto que 1 frame ainda conta).
    latched: ActionSet,
    /// Quantas teclas seguram cada ação (duas teclas da mesma ação: soltar uma não solta a ação).
    counts: [u8; 16],
    cursor: (f32, f32),
    mouse_down: bool,
    mouse_latched: bool,
    wheel: f32,
    /// Janela com foco. Sem foco o gamepad é ignorado (o gilrs lê o controle mesmo com outra janela na frente).
    focused: bool,
    /// Teclado do gameplay ([`WinitInput::poll_play`]), separado das ações dos menus.
    play: PlayKeys,
    /// Texto digitado desde o último [`WinitInput::take_text`].
    text: TextInput,
    #[cfg(feature = "gamepad")]
    pad: Pad,
}

/// Tecla do gameplay (mesmo mapa do [`crate::play::KEYS`] do macroquad, por tecla física).
#[cfg(feature = "wgpu-backend")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayKey {
    /// Faixa (índice de [`crate::chart::Direction`]).
    Lane(usize),
    /// R: reinicia.
    Restart,
    /// F1: painel de depuração.
    Debug,
    /// Enter: pausa.
    Pause,
    /// Esc ou Backspace: sai da música.
    Back,
    /// Tecla que pode ser a da esquiva ou a do ataque.
    Tap(ActionKey),
}

#[cfg(feature = "wgpu-backend")]
pub fn winit_play_key(key: winit::keyboard::KeyCode) -> Option<PlayKey> {
    use crate::chart::Direction as D;
    use winit::keyboard::KeyCode as K;
    Some(match key {
        K::KeyA | K::ArrowLeft => PlayKey::Lane(D::Left.index()),
        K::KeyS | K::ArrowDown => PlayKey::Lane(D::Down.index()),
        K::KeyW | K::ArrowUp => PlayKey::Lane(D::Up.index()),
        K::KeyD | K::ArrowRight => PlayKey::Lane(D::Right.index()),
        K::KeyR => PlayKey::Restart,
        K::F1 => PlayKey::Debug,
        K::Enter => PlayKey::Pause,
        K::Escape | K::Backspace => PlayKey::Back,
        K::Space => PlayKey::Tap(ActionKey::Space),
        K::ShiftLeft => PlayKey::Tap(ActionKey::LeftShift),
        K::ShiftRight => PlayKey::Tap(ActionKey::RightShift),
        K::ControlLeft => PlayKey::Tap(ActionKey::LeftControl),
        K::ControlRight => PlayKey::Tap(ActionKey::RightControl),
        K::KeyQ => PlayKey::Tap(ActionKey::Q),
        K::KeyE => PlayKey::Tap(ActionKey::E),
        K::KeyF => PlayKey::Tap(ActionKey::F),
        K::KeyZ => PlayKey::Tap(ActionKey::Z),
        K::KeyX => PlayKey::Tap(ActionKey::X),
        K::KeyC => PlayKey::Tap(ActionKey::C),
        K::KeyV => PlayKey::Tap(ActionKey::V),
        K::KeyJ => PlayKey::Tap(ActionKey::J),
        K::KeyK => PlayKey::Tap(ActionKey::K),
        K::KeyL => PlayKey::Tap(ActionKey::L),
        _ => return None,
    })
}

/// Estado das teclas do gameplay entre dois `poll_play` (campos fixos: não aloca).
#[cfg(feature = "wgpu-backend")]
#[derive(Clone, Copy, Debug, Default)]
struct PlayKeys {
    /// Teclas seguradas por faixa (A e seta esquerda juntas: soltar uma não solta a faixa).
    counts: [u8; 4],
    /// Faixa apertada desde o último `poll_play` (toque mais curto que 1 frame ainda conta).
    pressed: [bool; 4],
    restart: bool,
    debug: bool,
    pause: bool,
    back: bool,
    taps: Taps,
    typed: crate::gimmicks::Typed,
    /// As que os scripts dos mods podem perguntar.
    script: crate::script_keys::Taps,
}

#[cfg(feature = "wgpu-backend")]
impl PlayKeys {
    fn key(&mut self, key: PlayKey, down: bool, repeat: bool) {
        // Auto-repeat do SO não é um aperto novo (como o `is_key_pressed` do macroquad).
        let fresh = down && !repeat;
        match key {
            PlayKey::Lane(i) => {
                let Some(n) = self.counts.get_mut(i) else { return };
                if down {
                    if fresh {
                        *n = n.saturating_add(1);
                        if let Some(p) = self.pressed.get_mut(i) {
                            *p = true;
                        }
                    }
                } else {
                    *n = n.saturating_sub(1);
                }
            }
            PlayKey::Restart => self.restart |= fresh,
            PlayKey::Debug => self.debug |= fresh,
            PlayKey::Pause => self.pause |= fresh,
            PlayKey::Back => self.back |= fresh,
            PlayKey::Tap(k) if fresh => self.taps.add(k),
            PlayKey::Tap(_) => {}
        }
    }

    fn frame(&mut self) -> crate::play::KeyFrame {
        let mut lanes = crate::rhythm::LaneInput::default();
        for (i, n) in self.counts.iter().enumerate() {
            lanes.held[i] = *n > 0;
        }
        lanes.pressed = self.pressed;
        let k = crate::play::KeyFrame { lanes, restart: self.restart, toggle_debug: self.debug, pause: self.pause, back: self.back, taps: self.taps, typed: self.typed, script: self.script };
        let script = crate::script_keys::Taps { down: self.script.down, ..Default::default() };
        *self = Self { counts: self.counts, script, ..Self::default() };
        k
    }
}

#[cfg(feature = "wgpu-backend")]
impl Default for WinitInput {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(feature = "wgpu-backend")]
pub fn winit_action(key: winit::keyboard::KeyCode) -> Option<Action> {
    use winit::keyboard::KeyCode as K;
    Some(match key {
        K::ArrowUp | K::KeyW => Action::Up,
        K::ArrowDown | K::KeyS => Action::Down,
        K::ArrowLeft | K::KeyA => Action::Left,
        K::ArrowRight | K::KeyD => Action::Right,
        K::Enter | K::NumpadEnter | K::Space => Action::Accept,
        K::Escape | K::Backspace => Action::Back,
        K::KeyQ => Action::FilterPrev,
        K::KeyE => Action::FilterNext,
        K::KeyF => Action::Favorite,
        K::Tab => Action::CharSelect,
        K::Delete => Action::Remove,
        _ => return None,
    })
}

#[cfg(feature = "wgpu-backend")]
impl WinitInput {
    pub fn new() -> Self {
        Self {
            tracker: InputTracker::default(),
            held: ActionSet::EMPTY,
            latched: ActionSet::EMPTY,
            counts: [0; 16],
            cursor: (-1.0, -1.0),
            mouse_down: false,
            mouse_latched: false,
            wheel: 0.0,
            focused: true,
            play: PlayKeys::default(),
            text: TextInput::default(),
            #[cfg(feature = "gamepad")]
            pad: Pad::new(),
        }
    }

    /// Texto do frame, para os campos de busca dos menus (chame 1×/frame, mesmo sem campo aberto).
    pub fn take_text(&mut self) -> TextInput {
        std::mem::take(&mut self.text)
    }

    fn type_text(&mut self, code: winit::keyboard::KeyCode, text: &str) {
        use winit::keyboard::KeyCode as K;
        match code {
            K::Enter | K::NumpadEnter => self.text.enter = true,
            K::Escape => self.text.escape = true,
            K::Backspace => self.text.erase = true,
            _ => text.chars().for_each(|c| self.text.typed.push(c)),
        }
    }

    /// Fecha o frame do gameplay (1×/frame, junto do [`poll`](Self::poll)): faixas seguradas/apertadas, R, F1,
    /// Enter e Esc/Backspace. Os apertos valem uma vez; o que continua segurado fica para o próximo frame.
    pub fn poll_play(&mut self) -> crate::play::KeyFrame {
        self.play.frame()
    }

    /// Janela com foco? (o host não precisa consultar; útil em diagnóstico/testes).
    pub fn focused(&self) -> bool {
        self.focused
    }

    /// Alimenta com cada evento da janela (chame do `ApplicationHandler::window_event`).
    pub fn on_event(&mut self, event: &winit::event::WindowEvent) {
        use winit::event::{ElementState, MouseButton as WB, MouseScrollDelta, WindowEvent as E};
        use winit::keyboard::PhysicalKey;
        match event {
            // Sintético = o SO reenviando o estado das teclas ao ganhar/perder foco (X11/Wayland): não é um aperto
            // novo. Sem isto, voltar do jogo com Enter segurado "apertava" Enter de novo no menu.
            E::KeyboardInput { is_synthetic: true, .. } => {}
            E::KeyboardInput { event, .. } => {
                let PhysicalKey::Code(code) = event.physical_key else { return };
                let down = event.state == ElementState::Pressed;
                if let Some(action) = winit_action(code) {
                    self.key(action, down, event.repeat);
                }
                if let Some(k) = winit_play_key(code) {
                    self.play.key(k, down, event.repeat);
                }
                let own = crate::script_keys::of_winit(code);
                let s = &mut self.play.script;
                if down && !event.repeat {
                    (s.down, s.hit) = (s.down.and(own), s.hit.and(own));
                } else if !down {
                    (s.down, s.up) = (s.down.without(own), s.up.and(own));
                }
                if down {
                    if !event.repeat {
                        event.text.iter().flat_map(|t| t.chars()).for_each(|c| self.play.typed.push(c));
                    }
                    self.type_text(code, event.text.as_deref().unwrap_or_default());
                }
            }
            E::CursorMoved { position, .. } => self.cursor = (position.x as f32, position.y as f32),
            E::CursorLeft { .. } => self.mouse_down = false,
            E::MouseInput { state, button: WB::Left, .. } => {
                self.mouse_down = *state == ElementState::Pressed;
                self.mouse_latched |= self.mouse_down;
            }
            E::MouseWheel { delta, .. } => {
                let dy = match delta {
                    MouseScrollDelta::LineDelta(_, y) => *y,
                    MouseScrollDelta::PixelDelta(p) => (p.y / 40.0) as f32,
                };
                self.wheel += dy;
            }
            // Perdeu o foco: nada fica "preso" segurado (nem o latch de um toque ainda não lido).
            E::Focused(false) => {
                self.focused = false;
                self.release_all();
                self.latched = ActionSet::EMPTY;
                self.mouse_latched = false;
            }
            E::Focused(true) => self.focused = true,
            _ => {}
        }
    }

    fn key(&mut self, action: Action, pressed: bool, repeat: bool) {
        let Some(n) = self.counts.get_mut(action as usize) else { return };
        if pressed {
            // Auto-repeat do SO não conta como tecla nova (o InputTracker faz o repeat).
            if !repeat {
                *n = n.saturating_add(1);
                self.held.set(action, true);
                self.latched.set(action, true);
            }
        } else {
            *n = n.saturating_sub(1);
            if *n == 0 {
                self.held.set(action, false);
            }
        }
    }

    fn release_all(&mut self) {
        self.held = ActionSet::EMPTY;
        self.counts = [0; 16];
        self.mouse_down = false;
        // Gameplay: nada segurado nem apertado pendente (focus loss no meio da música).
        self.play = PlayKeys::default();
        self.text = TextInput::default();
    }

    /// Fecha o frame (1×/frame). `window` = tamanho físico da janela; o ponteiro é convertido
    /// para 1280×720 lógicos com o mesmo letterbox do `WgpuPainter`.
    pub fn poll(&mut self, dt: f32, window: (f32, f32)) -> InputFrame {
        let held = ActionSet(self.held.0 | self.latched.0);
        self.latched = ActionSet::EMPTY;
        // O gamepad é drenado sempre (a fila do gilrs não acumula), mas só conta com a janela em foco.
        #[cfg(feature = "gamepad")]
        let held = {
            let pad = self.pad.poll();
            if self.focused { ActionSet(held.0 | pad.0) } else { held }
        };
        let (x, y) = letterbox_to_logical(self.cursor, window);
        let down = self.mouse_down || self.mouse_latched;
        self.mouse_latched = false;
        let wheel = -self.wheel.clamp(-1.0, 1.0);
        self.wheel = 0.0;
        self.tracker.feed(dt, held, (down, x, y), wheel)
    }
}

/// Pixel da janela → coordenada lógica 1280×720 (área centrada, proporção mantida).
#[cfg(feature = "wgpu-backend")]
pub fn letterbox_to_logical(p: (f32, f32), window: (f32, f32)) -> (f32, f32) {
    let (lw, lh) = (crate::render::VIRTUAL_W, crate::render::VIRTUAL_H);
    let (fw, fh) = (window.0.max(1.0), window.1.max(1.0));
    let k = (fw / lw).min(fh / lh).max(1e-6);
    let (ox, oy) = ((fw - lw * k) * 0.5, (fh - lh * k) * 0.5);
    ((p.0 - ox) / k, (p.1 - oy) / k)
}

#[cfg(feature = "gamepad")]
struct Pad {
    gilrs: Option<gilrs::Gilrs>,
}

#[cfg(feature = "gamepad")]
impl Pad {
    fn new() -> Self {
        match gilrs::Gilrs::new() {
            Ok(g) => Self { gilrs: Some(g) },
            Err(e) => {
                eprintln!("[select] gamepad indisponível: {e}");
                Self { gilrs: None }
            }
        }
    }

    fn poll(&mut self) -> ActionSet {
        use gilrs::{Axis, Button};
        let mut set = ActionSet::EMPTY;
        let Some(g) = self.gilrs.as_mut() else { return set };
        while g.next_event().is_some() {} // drena a fila para o estado ficar atualizado
        for (_, pad) in g.gamepads() {
            let b = |btn| pad.is_pressed(btn);
            let ax = |a| pad.value(a);
            if b(Button::DPadUp) || ax(Axis::LeftStickY) > 0.5 {
                set.set(Action::Up, true);
            }
            if b(Button::DPadDown) || ax(Axis::LeftStickY) < -0.5 {
                set.set(Action::Down, true);
            }
            if b(Button::DPadLeft) || ax(Axis::LeftStickX) < -0.5 {
                set.set(Action::Left, true);
            }
            if b(Button::DPadRight) || ax(Axis::LeftStickX) > 0.5 {
                set.set(Action::Right, true);
            }
            if b(Button::South) || b(Button::Start) {
                set.set(Action::Accept, true);
            }
            if b(Button::East) {
                set.set(Action::Back, true);
            }
            if b(Button::LeftTrigger) {
                set.set(Action::FilterPrev, true);
            }
            if b(Button::RightTrigger) {
                set.set(Action::FilterNext, true);
            }
            if b(Button::North) {
                set.set(Action::Favorite, true);
            }
            if b(Button::Select) {
                set.set(Action::CharSelect, true);
            }
        }
        set
    }
}

#[cfg(all(test, feature = "wgpu-backend"))]
mod winit_tests {
    use super::*;
    use winit::keyboard::KeyCode as K;

    #[test]
    fn keymap_matches_macroquad_poller() {
        assert_eq!(winit_action(K::ArrowUp), Some(Action::Up));
        assert_eq!(winit_action(K::KeyW), Some(Action::Up));
        assert_eq!(winit_action(K::NumpadEnter), Some(Action::Accept));
        assert_eq!(winit_action(K::Backspace), Some(Action::Back));
        assert_eq!(winit_action(K::Tab), Some(Action::CharSelect));
        assert_eq!(winit_action(K::KeyZ), None);
    }

    #[test]
    fn short_tap_inside_one_frame_still_presses() {
        let mut inp = WinitInput::new();
        inp.key(Action::Accept, true, false);
        inp.key(Action::Accept, false, false);
        let f = inp.poll(1.0 / 60.0, (1280.0, 720.0));
        assert!(f.pressed(Action::Accept), "apertou e soltou no mesmo frame");
        let g = inp.poll(1.0 / 60.0, (1280.0, 720.0));
        assert!(!g.held(Action::Accept));
    }

    #[test]
    fn two_keys_same_action_and_repeat_and_focus_loss() {
        let mut inp = WinitInput::new();
        inp.key(Action::Up, true, false); // seta
        inp.key(Action::Up, true, false); // W
        inp.key(Action::Up, false, false); // solta a seta
        assert!(inp.poll(0.016, (1280.0, 720.0)).held(Action::Up), "W ainda segura");
        inp.key(Action::Up, true, true); // auto-repeat: ignorado
        inp.key(Action::Up, false, false);
        assert!(!inp.poll(0.016, (1280.0, 720.0)).held(Action::Up));
        inp.key(Action::Down, true, false);
        inp.release_all();
        let _ = inp.poll(0.016, (1280.0, 720.0)); // consome o latch
        assert!(!inp.poll(0.016, (1280.0, 720.0)).held(Action::Down), "perdeu o foco: solta tudo");
    }

    #[test]
    fn focus_loss_drops_pending_presses_and_gain_does_not_invent_them() {
        use winit::event::WindowEvent as E;
        let mut inp = WinitInput::new();
        inp.key(Action::Accept, true, false);
        inp.on_event(&E::Focused(false));
        assert!(!inp.focused());
        let f = inp.poll(0.016, (1280.0, 720.0));
        assert!(!f.pressed(Action::Accept), "aperto pendente some ao perder o foco");
        inp.on_event(&E::Focused(true));
        assert!(inp.focused());
        let g = inp.poll(0.016, (1280.0, 720.0));
        assert!(!g.held(Action::Accept) && !g.pressed(Action::Accept), "ganhar o foco não aperta nada");
    }

    #[test]
    fn typed_text_is_taken_once_and_dropped_without_focus() {
        let mut inp = WinitInput::new();
        inp.type_text(K::KeyA, "\u{e1}");
        inp.type_text(K::Space, " ");
        inp.type_text(K::Tab, "\t");
        inp.type_text(K::Backspace, "\u{8}");
        let t = inp.take_text();
        assert_eq!((t.typed.chars(), t.erase, t.enter), (&['\u{e1}', ' '][..], true, false));
        assert_eq!(inp.take_text(), TextInput::default());
        inp.type_text(K::Enter, "\r");
        inp.on_event(&winit::event::WindowEvent::Focused(false));
        assert!(!inp.take_text().enter);
    }

    #[test]
    fn play_keymap_matches_macroquad_keys() {
        assert_eq!(winit_play_key(K::KeyA), Some(PlayKey::Lane(0)));
        assert_eq!(winit_play_key(K::ArrowDown), Some(PlayKey::Lane(1)));
        assert_eq!(winit_play_key(K::KeyW), Some(PlayKey::Lane(2)));
        assert_eq!(winit_play_key(K::ArrowRight), Some(PlayKey::Lane(3)));
        assert_eq!(winit_play_key(K::KeyR), Some(PlayKey::Restart));
        assert_eq!(winit_play_key(K::F1), Some(PlayKey::Debug));
        assert_eq!(winit_play_key(K::Enter), Some(PlayKey::Pause));
        assert_eq!(winit_play_key(K::Backspace), Some(PlayKey::Back));
        // Enter do teclado numérico e espaço aceitam nos menus, mas não pausam (como no macroquad).
        assert_eq!(winit_play_key(K::NumpadEnter), None);
        assert_eq!(winit_play_key(K::Space), Some(PlayKey::Tap(ActionKey::Space)));
    }

    #[test]
    fn play_lanes_held_pressed_repeat_and_focus_loss() {
        let mut inp = WinitInput::new();
        inp.play.key(PlayKey::Lane(0), true, false); // A
        inp.play.key(PlayKey::Lane(0), true, false); // seta esquerda
        inp.play.key(PlayKey::Lane(0), false, false); // solta o A
        let f = inp.poll_play();
        assert!(f.lanes.held[0] && f.lanes.pressed[0], "seta ainda segura; o aperto conta");
        inp.play.key(PlayKey::Lane(0), true, true); // auto-repeat: não é aperto novo
        let g = inp.poll_play();
        assert!(g.lanes.held[0] && !g.lanes.pressed[0]);
        // Toque dentro de um frame: apertou e soltou antes do poll.
        inp.play.key(PlayKey::Lane(3), true, false);
        inp.play.key(PlayKey::Lane(3), false, false);
        let h = inp.poll_play();
        assert!(h.lanes.pressed[3] && !h.lanes.held[3]);
        // R/F1/Enter/Esc valem um frame só.
        inp.play.key(PlayKey::Restart, true, false);
        inp.play.key(PlayKey::Back, true, false);
        let k = inp.poll_play();
        assert!(k.restart && k.back && !k.pause && !k.toggle_debug);
        assert!(!inp.poll_play().restart);
        // Perder o foco solta tudo e descarta o aperto pendente.
        inp.play.key(PlayKey::Tap(ActionKey::Q), true, true);
        inp.play.key(PlayKey::Tap(ActionKey::Space), true, false);
        let taps = inp.poll_play().taps;
        assert!(taps.has(ActionKey::Space) && !taps.has(ActionKey::Q), "o auto-repeat não esquiva");
        assert_eq!(inp.poll_play().taps, Taps::default());
        inp.play.key(PlayKey::Pause, true, false);
        inp.on_event(&winit::event::WindowEvent::Focused(false));
        let z = inp.poll_play();
        assert!(!z.lanes.held[0] && !z.pause);
    }

    #[test]
    fn letterbox_maps_window_pixels_to_logical() {
        assert_eq!(letterbox_to_logical((640.0, 360.0), (1280.0, 720.0)), (640.0, 360.0));
        // 1920×1080: escala 1.5.
        assert_eq!(letterbox_to_logical((1920.0, 1080.0), (1920.0, 1080.0)), (1280.0, 720.0));
        // Janela larga 2000×720: faixa de 360 px de cada lado.
        assert_eq!(letterbox_to_logical((360.0, 0.0), (2000.0, 720.0)), (0.0, 0.0));
    }
}
