//! Tela Options: lista de preferências no estilo do `OptionsState` do FNF.
//!
//! Cima/Baixo escolhe, Esquerda/Direita (ou Enter) muda o valor, Esc volta ao
//! MainMenu. As mudanças valem na hora; o laço principal salva o
//! [`Settings`] ao sair da tela.

use crate::gfx::{Blend, RenderList, SpriteParams, Tex, TextMetrics, TextureStore};
use crate::medals_menu::{MedalArt, MedalsScreen};
use crate::menu::{c32, menu_backdrop, text_outlined, wrap_index, MenuContext, MenuInput, Transition};
use crate::mods_menu::fit;
use crate::newgrounds::{self, Account, AccountView};
use crate::render::{VIRTUAL_H, VIRTUAL_W};
use crate::settings::{Settings, OFFSET_RANGE, SPEED_RANGE};
use crate::audio::MenuSfx;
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
    CameraZoom,
    Volume,
    ShowFps,
    Fullscreen,
    /// Entrar e sair da conta do Newgrounds.
    Login,
    /// Abre a lista de medalhas do Newgrounds.
    Medals,
    Reset,
}

impl OptionItem {
    pub const ALL: [OptionItem; 13] = [
        Self::Downscroll,
        Self::Middlescroll,
        Self::GhostTapping,
        Self::Offset,
        Self::ScrollSpeed,
        Self::FlashingLights,
        Self::CameraZoom,
        Self::Volume,
        Self::ShowFps,
        Self::Fullscreen,
        Self::Login,
        Self::Medals,
        Self::Reset,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Downscroll => "DOWNSCROLL",
            Self::Middlescroll => "MIDDLESCROLL",
            Self::GhostTapping => "GHOST TAPPING",
            Self::Offset => "OFFSET",
            Self::ScrollSpeed => "SCROLL SPEED",
            Self::FlashingLights => "FLASHING LIGHTS",
            Self::CameraZoom => "CAMERA ZOOM",
            Self::Volume => "VOLUME",
            Self::ShowFps => "FPS COUNTER",
            Self::Fullscreen => "FULLSCREEN",
            Self::Login => "LOGIN IN NG",
            Self::Medals => "MEDALHAS",
            Self::Reset => "RESTAURAR PADRAO",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Downscroll => "Receptoras embaixo, notas subindo.",
            Self::Middlescroll => "Suas setas no centro; as do oponente ficam escondidas.",
            Self::GhostTapping => "Apertar sem nota nao conta como miss.",
            Self::Offset => "Atraso das notas em ms (positivo = notas chegam depois). Esq/Dir: 5 ms.",
            Self::ScrollSpeed => "Velocidade fixa das notas. CHART usa a velocidade da musica.",
            Self::FlashingLights => "Flash vermelho no miss e piscadas dos menus.",
            Self::CameraZoom => "Zoom da camera e da HUD a cada compasso.",
            Self::Volume => "Volume geral da musica e dos efeitos.",
            Self::ShowFps => "Mostra o FPS no canto da tela.",
            Self::Fullscreen => "Tela cheia. F11 alterna em qualquer tela do jogo.",
            Self::Login => "Newgrounds desligado no newgrounds.json | Enter: ligar ate fechar o jogo e entrar",
            Self::Medals => "Enter: medalhas do Newgrounds.",
            Self::Reset => "Enter: volta todas as opcoes ao padrao.",
        }
    }

    fn is_toggle(self) -> bool {
        matches!(
            self,
            Self::Downscroll | Self::Middlescroll | Self::GhostTapping | Self::FlashingLights | Self::CameraZoom | Self::ShowFps | Self::Fullscreen
        )
    }

    fn toggle_mut(self, s: &mut Settings) -> Option<&mut bool> {
        Some(match self {
            Self::Downscroll => &mut s.downscroll,
            Self::Middlescroll => &mut s.middlescroll,
            Self::GhostTapping => &mut s.ghost_tapping,
            Self::FlashingLights => &mut s.flashing_lights,
            Self::CameraZoom => &mut s.camera_zoom,
            Self::ShowFps => &mut s.show_fps,
            Self::Fullscreen => &mut s.fullscreen,
            _ => return None,
        })
    }

    /// Muda o valor (`delta` = -1/+1; Enter usa +1). Retorna se mudou.
    pub fn adjust(self, s: &mut Settings, delta: i32) -> bool {
        let before = s.clone();
        if let Some(b) = self.toggle_mut(s) {
            *b = !*b;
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
            Self::Volume => s.volume = (s.volume as i32 + delta * 10).clamp(0, 100) as u8,
            // O servidor e a identidade do Online não são preferências desta tela.
            Self::Reset => *s = Settings { online: std::mem::take(&mut s.online), ..Settings::default() },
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
}

impl NgLine {
    fn poll(&mut self) {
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
            Account::Connecting => "CONECTANDO".into(),
            Account::Waiting => "AGUARDANDO".into(),
            Account::Online(name) => format!("@{name}"),
        };
        let keys = match &self.view.account {
            Account::Off => "Enter: entrar pelo navegador",
            Account::Connecting => "",
            Account::Waiting => "Enter: abrir o navegador de novo | Esq/Dir: cancelar",
            Account::Online(_) if self.confirm => "Enter de novo: sair e apagar a sessao e as medalhas deste PC",
            Account::Online(_) => "Enter: sair ou trocar de conta",
        };
        self.info = if keys.is_empty() { self.view.status.clone() } else { format!("{} | {keys}", self.view.status) };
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

pub struct OptionsState {
    pub selected: usize,
    bg: Option<Tex>,
    lerp_selected: f32,
    /// Valores já formatados (refeitos só quando algo muda).
    values: Vec<String>,
    /// Mesmos valores com setas (`"< 35 ms >"`), usados na linha ativa.
    values_arrows: Vec<String>,
    dirty: bool,
    /// Tela cheia mostrada na lista: o F11 muda a opção por fora desta tela.
    fullscreen: bool,
    /// Algo mudou desde que a tela abriu (o laço principal salva).
    pub changed: bool,
    medals: Option<MedalsScreen>,
    medal_art: MedalArt,
    ng: NgLine,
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
            bg: None,
            lerp_selected: 0.0,
            values: vec![String::new(); OptionItem::ALL.len()],
            values_arrows: vec![String::new(); OptionItem::ALL.len()],
            dirty: true,
            fullscreen: false,
            changed: false,
            medals: None,
            medal_art: MedalArt::default(),
            ng: NgLine::default(),
        }
    }

    /// Carrega o fundo (`menuDesat`) no painter macroquad da thread. Precisa da janela.
    pub fn load() -> Self {
        crate::gfx::mq::with_global(|p| Self::load_with(p)).unwrap_or_else(Self::new)
    }

    /// Carrega o fundo no `store` do contrato (Options tem paridade total).
    pub fn load_with(store: &mut dyn TextureStore) -> Self {
        let mut s = Self::new();
        s.bg = crate::assets::find_image("menuDesat")
            .and_then(|p| crate::sparrow::load_tex(store, &p).map_err(|e| eprintln!("[options] {e}")).ok());
        s
    }

    pub fn current(&self) -> OptionItem {
        OptionItem::ALL[self.selected]
    }

    pub fn on_enter(&mut self, ctx: &mut MenuContext) {
        self.changed = false;
        self.dirty = true;
        self.medals = None;
        self.ng.set_confirm(false);
        ctx.audio.start_music();
    }

    pub fn update(&mut self, input: &MenuInput, dt: f32, ctx: &mut MenuContext, settings: &mut Settings) -> Transition {
        self.lerp_selected += (self.selected as f32 - self.lerp_selected) * (dt * 9.6).min(1.0);
        self.ng.poll();
        if let Some(s) = &mut self.medals {
            if !s.update(input, dt, ctx) {
                self.medals = None;
            }
            return Transition::Stay;
        }
        if input.back {
            ctx.audio.play(MenuSfx::Cancel);
            return Transition::MainMenu;
        }
        let v = input.vertical();
        if v != 0 {
            self.selected = wrap_index(self.selected, v, OptionItem::ALL.len());
            self.ng.set_confirm(false);
            ctx.audio.play(MenuSfx::Scroll);
        }
        let item = self.current();
        if item == OptionItem::Medals && input.accept {
            self.medals = Some(MedalsScreen::open());
            ctx.audio.play(MenuSfx::Confirm);
            return Transition::Stay;
        }
        let h = input.horizontal();
        if item == OptionItem::Login && (input.accept || h != 0) {
            if let Some(sfx) = self.ng.press(input.accept) {
                ctx.audio.play(sfx);
            }
            return Transition::Stay;
        }
        let delta = if h != 0 && item != OptionItem::Reset {
            h
        } else if input.accept && (item.is_toggle() || item == OptionItem::Reset) {
            1
        } else {
            0
        };
        if delta != 0 && item.adjust(settings, delta) {
            self.changed = true;
            self.dirty = true;
            ctx.audio.play(if item == OptionItem::Reset { MenuSfx::Confirm } else { MenuSfx::Scroll });
        }
        if self.fullscreen != settings.fullscreen {
            self.fullscreen = settings.fullscreen;
            self.dirty = true;
        }
        if self.dirty {
            for ((out, arrows), item) in self.values.iter_mut().zip(&mut self.values_arrows).zip(OptionItem::ALL) {
                item.write_value(settings, out);
                arrows.clear();
                if !out.is_empty() {
                    let _ = write!(arrows, "< {out} >");
                }
            }
            self.dirty = false;
        }
        Transition::Stay
    }

    /// Antes do [`render`](Self::render) de cada frame: carrega os ícones das medalhas com a lista aberta e devolve ao
    /// `store` quando ela fecha.
    pub fn sync_medals(&mut self, store: &mut dyn TextureStore) {
        self.medal_art.sync(store, self.medals.as_ref().map(MedalsScreen::rows));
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
        let tint = Color::from_rgba(234, 113, 253, 255);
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
            s.render(ctx, &self.medal_art, out, m);
            return;
        }

        ctx.alphabet.draw(out, m, "OPTIONS", 60.0, 26.0, 60.0, WHITE, 0.0);

        const ROW: f32 = 74.0;
        let center = VIRTUAL_H * 0.5 - 30.0;
        for (i, item) in OptionItem::ALL.iter().enumerate() {
            let rel = i as f32 - self.lerp_selected;
            let y = center + rel * ROW;
            if !(100.0..VIRTUAL_H - 110.0).contains(&y) {
                continue;
            }
            let active = i == self.selected;
            let alpha = if active { 1.0 } else { 0.55 };
            let color = Color::new(1.0, 1.0, 1.0, alpha);
            let h = if active { 54.0 } else { 46.0 };
            let x = 110.0 + if active { 20.0 } else { 0.0 };
            if active {
                out.rect(60.0, y - 8.0, VIRTUAL_W - 120.0, h + 16.0, c32(Color::new(0.0, 0.0, 0.0, 0.35)));
            }
            let label = if *item == OptionItem::Login { self.ng.label() } else { item.label() };
            ctx.alphabet.draw(out, m, label, x, y, h, color, 0.0);
            if *item == OptionItem::Login && !self.ng.value.is_empty() {
                let value = &self.ng.value;
                let vcolor = match self.ng.view.account {
                    Account::Online(_) => Color::new(0.55, 1.0, 0.55, alpha),
                    _ => Color::new(1.0, 0.9, 0.45, alpha),
                };
                text_outlined(out, value, VIRTUAL_W - 110.0, y + h * 0.78, fit(m, value, 44.0, 560.0), vcolor, 1.0);
            }
            let value = &self.values[i];
            if !value.is_empty() {
                let shown = if active && !item.is_toggle() { &self.values_arrows[i] } else { value };
                let vcolor = match value.as_str() {
                    "ON" => Color::new(0.55, 1.0, 0.55, alpha),
                    "OFF" => Color::new(1.0, 0.55, 0.55, alpha),
                    _ => color,
                };
                text_outlined(out, shown, VIRTUAL_W - 110.0, y + h * 0.78, 44.0, vcolor, 1.0);
            }
        }

        out.rect(0.0, VIRTUAL_H - 92.0, VIRTUAL_W, 92.0, c32(Color::new(0.0, 0.0, 0.0, 0.6)));
        let info = if self.ng.on && self.current() == OptionItem::Login { &self.ng.info } else { self.current().description() };
        text_outlined(out, info, VIRTUAL_W / 2.0, VIRTUAL_H - 52.0, fit(m, info, 28.0, VIRTUAL_W - 60.0), WHITE, 0.5);
        text_outlined(out, "Cima/Baixo: escolher | Esq/Dir/Enter: mudar | Esc: salvar e voltar",
            VIRTUAL_W / 2.0, VIRTUAL_H - 14.0, 22.0, LIGHTGRAY, 0.5);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::MenuAudio;

    fn press(f: impl FnOnce(&mut MenuInput)) -> MenuInput {
        let mut i = MenuInput::default();
        f(&mut i);
        i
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
        assert!(OptionItem::Reset.adjust(&mut s, 1));
        assert_eq!(s, Settings::default());
    }

    #[test]
    fn options_screen_navigation() {
        let mut ctx = MenuContext::new(MenuAudio::silent());
        let mut st = OptionsState::new();
        let mut s = Settings::default();
        st.on_enter(&mut ctx);
        // Enter alterna o toggle selecionado.
        st.update(&press(|i| i.accept = true), 0.016, &mut ctx, &mut s);
        assert!(s.downscroll && st.changed);
        assert_eq!(st.values[0], "ON");
        // F11 (fora desta tela) atualiza o valor mostrado.
        let row = OptionItem::ALL.iter().position(|i| *i == OptionItem::Fullscreen).expect("linha");
        assert_eq!(st.values[row], "ON");
        s.fullscreen = false;
        st.update(&MenuInput::default(), 0.016, &mut ctx, &mut s);
        assert_eq!(st.values[row], "OFF");
        // Volta pelo topo para o último item (Reset) e restaura.
        st.update(&press(|i| i.up = true), 0.016, &mut ctx, &mut s);
        assert_eq!(st.current(), OptionItem::Reset);
        st.update(&press(|i| i.right = true), 0.016, &mut ctx, &mut s); // Esq/Dir não resetam
        assert!(s.downscroll);
        st.update(&press(|i| i.accept = true), 0.016, &mut ctx, &mut s);
        assert_eq!(s, Settings::default());
        // Medalhas, logo acima: o Esc de dentro dela só volta para o Options.
        st.update(&press(|i| i.up = true), 0.016, &mut ctx, &mut s);
        st.update(&press(|i| i.accept = true), 0.016, &mut ctx, &mut s);
        assert!(st.medals.is_some());
        assert_eq!(st.update(&press(|i| i.back = true), 0.016, &mut ctx, &mut s), Transition::Stay);
        assert!(st.medals.is_none());
        assert_eq!(st.update(&press(|i| i.back = true), 0.016, &mut ctx, &mut s), Transition::MainMenu);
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
