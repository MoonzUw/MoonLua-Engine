//! GameBanana (`apiv11`, público, sem chave): montagem das URLs e leitura das respostas.
//!
//! Formato conferido na API real em 2026-12-22. A leitura é tolerante: campo ausente ou de outro tipo vira vazio/zero,
//! e só a falta da lista inteira é erro.

use super::{DlError, Result};
use serde_json::Value;

const HOST: &str = "https://gamebanana.com";
/// Friday Night Funkin' no GameBanana.
pub const GAME_ID: u64 = 8694;
/// Categoria raiz "Mod Folders": só pastas de mod, sem os jogos completos de "Executables".
const MOD_FOLDERS: u64 = 43771;
/// Linhas por página (a tela mostra todas de uma vez).
pub const PER_PAGE: u32 = 15;
const MAX_TEXT: usize = 80;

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
}

impl Page {
    pub fn pages(&self) -> u32 {
        u32::try_from(self.total.div_ceil(u64::from(PER_PAGE))).unwrap_or(u32::MAX).max(1)
    }
}

/// Um arquivo para baixar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteFile {
    pub id: u64,
    pub name: String,
    pub size: u64,
    pub version: String,
    pub description: String,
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

pub fn list_url(query: &str, page: u32) -> String {
    let mut url = format!(
        "{HOST}/apiv11/Mod/Index?_nPage={}&_nPerpage={PER_PAGE}&_aFilters%5BGeneric_Category%5D={MOD_FOLDERS}",
        page.max(1)
    );
    let query = query.trim();
    if !query.is_empty() {
        url.push_str("&_aFilters%5BGeneric_Name%5D=contains%2C");
        percent_encode(query, &mut url);
    }
    url.push_str("&_sSort=Generic_MostDownloaded");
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
    let mut page = Page { total: number(v.get("_aMetadata"), "_nRecordCount"), ..Default::default() };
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

pub fn parse_files(body: &[u8]) -> Result<Vec<RemoteFile>> {
    let v = parse(body)?;
    let on = |v: &Value, key: &str| v.get(key) == Some(&Value::Bool(true));
    let files: Vec<RemoteFile> = match v.get("_aFiles").and_then(Value::as_array) {
        Some(list) if !on(&v, "_bIsTrashed") && !on(&v, "_bIsWithheld") => list
            .iter()
            .filter(|f| !on(f, "_bIsArchived") && number(Some(f), "_idRow") != 0)
            .map(|f| {
                let name = text(f, "_sFile");
                RemoteFile {
                    id: number(Some(f), "_idRow"),
                    size: number(Some(f), "_nFilesize"),
                    version: text(f, "_sVersion"),
                    description: text(f, "_sDescription"),
                    blocked: blocked(f, &name),
                    name,
                }
            })
            .collect(),
        _ => Vec::new(),
    };
    if files.is_empty() { Err(DlError::NoFiles) } else { Ok(files) }
}

fn blocked(f: &Value, name: &str) -> Option<DlError> {
    let field = |key: &str| f.get(key).and_then(Value::as_str).unwrap_or_default();
    let (state, result) = (field("_sAvState"), field("_sAvResult"));
    if !state.is_empty() && state != "done" {
        return Some(DlError::PendingScan);
    }
    if !result.is_empty() && result != "clean" {
        return Some(DlError::Infected);
    }
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "zip" => None,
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
        assert_eq!((p.total, p.pages(), p.hidden), (16689, 1113, 1));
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
        assert_eq!((empty.mods.len(), empty.pages()), (0, 1));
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
            {"_idRow":6,"_sFile":"semext"}]}"#;
        let f = parse_files(body.as_bytes()).expect("arquivos");
        assert_eq!(f.iter().map(|f| f.id).collect::<Vec<_>>(), [1888220, 2, 3, 4, 6]);
        assert_eq!((f[0].size, f[0].blocked.as_ref()), (319695997, None));
        assert_eq!(f[0].url(), "https://gamebanana.com/dl/1888220");
        assert_eq!(f[1].blocked, Some(DlError::Unsupported(".rar".into())));
        assert_eq!(f[2].blocked, Some(DlError::Infected));
        assert_eq!(f[3].blocked, Some(DlError::PendingScan));
        assert!(matches!(f[4].blocked, Some(DlError::Unsupported(_))));
        for none in [r#"{"_aFiles":[]}"#, r#"{"_bIsTrashed":true,"_aFiles":[{"_idRow":1,"_sFile":"a.zip"}]}"#, "{}"] {
            assert_eq!(parse_files(none.as_bytes()), Err(DlError::NoFiles), "{none}");
        }
    }

    #[test]
    fn urls_are_escaped() {
        assert!(!list_url("  ", 0).contains("Generic_Name"));
        assert!(list_url("", 0).contains("_nPage=1&"));
        let u = list_url(" vs é&_nPage=9 ", 3);
        assert!(u.contains("contains%2Cvs%20%C3%A9%26_nPage%3D9&_sSort"), "{u}");
        assert!(u.contains("_nPage=3&"));
        assert_eq!(files_url(7), "https://gamebanana.com/apiv11/Mod/7/DownloadPage");
    }

    #[test]
    fn text_fits_the_game_font() {
        assert_eq!(clean("  a\u{2019}b \n\t c\u{1F383}\u{7} "), "a'b c");
        assert_eq!(clean(&"x".repeat(200)).len(), MAX_TEXT + 3);
    }
}
