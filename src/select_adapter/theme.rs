//! A música do Character Select, a `stayFunky` do V-Slice: a introdução uma vez e o resto em laço, emendados numa amostra só.
//!
//! O arquivo é lido noutra thread, na primeira vez que a tela aparece; enquanto isso ela fica muda, como no começo da do jogo. Sem o
//! arquivo, continua a música dos menus. `music/stayFunky/stayFunky.ogg` de um mod vence, com a `stayFunky-intro.ogg` da mesma pasta.

use super::vfs::Roots;
use crate::audio::{decode_tolerant, MenuAudio};
use kira::sound::static_sound::StaticSoundData;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};

const SONG: &str = "stayFunky";
/// Quanto ela leva para sumir quando a tela muda.
const FADE: f32 = 0.25;

enum State {
    /// O arquivo, ainda por ler.
    Found(PathBuf),
    Reading(Receiver<Option<StaticSoundData>>),
    Ready(Box<StaticSoundData>),
    Missing,
}

pub(super) struct Theme {
    state: State,
    playing: bool,
}

impl Theme {
    pub(super) fn find(roots: &Roots) -> Self {
        let file = roots.sound(&format!("{SONG}/{SONG}")).or_else(|| roots.sound(SONG));
        if file.is_none() {
            eprintln!("[select] music/{SONG}/{SONG}.ogg ausente: a música dos menus continua no Character Select");
        }
        Self { state: file.map_or(State::Missing, State::Found), playing: false }
    }

    pub(super) fn none() -> Self {
        Self { state: State::Missing, playing: false }
    }

    /// A tela tem música própria, tocando ou a caminho?
    pub(super) fn is_known(&self) -> bool {
        !matches!(self.state, State::Missing)
    }

    /// Uma vez por quadro. `here`: o Character Select está na tela.
    pub(super) fn update(&mut self, here: bool, audio: &mut MenuAudio) {
        if !here {
            return self.stop(audio);
        }
        if self.playing {
            return;
        }
        if let State::Found(p) = &self.state {
            let (tx, rx) = std::sync::mpsc::channel();
            let path = p.clone();
            let read = move || drop(tx.send(read(&path)));
            self.state = match std::thread::Builder::new().name("música do select".into()).spawn(read) {
                Ok(_) => State::Reading(rx),
                Err(_) => State::Missing,
            };
        }
        if let State::Reading(rx) = &self.state {
            match rx.try_recv() {
                Ok(Some(d)) => self.state = State::Ready(Box::new(d)),
                Ok(None) | Err(TryRecvError::Disconnected) => self.state = State::Missing,
                Err(TryRecvError::Empty) => {}
            }
        }
        match &self.state {
            State::Ready(d) => {
                audio.start_theme((**d).clone());
                self.playing = true;
            }
            State::Missing => audio.resume_music(),
            _ => audio.pause_music(),
        }
    }

    pub(super) fn stop(&mut self, audio: &mut MenuAudio) {
        if std::mem::take(&mut self.playing) {
            audio.stop_theme(FADE);
        }
    }
}

fn read(path: &Path) -> Option<StaticSoundData> {
    let body = decode_tolerant(path).map_err(|e| eprintln!("[select] {}: {e}", path.display())).ok()?;
    let intro = path.with_file_name(format!("{SONG}-intro.{}", path.extension()?.to_str()?));
    let intro = intro.is_file().then(|| decode_tolerant(&intro).map_err(|e| eprintln!("[select] {}: {e}", intro.display())).ok()).flatten();
    Some(join(intro, body))
}

/// `intro` e depois `body`, que recomeça nele mesmo. Com taxas diferentes não há como emendar: vale só o `body`.
fn join(intro: Option<StaticSoundData>, body: StaticSoundData) -> StaticSoundData {
    match intro.filter(|i| i.sample_rate == body.sample_rate && !i.frames.is_empty()) {
        Some(i) => {
            let from = i.frames.len() as f64 / f64::from(i.sample_rate);
            let frames = i.frames.iter().chain(body.frames.iter()).copied().collect();
            StaticSoundData { frames, ..body }.loop_region(from..)
        }
        None => body.loop_region(..),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kira::Frame;

    fn sound(rate: u32, value: f32, len: usize) -> StaticSoundData {
        StaticSoundData { sample_rate: rate, frames: vec![Frame::from_mono(value); len].into(), settings: Default::default(), slice: None }
    }

    #[test]
    fn the_intro_plays_once_and_the_rest_loops() {
        let d = join(Some(sound(100, 0.25, 50)), sound(100, 0.5, 200));
        assert_eq!((d.frames.len(), d.frames[49].left, d.frames[50].left), (250, 0.25, 0.5));
        let whole = join(None, sound(100, 0.5, 200)).settings.loop_region;
        let after = d.settings.loop_region.expect("laço");
        assert_ne!(Some(after), whole);
        // Outra taxa: a emenda sairia no tom errado.
        assert_eq!(join(Some(sound(50, 0.25, 50)), sound(100, 0.5, 200)).frames.len(), 200);
    }

    #[test]
    fn without_the_file_the_menu_music_stays() {
        let (mut t, mut a) = (Theme::none(), MenuAudio::silent());
        t.update(true, &mut a);
        t.update(false, &mut a);
        assert!(!t.is_known() && !t.playing);
    }
}
