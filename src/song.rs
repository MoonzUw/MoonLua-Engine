//! Músicas em disco: dificuldades, localização do chart, listagem de
//! `assets/songs/` para o Freeplay e ordem por semana (`data/levels/*.json`
//! do FNF v0.8).
//!
//! Layouts, na ordem de busca: FNF base/Psych (`<musica>[-dif].json`), v0.8
//! (`<musica>-chart.json`) e Codename Engine:
//!
//! ```text
//! songs/<musica>/charts/<dif>.json             charts/<variante>/<dif>.json
//! songs/<musica>/meta.json, events.json        meta-<variante>.json, events-<variante>.json
//! songs/<musica>/song/Inst.ogg, Voices.ogg     Inst<sufixo>-<dif>.ogg...
//! ```
//!
//! Ids das dificuldades da Codename: o nome do arquivo; nas variantes,
//! `<variante>-<dif>` (ou só `<variante>` para `charts/erect/erect.json`).

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Difficulty {
    Easy,
    #[default]
    Normal,
    Hard,
}

impl Difficulty {
    pub const ALL: [Difficulty; 3] = [Self::Easy, Self::Normal, Self::Hard];

    pub fn index(self) -> usize {
        self as usize
    }

    /// Nome em minúsculas, como aparece no arquivo (`bopeebo-hard.json`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Easy => "easy",
            Self::Normal => "normal",
            Self::Hard => "hard",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Easy => "EASY",
            Self::Normal => "NORMAL",
            Self::Hard => "HARD",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|d| d.as_str().eq_ignore_ascii_case(s))
    }

    /// Próxima/anterior com volta (`delta` positivo = direita).
    pub fn shift(self, delta: i32) -> Self {
        let n = Self::ALL.len() as i32;
        Self::ALL[((self.index() as i32 + delta).rem_euclid(n)) as usize]
    }
}

/// As dificuldades de toda música, na ordem em que aparecem. Fora delas, só o que o mod ou o chart declarar ([`available_difficulties`]).
pub const STANDARD: [&str; 5] = ["easy", "normal", "hard", "erect", "nightmare"];

/// O nome por que uma dificuldade é conhecida: minúsculas, sem espaços nas pontas, e `night` é a `nightmare`.
pub fn canonical(difficulty: &str) -> String {
    let d = difficulty.trim().to_lowercase();
    if d == "night" { STANDARD[4].to_owned() } else { d }
}

/// Lugar de uma dificuldade na lista; as que não são de toda música empatam no fim.
pub fn difficulty_rank(difficulty: &str) -> usize {
    let d = canonical(difficulty);
    STANDARD.iter().position(|s| *s == d).unwrap_or(STANDARD.len())
}

/// Como ela se escreve na tela.
pub fn difficulty_label(difficulty: &str) -> String {
    match canonical(difficulty) {
        d if d == STANDARD[4] => "NIGHT".to_owned(),
        d => d.replace(['-', '_'], " ").to_uppercase(),
    }
}

/// Sobra de quem fez o mod, e não uma dificuldade: `hard copy`, `hard (2)`, `hard-backup`.
fn is_leftover(d: &str) -> bool {
    const WORDS: [&str; 15] = ["copy", "copia", "cópia", "copie", "kopie", "backup", "bak", "old", "oldchart", "unused", "temp", "tmp", "wip", "test", "autosave"];
    let numbered = d.strip_suffix(')').and_then(|r| r.rsplit_once('(')).is_some_and(|(_, n)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
    numbered || d.ends_with('~') || d.split(|c: char| !c.is_alphanumeric()).any(|w| WORDS.contains(&w))
}

/// Uma dificuldade achada nos arquivos da música.
struct Found {
    name: String,
    /// Está escrita no chart ou em algum arquivo do mod que diz quais são as dificuldades. Sem isto, só um nome de arquivo fala dela.
    declared: bool,
}

/// Fica com as de toda música que existem e as que alguém declarou. `lists`: o mod diz, em algum lugar, quais são as desta música? Só
/// quando não diz é que o nome de um arquivo basta. Uma música que ficaria sem nenhuma mantém o que tem.
fn settle_difficulties(found: Vec<Found>, lists: impl FnOnce() -> Option<Vec<String>>) -> Vec<String> {
    let mut all: Vec<Found> = Vec::new();
    for f in found {
        let name = canonical(&f.name);
        if name.is_empty() {
            continue;
        }
        match all.iter_mut().find(|a| a.name == name) {
            Some(a) => a.declared |= f.declared,
            None => all.push(Found { name, ..f }),
        }
    }
    let standard = |f: &Found| difficulty_rank(&f.name) < STANDARD.len();
    if all.iter().any(|f| !f.declared && !standard(f)) {
        let listed = lists();
        for f in all.iter_mut().filter(|f| !f.declared) {
            f.declared = listed.as_ref().map_or_else(|| !is_leftover(&f.name), |l| l.iter().any(|d| canonical(d) == f.name));
        }
    }
    if all.iter().any(|f| f.declared || standard(f)) {
        all.retain(|f| f.declared || standard(f));
    }
    all.sort_by_key(|f| difficulty_rank(&f.name));
    all.into_iter().map(|f| f.name).collect()
}

/// `<musica>.json` para normal, `<musica>-<dif>.json` para o resto.
pub fn chart_file_name(song: &str, difficulty: Option<&str>) -> String {
    let song = song.to_lowercase();
    match difficulty {
        Some(d) if !d.eq_ignore_ascii_case("normal") => format!("{song}-{}.json", d.to_lowercase()),
        _ => format!("{song}.json"),
    }
}

/// Ids de arquivo de uma música: minúsculo e kebab-case da Psych
/// (`"Dad Battle"` -> `dad battle`, `dad-battle`).
pub fn song_ids(name: &str) -> Vec<String> {
    let lower = name.trim().to_lowercase();
    let kebab = lower.split_whitespace().collect::<Vec<_>>().join("-");
    let mut ids = vec![lower];
    if !ids.contains(&kebab) {
        ids.push(kebab);
    }
    // Psych: a pontuação sai (`I Hate You!` -> `i-hate-you`).
    let path = crate::compat::song_path(name);
    if !ids.contains(&path) {
        ids.push(path);
    }
    ids.retain(|i| !i.is_empty() && !i.contains('/') && !i.contains(".."));
    ids
}

/// `dir/file` exato ou ignorando maiúsculas (mods feitos no Windows).
fn file_in(dir: &Path, file: &str) -> Option<PathBuf> {
    let p = dir.join(file);
    if p.is_file() {
        return Some(p);
    }
    crate::assets::find_case_insensitive(dir, file).filter(|p| p.is_file())
}

/// Pastas onde o chart de `song_dir` pode estar: a própria pasta,
/// `<raiz>/data/<id>` (Psych) e `<raiz>/[preload/]data/songs/<id>` (v0.8),
/// para cada id da música (minúsculo e kebab-case).
fn chart_dirs(song_dir: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![song_dir.to_path_buf()];
    if let (Some(name), Some(root)) = (song_dir.file_name(), song_dir.parent().and_then(Path::parent)) {
        // O que a engine guardou para o mod vence o que veio nele.
        let bases = crate::mods::overlay_of(root).filter(|o| o.is_dir()).into_iter().chain([root.to_path_buf()]);
        for base in bases {
            let ids = song_ids(&name.to_string_lossy());
            if let Some(d) = data_alias(&base, &ids).map(|a| base.join("data").join(a)).filter(|d| !dirs.contains(d)) {
                dirs.push(d);
            }
            for id in ids {
                for d in [base.join("data").join(&id), base.join("preload/data/songs").join(&id), base.join("data/songs").join(&id)] {
                    if !dirs.contains(&d) {
                        dirs.push(d);
                    }
                }
                for d in grouped_data_dirs(&base, &id) {
                    if !dirs.contains(&d) {
                        dirs.push(d);
                    }
                }
            }
        }
    }
    dirs
}

/// `data/<grupo>/<id>`: mods que mudaram a Psych para guardar as músicas numa pasta só delas dentro de `data/` (`songData/`,
/// `charts/`...). Só conta a que tem um `.json`.
fn grouped_data_dirs(root: &Path, id: &str) -> Vec<PathBuf> {
    let data = root.join("data");
    crate::assets::sub_dirs(&data)
        .into_iter()
        .filter(|g| !g.eq_ignore_ascii_case("songs"))
        .filter_map(|g| sub_dir(&data.join(g), id))
        .filter(|d| crate::assets::holds_json(d))
        .collect()
}

/// As pastas de dados da música `id` numa raiz (charts, eventos e scripts da Psych): a comum e as agrupadas.
pub fn song_data_dirs(root: &Path, id: &str) -> Vec<PathBuf> {
    let common = crate::assets::find_case_insensitive(root, &format!("data/{id}")).filter(|p| p.is_dir());
    let mut out: Vec<PathBuf> = common.into_iter().collect();
    out.extend(grouped_data_dirs(root, id));
    out
}

/// Os ids por que os arquivos da música podem ser chamados: os do nome da pasta e o da pasta de dados que só difere dele na pontuação.
fn dir_ids(song_dir: &Path) -> Vec<String> {
    let Some(name) = song_dir.file_name().map(|n| n.to_string_lossy().into_owned()) else { return Vec::new() };
    let mut ids = song_ids(&name);
    if let Some(root) = song_dir.parent().and_then(Path::parent) {
        ids.extend(data_alias(root, &ids).map(|a| a.to_lowercase()));
    }
    ids
}

/// Só as letras e os algarismos, em minúsculas: `Dad-Battle` e `dadbattle` são a mesma música.
fn squash(name: &str) -> String {
    name.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// A pasta de `data/` da música quando o nome dela não é nenhum de `ids` (`songs/dadbattle/` com `data/dad-battle/`, comum nos jogos
/// antigos). Só vale se for a única parecida, tiver um `.json` e não for de outra música de `songs/`.
fn data_alias(root: &Path, ids: &[String]) -> Option<String> {
    let want = squash(ids.first()?);
    let data = root.join("data");
    let dirs = crate::assets::sub_dirs(&data);
    if want.is_empty() || dirs.iter().any(|d| ids.iter().any(|i| i.eq_ignore_ascii_case(d))) {
        return None;
    }
    let mut close = dirs.into_iter().filter(|d| squash(d) == want);
    let found = close.next().filter(|_| close.next().is_none())?;
    let taken = crate::assets::sub_dirs(&root.join("songs")).iter().any(|s| s.eq_ignore_ascii_case(&found));
    (!taken && crate::assets::holds_json(&data.join(&found))).then_some(found)
}

/// Charts v0.8 da música com a metadata ao lado: o padrão (`<id>-chart.json`)
/// primeiro, depois as variações (`<id>-chart-erect.json`...) em ordem.
pub fn vslice_charts(song_dir: &Path) -> Vec<PathBuf> {
    let ids = dir_ids(song_dir);
    let mut out: Vec<PathBuf> = Vec::new();
    for dir in chart_dirs(song_dir) {
        for id in &ids {
            let base = format!("{id}-chart.json");
            let mut found: Vec<PathBuf> = file_in(&dir, &base).into_iter().collect();
            let prefix = format!("{id}-chart-");
            let mut vars: Vec<PathBuf> = std::fs::read_dir(&dir)
                .map(|rd| {
                    rd.flatten()
                        .map(|e| e.path())
                        .filter(|p| {
                            p.file_name().is_some_and(|f| {
                                let f = f.to_string_lossy().to_lowercase();
                                f.starts_with(&prefix) && f.ends_with(".json")
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            vars.sort();
            found.extend(vars);
            for p in found {
                if vslice_meta(&p).is_some() && !out.contains(&p) {
                    out.push(p);
                }
            }
        }
    }
    out
}

/// Variação do nome de um chart v0.8: `Some("nene")` para `<id>-chart-nene.json`; `None` = padrão ou outro formato.
fn variation_of(chart: &Path) -> Option<String> {
    crate::chart::vslice_meta_name(&chart.file_name()?.to_string_lossy())?.1
}

/// Metadata de um chart v0.8 e os remendos `_merge/` dela. Dentro das raízes do jogo vale a de maior prioridade (um mod
/// pode trocar só a metadata, ou só o chart); fora delas, a que está ao lado do chart.
pub fn vslice_meta(chart: &Path) -> Option<(PathBuf, Vec<PathBuf>)> {
    let (name, _) = crate::chart::vslice_meta_name(&chart.file_name()?.to_string_lossy())?;
    let dir = chart.parent()?;
    // A raiz mais funda que contém o chart (`mods/x/shared` antes de `mods/x`).
    let id = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let rel = crate::assets::song_roots(&id)
        .iter()
        .filter_map(|r| dir.strip_prefix(r).ok())
        .min_by_key(|r| r.components().count())
        .map(|r| format!("{}/{name}", r.to_string_lossy().replace('\\', "/")))
        .filter(|r| r.starts_with("data/"));
    let found = rel.as_deref().and_then(crate::assets::find_asset).or_else(|| file_in(dir, &name))?;
    let merges = rel.map(|r| crate::assets::installed_mods().merge_files(&r)).unwrap_or_default();
    Some((found, merges))
}

/// Lugares onde a música `song_dir` pode estar, da maior para a menor prioridade: a pasta `songs/<musica>` (exista ou
/// não) de cada mod ativo e do jogo. É o que deixa um mod trazer só uma variação (`<id>-chart-nene.json`,
/// `Inst-nene.ogg`) sem esconder o resto da música. Pasta fora do jogo (testes, linha de comando): só ela.
fn song_sites(song_dir: &Path) -> Vec<PathBuf> {
    let alone = || vec![song_dir.to_path_buf()];
    let (Some(name), Some(parent)) = (song_dir.file_name(), song_dir.parent()) else { return alone() };
    let same = |a: &Path| a == parent || a.canonicalize().is_ok_and(|a| parent.canonicalize().is_ok_and(|b| a == b));
    let roots = crate::assets::song_roots(&name.to_string_lossy());
    if !roots.iter().any(|r| same(&r.join("songs"))) {
        return alone();
    }
    let rel = format!("songs/{}", name.to_string_lossy());
    roots.iter().map(|r| crate::assets::find_case_insensitive(r, &rel).unwrap_or_else(|| r.join(&rel))).collect()
}

/// Subpastas da música que podem guardar o áudio: `song/` (Codename) e `audio/` (NightmareVision).
const AUDIO_DIRS: [&str; 2] = ["song", "audio"];

/// O áudio `file` da música: `(pasta em que ele está, arquivo)`. Em cada lugar, a pasta da música e depois [`AUDIO_DIRS`].
fn find_sound<'a>(sites: impl IntoIterator<Item = &'a PathBuf>, file: &str) -> Option<(PathBuf, PathBuf)> {
    sites.into_iter().find_map(|d| {
        let dirs = std::iter::once(d.clone()).chain(AUDIO_DIRS.iter().filter_map(|s| sub_dir(d, s)));
        dirs.into_iter().find_map(|d| crate::assets::find_song_sound(&d, file).map(|f| (d, f)))
    })
}

/// Pasta do áudio: a de maior prioridade com o `Inst` da variação, senão a do `Inst.ogg` comum, senão `song_dir`.
fn audio_site(sites: &[PathBuf], song_dir: &Path, variation: Option<&str>) -> PathBuf {
    let with = |file: String| find_sound(sites, &file).map(|(dir, _)| dir);
    variation.and_then(|v| with(format!("Inst-{v}.ogg"))).or_else(|| with("Inst.ogg".into())).unwrap_or_else(|| song_dir.to_path_buf())
}

/// A pasta da música a partir da do áudio dela, que pode ser uma de [`AUDIO_DIRS`].
pub fn folder_of_audio(audio_dir: &Path) -> Option<String> {
    let inner = AUDIO_DIRS.contains(&&*lower_name(audio_dir)) && audio_dir.parent().and_then(Path::parent).is_some_and(|p| lower_name(p) == "songs");
    let dir = if inner { audio_dir.parent()? } else { audio_dir };
    Some(dir.file_name()?.to_string_lossy().into_owned())
}

/// `None` = a música `song_dir` tem um `Inst` em algum mod ativo ou no jogo. Senão, o aviso com cada pasta procurada e, se houver, os
/// sons de outro nome que estão nelas.
pub fn missing_inst(song_dir: &Path) -> Option<String> {
    let sites = song_sites(song_dir);
    // `Inst` ou `Inst-<variação>`: um `InstNoSFX.ogg` ao lado não é a música.
    let named = |p: &PathBuf| p.file_stem().map(|s| s.to_string_lossy().to_lowercase()).is_some_and(|s| s == "inst" || s.starts_with("inst-"));
    let is_sound = |p: &PathBuf| crate::assets::SOUND_TYPES.iter().any(|e| crate::compat::has_ext(p, e));
    let inst = |d: &Path| sorted_entries(d).iter().any(|p| named(p) && is_sound(p));
    let all: Vec<PathBuf> = sites.iter().flat_map(|d| std::iter::once(d.clone()).chain(AUDIO_DIRS.iter().map(|s| d.join(s)))).collect();
    if all.iter().any(|d| inst(d)) {
        return None;
    }
    let (there, absent): (Vec<&PathBuf>, Vec<&PathBuf>) = sites.iter().partition(|d| d.is_dir());
    let show = |list: &[&PathBuf], end: &str| list.iter().map(|d| format!("{}/{end}", d.display())).collect::<Vec<_>>().join("; ");
    let mut msg = format!(
        "[audio] WARN música=\"{}\" falta=\"Inst\" procurado=\"{}\"",
        song_dir.file_name().unwrap_or_default().to_string_lossy(),
        show(&there, &format!("{{,{}/}}Inst.{{{}}}", AUDIO_DIRS.join("/,"), crate::assets::SOUND_TYPES.join(",")))
    );
    if !absent.is_empty() {
        msg += &format!(" pasta_ausente=\"{}\"", show(&absent, ""));
    }
    let mut others: Vec<String> = all.iter().flat_map(|d| sorted_entries(d)).filter(is_sound).map(|p| p.display().to_string()).collect();
    if !others.is_empty() {
        others.truncate(6);
        msg += &format!(" outros_sons=\"{}\"", others.join("; "));
    }
    Some(msg + " ação=\"sem som; nenhuma outra música entra no lugar\"")
}

/// Onde um chart de `song_dir` foi procurado, para o aviso de quem não achou nenhum.
pub fn chart_places(song_dir: &Path) -> String {
    let mut dirs: Vec<PathBuf> = Vec::new();
    for d in song_sites(song_dir).iter().filter(|d| d.is_dir()).flat_map(|d| chart_dirs(d)) {
        if !dirs.contains(&d) {
            dirs.push(d);
        }
    }
    let more = dirs.len().saturating_sub(12);
    dirs.truncate(12);
    let list = dirs.iter().map(|d| d.display().to_string()).collect::<Vec<_>>().join("; ");
    if list.is_empty() { song_dir.display().to_string() } else if more > 0 { format!("{list}; e mais {more}") } else { list }
}

/// Uma variação v0.8 pronta para tocar.
#[derive(Debug, Clone, PartialEq)]
pub struct Mix {
    /// `erect`, `pico`, `nene`...
    pub variation: String,
    /// Sufixo do `Inst-<x>.ogg`; vazio = o `Inst.ogg` comum.
    pub inst: String,
    /// Dificuldades que o chart traz, em minúsculas.
    pub difficulties: Vec<String>,
}

/// Metadata de um chart v0.8, com os remendos dos mods.
fn read_meta(chart: &Path) -> Option<serde_json::Value> {
    let (path, merges) = vslice_meta(chart)?;
    let text = crate::assets::read_text(path).ok()?;
    let json = crate::json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    crate::merge::merge_json(json, &merges, |v| Ok::<_, String>(v.clone())).ok()
}

/// Sufixo do `Inst` da variação `v`: o que a metadata diz (`characters.instrumental`; vazio = o comum) ou, se ela não
/// disser, a própria variação. `None` = o arquivo não existe em lugar nenhum.
fn mix_inst(sites: &[PathBuf], chart: &Path, v: &str) -> Option<String> {
    let named = read_meta(chart).and_then(|m| Some(m["playData"]["characters"]["instrumental"].as_str()?.trim().to_owned()));
    let suffix = named.filter(|s| !s.contains('/')).unwrap_or_else(|| v.to_owned());
    let file = if suffix.is_empty() { "Inst.ogg".to_owned() } else { format!("Inst-{suffix}.ogg") };
    find_sound(sites, &file).map(|_| suffix)
}

/// Variações v0.8 (`erect`, `pico`, `nene`...) da música com áudio, juntando mods e jogo. Sem o áudio dela a variação
/// tocaria por cima do `Inst` errado, então fica de fora, com aviso.
pub fn mixes(song_dir: &Path) -> Vec<Mix> {
    let sites = song_sites(song_dir);
    let mut out: Vec<Mix> = Vec::new();
    for chart in sites.iter().flat_map(|d| vslice_charts(d)) {
        let Some(variation) = variation_of(&chart) else { continue };
        if out.iter().any(|o| o.variation.eq_ignore_ascii_case(&variation)) {
            continue;
        }
        match mix_inst(&sites, &chart, &variation) {
            Some(inst) => out.push(Mix { variation, inst, difficulties: vslice_difficulties(&chart) }),
            None => warn_once(format!("[song] {}: variação `{variation}` sem o Inst dela; fora do Freeplay", song_dir.display())),
        }
    }
    out
}

/// Dificuldades do chart v0.8 comum da música. `None` = a música não tem chart v0.8 comum.
pub fn common_difficulties(song_dir: &Path) -> Option<Vec<String>> {
    common_chart(&song_sites(song_dir)).map(|c| vslice_difficulties(&c))
}

fn common_chart(sites: &[PathBuf]) -> Option<PathBuf> {
    sites.iter().flat_map(|d| vslice_charts(d)).find(|c| variation_of(c).is_none())
}

/// Metadata da música comum: completa o que a de uma variação não disser.
pub fn common_meta(song_dir: &Path) -> Option<serde_json::Value> {
    read_meta(&common_chart(&song_sites(song_dir))?)
}

/// `Inst-<dif>.ogg` de uma dificuldade especial num chart da Psych/P-Slice, que não tem variações: `(pasta, sufixo)`.
/// Nightmare aceita o de Erect: no FNF as duas tocam a mesma música.
pub fn difficulty_inst(song_dir: &Path, difficulty: &str) -> Option<(PathBuf, String)> {
    let names = [Some(difficulty), (difficulty == "nightmare").then_some("erect")];
    let sites = song_sites(song_dir);
    names.into_iter().flatten().filter(|n| Difficulty::parse(n).is_none()).find_map(|n| {
        let (dir, _) = find_sound(&sites, &format!("Inst-{n}.ogg"))?;
        Some((dir, n.to_owned()))
    })
}

/// Dificuldade de um chart sem o nome dela dentro (base antiga, Psych), pelo nome do arquivo; `asked` = a pedida.
pub fn file_difficulty(chart: &Path, asked: Option<&str>) -> String {
    let stem = lower_name(chart).trim_end_matches(".json").to_owned();
    let asked = asked.map(|a| a.trim().to_lowercase()).filter(|a| !a.is_empty());
    let known = asked.as_deref().into_iter().chain(["easy", "hard", "erect", "nightmare"]);
    known.into_iter().find(|d| stem.ends_with(&format!("-{d}"))).unwrap_or("normal").to_owned()
}

/// Aviso que sai uma vez por texto (o Select refaz o catálogo a cada volta do jogo).
pub(crate) fn warn_once(msg: String) {
    static SEEN: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    let mut seen = SEEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if !seen.contains(&msg) {
        eprintln!("{msg}");
        seen.push(msg);
    }
}

/// Como [`find_chart`], juntando mods e jogo ([`song_sites`]) e respeitando a variação escolhida. `None` ou
/// `"default"` = a música comum: uma variação só entra se não houver outro chart para a dificuldade e, com `"default"`
/// (a escolha do Freeplay), só se não houver chart comum nenhum.
/// Retorna `(chart, pasta_do_áudio)`.
pub fn find_song(arg: &Path, difficulty: Option<&str>, variation: Option<&str>) -> Option<(PathBuf, PathBuf)> {
    if arg.extension().is_some_and(|e| e == "json") {
        return find_chart(arg, difficulty);
    }
    let sites = song_sites(arg);
    let mut common_asked = variation.is_some_and(|v| v.trim().eq_ignore_ascii_case("default"));
    if let Some(v) = variation.map(str::trim).filter(|v| !v.is_empty() && !v.eq_ignore_ascii_case("default")) {
        let named = |c: &PathBuf| variation_of(c).is_some_and(|x| x.eq_ignore_ascii_case(v));
        if let Some(chart) = sites.iter().flat_map(|d| vslice_charts(d)).find(named) {
            let inst = mix_inst(&sites, &chart, v);
            // Chart de uma variação por cima da música comum ficaria fora de tempo.
            let common = || common_chart(&sites).is_some() && find_sound(&sites, "Inst.ogg").is_some();
            if inst.is_some() || !common() {
                let inst = inst.as_deref().unwrap_or(v);
                return Some((chart, audio_site(&sites, arg, Some(inst).filter(|i| !i.is_empty()))));
            }
            eprintln!("[chart] {}: variação `{v}` sem o Inst dela; usando a música comum", arg.display());
        } else {
            eprintln!("[chart] {}: variação `{v}` não encontrada; usando a música comum", arg.display());
        }
        common_asked = true;
    }
    let own = sites.iter().find(|d| exact_chart(d, difficulty).is_some_and(|c| variation_of(&c).is_none()));
    if common_asked && own.is_none() {
        // Escolha explícita da música comum: sem a dificuldade pedida, o chart comum escolhe outra. Um mix que tenha a
        // dificuldade não toma o lugar dela.
        if let Some(chart) = common_chart(&sites) {
            return Some((chart, audio_site(&sites, arg, None)));
        }
    }
    let any = || sites.iter().find(|d| exact_chart(d, difficulty).is_some());
    let (chart, audio) = match own.or_else(any) {
        Some(d) => find_chart(d, difficulty)?,
        None => sites.iter().find_map(|d| find_chart(d, difficulty))?,
    };
    // A Codename guarda o áudio na própria música (`song/`).
    if CodenameSite::of(&chart).is_some_and(|s| s.is_confirmed()) {
        return Some((chart, audio));
    }
    let variation = variation_of(&chart);
    let inst = variation.as_deref().and_then(|v| mix_inst(&sites, &chart, v)).or(variation);
    let audio = audio_site(&sites, &audio, inst.as_deref().filter(|i| !i.is_empty()));
    Some((chart, audio))
}

/// `<musica>-chart.json` do FNF v0.8 (com a metadata ao lado), se existir.
pub fn vslice_chart(song_dir: &Path) -> Option<PathBuf> {
    vslice_charts(song_dir).into_iter().next()
}

/// Dificuldades de um chart v0.8 (lendo só as chaves de `notes`).
fn vslice_difficulties(path: &Path) -> Vec<String> {
    let mut d: Vec<String> = crate::assets::read_text(path)
        .map(|t| crate::chart::Chart::vslice_difficulties(&t))
        .unwrap_or_default()
        .into_iter()
        .map(|d| d.to_lowercase())
        .collect();
    d.sort();
    d
}

// ---- Codename Engine

/// Subpasta `name` de `dir`, ignorando maiúsculas.
fn sub_dir(dir: &Path, name: &str) -> Option<PathBuf> {
    crate::assets::find_case_insensitive(dir, name).filter(|p| p.is_dir())
}

fn lower_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// Conteúdo de `dir` sem os ocultos, em ordem alfabética sem diferenciar maiúsculas
/// (a ordem do `read_dir` muda de máquina para máquina).
fn sorted_entries(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> =
        std::fs::read_dir(dir).map(|rd| rd.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    v.retain(|p| !lower_name(p).starts_with('.'));
    v.sort_by_cached_key(|p| (lower_name(p), p.clone()));
    v
}

/// `(nome em minúsculas sem extensão, caminho)` dos `.json` de `dir`.
fn json_stems(dir: &Path) -> Vec<(String, PathBuf)> {
    sorted_entries(dir)
        .into_iter()
        .filter(|p| p.is_file())
        .filter_map(|p| Some((lower_name(&p).strip_suffix(".json")?.to_string(), p)))
        .filter(|(stem, _)| !stem.is_empty())
        .collect()
}

/// A dificuldade de um chart em `charts/`: o nome do arquivo, sem o da música na frente.
fn chart_id(stem: &str, songs: &[String]) -> String {
    let own = songs.iter().find_map(|id| stem.strip_prefix(id.as_str())?.strip_prefix(['-', ' ', '_'])).map(str::trim).filter(|d| !d.is_empty());
    own.unwrap_or(stem).to_owned()
}

/// Charts da Codename em `<musica>/charts/`: `(id da dificuldade, arquivo)`, sem ids repetidos.
/// Primeiro os de `charts/` (na ordem do `difficulties` do `meta.json`, o resto em ordem
/// alfabética), depois os das variantes.
pub fn codename_charts(song_dir: &Path) -> Vec<(String, PathBuf)> {
    let Some(charts) = sub_dir(song_dir, "charts") else { return Vec::new() };
    // `<música>-hard.json` é a Hard; se houver também `hard.json`, vale este.
    let ids = dir_ids(song_dir);
    let mut out = json_stems(&charts);
    out.sort_by_key(|(d, _)| chart_id(d, &ids) != *d);
    out.iter_mut().for_each(|(d, _)| *d = chart_id(d, &ids));
    if out.len() > 1 {
        let order: Vec<String> = codename_meta(song_dir, None, None)
            .map(|m| m.difficulties.iter().map(|d| d.trim().to_lowercase()).collect())
            .unwrap_or_default();
        out.sort_by_key(|(d, _)| order.iter().position(|o| o == d).unwrap_or(usize::MAX));
    }
    for dir in sorted_entries(&charts).into_iter().filter(|p| p.is_dir()) {
        let var = lower_name(&dir);
        out.extend(json_stems(&dir).into_iter().map(|(d, p)| (if d == var { d } else { format!("{var}-{d}") }, p)));
    }
    // Os papéis que o mod deixa escolher ([`crate::gimmicks::Role`]) tocam o mesmo chart com outra linha.
    if let Some(rules) = song_dir.file_name().and_then(|n| Some((crate::gimmicks::GimmickFile::of_song(song_dir)?, n.to_string_lossy()))) {
        let roles = rules.0.song(&rules.1).map(|s| s.roles.keys().filter(|r| *r != crate::gimmicks::DEFAULT_ROLE).cloned().collect::<Vec<_>>());
        let common = out.clone();
        for r in roles.into_iter().flatten() {
            out.extend(common.iter().map(|(d, p)| (format!("{r}-{d}").to_lowercase(), p.clone())));
        }
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|(id, _)| seen.insert(id.clone()));
    out
}

/// Chart da Codename quando a dificuldade pedida não existe: `normal`, depois easy, hard e o
/// primeiro da lista.
fn codename_fallback(song_dir: &Path) -> Option<PathBuf> {
    let mut charts = codename_charts(song_dir);
    let pos = ["normal", "easy", "hard"].iter().find_map(|w| charts.iter().position(|(d, _)| d == w)).unwrap_or(0);
    (pos < charts.len()).then(|| charts.swap_remove(pos).1)
}

/// Onde um `.json` está no layout da Codename.
#[derive(Debug, Clone, PartialEq)]
pub struct CodenameSite {
    /// `songs/<musica>`.
    pub song_dir: PathBuf,
    pub variant: Option<String>,
    /// Nome do arquivo sem `.json`.
    pub difficulty: String,
}

impl CodenameSite {
    /// `<musica>/charts/<dif>.json` ou `<musica>/charts/<variante>/<dif>.json`; só pelo caminho.
    pub fn of(chart: &Path) -> Option<Self> {
        let difficulty = chart.file_stem()?.to_string_lossy().into_owned();
        let parent = chart.parent()?;
        if lower_name(parent) == "charts" {
            return Some(Self { song_dir: parent.parent()?.to_path_buf(), variant: None, difficulty });
        }
        let charts = parent.parent().filter(|p| lower_name(p) == "charts")?;
        let variant = parent.file_name()?.to_string_lossy().into_owned();
        Some(Self { song_dir: charts.parent()?.to_path_buf(), variant: Some(variant), difficulty })
    }

    /// A pasta da música tem mesmo a cara da Codename (`song/` ou `meta.json`) ou do NightmareVision de agora, que usa as mesmas
    /// pastas (`charts/` com `audio/`), e não é só um chart de outra engine guardado numa pasta chamada `charts`.
    pub fn is_confirmed(&self) -> bool {
        AUDIO_DIRS.iter().any(|d| sub_dir(&self.song_dir, d).is_some()) || file_in(&self.song_dir, crate::mods::CODENAME_META).is_some()
    }

    /// Nome da pasta da música.
    pub fn folder(&self) -> String {
        self.song_dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    }

    /// `events.json` da música, ou `events-<variante>.json` numa variante.
    pub fn events_file(&self) -> Option<PathBuf> {
        let name = match &self.variant {
            Some(v) => format!("events-{v}.json"),
            None => "events.json".to_string(),
        };
        file_in(&self.song_dir, &name)
    }
}

/// `meta.json` da Codename, do mais específico para o geral: `meta-<variante>-<dif>`,
/// `meta-<variante>`, `meta-<dif>`, `meta`. Arquivo inválido = aviso e tenta o próximo.
pub fn codename_meta(song_dir: &Path, variant: Option<&str>, difficulty: Option<&str>) -> Option<crate::mods::SongMeta> {
    let mut names = Vec::new();
    if let Some(v) = variant {
        names.extend(difficulty.map(|d| format!("meta-{v}-{d}.json")));
        names.push(format!("meta-{v}.json"));
    }
    names.extend(difficulty.map(|d| format!("meta-{d}.json")));
    names.push(crate::mods::CODENAME_META.to_string());
    // O NightmareVision guarda o `meta.json` em `data/`.
    names.iter().filter_map(|n| file_in(song_dir, n).or_else(|| file_in(&sub_dir(song_dir, "data")?, n))).find_map(|p| {
        let v = crate::assets::read_text(&p)
            .ok()
            .and_then(|t| crate::json::from_str::<serde_json::Value>(t.trim_start_matches('\u{feff}')).ok())
            .filter(serde_json::Value::is_object);
        if v.is_none() {
            eprintln!("[chart] {} inválido; ignorado", p.display());
        }
        v.map(|v| crate::mods::SongMeta::from_value(&v))
    })
}

/// Algum som `<prefix>*` em `dir`.
fn has_sound(dir: &Path, prefix: &str) -> bool {
    std::fs::read_dir(dir).is_ok_and(|rd| {
        rd.flatten().any(|e| {
            let n = e.file_name().to_string_lossy().to_lowercase();
            n.starts_with(prefix) && n.rsplit_once('.').is_some_and(|(_, e)| crate::assets::SOUND_TYPES.contains(&e))
        })
    })
}

/// Pasta do áudio de uma música da Codename: `<musica>/song/` (ou `audio/`, no NightmareVision); sem `Inst` lá, a própria pasta da
/// música, se o tiver.
pub fn codename_audio_dir(song_dir: &Path) -> PathBuf {
    let own: Vec<PathBuf> = AUDIO_DIRS.iter().filter_map(|d| sub_dir(song_dir, d)).collect();
    match own.iter().find(|d| has_sound(d, "inst")).or(own.first()) {
        Some(s) if has_sound(s, "inst") || !has_sound(song_dir, "inst") => s.clone(),
        _ => song_dir.to_path_buf(),
    }
}

/// Variação de áudio para o `audio.rs` (`Inst-<var>.ogg` / `Voices[-<voz>]-<var>.ogg`), na ordem da
/// Codename: `<sufixo>-<dif>` e depois só `<sufixo>`. `stems` = vozes separadas por strumline.
/// O `audio.rs` recebe uma variação só: se a do `Inst` existir, vale também para as vozes.
pub fn codename_audio_variation(audio_dir: &Path, meta: &crate::mods::SongMeta, difficulty: &str, stems: &[&str]) -> Option<String> {
    let candidates = |suffix: &Option<String>| {
        let s = suffix.as_deref().unwrap_or("").trim();
        [format!("{s}-{difficulty}"), s.to_string()].into_iter().filter_map(|v| v.strip_prefix('-').map(str::to_string)).filter(|v| !v.is_empty())
    };
    let exists = |file: String| crate::assets::find_song_sound(audio_dir, &file).is_some();
    candidates(&meta.inst_suffix).find(|v| exists(format!("Inst-{v}.ogg"))).or_else(|| {
        candidates(&meta.vocals_suffix)
            .find(|v| exists(format!("Voices-{v}.ogg")) || stems.iter().any(|s| exists(format!("Voices-{s}-{v}.ogg"))))
    })
}

/// Arquivos da Codename na raiz da música que não são charts.
fn is_song_data(p: &Path, ids: &[String]) -> bool {
    let n = lower_name(p);
    let own = ids.iter().any(|id| n.strip_prefix(id.as_str()).is_some_and(|r| r.starts_with(['-', '.'])));
    !own && (n == "meta.json" || n == "events.json" || n.starts_with("meta-") || n.starts_with("events-"))
}

/// `.json` soltos na pasta da música que podem ser um chart, em ordem.
fn loose_charts(song_dir: &Path) -> Vec<PathBuf> {
    let ids = dir_ids(song_dir);
    let jsons = |dir: &Path| {
        let mut v: Vec<PathBuf> = std::fs::read_dir(dir).map(|rd| rd.flatten().map(|e| e.path()).collect()).unwrap_or_default();
        v.retain(|p| p.extension().is_some_and(|e| e == "json") && !is_song_data(p, &ids));
        v.sort();
        v
    };
    let own = jsons(song_dir);
    if !own.is_empty() {
        return own;
    }
    // Pasta de dados da música com o chart noutro nome (`promotion/somari-hard.json`): só o que é mesmo um chart.
    let dirs = chart_dirs(song_dir);
    dirs[1..].iter().flat_map(|d| jsons(d)).filter(|p| crate::compat::is_old_chart(p)).collect()
}

/// Chart exato para a dificuldade, sem fallback (formato antigo/Psych, v0.8,
/// incluindo variações como `erect`/`nightmare`, ou Codename).
pub fn exact_chart(song_dir: &Path, difficulty: Option<&str>) -> Option<PathBuf> {
    let want = difficulty.unwrap_or("normal").trim().to_lowercase();
    let ids = dir_ids(song_dir);
    for dir in chart_dirs(song_dir) {
        for id in &ids {
            let mut files = vec![chart_file_name(id, Some(&want))];
            if want == "normal" {
                files.push(format!("{id}-normal.json"));
            }
            if let Some(p) = files.iter().find_map(|f| file_in(&dir, f)) {
                return Some(p);
            }
        }
    }
    vslice_charts(song_dir)
        .into_iter()
        .find(|v| vslice_difficulties(v).contains(&want))
        .or_else(|| codename_charts(song_dir).into_iter().find(|(d, _)| *d == want).map(|(_, p)| p))
}

/// O chart que [`find_song`] abre para `difficulty` (qualquer nome: `erect`, `insane`...) é mesmo dela? `false` quando ele
/// cairia em outra dificuldade ou quando o arquivo de nome parecido não é um chart (`<id>-dialogue.json`).
pub fn has_difficulty(song_dir: &Path, difficulty: &str, variation: Option<&str>) -> bool {
    let want = on_disk(song_dir, difficulty);
    let Some((chart, _)) = find_song(song_dir, Some(&want), variation) else { return false };
    let file = lower_name(&chart);
    if crate::chart::vslice_meta_name(&file).is_some() {
        return vslice_difficulties(&chart).contains(&want);
    }
    let named = file.strip_suffix(".json").is_some_and(|s| s.ends_with(&format!("-{want}")))
        || codename_charts(song_dir).iter().any(|(d, p)| *d == want && *p == chart);
    named && crate::chart::Chart::from_file_difficulty(&chart, Some(&want)).is_ok_and(|c| !c.notes.is_empty())
}

/// As dificuldades da música: primeiro as de [`STANDARD`] que ela tem, depois as que o mod ou o chart declara (`insane`, `mx-hard`...),
/// sem repetir e sem as sobras (`missingno-hard copy.json`).
///
/// Quem declara: o próprio chart do v0.8, o `meta.json` e as variantes da Codename, os papéis de `gimmicks.json` e o `difficulties` da
/// semana da Psych (vazio = as três comuns, como lá). Um mod que não diz nada sobre a música é lido pelos nomes dos arquivos.
pub fn available_difficulties(song_dir: &Path) -> Vec<String> {
    let ids = dir_ids(song_dir);
    let mut found: Vec<Found> = Vec::new();
    let mut push = |name: String, declared: bool| found.push(Found { name, declared });
    for dir in chart_dirs(song_dir) {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        let mut names: Vec<String> = rd.flatten().map(|e| e.file_name().to_string_lossy().to_lowercase()).collect();
        names.sort();
        for n in names {
            let Some(stem) = n.strip_suffix(".json") else { continue };
            for id in &ids {
                if stem == id {
                    push("normal".into(), false);
                } else if let Some(d) = stem.strip_prefix(id.as_str()).and_then(|r| r.strip_prefix('-')) {
                    if !d.starts_with("chart") && !d.starts_with("metadata") && !d.contains('-') && d != "events" {
                        push(d.to_string(), false);
                    }
                }
            }
        }
    }
    for v in vslice_charts(song_dir) {
        for d in vslice_difficulties(&v) {
            push(d, true);
        }
    }
    let codename = codename_charts(song_dir);
    for (d, _) in &codename {
        push(d.clone(), false);
    }
    settle_difficulties(found, || {
        if codename.is_empty() {
            return week_difficulties(song_dir);
        }
        let own = codename_meta(song_dir, None, None).map(|m| m.difficulties).filter(|d| !d.is_empty())?;
        // As variantes e os papéis são declarados pelo lugar em que estão.
        let base = sub_dir(song_dir, "charts").map(|c| json_stems(&c)).unwrap_or_default();
        let placed = codename.iter().map(|c| c.0.clone()).filter(|d| !is_leftover(d) && base.iter().all(|(b, _)| chart_id(b, &ids) != *d));
        Some(own.into_iter().chain(placed).collect())
    })
}

/// As dificuldades para onde se pode ir a partir da variação `variation` da música: `(dificuldade, variação)`. No v0.8, as de outra variação
/// também contam quando ela é do mesmo personagem (`erect` e `nightmare` costumam ser uma à parte).
pub fn difficulty_choices(song_dir: &Path, variation: Option<&str>) -> Vec<(String, Option<String>)> {
    let own = variation.map(str::trim).filter(|v| !v.is_empty() && !v.eq_ignore_ascii_case("default"));
    let charts: Vec<PathBuf> = song_sites(song_dir).iter().flat_map(|d| vslice_charts(d)).collect();
    if charts.is_empty() {
        return available_difficulties(song_dir).into_iter().map(|d| (d, variation.map(str::to_owned))).collect();
    }
    let player = |c: &PathBuf| read_meta(c).and_then(|m| m["playData"]["characters"]["player"].as_str().map(str::to_owned)).unwrap_or_else(|| "bf".to_owned());
    let playable: Vec<String> = mixes(song_dir).into_iter().map(|m| m.variation).collect();
    let mut sides: Vec<(Option<String>, &PathBuf)> = Vec::new();
    for c in &charts {
        let v = variation_of(c);
        let ready = v.as_ref().is_none_or(|v| playable.contains(v));
        if ready && !sides.iter().any(|(o, _)| *o == v) {
            sides.push((v, c));
        }
    }
    let Some(here) = sides.iter().position(|(v, _)| v.as_deref() == own) else { return Vec::new() };
    // A de agora primeiro: no empate, fica-se nela.
    sides[..=here].rotate_right(1);
    let who = player(sides[0].1);
    let mut out: Vec<(String, Option<String>)> = Vec::new();
    for (v, c) in &sides {
        if player(c) != who {
            continue;
        }
        for d in settle_difficulties(vslice_difficulties(c).into_iter().map(|name| Found { name, declared: true }).collect(), || None) {
            if !out.iter().any(|(o, _)| *o == d) {
                out.push((d, Some(v.clone().unwrap_or_else(|| "default".to_owned()))));
            }
        }
    }
    out.sort_by_key(|(d, _)| difficulty_rank(d));
    out
}

/// O `difficulties` da semana da Psych que tem a música, no mesmo mod. Sem o campo, as três comuns. `None` = nenhuma semana a cita.
fn week_difficulties(song_dir: &Path) -> Option<Vec<String>> {
    let (name, root) = (song_dir.file_name()?.to_string_lossy(), song_dir.parent()?.parent()?);
    let dirs: Vec<PathBuf> = crate::mods::overlay_of(root).into_iter().chain([root.to_path_buf()]).flat_map(|r| WEEK_DIRS.map(|w| r.join(w))).filter(|d| d.is_dir()).collect();
    let week = psych_weeks_in(&dirs).into_iter().find(|w| w.song(&name).is_some())?;
    Some(if week.difficulties.is_empty() { Difficulty::ALL.map(|d| d.as_str().to_owned()).into() } else { week.difficulties })
}

/// O nome com que `difficulty` está nos arquivos da música: só difere na `nightmare` que o mod chama de `night`.
pub fn on_disk(song_dir: &Path, difficulty: &str) -> String {
    let want = canonical(difficulty);
    let night = want == STANDARD[4] && song_dir.is_dir() && exact_chart(song_dir, Some(&want)).is_none() && exact_chart(song_dir, Some("night")).is_some();
    if night { "night".to_owned() } else { want }
}

/// Procura o chart no layout base (`songs/<musica>/<musica>[-dif].json`) e no
/// da Psych (`data/<musica>/<musica>[-dif].json`), depois o v0.8 e o da
/// Codename (`songs/<musica>/charts/<dif>.json`, áudio em `song/`). Se não achar a
/// dificuldade, usa outra do mesmo formato ou qualquer `.json` da pasta.
/// Retorna `(chart, pasta_do_áudio)`. `arg` também pode ser o próprio `.json`.
pub fn find_chart(arg: &Path, difficulty: Option<&str>) -> Option<(PathBuf, PathBuf)> {
    if arg.extension().is_some_and(|e| e == "json") {
        let parent = arg.parent()?;
        // Áudio ao lado do chart vence; senão, o `song/` do layout da Codename.
        let audio = CodenameSite::of(arg)
            .filter(|_| !has_sound(parent, "inst"))
            .map(|s| codename_audio_dir(&s.song_dir))
            .filter(|d| has_sound(d, "inst"));
        return Some((arg.to_path_buf(), audio.unwrap_or_else(|| parent.to_path_buf())));
    }
    if let Some(path) = exact_chart(arg, difficulty) {
        let codename = sub_dir(arg, "charts").is_some_and(|c| path.starts_with(c));
        return Some((path, if codename { codename_audio_dir(arg) } else { arg.to_path_buf() }));
    }
    // v0.8 sem a dificuldade pedida: o próprio chart escolhe outra.
    if let Some(path) = vslice_chart(arg) {
        return Some((path, arg.to_path_buf()));
    }
    if let Some(path) = codename_fallback(arg) {
        return Some((path, codename_audio_dir(arg)));
    }
    // Falta a dificuldade pedida: antes de um `.json` qualquer da pasta (um rascunho, um diálogo), as que têm nome de dificuldade.
    // `<música>.json` é o normal, e é o que o jogo do mod abre quando ele só tem uma.
    let known = [Difficulty::Normal, Difficulty::Hard, Difficulty::Easy].into_iter().find_map(|d| exact_chart(arg, Some(d.as_str())));
    Some((known.or_else(|| loose_charts(arg).into_iter().next())?, arg.to_path_buf()))
}

/// Uma subpasta de `assets/songs/`.
#[derive(Debug, Clone, PartialEq)]
pub struct SongEntry {
    /// Nome da pasta (`bopeebo`).
    pub name: String,
    pub dir: PathBuf,
    /// Chart exato existe para Easy/Normal/Hard.
    pub charts: [bool; 3],
    /// Algum `.json` na pasta (usado como fallback de dificuldade).
    pub any_json: bool,
    /// Tem chart fora das variações do v0.8 (`false` = a pasta só traz mixes, ou só áudio).
    pub default_chart: bool,
    pub has_inst: bool,
    pub has_voices: bool,
    /// Dificuldades fora de Easy/Normal/Hard (`erect`, `nightmare`, `insane`...).
    pub extra_difficulties: Vec<String>,
    /// Nome da semana (`"SPOOKY MONTH"`), se estiver em algum `data/levels`.
    pub week: Option<String>,
}

impl SongEntry {
    pub fn scan(dir: &Path) -> Option<Self> {
        let name = dir.file_name()?.to_string_lossy().into_owned();
        let charts = Difficulty::ALL.map(|d| exact_chart(dir, Some(d.as_str())).is_some());
        let extra_difficulties =
            available_difficulties(dir).into_iter().filter(|d| Difficulty::parse(d).is_none()).collect();
        let codename = codename_fallback(dir).map(|_| codename_audio_dir(dir));
        let own = |c: &PathBuf| variation_of(c).is_none();
        let default_chart = codename.is_some()
            || vslice_charts(dir).iter().any(own)
            || Difficulty::ALL.iter().any(|d| exact_chart(dir, Some(d.as_str())).is_some_and(|c| own(&c)))
            || loose_charts(dir).iter().any(own);
        let any_json = codename.is_some() || vslice_chart(dir).is_some() || !loose_charts(dir).is_empty();
        // `Voices.ogg` ou as vozes separadas do v0.8/Psych 1.0 (`Voices-bf.ogg`...).
        let has_voices = has_sound(dir, "voices") || codename.as_ref().is_some_and(|d| has_sound(d, "voices"));
        Some(Self {
            name,
            dir: dir.to_path_buf(),
            charts,
            any_json,
            default_chart,
            has_inst: find_sound([&dir.to_path_buf()], "Inst.ogg").is_some() || codename.as_ref().is_some_and(|d| has_sound(d, "inst")),
            has_voices,
            extra_difficulties,
            week: None,
        })
    }

    pub fn has_chart(&self, d: Difficulty) -> bool {
        self.charts[d.index()]
    }

    pub fn has_any_chart(&self) -> bool {
        self.any_json || self.charts.iter().any(|c| *c)
    }

    /// `"dad-battle"` -> `"Dad Battle"`.
    pub fn display_name(&self) -> String {
        self.name
            .split(['-', '_', ' '])
            .filter(|w| !w.is_empty())
            .map(|w| {
                let mut c = w.chars();
                match c.next() {
                    Some(f) => f.to_uppercase().chain(c).collect::<String>(),
                    None => String::new(),
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// Lista as subpastas de `songs_dir` (ignora ocultas), em ordem alfabética.
pub fn discover_songs(songs_dir: &Path) -> Vec<SongEntry> {
    let Ok(rd) = std::fs::read_dir(songs_dir) else { return Vec::new() };
    let mut songs: Vec<SongEntry> = rd
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .filter_map(|e| SongEntry::scan(&e.path()))
        .collect();
    songs.sort_by_key(|s| s.name.to_lowercase());
    songs
}

/// Músicas de várias pastas `songs/` (a primeira tem prioridade: mesmo nome, ignorando maiúsculas, fica só a
/// dela), em ordem alfabética. Uma pasta que só traz variações (mixes) ou áudio não esconde a música completa de
/// outra pasta: ela é a representante, e [`find_song`] junta as duas.
pub fn discover_songs_in(dirs: &[PathBuf]) -> Vec<SongEntry> {
    let mut songs: Vec<SongEntry> = Vec::new();
    add_songs(&mut songs, dirs.iter().flat_map(|d| discover_songs(d)));
    songs.sort_by_key(|s| s.name.to_lowercase());
    songs
}

/// Soma `more` (de prioridade menor) a `songs`, com a regra de [`discover_songs_in`].
fn add_songs(songs: &mut Vec<SongEntry>, more: impl Iterator<Item = SongEntry>) {
    for s in more {
        match songs.iter_mut().find(|o| o.name.eq_ignore_ascii_case(&s.name)) {
            None => songs.push(s),
            Some(o) if !o.default_chart && s.default_chart => *o = s,
            Some(_) => {}
        }
    }
}

/// [`discover_songs`] somando as músicas dos mods ativos quando `songs_dir` é a pasta padrão
/// (`assets/songs`), e as das semanas expostas de `dependencies/`; mod vence o base, que vence o pacote.
pub fn discover_songs_with_mods(songs_dir: &Path) -> Vec<SongEntry> {
    let mut songs = discover_songs_in(&crate::assets::song_dirs(songs_dir));
    if crate::assets::is_default_songs_dir(songs_dir) {
        let extra = crate::assets::dependency_song_dirs();
        add_songs(&mut songs, extra.iter().filter_map(|d| SongEntry::scan(d)));
        songs.sort_by_key(|s| s.name.to_lowercase());
    }
    songs
}

/// Semanas em uso ([`crate::assets::levels`]), já ordenadas; depois delas, as da Psych (`weeks/*.json`).
pub fn active_weeks() -> Vec<Week> {
    let levels = crate::assets::levels();
    let mut weeks: Vec<Week> = levels.iter().filter_map(|(id, v)| week_from_value(id, v)).collect();
    weeks.sort_by_key(|w| week_sort_key(&w.id));
    crate::week_order::arrange(&mut weeks, &levels, |w| &w.id);
    weeks.extend(psych_weeks_in(&psych_week_dirs(&crate::assets::default_roots())).into_iter().map(|w| w.week));
    weeks
}

/// Onde ficam as semanas em JSON com a forma da Psych: `weeks/`, e `data/weeks/` no NightmareVision de agora.
const WEEK_DIRS: [&str; 2] = ["weeks", "data/weeks"];

/// As pastas de semanas ([`WEEK_DIRS`]) de `roots`, na ordem delas.
pub fn psych_week_dirs(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for d in roots.iter().flat_map(|r| WEEK_DIRS.iter().filter_map(|w| crate::assets::find_case_insensitive(r, w))) {
        if d.is_dir() && !out.contains(&d) {
            out.push(d);
        }
    }
    out
}

/// Uma semana da Psych (`weeks/<id>.json`).
#[derive(Debug, Clone, PartialEq)]
pub struct PsychWeek {
    pub week: Week,
    pub songs: Vec<PsychSong>,
    /// `"difficulties": "Easy, Normal, Insane"` ou uma lista. Vazio = as três comuns.
    pub difficulties: Vec<String>,
}

/// Uma linha de `songs` da semana: `["Dad Battle", "dad", [146, 113, 253]]`.
#[derive(Debug, Clone, PartialEq)]
pub struct PsychSong {
    pub title: String,
    /// Ícone de vida mostrado no Freeplay.
    pub icon: Option<String>,
}

impl PsychWeek {
    pub fn from_value(id: &str, v: &serde_json::Value) -> Option<Self> {
        let text = |x: Option<&serde_json::Value>| x.and_then(|x| x.as_str()).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
        let songs: Vec<PsychSong> = v
            .get("songs")?
            .as_array()?
            .iter()
            .filter_map(|s| Some(PsychSong { title: text(s.get(0))?, icon: text(s.get(1)) }))
            .collect();
        let name = text(v.get("storyName")).or_else(|| text(v.get("weekName"))).unwrap_or_else(|| id.to_owned());
        let week = Week { id: id.into(), name, songs: songs.iter().flat_map(|s| song_ids(&s.title)).collect() };
        let listed = match v.get("difficulties") {
            Some(serde_json::Value::Array(a)) => a.iter().filter_map(|d| d.as_str()).collect::<Vec<_>>().join(","),
            d => text(d).unwrap_or_default(),
        };
        let difficulties = listed.split(',').map(canonical).filter(|d| !d.is_empty()).collect();
        (!songs.is_empty()).then_some(Self { week, songs, difficulties })
    }

    /// A linha da música da pasta `folder` (`dad-battle` ou `Dad Battle`).
    pub fn song(&self, folder: &str) -> Option<&PsychSong> {
        self.songs.iter().find(|s| same_song(&s.title, folder))
    }
}

/// `a` e `b` são a mesma música, no nome com espaços ou em kebab-case?
fn same_song(a: &str, b: &str) -> bool {
    let b = song_ids(b);
    song_ids(a).iter().any(|i| b.contains(i))
}

/// Semanas da Psych de várias pastas `weeks/`, na ordem delas. Em cada uma: a de `weekList.txt`, depois a alfabética. JSON
/// inválido ou de outro formato é ignorado.
pub fn psych_weeks_in(dirs: &[PathBuf]) -> Vec<PsychWeek> {
    let mut out: Vec<PsychWeek> = Vec::new();
    for dir in dirs {
        let list = crate::assets::read_text(dir.join("weekList.txt")).unwrap_or_default().to_lowercase();
        let listed: Vec<&str> = list.lines().map(str::trim).collect();
        let mut files = json_stems(dir);
        files.sort_by_key(|(id, _)| listed.iter().position(|l| l.eq_ignore_ascii_case(id)).unwrap_or(usize::MAX));
        for (id, path) in files {
            let Ok(text) = crate::assets::read_text(&path) else { continue };
            match crate::json::from_str(text.trim_start_matches('\u{feff}')) {
                Ok(v) => out.extend(PsychWeek::from_value(&id, &v)),
                Err(e) => eprintln!("[weeks] {}: {e}", path.display()),
            }
        }
    }
    out
}

/// Uma semana do v0.8 (`data/levels/<id>.json`).
#[derive(Debug, Clone, PartialEq)]
pub struct Week {
    pub id: String,
    pub name: String,
    pub songs: Vec<String>,
}

pub fn parse_week(id: &str, text: &str) -> Option<Week> {
    week_from_value(id, &crate::json::from_str(text.trim_start_matches('\u{feff}')).ok()?)
}

fn week_from_value(id: &str, v: &serde_json::Value) -> Option<Week> {
    let songs = v.get("songs")?.as_array()?.iter().filter_map(|s| s.as_str().map(str::to_lowercase)).collect();
    let name = v.get("name").and_then(|n| n.as_str()).unwrap_or(id).to_string();
    Some(Week { id: id.into(), name, songs })
}

/// Ordem das semanas: tutorial, week1..N, weekend1..N, o resto por nome.
pub fn week_sort_key(id: &str) -> (u32, String) {
    if id == "tutorial" {
        (0, String::new())
    } else if let Some(n) = id.strip_prefix("weekend").and_then(|n| n.parse::<u32>().ok()) {
        (1000 + n, String::new())
    } else if let Some(n) = id.strip_prefix("week").and_then(|n| n.parse::<u32>().ok()) {
        (n, String::new())
    } else {
        (10_000, id.to_string())
    }
}

/// Lê todas as semanas de `levels_dir`, já ordenadas.
pub fn load_weeks(levels_dir: &Path) -> Vec<Week> {
    let Ok(rd) = std::fs::read_dir(levels_dir) else { return Vec::new() };
    let mut weeks: Vec<Week> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .filter_map(|p| {
            let id = p.file_stem()?.to_string_lossy().into_owned();
            parse_week(&id, &crate::assets::read_text(&p).ok()?)
        })
        .collect();
    weeks.sort_by_key(|w| week_sort_key(&w.id));
    weeks
}

/// Semanas de várias pastas `data/levels` (a primeira vence no mesmo id), já ordenadas.
pub fn load_weeks_in(levels_dirs: &[PathBuf]) -> Vec<Week> {
    let mut seen = std::collections::HashSet::new();
    let mut weeks: Vec<Week> = levels_dirs.iter().flat_map(|d| load_weeks(d)).filter(|w| seen.insert(w.id.clone())).collect();
    weeks.sort_by_key(|w| week_sort_key(&w.id));
    weeks
}

/// Ordena as músicas pela ordem das semanas (as de fora vão para o fim, em
/// ordem alfabética) e preenche `week`.
pub fn order_by_weeks(songs: &mut [SongEntry], weeks: &[Week]) {
    let pos = |name: &str| {
        let n = name.to_lowercase();
        weeks.iter().enumerate().find_map(|(wi, w)| w.songs.iter().position(|s| *s == n).map(|si| (wi, si, w.name.clone())))
    };
    for s in songs.iter_mut() {
        s.week = pos(&s.name).map(|p| p.2);
    }
    songs.sort_by_key(|s| match pos(&s.name) {
        Some((wi, si, _)) => (0, wi, si, String::new()),
        None => (1, 0, 0, s.name.to_lowercase()),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let p = std::env::temp_dir().join(format!("moonlua-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn difficulty_cycle_and_names() {
        assert_eq!(Difficulty::default(), Difficulty::Normal);
        assert_eq!(Difficulty::Hard.shift(1), Difficulty::Easy);
        assert_eq!(Difficulty::Easy.shift(-1), Difficulty::Hard);
        assert_eq!(Difficulty::parse("HARD"), Some(Difficulty::Hard));
        assert_eq!(chart_file_name("Bopeebo", Some("normal")), "bopeebo.json");
        assert_eq!(chart_file_name("bopeebo", Some("Hard")), "bopeebo-hard.json");
        assert_eq!(chart_file_name("bopeebo", None), "bopeebo.json");
    }

    #[test]
    fn a_draft_never_takes_the_place_of_the_song() {
        let root = temp_root("rascunho");
        let song = root.join("unbeatable");
        std::fs::create_dir_all(&song).unwrap();
        let name = |d: &str| find_chart(&song, Some(d)).map(|(p, _)| p.file_name().unwrap().to_string_lossy().into_owned());
        std::fs::write(song.join("unbeatable-antigo.json"), "{}").unwrap();
        assert_eq!(name("hard").as_deref(), Some("unbeatable-antigo.json"), "sem outro, serve o que houver");
        std::fs::write(song.join("unbeatable.json"), "{}").unwrap();
        assert_eq!(name("hard").as_deref(), Some("unbeatable.json"));
        std::fs::write(song.join("unbeatable-hard.json"), "{}").unwrap();
        assert_eq!((name("hard").as_deref(), name("easy").as_deref()), (Some("unbeatable-hard.json"), Some("unbeatable.json")));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn merges_song_dirs_and_weeks_with_priority() {
        let root = temp_root("songmerge");
        for d in ["mod/songs/Bopeebo", "mod/songs/novo", "base/songs/bopeebo", "base/songs/fresh"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        let songs = discover_songs_in(&[root.join("mod/songs"), root.join("base/songs"), root.join("nada")]);
        let names: Vec<_> = songs.iter().map(|s| (s.name.as_str(), s.dir.starts_with(root.join("mod")))).collect();
        assert_eq!(names, [("Bopeebo", true), ("fresh", false), ("novo", true)]);

        for d in ["mod/levels", "base/levels"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        std::fs::write(root.join("mod/levels/week1.json"), r#"{"name":"MOD","songs":["novo"]}"#).unwrap();
        std::fs::write(root.join("base/levels/week1.json"), r#"{"name":"BASE","songs":["bopeebo"]}"#).unwrap();
        std::fs::write(root.join("base/levels/tutorial.json"), r#"{"songs":["tutorial"]}"#).unwrap();
        std::fs::write(root.join("mod/levels/quebrada.json"), "{ nao").unwrap();
        let weeks = load_weeks_in(&[root.join("mod/levels"), root.join("base/levels")]);
        let ids: Vec<_> = weeks.iter().map(|w| (w.id.as_str(), w.name.as_str())).collect();
        assert_eq!(ids, [("tutorial", "tutorial"), ("week1", "MOD")]);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn discovers_song_folders_and_charts() {
        let root = temp_root("songs");
        let songs = root.join("songs");
        for d in ["bopeebo", "Dad-Battle", ".oculta"] {
            std::fs::create_dir_all(songs.join(d)).unwrap();
        }
        std::fs::write(songs.join("bopeebo/bopeebo.json"), "{}").unwrap();
        std::fs::write(songs.join("bopeebo/bopeebo-hard.json"), "{}").unwrap();
        std::fs::write(songs.join("bopeebo/Inst.ogg"), b"").unwrap();
        std::fs::write(songs.join("not-a-dir.txt"), b"").unwrap();
        // Layout Psych: chart em data/<musica>/
        std::fs::create_dir_all(root.join("data/dad-battle")).unwrap();
        std::fs::write(root.join("data/dad-battle/dad-battle-easy.json"), "{}").unwrap();

        let list = discover_songs(&songs);
        let names: Vec<_> = list.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["bopeebo", "Dad-Battle"]);
        let bop = &list[0];
        assert_eq!(bop.charts, [false, true, true]);
        assert!(bop.has_inst && !bop.has_voices);
        assert_eq!(list[1].display_name(), "Dad Battle");
        assert!(list[1].has_chart(Difficulty::Easy));

        let (chart, audio) = find_chart(&songs.join("bopeebo"), Some("hard")).unwrap();
        assert!(chart.ends_with("bopeebo-hard.json"));
        assert_eq!(audio, songs.join("bopeebo"));
        // Dificuldade ausente cai em outro .json da pasta.
        let (chart, _) = find_chart(&songs.join("bopeebo"), Some("easy")).unwrap();
        assert!(chart.ends_with("bopeebo-hard.json") || chart.ends_with("bopeebo.json"));
        assert!(discover_songs(&root.join("nao-existe")).is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn psych_weeks_give_order_title_and_icon() {
        let root = temp_root("psychweeks");
        std::fs::create_dir_all(root.join("weeks")).unwrap();
        let week = |f: &str, t: &str| std::fs::write(root.join("weeks").join(f), t).unwrap();
        week("a.json", r#"{"songs":[["Late Song","mom",[1,2,3]]],"storyName":"","weekName":"Second"}"#);
        week("b.json", r#"{"songs":[["Dad Battle","dad",[1,2,3]],["Solo"],[3],"x"],"storyName":"Daddy"}"#);
        week("c.json", "{");
        week("d.json", r#"{"songs":["bopeebo"]}"#); // formato do v0.8: não é daqui
        week("weekList.txt", "B\r\na\r\n");
        let w = psych_weeks_in(&[root.join("weeks"), root.join("nada")]);
        assert_eq!(w.iter().map(|w| (w.week.id.as_str(), w.week.name.as_str())).collect::<Vec<_>>(), [("b", "Daddy"), ("a", "Second")]);
        assert_eq!(w[0].song("dad-battle"), Some(&PsychSong { title: "Dad Battle".into(), icon: Some("dad".into()) }));
        assert_eq!(w[0].song("SOLO").and_then(|s| s.icon.as_deref()), None);
        assert!(w[0].song("late-song").is_none() && w[0].week.songs.contains(&"dad-battle".to_string()));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn extra_difficulties_need_a_real_chart() {
        let root = temp_root("extradiff");
        let song = root.join("songs/x");
        let data = root.join("data/x");
        std::fs::create_dir_all(&song).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        let psych = include_str!("../tests/fixtures/psych_chart.json");
        std::fs::write(data.join("x.json"), psych).unwrap();
        std::fs::write(data.join("x-insane.json"), psych).unwrap();
        std::fs::write(data.join("x-dialogue.json"), r#"{"dialogue":[]}"#).unwrap();
        // Um mod que chama a Nightmare de Night.
        std::fs::write(data.join("x-night.json"), psych).unwrap();
        assert!(has_difficulty(&song, "nightmare", None) && has_difficulty(&song, " Night", None));
        assert!(has_difficulty(&song, "Insane", Some("default")));
        for no in ["dialogue", "erect", "x"] {
            assert!(!has_difficulty(&song, no, None), "{no}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn only_the_usual_difficulties_and_the_declared_ones_are_offered() {
        let of = |names: &[(&str, bool)], lists: Option<&[&str]>| {
            let found = names.iter().map(|(n, declared)| Found { name: (*n).into(), declared: *declared }).collect();
            settle_difficulties(found, || lists.map(|l| l.iter().map(|d| d.to_string()).collect()))
        };
        // Sem repetir, na ordem de sempre, e a Night é uma só.
        assert_eq!(of(&[("night", false), ("Hard ", false), ("nightmare", true), ("easy", false), ("hard", false), ("erect", true)], None), ["easy", "hard", "erect", "nightmare"]);
        // Sobras não contam; um nome de verdade, sem ninguém para o declarar, conta.
        assert_eq!(of(&[("hard", false), ("hard copy", false), ("hard (2)", false), ("old", false), ("cópia de hard", false), ("insane", false)], None), ["hard", "insane"]);
        // O mod diz quais são: o resto fica de fora, e o que ele declara entra mesmo com nome estranho.
        assert_eq!(of(&[("hard", false), ("insane", false), ("b-side", false)], Some(&["Hard", "B-Side"])), ["hard", "b-side"]);
        assert_eq!(of(&[("hard", false), ("insane", true)], Some(&["hard"])), ["hard", "insane"], "o próprio chart declara");
        // Nunca fica sem nenhuma.
        assert_eq!(of(&[("hard copy", false)], None), ["hard copy"]);
        assert!(of(&[], None).is_empty());
        assert_eq!(["nightmare", "NIGHT", "hard", "mx-hard"].map(difficulty_label), ["NIGHT", "NIGHT", "HARD", "MX HARD"]);
    }

    #[test]
    fn a_psych_week_says_which_difficulties_its_songs_have() {
        let root = temp_root("weekdiffs");
        let song = root.join("songs/big-fight");
        touch(&root, &["songs/big-fight/Inst.ogg", "data/big-fight/big-fight.json", "data/big-fight/big-fight-insane.json", "data/big-fight/big-fight-hard.json"]);
        let week = |d: &str| {
            std::fs::create_dir_all(root.join("weeks")).unwrap();
            std::fs::write(root.join("weeks/w.json"), format!(r#"{{"songs": [["Big Fight", "x", [1, 2, 3]]]{d}}}"#)).unwrap();
            crate::assets::clear_listing_cache();
            available_difficulties(&song)
        };
        assert_eq!(available_difficulties(&song), ["normal", "hard", "insane"], "sem semana");
        assert_eq!(week(""), ["normal", "hard"]);
        assert_eq!(week(r#", "difficulties": " Normal, Insane ""#), ["normal", "hard", "insane"]);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_copy_of_a_codename_chart_is_not_a_difficulty() {
        let root = temp_root("cnecopy");
        let song = root.join("songs/ghost");
        touch(&song, &["charts/hard.json", "charts/ghost-hard copy.json", "charts/ghost-easy.json", "charts/draft.json", "charts/pico/hard.json", "song/Inst.ogg"]);
        std::fs::write(song.join("meta.json"), r#"{"difficulties": ["hard"]}"#).unwrap();
        assert_eq!(available_difficulties(&song), ["easy", "hard", "pico-hard"]);
        assert_eq!(find_chart(&song, Some("easy")).unwrap().0, song.join("charts/ghost-easy.json"));
        assert_eq!(find_chart(&song, Some("hard")).unwrap().0, song.join("charts/hard.json"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn orders_songs_by_week() {
        let w2 = parse_week("week2", r#"{"name": "SPOOKY MONTH", "songs": ["spookeez", "south", "monster"]}"#).unwrap();
        let w1 = parse_week("week1", r#"{"name": "DADDY DEAREST", "songs": ["bopeebo", "fresh", "dadbattle"]}"#).unwrap();
        let mut weeks = vec![w2, w1, parse_week("weekend1", r#"{"songs": ["darnell"]}"#).unwrap()];
        weeks.sort_by_key(|w| week_sort_key(&w.id));
        assert_eq!(weeks.iter().map(|w| w.id.as_str()).collect::<Vec<_>>(), ["week1", "week2", "weekend1"]);
        let entry = |n: &str| SongEntry {
            name: n.into(),
            dir: PathBuf::from(n),
            charts: [false; 3],
            any_json: false,
            default_chart: true,
            has_inst: false,
            has_voices: false,
            extra_difficulties: Vec::new(),
            week: None,
        };
        let mut songs: Vec<SongEntry> = ["zzz", "monster", "south", "bopeebo", "spookeez", "aaa"].map(entry).into();
        order_by_weeks(&mut songs, &weeks);
        let names: Vec<_> = songs.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["bopeebo", "spookeez", "south", "monster", "aaa", "zzz"]);
        assert_eq!(songs[1].week.as_deref(), Some("SPOOKY MONTH"));
        assert_eq!(songs[4].week, None);
    }

    #[test]
    fn kebab_case_variations_and_extra_diffs() {
        assert_eq!(song_ids("Dad Battle"), ["dad battle", "dad-battle"]);
        let root = temp_root("kebab");
        let song = root.join("songs/Dad Battle");
        std::fs::create_dir_all(&song).unwrap();
        std::fs::create_dir_all(root.join("data/dad-battle")).unwrap();
        std::fs::write(root.join("data/dad-battle/Dad-Battle-Insane.json"), "{}").unwrap();
        std::fs::write(root.join("data/dad-battle/dad-battle-normal.json"), "{}").unwrap();
        std::fs::write(root.join("data/dad-battle/events.json"), "{}").unwrap();
        let v = root.join("data/songs/dad battle");
        std::fs::create_dir_all(&v).unwrap();
        std::fs::write(v.join("dad battle-chart-erect.json"), r#"{"notes": {"erect": [], "nightmare": []}}"#).unwrap();
        std::fs::write(v.join("dad battle-metadata-erect.json"), "{}").unwrap();
        std::fs::write(v.join("dad battle-chart-pico.json"), r#"{"notes": {"hard": []}}"#).unwrap();
        assert!(exact_chart(&song, Some("normal")).unwrap().ends_with("dad-battle-normal.json"));
        assert!(exact_chart(&song, Some("insane")).is_some());
        assert!(exact_chart(&song, Some("nightmare")).unwrap().ends_with("dad battle-chart-erect.json"));
        // Sem metadata ao lado: a variação pico não conta.
        assert_eq!(vslice_charts(&song).len(), 1);
        assert_eq!(available_difficulties(&song), ["normal", "erect", "nightmare", "insane"]);
        let e = SongEntry::scan(&song).unwrap();
        assert_eq!(e.charts, [false, true, false]);
        assert_eq!(e.extra_difficulties, ["erect", "nightmare", "insane"]);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn finds_vslice_layout() {
        let root = temp_root("vslice");
        let song = root.join("songs/bopeebo");
        let data = root.join("preload/data/songs/bopeebo");
        std::fs::create_dir_all(&song).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(song.join("Inst.ogg"), b"").unwrap();
        std::fs::write(song.join("Voices-bf.ogg"), b"").unwrap();
        std::fs::write(data.join("bopeebo-chart.json"), r#"{"notes": {"easy": [], "hard": []}}"#).unwrap();
        std::fs::write(data.join("bopeebo-metadata.json"), "{}").unwrap();
        let e = SongEntry::scan(&song).unwrap();
        assert_eq!(e.charts, [true, false, true]);
        assert!(e.has_voices && e.has_any_chart());
        let (chart, audio) = find_chart(&song, Some("normal")).unwrap();
        assert!(chart.ends_with("bopeebo-chart.json"));
        assert_eq!(audio, song);
        let _ = std::fs::remove_dir_all(root);
    }

    /// Cria os arquivos vazios (ou `{}` nos `.json`) em `root`.
    fn touch(root: &Path, files: &[&str]) {
        for f in files {
            let p = root.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, if f.ends_with(".json") { "{}" } else { "" }).unwrap();
        }
    }

    #[test]
    fn codename_layout_difficulties_and_audio() {
        let root = temp_root("cne");
        let song = root.join("songs/Stress");
        touch(&song, &["Charts/Hard.json", "Charts/easy.json", "Charts/very hard.json", "Charts/.oculto.json", "Charts/leia.txt",
            "Charts/erect/erect.json", "Charts/erect/hard.json", "events.json", "Song/Inst.ogg", "Song/Voices.ogg"]);
        std::fs::write(song.join("meta.json"), r#"{"difficulties": ["very hard", "hard"]}"#).unwrap();
        let ids: Vec<_> = codename_charts(&song).into_iter().map(|(d, _)| d).collect();
        assert_eq!(ids, ["very hard", "hard", "easy", "erect", "erect-hard"]);
        assert_eq!(available_difficulties(&song), ["easy", "hard", "erect", "very hard", "erect-hard"]);

        let e = SongEntry::scan(&song).unwrap();
        assert_eq!(e.charts, [true, false, true], "a variante não passa por dificuldade normal");
        assert!(e.has_inst && e.has_voices && e.has_any_chart());
        assert_eq!(e.extra_difficulties, ["erect", "very hard", "erect-hard"]);

        let find = |d: Option<&str>| find_chart(&song, d).unwrap();
        assert_eq!(find(Some("HARD")), (song.join("Charts/Hard.json"), song.join("Song")));
        assert_eq!(find(Some("erect-hard")).0, song.join("Charts/erect/hard.json"));
        // Sem `normal`: easy, sempre a mesma; nunca o meta.json nem o events.json.
        assert_eq!(find(None).0, song.join("Charts/easy.json"));
        assert_eq!(find(Some("nao-existe")).0, song.join("Charts/easy.json"));
        // O `.json` direto acha o `song/` da música.
        assert_eq!(find_chart(&song.join("Charts/erect/hard.json"), None).unwrap().1, song.join("Song"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn codename_fallbacks_and_coexistence() {
        let root = temp_root("cnefb");
        touch(&root, &[
            "songs/so-meta/meta.json", "songs/so-meta/events.json", "songs/so-meta/meta-erect.json",
            "songs/misto/misto.json", "songs/misto/charts/normal.json", "songs/misto/charts/hard.json",
            "songs/misto/Inst.ogg", "songs/misto/song/Inst.ogg",
            "songs/sem-song/charts/insane.json", "songs/sem-song/Inst.ogg",
            "songs/meta/meta.json", "songs/meta-x/meta-x-hard.json",
            "soltos/charts/a.json", "soltos/charts/Inst.ogg", "soltos/song/Inst.ogg",
        ]);
        let s = |n: &str| root.join("songs").join(n);
        // Só metadados: não há chart (antes o meta.json era lido como se fosse um).
        assert_eq!(find_chart(&s("so-meta"), None), None);
        assert!(!SongEntry::scan(&s("so-meta")).unwrap().has_any_chart());
        // Os dois layouts na mesma pasta: o antigo continua na frente, com o áudio dele.
        assert_eq!(find_chart(&s("misto"), None), Some((s("misto/misto.json"), s("misto"))));
        assert_eq!(find_chart(&s("misto"), Some("hard")), Some((s("misto/charts/hard.json"), s("misto/song"))));
        // Sem `song/` nem dificuldade conhecida.
        assert_eq!(find_chart(&s("sem-song"), Some("hard")), Some((s("sem-song/charts/insane.json"), s("sem-song"))));
        // Músicas cujo nome parece metadado continuam a carregar.
        assert_eq!(find_chart(&s("meta"), None), Some((s("meta/meta.json"), s("meta"))));
        assert_eq!(find_chart(&s("meta-x"), None), Some((s("meta-x/meta-x-hard.json"), s("meta-x"))));
        // Áudio ao lado do chart vence, como antes.
        let loose = root.join("soltos/charts/a.json");
        assert_eq!(find_chart(&loose, None), Some((loose.clone(), root.join("soltos/charts"))));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn codename_meta_order_and_audio_variation() {
        let root = temp_root("cnemeta");
        let song = root.join("songs/x");
        touch(&song, &["song/Inst.ogg", "song/Inst-hard.ogg", "song/Inst-erect.ogg", "song/Voices-Player-easy.ogg"]);
        std::fs::write(song.join("meta.json"), r#"{"bpm": 1}"#).unwrap();
        std::fs::write(song.join("meta-hard.json"), r#"{"bpm": 2}"#).unwrap();
        std::fs::write(song.join("meta-pico.json"), r#"{"bpm": 3, "instSuffix": "-erect"}"#).unwrap();
        std::fs::write(song.join("meta-easy.json"), "{ quebrado").unwrap();
        let bpm = |v, d| codename_meta(&song, v, d).unwrap().bpm;
        assert_eq!(bpm(None, None), Some(1.0));
        assert_eq!(bpm(None, Some("hard")), Some(2.0));
        assert_eq!(bpm(None, Some("easy")), Some(1.0), "inválido cai no meta.json");
        assert_eq!(bpm(Some("pico"), Some("hard")), Some(3.0));

        let audio = codename_audio_dir(&song);
        let var = |v, d, stems: &[&str]| codename_audio_variation(&audio, &codename_meta(&song, v, None).unwrap(), d, stems);
        assert_eq!(var(None, "hard", &[]).as_deref(), Some("hard"));
        assert_eq!(var(None, "normal", &[]), None);
        assert_eq!(var(None, "easy", &[]), None);
        assert_eq!(var(None, "easy", &["Player"]).as_deref(), Some("easy"));
        assert_eq!(var(Some("pico"), "hard", &[]).as_deref(), Some("erect"));
        let _ = std::fs::remove_dir_all(root);
    }
}
