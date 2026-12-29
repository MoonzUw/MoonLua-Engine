//! Cenário que os scripts Lua da Psych montam: `makeLuaSprite`, `addLuaSprite`, `makeLuaText`, `doTween*`...
//!
//! Os scripts da música rodam uma vez ao carregar, na mesma caixa fechada dos que rodam na partida, com a música passada
//! adiante: `onCreate`, os eventos do chart, cada step e beat, timers e tweens. O que eles criam vira prop, e o que mudam vira
//! uma mudança com hora marcada ([`Cue`]), que só depende do tempo da música. `onUpdate` não é passado adiante. O que não
//! couber nisso é ignorado, como antes.

use crate::screen_fx::{Cover, ScreenFx};
use super::{event_name, event_values, lua_str, LuaLimits, LuaScripts, SongGlobals, Vm, MAX_PRINTS};
use crate::chart::Chart;
use crate::gfx::Blend;
use crate::rhythm::Conductor;
use crate::scene::Ease;
use crate::stage_setup::{Aim, Art, Change, Cue, Repeat, SetupAnim, SetupProp, SetupText, SetupVideo, StageSetup, Swap, GIRLFRIEND, OPPONENT, PLAYER};
use mlua::{Value, Variadic};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Antes de tudo: o que o script muda ao montar o cenário.
pub const BEFORE_MS: f64 = -1e7;
/// Quanto a imagem no lugar de um vídeo fica.
const STILL_MS: f64 = 5000.0;
const VIDEO_TAG: &str = "startVideo";
const MAX_OBJECTS: usize = 1500;
const MAX_CUES: usize = 8000;
/// Trocas de personagem guardadas.
const MAX_SWAPS: usize = 512;
/// Tempo de carga que um mod pode gastar aqui. Folgado: parar no meio deixa a música sem os atos seguintes, e uma máquina ocupada
/// passava de 1,5 s numa música de oito minutos.
const BUDGET: Duration = Duration::from_secs(8);
/// `z` dos que ficam na frente dos personagens. Os de trás têm 0.
pub const FRONT: i32 = 1;

struct Obj {
    prop: SetupProp,
    /// Tamanho sem escala.
    size: [f32; 2],
    corner: [f32; 2],
    /// Escala em volta do meio: `scaleObject(..., false)`.
    centered: bool,
    added: bool,
    visible: bool,
    alpha: f32,
    front: bool,
    /// Lugar na fila de quem fica atrás dos personagens.
    order: f64,
}

impl Obj {
    fn shown(&self) -> f32 {
        if self.added && self.visible { self.alpha.clamp(0.0, 1.0) } else { 0.0 }
    }

    /// Canto do desenho, já com a escala.
    fn drawn(&self) -> [f32; 2] {
        std::array::from_fn(|i| self.corner[i] + if self.centered { self.size[i] * (1.0 - self.prop.scale[i]) / 2.0 } else { 0.0 })
    }
}

enum Later {
    Timer { vm: usize, tag: String, period: f64, loops: u32, left: u32 },
    Tween(String),
    /// Um vídeo que acabou.
    Gone(usize),
}

struct Board {
    art: Rc<dyn Art>,
    objects: Vec<Obj>,
    tags: HashMap<String, usize>,
    cues: Vec<Cue>,
    zoom: Option<f32>,
    /// `None` = a música ainda não começou: mudar um sprite muda como ele nasce.
    now: Option<f64>,
    adds: f64,
    later: Vec<(f64, Later)>,
    triggered: Vec<(String, String, String)>,
    swaps: Vec<Swap>,
    /// Onde um script prendeu a câmera por último.
    camera: [f32; 2],
    /// `alpha` e `visible` de quem não é sprite do script: os três personagens e o HUD. Um não apaga o outro.
    looks: [(f32, bool); 4],
    /// `setOnLuas`: o que um script contou aos outros.
    told: Vec<(String, Told)>,
    /// Shader de cada câmera.
    shaders: Vec<(String, ScreenFx)>,
}

/// Um valor que passa de uma VM para outra.
#[derive(Clone)]
enum Told {
    Nothing,
    Bool(bool),
    Number(f64),
    Text(String),
}

impl Told {
    fn of(v: Option<&Value>) -> Self {
        match v {
            Some(Value::Boolean(b)) => Self::Bool(*b),
            Some(Value::Integer(i)) => Self::Number(*i as f64),
            Some(Value::Number(n)) => Self::Number(*n),
            Some(Value::String(s)) => Self::Text(s.to_string_lossy()),
            _ => Self::Nothing,
        }
    }
}

/// Vaga do HUD em [`Board::looks`].
const HUD: usize = 3;

/// `'FF8800'`, `'0xFFFF8800'`, `'#FF8800'` ou um número.
fn color(v: &Value) -> Option<[u8; 3]> {
    let n = match v {
        Value::Integer(i) => *i as u32,
        Value::Number(n) => *n as i64 as u32,
        v => {
            let s = lua_str(v).trim().trim_start_matches("0x").trim_start_matches('#').to_owned();
            match s.to_ascii_lowercase().as_str() {
                "white" => 0xFF_FFFF,
                "black" => 0,
                "red" => 0xFF_0000,
                "yellow" => 0xFF_FF00,
                "blue" => 0x00_00FF,
                _ => u32::from_str_radix(&s, 16).ok()?,
            }
        }
    };
    Some([(n >> 16) as u8, (n >> 8) as u8, n as u8])
}

fn num(v: Option<&Value>) -> Option<f32> {
    let n = match v? {
        Value::Integer(i) => *i as f64,
        Value::Number(n) => *n,
        Value::String(s) => s.to_string_lossy().trim().parse().ok()?,
        _ => return None,
    };
    (n.is_finite() && n.abs() < 1e7).then_some(n as f32)
}

fn yes(v: Option<&Value>) -> Option<bool> {
    match v? {
        Value::Boolean(b) => Some(*b),
        Value::String(s) => Some(s.to_string_lossy() == "true"),
        Value::Nil => None,
        v => num(Some(v)).map(|n| n != 0.0),
    }
}

/// O shader da câmera do HUD cobre também o HUD; o da `camGame`, só o mundo.
fn cover_of(camera: &str) -> Cover {
    if on_screen(camera) { Cover::All } else { Cover::World }
}

fn on_screen(camera: &str) -> bool {
    matches!(camera.to_ascii_lowercase().as_str(), "hud" | "camhud" | "other" | "camother")
}

type Args = Variadic<Value>;

fn text_of(a: &Args, i: usize) -> String {
    a.get(i).filter(|v| !v.is_nil()).map(lua_str).unwrap_or_default()
}

impl Board {
    fn find(&self, a: &Args) -> Option<usize> {
        self.tags.get(&text_of(a, 0)).copied()
    }

    fn put(&mut self, tag: String, prop: SetupProp, size: [f32; 2], corner: [f32; 2]) {
        if self.objects.len() >= MAX_OBJECTS || tag.is_empty() {
            return;
        }
        // Outro com a mesma etiqueta: o primeiro sai de cena.
        if let Some(old) = self.tags.get(&tag).copied() {
            self.change(old, |o| o.added = false);
        }
        self.objects.push(Obj { prop, size, corner, centered: false, added: false, visible: true, alpha: 1.0, front: false, order: 0.0 });
        self.tags.insert(tag, self.objects.len() - 1);
    }

    /// `camHUD`, `camGame` e os personagens não são sprites do script, mas ele muda a opacidade deles. Antes da música, vale
    /// desde o começo. `false` = `target` não é um deles.
    fn fade_target(&mut self, target: &str, alpha: f32, seconds: f32, ease: Ease) -> bool {
        let alpha = alpha.clamp(0.0, 1.0);
        if let Some(i) = Self::look_of(target) {
            self.looks[i].0 = alpha;
            if self.looks[i].1 {
                self.always(seconds, ease, Self::look(i, alpha));
            }
            return true;
        }
        let change = match target {
            // O mundo some no preto; não há meio-termo.
            "camGame" => Change::Fade { screen: false, color: [0; 3], clears: alpha > 0.5 },
            _ => return false,
        };
        self.always(seconds, ease, change);
        true
    }

    fn look_of(target: &str) -> Option<usize> {
        if target == "camHUD" { Some(HUD) } else { Self::cast_of(target) }
    }

    fn look(i: usize, alpha: f32) -> Change {
        if i == HUD { Change::Hud(alpha) } else { Change::CharAlpha(i, alpha) }
    }

    /// `visible` de quem não é sprite: some ou volta com a opacidade que tinha.
    fn show(&mut self, target: &str, on: bool) -> bool {
        let Some(i) = Self::look_of(target) else { return false };
        self.looks[i].1 = on;
        let alpha = if on { self.looks[i].0 } else { 0.0 };
        self.always(0.0, Ease::Linear, Self::look(i, alpha));
        true
    }

    /// Quem é o personagem de nome `target`.
    fn cast_of(target: &str) -> Option<usize> {
        match target.trim_end_matches("Group") {
            "boyfriend" => Some(PLAYER),
            "dad" => Some(OPPONENT),
            "gf" => Some(GIRLFRIEND),
            _ => None,
        }
    }

    /// `camFollowPos` e `camFollow` das versões antigas da Psych: a câmera presa num ponto, um eixo por vez.
    fn aim(&mut self, axis: usize, v: f32, seconds: f32, ease: Ease) {
        let now = self.now.unwrap_or(BEFORE_MS);
        self.camera[axis] = v;
        let to = Change::Camera(Some(self.camera));
        let twin = self.cues.iter_mut().rev().take(4).find(|c| c.at_ms == now && c.seconds == seconds && c.ease == ease && matches!(c.change, Change::Camera(Some(_))));
        match twin {
            Some(c) => c.change = to,
            None => self.always(seconds, ease, to),
        }
    }

    /// Um [`cue`](Self::cue) que, antes da música, vale desde o começo.
    fn always(&mut self, seconds: f32, ease: Ease, change: Change) {
        let now = self.now;
        self.now = now.or(Some(BEFORE_MS));
        self.cue(seconds, ease, change);
        self.now = now;
    }

    /// `makeVideoSprite(etiqueta, vídeo, x, y, câmera)`. Sem o arquivo ou sem como tocá-lo, a imagem de mesmo nome
    /// ([`crate::video::still_of`]); sem ela, nada tapa a cena.
    fn video(&mut self, tag: String, name: &str, corner: [f32; 2], screen: bool, looped: bool) {
        let start_ms = self.now.unwrap_or(0.0);
        let mut length = None;
        let prop = match crate::video::clip_or_still(name) {
            Some(crate::video::Shown::Clip(file, size)) => {
                length = crate::video::length_ms(&file).filter(|_| !looped);
                (SetupProp { video: Some(SetupVideo { file, size, start_ms, looped }), screen, ..SetupProp::blank() }, size)
            }
            Some(crate::video::Shown::Still(image, size)) => (SetupProp { image, screen, ..SetupProp::blank() }, size),
            None => return,
        };
        self.put(tag.clone(), prop.0, prop.1, corner);
        let Some(i) = self.tags.get(&tag).copied() else { return };
        // O `makeVideoSprite` que os mods trazem em HScript já o põe em cena e o guarda como `<etiqueta>_video`.
        self.change(i, |o| (o.added, o.front) = (true, true));
        self.tags.insert(format!("{tag}_video"), i);
        // Acabou, sai de cena. Imagem parada: um tempo de cutscene.
        if !looped {
            self.later.push((start_ms + length.unwrap_or(STILL_MS), Later::Gone(i)));
        }
    }

    fn cue(&mut self, seconds: f32, ease: Ease, change: Change) {
        let Some(at_ms) = self.now.filter(|_| self.cues.len() < MAX_CUES) else { return };
        self.cues.push(Cue { at_ms, seconds, ease, repeat: Repeat::Once, from: None, change });
    }

    /// Muda `i` na hora.
    fn change(&mut self, i: usize, f: impl FnOnce(&mut Obj)) {
        self.glide(i, 0.0, Ease::Linear, f);
    }

    /// Muda `i` ao longo de `seconds`. Só o que muda de verdade vira mudança.
    fn glide(&mut self, i: usize, seconds: f32, ease: Ease, f: impl FnOnce(&mut Obj)) {
        let Some(o) = self.objects.get_mut(i) else { return };
        let (alpha, pos, angle, tint, scale) = (o.shown(), o.drawn(), o.prop.angle, o.prop.color, o.prop.scale);
        f(o);
        let (a, p, g, t, s) = (o.shown(), o.drawn(), o.prop.angle, o.prop.color, o.prop.scale);
        let solid = o.prop.solid.is_some() || o.prop.text.is_some();
        if s != scale && !solid {
            // `doTweenX('a', 'sprite.scale')` e `doTweenY` juntos são uma mudança só.
            let now = self.now;
            match self.cues.iter_mut().rev().take(6).find(|c| Some(c.at_ms) == now && c.seconds == seconds && c.ease == ease && matches!(c.change, Change::PropScale(j, _) if j == i)) {
                Some(c) => c.change = Change::PropScale(i, s),
                None => self.cue(seconds, ease, Change::PropScale(i, s)),
            }
        }
        if p != pos {
            // `doTweenX` e `doTweenY` juntos são um movimento só.
            let now = self.now;
            let twin = self.cues.iter_mut().rev().take(4).find(|c| Some(c.at_ms) == now && c.seconds == seconds && c.ease == ease && matches!(c.change, Change::PropPos(j, _) if j == i));
            match twin {
                Some(c) => c.change = Change::PropPos(i, p),
                None => self.cue(seconds, ease, Change::PropPos(i, p)),
            }
        }
        if a != alpha {
            self.cue(seconds, ease, Change::PropAlpha(i, a));
        }
        if g != angle {
            self.cue(seconds, ease, Change::PropAngle(i, g));
        }
        if t != tint {
            self.cue(seconds, ease, Change::PropTint(i, t.unwrap_or([255; 3])));
        }
    }

    fn measure(&self, i: usize) -> [f32; 2] {
        let p = &self.objects[i].prop;
        if let Some((s, _)) = p.solid {
            return s;
        }
        let prefix = p.anims.first().map(|a| a.1.prefix.as_str());
        self.art.sheet(&p.image, prefix).filter(|_| prefix.is_some()).or_else(|| self.art.image(&p.image)).unwrap_or([0.0; 2])
    }

    fn add_anim(&mut self, a: &Args, fps: usize, always: bool) {
        let Some(i) = self.find(a) else { return };
        // `addAnimationByIndices(etiqueta, nome, prefixo, '0,1,2', fps)`.
        let indices = if fps == 4 { text_of(a, 3).split(',').filter_map(|n| n.trim().parse().ok()).take(1000).collect() } else { Vec::new() };
        let looped = yes(a.get(fps + 1)).unwrap_or(fps == 3 || always);
        let anim = SetupAnim { prefix: text_of(a, 2), fps: num(a.get(fps)).unwrap_or(24.0).clamp(0.0, 240.0), looped, indices };
        let o = &mut self.objects[i];
        let first = o.prop.anims.is_empty();
        o.prop.anims.retain(|x| x.0 != text_of(a, 1));
        o.prop.anims.push((text_of(a, 1), anim));
        o.prop.playing = true;
        if first {
            self.objects[i].size = self.measure(i);
        }
    }

    fn play(&mut self, a: &Args) {
        let Some(i) = self.find(a) else { return };
        let name = text_of(a, 1);
        let Some(k) = self.objects[i].prop.anims.iter().position(|x| x.0 == name) else { return };
        if self.now.is_some() {
            self.cue(0.0, Ease::Linear, Change::PropPlay(i, name, 0));
        } else {
            let anims = &mut self.objects[i].prop.anims;
            let first = anims.remove(k);
            anims.insert(0, first);
        }
    }

    fn set(&mut self, a: &Args) {
        let path = text_of(a, 0);
        let (n, b) = (num(a.get(1)), yes(a.get(1)));
        if path == "defaultCamZoom" {
            if let Some(z) = n.map(|z| z.clamp(0.05, 10.0)) {
                match self.now {
                    None => self.zoom = Some(z),
                    Some(_) => self.cue(0.0, Ease::Linear, Change::Zoom(z)),
                }
            }
            return;
        }
        // Forks da Psych: `BF_CAM_X`, `DAD_CAM_Y`, `GF_ZOOM`...
        let aim = path.split_once('_').and_then(|(who, what)| {
            let who = match who {
                "BF" => PLAYER,
                "DAD" => OPPONENT,
                "GF" => GIRLFRIEND,
                _ => return None,
            };
            Some((who, match what {
                "CAM_X" => Aim::X,
                "CAM_Y" => Aim::Y,
                "ZOOM" => Aim::Zoom,
                _ => return None,
            }))
        });
        if let (Some((who, aim)), Some(n)) = (aim, n) {
            let n = if aim == Aim::Zoom { n.clamp(0.05, 10.0) } else { n };
            return self.always(0.0, Ease::Linear, Change::Focus(who, aim, n));
        }
        if path == "isCameraOnForcedPos" {
            // Solta a câmera; quem a prende é o ponto.
            if b == Some(false) {
                self.cue(0.0, Ease::Linear, Change::Camera(None));
            }
            return;
        }
        let Some((tag, field)) = path.split_once('.') else { return };
        if let (Some(axis), Some(n)) = (camera_axis(tag, field), n) {
            return self.aim(axis, n, 0.0, Ease::Linear);
        }
        if let (Some((who, axis)), Some(n)) = (group_axis(tag, field), n) {
            return self.always(0.0, Ease::Linear, Change::Move(who, axis, n));
        }
        let Some(i) = self.tags.get(tag).copied() else {
            if let (true, Some(b)) = (field == "visible", b)
                && self.show(tag, b)
            {
                return;
            }
            let alpha = match field {
                "alpha" => n,
                "visible" => b.map(|b| f32::from(u8::from(b))),
                _ => None,
            };
            if let Some(alpha) = alpha {
                self.fade_target(tag, alpha, 0.0, Ease::Linear);
            }
            if let (Some(who), Some(c)) = (Self::cast_of(tag).filter(|_| field == "color"), a.get(1).and_then(color)) {
                self.always(0.0, Ease::Linear, Change::CharTint(who, c));
            }
            return;
        };
        let v = a.get(1).cloned().unwrap_or(Value::Nil);
        self.change(i, |o| match (field, n) {
            ("x", Some(n)) => o.corner[0] = n,
            ("y", Some(n)) => o.corner[1] = n,
            ("alpha", Some(n)) => o.alpha = n,
            ("angle", Some(n)) => o.prop.angle = n,
            ("scale.x", Some(n)) => (o.prop.scale[0], o.centered) = (n, true),
            ("scale.y", Some(n)) => (o.prop.scale[1], o.centered) = (n, true),
            ("scrollFactor.x", Some(n)) => o.prop.scroll[0] = n,
            ("scrollFactor.y", Some(n)) => o.prop.scroll[1] = n,
            ("velocity.x", Some(n)) => o.prop.velocity[0] = n,
            ("velocity.y", Some(n)) => o.prop.velocity[1] = n,
            // Da engine: a imagem se repete sem fim no eixo (o `FlxBackdrop`, que a Lua da Psych não tem).
            ("repeatX", _) => o.prop.repeat[0] = b.unwrap_or(false),
            ("repeatY", _) => o.prop.repeat[1] = b.unwrap_or(false),
            ("gapX", Some(n)) => o.prop.gap[0] = n.max(0.0),
            ("gapY", Some(n)) => o.prop.gap[1] = n.max(0.0),
            // Também da engine: o sprite é parte de um personagem, e o lugar dele conta a partir do canto dele.
            ("owner", _) => o.prop.owner = Self::cast_of(&lua_str(&v)).map(|who| crate::stage_setup::BodyPart { who, idle_only: false, leads: false, sing: Vec::new() }),
            ("ownerIdle", _) => o.prop.owner.iter_mut().for_each(|w| w.idle_only = b.unwrap_or(false)),
            ("ownerLeads", _) => o.prop.owner.iter_mut().for_each(|w| w.leads = b.unwrap_or(false)),
            ("ownerSing", _) => o.prop.owner.iter_mut().for_each(|w| w.sing = sing_path(&lua_str(&v))),
            ("color", _) => o.prop.color = color(&v),
            ("visible", _) => o.visible = b.unwrap_or(true),
            ("flipY", _) => o.prop.flip_y = b.unwrap_or(false),
            ("flipX", _) => o.prop.flip_x = b.unwrap_or(false),
            ("antialiasing", _) => o.prop.pixel = b == Some(false),
            _ => {}
        });
    }

    fn get(&self, path: &str) -> Option<f64> {
        if path == "defaultCamZoom" {
            return self.zoom.map(f64::from);
        }
        let (tag, field) = path.split_once('.')?;
        let o = self.tags.get(tag).map(|i| &self.objects[*i]);
        let Some(o) = o else { return super::at_rest(field) };
        let of = |f: &dyn Fn(&Obj) -> f32| Some(f64::from(f(o)));
        match field {
            "x" => of(&|o| o.corner[0]),
            "y" => of(&|o| o.corner[1]),
            "alpha" => of(&|o| o.alpha),
            "angle" => of(&|o| o.prop.angle),
            "width" => of(&|o| o.size[0] * o.prop.scale[0]),
            "height" => of(&|o| o.size[1] * o.prop.scale[1]),
            "scale.x" => of(&|o| o.prop.scale[0]),
            "scale.y" => of(&|o| o.prop.scale[1]),
            _ => None,
        }
    }

    /// Muda o texto. Na música, cada frase é um prop: a anterior some e a nova aparece no lugar.
    fn retext(&mut self, a: &Args, f: impl FnOnce(&mut SetupText)) {
        let Some(i) = self.find(a) else { return };
        let o = &self.objects[i];
        let Some(mut t) = o.prop.text.clone() else { return };
        f(&mut t);
        if o.prop.text.as_ref() == Some(&t) {
            return;
        }
        if self.now.is_none() {
            self.objects[i].prop.text = Some(t);
            return;
        }
        let (prop, size, corner, front, added, visible, alpha) = (SetupProp { text: Some(t), ..o.prop.clone() }, o.size, o.corner, o.front, o.added, o.visible, o.alpha);
        // Duas mudanças no mesmo instante são uma frase só: a do meio nunca apareceu.
        let before = self.objects.len();
        self.put(text_of(a, 0), prop, size, corner);
        if self.objects.len() > before {
            self.change(before, |o| (o.front, o.visible, o.alpha, o.added) = (front, visible, alpha, added));
        }
    }

    fn tween(&mut self, a: &Args, f: impl FnOnce(&mut Obj, f32)) {
        let (Some(i), Some(v)) = (self.tags.get(&text_of(a, 1)).copied(), num(a.get(2))) else { return };
        let seconds = num(a.get(3)).unwrap_or(1.0).clamp(0.0, 600.0);
        self.glide(i, seconds, Ease::parse(&text_of(a, 4), ""), |o| f(o, v));
        if let Some(now) = self.now {
            self.later.push((now + f64::from(seconds) * 1000.0, Later::Tween(text_of(a, 0))));
        }
    }

    fn tween_camera(&mut self, a: &Args, field: &str) -> bool {
        let (Some(axis), Some(v)) = (camera_axis(&text_of(a, 1), field), num(a.get(2))) else { return false };
        let seconds = num(a.get(3)).unwrap_or(1.0).clamp(0.0, 600.0);
        self.aim(axis, v, seconds, Ease::parse(&text_of(a, 4), ""));
        if let Some(now) = self.now {
            self.later.push((now + f64::from(seconds) * 1000.0, Later::Tween(text_of(a, 0))));
        }
        true
    }

    /// `doTweenX('t', 'sprite.scale', ...)`: cresce em volta do meio.
    fn tween_scale(&mut self, a: &Args, axis: usize) -> bool {
        let target = text_of(a, 1);
        let (Some(i), Some(v)) = (target.strip_suffix(".scale").and_then(|t| self.tags.get(t)).copied(), num(a.get(2))) else { return false };
        let seconds = num(a.get(3)).unwrap_or(1.0).clamp(0.0, 600.0);
        self.glide(i, seconds, Ease::parse(&text_of(a, 4), ""), |o| (o.prop.scale[axis], o.centered) = (v, true));
        if let Some(now) = self.now {
            self.later.push((now + f64::from(seconds) * 1000.0, Later::Tween(text_of(a, 0))));
        }
        true
    }

    /// `doTweenX('t', 'dadGroup', ...)`. `false` = não é o lugar de um personagem.
    fn tween_group(&mut self, a: &Args, field: &str) -> bool {
        let (Some((who, axis)), Some(v)) = (group_axis(&text_of(a, 1), field), num(a.get(2))) else { return false };
        let seconds = num(a.get(3)).unwrap_or(1.0).clamp(0.0, 600.0);
        self.always(seconds, Ease::parse(&text_of(a, 4), ""), Change::Move(who, axis, v));
        if let Some(now) = self.now {
            self.later.push((now + f64::from(seconds) * 1000.0, Later::Tween(text_of(a, 0))));
        }
        true
    }

    /// `cameraFlash(câmera, cor, segundos)` e `cameraFade(câmera, cor, segundos, forçado, sai)`.
    fn shade(&mut self, a: &Args, clears: bool) {
        let screen = on_screen(&text_of(a, 0));
        let color = a.get(1).and_then(color).unwrap_or([255; 3]);
        let seconds = num(a.get(2)).unwrap_or(1.0).clamp(0.0, 600.0);
        self.cue(seconds, Ease::Linear, Change::Fade { screen, color, clears });
    }
}

/// `'dx,dy,graus; dx,dy,graus'`. Um ponto que não se entende fica parado; um número absurdo, perto.
fn sing_path(text: &str) -> Vec<[f32; 3]> {
    const REACH: f32 = 400.0;
    let point = |p: &str| {
        let mut n = p.split(',').map(|v| v.trim().parse::<f32>().ok().filter(|v| v.is_finite()).unwrap_or(0.0).clamp(-REACH, REACH));
        std::array::from_fn(|_| n.next().unwrap_or(0.0))
    };
    text.split(';').take(64).filter(|p| !p.trim().is_empty()).map(point).collect()
}

fn camera_axis(target: &str, field: &str) -> Option<usize> {
    matches!(target, "camFollowPos" | "camFollow").then(|| ["x", "y"].iter().position(|f| *f == field)).flatten()
}

/// O lugar de um personagem: `dadGroup.x`. O `dad.x` da Psych soma a posição do JSON do personagem, que não se conhece aqui.
fn group_axis(target: &str, field: &str) -> Option<(usize, Aim)> {
    let who = match target {
        "boyfriendGroup" => PLAYER,
        "dadGroup" => OPPONENT,
        "gfGroup" => GIRLFRIEND,
        _ => return None,
    };
    Some((who, match field {
        "x" => Aim::X,
        "y" => Aim::Y,
        _ => return None,
    }))
}

/// As funções da Psych sobre o quadro, numa VM.
fn install(vm: &Vm, index: usize, board: &Rc<RefCell<Board>>) -> mlua::Result<()> {
    let globals = vm.lua.globals();
    let def = |names: &[&str], f: &'static dyn Fn(&mut Board, &Args)| -> mlua::Result<()> {
        for n in names {
            let b = board.clone();
            globals.set(
                *n,
                vm.lua.create_function(move |_, a: Args| {
                    f(&mut b.borrow_mut(), &a);
                    Ok(())
                })?,
            )?;
        }
        Ok(())
    };
    def(&["makeLuaSprite", "makeAnimatedLuaSprite"], &|b, a| {
        let prop = SetupProp { image: text_of(a, 1), ..SetupProp::blank() };
        let at = [num(a.get(2)).unwrap_or(0.0), num(a.get(3)).unwrap_or(0.0)];
        b.put(text_of(a, 0), prop, [0.0; 2], at);
        if let Some(i) = b.find(a) {
            b.objects[i].size = b.measure(i);
        }
    })?;
    def(&["makeGraphic"], &|b, a| {
        let Some(i) = b.find(a) else { return };
        let size = [num(a.get(1)).unwrap_or(256.0).max(1.0), num(a.get(2)).unwrap_or(256.0).max(1.0)];
        let o = &mut b.objects[i];
        (o.prop.solid, o.size) = (Some((size, a.get(3).and_then(color).unwrap_or([255; 3]))), size);
        o.prop.image.clear();
    })?;
    def(&["addLuaSprite", "addLuaText"], &|b, a| {
        let Some(i) = b.find(a) else { return };
        b.adds += 1.0;
        let (front, order) = (yes(a.get(1)).unwrap_or(false), b.adds);
        b.change(i, |o| {
            // `setObjectOrder` antes de entrar: vale o que ele disse.
            if o.order == 0.0 {
                (o.front, o.order) = (front, order);
            }
            o.added = true;
        });
    })?;
    def(&["removeLuaSprite", "removeLuaText"], &|b, a| {
        if let Some(i) = b.find(a) {
            b.change(i, |o| o.added = false);
            if yes(a.get(1)).unwrap_or(true) {
                b.tags.remove(&text_of(a, 0));
            }
        }
    })?;
    def(&["setScrollFactor"], &|b, a| {
        let who = match text_of(a, 0).trim_end_matches("Group") {
            "boyfriend" => Some(PLAYER),
            "dad" => Some(OPPONENT),
            "gf" => Some(GIRLFRIEND),
            _ => None,
        };
        if let (None, Some(who)) = (b.find(a), who) {
            let scroll = [num(a.get(1)).unwrap_or(1.0), num(a.get(2)).unwrap_or(1.0)];
            return b.always(0.0, Ease::Linear, Change::Scroll(who, scroll));
        }
        if let Some(i) = b.find(a) {
            b.objects[i].prop.scroll = [num(a.get(1)).unwrap_or(1.0), num(a.get(2)).unwrap_or(1.0)];
        }
    })?;
    def(&["scaleObject"], &|b, a| {
        if let Some(i) = b.find(a) {
            let (s, fit) = ([num(a.get(1)).unwrap_or(1.0), num(a.get(2)).unwrap_or(1.0)], yes(a.get(3)).unwrap_or(true));
            b.change(i, |o| (o.prop.scale, o.centered) = (s, !fit));
        }
    })?;
    def(&["setGraphicSize"], &|b, a| {
        let Some(i) = b.find(a) else { return };
        let [w, h] = b.objects[i].size;
        let (x, y) = (num(a.get(1)).unwrap_or(0.0), num(a.get(2)).unwrap_or(0.0));
        let of = |v: f32, full: f32| if full > 0.0 { v / full } else { 1.0 };
        // Um lado em zero acompanha o outro.
        let s = [if x > 0.0 { of(x, w) } else { of(y, h) }, if y > 0.0 { of(y, h) } else { of(x, w) }];
        b.change(i, |o| (o.prop.scale, o.centered) = (s, false));
    })?;
    def(&["updateHitbox"], &|b, a| {
        if let Some(i) = b.find(a) {
            b.change(i, |o| o.centered = false);
        }
    })?;
    def(&["screenCenter"], &|b, a| {
        if let Some(i) = b.find(a) {
            let axis = text_of(a, 1).to_lowercase();
            b.change(i, |o| {
                for (k, full) in [1280.0, 720.0].into_iter().enumerate() {
                    if axis.is_empty() || axis.contains(["x", "y"][k]) {
                        o.corner[k] = (full - o.size[k] * o.prop.scale[k]) / 2.0;
                    }
                }
            });
        }
    })?;
    def(&["setObjectCamera"], &|b, a| {
        if let Some(i) = b.find(a) {
            b.objects[i].prop.screen = on_screen(&text_of(a, 1));
        }
    })?;
    def(&["setBlendMode"], &|b, a| {
        if let Some(i) = b.find(a) {
            b.objects[i].prop.blend = Blend::from_name(&text_of(a, 1)).unwrap_or(Blend::Alpha);
        }
    })?;
    def(&["setObjectOrder"], &|b, a| {
        let (Some(i), Some(n)) = (b.find(a), num(a.get(1))) else { return };
        // Depois que a música começa, só quem ainda não entrou em cena escolhe o lugar.
        if b.now.is_some() && b.objects[i].added {
            return;
        }
        // Os personagens vêm logo depois de quem está atrás deles.
        let behind = b.objects.iter().enumerate().filter(|(k, o)| *k != i && o.added && !o.front).count();
        let o = &mut b.objects[i];
        (o.front, o.order) = (n as usize > behind, f64::from(n) + 0.5);
    })?;
    // Sem largura e altura a imagem é uma só, e muda antes de a música começar.
    def(&["loadGraphic"], &|b, a| {
        let Some(i) = b.find(a) else { return };
        let grid = num(a.get(2)).zip(num(a.get(3))).filter(|(w, h)| *w >= 1.0 && *h >= 1.0);
        let o = &mut b.objects[i];
        (o.prop.image, o.prop.grid) = (text_of(a, 1), grid.map(|(w, h)| [w, h]));
        b.objects[i].size = grid.map_or_else(|| b.measure(i), |(w, h)| [w, h]);
    })?;
    // `addAnimation(etiqueta, nome, quadros, fps, repete)`: os quadros da grade.
    def(&["addAnimation"], &|b, a| {
        let Some(i) = b.find(a).filter(|i| b.objects[*i].prop.grid.is_some()) else { return };
        let indices = match a.get(2) {
            Some(Value::Table(t)) => t.sequence_values::<u32>().flatten().take(1000).collect(),
            _ => text_of(a, 2).split(',').filter_map(|n| n.trim().parse().ok()).take(1000).collect(),
        };
        let anim = SetupAnim { prefix: "q".into(), fps: num(a.get(3)).unwrap_or(24.0).clamp(0.0, 240.0), looped: yes(a.get(4)).unwrap_or(false), indices };
        b.objects[i].prop.anims.push((text_of(a, 1), anim));
        b.objects[i].prop.playing = true;
    })?;
    def(&["addAnimationByPrefix", "addLuaSpriteAnimation"], &|b, a| b.add_anim(a, 3, false))?;
    def(&["addAnimationByIndices"], &|b, a| b.add_anim(a, 4, false))?;
    def(&["addAnimationByIndicesLoop"], &|b, a| b.add_anim(a, 4, true))?;
    def(&["playAnim", "objectPlayAnimation", "luaSpritePlayAnimation"], &|b, a| b.play(a))?;
    def(&["setProperty"], &|b, a| b.set(a))?;
    def(&["doTweenX"], &|b, a| if !b.tween_scale(a, 0) && !b.tween_camera(a, "x") && !b.tween_group(a, "x") { b.tween(a, |o, v| o.corner[0] = v) })?;
    def(&["doTweenY"], &|b, a| if !b.tween_scale(a, 1) && !b.tween_camera(a, "y") && !b.tween_group(a, "y") { b.tween(a, |o, v| o.corner[1] = v) })?;
    def(&["doTweenAlpha"], &|b, a| {
        let (target, seconds) = (text_of(a, 1), num(a.get(3)).unwrap_or(1.0).clamp(0.0, 600.0));
        let known = b.tags.contains_key(&target);
        let Some(v) = num(a.get(2)).filter(|_| !known) else { return b.tween(a, |o, v| o.alpha = v) };
        if b.fade_target(&target, v, seconds, Ease::parse(&text_of(a, 4), ""))
            && let Some(now) = b.now
        {
            b.later.push((now + f64::from(seconds) * 1000.0, Later::Tween(text_of(a, 0))));
        }
    })?;
    def(&["makeVideoSprite"], &|b, a| {
        let at = [num(a.get(2)).unwrap_or(0.0), num(a.get(3)).unwrap_or(0.0)];
        b.video(text_of(a, 0), &text_of(a, 1), at, on_screen(&text_of(a, 4)), yes(a.get(5)).unwrap_or(false));
    })?;
    // `startVideo(vídeo, pode pular, no meio da música, repete)`: só o do meio da música passa por cima da cena.
    def(&["startVideo"], &|b, a| {
        if b.now.is_none() {
            return;
        }
        b.video(VIDEO_TAG.into(), &text_of(a, 0), [0.0; 2], true, yes(a.get(3)).unwrap_or(false));
        if let Some(i) = b.tags.get(VIDEO_TAG).copied() {
            let [w, h] = b.objects[i].size;
            let s = (1280.0 / w.max(1.0)).min(720.0 / h.max(1.0));
            b.change(i, |o| (o.prop.scale, o.corner, o.added, o.front) = ([s; 2], [(1280.0 - w * s) / 2.0, (720.0 - h * s) / 2.0], true, true));
        }
    })?;
    def(&["doTweenZoom"], &|b, a| {
        let (camera, seconds) = (text_of(a, 1).to_lowercase(), num(a.get(3)).unwrap_or(1.0).clamp(0.0, 600.0));
        if let Some(z) = num(a.get(2)).filter(|_| camera == "camgame" || camera == "game") {
            b.cue(seconds, Ease::parse(&text_of(a, 4), ""), Change::Zoom(z.clamp(0.05, 10.0)));
        }
    })?;
    def(&["doTweenColor"], &|b, a| {
        let Some(c) = a.get(2).and_then(color) else { return };
        let (target, seconds, ease) = (text_of(a, 1), num(a.get(3)).unwrap_or(1.0).clamp(0.0, 600.0), Ease::parse(&text_of(a, 4), ""));
        match (b.tags.get(&target).copied(), Board::cast_of(&target)) {
            (Some(i), _) => b.glide(i, seconds, ease, |o| o.prop.color = Some(c)),
            (None, Some(who)) => b.always(seconds, ease, Change::CharTint(who, c)),
            _ => return,
        }
        if let Some(now) = b.now {
            b.later.push((now + f64::from(seconds) * 1000.0, Later::Tween(text_of(a, 0))));
        }
    })?;
    def(&["doTweenAngle"], &|b, a| b.tween(a, |o, v| o.prop.angle = v))?;
    def(&["cameraFlash"], &|b, a| b.shade(a, true))?;
    def(&["cameraFade"], &|b, a| {
        let back = yes(a.get(4)).unwrap_or(false);
        b.shade(a, back);
    })?;
    def(&["makeLuaText"], &|b, a| {
        let text = SetupText { text: text_of(a, 1), size: 16.0, font: String::new(), border: None, color: [255; 3], width: num(a.get(2)).unwrap_or(0.0).max(0.0), centered: true, typing: 0.0, since_ms: 0.0 };
        let prop = SetupProp { text: Some(text), screen: true, ..SetupProp::blank() };
        b.put(text_of(a, 0), prop, [num(a.get(2)).unwrap_or(0.0), 16.0], [num(a.get(3)).unwrap_or(0.0), num(a.get(4)).unwrap_or(0.0)]);
    })?;
    def(&["setTextString"], &|b, a| b.retext(a, |t| t.text = text_of(a, 1)))?;
    def(&["setTextSize"], &|b, a| b.retext(a, |t| t.size = num(a.get(1)).unwrap_or(16.0).clamp(4.0, 400.0)))?;
    def(&["setTextWidth"], &|b, a| b.retext(a, |t| t.width = num(a.get(1)).unwrap_or(0.0).max(0.0)))?;
    def(&["setTextColor"], &|b, a| b.retext(a, |t| t.color = a.get(1).and_then(color).unwrap_or(t.color)))?;
    def(&["setTextBorder"], &|b, a| {
        let border = num(a.get(1)).filter(|w| *w > 0.0).map(|w| (w.min(20.0), a.get(2).and_then(color).unwrap_or([0; 3])));
        b.retext(a, |t| t.border = border);
    })?;
    def(&["setTextFont"], &|b, a| b.retext(a, |t| t.font = text_of(a, 1)))?;
    // Psych: a etiqueta é a do sprite; aqui valem as câmeras, ou o nome do próprio shader.
    def(&["setSpriteShader"], &|b, a| {
        let (camera, name) = (text_of(a, 0), text_of(a, 1));
        let Some(fx) = ScreenFx::of_shader(&name).filter(|_| on_screen(&camera) || camera.eq_ignore_ascii_case("camGame") || camera.eq_ignore_ascii_case("game")) else {
            return crate::song::warn_once(format!("[shader] WARN shader=\"{name}\" alvo=\"{camera}\" ação=\"sem o efeito\""));
        };
        let target = camera.clone();
        b.shaders.push((camera, fx));
        b.always(0.0, Ease::Linear, Change::Screen(cover_of(&target), fx, fx.at_rest()));
    })?;
    def(&["removeSpriteShader"], &|b, a| {
        let camera = text_of(a, 0);
        let gone: Vec<ScreenFx> = b.shaders.iter().filter(|s| s.0 == camera).map(|s| s.1).collect();
        b.shaders.retain(|s| s.0 != camera);
        gone.into_iter().for_each(|fx| b.always(0.0, Ease::Linear, Change::Screen(cover_of(&camera), fx, 0.0)));
    })?;
    // `setShaderFloat(alvo, variável, valor, [segundos], [curva])`.
    def(&["setShaderFloat"], &|b, a| {
        let target = text_of(a, 0);
        let fx = b.shaders.iter().rev().find(|s| s.0 == target).map(|s| s.1).or_else(|| ScreenFx::of_shader(&target));
        let force = ["strength", "intensity", "amount", "force"].contains(&text_of(a, 1).to_lowercase().as_str());
        if let (Some(fx), Some(v), true) = (fx, num(a.get(2)), force) {
            // Pelo nome do shader, vale onde ele foi ligado.
            let on = b.shaders.iter().rev().find(|s| s.0 == target || s.1 == fx).map_or(target, |s| s.0.clone());
            b.always(num(a.get(3)).unwrap_or(0.0).clamp(0.0, 600.0), Ease::parse(&text_of(a, 4), ""), Change::Screen(cover_of(&on), fx, v.clamp(0.0, 1.0)));
        }
    })?;
    def(&["setOnLuas", "setOnScripts"], &|b, a| b.told.push((text_of(a, 0), Told::of(a.get(1)))))?;
    def(&["setGlobalFromScript"], &|b, a| b.told.push((text_of(a, 1), Told::of(a.get(2)))))?;
    def(&["setTextAlignment"], &|b, a| b.retext(a, |t| t.centered = text_of(a, 1).eq_ignore_ascii_case("center")))?;
    def(&["playSound", "characterPlayAnim"], &|_, _| {})?;
    let (b, script) = (board.clone(), vm.name.clone());
    globals.set(
        "triggerEvent",
        vm.lua.create_function(move |_, a: Args| {
            let mut b = b.borrow_mut();
            let (name, v1, v2) = (text_of(&a, 0), text_of(&a, 1), text_of(&a, 2));
            // A mesma ordem outra vez, sem ninguém ter mudado no meio, não diz nada de novo.
            let again = b.swaps.iter().rfind(|s| s.who == v1).is_some_and(|s| s.id == v2);
            if name == crate::scene::CHANGE_CHARACTER && b.swaps.len() < MAX_SWAPS && !again {
                let at_ms = b.now.unwrap_or(BEFORE_MS);
                b.swaps.push(Swap { who: v1.clone(), id: v2.clone(), at_ms, script: script.clone() });
            }
            if b.triggered.len() < 64 {
                b.triggered.push((name, v1, v2));
            }
            Ok(())
        })?,
    )?;
    let b = board.clone();
    globals.set(
        "runTimer",
        vm.lua.create_function(move |_, a: Args| {
            let mut b = b.borrow_mut();
            let period = f64::from(num(a.get(1)).unwrap_or(1.0).max(0.0)) * 1000.0;
            let loops = num(a.get(2)).unwrap_or(1.0).max(0.0) as u32;
            let (tag, at) = (text_of(&a, 0), b.now.unwrap_or(0.0) + period);
            b.later.retain(|(_, l)| !matches!(l, Later::Timer { vm, tag: t, .. } if *vm == index && *t == tag));
            if b.later.len() < 512 {
                b.later.push((at, Later::Timer { vm: index, tag, period: period.max(10.0), loops, left: loops }));
            }
            Ok(())
        })?,
    )?;
    let b = board.clone();
    globals.set(
        "cancelTimer",
        vm.lua.create_function(move |_, tag: Option<String>| {
            let tag = tag.unwrap_or_default();
            b.borrow_mut().later.retain(|(_, l)| !matches!(l, Later::Timer { vm, tag: t, .. } if *vm == index && *t == tag));
            Ok(())
        })?,
    )?;
    let b = board.clone();
    globals.set("getProperty", vm.lua.create_function(move |_, p: Option<String>| Ok(p.and_then(|p| if p == "health" { Some(1.0) } else { b.borrow().get(&p) })))?)?;
    for name in ["luaSpriteExists", "luaTextExists"] {
        let b = board.clone();
        globals.set(name, vm.lua.create_function(move |_, t: Option<String>| Ok(t.is_some_and(|t| b.borrow().tags.contains_key(&t))))?)?;
    }
    Ok(())
}

/// O que os scripts Lua da música montam e mudam. `None` = nada que apareça.
pub fn record(chart: &Chart, stage_hooks: &[PathBuf]) -> Option<StageSetup> {
    let sources: Vec<(String, String)> = LuaScripts::discover(chart, stage_hooks).iter().filter_map(|p| super::read_script(p)).collect();
    // Só vale o trabalho se alguém cria um sprite ou um texto.
    let draws = sources.iter().any(|(_, s)| ["LuaSprite", "LuaText", "VideoSprite", "startVideo", "cameraFade", "camHUD", "camGame", "_CAM_X", "_ZOOM", "Group.", "Group'", crate::scene::CHANGE_CHARACTER].iter().any(|f| s.contains(f)));
    if draws { run(chart, &sources, Rc::new(crate::stage_setup::disk_art())) } else { None }
}

/// Uma chamada em todas as VMs, e o que elas pedirem com `triggerEvent`.
fn tell(vms: &[Vm], board: &Rc<RefCell<Board>>) {
    if board.borrow().told.is_empty() {
        return;
    }
    for (k, v) in std::mem::take(&mut board.borrow_mut().told) {
        for vm in vms {
            match &v {
                Told::Nothing => vm.set(&k, Value::Nil),
                Told::Bool(b) => vm.set(&k, *b),
                Told::Number(n) => vm.set(&k, *n),
                Told::Text(t) => vm.set(&k, t.as_str()),
            }
        }
    }
}

fn each(vms: &mut [Vm], board: &Rc<RefCell<Board>>, limits: &LuaLimits, name: &str, args: impl mlua::IntoLuaMulti + Clone) {
    for i in 0..vms.len() {
        vms[i].call(name, limits.call_budget, limits.max_errors, args.clone());
        tell(vms, board);
    }
    for _ in 0..8 {
        let asked = std::mem::take(&mut board.borrow_mut().triggered);
        if asked.is_empty() {
            break;
        }
        for e in asked {
            for i in 0..vms.len() {
                vms[i].call("onEvent", limits.call_budget, limits.max_errors, e.clone());
                tell(vms, board);
            }
        }
    }
}

fn run(chart: &Chart, sources: &[(String, String)], art: Rc<dyn Art>) -> Option<StageSetup> {
    let limits = LuaLimits { max_errors: 6, ..LuaLimits::default() };
    let g = SongGlobals::of(chart);
    let board = Rc::new(RefCell::new(Board {
        art,
        objects: Vec::new(),
        tags: HashMap::new(),
        cues: Vec::new(),
        zoom: None,
        now: None,
        adds: 0.0,
        later: Vec::new(),
        triggered: Vec::new(),
        swaps: Vec::new(),
        camera: [0.0; 2],
        looks: [(1.0, true); 4],
        told: Vec::new(),
        shaders: Vec::new(),
    }));
    let mut vms: Vec<Vm> = Vec::new();
    for (name, src) in sources.iter().take(limits.max_scripts) {
        let Ok(mut vm) = Vm::new(name.clone(), &limits, &g) else { continue };
        // Os mesmos scripts rodam de novo na partida: é lá que os avisos deles saem.
        vm.quiet = true;
        vm.shared.borrow_mut().prints = MAX_PRINTS;
        if install(&vm, vms.len(), &board).is_err() {
            continue;
        }
        let chunk = format!("@{name}");
        vm.run("load", limits.create_budget, |lua| lua.load(src.trim_start_matches('\u{feff}')).set_name(chunk).set_mode(mlua::ChunkMode::Text).exec());
        vms.push(vm);
    }
    for cb in ["onCreate", "onCreatePost"] {
        for i in 0..vms.len() {
            vms[i].call(cb, limits.create_budget, limits.max_errors, ());
            tell(&vms, &board);
        }
    }
    board.borrow_mut().triggered.clear();
    // Quem já está em cena quando a música começa; o resto entra apagado.
    let first: Vec<f32> = {
        let b = &mut *board.borrow_mut();
        b.objects.iter_mut().for_each(|o| o.prop.pos = o.drawn());
        b.objects.iter().map(Obj::shown).collect()
    };
    let looks: Vec<_> = board.borrow().objects.iter().map(|o| (o.prop.angle, o.prop.color, o.prop.scale)).collect();

    let conductor = Conductor::new(chart);
    let end = chart.end_ms() + 2000.0;
    // Medir as folhas de `onCreate` não entra na conta: num disco lento, a música ficava sem as mudanças.
    let started = Instant::now();
    let at = |ms: f64| board.borrow_mut().now = Some(ms);
    at(0.0);
    let turn = |vms: &mut Vec<Vm>, i: usize| {
        let Some(s) = chart.sections.get(i) else { return };
        for vm in vms.iter() {
            vm.set("mustHitSection", s.must_hit);
            vm.set("curSection", i);
        }
        each(vms, &board, &limits, "onSectionHit", ());
    };
    // Quem canta sozinho (o oponente) canta sempre na hora: um script pode pôr outro sprite para cantar com ele.
    let duet = vms.iter().any(|vm| vm.has("opponentNoteHit"));
    let mut sung = chart.notes.iter().filter(|n| duet && n.side == crate::chart::Side::Opponent).peekable();
    turn(&mut vms, 0);
    let mut section = 1;
    each(&mut vms, &board, &limits, "onSongStart", ());
    let mut events = chart.events.iter().peekable();
    let mut step = 0i64;
    loop {
        let step_ms = conductor.ms_at_step(step as f64);
        if step_ms > end || step > 200_000 {
            break;
        }
        if started.elapsed() > BUDGET {
            crate::song::warn_once(format!("[lua] WARN: {}: os scripts são pesados demais para montar a música inteira; o cenário para de mudar em {:.0} s", chart.name, step_ms / 1000.0));
            break;
        }
        // Timers, tweens e eventos até este step, na ordem em que acontecem.
        for _ in 0..512 {
            let later = board.borrow().later.iter().enumerate().map(|(i, l)| (i, l.0)).min_by(|a, b| a.1.total_cmp(&b.1)).filter(|l| l.1 <= step_ms);
            let event = events.peek().map(|e| e.time_ms).filter(|t| *t <= step_ms);
            match (later, event) {
                (Some((i, t)), e) if e.is_none_or(|e| t < e) => {
                    at(t);
                    let (_, what) = board.borrow_mut().later.swap_remove(i);
                    match what {
                        Later::Gone(i) => board.borrow_mut().change(i, |o| o.added = false),
                        Later::Tween(tag) => each(&mut vms, &board, &limits, "onTweenCompleted", tag),
                        Later::Timer { vm, tag, period, loops, left } => {
                            let left = left.saturating_sub(1);
                            if loops == 0 || left > 0 {
                                board.borrow_mut().later.push((t + period, Later::Timer { vm, tag: tag.clone(), period, loops, left }));
                            }
                            if let Some(one) = vms.get_mut(vm..=vm) {
                                each(one, &board, &limits, "onTimerCompleted", (tag, i64::from(loops), i64::from(left)));
                            }
                        }
                    }
                }
                (_, Some(t)) => {
                    let Some(e) = events.next() else { break };
                    at(t);
                    let (v1, v2) = event_values(e);
                    each(&mut vms, &board, &limits, "onEvent", (event_name(e).to_string(), v1, v2, t));
                }
                _ => break,
            }
        }
        while let Some(n) = sung.next_if(|n| n.time_ms <= step_ms) {
            at(n.time_ms);
            each(&mut vms, &board, &limits, "opponentNoteHit", (0i64, n.direction.index() as i64, n.kind.clone().unwrap_or_default(), false));
        }
        while chart.sections.get(section).is_some_and(|s| s.start_ms <= step_ms + 1.0) {
            at(step_ms);
            turn(&mut vms, section);
            section += 1;
        }
        at(step_ms);
        vms.iter().for_each(|vm| {
            vm.set("curStep", step);
            vm.set("curBeat", step / 4);
            vm.set("songPosition", step_ms);
        });
        each(&mut vms, &board, &limits, "onStepHit", ());
        if step % 4 == 0 {
            each(&mut vms, &board, &limits, "onBeatHit", ());
        }
        step += 1;
    }

    let b = &mut *board.borrow_mut();
    // Dentro de um mesmo step, eventos e notas do oponente vêm de listas diferentes.
    b.cues.sort_by(|x, y| x.at_ms.total_cmp(&y.at_ms));
    for (i, o) in b.objects.iter_mut().enumerate() {
        match first.get(i) {
            // O estado de agora é o do fim da música: o do começo foi guardado.
            Some(a) => (o.prop.alpha, (o.prop.angle, o.prop.color, o.prop.scale)) = (*a, looks[i]),
            None => (o.prop.pos, o.prop.alpha) = (o.drawn(), 0.0),
        }
        o.prop.z = if o.front { FRONT } else { 0 };
    }
    // Fora quem nunca aparece.
    let mut appears: Vec<bool> = b.objects.iter().map(|o| o.prop.alpha > 0.0).collect();
    for c in &b.cues {
        if let Change::PropAlpha(i, a) = c.change {
            appears[i] |= a > 0.0;
        }
    }
    let mut order: Vec<usize> = (0..b.objects.len()).filter(|i| appears[*i]).collect();
    order.sort_by(|x, y| (b.objects[*x].front, b.objects[*x].order).partial_cmp(&(b.objects[*y].front, b.objects[*y].order)).unwrap_or(std::cmp::Ordering::Equal));
    let place: HashMap<usize, usize> = order.iter().enumerate().map(|(new, old)| (*old, new)).collect();
    let cues: Vec<Cue> = b.cues.drain(..).filter_map(|mut c| {
        if let Change::PropPos(i, _) | Change::PropAlpha(i, _) | Change::PropAngle(i, _) | Change::PropTint(i, _) | Change::PropScale(i, _) | Change::PropPlay(i, ..) = &mut c.change {
            *i = *place.get(i)?;
        }
        Some(c)
    }).collect();
    let swaps = std::mem::take(&mut b.swaps);
    if order.is_empty() && cues.is_empty() && swaps.is_empty() {
        return None;
    }
    let props = order.iter().map(|i| b.objects[*i].prop.clone()).collect();
    if crate::gfx::stream::debug_on() {
        eprintln!("[lua] {}: música montada em {:.0} ms", chart.name, started.elapsed().as_secs_f64() * 1000.0);
    }
    Some(StageSetup { zoom: b.zoom.unwrap_or(0.0), props, cues, swaps, ..Default::default() })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Sized;
    impl Art for Sized {
        fn image(&self, path: &str) -> Option<[f32; 2]> {
            (path != "falta").then_some([200.0, 100.0])
        }
        fn sheet(&self, _: &str, _: Option<&str>) -> Option<[f32; 2]> {
            Some([50.0, 60.0])
        }
        fn frames(&self, _: &str, _: &str) -> usize {
            4
        }
        fn character(&self, _: &str) -> Option<crate::stage_setup::CharFacts> {
            None
        }
    }

    fn play(scripts: &[&str], events: &str) -> Option<StageSetup> {
        // 100 BPM: um step a cada 150 ms.
        let json = format!(r#"{{"song":{{"song":"T","bpm":100,"events":{events},"notes":[{{"mustHitSection":true,"sectionNotes":[[0,1,0],[6000,1,0]]}}]}}}}"#);
        let chart = Chart::from_json_str(&json).expect("chart");
        let sources: Vec<_> = scripts.iter().enumerate().map(|(i, s)| (format!("s{i}.lua"), s.to_string())).collect();
        run(&chart, &sources, Rc::new(Sized))
    }

    fn cue(c: &Cue) -> (f64, f32, &Change) {
        (c.at_ms, c.seconds, &c.change)
    }

    #[test]
    fn a_stage_script_becomes_props_in_layer_order() {
        let s = play(&["function onCreate()
            makeLuaSprite('fundo', 'bg/ceu', -800, -900); scaleObject('fundo', 2, 2); setScrollFactor('fundo', 0.5, 0.5)
            makeLuaSprite('frente', 'pilar', 10, 20); scaleObject('frente', 2, 2, false)
            makeAnimatedLuaSprite('povo', 'povo', 5, 5); addAnimationByPrefix('povo', 'pula', 'Pula', 12, true)
            makeLuaSprite('tarja', '', 0, 0); makeGraphic('tarja', 1280, 80, '102030'); setObjectCamera('tarja', 'hud')
            makeLuaSprite('nunca', 'x', 0, 0)
            if not lowQuality then addLuaSprite('frente', true) end
            addLuaSprite('fundo', false); addLuaSprite('povo'); addLuaSprite('tarja', true)
            setProperty('defaultCamZoom', 0.7); setBlendMode('povo', 'add')
        end"], "[]").expect("cenário");
        let names: Vec<_> = s.props.iter().map(|p| (p.image.as_str(), p.z)).collect();
        assert_eq!(names, [("bg/ceu", 0), ("povo", 0), ("pilar", 1), ("", 1)], "quem nunca é posto em cena fica de fora");
        assert_eq!((s.props[0].pos, s.props[0].scale, s.props[0].scroll), ([-800.0, -900.0], [2.0, 2.0], [0.5, 0.5]));
        assert_eq!(s.props[2].pos, [-90.0, -30.0], "sem o updateHitbox, cresce em volta do meio");
        assert_eq!((s.props[1].anims[0].1.prefix.as_str(), s.props[1].blend), ("Pula", Blend::Additive));
        assert!(s.props[3].screen && s.props[3].solid == Some(([1280.0, 80.0], [0x10, 0x20, 0x30])));
        assert_eq!((s.zoom, s.cues.len()), (0.7, 0));
    }

    #[test]
    fn events_steps_tweens_and_timers_become_timed_changes() {
        let s = play(&[
            "function onCreate() makeLuaSprite('a', 'a', 0, 0); addLuaSprite('a'); makeLuaSprite('b', 'b', 7, 7); setProperty('b.alpha', 0); addLuaSprite('b') end
             function onStepHit() if curStep == 10 then doTweenX('t', 'a', 100, 0.3, 'quadOut'); doTweenY('u', 'a', 50, 0.3, 'quadOut') end end
             function onTweenCompleted(tag) if tag == 't' then runTimer('depois', 0.6) end end
             function onTimerCompleted(tag) setProperty('a.visible', false) end",
            "function onEvent(n, v1, v2) if n == 'Troca' then doTweenAlpha('x', v1, 1, tonumber(v2), 'linear') end end",
        ], r#"[[1000,[["Troca","b","0.5"]]],[1100,[["Outro","",""]]]]"#).expect("mudanças");
        let all: Vec<_> = s.cues.iter().map(cue).collect();
        assert_eq!(all[..2], [(1000.0, 0.5, &Change::PropAlpha(1, 1.0)), (1500.0, 0.3, &Change::PropPos(0, [100.0, 50.0]))]);
        assert!((all[2].0 - 2400.0).abs() < 0.01 && *all[2].2 == Change::PropAlpha(0, 0.0) && all.len() == 3, "0,3 s do tween e 0,6 s do timer: {all:?}");
        assert_eq!((s.props[0].pos, s.props[0].alpha, s.props[1].alpha), ([0.0, 0.0], 1.0, 0.0), "o começo não é o fim da música");
        assert_eq!(s.cues[1].ease, Ease::parse("quadOut", ""));
    }

    #[test]
    fn each_line_of_a_lyric_is_its_own_text() {
        let s = play(&["function onCreatePost() makeLuaText('l', '', screenWidth, 0, 660); addLuaText('l'); setTextSize('l', 48); setTextColor('l', 0xFFcfa92d) end
            function onEvent(n, v1) if n == 'Letra' then setTextString('l', v1) end end"], r#"[[600,[["Letra","MY WAY",""]]],[900,[["Letra","SO STAY",""]]]]"#).expect("letra");
        let texts: Vec<_> = s.props.iter().map(|p| p.text.as_ref().map(|t| (t.text.as_str(), t.size, t.color))).collect();
        assert!(texts.contains(&Some(("MY WAY", 48.0, [0xcf, 0xa9, 0x2d]))) && texts.contains(&Some(("SO STAY", 48.0, [0xcf, 0xa9, 0x2d]))), "{texts:?}");
        let at = |t: &str| s.props.iter().position(|p| p.text.as_ref().is_some_and(|x| x.text == t)).expect("texto");
        let alphas: Vec<_> = s.cues.iter().filter_map(|c| if let Change::PropAlpha(i, a) = c.change { (i == at("MY WAY")).then_some((c.at_ms, a)) } else { None }).collect();
        assert_eq!(alphas, [(600.0, 1.0), (900.0, 0.0)]);
    }

    #[test]
    fn the_hud_the_cast_and_the_camera_obey_the_script() {
        let s = play(&["function onCreate()
            setProperty('dad.alpha', 0); setProperty('DAD_CAM_X', 420); setProperty('DAD_CAM_Y', 450); setProperty('BF_ZOOM', 0.9)
            makeAnimatedLuaSprite('fogo', 'povo', 0, 0); addAnimationByIndicesLoop('fogo', 'x', 'Pula', '2, 0,1', 24); addLuaSprite('fogo')
        end
        function onEvent(n, v)
            if n == 'Some' then doTweenAlpha('h', 'camHUD', 0, 0.5, 'linear'); setProperty('boyfriend.visible', false); setProperty('camGame.alpha', 0) end
            if n == 'Zoom' then doTweenZoom('z', 'camGame', tonumber(v), 0.5, 'linear') end
        end"], r#"[[300,[["Some","",""],["Zoom","0.7",""]]]]"#).expect("cenário");
        let got: Vec<_> = s.cues.iter().map(cue).collect();
        for want in [
            (BEFORE_MS, 0.0, &Change::CharAlpha(OPPONENT, 0.0)),
            (BEFORE_MS, 0.0, &Change::Focus(OPPONENT, Aim::X, 420.0)),
            (BEFORE_MS, 0.0, &Change::Focus(OPPONENT, Aim::Y, 450.0)),
            (BEFORE_MS, 0.0, &Change::Focus(PLAYER, Aim::Zoom, 0.9)),
            (300.0, 0.5, &Change::Hud(0.0)),
            (300.0, 0.0, &Change::CharAlpha(PLAYER, 0.0)),
            (300.0, 0.0, &Change::Fade { screen: false, color: [0; 3], clears: false }),
            (300.0, 0.5, &Change::Zoom(0.7)),
        ] {
            assert!(got.contains(&want), "{want:?} em {got:?}");
        }
        let anim = &s.props[0].anims[0].1;
        assert_eq!((anim.indices.as_slice(), anim.looped), (&[2, 0, 1][..], true));
    }

    #[test]
    fn sections_rival_notes_and_other_scripts_reach_a_script() {
        let json = r#"{"song":{"song":"T","bpm":100,"notes":[{"mustHitSection":true,"sectionNotes":[[0,1,0]]},{"mustHitSection":false,"sectionNotes":[[2500,2,0]]},
            {"mustHitSection":false,"sectionNotes":[]},{"mustHitSection":true,"sectionNotes":[[9000,1,0]]}]}}"#;
        let chart = Chart::from_json_str(json).expect("chart");
        let one = "local last
            function onCreate() makeLuaSprite('a', 'a', 0, 0); addLuaSprite('a') end
            function onSectionHit() if mustHitSection ~= last then last = mustHitSection; setProperty('a.alpha', last and 0.25 or 0.5) end end
            function opponentNoteHit(id, dir) setOnLuas('quem', dir) end";
        let two = "function onCreate() makeLuaSprite('b', 'b', 0, 0); addLuaSprite('b') end
            function onStepHit() if quem == 2 then quem = nil; setProperty('b.x', 77) end end";
        let s = run(&chart, &[("um.lua".into(), one.into()), ("dois.lua".into(), two.into())], Rc::new(Sized)).expect("mudanças");
        let alphas: Vec<_> = s.cues.iter().filter_map(|c| if let Change::PropAlpha(0, a) = c.change { Some((c.at_ms.round(), a)) } else { None }).collect();
        assert!(alphas.ends_with(&[(2400.0, 0.5), (7200.0, 0.25)]), "só quando a vez troca: {alphas:?}");
        let moved: Vec<_> = s.cues.iter().filter(|c| c.change == Change::PropPos(1, [77.0, 0.0])).map(|c| c.at_ms).collect();
        assert!(moved.len() == 1 && (2500.0..2700.0).contains(&moved[0]), "{moved:?}");
    }

    #[test]
    fn visible_and_alpha_are_two_things() {
        let s = play(&["function onCreate() makeLuaSprite('a', 'a', 0, 0); setProperty('a.visible', false); addLuaSprite('a') end
        function onEvent(n)
            if n == 'Um' then setProperty('a.alpha', 0.5); setProperty('dad.visible', false); setProperty('dad.alpha', 0.4) end
            if n == 'Dois' then setProperty('a.visible', true); setProperty('dad.visible', true) end
        end"], r#"[[300,[["Um","",""]]],[600,[["Dois","",""]]]]"#).expect("mudanças");
        let last = |ms: f64, f: &dyn Fn(&Change) -> Option<f32>| s.cues.iter().filter(|c| c.at_ms <= ms).filter_map(|c| f(&c.change)).last();
        let prop = |c: &Change| if let Change::PropAlpha(0, a) = c { Some(*a) } else { None };
        let dad = |c: &Change| if let Change::CharAlpha(OPPONENT, a) = c { Some(*a) } else { None };
        assert_eq!((s.props[0].alpha, last(300.0, &prop).unwrap_or(0.0), last(600.0, &prop)), (0.0, 0.0, Some(0.5)), "escondido, a opacidade espera");
        assert_eq!((last(300.0, &dad), last(600.0, &dad)), (Some(0.0), Some(0.4)));
    }

    #[test]
    fn shaders_sizes_and_grids_come_from_the_script() {
        let s = play(&["function onCreate()
            makeLuaSprite('t', '', 0, 0); loadGraphic('t', 'titulo', 50, 25); addAnimation('t', 'abre', '3,2,1,0', 12, false); addLuaSprite('t'); playAnim('t', 'abre')
        end
        function onEvent()
            setSpriteShader('camGame', 'AngelShader'); setShaderFloat('camGame', 'strength', 0.5)
            doTweenX('g', 't.scale', 2, 1, 'linear')
            setSpriteShader('camGame', 'NuncaVi')
        end"], r#"[[300,[["Vai","",""]]]]"#).expect("mudanças");
        assert_eq!((s.props[0].image.as_str(), s.props[0].grid), ("titulo", Some([50.0, 25.0])));
        assert_eq!(s.props[0].anims[0].1.indices, [3, 2, 1, 0]);
        assert!(s.cues.iter().any(|c| matches!(c.change, Change::Screen(Cover::World, crate::screen_fx::ScreenFx::Split, v) if v > 0.0)), "{:?}", s.cues);
        assert!(s.cues.iter().any(|c| c.seconds == 1.0 && matches!(c.change, Change::PropScale(0, [x, _]) if x == 2.0)), "{:?}", s.cues);
    }

    #[test]
    fn a_script_moves_the_cast() {
        let s = play(&["function onCreate() setProperty('boyfriendGroup.y', -255) end
        function onEvent(n)
            if n == 'Sobe' then setProperty('dadGroup.y', -3950); doTweenY('t', 'boyfriendGroup', -3550, 1, 'bounceOut'); doTweenX('u', 'dadGroup', 130, 0.5, 'linear') end
        end"], r#"[[300,[["Sobe","",""]]]]"#).expect("mudanças");
        let got: Vec<_> = s.cues.iter().map(cue).collect();
        assert_eq!(got, [
            (BEFORE_MS, 0.0, &Change::Move(PLAYER, Aim::Y, -255.0)),
            (300.0, 0.0, &Change::Move(OPPONENT, Aim::Y, -3950.0)),
            (300.0, 1.0, &Change::Move(PLAYER, Aim::Y, -3550.0)),
            (300.0, 0.5, &Change::Move(OPPONENT, Aim::X, 130.0)),
        ]);
    }

    #[test]
    fn a_script_that_swaps_the_cast_is_known_before_the_song() {
        let s = play(&["function onCreate() setScrollFactor('boyfriendGroup', 0.1, 0.2) end
        function onEvent(n) if n == 'Vira' then triggerEvent('Change Character', '1', 'mxV2'); triggerEvent('Change Character', 'dad', '') end end"],
            r#"[[300,[["Vira","",""]]],[900,[["Vira","",""]]]]"#).expect("mudanças");
        let got: Vec<_> = s.swaps.iter().map(|w| (w.who.as_str(), w.id.as_str(), w.at_ms, w.script.as_str())).collect();
        assert_eq!(got, [("1", "mxV2", 300.0, "s0.lua"), ("dad", "", 300.0, "s0.lua")], "a mesma ordem repetida não conta outra vez");
        assert_eq!(s.cues.iter().map(cue).collect::<Vec<_>>(), [(BEFORE_MS, 0.0, &Change::Scroll(PLAYER, [0.1, 0.2]))]);
        // Só trocas: a cena não vira um cenário montado por script.
        let only = play(&["function onSongStart() triggerEvent('Change Character', 'gf', 'x') end"], "[]").expect("a troca");
        assert!(only.swaps.len() == 1 && only.is_idle());
    }

    #[test]
    fn broken_and_hostile_scripts_only_lose_themselves() {
        let good = "function onCreate() makeLuaSprite('a', 'a', 0, 0); addLuaSprite('a') end";
        let s = play(&["isto não é lua (", "function onCreate() while true do end end", "function onStepHit() naoExiste() end",
            "function onCreate() for i = 1, 99999 do makeLuaSprite('s' .. i, 'x', i, 0); addLuaSprite('s' .. i) end end", good], "[]").expect("o bom");
        assert!(s.props.iter().any(|p| p.image == "a") || s.props.len() == MAX_OBJECTS);
        assert!(play(&["function onCreate() setProperty('ninguem.alpha', 0); makeLuaSprite(); addLuaSprite('nada'); doTweenX() end"], "[]").is_none());
    }

    #[test]
    fn colors_change_in_time_and_start_as_they_were() {
        let s = play(&["function onCreate() makeLuaSprite('ceu', '', 0, 0); makeGraphic('ceu', 10, 10, '000000'); addLuaSprite('ceu'); setProperty('dad.color', '102030') end
            function onEvent(n) setProperty('ceu.color', '4D0000'); doTweenColor('t', 'ceu', '000000', 0.3, 'linear'); doTweenColor('u', 'boyfriend', 'black', 1, 'quadOut') end"],
            r#"[[600,[["Pisca","",""]]]]"#).expect("cores");
        let all: Vec<_> = s.cues.iter().map(cue).collect();
        assert_eq!(all, [
            (BEFORE_MS, 0.0, &Change::CharTint(OPPONENT, [0x10, 0x20, 0x30])),
            (600.0, 0.0, &Change::PropTint(0, [0x4D, 0, 0])),
            (600.0, 0.3, &Change::PropTint(0, [0; 3])),
            (600.0, 1.0, &Change::CharTint(PLAYER, [0; 3])),
        ]);
        assert_eq!(s.props[0].color, None, "a cor do fim da música não é a do começo");
    }

    #[test]
    fn the_camera_travels_to_a_point_and_is_let_go() {
        let s = play(&["function onEvent(n) if n == 'Vai' then doTweenX('x', 'camFollowPos', 200, 0.5, 'expoOut'); doTweenY('y', 'camFollowPos', 500, 0.5, 'expoOut') else setProperty('isCameraOnForcedPos', false) end end"],
            r#"[[600,[["Vai","",""]]],[1200,[["Solta","",""]]]]"#).expect("câmera");
        let all: Vec<_> = s.cues.iter().map(cue).collect();
        assert_eq!(all, [(600.0, 0.5, &Change::Camera(Some([200.0, 500.0]))), (1200.0, 0.0, &Change::Camera(None))]);
    }

    #[test]
    fn a_body_part_belongs_to_a_character() {
        let s = play(&["function onCreate() makeLuaSprite('pernas', 'p', 3, 461); setProperty('pernas.owner', 'dad'); setProperty('pernas.ownerLeads', true)
            setProperty('pernas.ownerSing', '0,0,0; -13.4,-72.75,-2.7; x,9e9'); setProperty('pernas.repeatX', true); setProperty('pernas.gapX', 800); addLuaSprite('pernas') end"], "[]").expect("pernas");
        let o = s.props[0].owner.as_ref().expect("dono");
        assert_eq!((o.who, o.leads, o.idle_only), (OPPONENT, true, false));
        assert_eq!(o.sing, [[0.0; 3], [-13.4, -72.75, -2.7], [0.0, 400.0, 0.0]], "o que não é número fica parado e o absurdo, perto");
        assert_eq!(s.props[0].gap, [800.0, 0.0]);
    }

    #[test]
    fn luck_is_the_same_every_time_and_stays_in_range() {
        let script = "function onCreate() for i = 1, 60 do makeLuaSprite('s' .. i, 'a', getRandomInt(1, 4), getRandomFloat(-20, 20)); addLuaSprite('s' .. i) end
            makeLuaSprite('b', 'b', getRandomBool(100) and 1 or 0, getRandomBool(0) and 1 or 0); addLuaSprite('b') end";
        let at = || play(&[script], "[]").expect("sorte").props.iter().map(|p| p.pos).collect::<Vec<_>>();
        let a = at();
        assert_eq!(a, at(), "a mesma cena no replay");
        let seen: std::collections::BTreeSet<i32> = a[..60].iter().map(|p| p[0] as i32).collect();
        assert_eq!(seen.into_iter().collect::<Vec<_>>(), [1, 2, 3, 4]);
        assert!(a[..60].iter().all(|p| p[1].abs() <= 20.0) && a[60] == [1.0, 0.0]);
    }
}
