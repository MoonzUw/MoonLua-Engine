//! Entrada unificada: teclado + gamepad + touch viram `ActionSet` + `TouchFrame`.
//! O host mapeia suas teclas/botões para `Action` e chama `InputTracker::feed` 1×/frame.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Action {
    Up = 0,
    Down,
    Left,
    Right,
    Accept,
    Back,
    /// Q / LB — filtro anterior (Freeplay).
    FilterPrev,
    /// E / RB — próximo filtro (Freeplay).
    FilterNext,
    /// F — favoritar.
    Favorite,
    /// Tab — volta ao Character Select (Freeplay).
    CharSelect,
    /// Delete — apagar (menu de mods).
    Remove,
}

impl Action {
    #[inline] pub const fn bit(self) -> u16 { 1 << (self as u8) }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct ActionSet(pub u16);

impl ActionSet {
    pub const EMPTY: Self = Self(0);
    #[inline] pub fn has(self, a: Action) -> bool { self.0 & a.bit() != 0 }
    #[inline] pub fn with(self, a: Action) -> Self { Self(self.0 | a.bit()) }
    #[inline] pub fn without(self, a: Action) -> Self { Self(self.0 & !a.bit()) }
    #[inline] pub fn set(&mut self, a: Action, on: bool) { *self = if on { self.with(a) } else { self.without(a) } }
}

/// Estado do ponteiro (dedo/mouse) no espaço lógico 1280×720.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct TouchFrame {
    pub down: bool,
    pub just_pressed: bool,
    pub just_released: bool,
    pub x: f32,
    pub y: f32,
    /// Deslocamento desde o frame anterior (só enquanto `down`).
    pub dx: f32,
    pub dy: f32,
    /// Velocidade vertical suavizada, px/s.
    pub vy: f32,
    /// Posição onde o toque começou.
    pub start_x: f32,
    pub start_y: f32,
    /// Distância total percorrida desde o início do toque (distingue tap de drag).
    pub travelled: f32,
}

impl TouchFrame {
    /// Soltou sem ter arrastado => toque.
    #[inline] pub fn is_tap(&self) -> bool { self.just_released && self.travelled < 14.0 }
}

#[derive(Clone, Copy, Default, Debug)]
pub struct InputFrame {
    pub pressed: ActionSet,
    pub held: ActionSet,
    pub released: ActionSet,
    pub touch: TouchFrame,
    /// Roda do mouse (positivo = descer a lista).
    pub wheel: f32,
}

impl InputFrame {
    #[inline] pub fn pressed(&self, a: Action) -> bool { self.pressed.has(a) }
    #[inline] pub fn held(&self, a: Action) -> bool { self.held.has(a) }
}

/// Calcula bordas (pressed/released) e cinemática do toque.
#[derive(Default)]
pub struct InputTracker {
    prev: ActionSet,
    touch_prev_down: bool,
    prev_x: f32,
    prev_y: f32,
    start_x: f32,
    start_y: f32,
    travelled: f32,
    vy: f32,
}

impl InputTracker {
    /// `held`: todas as ações atualmente seguradas (teclado ∪ gamepad ∪ botões virtuais).
    /// `pointer`: `(down, x, y)` em coordenadas lógicas.
    pub fn feed(&mut self, dt: f32, held: ActionSet, pointer: (bool, f32, f32), wheel: f32) -> InputFrame {
        let pressed = ActionSet(held.0 & !self.prev.0);
        let released = ActionSet(self.prev.0 & !held.0);
        self.prev = held;

        let (down, x, y) = pointer;
        let just_pressed = down && !self.touch_prev_down;
        let just_released = !down && self.touch_prev_down;
        let (mut dx, mut dy) = (0.0, 0.0);
        if just_pressed {
            self.start_x = x;
            self.start_y = y;
            self.travelled = 0.0;
            self.vy = 0.0;
        } else if down {
            dx = x - self.prev_x;
            dy = y - self.prev_y;
            self.travelled += dx.abs() + dy.abs();
            if dt > 0.0 {
                let inst = dy / dt;
                // EMA: ~60 ms de memória, resistente a frames irregulares.
                let a = (dt / 0.06).min(1.0);
                self.vy += (inst - self.vy) * a;
            }
        }
        let vy = if down || just_released { self.vy } else { 0.0 };
        self.prev_x = x;
        self.prev_y = y;
        self.touch_prev_down = down;

        InputFrame {
            pressed,
            held,
            released,
            touch: TouchFrame {
                down,
                just_pressed,
                just_released,
                x,
                y,
                dx,
                dy,
                vy,
                start_x: self.start_x,
                start_y: self.start_y,
                travelled: self.travelled,
            },
            wheel,
        }
    }
}
