//! Telas de menu no estilo do FNF original: `Title` -> `MainMenu` -> `Freeplay`
//! (o Story Mode fica em [`crate::story`] e as opções em [`crate::options`]).
//!
//! Cada tela separa **lógica** (`update`, sem GPU, testável) de **desenho**.
//! O desenho vai para o contrato [`crate::gfx`]: `render(ctx, out, metrics)` monta uma
//! [`RenderList`] que tanto o macroquad (`draw`, build padrão) quanto o wgpu (`wgpu_host`) desenham.
//! O que ainda não tem paridade no contrato vira um marcador [`legacy`] (só o macroquad desenha).
//! Os sprites Sparrow são opcionais: se `assets/images/...` não
//! existir, cada elemento cai num visual geométrico/texto equivalente.
//!
//! A Girlfriend fica na frente em todas as telas, dançando no beat do
//! `freakyMenu` (ou do relógio a 102 BPM): usa `images/gfDanceTitle`, senão
//! `characters/GF_assets`, senão o boneco geométrico de [`crate::character`].
//!
//! Assets procurados (em `assets/`, `assets/preload/` e `assets/shared/`):
//! - Title: `images/logoBumpin`, `images/gfDanceTitle`, `images/titleEnter`
//!   (Sparrow) ou `images/title-screen-text/` (atlas do Animate, FNF v0.8),
//!   `data/introText.txt` (linhas `parte1--parte2`)
//! - Texto: `images/alphabet` (letras bold)
//! - MainMenu: `images/menuBG.png`, `images/menuBGMagenta.png` (ou
//!   `menuDesat.png` tingido), `images/mainmenu/{storymode,freeplay,options}`
//!   (v0.8: `<x> idle`/`<x> selected`), `images/mainmenu/menu_<x>` (0.2.x:
//!   `<x> basic`/`<x> white`) ou `images/FNF_main_menu_assets`
//! - Sons: `sounds/{scrollMenu,confirmMenu,cancelMenu}.ogg`, `music/freakyMenu.ogg`
//!   ou `music/freakyMenu/freakyMenu.ogg` (BPM lido do `-metadata.json`)

use crate::i18n::t;
use crate::settings::tr;
use crate::alphabet::Alphabet;
use crate::animate::{Affine, AnimateSprite, AnimateSprite2D};
use crate::assets;
use crate::audio::{MenuAudio, MenuSfx};
use crate::branding::{Logo, Newgrounds, TitleLook};
use crate::character::{Character, CharacterData};
use crate::gfx::{Align, Blend, FontId, RenderList, SpriteParams, Tex, TextMetrics, TextureStore};
use crate::online::Online;
use crate::render::{VIRTUAL_H, VIRTUAL_W};
use crate::song::{order_by_weeks, Difficulty, SongEntry, Week};
use crate::sparrow::{load_tex, try_load_sparrow_2d, Sprite2D};
use crate::stage::{Stage, StageCamera};
use crate::stickers::Gate;
use crate::stage_setup::{Cue, StageSetup, TitleScreen, Track};
use macroquad::prelude::*;
use moonz_select::state::input::{Action, InputFrame};
use std::path::PathBuf;

/// Elementos sem paridade no contrato (marcadores [`RenderList::legacy`]). Só o macroquad os desenha;
/// o wgpu pula e conta. `args` de cada um está na doc da constante.
pub mod legacy {
    /// GF do `character.rs` (Sparrow/Animate/boneco): `args = [x, y, escala extra]`.
    pub const MENU_GF: u16 = 1;
    /// "Press Enter" do Title em atlas do Animate (FNF v0.8): `args` sem uso.
    pub const TITLE_ENTER_ATLAS: u16 = 2;
    /// Personagem do Results em atlas do Animate: `args = [índice do personagem, 0, 0]`.
    pub const RESULTS_CHAR: u16 = 3;
}

/// O que a carga de uma tela pode usar além do contrato.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoadCaps {
    /// Pode carregar o que só o macroquad desenha (`AnimateSprite` + marcador [`legacy`]). `false` no wgpu:
    /// atlas do Animate usam [`AnimateSprite2D`] (contrato); o resto cai no fallback de texto/geometria ou some,
    /// nunca em marcador [`legacy`] órfão.
    pub legacy_mq: bool,
}

impl LoadCaps {
    /// Build padrão (janela do macroquad aberta).
    pub const MQ: LoadCaps = LoadCaps { legacy_mq: true };
    /// Só o contrato (wgpu, sem macroquad).
    pub const CONTRACT: LoadCaps = LoadCaps { legacy_mq: false };
}

/// `Color` do macroquad -> `0xRRGGBBAA` do contrato.
#[inline]
pub fn c32(c: Color) -> u32 {
    crate::gfx::mq::color_u32(c)
}

/// BPM do `freakyMenu.ogg`.
pub const MENU_BPM: f64 = 102.0;
/// Tempo entre apertar Enter e trocar de tela (FNF pisca a opção).
pub const CONFIRM_DELAY: f32 = 0.9;

/// Caracteres digitados num frame (tamanho fixo: não aloca).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Typed {
    chars: [char; 16],
    len: u8,
}

impl Typed {
    /// Controles não contam; o que passar da capacidade de um frame é descartado.
    pub fn push(&mut self, c: char) {
        if let Some(slot) = self.chars.get_mut(usize::from(self.len)).filter(|_| !c.is_control()) {
            *slot = c;
            self.len += 1;
        }
    }

    pub fn chars(&self) -> &[char] {
        &self.chars[..usize::from(self.len)]
    }
}

/// Teclas sem tradução, para campos de texto (ali Espaço e WASD são letras, e Backspace apaga em vez de voltar).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct TextInput {
    pub typed: Typed,
    pub enter: bool,
    pub escape: bool,
    pub erase: bool,
}

/// Mouse/toque em coordenadas lógicas 1280×720.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Pointer {
    pub x: i16,
    pub y: i16,
    /// Botão esquerdo apertado neste frame.
    pub click: bool,
    /// Roda: positivo desce a lista.
    pub wheel: i8,
}

impl Pointer {
    fn new(x: f32, y: f32, click: bool, wheel: f32) -> Self {
        let step = if wheel > 0.0 { 1 } else if wheel < 0.0 { -1 } else { 0 };
        Self { x: x as i16, y: y as i16, click, wheel: step }
    }
}

/// Entrada do menu já traduzida das teclas (setas/WASD, Enter/Espaço, Esc/Backspace).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct MenuInput {
    pub up: bool,
    pub down: bool,
    pub left: bool,
    pub right: bool,
    pub accept: bool,
    pub back: bool,
    pub refresh: bool,
    /// Tab: abre o downloader no menu de mods e a busca dentro dele.
    pub tab: bool,
    /// Delete: apagar o mod escolhido.
    pub remove: bool,
    /// Q e E: o personagem da semana no Story Mode.
    pub other: [bool; 2],
    /// Seguradas: cima, baixo, esquerda, direita.
    pub held: [bool; 4],
    pub pointer: Pointer,
    pub text: TextInput,
}

impl MenuInput {
    /// Bordas de um frame do `InputTracker` (teclado/gamepad do winit no host wgpu). Só `pressed`: segurar não
    /// repete, igual ao `is_key_pressed` do macroquad. F5 não tem ação: `refresh` fica `false`.
    pub fn from_frame(f: &InputFrame) -> Self {
        Self {
            up: f.pressed(Action::Up),
            down: f.pressed(Action::Down),
            left: f.pressed(Action::Left),
            right: f.pressed(Action::Right),
            accept: f.pressed(Action::Accept),
            back: f.pressed(Action::Back),
            refresh: false,
            tab: f.pressed(Action::CharSelect),
            remove: f.pressed(Action::Remove),
            other: [Action::FilterPrev, Action::FilterNext].map(|a| f.pressed(a)),
            held: [Action::Up, Action::Down, Action::Left, Action::Right].map(|a| f.held(a)),
            pointer: Pointer::new(f.touch.x, f.touch.y, f.touch.just_pressed, f.wheel),
            text: TextInput::default(),
        }
    }

    /// Junta o texto do frame (o `InputFrame` só tem ações).
    pub fn with_text(self, text: TextInput) -> Self {
        Self { text, ..self }
    }

    pub fn from_keyboard() -> Self {
        let any = |keys: &[KeyCode]| keys.iter().any(|k| is_key_pressed(*k));
        // A fila do macroquad guarda o que foi teclado no gameplay: é esvaziada sempre, com ou sem campo de texto.
        let mut typed = Typed::default();
        while let Some(c) = get_char_pressed() {
            typed.push(c);
        }
        let (mx, my) = mouse_position();
        let (sx, sy) = (VIRTUAL_W / screen_width().max(1.0), VIRTUAL_H / screen_height().max(1.0));
        Self {
            up: any(&[KeyCode::Up, KeyCode::W]),
            down: any(&[KeyCode::Down, KeyCode::S]),
            left: any(&[KeyCode::Left, KeyCode::A]),
            right: any(&[KeyCode::Right, KeyCode::D]),
            accept: any(&[KeyCode::Enter, KeyCode::KpEnter, KeyCode::Space]),
            back: any(&[KeyCode::Escape, KeyCode::Backspace]),
            refresh: any(&[KeyCode::F5]),
            tab: any(&[KeyCode::Tab]),
            remove: any(&[KeyCode::Delete]),
            other: [KeyCode::Q, KeyCode::E].map(is_key_pressed),
            held: [[KeyCode::Up, KeyCode::W], [KeyCode::Down, KeyCode::S], [KeyCode::Left, KeyCode::A], [KeyCode::Right, KeyCode::D]].map(|k| k.iter().any(|k| is_key_down(*k))),
            pointer: Pointer::new(mx * sx, my * sy, is_mouse_button_pressed(MouseButton::Left), -mouse_wheel().1),
            text: TextInput {
                typed,
                enter: any(&[KeyCode::Enter, KeyCode::KpEnter]),
                escape: any(&[KeyCode::Escape]),
                erase: any(&[KeyCode::Backspace]),
            },
        }
    }

    /// -1 (cima), +1 (baixo) ou 0.
    pub fn vertical(&self) -> i32 {
        self.down as i32 - self.up as i32
    }

    pub fn horizontal(&self) -> i32 {
        self.right as i32 - self.left as i32
    }

    /// Para onde as teclas seguradas apontam, `[x, y]`. Um toque mais curto que um quadro também conta.
    pub fn way(&self) -> [i32; 2] {
        let [up, down, left, right] = self.held;
        [i32::from(right || self.right) - i32::from(left || self.left), i32::from(down || self.down) - i32::from(up || self.up)]
    }
}

/// O que a tela pede para o laço principal fazer.
#[derive(Debug, Clone, PartialEq)]
pub enum Transition {
    Stay,
    Title,
    MainMenu,
    Freeplay,
    StoryMenu,
    /// Menu de mods ([`crate::mods_menu`]).
    Mods,
    /// Lobby do modo Online ([`crate::online_menu`]).
    Online,
    Options,
    /// `pick` = variação e personagem do Select (vazio nos outros menus).
    StartSong { dir: PathBuf, difficulty: Difficulty, pick: crate::play::SongPick },
    /// Partida Rival do Online: a música da sala, na dificuldade dela.
    StartRival { dir: PathBuf, difficulty: Difficulty },
    /// Semana do Story Mode: músicas em ordem, já filtradas pelas existentes.
    StartWeek { week_id: String, songs: Vec<PathBuf>, difficulty: Difficulty },
    Quit,
}

/// Índice com volta (`delta` pode ser negativo).
pub fn wrap_index(i: usize, delta: i32, len: usize) -> usize {
    if len == 0 {
        return 0;
    }
    (i as i64 + delta as i64).rem_euclid(len as i64) as usize
}

/// Detecta beats a partir de um tempo em ms (aceita voltar no tempo: loop).
#[derive(Debug, Clone)]
pub struct BeatClock {
    pub bpm: f64,
    last_beat: Option<i64>,
}

impl BeatClock {
    pub fn new(bpm: f64) -> Self {
        Self { bpm, last_beat: None }
    }

    pub fn crochet_ms(&self) -> f64 {
        60_000.0 / self.bpm
    }

    pub fn beat_at(&self, ms: f64) -> i64 {
        (ms / self.crochet_ms()).floor() as i64
    }

    /// `true` quando entra num beat novo.
    pub fn update(&mut self, ms: f64) -> bool {
        let b = self.beat_at(ms);
        let hit = self.last_beat != Some(b);
        self.last_beat = Some(b);
        hit
    }

    /// 1.0 no começo do beat caindo até 0.0 no fim (para o "pulse").
    pub fn pulse(&self, ms: f64) -> f32 {
        let frac = (ms / self.crochet_ms()).rem_euclid(1.0) as f32;
        (1.0 - frac).powi(3)
    }
}

/// Estado compartilhado pelos menus: áudio, relógio do beat, a GF e a fonte.
pub struct MenuContext {
    pub audio: MenuAudio,
    pub beat: BeatClock,
    /// Tempo do menu em ms (posição da música ou relógio de parede).
    pub clock_ms: f64,
    last_audio_ms: f64,
    /// Girlfriend dos menus (dança no beat). No macroquad é ela que desenha: pelo contrato quando tem textura,
    /// pelo marcador [`legacy::MENU_GF`] quando é o boneco.
    pub gf: Character,
    /// A mesma GF no contrato (`gfDanceTitle` Sparrow), segue as animações de `gf`. Carregada só pelo host
    /// wgpu ([`MenuContext::load_contract`]); sem ela a GF vira o marcador [`legacy::MENU_GF`].
    pub gf2d: Option<MenuGf2D>,
    pub alphabet: Alphabet,
    /// Segundos desde que o menu abriu (animações de fundo).
    pub time: f32,
    /// Opção "Flashing Lights": piscadas de confirmação e flashes brancos.
    pub flashing_lights: bool,
    /// Conexão do modo Online, a mesma no menu principal e no lobby.
    pub online: Online,
    /// De onde vieram os sons de `audio` (`None` = áudio posto à mão, nunca recarregado).
    audio_files: Option<MenuAudioFiles>,
}

/// Arquivos do áudio dos menus: efeitos na ordem de [`MenuSfx::ALL`] e a música.
#[derive(Debug, Clone, PartialEq)]
struct MenuAudioFiles {
    sfx: [Option<PathBuf>; 3],
    music: Option<PathBuf>,
}

impl MenuAudioFiles {
    fn find() -> Self {
        Self { sfx: MenuSfx::ALL.map(|s| assets::find_sound(s.file_stem())), music: assets::find_music("freakyMenu") }
    }

    fn load(&self) -> (MenuAudio, BeatClock) {
        let audio = MenuAudio::load(self.sfx.clone(), self.music.clone());
        for w in audio.warnings() {
            eprintln!("[menu audio] WARN: {w}");
        }
        (audio, BeatClock::new(assets::music_bpm("freakyMenu").unwrap_or(MENU_BPM)))
    }
}

fn placeholder_gf() -> Character {
    Character::placeholder("gf-title", CharacterData::builtin("gf-title").expect("gf-title embutida"), false)
}

/// `gfDanceTitle` -> `characters/GF_assets` -> boneco.
fn load_menu_gf(store: &mut dyn TextureStore) -> Character {
    let title = Character::from_data_with(store, "gf-title", CharacterData::builtin("gf-title").expect("gf-title embutida"), false);
    if title.has_sprite() {
        return title;
    }
    let gf = Character::load_with(store, "gf", false);
    if gf.has_sprite() { gf } else { title }
}

impl MenuContext {
    /// Sem assets (testes): GF geométrica e texto de fallback.
    pub fn new(audio: MenuAudio) -> Self {
        Self {
            audio,
            beat: BeatClock::new(MENU_BPM),
            clock_ms: 0.0,
            last_audio_ms: -1.0,
            gf: placeholder_gf(),
            gf2d: None,
            alphabet: Alphabet::none(),
            time: 0.0,
            flashing_lights: true,
            online: Online::default(),
            audio_files: None,
        }
    }

    /// Só os sons e a música dos assets (host wgpu: sem janela do macroquad).
    pub fn load_audio() -> Self {
        let files = MenuAudioFiles::find();
        let (audio, beat) = files.load();
        Self { beat, audio_files: Some(files), ..Self::new(audio) }
    }

    /// Depois de trocar os mods: recarrega sons e música só se algum arquivo mudou (senão a música nem para).
    pub fn reload_audio(&mut self) {
        let files = MenuAudioFiles::find();
        if self.audio_files.as_ref().is_none_or(|old| *old == files) {
            return;
        }
        (self.audio, self.beat) = files.load();
        self.audio_files = Some(files);
        self.last_audio_ms = -1.0;
        self.audio.start_music();
    }

    /// Carrega sons/música, GF e alfabeto dos assets (com fallback). Precisa da janela.
    pub fn load() -> Self {
        let mut ctx = Self::load_audio();
        crate::gfx::mq::with_global(|p| ctx.load_graphics(p));
        ctx
    }

    /// GF e alfabeto do build macroquad no `store`.
    pub fn load_graphics(&mut self, store: &mut dyn TextureStore) {
        self.gf = load_menu_gf(store);
        self.alphabet = Alphabet::load_with(store);
    }

    /// Carrega o alfabeto e a GF do contrato no `store` (host wgpu: sem macroquad). A GF de `gf` continua sendo
    /// o boneco (só a lógica de dança); quem desenha é [`MenuGf2D`].
    pub fn load_contract(&mut self, store: &mut dyn TextureStore) {
        self.alphabet = Alphabet::load_with(store);
        self.gf2d = MenuGf2D::load(store);
        if self.gf2d.is_none() {
            eprintln!("[menu] gfDanceTitle ausente: a GF dos menus não aparece no wgpu (sem paridade para o boneco)");
        }
    }

    /// GF na posição `pos` com escala extra `scale`: contrato se houver [`MenuGf2D`] ou se o `gf` tiver textura
    /// (macroquad), senão marcador.
    pub fn render_gf(&self, out: &mut RenderList, pos: Vec2, scale: f32) {
        match &self.gf2d {
            Some(g) => g.draw(out, &self.gf, pos, scale),
            None if self.gf.has_sprite() => self.gf.render(out, pos, scale),
            None => out.legacy(legacy::MENU_GF, [pos.x, pos.y, scale]),
        }
    }

    /// Desenha (macroquad) os marcadores comuns dos menus. `false` = slot desconhecido.
    pub fn draw_legacy(&self, slot: u16, args: [f32; 3]) -> bool {
        match slot {
            legacy::MENU_GF => {
                self.gf.draw_at(vec2(args[0], args[1]), args[2]);
                true
            }
            _ => false,
        }
    }

    /// Beat atual (inteiro) do relógio do menu.
    pub fn beat_number(&self) -> i64 {
        self.beat.beat_at(self.clock_ms)
    }

    /// Avança o relógio, a GF e o alfabeto; retorna `true` num beat novo.
    pub fn tick(&mut self, dt: f32) -> bool {
        self.flashing_lights = crate::settings::flashing_lights(self.flashing_lights);
        match self.audio.music_position_ms() {
            Some(pos) if (pos - self.last_audio_ms).abs() > f64::EPSILON => {
                self.clock_ms = pos;
                self.last_audio_ms = pos;
            }
            _ => self.clock_ms += dt as f64 * 1000.0,
        }
        self.time += dt;
        self.audio.update(dt);
        if let Some(click) = crate::stickers::take_click() {
            self.audio.play_data(click);
        }
        let hit = self.beat.update(self.clock_ms);
        if hit {
            self.gf.on_beat(self.beat_number());
        }
        self.gf.update(dt, self.beat.crochet_ms() / 4.0, false);
        if let Some(g) = self.gf2d.as_mut() {
            g.sync(&self.gf, dt);
        }
        self.alphabet.update(dt);
        hit
    }

    pub fn pulse(&self) -> f32 {
        self.beat.pulse(self.clock_ms)
    }
}

// ---------------------------------------------------------------- GF no contrato

/// GF dos menus (`gfDanceTitle`) desenhada pelo contrato. A lógica (dança no beat) continua no
/// [`Character`] de [`MenuContext::gf`]; aqui só se espelha a animação atual dele.
#[derive(Clone)]
pub struct MenuGf2D {
    sprite: Sprite2D,
    anim: String,
}

impl MenuGf2D {
    /// `images/gfDanceTitle` com as animações da GF embutida `gf-title`.
    pub fn load(store: &mut dyn TextureStore) -> Option<Self> {
        let data = CharacterData::builtin("gf-title")?;
        let (png, xml) = assets::find_sparrow(&data.image);
        let sprite = try_load_sparrow_2d(store, png, xml)?;
        Self::from_sprite(sprite, &data)
    }

    /// Monta a partir de um sprite já carregado (testes usam uma textura falsa).
    pub fn from_sprite(mut sprite: Sprite2D, data: &CharacterData) -> Option<Self> {
        let mut any = false;
        for a in &data.animations {
            any |= if a.indices.is_empty() {
                sprite.add_by_prefix(&a.anim, &a.name, a.fps, a.looped)
            } else {
                sprite.add_by_indices(&a.anim, &a.name, &a.indices, a.fps, a.looped)
            };
        }
        any.then_some(Self { sprite, anim: String::new() })
    }

    /// Animação tocando agora (para testes).
    pub fn current(&self) -> Option<&str> {
        self.sprite.player.current()
    }

    /// Acompanha a animação do `gf` (reinicia quando ela troca) e avança o tempo.
    pub fn sync(&mut self, gf: &Character, dt: f32) {
        if gf.current_anim() != self.anim {
            self.anim.clear();
            self.anim.push_str(gf.current_anim());
            self.sprite.play(&self.anim, true);
        }
        self.sprite.update(dt);
    }

    /// Mesma conta do `Character::draw_at` para Sparrow: `pos - offset`, escala do JSON × `extra`.
    pub fn draw(&self, out: &mut RenderList, gf: &Character, pos: Vec2, extra: f32) {
        let scale = gf.data.scale * extra;
        let off = gf.data.offset_of(gf.current_anim()) * extra;
        self.sprite.draw_ex(out, pos - off, scale, 0xFFFF_FFFF, gf.flipped());
    }
}

// ---------------------------------------------------------------- helpers de desenho

fn text_width(text: &str, size: f32) -> f32 {
    measure_text(text, None, size as u16, 1.0).width
}

/// Texto com contorno preto direto no macroquad (HUD/FPS do `main.rs`). As telas usam [`text_outlined`].
pub fn draw_text_outlined(text: &str, x: f32, y: f32, size: f32, color: Color, align: f32) {
    let x = x - text_width(text, size) * align;
    let outline = Color::new(0.0, 0.0, 0.0, color.a);
    let o = (size / 16.0).max(2.0);
    draw_text(text, x + o * 1.2, y + o * 1.6, size, Color::new(0.0, 0.0, 0.0, color.a * 0.5));
    for (dx, dy) in [(-o, 0.0), (o, 0.0), (0.0, -o), (0.0, o), (-o, -o), (o, o), (-o, o), (o, -o)] {
        draw_text(text, x + dx, y + dy, size, outline);
    }
    draw_text(text, x, y, size, color);
}

/// `align` 0 / 0.5 / 1 (os únicos usados) -> alinhamento do contrato.
fn align_of(a: f32) -> Align {
    if a < 0.25 {
        Align::Left
    } else if a > 0.75 {
        Align::Right
    } else {
        Align::Center
    }
}

/// Texto com contorno preto no contrato (mesma sombra e contorno de [`draw_text_outlined`]); `y` = base.
pub fn text_outlined(out: &mut RenderList, text: &str, x: f32, y: f32, size: f32, color: Color, align: f32) {
    let text = t(text);
    let a = align_of(align);
    let outline = c32(Color::new(0.0, 0.0, 0.0, color.a));
    let o = (size / 16.0).max(2.0);
    out.text(FontId::Ui, text, x + o * 1.2, y + o * 1.6, size, c32(Color::new(0.0, 0.0, 0.0, color.a * 0.5)), a);
    for (dx, dy) in [(-o, 0.0), (o, 0.0), (0.0, -o), (0.0, o), (-o, -o), (o, o), (-o, o), (o, -o)] {
        out.text(FontId::Ui, text, x + dx, y + dy, size, outline, a);
    }
    out.text(FontId::Ui, text, x, y, size, c32(color), a);
}

/// Textura cobrindo a tela inteira (com `extra` de escala).
fn draw_cover(out: &mut RenderList, tex: Tex, extra: f32, offset_y: f32, color: Color) {
    let scale = (VIRTUAL_W / tex.w).max(VIRTUAL_H / tex.h) * extra;
    let size = vec2(tex.w, tex.h) * scale;
    let pos = vec2(VIRTUAL_W - size.x, VIRTUAL_H - size.y) / 2.0 + vec2(0.0, offset_y);
    let p = SpriteParams { dest_size: Some([size.x, size.y]), ..Default::default() };
    out.sprite(tex, pos.x, pos.y, c32(color), &p, Blend::Alpha);
}

/// Fundo em faixas (gradiente vertical simples) para quando não há imagem.
fn draw_gradient(out: &mut RenderList, top: Color, bottom: Color) {
    const BANDS: usize = 24;
    let h = VIRTUAL_H / BANDS as f32;
    for i in 0..BANDS {
        let t = i as f32 / (BANDS - 1) as f32;
        let c = Color::new(
            top.r + (bottom.r - top.r) * t,
            top.g + (bottom.g - top.g) * t,
            top.b + (bottom.b - top.b) * t,
            1.0,
        );
        out.rect(0.0, i as f32 * h, VIRTUAL_W, h + 1.0, c32(c));
    }
}

/// Fundo de fallback no estilo `menuBG`/`menuDesat`: degradê na cor `tint`
/// com raios claros girando devagar a partir do centro.
pub fn menu_backdrop(out: &mut RenderList, tint: Color, time: f32, offset_y: f32) {
    draw_gradient(out, tint, Color::new(tint.r * 0.78, tint.g * 0.7, tint.b * 0.7, 1.0));
    let center = vec2(VIRTUAL_W * 0.5, VIRTUAL_H * 0.42 + offset_y);
    const RAYS: usize = 18;
    let r = VIRTUAL_W * 1.2;
    let ray = c32(Color::new(1.0, 1.0, 1.0, 0.09));
    for i in 0..RAYS {
        let a0 = time * 0.05 + i as f32 / RAYS as f32 * std::f32::consts::TAU;
        let a1 = a0 + std::f32::consts::TAU / RAYS as f32 * 0.5;
        let (b, c) = (center + vec2(a0.cos(), a0.sin()) * r, center + vec2(a1.cos(), a1.sin()) * r);
        out.tri([center.x, center.y], [b.x, b.y], [c.x, c.y], ray);
    }
    // Ondas claras (lembram o desenho do menuBG).
    let wave = c32(Color::new(1.0, 1.0, 1.0, 0.07));
    for k in 0..3 {
        let y = VIRTUAL_H * (0.25 + 0.3 * k as f32) + offset_y;
        let mut prev = vec2(0.0, y);
        for i in 1..=32 {
            let x = VIRTUAL_W * i as f32 / 32.0;
            let p = vec2(x, y + (x * 0.012 + time * 0.8 + k as f32).sin() * 22.0);
            out.line([prev.x, prev.y], [p.x, p.y], 10.0, wave);
            prev = p;
        }
    }
}

/// Transição do FNF (degradê preto descendo) no contrato. `progress` 0 = tela coberta, 1 = tela livre.
pub fn transition_2d(out: &mut RenderList, progress: f32) {
    let p = progress.clamp(0.0, 1.0);
    if p >= 1.0 {
        return;
    }
    const EDGE: f32 = 240.0;
    let top = p * (VIRTUAL_H + EDGE);
    out.rect(0.0, top, VIRTUAL_W, VIRTUAL_H - top + 1.0, 0x0000_00FF);
    const BANDS: usize = 16;
    for i in 0..BANDS {
        let t = i as f32 / BANDS as f32;
        let y = top - EDGE + t * EDGE;
        out.rect(0.0, y, VIRTUAL_W, EDGE / BANDS as f32 + 1.0, c32(Color::new(0.0, 0.0, 0.0, t)));
    }
}

/// [`transition_2d`] desenhada agora no macroquad (laço do `main.rs`).
///
/// Com os adesivos na tela ela não aparece: eles já cobrem a troca. No primeiro quadro, em que a tela nova ainda não foi desenhada, o
/// fundo deles é preto.
pub fn draw_transition(progress: f32) {
    if progress.clamp(0.0, 1.0) >= 1.0 {
        return;
    }
    if crate::stickers::covering() {
        if progress <= 0.0 {
            crate::gfx::mq::draw_now(|out, _| out.clear(0x0000_00FF), |_, _| {});
        }
        return;
    }
    crate::gfx::mq::draw_now(|out, _| transition_2d(out, progress), |_, _| {});
}

fn with_alpha(c: Color, a: f32) -> Color {
    Color::new(c.r, c.g, c.b, c.a * a)
}

fn load_sprite(store: &mut dyn TextureStore, name: &str) -> Option<Sprite2D> {
    let (png, xml) = assets::find_sparrow(name);
    try_load_sparrow_2d(store, png, xml)
}

fn load_image(store: &mut dyn TextureStore, name: &str) -> Option<Tex> {
    let path = assets::find_image(name)?;
    load_tex(store, &path).map_err(|e| eprintln!("[menu] {e}")).ok()
}

// ---------------------------------------------------------------- Title

/// Pares de frases aleatórias da intro (`data/introText.txt` substitui).
const INTRO_TEXTS: [(&str, &str); 6] = [
    ("feito em rust", "sem garbage collector"),
    ("moonlua engine", "by moonzuw"),
    ("sparrow v2", "agora nativo"),
    ("beep", "bop"),
    ("moonlua engine", "agora com lua"),
    ("sick sick sick", "full combo"),
];

/// Lê `introText.txt` (`parte1--parte2` por linha).
pub fn parse_intro_texts(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| {
            let (a, b) = l.trim().split_once("--")?;
            Some((a.trim().to_string(), b.trim().to_string()))
        })
        .filter(|(a, b)| !a.is_empty() || !b.is_empty())
        .collect()
}

fn pick_intro_text() -> (String, String) {
    let from_file = assets::find_asset("data/introText.txt")
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|t| parse_intro_texts(&t))
        .unwrap_or_default();
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as usize)
        .unwrap_or(0);
    if from_file.is_empty() {
        let (a, b) = INTRO_TEXTS[seed % INTRO_TEXTS.len()];
        (a.into(), b.into())
    } else {
        from_file[seed % from_file.len()].clone()
    }
}

/// Texto da intro em cada beat (mesma cadência do `TitleState.hx`).
/// `None` = intro terminou (beat 16).
pub fn intro_lines(beat: i64, pair: &(String, String)) -> Option<Vec<String>> {
    let v = |l: &[&str]| Some(l.iter().map(|s| s.to_string()).collect());
    match beat {
        i64::MIN..=0 => v(&[]),
        1..=2 => v(&["made with"]),
        3 => v(&["made with", "by moonzuw"]),
        4 => v(&[]),
        5 => v(&["medalhas no"]),
        6..=7 => v(&["medalhas no", "newgrounds"]),
        8 => v(&[]),
        9..=10 => v(&[&pair.0]),
        11 => v(&[&pair.0, &pair.1]),
        12 => v(&[]),
        13 => v(&["friday"]),
        14 => v(&["friday", "night"]),
        15 => v(&["friday", "night", "funkin"]),
        _ => None,
    }
}

/// Imagem que acompanha os textos num beat da intro.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Badge {
    /// O logotipo da engine, entre "made with" e quem a fez.
    Engine,
    /// O do Newgrounds, embaixo do nome, como no FNF.
    Newgrounds,
}

/// Do segundo beat de cada quadro em diante, como o logotipo do Newgrounds no FNF.
fn intro_badge(beat: i64) -> Option<Badge> {
    match beat {
        2..=3 => Some(Badge::Engine),
        6..=7 => Some(Badge::Newgrounds),
        _ => None,
    }
}

pub struct TitleState {
    /// Logotipos da abertura e o da tela de título da engine ([`crate::branding`]).
    made_with: Option<Logo>,
    newgrounds: Option<Newgrounds>,
    /// Segundos desde que ele entrou na abertura.
    newgrounds_age: f32,
    engine_logo: Option<Logo>,
    /// Quanto o logotipo ainda está crescido pelo último beat, 1 a 0.
    bump: f32,
    logo: Option<Sprite2D>,
    enter: Option<Sprite2D>,
    /// "Press Enter" do FNF v0.8 (atlas do Animate, rótulos `Idle`/`Confirm`) no macroquad
    /// ([`LoadCaps::legacy_mq`], marcador [`legacy::TITLE_ENTER_ATLAS`]).
    enter_atlas: Option<AnimateSprite>,
    /// O mesmo atlas no contrato (wgpu, [`LoadCaps::CONTRACT`]). Sem ele cai no texto "Aperte ENTER para começar".
    enter_atlas2d: Option<AnimateSprite2D>,
    /// A intro (textos no beat) só roda na primeira vez, como no FNF.
    pub intro_done: bool,
    intro_start_beat: Option<i64>,
    intro_pair: (String, String),
    /// Tempo restante até ir para o MainMenu depois do Enter.
    leaving: Option<f32>,
    flash: f32,
    time: f32,
    /// Tela de título do mod, no lugar da comum depois da abertura.
    custom: Option<ModTitle>,
    /// Vídeo de abertura do mod que ainda não passou, e ele tocando.
    opening: Option<PathBuf>,
    video: crate::video::VideoScreen,
}

/// [`crate::stage_setup::TitleScreen`] com a arte carregada.
struct ModTitle {
    stage: Stage,
    cues: Vec<Cue>,
    track: Track,
    /// Segundos desde que ela aparece.
    t: f64,
}

impl ModTitle {
    /// `None` = não há uma, ou falta uma imagem dela: a tela comum.
    fn load(store: &mut dyn TextureStore) -> Option<Self> {
        let TitleScreen { props, cues } = crate::stage_setup::title_of_mods()?;
        let mut stage = Stage::of_props(store, "title", StageSetup { zoom: 1.0, props, ..Default::default() });
        if stage.misses_images() {
            eprintln!("[menu] tela de título do mod sem todas as imagens: vale a comum");
            stage.release(store);
            return None;
        }
        Some(Self::of(stage, cues))
    }

    fn of(stage: Stage, cues: Vec<Cue>) -> Self {
        Self { stage, cues, track: Track::default(), t: 0.0 }
    }

    fn update(&mut self, dt: f32) {
        self.t += f64::from(dt);
        let now = self.t * 1000.0;
        self.track.follow(&self.cues, now, &mut self.stage);
        self.stage.set_song_ms(now);
        self.stage.update(dt);
    }

    fn render(&self, out: &mut RenderList) {
        self.stage.render_screen_layers(out, &StageCamera::new(1.0, 1.0));
    }
}

impl TitleState {
    /// Sem sprites (fallback total; usado nos testes).
    pub fn empty() -> Self {
        Self {
            made_with: None,
            newgrounds: None,
            newgrounds_age: 0.0,
            engine_logo: None,
            bump: 0.0,
            logo: None,
            enter: None,
            enter_atlas: None,
            enter_atlas2d: None,
            intro_done: false,
            intro_start_beat: None,
            intro_pair: (INTRO_TEXTS[0].0.into(), INTRO_TEXTS[0].1.into()),
            leaving: None,
            flash: 0.0,
            time: 0.0,
            custom: None,
            opening: None,
            video: Default::default(),
        }
    }

    /// Tenta carregar os sprites do título no painter macroquad da thread. Precisa da janela.
    pub fn load() -> Self {
        crate::gfx::mq::with_global(|p| Self::load_with(p, LoadCaps::MQ)).unwrap_or_else(Self::empty)
    }

    /// Carrega os sprites no `store` do contrato.
    pub fn load_with(store: &mut dyn TextureStore, caps: LoadCaps) -> Self {
        let mut s = Self::empty();
        s.intro_pair = pick_intro_text();
        s.made_with = Logo::intro(store);
        s.newgrounds = Newgrounds::load(store);
        s.engine_logo = Logo::title(store);
        s.custom = ModTitle::load(store);
        s.opening = crate::video::opening().filter(|p| !crate::settings::opening_seen(p));
        s.logo = load_sprite(store, "logoBumpin").and_then(|mut sp| {
            sp.add_first_prefix("bump", &["logo bumpin", "logoBumpin", "logo"], 24.0, false).then(|| {
                sp.play("bump", true);
                sp
            })
        });
        s.enter = load_sprite(store, "titleEnter").and_then(|mut sp| {
            let idle = sp.add_first_prefix("idle", &["Press Enter to Begin", "ENTER IDLE"], 24.0, true);
            sp.add_first_prefix("press", &["ENTER PRESSED"], 24.0, true);
            idle.then(|| {
                sp.play("idle", true);
                sp
            })
        });
        let enter_dir = || assets::find_asset("images/title-screen-text/Animation.json").and_then(|p| Some(p.parent()?.to_path_buf()));
        if s.enter.is_none() && caps.legacy_mq {
            s.enter_atlas = enter_dir().and_then(|d| AnimateSprite::load(&d)).and_then(|mut at| {
                let ok = at.add("idle", "Idle", &[], 0.0, true);
                at.add("press", "Confirm", &[], 0.0, false);
                ok.then(|| {
                    at.play("idle", true);
                    at
                })
            });
        } else if s.enter.is_none() {
            s.enter_atlas2d = enter_dir().and_then(|d| AnimateSprite2D::load(store, &d)).and_then(|mut at| {
                let ok = at.add("idle", "Idle", &[], 0.0, true);
                at.add("press", "Confirm", &[], 0.0, false);
                if ok {
                    at.play("idle", true);
                    Some(at)
                } else {
                    at.release(store);
                    None
                }
            });
        }
        s
    }

    pub fn has_sprites(&self) -> bool {
        self.logo.is_some() || self.enter.is_some() || self.enter_atlas.is_some() || self.enter_atlas2d.is_some()
    }

    pub fn on_enter(&mut self, ctx: &mut MenuContext) {
        self.leaving = None;
        self.flash = 0.0;
        if let Some(e) = self.enter.as_mut() {
            e.play("idle", true);
        }
        if let Some(e) = self.enter_atlas.as_mut() {
            e.play("idle", true);
        }
        if let Some(e) = self.enter_atlas2d.as_mut() {
            e.play("idle", true);
        }
        if let Some(p) = self.opening.take()
            && self.video.start(&p)
        {
            // Como no mod: uma vez por instalação, mesmo que alguém o pule.
            crate::settings::mark_opening(&p);
            ctx.audio.pause_music();
            return;
        }
        self.start_intro(ctx);
    }

    fn start_intro(&mut self, ctx: &mut MenuContext) {
        ctx.audio.start_music();
        if !self.intro_done && self.intro_start_beat.is_none() {
            self.intro_start_beat = Some(ctx.beat_number());
        }
    }

    /// Leva o quadro do vídeo de abertura para a textura, ou a devolve quando ele acaba. Uma vez por frame, antes do desenho.
    pub fn sync_video(&mut self, store: &mut dyn TextureStore) {
        self.video.sync(store);
    }

    /// Beat relativo ao começo da intro.
    fn intro_beat(&self, ctx: &MenuContext) -> i64 {
        ctx.beat_number() - self.intro_start_beat.unwrap_or(0)
    }

    pub fn skip_intro(&mut self) {
        if !self.intro_done {
            self.intro_done = true;
            self.flash = 1.0;
        }
    }

    pub fn on_beat(&mut self) {
        self.bump = 1.0;
        if let Some(logo) = self.logo.as_mut() {
            logo.play("bump", true);
        }
        if let Some(c) = self.custom.as_mut() {
            c.stage.on_step(0);
        }
    }

    pub fn update(&mut self, input: &MenuInput, dt: f32, ctx: &mut MenuContext, beat_hit: bool) -> Transition {
        if self.video.is_playing() {
            if !self.video.update(dt, input.accept || input.back, |d| ctx.audio.play_clip(d)) {
                self.start_intro(ctx);
            }
            return Transition::Stay;
        }
        self.time += dt;
        self.flash = (self.flash - dt).max(0.0);
        self.bump *= (-dt * 7.0).exp();
        if beat_hit {
            self.on_beat();
        }
        for sp in [&mut self.logo, &mut self.enter].into_iter().flatten() {
            sp.update(dt);
        }
        if let Some(e) = self.enter_atlas.as_mut() {
            e.update(dt);
        }
        if let Some(e) = self.enter_atlas2d.as_mut() {
            e.update(dt);
        }

        if let Some(c) = self.custom.as_mut().filter(|_| self.intro_done) {
            c.update(dt);
        }

        if !self.intro_done {
            let shown = intro_badge(self.intro_beat(ctx)) == Some(Badge::Newgrounds);
            self.newgrounds_age = if shown { self.newgrounds_age + dt } else { 0.0 };
            if intro_lines(self.intro_beat(ctx), &self.intro_pair).is_none() || input.accept || input.back {
                self.skip_intro();
            }
            return Transition::Stay;
        }

        if let Some(t) = self.leaving.as_mut() {
            *t -= dt;
            if *t <= 0.0 || input.accept {
                self.leaving = None;
                return Transition::MainMenu;
            }
            return Transition::Stay;
        }
        if input.back {
            return Transition::Quit;
        }
        if input.accept {
            ctx.audio.play(MenuSfx::Confirm);
            self.flash = 1.0;
            self.leaving = Some(CONFIRM_DELAY);
            if let Some(e) = self.enter.as_mut() {
                e.play("press", true);
            }
            if let Some(e) = self.enter_atlas.as_mut() {
                e.play("press", true);
            }
            if let Some(e) = self.enter_atlas2d.as_mut() {
                e.play("press", true);
            }
        }
        Transition::Stay
    }

    /// Desenha agora no macroquad (build padrão).
    pub fn draw(&mut self, ctx: &MenuContext) {
        crate::gfx::mq::with_global(|p| self.sync_video(p));
        crate::gfx::mq::draw_now(|out, m| self.render(ctx, out, m), |slot, args| self.draw_legacy(ctx, slot, args));
    }

    /// Marcadores sem paridade (só macroquad).
    pub fn draw_legacy(&self, ctx: &MenuContext, slot: u16, args: [f32; 3]) {
        if slot == legacy::TITLE_ENTER_ATLAS {
            if let Some(at) = &self.enter_atlas {
                at.draw(title_enter_transform(), WHITE);
            }
        } else {
            ctx.draw_legacy(slot, args);
        }
    }

    /// Monta o frame no contrato.
    pub fn render(&self, ctx: &MenuContext, out: &mut RenderList, m: &dyn TextMetrics) {
        out.clear(0x0000_00FF);
        if self.video.is_playing() {
            return self.video.render(out);
        }

        if !self.intro_done {
            if let Some(lines) = intro_lines(self.intro_beat(ctx), &self.intro_pair) {
                let beat = self.intro_beat(ctx);
                if (1..=3).contains(&beat) {
                    return self.render_made_with(ctx, out, m, &lines, beat);
                }
                if let (Some(Badge::Newgrounds), Some(ng)) = (intro_badge(beat), &self.newgrounds) {
                    ng.draw(out, [VIRTUAL_W / 2.0, VIRTUAL_H * 0.52 + 145.0], [300.0, 290.0], self.newgrounds_age, self.bump);
                }
                // createCoolText: linhas centralizadas a partir de y = 200.
                for (i, line) in lines.iter().enumerate() {
                    ctx.alphabet.draw(out, m, &t(line).to_uppercase(), VIRTUAL_W / 2.0, 200.0 + i as f32 * 80.0, 62.0, WHITE, 0.5);
                }
            }
            return;
        }

        let ours = self.engine_logo.filter(|_| TitleLook::current() == TitleLook::MoonLua);
        if let Some(c) = self.custom.as_ref().filter(|_| ours.is_none()) {
            c.render(out);
            return self.render_flash(ctx, out);
        }

        let pulse = ctx.pulse();
        // A mesma tela, com o logotipo da engine ou com o do jogo.
        match (&self.logo, &ours) {
            (_, Some(logo)) => logo.draw(out, [VIRTUAL_W * 0.26, VIRTUAL_H * 0.34], [600.0, 400.0], 1.0 + 0.045 * self.bump),
            (Some(logo), None) => logo.draw(out, vec2(-150.0, -100.0), 1.0, 0xFFFF_FFFF),
            _ => draw_fallback_logo(out, vec2(VIRTUAL_W * 0.27, VIRTUAL_H * 0.36), 1.0 + 0.06 * pulse),
        }

        // GF na frente do logo (ordem do TitleState.hx).
        ctx.render_gf(out, vec2(VIRTUAL_W * 0.4, VIRTUAL_H * 0.07), 1.0);

        self.render_enter(out);
        self.render_flash(ctx, out);
    }

    /// "Made with", o logotipo e quem a fez. Sem a imagem, o nome por escrito.
    fn render_made_with(&self, ctx: &MenuContext, out: &mut RenderList, m: &dyn TextMetrics, lines: &[String], beat: i64) {
        let write = |out: &mut RenderList, s: &str, y: f32| ctx.alphabet.draw(out, m, &s.to_uppercase(), VIRTUAL_W / 2.0, y, 62.0, WHITE, 0.5);
        for (line, y) in lines.iter().zip([50.0, 625.0]) {
            write(out, line, y);
        }
        if intro_badge(beat) == Some(Badge::Engine) {
            match self.made_with {
                Some(logo) => logo.draw(out, [VIRTUAL_W / 2.0, 375.0], [660.0, 430.0], 1.0 + 0.03 * self.bump),
                None => write(out, "moonlua engine", 355.0),
            }
        }
    }

    fn render_enter(&self, out: &mut RenderList) {
        match (&self.enter, &self.enter_atlas, &self.enter_atlas2d) {
            (Some(e), _, _) => e.draw(out, vec2(100.0, VIRTUAL_H * 0.8), 1.0, 0xFFFF_FFFF),
            (None, Some(_), _) => out.legacy(legacy::TITLE_ENTER_ATLAS, [0.0; 3]),
            (None, None, Some(at)) => at.draw(out, title_enter_transform(), 0xFFFF_FFFF),
            (None, None, None) => {
                let pressed = self.leaving.is_some();
                let blink = if pressed {
                    ((self.time * 20.0) as i32 % 2 == 0) as i32 as f32
                } else {
                    0.55 + 0.45 * (self.time * 3.0).sin().abs()
                };
                let color = if pressed { WHITE } else { Color::from_rgba(51, 255, 255, 255) };
                text_outlined(out, "Aperte ENTER para começar", VIRTUAL_W * 0.33, VIRTUAL_H * 0.92, 56.0, with_alpha(color, blink), 0.5);
            }
        }
    }

    fn render_flash(&self, ctx: &MenuContext, out: &mut RenderList) {
        if self.flash > 0.0 && ctx.flashing_lights {
            out.rect(0.0, 0.0, VIRTUAL_W, VIRTUAL_H, c32(Color::new(1.0, 1.0, 1.0, self.flash)));
        }
    }
}

/// Centro do texto visível de `images/title-screen-text` (FNF v0.8).
const TITLE_TEXT_VISIBLE_CENTER: Vec2 = vec2(-87.5, -8.0);

/// Posição do "Press Enter" em atlas (mesma no macroquad e no contrato). O quadro (1480 px) tem margem
/// transparente à direita: o texto visível vai de x = -590 a 415 no atlas, centro em (-87.5, -8).
fn title_enter_transform() -> Affine {
    let t = vec2(VIRTUAL_W / 2.0, VIRTUAL_H * 0.89) - TITLE_TEXT_VISIBLE_CENTER;
    Affine([1.0, 0.0, 0.0, 1.0, t.x, t.y])
}

/// Logo "Friday Night Funkin'" geométrico (inclinado, com "bump" no beat).
fn draw_fallback_logo(out: &mut RenderList, center: Vec2, s: f32) {
    let tri = |out: &mut RenderList, a: Vec2, b: Vec2, c: Vec2, col: Color| out.tri([a.x, a.y], [b.x, b.y], [c.x, c.y], c32(col));
    // Placa inclinada atrás do texto.
    let corners = [vec2(-330.0, -190.0), vec2(330.0, -230.0), vec2(350.0, 200.0), vec2(-310.0, 230.0)]
        .map(|p| center + p * s);
    tri(out, corners[0], corners[1], corners[2], Color::from_rgba(20, 10, 40, 255));
    tri(out, corners[0], corners[2], corners[3], Color::from_rgba(20, 10, 40, 255));
    let inner = corners.map(|p| center + (p - center) * 0.94);
    tri(out, inner[0], inner[1], inner[2], Color::from_rgba(70, 30, 120, 255));
    tri(out, inner[0], inner[2], inner[3], Color::from_rgba(70, 30, 120, 255));
    let lines = [
        ("FRIDAY", 92.0, Color::from_rgba(255, 220, 60, 255), -115.0),
        ("NIGHT", 92.0, Color::from_rgba(255, 220, 60, 255), -20.0),
        ("FUNKIN'", 128.0, Color::from_rgba(80, 220, 255, 255), 100.0),
    ];
    for (text, size, color, dy) in lines {
        text_outlined(out, text, center.x, center.y + dy * s, size * s, color, 0.5);
    }
    text_outlined(out, "MoonLua Engine", center.x + 150.0 * s, center.y + 170.0 * s, 34.0 * s, WHITE, 0.5);
}

// ---------------------------------------------------------------- MainMenu

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuOption {
    StoryMode,
    Freeplay,
    Online,
    /// Menu Skins ([`crate::skins_menu`]).
    Skins,
    /// Menu de mods: sempre logo acima das opções.
    Mods,
    Options,
}

impl MenuOption {
    pub const ALL: [MenuOption; 6] = [Self::StoryMode, Self::Freeplay, Self::Online, Self::Skins, Self::Mods, Self::Options];

    pub fn label(self) -> &'static str {
        match self {
            Self::StoryMode => "STORY MODE",
            Self::Freeplay => "FREEPLAY",
            Self::Online => "ONLINE",
            Self::Skins => "SKINS",
            Self::Mods => "MODS",
            Self::Options => "OPTIONS",
        }
    }

    /// Atlas possíveis (v0.8, depois 0.2.x) e prefixos (parado, selecionado).
    fn sprite_candidates(self) -> ([&'static str; 2], [&'static str; 4], [&'static str; 4]) {
        match self {
            Self::StoryMode => (
                ["mainmenu/storymode", "mainmenu/menu_story_mode"],
                ["storymode idle", "story mode basic", "story_mode basic", "storymode basic"],
                ["storymode selected", "story mode white", "story_mode white", "storymode white"],
            ),
            Self::Freeplay => (
                ["mainmenu/freeplay", "mainmenu/menu_freeplay"],
                ["freeplay idle", "freeplay basic", "freeplay basic", "freeplay basic"],
                ["freeplay selected", "freeplay white", "freeplay white", "freeplay white"],
            ),
            // Só existe se um mod trouxer; senão vem do `button_text`.
            Self::Online => (
                ["mainmenu/online", "mainmenu/menu_online"],
                ["online idle", "online basic", "online basic", "online basic"],
                ["online selected", "online white", "online white", "online white"],
            ),
            // Idem.
            Self::Skins => (
                ["mainmenu/skins", "mainmenu/menu_skins"],
                ["skins idle", "skins basic", "skins basic", "skins basic"],
                ["skins selected", "skins white", "skins white", "skins white"],
            ),
            // O jogo base não tem este botão (a Psych tem `menu_mods`): sem atlas, vem do `button_text`.
            Self::Mods => (
                ["mainmenu/mods", "mainmenu/menu_mods"],
                ["mods idle", "mods basic", "mods basic", "mods basic"],
                ["mods selected", "mods white", "mods white", "mods white"],
            ),
            Self::Options => (
                ["mainmenu/options", "mainmenu/menu_options"],
                ["options idle", "options basic", "options basic", "options basic"],
                ["options selected", "options white", "options white", "options white"],
            ),
        }
    }
}

pub struct MainMenuState {
    pub selected: usize,
    items: [Option<Sprite2D>; MenuOption::ALL.len()],
    bg: Option<Tex>,
    bg_flash: Option<Tex>,
    /// `bg_flash` já é magenta (não tingir).
    flash_is_magenta: bool,
    confirming: Option<(f32, MenuOption)>,
    camera_y: f32,
    time: f32,
}

impl MainMenuState {
    pub fn empty() -> Self {
        Self {
            selected: 0,
            items: [const { None }; MenuOption::ALL.len()],
            bg: None,
            bg_flash: None,
            flash_is_magenta: false,
            confirming: None,
            camera_y: 0.0,
            time: 0.0,
        }
    }

    /// Carrega no painter macroquad da thread. Precisa da janela.
    pub fn load() -> Self {
        crate::gfx::mq::with_global(|p| Self::load_with(p)).unwrap_or_else(Self::empty)
    }

    /// Carrega no `store` do contrato (tudo do MainMenu tem paridade).
    pub fn load_with(store: &mut dyn TextureStore) -> Self {
        let mut s = Self::empty();
        s.bg = load_image(store, "menuBG");
        // v0.8 tem o fundo magenta pronto; antes era o menuDesat tingido.
        s.bg_flash = load_image(store, "menuBGMagenta");
        s.flash_is_magenta = s.bg_flash.is_some();
        if s.bg_flash.is_none() {
            s.bg_flash = load_image(store, "menuDesat");
        }
        let old_sheet = load_sprite(store, "FNF_main_menu_assets");
        for (slot, opt) in s.items.iter_mut().zip(MenuOption::ALL) {
            let (files, idle, selected) = opt.sprite_candidates();
            let sprite = files.iter().find_map(|f| load_sprite(store, f)).or_else(|| old_sheet.clone());
            let ready = |mut sp: Sprite2D| {
                let ok = sp.add_first_prefix("idle", &idle, 24.0, true);
                if !sp.add_first_prefix("selected", &selected, 24.0, true) && ok {
                    sp.add_first_prefix("selected", &idle, 24.0, true);
                }
                ok.then(|| {
                    sp.play("idle", true);
                    sp
                })
            };
            *slot = sprite.and_then(ready);
            // Mesmo traço dos outros botões: letras deles.
            let sheet = |name| match assets::find_sparrow(name) {
                (Some(png), Some(xml)) => Some((png, xml)),
                _ => None,
            };
            if slot.is_none() && opt == MenuOption::Mods {
                *slot = sheet("mainmenu/storymode").and_then(|(p, x)| crate::button_text::load(store, &p, &x)).and_then(ready);
            } else if slot.is_none() && opt == MenuOption::Skins {
                *slot = sheet("mainmenu/options").and_then(|(p, x)| crate::button_text::load_skins(store, &p, &x)).and_then(ready);
            } else if slot.is_none() && opt == MenuOption::Online {
                let both = sheet("mainmenu/options").zip(sheet("mainmenu/freeplay"));
                *slot = both.and_then(|(o, f)| crate::button_text::load_online(store, &o, &f)).and_then(ready);
            }
        }
        s.refresh_anims();
        s
    }

    /// Sprite do botão de `opt` (`None` = desenhado em texto).
    pub fn sprite(&self, opt: MenuOption) -> Option<&Sprite2D> {
        let i = MenuOption::ALL.iter().position(|o| *o == opt)?;
        self.items.get(i)?.as_ref()
    }

    pub fn current(&self) -> MenuOption {
        MenuOption::ALL.get(self.selected).copied().unwrap_or(MenuOption::ALL[0])
    }

    fn refresh_anims(&mut self) {
        for (i, item) in self.items.iter_mut().enumerate() {
            if let Some(sp) = item {
                sp.play(if i == self.selected { "selected" } else { "idle" }, false);
            }
        }
    }

    pub fn on_enter(&mut self, ctx: &mut MenuContext) {
        self.confirming = None;
        self.refresh_anims();
        ctx.audio.start_music();
    }

    pub fn update(&mut self, input: &MenuInput, dt: f32, ctx: &mut MenuContext) -> Transition {
        // Passagem da volta de uma música que os menus de um mod abriram.
        if crate::mod_hub::trip::coming() {
            return Transition::Mods;
        }
        self.time += dt;
        ctx.online.tick(dt);
        for sp in self.items.iter_mut().flatten() {
            sp.update(dt);
        }
        let target = (self.selected as f32 - (MenuOption::ALL.len() - 1) as f32 / 2.0) * 12.0;
        self.camera_y += (target - self.camera_y) * (dt * 8.0).min(1.0);

        if let Some((t, opt)) = self.confirming.as_mut() {
            *t -= dt;
            if *t <= 0.0 {
                let opt = *opt;
                self.confirming = None;
                return match opt {
                    MenuOption::StoryMode => Transition::StoryMenu,
                    MenuOption::Freeplay => Transition::Freeplay,
                    MenuOption::Online => Transition::Online,
                    MenuOption::Mods => Transition::Mods,
                    MenuOption::Skins => {
                        crate::skins_menu::ask();
                        Transition::Options
                    }
                    MenuOption::Options => Transition::Options,
                };
            }
            return Transition::Stay;
        }

        if input.back {
            ctx.audio.play(MenuSfx::Cancel);
            return Transition::Title;
        }
        let v = input.vertical();
        if v != 0 {
            self.selected = wrap_index(self.selected, v, MenuOption::ALL.len());
            ctx.audio.play(MenuSfx::Scroll);
            self.refresh_anims();
        }
        if input.accept {
            ctx.audio.play(MenuSfx::Confirm);
            self.confirming = Some((CONFIRM_DELAY, self.current()));
            if self.current() == MenuOption::Freeplay {
                // A piscada da confirmação já serve para decodificar as imagens da próxima tela.
                crate::preload::begin("select", &[]);
            }
        }
        Transition::Stay
    }

    /// Desenha agora no macroquad (build padrão).
    pub fn draw(&self, ctx: &MenuContext) {
        crate::gfx::mq::draw_now(|out, m| self.render(ctx, out, m), |slot, args| {
            ctx.draw_legacy(slot, args);
        });
    }

    /// Monta o frame no contrato.
    pub fn render(&self, ctx: &MenuContext, out: &mut RenderList, m: &dyn TextMetrics) {
        let flicker = ctx.flashing_lights && self.confirming.is_some() && (self.time * 10.0) as i32 % 2 == 0;
        let offset_y = -self.camera_y * 0.3;
        // menuBG amarelo; na confirmação pisca o menuDesat magenta (0xFFfd719b).
        let magenta = Color::from_rgba(253, 113, 155, 255);
        match (self.bg, self.bg_flash) {
            (_, Some(flash)) if flicker => {
                draw_cover(out, flash, 1.18, offset_y, if self.flash_is_magenta { WHITE } else { magenta })
            }
            (Some(bg), _) => draw_cover(out, bg, 1.18, offset_y, WHITE),
            _ if flicker => menu_backdrop(out, magenta, ctx.time, offset_y),
            _ => menu_backdrop(out, Color::from_rgba(253, 216, 77, 255), ctx.time, offset_y),
        }

        // Girlfriend na frente do fundo, à direita.
        ctx.render_gf(out, vec2(770.0, 190.0 - self.camera_y * 0.2), 0.72);

        let pulse = ctx.pulse();
        let cx = MAIN_MENU_X;
        for (i, opt) in MenuOption::ALL.iter().enumerate() {
            let active = i == self.selected;
            let y = MAIN_MENU_TOP + i as f32 * MAIN_MENU_GAP - self.camera_y;
            let mut alpha = 1.0;
            if let Some((t, _)) = self.confirming {
                if active {
                    alpha = if (self.time * 20.0) as i32 % 2 == 0 { 1.0 } else { 0.0 };
                } else {
                    alpha = (t / CONFIRM_DELAY).clamp(0.0, 1.0);
                }
            }
            match self.items.get(i).and_then(Option::as_ref) {
                Some(sp) => {
                    let scale = MAIN_MENU_SCALE * if active { 1.0 + 0.03 * pulse } else { 1.0 };
                    sp.draw_centered(out, vec2(cx, y), scale, c32(with_alpha(WHITE, alpha)));
                }
                None => {
                    let h = if active { 80.0 + 6.0 * pulse } else { 70.0 };
                    let color = if active { WHITE } else { Color::from_rgba(255, 200, 120, 255) };
                    if active {
                        let w = ctx.alphabet.width(m, opt.label(), h) + 70.0;
                        out.rect(cx - w / 2.0, y - h * 0.62, w, h * 1.24, c32(Color::new(1.0, 1.0, 1.0, 0.22 * alpha)));
                    }
                    ctx.alphabet.draw(out, m, opt.label(), cx, y - h / 2.0, h, with_alpha(color, alpha), 0.5);
                }
            }
            if *opt == MenuOption::Online {
                // Indicador discreto: bolinha + estado, à direita do botão.
                let link = ctx.online.view().link;
                let color = Color::from_hex(link.color() >> 8);
                out.circle([cx + ONLINE_BADGE_X, y], 9.0, c32(Color::new(0.0, 0.0, 0.0, alpha)));
                out.circle([cx + ONLINE_BADGE_X, y], 6.0, c32(with_alpha(color, alpha)));
                let badge = t(ctx.online.badge());
                let size = crate::mods_menu::fit(m, badge, 22.0, 200.0);
                text_outlined(out, badge, cx + ONLINE_BADGE_X + 16.0, y + 7.0, size, with_alpha(color, alpha), 0.0);
            }
        }

        text_outlined(out, concat!("MoonLua Engine v", crate::version!()), 12.0, VIRTUAL_H - 14.0, 22.0, WHITE, 0.0);
        text_outlined(out, "Setas/WASD: navegar | Enter: escolher | Esc: voltar", VIRTUAL_W - 12.0,
            VIRTUAL_H - 14.0, 22.0, WHITE, 1.0);
    }
}

/// Centro horizontal das opções do MainMenu (a GF ocupa a direita).
const MAIN_MENU_X: f32 = 410.0;
/// Distância do centro do botão ONLINE até o indicador.
const ONLINE_BADGE_X: f32 = 250.0;
/// Os botões encolhem um pouco: com seis, o contorno do escolhido cobriria os vizinhos.
const MAIN_MENU_SCALE: f32 = 0.76;
/// Distância entre as opções (menor que os 160 do V-Slice, para caberem seis) e centro da primeira: a lista fica centrada na tela.
const MAIN_MENU_GAP: f32 = 104.0;
const MAIN_MENU_TOP: f32 = (VIRTUAL_H - MAIN_MENU_GAP * (MenuOption::ALL.len() - 1) as f32) / 2.0;

// ---------------------------------------------------------------- Freeplay

pub struct FreeplayState {
    pub songs_dir: PathBuf,
    pub songs: Vec<SongEntry>,
    pub selected: usize,
    pub difficulty: Difficulty,
    /// Semanas do v0.8 (ordem da lista). Vazio = ordem alfabética.
    pub weeks: Vec<Week>,
    bg: Option<Tex>,
    lerp_selected: f32,
    bg_color: Color,
    /// A música escolhida, à espera dos adesivos.
    gate: Gate<Transition>,
    /// Nomes em maiúsculas (`"PHILLY NICE"`), na mesma ordem de `songs`.
    /// Refeitos só no `refresh`, para não alocar a cada quadro.
    upper_names: Vec<String>,
}

const DIFF_LABELS: [&str; 3] = ["< EASY >", "< NORMAL >", "< HARD >"];
const DIFF_FALLBACK: [&str; 3] = ["sem easy: usa outro .json", "sem normal: usa outro .json", "sem hard: usa outro .json"];

/// Cor de fundo estável por música (o FNF usa uma cor por semana/ícone).
pub fn song_color(name: &str) -> Color {
    let hash = name.bytes().fold(2166136261u32, |h, b| (h ^ b as u32).wrapping_mul(16777619));
    let hue = (hash % 360) as f32 / 360.0;
    macroquad::color::hsl_to_rgb(hue, 0.55, 0.55)
}

impl FreeplayState {
    pub fn new(songs_dir: PathBuf) -> Self {
        let mut s = Self {
            songs_dir,
            songs: Vec::new(),
            selected: 0,
            difficulty: Difficulty::Normal,
            weeks: Vec::new(),
            bg: None,
            lerp_selected: 0.0,
            bg_color: Color::from_rgba(146, 113, 253, 255),
            gate: Gate::default(),
            upper_names: Vec::new(),
        };
        s.refresh();
        s
    }

    /// Carrega no painter macroquad da thread. Precisa da janela.
    pub fn load(songs_dir: PathBuf) -> Self {
        let dir = songs_dir.clone();
        crate::gfx::mq::with_global(|p| Self::load_with(p, songs_dir)).unwrap_or_else(|| Self::new(dir))
    }

    /// Carrega no `store` do contrato.
    pub fn load_with(store: &mut dyn TextureStore, songs_dir: PathBuf) -> Self {
        let mut s = Self::new(songs_dir);
        s.bg = load_image(store, "menuDesat");
        s.weeks = crate::song::active_weeks();
        if !s.weeks.is_empty() {
            s.refresh();
        }
        s
    }

    /// Relê `assets/songs/` (e o `songs/` dos mods ativos) mantendo a música selecionada (pelo nome).
    pub fn refresh(&mut self) {
        let current = self.songs.get(self.selected).map(|s| s.name.clone());
        self.songs = crate::song::discover_songs_with_mods(&self.songs_dir);
        order_by_weeks(&mut self.songs, &self.weeks);
        self.selected = current
            .and_then(|n| self.songs.iter().position(|s| s.name == n))
            .unwrap_or(0)
            .min(self.songs.len().saturating_sub(1));
        self.upper_names = self.songs.iter().map(|s| s.display_name().to_uppercase()).collect();
    }

    pub fn current(&self) -> Option<&SongEntry> {
        self.songs.get(self.selected)
    }

    /// Nome da música selecionada como aparece na lista e no painel (`"BLAMMED"`).
    pub fn selected_label(&self) -> Option<&str> {
        self.upper_names.get(self.selected).map(String::as_str)
    }

    pub fn on_enter(&mut self, ctx: &mut MenuContext) {
        self.refresh();
        ctx.audio.start_music();
    }

    pub fn update(&mut self, input: &MenuInput, dt: f32, ctx: &mut MenuContext) -> Transition {
        if let Some(go) = self.gate.poll() {
            return go.unwrap_or(Transition::Stay);
        }
        if crate::mod_hub::trip::turn_back() {
            return Transition::Mods;
        }
        self.lerp_selected += (self.selected as f32 - self.lerp_selected) * (dt * 9.6).min(1.0);
        if let Some(song) = self.current() {
            let target = song_color(&song.name);
            let k = (dt * 3.0).min(1.0);
            self.bg_color = Color::new(
                self.bg_color.r + (target.r - self.bg_color.r) * k,
                self.bg_color.g + (target.g - self.bg_color.g) * k,
                self.bg_color.b + (target.b - self.bg_color.b) * k,
                1.0,
            );
        }

        if input.back {
            ctx.audio.play(MenuSfx::Cancel);
            return Transition::MainMenu;
        }
        if input.refresh {
            self.refresh();
            ctx.audio.play(MenuSfx::Scroll);
        }
        let v = input.vertical();
        if v != 0 && !self.songs.is_empty() {
            self.selected = wrap_index(self.selected, v, self.songs.len());
            ctx.audio.play(MenuSfx::Scroll);
        }
        let h = input.horizontal();
        if h != 0 {
            self.difficulty = self.difficulty.shift(h);
            ctx.audio.play(MenuSfx::Scroll);
        }
        if input.accept {
            if let Some(song) = self.current() {
                ctx.audio.play(MenuSfx::Confirm);
                crate::stickers::about_dir(&song.dir, &Default::default());
                let go = Transition::StartSong { dir: song.dir.clone(), difficulty: self.difficulty, pick: Default::default() };
                return self.gate.hold(go).unwrap_or(Transition::Stay);
            }
            ctx.audio.play(MenuSfx::Cancel);
        }
        Transition::Stay
    }

    /// Desenha agora no macroquad (build padrão).
    pub fn draw(&self, ctx: &MenuContext) {
        crate::gfx::mq::draw_now(|out, m| self.render(ctx, out, m), |slot, args| {
            ctx.draw_legacy(slot, args);
        });
    }

    /// Monta o frame no contrato.
    pub fn render(&self, ctx: &MenuContext, out: &mut RenderList, m: &dyn TextMetrics) {
        match self.bg {
            Some(bg) => draw_cover(out, bg, 1.0, 0.0, self.bg_color),
            None => menu_backdrop(out, self.bg_color, ctx.time, 0.0),
        }

        // GF no canto inferior direito, na frente do fundo.
        ctx.render_gf(out, vec2(880.0, 300.0), 0.58);

        if self.songs.is_empty() {
            ctx.alphabet.draw(out, m, t("SEM MUSICAS"), VIRTUAL_W * 0.4, VIRTUAL_H / 2.0 - 70.0, 70.0, WHITE, 0.5);
            text_outlined(out, &format!("{} {}/ {}", tr("Crie pastas em", "Create folders in"), self.songs_dir.display(), tr("e aperte F5", "and press F5")),
                VIRTUAL_W * 0.4, VIRTUAL_H / 2.0 + 40.0, 30.0, WHITE, 0.5);
        }

        // Lista no estilo do FreeplayState: targetY * 20 + 90, 120 * 1.3 entre itens.
        for (i, song) in self.songs.iter().enumerate() {
            let rel = i as f32 - self.lerp_selected;
            let y = VIRTUAL_H * 0.48 + rel * 156.0 - 35.0;
            if !(-120.0..VIRTUAL_H + 40.0).contains(&y) {
                continue;
            }
            let x = 90.0 + rel * 20.0;
            let alpha = if i == self.selected { 1.0 } else { 0.6 };
            let name = self.upper_names.get(i).map(String::as_str).unwrap_or(song.name.as_str());
            ctx.alphabet.draw(out, m, name, x, y, 70.0, with_alpha(WHITE, alpha), 0.0);
        }

        // Caixa de info (canto superior direito, como o score do FNF).
        let (bw, bx) = (430.0, VIRTUAL_W - 440.0);
        // A última linha é sempre a música selecionada.
        let has_week = self.current().is_some_and(|s| s.week.is_some());
        let panel_h = if has_week { 208.0 } else { 182.0 };
        out.rect(bx, 0.0, bw, panel_h, c32(Color::new(0.0, 0.0, 0.0, 0.6)));
        let cx = bx + bw / 2.0;
        text_outlined(out, DIFF_LABELS[self.difficulty.index()], cx, 44.0, 40.0, WHITE, 0.5);
        if let Some(song) = self.current() {
            let (chart, chart_color) = if song.has_chart(self.difficulty) {
                ("chart: ok", Color::from_rgba(140, 255, 140, 255))
            } else if song.has_any_chart() {
                (DIFF_FALLBACK[self.difficulty.index()], Color::from_rgba(255, 220, 120, 255))
            } else {
                ("sem chart: chart demo", Color::from_rgba(255, 150, 150, 255))
            };
            text_outlined(out, chart, cx, 82.0, 26.0, chart_color, 0.5);
            let audio = match (song.has_inst, song.has_voices) {
                (true, true) => "Inst.ogg + Voices.ogg",
                (true, false) => "Inst.ogg (sem Voices)",
                _ => "sem audio: relogio de fallback",
            };
            text_outlined(out, audio, cx, 114.0, 24.0, LIGHTGRAY, 0.5);
            if let Some(week) = &song.week {
                text_outlined(out, week, cx, 146.0, 22.0, Color::from_rgba(255, 220, 120, 255), 0.5);
            }
            let name = self.selected_label().unwrap_or(song.name.as_str());
            text_outlined(out, name, cx, panel_h - 18.0, 30.0, WHITE, 0.5);
        }

        out.rect(0.0, VIRTUAL_H - 36.0, VIRTUAL_W, 36.0, c32(Color::new(0.0, 0.0, 0.0, 0.6)));
        text_outlined(
            out,
            "Cima/Baixo: musica | Esq/Dir: dificuldade | Enter: jogar | F5: recarregar | Esc: voltar",
            VIRTUAL_W / 2.0, VIRTUAL_H - 11.0, 22.0, WHITE, 0.5,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(f: impl FnOnce(&mut MenuInput)) -> MenuInput {
        let mut i = MenuInput::default();
        f(&mut i);
        i
    }

    fn ctx() -> MenuContext {
        MenuContext::new(MenuAudio::silent())
    }

    #[test]
    fn wrap_index_wraps_both_ways() {
        assert_eq!(wrap_index(0, -1, 3), 2);
        assert_eq!(wrap_index(2, 1, 3), 0);
        assert_eq!(wrap_index(1, 0, 3), 1);
        assert_eq!(wrap_index(0, 1, 0), 0);
    }

    #[test]
    fn beat_clock_at_102_bpm() {
        let mut b = BeatClock::new(MENU_BPM);
        let crochet = b.crochet_ms();
        assert!((crochet - 588.235).abs() < 0.01);
        assert!(b.update(0.0));
        assert!(!b.update(crochet * 0.5));
        assert!(b.update(crochet * 1.01));
        assert!(b.pulse(crochet * 1.01) > 0.9);
        assert!(b.pulse(crochet * 1.9) < 0.01);
        // Música em loop voltando a 0 conta como beat novo.
        assert!(b.update(10.0));
    }

    #[test]
    fn wall_clock_beats_without_music() {
        let mut c = ctx();
        assert!(c.tick(0.0));
        let mut beats = 0;
        for _ in 0..120 {
            beats += c.tick(1.0 / 60.0) as i32; // 2 s
        }
        assert_eq!(beats, 3); // 2000 ms / 588 ms
    }

    #[test]
    fn intro_text_follows_fnf_beats() {
        let pair = ("a".to_string(), "b".to_string());
        assert_eq!(intro_lines(0, &pair), Some(vec![]));
        assert_eq!(intro_lines(3, &pair).unwrap().len(), 2);
        assert_eq!(intro_lines(11, &pair), Some(vec!["a".into(), "b".into()]));
        assert_eq!(intro_lines(15, &pair).unwrap(), ["friday", "night", "funkin"]);
        assert_eq!(intro_lines(16, &pair), None);
        // Os logotipos entram depois do texto deles e saem com ele.
        assert_eq!([1, 2, 3, 4, 5, 6, 7, 8].map(intro_badge), [None, Some(Badge::Engine), Some(Badge::Engine), None, None, Some(Badge::Newgrounds), Some(Badge::Newgrounds), None]);
        assert_eq!(parse_intro_texts("oi--tchau\n\nsem separador\n x -- y "), vec![
            ("oi".to_string(), "tchau".to_string()),
            ("x".to_string(), "y".to_string()),
        ]);
    }

    #[test]
    fn intro_ends_by_itself_or_with_enter() {
        let mut c = ctx();
        let mut t = TitleState::empty();
        t.on_enter(&mut c);
        assert!(!t.intro_done);
        // Enter durante a intro só pula a intro.
        assert_eq!(t.update(&press(|i| i.accept = true), 0.016, &mut c, false), Transition::Stay);
        assert!(t.intro_done);
        // Esc também só pula.
        let mut esc = TitleState::empty();
        esc.on_enter(&mut c);
        assert_eq!(esc.update(&press(|i| i.back = true), 0.016, &mut c, false), Transition::Stay);
        assert!(esc.intro_done);
        // Sozinha: termina no beat 16.
        let mut t2 = TitleState::empty();
        t2.on_enter(&mut c);
        for _ in 0..(16 * 36) {
            let hit = c.tick(1.0 / 60.0);
            t2.update(&MenuInput::default(), 1.0 / 60.0, &mut c, hit);
        }
        assert!(t2.intro_done);
    }

    #[test]
    fn menu_gf_dances_on_beat() {
        let mut c = ctx();
        c.tick(0.0);
        let first = c.gf.current_anim().to_string();
        c.tick(0.6); // próximo beat (588 ms)
        assert_ne!(c.gf.current_anim(), first);
        assert!(c.gf.current_anim().starts_with("dance"));
    }

    #[test]
    fn title_goes_to_main_menu_after_confirm() {
        let mut c = ctx();
        let mut t = TitleState::empty();
        assert!(!t.has_sprites());
        t.skip_intro();
        assert_eq!(t.update(&MenuInput::default(), 0.016, &mut c, true), Transition::Stay);
        assert_eq!(t.update(&press(|i| i.accept = true), 0.016, &mut c, false), Transition::Stay);
        assert_eq!(t.update(&MenuInput::default(), CONFIRM_DELAY + 0.1, &mut c, false), Transition::MainMenu);
        assert_eq!(t.update(&press(|i| i.back = true), 0.016, &mut c, false), Transition::Quit);
    }

    #[test]
    fn main_menu_navigation_and_freeplay() {
        let mut c = ctx();
        let mut m = MainMenuState::empty();
        assert_eq!(m.current(), MenuOption::StoryMode);
        m.update(&press(|i| i.up = true), 0.016, &mut c);
        assert_eq!(m.current(), MenuOption::Options);
        m.update(&press(|i| i.down = true), 0.016, &mut c);
        m.update(&press(|i| i.down = true), 0.016, &mut c);
        assert_eq!(m.current(), MenuOption::Freeplay);
        assert_eq!(m.update(&press(|i| i.accept = true), 0.016, &mut c), Transition::Stay);
        // Durante a confirmação a entrada é ignorada.
        assert_eq!(m.update(&press(|i| i.down = true), 0.1, &mut c), Transition::Stay);
        assert_eq!(m.current(), MenuOption::Freeplay);
        assert_eq!(m.update(&MenuInput::default(), CONFIRM_DELAY, &mut c), Transition::Freeplay);
        // Story Mode e Options abrem as telas deles.
        m.update(&press(|i| i.up = true), 0.016, &mut c);
        assert_eq!(m.update(&press(|i| i.accept = true), 0.016, &mut c), Transition::Stay);
        assert_eq!(m.update(&MenuInput::default(), CONFIRM_DELAY, &mut c), Transition::StoryMenu);
        m.update(&press(|i| i.up = true), 0.016, &mut c);
        m.update(&press(|i| i.accept = true), 0.016, &mut c);
        assert_eq!(m.update(&MenuInput::default(), CONFIRM_DELAY, &mut c), Transition::Options);
        // Mods fica logo acima de Options.
        m.update(&press(|i| i.up = true), 0.016, &mut c);
        assert_eq!(m.current(), MenuOption::Mods);
        m.update(&press(|i| i.accept = true), 0.016, &mut c);
        assert_eq!(m.update(&MenuInput::default(), CONFIRM_DELAY, &mut c), Transition::Mods);
        assert_eq!(m.update(&press(|i| i.back = true), 0.016, &mut c), Transition::Title);
    }

    #[test]
    fn mods_entry_is_right_above_options_and_fits_the_screen() {
        let at = |o| MenuOption::ALL.iter().position(|x| *x == o);
        assert_eq!(at(MenuOption::Mods).map(|i| i + 1), at(MenuOption::Options));
        // Skins abre a própria tela, hospedada pela Options.
        let (mut s, mut c) = (MainMenuState::empty(), ctx());
        s.selected = at(MenuOption::Skins).expect("botão");
        s.update(&press(|i| i.accept = true), 0.016, &mut c);
        assert_eq!(s.update(&MenuInput::default(), CONFIRM_DELAY, &mut c), Transition::Options);
        assert!(crate::skins_menu::take_ask());
        // Todas as opções ficam visíveis, qualquer que seja a selecionada.
        let mut c = ctx();
        for selected in 0..MenuOption::ALL.len() {
            let mut m = MainMenuState::empty();
            m.selected = selected;
            for _ in 0..240 {
                m.update(&MenuInput::default(), 1.0 / 60.0, &mut c);
            }
            for i in 0..MenuOption::ALL.len() {
                let y = MAIN_MENU_TOP + i as f32 * MAIN_MENU_GAP - m.camera_y;
                assert!((70.0..=VIRTUAL_H - 70.0).contains(&y), "opção {i} em y={y} com {selected} selecionada");
            }
        }
    }

    #[test]
    fn freeplay_lists_songs_and_starts_with_difficulty() {
        let root = std::env::temp_dir().join(format!("moonlua-freeplay-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["bopeebo", "fresh"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        let mut c = ctx();
        let mut f = FreeplayState::new(root.clone());
        assert_eq!(f.songs.len(), 2);
        assert_eq!(f.selected_label(), Some("BOPEEBO"));
        f.update(&press(|i| i.down = true), 0.016, &mut c);
        assert_eq!(f.current().unwrap().name, "fresh");
        assert_eq!(f.selected_label(), Some("FRESH"));
        // Com semanas, a ordem segue a semana.
        f.weeks = vec![Week { id: "week1".into(), name: "W1".into(), songs: vec!["fresh".into(), "bopeebo".into()] }];
        f.refresh();
        assert_eq!(f.songs[0].name, "fresh");
        assert_eq!(f.current().unwrap().name, "fresh");
        assert_eq!(f.songs[0].week.as_deref(), Some("W1"));
        f.weeks.clear();
        f.refresh();
        f.update(&press(|i| i.right = true), 0.016, &mut c);
        assert_eq!(f.difficulty, Difficulty::Hard);
        let t = f.update(&press(|i| i.accept = true), 0.016, &mut c);
        assert_eq!(t, Transition::StartSong { dir: root.join("fresh"), difficulty: Difficulty::Hard, pick: Default::default() });
        // Recarregar mantém a seleção pelo nome.
        std::fs::create_dir_all(root.join("aaa")).unwrap();
        std::fs::create_dir_all(root.join("philly-nice")).unwrap();
        f.refresh();
        assert_eq!(f.current().unwrap().name, "fresh");
        assert_eq!(f.selected_label(), Some("FRESH"));
        // O rótulo do painel acompanha a seleção depois do refresh.
        f.update(&press(|i| i.down = true), 0.016, &mut c);
        assert_eq!(f.current().unwrap().name, "philly-nice");
        assert_eq!(f.selected_label(), Some("PHILLY NICE"));
        assert_eq!(f.update(&press(|i| i.back = true), 0.016, &mut c), Transition::MainMenu);
        let _ = std::fs::remove_dir_all(root);

        let mut empty = FreeplayState::new(PathBuf::from("nao/existe"));
        assert_eq!(empty.update(&press(|i| i.accept = true), 0.016, &mut c), Transition::Stay);
    }

    /// Um mod pode ter a própria tela de título; sem ela, a comum continua a mesma.
    #[test]
    fn a_mod_title_takes_the_place_of_the_common_one_after_the_intro() {
        use crate::gfx::RenderCmd;
        struct M;
        impl TextMetrics for M {
            fn measure(&self, _: FontId, size: f32, s: &str) -> f32 {
                s.len() as f32 * size * 0.5
            }
        }
        let TitleScreen { props, cues } = crate::stage_setup::tests::mod_title();
        let stage = Stage::of_setup(StageSetup { zoom: 1.0, props, ..Default::default() }, 6);
        let mut c = ctx();
        let mut t = TitleState::empty();
        let sprites = |t: &TitleState, c: &MenuContext| {
            let mut out = RenderList::default();
            out.begin(crate::gfx::LOGICAL_HD);
            t.render(c, &mut out, &M);
            out.cmds().iter().filter(|c| matches!(c, RenderCmd::Quad { tex, .. } if tex.0 == 9)).count()
        };
        t.intro_done = true;
        assert_eq!(sprites(&t, &c), 0);
        t.custom = Some(ModTitle::of(stage, cues));
        t.intro_done = false;
        t.intro_start_beat = Some(c.beat_number());
        assert_eq!(sprites(&t, &c), 0, "a abertura é a mesma");
        t.intro_done = true;
        for i in 0..60 {
            assert_eq!(t.update(&MenuInput::default(), 1.0 / 60.0, &mut c, i % 30 == 0), Transition::Stay);
        }
        assert_eq!(sprites(&t, &c), 1, "o logotipo (a arte de teste só tem folhas animadas)");
        assert_eq!(t.update(&press(|i| i.accept = true), 0.016, &mut c, false), Transition::Stay);
        assert_eq!(t.update(&MenuInput::default(), 10.0, &mut c, false), Transition::MainMenu);
    }
}
