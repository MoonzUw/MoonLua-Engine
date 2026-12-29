//! Mod downloader (GameBanana), separado da tela ([`crate::mods_browser`]).
//!
//! - [`net`]: transporte HTTP atrás do trait [`net::Http`]. A implementação padrão é o cliente nativo
//!   [`net::HttpClient`], o mesmo do modo Online e do Newgrounds.
//! - [`api`]: URLs e leitura das respostas do GameBanana (funções puras).
//! - [`catalog`]: a lista por fatias (categoria, ordem, busca), com cache em disco e novas tentativas.
//! - [`inflate`] / [`unzip`]: leitor de `.zip` só com `std`. [`archive`] abre também `.rar` e `.7z`, pelo programa do sistema.
//! - [`mediafire`]: link direto e download de um mirror do MediaFire.
//! - [`import`]: transforma um jogo completo (executável) numa pasta de mod, só com os assets. [`local`]: pacotes no computador.
//! - [`install`]: guarda de caminhos, `mods/.staging/`, `mods/<slug>` e `.moonlua-meta.json`.
//!
//! Nada aqui roda no laço de desenho: cada operação é uma [`Task`] numa thread própria, que manda [`Event`]s por um
//! canal. A tela só chama [`Task::poll`], que nunca espera.

pub mod api;
pub mod archive;
pub mod catalog;
pub mod diag;
pub mod import;
pub mod inflate;
pub mod install;
pub mod local;
pub mod mediafire;
pub mod net;
pub mod unzip;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Tudo que pode dar errado. O texto vai para a linha de status (sem acento: a fonte do jogo é ASCII).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DlError {
    #[error("Cancelado.")]
    Cancelled,
    #[error("Falha de rede: {0}.")]
    Network(String),
    #[error("Tempo esgotado: o servidor nao respondeu.")]
    Timeout,
    #[error("Conexao segura (TLS) recusada: {0}.")]
    Tls(&'static str),
    /// HTTP 429, com a espera pedida pelo servidor em segundos.
    #[error("Muitos pedidos ao GameBanana. Aguarde {0} s.")]
    RateLimited(u32),
    #[error("O GameBanana respondeu com erro HTTP {0}.")]
    Http(u16),
    /// `_sErrorMessage` da API.
    #[error("GameBanana: {0}")]
    Api(String),
    #[error("Resposta inesperada do GameBanana.")]
    BadResponse,
    #[error("Este mod nao tem arquivo para baixar.")]
    NoFiles,
    #[error("Formato {0} nao suportado (.zip, .7z ou .rar).")]
    Unsupported(String),
    #[error("Para abrir {0}, instale o bsdtar (libarchive), o 7-Zip ou o unrar.")]
    NeedsTool(&'static str),
    /// O pacote só traz links para outro site.
    #[error("Este pacote so traz links. Baixe por um deles e use Importar arquivo local.")]
    OnlyLinks(Vec<api::Mirror>),
    /// O download direto não dá: o motivo. A tela abre o link no navegador.
    #[error("Download direto indisponivel: {0}.")]
    NeedsBrowser(&'static str),
    #[error("Bloqueado: o antivirus do GameBanana acusou este arquivo.")]
    Infected,
    #[error("O GameBanana ainda esta analisando este arquivo. Tente mais tarde.")]
    PendingScan,
    #[error("Arquivo grande demais.")]
    TooBig,
    #[error("Download incompleto: {got} de {want} bytes.")]
    Incomplete { got: u64, want: u64 },
    #[error("Pacote recusado: caminho inseguro ({0}).")]
    UnsafePath(String),
    #[error("Pacote .zip invalido: {0}.")]
    BadZip(&'static str),
    #[error("Nao parece um mod: {0}.")]
    NotAMod(&'static str),
    #[error("Erro de disco: {0}.")]
    Io(String),
    #[error("A tarefa parou de forma inesperada.")]
    Worker,
}

impl From<std::io::Error> for DlError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, DlError>;

/// Pedido de cancelamento, compartilhado entre a tela e a thread.
#[derive(Debug, Clone, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    /// `Err(Cancelled)` se já pediram para parar.
    pub fn check(&self) -> Result<()> {
        if self.is_cancelled() { Err(DlError::Cancelled) } else { Ok(()) }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Download,
    Extract,
    /// Copiando os assets de um executável para o formato de mod.
    Import,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    pub phase: Phase,
    pub done: u64,
    /// 0 = desconhecido.
    pub total: u64,
}

impl Progress {
    /// 0 a 1 (0 se o total é desconhecido).
    pub fn ratio(&self) -> f32 {
        if self.total == 0 { 0.0 } else { (self.done as f64 / self.total as f64).clamp(0.0, 1.0) as f32 }
    }
}

/// Mensagem da thread para a tela.
#[derive(Debug)]
pub enum Event<T> {
    Progress(Progress),
    /// Sempre a última.
    Done(Result<T>),
}

/// Lado da thread: manda o progresso sem inundar o canal.
pub struct Reporter<T> {
    tx: Sender<Event<T>>,
    last: Option<(Instant, Phase)>,
}

impl<T> Reporter<T> {
    const EVERY: Duration = Duration::from_millis(80);

    pub fn progress(&mut self, p: Progress) {
        let now = Instant::now();
        let quiet = self.last.is_some_and(|(t, ph)| ph == p.phase && now - t < Self::EVERY);
        if quiet && p.done != p.total {
            return;
        }
        self.last = Some((now, p.phase));
        // Tela já fechada: ninguém escuta, e o cancelamento encerra a thread.
        let _ = self.tx.send(Event::Progress(p));
    }
}

/// Uma operação em segundo plano. Largar a `Task` cancela o trabalho.
#[derive(Debug)]
pub struct Task<T> {
    rx: Receiver<Event<T>>,
    cancel: Cancel,
}

impl<T: Send + 'static> Task<T> {
    /// Roda `job` numa thread. Se a thread nem puder nascer, o erro chega pelo próprio canal.
    pub fn spawn(name: &str, job: impl FnOnce(&Cancel, &mut Reporter<T>) -> Result<T> + Send + 'static) -> Self {
        let (tx, rx) = mpsc::channel();
        let cancel = Cancel::default();
        let theirs = cancel.clone();
        let thread_tx = tx.clone();
        let spawned = std::thread::Builder::new().name(name.to_string()).spawn(move || {
            let mut rep = Reporter { tx: thread_tx, last: None };
            let r = job(&theirs, &mut rep);
            let _ = rep.tx.send(Event::Done(r));
        });
        if let Err(e) = spawned {
            let _ = tx.send(Event::Done(Err(e.into())));
        }
        Self { rx, cancel }
    }
}

impl<T> Task<T> {
    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    /// Próxima mensagem, sem esperar. Thread que morreu sem responder vira [`DlError::Worker`].
    pub fn poll(&self) -> Option<Event<T>> {
        match self.rx.try_recv() {
            Ok(e) => Some(e),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Event::Done(Err(DlError::Worker))),
        }
    }
}

impl<T> Drop for Task<T> {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// Uma página da lista (ou da busca). `fresh` = sem o cache.
pub fn list_mods(http: Arc<dyn net::Http>, cache: Option<catalog::Cache>, query: api::Query, fresh: bool) -> Task<api::Page> {
    Task::spawn("moonlua-mods-lista", move |cancel, _| catalog::fetch(&*http, cache.as_ref(), &query, fresh, cancel))
}

/// Arquivos publicados de um mod.
pub fn list_files(http: Arc<dyn net::Http>, mod_id: u64) -> Task<api::Downloads> {
    let url = api::files_url(mod_id);
    Task::spawn("moonlua-mods-arquivos", move |cancel, _| api::parse_files(&catalog::get_retrying(&*http, &url, cancel)?))
}

/// Baixa, extrai e instala em `mods_dir`.
pub fn install_mod(http: Arc<dyn net::Http>, mods_dir: PathBuf, entry: api::ModEntry, file: api::RemoteFile) -> Task<install::Installed> {
    Task::spawn("moonlua-mods-download", move |cancel, rep| {
        install::download_and_install(&*http, &mods_dir, &entry, &file, cancel, &mut |p| rep.progress(p))
    })
}

/// Baixa um mirror ([`mediafire::is_file_link`]) e instala como qualquer pacote. `entry` = o mod do GameBanana de que ele é.
pub fn install_mirror(http: Arc<dyn net::Http>, mods_dir: PathBuf, url: String, entry: Option<api::ModEntry>) -> Task<install::Installed> {
    Task::spawn("moonlua-mods-mirror", move |cancel, rep| {
        install::install_mirror(&*http, &mods_dir, &url, entry.as_ref(), cancel, &mut |p| rep.progress(p))
    })
}

/// Instala um pacote (ou pasta) deste computador. `entry` = o mod do GameBanana a que ele pertence, se for um mirror.
pub fn install_local(mods_dir: PathBuf, source: PathBuf, entry: Option<api::ModEntry>) -> Task<install::Installed> {
    Task::spawn("moonlua-mods-importar", move |cancel, rep| {
        install::install_local(&mods_dir, &source, entry.as_ref(), cancel, &mut |p| rep.progress(p))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait<T>(t: &Task<T>) -> (Vec<Progress>, Result<T>) {
        let start = Instant::now();
        let mut seen = Vec::new();
        while start.elapsed() < Duration::from_secs(20) {
            match t.poll() {
                Some(Event::Progress(p)) => seen.push(p),
                Some(Event::Done(r)) => return (seen, r),
                None => std::thread::sleep(Duration::from_millis(1)),
            }
        }
        panic!("a tarefa não terminou");
    }

    #[test]
    fn progress_is_throttled_but_the_last_one_always_arrives() {
        let t = Task::spawn("t", |_, rep| {
            for done in 0..=5000 {
                rep.progress(Progress { phase: Phase::Download, done, total: 5000 });
            }
            Ok(7)
        });
        let (seen, r) = wait(&t);
        assert_eq!(r, Ok(7));
        assert_eq!(seen.last().map(|p| p.done), Some(5000));
        assert!(seen.len() < 500, "{} mensagens", seen.len());
    }

    #[test]
    fn cancel_and_drop_reach_the_thread() {
        let spin = |c: &Cancel, _: &mut Reporter<()>| loop {
            c.check()?;
            std::thread::sleep(Duration::from_millis(1));
        };
        let t = Task::spawn("t", spin);
        assert!(t.poll().is_none());
        t.cancel();
        assert_eq!(wait(&t).1, Err(DlError::Cancelled));
        let t = Task::spawn("t", spin);
        let flag = t.cancel.clone();
        drop(t);
        assert!(flag.is_cancelled());
    }

    #[test]
    fn a_dead_thread_is_an_error_not_a_hang() {
        let (tx, rx) = mpsc::channel::<Event<()>>();
        drop(tx);
        let t = Task { rx, cancel: Cancel::default() };
        assert!(matches!(t.poll(), Some(Event::Done(Err(DlError::Worker)))));
    }

    #[test]
    fn ratio_never_leaves_the_bar() {
        let p = |done, total| Progress { phase: Phase::Extract, done, total }.ratio();
        assert_eq!((p(5, 0), p(1, 2), p(9, 2)), (0.0, 0.5, 1.0));
    }
}
