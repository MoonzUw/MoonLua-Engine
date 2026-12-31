//! Telas de menu do host wgpu (Title, MainMenu, Online, Mods, Options, Story) sobre o contrato [`crate::gfx`].
//!
//! É a máquina de estados que o `wgpu_host` roda quando o Select sai (Esc): sem winit e sem GPU aqui, então os
//! testes cobrem o fluxo nos dois builds. O host chama, **uma vez por frame**:
//!
//! 1. [`MenuFlow::step`] com o [`MenuInput`] do único `poll` do frame (o mesmo `InputFrame` nunca vai para duas
//!    telas: a tela nova só lê input no frame seguinte, então um Enter/Esc não "atravessa" a transição);
//! 2. [`MenuFlow::render`] numa [`RenderList`], que o `WgpuPainter` (`Painter2D`) desenha.
//!
//! O que sai do menu vira um [`FlowAction`]: voltar ao Select (Freeplay), jogar uma semana do Story (processo
//! filho em macroquad, como as músicas do Select) ou sair. **Fallbacks explícitos para o macroquad**:
//! o gameplay continua no processo filho (ainda sem paridade no contrato); o Results volta para o host
//! (`wgpu_host`, `ResultsState::new_contract`); o Freeplay antigo (`MOONLUA_LEGACY_FREEPLAY`) não existe no host
//! (Freeplay = Select).

use crate::gfx::{RenderList, TextMetrics, TextureStore};
use crate::menu::{transition_2d, LoadCaps, MainMenuState, MenuContext, MenuInput, TitleState, Transition};
use crate::mods::ModManager;
use crate::mods_menu::ModsState;
use crate::online_menu::OnlineState;
use crate::options::OptionsState;
use crate::settings::{SaveData, Settings};
use crate::song::Difficulty;
use crate::story::StoryMenuState;
use std::path::PathBuf;

/// Duração da transição em degradê entre telas (a mesma do `main.rs`).
pub const FADE_TIME: f32 = 0.45;

/// Tela ativa no host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostScreen {
    Title,
    MainMenu,
    Online,
    Mods,
    Options,
    Story,
}

/// O que o menu pede ao host.
#[derive(Debug, Clone, PartialEq)]
pub enum FlowAction {
    Stay,
    /// Freeplay escolhido: voltar ao Select (wgpu).
    OpenSelect,
    /// Semana do Story: roda no processo filho (macroquad), começando pela 1ª música.
    StartWeek { week_id: String, songs: Vec<PathBuf>, difficulty: Difficulty },
    /// Música aberta pelos menus de um mod ([`crate::mod_hub`]).
    StartSong { dir: PathBuf, difficulty: Difficulty, pick: crate::play::SongPick },
    /// Partida Rival do Online.
    StartRival { dir: PathBuf, difficulty: Difficulty },
    /// Saiu do menu de mods com outro conjunto ativo: recarregar as telas ([`MenuFlow::reload_with`]).
    ReloadMods,
    Quit,
}

pub struct MenuFlow {
    pub screen: HostScreen,
    pub title: TitleState,
    pub main_menu: MainMenuState,
    pub online: OnlineState,
    pub mods: ModsState,
    pub options: OptionsState,
    pub story: StoryMenuState,
    pub settings: Settings,
    pub save: SaveData,
    /// Segundos restantes da transição (0 = sem transição).
    pub fade: f32,
    /// Grava `Settings` ao sair do Options (desligado nos testes).
    pub persist: bool,
}

impl MenuFlow {
    /// Sem texturas (testes): tudo cai nos fallbacks de texto/geometria.
    pub fn new(settings: Settings, save: SaveData, songs_dir: PathBuf) -> Self {
        Self {
            screen: HostScreen::MainMenu,
            title: TitleState::empty(),
            main_menu: MainMenuState::empty(),
            online: OnlineState::new(),
            mods: ModsState::detached(ModManager::base_only(".")),
            options: OptionsState::new(),
            story: StoryMenuState::new(Vec::new(), songs_dir),
            settings,
            save,
            fade: 0.0,
            persist: false,
        }
    }

    /// Carrega as telas no `store` do contrato (o `WgpuPainter`), só com o que tem paridade
    /// ([`LoadCaps::CONTRACT`]: o "Press Enter" em Animate do Title usa o `AnimateSprite2D` do contrato).
    pub fn load_with(store: &mut dyn TextureStore, songs_dir: PathBuf) -> Self {
        Self {
            screen: HostScreen::MainMenu,
            title: TitleState::load_with(store, LoadCaps::CONTRACT),
            main_menu: MainMenuState::load_with(store),
            online: OnlineState::load_with(store),
            mods: ModsState::load_with(store),
            options: OptionsState::load_with(store),
            story: StoryMenuState::load_with(store, songs_dir),
            settings: Settings::load(),
            save: SaveData::load(),
            fade: 0.0,
            persist: true,
        }
    }

    /// Recarrega as telas com os mods em uso agora, mantendo onde o jogador estava. As texturas antigas são de quem
    /// chama (o host as anota num [`crate::gfx::TexTracker`]).
    pub fn reload_with(&mut self, store: &mut dyn TextureStore, songs_dir: PathBuf, ctx: &mut MenuContext) {
        self.mods.sync_thumbs(store, false);
        self.online.sync_avatars(store, false);
        let intro_done = self.title.intro_done;
        let selected = [self.main_menu.selected, self.mods.selected, self.options.selected];
        self.title = TitleState::load_with(store, LoadCaps::CONTRACT);
        self.main_menu = MainMenuState::load_with(store);
        self.online = OnlineState::load_with(store);
        self.mods = ModsState::load_with(store);
        self.options = OptionsState::load_with(store);
        self.story = StoryMenuState::load_with(store, songs_dir);
        self.title.intro_done = intro_done;
        [self.main_menu.selected, self.mods.selected, self.options.selected] = selected;
        self.enter(self.screen, ctx);
    }

    /// Entra numa tela (chama o `on_enter` dela e começa a transição).
    pub fn enter(&mut self, screen: HostScreen, ctx: &mut MenuContext) {
        match screen {
            HostScreen::Title => self.title.on_enter(ctx),
            HostScreen::MainMenu => self.main_menu.on_enter(ctx),
            HostScreen::Online => self.online.on_enter(ctx),
            HostScreen::Mods => self.mods.on_enter(ctx),
            HostScreen::Options => self.options.on_enter(ctx),
            HostScreen::Story => self.story.on_enter(ctx),
        }
        self.screen = screen;
        self.fade = FADE_TIME;
    }

    /// Atualiza a tela ativa com o input **deste** frame e aplica a transição pedida.
    /// `beat` = `MenuContext::tick` deste frame.
    pub fn step(&mut self, input: &MenuInput, dt: f32, ctx: &mut MenuContext, beat: bool) -> FlowAction {
        ctx.flashing_lights = self.settings.flashing_lights;
        ctx.online.configure(&self.settings.online);
        ctx.audio.set_master_volume(self.settings.volume_linear());
        self.fade = (self.fade - dt).max(0.0);
        let t = match self.screen {
            HostScreen::Title => self.title.update(input, dt, ctx, beat),
            HostScreen::MainMenu => self.main_menu.update(input, dt, ctx),
            HostScreen::Online => {
                let t = self.online.update(input, dt, ctx, &mut self.settings, &self.save);
                if self.online.take_changed() && self.persist {
                    self.settings.save();
                }
                t
            }
            HostScreen::Mods => {
                let t = self.mods.update(input, dt, ctx);
                if !matches!(t, Transition::Stay | Transition::Options) {
                    // Aqui o host leva a música de volta para eles (`resume_hub`).
                    crate::mod_hub::trip::forget();
                }
                if t == Transition::MainMenu && self.mods.changed() {
                    self.enter(HostScreen::MainMenu, ctx);
                    return FlowAction::ReloadMods;
                }
                t
            }
            HostScreen::Options => {
                let t = self.options.update(input, dt, ctx, &mut self.settings);
                if !matches!(t, Transition::Stay) && self.options.changed && self.persist {
                    self.settings.save();
                }
                t
            }
            HostScreen::Story => self.story.update(input, dt, ctx, beat, &self.save),
        };
        match t {
            Transition::Stay => FlowAction::Stay,
            Transition::Quit => FlowAction::Quit,
            Transition::Title => {
                self.enter(HostScreen::Title, ctx);
                FlowAction::Stay
            }
            Transition::MainMenu => {
                self.enter(HostScreen::MainMenu, ctx);
                FlowAction::Stay
            }
            Transition::Online => {
                self.enter(HostScreen::Online, ctx);
                FlowAction::Stay
            }
            Transition::Mods => {
                self.enter(HostScreen::Mods, ctx);
                FlowAction::Stay
            }
            Transition::Options => {
                self.enter(HostScreen::Options, ctx);
                FlowAction::Stay
            }
            Transition::StoryMenu => {
                self.enter(HostScreen::Story, ctx);
                FlowAction::Stay
            }
            // Freeplay é o Select.
            Transition::Freeplay => FlowAction::OpenSelect,
            Transition::StartSong { dir, difficulty, pick } => FlowAction::StartSong { dir, difficulty, pick },
            Transition::StartRival { dir, difficulty } => FlowAction::StartRival { dir, difficulty },
            Transition::StartWeek { week_id, songs, difficulty } => FlowAction::StartWeek { week_id, songs, difficulty },
        }
    }

    /// Antes do [`render`](Self::render) de cada frame: miniaturas do menu de mods, avatares do Online e ícones das medalhas (carrega na
    /// tela, devolve fora dela).
    pub fn sync_thumbs(&mut self, store: &mut dyn TextureStore) {
        self.mods.sync_thumbs(store, self.screen == HostScreen::Mods);
        self.online.sync_avatars(store, self.screen == HostScreen::Online);
        self.options.sync_medals(store);
        self.title.sync_video(store);
    }

    /// Volta do jogo (semana do Story): relê recordes/config e reabre o Story.
    pub fn back_from_game(&mut self, ctx: &mut MenuContext) {
        if self.persist {
            self.save = SaveData::load();
            self.settings = Settings::load();
        }
        self.enter(HostScreen::Story, ctx);
    }

    /// Monta o frame da tela ativa (+ transição) no contrato.
    pub fn render(&self, ctx: &MenuContext, out: &mut RenderList, m: &dyn TextMetrics) {
        match self.screen {
            HostScreen::Title => self.title.render(ctx, out, m),
            HostScreen::MainMenu => self.main_menu.render(ctx, out, m),
            HostScreen::Online => self.online.render(ctx, out, m),
            HostScreen::Mods => self.mods.render(ctx, out, m),
            HostScreen::Options => self.options.render(ctx, out, m),
            HostScreen::Story => self.story.render(ctx, out, m),
        }
        // Os adesivos já cobrem a troca.
        if self.fade > 0.0 && !crate::stickers::covering() {
            transition_2d(out, 1.0 - self.fade / FADE_TIME);
        }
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

    fn flow() -> (MenuFlow, MenuContext) {
        let dir = std::env::temp_dir().join("moonlua-host-flow-none");
        (MenuFlow::new(Settings::default(), SaveData::default(), dir), MenuContext::new(MenuAudio::silent()))
    }

    /// Roda `secs` sem input (deixa confirmações e transições terminarem).
    fn idle(f: &mut MenuFlow, ctx: &mut MenuContext, secs: f32) -> FlowAction {
        let mut last = FlowAction::Stay;
        let mut t = 0.0;
        while t < secs {
            last = f.step(&MenuInput::default(), 0.05, ctx, false);
            if last != FlowAction::Stay {
                return last;
            }
            t += 0.05;
        }
        last
    }

    #[test]
    fn main_menu_freeplay_goes_back_to_select() {
        let (mut f, mut ctx) = flow();
        f.enter(HostScreen::MainMenu, &mut ctx);
        // Freeplay é a 2ª opção (story, freeplay, online, mods, options).
        assert_eq!(f.step(&press(|i| i.down = true), 0.016, &mut ctx, false), FlowAction::Stay);
        assert_eq!(f.step(&press(|i| i.accept = true), 0.016, &mut ctx, false), FlowAction::Stay);
        assert_eq!(idle(&mut f, &mut ctx, 3.0), FlowAction::OpenSelect);
    }

    #[test]
    fn options_and_back_without_crossing_input() {
        let (mut f, mut ctx) = flow();
        f.enter(HostScreen::MainMenu, &mut ctx);
        f.step(&press(|i| i.up = true), 0.016, &mut ctx, false); // volta para options
        f.step(&press(|i| i.accept = true), 0.016, &mut ctx, false);
        assert_eq!(idle(&mut f, &mut ctx, 3.0), FlowAction::Stay);
        assert_eq!(f.screen, HostScreen::Options);
        // O Esc que sai do Options não volta também do MainMenu para o Title no mesmo frame.
        f.step(&press(|i| i.back = true), 0.016, &mut ctx, false);
        assert_eq!(f.screen, HostScreen::MainMenu);
        f.step(&MenuInput::default(), 0.016, &mut ctx, false);
        assert_eq!(f.screen, HostScreen::MainMenu);
        // Options muda a config em memória (sem gravar nos testes).
        let before = f.settings.downscroll;
        f.enter(HostScreen::Options, &mut ctx);
        f.step(&press(|i| i.down = true), 0.016, &mut ctx, false); // Jogo
        f.step(&press(|i| i.accept = true), 0.016, &mut ctx, false);
        f.step(&press(|i| i.accept = true), 0.016, &mut ctx, false); // Downscroll
        assert_ne!(f.settings.downscroll, before);
    }

    #[test]
    fn mods_menu_opens_above_options_and_asks_for_reload_only_when_changed() {
        let root = std::env::temp_dir().join(format!("moonlua-host-flow-mods-{}", std::process::id()));
        std::fs::create_dir_all(root.join("mods/A/images")).expect("pasta");
        let (mut f, mut ctx) = flow();
        f.mods = ModsState::detached(ModManager::discover(&root));
        f.enter(HostScreen::MainMenu, &mut ctx);
        // Options é a última; Mods, a de cima.
        f.step(&press(|i| i.up = true), 0.016, &mut ctx, false);
        f.step(&press(|i| i.up = true), 0.016, &mut ctx, false);
        f.step(&press(|i| i.accept = true), 0.016, &mut ctx, false);
        assert_eq!(idle(&mut f, &mut ctx, 3.0), FlowAction::Stay);
        assert_eq!(f.screen, HostScreen::Mods);
        // Sair sem mexer não recarrega nada.
        assert_eq!(f.step(&press(|i| i.back = true), 0.016, &mut ctx, false), FlowAction::Stay);
        assert_eq!(f.screen, HostScreen::MainMenu);
        f.enter(HostScreen::Mods, &mut ctx);
        assert_eq!(f.step(&press(|i| i.accept = true), 0.016, &mut ctx, false), FlowAction::Stay);
        assert_eq!(f.step(&press(|i| i.back = true), 0.016, &mut ctx, false), FlowAction::ReloadMods);
        assert_eq!(f.screen, HostScreen::MainMenu);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn title_and_story_back() {
        let (mut f, mut ctx) = flow();
        f.enter(HostScreen::MainMenu, &mut ctx);
        f.step(&press(|i| i.back = true), 0.016, &mut ctx, false);
        assert_eq!(f.screen, HostScreen::Title);
        f.enter(HostScreen::Story, &mut ctx);
        f.step(&press(|i| i.back = true), 0.016, &mut ctx, false);
        assert_eq!(f.screen, HostScreen::MainMenu);
    }

    #[test]
    fn every_screen_renders_only_contract_commands_and_fades() {
        let (mut f, mut ctx) = flow();
        let mut out = RenderList::default();
        for s in [HostScreen::Title, HostScreen::MainMenu, HostScreen::Online, HostScreen::Mods, HostScreen::Options, HostScreen::Story] {
            f.enter(s, &mut ctx);
            out.begin(LOGICAL_HD);
            f.render(&ctx, &mut out, &Mono);
            assert!(out.len() > 10, "{s:?} quase vazio");
            assert_eq!(out.skipped(), 0, "{s:?}");
            // Transição recém-começada: termina com as faixas pretas por cima.
            assert!(matches!(out.cmds().last(), Some(RenderCmd::Quad { .. })), "{s:?}");
        }
        // Sem `MenuGf2D` (sem assets), a GF do MainMenu é o marcador de fallback, nunca um desenho inventado.
        f.enter(HostScreen::MainMenu, &mut ctx);
        f.fade = 0.0;
        out.begin(LOGICAL_HD);
        f.render(&ctx, &mut out, &Mono);
        assert_eq!(out.legacy_count(), 1);
        assert!(out.cmds().iter().any(|c| matches!(c, RenderCmd::Legacy { slot: crate::menu::legacy::MENU_GF, .. })));
        // Zero alocação depois do aquecimento (mesma tela, mesmo estado).
        let caps = out.capacities();
        for _ in 0..3 {
            out.begin(LOGICAL_HD);
            f.render(&ctx, &mut out, &Mono);
        }
        assert_eq!(out.capacities(), caps);
    }
}
