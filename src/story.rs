//! Story Mode no estilo do `StoryMenuState` do FNF v0.8.
//!
//! - Semanas lidas de `data/levels/<id>.json` (nome, título, cor de fundo,
//!   músicas e personagens do menu em `storymenu/props/*`).
//! - Esquerda/Direita trocam a dificuldade, Cima/Baixo a semana, Enter joga a
//!   semana inteira em sequência ([`Transition::StartWeek`]); a pontuação
//!   somada vira o recorde da semana ([`crate::settings::SaveData`]).
//! - Músicas sem pasta em `assets/songs/` são puladas (aparecem em cinza);
//!   semana sem nenhuma música fica trancada. Qualquer imagem ausente cai em
//!   texto do Alphabet ou retângulos.
//! - Q e E trocam o personagem, só nas semanas em que o mod oferece mais de um ([`crate::story_mix`]).

use crate::assets;
use crate::audio::MenuSfx;
use crate::gfx::{RenderList, Tex, TextMetrics, TextureStore};
use crate::menu::{c32, text_outlined, wrap_index, MenuContext, MenuInput, Transition};
use crate::render::{VIRTUAL_H, VIRTUAL_W};
use crate::settings::SaveData;
use crate::song::{week_sort_key, Difficulty};
use crate::scene::Ease;
use crate::story_mix::{self, Badge, WeekPlayers};
use crate::sparrow::{load_tex, try_load_sparrow_2d, Sprite2D};
use macroquad::prelude::*;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// Processo filho do host wgpu: joga esta semana (id de `data/levels`) direto, sem abrir o menu.
pub const STORY_WEEK_ENV: &str = "MOONLUA_STORY_WEEK";
/// Dificuldade da semana de [`STORY_WEEK_ENV`] (`easy`/`normal`/`hard`; padrão `normal`).
pub const STORY_DIFFICULTY_ENV: &str = "MOONLUA_STORY_DIFFICULTY";

/// Monta a semana `week_id` a partir das semanas carregadas (só músicas existentes). `None` se não existir
/// ou não tiver nenhuma música em disco.
pub fn story_run_for(weeks: &[WeekEntry], week_id: &str, difficulty: Difficulty) -> Option<StoryRun> {
    let w = weeks.iter().flat_map(|w| std::iter::once(w).chain(&w.mixes)).find(|w| w.week.id == week_id)?;
    story_mix::choose(&w.playable_songs(), w.variation.as_deref());
    StoryRun::new(w.week.id.clone(), w.playable_songs(), difficulty)
}

/// Tempo entre Enter e o começo da semana (o BF faz a pose de confirm).
pub const STORY_CONFIRM_DELAY: f32 = 1.0;
const BAND_Y: f32 = 56.0;
const BAND_H: f32 = 400.0;
const TITLE_Y: f32 = 480.0;
/// Avanço mínimo de uma semana para a próxima na lista de títulos.
const TITLE_GAP: f32 = 120.0;
/// Folga mínima entre o fim de um título e o começo do próximo (o da Weekend 1 tem 204 px, mais que o avanço).
const TITLE_SPACING: f32 = 28.0;
/// Daqui para baixo fica a linha de ajuda: título que começa aí não aparece, e some aos poucos ao chegar perto.
const TITLE_FADE_END: f32 = VIRTUAL_H - TITLE_SPACING;
const TITLE_FADE: f32 = 40.0;
const DEFAULT_BG: Color = Color::new(249.0 / 255.0, 207.0 / 255.0, 81.0 / 255.0, 1.0);

#[derive(Debug, Clone, PartialEq)]
pub struct PropAnim {
    pub name: String,
    pub prefix: String,
    pub indices: Vec<u32>,
    pub fps: f32,
}

/// Personagem do menu (`props` do JSON da semana).
#[derive(Debug, Clone, PartialEq)]
pub struct PropData {
    pub asset: String,
    pub scale: f32,
    pub offsets: Vec2,
    pub anims: Vec<PropAnim>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StoryWeek {
    pub id: String,
    pub name: String,
    pub title_asset: Option<String>,
    pub background: Color,
    pub songs: Vec<String>,
    pub props: Vec<PropData>,
    /// Com quem ela pode ser jogada, se o mod deixa escolher.
    pub players: WeekPlayers,
}

/// `"#F9CF51"` / `"F9CF51"` / `"#FFF9CF51"` (ARGB) -> cor.
pub fn parse_hex_color(s: &str) -> Option<Color> {
    let h = s.trim().trim_start_matches('#').trim_start_matches("0x");
    let v = u32::from_str_radix(h, 16).ok()?;
    match h.len() {
        6 => Some(Color::from_rgba((v >> 16) as u8, (v >> 8) as u8, v as u8, 255)),
        8 => Some(Color::from_rgba((v >> 16) as u8, (v >> 8) as u8, v as u8, (v >> 24) as u8)),
        _ => None,
    }
}

pub fn parse_story_week(id: &str, text: &str) -> Option<StoryWeek> {
    story_week_from_value(id, &crate::json::from_str(text.trim_start_matches('\u{feff}')).ok()?)
}

/// Os personagens da faixa (`props`).
pub(crate) fn parse_props(v: &serde_json::Value) -> Vec<PropData> {
    let num = |x: &serde_json::Value| x.as_f64().map(|f| f as f32);
    v
        .get("props")
        .and_then(|p| p.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|p| {
                    let asset = p.get("assetPath")?.as_str()?.to_string();
                    let offsets = p
                        .get("offsets")
                        .and_then(|o| o.as_array())
                        .map(|o| vec2(o.first().and_then(num).unwrap_or(0.0), o.get(1).and_then(num).unwrap_or(0.0)))
                        .unwrap_or_default();
                    let anims = p
                        .get("animations")
                        .and_then(|a| a.as_array())
                        .map(|a| {
                            a.iter()
                                .filter_map(|an| {
                                    Some(PropAnim {
                                        name: an.get("name")?.as_str()?.to_string(),
                                        prefix: an.get("prefix")?.as_str()?.to_string(),
                                        indices: an
                                            .get("frameIndices")
                                            .and_then(|i| i.as_array())
                                            .map(|i| i.iter().filter_map(|n| n.as_u64().map(|n| n as u32)).collect())
                                            .unwrap_or_default(),
                                        fps: an.get("frameRate").and_then(num).unwrap_or(24.0),
                                    })
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    Some(PropData { asset, scale: p.get("scale").and_then(num).unwrap_or(1.0), offsets, anims })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn story_week_from_value(id: &str, v: &serde_json::Value) -> Option<StoryWeek> {
    let songs: Vec<String> =
        v.get("songs")?.as_array()?.iter().filter_map(|s| s.as_str().map(str::to_lowercase)).collect();
    let str_of = |k: &str| v.get(k).and_then(|x| x.as_str()).map(str::to_string);
    let props = parse_props(v);
    Some(StoryWeek {
        id: id.to_string(),
        name: str_of("name").unwrap_or_else(|| id.to_uppercase()),
        title_asset: str_of("titleAsset"),
        background: str_of("background").as_deref().and_then(parse_hex_color).unwrap_or(DEFAULT_BG),
        songs,
        props,
        players: WeekPlayers::default(),
    })
}

/// Todas as semanas de `levels_dir`, na ordem do FNF (tutorial, week1...).
pub fn load_story_weeks(levels_dir: &Path) -> Vec<StoryWeek> {
    let Ok(rd) = std::fs::read_dir(levels_dir) else { return Vec::new() };
    let mut weeks: Vec<StoryWeek> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .filter_map(|p| {
            let id = p.file_stem()?.to_string_lossy().into_owned();
            let w = parse_story_week(&id, &crate::assets::read_text(&p).ok()?);
            if w.is_none() {
                eprintln!("[story] semana inválida: {}", p.display());
            }
            w
        })
        .filter(|w| !w.songs.is_empty())
        .collect();
    weeks.sort_by_key(|w| week_sort_key(&w.id));
    weeks
}

/// Semanas de várias pastas `data/levels` (mods primeiro: o primeiro vence no mesmo id), já ordenadas.
pub fn load_story_weeks_in(levels_dirs: &[PathBuf]) -> Vec<StoryWeek> {
    let mut seen = std::collections::HashSet::new();
    let mut weeks: Vec<StoryWeek> =
        levels_dirs.iter().flat_map(|d| load_story_weeks(d)).filter(|w| seen.insert(w.id.clone())).collect();
    weeks.sort_by_key(|w| week_sort_key(&w.id));
    weeks
}

/// Semanas em uso ([`crate::assets::levels`]: mods, `assets/` e as expostas de `dependencies/`), já ordenadas.
pub fn active_story_weeks() -> Vec<StoryWeek> {
    let levels = assets::levels();
    let mut weeks: Vec<StoryWeek> = levels
        .iter()
        .filter_map(|(id, v)| {
            let w = story_week_from_value(id, v);
            if w.is_none() {
                eprintln!("[story] semana inválida: {id}");
            }
            w
        })
        .filter(|w| !w.songs.is_empty())
        .collect();
    story_mix::attach(&mut weeks);
    weeks.sort_by_key(|w| week_sort_key(&w.id));
    crate::week_order::arrange(&mut weeks, &levels, |w| &w.id);
    weeks
}

/// Topo de cada título, relativo ao da primeira semana: avança pela altura da imagem, nunca menos que [`TITLE_GAP`].
fn title_tops(titles: &[Option<Tex>]) -> Vec<f32> {
    titles
        .iter()
        .scan(0.0, |next, tex| {
            let top = *next;
            *next += tex.map_or(TITLE_GAP, |t| (t.h + TITLE_SPACING).max(TITLE_GAP));
            Some(top)
        })
        .collect()
}

/// Topo na posição fracionária `at` da lista (entre duas semanas durante a rolagem).
fn title_scroll(tops: &[f32], at: f32) -> f32 {
    let at = at.max(0.0);
    let i = at as usize;
    let Some(&a) = tops.get(i).or(tops.last()) else { return 0.0 };
    let b = tops.get(i + 1).copied().unwrap_or(a);
    a + (b - a) * at.fract()
}

/// `"philly-nice"` -> `"PHILLY NICE"`.
fn track_label(name: &str) -> String {
    name.split(['-', '_', ' ']).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ").to_uppercase()
}

/// Semana + o que existe em disco.
#[derive(Debug, Clone)]
pub struct WeekEntry {
    pub week: StoryWeek,
    /// Pasta de cada música (`None` = não existe em `assets/songs/`).
    pub song_dirs: Vec<Option<PathBuf>>,
    pub track_labels: Vec<String>,
    /// Em que variação as músicas tocam. `None` = a comum.
    pub variation: Option<String>,
    /// A mesma semana com cada personagem que o mod oferece, o da música comum primeiro. Vazia = não há escolha.
    pub mixes: Vec<WeekEntry>,
}

impl WeekEntry {
    pub fn new(week: StoryWeek, songs_dir: &Path) -> Self {
        let song_dirs: Vec<Option<PathBuf>> = week
            .songs
            .iter()
            .map(|s| Some(crate::assets::find_song_dir(songs_dir, s)).filter(|p| p.is_dir()))
            .collect();
        let track_labels: Vec<String> = week.songs.iter().map(|s| track_label(s)).collect();
        let mixes = week.players.all.iter().map(|p| Self::mix(&week, p, &song_dirs, &track_labels)).collect();
        Self { week, song_dirs, track_labels, variation: None, mixes }
    }

    /// A semana `week` jogada por `p`: a música que ele não tem fica trancada no lugar dela.
    fn mix(week: &StoryWeek, p: &story_mix::WeekPlayer, dirs: &[Option<PathBuf>], labels: &[String]) -> Self {
        let own = |i: usize| p.songs.contains(&week.songs[i]);
        let label = |i: usize| {
            let Some(v) = p.variation.as_deref() else { return labels[i].clone() };
            if !own(i) {
                return "LOCKED".to_owned();
            }
            let [name, common] = [Some(v), None].map(|v| story_mix::song_name(&week.songs[i], v));
            match name.filter(|n| Some(n) != common.as_ref()) {
                Some(n) => n.to_uppercase(),
                None => format!("{} ({} MIX)", labels[i], p.label.to_uppercase()),
            }
        };
        let id = p.variation.as_ref().map_or_else(|| week.id.clone(), |v| format!("{}{}", week.id, v.to_lowercase()));
        Self {
            song_dirs: (0..dirs.len()).map(|i| dirs[i].clone().filter(|_| own(i))).collect(),
            track_labels: (0..dirs.len()).map(label).collect(),
            variation: p.variation.clone(),
            mixes: Vec::new(),
            week: StoryWeek {
                id,
                name: p.level_name.clone().unwrap_or_else(|| week.name.clone()),
                title_asset: p.title.as_ref().map_or_else(|| week.title_asset.clone(), |t| Some(t.asset.clone())),
                background: p.color.unwrap_or(week.background),
                songs: week.songs.clone(),
                props: p.props.clone(),
                players: WeekPlayers::default(),
            },
        }
    }

    pub fn playable_songs(&self) -> Vec<PathBuf> {
        self.song_dirs.iter().flatten().cloned().collect()
    }

    pub fn is_locked(&self) -> bool {
        self.song_dirs.iter().all(Option::is_none)
    }
}

struct Prop {
    data: PropData,
    sprite: Option<Sprite2D>,
    dance_left: bool,
}

impl Prop {
    fn has(&self, name: &str) -> bool {
        self.sprite.as_ref().is_some_and(|s| s.player.has(name))
    }

    fn dance(&mut self) {
        let left = self.dance_left;
        let Some(sp) = self.sprite.as_mut() else { return };
        if sp.player.current() == Some("confirm") {
            return;
        }
        if sp.player.has("danceLeft") {
            self.dance_left = !left;
            sp.play(if left { "danceLeft" } else { "danceRight" }, true);
        } else {
            sp.play("idle", true);
        }
    }
}

/// O que a escolha de personagem mostra.
struct Chooser {
    /// Folha das setas, com os quadros parado e apertado.
    arrows: Option<(Sprite2D, [usize; 2])>,
    /// A placa com o nome de cada um.
    tags: Vec<Option<Tex>>,
}

/// Onde a escolha fica, contado das setas de dificuldade como nos mods: a esquerda 100 px abaixo da de lá, a direita 30 px para dentro, e a
/// placa 381 px antes dela.
const CHOOSER_ARROWS: [f32; 2] = [868.0, 1200.0];
const CHOOSER_Y: f32 = 576.0;
const TAG_AT: Vec2 = Vec2::new(819.0, 534.0);
/// A placa nova desce estes pixels, neste tempo.
const TAG_DROP: f32 = 20.0;
const TAG_SECS: f32 = 0.07;
/// Tempo em que a cor da faixa muda.
const TINT_SECS: f32 = 1.0;

pub struct StoryMenuState {
    pub weeks: Vec<WeekEntry>,
    pub selected: usize,
    pub difficulty: Difficulty,
    songs_dir: PathBuf,
    lerp_selected: f32,
    titles: Vec<Option<Tex>>,
    /// Ver [`title_tops`]; calculado uma vez, junto com `titles`.
    title_tops: Vec<f32>,
    /// Os títulos com cada personagem ([`WeekEntry::mixes`]).
    mix_titles: Vec<Vec<Option<Tex>>>,
    /// O personagem escolhido na semana em foco.
    pub mix: usize,
    choosers: Vec<Option<Chooser>>,
    /// Seta apertada (-1/+1) e quanto falta para ela voltar.
    mix_flash: (i32, f32),
    /// Segundos desde a última troca de personagem, e a cor que a faixa tinha.
    mix_time: f32,
    old_color: Color,
    /// A semana com o nome do mix que está tocando, e como ela se chama.
    worn: Option<(usize, String, String)>,
    /// Por semana, e nela por personagem (sem escolha, uma lista só).
    props: Vec<Vec<Vec<Prop>>>,
    difficulties: [Option<Tex>; 3],
    arrows: Option<Sprite2D>,
    /// Quadros de leftIdle, leftConfirm, rightIdle, rightConfirm.
    arrow_frames: [Option<usize>; 4],
    lock: Option<Tex>,
    /// Segundos restantes até começar a semana.
    confirming: Option<f32>,
    /// A semana confirmada, à espera dos adesivos.
    gate: crate::stickers::Gate<Transition>,
    /// Pontuação mostrada (sobe aos poucos, como no FNF).
    shown_score: f64,
    score_text: String,
    score_shown_int: Option<i64>,
    /// Destaque da seta de dificuldade (-1/+1) e tempo restante.
    arrow_flash: (i32, f32),
    message: Option<(&'static str, f32)>,
    time: f32,
}

impl StoryMenuState {
    /// Sem texturas (testes).
    pub fn new(weeks: Vec<StoryWeek>, songs_dir: PathBuf) -> Self {
        let weeks: Vec<WeekEntry> = weeks.into_iter().map(|w| WeekEntry::new(w, &songs_dir)).collect();
        let n = weeks.len();
        let props_of = |w: &WeekEntry| w.week.props.iter().map(|d| Prop { data: d.clone(), sprite: None, dance_left: false }).collect::<Vec<_>>();
        let props = weeks.iter().map(|w| if w.mixes.is_empty() { vec![props_of(w)] } else { w.mixes.iter().map(props_of).collect() }).collect();
        let mix_titles = weeks.iter().map(|w| vec![None; w.mixes.len()]).collect();
        let choosers = weeks.iter().map(|w| (!w.mixes.is_empty()).then(|| Chooser { arrows: None, tags: vec![None; w.mixes.len()] })).collect();
        Self {
            weeks,
            selected: 0,
            difficulty: Difficulty::Normal,
            songs_dir,
            lerp_selected: 0.0,
            titles: vec![None; n],
            title_tops: title_tops(&vec![None; n]),
            mix_titles,
            mix: 0,
            choosers,
            mix_flash: (0, 0.0),
            mix_time: f32::MAX,
            old_color: DEFAULT_BG,
            worn: None,
            props,
            difficulties: [None, None, None],
            arrows: None,
            arrow_frames: [None; 4],
            lock: None,
            confirming: None,
            gate: Default::default(),
            shown_score: 0.0,
            score_text: String::new(),
            score_shown_int: None,
            arrow_flash: (0, 0.0),
            message: None,
            time: 0.0,
        }
    }

    /// Lê `data/levels` e carrega as imagens no painter macroquad da thread. Precisa da janela.
    pub fn load(songs_dir: PathBuf) -> Self {
        let dir = songs_dir.clone();
        crate::gfx::mq::with_global(|p| Self::load_with(p, songs_dir)).unwrap_or_else(|| Self::new(Vec::new(), dir))
    }

    /// Lê `data/levels` e carrega as imagens no `store` do contrato (Story tem paridade total).
    pub fn load_with(store: &mut dyn TextureStore, songs_dir: PathBuf) -> Self {
        let weeks = active_story_weeks();
        let mut s = Self::new(weeks, songs_dir);
        let mut image = |name: &str| {
            assets::find_image(name).and_then(|p| load_tex(store, &p).map_err(|e| eprintln!("[story] {e}")).ok())
        };
        s.titles = s
            .weeks
            .iter()
            .map(|w| image(w.week.title_asset.as_deref().unwrap_or(&format!("storymenu/titles/{}", w.week.id))))
            .collect();
        s.title_tops = title_tops(&s.titles);
        s.mix_titles = s.weeks.iter().zip(&s.titles).map(|(w, common)| {
            // Quem não tem um título próprio usa o da semana.
            w.mixes.iter().map(|m| if m.week.title_asset == w.week.title_asset { *common } else { m.week.title_asset.as_deref().and_then(&mut image) }).collect()
        }).collect();
        for (w, c) in s.weeks.iter().zip(&mut s.choosers) {
            let Some(c) = c else { continue };
            c.tags = w.week.players.all.iter().map(|p| p.nametag.as_ref().and_then(|t| image(&t.asset))).collect();
        }
        s.difficulties = Difficulty::ALL.map(|d| image(&format!("storymenu/difficulties/{}", d.as_str())));
        s.lock = image("storymenu/ui/lock");
        s.arrows = {
            let (png, xml) = assets::find_sparrow("storymenu/ui/arrows");
            try_load_sparrow_2d(store, png, xml)
        };
        if let Some(a) = &s.arrows {
            s.arrow_frames =
                ["leftIdle", "leftConfirm", "rightIdle", "rightConfirm"].map(|n| a.atlas.frames_with_prefix(n).first().copied());
        }
        for (w, c) in s.weeks.iter().zip(&mut s.choosers) {
            let (Some(c), Some(a)) = (c, &w.week.players.arrows) else { continue };
            let (png, xml) = assets::find_sparrow(&a.asset);
            c.arrows = try_load_sparrow_2d(store, png, xml).and_then(|sp| {
                let first = |n: &str| sp.atlas.frames_with_prefix(n).first().copied();
                let frames = [first(&a.idle)?, first(&a.press).or(first(&a.idle))?];
                Some((sp, frames))
            });
        }
        // Sprites compartilhados entre semanas (bf/gf aparecem em todas).
        let mut cache: HashMap<String, Option<Sprite2D>> = HashMap::new();
        for props in &mut s.props {
            for prop in props.iter_mut().flatten() {
                let base = cache
                    .entry(prop.data.asset.clone())
                    .or_insert_with(|| {
                        let (png, xml) = assets::find_sparrow(&prop.data.asset);
                        try_load_sparrow_2d(store, png, xml)
                    })
                    .clone();
                prop.sprite = base.and_then(|mut sp| {
                    for a in &prop.data.anims {
                        let ok = if a.indices.is_empty() {
                            sp.add_by_prefix(&a.name, &a.prefix, a.fps, false)
                        } else {
                            sp.add_by_indices(&a.name, &a.prefix, &a.indices, a.fps, false)
                        };
                        if !ok {
                            eprintln!("[story] {}: animação {} sem quadros", prop.data.asset, a.name);
                        }
                    }
                    let first = ["idle", "danceLeft"].into_iter().find(|n| sp.player.has(n))?;
                    sp.play(first, true);
                    Some(sp)
                });
            }
        }
        s
    }

    /// A semana em foco, com o personagem escolhido.
    pub fn current(&self) -> Option<&WeekEntry> {
        let w = self.weeks.get(self.selected)?;
        Some(w.mixes.get(self.mix).unwrap_or(w))
    }

    /// Dá para escolher com quem jogar a semana em foco?
    pub fn can_choose(&self) -> bool {
        self.weeks.get(self.selected).is_some_and(|w| w.mixes.len() > 1)
    }

    fn current_props(&mut self) -> Option<&mut Vec<Prop>> {
        self.props.get_mut(self.selected)?.get_mut(self.mix)
    }

    /// Passa para o personagem `to` da semana em foco.
    fn change_mix(&mut self, to: usize) {
        self.old_color = self.band_color();
        (self.mix, self.mix_time) = (to, 0.0);
        let mut titles = self.titles.clone();
        if let (Some(t), Some(new)) = (titles.get_mut(self.selected), self.mix_titles.get(self.selected).and_then(|m| m.get(to))) {
            *t = *new;
        }
        self.title_tops = title_tops(&titles);
    }

    /// A cor da faixa agora: a do personagem chega aos poucos.
    fn band_color(&self) -> Color {
        let to = self.current().map_or(DEFAULT_BG, |w| w.week.background);
        if self.mix_time >= TINT_SECS {
            return to;
        }
        let k = Ease::parse("quartOut", "").apply(self.mix_time / TINT_SECS);
        let (a, b) = (self.old_color, to);
        Color::new(a.r + (b.r - a.r) * k, a.g + (b.g - a.g) * k, a.b + (b.b - a.b) * k, 1.0)
    }

    /// Os Resultados e o recorde procuram a semana pelo id: enquanto um mix toca, ela atende pelo nome dele.
    fn wear_mix(&mut self) {
        let Some(m) = self.current().map(|w| (w.week.id.clone(), w.week.name.clone())) else { return };
        if let Some(w) = self.weeks.get_mut(self.selected).filter(|w| w.week.id != m.0) {
            self.worn = Some((self.selected, std::mem::replace(&mut w.week.id, m.0), std::mem::replace(&mut w.week.name, m.1)));
        }
    }

    pub fn on_enter(&mut self, ctx: &mut MenuContext) {
        self.confirming = None;
        self.message = None;
        if let Some((i, id, name)) = self.worn.take()
            && let Some(w) = self.weeks.get_mut(i)
        {
            (w.week.id, w.week.name) = (id, name);
        }
        // Relê o que existe em `assets/songs/` (músicas novas destrancam semanas).
        for w in &mut self.weeks {
            *w = WeekEntry::new(w.week.clone(), &self.songs_dir);
        }
        for props in &mut self.props {
            for p in props.iter_mut().flatten() {
                if let Some(sp) = p.sprite.as_mut() {
                    let first = if sp.player.has("idle") { "idle" } else { "danceLeft" };
                    sp.play(first, true);
                }
            }
        }
        ctx.audio.start_music();
    }

    pub fn update(&mut self, input: &MenuInput, dt: f32, ctx: &mut MenuContext, beat_hit: bool, save: &SaveData) -> Transition {
        if let Some(go) = self.gate.poll() {
            return go.unwrap_or(Transition::Stay);
        }
        if crate::mod_hub::trip::turn_back() {
            return Transition::Mods;
        }
        self.time += dt;
        self.lerp_selected += (self.selected as f32 - self.lerp_selected) * (dt * 9.6).min(1.0);
        let target = self.current().map_or(0, |w| save.week_score(&w.week.id, self.difficulty)) as f64;
        self.shown_score += (target - self.shown_score) * (dt as f64 * 30.0).min(1.0);
        if (target - self.shown_score).abs() < 1.0 {
            self.shown_score = target;
        }
        let shown = self.shown_score.round() as i64;
        if self.score_shown_int != Some(shown) {
            self.score_shown_int = Some(shown);
            self.score_text.clear();
            let _ = write!(self.score_text, "WEEK SCORE: {shown}");
        }
        self.arrow_flash.1 = (self.arrow_flash.1 - dt).max(0.0);
        if let Some((_, t)) = self.message.as_mut() {
            *t -= dt;
        }
        self.message = self.message.filter(|(_, t)| *t > 0.0);

        self.mix_time += dt;
        self.mix_flash.1 = (self.mix_flash.1 - dt).max(0.0);
        if let Some(props) = self.current_props() {
            for p in props.iter_mut() {
                if beat_hit {
                    p.dance();
                }
                if let Some(sp) = p.sprite.as_mut() {
                    sp.update(dt);
                }
            }
        }

        if let Some(t) = self.confirming.as_mut() {
            *t -= dt;
            if *t <= 0.0 {
                self.confirming = None;
                if let Some(w) = self.current() {
                    let go = Transition::StartWeek {
                        week_id: w.week.id.clone(),
                        songs: w.playable_songs(),
                        difficulty: self.difficulty,
                    };
                    if let Transition::StartWeek { songs, .. } = &go {
                        story_mix::choose(songs, w.variation.as_deref());
                        if let Some(first) = songs.first() {
                            crate::stickers::about_dir(first, &story_mix::pick_for(first));
                        }
                    }
                    self.wear_mix();
                    return self.gate.hold(go).unwrap_or(Transition::Stay);
                }
            }
            return Transition::Stay;
        }

        if input.back {
            ctx.audio.play(MenuSfx::Cancel);
            return Transition::MainMenu;
        }
        let v = input.vertical();
        if v != 0 && !self.weeks.is_empty() {
            if self.mix != 0 {
                self.change_mix(0);
            }
            self.selected = wrap_index(self.selected, v, self.weeks.len());
            self.mix_time = f32::MAX;
            ctx.audio.play(MenuSfx::Scroll);
        }
        let o = i32::from(input.other[1]) - i32::from(input.other[0]);
        if o != 0 && self.can_choose() {
            let n = self.weeks[self.selected].mixes.len();
            self.change_mix(wrap_index(self.mix, o, n));
            self.mix_flash = (o, 0.125);
            ctx.audio.play(MenuSfx::Scroll);
        }
        let h = input.horizontal();
        if h != 0 {
            self.difficulty = self.difficulty.shift(h);
            self.arrow_flash = (h, 0.15);
            ctx.audio.play(MenuSfx::Scroll);
        }
        if input.accept {
            match self.current() {
                Some(w) if !w.is_locked() => {
                    ctx.audio.play(MenuSfx::Confirm);
                    let songs = w.playable_songs();
                    story_mix::choose(&songs, w.variation.as_deref());
                    if let Some(first) = songs.first() {
                        crate::play::prepare(first, Some(self.difficulty.as_str()), &story_mix::pick_for(first));
                    }
                    self.confirming = Some(STORY_CONFIRM_DELAY);
                    if let Some(props) = self.current_props() {
                        for p in props.iter_mut().filter(|p| p.has("confirm")) {
                            if let Some(sp) = p.sprite.as_mut() {
                                sp.play("confirm", true);
                            }
                        }
                    }
                }
                Some(_) => {
                    ctx.audio.play(MenuSfx::Cancel);
                    self.message = Some(("Nenhuma musica desta semana em assets/songs/", 1.8));
                }
                None => ctx.audio.play(MenuSfx::Cancel),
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
        out.clear(0x0000_00FF);
        let week = self.current();

        // Títulos das semanas (embaixo da faixa; os de cima ficam cobertos).
        let scroll = title_scroll(&self.title_tops, self.lerp_selected);
        for (i, (entry, top)) in self.weeks.iter().zip(&self.title_tops).enumerate() {
            let y = TITLE_Y + top - scroll;
            let title = if i == self.selected { self.mix_titles.get(i).and_then(|m| m.get(self.mix)).copied() } else { None };
            let title = title.or(self.titles.get(i).copied()).flatten();
            let height = title.map_or(TITLE_GAP, |t| t.h.max(TITLE_GAP));
            // Todo atrás da faixa, ou começando na linha de ajuda.
            if y + height <= BAND_Y + BAND_H || y >= TITLE_FADE_END {
                continue;
            }
            let active = i == self.selected;
            let locked = entry.is_locked();
            let mut color = if active { WHITE } else { Color::new(1.0, 1.0, 1.0, 0.6) };
            if locked {
                color.a *= 0.5;
            }
            if active && self.confirming.is_some() && ctx.flashing_lights && (self.time * 10.0) as i32 % 2 == 0 {
                color = Color::from_rgba(51, 255, 255, 255);
            }
            let fade = ((TITLE_FADE_END - y) / TITLE_FADE).min(1.0);
            color.a *= fade;
            let right = match title {
                Some(tex) => {
                    out.sprite(tex, VIRTUAL_W / 2.0 - tex.w / 2.0, y, c32(color), &Default::default(), crate::gfx::Blend::Alpha);
                    VIRTUAL_W / 2.0 + tex.w / 2.0
                }
                None => {
                    ctx.alphabet.draw(out, m, &entry.week.name, VIRTUAL_W / 2.0, y + 10.0, 60.0, color, 0.5);
                    VIRTUAL_W / 2.0 + ctx.alphabet.width(m, &entry.week.name, 60.0) / 2.0
                }
            };
            if locked {
                match self.lock {
                    Some(lock) => out.sprite(lock, right + 10.0, y + 10.0, c32(Color::new(1.0, 1.0, 1.0, fade)), &Default::default(), crate::gfx::Blend::Alpha),
                    None => text_outlined(out, "X", right + 20.0, y + 60.0, 50.0, Color { a: fade, ..RED }, 0.0),
                }
            }
        }

        // Faixa colorida + personagens.
        out.rect(0.0, 0.0, VIRTUAL_W, BAND_Y, 0x0000_00FF);
        out.rect(0.0, BAND_Y, VIRTUAL_W, BAND_H, c32(self.band_color()));
        if let Some(props) = self.props.get(self.selected).and_then(|p| p.get(self.mix)) {
            for (i, p) in props.iter().enumerate() {
                if let Some(sp) = &p.sprite {
                    // `LevelProp` escala sem `updateHitbox`: o quadro encolhe em torno do próprio meio, não do canto.
                    let shrink = sp.size(1.0) * (1.0 - p.data.scale) / 2.0;
                    let pos = p.data.offsets + vec2(VIRTUAL_W * 0.25 * i as f32, 0.0) + shrink;
                    sp.draw(out, pos, p.data.scale, 0xFFFF_FFFF);
                }
            }
        }

        text_outlined(out, &self.score_text, 10.0, 40.0, 34.0, WHITE, 0.0);
        if let Some(w) = week {
            text_outlined(out, &w.week.name, VIRTUAL_W - 10.0, 40.0, 34.0, Color::new(1.0, 1.0, 1.0, 0.7), 1.0);

            // Lista de faixas.
            let pink = Color::from_rgba(229, 87, 119, 255);
            text_outlined(out, "TRACKS", 160.0, 520.0, 40.0, pink, 0.5);
            for (i, (label, dir)) in w.track_labels.iter().zip(&w.song_dirs).enumerate() {
                let color = if dir.is_some() { pink } else { Color::from_rgba(120, 120, 120, 255) };
                text_outlined(out, label, 160.0, 566.0 + i as f32 * 38.0, 32.0, color, 0.5);
            }
        }

        // Seletor de dificuldade.
        // A seta esquerda começa depois do título mais largo da linha (Tutorial, 443 px).
        let (dcx, dcy) = (1073.0, 518.0);
        let (lx, rx) = (892.0, 1254.0);
        match &self.arrows {
            Some(a) => {
                let flash = |dir: i32| self.arrow_flash.1 > 0.0 && self.arrow_flash.0 == dir;
                let f = &self.arrow_frames;
                let li = if flash(-1) { f[1].or(f[0]) } else { f[0] };
                let ri = if flash(1) { f[3].or(f[2]) } else { f[2] };
                for (frame, x) in [(li, lx), (ri, rx)] {
                    if let Some(i) = frame {
                        let size = a.atlas.frames[i].logical_size();
                        a.draw_frame(out, i, vec2(x, dcy) - size / 2.0, 1.0, 0xFFFF_FFFF, false);
                    }
                }
            }
            None => {
                text_outlined(out, "<", lx, dcy + 18.0, 64.0, WHITE, 0.5);
                text_outlined(out, ">", rx, dcy + 18.0, 64.0, WHITE, 0.5);
            }
        }
        match self.difficulties[self.difficulty.index()] {
            Some(tex) => out.sprite(tex, dcx - tex.w / 2.0, dcy - tex.h / 2.0, 0xFFFF_FFFF, &Default::default(), crate::gfx::Blend::Alpha),
            None => ctx.alphabet.draw(out, m, self.difficulty.label(), dcx, dcy - 30.0, 60.0, WHITE, 0.5),
        }

        self.render_chooser(ctx, out, m);

        if self.weeks.is_empty() {
            text_outlined(out, "Nenhuma semana em data/levels/", VIRTUAL_W / 2.0, BAND_Y + BAND_H / 2.0, 36.0, WHITE, 0.5);
        }
        if let Some((msg, t)) = self.message {
            let a = (t / 0.3).min(1.0);
            out.rect(0.0, BAND_Y + BAND_H - 60.0, VIRTUAL_W, 50.0, c32(Color::new(0.0, 0.0, 0.0, 0.6 * a)));
            text_outlined(out, msg, VIRTUAL_W / 2.0, BAND_Y + BAND_H - 25.0, 30.0, Color::new(1.0, 1.0, 1.0, a), 0.5);
        }
        text_outlined(out, "Cima/Baixo: semana | Esq/Dir: dificuldade | Enter: jogar | Esc: voltar",
            VIRTUAL_W / 2.0, VIRTUAL_H - 10.0, 22.0, LIGHTGRAY, 0.5);
    }
}

impl StoryMenuState {
    /// As setas, a placa com o nome e as teclas. Só nas semanas com mais de um personagem.
    fn render_chooser(&self, ctx: &MenuContext, out: &mut RenderList, m: &dyn TextMetrics) {
        let Some((c, w)) = self.choosers.get(self.selected).and_then(Option::as_ref).zip(self.weeks.get(self.selected)).filter(|_| self.can_choose()) else { return };
        for (i, x) in CHOOSER_ARROWS.into_iter().enumerate() {
            let pressed = self.mix_flash.1 > 0.0 && self.mix_flash.0 == [-1, 1][i];
            match &c.arrows {
                Some((sp, frames)) => sp.draw_frame(out, frames[usize::from(pressed)], vec2(x, CHOOSER_Y), 1.0, 0xFFFF_FFFF, i == 1),
                None => text_outlined(out, ["<", ">"][i], x + 38.0, CHOOSER_Y + 60.0, 56.0, WHITE, 0.5),
            }
        }
        let k = (self.mix_time / TAG_SECS).clamp(0.0, 1.0);
        let (drop, color) = ((k - 1.0) * TAG_DROP, Color::new(1.0, 1.0, 1.0, k));
        let Some(player) = w.week.players.all.get(self.mix) else { return };
        match (c.tags.get(self.mix).copied().flatten(), &player.nametag) {
            (Some(tex), Some(Badge { scale, offset, .. })) => {
                let size = vec2(tex.w, tex.h);
                // Encolhe em volta do meio da imagem.
                let at = TAG_AT - *offset + size * (Vec2::ONE - *scale) / 2.0 + vec2(0.0, drop);
                let p = crate::gfx::SpriteParams { dest_size: Some((size * *scale).into()), ..Default::default() };
                out.sprite(tex, at.x, at.y, c32(color), &p, crate::gfx::Blend::Alpha);
            }
            _ => ctx.alphabet.draw(out, m, &player.label, (CHOOSER_ARROWS[0] + CHOOSER_ARROWS[1] + 76.0) / 2.0, CHOOSER_Y + 20.0 + drop, 50.0, color, 0.5),
        }
        let pulse = 0.3 + 0.4 * (((self.time * 2.0).sin() + 1.0) / 2.0);
        let hint = crate::settings::tr("Use [Q] e [E] para trocar", "Use [Q] and [E] to switch");
        out.text(crate::gfx::FontId::Vcr, hint, VIRTUAL_W / 2.0, 36.0, 28.0, c32(Color::new(1.0, 1.0, 1.0, pulse)), crate::gfx::Align::Center);
    }
}

/// Progresso de uma semana em andamento (usado pelo laço principal).
#[derive(Debug, Clone, PartialEq)]
pub struct StoryRun {
    pub week_id: String,
    pub songs: Vec<PathBuf>,
    pub index: usize,
    pub difficulty: Difficulty,
    pub score: i64,
    pub misses: u32,
}

impl StoryRun {
    pub fn new(week_id: String, songs: Vec<PathBuf>, difficulty: Difficulty) -> Option<Self> {
        crate::save::week_started();
        (!songs.is_empty()).then_some(Self { week_id, songs, index: 0, difficulty, score: 0, misses: 0 })
    }

    pub fn current_song(&self) -> Option<&Path> {
        self.songs.get(self.index).map(PathBuf::as_path)
    }

    /// Soma a música terminada e avança; `false` quando a semana acabou.
    pub fn finish_song(&mut self, score: i64, misses: u32) -> bool {
        self.score += score;
        self.misses += misses;
        self.index += 1;
        let more = self.index < self.songs.len();
        if !more {
            crate::newgrounds::week_finished(&self.week_id, self.difficulty.as_str(), self.misses == 0);
        }
        more
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::MenuAudio;

    const WEEK3: &str = r##"{
      "name": "PICO", "titleAsset": "storymenu/titles/week3", "background": "#F9CF51",
      "props": [
        {"assetPath": "storymenu/props/pico", "scale": 1.0, "offsets": [100, 120],
         "animations": [{"name": "idle", "prefix": "idle0"}]},
        {"assetPath": "storymenu/props/gf", "offsets": [200, 80],
         "animations": [{"name": "danceLeft", "prefix": "idle0", "frameIndices": [30, 0, 1]}]}
      ],
      "songs": ["pico", "Philly-Nice", "blammed"]
    }"##;

    fn press(f: impl FnOnce(&mut MenuInput)) -> MenuInput {
        let mut i = MenuInput::default();
        f(&mut i);
        i
    }

    #[test]
    fn parses_v08_level() {
        let w = parse_story_week("week3", WEEK3).unwrap();
        assert_eq!(w.name, "PICO");
        assert_eq!(w.songs, ["pico", "philly-nice", "blammed"]);
        assert_eq!(w.title_asset.as_deref(), Some("storymenu/titles/week3"));
        assert_eq!(w.background, Color::from_rgba(0xF9, 0xCF, 0x51, 255));
        assert_eq!(w.props.len(), 2);
        assert_eq!(w.props[0].offsets, vec2(100.0, 120.0));
        assert_eq!(w.props[1].scale, 1.0);
        assert_eq!(w.props[1].anims[0].indices, [30, 0, 1]);
        assert_eq!(w.props[0].anims[0].fps, 24.0);
        assert!(parse_story_week("x", "{}").is_none());
        assert_eq!(parse_hex_color("#80FF0000"), Some(Color::from_rgba(255, 0, 0, 128)));
        assert_eq!(parse_hex_color("zz"), None);
        assert_eq!(track_label("philly-nice"), "PHILLY NICE");
    }

    #[test]
    fn story_menu_plays_available_songs() {
        let root = std::env::temp_dir().join(format!("moonlua-story-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("pico")).unwrap();
        std::fs::create_dir_all(root.join("blammed")).unwrap();
        let week3 = parse_story_week("week3", WEEK3).unwrap();
        let mut week1 = week3.clone();
        week1.id = "week1".into();
        week1.songs = vec!["bopeebo".into()];

        let mut ctx = MenuContext::new(MenuAudio::silent());
        let mut save = SaveData::default();
        save.submit_week("week3", Difficulty::Hard, 4200);
        let mut s = StoryMenuState::new(vec![week1, week3], root.clone());
        assert!(s.weeks[0].is_locked());
        // Semana trancada não começa.
        s.update(&press(|i| i.accept = true), 0.016, &mut ctx, false, &save);
        assert_eq!(s.update(&MenuInput::default(), 2.0, &mut ctx, false, &save), Transition::Stay);

        s.update(&press(|i| i.down = true), 0.016, &mut ctx, false, &save);
        s.update(&press(|i| i.right = true), 0.016, &mut ctx, false, &save);
        assert_eq!(s.difficulty, Difficulty::Hard);
        s.update(&MenuInput::default(), 1.0, &mut ctx, false, &save);
        assert_eq!(s.score_text, "WEEK SCORE: 4200");
        s.update(&press(|i| i.accept = true), 0.016, &mut ctx, false, &save);
        assert_eq!(s.update(&MenuInput::default(), 0.5, &mut ctx, false, &save), Transition::Stay);
        let t = s.update(&MenuInput::default(), 0.6, &mut ctx, false, &save);
        assert_eq!(
            t,
            Transition::StartWeek {
                week_id: "week3".into(),
                songs: vec![root.join("pico"), root.join("blammed")],
                difficulty: Difficulty::Hard
            }
        );
        assert_eq!(s.update(&press(|i| i.back = true), 0.016, &mut ctx, false, &save), Transition::MainMenu);
        let _ = std::fs::remove_dir_all(root);
    }

    struct Mono;
    impl TextMetrics for Mono {
        fn measure(&self, _: crate::gfx::FontId, size: f32, s: &str) -> f32 {
            s.chars().count() as f32 * size * 0.5
        }
    }

    /// Títulos à vista (não cobertos pela faixa) no frame: `(índice da semana, topo, base)`.
    fn visible_titles(s: &StoryMenuState, ctx: &MenuContext) -> Vec<(usize, f32, f32)> {
        let mut out = RenderList::default();
        out.begin(crate::gfx::LOGICAL_HD);
        s.render(ctx, &mut out, &Mono);
        out.cmds()
            .iter()
            .filter_map(|c| match c {
                crate::gfx::RenderCmd::Quad { tex, pos, .. } => {
                    let i = s.titles.iter().position(|t| t.is_some_and(|t| t.id == *tex))?;
                    Some((i, pos[0][1], pos[2][1]))
                }
                _ => None,
            })
            .filter(|(_, _, bottom)| *bottom > BAND_Y + BAND_H)
            .collect()
    }

    /// O título da Weekend 1 (204 px) é mais alto que o avanço padrão da lista: o da semana seguinte (o VAMP, de um
    /// mod) era desenhado por cima dele.
    #[test]
    fn tall_week_title_never_overlaps_its_neighbours() {
        let base = parse_story_week("week1", WEEK3).unwrap();
        let weeks = ["week1", "week7", "weekend1", "vamp"].map(|id| StoryWeek { id: id.into(), ..base.clone() });
        let mut s = StoryMenuState::new(weeks.to_vec(), PathBuf::from("nao-existe"));
        let sizes = [(359.0, 89.0), (358.0, 89.0), (558.0, 204.0), (268.0, 92.0)];
        s.titles = (0u32..).zip(sizes).map(|(i, (w, h))| Some(Tex { id: crate::gfx::TexId(100 + i), w, h })).collect();
        s.title_tops = title_tops(&s.titles);
        // Título de altura comum mantém o avanço de sempre.
        assert_eq!(s.title_tops, [0.0, 120.0, 240.0, 472.0]);

        let mut ctx = MenuContext::new(MenuAudio::silent());
        let save = SaveData::default();
        // Desce até o VAMP, dá a volta para a primeira, volta ao VAMP e sobe para a Weekend 1.
        for (down, selected) in [(true, 1), (true, 2), (true, 3), (true, 0), (false, 3), (false, 2)] {
            let mut input = press(|i| if down { i.down = true } else { i.up = true });
            for frame in 0..180 {
                s.update(&input, 1.0 / 60.0, &mut ctx, false, &save);
                input = MenuInput::default();
                let titles = visible_titles(&s, &ctx);
                for pair in titles.windows(2) {
                    assert!(pair[0].2 <= pair[1].1, "semana {selected}, frame {frame}: títulos sobrepostos {titles:?}");
                }
            }
            assert_eq!(s.selected, selected);
            let titles = visible_titles(&s, &ctx);
            let shown = titles.iter().find(|t| t.0 == selected).expect("o título da semana escolhida aparece");
            assert!((shown.1 - TITLE_Y).abs() < 0.5, "semana {selected}: {titles:?}");
            if selected == 2 {
                // Parado na Weekend 1, nada do VAMP nem da semana 7 fica na tela.
                assert_eq!(titles.len(), 1, "{titles:?}");
            }
        }
    }

    #[test]
    fn story_run_for_picks_week_and_skips_missing_songs() {
        let root = std::env::temp_dir().join(format!("moonlua-storyrun-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("blammed")).unwrap();
        let w = WeekEntry::new(parse_story_week("week3", WEEK3).unwrap(), &root);
        let run = story_run_for(std::slice::from_ref(&w), "week3", Difficulty::Hard).unwrap();
        assert_eq!(run.songs, vec![root.join("blammed")]);
        assert_eq!(run.difficulty, Difficulty::Hard);
        assert!(story_run_for(std::slice::from_ref(&w), "week9", Difficulty::Hard).is_none());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn story_run_sums_and_ends() {
        assert!(StoryRun::new("w".into(), vec![], Difficulty::Easy).is_none());
        let mut r = StoryRun::new("w".into(), vec!["a".into(), "b".into()], Difficulty::Easy).unwrap();
        assert_eq!(r.current_song(), Some(Path::new("a")));
        assert!(r.finish_song(100, 1));
        assert_eq!(r.current_song(), Some(Path::new("b")));
        assert!(!r.finish_song(50, 2));
        assert_eq!((r.score, r.misses), (150, 3));
    }
}
