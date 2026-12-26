//! Medição do ritmo dos quadros no gameplay (`MOONLUA_FRAME_LOG`), igual nos dois hosts.
//!
//! - `MOONLUA_FRAME_LOG=1`: uma linha `[frame]` por quadro acima de 40 ms (ou do número dado) e um resumo por música.
//! - `MOONLUA_FRAME_CSV=<pasta>`: também grava todos os quadros da música, um arquivo por partida.
//! - `MOONLUA_FRAME_SYNC=1`: espera a GPU terminar cada quadro antes do `present`, para separar trabalho da GPU (`gpu`) de
//!   espera na troca (`present`). Só para diagnóstico: muda o ritmo do jogo.
//!
//! O resumo não usa um limite fixo: quadro longo é o que passa de 1,5× a mediana. Assim um tropeço de 35 ms, que fica abaixo dos
//! 40 ms da linha avulsa, também conta. Para cada um diz qual etapa cresceu, e se eles se repetem num intervalo regular.
//!
//! Medir não aloca durante a música; formatar e gravar só no fim dela.

use std::fmt::Write as _;
use std::path::PathBuf;

const SPIKE_MS: f32 = 40.0;
/// Quadro longo = mais que isto × a mediana.
const LONG: f32 = 1.5;
/// Quadros do começo que não contam (primeiras subidas de textura, abertura do log).
const WARMUP: usize = 30;
/// ~10 min a 144 fps. Depois disto os quadros param de ser guardados.
const CAPACITY: usize = 90_000;
/// Intervalos a até esta fração do típico contam como regulares.
const REGULAR: f32 = 0.15;

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}

fn on(name: &str) -> bool {
    env(name).is_some_and(|v| !matches!(v.as_str(), "0" | "false" | "off"))
}

/// Limite da linha avulsa; `None` = log desligado.
fn threshold(v: Option<&str>) -> Option<f32> {
    match v? {
        "0" | "false" | "off" => None,
        v => Some(v.parse::<f32>().ok().filter(|ms| ms.is_finite() && *ms > 1.0).unwrap_or(SPIKE_MS)),
    }
}

fn limit_from_env() -> Option<f32> {
    threshold(env("MOONLUA_FRAME_LOG").as_deref()).or(env("MOONLUA_FRAME_CSV").map(|_| SPIKE_MS))
}

/// O log de quadros está ligado?
pub fn wanted() -> bool {
    limit_from_env().is_some()
}

/// `MOONLUA_FRAME_SYNC=1`.
pub fn wants_gpu_sync() -> bool {
    on("MOONLUA_FRAME_SYNC")
}

/// As etapas de um quadro, na ordem em que acontecem.
pub const STAGES: [&str; 8] = ["upd", "rend", "gl", "gpu", "acquire", "present", "ritmo", "resto"];

/// Tempos de um quadro, em ms.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Frame {
    pub song_ms: f64,
    /// Do começo deste ao começo do próximo.
    pub total: f32,
    /// Entrada e lógica (inclui `aud`).
    pub upd: f32,
    /// Montagem da lista de desenho. No macroquad inclui a entrega dos comandos ao driver, feita a cada troca de câmera.
    pub rend: f32,
    pub aud: f32,
    /// wgpu: encode + `queue.submit`. macroquad: só os comandos que sobraram para o fim do desenho.
    pub gl: f32,
    /// Espera pela GPU, só com `MOONLUA_FRAME_SYNC=1`.
    pub gpu: f32,
    /// `get_current_texture` (wgpu).
    pub acquire: f32,
    /// Troca de buffers. No macroquad inclui os eventos da janela.
    pub present: f32,
    /// Espera do próprio jogo pelo teto de fps.
    pub pace: f32,
}

impl Frame {
    fn stages(&self) -> [f32; 8] {
        let s = [self.upd, self.rend, self.gl, self.gpu, self.acquire, self.present, self.pace];
        let rest = (self.total - s.iter().sum::<f32>()).max(0.0);
        [s[0], s[1], s[2], s[3], s[4], s[5], s[6], rest]
    }
}

/// O que uma música mostrou.
#[derive(Debug, Clone, PartialEq)]
pub struct Summary {
    pub frames: usize,
    pub avg_ms: f32,
    pub p50: f32,
    pub p95: f32,
    pub p99: f32,
    pub worst: f32,
    /// Quadros longos.
    pub long: usize,
    /// Atualizações de tela perdidas, contando a mediana como uma.
    pub lost: usize,
    /// Quantos dos longos cresceram em cada etapa de [`STAGES`].
    pub blame: [usize; 8],
    /// `(intervalo típico entre longos em ms, fração dos intervalos perto dele)`.
    pub every: Option<(f32, f32)>,
}

fn median(v: &mut [f32]) -> f32 {
    v.sort_by(f32::total_cmp);
    v.get(v.len() / 2).copied().unwrap_or(0.0)
}

pub fn summarize(frames: &[Frame]) -> Option<Summary> {
    if frames.len() < 10 {
        return None;
    }
    let mut totals: Vec<f32> = frames.iter().map(|f| f.total).collect();
    let p50 = median(&mut totals);
    let at = |q: f32| totals[((totals.len() - 1) as f32 * q).round() as usize];
    let typical: [f32; 8] = std::array::from_fn(|i| median(&mut frames.iter().map(|f| f.stages()[i]).collect::<Vec<_>>()));
    let (mut long, mut lost, mut blame, mut gaps, mut clock, mut last) = (0, 0, [0; 8], Vec::new(), 0.0f64, None);
    for f in frames {
        if f.total > p50 * LONG {
            long += 1;
            lost += ((f.total / p50).round() as usize).saturating_sub(1);
            let s = f.stages();
            let worst = (0..8).max_by(|a, b| (s[*a] - typical[*a]).total_cmp(&(s[*b] - typical[*b]))).unwrap_or(7);
            blame[worst] += 1;
            if let Some(l) = last.replace(clock) {
                gaps.push((clock - l) as f32);
            }
        }
        clock += f64::from(f.total);
    }
    let every = (gaps.len() >= 8).then(|| {
        let m = median(&mut gaps);
        (m, gaps.iter().filter(|g| (**g - m).abs() <= m * REGULAR).count() as f32 / gaps.len() as f32)
    });
    Some(Summary { frames: frames.len(), avg_ms: totals.iter().sum::<f32>() / totals.len() as f32, p50, p95: at(0.95), p99: at(0.99), worst: at(1.0), long, lost, blame, every })
}

impl Summary {
    fn lines(&self) -> String {
        let mut o = format!(
            "[frame] {} quadros | média {:.1} ms ({:.1} fps) | p50 {:.1} | p95 {:.1} | p99 {:.1} | pior {:.1}\n[frame] {} longos (> {:.1} ms), {} atualizações de tela perdidas",
            self.frames,
            self.avg_ms,
            1000.0 / self.avg_ms.max(0.001),
            self.p50,
            self.p95,
            self.p99,
            self.worst,
            self.long,
            self.p50 * LONG,
            self.lost
        );
        if self.long > 0 {
            o.push_str(" | cresceu em:");
            for (name, n) in STAGES.iter().zip(self.blame).filter(|(_, n)| *n > 0) {
                let _ = write!(o, " {name} {:.0}%", n as f32 * 100.0 / self.long as f32);
            }
        }
        if let Some((ms, share)) = self.every {
            let _ = write!(o, "\n[frame] intervalo entre longos: {ms:.0} ms ({:.0}% regulares)", share * 100.0);
            if share >= 0.7 {
                o.push_str(" -> periódico: relógio próprio, não um tropeço isolado");
            }
        }
        o
    }
}

/// Gravador de tela rodando agora (só Linux): ele muda a medição.
fn recorder() -> Option<&'static str> {
    let dir = std::fs::read_dir("/proc").ok()?;
    let names = dir.flatten().filter_map(|e| std::fs::read_to_string(e.path().join("comm")).ok());
    names.map(|n| n.trim().to_owned()).find_map(|n| match n.as_str() {
        // O kernel corta o nome em 15 letras.
        n if n.starts_with("gpu-screen-reco") => Some("gpu-screen-recorder"),
        "obs" => Some("obs"),
        "wf-recorder" => Some("wf-recorder"),
        _ => None,
    })
}

pub struct FrameLog {
    /// `None` = desligado.
    spike_ms: Option<f32>,
    csv: Option<PathBuf>,
    /// Host, janela e modo de apresentação.
    what: String,
    frames: Vec<Frame>,
    /// Quadros vistos nesta música (com os do aquecimento).
    seen: usize,
    recorder: Option<&'static str>,
}

impl FrameLog {
    pub fn from_env(what: impl Into<String>) -> Self {
        let csv = env("MOONLUA_FRAME_CSV").map(PathBuf::from);
        let spike_ms = limit_from_env();
        let frames = Vec::with_capacity(if spike_ms.is_some() { CAPACITY } else { 0 });
        Self { spike_ms, csv, what: what.into(), frames, seen: 0, recorder: None }
    }

    pub fn is_on(&self) -> bool {
        self.spike_ms.is_some()
    }

    /// O modo de apresentação mudou.
    pub fn set_what(&mut self, what: String) {
        self.what = what;
    }

    /// Um quadro do gameplay.
    pub fn push(&mut self, f: Frame) {
        let Some(limit) = self.spike_ms else { return };
        if self.seen == 0 {
            self.recorder = recorder();
            eprintln!("[frame] {}", self.header());
        }
        self.seen += 1;
        if self.seen <= WARMUP {
            return;
        }
        if f.total > limit {
            eprintln!(
                "[frame] t={:.0} ms | total {:.1} | upd {:.1} | rend {:.1} | aud {:.1} | gl {:.1} | gpu {:.1} | acquire {:.1} | present {:.1} | ritmo {:.1}",
                f.song_ms, f.total, f.upd, f.rend, f.aud, f.gl, f.gpu, f.acquire, f.present, f.pace
            );
        }
        if self.frames.len() < self.frames.capacity() {
            self.frames.push(f);
        }
    }

    fn header(&self) -> String {
        let build = if cfg!(debug_assertions) { "debug (sem otimização: não serve para medir)" } else { "release" };
        let session = env("XDG_SESSION_TYPE").unwrap_or_else(|| "?".into());
        let sync = if wants_gpu_sync() { " | espera a GPU (MOONLUA_FRAME_SYNC)" } else { "" };
        format!("{} | build {build} | sessão {session} | gravador: {}{sync}", self.what, self.recorder.unwrap_or("nenhum"))
    }

    /// Fim (ou reinício) da música: resumo, CSV e contagem zerada.
    pub fn end_song(&mut self, why: &str) {
        if self.seen > 0 && self.recorder.is_none() {
            // Pode ter sido ligado no meio.
            self.recorder = recorder();
        }
        if let Some(s) = summarize(&self.frames) {
            eprintln!("[frame] {why} | {}\n{}", self.header(), s.lines());
            self.write_csv();
        }
        self.reset();
    }

    /// Música nova: zera sem resumo.
    pub fn reset(&mut self) {
        self.frames.clear();
        self.seen = 0;
    }

    fn write_csv(&self) {
        let Some(dir) = &self.csv else { return };
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let path = dir.join(format!("quadros-{stamp}.csv"));
        let mut o = String::with_capacity(self.frames.len() * 70 + 200);
        let _ = writeln!(o, "# {}\nsong_ms,total,{},aud", self.header(), STAGES.join(","));
        for f in &self.frames {
            let _ = write!(o, "{:.1},{:.3}", f.song_ms, f.total);
            for s in f.stages() {
                let _ = write!(o, ",{s:.3}");
            }
            let _ = writeln!(o, ",{:.3}", f.aud);
        }
        match std::fs::create_dir_all(dir).and_then(|()| std::fs::write(&path, o)) {
            Ok(()) => eprintln!("[frame] quadros em {}", path.display()),
            Err(e) => eprintln!("[frame] não gravei {}: {e}", path.display()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(total: f32, present: f32, upd: f32) -> Frame {
        Frame { total, present, upd, rend: 0.5, ..Default::default() }
    }

    #[test]
    fn a_regular_35_ms_hitch_shows_up_and_blames_the_present() {
        // Um a cada 9 quadros, como nos logs da GTX 970: nenhum passa de 40 ms.
        let f: Vec<Frame> = (0..900).map(|i| if i % 9 == 4 { frame(35.0, 34.0, 0.1) } else { frame(16.7, 15.8, 0.1) }).collect();
        let s = summarize(&f).unwrap();
        assert_eq!((s.long, s.lost, s.blame[5]), (100, 100, 100));
        let (ms, share) = s.every.unwrap();
        assert!((ms - 168.6).abs() < 0.5 && share == 1.0, "{ms} {share}");
        assert!(s.lines().contains("periódico") && s.lines().contains("present 100%"), "{}", s.lines());
    }

    #[test]
    fn scattered_engine_hitches_are_not_periodic() {
        let long = [40, 95, 300, 310, 480, 500, 720, 1100, 1130, 1700];
        let f: Vec<Frame> = (0..2000).map(|i| if long.contains(&i) { frame(30.0, 1.0, 28.0) } else { frame(16.7, 15.8, 0.1) }).collect();
        let s = summarize(&f).unwrap();
        assert_eq!((s.long, s.blame[0]), (10, 10));
        assert!(s.every.unwrap().1 < 0.7 && !s.lines().contains("periódico"));
        assert!(summarize(&f[..5]).is_none());
    }

    #[test]
    fn threshold_reads_flags_and_numbers() {
        assert_eq!([threshold(None), threshold(Some("0")), threshold(Some("1")), threshold(Some("33")), threshold(Some("sim"))], [None, None, Some(40.0), Some(33.0), Some(40.0)]);
    }
}
