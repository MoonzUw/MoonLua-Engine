//! Tela Options, em categorias (no estilo da Codename Engine).
//!
//! A primeira tela lista as [`Category`]; Enter abre uma. Dentro dela, Cima/Baixo escolhe, Esquerda/Direita (ou Enter) muda o
//! valor e Esc volta às categorias; mais um Esc volta ao MainMenu. O mouse escolhe com um clique e abre com outro. As mudanças
//! valem na hora; o laço principal salva o [`Settings`] ao sair.
//!
//! O canto superior esquerdo ([`crate::debug_overlay::AREA`]) é do contador de FPS: o cabeçalho e a lista começam abaixo dele, e a
//! lista é recortada na faixa dela.

use crate::audio::MenuSfx;
use crate::debug_overlay::{self, DebugOverlay};
use crate::gfx::{Blend, RenderList, SpriteParams, Tex, TextMetrics, TextureStore};
use crate::medals_menu::{MedalArt, MedalsScreen};
use crate::menu::{c32, menu_backdrop, text_outlined, wrap_index, MenuContext, MenuInput, Transition};
use crate::modifiers::ModifierSet;
use crate::mods_menu::fit;
use crate::newgrounds::{self, Account, AccountView};
use crate::render::{VIRTUAL_H, VIRTUAL_W};
use crate::skins_menu::{self, SkinsMenu, SkinsSeen};
use crate::branding::TitleLook;
use crate::stickers;
use crate::settings::{tr, Language, Settings, OFFSET_RANGE, SPEED_RANGE};
use macroquad::prelude::*;
use std::fmt::Write as _;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptionItem {
    Downscroll,
    Middlescroll,
    GhostTapping,
    Offset,
    ScrollSpeed,
    FlashingLights,
    NoteEffects,
    /// Transição por adesivos ([`crate::stickers`]).
    Stickers,
    /// Tela de título ([`crate::branding::TitleLook`]).
    TitleScreen,
    CameraZoom,
    Volume,
    ShowFps,
    ShowMemory,
    ShowBuild,
    Fullscreen,
    Language,
    /// Idioma das falas dos mods ([`crate::dialogue_lang`]).
    DialogueLanguage,
    /// Teclas da esquiva e do ataque que alguns mods têm.
    DodgeKey,
    AttackKey,
    /// Regras da partida ([`crate::modifiers`]).
    Mechanics,
    SpecialNotes,
    HealthGain,
    HealthLoss,
    NoFail,
    SuddenDeath,
    /// Entrar e sair da conta do Newgrounds.
    Login,
    /// Abre a lista de medalhas do Newgrounds.
    Medals,
    Reset,
}

/// Uma entrada da primeira tela.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    Controls,
    Game,
    Look,
    Language,
    Other,
    Debug,
}

impl Category {
    pub const ALL: [Self; 6] = [Self::Controls, Self::Game, Self::Look, Self::Language, Self::Other, Self::Debug];

    pub fn items(self) -> &'static [OptionItem] {
        use OptionItem as O;
        match self {
            Self::Controls => &[O::DodgeKey, O::AttackKey, O::GhostTapping],
            Self::Game => {
                &[O::Downscroll, O::Middlescroll, O::ScrollSpeed, O::Offset, O::Mechanics, O::SpecialNotes, O::HealthGain, O::HealthLoss, O::NoFail, O::SuddenDeath]
            }
            Self::Look => &[O::FlashingLights, O::CameraZoom, O::NoteEffects, O::Stickers, O::TitleScreen, O::Fullscreen],
            Self::Language => &[O::Language, O::DialogueLanguage],
            Self::Other => &[O::Volume, O::Login, O::Medals, O::Reset],
            Self::Debug => &[O::ShowFps, O::ShowMemory, O::ShowBuild],
        }
    }

    pub fn label(self, lang: Language) -> &'static str {
        lang.pick(match self {
            Self::Controls => ["CONTROLOS", "CONTROLS"],
            Self::Game => ["JOGO", "GAMEPLAY"],
            Self::Look => ["APARÊNCIA", "APPEARANCE"],
            Self::Language => ["IDIOMA", "LANGUAGE"],
            Self::Other => ["OUTRAS", "MISCELLANEOUS"],
            Self::Debug => ["OPÇÕES DE DEPURAÇÃO", "DEBUG OPTIONS"],
        })
    }

    pub fn description(self, lang: Language) -> &'static str {
        lang.pick(match self {
            Self::Controls => ["Teclas de esquiva e ataque, e o que acontece ao apertar sem nota.", "Dodge and attack keys, and what happens on a stray press."],
            Self::Game => ["Setas, velocidade, atraso do áudio e regras da partida.", "Strumline, scroll speed, audio offset and match rules."],
            Self::Look => ["Luzes piscantes, efeitos de nota, adesivos, zoom da câmera e tela cheia.", "Flashing lights, note effects, stickers, camera zoom and fullscreen."],
            Self::Language => ["O idioma das telas e o dos diálogos dos mods.", "The language of the screens and of the mod dialogue."],
            Self::Other => ["Volume, conta do Newgrounds, medalhas e restaurar o padrão.", "Volume, Newgrounds account, medals and reset."],
            Self::Debug => ["FPS, memória e versão, no canto da tela.", "FPS, memory and build, in the corner of the screen."],
        })
    }
}

impl OptionItem {
    pub fn label(self, lang: Language) -> &'static str {
        lang.pick(match self {
            Self::Downscroll => ["DOWNSCROLL"; 2],
            Self::Middlescroll => ["MIDDLESCROLL"; 2],
            Self::GhostTapping => ["GHOST TAPPING"; 2],
            Self::Offset => ["ATRASO DAS NOTAS", "NOTE OFFSET"],
            Self::ScrollSpeed => ["VELOCIDADE", "SCROLL SPEED"],
            Self::FlashingLights => ["LUZES PISCANTES", "FLASHING LIGHTS"],
            Self::CameraZoom => ["ZOOM DA CÂMERA", "CAMERA ZOOM"],
            Self::Stickers => ["ADESIVOS", "STICKERS"],
            Self::TitleScreen => ["TELA DE TÍTULO", "TITLE SCREEN"],
            Self::NoteEffects => ["EFEITOS DE NOTA", "NOTE EFFECTS"],
            Self::Volume => ["VOLUME"; 2],
            Self::ShowFps => ["CONTADOR DE FPS", "FPS COUNTER"],
            Self::ShowMemory => ["MEMÓRIA", "MEMORY"],
            Self::ShowBuild => ["VERSÃO", "BUILD"],
            Self::Fullscreen => ["TELA CHEIA", "FULLSCREEN"],
            Self::Language => ["IDIOMA", "LANGUAGE"],
            Self::DialogueLanguage => ["DIÁLOGOS", "DIALOGUE"],
            Self::DodgeKey => ["TECLA ESQUIVA", "DODGE KEY"],
            Self::AttackKey => ["TECLA ATAQUE", "ATTACK KEY"],
            Self::Mechanics => ["MECÂNICAS", "MECHANICS"],
            Self::SpecialNotes => ["NOTAS ESPECIAIS", "SPECIAL NOTES"],
            Self::HealthGain => ["GANHO DE VIDA", "HEALTH GAIN"],
            Self::HealthLoss => ["PERDA DE VIDA", "HEALTH LOSS"],
            Self::NoFail => ["SEM DERROTA", "NO FAIL"],
            Self::SuddenDeath => ["MORTE SÚBITA", "SUDDEN DEATH"],
            Self::Login => ["LOGIN IN NG"; 2],
            Self::Medals => ["MEDALHAS", "MEDALS"],
            Self::Reset => ["RESTAURAR PADRÃO", "RESET TO DEFAULT"],
        })
    }

    pub fn description(self, lang: Language) -> &'static str {
        lang.pick(match self {
            Self::Downscroll => ["Receptoras embaixo, notas descendo.", "Receptors at the bottom, notes falling."],
            Self::Middlescroll => ["Suas setas no centro; as do oponente ficam escondidas.", "Your arrows in the middle; the opponent's are hidden."],
            Self::GhostTapping => ["Apertar sem nota não conta como erro.", "Pressing with no note around is not a miss."],
            Self::Offset => ["Compensa a latência do áudio. Positivo = notas chegam depois. Esq/Dir: 5 ms.", "Makes up for audio latency. Positive = notes come later. Left/Right: 5 ms."],
            Self::ScrollSpeed => ["Velocidade fixa das notas. CHART usa a da música.", "Fixed note speed. CHART uses the song's own."],
            Self::FlashingLights => ["Clarões, piscadas e efeitos de cor. Desligue se for sensível à luz.", "Flashes and color effects. Turn off if you are photosensitive."],
            Self::CameraZoom => ["Zoom da câmera e da HUD a cada compasso.", "Camera and HUD bump on every bar."],
            Self::Stickers => ["A transição entre os menus e as músicas. AUTO: o pacote da música ou do personagem.", "The transition between menus and songs. AUTO: the pack of the song or character."],
            Self::TitleScreen => ["MOONLUA ENGINE: a GF com o logotipo da engine. CLÁSSICA: com o do Friday Night Funkin', ou o título do mod.", "MOONLUA ENGINE: GF with the engine logo. CLASSIC: with the Friday Night Funkin' one, or the mod's title."],
            Self::NoteEffects => ["Halo atrás das setas, brilho nos sustains e faíscas nos acertos.", "Glow behind the arrows, shine on holds and sparks on hits."],
            Self::Volume => ["Volume geral da música e dos efeitos.", "Overall volume of music and sounds."],
            Self::ShowFps => ["Quadros por segundo, no canto superior esquerdo.", "Frames per second, in the top left corner."],
            Self::ShowMemory => ["Memória que o jogo está usando. Só no Linux.", "Memory the game is using. Linux only."],
            Self::ShowBuild => ["Versão da engine.", "Engine version."],
            Self::Fullscreen => ["F11 alterna em qualquer tela do jogo.", "F11 toggles it on any screen."],
            Self::Language => ["Português ou inglês, em todas as telas do jogo.", "Portuguese or English, on every screen of the game."],
            Self::DialogueLanguage => {
                ["ENGLISH: a fala original do mod. PORTUGUÊS (BR): a tradução do mod ou de translations/pt-BR.", "ENGLISH: the mod's own lines. PORTUGUÊS (BR): the translation in the mod or in translations/pt-BR."]
            }
            Self::DodgeKey => ["Tecla para esquivar nas músicas de mods que têm esquiva.", "Key to dodge in mod songs that have dodging."],
            Self::AttackKey => ["Tecla para atacar nas músicas de mods que têm ataque.", "Key to attack in mod songs that have attacks."],
            Self::Mechanics => ["Esquivas, ataques e inimigos dos mods. Desligadas não vale recorde.", "Dodges, attacks and enemies from mods. Off does not save scores."],
            Self::SpecialNotes => ["Notas de armadilha (tinta, osso azul...). OFF não vale recorde.", "Trap notes (ink, blue bone...). OFF does not save scores."],
            Self::HealthGain => ["Quanto cada acerto cura. Acima de 1x não vale recorde.", "How much each hit heals. Above 1x does not save scores."],
            Self::HealthLoss => ["Quanto cada erro ou golpe tira. Abaixo de 1x não vale recorde.", "How much each miss or blow takes. Below 1x does not save scores."],
            Self::NoFail => ["A vida nunca zera. Não vale recorde.", "Health never reaches zero. Does not save scores."],
            Self::SuddenDeath => ["O primeiro erro mata.", "The first miss kills."],
            Self::Login => ["Newgrounds desligado no newgrounds.json | Enter: ligar até fechar o jogo e entrar", "Newgrounds is off in newgrounds.json | Enter: turn on until the game closes and sign in"],
            Self::Medals => ["Enter: medalhas do Newgrounds.", "Enter: Newgrounds medals."],
            Self::Reset => ["Enter: volta todas as opções ao padrão, menos os idiomas.", "Enter: every option back to default, except the languages."],
        })
    }

    fn is_toggle(self) -> bool {
        self.toggle_mut(&mut Settings::default()).is_some()
    }

    fn toggle_mut(self, s: &mut Settings) -> Option<&mut bool> {
        Some(match self {
            Self::Downscroll => &mut s.downscroll,
            Self::Middlescroll => &mut s.middlescroll,
            Self::GhostTapping => &mut s.ghost_tapping,
            Self::FlashingLights => &mut s.flashing_lights,
            Self::CameraZoom => &mut s.camera_zoom,
            Self::ShowFps => &mut s.show_fps,
            Self::ShowMemory => &mut s.show_memory,
            Self::ShowBuild => &mut s.show_build,
            Self::Fullscreen => &mut s.fullscreen,
            Self::SpecialNotes => &mut s.modifiers.special_notes,
            Self::NoFail => &mut s.modifiers.no_fail,
            Self::SuddenDeath => &mut s.modifiers.sudden_death,
            _ => return None,
        })
    }

    /// Muda o valor (`delta` = -1/+1; Enter usa +1). Retorna se mudou.
    pub fn adjust(self, s: &mut Settings, delta: i32) -> bool {
        let before = s.clone();
        if let Some(b) = self.toggle_mut(s) {
            *b = !*b;
            // Uma desliga a outra: vale a que acabou de ser ligada.
            match self {
                Self::NoFail if s.modifiers.no_fail => s.modifiers.sudden_death = false,
                Self::SuddenDeath if s.modifiers.sudden_death => s.modifiers.no_fail = false,
                _ => {}
            }
            return true;
        }
        match self {
            Self::Offset => s.offset_ms = (s.offset_ms + delta * 5).clamp(OFFSET_RANGE.0, OFFSET_RANGE.1),
            Self::ScrollSpeed => {
                // 0 (chart) <-> 1.0 .. 5.0 em passos de 0.1.
                let v = if s.scroll_speed <= 0.0 { SPEED_RANGE.0 - 0.1 } else { s.scroll_speed };
                let next = ((v + delta as f32 * 0.1) * 10.0).round() / 10.0;
                s.scroll_speed = if next < SPEED_RANGE.0 { 0.0 } else { next.min(SPEED_RANGE.1) };
            }
            Self::DodgeKey => s.dodge_key = s.dodge_key.next(delta, s.attack_key),
            Self::AttackKey => s.attack_key = s.attack_key.next(delta, s.dodge_key),
            Self::Mechanics => s.modifiers.mechanics = s.modifiers.mechanics.shift(delta),
            Self::HealthGain => s.modifiers.health_gain = ModifierSet::step(s.modifiers.health_gain, delta),
            Self::HealthLoss => s.modifiers.health_loss = ModifierSet::step(s.modifiers.health_loss, delta),
            Self::Language => s.language = s.language.next(delta),
            Self::DialogueLanguage => s.dialogue_language = s.dialogue_language.next(delta),
            Self::Stickers => s.stickers = stickers::shift(&s.stickers, delta, &stickers::catalog()),
            Self::TitleScreen => s.title_screen = s.title_screen.other(),
            Self::NoteEffects => s.note_effects = s.note_effects.shift(delta),
            Self::Volume => s.volume = (s.volume as i32 + delta * 10).clamp(0, 100) as u8,
            // O servidor e a identidade do Online, e as skins, não são preferências desta tela.
            Self::Reset => *s = Settings { online: std::mem::take(&mut s.online), skins: std::mem::take(&mut s.skins), language: s.language, dialogue_language: s.dialogue_language, ..Settings::default() },
            _ => {}
        }
        *s != before
    }

    /// Texto do valor atual, escrito em `out` (reaproveitado entre quadros).
    pub fn write_value(self, s: &Settings, out: &mut String) {
        out.clear();
        let _ = match self {
            Self::Offset => write!(out, "{} ms", s.offset_ms),
            Self::ScrollSpeed if s.scroll_speed <= 0.0 => write!(out, "CHART"),
            Self::ScrollSpeed => write!(out, "{:.1}x", s.scroll_speed),
            Self::DodgeKey => write!(out, "{}", crate::i18n::t(s.dodge_key.label())),
            Self::AttackKey => write!(out, "{}", crate::i18n::t(s.attack_key.label())),
            Self::Mechanics => write!(out, "{}", s.modifiers.mechanics.label()),
            Self::HealthGain => write!(out, "{}x", s.modifiers.health_gain),
            Self::HealthLoss => write!(out, "{}x", s.modifiers.health_loss),
            Self::Language => write!(out, "{}", s.language.name()),
            Self::DialogueLanguage => write!(out, "{}", s.dialogue_language.name()),
            Self::NoteEffects => write!(out, "{}", s.note_effects.label()),
            Self::TitleScreen => write!(out, "{}", s.language.pick(match s.title_screen {
                TitleLook::MoonLua => ["MOONLUA ENGINE"; 2],
                TitleLook::Classic => ["CLÁSSICA", "CLASSIC"],
            })),
            Self::Stickers => match s.stickers.as_str() {
                "" => write!(out, "AUTO"),
                stickers::OFF => write!(out, "OFF"),
                id => match stickers::label(id, &stickers::catalog()) {
                    Some(name) => write!(out, "{name}"),
                    None => write!(out, "AUTO ({})", s.language.pick(["FALTA O PACOTE", "PACK MISSING"])),
                },
            },
            Self::Volume => write!(out, "{}%", s.volume),
            Self::Reset | Self::Medals | Self::Login => Ok(()),
            item => {
                let on = item.toggle_mut(&mut s.clone()).is_some_and(|b| *b);
                write!(out, "{}", if on { "ON" } else { "OFF" })
            }
        };
    }
}

/// Linha da conta do Newgrounds, refeita só quando o estado muda.
#[derive(Default)]
struct NgLine {
    /// `false` = integração desligada.
    on: bool,
    seen: u64,
    view: AccountView,
    value: String,
    info: String,
    /// Enter apertado uma vez em LOGOUT: o próximo sai.
    confirm: bool,
    /// Em que idioma os textos foram escritos.
    language: Language,
}

impl NgLine {
    fn poll(&mut self) {
        if self.language != Language::current() {
            self.write();
        }
        if let Some(v) = newgrounds::account(&mut self.seen) {
            self.set(v);
        }
    }

    fn set(&mut self, view: AccountView) {
        (self.on, self.confirm, self.view) = (true, false, view);
        self.write();
    }

    fn write(&mut self) {
        self.value = match &self.view.account {
            Account::Off => String::new(),
            Account::Connecting => tr("CONECTANDO", "CONNECTING").into(),
            Account::Waiting => tr("AGUARDANDO", "WAITING").into(),
            Account::Online(name) => format!("@{name}"),
        };
        let keys = match &self.view.account {
            Account::Off => tr("Enter: entrar pelo navegador", "Enter: sign in with the browser"),
            Account::Connecting => "",
            Account::Waiting => tr("Enter: abrir o navegador de novo | Esq/Dir: cancelar", "Enter: open the browser again | Left/Right: cancel"),
            Account::Online(_) if self.confirm => tr("Enter de novo: sair e apagar a sessao e as medalhas deste PC", "Enter again: sign out and erase the session and medals on this PC"),
            Account::Online(_) => tr("Enter: sair ou trocar de conta", "Enter: sign out or switch accounts"),
        };
        let status = crate::i18n::phrase(&self.view.status);
        self.info = if keys.is_empty() { status.into_owned() } else { format!("{status} | {keys}") };
        self.language = Language::current();
    }

    fn label(&self) -> &'static str {
        if matches!(self.view.account, Account::Online(_)) { "LOGOUT" } else { "LOGIN IN NG" }
    }

    fn set_confirm(&mut self, on: bool) {
        if self.confirm != on {
            self.confirm = on;
            self.write();
        }
    }

    /// Enter ou Esq/Dir na linha. Devolve o som.
    fn press(&mut self, accept: bool) -> Option<MenuSfx> {
        let sent = match (&self.view.account, accept) {
            (Account::Off | Account::Waiting, true) => newgrounds::login(),
            (Account::Waiting, false) => newgrounds::logout(),
            (Account::Online(_), true) if !self.confirm => {
                self.set_confirm(true);
                return Some(MenuSfx::Scroll);
            }
            (Account::Online(_), true) => {
                self.set_confirm(false);
                newgrounds::logout()
            }
            _ => return None,
        };
        Some(if sent { MenuSfx::Confirm } else { MenuSfx::Cancel })
    }
}

/// Faixa da lista: abaixo do cabeçalho, acima da ajuda.
const LIST: [f32; 4] = [0.0, 196.0, VIRTUAL_W, VIRTUAL_H - 196.0 - 56.0];
const HEADER_Y: f32 = debug_overlay::AREA[1] + debug_overlay::AREA[3] + 12.0;

pub struct OptionsState {
    /// Categoria escolhida na primeira tela.
    pub selected: usize,
    /// Dentro de uma categoria: a linha escolhida.
    open: Option<usize>,
    bg: Option<Tex>,
    /// Quanto a lista está rolada, em pixels.
    scroll: f32,
    /// Valores da categoria aberta já formatados (refeitos só quando algo muda).
    values: Vec<String>,
    /// Mesmos valores com setas (`"< 35 ms >"`), usados na linha ativa.
    values_arrows: Vec<String>,
    dirty: bool,
    language: Language,
    /// Tela cheia mostrada na lista: o F11 muda a opção por fora desta tela.
    fullscreen: bool,
    /// Algo mudou desde que a tela abriu (o laço principal salva).
    pub changed: bool,
    /// Aberta de dentro da pausa de uma partida ([`crate::pause`]).
    embedded: bool,
    medals: Option<MedalsScreen>,
    medal_art: MedalArt,
    ng: NgLine,
    overlay: DebugOverlay,
    /// O menu Skins, quando é ele que se abriu ([`skins_menu::ask`]).
    skins: Option<SkinsMenu>,
    skins_seen: SkinsSeen,
}

impl Default for OptionsState {
    fn default() -> Self {
        Self::new()
    }
}

impl OptionsState {
    pub fn new() -> Self {
        Self {
            selected: 0,
            open: None,
            bg: None,
            scroll: 0.0,
            values: Vec::new(),
            values_arrows: Vec::new(),
            dirty: true,
            language: Language::default(),
            fullscreen: false,
            changed: false,
            embedded: false,
            medals: None,
            medal_art: MedalArt::default(),
            ng: NgLine::default(),
            overlay: DebugOverlay::default(),
            skins: None,
            skins_seen: SkinsSeen::default(),
        }
    }

    /// Carrega o fundo (`menuDesat`) no painter macroquad da thread. Precisa da janela.
    pub fn load() -> Self {
        crate::gfx::mq::with_global(|p| Self::load_with(p)).unwrap_or_else(Self::new)
    }

    /// Carrega o fundo no `store` do contrato (Options tem paridade total).
    pub fn load_with(store: &mut dyn TextureStore) -> Self {
        let mut s = Self::new();
        s.dress(store);
        s
    }

    /// A tela de dentro da pausa: quem a tem cuida de levar as mudanças a quem precisa delas.
    pub fn for_pause() -> Self {
        Self { embedded: true, ..Self::new() }
    }

    /// Só o fundo, no `store`.
    pub fn dress(&mut self, store: &mut dyn TextureStore) {
        self.bg = crate::assets::find_image("menuDesat")
            .and_then(|p| crate::sparrow::load_tex(store, &p).map_err(|e| eprintln!("[options] {e}")).ok());
    }

    pub fn category(&self) -> Category {
        Category::ALL[self.selected.min(Category::ALL.len() - 1)]
    }

    /// A opção escolhida. `None` = na lista de categorias.
    pub fn current(&self) -> Option<OptionItem> {
        self.category().items().get(self.open?).copied()
    }

    pub fn on_enter(&mut self, ctx: &mut MenuContext) {
        self.changed = false;
        self.dirty = true;
        self.medals = None;
        self.skins = None;
        self.open = None;
        self.scroll = 0.0;
        self.ng.set_confirm(false);
        ctx.audio.start_music();
    }

    /// `(linhas, linha escolhida, altura de cada uma)`.
    fn rows(&self) -> (usize, usize, f32) {
        match self.open {
            None => (Category::ALL.len(), self.selected, 77.0),
            Some(i) => (self.category().items().len(), i, 72.0),
        }
    }

    /// Rolagem que deixa a linha escolhida perto do meio, sem passar das pontas: a última nunca fica cortada.
    fn scroll_goal(&self) -> f32 {
        let (n, i, row) = self.rows();
        let hidden = (n as f32 * row - LIST[3]).max(0.0);
        (i as f32 * row - (LIST[3] - row) / 2.0).clamp(0.0, hidden)
    }

    /// Linha embaixo do ponteiro.
    fn row_at(&self, y: f32) -> Option<usize> {
        let (n, _, row) = self.rows();
        let inside = (LIST[1]..LIST[1] + LIST[3]).contains(&y);
        inside.then(|| ((y - LIST[1] + self.scroll) / row) as usize).filter(|i| *i < n)
    }

    fn choose(&mut self, i: usize) {
        match &mut self.open {
            Some(row) => *row = i,
            None => self.selected = i,
        }
        self.ng.set_confirm(false);
    }

    pub fn update(&mut self, input: &MenuInput, dt: f32, ctx: &mut MenuContext, settings: &mut Settings) -> Transition {
        if !self.embedded && crate::settings::catch_up(settings) {
            self.dirty = true;
        }
        self.overlay.update(dt, settings);
        self.ng.poll();
        if self.skins.as_ref().is_some_and(SkinsMenu::is_closed) {
            return Transition::MainMenu;
        }
        if !self.embedded && skins_menu::take_ask() {
            self.skins = Some(SkinsMenu::open(settings));
        }
        if let Some(s) = &mut self.skins {
            settings.language.apply();
            let stay = s.update(input, dt, ctx, settings, &mut self.changed);
            s.describe(settings, &mut self.skins_seen);
            return if stay { Transition::Stay } else { Transition::MainMenu };
        }
        if let Some(s) = &mut self.medals {
            if !s.update(input, dt, ctx) {
                self.medals = None;
            }
            return Transition::Stay;
        }
        let t = self.navigate(input, ctx, settings);
        stickers::configure(&settings.stickers);
        settings.title_screen.apply();
        settings.dialogue_language.apply();
        self.scroll += (self.scroll_goal() - self.scroll) * (dt * 12.0).min(1.0);
        if self.fullscreen != settings.fullscreen || self.language != settings.language {
            (self.fullscreen, self.language) = (settings.fullscreen, settings.language);
            self.language.apply();
            self.dirty = true;
        }
        if std::mem::take(&mut self.dirty) {
            let items = if self.open.is_some() { self.category().items() } else { &[] };
            self.values.resize_with(items.len(), String::new);
            self.values_arrows.resize_with(items.len(), String::new);
            for ((out, arrows), item) in self.values.iter_mut().zip(&mut self.values_arrows).zip(items) {
                item.write_value(settings, out);
                arrows.clear();
                if !out.is_empty() {
                    let _ = write!(arrows, "< {out} >");
                }
            }
        }
        t
    }

    fn navigate(&mut self, input: &MenuInput, ctx: &mut MenuContext, settings: &mut Settings) -> Transition {
        if input.back {
            ctx.audio.play(MenuSfx::Cancel);
            if self.open.take().is_none() {
                // Abertas pela casa de opções de um mod: a volta é para o mapa dele.
                let visit = !self.embedded && crate::mod_hub::trip::visit_over();
                return if visit { Transition::Mods } else { Transition::MainMenu };
            }
            self.ng.set_confirm(false);
            self.dirty = true;
            self.scroll = self.scroll_goal();
            return Transition::Stay;
        }
        let (n, now, _) = self.rows();
        let mut accept = input.accept;
        if input.pointer.click
            && let Some(i) = self.row_at(f32::from(input.pointer.y))
        {
            // O primeiro clique escolhe; o segundo é um Enter.
            if i == now {
                accept = true;
            } else {
                self.choose(i);
                ctx.audio.play(MenuSfx::Scroll);
                return Transition::Stay;
            }
        }
        let v = input.vertical() + i32::from(input.pointer.wheel);
        if v != 0 {
            self.choose(wrap_index(now, v.signum(), n));
            ctx.audio.play(MenuSfx::Scroll);
        }
        let Some(item) = self.current() else {
            if accept {
                self.open = Some(0);
                if self.category() == Category::Look {
                    stickers::refresh();
                }
                self.scroll = 0.0;
                self.dirty = true;
                ctx.audio.play(MenuSfx::Confirm);
            }
            return Transition::Stay;
        };
        if item == OptionItem::Medals && accept {
            self.medals = Some(MedalsScreen::open());
            ctx.audio.play(MenuSfx::Confirm);
            return Transition::Stay;
        }
        let h = input.horizontal();
        if item == OptionItem::Login {
            if (accept || h != 0)
                && let Some(sfx) = self.ng.press(accept)
            {
                ctx.audio.play(sfx);
            }
            return Transition::Stay;
        }
        let delta = if h != 0 && item != OptionItem::Reset { h } else { i32::from(accept) };
        if delta != 0 && item.adjust(settings, delta) {
            self.changed = true;
            self.dirty = true;
            ctx.audio.play(if item == OptionItem::Reset { MenuSfx::Confirm } else { MenuSfx::Scroll });
        }
        Transition::Stay
    }

    /// Antes do [`render`](Self::render) de cada frame: carrega os ícones das medalhas com a lista aberta (e a skin em
    /// exibição, no menu Skins) e devolve ao `store` quando ela fecha.
    pub fn sync_medals(&mut self, store: &mut dyn TextureStore) {
        self.medal_art.sync(store, self.medals.as_ref().map(MedalsScreen::rows));
        if let Some(s) = &mut self.skins {
            s.sync(store);
        }
    }

    /// Fecha a lista de medalhas e devolve os ícones dela.
    pub fn close_medals(&mut self, store: &mut dyn TextureStore) {
        self.medals = None;
        self.sync_medals(store);
    }

    /// Desenha agora no macroquad (build padrão).
    pub fn draw(&mut self, ctx: &MenuContext) {
        crate::gfx::mq::with_global(|p| self.sync_medals(p));
        crate::gfx::mq::draw_now(|out, m| self.render(ctx, out, m), |slot, args| {
            ctx.draw_legacy(slot, args);
        });
    }

    /// Monta o frame no contrato.
    pub fn render(&self, ctx: &MenuContext, out: &mut RenderList, m: &dyn TextMetrics) {
        if let Some(s) = &self.skins {
            s.render(ctx, self.bg, &self.skins_seen, out, m);
            return self.overlay.render(out);
        }
        let tint = Color::from_rgba(118, 92, 214, 255);
        match self.bg {
            Some(bg) => {
                let s = (VIRTUAL_W / bg.w).max(VIRTUAL_H / bg.h) * 1.1;
                let size = vec2(bg.w, bg.h) * s;
                let p = SpriteParams { dest_size: Some([size.x, size.y]), ..Default::default() };
                out.sprite(bg, (VIRTUAL_W - size.x) / 2.0, (VIRTUAL_H - size.y) / 2.0, c32(tint), &p, Blend::Alpha);
            }
            None => menu_backdrop(out, tint, ctx.time, 0.0),
        }
        if let Some(s) = &self.medals {
            return s.render(ctx, &self.medal_art, out, m);
        }
        // O desenho do fundo fica só como textura: o texto é que tem contraste.
        out.rect(0.0, 0.0, VIRTUAL_W, VIRTUAL_H, 0x120A_2E88);

        let lang = self.language;
        let faded = Color::new(1.0, 1.0, 1.0, 0.6);
        let title = lang.pick(["OPÇÕES >", "OPTIONS >"]);
        ctx.alphabet.draw(out, m, title, 60.0, HEADER_Y, 50.0, WHITE, 0.0);
        if self.open.is_some() {
            let x = 60.0 + ctx.alphabet.width(m, title, 50.0) + 22.0;
            let name = self.category().label(lang);
            let room = VIRTUAL_W - 60.0 - x;
            let h = (50.0 * room / ctx.alphabet.width(m, name, 50.0).max(1.0)).min(50.0);
            ctx.alphabet.draw(out, m, name, x, HEADER_Y + 50.0 - h, h, WHITE, 0.0);
        }
        let info = match self.current() {
            Some(OptionItem::Login) if self.ng.on => &self.ng.info,
            Some(item) => item.description(lang),
            None => self.category().description(lang),
        };
        text_outlined(out, info, 62.0, HEADER_Y + 82.0, fit(m, info, 28.0, VIRTUAL_W - 124.0), Color::new(0.86, 0.84, 1.0, 1.0), 0.0);

        out.clip(Some(LIST));
        let (n, now, row) = self.rows();
        for i in 0..n {
            let y = LIST[1] + i as f32 * row - self.scroll;
            if y + row < LIST[1] || y > LIST[1] + LIST[3] {
                continue;
            }
            let active = i == now;
            if active {
                out.rect(40.0, y + 3.0, VIRTUAL_W - 80.0, row - 6.0, 0xFFFF_FF24);
                out.rect(40.0, y + 3.0, 7.0, row - 6.0, 0xFFFF_FFFF);
            }
            let color = if active { WHITE } else { faded };
            let (h, x) = (if active { 48.0 } else { 44.0 }, if active { 92.0 } else { 72.0 });
            let top = y + (row - h) / 2.0;
            match self.open {
                None => {
                    let c = Category::ALL[i];
                    let w = ctx.alphabet.width(m, c.label(lang), h);
                    ctx.alphabet.draw(out, m, c.label(lang), x, top, h, color, 0.0);
                    if c != Category::Controls {
                        ctx.alphabet.draw(out, m, ">", x + w + h * 0.35, top, h, color, 0.0);
                    }
                }
                Some(_) => self.render_option(ctx, out, m, i, active, [x, top, h], color),
            }
        }
        out.clip(None);
        // Há mais para cima ou para baixo.
        let hidden = (n as f32 * row - LIST[3]).max(0.0);
        for (on, y, dir) in [(self.scroll > 4.0, LIST[1] + 8.0, -1.0), (self.scroll < hidden - 4.0, LIST[1] + LIST[3] - 8.0, 1.0)] {
            if on {
                out.tri([VIRTUAL_W - 32.0, y], [VIRTUAL_W - 12.0, y], [VIRTUAL_W - 22.0, y + 12.0 * dir], 0xFFFF_FFC0);
            }
        }

        out.rect(0.0, VIRTUAL_H - 46.0, VIRTUAL_W, 46.0, 0x0000_0099);
        let help = lang.pick(match self.open {
            None => ["Cima/Baixo: escolher | Enter: abrir | Esc: salvar e voltar", "Up/Down: choose | Enter: open | Esc: save and go back"],
            Some(_) => ["Cima/Baixo: escolher | Esq/Dir/Enter: mudar | Esc: categorias", "Up/Down: choose | Left/Right/Enter: change | Esc: categories"],
        });
        text_outlined(out, help, VIRTUAL_W / 2.0, VIRTUAL_H - 15.0, 22.0, LIGHTGRAY, 0.5);
        self.overlay.render(out);
    }

    /// Nome à esquerda e valor à direita, sem um passar por cima do outro.
    #[allow(clippy::too_many_arguments)]
    fn render_option(&self, ctx: &MenuContext, out: &mut RenderList, m: &dyn TextMetrics, i: usize, active: bool, [x, y, h]: [f32; 3], color: Color) {
        let item = self.category().items()[i];
        let login = item == OptionItem::Login;
        let label = if login { self.ng.label() } else { item.label(self.language) };
        let right = VIRTUAL_W - 72.0;
        let value = if login { Some(&self.ng.value) } else { self.values.get(i) }.filter(|v| !v.is_empty());
        let w = ctx.alphabet.width(m, label, h);
        // O nome encolhe se o valor precisar do espaço.
        let room = right - x - if value.is_some() { 300.0 } else { 0.0 };
        let size = if w > room { h * room / w } else { h };
        ctx.alphabet.draw(out, m, label, x, y + (h - size) / 2.0, size, color, 0.0);
        let Some(value) = value else { return };
        let shown = if active && !login && !item.is_toggle() { self.values_arrows.get(i).unwrap_or(value) } else { value };
        let paint = |r, g, b| Color::new(r, g, b, color.a);
        let color = match value.as_str() {
            "ON" => paint(0.55, 1.0, 0.55),
            "OFF" => paint(1.0, 0.55, 0.55),
            _ if login && matches!(self.ng.view.account, Account::Online(_)) => paint(0.55, 1.0, 0.55),
            _ if login => paint(1.0, 0.9, 0.45),
            _ => color,
        };
        let free = right - x - w.min(room) - 24.0;
        text_outlined(out, shown, right, y + h * 0.8, fit(m, shown, 42.0, free), color, 1.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::MenuAudio;
    use crate::gfx::{FontId, RenderCmd, LOGICAL_HD};

    struct Mono;
    impl TextMetrics for Mono {
        fn measure(&self, _: FontId, size: f32, s: &str) -> f32 {
            s.chars().count() as f32 * size * 0.5
        }
    }

    fn press(f: impl FnOnce(&mut MenuInput)) -> MenuInput {
        let mut i = MenuInput::default();
        f(&mut i);
        i
    }

    struct Screen(OptionsState, MenuContext, Settings);
    impl Screen {
        fn new() -> Self {
            let mut ctx = MenuContext::new(MenuAudio::silent());
            let mut st = OptionsState::new();
            st.on_enter(&mut ctx);
            Self(st, ctx, Settings::default())
        }
        fn send(&mut self, f: impl FnOnce(&mut MenuInput)) -> Transition {
            self.0.update(&press(f), 0.016, &mut self.1, &mut self.2)
        }
        /// Abre `c` e vai até `item`.
        fn go(&mut self, item: OptionItem) {
            self.0.open = None;
            self.0.selected = Category::ALL.iter().position(|c| c.items().contains(&item)).expect("categoria");
            self.send(|i| i.accept = true);
            while self.0.current() != Some(item) {
                self.send(|i| i.down = true);
            }
        }
        fn value(&self) -> &str {
            &self.0.values[self.0.open.expect("aberta")]
        }
        fn texts(&self) -> (RenderList, Vec<(String, f32, f32)>) {
            let mut out = RenderList::default();
            out.begin(LOGICAL_HD);
            self.0.render(&self.1, &mut out, &Mono);
            let t = out.cmds().iter().filter_map(|c| if let RenderCmd::Text { start, len, x, y, .. } = c { Some((out.text_of(*start, *len).to_owned(), *x, *y)) } else { None }).collect();
            (out, t)
        }
    }

    #[test]
    fn adjusts_values_within_ranges() {
        let mut s = Settings::default();
        assert!(OptionItem::Downscroll.adjust(&mut s, 1));
        assert!(s.downscroll);
        assert!(OptionItem::Offset.adjust(&mut s, -1));
        assert_eq!(s.offset_ms, -5);
        s.offset_ms = OFFSET_RANGE.1;
        assert!(!OptionItem::Offset.adjust(&mut s, 1));
        // Velocidade: CHART -> 1.0 -> 1.1, e volta para CHART abaixo de 1.0.
        assert!(OptionItem::ScrollSpeed.adjust(&mut s, 1));
        assert_eq!(s.scroll_speed, 1.0);
        assert!(OptionItem::ScrollSpeed.adjust(&mut s, 1));
        assert!((s.scroll_speed - 1.1).abs() < 1e-6);
        OptionItem::ScrollSpeed.adjust(&mut s, -1);
        OptionItem::ScrollSpeed.adjust(&mut s, -1);
        assert_eq!(s.scroll_speed, 0.0);
        assert!(OptionItem::Volume.adjust(&mut s, -1));
        assert_eq!(s.volume, 90);
        let mut out = String::new();
        OptionItem::Volume.write_value(&s, &mut out);
        assert_eq!(out, "90%");
        OptionItem::ScrollSpeed.write_value(&s, &mut out);
        assert_eq!(out, "CHART");
        OptionItem::Downscroll.write_value(&s, &mut out);
        assert_eq!(out, "ON");
        assert!(OptionItem::DodgeKey.adjust(&mut s, 1) && OptionItem::AttackKey.adjust(&mut s, -1));
        assert_ne!(s.dodge_key, s.attack_key);
        OptionItem::DodgeKey.write_value(&s, &mut out);
        assert_eq!(out, s.dodge_key.label());
        assert!(OptionItem::Reset.adjust(&mut s, 1));
        assert_eq!(s, Settings::default());
    }

    #[test]
    fn every_option_is_in_exactly_one_category() {
        let all: Vec<_> = Category::ALL.iter().flat_map(|c| c.items()).collect();
        for (i, o) in all.iter().enumerate() {
            assert!(!all[..i].contains(o), "{o:?} repetida");
        }
        assert_eq!(all.len(), 28);
        assert!(Category::ALL.iter().all(|c| !c.items().is_empty()));
        for lang in Language::ALL {
            assert!(all.iter().all(|o| !o.label(lang).is_empty() && !o.description(lang).is_empty()));
        }
    }

    #[test]
    fn categories_open_and_close_and_the_choice_is_remembered() {
        let mut s = Screen::new();
        assert_eq!((s.0.category(), s.0.current()), (Category::Controls, None));
        s.send(|i| i.down = true);
        s.send(|i| i.accept = true);
        assert_eq!((s.0.category(), s.0.current()), (Category::Game, Some(OptionItem::Downscroll)));
        // Enter alterna, Esq/Dir também.
        s.send(|i| i.accept = true);
        assert!(s.2.downscroll && s.0.changed && s.value() == "ON");
        s.send(|i| i.up = true);
        assert_eq!(s.0.current(), Some(OptionItem::SuddenDeath), "a lista dá a volta");
        assert_eq!(s.send(|i| i.back = true), Transition::Stay);
        assert_eq!((s.0.category(), s.0.current()), (Category::Game, None));
        // Nas categorias, Esq/Dir não mudam nada.
        let before = s.2.clone();
        s.send(|i| i.right = true);
        assert_eq!(s.2, before);
        assert_eq!(s.send(|i| i.back = true), Transition::MainMenu);
    }

    #[test]
    fn values_reset_and_medals() {
        let mut s = Screen::new();
        s.go(OptionItem::Fullscreen);
        assert_eq!(s.value(), "ON");
        // F11 (fora desta tela) atualiza o valor mostrado.
        s.2.fullscreen = false;
        s.send(|_| {});
        assert_eq!(s.value(), "OFF");
        s.go(OptionItem::Language);
        s.send(|i| i.right = true);
        assert_eq!((s.2.language, s.value()), (Language::Portuguese, "PORTUGUÊS"));
        s.go(OptionItem::Reset);
        s.send(|i| i.right = true); // Esq/Dir não resetam
        assert!(!s.2.fullscreen);
        s.send(|i| i.accept = true);
        assert_eq!(s.2, Settings { language: Language::Portuguese, ..Default::default() });
        // O Esc de dentro das medalhas só volta para a categoria.
        s.go(OptionItem::Medals);
        s.send(|i| i.accept = true);
        assert!(s.0.medals.is_some());
        assert_eq!(s.send(|i| i.back = true), Transition::Stay);
        assert!(s.0.medals.is_none() && s.0.current() == Some(OptionItem::Medals));
    }

    #[test]
    fn the_title_screen_starts_as_moonlua_and_a_choice_is_kept() {
        let mut s = Screen::new();
        assert_eq!(Settings::from_json(r#"{"downscroll": true}"#).title_screen, TitleLook::MoonLua, "quem já tinha opções salvas");
        s.go(OptionItem::TitleScreen);
        assert_eq!(s.value(), "MOONLUA ENGINE");
        s.send(|i| i.right = true);
        assert_eq!((s.value(), s.2.title_screen, TitleLook::current()), ("CLASSIC", TitleLook::Classic, TitleLook::Classic));
        let text = serde_json::to_string(&s.2).unwrap();
        assert!(text.contains(r#""title_screen":"classic""#), "{text}");
        assert_eq!(Settings::from_json(&text), s.2);
        s.send(|i| i.accept = true);
        assert_eq!((s.value(), TitleLook::current()), ("MOONLUA ENGINE", TitleLook::MoonLua));
        // Um valor estragado não leva as outras opções junto.
        let s = Settings::from_json(r#"{"downscroll": true, "title_screen": 7}"#);
        assert!(s.downscroll && s.title_screen == TitleLook::MoonLua);
    }

    #[test]
    fn the_dialogue_language_starts_in_english_and_a_choice_is_kept() {
        use crate::dialogue_lang::DialogueLanguage as D;
        let mut s = Screen::new();
        assert_eq!(Settings::from_json(r#"{"downscroll": true}"#).dialogue_language, D::English, "quem já tinha opções salvas");
        s.go(OptionItem::DialogueLanguage);
        assert_eq!((s.value(), D::current()), ("ENGLISH", D::English));
        s.send(|i| i.right = true);
        assert_eq!((s.value(), s.2.dialogue_language, D::current()), ("PORTUGUÊS (BR)", D::Portuguese, D::Portuguese));
        assert_eq!(s.2.language, Language::English, "as telas não mudam junto");
        let text = serde_json::to_string(&s.2).unwrap();
        assert!(text.contains(r#""dialogue_language":"pt-BR""#), "{text}");
        assert_eq!(Settings::from_json(&text), s.2);
        // Restaurar o padrão deixa os idiomas como estão, e um valor estragado cai no original.
        s.go(OptionItem::Reset);
        s.send(|i| i.accept = true);
        assert_eq!(s.2.dialogue_language, D::Portuguese);
        assert_eq!(Settings::from_json(r#"{"dialogue_language": "klingon"}"#).dialogue_language, D::English);
    }

    #[test]
    fn stickers_go_around_and_a_lost_pack_says_so() {
        let mut s = Screen::new();
        s.go(OptionItem::Stickers);
        assert_eq!(s.value(), "AUTO");
        s.send(|i| i.right = true);
        assert_eq!((s.value(), s.2.stickers.as_str()), ("OFF", stickers::OFF));
        s.2.stickers = "sumiu".into();
        s.go(OptionItem::Stickers);
        assert_eq!(s.value(), "AUTO (PACK MISSING)");
        let back = Settings::from_json(&serde_json::to_string(&s.2).unwrap());
        assert_eq!(back, s.2);
        assert!(Settings::from_json(r#"{"downscroll": true, "stickers": 3, "skins": 3}"#).downscroll);
        assert_eq!(Settings::from_json(r#"{"downscroll": true}"#).stickers, "");
    }

    /// O menu principal pede o menu Skins, e a tela Options o abre no lugar dela; a saída é para o menu principal.
    #[test]
    fn it_hosts_the_skins_menu_when_asked() {
        let mut s = Screen::new();
        skins_menu::ask();
        assert_eq!(s.send(|_| {}), Transition::Stay);
        assert!(s.0.skins.is_some() && s.texts().1.iter().any(|t| t.0 == "Equipped!"));
        // Forçar é a linha de cima da primeira.
        s.send(|i| i.up = true);
        s.send(|i| i.accept = true);
        assert!(s.2.skins.force && s.0.changed);
        assert_eq!(s.send(|i| i.back = true), Transition::MainMenu);
        s.0.on_enter(&mut s.1);
        assert_eq!(s.send(|_| {}), Transition::Stay);
        assert!(s.0.skins.is_none() && s.0.open.is_none());
    }

    #[test]
    fn the_mouse_chooses_and_then_opens() {
        let mut s = Screen::new();
        let click = |y: f32| move |i: &mut MenuInput| (i.pointer.click, i.pointer.y) = (true, y as i16);
        let third = LIST[1] + 2.5 * 77.0;
        s.send(click(third));
        assert_eq!((s.0.category(), s.0.open), (Category::Look, None));
        s.send(click(third));
        assert_eq!(s.0.current(), Some(OptionItem::FlashingLights));
        s.send(click(LIST[1] - 10.0));
        s.send(click(VIRTUAL_H - 5.0));
        assert_eq!(s.0.current(), Some(OptionItem::FlashingLights), "fora da lista não é linha");
        s.send(|i| i.pointer.wheel = 1);
        assert_eq!(s.0.current(), Some(OptionItem::CameraZoom));
    }

    /// Nada do cabeçalho nem da lista entra no canto do contador, e a linha escolhida está sempre inteira na faixa da lista.
    #[test]
    fn nothing_touches_the_debug_corner_and_the_chosen_row_is_whole() {
        let mut s = Screen::new();
        (s.2.show_fps, s.2.show_memory, s.2.show_build) = (true, true, true);
        let [ax, ay, aw, ah] = debug_overlay::AREA;
        for c in 0..Category::ALL.len() {
            s.0.open = None;
            s.0.selected = c;
            s.send(|_| {});
            for row in 0..=Category::ALL[c].items().len() {
                if row > 0 {
                    s.send(if row == 1 { |i: &mut MenuInput| i.accept = true } else { |i: &mut MenuInput| i.down = true });
                }
                (0..200).for_each(|_| drop(s.send(|_| {})));
                let (n, i, h) = s.0.rows();
                let top = i as f32 * h - s.0.scroll;
                assert!(top > -0.5 && top + h < LIST[3] + 0.5 && i < n, "{c} {row}: {top}");
                let (out, texts) = s.texts();
                let corner: Vec<_> = texts.iter().filter(|t| t.1 < ax + aw && t.2 < ay + ah).collect();
                assert!(corner.iter().all(|t| t.0.starts_with("FPS") || t.0.starts_with("MEM") || t.0.starts_with("MoonLua")), "{corner:?}");
                let clips = out.cmds().iter().filter(|c| matches!(c, RenderCmd::Clip(_))).count();
                assert_eq!(clips, 2, "a lista é recortada, e só ela");
                if row > 0 && row == n && n as f32 * h > LIST[3] {
                    break;
                }
            }
        }
    }

    #[test]
    fn account_line_follows_the_state_and_logout_needs_two_presses() {
        let mut l = NgLine::default();
        l.poll();
        assert!(!l.on && l.label() == "LOGIN IN NG");
        let view = |account| AccountView { account, status: "Estado".into(), ..Default::default() };
        l.set(view(Account::Waiting));
        assert_eq!((l.label(), l.value.as_str()), ("LOGIN IN NG", "AGUARDANDO"));
        assert!(l.info.starts_with("Estado | ") && l.info.contains("cancelar"));
        l.set(view(Account::Online("moonz".into())));
        assert_eq!((l.label(), l.value.as_str()), ("LOGOUT", "@moonz"));
        assert_eq!(l.press(false), None);
        assert_eq!(l.press(true), Some(MenuSfx::Scroll));
        assert!(l.confirm && l.info.contains("de novo"));
        // Sem integração ligada o pedido não sai, e a confirmação já foi gasta.
        assert_eq!(l.press(true), Some(MenuSfx::Cancel));
        assert!(!l.confirm);
        l.set(view(Account::Connecting));
        assert_eq!((l.press(true), l.info.as_str()), (None, "Estado"));
    }
}
