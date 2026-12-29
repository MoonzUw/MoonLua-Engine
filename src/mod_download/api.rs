//! GameBanana (`apiv11`, público, sem chave): montagem das URLs e leitura das respostas.
//!
//! Formato conferido na API real em 2026-12-22. A leitura é tolerante: campo ausente ou de outro tipo vira vazio/zero,
//! e só a falta da lista inteira é erro.

use super::{DlError, Result};
use serde_json::Value;

const HOST: &str = "https://gamebanana.com";
/// Friday Night Funkin' no GameBanana.
pub const GAME_ID: u64 = 8694;
/// Linhas por página de cada fatia (a tela mostra 15 de uma vez e rola). A API recusa mais de 50.
pub const PER_PAGE: u32 = 15;
const MAX_TEXT: usize = 80;

/// Uma lista da API: tudo do jogo ou uma categoria. O servidor não corta a paginação de nenhuma delas; conferido em 2026-12-28
/// até a última página de "Executables" (2.180 páginas, 32.697 mods).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Slice {
    filter: &'static str,
    id: u64,
}

const EXECUTABLES: Slice = Slice { filter: "Generic_Category", id: 3827 };
const MOD_FOLDERS: Slice = Slice { filter: "Generic_Category", id: 43771 };
const PSYCH: Slice = Slice { filter: "Generic_Category", id: 28367 };
const BASE_GAME: Slice = Slice { filter: "Generic_Category", id: 29202 };
const CODENAME: Slice = Slice { filter: "Generic_Category", id: 34764 };
const MISC: Slice = Slice { filter: "Generic_Category", id: 3046 };
const LEGACY: Slice = Slice { filter: "Generic_Category", id: 43772 };
const WHOLE_GAME: Slice = Slice { filter: "Generic_Game", id: GAME_ID };

/// O que a tela lista. Uma opção pode juntar mais de uma fatia.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Category {
    /// Executáveis e pastas de mod, intercalados.
    #[default]
    Playable,
    Executables,
    ModFolders,
    Psych,
    BaseGame,
    Codename,
    Misc,
    Legacy,
    Everything,
}

impl Category {
    pub const ALL: [Self; 9] = [
        Self::Playable,
        Self::Executables,
        Self::ModFolders,
        Self::Psych,
        Self::BaseGame,
        Self::Codename,
        Self::Misc,
        Self::Legacy,
        Self::Everything,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Playable => "Jogaveis",
            Self::Executables => "Executaveis",
            Self::ModFolders => "Pastas de mod",
            Self::Psych => "Pastas Psych",
            Self::BaseGame => "Pastas V-Slice",
            Self::Codename => "Pastas Codename",
            Self::Misc => "Outros",
            Self::Legacy => "Categorias antigas",
            Self::Everything => "Tudo do FNF",
        }
    }

    pub fn slices(self) -> &'static [Slice] {
        match self {
            Self::Playable => &[EXECUTABLES, MOD_FOLDERS],
            Self::Executables => &[EXECUTABLES],
            Self::ModFolders => &[MOD_FOLDERS],
            Self::Psych => &[PSYCH],
            Self::BaseGame => &[BASE_GAME],
            Self::Codename => &[CODENAME],
            Self::Misc => &[MISC],
            Self::Legacy => &[LEGACY],
            Self::Everything => &[WHOLE_GAME],
        }
    }

    pub fn next(self) -> Self {
        Self::ALL[(self as usize + 1) % Self::ALL.len()]
    }
}

/// Ordem da lista (`_sSort`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Sort {
    #[default]
    Downloads,
    Newest,
    Updated,
    Liked,
    Name,
}

impl Sort {
    pub const ALL: [Self; 5] = [Self::Downloads, Self::Newest, Self::Updated, Self::Liked, Self::Name];

    pub fn label(self) -> &'static str {
        match self {
            Self::Downloads => "Mais baixados",
            Self::Newest => "Novos",
            Self::Updated => "Atualizados",
            Self::Liked => "Mais curtidos",
            Self::Name => "A-Z",
        }
    }

    fn alias(self) -> &'static str {
        match self {
            Self::Downloads => "Generic_MostDownloaded",
            Self::Newest => "Generic_Newest",
            Self::Updated => "Generic_LatestUpdated",
            Self::Liked => "Generic_MostLiked",
            Self::Name => "Generic_Alphabetically",
        }
    }

    pub fn next(self) -> Self {
        Self::ALL[(self as usize + 1) % Self::ALL.len()]
    }
}

/// Uma página pedida pela tela.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Query {
    pub text: String,
    pub category: Category,
    pub sort: Sort,
    /// A partir de 1.
    pub page: u32,
}

/// Um mod da lista.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModEntry {
    pub id: u64,
    pub name: String,
    pub author: String,
    pub category: String,
    pub version: String,
    /// `_tsDateUpdated` (Unix), 0 se nunca foi atualizado.
    pub updated: u64,
    pub likes: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Page {
    pub mods: Vec<ModEntry>,
    /// Total de mods em todas as páginas.
    pub total: u64,
    /// Mods desta página escondidos pela classificação de conteúdo.
    pub hidden: usize,
    /// Páginas da fatia mais comprida.
    pub pages: u32,
    /// Parte da lista não veio (rede), ou veio de um cache vencido.
    pub partial: Option<DlError>,
}

/// Junta a mesma página de várias fatias: intercaladas, sem repetir um mod.
pub fn merge_pages(parts: Vec<Page>) -> Page {
    let mut out = Page { pages: 1, ..Page::default() };
    let mut lists = Vec::with_capacity(parts.len());
    for p in parts {
        out.total += p.total;
        out.hidden += p.hidden;
        out.pages = out.pages.max(p.pages);
        out.partial = out.partial.or(p.partial);
        lists.push(p.mods.into_iter());
    }
    let mut seen = std::collections::HashSet::new();
    loop {
        let row: Vec<ModEntry> = lists.iter_mut().filter_map(Iterator::next).collect();
        if row.is_empty() {
            return out;
        }
        out.mods.extend(row.into_iter().filter(|m| seen.insert(m.id)));
    }
}

/// Link para fora do GameBanana (Google Drive, MediaFire...).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mirror {
    pub url: String,
    pub description: String,
}

impl Mirror {
    /// Só `https://`, sem usuário nem espaço: o link vai para o navegador do sistema.
    pub fn new(url: &str, description: &str) -> Option<Self> {
        let url = url.trim();
        let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
        let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
        let good_host = host.contains('.') && host.chars().all(|c| c.is_ascii_alphanumeric() || ".-".contains(c));
        let good = rest.len() < 1000 && rest.chars().all(|c| c.is_ascii_alphanumeric() || "-._~/?#&=+%:,@!$'()*;".contains(c));
        (good_host && good).then(|| Self { url: format!("https://{rest}"), description: clean(description) })
    }

    pub fn host(&self) -> &str {
        let h = self.url.trim_start_matches("https://").split(['/', '?', '#']).next().unwrap_or_default();
        h.trim_start_matches("www.")
    }
}

/// O que a página de download de um mod oferece.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Downloads {
    pub files: Vec<RemoteFile>,
    pub mirrors: Vec<Mirror>,
}

/// Um arquivo para baixar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteFile {
    pub id: u64,
    pub name: String,
    pub size: u64,
    pub version: String,
    pub description: String,
    /// O GameBanana não passou o antivírus (arquivo grande): a tela avisa.
    pub unscanned: bool,
    /// Por que não pode ser instalado.
    pub blocked: Option<DlError>,
}

impl RemoteFile {
    /// Montada pelo id: a URL que vem na resposta não é usada.
    pub fn url(&self) -> String {
        format!("{HOST}/dl/{}", self.id)
    }
}

pub fn profile_url(mod_id: u64) -> String {
    format!("{HOST}/mods/{mod_id}")
}

/// Uma URL por fatia da categoria.
pub fn list_urls(q: &Query) -> Vec<String> {
    q.category.slices().iter().map(|s| slice_url(*s, q)).collect()
}

fn slice_url(slice: Slice, q: &Query) -> String {
    let mut url = format!(
        "{HOST}/apiv11/Mod/Index?_nPage={}&_nPerpage={PER_PAGE}&_aFilters%5B{}%5D={}",
        q.page.max(1),
        slice.filter,
        slice.id
    );
    let query = q.text.trim();
    if !query.is_empty() {
        url.push_str("&_aFilters%5BGeneric_Name%5D=contains%2C");
        percent_encode(query, &mut url);
    }
    url.push_str("&_sSort=");
    url.push_str(q.sort.alias());
    url
}

pub fn files_url(mod_id: u64) -> String {
    format!("{HOST}/apiv11/Mod/{mod_id}/DownloadPage")
}

fn percent_encode(s: &str, out: &mut String) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push('%');
            out.push(char::from(HEX[usize::from(b >> 4)]));
            out.push(char::from(HEX[usize::from(b & 15)]));
        }
    }
}

/// `_sErrorMessage` de uma resposta de erro.
pub fn error_message(body: &[u8]) -> Option<String> {
    api_error(&serde_json::from_slice(body).ok()?)
}

fn api_error(v: &Value) -> Option<String> {
    v.get("_sErrorCode")?;
    let msg = text(v, "_sErrorMessage");
    Some(if msg.is_empty() { text(v, "_sErrorCode") } else { msg })
}

fn parse(body: &[u8]) -> Result<Value> {
    let v: Value = serde_json::from_slice(body).map_err(|_| DlError::BadResponse)?;
    match api_error(&v) {
        Some(msg) => Err(DlError::Api(msg)),
        None => Ok(v),
    }
}

pub fn parse_page(body: &[u8]) -> Result<Page> {
    let v = parse(body)?;
    let records = v.get("_aRecords").and_then(Value::as_array).ok_or(DlError::BadResponse)?;
    let total = number(v.get("_aMetadata"), "_nRecordCount");
    let pages = u32::try_from(total.div_ceil(u64::from(PER_PAGE))).unwrap_or(u32::MAX).max(1);
    let mut page = Page { total, pages, ..Default::default() };
    for r in records {
        let id = number(Some(r), "_idRow");
        // Filtro ignorado pelo servidor traria mods de outros jogos.
        let game = number(r.get("_aGame"), "_idRow");
        if id == 0 || (game != 0 && game != GAME_ID) || r.get("_bHasFiles") == Some(&Value::Bool(false)) {
            continue;
        }
        if r.get("_sInitialVisibility").and_then(Value::as_str) == Some("hide") {
            page.hidden += 1;
            continue;
        }
        let name = text(r, "_sName");
        let sub = |key: &str| r.get(key).map(|o| text(o, "_sName")).filter(|s| !s.is_empty());
        page.mods.push(ModEntry {
            id,
            name: if name.is_empty() { format!("Mod {id}") } else { name },
            author: sub("_aSubmitter").unwrap_or_default(),
            category: sub("_aSubCategory").or_else(|| sub("_aRootCategory")).unwrap_or_default(),
            version: text(r, "_sVersion"),
            updated: number(Some(r), "_tsDateUpdated"),
            likes: number(Some(r), "_nLikeCount"),
        });
    }
    Ok(page)
}

pub fn parse_files(body: &[u8]) -> Result<Downloads> {
    let v = parse(body)?;
    let on = |v: &Value, key: &str| v.get(key) == Some(&Value::Bool(true));
    if on(&v, "_bIsTrashed") || on(&v, "_bIsWithheld") {
        return Err(DlError::NoFiles);
    }
    let list = |key: &str| v.get(key).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let mirrors: Vec<Mirror> = list("_aAlternateFileSources")
        .iter()
        .filter_map(|m| Mirror::new(m.get("url")?.as_str()?, m.get("description").and_then(Value::as_str).unwrap_or_default()))
        .collect();
    let files: Vec<RemoteFile> = list("_aFiles")
            .iter()
            .filter(|f| !on(f, "_bIsArchived") && number(Some(f), "_idRow") != 0)
            .map(|f| {
                let name = text(f, "_sFile");
                RemoteFile {
                    id: number(Some(f), "_idRow"),
                    size: number(Some(f), "_nFilesize"),
                    version: text(f, "_sVersion"),
                    description: text(f, "_sDescription"),
                    unscanned: f.get("_sAvState").and_then(Value::as_str) == Some("skipped"),
                    blocked: blocked(f, &name),
                    name,
                }
            })
            .collect();
    if files.is_empty() && mirrors.is_empty() { Err(DlError::NoFiles) } else { Ok(Downloads { files, mirrors }) }
}

fn blocked(f: &Value, name: &str) -> Option<DlError> {
    let field = |key: &str| f.get(key).and_then(Value::as_str).unwrap_or_default();
    let (state, result) = (field("_sAvState"), field("_sAvResult"));
    // `skipped`: grande demais para o antivírus do site. Nada do pacote é executado e os binários são jogados fora.
    if !state.is_empty() && state != "done" && state != "skipped" {
        return Some(DlError::PendingScan);
    }
    if state != "skipped" && !result.is_empty() && result != "clean" {
        return Some(DlError::Infected);
    }
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "zip" | "7z" | "rar" => None,
        "" => Some(DlError::Unsupported("sem extensao".into())),
        e => Some(DlError::Unsupported(format!(".{e}"))),
    }
}

/// Número, aceito também como texto (a API em PHP mistura os dois).
fn number(v: Option<&Value>, key: &str) -> u64 {
    match v.and_then(|v| v.get(key)) {
        Some(Value::Number(n)) => n.as_u64().unwrap_or(0),
        Some(Value::String(s)) => s.trim().parse().unwrap_or(0),
        _ => 0,
    }
}

fn text(v: &Value, key: &str) -> String {
    clean(v.get(key).and_then(Value::as_str).unwrap_or_default())
}

/// Uma linha só com o que a fonte do jogo desenha (até Latin-1): emoji e controles somem.
pub fn clean(s: &str) -> String {
    let mut out = String::new();
    let mut n = 0;
    for c in s.chars() {
        let c = match c {
            '\u{2018}' | '\u{2019}' => '\'',
            '\u{201C}' | '\u{201D}' => '"',
            '\u{2010}'..='\u{2015}' => '-',
            c if c.is_whitespace() || c == '\0' => ' ',
            c if c.is_control() || c > '\u{FF}' => continue,
            c => c,
        };
        if c == ' ' && (out.is_empty() || out.ends_with(' ')) {
            continue;
        }
        if n == MAX_TEXT {
            out.truncate(out.trim_end().len());
            out.push_str("...");
            return out;
        }
        out.push(c);
        n += 1;
    }
    out.truncate(out.trim_end().len());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Recorte de uma resposta real de `Mod/Index`.
    const PAGE: &str = r#"{"_aMetadata":{"_nRecordCount":16689,"_bIsComplete":false,"_nPerpage":15},"_aRecords":[
        {"_idRow":734431,"_sModelName":"Mod","_sName":"VS. VAMP!","_tsDateModified":1797706755,"_bHasFiles":true,"_aTags":[],
         "_aSubmitter":{"_idRow":1859265,"_sName":"st4rcannon"},"_aGame":{"_idRow":8694,"_sName":"Friday Night Funkin'"},
         "_aRootCategory":{"_sName":"Mod Folders"},"_aSubCategory":{"_sName":"Originals \/ Full Mods (Base)"},
         "_sVersion":"1.0.3","_tsDateUpdated":1797732400,"_sInitialVisibility":"show","_nLikeCount":243},
        {"_idRow":2,"_sName":"Oculto","_bHasFiles":true,"_aGame":{"_idRow":8694},"_sInitialVisibility":"hide"},
        {"_idRow":3,"_sName":"Outro jogo","_bHasFiles":true,"_aGame":{"_idRow":20948}},
        {"_idRow":4,"_sName":"Sem arquivos","_bHasFiles":false},
        {"_idRow":"5","_sName":"\ud83c\udf83\n","_aSubmitter":[],"_aRootCategory":{"_sName":"Mod Folders"},"_nLikeCount":"7"},
        null, 12, {}
    ]}"#;

    #[test]
    fn page_keeps_only_usable_mods() {
        let p = parse_page(PAGE.as_bytes()).expect("página");
        assert_eq!((p.total, p.pages, p.hidden), (16689, 1113, 1));
        assert_eq!(p.mods.len(), 2);
        assert_eq!(p.mods[0], ModEntry {
            id: 734431,
            name: "VS. VAMP!".into(),
            author: "st4rcannon".into(),
            category: "Originals / Full Mods (Base)".into(),
            version: "1.0.3".into(),
            updated: 1797732400,
            likes: 243,
        });
        // Nome só com emoji, objeto vazio como lista e números como texto.
        assert_eq!((p.mods[1].id, p.mods[1].name.as_str(), p.mods[1].likes), (5, "Mod 5", 7));
        assert_eq!(p.mods[1].category, "Mod Folders");
    }

    #[test]
    fn errors_and_garbage_never_panic() {
        let e = br#"{"_sErrorCode":"NO_SUCH_RECORD","_sErrorMessage":"This Mod doesn't exist"}"#;
        assert_eq!(parse_files(e), Err(DlError::Api("This Mod doesn't exist".into())));
        assert_eq!(error_message(e).as_deref(), Some("This Mod doesn't exist"));
        assert_eq!(error_message(b"<html>"), None);
        for bad in ["", "<html>Just a moment...</html>", "[]", "null", "{}", r#"{"_aRecords":{}}"#] {
            assert_eq!(parse_page(bad.as_bytes()), Err(DlError::BadResponse), "{bad}");
        }
        let empty = parse_page(br#"{"_aRecords":[]}"#).expect("vazia");
        assert_eq!((empty.mods.len(), empty.pages), (0, 1));
    }

    #[test]
    fn files_report_why_they_cannot_be_installed() {
        let body = r#"{"_bIsTrashed":false,"_bIsWithheld":false,"_aFiles":[
            {"_idRow":1888220,"_sFile":"vsvamp_427f3.zip","_nFilesize":319695997,"_sDownloadUrl":"https:\/\/evil.example\/x",
             "_sAvState":"done","_sAvResult":"clean","_bIsArchived":false,"_sVersion":"1.0.2","_sDescription":"VSVAMP"},
            {"_idRow":2,"_sFile":"a.RAR","_sAvState":"done","_sAvResult":"clean"},
            {"_idRow":3,"_sFile":"b.zip","_sAvState":"done","_sAvResult":"infected"},
            {"_idRow":4,"_sFile":"c.zip","_sAvState":"pending","_sAvResult":""},
            {"_idRow":5,"_sFile":"velho.zip","_bIsArchived":true},
            {"_idRow":6,"_sFile":"semext"},
            {"_idRow":7,"_sFile":"grande.zip","_sAvState":"skipped","_sAvResult":"unknown"},
            {"_idRow":8,"_sFile":"jogo.exe","_sAvState":"done","_sAvResult":"clean"}]}"#;
        let f = parse_files(body.as_bytes()).expect("arquivos").files;
        assert_eq!(f.iter().map(|f| f.id).collect::<Vec<_>>(), [1888220, 2, 3, 4, 6, 7, 8]);
        assert_eq!((f[0].size, f[0].blocked.as_ref()), (319695997, None));
        assert_eq!(f[0].url(), "https://gamebanana.com/dl/1888220");
        assert_eq!(f[1].blocked, None, "quem abre .rar é o programa do sistema");
        assert_eq!((f[5].unscanned, f[5].blocked.as_ref()), (true, None));
        assert_eq!(f[6].blocked, Some(DlError::Unsupported(".exe".into())));
        assert_eq!(f[2].blocked, Some(DlError::Infected));
        assert_eq!(f[3].blocked, Some(DlError::PendingScan));
        assert!(matches!(f[4].blocked, Some(DlError::Unsupported(_))));
        for none in [r#"{"_aFiles":[]}"#, r#"{"_bIsTrashed":true,"_aFiles":[{"_idRow":1,"_sFile":"a.zip"}]}"#, "{}"] {
            assert_eq!(parse_files(none.as_bytes()), Err(DlError::NoFiles), "{none}");
        }
    }

    #[test]
    fn urls_are_escaped() {
        let q = |text: &str, page| Query { text: text.into(), page, category: Category::Executables, sort: Sort::Downloads };
        let list_url = |text: &str, page| list_urls(&q(text, page)).remove(0);
        assert!(!list_url("  ", 0).contains("Generic_Name"));
        assert!(list_url("", 0).contains("_nPage=1&") && list_url("", 0).contains("Generic_Category%5D=3827"));
        let u = list_url(" vs é&_nPage=9 ", 3);
        assert!(u.contains("contains%2Cvs%20%C3%A9%26_nPage%3D9&_sSort"), "{u}");
        assert!(u.contains("_nPage=3&"));
        assert_eq!(files_url(7), "https://gamebanana.com/apiv11/Mod/7/DownloadPage");
    }

    #[test]
    fn slices_page_past_a_thousand_mods_and_merge_without_repeats() {
        // Página 2.180 de "Executables": nada no cliente limita o número.
        let q = Query { page: 2180, category: Category::Playable, sort: Sort::Newest, ..Default::default() };
        let urls = list_urls(&q);
        assert_eq!(urls.len(), 2);
        assert!(urls.iter().all(|u| u.contains("_nPage=2180&_nPerpage=15&") && u.ends_with("_sSort=Generic_Newest")));
        assert!(urls[0].contains("=3827&") && urls[1].contains("=43771&"));
        assert!(list_urls(&Query { category: Category::Everything, ..q })[0].contains("Generic_Game%5D=8694"));

        let mods = |ids: &[u64]| ids.iter().map(|id| ModEntry { id: *id, ..Default::default() }).collect();
        let a = Page { mods: mods(&[1, 2, 3]), total: 32697, pages: 2180, hidden: 1, partial: None };
        let b = Page { mods: mods(&[9, 2]), total: 17023, pages: 1135, hidden: 0, partial: Some(DlError::Timeout) };
        let m = merge_pages(vec![a, b]);
        assert_eq!(m.mods.iter().map(|m| m.id).collect::<Vec<_>>(), [1, 9, 2, 3]);
        assert_eq!((m.total, m.pages, m.hidden, m.partial), (49720, 2180, 1, Some(DlError::Timeout)));
        // As opções dão a volta e nenhuma fica sem fatia.
        assert_eq!(Category::ALL.iter().fold(Category::default(), |c, _| c.next()), Category::default());
        assert!(Category::ALL.iter().all(|c| !c.slices().is_empty() && !c.label().is_empty()));
        assert_eq!(Sort::ALL.iter().fold(Sort::default(), |s, _| s.next()), Sort::default());
    }

    #[test]
    fn mirrors_are_read_and_checked() {
        // Recorte da página de download real de um mod que só publica links.
        let body = r#"{"_aFiles":[],"_aAlternateFileSources":[
            {"url":"https:\/\/drive.google.com\/file\/d\/198K\/view?usp=sharing","description":"v2.0.1 Google Drive Mirror"},
            {"url":"http:\/\/www.mediafire.com\/file\/s8\/Marios+Madness+v2.0.1.zip\/file","description":"Mediafire"},
            {"url":"file:\/\/\/etc\/passwd"},{"url":"https:\/\/a.com@evil.example\/"},{"url":"https:\/\/x y.com"},{}]}"#;
        let d = parse_files(body.as_bytes()).expect("só links também vale");
        assert_eq!(d.mirrors.iter().map(Mirror::host).collect::<Vec<_>>(), ["drive.google.com", "mediafire.com"]);
        assert!(d.mirrors[1].url.starts_with("https://www."));
    }

    #[test]
    fn text_fits_the_game_font() {
        assert_eq!(clean("  a\u{2019}b \n\t c\u{1F383}\u{7} "), "a'b c");
        assert_eq!(clean(&"x".repeat(200)).len(), MAX_TEXT + 3);
    }
}
