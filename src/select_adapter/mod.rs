//! Integração do crate `moonz_select` (Character Select + Freeplay do V-Slice) com a engine.
//!
//! ```text
//! main.rs ── SelectScreen::open(..) ── step(dt, ctx, ..) ── SelectStep::{Stay, Exit, Play}
//!               │  EngineVfs (overlay mod → deps → assets, texturas com refcount)
//!               │  KiraPreview em PreviewWorker (thread própria, "latest wins")
//!               │  MqPainter (DrawList → macroquad; aditivo com fallback)
//!               └─ InputPoller (teclado / gamepad[feature] / mouse+toque)
//! ```
//!
//! Com `--features wgpu-backend` há também `SelectScreen::<CpuVfs>::open_cpu`: o mesmo módulo,
//! mas com texturas só na CPU ([`cpu_vfs::CpuVfs`]) e input vindo de fora
//! ([`step_frame`](SelectScreen::step_frame), ex.: [`input::WinitInput`]). Nada do macroquad
//! precisa de janela/contexto nesse caminho.
//!
//! Ciclo de vida: `open` carrega tudo; `close` devolve cada textura ao VFS, para o preview
//! e derruba a thread de áudio. O `main` só mantém a tela viva enquanto ela está visível.

pub mod alias_vfs;
#[cfg(feature = "alt-backend")]
pub mod alt_painter;
pub mod audio;
pub mod backcard;
pub mod catalog;
#[cfg(feature = "wgpu-backend")]
pub mod cpu_vfs;
pub mod input;
pub mod painter;
pub mod rig;
pub mod scores;
mod theme;
pub mod vfs;
#[cfg(feature = "wgpu-backend")]
pub mod wgpu_painter;

use std::path::PathBuf;

use macroquad::prelude::*;
use moonz_select::assets::AssetBank;
use moonz_select::engine::Vfs;
use moonz_select::ids::{CharId, DiffId, SongId, VariationId};
use moonz_select::module::SelectModule;
use moonz_select::state::char_select::CsConfig;
use moonz_select::state::data::{Catalog, Favorites};
use moonz_select::state::event::{Event, Sfx};
use moonz_select::state::input::InputFrame;
use moonz_select::state::machine::{FlowOutcome, Screen};
use moonz_select::state::preview::PreviewWorker;
use moonz_select::view::painter::Painter;
use moonz_select::view::UiAssets;

use self::audio::{EngineClock, KiraPreview, SharedVolume};
use self::catalog::BuildReport;
use self::input::InputPoller;
use self::painter::{make_additive_material, make_multiply_material, MqPainter};
use self::scores::{custom_difficulty, resolve_play, song_pick, SaveScores};
use self::vfs::{EngineVfs, Roots, SoundTable};
use crate::audio::{decode_tolerant, MenuSfx};
use crate::menu::MenuContext;
use crate::play::SongPick;
use crate::session::Session;
use crate::settings::{config_dir, SaveData};
use crate::song::Difficulty;

/// O que a tela pede ao laço principal.
#[derive(Debug, Clone, PartialEq)]
pub enum SelectStep {
    Stay,
    /// Voltou ao menu anterior (Esc no Character Select / Back no Freeplay).
    Exit,
    /// Música escolhida: `dir` = pasta da música (`assets/songs/<id>`).
    /// `pick` = variação (mix) e personagem escolhidos, para o gameplay não voltar aos do chart comum.
    Play { dir: PathBuf, difficulty: Difficulty, pick: SongPick },
}

/// Onde retomar ao voltar do gameplay (V-Slice volta ao Freeplay do mesmo personagem).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Resume {
    /// `CharId::NONE` = o Boyfriend.
    pub ch: CharId,
    pub skin: u8,
}

/// O que o `SelectScreen` precisa do VFS além do contrato do `moonz_select`.
pub trait ScreenVfs: Vfs {
    fn sound_table(&self) -> SoundTable;
    /// Texturas ainda vivas (diagnóstico do `close`).
    fn live_textures(&self) -> usize;
}

impl ScreenVfs for EngineVfs {
    fn sound_table(&self) -> SoundTable {
        EngineVfs::sound_table(self)
    }
    fn live_textures(&self) -> usize {
        self.gfx.live_textures()
    }
}

#[cfg(feature = "wgpu-backend")]
impl ScreenVfs for cpu_vfs::CpuVfs {
    fn sound_table(&self) -> SoundTable {
        cpu_vfs::CpuVfs::sound_table(self)
    }
    fn live_textures(&self) -> usize {
        self.gfx.live_textures()
    }
}

/// `V = EngineVfs` (padrão, macroquad) ou `CpuVfs` (wgpu, sem macroquad).
pub struct SelectScreen<V: ScreenVfs = EngineVfs> {
    vfs: V,
    module: SelectModule,
    favs: Favorites,
    favs_dirty: bool,
    scores: SaveScores,
    input: InputPoller,
    clock: EngineClock,
    worker: PreviewWorker,
    volume: SharedVolume,
    additive: Option<Material>,
    multiply: Option<Material>,
    songs_dir: PathBuf,
    pub report: BuildReport,
    /// Quantos assets caíram em fallback (placeholder/retângulo/texto) na carga.
    pub fallbacks: u32,
    last_choice: Option<Resume>,
    /// Vazia: só repassa a volta para os menus de um mod ([`crate::mod_hub::trip`]).
    passing: bool,
    /// A música confirmada já começou a carregar.
    prepared: bool,
    /// A música confirmada, à espera dos adesivos.
    gate: crate::stickers::Gate<SelectStep>,
    sfx: CsSounds,
    theme: theme::Theme,
}

/// Sons próprios do Character Select do V-Slice (`preload/sounds/CS_*.ogg`). Os que faltarem
/// caem nos efeitos de menu da engine (`confirmMenu`/`cancelMenu`).
#[derive(Default)]
struct CsSounds {
    confirm: Option<kira::sound::static_sound::StaticSoundData>,
    locked: Option<kira::sound::static_sound::StaticSoundData>,
    unlock: Option<kira::sound::static_sound::StaticSoundData>,
}

/// Nomes lógicos (sem extensão) dos sons do Character Select no pacote oficial.
pub const CS_SOUNDS: [&str; 3] = ["CS_confirm", "CS_locked", "CS_unlock"];

impl CsSounds {
    fn load(roots: &Roots) -> (Self, Vec<&'static str>) {
        let mut missing = Vec::new();
        let mut get = |name: &'static str| {
            let d = roots.sound(name).and_then(|p| decode_tolerant(&p).map_err(|e| eprintln!("[select] {}: {e}", p.display())).ok());
            if d.is_none() {
                missing.push(name);
            }
            d
        };
        let s = Self { confirm: get(CS_SOUNDS[0]), locked: get(CS_SOUNDS[1]), unlock: get(CS_SOUNDS[2]) };
        (s, missing)
    }
}

/// Raízes do Select: as do `vfs`, com os mods **ativos** na ordem de prioridade da engine ([`crate::assets::mods`])
/// no lugar de todas as pastas de `mods/`.
pub fn select_roots() -> Roots {
    Roots { mods: crate::assets::mods().mod_roots(), ..Roots::from_cwd() }
}

fn favorites_path() -> PathBuf {
    config_dir().join("favorites.json")
}

fn read_favorites() -> Option<Vec<String>> {
    crate::storage::read(&favorites_path(), |t| serde_json::from_str(t).ok())
}

fn load_favorites(cat: &Catalog) -> Favorites {
    let mut favs = Favorites::with_capacity(cat.songs.len());
    let Some(keys) = read_favorites() else { return favs };
    for k in keys {
        if let Some(s) = cat.songs.iter().find(|s| *s.key == *k) {
            favs.set(s.id, true);
        }
    }
    favs
}

/// Chaves a gravar: as favoritas de `songs` (`(chave, favorita)`, o catálogo) + as de `old` que estão fora dele
/// (música de um mod desativado: volta favorita quando o mod voltar).
fn favorite_keys<'a>(songs: &[(&'a str, bool)], old: &'a [String]) -> Vec<&'a str> {
    let mut keys: Vec<&str> = songs.iter().filter(|(_, fav)| *fav).map(|(k, _)| *k).collect();
    keys.extend(old.iter().map(String::as_str).filter(|k| !songs.iter().any(|(s, _)| s == k)));
    keys
}

fn save_favorites(cat: &Catalog, favs: &Favorites) {
    let path = favorites_path();
    let old = read_favorites().unwrap_or_default();
    let songs: Vec<(&str, bool)> = cat.songs.iter().map(|s| (&*s.key, favs.is_fav(s.id))).collect();
    let keys = favorite_keys(&songs, &old);
    crate::storage::save(&path, &serde_json::to_string(&keys).unwrap_or_default());
}

impl SelectScreen<EngineVfs> {
    /// Carrega assets e catálogo. Precisa da janela aberta (texturas).
    /// `resume`: `Some` pula direto para o Freeplay desse personagem.
    ///
    /// Se a música que acabou foi aberta pelos menus de um mod, a tela nasce vazia e pede para sair no primeiro quadro: a volta é para
    /// eles.
    pub fn open(save: &SaveData, master_volume: f32, resume: Option<Resume>) -> Self {
        if crate::mod_hub::trip::turn_back() {
            return Self::open_core(EngineVfs::new(Roots::default()), Roots::default(), save, master_volume, None, true);
        }
        let roots = select_roots();
        let vfs = EngineVfs::new(roots.clone());
        let mut s = Self::open_core(vfs, roots, save, master_volume, resume, false);
        s.additive = make_additive_material();
        s.multiply = make_multiply_material();
        s
    }

    /// Texturas/fontes vivas do VFS (só leitura): o backend wgpu copia daqui para a GPU.
    #[cfg(feature = "wgpu-backend")]
    pub fn gfx(&self) -> &vfs::Gfx {
        &self.vfs.gfx
    }

    /// Atualiza, desenha (macroquad) e devolve o que a tela pede. `dt` em segundos.
    pub fn step(&mut self, dt: f32, ctx: &mut MenuContext, master_volume: f32) -> SelectStep {
        self.step_with(dt, ctx, master_volume, None)
    }

    /// Como [`step`](Self::step), mas com backend gráfico injetável.
    /// `painter = None` usa o `MqPainter` (câmera virtual + clear, igual ao `step`);
    /// `Some(p)` só entrega o `DrawList` a `p` — câmera, clear e `present` ficam com quem chamou.
    /// O input vem do macroquad (`InputPoller`).
    pub fn step_with(&mut self, dt: f32, ctx: &mut MenuContext, master_volume: f32, painter: Option<&mut dyn Painter>) -> SelectStep {
        if self.passing {
            clear_background(BLACK);
            return SelectStep::Exit;
        }
        let inp = self.input.poll(dt);
        match painter {
            Some(p) => self.step_frame(dt, ctx, master_volume, &inp, p),
            None => {
                let held = self.gate.poll();
                let outcome = if held.is_none() { self.advance(dt, ctx, master_volume, &inp) } else { None };
                // A tela desenha em 1280×720 lógicos; a câmera também converte o clip de texto em pixels.
                let cam = crate::render::virtual_camera(1.0);
                set_camera(&cam);
                clear_background(Color::from_rgba(18, 12, 30, 255));
                let mut p = MqPainter { gfx: &self.vfs.gfx, additive: self.additive.as_ref(), multiply: self.multiply.as_ref(), camera: Some(&cam) };
                self.module.draw(&mut p);
                if crate::stickers::active() {
                    crate::gfx::mq::draw_now(|_, _| {}, |_, _| {});
                }
                self.settle(held, outcome)
            }
        }
    }
}

#[cfg(feature = "wgpu-backend")]
impl SelectScreen<cpu_vfs::CpuVfs> {
    /// Como [`open`](SelectScreen::open), mas sem macroquad: texturas decodificadas na CPU.
    /// Não precisa de janela. O input entra por [`step_frame`](Self::step_frame).
    pub fn open_cpu(save: &SaveData, master_volume: f32, resume: Option<Resume>) -> Self {
        let roots = select_roots();
        let vfs = cpu_vfs::CpuVfs::new(roots.clone());
        Self::open_core(vfs, roots, save, master_volume, resume, false)
    }

    /// Texturas na CPU (só leitura).
    pub fn cpu_gfx(&self) -> &cpu_vfs::CpuGfx {
        &self.vfs.gfx
    }

    /// Texturas na CPU (o `WgpuPainter` sobe e solta os pixels).
    pub fn cpu_gfx_mut(&mut self) -> &mut cpu_vfs::CpuGfx {
        &mut self.vfs.gfx
    }

    /// Fonte que o `UiAssets` achou (`fonts/vcr.ttf`), se achou.
    pub fn font_path(&self) -> Option<&std::path::Path> {
        self.vfs.font_path.as_deref()
    }
}

impl<V: ScreenVfs> SelectScreen<V> {
    fn open_core(mut vfs: V, roots: Roots, save: &SaveData, master_volume: f32, resume: Option<Resume>, passing: bool) -> Self {
        let scope = (!passing).then(|| {
            crate::preload::begin("select", &[]);
            crate::preload::scope("select")
        });
        let (sfx, sfx_missing) = CsSounds::load(&roots);
        let songs_dir = if passing { PathBuf::new() } else { crate::assets::songs_dir() };
        let mut bank = AssetBank::new(&mut vfs);
        let ui = UiAssets::load(&mut bank, &mut vfs);
        let (mut cat, report) = catalog::build(&mut bank, &mut vfs, &roots, &songs_dir);
        catalog::dress(&mut cat, &roots, &mut bank, &mut vfs, &ui);
        let fallbacks = bank.fallbacks_used();
        if scope.is_some() {
            drop(scope);
            crate::preload::end();
            Self::report_load(&cat, &report, &ui, &sfx_missing, &songs_dir, fallbacks);
        }

        let last = Session::load();
        let diff = |name: &str| (0..cat.diff_names.len()).find(|i| *cat.diff_names[*i] == *name).map(|i| DiffId(i as u32));
        let pref_diff = diff(&last.difficulty).or_else(|| diff("normal")).unwrap_or(DiffId(0));
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0x9E37_79B9, |d| (d.as_nanos() as u32) | 1);
        let favs = load_favorites(&cat);
        let mut scores = SaveScores::default();
        scores.rebuild(&cat, save);

        let clock = EngineClock::new();
        let volume = SharedVolume::new(master_volume);
        let worker = PreviewWorker::spawn(KiraPreview::new(vfs.sound_table(), volume.clone(), clock));
        // Sem personagem (a música veio da linha de comando): o Freeplay do Boyfriend, onde quer que os mods o ponham na lista.
        let resume = resume.map(|r| match r.ch == CharId::NONE {
            true => Resume { ch: CharId(cat.chars.iter().position(|c| &*c.key == "bf").unwrap_or(0) as _), ..r },
            false => r,
        });
        let known = cat.chars.iter().position(|c| *c.key == *last.character).map_or(CharId::NONE, |i| CharId(i as _));
        let remembered = resume.map_or(known, |r| r.ch);
        let song = cat.songs.iter().find(|s| *s.key == *last.song).map_or(SongId::NONE, |s| s.id);
        let mut module = SelectModule::new(bank, ui, cat, remembered, pref_diff, CsConfig::default(), seed);
        module.flow.fp.remember(song, last.filter);

        let mut s = Self {
            vfs,
            module,
            favs,
            favs_dirty: false,
            scores,
            input: InputPoller::new(),
            clock,
            worker,
            volume,
            additive: None,
            multiply: None,
            songs_dir,
            report,
            fallbacks,
            last_choice: resume,
            passing,
            prepared: false,
            gate: Default::default(),
            sfx,
            theme: if passing { theme::Theme::none() } else { theme::Theme::find(&roots) },
        };
        if let Some(r) = resume {
            s.module.resume_freeplay(r.ch, r.skin, &s.scores, &mut s.favs, &mut s.worker, &s.clock);
        }
        s
    }

    /// Diagnóstico mínimo de primeira subida.
    fn report_load(cat: &Catalog, report: &BuildReport, ui: &UiAssets, sfx_missing: &[&str], songs_dir: &std::path::Path, fallbacks: u32) {
        eprintln!(
            "[select] catálogo: {} personagem(ns), {} música(s), {} entrada(s); {} asset(s) em fallback",
            report.characters, report.songs, report.entries, fallbacks
        );
        if ui.font_fallback {
            eprintln!("[select] fonts/vcr.ttf ausente em todas as raízes: usando a fonte embutida");
        }
        let gf_count = cat.chars.iter().filter(|c| c.gf.is_some() || c.gf_rig.is_some()).count();
        if gf_count < cat.chars.len() {
            eprintln!("[select] {} de {} personagem(ns) sem GF no Character Select (charSelect.gf ausente ou atlas não encontrado)", cat.chars.len() - gf_count, cat.chars.len());
        }
        if cat.songs.is_empty() {
            eprintln!(
                "[select] AVISO: catálogo vazio: nenhuma música com chart em {} (só a cápsula Random aparece)",
                songs_dir.display()
            );
        }
        if cat.chars.is_empty() {
            eprintln!("[select] AVISO: nenhum personagem jogável registrado; o grid ficará vazio");
        }
        if report.used_builtin_player {
            eprintln!("[select] sem data/players/*.json: usando o personagem 'bf' embutido");
        }
        for s in &report.songs_without_metadata {
            eprintln!("[select] '{s}' sem metadata: título, BPM e ícone vêm da semana ou do chart, se houver");
        }
        for s in &report.songs_skipped {
            let dir = crate::assets::find_song_dir(songs_dir, s);
            eprintln!("[select] WARN música=\"{s}\" falta=\"chart\" procurado=\"{}\" ação=\"fora do Freeplay\"", crate::song::chart_places(&dir));
        }
        for c in &report.chars_forced_show_all {
            eprintln!("[select] '{c}' não via nenhuma música: passa a mostrar todas");
        }
        for k in &report.styles_missing {
            eprintln!("[select] estilo '{k}' sem data/ui/freeplay/styles/{k}.json: usando os valores do estilo bf");
        }
        if !sfx_missing.is_empty() {
            eprintln!("[select] sons ausentes ({}): usando confirmMenu/cancelMenu no lugar", sfx_missing.join(", "));
        }
        if fallbacks > 0 {
            eprintln!(
                "[select] {fallbacks} asset(s) visuais ausentes (charSelect/*, freeplay/*, fonts/vcr.ttf): a tela usa retângulos/texto no lugar. \
                 Coloque o funkin.assets do V-Slice em dependencies/<nome>/ (ou copie preload/images/{{charSelect,freeplay}} para assets/preload/images/)."
            );
        }
    }

    pub fn last_choice(&self) -> Option<Resume> {
        self.last_choice
    }

    /// Grava o que está escolhido, para a próxima vez que o Select abrir.
    fn save_session(&self) {
        let (cat, fp) = (&self.module.cat, &self.module.flow.fp);
        let old = Session::load();
        // Quem só passou pelo Character Select não escolheu música: fica a de antes.
        let character = cat.chars.get(fp.character.idx()).map_or_else(|| old.character.clone(), |c| c.key.to_string());
        let song = cat.songs.get(fp.remembered().idx()).map(|s| s.key.to_string()).unwrap_or_default();
        let now = Session { character, skin: fp.skin, song, difficulty: cat.diff_name(fp.pref_diff).to_owned(), filter: Some(fp.filter), ..old.clone() };
        now.save(&old);
    }

    pub fn catalog(&self) -> &Catalog {
        &self.module.cat
    }

    /// Suspende a tela enquanto outro processo (o jogo) usa o áudio e a janela: para o preview.
    /// Catálogo, texturas e fonte continuam carregados (nada é reconstruído).
    pub fn suspend(&mut self) {
        if std::mem::take(&mut self.favs_dirty) {
            save_favorites(&self.module.cat, &self.favs);
        }
        self.save_session();
        moonz_select::engine::AudioPreview::stop(&mut self.worker, 0.0);
    }

    /// Retoma depois do jogo, sem recarregar: refaz os recordes com o `SaveData` atual (o jogo pode ter
    /// gravado) e volta ao Freeplay do mesmo personagem, como o `open(.., resume)` fazia.
    pub fn resume(&mut self, save: &SaveData) {
        self.scores.rebuild(&self.module.cat, save);
        if let Some(r) = self.last_choice {
            self.module.resume_freeplay(r.ch, r.skin, &self.scores, &mut self.favs, &mut self.worker, &self.clock);
        }
    }

    /// Atualiza com um `InputFrame` pronto (ex.: [`input::WinitInput`]) e entrega o `DrawList`
    /// a `painter`. Não lê input do macroquad nem desenha nele.
    pub fn step_frame(&mut self, dt: f32, ctx: &mut MenuContext, master_volume: f32, inp: &InputFrame, painter: &mut dyn Painter) -> SelectStep {
        let held = self.gate.poll();
        let outcome = if held.is_none() { self.advance(dt, ctx, master_volume, inp) } else { None };
        self.module.draw(painter);
        self.settle(held, outcome)
    }

    /// O pedido deste quadro. Uma música espera os adesivos cobrirem a tela, que fica parada; `held` é o que já esperava.
    fn settle(&mut self, held: Option<Option<SelectStep>>, outcome: Option<FlowOutcome>) -> SelectStep {
        if let Some(go) = held {
            return go.unwrap_or(SelectStep::Stay);
        }
        match self.resolve(outcome) {
            SelectStep::Play { dir, difficulty, pick } => {
                crate::stickers::about_dir(&dir, &pick);
                self.gate.hold(SelectStep::Play { dir, difficulty, pick }).unwrap_or(SelectStep::Stay)
            }
            step => step,
        }
    }

    fn advance(&mut self, dt: f32, ctx: &mut MenuContext, master_volume: f32, inp: &InputFrame) -> Option<FlowOutcome> {
        self.volume.set(master_volume);
        let screen_before = self.module.flow.screen;
        let outcome = self.module.update(dt, inp, &self.scores, &mut self.favs, &mut self.worker, &self.clock);
        self.dispatch_events(ctx, screen_before);
        let leaving = matches!(outcome, Some(FlowOutcome::Exit));
        self.theme.update(self.module.flow.screen == Screen::CharSelect && !leaving, &mut ctx.audio);
        if leaving {
            ctx.audio.resume_music();
        }
        self.prepare_choice();
        outcome
    }

    /// Na confirmação, adianta a carga da música: a animação (1 s ou mais) esconde a espera.
    fn prepare_choice(&mut self) {
        let chosen = self.module.flow.fp.confirming().filter(|_| self.module.flow.screen == Screen::Freeplay);
        let Some((song, variation, diff)) = chosen else {
            self.prepared = false;
            return;
        };
        if !std::mem::replace(&mut self.prepared, true)
            && let Some((dir, difficulty, pick)) = self.play_choice(song, variation, diff, self.module.flow.fp.character)
        {
            crate::play::prepare(&dir, Some(difficulty.as_str()), &pick);
        }
    }

    /// Pasta, dificuldade e escolha para o gameplay.
    fn play_choice(&self, song: SongId, variation: VariationId, diff: DiffId, ch: CharId) -> Option<(PathBuf, Difficulty, SongPick)> {
        let cat = &self.module.cat;
        let (key, difficulty) = resolve_play(cat, song, variation, diff)?;
        let mut pick = song_pick(cat, &self.report.players, variation, ch);
        pick.difficulty = custom_difficulty(cat, diff);
        Some((crate::assets::find_song_dir(&self.songs_dir, &key), difficulty, pick))
    }

    fn resolve(&mut self, outcome: Option<FlowOutcome>) -> SelectStep {
        match outcome {
            None => SelectStep::Stay,
            Some(FlowOutcome::Exit) => SelectStep::Exit,
            Some(FlowOutcome::Play { song, variation, diff, ch, skin }) => {
                self.last_choice = Some(Resume { ch, skin });
                crate::mod_hub::trip::forget();
                match self.play_choice(song, variation, diff, ch) {
                    Some((dir, difficulty, pick)) => SelectStep::Play { dir, difficulty, pick },
                    None => {
                        eprintln!("[select] música/dificuldade inválida no resultado ({song:?}, {diff:?}); voltando");
                        SelectStep::Exit
                    }
                }
            }
        }
    }

    /// Eventos de UI do módulo -> `MenuAudio` da engine.
    /// `screen`: tela em que o evento nasceu (o confirm do Character Select usa `CS_confirm`,
    /// o do Freeplay usa `confirmMenu`, como no V-Slice).
    fn dispatch_events(&mut self, ctx: &mut MenuContext, screen: Screen) {
        let mut any = false;
        let play = |ctx: &mut MenuContext, data: &Option<kira::sound::static_sound::StaticSoundData>, fallback: MenuSfx| match data {
            Some(d) => {
                ctx.audio.play_data(d.clone());
            }
            None => ctx.audio.play(fallback),
        };
        for ev in self.module.events().iter() {
            any = true;
            match ev {
                Event::Sfx(Sfx::Scroll) => ctx.audio.play(MenuSfx::Scroll),
                Event::Sfx(Sfx::Confirm) if screen == Screen::CharSelect => play(ctx, &self.sfx.confirm, MenuSfx::Confirm),
                Event::Sfx(Sfx::Confirm) => ctx.audio.play(MenuSfx::Confirm),
                Event::Sfx(Sfx::Unlock) => play(ctx, &self.sfx.unlock, MenuSfx::Confirm),
                Event::Sfx(Sfx::Locked) => play(ctx, &self.sfx.locked, MenuSfx::Cancel),
                Event::Sfx(Sfx::Cancel) => ctx.audio.play(MenuSfx::Cancel),
                Event::PauseMenuMusic => ctx.audio.pause_music(),
                // A caminho do Character Select, quem toca é a música dele.
                Event::ResumeMenuMusic if self.theme.is_known() && self.heads_to_char_select() => {}
                Event::ResumeMenuMusic => ctx.audio.resume_music(),
                Event::MusicDuck { pitch, volume, pitch_secs, volume_secs } => ctx.audio.duck_music(pitch, volume, pitch_secs, volume_secs),
                Event::MusicRestore { secs } => ctx.audio.restore_music(secs),
                Event::Haptic(_) | Event::None => {}
            }
        }
        if any {
            self.module.clear_events();
        }
        // Favoritos mudam raramente: marca sujo comparando o bitset só quando há evento de UI.
        self.favs_dirty |= any;
    }

    fn heads_to_char_select(&self) -> bool {
        use moonz_select::state::freeplay::{FpExit, FpPhase};
        let flow = &self.module.flow;
        flow.screen == Screen::CharSelect || matches!(flow.fp.phase, FpPhase::Exiting { to: FpExit::CharSelect, .. })
    }

    /// Fecha a tela: para o preview, devolve todas as texturas ao VFS e grava os favoritos.
    pub fn close(mut self, ctx: &mut MenuContext) {
        if self.passing {
            // Nada foi escolhido nem mudado nela.
            return self.module.unload(&mut self.vfs, &self.scores, &mut self.favs, &mut self.worker, &self.clock);
        }
        self.save_session();
        self.module.unload(&mut self.vfs, &self.scores, &mut self.favs, &mut self.worker, &self.clock);
        if self.favs_dirty {
            save_favorites(&self.module.cat, &self.favs);
        }
        self.theme.stop(&mut ctx.audio);
        ctx.audio.restore_music(0.0);
        // `worker` derruba a thread (e o AudioManager do preview) no Drop.
        let live = self.vfs.live_textures();
        if live > 0 {
            eprintln!("[select] AVISO: {live} textura(s) ainda vivas após o unload");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::favorite_keys;

    #[test]
    fn favorites_of_disabled_mods_survive() {
        let old = ["base".to_string(), "do-mod".to_string()];
        // "base" deixou de ser favorita; "do-mod" saiu do catálogo porque o mod foi desativado.
        assert_eq!(favorite_keys(&[("base", false), ("nova", true)], &old), ["nova", "do-mod"]);
    }
}
