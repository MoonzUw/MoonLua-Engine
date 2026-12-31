//! Menu de mods: lista de `mods/` (e `content/`) com miniatura ([`crate::mod_thumb`]), ativar/desativar, prioridade e
//! o selo da engine de cada um.
//!
//! Cima/Baixo escolhe, Enter ativa/desativa, Esquerda/Direita sobe/desce a prioridade (o de cima vence), Esc volta
//! ao MainMenu. Cada mudança grava [`ModPrefs`] (`mods.json`) e troca os mods em uso ([`assets::set_mods`]) na hora:
//! a próxima busca de imagem, música, `_merge/` ou script já vê o conjunto novo. O que os menus já tinham carregado
//! é recarregado pelo laço (`main.rs` / `wgpu_host`) ao sair da tela, se [`ModsState::changed`].
//!
//! Delete (ou o botão da linha) apaga o mod, depois de perguntar: a pasta e o overlay dele saem do disco ([`crate::mods::remove_mod`]),
//! o progresso fica no save.
//!
//! Tab abre o downloader do GameBanana ([`crate::mods_browser`]) por cima da lista.
//!
//! M (ou o botão da linha) abre os menus próprios de um mod que os tenha ([`crate::mod_hub`]).
//!
//! A tela só usa o contrato [`crate::gfx`]: é a mesma no macroquad e no wgpu.

use crate::assets;
use crate::audio::MenuSfx;
use crate::gfx::{Align, Blend, FontId, RenderList, SpriteParams, Tex, TexId, TextMetrics, TextureStore};
use crate::menu::{c32, menu_backdrop, text_outlined, wrap_index, MenuContext, MenuInput, Transition};
use crate::mod_download::net::{CurlHttp, Http};
use crate::mod_engine::{self, ModEngine};
use crate::mod_thumb;
use crate::mod_hub::{trip, HubAction, ModHub};
use crate::mods::{ModInfo, ModManager, MODS_DIR};
use crate::mods_browser::{BrowserAction, ModsBrowser};
use crate::render::{VIRTUAL_H, VIRTUAL_W};
use crate::i18n::t;
use crate::settings::ModPrefs;
use macroquad::prelude::*;
use std::path::PathBuf;
use std::sync::Arc;

/// Botão "baixar mods" (`x, y, largura, altura`).
const GET_MODS: (f32, f32, f32, f32) = (VIRTUAL_W - 360.0, 26.0, 300.0, 50.0);

/// Pergunta antes de apagar: caixa e os dois botões.
const ASK: (f32, f32, f32, f32) = (VIRTUAL_W / 2.0 - 380.0, 230.0, 760.0, 250.0);
const ASK_NO: (f32, f32, f32, f32) = (ASK.0 + 60.0, ASK.1 + 165.0, 300.0, 56.0);
const ASK_YES: (f32, f32, f32, f32) = (ASK.0 + 400.0, ASK.1 + 165.0, 300.0, 56.0);
/// Botão "apagar" ao lado do de baixar.
const DELETE: (f32, f32, f32, f32) = (GET_MODS.0 - 240.0, GET_MODS.1, 220.0, GET_MODS.3);

/// Botão dos menus do mod escolhido.
const HUB: (f32, f32, f32, f32) = (DELETE.0 - 300.0, DELETE.1, 280.0, DELETE.3);

fn hit((x, y, w, h): (f32, f32, f32, f32), p: crate::menu::Pointer) -> bool {
    p.click && (x..x + w).contains(&f32::from(p.x)) && (y..y + h).contains(&f32::from(p.y))
}

const DELETED: &str = "Mod apagado. Os recordes dele ficam guardados.";
const DELETE_FAILED: &str = "Nao foi possivel apagar este mod (o motivo esta no terminal).";
const DELETE_GLOBAL: &str = "A pasta mods/ global nao pode ser apagada daqui.";

/// Limites de texto por linha (o desenho ainda encolhe o que passar da largura).
const MAX_NAME: usize = 48;
const MAX_DESCRIPTION: usize = 110;

const SAVE_FAILED: &str = "Nao foi possivel gravar mods.json: a mudanca vale so ate fechar o jogo.";
const HUB_OFF: &str = "Ative o mod para abrir os menus dele.";
const HUB_BROKEN: &str = "Os menus deste mod nao abriram (o motivo esta no terminal). As musicas estao no Freeplay.";
const NO_PRIORITY: &str = "Este mod ja esta no limite da lista de prioridade.";

/// Onde começa a coluna do ON/OFF.
const STATE_LEFT: f32 = VIRTUAL_W - 180.0;

/// Miniatura de uma linha.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Thumb {
    /// Ainda não procurada ([`ModsState::sync_thumbs`] carrega uma por frame).
    Pending,
    /// O mod não tem imagem utilizável: placeholder.
    Missing,
    Ready(Tex),
}

/// Uma linha da lista (textos prontos: o desenho não aloca).
#[derive(Debug, Clone)]
struct Row {
    name: String,
    description: String,
    /// Letra do placeholder da miniatura.
    initial: String,
    path: PathBuf,
    thumb: Thumb,
    engine: ModEngine,
    /// Selos a mais: as engines que o manifesto declara em `compat`/`tags`.
    compat: Vec<ModEngine>,
    enabled: bool,
    /// Tem menus próprios.
    hub: bool,
}

impl Row {
    fn new(m: &ModInfo) -> Self {
        let name = if m.global { "mods/ (pasta global)" } else { m.display_name() };
        let description = m.pack.as_ref().and_then(|p| p.description.as_deref()).unwrap_or_default();
        let mut engines = mod_engine::all(m).into_iter();
        Self {
            initial: name.chars().find(|c| c.is_alphanumeric()).unwrap_or('?').to_uppercase().collect(),
            path: m.path.clone(),
            // A pasta `mods/` inteira não tem capa própria.
            thumb: if m.global { Thumb::Missing } else { Thumb::Pending },
            name: one_line(name, MAX_NAME),
            description: one_line(description, MAX_DESCRIPTION),
            engine: engines.next().unwrap_or(ModEngine::Unknown),
            compat: engines.collect(),
            enabled: m.enabled,
            hub: !m.global && crate::mod_hub::exists(&m.path),
        }
    }
}

/// Primeira linha com texto, cortada em `max` caracteres.
fn one_line(s: &str, max: usize) -> String {
    let line = s.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default();
    if line.chars().count() <= max {
        return line.to_string();
    }
    line.chars().take(max.saturating_sub(3)).chain("...".chars()).collect()
}

pub struct ModsState {
    pub selected: usize,
    manager: ModManager,
    prefs: ModPrefs,
    rows: Vec<Row>,
    /// Miniaturas de linhas que já não existem, à espera de um store para devolver.
    old_thumbs: Vec<TexId>,
    /// Raízes que os menus abertos usaram na carga (para saber se é preciso recarregar).
    loaded_roots: Vec<PathBuf>,
    /// Mods do jogo de verdade: relê o disco ao entrar, grava `mods.json` e troca os mods em uso.
    live: bool,
    message: Option<&'static str>,
    bg: Option<Tex>,
    lerp_selected: f32,
    /// Downloader aberto por cima da lista.
    browser: Option<ModsBrowser>,
    /// Um mod que já estava em uso mudou por dentro: as raízes são as mesmas, mas os menus precisam recarregar.
    updated: bool,
    /// Perguntando se apaga o mod escolhido; `true` = o cursor está no "Apagar".
    asking: Option<bool>,
    /// Os menus de um mod, abertos por cima da lista.
    hub: Option<Box<ModHub>>,
    /// Os que abriram uma música: esperam por ela sem nada na placa. `resume` = voltar para eles na próxima entrada.
    resting: Option<Box<ModHub>>,
    resume: bool,
    /// Os que acabaram de fechar, até a arte deles voltar para o `store`.
    closing: Option<Box<ModHub>>,
    /// Uma música vai abrir no próximo quadro.
    starting: bool,
    /// A música escolhida, à espera dos adesivos.
    gate: crate::stickers::Gate<Transition>,
}

/// A música que `go` abre primeiro.
fn first_song(go: &Transition) -> Option<(&std::path::Path, std::borrow::Cow<'_, crate::play::SongPick>)> {
    match go {
        Transition::StartSong { dir, pick, .. } => Some((dir, std::borrow::Cow::Borrowed(pick))),
        Transition::StartWeek { songs, .. } => Some((songs.first()?, Default::default())),
        _ => None,
    }
}

impl ModsState {
    /// Mods do jogo, sem texturas.
    pub fn new() -> Self {
        Self { live: true, ..Self::detached(ModManager::base_only(".")) }
    }

    /// Lista fixa que não grava nada nem mexe nos mods em uso (testes).
    pub fn detached(manager: ModManager) -> Self {
        let mut s = Self {
            selected: 0,
            loaded_roots: manager.mod_roots(),
            manager,
            prefs: ModPrefs::default(),
            rows: Vec::new(),
            old_thumbs: Vec::new(),
            live: false,
            message: None,
            bg: None,
            lerp_selected: 0.0,
            browser: None,
            updated: false,
            asking: None,
            hub: None,
            resting: None,
            resume: false,
            closing: None,
            starting: false,
            gate: Default::default(),
        };
        s.rebuild_rows();
        s
    }

    /// Mods do jogo + fundo (`menuDesat`) no `store` do contrato.
    pub fn load_with(store: &mut dyn TextureStore) -> Self {
        let mut s = Self::new();
        s.bg = assets::find_image("menuDesat")
            .and_then(|p| crate::sparrow::load_tex(store, &p).map_err(|e| eprintln!("[mods] {e}")).ok());
        s
    }

    fn rebuild_rows(&mut self) {
        self.drop_thumbs();
        self.rows = self.manager.all().iter().map(Row::new).collect();
        self.selected = self.selected.min(self.rows.len().saturating_sub(1));
    }

    /// Põe as miniaturas carregadas na fila de devolução.
    fn drop_thumbs(&mut self) {
        for r in &mut self.rows {
            if let Thumb::Ready(t) = r.thumb {
                self.old_thumbs.push(t.id);
                r.thumb = Thumb::Pending;
            }
        }
    }

    /// Uma vez por frame, antes do desenho. Com a tela `visible`, carrega no máximo uma miniatura (a lista abre na
    /// hora e as fotos entram em seguida); fora dela, devolve todas ao `store`. Sem nada a fazer, não custa nada.
    pub fn sync_thumbs(&mut self, store: &mut dyn TextureStore, visible: bool) {
        if !visible {
            self.drop_thumbs();
        }
        for id in self.old_thumbs.drain(..) {
            store.release(id);
        }
        for h in [&mut self.resting, &mut self.hub].into_iter().take(if visible { 1 } else { 2 }).flatten() {
            h.release(store);
        }
        if let Some(mut h) = self.closing.take() {
            h.release(store);
        }
        if let Some(h) = self.hub.as_mut().filter(|_| visible) {
            return h.sync(store);
        }
        if visible && let Some(r) = self.rows.iter_mut().find(|r| r.thumb == Thumb::Pending) {
            r.thumb = mod_thumb::load(store, &r.path).map_or(Thumb::Missing, Thumb::Ready);
        }
    }

    /// Miniatura da linha `index`, se já carregou.
    pub fn thumb(&self, index: usize) -> Option<Tex> {
        match self.rows.get(index)?.thumb {
            Thumb::Ready(t) => Some(t),
            _ => None,
        }
    }

    pub fn manager(&self) -> &ModManager {
        &self.manager
    }

    /// Engine mostrada no selo da linha `index`.
    pub fn engine(&self, index: usize) -> Option<ModEngine> {
        self.rows.get(index).map(|r| r.engine)
    }

    /// O conjunto ativo (ou a ordem dele) não é mais o que os menus carregaram.
    pub fn changed(&self) -> bool {
        self.updated || self.manager.mod_roots() != self.loaded_roots
    }

    pub fn browser(&self) -> Option<&ModsBrowser> {
        self.browser.as_ref()
    }

    /// Abre o downloader usando `http` (a tela usa o [`CurlHttp`]; os testes, um servidor de mentira).
    pub fn open_browser(&mut self, http: Arc<dyn Http>) {
        self.browser = Some(ModsBrowser::new(http, self.manager.game_root().join(MODS_DIR)));
    }

    /// O downloader pôs um mod em `mods/`: entra na lista e já vale.
    fn on_installed(&mut self, folder: &str, replaced: bool) {
        if self.live {
            self.rescan();
        } else {
            self.manager = ModManager::discover(self.manager.game_root().to_path_buf());
            self.rebuild_rows();
        }
        let id = format!("{MODS_DIR}/{folder}");
        if let Some(i) = self.manager.all().iter().position(|m| m.id() == id) {
            self.selected = i;
            self.updated |= replaced && self.manager.all()[i].enabled;
        }
    }

    pub fn hub(&self) -> Option<&ModHub> {
        self.hub.as_deref()
    }

    /// Há menus de mod à espera do fim da música que eles abriram? Então a próxima entrada volta para eles.
    pub fn resume_hub(&mut self) -> bool {
        self.resume = self.resting.is_some();
        self.resume
    }

    /// Abre os menus do mod escolhido.
    fn open_hub(&mut self, ctx: &mut MenuContext) {
        let Some(m) = self.manager.all().get(self.selected).filter(|_| self.rows.get(self.selected).is_some_and(|r| r.hub)) else { return };
        if !m.enabled {
            self.message = Some(HUB_OFF);
            return ctx.audio.play(MenuSfx::Cancel);
        }
        let owner = assets::ModOwner { dir: m.path.clone(), folder: m.folder.clone(), name: m.display_name().to_owned(), gb_id: crate::mod_identity::gb_id_of(&m.path) };
        self.hub = ModHub::open(&owner).map(Box::new);
        self.message = self.hub.is_none().then_some(HUB_BROKEN);
        ctx.audio.play(if self.hub.is_some() { MenuSfx::Confirm } else { MenuSfx::Cancel });
    }

    /// Relê a pasta de mods: um mod copiado com o jogo aberto já aparece.
    pub fn on_enter(&mut self, ctx: &mut MenuContext) {
        if self.live {
            self.loaded_roots = assets::installed_mods().mod_roots();
            self.rescan();
        } else {
            self.loaded_roots = self.manager.mod_roots();
        }
        self.message = None;
        self.browser = None;
        self.updated = false;
        self.asking = None;
        self.starting = false;
        let back = trip::arrive();
        self.resume |= back.is_some();
        self.hub = self.resting.take().filter(|_| std::mem::take(&mut self.resume));
        if let Some(h) = &mut self.hub {
            h.refresh();
        } else if let Some(p) = back {
            // Os menus recarregaram enquanto a música tocava (outro conjunto de mods): abre de novo, no mesmo lugar.
            if let Some(i) = self.manager.all().iter().position(|m| m.folder == p.folder) {
                self.selected = i;
                self.open_hub(ctx);
            }
            if let Some(h) = &mut self.hub {
                h.go_to(&p);
            }
        }
        self.lerp_selected = self.selected as f32;
        ctx.audio.start_music();
    }

    fn rescan(&mut self) {
        assets::clear_listing_cache();
        self.prefs = ModPrefs::load();
        self.manager = ModManager::discover_cwd();
        if self.changed() {
            assets::set_mods(self.manager.clone());
        }
        self.rebuild_rows();
    }

    /// Apaga do disco o mod escolhido. O save fica: só passa a dizer que ele não está instalado.
    fn delete_selected(&mut self) {
        let Some(m) = self.manager.all().get(self.selected).cloned() else { return };
        let base = self.manager.game_root().join(if m.content { crate::mods::CONTENT_DIR } else { MODS_DIR });
        if let Err(e) = crate::mods::remove_mod(&base, &m.folder) {
            eprintln!("[mods] WARN: não apaguei {}: {e}", m.path.display());
            self.message = Some(DELETE_FAILED);
            return;
        }
        // Reinstalado, ele volta ligado e na ordem de um mod novo.
        self.prefs.mods.retain(|p| !p.id.eq_ignore_ascii_case(&m.id()));
        self.updated |= m.enabled;
        if self.live {
            let saved = self.prefs.save();
            self.rescan();
            assets::set_mods(self.manager.clone());
            crate::settings::SaveData::load().save();
            self.message = Some(if saved { DELETED } else { SAVE_FAILED });
        } else {
            self.manager = ModManager::discover(self.manager.game_root().to_path_buf());
            self.rebuild_rows();
            self.message = Some(DELETED);
        }
        self.lerp_selected = self.selected as f32;
    }

    fn update_question(&mut self, yes: bool, input: &MenuInput, ctx: &mut MenuContext) {
        let p = input.pointer;
        if input.back || hit(ASK_NO, p) || (input.accept && !yes) {
            self.asking = None;
            ctx.audio.play(MenuSfx::Cancel);
        } else if hit(ASK_YES, p) || (input.accept && yes) {
            self.asking = None;
            self.delete_selected();
            ctx.audio.play(MenuSfx::Confirm);
        } else if input.horizontal() != 0 {
            self.asking = Some(input.horizontal() > 0);
            ctx.audio.play(MenuSfx::Scroll);
        }
    }

    /// Grava e passa a usar o estado atual.
    fn apply(&mut self) {
        self.message = None;
        self.prefs = self.manager.to_prefs(&self.prefs);
        if self.live {
            if !self.prefs.save() {
                self.message = Some(SAVE_FAILED);
            }
            assets::set_mods(self.manager.clone());
        }
    }

    pub fn update(&mut self, input: &MenuInput, dt: f32, ctx: &mut MenuContext) -> Transition {
        self.lerp_selected += (self.selected as f32 - self.lerp_selected) * (dt * 9.6).min(1.0);
        if let Some(b) = &mut self.browser {
            match b.update(input, dt, ctx) {
                BrowserAction::Stay => {}
                BrowserAction::Close => self.browser = None,
                BrowserAction::Installed(i) => self.on_installed(&i.folder, i.replaced),
            }
            return Transition::Stay;
        }
        if let Some(h) = &mut self.hub {
            // Uma música espera os adesivos cobrirem a tela, com o mapa ainda nela.
            let action = match self.gate.poll() {
                Some(None) => HubAction::Stay,
                Some(Some(go)) => HubAction::Start(go),
                None => match h.update(input, dt, ctx) {
                    HubAction::Start(go) => match first_song(&go) {
                        Some((dir, pick)) => {
                            crate::stickers::about_dir(dir, &pick);
                            self.gate.hold(go).map_or(HubAction::Stay, HubAction::Start)
                        }
                        None => HubAction::Start(go),
                    },
                    other => other,
                },
            };
            return match action {
                HubAction::Stay => Transition::Stay,
                HubAction::Close => {
                    // A arte volta para o `store` na próxima sincronia.
                    (self.closing, self.resume) = (self.hub.take(), false);
                    Transition::Stay
                }
                HubAction::Start(t) => {
                    if let Some(m) = self.manager.all().get(self.selected) {
                        let place = h.place(&m.folder);
                        if t == Transition::Options { trip::visit(place) } else { trip::leave(place) }
                    }
                    self.resting = self.hub.take();
                    self.starting = true;
                    t
                }
            };
        }
        if let Some(yes) = self.asking {
            self.update_question(yes, input, ctx);
            return Transition::Stay;
        }
        if input.text.typed.chars().iter().any(|c| c.eq_ignore_ascii_case(&'m')) || hit(HUB, input.pointer) {
            self.open_hub(ctx);
            return Transition::Stay;
        }
        if input.remove || hit(DELETE, input.pointer) {
            // Começa no "Não": um Enter a mais não apaga nada.
            match self.manager.all().get(self.selected) {
                Some(m) if !m.global => {
                    self.asking = Some(false);
                    self.message = None;
                    ctx.audio.play(MenuSfx::Scroll);
                }
                m => {
                    self.message = m.map(|_| DELETE_GLOBAL);
                    ctx.audio.play(MenuSfx::Cancel);
                }
            }
            return Transition::Stay;
        }
        if input.tab || hit(GET_MODS, input.pointer) {
            self.open_browser(Arc::new(CurlHttp::default()));
            ctx.audio.play(MenuSfx::Confirm);
            return Transition::Stay;
        }
        if input.back {
            ctx.audio.play(MenuSfx::Cancel);
            return Transition::MainMenu;
        }
        if input.refresh && self.live {
            self.rescan();
            ctx.audio.play(MenuSfx::Scroll);
        }
        let v = input.vertical();
        if v != 0 && !self.rows.is_empty() {
            self.selected = wrap_index(self.selected, v, self.rows.len());
            self.message = None;
            ctx.audio.play(MenuSfx::Scroll);
        }
        let h = input.horizontal();
        if input.accept {
            match self.manager.toggle(self.selected) {
                Some(on) => {
                    if let Some(r) = self.rows.get_mut(self.selected) {
                        r.enabled = on;
                    }
                    self.apply();
                    ctx.audio.play(if on { MenuSfx::Confirm } else { MenuSfx::Scroll });
                }
                None => ctx.audio.play(MenuSfx::Cancel),
            }
        } else if h != 0 && !self.rows.is_empty() {
            match self.manager.shift(self.selected, h) {
                Some(to) => {
                    self.rows.swap(self.selected, to);
                    self.selected = to;
                    self.apply();
                    ctx.audio.play(MenuSfx::Scroll);
                }
                None => {
                    self.message = Some(NO_PRIORITY);
                    ctx.audio.play(MenuSfx::Cancel);
                }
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
        if self.starting {
            // A música vai entrar: a lista não pisca no quadro que falta.
            return out.rect(0.0, 0.0, VIRTUAL_W, VIRTUAL_H, 0x0000_00FF);
        }
        if let Some(h) = &self.hub {
            return h.render(out, m);
        }
        let tint = Color::from_rgba(113, 160, 253, 255);
        match self.bg {
            Some(bg) => {
                let s = (VIRTUAL_W / bg.w).max(VIRTUAL_H / bg.h) * 1.1;
                let size = vec2(bg.w, bg.h) * s;
                let p = SpriteParams { dest_size: Some([size.x, size.y]), ..Default::default() };
                out.sprite(bg, (VIRTUAL_W - size.x) / 2.0, (VIRTUAL_H - size.y) / 2.0, c32(tint), &p, Blend::Alpha);
            }
            None => menu_backdrop(out, tint, ctx.time, 0.0),
        }

        if let Some(b) = &self.browser {
            b.render(out, m);
            return;
        }

        const ROW: f32 = 98.0;
        let center = VIRTUAL_H * 0.5 - 50.0;
        for (i, row) in self.rows.iter().enumerate() {
            let y = center + (i as f32 - self.lerp_selected) * ROW;
            if !(100.0..VIRTUAL_H - 170.0).contains(&y) {
                continue;
            }
            self.render_row(ctx, out, m, i, row, y);
        }
        ctx.alphabet.draw(out, m, "MODS", 60.0, 26.0, 60.0, WHITE, 0.0);
        let (x, y, w, h) = GET_MODS;
        out.rect(x, y, w, h, c32(Color::new(0.0, 0.0, 0.0, 0.6)));
        out.text(FontId::Ui, t("Baixar mods (Tab)"), x + w / 2.0, y + 33.0, 28.0, 0xFFFF_FFFF, Align::Center);
        if !self.rows.is_empty() {
            let (x, y, w, h) = DELETE;
            out.rect(x, y, w, h, 0x4A08_10B0);
            if self.rows.get(self.selected).is_some_and(|r| r.hub) {
                let (x, y, w, h) = HUB;
                out.rect(x, y, w, h, 0x3A20_60D0);
                out.text(FontId::Ui, t("Menus do mod (M)"), x + w / 2.0, y + 33.0, 28.0, 0xE8D8_FFFF, Align::Center);
            }
            out.text(FontId::Ui, t("Apagar (Del)"), x + w / 2.0, y + 33.0, 28.0, 0xFFB8_B8FF, Align::Center);
        }

        if self.rows.is_empty() {
            text_outlined(out, "Nenhum mod encontrado", VIRTUAL_W / 2.0, VIRTUAL_H / 2.0 - 20.0, 48.0, WHITE, 0.5);
            text_outlined(out, "Aperte Tab para baixar, ou coloque cada mod numa pasta em mods/", VIRTUAL_W / 2.0, VIRTUAL_H / 2.0 + 30.0, 30.0, LIGHTGRAY, 0.5);
        }

        out.rect(0.0, VIRTUAL_H - 92.0, VIRTUAL_W, 92.0, c32(Color::new(0.0, 0.0, 0.0, 0.6)));
        let info = self.message.map(t).or_else(|| self.rows.get(self.selected).map(|r| r.description.as_str())).unwrap_or_default();
        if !info.is_empty() {
            let size = fit(m, info, 28.0, VIRTUAL_W - 80.0);
            text_outlined(out, info, VIRTUAL_W / 2.0, VIRTUAL_H - 52.0, size, WHITE, 0.5);
        }
        text_outlined(out, "Cima/Baixo: escolher | Enter: ativar/desativar | Esq/Dir: prioridade (o de cima vence) | Del: apagar | Tab: baixar | Esc: voltar",
            VIRTUAL_W / 2.0, VIRTUAL_H - 14.0, 22.0, LIGHTGRAY, 0.5);
        if let (Some(yes), Some(row)) = (self.asking, self.rows.get(self.selected)) {
            render_question(out, m, row, yes);
        }
    }

    fn render_row(&self, ctx: &MenuContext, out: &mut RenderList, m: &dyn TextMetrics, i: usize, row: &Row, y: f32) {
        const H: f32 = 76.0;
        /// Maior largura do nome: sobra espaço para um selo e o ON/OFF.
        const NAME_W: f32 = 640.0;
        const BADGE: f32 = 24.0;
        const BADGE_H: f32 = 32.0;
        /// Entre um selo e o próximo.
        const GAP: f32 = 12.0;
        let badge_w = |e: ModEngine| m.measure(FontId::Ui, BADGE, e.label()) + 24.0;
        // Os selos a mais tomam o espaço do nome só na linha deles; o ON/OFF fica na coluna de sempre.
        let extra: f32 = row.compat.iter().map(|e| badge_w(*e) + GAP).sum();
        let name_room = if extra > 0.0 { (STATE_LEFT - (72.0 + 20.0 + H + 24.0) - 24.0 - badge_w(row.engine) - extra).clamp(120.0, NAME_W) } else { NAME_W };
        let active = i == self.selected;
        let alpha = if active { 1.0 } else { 0.6 };
        let x = 72.0 + if active { 20.0 } else { 0.0 };
        if active {
            out.rect(60.0, y - 8.0, VIRTUAL_W - 120.0, H + 16.0, c32(Color::new(0.0, 0.0, 0.0, 0.35)));
        }
        render_thumb(out, m, row, x, y, H, if row.enabled { alpha } else { alpha * 0.55 });

        // Nome nas letras bold do Freeplay; com letra que a fonte não tem (acento, parêntese), tudo na fonte lisa.
        let x = x + H + 24.0;
        let color = if row.enabled { Color::new(1.0, 1.0, 1.0, alpha) } else { Color::new(0.6, 0.6, 0.66, alpha) };
        let name_w = if ctx.alphabet.covers(&row.name) {
            let full = ctx.alphabet.width(m, &row.name, 50.0);
            let h = if full > name_room { 50.0 * name_room / full } else { 50.0 };
            ctx.alphabet.draw(out, m, &row.name, x, y + (H - h) / 2.0, h, color, 0.0);
            full.min(name_room)
        } else {
            let size = fit(m, &row.name, 44.0, name_room);
            text_outlined(out, &row.name, x, y + H / 2.0 + size * 0.28, size, color, 0.0);
            m.measure(FontId::Ui, size, &row.name)
        };

        // Selo da engine logo depois do nome, e os das que ele também declara.
        let (mut bx, by) = (x + name_w + 24.0, y + (H - BADGE_H) / 2.0);
        let a = alpha_byte(alpha);
        for e in std::iter::once(row.engine).chain(row.compat.iter().copied()) {
            let bw = badge_w(e);
            if e != row.engine && bx + bw > STATE_LEFT {
                break;
            }
            out.rect(bx - 2.0, by - 2.0, bw + 4.0, BADGE_H + 4.0, a);
            out.rect(bx, by, bw, BADGE_H, (e.badge_color() & 0xFFFF_FF00) | a);
            out.text(FontId::Ui, e.label(), bx + bw / 2.0, by + BADGE_H / 2.0 + 7.0, BADGE, 0xFFFF_FF00 | a, Align::Center);
            bx += bw + GAP;
        }

        let (state, state_color) = if row.enabled {
            ("ON", Color::new(0.55, 1.0, 0.55, alpha))
        } else {
            ("OFF", Color::new(1.0, 0.55, 0.55, alpha))
        };
        text_outlined(out, state, VIRTUAL_W - 90.0, y + H / 2.0 + 13.0, 44.0, state_color, 1.0);
    }
}

fn render_question(out: &mut RenderList, m: &dyn TextMetrics, row: &Row, yes: bool) {
    out.rect(0.0, 0.0, VIRTUAL_W, VIRTUAL_H, 0x0000_00A0);
    let (x, y, w, h) = ASK;
    out.rect(x - 3.0, y - 3.0, w + 6.0, h + 6.0, 0xFFFF_FFFF);
    out.rect(x, y, w, h, 0x1C16_30FF);
    text_outlined(out, "Apagar este mod do disco?", x + w / 2.0, y + 48.0, 36.0, WHITE, 0.5);
    text_outlined(out, &row.name, x + w / 2.0, y + 94.0, fit(m, &row.name, 34.0, w - 60.0), Color::new(1.0, 0.85, 0.5, 1.0), 0.5);
    text_outlined(out, "Os recordes e os ajustes ficam guardados e voltam se ele for instalado de novo.", x + w / 2.0, y + 134.0, 22.0, LIGHTGRAY, 0.5);
    for ((bx, by, bw, bh), label, on, color) in [(ASK_NO, "Nao", !yes, 0x3A3A_58FF), (ASK_YES, "Apagar", yes, 0xA01E_2EFF)] {
        if on {
            out.rect(bx - 4.0, by - 4.0, bw + 8.0, bh + 8.0, 0xFFFF_FFFF);
        }
        out.rect(bx, by, bw, bh, color);
        out.text(FontId::Ui, t(label), bx + bw / 2.0, by + 38.0, 32.0, if on { 0xFFFF_FFFF } else { 0xFFFF_FF90 }, Align::Center);
    }
}

fn alpha_byte(alpha: f32) -> u32 {
    (alpha.clamp(0.0, 1.0) * 255.0) as u32
}

/// Moldura quadrada com a imagem inteira dentro (sem esticar) ou, sem imagem, a inicial do mod na cor da engine.
fn render_thumb(out: &mut RenderList, m: &dyn TextMetrics, row: &Row, x: f32, y: f32, side: f32, alpha: f32) {
    const BORDER: f32 = 3.0;
    let a = alpha_byte(alpha);
    out.rect(x, y, side, side, a);
    let (ix, iy, inner) = (x + BORDER, y + BORDER, side - 2.0 * BORDER);
    match row.thumb {
        Thumb::Ready(t) if t.w > 0.0 && t.h > 0.0 => {
            out.rect(ix, iy, inner, inner, 0x2A2A_3600 | a);
            let k = inner / t.w.max(t.h);
            let (w, h) = (t.w * k, t.h * k);
            let p = SpriteParams { dest_size: Some([w, h]), ..Default::default() };
            out.sprite(t, ix + (inner - w) / 2.0, iy + (inner - h) / 2.0, 0xFFFF_FF00 | a, &p, Blend::Alpha);
        }
        // Enquanto carrega fica só a moldura: a inicial piscaria antes da foto.
        Thumb::Pending => out.rect(ix, iy, inner, inner, 0x2A2A_3600 | a),
        _ => {
            out.rect(ix, iy, inner, inner, (row.engine.badge_color() & 0xFFFF_FF00) | a);
            out.rect(ix, iy + inner / 2.0, inner, inner / 2.0, a / 5);
            let size = fit(m, &row.initial, 56.0, inner);
            text_outlined(out, &row.initial, x + side / 2.0, y + side / 2.0 + size * 0.28, size, Color::new(1.0, 1.0, 1.0, alpha), 0.5);
        }
    }
}

impl Default for ModsState {
    fn default() -> Self {
        Self::new()
    }
}

/// Tamanho de fonte para `text` caber em `max_w` (nunca maior que `size`).
pub(crate) fn fit(m: &dyn TextMetrics, text: &str, size: f32, max_w: f32) -> f32 {
    let w = m.measure(FontId::Ui, size, text);
    if w > max_w { (size * max_w / w).floor().max(8.0) } else { size }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::MenuAudio;
    use crate::gfx::{RenderCmd, LOGICAL_HD};

    struct Mono;
    impl TextMetrics for Mono {
        fn measure(&self, _: FontId, size: f32, s: &str) -> f32 {
            s.chars().count() as f32 * size * 0.5
        }
    }

    struct Tmp(PathBuf);
    impl Tmp {
        fn new(tag: &str) -> Self {
            let p = std::env::temp_dir().join(format!("moonlua-mods-menu-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            for (rel, body) in [
                ("mods/A/pack.json", r#"{"name":"Mod Alfa","description":"linha 1\nlinha 2"}"#),
                ("mods/B/_polymod_meta.json", r#"{"title":"Mod Beta"}"#),
                ("mods/C/images/x.png", ""),
                ("mods/images/solta.png", ""),
            ] {
                let f = p.join(rel);
                std::fs::create_dir_all(f.parent().expect("pai")).expect("pasta");
                std::fs::write(f, body).expect("arquivo");
            }
            Self(p)
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn press(f: impl FnOnce(&mut MenuInput)) -> MenuInput {
        let mut i = MenuInput::default();
        f(&mut i);
        i
    }

    fn order(s: &ModsState) -> Vec<(String, bool)> {
        s.manager().all().iter().map(|m| (m.id(), m.enabled)).collect()
    }

    #[test]
    fn toggles_and_reorders_only_what_can_move() {
        let t = Tmp::new("nav");
        let mut ctx = MenuContext::new(MenuAudio::silent());
        let mut s = ModsState::detached(ModManager::discover(&t.0));
        s.on_enter(&mut ctx);
        assert_eq!(order(&s).iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["mods/C", "mods/B", "mods/A", "mods"]);
        assert_eq!((0..4).filter_map(|i| s.engine(i)).collect::<Vec<_>>()[..3], [ModEngine::Unknown, ModEngine::VSlice, ModEngine::Psych]);
        assert!(!s.changed());

        // Enter desativa e reativa: de volta ao começo, nada a recarregar.
        s.update(&press(|i| i.accept = true), 0.016, &mut ctx);
        assert!(!s.manager().all()[0].enabled && s.changed());
        s.update(&press(|i| i.accept = true), 0.016, &mut ctx);
        assert!(s.manager().all()[0].enabled && !s.changed());

        // Direita desce a prioridade e a seleção acompanha o mod.
        s.update(&press(|i| i.right = true), 0.016, &mut ctx);
        assert_eq!((s.selected, order(&s)[1].0.as_str()), (1, "mods/C"));
        assert_eq!(s.engine(1), Some(ModEngine::Unknown));
        s.update(&press(|i| i.right = true), 0.016, &mut ctx);
        // A pasta global é sempre a última: ninguém passa dela, nem ela sobe.
        s.update(&press(|i| i.right = true), 0.016, &mut ctx);
        assert_eq!((s.selected, s.message), (2, Some(NO_PRIORITY)));
        s.update(&press(|i| i.down = true), 0.016, &mut ctx);
        s.update(&press(|i| i.left = true), 0.016, &mut ctx);
        assert_eq!((s.selected, order(&s)[3].0.as_str()), (3, "mods"));
        // Mas pode ser desativada.
        s.update(&press(|i| i.accept = true), 0.016, &mut ctx);
        assert!(!order(&s)[3].1);
        assert_eq!(s.update(&press(|i| i.back = true), 0.016, &mut ctx), Transition::MainMenu);
    }

    #[test]
    fn draws_badges_and_does_not_grow_buffers() {
        let t = Tmp::new("draw");
        let ctx = MenuContext::new(MenuAudio::silent());
        let s = ModsState::detached(ModManager::discover(&t.0));
        let mut out = RenderList::default();
        out.begin(LOGICAL_HD);
        s.render(&ctx, &mut out, &Mono);
        let texts: Vec<&str> = out
            .cmds()
            .iter()
            .filter_map(|c| match c {
                RenderCmd::Text { start, len, .. } => Some(out.text_of(*start, *len)),
                _ => None,
            })
            .collect();
        for want in ["V-Slice", "Psych", "Desconhecida", "Mod Alfa", "Mod Beta", "ON"] {
            assert!(texts.contains(&want), "{want}");
        }
        assert_eq!((out.legacy_count(), out.skipped()), (0, 0));
        let caps = out.capacities();
        out.begin(LOGICAL_HD);
        s.render(&ctx, &mut out, &Mono);
        assert_eq!(out.capacities(), caps);
    }

    #[test]
    fn a_tagged_mod_gets_one_more_badge_and_the_others_do_not_move() {
        let t = Tmp::new("selos");
        let ctx = MenuContext::new(MenuAudio::silent());
        let texts = |s: &ModsState| {
            let mut out = RenderList::default();
            out.begin(LOGICAL_HD);
            s.render(&ctx, &mut out, &Mono);
            out.cmds().iter().filter_map(|c| if let RenderCmd::Text { start, len, x, y, .. } = c { Some((out.text_of(*start, *len).to_owned(), *x, *y)) } else { None }).collect::<Vec<_>>()
        };
        let before = texts(&ModsState::detached(ModManager::discover(&t.0)));
        let long = "Um nome bem comprido que quase encosta no fim";
        std::fs::write(t.0.join("mods/B/_polymod_meta.json"), format!(r#"{{"title":"{long}","compat":"NightmareVision"}}"#)).expect("meta");
        let after = texts(&ModsState::detached(ModManager::discover(&t.0)));
        let nmv = after.iter().find(|x| x.0 == "NightmareVision").expect("selo");
        let half = nmv.0.len() as f32 * 24.0 * 0.5 / 2.0 + 12.0;
        assert!(nmv.1 + half <= STATE_LEFT, "não encosta no ON/OFF: {}", nmv.1);
        let own = after.iter().find(|x| x.0 == "V-Slice").expect("selo da engine");
        assert!(own.1 < nmv.1 && own.2 == nmv.2);
        // As outras linhas e o ON/OFF de todas: iguais.
        for want in ["Mod Alfa", "Psych", "Desconhecida", "ON"] {
            let of = |v: &[(String, f32, f32)]| v.iter().filter(|x| x.0 == want).cloned().collect::<Vec<_>>();
            assert_eq!(of(&before), of(&after), "{want}");
        }
    }

    #[test]
    fn deleting_asks_first_and_starts_on_no() {
        let t = Tmp::new("apaga");
        let mut ctx = MenuContext::new(MenuAudio::silent());
        let mut s = ModsState::detached(ModManager::discover(&t.0));
        s.on_enter(&mut ctx);
        let mut send = |s: &mut ModsState, f: fn(&mut MenuInput)| s.update(&press(f), 0.016, &mut ctx);
        // C, B, A, global. Enter logo depois do Delete é um "não", e Esc fecha só a pergunta.
        send(&mut s, |i| i.remove = true);
        send(&mut s, |i| i.accept = true);
        send(&mut s, |i| i.remove = true);
        assert_eq!(send(&mut s, |i| i.back = true), Transition::Stay);
        assert_eq!((order(&s).len(), s.asking), (4, None));
        send(&mut s, |i| i.down = true);
        send(&mut s, |i| i.remove = true);
        send(&mut s, |i| i.right = true);
        send(&mut s, |i| i.accept = true);
        assert_eq!(order(&s).iter().map(|o| o.0.as_str()).collect::<Vec<_>>(), ["mods/C", "mods/A", "mods"]);
        assert!(!t.0.join("mods/B").exists() && t.0.join("mods/A").exists() && s.changed());
        // A pasta global não.
        send(&mut s, |i| i.up = true);
        send(&mut s, |i| i.up = true);
        send(&mut s, |i| i.remove = true);
        assert_eq!((s.asking, s.message), (None, Some(DELETE_GLOBAL)));
        send(&mut s, |i| (i.pointer.click, i.pointer.x, i.pointer.y) = (true, 0, 0));
        assert_eq!(order(&s).len(), 3);
    }

    #[test]
    fn empty_list_is_harmless() {
        let mut ctx = MenuContext::new(MenuAudio::silent());
        let mut s = ModsState::detached(ModManager::base_only("nao/existe"));
        for i in [press(|i| i.accept = true), press(|i| i.left = true), press(|i| i.down = true)] {
            assert_eq!(s.update(&i, 0.016, &mut ctx), Transition::Stay);
        }
        assert!(!s.changed());
        let mut out = RenderList::default();
        out.begin(LOGICAL_HD);
        s.render(&ctx, &mut out, &Mono);
        assert!(out.len() > 5);
    }

    #[test]
    fn downloaded_mod_joins_the_list_and_an_update_asks_for_reload() {
        use crate::mod_download::net::Sink;
        use crate::mod_download::unzip::tests::make_zip;
        use crate::mod_download::{Cancel, Result};
        struct Site(&'static str);
        impl Http for Site {
            fn get(&self, url: &str, _: &Cancel, sink: Sink) -> Result<()> {
                let zip = make_zip(&[("images/a.png", b"x", 0)]);
                if url.contains("/dl/") {
                    return sink(&zip, None);
                }
                let body = if url.contains("DownloadPage") {
                    r#"{"_aFiles":[{"_idRow":9,"_sFile":"a.zip"}]}"#.to_string()
                } else {
                    format!(r#"{{"_aRecords":[{{"_idRow":7,"_sName":"Novo","_sVersion":"{}"}}]}}"#, self.0)
                };
                sink(body.as_bytes(), None)
            }
        }
        let t = Tmp::new("baixa");
        let mut ctx = MenuContext::new(MenuAudio::silent());
        let mut s = ModsState::detached(ModManager::discover(&t.0));
        for version in ["1", "2"] {
            s.on_enter(&mut ctx);
            assert!(s.browser().is_none() && !s.changed());
            s.open_browser(Arc::new(Site(version)));
            let start = std::time::Instant::now();
            while !s.browser().is_some_and(|b| b.status().contains("em mods/novo")) {
                assert!(start.elapsed().as_secs() < 20, "{:?}", s.browser().map(|b| b.status().to_string()));
                let ready = s.browser().is_some_and(|b| b.names().next().is_some() && !b.is_installing());
                s.update(&press(|i| i.accept = ready), 0.016, &mut ctx);
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            assert!(s.changed(), "versão {version}");
            assert_eq!(order(&s)[s.selected].0, "mods/novo");
            // Esc fecha só o downloader.
            assert_eq!(s.update(&press(|i| i.back = true), 0.016, &mut ctx), Transition::Stay);
            assert!(s.browser().is_none());
        }
        assert_eq!(order(&s).len(), 5);
    }

    #[test]
    fn long_texts_are_cut() {
        assert_eq!(one_line("\n  oi  \nresto", 10), "oi");
        assert_eq!(one_line("abcdefghij", 6), "abc...");
        assert_eq!(fit(&Mono, "aaaaaaaaaa", 40.0, 100.0), 20.0);
    }

    #[derive(Default)]
    struct Store {
        next: u32,
        live: Vec<TexId>,
        bad: u32,
    }
    impl TextureStore for Store {
        fn load_image(&mut self, _: &std::path::Path, f: crate::gfx::Filter) -> Result<Tex, crate::gfx::GfxError> {
            self.upload_rgba(8, 8, &[], f)
        }
        fn upload_rgba(&mut self, w: u32, h: u32, _: &[u8], _: crate::gfx::Filter) -> Result<Tex, crate::gfx::GfxError> {
            self.next += 1;
            self.live.push(TexId(self.next));
            Ok(Tex { id: TexId(self.next), w: w as f32, h: h as f32 })
        }
        fn release(&mut self, id: TexId) {
            let before = self.live.len();
            self.live.retain(|t| *t != id);
            self.bad += u32::from(self.live.len() == before);
        }
    }

    /// PNG 2×1 RGBA válido.
    const PNG: &[u8] = &[
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 2, 0, 0, 0, 1,
        8, 6, 0, 0, 0, 244, 34, 127, 138, 0, 0, 0, 14, 73, 68, 65, 84, 120, 156, 99, 248, 207, 192, 0,
        66, 255, 1, 15, 249, 3, 253, 133, 17, 153, 118, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ];

    #[test]
    fn thumbs_load_one_per_frame_follow_the_mod_and_are_given_back() {
        let t = Tmp::new("thumbs");
        std::fs::write(t.0.join("mods/B/_polymod_icon.png"), PNG).expect("png");
        std::fs::write(t.0.join("mods/A/pack.png"), "quebrado").expect("png");
        std::fs::write(t.0.join("mods/A/icon.png"), PNG).expect("png");
        assets::clear_listing_cache();
        let mut ctx = MenuContext::new(MenuAudio::silent());
        let mut store = Store::default();
        let mut s = ModsState::detached(ModManager::discover(&t.0));
        s.on_enter(&mut ctx);
        // Ordem C, B, A, global. C não tem imagem; B tem ícone; em A o `pack.png` quebrado cede ao `icon.png`.
        s.sync_thumbs(&mut store, true);
        assert_eq!((s.thumb(0), store.live.len()), (None, 0));
        s.sync_thumbs(&mut store, true);
        assert_eq!(store.live.len(), 1);
        s.sync_thumbs(&mut store, true);
        s.sync_thumbs(&mut store, true);
        assert_eq!(store.live.len(), 2);
        let b = s.thumb(1).expect("miniatura de B");
        assert_eq!((b.w, b.h), (2.0, 1.0));

        let mut out = RenderList::default();
        out.begin(LOGICAL_HD);
        s.render(&ctx, &mut out, &Mono);
        assert!(out.cmds().iter().any(|c| matches!(c, RenderCmd::Quad { tex, .. } if *tex == b.id)));
        // Placeholder com a inicial de "C".
        assert!(out.cmds().iter().any(|c| matches!(c, RenderCmd::Text { start, len, .. } if out.text_of(*start, *len) == "C")));

        // Mudar a prioridade leva a miniatura junto.
        s.update(&press(|i| i.right = true), 0.016, &mut ctx);
        assert_eq!(s.thumb(0), Some(b));
        s.sync_thumbs(&mut store, false);
        s.sync_thumbs(&mut store, false);
        assert_eq!((store.live.len(), store.bad, s.thumb(0)), (0, 0, None));
    }
}
