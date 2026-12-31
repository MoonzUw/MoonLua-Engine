//! Cutscenes em vídeo do Story Mode: antes da música (`VideoCutscene.play(...)`) e depois dela (`CutsceneType.ENDING`), achadas
//! no `.hxc` da música, que é só lido.
//!
//! O jogo não traz um decodificador: usa o programa `ffmpeg` do sistema, num processo à parte. Sem ele, sem o arquivo ou com
//! um vídeo quebrado, a cutscene é pulada com um aviso no log e a música segue. O vídeo vem reduzido para 1280×720, até
//! [`MAX_FPS`] quadros por segundo.
//!
//! Vídeo que não toca (sem `ffmpeg`, arquivo ausente ou quebrado) vira uma imagem parada: a que [`FILE`] manda, a de mesmo nome ao
//! lado dele, ou `images/<nome>`. Sem nenhuma, a cutscene mostra um cartão por [`CARD_SECS`].
//!
//! [`FILE`], do mod ou do overlay dele, também diz os vídeos das músicas cujos scripts a engine não lê (`.hx`):
//! `{"songs": {"silly-billy": {"intro": "abertura", "outro": "fim"}}, "stills": {"abertura": "cutscenes/abertura"}}`.
//! Os do meio da música são Lua no overlay (`startVideo`, `makeVideoSprite`).

use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender, TryRecvError, channel, sync_channel};
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use kira::sound::static_sound::{StaticSoundData, StaticSoundHandle};

use crate::assets;
use crate::gfx::{Blend, Filter, RenderList, SpriteParams, Tex, TextureStore};
use crate::script_entry::{quoted, song_script_for};
use crate::settings::tr;

const W: usize = 1280;
const H: usize = 720;
const FRAME_BYTES: usize = W * H * 4;
const MAX_FPS: u32 = 30;
/// Quadros prontos à espera.
const QUEUE: usize = 6;
const RATE: u32 = 48_000;
/// Sem quadro nenhum neste tempo, desiste.
const GIVE_UP: f32 = 8.0;
/// Vídeo mais comprido que isto fica sem o resto do som.
const MAX_SECS: usize = 15 * 60;
/// O aviso de como pular aparece no começo.
const HINT_SECS: f32 = 3.5;
/// Quanto a imagem parada, ou o cartão, fica no lugar do vídeo.
const STILL_SECS: f32 = 5.0;
const CARD_SECS: f32 = 2.0;
/// Em `data/`.
pub const FILE: &str = "videos.json";

/// Vídeos que o script de uma música toca.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SongVideos {
    pub intro: Option<PathBuf>,
    pub outro: Option<PathBuf>,
}

impl SongVideos {
    pub fn of_song(song: &str, variation: Option<&str>) -> Self {
        let hook = VideoHooks::load().songs.remove(&crate::lua_runtime::song_folder(song)).unwrap_or_default();
        let [intro, outro] = song_script_for(song, variation).map(|t| video_names(&t)).unwrap_or_default();
        let file = |n: Option<String>| n.and_then(|n| find_video(&n).or_else(|| still_of(&n)));
        Self { intro: file(hook.intro.or(intro)), outro: file(hook.outro.or(outro)) }
    }
}

/// Um [`FILE`].
#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
struct VideoHooks {
    /// Pela pasta da música.
    songs: HashMap<String, SongHook>,
    /// Vídeo → imagem em `images/`.
    stills: HashMap<String, String>,
}

#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
struct SongHook {
    intro: Option<String>,
    outro: Option<String>,
}

impl VideoHooks {
    fn parse(text: &str) -> Self {
        serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap_or_else(|e| {
            crate::song::warn_once(format!("[video] WARN: data/{FILE} ignorado: {e}"));
            Self::default()
        })
    }

    /// O do primeiro mod ativo que tem um.
    fn load() -> Self {
        assets::find_asset(&format!("data/{FILE}")).and_then(|p| std::fs::read_to_string(p).ok()).map(|t| Self::parse(&t)).unwrap_or_default()
    }
}

fn is_safe(name: &str) -> bool {
    !name.is_empty() && !name.contains("..") && !name.starts_with('/') && !name.contains(['\\', ':'])
}

fn is_image(path: &Path) -> bool {
    ["png", "jpg", "jpeg", "webp"].iter().any(|e| crate::compat::has_ext(path, e))
}

/// A imagem que fica no lugar do vídeo `name`.
pub(crate) fn still_of(name: &str) -> Option<PathBuf> {
    let base = name.trim_end_matches(".mkv").trim_end_matches(".mp4");
    let hooked = VideoHooks::load().stills.remove(base).filter(|n| is_safe(n)).and_then(|n| assets::find_image(&n));
    let beside = || ["png", "jpg"].iter().find_map(|e| assets::find_asset(&format!("videos/{base}.{e}")));
    hooked.or_else(|| is_safe(base).then(|| beside().or_else(|| assets::find_image(base)))?)
}

/// Há um `ffmpeg` que abre? Só pergunta uma vez.
fn has_ffmpeg() -> bool {
    static FOUND: OnceLock<bool> = OnceLock::new();
    *FOUND.get_or_init(|| Command::new("ffmpeg").arg("-version").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success()))
}

/// O que um sprite de vídeo mostra.
pub(crate) enum Shown {
    Clip(PathBuf, [f32; 2]),
    /// Nome em `images/` e tamanho.
    Still(String, [f32; 2]),
}

/// O vídeo `name`, ou a imagem que o substitui quando não há como tocá-lo. `None` = nada, com um aviso.
pub(crate) fn clip_or_still(name: &str) -> Option<Shown> {
    let file = find_video(name);
    if let Some(f) = file.as_ref().filter(|_| has_ffmpeg()) {
        return Some(Shown::Clip(f.clone(), frame_size(f).unwrap_or([W as f32, H as f32])));
    }
    // O cenário só abre imagens de `images/`.
    let still = VideoHooks::load().stills.remove(name).unwrap_or_else(|| name.to_owned());
    let size = Some(&still).filter(|n| is_safe(n)).and_then(|n| assets::find_image(n)).and_then(|p| crate::stage_setup::image_size(&p));
    let why = if file.is_none() { "arquivo ausente" } else { "sem ffmpeg" };
    crate::song::warn_once(format!("[video] WARN vídeo=\"{name}\" motivo=\"{why}\" ação={}", if size.is_some() { "imagem parada" } else { "nada no lugar" }));
    Some(Shown::Still(still, size?))
}

/// Vídeo de abertura de um mod, uma vez só: um módulo que, ao trocar de tela, abre uma tela dele
/// (`ScriptedMusicBeatState.init('X')`) que só toca um vídeo e segue para o título. Devolve o nome em `Paths.videos(...)`.
fn opening_of(script: &str) -> Option<String> {
    let code: String = script.lines().map(|l| l.split_once("//").map_or(l, |(c, _)| c)).collect::<Vec<_>>().join("\n");
    let opens = code.contains("onStateChangeEnd") || code.contains("onStateChangeBegin");
    let (_, rest) = code.split_once("ScriptedMusicBeatState.init(").filter(|_| opens)?;
    let (class, _) = quoted(rest.trim_start())?;
    let (_, body) = code.split_once(&format!("class {class} "))?;
    let (_, arg) = body.split_once("Paths.videos(").filter(|_| body.contains("new TitleState("))?;
    if let Some((name, _)) = quoted(arg.trim_start()) {
        return Some(name.to_owned());
    }
    let var = arg.split(')').next()?.trim();
    body.lines().find_map(|l| {
        let (left, right) = l.split_once('=')?;
        let left = left.trim().trim_start_matches("public ").trim_start_matches("var ");
        (left.split(':').next()?.trim() == var).then(|| quoted(right.trim_start()))?.map(|(n, _)| n.to_owned())
    })
}

/// O vídeo de abertura do primeiro mod ativo que tem um.
pub fn opening() -> Option<PathBuf> {
    let mods = crate::script_entry::modules_by_mod("ScriptedMusicBeatState.init(");
    mods.iter().flatten().find_map(|s| find_video(&opening_of(s)?))
}

/// Nomes em `VideoCutscene.play(Paths.videos(X)[, CutsceneType.ENDING])`: `[antes, depois]`. `X` é um texto ou uma variável que
/// recebe um.
fn video_names(script: &str) -> [Option<String>; 2] {
    let code: Vec<&str> = script.lines().map(|l| l.split_once("//").map_or(l, |(c, _)| c)).collect();
    let mut out = [None, None];
    for (i, line) in code.iter().enumerate() {
        let Some((_, call)) = line.split_once("VideoCutscene.play(") else { continue };
        let Some((_, arg)) = call.split_once("Paths.videos(") else { continue };
        let name = match quoted(arg.trim_start()) {
            Some((n, _)) => Some(n),
            None => {
                let var = arg.split(')').next().unwrap_or("").trim();
                code[..i].iter().rev().filter(|_| !var.is_empty()).find_map(|l| {
                    let (left, right) = l.split_once('=')?;
                    (left.trim_start_matches([' ', '\t']).trim_start_matches("var ").trim() == var).then(|| quoted(right.trim_start()))?.map(|(n, _)| n)
                })
            }
        };
        let slot = &mut out[usize::from(call.contains("ENDING"))];
        if slot.is_none() {
            *slot = name.map(str::to_owned);
        }
    }
    out
}

pub(crate) fn find_video(name: &str) -> Option<PathBuf> {
    let safe = is_safe(name);
    let base = name.trim_end_matches(".mkv").trim_end_matches(".mp4");
    let dirs = ["videos/videos", "videos"];
    let found = dirs.iter().filter(|_| safe).find_map(|d| ["mp4", "mkv"].iter().find_map(|e| assets::find_asset(&format!("{d}/{base}.{e}"))));
    if found.is_none() {
        crate::song::warn_once(format!("[video] WARN: `{name}` não está nos assets nem nos mods"));
    }
    found
}

/// Duração de um MP4, da caixa `mvhd`. `None` = outro formato ou arquivo quebrado.
pub(crate) fn length_ms(path: &Path) -> Option<f64> {
    const MAX_MOOV: u64 = 64 * 1024 * 1024;
    let mut f = std::fs::File::open(path).ok()?;
    let end = f.metadata().ok()?.len();
    let mut at = 0u64;
    while at + 8 <= end {
        let mut head = [0u8; 16];
        f.seek(SeekFrom::Start(at)).ok()?;
        f.read_exact(&mut head[..8]).ok()?;
        let (mut size, mut body) = (u64::from(u32::from_be_bytes([head[0], head[1], head[2], head[3]])), at + 8);
        if size == 1 {
            f.read_exact(&mut head[8..]).ok()?;
            (size, body) = (u64::from_be_bytes(head[8..].try_into().ok()?), at + 16);
        }
        let next = if size == 0 { end } else { at.checked_add(size)? };
        // Uma caixa vazia (`free`) só tem o cabeçalho.
        if next < body || next > end {
            return None;
        }
        if &head[4..8] == b"moov" {
            let mut moov = vec![0u8; (next - body).min(MAX_MOOV) as usize];
            f.read_exact(&mut moov).ok()?;
            let b = &moov[moov.windows(4).position(|w| w == b"mvhd")? + 4..];
            let n = |i: usize, len: usize| Some(b.get(i..i + len)?.iter().fold(0u64, |a, x| a << 8 | u64::from(*x)));
            let (scale, length) = if n(0, 1)? == 1 { (n(20, 4)?, n(24, 8)?) } else { (n(12, 4)?, n(16, 4)?) };
            return (scale > 0 && length > 0).then(|| length as f64 / scale as f64 * 1000.0);
        }
        at = next;
    }
    None
}

/// Largura e altura de um vídeo, lidas da caixa `tkhd` de um MP4 sem abrir o `ffmpeg`. `None` = outro formato ou arquivo quebrado.
pub(crate) fn frame_size(path: &Path) -> Option<[f32; 2]> {
    /// Procura as caixas entre `at` e `end` e devolve o maior quadro de uma faixa.
    fn scan(f: &mut (impl Read + Seek), mut at: u64, end: u64, depth: u8) -> Option<[f32; 2]> {
        let mut best = None;
        while at + 8 <= end {
            let mut head = [0u8; 16];
            f.seek(SeekFrom::Start(at)).ok()?;
            f.read_exact(&mut head[..8]).ok()?;
            let (mut size, mut start) = (u64::from(u32::from_be_bytes([head[0], head[1], head[2], head[3]])), at + 8);
            if size == 1 {
                f.read_exact(&mut head[8..]).ok()?;
                (size, start) = (u64::from_be_bytes(head[8..].try_into().ok()?), at + 16);
            }
            let next = if size == 0 { end } else { at.checked_add(size)?.min(end) };
            if next < at + 8 {
                return best;
            }
            let found = match &head[4..8] {
                b"moov" | b"trak" if depth < 3 => scan(f, start, next, depth + 1),
                b"tkhd" if next >= start + 8 => {
                    let mut dims = [0u8; 8];
                    f.seek(SeekFrom::Start(next - 8)).ok()?;
                    f.read_exact(&mut dims).ok()?;
                    // Ponto fixo 16.16.
                    let at = |i: usize| f32::from(u16::from_be_bytes([dims[i], dims[i + 1]]));
                    Some([at(0), at(4)]).filter(|[w, h]| *w >= 1.0 && *h >= 1.0)
                }
                _ => None,
            };
            best = found.or(best);
            at = next;
        }
        best
    }
    let mut f = std::fs::File::open(path).ok()?;
    let end = f.metadata().ok()?.len();
    scan(&mut f, 0, end, 0)
}

/// `ffmpeg` só com leitura de arquivo local e do formato que a extensão diz: um vídeo de mod não abre rede nem outros arquivos.
fn ffmpeg(path: &Path) -> Command {
    ffmpeg_with(path, &[])
}

/// [`ffmpeg`] com opções de leitura antes do arquivo.
fn ffmpeg_with(path: &Path, reading: &[&str]) -> Command {
    ffmpeg_as(path, if path.extension().is_some_and(|e| e == "mkv") { "matroska" } else { "mov" }, reading)
}

fn ffmpeg_as(path: &Path, container: &str, reading: &[&str]) -> Command {
    let mut c = Command::new("ffmpeg");
    c.args(["-nostdin", "-hide_banner", "-protocol_whitelist", "file", "-f", container]).args(reading).arg("-i");
    c.arg(std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf()));
    c.stdin(Stdio::null()).stdout(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // sem janela de console
    }
    c
}

/// Uma imagem que a engine não abre, convertida para PNG. `None` = sem `ffmpeg`, ou ela está estragada.
pub(crate) fn to_png(image: &[u8]) -> Option<Vec<u8>> {
    use std::io::Write;
    let mut c = Command::new("ffmpeg");
    c.args(["-nostdin", "-hide_banner", "-loglevel", "error", "-protocol_whitelist", "pipe", "-i", "pipe:0", "-frames:v", "1", "-pix_fmt", "rgba", "-f", "image2pipe", "-c:v", "png", "pipe:1"]);
    c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    let mut child = Killed(c.spawn().ok()?);
    let (mut to, mut from) = (child.0.stdin.take()?, child.0.stdout.take()?);
    let image = image.to_vec();
    let feed = std::thread::spawn(move || to.write_all(&image));
    let mut png = Vec::new();
    std::io::Read::read_to_end(&mut from, &mut png).ok()?;
    let _ = feed.join();
    png.starts_with(b"\x89PNG").then_some(png)
}

/// Quadros por segundo da saída, na linha `Stream ... 24 fps` depois de `Output #0`.
fn fps_of(line: &str) -> Option<f32> {
    let before = line.split_once(" fps")?.0;
    before.rsplit([',', ' ']).next()?.trim().parse().ok().filter(|f: &f32| *f > 0.0)
}

/// Processo encerrado quando o vídeo acaba ou é pulado.
struct Killed(Child);

impl Drop for Killed {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// O que sair da saída de texto do ffmpeg até a taxa de quadros; o resto é lido e descartado, para ele não travar.
fn read_fps(err: impl Read + Send + 'static) -> Receiver<f32> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let mut output = false;
        for line in BufReader::new(err).lines().map_while(Result::ok) {
            output |= line.starts_with("Output #0");
            if let Some(f) = output.then(|| fps_of(&line)).flatten() {
                let _ = tx.send(f);
            }
        }
    });
    rx
}

fn read_frames(mut from: impl Read, to: &SyncSender<Vec<u8>>, used: &Receiver<Vec<u8>>, bytes: usize) {
    loop {
        let mut buf = used.try_recv().unwrap_or_else(|_| vec![0; bytes]);
        if from.read_exact(&mut buf).is_err() || to.send(buf).is_err() {
            return;
        }
    }
}

/// O som inteiro, em estéreo.
fn read_sound(path: &Path) -> Option<StaticSoundData> {
    sound_from(ffmpeg(path))
}

/// O som de um arquivo de áudio em `container` (`ogg`, `mp3`...), até onde der para ler. `None` = sem `ffmpeg`, ou nada nele.
pub(crate) fn read_audio(path: &Path, container: &str) -> Option<StaticSoundData> {
    sound_from(ffmpeg_as(path, container, &[]))
}

fn sound_from(mut cmd: Command) -> Option<StaticSoundData> {
    cmd.args(["-v", "error", "-vn", "-ac", "2", "-ar", "48000", "-f", "f32le", "pipe:1"]).stderr(Stdio::null());
    let mut child = Killed(cmd.spawn().ok()?);
    let mut raw = Vec::new();
    child.0.stdout.take()?.take((MAX_SECS * RATE as usize * 8) as u64).read_to_end(&mut raw).ok()?;
    let sample = |b: &[u8]| f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    let frames: Arc<[kira::Frame]> = raw.chunks_exact(8).map(|c| kira::Frame { left: sample(&c[..4]), right: sample(&c[4..]) }).collect();
    (!frames.is_empty()).then(|| StaticSoundData { sample_rate: RATE, frames, settings: Default::default(), slice: None })
}

/// Um vídeo tocando.
pub struct VideoPlayer {
    _process: Killed,
    frames: Receiver<Vec<u8>>,
    used: std::sync::mpsc::Sender<Vec<u8>>,
    rate: Receiver<f32>,
    fps: f32,
    sound: Option<Receiver<Option<StaticSoundData>>>,
    handle: Option<StaticSoundHandle>,
    /// Primeiro quadro já chegou: o relógio anda.
    running: bool,
    clock: f32,
    waited: f32,
    /// Quadros já tirados da fila.
    shown: u32,
    /// Quadro à espera de ir para a textura.
    pending: Option<Vec<u8>>,
    done: bool,
}

impl VideoPlayer {
    pub fn open(path: &Path) -> Option<Self> {
        let mut cmd = ffmpeg(path);
        let filter = format!("fps='min(source_fps,{MAX_FPS})',scale={W}:{H}:force_original_aspect_ratio=decrease,pad={W}:{H}:(ow-iw)/2:(oh-ih)/2");
        cmd.args(["-an", "-sn", "-vf", &filter, "-pix_fmt", "rgba", "-f", "rawvideo", "pipe:1"]).stderr(Stdio::piped());
        let mut child = match cmd.spawn() {
            Ok(c) => Killed(c),
            Err(e) => {
                eprintln!("[video] cutscene pulada: não consegui abrir o `ffmpeg` ({e}). Instale-o para ver os vídeos.");
                return None;
            }
        };
        let (out, err) = (child.0.stdout.take()?, child.0.stderr.take()?);
        let rate = read_fps(err);
        let (tx, frames) = sync_channel(QUEUE);
        let (used, used_rx) = channel();
        std::thread::spawn(move || read_frames(out, &tx, &used_rx, FRAME_BYTES));
        let (stx, sound) = channel();
        let audio_path = path.to_path_buf();
        std::thread::spawn(move || {
            let _ = stx.send(read_sound(&audio_path));
        });
        Some(Self {
            _process: child,
            frames,
            used,
            rate,
            fps: 24.0,
            sound: Some(sound),
            handle: None,
            running: false,
            clock: 0.0,
            waited: 0.0,
            shown: 0,
            pending: None,
            done: false,
        })
    }

    /// Avança. `play` toca o som na saída de áudio da música. `false` = acabou.
    pub fn update(&mut self, dt: f32, play: impl FnOnce(StaticSoundData) -> Option<StaticSoundHandle>) -> bool {
        if self.done {
            return false;
        }
        if let Ok(f) = self.rate.try_recv() {
            self.fps = f;
        }
        // Começa com imagem e som juntos.
        if !self.running {
            self.waited += dt;
            if self.pending.is_none() {
                match self.frames.try_recv() {
                    Ok(f) => (self.pending, self.shown) = (Some(f), 1),
                    Err(TryRecvError::Disconnected) => return self.fail(),
                    Err(TryRecvError::Empty) if self.waited > GIVE_UP => return self.fail(),
                    Err(TryRecvError::Empty) => return true,
                }
            }
            let sound = match self.sound.as_ref().map(Receiver::try_recv) {
                Some(Err(TryRecvError::Empty)) if self.waited <= GIVE_UP => return true,
                Some(Ok(s)) => s,
                _ => None,
            };
            self.sound = None;
            self.handle = sound.and_then(play);
            self.running = true;
            return true;
        }
        self.clock += dt;
        // O som manda: a imagem acompanha a posição dele.
        if let Some(h) = &self.handle {
            let at = h.position() as f32;
            if at > 0.0 && h.state() == kira::sound::PlaybackState::Playing && (at - self.clock).abs() > 0.06 {
                self.clock = at;
            }
        }
        while (self.shown as f32) <= self.clock * self.fps {
            match self.frames.try_recv() {
                Ok(f) => {
                    if let Some(old) = self.pending.replace(f) {
                        let _ = self.used.send(old);
                    }
                    self.shown += 1;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.done = true;
                    break;
                }
            }
        }
        !self.done
    }

    fn fail(&mut self) -> bool {
        eprintln!("[video] o ffmpeg não entregou imagem; cutscene pulada");
        self.done = true;
        false
    }

    /// Quadro novo para a textura, se houver.
    fn take_frame(&mut self) -> Option<Vec<u8>> {
        self.pending.take()
    }

    pub fn stop(&mut self) {
        if let Some(h) = self.handle.as_mut() {
            h.stop(kira::Tween { duration: Duration::from_millis(80), ..Default::default() });
        }
        self.done = true;
    }

    /// Espera o primeiro quadro (testes).
    pub fn wait_first_frame(&mut self, limit: Duration) -> bool {
        match self.frames.recv_timeout(limit) {
            Ok(f) => {
                (self.pending, self.shown) = (Some(f), 1);
                true
            }
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => false,
        }
    }
}

/// Quanto antes de aparecer o vídeo do cenário começa a ser lido.
const LEAD_MS: f64 = 3000.0;

/// `size` reduzido para caber em 1280×720, com lados pares.
fn fitted(size: [f32; 2]) -> [u32; 2] {
    let k = (W as f32 / size[0]).min(H as f32 / size[1]).min(1.0);
    size.map(|v| if v.is_finite() { (((v * k) / 2.0).round() as u32 * 2).max(2) } else { 2 })
}

/// Vídeo que passa num prop do cenário enquanto a música toca. O relógio dele é o tempo da música: pausa e derrota o param, e
/// um quadro atrasado é pulado. Sem `ffmpeg`, sem o arquivo ou com ele estragado, fica escondido e aparece o que há atrás.
pub struct SongClip {
    file: PathBuf,
    start_ms: f64,
    looped: bool,
    size: [u32; 2],
    reader: Option<ClipReader>,
    /// Não abre: não tenta outra vez.
    broken: bool,
    tex: Option<Tex>,
    /// A textura já tem um quadro desta partida.
    ready: bool,
}

struct ClipReader {
    _process: Killed,
    frames: Receiver<Vec<u8>>,
    used: Sender<Vec<u8>>,
    rate: Receiver<f32>,
    fps: f32,
    taken: u64,
    pending: Option<Vec<u8>>,
}

impl ClipReader {
    fn open(file: &Path, [w, h]: [u32; 2], looped: bool) -> std::io::Result<Self> {
        let mut cmd = ffmpeg_with(file, if looped { &["-stream_loop", "-1"] } else { &[] });
        let filter = format!("fps='min(source_fps,{MAX_FPS})',scale={w}:{h}");
        cmd.args(["-an", "-sn", "-vf", &filter, "-pix_fmt", "rgba", "-f", "rawvideo", "pipe:1"]).stderr(Stdio::piped());
        let mut child = Killed(cmd.spawn()?);
        let (Some(out), Some(err)) = (child.0.stdout.take(), child.0.stderr.take()) else { return Err(std::io::ErrorKind::BrokenPipe.into()) };
        let (tx, frames) = sync_channel(QUEUE);
        let (used, used_rx) = channel();
        std::thread::spawn(move || read_frames(out, &tx, &used_rx, w as usize * h as usize * 4));
        Ok(Self { _process: child, frames, used, rate: read_fps(err), fps: MAX_FPS as f32, taken: 0, pending: None })
    }
}

impl SongClip {
    /// `size`: o tamanho do vídeo no arquivo.
    pub fn new(file: PathBuf, size: [f32; 2], start_ms: f64, looped: bool) -> Self {
        Self { file, start_ms, looped, size: fitted(size), reader: None, broken: false, tex: None, ready: false }
    }

    /// Leva o vídeo até `song_ms`. Uma vez por quadro com a música andando.
    pub fn follow(&mut self, song_ms: f64) {
        if self.broken || !song_ms.is_finite() || song_ms < self.start_ms - LEAD_MS {
            return;
        }
        if self.reader.is_none() {
            match ClipReader::open(&self.file, self.size, self.looped) {
                Ok(r) => self.reader = Some(r),
                Err(e) => {
                    eprintln!("[video] fundo sem vídeo: não consegui abrir o `ffmpeg` ({e}); fica o cenário parado");
                    self.broken = true;
                    return;
                }
            }
        }
        let Some(r) = self.reader.as_mut() else { return };
        if let Ok(f) = r.rate.try_recv() {
            r.fps = f;
        }
        if song_ms < self.start_ms {
            return; // a fila enche e espera
        }
        // O quadro 0 aparece no começo, o `n` depois de `n / fps` segundos.
        let due = ((song_ms - self.start_ms) / 1000.0 * f64::from(r.fps)) as u64 + 1;
        while r.taken < due {
            match r.frames.try_recv() {
                Ok(f) => {
                    if let Some(old) = r.pending.replace(f) {
                        let _ = r.used.send(old);
                    }
                    r.taken += 1;
                }
                // Atrasado: os próximos quadros são pulados até alcançar a música.
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if r.taken == 0 {
                        eprintln!("[video] {}: o ffmpeg não entregou imagem; fica o cenário parado", self.file.display());
                        self.broken = true;
                    }
                    break; // acabou: fica o último quadro
                }
            }
        }
    }

    /// Passa o quadro novo para a textura, fora do desenho.
    pub fn sync(&mut self, store: &mut dyn TextureStore) {
        let [w, h] = self.size;
        let Some(r) = self.reader.as_mut() else { return };
        let Some(frame) = r.pending.take() else { return };
        if !self.tex.is_some_and(|t| store.update_rgba(t.id, w, h, &frame)) {
            if let Some(old) = self.tex.take() {
                store.release(old.id);
            }
            self.tex = store.upload_rgba(w, h, &frame, Filter::Linear).map_err(|e| eprintln!("[video] {e}")).ok();
        }
        self.ready = self.tex.is_some();
        let _ = r.used.send(frame);
    }

    /// A imagem para desenhar agora. `None` = ainda não há, ou não vai haver.
    pub fn picture(&self) -> Option<Tex> {
        self.tex.filter(|_| self.ready)
    }

    /// Volta ao começo: encerra o `ffmpeg` e esconde o último quadro. A textura fica para a próxima vez.
    pub fn rewind(&mut self) {
        (self.reader, self.ready) = (None, false);
    }

    pub fn release(&mut self, store: &mut dyn TextureStore) {
        self.rewind();
        if let Some(t) = self.tex.take() {
            store.release(t.id);
        }
    }

    /// O `ffmpeg` está aberto?
    pub fn is_open(&self) -> bool {
        self.reader.is_some()
    }
}

/// A tela da cutscene: o vídeo, a textura dele e o aviso de como pular.
#[derive(Default)]
pub struct VideoScreen {
    pub player: Option<VideoPlayer>,
    tex: Option<Tex>,
    visible: bool,
    time: f32,
    /// No lugar do vídeo que não toca.
    card: Option<Card>,
    /// O que mostrar se ele não entregar imagem nenhuma.
    spare: Option<Card>,
}

#[derive(Debug, Clone, PartialEq)]
struct Card {
    /// Vazia = o texto.
    still: Option<PathBuf>,
    left: f32,
}

impl VideoScreen {
    /// Toca `path`, ou mostra a imagem que o substitui. `false` = nenhum dos dois.
    pub fn start(&mut self, path: &Path) -> bool {
        self.open(path, false)
    }

    /// [`start`](Self::start) de uma cutscene, que nunca some calada: sem vídeo nem imagem, um cartão.
    pub fn cutscene(&mut self, path: &Path) -> bool {
        self.open(path, true)
    }

    fn open(&mut self, path: &Path, card: bool) -> bool {
        (self.visible, self.time, self.card) = (false, 0.0, None);
        if is_image(path) {
            self.player = None;
            self.card = Some(Card { still: Some(path.to_path_buf()), left: STILL_SECS });
            return true;
        }
        let still = path.file_stem().and_then(|n| still_of(&n.to_string_lossy()));
        self.spare = (still.is_some() || card).then(|| Card { left: if still.is_some() { STILL_SECS } else { CARD_SECS }, still });
        self.player = VideoPlayer::open(path);
        if self.player.is_none() {
            self.card = self.spare.take();
        }
        self.is_playing()
    }

    pub fn is_playing(&self) -> bool {
        self.player.is_some() || self.card.is_some()
    }

    /// Encerra o vídeo e o som dele. A textura sai no próximo [`sync`](Self::sync).
    pub fn cancel(&mut self) {
        (self.card, self.spare) = (None, None);
        if let Some(mut p) = self.player.take() {
            p.stop();
        }
    }

    /// `false` = acabou ou foi pulado neste quadro.
    pub fn update(&mut self, dt: f32, skip: bool, play: impl FnOnce(StaticSoundData) -> Option<StaticSoundHandle>) -> bool {
        self.time += dt;
        if let Some(c) = &mut self.card {
            c.left -= dt;
            if skip || c.left <= 0.0 {
                self.card = None;
            }
            return self.card.is_some();
        }
        let Some(p) = self.player.as_mut() else { return false };
        if skip {
            p.stop();
        }
        let on = p.update(dt, play);
        if !on {
            // Abriu, mas não saiu quadro nenhum: arquivo estragado.
            let blank = p.shown == 0 && !skip;
            p.stop();
            self.player = None;
            self.card = self.spare.take().filter(|_| blank);
        }
        self.is_playing()
    }

    /// Passa o quadro novo para a textura, ou a devolve quando o vídeo acaba. Uma vez por frame, fora do desenho.
    pub fn sync(&mut self, store: &mut dyn TextureStore) {
        if let Some(c) = &mut self.card {
            // Uma vez só: sem abrir, fica o texto.
            if let Some(path) = c.still.take_if(|_| self.tex.is_none()) {
                self.tex = store.load_image(&path, Filter::Linear).map_err(|e| eprintln!("[video] WARN: {}: {e}", path.display())).ok();
                self.visible = self.tex.is_some();
            }
            return;
        }
        let Some(p) = self.player.as_mut() else {
            return self.release(store);
        };
        let Some(frame) = p.take_frame() else { return };
        let updated = self.tex.is_some_and(|t| store.update_rgba(t.id, W as u32, H as u32, &frame));
        if !updated {
            if let Some(old) = self.tex.take() {
                store.release(old.id);
            }
            self.tex = store.upload_rgba(W as u32, H as u32, &frame, Filter::Linear).map_err(|e| eprintln!("[video] {e}")).ok();
        }
        self.visible = self.tex.is_some();
        let _ = p.used.send(frame);
    }

    pub fn release(&mut self, store: &mut dyn TextureStore) {
        if let Some(t) = self.tex.take() {
            store.release(t.id);
        }
        self.visible = false;
    }

    pub fn render(&self, out: &mut RenderList) {
        out.rect(0.0, 0.0, W as f32, H as f32, 0x0000_00FF);
        if let Some(t) = self.tex.filter(|_| self.visible) {
            let k = (W as f32 / t.w.max(1.0)).min(H as f32 / t.h.max(1.0));
            let size = Some([t.w * k, t.h * k]);
            let p = SpriteParams { dest_size: size, ..Default::default() };
            out.sprite(t, (W as f32 - t.w * k) / 2.0, (H as f32 - t.h * k) / 2.0, 0xFFFF_FFFF, &p, Blend::Alpha);
        } else if self.card.as_ref().is_some_and(|c| c.still.is_none()) {
            let c = macroquad::prelude::Color::new(1.0, 1.0, 1.0, 0.8);
            crate::menu::text_outlined(out, tr("VÍDEO INDISPONÍVEL", "VIDEO UNAVAILABLE"), W as f32 / 2.0, H as f32 / 2.0, 36.0, c, 0.5);
        }
        let alpha = (HINT_SECS - self.time).clamp(0.0, 1.0) * 0.8;
        if alpha > 0.0 {
            let c = macroquad::prelude::Color::new(1.0, 1.0, 1.0, alpha);
            crate::menu::text_outlined(out, tr("Enter/Esc: pular", "Enter/Esc: skip"), W as f32 - 24.0, H as f32 - 24.0, 26.0, c, 1.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_videos_of_a_script() {
        let s = "function a() {\n  var path = 'introX';\n  if (C) path += '-censored';\n  VideoCutscene.play(Paths.videos(path));\n}\n\
                 // VideoCutscene.play(Paths.videos('old'));\nfunction b() { VideoCutscene.play(Paths.videos('endY'), CutsceneType.ENDING); }";
        assert_eq!(video_names(s), [Some("introX".into()), Some("endY".into())]);
        assert_eq!(video_names("VideoCutscene.finishVideo();"), [None, None]);
        assert!(find_video("../segredo").is_none());
    }

    #[test]
    fn a_cutscene_that_cannot_play_becomes_a_picture_or_a_card() {
        let mut v = VideoScreen::default();
        assert!(v.start(Path::new("/nao/existe/quadro.png")) && v.is_playing(), "a imagem parada é a cutscene");
        assert!(v.update(1.0, false, |_| None));
        assert!(!v.update(0.1, true, |_| None), "Enter pula");
        // Arquivo que o ffmpeg (se houver) não abre: o cartão, e a música segue.
        assert!(v.cutscene(Path::new("/nao/existe/moonlua-nada.mp4")));
        let mut carded = false;
        for _ in 0..2000 {
            carded |= v.card.is_some();
            if !v.update(0.01, false, |_| None) {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(carded && !v.is_playing());
    }

    #[test]
    fn reads_the_video_hooks() {
        let h = VideoHooks::parse(r#"{"songs":{"silly-billy":{"intro":"abre"}},"stills":{"abre":"cutscenes/abre"}}"#);
        assert_eq!((h.songs["silly-billy"].intro.as_deref(), h.stills["abre"].as_str()), (Some("abre"), "cutscenes/abre"));
        assert_eq!(VideoHooks::parse("{\"songs\":3}"), VideoHooks::default());
        assert!(still_of("../../etc/x").is_none() && clip_or_still("../x").is_none());
    }

    #[test]
    fn finds_the_opening_of_a_mod() {
        let script = "class Abre extends Module {\n function onStateChangeEnd(event) {\n  if (Save.instance.modOptions['visto']) return;\n  var s = ScriptedMusicBeatState.init('Filme');\n  FlxG.switchState(s);\n }\n}\nclass Filme extends MusicBeatState {\n var nome = 'comeco';\n function create() { tocar(Paths.videos(nome)); }\n function fim() { FlxG.switchState(() -> new TitleState()); }\n}";
        assert_eq!(opening_of(script).as_deref(), Some("comeco"));
        assert_eq!(opening_of(&script.replace("videos(nome)", "videos('x/y')")).as_deref(), Some("x/y"));
        // Uma tela que não segue para o título, ou aberta por outra coisa, não é a abertura.
        assert_eq!(opening_of(&script.replace("new TitleState", "new Outra")), None);
        assert_eq!(opening_of(&script.replace("onStateChangeEnd", "onUpdate")), None);
    }

    #[test]
    fn reads_the_frame_rate() {
        assert_eq!(fps_of("  Stream #0:0: Video: rawvideo, rgba, 1280x720, 884736 kb/s, 24 fps, 24 tbn"), Some(24.0));
        assert_eq!(fps_of("  Stream #0:0: Video: rawvideo, 23.98 fps, x"), Some(23.98));
        assert_eq!(fps_of("sem nada"), None);
    }

    /// Só roda onde há `ffmpeg`: gera um vídeo curto, toca e confere que acaba sozinho.
    #[test]
    fn plays_a_real_file_to_the_end() {
        let file = std::env::temp_dir().join(format!("moonlua-video-{}.mp4", std::process::id()));
        let made = Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "color=red:s=320x240:r=24:d=1", "-f", "lavfi", "-i", "sine=d=1", "-pix_fmt", "yuv420p"])
            .arg(&file)
            .status();
        if !made.is_ok_and(|s| s.success()) {
            return;
        }
        let mut p = VideoPlayer::open(&file).unwrap();
        assert!(p.wait_first_frame(Duration::from_secs(20)));
        let f = p.take_frame().unwrap();
        // Vermelho no meio, faixa preta do lado (4:3 em 16:9).
        let px = |x: usize| (f[(360 * W + x) * 4], f[(360 * W + x) * 4 + 3]);
        assert!(px(640).0 > 200 && px(10) == (0, 255), "{:?} {:?}", px(640), px(10));
        p.pending = Some(f);
        let (mut n, mut sound) = (0, false);
        while p.update(1.0 / 60.0, |d| { sound = d.frames.len() > 40_000; None }) {
            std::thread::sleep(Duration::from_millis(2));
            n += 1;
            assert!(n < 5000, "não terminou");
        }
        assert!(sound, "o som veio junto");
        assert!((23..=26).contains(&p.shown), "{}", p.shown);
        let _ = std::fs::remove_file(&file);
        assert!(VideoPlayer::open(Path::new("/nao/existe.mp4")).is_none_or(|mut p| !p.wait_first_frame(Duration::from_secs(5))));
    }

    struct Shelf(Vec<(crate::gfx::TexId, u32, u32)>, u64);

    impl TextureStore for Shelf {
        fn load_image(&mut self, _: &Path, _: Filter) -> Result<Tex, crate::gfx::GfxError> {
            unreachable!()
        }

        fn upload_rgba(&mut self, w: u32, h: u32, rgba: &[u8], _: Filter) -> Result<Tex, crate::gfx::GfxError> {
            assert_eq!(rgba.len(), (w * h * 4) as usize);
            self.1 += 1;
            let id = crate::gfx::TexId(100 + self.0.len() as u32);
            self.0.push((id, w, h));
            Ok(Tex { id, w: w as f32, h: h as f32 })
        }

        fn update_rgba(&mut self, id: crate::gfx::TexId, w: u32, h: u32, _: &[u8]) -> bool {
            self.1 += 1;
            self.0.contains(&(id, w, h))
        }

        fn release(&mut self, id: crate::gfx::TexId) {
            self.0.retain(|t| t.0 != id);
        }
    }

    #[test]
    fn a_background_video_shrinks_to_fit() {
        assert_eq!([[1920.0, 1078.0], [1280.0, 720.0], [320.0, 241.0], [1080.0, 1920.0]].map(fitted), [[1280, 718], [1280, 720], [320, 242], [406, 720]]);
        assert_eq!((fitted([f32::NAN, 1.0]), fitted([0.0, 0.0])), ([2, 2], [2, 2]));
    }

    /// Sem o arquivo (ou sem `ffmpeg`): nada aparece, uma tentativa só, e a música segue.
    #[test]
    fn a_missing_background_video_leaves_the_wall() {
        let mut shelf = Shelf(Vec::new(), 0);
        let mut c = SongClip::new("/nao/existe.mp4".into(), [64.0, 64.0], 1000.0, true);
        c.follow(-3000.0);
        assert!(!c.is_open(), "longe demais para abrir");
        for i in 0..400 {
            c.follow(1000.0 + f64::from(i) * 16.0);
            c.sync(&mut shelf);
            assert!(c.picture().is_none());
            if c.broken {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(c.broken && shelf.0.is_empty());
        c.rewind();
        c.follow(1000.0);
        assert!(!c.is_open(), "não insiste no retry");
    }

    /// Só roda onde há `ffmpeg`: o vídeo anda com a música, espera com ela, repete, e o retry o recomeça.
    #[test]
    fn a_background_video_follows_the_song() {
        let file = std::env::temp_dir().join(format!("moonlua-clip-{}.mp4", std::process::id()));
        let made = Command::new("ffmpeg").args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc=s=320x240:r=20:d=1", "-pix_fmt", "yuv420p"]).arg(&file).status();
        if !made.is_ok_and(|s| s.success()) {
            return;
        }
        assert_eq!(frame_size(&file), Some([320.0, 240.0]));
        assert!(length_ms(&file).is_some_and(|n| (n - 1000.0).abs() < 60.0) && length_ms(Path::new("/nao/existe")).is_none());
        let mut shelf = Shelf(Vec::new(), 0);
        let mut c = SongClip::new(file.clone(), [320.0, 240.0], 1000.0, true);
        // Leva a música até `ms` e espera o decodificador.
        let until = |c: &mut SongClip, ms: f64| {
            for _ in 0..2000 {
                c.follow(ms);
                let r = c.reader.as_ref().unwrap();
                if ms < c.start_ms && r.fps == 20.0 || r.taken > 0 && r.taken == ((ms - c.start_ms) / 50.0) as u64 + 1 {
                    break;
                }
                std::thread::sleep(Duration::from_millis(3));
            }
            c.reader.as_ref().unwrap().taken
        };
        assert_eq!(until(&mut c, 500.0), 0, "abre antes, mas não anda");
        c.sync(&mut shelf);
        assert!(c.is_open() && c.picture().is_none());
        assert_eq!(until(&mut c, 1000.0), 1);
        c.sync(&mut shelf);
        assert!(c.picture().is_some());
        assert_eq!(until(&mut c, 1520.0), 11);
        for _ in 0..20 {
            c.follow(1520.0); // morto ou em pausa: a música não anda
        }
        assert_eq!(c.reader.as_ref().unwrap().taken, 11);
        assert_eq!(until(&mut c, 4020.0), 61, "um segundo de vídeo, repetido");
        c.sync(&mut shelf);
        c.rewind();
        assert!(!c.is_open() && c.picture().is_none(), "o último quadro da outra partida não aparece");
        assert_eq!(until(&mut c, 1000.0), 1);
        c.sync(&mut shelf);
        assert_eq!((shelf.0.len(), c.picture().is_some()), (1, true), "a mesma textura serve");
        c.release(&mut shelf);
        assert!(shelf.0.is_empty() && !c.is_open(), "sair devolve tudo");
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn the_frame_size_of_a_broken_file_is_unknown() {
        let file = std::env::temp_dir().join(format!("moonlua-box-{}.mp4", std::process::id()));
        let boxed = |n: &[u8; 4], body: &[u8]| [&(body.len() as u32 + 8).to_be_bytes()[..], n, body].concat();
        let tkhd = [&[0u8; 76][..], &[0x07, 0x80, 0, 0, 0x04, 0x36, 0, 0]].concat();
        let good = [boxed(b"free", &[]), boxed(b"moov", &boxed(b"trak", &boxed(b"tkhd", &tkhd)))].concat();
        for (bytes, want) in [(good.clone(), Some([1920.0, 1078.0])), (good[..40].to_vec(), None), (Vec::new(), None), (vec![0; 64], None), (vec![0xFF; 64], None)] {
            std::fs::write(&file, &bytes).unwrap();
            assert_eq!(frame_size(&file), want, "{} bytes", bytes.len());
        }
        let _ = std::fs::remove_file(&file);
    }
}
