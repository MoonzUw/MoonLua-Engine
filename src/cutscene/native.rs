//! O que os scripts de uma cena pedem ao jogo: sprites, sons, câmera, personagens, temporizadores e o começo da música.

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use kira::sound::static_sound::{StaticSoundData, StaticSoundHandle};
use macroquad::prelude::{vec2, Vec2};

use super::eval::{map_set, text_method, Id, Kind, Machine, HOST, V};
use super::sprite::{blank_letters, blend_of, find, font_heights, BitmapFont, BitmapText, Cam, Gfx, Outline, Sprite, TextBox, H, W};
use super::{Beats, Shake, Sound};
use crate::character::Character;
use crate::chart::Direction;
use crate::color_adjust::ColorAdjust;
use crate::gfx::{Align, FontId, MOD_FONTS};
use crate::rhythm::Conductor;
use crate::scene::{Ease, Focus, PlayScene};
use crate::stage_script::Rng;
use crate::stage_setup::{GIRLFRIEND, OPPONENT, PLAYER};

pub(super) type Play<'a> = &'a mut dyn FnMut(StaticSoundData) -> Option<StaticSoundHandle>;

/// O jogo, durante uma chamada.
pub(super) struct Cx<'a> {
    pub scene: &'a mut PlayScene,
    pub play: Play<'a>,
    pub stage: &'a mut Stagehand,
}

pub(super) struct Timer {
    pub id: Id,
    pub left: f64,
    pub every: f64,
    /// Vezes que faltam; 0 = para sempre.
    pub loops: u32,
    pub then: V,
    /// A `Sequence` de que ele faz parte.
    pub of: Option<Id>,
}

pub(super) struct Tween {
    pub id: Id,
    /// De quem são os campos. `None` = `FlxTween.num`, que só chama `update`.
    pub target: Option<Id>,
    pub fields: Vec<(Rc<str>, f64, f64)>,
    pub at: f64,
    pub secs: f64,
    pub ease: Ease,
    pub update: V,
    pub then: V,
}

/// Uma cor cobrindo uma câmera, que aparece ou some.
pub(super) struct Fade {
    pub color: u32,
    pub at: f64,
    pub secs: f64,
    pub clears: bool,
    pub then: V,
    pub over: bool,
}

/// Um valor indo de um lugar a outro.
#[derive(Clone, Copy)]
pub(super) struct Glide<T> {
    pub from: T,
    pub to: T,
    pub at: f32,
    pub secs: f32,
    pub ease: Ease,
}

/// O que a cena pediu ao jogo neste quadro.
#[derive(Debug, Default, PartialEq)]
pub struct Ask {
    /// Um vídeo, e se ele é o do fim da música.
    pub video: Option<(PathBuf, bool)>,
    /// A contagem começa; `true` = sem contagem, a música já.
    pub countdown: Option<bool>,
    /// A música acabou de vez.
    pub end: bool,
}

/// Tudo o que uma cena tem fora dos objetos dos scripts.
pub(super) struct Stagehand {
    pub timers: Vec<Timer>,
    pub tweens: Vec<Tween>,
    /// Objetos de script postos em cena: o `update` deles roda por quadro.
    pub updated: Vec<Id>,
    pub play: Id,
    pub stage: Id,
    pub cams: [Id; 3],
    pub chars: [Id; 3],
    pub controls: Id,
    pub props: HashMap<usize, Id>,
    /// `(opacidade, à vista)` de cada personagem.
    pub cast: [(f64, bool); 3],
    pub hud_alpha: f64,
    /// Onde a câmera está, e indo para onde.
    pub pos: Vec2,
    pub zoom: f32,
    pub pan: Option<Glide<Vec2>>,
    pub zooming: Option<Glide<f32>>,
    pub fades: [Option<Fade>; 3],
    /// Tremor da câmera de cima: força e segundos que faltam.
    pub shake: (f32, f32),
    pub ask: Ask,
    pub rng: Rng,
    pub turn: u32,
    /// Quantos temporizadores, sequências e animações já começaram.
    pub begun: u32,
    /// Passar a fala, voltar.
    pub keys: [bool; 2],
    pub sounds: HashMap<PathBuf, Option<StaticSoundData>>,
    pub fonts: Vec<(String, PathBuf, [f32; 2], Rc<[char]>)>,
    pub difficulty: String,
    pub variation: String,
    /// As imagens do que ainda está escondido já podem ser lidas.
    pub eager: bool,
    /// O que o script vê quando roda com a música andando ([`super::live`]). `None` = numa cena.
    pub song: Option<SongClock>,
    /// `PlayStatePlaylist.isStoryMode`.
    pub story: bool,
    /// Segundos do quadro (`FlxG.elapsed`).
    pub elapsed: f64,
    /// Onde cada um estava quando a música abriu (`originalPosition`).
    pub home: [Vec2; 3],
    /// `FlxG.game`, `FlxG.sound.music`, a barra de vida e o evento que `onUpdate` recebe, sempre o mesmo.
    pub game: Id,
    pub music: Id,
    pub bar: Id,
    pub tick: Id,
    /// `filters` de cada câmera e, no fim, do jogo inteiro.
    pub filters: [V; 4],
    /// As receptoras do oponente e do jogador, e os objetos delas.
    pub strums: [Strums; 2],
    pub strumlines: [Id; 2],
    pub strum_ids: [[Id; 4]; 2],
    /// Letras já lidas dos `.fnt`.
    pub letters: HashMap<PathBuf, Option<Rc<BitmapFont>>>,
}

/// A música, para um script que roda com ela.
pub(super) struct SongClock {
    pub conductor: Conductor,
    pub ms: f64,
}

/// `STRUMLINE_X_OFFSET`, `STRUMLINE_Y_OFFSET`, o espaço de uma coluna e o meio dela, no V-Slice.
const STRUM_X: f64 = 48.0;
const STRUM_Y: f64 = 24.0;
const STRUM_STEP: f64 = 112.0;
/// Altura de uma fileira de receptoras.
const STRUM_H: f64 = 104.0;

/// Uma `Strumline`, nas medidas do V-Slice. O tamanho é um ponto (`strumlineScale`) guardado no objeto dela.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Strums {
    pub x: f64,
    pub y: f64,
    pub alpha: f64,
    pub visible: bool,
    pub cols: [Strum; 4],
}

/// Uma receptora: `x` e `y` contam a partir do lugar dela.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Strum {
    pub x: f64,
    pub y: f64,
    pub alpha: f64,
    pub angle: f64,
    pub visible: bool,
}

impl Strums {
    /// Onde a do lado `side` (0 = oponente) nasce.
    pub fn home(side: usize) -> Self {
        let rest = Strum { x: 0.0, y: 0.0, alpha: 1.0, angle: 0.0, visible: true };
        Self { x: STRUM_X + side as f64 * f64::from(W) / 2.0, y: STRUM_Y, alpha: 1.0, visible: true, cols: [rest; 4] }
    }

    /// As colunas nas medidas daqui. `center`: o meio das quatro na tela, que depende das opções; `size`: `strumlineScale`.
    pub fn lanes(&self, side: usize, center: f32, size: [f64; 2]) -> [crate::modchart::Lane; 4] {
        let home = Self::home(side);
        let middle = f64::from(W) / 2.0;
        // As do oponente nascem aqui mais perto do meio que no V-Slice: ao mudar de tamanho, vão para o canto de lá, senão as dos dois
        // lados se cobrem.
        let margin = if side == 0 { (home.x + 2.0 * STRUM_STEP - f64::from(center)).min(0.0) * ((size[0] - 1.0).abs() * 4.0).min(1.0) } else { 0.0 };
        // O que no V-Slice leva do lado até o meio da tela leva também aqui, onde as setas nascem noutro ponto.
        let k = (f64::from(center) - middle) / (home.x + 2.0 * STRUM_STEP - middle);
        std::array::from_fn(|i| {
            let c = &self.cols[i];
            let dx = (self.x - home.x) * k + i as f64 * STRUM_STEP * (size[0] - 1.0) + c.x + margin;
            crate::modchart::Lane {
                dx: sane(dx),
                dy: sane(self.y - home.y + c.y),
                alpha: if self.visible { sane(self.alpha).clamp(0.0, 1.0) } else { 0.0 },
                strum_alpha: if c.visible { sane(c.alpha).clamp(0.0, 1.0) } else { 0.0 },
                angle: sane(c.angle).to_radians(),
                size: size.map(|s| sane(s).clamp(0.0, 10.0)),
                ..Default::default()
            }
        })
    }
}

/// Os números de um `AdjustColorShader` ou `DropShadowShader` do script. Do segundo, só o ajuste de cor.
pub(super) fn adjust_of(m: &Machine, shader: &V) -> Option<ColorAdjust> {
    let id = shader.id().filter(|id| m.raw(*id, SHADER).text() == Some(ADJUST))?;
    let [brightness, hue, contrast, saturation] = ["brightness", "hue", "contrast", "saturation"].map(|k| sane(m.raw(id, k).num()));
    Some(ColorAdjust { brightness, hue, contrast, saturation })
}

/// Campo com o tipo de um shader: [`ADJUST`] ou o nome do arquivo dele.
pub(super) const SHADER: &str = "@shader";
pub(super) const ADJUST: &str = "@ajuste";
/// Primeira linha que a leitura de um `.frag` ganha, para o shader feito dele saber de que arquivo veio.
const SHADER_MARK: &str = "// @arquivo ";


/// Um texto que o script escreve, no idioma dos diálogos. O que veio de um arquivo já chega traduzido, e fica como está.
fn spoken(text: &str) -> String {
    crate::dialogue_lang::line(text).unwrap_or_else(|| text.to_owned())
}

/// Um cenário escuro ou claro demais para um número: só o que é finito passa.
fn sane(v: f64) -> f32 {
    if v.is_finite() { v as f32 } else { 0.0 }
}

fn color_of(v: &V) -> u32 {
    match v {
        // `0xAARRGGBB`. Negativo é o mesmo número com sinal.
        V::Num(n) => (*n as i64 as u32).rotate_left(8),
        V::Str(s) => crate::story::parse_hex_color(s).map_or(0x0000_00FF, crate::gfx::mq::color_u32),
        _ => 0x0000_00FF,
    }
}

/// O nome em `images/`, `sounds/`... de `'pasta/nome'`, `Paths.image('nome')` ou `'shared:nome'`.
fn bare<'a>(name: &'a str, dir: &str, ext: &str) -> &'a str {
    let name = name.rsplit(':').next().unwrap_or(name);
    name.strip_prefix(dir).unwrap_or(name).trim_end_matches(ext)
}

impl Stagehand {
    pub fn new(m: &mut Machine, scene: &PlayScene, difficulty: &str, variation: &str) -> Self {
        let cams = [Cam::World, Cam::Hud, Cam::Cutscene].map(|c| m.add(Kind::Camera(c)));
        let chars = [PLAYER, OPPONENT, GIRLFRIEND].map(|w| m.add(Kind::Char(w)));
        for &c in &chars {
            let anim = m.add(Kind::Anim(c));
            m.put(c, "animation", V::Obj(anim));
            m.put(c, "anim", V::Obj(anim));
        }
        for &c in &cams {
            let scroll = m.point(0.0, 0.0);
            m.put(c, "scroll", scroll);
        }
        let plain = |m: &mut Machine| m.add(Kind::Plain);
        let [game, music, bar] = [plain(m), plain(m), plain(m)];
        m.put(music, "time", V::Num(0.0));
        for (k, v) in [("x", 339.5), ("y", 648.0), ("width", 601.0), ("height", 19.0)] {
            m.put(bar, k, V::Num(v));
        }
        let tick = m.add(Kind::Event(false));
        let strumlines = [0, 1].map(|s| {
            let id = m.add(Kind::Strumline(s));
            let size = m.point(1.0, 1.0);
            m.put(id, "strumlineScale", size);
            id
        });
        let strum_ids = [0, 1].map(|s| [0, 1, 2, 3].map(|i| m.add(Kind::Strum(s, i))));
        Self {
            song: None,
            story: true,
            elapsed: 0.0,
            home: [PLAYER, OPPONENT, GIRLFRIEND].map(|w| match w {
                PLAYER => scene.boyfriend.pos,
                OPPONENT => scene.opponent.pos,
                _ => scene.girlfriend.as_ref().map_or(Vec2::ZERO, |g| g.pos),
            }),
            game,
            music,
            bar,
            tick,
            filters: std::array::from_fn(|_| V::Null),
            strums: [Strums::home(0), Strums::home(1)],
            strumlines,
            strum_ids,
            letters: HashMap::new(),
            timers: Vec::new(),
            tweens: Vec::new(),
            updated: Vec::new(),
            play: m.add(Kind::Play),
            stage: m.add(Kind::Stage),
            cams,
            chars,
            controls: m.add(Kind::Controls),
            props: HashMap::new(),
            cast: [(1.0, true); 3],
            hud_alpha: 1.0,
            pos: scene.camera.pos,
            zoom: scene.camera.zoom,
            pan: None,
            zooming: None,
            fades: [None, None, None],
            shake: (0.0, 0.0),
            ask: Ask::default(),
            rng: Rng::new(0x5CE7E),
            turn: 0,
            begun: 0,
            keys: [false; 2],
            sounds: HashMap::new(),
            fonts: Vec::new(),
            difficulty: difficulty.to_owned(),
            variation: variation.to_owned(),
            eager: false,
        }
    }

    pub fn timer(&mut self, id: Id, secs: f64, loops: u32, then: V, of: Option<Id>) {
        self.begun += 1;
        let secs = if secs.is_finite() { secs.max(0.0) } else { 0.0 };
        self.timers.push(Timer { id, left: secs, every: secs.max(0.001), loops, then, of });
    }

    fn fade(&mut self, cam: usize, color: u32, secs: f64, clears: bool, then: V, force: bool) {
        let busy = self.fades[cam].as_ref().is_some_and(|f| !f.over);
        if !busy || force {
            self.fades[cam] = Some(Fade { color, at: 0.0, secs: secs.max(0.000_001), clears, then, over: false });
        }
    }

    /// A vaga da fonte `name` (`x.ttf` ou só o nome dela) e as alturas dela.
    fn font(&mut self, name: &str) -> (FontId, [f32; 2], Rc<[char]>) {
        let common = (FontId::Vcr, [0.9, 1.0], Rc::default());
        let file = bare(name, "fonts/", "");
        let slot = |i: usize| FontId::Mod((MOD_FONTS - 1 - i) as u8);
        // Com a música andando, as vagas são da cena e do HUD do mod.
        let full = self.song.is_some() || self.fonts.len() >= MOD_FONTS - 1;
        if let Some(i) = self.fonts.iter().position(|f| f.0 == file) {
            return (slot(i), self.fonts[i].2, self.fonts[i].3.clone());
        }
        let lower = file.to_lowercase();
        if lower.starts_with("vcr") || full {
            return common;
        }
        let path = if [".ttf", ".otf"].iter().any(|e| lower.ends_with(e)) { find(&format!("fonts/{file}")) } else { ["ttf", "otf"].iter().find_map(|e| find(&format!("fonts/{file}.{e}"))) };
        let Some(path) = path else {
            crate::song::warn_once(format!("[cena] WARN falta=\"fonts/{file}\" ação=\"fonte da engine\""));
            return common;
        };
        let heights = font_heights(&path).unwrap_or(common.1);
        let blank: Rc<[char]> = blank_letters(&path).into();
        self.fonts.push((file.to_owned(), path, heights, blank.clone()));
        (slot(self.fonts.len() - 1), heights, blank)
    }

    fn pan_to(&mut self, to: Vec2, secs: f32, ease: Ease) {
        if !(to.x.is_finite() && to.y.is_finite()) {
            return;
        }
        self.begun += 1;
        self.pan = Some(Glide { from: self.pos, to, at: 0.0, secs, ease });
        if secs <= 0.0 {
            (self.pos, self.pan) = (to, None);
        }
    }

    fn zoom_to(&mut self, to: f32, secs: f32, ease: Ease) {
        if !(to.is_finite() && to > 0.0) {
            return;
        }
        self.begun += 1;
        self.zooming = Some(Glide { from: self.zoom, to, at: 0.0, secs, ease });
        if secs <= 0.0 {
            (self.zoom, self.zooming) = (to, None);
        }
    }
}

/// O personagem `who`, se a música tem um.
pub(super) fn actor(scene: &mut PlayScene, who: usize) -> Option<&mut Character> {
    match who {
        PLAYER => Some(&mut scene.boyfriend),
        OPPONENT => Some(&mut scene.opponent),
        _ => scene.girlfriend.as_mut(),
    }
}

fn focus_of(who: usize) -> Focus {
    match who {
        PLAYER => Focus::Player,
        OPPONENT => Focus::Opponent,
        _ => Focus::Girlfriend,
    }
}

fn unknown(what: &str, name: &str) {
    crate::song::warn_once(format!("[cena] `{what}.{name}` não tem equivalente na engine; a cena segue sem isso"));
}

impl Machine {
    pub fn sprite(&self, id: Id) -> Option<&Sprite> {
        if let Kind::Sprite(s) = &self.objs.get(id)?.kind { Some(s) } else { None }
    }

    pub fn sprite_mut(&mut self, id: Id) -> Option<&mut Sprite> {
        if let Kind::Sprite(s) = &mut self.objs.get_mut(id)?.kind { Some(s) } else { None }
    }

    pub fn sound_mut(&mut self, id: Id) -> Option<&mut Sound> {
        if let Kind::Sound(s) = &mut self.objs.get_mut(id)?.kind { Some(s) } else { None }
    }

    /// Um `FlxPoint` guardado num campo.
    pub fn pair(&self, id: Id, name: &str) -> [f64; 2] {
        self.raw(id, name).id().map_or([0.0; 2], |p| [self.raw(p, "x").num(), self.raw(p, "y").num()])
    }

    fn set_pair(&mut self, id: Id, name: &str, [x, y]: [f64; 2]) {
        if let Some(p) = self.raw(id, name).id() {
            self.put(p, "x", V::Num(x));
            self.put(p, "y", V::Num(y));
        }
    }

    pub fn new_sprite(&mut self, x: f64, y: f64) -> Id {
        let id = self.add(Kind::Sprite(Box::new(Sprite { x, y, ..Sprite::default() })));
        for (name, v) in [("scale", 1.0), ("scrollFactor", 1.0), ("offset", 0.0), ("origin", 0.0)] {
            let p = self.point(v, v);
            self.put(id, name, p);
        }
        let anim = self.add(Kind::Anim(id));
        self.put(id, "animation", V::Obj(anim));
        self.put(id, "anim", V::Obj(anim));
        id
    }

    fn signal(&mut self, owner: Id, name: &str) -> V {
        let now = self.raw(owner, name);
        if !now.is_null() {
            return now;
        }
        let id = self.add(Kind::Signal(Vec::new()));
        self.put(owner, name, V::Obj(id));
        V::Obj(id)
    }

    /// Chama quem espera por um sinal guardado em `owner.name`.
    pub fn dispatch(&mut self, owner: Id, name: &str, args: &[V], cx: &mut Cx) {
        let Some(id) = self.raw(owner, name).id() else { return };
        let Some(Kind::Signal(all)) = self.objs.get_mut(id).map(|o| &mut o.kind) else { return };
        let now: Vec<V> = all.iter().map(|s| s.0.clone()).collect();
        all.retain(|s| !s.1);
        for f in now {
            self.call(&f, args.to_vec(), cx);
        }
    }

    // -------------------------------------------------------------------------------------------- criar

    /// Um sprite com a imagem `path` do jeito `how`.
    fn picture(&mut self, id: Id, how: &str, path: &str, cx: &mut Cx) {
        let name = bare(path, "images/", ".png");
        let made = match how {
            "atlas" => Gfx::atlas(name).map(|g| (g, None)),
            "sheet" => Gfx::sheet(name).map(|g| (g, None)),
            _ => Gfx::image(name).map(|(g, s)| (g, Some(s))),
        };
        let Some((gfx, size)) = made else {
            crate::song::warn_once(format!("[cena] WARN falta=\"images/{name}\" ação=\"o sprite não aparece\""));
            return;
        };
        if cx.stage.eager {
            crate::preload::want_images(gfx.missing());
        }
        if let Some(s) = self.sprite_mut(id) {
            s.wear(gfx);
            s.size = size.unwrap_or(s.size);
        }
    }

    fn text(&mut self, args: &[V]) -> V {
        let id = self.new_sprite(args.first().map_or(0.0, V::num), args.get(1).map_or(0.0, V::num));
        let size = args.get(4).and_then(V::number).unwrap_or(8.0);
        let text = TextBox::new(sane(args.get(2).map_or(0.0, V::num)), &spoken(args.get(3).and_then(V::text).unwrap_or("")), sane(size));
        if let Some(s) = self.sprite_mut(id) {
            s.gfx = Gfx::Text(Box::new(text));
        }
        V::Obj(id)
    }

    fn sound(&mut self, path: &str, volume: f64, looped: bool, cx: &mut Cx) -> V {
        let path = find(path).or_else(|| {
            crate::song::warn_once(format!("[cena] WARN falta=\"{path}\" ação=\"sem som\""));
            None
        });
        if let Some(p) = path.as_ref().filter(|p| !cx.stage.sounds.contains_key(*p)) {
            crate::preload::want_sounds(std::slice::from_ref(p));
        }
        V::Obj(self.add(Kind::Sound(Box::new(Sound::new(path, volume, looped)))))
    }

    pub fn create(&mut self, class: &str, args: &[V], cx: &mut Cx) -> V {
        let num = |i: usize| args.get(i).map_or(0.0, V::num);
        match class {
            "FunkinSprite" | "FlxSprite" | "StageProp" | "Bopper" => V::Obj(self.new_sprite(num(0), num(1))),
            "FunkinTypeText" | "FlxTypeText" | "FlxText" => {
                let t = self.text(args);
                if let (true, Some(Gfx::Text(b))) = (class != "FlxText", t.id().and_then(|id| self.sprite_mut(id)).map(|s| &mut s.gfx)) {
                    b.shown = 0;
                }
                t
            }
            "FlxTypedSpriteGroup" | "FlxSpriteGroup" | "FlxTypedGroup" | "FlxGroup" => {
                let id = self.new_sprite(num(0), num(1));
                if let Some(s) = self.sprite_mut(id) {
                    s.gfx = Gfx::Group(Vec::new());
                }
                V::Obj(id)
            }
            "FlxBitmapText" => self.bitmap_text(args, cx),
            "FlxBar" => {
                let id = self.new_sprite(num(0), num(1));
                let [low, high] = [args.get(7).and_then(V::number).unwrap_or(0.0), args.get(8).and_then(V::number).unwrap_or(100.0)];
                for (k, v) in [(BAR, V::str(args.get(2).and_then(V::text).unwrap_or("LEFT_TO_RIGHT"))), ("min", V::Num(low)), ("max", V::Num(high)), ("value", V::Num(low))] {
                    self.put(id, k, v);
                }
                if let Some(s) = self.sprite_mut(id) {
                    (s.gfx, s.size, s.color, s.fitted) = (Gfx::Solid, [sane(num(3)), sane(num(4))], 0x00FF_0000, true);
                }
                V::Obj(id)
            }
            "FlxSave" => {
                let data = self.plain(&[]);
                self.plain(&[("data", data)])
            }
            "AdjustColorShader" | "DropShadowShader" => {
                let zero = V::Num(0.0);
                self.plain(&[(SHADER, V::str(ADJUST)), ("brightness", zero.clone()), ("hue", zero.clone()), ("contrast", zero.clone()), ("saturation", zero)])
            }
            "FlxRuntimeShader" => {
                let source = args.first().and_then(V::text).unwrap_or("");
                let name = source.strip_prefix(SHADER_MARK).and_then(|s| s.lines().next()).unwrap_or("");
                if crate::screen_fx::ScreenFx::of_shader(name).is_none() {
                    crate::song::warn_once(format!("[cena] WARN shader=\"{name}\" motivo=\"sem efeito parecido na engine\" ação=\"a imagem fica sem ele\""));
                }
                self.plain(&[(SHADER, V::str(name)), ("@glsl", V::str(source))])
            }
            "ShaderFilter" => self.plain(&[("shader", args.first().cloned().unwrap_or(V::Null))]),
            "FlxTimer" => V::Obj(self.add(Kind::Timer)),
            "Sequence" => {
                let id = self.add(Kind::Sequence);
                let V::List(all) = args.first().cloned().unwrap_or(V::Null) else { return V::Obj(id) };
                let times = args.get(1).and_then(V::number).unwrap_or(1.0);
                for step in all.borrow().iter().filter_map(V::id) {
                    cx.stage.timer(id, self.raw(step, "time").num() * times, 1, self.raw(step, "callback"), Some(id));
                }
                V::Obj(id)
            }
            "Conductor" => {
                let id = self.add(Kind::Conductor(Box::default()));
                self.signal(id, "onBeatHit");
                self.signal(id, "onStepHit");
                V::Obj(id)
            }
            "IntervalShake" => {
                let id = self.add(Kind::Shake(Box::<Shake>::default()));
                let base = self.point(0.0, 0.0);
                self.put(id, "initialOffset", base);
                V::Obj(id)
            }
            "FlxPoint" => self.point(num(0), num(1)),
            "FlxRect" => self.plain(&[("x", V::Num(num(0))), ("y", V::Num(num(1))), ("width", V::Num(num(2))), ("height", V::Num(num(3)))]),
            "Map" | "StringMap" | "IntMap" | "ObjectMap" => V::Obj(self.add(Kind::Map(Vec::new()))),
            "FlxTypedSignal" | "FlxSignal" => V::Obj(self.add(Kind::Signal(Vec::new()))),
            // Uma `Strumline` do script entra no lugar da do jogo, que já faz o que ela faz.
            c if c.ends_with("Strumline") => self.plain(&[]),
            _ => {
                unknown("new", class);
                self.plain(&[])
            }
        }
    }

    /// `new FlxBitmapText(x, y, texto, fonte)`. Sem o arquivo das letras, um texto comum no lugar dele.
    fn bitmap_text(&mut self, args: &[V], cx: &mut Cx) -> V {
        let num = |i: usize| args.get(i).map_or(0.0, V::num);
        let text = spoken(args.get(2).and_then(V::text).unwrap_or(""));
        let files = args.get(3).and_then(V::id).map(|f| [self.raw(f, "@png"), self.raw(f, "@fnt"), self.raw(f, "@letras"), self.raw(f, "@casa")]);
        let found = files.and_then(|[png, fnt, letters, cell]| {
            let path = find(png.text()?)?;
            let font = match fnt.text() {
                Some(fnt) => {
                    let file = find(fnt)?;
                    let read = |p: &PathBuf| BitmapFont::parse(&crate::assets::read_text(p).ok()?).map(Rc::new);
                    cx.stage.letters.entry(file.clone()).or_insert_with(|| read(&file)).clone()?
                }
                None => {
                    let cell = cell.id().map(|c| ["x", "y"].map(|k| sane(self.raw(c, k).num())))?;
                    Rc::new(BitmapFont::grid(letters.text()?, cell, crate::stage_setup::image_size(&path)?[0])?)
                }
            };
            Some((font, path))
        });
        let Some((font, path)) = found else {
            crate::song::warn_once("[cena] WARN falta=\"fonte de imagem (.fnt e .png)\" ação=\"texto na fonte da engine\"".into());
            let plain = [V::Num(num(0)), V::Num(num(1)), V::Num(0.0), V::str(&text), V::Num(20.0)];
            return self.text(&plain);
        };
        let id = self.new_sprite(num(0), num(1));
        if let Some(s) = self.sprite_mut(id) {
            let t = BitmapText::new(font, path, text);
            (s.size, s.fitted, s.gfx) = (t.size(), true, Gfx::Bitmap(Box::new(t)));
        }
        V::Obj(id)
    }

    /// Um ponto que só existe depois que o script o pede (`velocity`, `scale` de um prop).
    fn point_field(&mut self, id: Id, name: &str, v: f64) -> V {
        let now = self.raw(id, name);
        if !now.is_null() {
            return now;
        }
        let p = self.point(v, v);
        self.put(id, name, p.clone());
        p
    }

    /// O que o script guarda em `FlxSave` antes de o jogador escolher: os valores de fábrica que o mod dá.
    fn bind_save(&mut self, id: Id, name: &str) {
        let Some(data) = self.raw(id, "data").id() else { return };
        for (bind, field, value) in super::source::saved().iter() {
            if bind == name && self.raw(data, field).is_null() {
                let v = self.json(value);
                self.put(data, field, v);
            }
        }
    }

    /// Um campo do valor de um evento do chart. Um valor solto vale para qualquer nome.
    fn event_field(&self, id: Id, name: &str) -> Option<V> {
        let value = self.objs.get(id)?.fields.get("value")?;
        Some(match value.id() {
            Some(v) => self.raw(v, name),
            None => value.clone(),
        })
    }

    /// O objeto que representa o prop `i` do cenário.
    fn prop(&mut self, i: usize, cx: &mut Cx) -> V {
        if let Some(id) = cx.stage.props.get(&i) {
            return V::Obj(*id);
        }
        let id = self.add(Kind::Prop(i));
        let anim = self.add(Kind::Anim(id));
        self.put(id, "animation", V::Obj(anim));
        self.put(id, "anim", V::Obj(anim));
        cx.stage.props.insert(i, id);
        V::Obj(id)
    }

    // -------------------------------------------------------------------------------------------- classes do jogo

    pub fn static_get(&mut self, class: &str, name: &str, cx: &mut Cx) -> V {
        match (class, name) {
            ("FlxG", "width") => V::Num(f64::from(W)),
            ("FlxG", "height") => V::Num(f64::from(H)),
            ("FlxG", "camera") => V::Obj(cx.stage.cams[0]),
            ("FlxG", "random") => V::Class("FlxRandom".into()),
            ("FlxG", "onMobile") => V::Bool(false),
            ("PlayState", "instance") => V::Obj(cx.stage.play),
            ("PlayStatePlaylist", "isStoryMode") => V::Bool(cx.stage.story),
            ("FlxG", "elapsed") => V::Num(cx.stage.elapsed),
            ("FlxG", "game") => V::Obj(cx.stage.game),
            // Numa cena não há música da partida tocando.
            ("FlxG", "sound") if cx.stage.song.is_some() => V::Class("SoundFrontEnd".into()),
            ("SoundFrontEnd", "music") => V::Obj(cx.stage.music),
            ("Preferences", "downscroll") => V::Bool(cx.scene.stage.downscroll),
            ("Preferences", "flashingLights") => V::Bool(!cx.scene.script.calm),
            ("Constants", "STRUMLINE_X_OFFSET") => V::Num(STRUM_X),
            ("Constants", "STRUMLINE_Y_OFFSET") => V::Num(STRUM_Y),
            ("Conductor", "instance") => V::Class("Conductor".into()),
            ("Conductor", _) if cx.stage.song.is_some() => {
                let Some(s) = &cx.stage.song else { return V::Null };
                let beat = s.conductor.crochet_at(s.ms.max(0.0));
                V::Num(match name {
                    "songPosition" => s.ms,
                    "beatLengthMs" => beat,
                    "stepLengthMs" => beat / 4.0,
                    "bpm" => 60_000.0 / beat,
                    "currentBeat" => s.conductor.beat_at(s.ms.max(0.0)).floor(),
                    "currentStep" => s.conductor.step_at(s.ms.max(0.0)).floor(),
                    "currentBeatTime" => s.conductor.beat_at(s.ms.max(0.0)),
                    "currentStepTime" => s.conductor.step_at(s.ms.max(0.0)),
                    _ => return V::Null,
                })
            }
            ("Constants", "DEFAULT_VARIATION") => V::str("default"),
            ("Constants", "DEFAULT_DIFFICULTY") => V::str("normal"),
            ("Math", "PI") => V::Num(std::f64::consts::PI),
            ("FlxColor", _) => V::Num(match name {
                "WHITE" => f64::from(0xFFFF_FFFFu32),
                "RED" => f64::from(0xFFFF_0000u32),
                "TRANSPARENT" => 0.0,
                _ => f64::from(0xFF00_0000u32),
            }),
            // `FlxEase.expoOut`: vale o nome dela.
            ("FlxEase" | "CutsceneType" | "FlxTextBorderStyle" | "FlxAxes" | "BlendMode", _) => V::str(name),
            // `SongRegistry.instance.f()`: o único dela é a própria classe.
            (_, "instance") => V::Class(class.into()),
            _ if name.chars().next().is_some_and(char::is_uppercase) => V::Class(name.into()),
            _ => V::Null,
        }
    }

    pub fn static_call(&mut self, class: &str, name: &str, args: Vec<V>, cx: &mut Cx) -> V {
        let num = |i: usize| args.get(i).map_or(0.0, V::num);
        let opt = |i: usize| args.get(i).and_then(V::number);
        let txt = |i: usize| args.get(i).and_then(V::text).unwrap_or("");
        match (class, name) {
            ("Paths", "sound" | "soundRandom") => {
                let n = if name == "sound" { String::new() } else { (num(1) + (f64::from(cx.stage.rng.next_f32()) * (num(2) - num(1) + 1.0)).floor()).to_string() };
                V::str(&format!("sounds/{}{n}.ogg", bare(txt(0), "sounds/", ".ogg")))
            }
            ("Paths", "music") => V::str(&format!("music/{}.ogg", bare(txt(0), "music/", ".ogg"))),
            ("Paths", "image") => V::str(&format!("images/{}.png", bare(txt(0), "images/", ".png"))),
            ("Paths", "json") => V::str(&format!("data/{}.json", bare(txt(0), "data/", ".json"))),
            ("Paths", "font") => V::str(&format!("fonts/{}", txt(0))),
            ("Paths", "videos") => V::str(txt(0)),
            ("Assets", "exists") => V::Bool(find(txt(0)).is_some()),
            ("Paths", "frag") => V::str(&format!("shaders/{}.frag", bare(txt(0), "shaders/", ".frag"))),
            ("Assets", "getText") if txt(0).ends_with(".frag") => match find(txt(0)).and_then(|p| crate::assets::read_text(p).ok()) {
                Some(t) => V::str(&format!("{SHADER_MARK}{}\n{t}", bare(txt(0), "shaders/", ".frag"))),
                None => V::str(&format!("{SHADER_MARK}{}\n", bare(txt(0), "shaders/", ".frag"))),
            },
            ("FlxBitmapFont", "fromAngelCode") => self.plain(&[("@png", V::str(txt(0))), ("@fnt", V::str(txt(1)))]),
            ("FlxBitmapFont", "fromMonospace") => {
                let cell = args.get(2).cloned().unwrap_or(V::Null);
                self.plain(&[("@png", V::str(txt(0))), ("@letras", V::str(txt(1))), ("@casa", cell)])
            }
            ("Conductor", "getStepTimeInMs" | "getBeatTimeInMs") => match &cx.stage.song {
                Some(s) => V::Num(s.conductor.ms_at_step(num(0) * if name == "getBeatTimeInMs" { 4.0 } else { 1.0 })),
                None => V::Null,
            },
            ("Assets", "getText") => find(txt(0)).and_then(|p| Some((crate::assets::read_text(&p).ok()?, p))).map_or(V::Null, |(t, p)| V::str(&crate::dialogue_lang::localize(txt(0), &p, &t))),
            ("Json", "parse") => match crate::json::from_str::<serde_json::Value>(txt(0).trim_start_matches('\u{feff}')) {
                Ok(v) => self.json(&v),
                Err(_) => V::Null,
            },
            ("FunkinSprite", "create" | "createTexture" | "createSparrow" | "createTextureAtlas") => {
                let id = self.new_sprite(num(0), num(1));
                let how = match name {
                    "createSparrow" => "sheet",
                    "createTextureAtlas" => "atlas",
                    _ => "image",
                };
                self.picture(id, how, txt(2), cx);
                V::Obj(id)
            }
            ("FunkinSound", "load") => {
                let s = self.sound(txt(0), opt(1).unwrap_or(1.0), args.get(2).is_some_and(V::truth), cx);
                if args.get(4).is_some_and(V::truth) {
                    self.method(&s, "play", Vec::new(), cx);
                }
                s
            }
            ("FunkinSound", "playOnce") => {
                let s = self.sound(txt(0), opt(1).unwrap_or(1.0), false, cx);
                self.method(&s, "play", Vec::new(), cx);
                s
            }
            ("FlxPoint", "get" | "weak") => self.point(num(0), num(1)),
            ("FlxRect", "get" | "weak") => self.create("FlxRect", &args, cx),
            ("FlxTimer", "wait") => {
                let id = self.add(Kind::Timer);
                cx.stage.timer(id, num(0), 1, args.get(1).cloned().unwrap_or(V::Null), None);
                V::Obj(id)
            }
            ("FlxTween", "tween" | "num") => self.tween(name == "num", &args, cx),
            ("FlxTween", "cancelTweensOf") => {
                let of = args.first().and_then(V::id);
                let only: Option<Vec<String>> = args.get(1).and_then(|l| if let V::List(l) = l { Some(l.borrow().iter().map(V::show).collect()) } else { None });
                cx.stage.tweens.retain_mut(|t| {
                    if t.target.is_none() || t.target != of {
                        return true;
                    }
                    let Some(only) = &only else { return false };
                    t.fields.retain(|f| !only.iter().any(|o| **o == *f.0));
                    !t.fields.is_empty()
                });
                V::Null
            }
            ("VideoCutscene", "play") => {
                if let Some(p) = crate::video::find_video(txt(0)).or_else(|| crate::video::still_of(txt(0))) {
                    cx.stage.ask.video = Some((p, args.get(1).is_some_and(|k| k.text() == Some("ENDING"))));
                } else if args.get(1).is_some_and(|k| k.text() == Some("ENDING")) {
                    cx.stage.ask.end = true;
                } else {
                    // Sem o vídeo, o que viria depois dele.
                    let play = V::Obj(cx.stage.play);
                    self.method(&play, "startCountdown", Vec::new(), cx);
                }
                V::Null
            }
            ("Countdown", "skipCountdown") => {
                if cx.stage.ask.countdown.is_some() {
                    cx.stage.ask.countdown = Some(true);
                }
                V::Null
            }
            ("SongRegistry", "parseMusicData") => {
                let name = bare(txt(0), "music/", ".ogg");
                let last = name.rsplit('/').next().unwrap_or(name);
                let places = [format!("music/{name}.json"), format!("music/{name}-metadata.json"), format!("music/{name}/{last}-metadata.json")];
                let file = places.iter().find_map(|p| find(p)).and_then(|p| crate::assets::read_text(p).ok());
                match file.and_then(|t| crate::json::from_str::<serde_json::Value>(t.trim_start_matches('\u{feff}')).ok()) {
                    Some(v) => self.json(&v),
                    None => V::Null,
                }
            }
            ("Std", "string") => V::str(&args.first().map_or_else(String::new, V::show)),
            ("Std", "int") => V::Num(num(0).trunc()),
            ("Std", "parseInt" | "parseFloat") => txt(0).trim().parse::<f64>().map_or(V::Null, |n| V::Num(if name == "parseInt" { n.trunc() } else { n })),
            ("Std", "isOfType") => V::Bool(self.is(args.first().unwrap_or(&V::Null), txt(1))),
            ("Math", _) => V::Num(match name {
                "sin" => num(0).sin(),
                "cos" => num(0).cos(),
                "abs" => num(0).abs(),
                "floor" => num(0).floor(),
                "ceil" => num(0).ceil(),
                "round" => (num(0) + 0.5).floor(),
                "sqrt" => num(0).max(0.0).sqrt(),
                "pow" => num(0).powf(num(1)),
                "min" => num(0).min(num(1)),
                "max" => num(0).max(num(1)),
                "random" => f64::from(cx.stage.rng.next_f32()),
                _ => 0.0,
            }),
            ("FlxMath", "lerp") => V::Num(num(0) + (num(1) - num(0)) * num(2)),
            ("FlxMath", "bound") => V::Num(num(0).max(opt(1).unwrap_or(f64::MIN)).min(opt(2).unwrap_or(f64::MAX))),
            ("FlxMath", "remapToRange") => {
                let span = num(2) - num(1);
                V::Num(if span == 0.0 { num(3) } else { num(3) + (num(0) - num(1)) * (num(4) - num(3)) / span })
            }
            ("FlxRandom", "bool") => V::Bool(f64::from(cx.stage.rng.next_f32()) * 100.0 < opt(0).unwrap_or(50.0)),
            ("FlxRandom", "int") => V::Num((num(0) + f64::from(cx.stage.rng.next_f32()) * (num(1) - num(0) + 1.0)).floor()),
            ("FlxRandom", "float") => V::Num(num(0) + f64::from(cx.stage.rng.next_f32()) * (opt(1).unwrap_or(1.0) - num(0))),
            ("FlxColor", "fromString") => V::str(txt(0)),
            ("FlxColor", "fromRGB") => V::Num(((0xFF << 24 | (num(0) as i64 & 255) << 16 | (num(1) as i64 & 255) << 8 | num(2) as i64 & 255) as u32).into()),
            ("StringTools", _) => text_method(txt(0), name, args.get(1..).unwrap_or(&[])),
            ("FlxAnimationUtil", "addAtlasAnimations") => {
                let (Some(id), Some(V::List(all))) = (args.first().and_then(V::id), args.get(1)) else { return V::Null };
                for a in all.borrow().iter().filter_map(V::id) {
                    let indices: Vec<u32> = if let V::List(l) = self.raw(a, "frameIndices") { l.borrow().iter().map(|n| n.num().max(0.0) as u32).collect() } else { Vec::new() };
                    let (name, prefix) = (self.raw(a, "name"), self.raw(a, "prefix"));
                    let (fps, looped) = (self.raw(a, "frameRate").number().unwrap_or(24.0), self.raw(a, "looped").truth());
                    if let Some(s) = self.sprite_mut(id) {
                        s.gfx.add_anim(name.text().unwrap_or(""), Some(prefix.text().unwrap_or("")), &indices, sane(fps), looped);
                    }
                }
                V::Null
            }
            // Só adiantam a leitura, gravam opções ou falam com o sistema.
            ("FunkinMemory" | "HapticUtil" | "Save" | "ModStore" | "FlxTweenUtil" | "TouchUtil", _) => V::Null,
            _ => {
                unknown(class, name);
                V::Null
            }
        }
    }

    /// `FlxTween.tween(quem, {campo: valor}, s, {ease, onComplete, startDelay})` e `FlxTween.num(de, até, s, opções, função)`.
    fn tween(&mut self, only_number: bool, args: &[V], cx: &mut Cx) -> V {
        let id = self.add(Kind::Timer);
        let options = args.get(3).and_then(V::id);
        let option = |m: &Self, n: &str| options.map_or(V::Null, |o| m.raw(o, n));
        let ease = option(self, "ease").text().map_or(Ease::Linear, |e| Ease::parse(e, ""));
        let mut t = Tween {
            id,
            target: None,
            fields: Vec::new(),
            at: -option(self, "startDelay").num().max(0.0),
            secs: args.get(2).map_or(0.0, V::num).max(0.0),
            ease,
            update: option(self, "onUpdate"),
            then: option(self, "onComplete"),
        };
        if only_number {
            t.fields.push(("".into(), args.first().map_or(0.0, V::num), args.get(1).map_or(0.0, V::num)));
            t.update = args.get(4).cloned().unwrap_or(V::Null);
        } else {
            let (Some(target), Some(to)) = (args.first().and_then(V::id), args.get(1).and_then(V::id)) else { return V::Null };
            t.target = Some(target);
            let to: Vec<(Rc<str>, V)> = self.objs[to].fields.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
            for (name, v) in to {
                let from = self.get(&V::Obj(target), &name, cx).num();
                t.fields.push((name, from, v.num()));
            }
        }
        cx.stage.begun += 1;
        cx.stage.tweens.push(t);
        V::Obj(id)
    }

    // -------------------------------------------------------------------------------------------- campos

    fn char_get(&mut self, who: usize, name: &str, cx: &mut Cx) -> Option<V> {
        let (alpha, visible) = cx.stage.cast[who];
        if name == "cameraFocusPoint" {
            let p = cx.scene.focus_point(focus_of(who));
            return Some(self.point(p.x.into(), p.y.into()));
        }
        if name == "zIndex" {
            return Some(V::Num(cx.scene.height_of(who).into()));
        }
        let c = actor(cx.scene, who)?;
        Some(match name {
            "x" => V::Num(c.pos.x.into()),
            "y" => V::Num(c.pos.y.into()),
            "width" => V::Num(c.size().x.into()),
            "height" => V::Num(c.size().y.into()),
            "alpha" => V::Num(alpha),
            "visible" => V::Bool(visible),
            "characterId" => V::str(&c.name),
            "originalPosition" => {
                let p = cx.stage.home[who];
                self.point(p.x.into(), p.y.into())
            }
            "color" => {
                let [r, g, b] = c.tint().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u32);
                V::Num(f64::from(0xFF00_0000 | r << 16 | g << 8 | b))
            }
            _ => return None,
        })
    }

    pub fn native_get(&mut self, id: Id, name: &str, cx: &mut Cx) -> V {
        let stored = self.raw(id, name);
        let Some(o) = self.objs.get(id) else { return V::Null };
        match &o.kind {
            Kind::Sprite(s) => {
                let scale = |m: &Self| if s.fitted { m.pair(id, "scale").map(f64::abs) } else { [1.0; 2] };
                match name {
                    "x" => V::Num(s.x),
                    "y" => V::Num(s.y),
                    "alpha" => V::Num(s.alpha),
                    "angle" => V::Num(s.angle),
                    "visible" => V::Bool(s.visible),
                    "zIndex" => V::Num(s.z),
                    "flipX" => V::Bool(s.flip_x),
                    "width" | "frameWidth" => match &s.gfx {
                        Gfx::Text(t) => V::Num(t.width.into()),
                        _ => V::Num(f64::from(s.size[0]) * if name == "width" { scale(self)[0] } else { 1.0 }),
                    },
                    "height" | "frameHeight" => match &s.gfx {
                        Gfx::Text(t) => V::Num(t.height().into()),
                        _ => V::Num(f64::from(s.size[1]) * if name == "height" { scale(self)[1] } else { 1.0 }),
                    },
                    _ => match &s.gfx {
                        _ if name == "velocity" => self.point_field(id, name, 0.0),
                        Gfx::Bitmap(b) => match name {
                            "text" => V::str(&b.text),
                            "letterSpacing" => V::Num(b.spacing.into()),
                            "lineSpacing" => V::Num(b.line_spacing.into()),
                            _ => stored,
                        },
                        Gfx::Text(t) => match name {
                            "text" => V::str(&t.text()),
                            "prefix" => V::str(&t.prefix),
                            "size" => V::Num(t.size.into()),
                            "fieldWidth" => V::Num(t.width.into()),
                            "_typing" => V::Bool(t.typing.is_some()),
                            _ => stored,
                        },
                        _ => stored,
                    },
                }
            }
            Kind::Sound(s) => match name {
                "volume" => V::Num(s.volume),
                "time" => V::Num(s.position() * 1000.0),
                "playing" => V::Bool(s.playing),
                "pitch" => V::Num(s.pitch),
                _ => stored,
            },
            Kind::Anim(of) | Kind::CurAnim(of) => {
                let of = *of;
                match name {
                    "curAnim" => {
                        if stored.is_null() {
                            let cur = V::Obj(self.add(Kind::CurAnim(of)));
                            self.put(id, name, cur.clone());
                            return cur;
                        }
                        stored
                    }
                    "name" => self.method(&V::Obj(of), "getCurrentAnimation", Vec::new(), cx),
                    "finished" => self.method(&V::Obj(of), "isAnimationFinished", Vec::new(), cx),
                    "onFinish" | "onFrameChange" => self.signal(id, name),
                    _ => stored,
                }
            }
            Kind::Char(who) => {
                let who = *who;
                match name {
                    // Sem ninguém a mudar, não há sufixo: não é `null`.
                    "idleSuffix" if stored.is_null() => V::str(""),
                    // O ajuste que o cenário já deu a ele na carga, para o script o pôr noutro sprite.
                    "shader" if stored.is_null() => match cx.scene.stage.data.character_adjust[who] {
                        Some(a) => {
                            let v = self.plain(&[(SHADER, V::str(ADJUST)), ("brightness", V::Num(a.brightness.into())), ("hue", V::Num(a.hue.into())), ("contrast", V::Num(a.contrast.into())), ("saturation", V::Num(a.saturation.into()))]);
                            self.put(id, name, v.clone());
                            v
                        }
                        None => stored,
                    },
                    _ => self.char_get(who, name, cx).unwrap_or(stored),
                }
            }
            Kind::Strumline(side) => {
                let (side, s) = (*side, cx.stage.strums[*side]);
                let [w, h] = self.pair(id, "strumlineScale");
                match name {
                    "x" => V::Num(s.x),
                    "y" => V::Num(s.y),
                    "alpha" => V::Num(s.alpha),
                    "visible" => V::Bool(s.visible),
                    "width" => V::Num(4.0 * STRUM_STEP * w),
                    "height" => V::Num(STRUM_H * h),
                    "zIndex" if stored.is_null() => V::Num(1000.0),
                    "strumlineNotes" => V::list(cx.stage.strum_ids[side].iter().map(|i| V::Obj(*i)).collect()),
                    _ => stored,
                }
            }
            Kind::Strum(side, i) => {
                let c = cx.stage.strums[*side].cols[*i];
                match name {
                    "x" => V::Num(cx.stage.strums[*side].x + *i as f64 * STRUM_STEP + c.x),
                    "y" => V::Num(cx.stage.strums[*side].y + c.y),
                    "alpha" => V::Num(c.alpha),
                    "angle" => V::Num(c.angle),
                    "visible" => V::Bool(c.visible),
                    _ => stored,
                }
            }
            Kind::Prop(i) => {
                let i = *i;
                // Com a imagem trocada, quem está em cena é outro sprite.
                if let Some(sub) = self.raw(id, "@sub").id() {
                    return self.native_get(sub, name, cx);
                }
                let stage = &cx.scene.stage;
                let (Some(l), Some(s)) = (stage.data.layers.get(i), stage.states.get(i)) else { return V::Null };
                match name {
                    "x" => V::Num(s.x.unwrap_or(l.x).into()),
                    "y" => V::Num(s.y.unwrap_or(l.y).into()),
                    "alpha" => V::Num(s.alpha.unwrap_or(l.alpha).into()),
                    "visible" => V::Bool(s.visible),
                    "zIndex" => V::Num(l.z.into()),
                    "flipX" => V::Bool(l.flip_x),
                    "velocity" => self.point_field(id, name, 0.0),
                    _ => stored,
                }
            }
            Kind::Play => match name {
                "playerStrumline" => V::Obj(cx.stage.strumlines[1]),
                "opponentStrumline" => V::Obj(cx.stage.strumlines[0]),
                "healthBarBG" | "healthBar" => {
                    let y = f64::from(H) * if cx.scene.stage.downscroll { 0.1 } else { 0.9 };
                    self.put(cx.stage.bar, "y", V::Num(y));
                    V::Obj(cx.stage.bar)
                }
                "currentStage" => V::Obj(cx.stage.stage),
                "camGame" => V::Obj(cx.stage.cams[0]),
                "camHUD" => V::Obj(cx.stage.cams[1]),
                "camCutscene" => V::Obj(cx.stage.cams[2]),
                "controls" => V::Obj(cx.stage.controls),
                "stageZoom" => V::Num(cx.scene.stage.data.default_zoom.into()),
                "currentCameraZoom" => V::Num(cx.stage.zoom.into()),
                "currentDifficulty" => V::str(&cx.stage.difficulty),
                "currentVariation" => V::str(&cx.stage.variation),
                "isMinimalMode" | "isChartingMode" | "isGameOverState" | "isPracticeMode" | "isBotPlayMode" if stored.is_null() => V::Bool(false),
                _ => stored,
            },
            Kind::Camera(cam) => match (name, cam) {
                ("alpha", Cam::Hud) => V::Num(cx.stage.hud_alpha),
                ("zoom", Cam::World) => V::Num(cx.stage.zoom.into()),
                ("scroll", Cam::World) => {
                    let at = cx.stage.pos - vec2(W, H) / 2.0;
                    self.set_pair(id, "scroll", [at.x.into(), at.y.into()]);
                    stored
                }
                ("alpha" | "zoom", _) if stored.is_null() => V::Num(1.0),
                ("width", _) => V::Num(W.into()),
                ("height", _) => V::Num(H.into()),
                _ => stored,
            },
            Kind::Controls => {
                let [advance, back] = cx.stage.keys;
                V::Bool(match name {
                    "CUTSCENE_ADVANCE" | "ACCEPT" | "ACCEPT_P" => advance,
                    "BACK" | "BACK_P" => back,
                    _ => false,
                })
            }
            Kind::Event(canceled) if name == "eventCanceled" => V::Bool(*canceled),
            Kind::Map(all) if name == "length" => V::Num(all.len() as f64),
            _ => stored,
        }
    }

    pub fn native_set(&mut self, id: Id, name: &str, v: V, cx: &mut Cx) {
        let Some(o) = self.objs.get_mut(id) else { return };
        let n = v.num();
        match &mut o.kind {
            Kind::Sprite(s) => {
                if let ("x" | "y", Gfx::Group(all)) = (name, &s.gfx) {
                    let (all, by) = (all.clone(), n - if name == "x" { s.x } else { s.y });
                    for c in all {
                        if let Some(s) = self.sprite_mut(c) {
                            *(if name == "x" { &mut s.x } else { &mut s.y }) += by;
                        }
                    }
                }
                let Some(s) = self.sprite_mut(id) else { return };
                match name {
                    "x" => s.x = n,
                    "y" => s.y = n,
                    "alpha" => s.alpha = n.clamp(0.0, 1.0),
                    "angle" => s.angle = n,
                    "visible" => s.visible = v.truth(),
                    "zIndex" => s.z = n,
                    "flipX" => s.flip_x = v.truth(),
                    "blend" => s.blend = blend_of(&v),
                    "color" if !matches!(s.gfx, Gfx::Bitmap(_)) => s.color = color_of(&v) & 0xFFFF_FF00,
                    // As imagens são lidas outra vez, com o ajuste novo.
                    "shader" => {
                        s.gfx.empty();
                        self.put(id, name, v);
                    }
                    "cameras" | "camera" => {
                        let first = if let V::List(l) = &v { l.borrow().first().cloned().unwrap_or(V::Null) } else { v };
                        let Some(Kind::Camera(cam)) = first.id().and_then(|i| self.objs.get(i)).map(|o| &o.kind) else { return };
                        let cam = *cam;
                        self.set_camera(id, cam);
                    }
                    _ => {
                        if let Gfx::Bitmap(t) = &mut s.gfx {
                            match name {
                                "text" => t.text = spoken(&v.show()),
                                "alignment" => t.align = align_of(v.text().unwrap_or("")),
                                "letterSpacing" => t.spacing = sane(n),
                                "lineSpacing" => t.line_spacing = sane(n),
                                "fieldWidth" => t.width = sane(n).max(0.0),
                                "color" | "textColor" => t.color = color_of(&v),
                                "borderColor" => t.border = color_of(&v),
                                "borderSize" => t.border_size = sane(n).clamp(0.0, 20.0),
                                "borderStyle" => {
                                    t.outline = match v.text().unwrap_or("") {
                                        "OUTLINE" | "OUTLINE_FAST" => Outline::Around,
                                        "SHADOW" | "SHADOW_XY" => Outline::Shadow,
                                        _ => Outline::None,
                                    }
                                }
                                _ => {}
                            }
                            s.size = t.size();
                        }
                        if let Gfx::Text(t) = &mut s.gfx {
                            match name {
                                "text" => (t.target, t.prefix, t.shown, t.typing) = (spoken(&v.show()), String::new(), usize::MAX, None),
                                "prefix" => t.prefix = v.text().unwrap_or("").to_owned(),
                                "size" => t.size = sane(n).clamp(1.0, 400.0),
                                "fieldWidth" => t.width = sane(n).max(0.0),
                                "alignment" => t.align = align_of(v.text().unwrap_or("")),
                                "font" => {
                                    let (font, heights, blank) = cx.stage.font(v.text().unwrap_or(""));
                                    (t.font, t.heights, t.blank) = (font, heights, blank);
                                }
                                "borderSize" => {
                                    if let Some(o) = &mut t.outline {
                                        o.1 = sane(n).clamp(0.0, 20.0);
                                    }
                                }
                                _ => {}
                            }
                        }
                        self.put(id, name, v);
                    }
                }
            }
            Kind::Sound(s) => match name {
                "volume" => s.set_volume(n),
                "pitch" => s.set_pitch(n),
                _ => self.put(id, name, v),
            },
            Kind::CurAnim(of) if name == "looped" => {
                let of = *of;
                match self.objs.get_mut(of).map(|o| &mut o.kind) {
                    Some(Kind::Sprite(s)) => s.gfx.set_looped(v.truth()),
                    Some(Kind::Char(who)) => {
                        if let Some(c) = actor(cx.scene, *who) {
                            c.set_looped(v.truth());
                        }
                    }
                    _ => {}
                }
            }
            Kind::Char(who) => {
                let who = *who;
                match name {
                    "alpha" => cx.stage.cast[who].0 = n.clamp(0.0, 1.0),
                    "visible" => cx.stage.cast[who].1 = v.truth(),
                    _ => {
                        if let Some(c) = actor(cx.scene, who) {
                            match name {
                                "x" => c.pos.x = sane(n),
                                "y" => c.pos.y = sane(n),
                                "idleSuffix" => {
                                    c.set_idle_suffix(v.text().unwrap_or(""));
                                    self.put(id, name, v);
                                }
                                "color" => {
                                    let [r, g, b, _] = color_of(&v).to_be_bytes();
                                    c.set_tint([r, g, b].map(|v| f32::from(v) / 255.0));
                                }
                                "danceEvery" => c.set_bop(n),
                                "holdTimer" => c.keep_pose(),
                                _ => self.put(id, name, v),
                            }
                        }
                    }
                }
            }
            Kind::Prop(i) => {
                let i = *i;
                if let Some(sub) = self.raw(id, "@sub").id() {
                    return self.native_set(sub, name, v, cx);
                }
                if name == "cameras" || name == "camera" {
                    let first = if let V::List(l) = &v { l.borrow().first().cloned().unwrap_or(V::Null) } else { v };
                    let world = !matches!(first.id().and_then(|i| self.objs.get(i)).map(|o| &o.kind), Some(Kind::Camera(Cam::Hud | Cam::Cutscene)));
                    if let Some(l) = cx.scene.stage.data.layers.get_mut(i) {
                        // Na câmera do HUD ele fica parado na tela, por baixo das notas, e a do mundo não o arrasta.
                        if !world {
                            l.scroll = [1.0; 2];
                        }
                        (l.screen, l.over_hud) = (!world, matches!(first.id().and_then(|i| self.objs.get(i)).map(|o| &o.kind), Some(Kind::Camera(Cam::Cutscene))));
                    }
                    return;
                }
                if name == "flipX" {
                    if let Some(l) = cx.scene.stage.data.layers.get_mut(i) {
                        l.flip_x = v.truth();
                    }
                    return;
                }
                let Some(s) = cx.scene.stage.states.get_mut(i) else { return };
                match name {
                    "x" => s.x = Some(sane(n)),
                    "y" => s.y = Some(sane(n)),
                    "alpha" => s.alpha = Some(sane(n).clamp(0.0, 1.0)),
                    "visible" => s.visible = v.truth(),
                    _ => self.put(id, name, v),
                }
            }
            Kind::Camera(cam) => match (name, *cam) {
                ("alpha", Cam::Hud) => cx.stage.hud_alpha = n.clamp(0.0, 1.0),
                ("zoom", Cam::World) if n > 0.0 => (cx.stage.zoom, cx.stage.zooming) = (sane(n), None),
                ("filters", c) => cx.stage.filters[c as usize] = v,
                _ => self.put(id, name, v),
            },
            Kind::Strumline(side) => {
                let s = &mut cx.stage.strums[*side];
                match name {
                    "x" => s.x = n,
                    "y" => s.y = n,
                    "alpha" => s.alpha = n.clamp(0.0, 1.0),
                    "visible" => s.visible = v.truth(),
                    _ => self.put(id, name, v),
                }
            }
            Kind::Strum(side, i) => {
                let line = &mut cx.stage.strums[*side];
                let (x, y) = (line.x + *i as f64 * STRUM_STEP, line.y);
                let c = &mut line.cols[*i];
                match name {
                    "x" => c.x = n - x,
                    "y" => c.y = n - y,
                    "alpha" => c.alpha = n.clamp(0.0, 1.0),
                    "angle" => c.angle = n,
                    "visible" => c.visible = v.truth(),
                    _ => self.put(id, name, v),
                }
            }
            // A `Strumline` que um script põe no lugar da do jogo é sempre outra igual: vale a daqui.
            Kind::Play if matches!(name, "playerStrumline" | "opponentStrumline") => {}
            Kind::Play if name == "health" => cx.scene.ask_health(n),
            _ => self.put(id, name, v),
        }
    }

    fn set_camera(&mut self, id: Id, cam: Cam) {
        let Some(s) = self.sprite_mut(id) else { return };
        s.cam = cam;
        if let Gfx::Group(all) = &s.gfx {
            all.clone().into_iter().for_each(|c| self.set_camera(c, cam));
        }
    }

    // -------------------------------------------------------------------------------------------- métodos

    /// Põe `what` em cena.
    fn show(&mut self, what: &V, cx: &mut Cx) {
        let Some(id) = what.id() else { return };
        match self.objs.get_mut(id).map(|o| &mut o.kind) {
            Some(Kind::Sprite(s)) => {
                if !s.added {
                    cx.stage.turn += 1;
                    (s.added, s.turn) = (true, cx.stage.turn);
                }
            }
            Some(Kind::Inst(_)) if !cx.stage.updated.contains(&id) => cx.stage.updated.push(id),
            _ => {}
        }
    }

    pub fn native_method(&mut self, id: Id, name: &str, args: Vec<V>, cx: &mut Cx) -> V {
        let Some(o) = self.objs.get_mut(id) else { return V::Null };
        let arg = |i: usize| args.get(i).cloned().unwrap_or(V::Null);
        let num = |i: usize| args.get(i).map_or(0.0, V::num);
        let opt = |i: usize| args.get(i).and_then(V::number);
        let ease = |i: usize| args.get(i).and_then(V::text).map_or(Ease::Linear, |e| Ease::parse(e, ""));
        match &mut o.kind {
            Kind::Plain => {
                // Um ponto (`scale`, `offset`, `scrollFactor`, um `FlxPoint`).
                match name {
                    "bind" => self.bind_save(id, args.first().and_then(V::text).unwrap_or("")),
                    "setFilters" => {
                        if id == cx.stage.game {
                            cx.stage.filters[3] = arg(0);
                        }
                    }
                    "setAdjustColor" => {
                        for (i, k) in ["brightness", "hue", "contrast", "saturation"].into_iter().enumerate() {
                            self.put(id, k, V::Num(num(i)));
                        }
                    }
                    "setFloat" => self.put(id, args.first().and_then(V::text).unwrap_or(""), arg(1)),
                    "getFloat" => return self.raw(id, args.first().and_then(V::text).unwrap_or("")),
                    "getInt" | "getFloatValue" | "getBool" | "getString" | "getDynamic" => {
                        let v = self.event_field(id, args.first().and_then(V::text).unwrap_or("")).unwrap_or(V::Null);
                        // Alguns charts gravam os números como texto.
                        let number = v.number().or_else(|| v.text()?.trim().parse().ok());
                        return if name == "getInt" { number.map_or(V::Null, |n| V::Num(n.trunc())) } else { v };
                    }
                    "set" => {
                        let (x, y) = (num(0), opt(1).unwrap_or(num(0)));
                        self.put(id, "x", V::Num(x));
                        self.put(id, "y", V::Num(if args.is_empty() { 0.0 } else { y }));
                    }
                    "add" => {
                        for (i, k) in ["x", "y"].into_iter().enumerate() {
                            let v = self.raw(id, k).num() + num(i);
                            self.put(id, k, V::Num(v));
                        }
                    }
                    "copyFrom" => {
                        for k in ["x", "y"] {
                            let v = args.first().and_then(V::id).map_or(V::Num(0.0), |p| self.raw(p, k));
                            self.put(id, k, v);
                        }
                    }
                    _ => {}
                }
                V::Obj(id)
            }
            Kind::Map(all) => match name {
                "exists" => V::Bool(all.iter().any(|p| p.0.same(&arg(0)))),
                "get" => all.iter().find(|p| p.0.same(&arg(0))).map_or(V::Null, |p| p.1.clone()),
                "set" => {
                    map_set(all, arg(0), arg(1));
                    V::Null
                }
                "remove" => {
                    let before = all.len();
                    all.retain(|p| !p.0.same(&arg(0)));
                    V::Bool(all.len() < before)
                }
                "size" => V::Num(all.len() as f64),
                "keys" => V::list(all.iter().map(|p| p.0.clone()).collect()),
                "values" => V::list(all.iter().map(|p| p.1.clone()).collect()),
                _ => V::Null,
            },
            Kind::Signal(all) => {
                match name {
                    "add" | "addOnce" => all.push((arg(0), name == "addOnce")),
                    "remove" => all.retain(|s| !s.0.same(&arg(0))),
                    "removeAll" => all.clear(),
                    _ => {}
                }
                V::Null
            }
            Kind::Timer => {
                match name {
                    "start" => {
                        let loops = opt(2).map_or(1, |n| n.max(0.0) as u32);
                        cx.stage.timers.retain(|t| t.id != id);
                        cx.stage.timer(id, opt(0).unwrap_or(1.0), loops, arg(1), None);
                    }
                    "cancel" | "destroy" => {
                        cx.stage.timers.retain(|t| t.id != id);
                        cx.stage.tweens.retain(|t| t.id != id);
                    }
                    _ => {}
                }
                V::Obj(id)
            }
            Kind::Sequence => {
                if matches!(name, "destroy" | "cancel" | "stop") {
                    cx.stage.timers.retain(|t| t.of != Some(id));
                }
                V::Null
            }
            Kind::Conductor(b) => {
                match name {
                    "mapTimeChanges" => {
                        let V::List(all) = arg(0) else { return V::Null };
                        let changes = all.borrow().iter().filter_map(V::id).map(|c| (self.raw(c, "t").num(), self.raw(c, "bpm").num())).filter(|c| c.1 > 0.0).collect();
                        if let Some(Kind::Conductor(b)) = self.objs.get_mut(id).map(|o| &mut o.kind) {
                            b.changes = changes;
                        }
                    }
                    "update" => {
                        let beats = b.advance(num(0));
                        for _ in 0..beats {
                            self.dispatch(id, "onBeatHit", &[], cx);
                        }
                    }
                    _ => {}
                }
                V::Null
            }
            Kind::Shake(s) => {
                match name {
                    "start" => {
                        **s = Shake { target: args.first().and_then(V::id), left: opt(1).filter(|d| *d > 0.0).map(sane), every: sane(opt(2).unwrap_or(0.04)).max(0.001), timer: 0.0, force: sane(opt(3).unwrap_or(0.0)) };
                        if let Some(t) = args.first().and_then(V::id).and_then(|t| self.sprite(t)).map(|s| [s.x, s.y]) {
                            self.set_pair(id, "initialOffset", t);
                        }
                    }
                    "stop" => {
                        let (target, base) = (s.target.take(), self.pair(id, "initialOffset"));
                        if let Some(t) = target.and_then(|t| self.sprite_mut(t)) {
                            [t.x, t.y] = base;
                        }
                    }
                    _ => {}
                }
                V::Null
            }
            Kind::Sound(s) => {
                match name {
                    "play" => {
                        let then = (s.path.clone(), arg(0).truth());
                        if let Some(p) = &then.0 {
                            let data = cx.stage.sounds.get(p).cloned();
                            if let Some(s) = self.sound_mut(id) {
                                s.play(then.1, data, cx.play);
                            }
                        }
                    }
                    "stop" | "destroy" | "kill" => s.stop(),
                    "pause" => s.pause(true),
                    "resume" => s.pause(false),
                    "fadeIn" => s.fade(opt(1).unwrap_or(0.0), opt(2).unwrap_or(1.0), opt(0).unwrap_or(1.0), arg(3)),
                    "fadeOut" => {
                        let now = s.volume;
                        s.fade(now, opt(1).unwrap_or(0.0), opt(0).unwrap_or(1.0), arg(2));
                    }
                    _ => {}
                }
                V::Obj(id)
            }
            Kind::Controls => match (name, args.first().and_then(V::text)) {
                ("getDialogueNameFromToken", Some("CUTSCENE_ADVANCE" | "ACCEPT")) => V::str("ENTER"),
                ("getDialogueNameFromToken", Some("BACK")) => V::str("ESC"),
                _ => V::str(""),
            },
            Kind::Camera(cam) => {
                let cam = *cam;
                let i = cam as usize;
                match name {
                    "fade" => cx.stage.fade(i, color_of(&args.first().cloned().unwrap_or(V::Num(f64::from(0xFF00_0000u32)))), opt(1).unwrap_or(1.0), arg(2).truth(), arg(3), arg(4).truth()),
                    "flash" => cx.stage.fade(i, color_of(&args.first().cloned().unwrap_or(V::Num(f64::from(0xFFFF_FFFFu32)))), opt(1).unwrap_or(1.0), true, arg(2), true),
                    "shake" => {
                        let (force, secs) = (sane(opt(0).unwrap_or(0.05)), sane(opt(1).unwrap_or(0.5)));
                        if cam == Cam::World {
                            cx.scene.camera.shake(force, secs);
                        } else {
                            cx.stage.shake = (force, secs);
                        }
                    }
                    "stopFade" | "stopFX" => cx.stage.fades[i] = None,
                    _ => {}
                }
                V::Null
            }
            Kind::Stage => match name {
                "getBoyfriend" => V::Obj(cx.stage.chars[PLAYER]),
                "getDad" | "getOpponent" => V::Obj(cx.stage.chars[OPPONENT]),
                "getGirlfriend" if cx.scene.girlfriend.is_none() => V::Null,
                "getGirlfriend" => V::Obj(cx.stage.chars[GIRLFRIEND]),
                "getNamedProp" => match cx.scene.stage.layer_index(args.first().and_then(V::text).unwrap_or("")) {
                    Some(i) => self.prop(i, cx),
                    None => V::Null,
                },
                "add" => {
                    self.show(&arg(0), cx);
                    V::Null
                }
                _ => V::Null,
            },
            Kind::Play => {
                match name {
                    "add" => self.show(&arg(0), cx),
                    "remove" => drop(self.method(&arg(0), "destroy", Vec::new(), cx)),
                    "tweenCameraToPosition" => {
                        let to = vec2(sane(num(0)), sane(num(1)));
                        cx.stage.pan_to(to, sane(num(2)), ease(3));
                    }
                    "tweenCameraZoom" => {
                        // Sem `direct`, o número multiplica o zoom do cenário.
                        let base = if arg(2).truth() { 1.0 } else { cx.scene.stage.data.default_zoom };
                        cx.stage.zoom_to(sane(opt(0).unwrap_or(1.0)) * base, sane(num(1)), ease(3));
                    }
                    "startCountdown" => {
                        // O script da música é ouvido outra vez, e ainda pode segurar a contagem.
                        if !self.countdown(cx) {
                            cx.stage.ask.countdown = Some(false);
                        }
                    }
                    "endSong" => cx.stage.ask.end = true,
                    "refresh" => {}
                    _ => unknown("PlayState", name),
                }
                V::Null
            }
            Kind::Char(who) => {
                let who = *who;
                self.char_method(who, name, &args, cx)
            }
            Kind::Prop(i) => {
                let i = *i;
                if let Some(sub) = self.raw(id, "@sub").id() {
                    return self.native_method(sub, name, args, cx);
                }
                match name {
                    "loadGraphic" | "loadTexture" => self.swap_prop(id, i, args.first().and_then(V::text).unwrap_or(""), cx),
                    "playAnimation" => {
                        let layer = cx.scene.stage.data.layers.get(i).map(|l| l.name.clone()).unwrap_or_default();
                        cx.scene.stage.play_layer_anim(&layer, args.first().and_then(V::text).unwrap_or(""));
                    }
                    "setPosition" => {
                        self.native_set(id, "x", arg(0), cx);
                        self.native_set(id, "y", arg(1), cx);
                    }
                    "setGraphicSize" => {
                        let Some([w, h]) = cx.scene.stage.layer_size(i) else { return V::Null };
                        let (x, y) = (sane(num(0)) / w.max(1.0), sane(num(1)) / h.max(1.0));
                        let scale = if num(0) <= 0.0 { [y, y] } else if num(1) <= 0.0 { [x, x] } else { [x, y] };
                        cx.scene.stage.states[i].scale = Some(scale);
                    }
                    _ => {}
                }
                V::Obj(id)
            }
            Kind::Anim(of) => {
                let of = *of;
                match name {
                    "play" => self.method(&V::Obj(of), "playAnimation", args, cx),
                    "addByPrefix" | "addByFrameLabel" | "addBySymbol" | "addByIndices" | "addByFrameLabelIndices" => {
                        let label = args.get(1).and_then(V::text).map(str::to_owned);
                        let listed = name.ends_with("Indices");
                        let indices: Vec<u32> = match args.get(2) {
                            Some(V::List(l)) if listed => l.borrow().iter().map(|n| n.num().max(0.0) as u32).collect(),
                            _ => Vec::new(),
                        };
                        // `addByIndices(nome, prefixo, [quadros], sufixo, qps, repete)`.
                        let at = if name == "addByIndices" { 4 } else if listed { 3 } else { 2 };
                        let usual = !name.starts_with("addByFrameLabel") && name != "addBySymbol";
                        let looped = args.get(at + 1).map_or(usual, V::truth);
                        let (who, fps) = (args.first().and_then(V::text).unwrap_or("").to_owned(), sane(opt(at).unwrap_or(24.0)));
                        if let Some(s) = self.sprite_mut(of) {
                            s.gfx.add_anim(&who, label.as_deref(), &indices, fps, looped);
                        }
                        V::Null
                    }
                    "stop" | "finish" => V::Null,
                    _ => V::Null,
                }
            }
            Kind::Sprite(_) => self.sprite_method(id, name, args, cx),
            Kind::Event(canceled) => {
                *canceled |= matches!(name, "cancel" | "cancelEvent");
                V::Null
            }
            Kind::Inst(_) => match self.raw(id, HOST).id() {
                Some(host) => self.native_method(host, name, args, cx),
                None => V::Null,
            },
            Kind::Strumline(side) => match (name, args.first().and_then(V::number)) {
                ("getByIndex", Some(i)) if (0.0..4.0).contains(&i) => V::Obj(cx.stage.strum_ids[*side][i as usize]),
                _ => V::Null,
            },
            Kind::CurAnim(_) | Kind::Strum(..) => V::Null,
        }
    }

    /// `onCountdownStart` no script da música. `true` = ele segurou a contagem.
    pub fn countdown(&mut self, cx: &mut Cx) -> bool {
        self.held("onCountdownStart", cx)
    }

    /// Chama uma função da música com um evento que ela pode cancelar.
    pub fn held(&mut self, name: &str, cx: &mut Cx) -> bool {
        let song = self.raw(cx.stage.play, "@song");
        let Some(song) = song.id() else { return false };
        if self.script_func(song, name).is_none() {
            return false;
        }
        let event = self.add(Kind::Event(false));
        self.method(&V::Obj(song), name, vec![V::Obj(event)], cx);
        matches!(self.objs.get(event).map(|o| &o.kind), Some(Kind::Event(true)))
    }

    fn char_method(&mut self, who: usize, name: &str, args: &[V], cx: &mut Cx) -> V {
        let Some(c) = actor(cx.scene, who) else { return V::Null };
        let txt = |i: usize| args.get(i).and_then(V::text).unwrap_or("");
        let flag = |i: usize| args.get(i).is_some_and(V::truth);
        match name {
            "playAnimation" => drop(c.pose(txt(0), flag(1))),
            "playSingAnimation" => {
                let Some(dir) = Direction::ALL.get(args.first().map_or(0.0, V::num) as usize) else { return V::Null };
                let suffix = args.get(2).and_then(V::text).filter(|s| !s.is_empty()).map(|s| format!("-{s}")).unwrap_or_default();
                let anim = format!("{}{suffix}", crate::character::sing_anim_str(*dir, flag(1)));
                c.pose(&anim, true);
            }
            "dance" => c.bop(flag(0)),
            "getCurrentAnimation" => return V::str(c.current_anim()),
            "isAnimationFinished" => return V::Bool(c.anim_finished()),
            "hasAnimation" => return V::Bool(c.has_anim(txt(0))),
            "isSinging" => return V::Bool(c.is_singing()),
            "setPosition" => c.pos = vec2(sane(args.first().map_or(0.0, V::num)), sane(args.get(1).map_or(0.0, V::num))),
            _ => unknown("personagem", name),
        }
        V::Null
    }

    /// Troca a imagem de um prop do cenário: ele some, e um sprite no mesmo lugar aparece.
    fn swap_prop(&mut self, id: Id, i: usize, path: &str, cx: &mut Cx) {
        let (Some(l), Some(s)) = (cx.scene.stage.data.layers.get(i).cloned(), cx.scene.stage.states.get_mut(i)) else { return };
        let sub = self.new_sprite(s.x.unwrap_or(l.x).into(), s.y.unwrap_or(l.y).into());
        s.visible = false;
        let alpha = s.alpha.unwrap_or(l.alpha);
        self.picture(sub, "image", path, cx);
        self.set_pair(sub, "scale", l.scale.map(f64::from));
        self.set_pair(sub, "scrollFactor", l.scroll.map(f64::from));
        if let Some(s) = self.sprite_mut(sub) {
            (s.z, s.alpha, s.blend, s.fitted, s.flip_x) = (l.z.into(), alpha.into(), l.blend, true, l.flip_x);
        }
        self.show(&V::Obj(sub), cx);
        self.put(id, "@sub", V::Obj(sub));
    }

    fn sprite_method(&mut self, id: Id, name: &str, args: Vec<V>, cx: &mut Cx) -> V {
        let num = |i: usize| args.get(i).map_or(0.0, V::num);
        let opt = |i: usize| args.get(i).and_then(V::number);
        let txt = |i: usize| args.get(i).and_then(V::text).unwrap_or("");
        let me = V::Obj(id);
        let Some(s) = self.sprite_mut(id) else { return V::Null };
        match name {
            "loadTexture" | "loadGraphic" => self.picture(id, "image", txt(0), cx),
            "loadSparrow" => self.picture(id, "sheet", txt(0), cx),
            "loadTextureAtlas" => self.picture(id, "atlas", txt(0), cx),
            "makeGraphic" | "makeSolidColor" => {
                let color = args.get(2).map_or(0xFFFF_FFFF, color_of);
                (s.gfx, s.size, s.color, s.fitted) = (Gfx::Solid, [sane(num(0)), sane(num(1))], color & 0xFFFF_FF00, true);
                s.alpha *= f64::from(color & 0xFF) / 255.0;
            }
            "setPosition" => {
                self.native_set(id, "x", V::Num(num(0)), cx);
                self.native_set(id, "y", V::Num(num(1)), cx);
            }
            "screenCenter" => {
                let [w, h] = ["width", "height"].map(|k| self.native_get(id, k, cx).num());
                let axes = opt(0).unwrap_or(17.0) as i64;
                let (x, y) = ((f64::from(W) - w) / 2.0, (f64::from(H) - h) / 2.0);
                if axes & 1 != 0 {
                    self.native_set(id, "x", V::Num(x), cx);
                }
                if axes & 16 != 0 {
                    self.native_set(id, "y", V::Num(y), cx);
                }
            }
            "setGraphicSize" => {
                let [w, h] = s.size.map(|v| f64::from(v).max(1.0));
                let (x, y) = (num(0) / w, num(1) / h);
                let scale = if num(0) <= 0.0 { [y, y] } else if num(1) <= 0.0 { [x, x] } else { [x, y] };
                self.set_pair(id, "scale", scale);
            }
            "updateHitbox" => {
                s.fitted = true;
                self.set_pair(id, "offset", [0.0; 2]);
            }
            // A parte vazia da barra não é desenhada.
            "createImageBar" => self.picture(id, "image", txt(1), cx),
            "createFilledBar" => s.color = args.get(1).map_or(0x00FF_0000, color_of) & 0xFFFF_FF00,
            "setRange" => {
                self.put(id, "min", V::Num(num(0)));
                self.put(id, "max", V::Num(num(1)));
            }
            "centerOffsets" => self.set_pair(id, "offset", [0.0; 2]),
            "destroy" | "kill" => {
                let group = if let Gfx::Group(all) = &s.gfx { all.clone() } else { Vec::new() };
                (s.added, s.gfx) = (false, Gfx::None);
                cx.stage.tweens.retain(|t| t.target != Some(id));
                for c in group {
                    self.sprite_method(c, name, Vec::new(), cx);
                }
            }
            "add" => {
                let Some(c) = args.first().and_then(V::id) else { return me };
                let (at, cam) = ([s.x, s.y], s.cam);
                if let Gfx::Group(all) = &mut s.gfx {
                    all.push(c);
                }
                self.show(&V::Obj(c), cx);
                self.set_camera(c, cam);
                if let Some(c) = self.sprite_mut(c) {
                    c.group = Some(id);
                    c.x += at[0];
                    c.y += at[1];
                }
            }
            "playAnimation" => {
                let done = s.gfx.play(txt(0), args.get(1).is_some_and(V::truth));
                if done {
                    s.was_finished = false;
                } else {
                    unknown("animação", txt(0));
                }
            }
            "getCurrentAnimation" => return V::str(s.gfx.current().unwrap_or("")),
            "isAnimationFinished" => return V::Bool(s.gfx.finished()),
            "hasAnimation" => return V::Bool(s.gfx.has(txt(0))),
            "getDefaultSymbol" => return V::Null,
            "setFormat" => {
                let (font, heights, blank) = cx.stage.font(txt(0));
                let Some(Gfx::Text(t)) = self.sprite_mut(id).map(|s| &mut s.gfx) else { return me };
                (t.font, t.heights, t.blank) = (font, heights, blank);
                t.size = opt(1).map_or(t.size, sane).clamp(1.0, 400.0);
                if let Some(c) = args.get(2).filter(|c| !c.is_null()) {
                    // A opacidade da cor não vale para o texto, só a do sprite.
                    t.color = color_of(c) & 0xFFFF_FF00;
                }
                if let Some(a) = args.get(3).and_then(V::text) {
                    t.align = align_of(a);
                }
                if args.get(4).and_then(V::text).is_some_and(|b| b.starts_with("OUTLINE")) {
                    t.outline = Some((args.get(5).map_or(0x0000_00FF, color_of), 1.0));
                }
            }
            "resetText" => {
                let Gfx::Text(t) = &mut s.gfx else { return me };
                (t.target, t.shown, t.typing) = (spoken(txt(0)), 0, None);
            }
            "start" => {
                cx.stage.begun += 1;
                let Gfx::Text(t) = &mut s.gfx else { return me };
                t.typing = Some((opt(0).map_or(0.05, sane).max(0.0), 0.0));
            }
            "skip" => {
                let Gfx::Text(t) = &mut s.gfx else { return me };
                if t.typing.is_some() {
                    t.shown = usize::MAX;
                }
            }
            "getMidpoint" | "getGraphicMidpoint" => {
                let [x, y, w, h] = ["x", "y", "width", "height"].map(|k| self.native_get(id, k, cx).num());
                return self.point(x + w / 2.0, y + h / 2.0);
            }
            _ => {}
        }
        me
    }
}

/// Campo com o lado para que uma `FlxBar` enche.
pub(super) const BAR: &str = "@barra";

/// O pedaço à mostra de uma `FlxBar`, em pixels da imagem dela.
pub(super) fn bar_clip(m: &Machine, id: Id, size: [f32; 2]) -> Option<[f32; 4]> {
    let way = m.raw(id, BAR);
    let way = way.text()?;
    let [low, high, now] = ["min", "max", "value"].map(|k| m.raw(id, k).num());
    let k = if high > low { sane((now - low) / (high - low)).clamp(0.0, 1.0) } else { 0.0 };
    let [w, h] = size;
    Some(match way {
        "BOTTOM_TO_TOP" => [0.0, h * (1.0 - k), w, h * k],
        "TOP_TO_BOTTOM" => [0.0, 0.0, w, h * k],
        "RIGHT_TO_LEFT" => [w * (1.0 - k), 0.0, w * k, h],
        _ => [0.0, 0.0, w * k, h],
    })
}

fn align_of(name: &str) -> Align {
    match name {
        "center" => Align::Center,
        "right" => Align::Right,
        _ => Align::Left,
    }
}

impl Beats {
    /// Quantos beats passaram até `ms`.
    fn advance(&mut self, ms: f64) -> u32 {
        // Um laço da música volta ao começo.
        let (mut beat, mut from, mut bpm) = (0.0, 0.0, 100.0);
        for (i, &(t, b)) in self.changes.iter().enumerate() {
            if i > 0 && t > ms {
                break;
            }
            beat += (t - from).max(0.0) * bpm / 60_000.0;
            (from, bpm) = (t, b);
        }
        let now = (beat + (ms - from) * bpm / 60_000.0).floor();
        let passed = if now < self.beat { 0.0 } else { (now - self.beat).min(8.0) };
        self.beat = now;
        passed as u32
    }
}
