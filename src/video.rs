//! Cutscenes em vídeo do Story Mode: antes da música (`VideoCutscene.play(...)`) e depois dela (`CutsceneType.ENDING`), achadas
//! no `.hxc` da música, que é só lido.
//!
//! O jogo não traz um decodificador: usa o programa `ffmpeg` do sistema, num processo à parte. Sem ele, sem o arquivo ou com
//! um vídeo quebrado, a cutscene é pulada com um aviso no log e a música segue. O vídeo vem reduzido para 1280×720, até
//! [`MAX_FPS`] quadros por segundo.

use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TryRecvError, channel, sync_channel};
use std::sync::Arc;
use std::time::Duration;

use kira::sound::static_sound::{StaticSoundData, StaticSoundHandle};

use crate::assets;
use crate::gfx::{Blend, Filter, RenderList, SpriteParams, Tex, TextureStore};
use crate::script_entry::{quoted, song_script};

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

/// Vídeos que o script de uma música toca.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SongVideos {
    pub intro: Option<PathBuf>,
    pub outro: Option<PathBuf>,
}

impl SongVideos {
    pub fn of_song(song: &str) -> Self {
        let Some(text) = song_script(song) else { return Self::default() };
        let [intro, outro] = video_names(&text);
        let file = |n: Option<String>| n.and_then(|n| find_video(&n));
        Self { intro: file(intro), outro: file(outro) }
    }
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

fn find_video(name: &str) -> Option<PathBuf> {
    let safe = !name.is_empty() && !name.contains("..") && !name.starts_with('/') && !name.contains(['\\', ':']);
    let base = name.trim_end_matches(".mkv").trim_end_matches(".mp4");
    let dirs = ["videos/videos", "videos"];
    let found = dirs.iter().filter(|_| safe).find_map(|d| ["mp4", "mkv"].iter().find_map(|e| assets::find_asset(&format!("{d}/{base}.{e}"))));
    if found.is_none() {
        eprintln!("[video] `{name}` não está nos assets nem nos mods; cutscene pulada");
    }
    found
}

/// `ffmpeg` só com leitura de arquivo local e do formato que a extensão diz: um vídeo de mod não abre rede nem outros arquivos.
fn ffmpeg(path: &Path) -> Command {
    let mut c = Command::new("ffmpeg");
    let container = if path.extension().is_some_and(|e| e == "mkv") { "matroska" } else { "mov" };
    c.args(["-nostdin", "-hide_banner", "-protocol_whitelist", "file", "-f", container, "-i"]);
    c.arg(std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf()));
    c.stdin(Stdio::null()).stdout(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // sem janela de console
    }
    c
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

fn read_frames(mut from: impl Read, to: &SyncSender<Vec<u8>>, used: &Receiver<Vec<u8>>) {
    loop {
        let mut buf = used.try_recv().unwrap_or_else(|_| vec![0; FRAME_BYTES]);
        if from.read_exact(&mut buf).is_err() || to.send(buf).is_err() {
            return;
        }
    }
}

/// O som inteiro, em estéreo.
fn read_sound(path: &Path) -> Option<StaticSoundData> {
    let mut cmd = ffmpeg(path);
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
        std::thread::spawn(move || read_frames(out, &tx, &used_rx));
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

/// A tela da cutscene: o vídeo, a textura dele e o aviso de como pular.
#[derive(Default)]
pub struct VideoScreen {
    pub player: Option<VideoPlayer>,
    tex: Option<Tex>,
    visible: bool,
    time: f32,
}

impl VideoScreen {
    pub fn start(&mut self, path: &Path) -> bool {
        self.player = VideoPlayer::open(path);
        (self.visible, self.time) = (false, 0.0);
        self.player.is_some()
    }

    pub fn is_playing(&self) -> bool {
        self.player.is_some()
    }

    /// `false` = acabou ou foi pulado neste quadro.
    pub fn update(&mut self, dt: f32, skip: bool, play: impl FnOnce(StaticSoundData) -> Option<StaticSoundHandle>) -> bool {
        let Some(p) = self.player.as_mut() else { return false };
        self.time += dt;
        if skip {
            p.stop();
        }
        let on = p.update(dt, play);
        if !on {
            p.stop();
            self.player = None;
        }
        on
    }

    /// Passa o quadro novo para a textura, ou a devolve quando o vídeo acaba. Uma vez por frame, fora do desenho.
    pub fn sync(&mut self, store: &mut dyn TextureStore) {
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
            out.sprite(t, 0.0, 0.0, 0xFFFF_FFFF, &SpriteParams::default(), Blend::Alpha);
        }
        let alpha = (HINT_SECS - self.time).clamp(0.0, 1.0) * 0.8;
        if alpha > 0.0 {
            let c = macroquad::prelude::Color::new(1.0, 1.0, 1.0, alpha);
            crate::menu::text_outlined(out, "Enter: pular", W as f32 - 24.0, H as f32 - 24.0, 26.0, c, 1.0);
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
}
