//! Monta o `Catalog` do `moonz_select` a partir dos dados reais do disco:
//! `data/players/*.json` (personagens), `data/levels/*.json` (semanas) e
//! `data/songs/<id>/<id>-metadata.json` (BPM, estrelas, título), mais `assets/songs/`.
//! Músicas da Codename usam o `songs/<id>/meta.json` (título, BPM, ícone) e o preview de `song/Inst.ogg`.
//!
//! Regras de primeira subida (nunca deixar a tela vazia nem dar panic):
//! * sem nenhum `players/*.json` -> cria o personagem `bf` embutido;
//! * música sem metadata -> título e ícone da semana da Psych (`weeks/*.json`) ou do chart, BPM do chart; sem eles, nome da
//!   pasta e 100 BPM; sempre 1 estrela;
//! * dificuldade fora de easy/normal/hard (`erect`, `nightmare`, `insane`...) -> só se houver chart dela;
//! * personagem que não veria nenhuma música -> passa a mostrar todas (`show_unowned`);
//! * nada de música no disco -> catálogo só com Random (a view mostra o aviso).

use std::path::{Path, PathBuf};

use moonz_select::assets::AssetBank;
use moonz_select::engine::{RigMark, Vfs};
use moonz_select::ids::StyleId;
use moonz_select::state::catalog::{
    paths, CatalogBuilder, CharSpec, EntrySpec, PreviewSpecStr, SkinSpec, SongSpec, StyleSpec,
};
use moonz_select::state::data::{AlbumDef, Catalog, DjAnim, DjDef, Unlock, MAX_DIFFS, NO_ALBUM};
use moonz_select::view::UiAssets;
use serde_json::Value;

use super::alias_vfs::AliasVfs;
use super::vfs::Roots;
use crate::play::PlayerChoice;
use crate::song::{canonical, difficulty_rank, load_weeks_in, order_by_weeks, Difficulty, Mix, SongEntry, STANDARD};

/// Preview quando a metadata não traz `playData.previewStart/End` (ms). Não é um valor do
/// V-Slice (lá a metadata sempre traz os dois); é só o trecho inicial da música.
const DEFAULT_PREVIEW: (u32, u32) = (0, 20_000);

#[derive(Debug, Default, Clone)]
pub struct BuildReport {
    pub characters: usize,
    pub songs: usize,
    pub entries: usize,
    pub songs_without_metadata: Vec<String>,
    pub songs_skipped: Vec<String>,
    pub chars_forced_show_all: Vec<String>,
    pub used_builtin_player: bool,
    /// Estilos sem `data/ui/freeplay/styles/<k>.json` (usaram os valores do `bf`).
    pub styles_missing: Vec<String>,
    /// Personagens registrados, na ordem do `CharId`: o que o gameplay precisa saber de quem foi escolhido.
    pub players: Vec<PlayerChoice>,
}

struct PlayerData {
    /// `freeplayDJ` inteiro (animações, posições).
    dj: Value,
    key: String,
    name: String,
    unlocked: bool,
    show_unowned: bool,
    slot: Option<u8>,
    owned: Vec<String>,
    style: String,
    /// `freeplayDJ.assetPath` (ex.: `freeplay/freeplay-boyfriend`); vazio = sem DJ.
    dj_asset: String,
    /// `prefix` da animação `idle` do DJ: rótulo ou símbolo do atlas (vazio = `Idle`).
    dj_idle: String,
    /// `charSelect.gf.assetPath` (vazio = sem GF).
    gf_asset: String,
}

/// `data/ui/freeplay/styles/<key>.json` do V-Slice (`bgAsset`, `capsuleAsset`,
/// `capsuleTextColors`, `startDelay`).
#[derive(Debug, Clone, PartialEq)]
pub struct FreeplayStyleData {
    pub bg: String,
    pub capsule: String,
    pub text_color: u32,
    pub start_delay: f32,
}

impl FreeplayStyleData {
    /// Valores do `styles/bf.json` oficial (usados quando o JSON do estilo não existe).
    pub fn vslice_default() -> Self {
        Self {
            bg: "freeplay/freeplayBGweek1-bf".into(),
            capsule: "freeplay/freeplayCapsule/capsule/freeplayCapsule".into(),
            text_color: 0x00CC_FFFF,
            start_delay: 1.0,
        }
    }
}

/// `"#00ccff"` / `"#00ccffff"` / `"0x00ccff"` -> `0xRRGGBBAA`.
pub fn parse_hex_color(s: &str) -> Option<u32> {
    let h = s.trim().trim_start_matches('#').trim_start_matches("0x");
    let v = u32::from_str_radix(h, 16).ok()?;
    match h.len() {
        6 => Some((v << 8) | 0xFF),
        8 => Some(v),
        _ => None,
    }
}

/// Lê o estilo `key`; campos ausentes caem nos valores do estilo `bf` oficial.
pub fn load_style(roots: &Roots, key: &str) -> Option<FreeplayStyleData> {
    let v = read_data(roots, &format!("ui/freeplay/styles/{key}.json"))?;
    let d = FreeplayStyleData::vslice_default();
    Some(FreeplayStyleData {
        bg: v["bgAsset"].as_str().map_or(d.bg, str::to_owned),
        capsule: v["capsuleAsset"].as_str().map_or(d.capsule, str::to_owned),
        text_color: v["capsuleTextColors"][0].as_str().and_then(parse_hex_color).unwrap_or(d.text_color),
        start_delay: v["startDelay"].as_f64().map_or(d.start_delay, |x| x as f32),
    })
}

fn read_json(path: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(path).ok()?;
    crate::json::from_str(text.trim_start_matches('\u{feff}')).ok()
}

/// Primeiro arquivo `data/<rel>` das raízes (overlay), por nome, com os remendos `_merge/` dos mods ativos.
fn read_data(roots: &Roots, rel: &str) -> Option<Value> {
    roots.find(&["", "preload"], &format!("data/{rel}")).and_then(|p| read_merged(&p, rel))
}

fn read_merged(path: &Path, rel: &str) -> Option<Value> {
    let merges = crate::assets::mods().merge_files(&format!("data/{rel}"));
    crate::merge::merge_json(read_json(path)?, &merges, |v| Ok::<_, String>(v.clone())).ok()
}

/// `freeplayDJ.animations[name = "idle"].prefix`.
fn dj_idle_prefix(dj: &Value) -> Option<&str> {
    dj["animations"].as_array()?.iter().find(|a| a["name"] == "idle")?["prefix"].as_str()
}

/// DJ do atlas do Animate `freeplayDJ.assetPath`, com as animações e posições do JSON. `None` = outro tipo de arte (ou JSON
/// sem `idle`): vale o caminho antigo, por quadros.
fn load_dj(bank: &mut AssetBank, vfs: &mut dyn Vfs, p: &PlayerData) -> Option<DjDef> {
    let list = p.dj["animations"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let find = |name: &str| list.iter().find(|a| a["name"] == name);
    let prefix = |name: &str| find(name).and_then(|a| a["prefix"].as_str());
    let idle = prefix("idle").unwrap_or("Idle");
    let names = [Some(idle), prefix("intro"), prefix("confirm"), prefix("charSelect")];
    let labels: Vec<&str> = names.iter().flatten().copied().collect();
    if p.dj_asset.is_empty() {
        return None;
    }
    let rig = bank.rig(vfs, &p.dj_asset, &labels, RigMark::None)?;
    let anim = |key: &str, label: Option<&str>| {
        let offset = |i: usize| find(key).and_then(|a| a["offsets"][i].as_f64()).unwrap_or(0.0) as f32;
        Some(DjAnim { anim: rig.anims.iter().position(|a| Some(&*a.name) == label)?, offset: [offset(0), offset(1)] })
    };
    let flag = |v: &Value| v.as_bool() == Some(true);
    let on_stage = flag(&p.dj["useAnimatePosition"]) || flag(&p.dj["applyStageMatrix"]) || flag(&p.dj["atlasSettings"]["applyStageMatrix"]);
    let (idle, intro, confirm, char_select) = (anim("idle", names[0])?, anim("intro", names[1]), anim("confirm", names[2]), anim("charSelect", names[3]));
    Some(DjDef { on_stage, idle, intro, confirm, char_select, rig })
}

/// Texto padrão do canto direito (`Constants.DEFAULT_OST_NAME`).
const DEFAULT_OST: &str = "OFFICIAL OST";

/// Disco `data/ui/freeplay/albums/<id>.json`.
fn load_album(roots: &Roots, bank: &mut AssetBank, vfs: &mut dyn Vfs, id: &str) -> Option<AlbumDef> {
    let v = read_data(roots, &format!("ui/freeplay/albums/{id}.json"))?;
    let art = v["albumArtAsset"].as_str().and_then(|p| bank.image(vfs, p));
    let title = v["albumTitleAsset"].as_str().unwrap_or("freeplay/albumRoll/volume1-text");
    let offset = |i: usize| v["albumTitleOffsets"][i].as_f64().unwrap_or(0.0) as f32;
    Some(AlbumDef {
        art,
        title_idle: bank.try_anim(vfs, &[(title, "idle0")]),
        title_switch: bank.try_anim(vfs, &[(title, "switch0")]),
        title_offset: [offset(0), offset(1)],
        ost: v["albumOSTName"].as_str().unwrap_or(DEFAULT_OST).into(),
    })
}

/// Enfeites que dependem das fontes e do estilo já carregados: cartão atrás do DJ, algarismos do recorde e setas.
pub fn dress(cat: &mut Catalog, roots: &Roots, bank: &mut AssetBank, vfs: &mut dyn Vfs, ui: &UiAssets) {
    let mut styled: Vec<StyleId> = Vec::new();
    for c in &mut cat.chars {
        let player = read_data(roots, &format!("players/{}.json", c.key)).unwrap_or(Value::Null);
        // Os mesmos padrões do `PlayerFreeplayDJData`.
        let defaults = ["BOYFRIEND", "HOT BLOODED IN MORE WAYS THAN ONE", "PROTECT YO NUTS"];
        let texts = std::array::from_fn(|i| player["freeplayDJ"][format!("text{}", i + 1)].as_str().unwrap_or(defaults[i]).to_owned());
        c.card = super::backcard::load(roots, bank, vfs, ui, &c.key, &texts);
        let style = c.skin(0).style;
        if styled.contains(&style) {
            continue;
        }
        styled.push(style);
        let key = player["freeplayStyle"].as_str().unwrap_or(&c.key);
        let v = read_data(roots, &format!("ui/freeplay/styles/{key}.json")).unwrap_or(Value::Null);
        if let Some(def) = cat.styles.get_mut(style.idx()) {
            def.numbers = v["numbersAsset"].as_str().map(|p| bank.digits(vfs, p, [139.0, 197.0])).filter(|d| d.ok);
            def.selector = v["selectorAsset"].as_str().and_then(|p| bank.try_anim(vfs, &[(p, "arrow pointer loop")]));
        }
    }
}

fn load_players(roots: &Roots) -> Vec<PlayerData> {
    let mut seen: Vec<String> = Vec::new();
    let mut files: Vec<PathBuf> = Vec::new();
    for root in roots.all() {
        for sub in ["data/players", "preload/data/players"] {
            let Ok(rd) = std::fs::read_dir(root.join(sub)) else { continue };
            let mut v: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")).collect();
            v.sort();
            for p in v {
                let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                if !seen.contains(&stem) {
                    seen.push(stem);
                    files.push(p);
                }
            }
        }
    }
    files
        .iter()
        .filter_map(|p| {
            let key = p.file_stem()?.to_string_lossy().into_owned();
            let v = read_merged(p, &format!("players/{key}.json"))?;
            let owned = v["ownedChars"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect()).unwrap_or_default();
            Some(PlayerData {
                dj: v["freeplayDJ"].clone(),
                name: v["name"].as_str().unwrap_or(&key).to_owned(),
                unlocked: v["unlocked"].as_bool().unwrap_or(true),
                show_unowned: v["showUnownedChars"].as_bool().unwrap_or(false),
                slot: v["charSelect"]["position"].as_u64().filter(|s| *s < 9).map(|s| s as u8),
                style: v["freeplayStyle"].as_str().unwrap_or(&key).to_owned(),
                dj_asset: v["freeplayDJ"]["assetPath"].as_str().unwrap_or("").to_owned(),
                dj_idle: dj_idle_prefix(&v["freeplayDJ"]).unwrap_or_default().to_owned(),
                gf_asset: v["charSelect"]["gf"]["assetPath"].as_str().unwrap_or("").to_owned(),
                owned,
                key,
            })
        })
        .collect()
}

struct MetaEntry {
    /// Em minúsculas; pode não ser uma das três comuns.
    diff: String,
    stars: u8,
}

/// Erect e Nightmare que o chart traz e a metadata esqueceu, uma estrela cada. `taken` = já oferecida por outra variação.
fn add_undeclared(entries: &mut Vec<MetaEntry>, found: &[String], taken: impl Fn(&str) -> bool) {
    for d in ["erect", "nightmare"] {
        if found.iter().any(|f| canonical(f) == d) && !entries.iter().any(|e| e.diff == d) && !taken(d) {
            entries.push(MetaEntry { diff: d.into(), stars: 1 });
        }
    }
}

struct SongMeta {
    title: String,
    bpm: f32,
    player: String,
    opponent: String,
    entries: Vec<MetaEntry>,
    preview: (u32, u32),
    /// `playData.album` (vazio = sem disco).
    album: String,
}

/// Metadata da música (`variation` = `None`) ou de um mix.
fn parse_meta(roots: &Roots, id: &str, variation: Option<&str>) -> Option<SongMeta> {
    let suffix = variation.map(|v| format!("-{v}")).unwrap_or_default();
    let rel = format!("songs/{id}/{id}-metadata{suffix}.json");
    let v = read_data(roots, &rel)?;
    let play = &v["playData"];
    let ratings = &play["ratings"];
    let mut entries: Vec<MetaEntry> = Vec::new();
    for name in play["difficulties"].as_array()?.iter().filter_map(|d| d.as_str()).filter(|name| !name.trim().is_empty()) {
        let diff = canonical(name);
        // A mesma escrita duas vezes (`Hard`, `hard`) é uma só.
        if !entries.iter().any(|e| e.diff == diff) {
            entries.push(MetaEntry { diff, stars: ratings[name].as_u64().unwrap_or(1).clamp(0, 15) as u8 });
        }
    }
    let bpm = v["timeChanges"][0]["bpm"].as_f64().filter(|b| *b > 0.0).unwrap_or(100.0) as f32;
    let start = play["previewStart"].as_u64().map(|x| x as u32);
    let end = play["previewEnd"].as_u64().map(|x| x as u32);
    let preview = match (start, end) {
        (Some(s), Some(e)) if e > s => (s, e),
        _ => DEFAULT_PREVIEW,
    };
    Some(SongMeta {
        title: v["songName"].as_str().unwrap_or(id).to_owned(),
        bpm,
        player: play["characters"]["player"].as_str().unwrap_or("bf").to_owned(),
        opponent: play["characters"]["opponent"].as_str().unwrap_or("dad").to_owned(),
        entries,
        preview,
        album: play["album"].as_str().unwrap_or_default().to_owned(),
    })
}

/// Caminhos lógicos do preview de uma música (relativos às raízes).
fn preview_logical(id: &str) -> String {
    format!("songs/{id}/Inst")
}

/// Uma linha do Freeplay antes de virar `EntrySpec` (que só empresta).
struct EntryRow {
    variation: String,
    diff: String,
    stars: u8,
    bpm: f32,
    players: Vec<String>,
    /// `(som, início, fim)`.
    preview: Option<(String, u32, u32)>,
    album: String,
}

/// Uma música pronta para o `CatalogBuilder`.
struct SongRow {
    key: String,
    title: String,
    week: String,
    icon: String,
    rows: Vec<EntryRow>,
}

/// O que o chart diz de uma música sem metadata.
struct ChartFacts {
    title: Option<String>,
    bpm: Option<f32>,
    opponent: Option<String>,
}

impl ChartFacts {
    fn read(song: &SongEntry) -> Self {
        let chart = crate::song::find_song(&song.dir, None, Some("default"))
            .and_then(|(path, _)| crate::chart::Chart::from_file_difficulty(&path, None).ok());
        let Some(c) = chart else { return Self { title: None, bpm: None, opponent: None } };
        // `song` costuma ser só o nome da pasta; vale quando traz maiúsculas de verdade.
        let title = Some(c.name.trim().to_owned()).filter(|t| t.chars().any(char::is_uppercase));
        let bpm = Some(c.bpm as f32).filter(|b| b.is_finite() && *b > 0.0);
        Self { title, bpm, opponent: c.player2.filter(|p| !p.trim().is_empty()) }
    }
}

/// Personagem que dá o ícone da cápsula: `opponent`, ou o ícone de vida do JSON dele quando nem ele nem um nome mais
/// genérico têm ícone próprio nos assets.
fn icon_key(roots: &Roots, opponent: &str) -> String {
    let has = |k: &str| paths::pixel_icons(k).iter().chain(&paths::health_icons(k)).any(|p| roots.image(p).is_some());
    if !has(opponent)
        && let Some(icon) = crate::character::CharacterData::find_json(opponent).map(|d| d.healthicon).filter(|i| !i.is_empty() && has(i))
    {
        return icon;
    }
    opponent.to_owned()
}

/// Semana escrita na cápsula (`SongMenuItem.checkWeek`): `capsuleTitle` do JSON ou o id separado em palavras (`week1` ->
/// `week 1`). As `psych` últimas de `weeks` são da Psych e ficam com o nome delas.
fn capsule_week(song: &str, weeks: &[crate::song::Week], psych: usize) -> Option<String> {
    let native = weeks.len().saturating_sub(psych);
    let w = weeks[..native].iter().find(|w| w.songs.iter().any(|s| s.eq_ignore_ascii_case(song)))?;
    let own = crate::assets::levels().into_iter().find(|(id, _)| *id == w.id).and_then(|(_, v)| v["capsuleTitle"].as_str().map(str::to_owned));
    Some(own.unwrap_or_else(|| spaced_id(&w.id)))
}

fn spaced_id(id: &str) -> String {
    let mut out = String::with_capacity(id.len() + 2);
    let mut before: Option<char> = None;
    for c in id.chars() {
        if let Some(b) = before {
            if (b.is_lowercase() && c.is_uppercase()) || b.is_ascii_digit() != c.is_ascii_digit() {
                out.push(' ');
            }
        }
        out.push(c);
        before = Some(c);
    }
    out
}

/// Dificuldades na ordem do Freeplay: easy, normal, hard, erect, nightmare e as outras, na ordem em que aparecem. Só as
/// que existem, até o limite do módulo.
fn ordered_diffs(songs: &[SongRow]) -> Vec<String> {
    let used = || songs.iter().flat_map(|s| &s.rows).map(|r| r.diff.as_str());
    let mut out: Vec<String> = STANDARD.into_iter().filter(|f| used().any(|d| d == *f)).map(str::to_owned).collect();
    for d in used() {
        if !out.iter().any(|o| o == d) {
            out.push(d.to_owned());
        }
    }
    if out.len() > MAX_DIFFS {
        eprintln!("[select] {} dificuldades diferentes: só as {MAX_DIFFS} primeiras aparecem", out.len());
        out.truncate(MAX_DIFFS);
    }
    out
}

pub fn build(bank: &mut AssetBank, vfs: &mut dyn Vfs, roots: &Roots, songs_dir: &Path) -> (Catalog, BuildReport) {
    let mut rep = BuildReport::default();
    let mut b = CatalogBuilder::new();

    // ---- personagens ----
    let mut players = load_players(roots);
    if players.is_empty() {
        rep.used_builtin_player = true;
        players.push(PlayerData {
            dj: Value::Null,
            key: "bf".into(),
            name: "Boyfriend".into(),
            unlocked: true,
            show_unowned: true,
            slot: Some(4),
            owned: vec!["bf".into()],
            style: "bf".into(),
            // `data/players/bf.json` oficial.
            dj_asset: "freeplay/freeplay-boyfriend".into(),
            dj_idle: String::new(),
            // `charSelect.gf.assetPath` do mesmo `bf.json` oficial.
            gf_asset: "charSelect/gfChill".into(),
        });
    }
    // Estilos antes dos personagens (o primeiro vira o padrão), lidos de
    // `data/ui/freeplay/styles/<estilo>.json`; sem o JSON, valores do estilo `bf` oficial.
    let mut style_keys: Vec<String> = Vec::new();
    for p in &players {
        if !style_keys.contains(&p.style) {
            style_keys.push(p.style.clone());
        }
    }
    for k in &style_keys {
        let st = load_style(roots, k).unwrap_or_else(|| {
            rep.styles_missing.push(k.clone());
            FreeplayStyleData::vslice_default()
        });
        b.style(
            bank,
            vfs,
            &StyleSpec { key: k, bg: &st.bg, capsule_atlas: &st.capsule, text_color: st.text_color, start_delay: st.start_delay },
        );
    }
    // Posição na grade: pedida pelo JSON; se ocupada, primeiro slot livre.
    let mut taken = [false; 9];
    let mut slots: Vec<u8> = Vec::new();
    for p in &players {
        let want = p.slot.filter(|s| !taken[*s as usize]);
        let s = want.or_else(|| (0..9u8).find(|s| !taken[*s as usize])).unwrap_or(8);
        taken[s as usize] = true;
        slots.push(s);
    }
    let mut registered: Vec<usize> = Vec::new();
    // Um por personagem registrado, na ordem do `CharId`.
    let mut djs: Vec<Option<DjDef>> = Vec::new();
    for (i, p) in players.iter().enumerate() {
        let dj = load_dj(bank, vfs, p);
        let skins = [SkinSpec { name: "default", style: &p.style, portrait_suffix: "" }];
        let spec = CharSpec {
            key: &p.key,
            name: &p.name,
            unlock: if p.unlocked { Unlock::Open } else { Unlock::Locked },
            grid_slot: slots[i],
            plays: &[],
            // Quem vê o quê sai todo da máscara de cada entrada (abaixo): o "vê tudo" do módulo também mostraria ao
            // Boyfriend os mixes que são de outro personagem.
            show_unowned: false,
            dj_asset: if dj.is_some() { "" } else { &p.dj_asset },
            gf_asset: &p.gf_asset,
            skins: &skins,
        };
        // O módulo pede sempre o rótulo `Idle` do atlas do DJ. O nome de verdade está no JSON do personagem e pode ser um
        // símbolo (a Nene do NENEMIXES não tem rótulo nenhum); sem ele o DJ virava uma caixa vazia no painel.
        let idle = if p.dj_idle.is_empty() { "Idle" } else { &p.dj_idle };
        let mut named = AliasVfs { inner: vfs, atlas: &p.dj_asset, from: "Idle", to: idle };
        match b.character(bank, &mut named, &spec) {
            Ok(_) => {
                djs.push(dj);
                registered.push(i);
                rep.players.push(PlayerChoice {
                    key: p.key.clone(),
                    owned: if p.owned.is_empty() { vec![p.key.clone()] } else { p.owned.clone() },
                    keeps_chart_player: p.show_unowned,
                });
            }
            Err(e) => eprintln!("[select] personagem {} ignorado: {e:?}", p.key),
        }
    }
    rep.characters = registered.len();

    // ---- músicas ----
    let psych_dirs = crate::song::psych_week_dirs(&roots.all().cloned().collect::<Vec<_>>());
    let psych_weeks = crate::song::psych_weeks_in(&psych_dirs);
    let mut weeks = if crate::assets::is_default_songs_dir(songs_dir) {
        crate::song::active_weeks()
    } else {
        let dirs = roots.all().flat_map(|r| [r.join("data/levels"), r.join("preload/data/levels")]);
        load_weeks_in(&dirs.filter(|d| d.is_dir()).collect::<Vec<_>>())
    };
    for w in &psych_weeks {
        if !weeks.contains(&w.week) {
            weeks.push(w.week.clone());
        }
    }
    let mut disk: Vec<SongEntry> = crate::song::discover_songs_with_mods(songs_dir);
    order_by_weeks(&mut disk, &weeks);

    let mut songs: Vec<SongRow> = Vec::with_capacity(disk.len());
    for song in &disk {
        if !song.has_any_chart() {
            rep.songs_skipped.push(song.name.clone());
            continue;
        }
        if let Some(why) = crate::song::missing_inst(&song.dir) {
            crate::song::warn_once(why);
        }
        // Mixes (variações do v0.8) de qualquer mod ativo ou do jogo. A música comum entra primeiro: no empate de
        // dificuldade é ela que o Freeplay mostra a quem pode jogar as duas.
        let mut mixes: Vec<(Mix, SongMeta)> =
            crate::song::mixes(&song.dir).into_iter().filter_map(|x| parse_meta(roots, &song.name, Some(&x.variation)).map(|m| (x, m))).collect();
        let has_default = song.default_chart || mixes.is_empty();
        let mut meta = if has_default { parse_meta(roots, &song.name, None) } else { None };
        let common_diffs = if has_default { crate::song::common_difficulties(&song.dir) } else { None };
        for (x, m) in &mut mixes {
            add_undeclared(&mut m.entries, &x.difficulties, |_| false);
        }
        if let (Some(m), Some(found)) = (&mut meta, &common_diffs) {
            // Uma variação com a mesma dificuldade é a versão certa dela.
            add_undeclared(&mut m.entries, found, |d| mixes.iter().any(|(_, m)| m.entries.iter().any(|e| e.diff == d)));
        }
        let cne = if has_default && meta.is_none() { crate::song::codename_meta(&song.dir, None, None) } else { None };
        if has_default && meta.is_none() && cne.is_none() {
            rep.songs_without_metadata.push(song.name.clone());
        }
        let facts = (has_default && meta.is_none() && cne.is_none()).then(|| ChartFacts::read(song));
        let psych = facts.as_ref().and_then(|_| psych_weeks.iter().find_map(|w| w.song(&song.name)));
        // Só mixes: título e ícone vêm do primeiro.
        let shown = meta.as_ref().or(if has_default { None } else { mixes.first().map(|(_, m)| m) });
        let cne_title = cne.as_ref().and_then(|m| m.display_name.clone()).filter(|t| !t.trim().is_empty());
        let own_title = cne_title.or_else(|| psych.map(|p| p.title.clone())).or_else(|| facts.as_ref()?.title.clone());
        let title = shown.map_or_else(|| own_title.unwrap_or_else(|| song.display_name()), |m| m.title.clone());
        let cne_icon = cne.as_ref().and_then(|m| m.icon.as_deref()).filter(|i| !i.is_empty());
        let psych_icon = psych.and_then(|p| p.icon.as_deref()).or_else(|| facts.as_ref()?.opponent.as_deref());
        let opponent = shown.map(|m| m.opponent.as_str()).or(cne_icon).or(psych_icon).unwrap_or("dad");
        // Easy/normal/hard valem como sempre (o loader escolhe outro chart se faltar); as outras, só com chart próprio.
        let playable = |diff: &str, found: Option<&[String]>| {
            Difficulty::parse(diff).is_some()
                || match found {
                    Some(f) => f.iter().any(|d| canonical(d) == diff),
                    None => crate::song::has_difficulty(&song.dir, diff, Some("default")),
                }
        };
        let missing = |diff: &str, variation: &str| {
            crate::song::warn_once(format!("[select] {}: `{diff}` ({variation}) está na metadata, mas não no chart; fora do Freeplay", song.name));
        };

        // Quem joga: personagens cujo `ownedChars` contém o personagem da música.
        let who = |player_char: &str| -> Vec<String> {
            let known = || registered.iter().filter_map(|&i| players.get(i));
            known().filter(|p| p.owned.iter().any(|o| o == player_char) || p.key == player_char).map(|p| p.key.clone()).collect()
        };
        // `showUnownedChars`: também joga o que não é de ninguém da grade.
        let keepers = || rep.players.iter().filter(|p| p.keeps_chart_player).map(|p| p.key.clone());
        let mut rows: Vec<EntryRow> = Vec::new();
        if has_default {
            // Dificuldades: as da metadata; sem metadata, as que têm chart exato.
            let mut diffs: Vec<(String, u8)> = match &meta {
                Some(m) => m.entries.iter().map(|e| (e.diff.clone(), e.stars)).collect(),
                None => {
                    let common = Difficulty::ALL.into_iter().filter(|d| song.has_chart(*d)).map(|d| d.as_str().to_owned());
                    common.chain(song.extra_difficulties.iter().cloned()).map(|d| (d, 1)).collect()
                }
            };
            diffs.retain(|(d, _)| {
                let ok = playable(d, common_diffs.as_deref());
                if !ok && meta.is_some() {
                    missing(d, "default");
                }
                ok
            });
            diffs.sort_by_key(|(d, _)| difficulty_rank(d));
            if diffs.is_empty() {
                diffs.push((Difficulty::Normal.as_str().to_owned(), 1)); // o loader escolhe outro .json se faltar
            }
            let bpm = meta.as_ref().map(|m| m.bpm).or(cne.as_ref().and_then(|m| m.bpm).map(|b| b as f32));
            let bpm = bpm.or(facts.as_ref().and_then(|f| f.bpm)).unwrap_or(100.0);
            let mut players = who(meta.as_ref().map_or("bf", |m| m.player.as_str()));
            if players.is_empty() {
                // A música comum de um personagem da grade também é só dele: em Darnell (a comum é do Pico) o Boyfriend
                // abre o mix dele, e não entra em 2hot nem em Blazin' com o Pico no lugar.
                players = keepers().collect();
            }
            let (start, end) = meta.as_ref().map_or(DEFAULT_PREVIEW, |m| m.preview);
            let preview = [preview_logical(&song.name), format!("songs/{}/song/Inst", song.name), format!("songs/{}/audio/Inst", song.name)]
                .into_iter()
                .find(|p| vfs.resolve_sound(p).is_some())
                .map(|p| (p, start, end));
            for (diff, stars) in diffs {
                // Psych/P-Slice: `Inst-erect.ogg` ao lado do comum, sem variação.
                let own = if common_diffs.is_none() { crate::song::difficulty_inst(&song.dir, &diff) } else { None };
                let own = own.map(|(_, inst)| format!("{}-{inst}", preview_logical(&song.name))).filter(|p| vfs.resolve_sound(p).is_some());
                rows.push(EntryRow {
                    variation: "default".into(),
                    diff,
                    stars,
                    bpm,
                    players: players.clone(),
                    preview: own.map(|p| (p, start, end)).or_else(|| preview.clone()),
                    album: meta.as_ref().map(|m| m.album.clone()).unwrap_or_default(),
                });
            }
        }
        for (Mix { variation: v, inst, difficulties }, m) in &mixes {
            let mut players = who(&m.player);
            if players.is_empty() {
                // Mix de quem não está na grade. O mix de um personagem da grade é só dele, como no V-Slice: sem a
                // música comum, escolher o Boyfriend não pode abrir o mix (cenário e elenco) de outro.
                players = keepers().collect();
            }
            let sound = preview_logical(&song.name) + &if inst.is_empty() { String::new() } else { format!("-{inst}") };
            let preview = vfs.resolve_sound(&sound).is_some().then_some((sound, m.preview.0, m.preview.1));
            let (mut ok, bad): (Vec<_>, Vec<_>) = m.entries.iter().partition(|e| playable(&e.diff, Some(difficulties)));
            bad.iter().for_each(|e| missing(&e.diff, v));
            ok.sort_by_key(|e| difficulty_rank(&e.diff));
            rows.extend(ok.into_iter().map(|e| EntryRow {
                variation: v.clone(),
                diff: e.diff.clone(),
                stars: e.stars,
                bpm: m.bpm,
                players: players.clone(),
                preview: preview.clone(),
                album: m.album.clone(),
            }));
        }
        if rows.is_empty() {
            rep.songs_skipped.push(song.name.clone());
            continue;
        }
        let icon = icon_key(roots, opponent);
        songs.push(SongRow { key: song.name.clone(), title, week: capsule_week(&song.name, &weeks, psych_weeks.len()).or_else(|| song.week.clone()).unwrap_or_default(), icon, rows });
    }

    // As dificuldades entram antes das músicas, para as setas do Freeplay andarem sempre na mesma ordem.
    let diffs = ordered_diffs(&songs);
    for d in &diffs {
        b.difficulty(bank, vfs, d);
    }
    let mut albums: Vec<Vec<String>> = Vec::with_capacity(songs.len());
    for SongRow { key, title, week, icon, mut rows } in songs {
        rows.retain(|r| diffs.contains(&r.diff));
        albums.push(rows.iter().map(|r| r.album.clone()).collect());
        let names: Vec<Vec<&str>> = rows.iter().map(|r| r.players.iter().map(String::as_str).collect()).collect();
        let entries: Vec<EntrySpec> = rows
            .iter()
            .zip(&names)
            .map(|(r, who)| EntrySpec {
                variation: &r.variation,
                diff: &r.diff,
                stars: r.stars,
                bpm: r.bpm,
                players: who,
                preview: r.preview.as_ref().map(|(sound, a, b)| PreviewSpecStr { sound, start_ms: *a, end_ms: *b }),
            })
            .collect();
        b.song(
            bank,
            vfs,
            &SongSpec { key: &key, title: &title, week_label: &week, icon_key: &icon, is_new: false, entries: &entries },
        );
        rep.songs += 1;
        rep.entries += entries.len();
    }

    let mut cat = b.finish();
    for (c, dj) in cat.chars.iter_mut().zip(djs) {
        c.dj = dj;
    }
    let mut ids: Vec<(String, u16)> = Vec::new();
    for (song, albums) in cat.songs.iter_mut().zip(albums) {
        for (e, id) in song.entries.iter_mut().zip(albums).filter(|(_, id)| !id.is_empty()) {
            e.album = ids.iter().find(|(k, _)| *k == id).map(|(_, i)| *i).unwrap_or_else(|| {
                let at = load_album(roots, bank, vfs, &id).map_or(NO_ALBUM, |a| {
                    cat.albums.push(a);
                    cat.albums.len() as u16 - 1
                });
                ids.push((id, at));
                at
            });
        }
    }

    // Personagem sem nenhuma música visível: mostra todas (evita Freeplay vazio).
    for c in cat.chars.iter_mut() {
        let sees_any = cat.songs.iter().any(|s| s.entries.iter().any(|e| c.can_play(e.players_mask)));
        if !sees_any && !cat.songs.is_empty() {
            c.show_unowned = true;
            rep.chars_forced_show_all.push(c.key.to_string());
        }
    }
    (cat, rep)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn week_ids_become_words() {
        assert_eq!(spaced_id("week1"), "week 1");
        assert_eq!(spaced_id("weekSkyMobile"), "week Sky Mobile");
        assert_eq!(spaced_id("tutorial"), "tutorial");
    }
}
