//! Cena da partida: stage + Boyfriend + Girlfriend + oponente + câmera,
//! reagindo aos [`GameEvent`]s do [`Gameplay`](crate::rhythm::Gameplay) e ao
//! beat do [`Conductor`].
//!
//! Uso no laço do PlayState:
//! ```ignore
//! for ev in gameplay.update(song_ms, &input) { scene.on_event(&ev); }
//! scene.update(dt, song_ms, &conductor, &chart, player_holding, opponent_holding);
//! scene.render_world(&mut out);             // câmera do mundo (macroquad: `scene.draw_world()`)
//! // HUD por cima: `render::render_gameplay_hud` com `hud_zoom: scene.hud_zoom()` e `icons: Some(&scene.icons)`
//! ```
//!
//! Texturas (stage, personagens, ícones) vêm de um [`TextureStore`]: [`PlayScene::load_with`] + [`PlayScene::release`].
//! [`PlayScene::load`] usa o painter global do macroquad e devolve as texturas do mundo sozinho no `Drop`.

use crate::cans::Cans;
use crate::prop_rain::PropRain;
use crate::character::{Character, CharacterData};
use crate::color_adjust::AdjustStore;
use crate::healthicon::{HealthIcon2D, HealthIcons2D};
use crate::lua_runtime::{LuaAction, LuaScripts};
use crate::chart::{self, Chart, Side};
use crate::rhythm::{Conductor, GameEvent, Gameplay, NoteState};
use crate::noteskin::NoteSkin2D;
use crate::render::{Layout, BAR_BORDER, VIRTUAL_H};
use crate::stage::{find_stage_asset, CharSlot, Stage, StageCamera, StageData};
use crate::gfx::{RenderList, TextureStore, View};
use crate::fight::{Blow, Fight, Ring};
use crate::gfx::mq::color_u32;
use crate::song_fx::{SongFx, Swinger};
use crate::stage_look::SongContext;
use crate::stage_script::{Behavior, Rain, ScriptAction, StageScript, Target};
use macroquad::prelude::*;

/// Quem a câmera está focando.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Player,
    Opponent,
    Girlfriend,
}

/// Quanto dura a pose do Pico atingido pela lata, antes de ele piscar.
const HURT_SECS: f32 = 1.0;

pub struct PlayScene {
    pub stage: Stage,
    pub boyfriend: Character,
    pub girlfriend: Option<Character>,
    pub opponent: Character,
    pub camera: StageCamera,
    /// Ícones da barra de vida (jogador e oponente).
    pub icons: HealthIcons2D,
    /// Setas próprias da música (`noteStyle` do v0.8: `pixel` na semana 6). `None` = as comuns.
    pub note_skin: Option<NoteSkin2D>,
    pub focus: Focus,
    /// O oponente é a própria GF (Tutorial): usa o lugar dela.
    opponent_is_gf: bool,
    last_beat: Option<i64>,
    /// Acertos seguidos (GF fica triste num miss depois de combo > 5).
    streak: u32,
    /// Próximo evento do chart a disparar (`PlayAnimation`, `ZoomCamera`).
    next_event: usize,
    /// Comportamento do stage (relâmpago, trem...).
    pub script: StageScript,
    /// Sons pedidos pelo script, para o laço principal tocar.
    pending_sounds: Vec<std::path::PathBuf>,
    /// Transição de zoom do evento `ZoomCamera`.
    zoom_tween: Option<ZoomTween>,
    /// Bump de zoom da câmera/HUD a cada compasso (opção Camera Zoom).
    pub camera_bumps: bool,
    /// Scripts Lua da música (sandbox); vazio em [`PlayScene::placeholder`].
    pub lua: LuaScripts,
    last_step: Option<i64>,
    /// Último step em que os props do cenário dançaram (a contagem também conta: pode ser negativo).
    dance_step: Option<i64>,
    /// Stage/personagens carregados no painter global do macroquad ([`PlayScene::load`]): o `Drop` devolve.
    global_textures: bool,
    /// Luta de Blazin', quando os dois são lutadores.
    pub fight: Option<Fight>,
    /// Latas de 2hot.
    pub cans: Option<Cans>,
    /// Objetos que caem num trecho da música.
    pub prop_rain: Option<PropRain>,
    /// O que o script da música faz com a câmera, as setas e o cenário.
    pub fx: SongFx,
    /// Quanto a GF está fora do lugar por causa dele.
    gf_shift: f32,
    /// Evento de velocidade da câmera: `(de, até, começo, duração em ms, curva)`.
    follow_tween: Option<(f32, f32, f64, f64, Ease)>,
    /// A velocidade da câmera no começo da música.
    first_speed: f32,
    /// Quem está na frente na luta.
    front: Side,
    /// Ícones do evento `SetHealthIcon`, carregados com a cena: trocam de lugar com o atual.
    spare_icons: Vec<(Side, HealthIcon2D)>,
    /// Os ícones do começo, para o reinício.
    first_icons: [String; 2],
    bop: CameraBop,
    /// Buffer das ações do cenário em cada frame.
    script_actions: Vec<ScriptAction>,
    /// Quanto da música já passou (0..1).
    progress: f32,
}

/// Evento `SetCameraBop`: a cada quantos steps a câmera pulsa, com que atraso e força.
#[derive(Debug, Clone, Copy, PartialEq)]
struct CameraBop {
    every: i64,
    offset: i64,
    intensity: f32,
}

impl Default for CameraBop {
    fn default() -> Self {
        Self { every: 16, offset: 0, intensity: 1.0 }
    }
}

impl CameraBop {
    /// `{rate, offset (beats), intensity}`.
    fn from_event(v: &serde_json::Value) -> Self {
        let num = |k: &str, or: f64| v.get(k).and_then(|v| v.as_f64().or_else(|| v.as_str()?.trim().parse().ok())).filter(|n| n.is_finite()).unwrap_or(or);
        let steps = |beats: f64| (beats * 4.0).round() as i64;
        Self { every: steps(num("rate", 4.0)), offset: steps(num("offset", 0.0)), intensity: num("intensity", 1.0).clamp(0.0, 20.0) as f32 }
    }

    fn hits(&self, step: i64) -> bool {
        self.every > 0 && self.intensity > 0.0 && (step + self.offset).rem_euclid(self.every) == 0
    }
}

/// Zoom animado do evento `ZoomCamera` (v0.8).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ZoomTween {
    pub from: f32,
    pub to: f32,
    pub start_ms: f64,
    pub duration_ms: f64,
    pub ease: Ease,
}

/// Curvas de easing do Flixel usadas nos eventos.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Ease {
    Linear,
    /// Potência (quad=2, cube=3, quart=4, quint=5), direção.
    Power(i32, EaseDir),
    Sine(EaseDir),
    Expo(EaseDir),
    Circ(EaseDir),
    /// Passa do ponto e volta.
    Back(EaseDir),
    Elastic(EaseDir),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EaseDir {
    In,
    Out,
    InOut,
}

impl Ease {
    /// `ease`/`easeDir` do v0.8 (`"quart"` + `"Out"`, ou `"quartOut"`).
    pub fn parse(ease: &str, dir: &str) -> Self {
        let full = format!("{ease}{dir}").to_lowercase();
        let (base, dir) = if let Some(b) = full.strip_suffix("inout") {
            (b, EaseDir::InOut)
        } else if let Some(b) = full.strip_suffix("out") {
            (b, EaseDir::Out)
        } else if let Some(b) = full.strip_suffix("in") {
            (b, EaseDir::In)
        } else {
            (full.as_str(), EaseDir::In)
        };
        match base {
            "quad" => Ease::Power(2, dir),
            "cube" => Ease::Power(3, dir),
            "quart" => Ease::Power(4, dir),
            "quint" => Ease::Power(5, dir),
            "sine" => Ease::Sine(dir),
            "expo" => Ease::Expo(dir),
            "circ" => Ease::Circ(dir),
            "back" => Ease::Back(dir),
            "elastic" => Ease::Elastic(dir),
            _ => Ease::Linear,
        }
    }

    pub fn apply(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        let curve = |f: &dyn Fn(f32) -> f32, dir: EaseDir| match dir {
            EaseDir::In => f(t),
            EaseDir::Out => 1.0 - f(1.0 - t),
            EaseDir::InOut => {
                if t < 0.5 { f(t * 2.0) / 2.0 } else { 1.0 - f((1.0 - t) * 2.0) / 2.0 }
            }
        };
        match self {
            Ease::Linear => t,
            Ease::Power(n, d) => curve(&|x| x.powi(n), d),
            Ease::Sine(d) => curve(&|x| 1.0 - (x * std::f32::consts::FRAC_PI_2).cos(), d),
            Ease::Circ(d) => curve(&|x| 1.0 - (1.0 - x * x).max(0.0).sqrt(), d),
            Ease::Back(d) => curve(&|x| x * x * (2.70158 * x - 1.70158), d),
            Ease::Elastic(d) => curve(
                &|x| match x {
                    0.0 | 1.0 => x,
                    _ => -(2f32.powf(10.0 * (x - 1.0)) * ((x - 1.1) * std::f32::consts::TAU / 0.4).sin()),
                },
                d,
            ),
            Ease::Expo(d) => curve(&|x| if x == 0.0 { 0.0 } else { 2f32.powf(10.0 * (x - 1.0)) }, d),
        }
    }
}

fn seed_from_time() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1)
}

/// Nomes efetivos (com os padrões do FNF) para bf/oponente/gf/stage.
pub fn scene_names(chart: &Chart) -> (String, String, String, String) {
    let pick = |v: &Option<String>, d: &str| v.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| d.into());
    (pick(&chart.player1, "bf"), pick(&chart.player2, "dad"), pick(&chart.gf, "gf"), pick(&chart.stage, "stage"))
}

impl PlayScene {
    /// Monta a cena a partir dos personagens/stage já carregados.
    pub fn assemble(stage: Stage, mut bf: Character, mut gf: Character, mut opponent: Character) -> Self {
        let stage_name = stage.name.clone();
        let d = &stage.data;
        // Oponente que é a própria GF (Tutorial): fica no lugar dela e a GF some.
        let opponent_is_gf = opponent.name.starts_with("gf");
        // Cada lugar do cenário só mexe no personagem dele.
        let slots = d.slots.unwrap_or_default();
        let op_slot = if opponent_is_gf { slots.girlfriend } else { slots.opponent };
        for (c, s) in [(&mut bf, slots.boyfriend), (&mut gf, slots.girlfriend), (&mut opponent, op_slot)] {
            c.data.scale *= s.scale;
            c.alpha = s.alpha;
        }
        let v = |p: [f32; 2]| vec2(p[0], p[1]);
        // Stage v0.8 dá a posição dos pés; personagens antigos (Psych) num stage
        // v0.8 ficam com os pés lá também, e vice-versa.
        let place = |c: &mut Character, p: [f32; 2]| {
            if d.feet_positions && !c.data.vslice {
                let size = c.size();
                c.pos = v(p) - vec2(size.x / 2.0, size.y);
            } else if !d.feet_positions && c.data.vslice {
                c.pos = v(p) + vec2(0.0, 350.0) * (c.is_player as i32 as f32);
            } else {
                c.place(v(p));
            }
        };
        place(&mut bf, d.boyfriend);
        place(&mut gf, d.girlfriend);
        place(&mut opponent, if opponent_is_gf { d.girlfriend } else { d.opponent });
        let girlfriend = (!d.hide_girlfriend && !opponent_is_gf).then_some(gf);
        let icon = |c: &Character| {
            let id = if c.data.healthicon.is_empty() { c.name.clone() } else { c.data.healthicon.clone() };
            HealthIcon2D::placeholder(&id, c.data.bar_color())
        };
        let icons = HealthIcons2D { player: icon(&bf), opponent: icon(&opponent) };
        let mut scene = Self {
            icons,
            note_skin: None,
            camera: stage.camera(),
            fx: SongFx::default(),
            gf_shift: 0.0,
            follow_tween: None,
            first_speed: stage.camera().speed,
            stage,
            boyfriend: bf,
            girlfriend,
            opponent,
            focus: Focus::Opponent,
            opponent_is_gf,
            last_beat: None,
            streak: 0,
            next_event: 0,
            script: StageScript::load(&stage_name, seed_from_time()),
            pending_sounds: Vec::new(),
            zoom_tween: None,
            camera_bumps: true,
            lua: LuaScripts::empty(),
            last_step: None,
            dance_step: None,
            global_textures: false,
            fight: None,
            cans: None,
            prop_rain: None,
            front: Side::Opponent,
            spare_icons: Vec::new(),
            first_icons: Default::default(),
            bop: CameraBop::default(),
            script_actions: Vec::new(),
            progress: 0.0,
        };
        scene.fight = {
            let (bf, op) = (&scene.boyfriend, &scene.opponent);
            Fight::between(seed_from_time(), |player, anim| if player { bf.has_anim(anim) } else { op.has_anim(anim) })
        };
        if scene.fight.is_some() {
            (scene.boyfriend.still, scene.opponent.still) = (true, true);
        }
        scene.start_script();
        scene.camera.target = scene.fixed_camera().unwrap_or_else(|| scene.focus_point(Focus::Opponent));
        scene.camera.snap();
        scene
    }

    /// Carrega no painter global do macroquad (precisa da janela). Os ícones continuam com quem descarta a
    /// cena (`HealthIcons2D::release`; no `main.rs`, o `Drop` do `PlayState`); stage e personagens voltam ao
    /// painter no `Drop` da cena.
    pub fn load(chart: &Chart) -> Self {
        match crate::gfx::mq::with_global(|p| Self::load_with(p, chart)) {
            Some(mut s) => {
                s.global_textures = true;
                s
            }
            None => Self::placeholder(chart),
        }
    }

    /// Nomes, na carga adiantada ([`crate::preload`]), da música e das partes dela: cenário e elenco.
    pub fn load_scopes(chart: &Chart) -> (String, [String; 4]) {
        let (p1, p2, gf, stage) = scene_names(chart);
        let song = chart.files.song.as_deref().unwrap_or(&chart.name);
        let own = format!("song:{song}:{}", chart.variation.as_deref().unwrap_or("default"));
        (own, [format!("stage:{stage}"), format!("char:{p2}"), format!("char:{p1}"), format!("char:{gf}")])
    }

    /// Carrega stage, personagens e ícones (`icons/icon-<id>.png`) do chart no `store` (assets ou fallback).
    /// Quem descarta a cena devolve as texturas com [`release`](Self::release).
    pub fn load_with(store: &mut dyn TextureStore, chart: &Chart) -> Self {
        let (own, _) = Self::load_scopes(chart);
        let _scope = crate::preload::scope(own);
        let (p1, p2, gf, stage) = scene_names(chart);
        let context = SongContext {
            song: chart.files.song.clone(),
            variation: chart.files.song.is_some().then(|| chart.variation.clone().unwrap_or_else(|| "default".into())),
        };
        let mut stage = Stage::load_for(store, &stage, &context);
        stage.data.resolve_optional_gf(chart.gf.as_deref());
        stage.data.hide_girlfriend |= !chart.has_girlfriend();
        let [bf_adjust, dad_adjust, gf_adjust] = stage.data.character_adjust;
        let mut s = Self::assemble(
            stage,
            Character::load_with(&mut AdjustStore::new(store, bf_adjust), &p1, true),
            if chart.has_girlfriend() {
                Character::load_with(&mut AdjustStore::new(store, gf_adjust), &gf, false)
            } else {
                Character::placeholder(&gf, CharacterData::generic(&gf), false)
            },
            Character::load_with(&mut AdjustStore::new(store, dad_adjust), &p2, false),
        );
        let (pl, op) = (&s.icons.player, &s.icons.opponent);
        let (pl_id, pl_c, op_id, op_c) = (pl.id.clone(), pl.color, op.id.clone(), op.color);
        let (pl_px, op_px) = (s.boyfriend.data.icon_pixel, s.opponent.data.icon_pixel);
        s.icons = HealthIcons2D {
            player: HealthIcon2D::load_pixel_with(store, &pl_id, pl_c, pl_px),
            opponent: HealthIcon2D::load_pixel_with(store, &op_id, op_c, op_px),
        };
        s.first_icons = [pl_id, op_id];
        for e in chart.events.iter().filter(|e| e.kind == "SetHealthIcon") {
            let Some((side, id)) = icon_event(&e.value) else { continue };
            let known = s.spare_icons.iter().any(|(s, i)| *s == side && i.id == id) || s.first_icons[(side == Side::Opponent) as usize] == id;
            if !known {
                let pixel = e.value.get("isPixel").and_then(|v| v.as_bool()).unwrap_or(false);
                let color = if side == Side::Player { pl_c } else { op_c };
                s.spare_icons.push((side, HealthIcon2D::load_pixel_with(store, id, color, pixel)));
            }
        }
        s.cans = Cans::load(store, chart, &s.stage, seed_from_time());
        let directory = s.stage.data.directory.clone();
        s.prop_rain = PropRain::load(store, &s.stage.name, directory.as_deref(), &context, seed_from_time());
        s.note_skin = chart.note_style.as_deref().and_then(|n| NoteSkin2D::load_style_with(store, n));
        s.script.set_song(&chart.name);
        s.fx = chart.files.song.as_deref().map(|n| SongFx::of_song(n, chart.variation.as_deref())).unwrap_or_default();
        // Personagens `-dark`: a versão normal só aparece no clarão, então só carrega onde há um.
        if matches!(s.script.behavior, Behavior::SpookyErect(_)) {
            let slots = s.stage.data.slots.unwrap_or_default();
            let op_slot = if s.opponent_is_gf { slots.girlfriend } else { slots.opponent };
            s.boyfriend.load_normal_layer(store, slots.boyfriend.scale);
            s.opponent.load_normal_layer(store, op_slot.scale);
            if let Some(gf) = s.girlfriend.as_mut() {
                gf.load_normal_layer(store, slots.girlfriend.scale);
            }
        }
        let floor = s.hud_floor();
        if let Some(gf) = s.girlfriend.as_mut() {
            // O apoio usa o mesmo ajuste de quem se senta nele, como o `synchronizeShader` dos scripts.
            gf.load_support(&mut AdjustStore::new(store, gf_adjust), s.script.support_layout(), floor);
        }
        // Roses: as fãs do fundo assustadas (`school.hxc`).
        if chart.name.to_lowercase().starts_with("roses") {
            s.stage.set_dance_suffix("freaks", "-scared");
        }
        let hooks: Vec<std::path::PathBuf> = s.script.lua_hooks().map(std::path::Path::to_path_buf).collect();
        s.lua = LuaScripts::load(chart, &hooks);
        s.apply_lua();
        s
    }

    /// Devolve todas as texturas (stage, personagens e ícones) ao `store` de onde vieram.
    pub fn release(&mut self, store: &mut dyn TextureStore) {
        self.release_world(store);
        self.icons.release(store);
    }

    /// Setas do `noteStyle` da música, ou `common` se ela usa as comuns.
    pub fn skin_or<'a>(&'a self, common: &'a NoteSkin2D) -> &'a NoteSkin2D {
        self.note_skin.as_ref().unwrap_or(common)
    }

    /// Stage + personagens + setas da música (sem os ícones).
    fn release_world(&mut self, store: &mut dyn TextureStore) {
        self.stage.release(store);
        self.boyfriend.release(store);
        self.opponent.release(store);
        self.spare_icons.iter_mut().for_each(|(_, i)| i.release(store));
        if let Some(mut c) = self.cans.take() {
            c.release(store);
        }
        if let Some(mut r) = self.prop_rain.take() {
            r.release(store);
        }
        if let Some(skin) = self.note_skin.take() {
            skin.release(store);
        }
        if let Some(gf) = self.girlfriend.as_mut() {
            gf.release(store);
        }
    }

    /// Tudo em fallback, sem texturas (testes / headless).
    pub fn placeholder(chart: &Chart) -> Self {
        let (p1, p2, gf, stage) = scene_names(chart);
        let ch = |n: &str, player: bool| {
            let data = CharacterData::builtin(n).unwrap_or_else(|| CharacterData::generic(n));
            Character::placeholder(n, data, player)
        };
        let mut data = StageData::builtin_stage();
        data.hide_girlfriend |= !chart.has_girlfriend();
        Self::assemble(Stage::placeholder(&stage, data), ch(&p1, true), ch(&gf, false), ch(&p2, false))
    }

    /// Volta ao estado inicial (reinício da música) sem recarregar texturas.
    pub fn reset(&mut self) {
        for c in self.characters_mut() {
            c.set_suffix("", true, true);
            c.dance();
        }
        self.last_beat = None;
        self.streak = 0;
        self.next_event = 0;
        self.zoom_tween = None;
        self.camera.default_zoom = self.stage.data.default_zoom;
        let mut script = StageScript::load(&self.stage.name, seed_from_time());
        script.keep_song(&self.script);
        self.script = script;
        self.bop = CameraBop::default();
        self.fx.reset();
        self.shift_girlfriend(0.0);
        self.follow_tween = None;
        self.camera.speed = self.first_speed;
        self.front = Side::Opponent;
        if let Some(f) = &mut self.fight {
            f.reset();
        }
        if let Some(c) = &mut self.cans {
            c.reset();
        }
        if let Some(r) = &mut self.prop_rain {
            r.reset();
        }
        self.stage.light = 1.0;
        for (side, i) in [(Side::Player, 0), (Side::Opponent, 1)] {
            let id = std::mem::take(&mut self.first_icons[i]);
            self.set_icon(side, &id);
            self.first_icons[i] = id;
        }
        self.pending_sounds.clear();
        self.lua.restart();
        let _ = self.lua.take_actions();
        self.last_step = None;
        self.dance_step = None;
        self.stage.reset_layers();
        self.start_script();
        self.focus = Focus::Opponent;
        self.camera.zoom = self.camera.default_zoom;
        self.camera.hud_zoom = 1.0;
        self.camera.target = self.fixed_camera().unwrap_or_else(|| self.focus_point(Focus::Opponent));
        self.camera.snap();
    }

    /// O que o cenário define antes do primeiro quadro (luzes em repouso).
    fn start_script(&mut self) {
        let mut acts = self.script.start();
        self.apply_script(&mut acts);
    }

    fn shift_girlfriend(&mut self, dy: f32) {
        if let Some(gf) = &mut self.girlfriend {
            gf.pos.y += dy - self.gf_shift;
            self.gf_shift = dy;
        }
    }

    /// Os efeitos do script da música, neste frame.
    fn update_fx(&mut self, dt: f32, song_ms: f64, crochet_ms: f64, counting: bool) {
        if let Some((from, to, start, length, ease)) = self.follow_tween {
            let k = if length > 0.0 { ((song_ms - start) / length) as f32 } else { 1.0 };
            self.camera.speed = from + (to - from) * ease.apply(k);
            if k >= 1.0 {
                self.follow_tween = None;
            }
        }
        if self.fx.is_empty() {
            return;
        }
        self.fx.update(dt, counting);
        [self.camera.angle, self.camera.hud_angle] = self.fx.angles();
        let fx = std::mem::take(&mut self.fx);
        if let Some((who, dy)) = fx.swing(crochet_ms as f32 / 1000.0) {
            for w in who {
                match w {
                    Swinger::Girlfriend => self.shift_girlfriend(dy),
                    Swinger::Prop(name) => self.stage.shift_layer_y(name, dy),
                }
            }
        }
        self.fx = fx;
    }

    /// Um frame de conversa: a cena respira, mas a contagem ainda não começou.
    pub fn idle(&mut self, dt: f32, chart: &Chart, conductor: &Conductor) {
        for c in self.characters_mut() {
            c.update(dt, conductor.crochet_at(0.0) / 4.0, false);
        }
        self.stage.update(dt);
        (self.focus, self.camera.target) = self.camera_target_at(chart, 0.0);
        self.camera.update(dt);
        self.update_fx(dt, 0.0, conductor.crochet_at(0.0), false);
    }

    /// `Set Camera Speed` (nome de mod, reconhecido pelos campos): `{speed, duration (steps), ease}`.
    fn follow_event(&mut self, chart: &Chart, ev: &chart::SongEvent) {
        let num = |k: &str| ev.value.get(k).and_then(|v| v.as_f64().or_else(|| v.as_str()?.trim().parse().ok()));
        let Some(speed) = num("speed").filter(|s| (0.0..=100.0).contains(s)) else { return };
        if !ev.kind.to_lowercase().contains("camera") {
            return;
        }
        let ease = ev.value.get("ease").and_then(|e| e.as_str()).unwrap_or("linear");
        let steps = if ease == "INSTANT" { 0.0 } else { num("duration").unwrap_or(4.0).max(0.0) };
        let length = steps * Conductor::new(chart).crochet_at(ev.time_ms) / 4.0;
        self.follow_tween = Some((self.camera.speed, speed as f32 * self.first_speed, ev.time_ms, length, Ease::parse(ease, "")));
    }

    fn characters_mut(&mut self) -> impl Iterator<Item = &mut Character> {
        self.girlfriend.iter_mut().chain([&mut self.opponent, &mut self.boyfriend])
    }

    pub fn focus_point(&self, focus: Focus) -> Vec2 {
        let d = &self.stage.data;
        let v = |p: [f32; 2]| vec2(p[0], p[1]);
        match focus {
            Focus::Player => self.boyfriend.camera_focus(v(d.camera_boyfriend)),
            // Sem sprite (o personagem é de um pacote que não está instalado), a câmera não fica num lugar vazio: mostra
            // quem está em cena.
            Focus::Opponent if self.opponent_missing() => match &self.girlfriend {
                Some(gf) => (gf.midpoint() + self.boyfriend.camera_focus(v(d.camera_boyfriend))) / 2.0,
                None => self.boyfriend.camera_focus(v(d.camera_boyfriend)),
            },
            Focus::Opponent => self.opponent.camera_focus(v(d.camera_opponent)),
            Focus::Girlfriend => match &self.girlfriend {
                Some(gf) => gf.camera_focus(v(d.camera_girlfriend)),
                None => self.opponent.camera_focus(v(d.camera_opponent)),
            },
        }
    }

    /// O oponente não tem arte, mas o resto do elenco tem.
    fn opponent_missing(&self) -> bool {
        self.boyfriend.has_sprite() && !self.opponent.has_sprite()
    }

    pub fn on_event(&mut self, ev: &GameEvent) {
        self.on_note(ev, None, 1.0);
    }

    /// [`on_event`](Self::on_event) com o tipo da nota ([`crate::note_anims::kind_of`]) e a vida depois dela. Devolve a vida
    /// que o cenário ainda tira (a lata que explode no jogador).
    pub fn on_note(&mut self, ev: &GameEvent, kind: Option<&str>, health: f64) -> f64 {
        self.lua.on_note(ev);
        let side = match ev {
            GameEvent::PlayerHit { .. } => Some(Side::Player),
            GameEvent::OpponentHit { .. } => Some(Side::Opponent),
            _ => None,
        };
        if let Some((force, secs)) = side.and_then(|s| self.fx.on_hit(s)) {
            self.camera.shake(force, secs);
        }
        if matches!(ev, GameEvent::PlayerHit { .. } | GameEvent::OpponentHit { .. }) {
            self.script.on_hit();
        }
        if self.fight.is_some() {
            self.fight_note(ev, kind, health);
            return 0.0;
        }
        let hit = match ev {
            GameEvent::PlayerHit { .. } | GameEvent::OpponentHit { .. } => Some(true),
            GameEvent::PlayerMiss { .. } => Some(false),
            _ => None,
        };
        let reaction = match (&mut self.cans, kind, hit) {
            (Some(c), Some(k), Some(hit)) => c.on_note(k, hit, self.boyfriend.pos, &mut self.pending_sounds),
            _ => Default::default(),
        };
        match *ev {
            GameEvent::PlayerHit { direction, .. } => {
                if !kind.is_some_and(|k| self.boyfriend.sing_kind(direction, k)) {
                    self.boyfriend.sing(direction, false);
                }
                self.streak += 1;
            }
            GameEvent::OpponentHit { direction } => {
                if !kind.is_some_and(|k| self.opponent.sing_kind(direction, k)) {
                    self.opponent.sing(direction, false);
                }
            }
            GameEvent::PlayerMiss { direction }
            | GameEvent::SustainDropped { direction }
            | GameEvent::GhostMiss { direction } => {
                self.boyfriend.sing(direction, true);
                if self.streak > 5 {
                    if let Some(gf) = self.girlfriend.as_mut() {
                        // FNF antigo: "sad"; v0.8: "drop70".
                        if !gf.special("sad") {
                            gf.special("drop70");
                        }
                    }
                }
                self.streak = 0;
            }
        }
        if reaction.hurt {
            self.boyfriend.special("shootMISS");
        }
        reaction.damage
    }

    /// Uma nota da luta: os dois reagem, quem bate vai para a frente e a câmera treme.
    fn fight_note(&mut self, ev: &GameEvent, kind: Option<&str>, health: f64) {
        let blow = match *ev {
            GameEvent::PlayerHit { judgement, .. } => Blow::Hit(Side::Player, Some(judgement)),
            GameEvent::OpponentHit { .. } => Blow::Hit(Side::Opponent, None),
            GameEvent::PlayerMiss { .. } => Blow::Miss,
            GameEvent::GhostMiss { .. } => Blow::Ghost,
            GameEvent::SustainDropped { .. } => return,
        };
        let ring = Ring { health, player_anim: self.boyfriend.current_anim(), opponent_anim: self.opponent.current_anim() };
        let Some(m) = self.fight.as_mut().and_then(|f| f.react(blow, kind, ring)) else { return };
        for (c, anims) in [(&mut self.boyfriend, m.player), (&mut self.opponent, m.opponent)] {
            // Ficar parado não recomeça a pose.
            let _ = anims.iter().any(|a| c.play_anim(a, *a != "idle"));
        }
        self.front = m.front.unwrap_or(self.front);
        if let Some((intensity, seconds)) = m.shake {
            self.camera.shake(intensity, seconds);
        }
    }

    /// Troca o ícone de `side` pelo de reserva `id`, se for outro.
    fn set_icon(&mut self, side: Side, id: &str) {
        let now = if side == Side::Player { &mut self.icons.player } else { &mut self.icons.opponent };
        if now.id != id && let Some((_, spare)) = self.spare_icons.iter_mut().find(|(s, i)| *s == side && i.id == id) {
            std::mem::swap(now, spare);
        }
    }

    /// Foco da câmera: último `FocusCamera` (v0.8) ou, sem eventos, a seção
    /// ativa (`mustHitSection`).
    /// Roda todo frame: percorre os eventos sem montar lista (zero alocação).
    pub fn camera_focus_at(chart: &Chart, song_ms: f64) -> Focus {
        Self::focus_event_at(chart, song_ms).0
    }

    /// [`camera_focus_at`](Self::camera_focus_at) e o `(alvo, x, y)` do evento ativo, se houver um.
    fn focus_event_at(chart: &Chart, song_ms: f64) -> (Focus, Option<(i64, Vec2)>) {
        let mut any = false;
        let mut active = None;
        for e in &chart.events {
            if let Some(c) = e.focus_target() {
                any = true;
                if e.time_ms <= song_ms {
                    active = Some((c, e));
                }
            }
        }
        if !any {
            return (Self::section_focus(chart, song_ms), None);
        }
        let focus = match active {
            Some((0, _)) => Focus::Player,
            Some((2, _)) => Focus::Girlfriend,
            _ => Focus::Opponent,
        };
        (focus, active.map(|(c, e)| (c, e.focus_offset().into())))
    }

    /// Ponto que a câmera persegue em `song_ms`: o alvo do `FocusCamera` mais o `x`/`y` do evento, ou o ponto fixo do
    /// cenário (Blazin').
    fn camera_target_at(&self, chart: &Chart, song_ms: f64) -> (Focus, Vec2) {
        let (focus, event) = Self::focus_event_at(chart, song_ms);
        if let (None, Some(p)) = (event, self.fixed_camera()) {
            return (focus, p);
        }
        match event {
            Some((-1, p)) => (focus, p),
            Some((_, offset)) => (focus, self.focus_point(focus) + offset),
            None => (focus, self.focus_point(focus)),
        }
    }

    /// Até que altura do mundo um prop da GF pode descer sem passar por trás da barra de vida, com a câmera em cada cantor
    /// no zoom do cenário (e no "bump" do compasso). Closes que o chart pede não contam: o HUD fica na frente deles.
    fn hud_floor(&self) -> f32 {
        let zoom = self.stage.data.default_zoom + StageCamera::BUMP;
        let bar = (Layout::default().health_bar_y() - BAR_BORDER - VIRTUAL_H / 2.0) / zoom;
        let scroll = self.stage.data.slots.map_or(self.stage.data.girlfriend_scroll, |s| s.girlfriend.scroll)[1];
        let fixed = self.fixed_camera();
        let floor = |focus| {
            let camera = fixed.unwrap_or_else(|| self.focus_point(focus)).y;
            // O parallax desloca o prop junto com a câmera.
            camera + bar - (camera - VIRTUAL_H / 2.0) * (1.0 - scroll)
        };
        floor(Focus::Opponent).min(floor(Focus::Player))
    }

    /// Câmera parada no espectador, com o deslocamento que o cenário pede.
    fn fixed_camera(&self) -> Option<Vec2> {
        let offset = self.stage.data.camera_on_spectator?;
        self.girlfriend.as_ref()?;
        Some(self.focus_point(Focus::Girlfriend) + Vec2::from(offset))
    }

    /// Dispara eventos `PlayAnimation` até `song_ms`.
    fn run_events(&mut self, chart: &Chart, song_ms: f64) {
        while let Some(ev) = chart.events.get(self.next_event) {
            if ev.time_ms > song_ms {
                break;
            }
            self.next_event += 1;
            // Sem scripts a chamada não faz nada, mas montaria os valores do evento (aloca).
            if !self.lua.is_empty() {
                self.lua.on_chart_event(ev);
            }
            self.fx.on_event(&ev.kind);
            match ev.kind.as_str() {
                "ZoomCamera" => self.start_zoom(chart, ev.time_ms, &ev.value),
                "PlayAnimation" => self.play_anim_event(&ev.value),
                "SetCameraBop" => self.bop = CameraBop::from_event(&ev.value),
                "SetHealthIcon" => {
                    if let Some((side, id)) = icon_event(&ev.value) {
                        self.set_icon(side, id);
                    }
                }
                _ => {
                    self.suffix_event(&ev.value);
                    self.follow_event(chart, ev);
                }
            }
        }
    }

    /// Evento de sufixo de animação, reconhecido pelos campos (cada mod dá um nome ao dele):
    /// `{target: bf|dad|gf, suffix, onIdle, onSing}`.
    fn suffix_event(&mut self, v: &serde_json::Value) {
        let text = |k: &str| v.get(k).and_then(|v| v.as_str());
        let flag = |k: &str| v.get(k).and_then(|v| v.as_bool());
        let (Some(target), Some(suffix)) = (text("target"), text("suffix")) else { return };
        if flag("onIdle").is_none() && flag("onSing").is_none() {
            return;
        }
        if let Some(c) = self.target_mut(target) {
            c.set_suffix(suffix, flag("onIdle").unwrap_or(false), flag("onSing").unwrap_or(true));
        }
    }

    fn target_mut(&mut self, target: &str) -> Option<&mut Character> {
        match target {
            "bf" | "boyfriend" | "player" => Some(&mut self.boyfriend),
            "dad" | "opponent" => Some(&mut self.opponent),
            "gf" | "girlfriend" => self.girlfriend.as_mut(),
            _ => None,
        }
    }

    /// `PlayAnimation`: `{anim, target: bf|dad|gf}`.
    fn play_anim_event(&mut self, value: &serde_json::Value) {
        let anim = value.get("anim").and_then(|v| v.as_str()).unwrap_or_default();
        let target = value.get("target").and_then(|v| v.as_str()).unwrap_or("bf");
        if let Some(c) = self.target_mut(target) {
            c.special(anim);
        }
    }

    /// Aplica o que os scripts Lua pediram. `triggerEvent` pode gerar mais
    /// ações; no máximo 8 rodadas por frame.
    fn apply_lua(&mut self) {
        for _ in 0..8 {
            let acts = self.lua.take_actions();
            if acts.is_empty() {
                return;
            }
            for a in acts {
                match a {
                    LuaAction::CharAnim { target, anim, force } => {
                        let who = match target {
                            Target::Boyfriend => Some(&mut self.boyfriend),
                            Target::Opponent => Some(&mut self.opponent),
                            Target::Girlfriend => self.girlfriend.as_mut(),
                        };
                        if let Some(c) = who {
                            if force {
                                c.special(&anim);
                            } else {
                                c.special_soft(&anim);
                            }
                        }
                    }
                    LuaAction::Sound(name) => match crate::assets::find_sound(&name) {
                        Some(p) => self.pending_sounds.push(p),
                        None => eprintln!("[lua] som {name} não encontrado"),
                    },
                    LuaAction::Event { name, v1, v2 } => {
                        for ev in chart::psych_event(0.0, &name, v1.clone(), v2.clone()) {
                            if ev.kind == "PlayAnimation" {
                                self.play_anim_event(&ev.value);
                            }
                        }
                        self.lua.on_event(&name, &v1, &v2);
                    }
                }
            }
        }
    }

    /// `ZoomCamera`: `{zoom, duration (steps), ease, easeDir, mode: "direct"|"stage"}`.
    fn start_zoom(&mut self, chart: &Chart, time_ms: f64, v: &serde_json::Value) {
        let num = |k: &str| v.get(k).and_then(serde_json::Value::as_f64);
        let Some(zoom) = num("zoom").or_else(|| v.as_f64()) else { return };
        let mode = v.get("mode").and_then(|m| m.as_str()).unwrap_or("direct");
        let target = if mode == "stage" { zoom as f32 * self.stage.data.default_zoom } else { zoom as f32 };
        let step_ms = Conductor::new(chart).crochet_at(time_ms) / 4.0;
        let duration_ms = num("duration").unwrap_or(4.0) * step_ms;
        let ease = Ease::parse(
            v.get("ease").and_then(|e| e.as_str()).unwrap_or("linear"),
            v.get("easeDir").and_then(|e| e.as_str()).unwrap_or(""),
        );
        if duration_ms <= 0.0 || v.get("ease").and_then(|e| e.as_str()) == Some("INSTANT") {
            self.camera.default_zoom = target;
            self.zoom_tween = None;
        } else {
            self.zoom_tween = Some(ZoomTween { from: self.camera.default_zoom, to: target, start_ms: time_ms, duration_ms, ease });
        }
    }

    fn apply_script(&mut self, actions: &mut Vec<ScriptAction>) {
        for a in actions.drain(..) {
            match a {
                ScriptAction::LayerAnim { layer, anim } => {
                    self.stage.play_layer_anim(layer, anim);
                }
                ScriptAction::LayerX { layer, x } => self.stage.set_layer_x(layer, x),
                ScriptAction::LayerPlace { layer, pos, angle } => self.stage.set_layer_place(layer, pos, angle),
                ScriptAction::LayerAlpha { layer, alpha } => self.stage.set_layer_alpha(layer, alpha),
                ScriptAction::CharTint { target, rgb } => {
                    let who = match target {
                        Target::Boyfriend => Some(&mut self.boyfriend),
                        Target::Opponent => Some(&mut self.opponent),
                        Target::Girlfriend => self.girlfriend.as_mut(),
                    };
                    if let Some(c) = who {
                        c.set_tint(rgb);
                    }
                }
                ScriptAction::LayerTint { layer, rgb, alpha } => {
                    self.stage.set_layer_tint(layer, Color::new(rgb[0], rgb[1], rgb[2], alpha))
                }
                // Valores de montagem: o `StageLook` já os aplicou na carga do cenário.
                ScriptAction::CameraZoom(_) | ScriptAction::HideGirlfriend(_) | ScriptAction::CameraOffset { .. } | ScriptAction::NoOp => {}
                ScriptAction::CharLight(light) => self.characters_mut().for_each(|c| c.light = light),
                ScriptAction::Sound(rel) => {
                    match find_stage_asset(&rel, self.stage.data.directory.as_deref()) {
                        Some(p) => self.pending_sounds.push(p),
                        None => eprintln!("[stage] som {rel} não encontrado"),
                    }
                }
                ScriptAction::CharAnim { target, anim, force } => {
                    let who = match target {
                        Target::Boyfriend => Some(&mut self.boyfriend),
                        Target::Opponent => Some(&mut self.opponent),
                        Target::Girlfriend => self.girlfriend.as_mut(),
                    };
                    if let Some(c) = who {
                        // A Nene dá outros nomes ao cabelo no vento do trem.
                        let anim = match anim {
                            "hairBlow" if !c.has_anim(anim) => "hairBlowNormal",
                            "hairFall" if !c.has_anim(anim) => "hairFallNormal",
                            _ => anim,
                        };
                        if force {
                            c.special(anim);
                        } else {
                            c.special_soft(anim);
                        }
                    }
                }
            }
        }
    }

    /// Sons pedidos desde a última chamada (o laço principal toca).
    pub fn take_sounds(&mut self) -> Vec<std::path::PathBuf> {
        std::mem::take(&mut self.pending_sounds)
    }

    /// Como [`take_sounds`](Self::take_sounds), movendo os sons para `out` (os dois `Vec` mantêm a capacidade).
    pub fn drain_sounds_into(&mut self, out: &mut Vec<std::path::PathBuf>) {
        out.append(&mut self.pending_sounds);
    }

    /// Seção ativa diz quem a câmera foca (`mustHitSection`).
    pub fn section_focus(chart: &Chart, song_ms: f64) -> Focus {
        let sec = chart.sections.iter().rev().find(|s| s.start_ms <= song_ms).or(chart.sections.first());
        match sec {
            Some(s) if s.must_hit => Focus::Player,
            _ => Focus::Opponent,
        }
    }

    pub fn update(
        &mut self,
        dt: f32,
        song_ms: f64,
        conductor: &Conductor,
        chart: &Chart,
        player_holding: bool,
        opponent_holding: bool,
    ) {
        let crochet = conductor.crochet_at(song_ms.max(0.0));
        let beat = if song_ms < 0.0 { (song_ms / crochet).floor() as i64 } else { conductor.beat_at(song_ms).floor() as i64 };
        if self.last_beat != Some(beat) {
            self.last_beat = Some(beat);
            for c in self.characters_mut() {
                c.on_beat(beat);
            }
            if song_ms >= 0.0 {
                let mut acts = self.script.on_beat(beat);
                self.apply_script(&mut acts);
                self.lua.on_beat(beat);
                if let Some(r) = &mut self.prop_rain {
                    r.on_beat(beat);
                }
            }
            if song_ms >= 0.0 {
                self.icons.bump();
            }
        }

        let step = if song_ms < 0.0 { song_ms / (crochet / 4.0) } else { conductor.step_at(song_ms) }.floor() as i64;
        if self.dance_step != Some(step) {
            self.dance_step = Some(step);
            self.stage.on_step(step);
        }
        let new_step = song_ms >= 0.0 && self.last_step != Some(step);
        if new_step {
            self.last_step = Some(step);
            self.lua.on_step(step);
        }
        self.lua.on_update(dt, song_ms);
        self.run_events(chart, song_ms);
        // Depois dos eventos: um `SetCameraBop` no próprio step já vale.
        if new_step && self.camera_bumps && self.bop.hits(step) {
            self.camera.bump_by(self.bop.intensity);
        }
        self.apply_lua();
        if let Some(z) = self.zoom_tween {
            let k = ((song_ms - z.start_ms) / z.duration_ms) as f32;
            self.camera.default_zoom = z.from + (z.to - z.from) * z.ease.apply(k);
            if k >= 1.0 {
                self.zoom_tween = None;
            }
        }
        let mut acts = std::mem::take(&mut self.script_actions);
        self.script.update_into(dt, crochet, &mut acts);
        self.apply_script(&mut acts);
        self.script_actions = acts;
        if let Some(c) = &mut self.cans {
            c.update(dt);
            self.stage.light = c.shade();
        }
        if let Some(r) = &mut self.prop_rain {
            r.update(dt);
        }
        self.stage.set_song_ms(song_ms);
        self.stage.update(dt);
        self.update_fx(dt, song_ms, crochet, true);
        let length = chart.notes.last().map_or(0.0, |n| n.end_ms());
        self.progress = if length > 0.0 { (song_ms / length).clamp(0.0, 1.0) as f32 } else { 0.0 };
        (self.focus, self.camera.target) = self.camera_target_at(chart, song_ms);
        if let Some(gf) = self.girlfriend.as_mut()
            && self.focus != Focus::Girlfriend
        {
            gf.look_support(self.focus == Focus::Player);
        }

        let step = crochet / 4.0;
        if let Some(gf) = self.girlfriend.as_mut() {
            gf.update(dt, step, false);
        }
        self.opponent.update(dt, step, opponent_holding);
        self.boyfriend.update(dt, step, player_holding);
        self.camera.update(dt);
        self.icons.update(dt);
    }

    /// Algum sustain do oponente em andamento (mantém a pose dele).
    pub fn opponent_holding(gameplay: &Gameplay, song_ms: f64) -> bool {
        gameplay.notes.iter().any(|n| {
            n.note.side == Side::Opponent
                && n.note.is_sustain()
                && n.note.time_ms <= song_ms
                && song_ms < n.note.end_ms()
                && n.state != NoteState::Missed
        })
    }

    /// Alguém em cena mostra o espectro da música?
    pub fn has_visualizer(&self) -> bool {
        self.girlfriend.as_ref().is_some_and(Character::has_visualizer)
    }

    /// Alturas do visualizador neste frame.
    pub fn set_visualizer(&mut self, levels: &crate::spectrum::Levels) {
        if let Some(gf) = self.girlfriend.as_mut() {
            gf.set_visualizer(levels);
        }
    }

    pub fn hud_zoom(&self) -> f32 {
        self.camera.hud_zoom
    }

    /// Um personagem no lugar dele: parallax e rotação do cenário.
    fn render_slot(&self, out: &mut RenderList, c: &Character, slot: &CharSlot) {
        let start = out.len();
        let p = self.camera.parallax(c.pos, vec2(slot.scroll[0], slot.scroll[1]));
        c.render(out, p, 1.0);
        out.rotate_since(start, (p + c.size() / 2.0).into(), slot.angle.to_radians());
    }

    /// Volta à câmera da tela e passa o filtro de cor do cenário sobre o mundo pronto.
    fn end_world(&self, out: &mut RenderList) {
        if let Some(c) = &self.cans {
            c.render_effects(out);
        }
        if let Some(r) = &self.prop_rain {
            r.render(out);
        }
        out.view(View::screen(out.logical()));
        if let Some((intensity, rain)) = self.script.rain(self.progress) {
            draw_rain(out, intensity, rain);
        }
        if let Some(filter) = &self.stage.data.camera_filter {
            filter.draw_filter(out);
        }
        if let Some(r) = &self.prop_rain {
            r.render_overlay(out);
        }
    }

    /// Cenário + personagens com a câmera do mundo, no contrato. v0.8: props e personagens por `zIndex` (empate: props,
    /// GF, jogador, oponente, a ordem em que o PlayState os põe no cenário). Outros formatos: GF, oponente, BF entre as
    /// camadas de trás e as da frente.
    /// Termina devolvendo a câmera da tela à lista. Não aloca (lista já aquecida).
    pub fn render_world(&self, out: &mut RenderList) {
        out.view(self.camera.view());
        if let Some(slots) = &self.stage.data.slots {
            let op_slot = if self.opponent_is_gf { &slots.girlfriend } else { &slots.opponent };
            let (mut bf_z, mut op_z) = (slots.boyfriend.z, op_slot.z);
            if self.fight.is_some() && (bf_z > op_z) != (self.front == Side::Player) {
                std::mem::swap(&mut bf_z, &mut op_z);
            }
            let mut order = [
                (self.girlfriend.as_ref(), &slots.girlfriend, slots.girlfriend.z),
                (Some(&self.boyfriend), &slots.boyfriend, bf_z),
                (Some(&self.opponent), op_slot, op_z),
            ];
            order.sort_by_key(|(_, _, z)| *z); // estável e, com 3 itens, sem alocar
            let mut next = 0;
            for (c, slot, z) in order {
                let Some(c) = c else { continue };
                next = self.stage.render_layers_until(out, &self.camera, next, z);
                let hidden = std::ptr::eq(c, &self.boyfriend) && self.cans.as_ref().is_some_and(|c| c.hides_player(HURT_SECS));
                if !hidden {
                    self.render_slot(out, c, slot);
                }
            }
            if let Some(c) = &self.cans {
                next = self.stage.render_layers_until(out, &self.camera, next, c.z);
                c.render(out);
            }
            self.stage.render_layers_until(out, &self.camera, next, i32::MAX);
            self.end_world(out);
            return;
        }
        self.stage.render_layers(out, &self.camera, false);
        if let Some(gf) = &self.girlfriend {
            // FNF antigo: scroll 0.95 na GF; v0.8: o que o stage disser.
            let sc = self.stage.data.girlfriend_scroll;
            let p = self.camera.parallax(gf.pos, vec2(sc[0], sc[1]));
            gf.render(out, p, 1.0);
        }
        self.opponent.render_world(out);
        self.boyfriend.render_world(out);
        self.stage.render_layers(out, &self.camera, true);
        self.end_world(out);
    }

    /// [`render_world`](Self::render_world) desenhado agora no macroquad (`gfx::mq::draw_now`), por cima do que
    /// já estiver na tela. Termina com a câmera virtual 1280×720 ativa.
    pub fn draw_world(&self) {
        crate::gfx::mq::draw_now(|out, _| self.render_world(out), |_, _| {});
    }
}

/// `SetHealthIcon`: `{char: 0 = jogador | 1 = oponente, id}`.
fn icon_event(v: &serde_json::Value) -> Option<(Side, &str)> {
    let side = if v.get("char").and_then(|c| c.as_i64()).unwrap_or(0) == 0 { Side::Player } else { Side::Opponent };
    Some((side, v.get("id")?.as_str().filter(|i| crate::script_entry::safe_name(i))?))
}

/// Chuva sobre o mundo pronto, na câmera da tela: riscos cuja posição sai só do índice e do relógio. Três distâncias, as de
/// perto maiores e mais rápidas. Não aloca.
fn draw_rain(out: &mut RenderList, intensity: f32, rain: &Rain) {
    const SLANT: f32 = 0.12;
    /// Fração de `n` vezes um número irracional: espalha sem repetir.
    fn spread(n: u32, k: f32) -> f32 {
        (n as f32 * k).fract()
    }
    let [w, h] = out.logical();
    let drops = (intensity.sqrt() * 260.0).min(260.0) as u32;
    let [r, g, b] = rain.color;
    for i in 0..drops {
        let near = (1 + i % 3) as f32 / 3.0;
        let len = 34.0 + 70.0 * near;
        let fall = spread(i, 0.754_877_7) + rain.time * (0.9 + 1.5 * near);
        // Cada volta cai em outra coluna.
        let x = spread(i.wrapping_mul(7) + (fall as u32 % 512).wrapping_mul(31), 0.569_840_3) * (w + 200.0) - 40.0;
        let y = fall.fract() * (h + len) - len;
        let color = color_u32(Color::new(r, g, b, 0.10 + 0.22 * near));
        out.line([x, y], [x - len * SLANT, y + len], 1.0 + 1.2 * near, color);
    }
}

impl Drop for PlayScene {
    /// Só para a cena de [`PlayScene::load`]: devolve stage e personagens ao painter global do macroquad.
    fn drop(&mut self) {
        if self.global_textures {
            let _ = crate::gfx::mq::with_global(|p| self.release_world(p));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chart::Direction;
    use crate::rhythm::Judgement;

    fn chart(json_extra: &str) -> Chart {
        let json = format!(
            r#"{{"song":{{"song":"T","bpm":120,"speed":1{json_extra},"notes":[
                {{"lengthInSteps":16,"mustHitSection":false,"sectionNotes":[[0,1,0]]}},
                {{"lengthInSteps":16,"mustHitSection":true,"sectionNotes":[[2000,5,0]]}}]}}}}"#
        );
        Chart::from_json_str(&json).unwrap()
    }

    #[test]
    fn defaults_and_positions() {
        let c = chart("");
        assert_eq!(scene_names(&c), ("bf".into(), "dad".into(), "gf".into(), "stage".into()));
        let s = PlayScene::placeholder(&c);
        assert_eq!(s.boyfriend.pos, vec2(770.0, 450.0)); // 100 + position 350
        assert_eq!(s.opponent.pos, vec2(100.0, 100.0));
        assert_eq!(s.girlfriend.as_ref().unwrap().pos, vec2(400.0, 130.0));
        assert!(s.boyfriend.is_player && !s.opponent.is_player);
        assert_eq!((s.icons.player.id.as_str(), s.icons.opponent.id.as_str()), ("bf", "dad"));
    }

    #[test]
    fn gf_as_opponent_replaces_girlfriend() {
        let s = PlayScene::placeholder(&chart(r#","player2":"gf""#));
        assert!(s.girlfriend.is_none());
        assert_eq!(s.opponent.pos, vec2(400.0, 130.0));
    }

    /// A.G.O.T.I (V-Slice) não declara `girlfriend`: o mod põe a dele no cenário, e a padrão aparecia junto.
    #[test]
    fn vslice_song_without_girlfriend_has_none() {
        let song = |gf: &str| {
            let meta = format!(
                r#"{{"songName": "T", "timeChanges": [{{"t": 0, "bpm": 100}}],
                "playData": {{"characters": {{"player": "bf"{gf}, "opponent": "dad"}}, "stage": "mainStage"}}}}"#
            );
            let chart = r#"{"scrollSpeed": {"normal": 1}, "notes": {"normal": [{"t": 0, "d": 6}]},
                "events": [{"t": 0, "e": "FocusCamera", "v": 2}, {"t": 500, "e": "PlayAnimation", "v": {"anim": "cheer", "target": "gf"}}]}"#;
            Chart::from_vslice(chart, &meta, None).unwrap()
        };
        for none in ["", r#", "girlfriend": """#, r#", "girlfriend": null"#] {
            let c = song(none);
            let mut s = PlayScene::placeholder(&c);
            assert!(!c.has_girlfriend() && s.girlfriend.is_none(), "{none}");
            let conductor = Conductor::new(&c);
            for t in [100.0, 600.0, 1200.0] {
                s.update(0.016, t, &conductor, &c, false, false);
            }
        }
        let c = song(r#", "girlfriend": "gf""#);
        assert!(c.has_girlfriend() && PlayScene::placeholder(&c).girlfriend.is_some());
        // Na Psych, sem `gfVersion` vale a padrão.
        assert!(PlayScene::placeholder(&chart("")).girlfriend.is_some() && PlayScene::placeholder(&chart(r#","gfVersion":"""#)).girlfriend.is_some());
    }

    #[test]
    fn events_drive_animations() {
        let mut s = PlayScene::placeholder(&chart(""));
        s.on_event(&GameEvent::OpponentHit { direction: Direction::Up });
        assert_eq!(s.opponent.current_anim(), "singUP");
        for _ in 0..6 {
            s.on_event(&GameEvent::PlayerHit { direction: Direction::Left, judgement: Judgement::Sick, diff_ms: 0.0 });
        }
        assert_eq!(s.boyfriend.current_anim(), "singLEFT");
        s.on_event(&GameEvent::PlayerMiss { direction: Direction::Right });
        assert_eq!(s.boyfriend.current_anim(), "singRIGHTmiss");
        assert_eq!(s.girlfriend.as_ref().unwrap().current_anim(), "sad");
    }

    #[test]
    fn camera_follows_must_hit_and_bumps() {
        let c = chart("");
        let mut s = PlayScene::placeholder(&c);
        let conductor = Conductor::new(&c);
        let start_zoom = s.camera.zoom;
        s.update(1.0 / 60.0, 0.0, &conductor, &c, false, false);
        assert_eq!(s.focus, Focus::Opponent);
        assert!(s.camera.zoom > start_zoom); // beat 0 = bump
        s.update(1.0 / 60.0, 2100.0, &conductor, &c, false, false);
        assert_eq!(s.focus, Focus::Player);
        assert_eq!(s.camera.target, s.focus_point(Focus::Player));
        s.reset();
        assert_eq!(s.camera.zoom, s.camera.default_zoom);
    }

    #[test]
    fn ease_curves() {
        assert_eq!(Ease::parse("quart", "Out"), Ease::Power(4, EaseDir::Out));
        assert_eq!(Ease::parse("sineInOut", ""), Ease::Sine(EaseDir::InOut));
        assert_eq!(Ease::parse("linear", ""), Ease::Linear);
        for e in [Ease::Linear, Ease::Power(4, EaseDir::Out), Ease::Sine(EaseDir::InOut), Ease::Expo(EaseDir::In), Ease::Circ(EaseDir::Out), Ease::Back(EaseDir::In), Ease::Elastic(EaseDir::Out)] {
            assert!(e.apply(0.0).abs() < 1e-3 && (e.apply(1.0) - 1.0).abs() < 1e-3);
        }
        assert!(Ease::Power(4, EaseDir::Out).apply(0.5) > 0.9);
    }

    #[test]
    fn zoom_camera_event_and_stage_script() {
        let meta = r#"{"songName": "T", "timeChanges": [{"t": 0, "bpm": 150}],
            "playData": {"characters": {"player": "bf", "girlfriend": "gf", "opponent": "pico"}, "stage": "phillyTrain"}}"#;
        let chart_json = r#"{"scrollSpeed": {"normal": 1}, "notes": {"normal": [{"t": 0, "d": 6}]},
            "events": [{"t": 1000, "e": "ZoomCamera", "v": {"duration": 16, "ease": "quart", "easeDir": "Out", "mode": "direct", "zoom": 1.5}}]}"#;
        let c = Chart::from_vslice(chart_json, meta, None).unwrap();
        let mut s = PlayScene::placeholder(&c);
        assert!(matches!(s.script.behavior, crate::stage_script::Behavior::PhillyTrain(_)));
        let conductor = Conductor::new(&c);
        s.update(0.016, 900.0, &conductor, &c, false, false);
        let before = s.camera.default_zoom;
        s.update(0.016, 1000.0, &conductor, &c, false, false);
        assert!(s.zoom_tween.is_some());
        // 16 steps a 150 BPM = 1600 ms.
        s.update(0.016, 2700.0, &conductor, &c, false, false);
        assert!(s.zoom_tween.is_none());
        assert!((s.camera.default_zoom - 1.5).abs() < 1e-3);
        assert_ne!(before, 1.5);
        // O script não quebra sem props carregados e não pede sons inexistentes.
        for b in 0..200 {
            s.update(0.25, 3000.0 + b as f64 * 400.0, &conductor, &c, false, false);
        }
        let _ = s.take_sounds();
    }

    #[test]
    fn vslice_events_focus_and_play_animation() {
        let meta = r#"{"songName": "T", "timeChanges": [{"t": 0, "bpm": 100}],
            "playData": {"characters": {"player": "bf", "girlfriend": "gf", "opponent": "dad"}, "stage": "mainStage"}}"#;
        let chart_json = r#"{"scrollSpeed": {"normal": 1}, "notes": {"normal": [{"t": 0, "d": 6}]},
            "events": [{"t": 0, "e": "FocusCamera", "v": 1}, {"t": 1000, "e": "FocusCamera", "v": {"char": 2}},
                       {"t": 1500, "e": "PlayAnimation", "v": {"anim": "hey", "target": "bf", "force": true}}]}"#;
        let c = Chart::from_vslice(chart_json, meta, None).unwrap();
        assert_eq!(scene_names(&c).3, "mainStage");
        let mut s = PlayScene::placeholder(&c);
        let conductor = Conductor::new(&c);
        s.update(0.016, 100.0, &conductor, &c, false, false);
        assert_eq!(s.focus, Focus::Opponent);
        s.update(0.016, 1100.0, &conductor, &c, false, false);
        assert_eq!(s.focus, Focus::Girlfriend);
        s.update(0.016, 1600.0, &conductor, &c, false, false);
        assert_eq!(s.boyfriend.current_anim(), "hey");
    }

    #[test]
    fn camera_bop_event_sets_rate_and_strength() {
        let bop = |j: &str| CameraBop::from_event(&serde_json::from_str(j).unwrap());
        assert_eq!(bop("{}"), CameraBop::default());
        let b = bop(r#"{"rate": 2, "offset": 1, "intensity": 1.8}"#);
        let hits: Vec<i64> = (0..32).filter(|s| b.hits(*s)).collect();
        assert_eq!((hits, b.intensity), (vec![4, 12, 20, 28], 1.8));
        assert!((0..32).all(|s| !bop(r#"{"rate": 0}"#).hits(s) && !bop(r#"{"rate": 1, "intensity": 0}"#).hits(s)));
    }

    #[test]
    fn suffix_event_changes_dance_and_poses_until_the_restart() {
        let mut data = CharacterData::builtin("dad").unwrap();
        for a in ["danceLeft", "danceRight", "danceLeft-alt", "danceRight-alt", "singUP-alt"] {
            data.animations.push(crate::character::AnimDef { anim: a.into(), ..data.animations[0].clone() });
        }
        let mut s = PlayScene::placeholder(&chart(""));
        s.opponent = Character::placeholder("x", data, false);
        s.suffix_event(&serde_json::json!({"target": "dad", "suffix": "-alt", "onIdle": true, "onSing": true}));
        s.opponent.dance();
        assert!(s.opponent.current_anim().ends_with("-alt"));
        s.on_event(&GameEvent::OpponentHit { direction: Direction::Up });
        assert_eq!(s.opponent.current_anim(), "singUP-alt");
        s.on_event(&GameEvent::OpponentHit { direction: Direction::Left });
        assert_eq!(s.opponent.current_anim(), "singLEFT", "sem a versão com sufixo, a comum");
        s.reset();
        assert!(!s.opponent.current_anim().contains("alt"));
        s.suffix_event(&serde_json::json!({"target": "dad", "suffix": "-alt"}));
        s.opponent.dance();
        assert!(!s.opponent.current_anim().contains("alt"), "outro evento com campos parecidos");
    }
}
