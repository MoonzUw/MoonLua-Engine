//! Game Over: quem morre, com que som e música, e o ciclo morrer → esperar → tentar de novo, como o `GameOverSubState` do
//! V-Slice.
//!
//! - [`DeathConfig`]: os arquivos de um personagem, já escolhidos. Vem dos campos do chart (Psych), do que os scripts do mod pedem
//!   ([`crate::stage_setup::death_of`]) e do bloco `death` do JSON do personagem. O que faltar cai para o comum, um pedaço do
//!   sufixo por vez.
//! - [`Death`]: a arte, carregada com a cena para a morte não travar o quadro.
//! - [`Defeat`]: a tela de derrota própria de um mod ([`DefeatScreen`]), no lugar da comum.
//! - [`GameOver`]: a tela andando. Não conhece teclado nem música: [`PlayState`](crate::play::PlayState) faz a ponte.
//!
//! Sem arte nenhuma, `render` devolve `false` e quem chama mostra o aviso de texto; o ciclo é o mesmo.

use crate::audio::SongAudio;
use crate::character::{variant_chain, Character, CharacterData};
use crate::chart::DeathFiles;
use crate::gfx::{Align, FontId, RenderList, TextureStore, View};
use crate::menu::c32;
use crate::render::{VIRTUAL_H, VIRTUAL_W};
use crate::scene::PlayScene;
use crate::script_entry::safe_name;
use crate::stage::{Stage, StageCamera};
use crate::stage_setup::{Cue, DeathOverlay, DeathScript, DefeatScreen, StageSetup, Target, Track};
use kira::sound::static_sound::{StaticSoundData, StaticSoundHandle};
use kira::Tween;
use macroquad::prelude::{Color, Vec2};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

/// Espera entre confirmar e escurecer, e o quanto leva para escurecer.
const CONFIRM_WAIT: f32 = 0.7;
const FADE: f32 = 2.0;
/// A pose de morte passa para o laço depois disto, mesmo que a animação não diga que acabou.
const FIRST_LIMIT: f32 = 6.0;
/// Sem arte, quanto dura a primeira parte.
const FIRST_BLANK: f32 = 1.0;

// ------------------------------------------------------------------------------------------------ arquivos

/// O Game Over de um personagem, com os arquivos já escolhidos.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DeathConfig {
    /// Som da perda, música do laço e a de quem tenta de novo. `None` = silêncio.
    pub sound: Option<PathBuf>,
    pub music: Option<PathBuf>,
    pub end: Option<PathBuf>,
    /// `GameOverSubState.animationSuffix`.
    pub anim_suffix: String,
    /// Do meio do personagem até o ponto da câmera.
    pub camera_offset: [f32; 2],
    /// Multiplica o zoom do cenário.
    pub camera_zoom: f32,
    /// Segundos com a cena parada antes da tela.
    pub delay: f32,
    /// Vídeo e conversa que o script põe na frente da tela.
    pub video: Option<PathBuf>,
    pub talk: Option<String>,
    /// O jogo fecha quando o vídeo acaba (`System.exit` no script, ou `"afterVideo": "exit"` no bloco `death`).
    pub quits: bool,
}

/// `suffix` e o que sobra dele tirando um `-pedaço` do fim por vez, até nada: `-pixel-pico` -> `-pixel` -> ``.
fn shorter(suffix: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(suffix), |s| (!s.is_empty()).then(|| s.rsplit_once('-').map_or("", |(base, _)| base)))
}

impl DeathConfig {
    /// `find` recebe um caminho relativo (`music/...ogg`) e devolve o arquivo.
    pub fn resolve(json: &DeathJson, script: &DeathScript, files: &DeathFiles, find: &dyn Fn(&str) -> Option<PathBuf>) -> Self {
        // `asked`: o nome que o chart da Psych pede. Depois o V-Slice, com o sufixo; por fim o nome antigo.
        let pick = |dir: &str, asked: &Option<String>, name: &str, old: &str, suffix: &Option<String>| {
            let asked = asked.as_deref().filter(|a| !a.trim().is_empty() && !a.contains(".."));
            let own = asked.and_then(|a| find(&format!("{dir}/{a}.ogg")));
            let suffix = suffix.as_deref().filter(|s| safe_name(s)).unwrap_or_default();
            own.or_else(|| shorter(suffix).find_map(|s| find(&format!("{dir}/gameplay/gameover/{name}{s}.ogg")))).or_else(|| find(&format!("{dir}/{old}.ogg")))
        };
        Self {
            sound: pick("sounds", &files.sound, "fnf_loss_sfx", "fnf_loss_sfx", &script.sound),
            music: pick("music", &files.music, "gameOver", "gameOver", &script.music),
            end: pick("music", &files.end, "gameOverEnd", "gameOverEnd", &script.music),
            anim_suffix: script.anim.clone().unwrap_or_default(),
            camera_offset: script.camera.unwrap_or(json.camera_offset),
            camera_zoom: json.camera_zoom,
            delay: json.delay,
            video: script.video.clone(),
            quits: script.quits || json.quits,
            talk: script.talk.clone().filter(|t| find(&format!("data/dialogue/conversations/{t}.json")).is_some()),
        }
    }
}

/// Bloco `death` do JSON de um personagem do V-Slice. Valor estragado = o comum.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DeathJson {
    pub camera_offset: [f32; 2],
    pub camera_zoom: f32,
    pub delay: f32,
    pub quits: bool,
}

impl Default for DeathJson {
    fn default() -> Self {
        Self { camera_offset: [0.0; 2], camera_zoom: 1.0, delay: 0.0, quits: false }
    }
}

impl DeathJson {
    pub fn parse(v: Option<&serde_json::Value>) -> Self {
        let num = |v: Option<&serde_json::Value>| v.and_then(serde_json::Value::as_f64).map(|n| n as f32).filter(|n| n.is_finite());
        let field = |k: &str| v.and_then(|v| v.get(k));
        let offset = |i: usize| num(field("cameraOffsets").and_then(|o| o.get(i))).unwrap_or(0.0);
        Self {
            camera_offset: [offset(0), offset(1)],
            camera_zoom: num(field("cameraZoom")).filter(|z| *z > 0.0).unwrap_or(1.0),
            delay: num(field("preTransitionDelay")).unwrap_or(0.0).clamp(0.0, 10.0),
            quits: field("afterVideo").and_then(|v| v.as_str()) == Some("exit"),
        }
    }
}

/// De quem pode ser a animação de morte de `name`, do mais próprio ao mais comum. `asked`: o `gameOverChar` do chart.
fn candidates(name: &str, icon: &str, asked: Option<&str>) -> Vec<String> {
    let mut out: Vec<String> = asked.map(Into::into).into_iter().chain([name.into(), format!("{name}-dead")]).collect();
    out.extend(variant_chain(name).skip(1).map(Into::into));
    out.extend([icon.into(), format!("{icon}-dead"), "bf".into(), "bf-dead".into()]);
    out.retain(|n| safe_name(n));
    let mut seen = std::collections::HashSet::new();
    out.retain(|n| seen.insert(n.clone()));
    out
}

fn can_die(has: impl Fn(&str) -> bool) -> bool {
    has("firstDeath") || has("deathLoop")
}

// ------------------------------------------------------------------------------------------------ arte

/// A arte e os arquivos do Game Over de um personagem da cena.
pub struct Death {
    /// De quem é, como em [`Character::name`].
    pub of: String,
    pub config: DeathConfig,
    /// Quem aparece no lugar dele, se ele não tem animação de morte.
    stand_in: Option<Character>,
    /// Sprites que o script põe por cima, e o que muda neles em cada fase.
    overlay: Option<(Stage, [Vec<Cue>; 3])>,
    /// A conversa já passou: só na primeira derrota da música, como no mod.
    talked: bool,
}

impl Death {
    pub fn new(of: &str, config: DeathConfig) -> Self {
        Self { of: of.into(), config, stand_in: None, overlay: None, talked: false }
    }

    /// Escolhe e carrega. `script`: o que os scripts do mod pedem para este personagem.
    pub fn load(store: &mut dyn TextureStore, who: &Character, mut script: DeathScript, files: &DeathFiles) -> Self {
        let own = can_die(|a| who.has_anim(a)) && who.has_sprite();
        let asked = files.character.as_deref().filter(|a| *a != who.name);
        let mut stand_in = None;
        let mut json = who.data.death;
        if !own || asked.is_some() {
            for name in candidates(&who.name, &who.data.healthicon, asked) {
                if name == who.name {
                    if own { break } else { continue }
                }
                let Some(data) = CharacterData::find_json(&name).filter(|d| can_die(|a| d.animations.iter().any(|x| x.anim == a))) else { continue };
                let death = data.death;
                let mut c = Character::from_data_with(store, &name, data, true);
                if c.has_sprite() && can_die(|a| c.has_anim(a)) {
                    (stand_in, json) = (Some(c), death);
                    break;
                }
                c.release(store);
            }
            if stand_in.is_none() && !own {
                eprintln!("[game over] {}: sem animação de morte no mod nem na base", who.name);
            }
        }
        let overlay = script.overlay.take().map(|DeathOverlay { props, cues }| {
            let setup = StageSetup { zoom: 1.0, props, ..Default::default() };
            (Stage::of_props(store, &who.name, setup), cues)
        });
        let config = DeathConfig::resolve(&json, &script, files, &crate::assets::find_asset);
        Self { of: who.name.clone(), config, stand_in, overlay, talked: false }
    }

    /// A tela saiu de cena: os sprites do script voltam a esperar apagados.
    pub fn reset(&mut self) {
        if let Some((s, _)) = &mut self.overlay {
            s.reset_layers();
        }
    }

    pub fn release(&mut self, store: &mut dyn TextureStore) {
        if let Some(mut c) = self.stand_in.take() {
            c.release(store);
        }
        if let Some((mut s, _)) = self.overlay.take() {
            s.release(store);
        }
    }
}

/// Tela de derrota de um mod, com a arte e os sons achados.
pub struct Defeat {
    pub screen: DefeatScreen,
    stage: Stage,
    sounds: Vec<(f64, PathBuf)>,
    music: Option<(f64, PathBuf)>,
}

impl Defeat {
    /// `None` = falta uma imagem dela, ou não sobrou nada para mostrar nem ouvir: vale o Game Over comum.
    pub fn load(store: &mut dyn TextureStore, screen: DefeatScreen) -> Option<Self> {
        let find = |p: &str| crate::assets::find_asset(p).or_else(|| crate::assets::find_asset(&format!("shared/{p}")));
        let sounds: Vec<_> = screen.sounds.iter().filter_map(|(ms, p, _)| Some((*ms, find(p)?))).collect();
        let music = screen.music.as_ref().and_then(|(ms, p)| Some((*ms, find(p)?)));
        let setup = StageSetup { zoom: 1.0, props: screen.props.clone(), ..Default::default() };
        let mut stage = Stage::of_props(store, &screen.name, setup);
        if stage.misses_images() || (screen.props.is_empty() && sounds.is_empty() && music.is_none()) {
            eprintln!("[game over] `{}`: faltam arquivos da tela; vale o Game Over comum", screen.name);
            stage.release(store);
            return None;
        }
        Some(Self { screen, stage, sounds, music })
    }

    /// Sem arquivos (testes).
    #[cfg(test)]
    pub(crate) fn of(screen: DefeatScreen) -> Self {
        let setup = StageSetup { zoom: 1.0, props: screen.props.clone(), ..Default::default() };
        Self { stage: Stage::of_setup(setup, 6), screen, sounds: Vec::new(), music: None }
    }

    pub fn reset(&mut self) {
        self.stage.reset_layers();
    }

    pub fn release(&mut self, store: &mut dyn TextureStore) {
        self.stage.release(store);
    }
}

/// A tela de pausa de um mod: só imagens por cima da partida parada.
pub struct PauseArt {
    of: Defeat,
    track: Track,
    ms: f64,
}

impl PauseArt {
    pub fn load(store: &mut dyn TextureStore, screen: DefeatScreen) -> Option<Self> {
        if screen.props.is_empty() {
            return None;
        }
        Defeat::load(store, screen).map(|of| Self { of, track: Track::default(), ms: 0.0 })
    }

    /// Um quadro com o jogo parado.
    pub fn tick(&mut self, dt: f32) {
        self.ms += f64::from(dt) * 1000.0;
        self.track.follow(&self.of.screen.cues, self.ms, &mut self.of.stage);
        self.of.stage.set_song_ms(self.ms);
        self.of.stage.update(dt);
    }

    /// O jogo voltou: da próxima vez ela entra de novo.
    pub fn rewind(&mut self) {
        if self.ms > 0.0 {
            self.ms = 0.0;
            self.track.rewind();
            self.of.reset();
        }
    }

    pub fn render(&self, out: &mut RenderList) {
        out.view(View::screen(out.logical()));
        self.of.stage.render_screen_layers(out, &StageCamera::new(1.0, 1.0));
    }

    pub fn release(&mut self, store: &mut dyn TextureStore) {
        self.of.release(store);
    }
}

// ------------------------------------------------------------------------------------------------ a tela

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeathPhase {
    /// A cena parada (`preTransitionDelay`).
    Wait,
    /// `firstDeath` e o som da perda.
    First,
    /// `deathLoop` e a música, até o jogador decidir.
    Loop,
    /// `deathConfirm`, e a tela escurece.
    Confirm,
}

/// O que o quadro decidiu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeathStep {
    Stay,
    /// Escureceu: recomeça a música.
    Retry,
    /// O jogador escolheu sair.
    Leave,
}

/// O que passa na frente da tela, por conta de quem tem o vídeo e as conversas ([`PlayState`](crate::play::PlayState)).
#[derive(Debug, Clone, PartialEq)]
pub enum Front {
    Video(PathBuf),
    Talk(String),
}

/// Áudio decodificado em outra thread.
struct Decoding(Receiver<Option<StaticSoundData>>);

impl Decoding {
    fn start(path: Option<&PathBuf>) -> Option<Self> {
        let path = path?.clone();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let data = crate::audio::decode_tolerant(&path).map_err(|e| eprintln!("[game over] {}: {e}", path.display())).ok();
            let _ = tx.send(data);
        });
        Some(Self(rx))
    }
}

/// Um Game Over em andamento.
pub struct GameOver {
    phase: DeathPhase,
    /// Segundos na fase.
    t: f32,
    /// Índice em `PlayScene::deaths`, se houver um para quem morreu.
    death: Option<usize>,
    camera: StageCamera,
    /// Canto de quem está na tela.
    at: Vec2,
    track: Track,
    /// Música do laço e a de tentar de novo: decodificando ou prontas para quando a fase chegar.
    clips: [Option<Decoding>; 2],
    playing: Option<StaticSoundHandle>,
    /// Tela do mod em `PlayScene::defeats`: a comum não aparece.
    special: Option<usize>,
    choice: usize,
    next_sound: usize,
    /// Segundos desde que o jogador confirmou, na tela do mod.
    leaving: f32,
    front: Option<Front>,
    /// As mudanças da tela do mod para o ponto da música em que o jogador morreu, e esse ponto.
    cues: Vec<Cue>,
    died_ms: f64,
    /// A música lenta já foi pedida.
    slowed: bool,
}

impl GameOver {
    /// O jogador de `scene` morreu agora. A música já parou.
    pub fn start(scene: &mut PlayScene, audio: &SongAudio) -> Self {
        let asked = scene.stage.data.setup.as_ref().and_then(|s| s.defeat_in(audio.position_ms()));
        let special = asked.filter(|i| scene.defeats.get(*i).is_some_and(Option::is_some));
        let death = scene.deaths.iter().position(|d| d.of == scene.boyfriend.name);
        let config = death.map(|i| scene.deaths[i].config.clone()).unwrap_or_default();
        let clip = |p: &Option<PathBuf>| if audio.is_audible() { Decoding::start(p.as_ref()) } else { None };
        let mut camera = StageCamera::new(scene.stage.data.default_zoom * if death.is_some() { config.camera_zoom } else { 1.0 }, scene.stage.data.camera_speed * 0.5);
        (camera.pos, camera.zoom) = (scene.camera.pos, scene.camera.zoom);
        let middle = scene.boyfriend.midpoint();
        camera.target = middle + Vec2::from(config.camera_offset);
        let stand_in = death.and_then(|i| scene.deaths[i].stand_in.as_ref());
        let at = stand_in.map_or(scene.boyfriend.pos, |c| middle - c.size() / 2.0);
        let mut clips = [clip(&config.music), clip(&config.end)];
        let mut cues = Vec::new();
        if let Some(d) = special.and_then(|i| scene.defeats[i].as_ref()) {
            cues = d.screen.cues_at((audio.position_ms() / audio.length_ms().max(1.0)) as f32);
            clips = [clip(&d.music.as_ref().map(|m| m.1.clone())), None];
            if d.screen.hides_player {
                scene.boyfriend.alpha = 0.0;
            }
        }
        Self {
            phase: DeathPhase::Wait,
            t: 0.0,
            death,
            camera,
            at,
            track: Track::default(),
            clips,
            playing: None,
            special,
            choice: 0,
            next_sound: 0,
            leaving: 0.0,
            front: None,
            cues,
            died_ms: audio.position_ms(),
            slowed: false,
        }
    }

    pub fn phase(&self) -> DeathPhase {
        self.phase
    }

    fn body<'a>(&self, scene: &'a mut PlayScene) -> &'a mut Character {
        match self.death.and_then(|i| scene.deaths[i].stand_in.as_mut()) {
            Some(c) => c,
            None => &mut scene.boyfriend,
        }
    }

    fn enter(&mut self, phase: DeathPhase, scene: &mut PlayScene) {
        (self.phase, self.t) = (phase, 0.0);
        let (name, i) = match phase {
            DeathPhase::Wait => return,
            DeathPhase::First => ("firstDeath", 0),
            DeathPhase::Loop => ("deathLoop", 1),
            DeathPhase::Confirm => ("deathConfirm", 2),
        };
        let suffix = self.death.map(|i| scene.deaths[i].config.anim_suffix.clone()).unwrap_or_default();
        let c = self.body(scene);
        let _ = c.play_anim(&format!("{name}{suffix}"), true) || c.play_anim(name, true);
        // As mudanças de cada fase contam do começo dela.
        self.track.rewind();
        if let Some((stage, cues)) = self.death.and_then(|i| scene.deaths[i].overlay.as_mut()) {
            stage.set_song_ms(0.0);
            self.track.follow(&cues[i], 0.0, stage);
        }
    }

    /// O vídeo ou a conversa que tem de passar agora, uma vez.
    pub fn take_front(&mut self) -> Option<Front> {
        self.front.take()
    }

    /// Quem morreu tem um vídeo que fecha o jogo quando acaba?
    pub fn quits(&self, scene: &PlayScene) -> bool {
        self.special.is_none() && self.death.is_some_and(|i| scene.deaths[i].config.quits)
    }

    /// O que estava na frente acabou. `confirm`: já tenta de novo, sem esperar o jogador.
    pub fn front_ended(&mut self, confirm: bool, scene: &mut PlayScene) {
        self.enter(if confirm { DeathPhase::Confirm } else { DeathPhase::Loop }, scene);
    }

    /// Troca a opção escolhida, numa tela que tem mais de uma.
    pub fn turn(&mut self, scene: &mut PlayScene) {
        let Some(d) = self.special.and_then(|i| scene.defeats[i].as_mut()) else { return };
        if d.screen.choices.len() < 2 || self.phase != DeathPhase::Loop {
            return;
        }
        self.choice = (self.choice + 1) % d.screen.choices.len();
        let now = f64::from(self.t) * 1000.0;
        for c in &d.screen.choices[self.choice].cues {
            let cue = Cue { at_ms: now, ..c.clone() };
            if let Some(from) = d.stage.start(&cue) {
                d.stage.set(&cue.change, from, 1.0);
            }
        }
    }

    pub fn choice(&self) -> usize {
        self.choice
    }

    /// Um frame da tela do mod. `t` conta desde que ela abriu, até na saída.
    fn step_special(&mut self, i: usize, dt: f32, confirm: bool, scene: &mut PlayScene, audio: &mut SongAudio) -> DeathStep {
        let Some(d) = scene.defeats[i].as_mut() else { return DeathStep::Retry };
        if self.phase == DeathPhase::Wait {
            self.phase = DeathPhase::First;
        }
        // A música da partida continua de onde parou, cada vez mais lenta e mais baixa. Uma música própria da tela vence.
        if let Some(t) = d.screen.tune.filter(|_| !std::mem::replace(&mut self.slowed, true) && d.music.is_none()) {
            self.playing = audio.inst_from(self.died_ms).and_then(|c| audio.play_clip(c));
            if let Some(h) = &mut self.playing {
                let over = |secs: f32| Tween { duration: Duration::from_secs_f32(secs), ..Default::default() };
                h.set_playback_rate(f64::from(t.pitch), over(t.slow));
                h.set_volume(crate::audio::linear_to_db(t.volume), over(t.fade));
            }
        }
        self.t += dt;
        let now = f64::from(self.t) * 1000.0;
        if self.phase == DeathPhase::First && now >= d.screen.accept_ms {
            self.phase = DeathPhase::Loop;
        }
        while let Some((_, path)) = d.sounds.get(self.next_sound).filter(|s| s.0 <= now) {
            audio.play_sound(path);
            self.next_sound += 1;
        }
        if self.phase == DeathPhase::Confirm {
            self.leaving += dt;
        } else if confirm && self.phase == DeathPhase::Loop {
            self.silence();
            self.phase = DeathPhase::Confirm;
            for (p, _) in d.screen.choices.get(self.choice).map_or(&[][..], |c| &c.sounds) {
                if let Some(p) = crate::assets::find_asset(p) {
                    audio.play_sound(&p);
                }
            }
        }
        self.track.follow(&self.cues, now, &mut d.stage);
        d.stage.set_song_ms(now);
        d.stage.update(dt);
        if self.phase != DeathPhase::Confirm
            && d.music.as_ref().is_some_and(|m| now >= m.0)
            && let Some(ready) = self.decoded(0)
        {
            self.playing = ready.and_then(|c| audio.play_clip(c.loop_region(..)));
        }
        let choice = d.screen.choices.get(self.choice);
        if self.phase == DeathPhase::Confirm && self.leaving >= choice.map_or(1.0, |c| c.fade) {
            return if choice.is_some_and(|c| c.leaves) { DeathStep::Leave } else { DeathStep::Retry };
        }
        DeathStep::Stay
    }

    /// Música que terminou de decodificar; `Some(None)` = ela não abre. Cada uma sai uma vez.
    fn decoded(&mut self, i: usize) -> Option<Option<StaticSoundData>> {
        let Decoding(rx) = self.clips[i].as_ref()?;
        let ready = match rx.try_recv() {
            Ok(d) => d,
            Err(std::sync::mpsc::TryRecvError::Empty) => return None,
            Err(_) => None,
        };
        self.clips[i] = None;
        Some(ready)
    }

    /// Um frame. `confirm`: o jogador quer tentar de novo; apertar outra vez pula o escurecer.
    pub fn step(&mut self, dt: f32, confirm: bool, scene: &mut PlayScene, audio: &mut SongAudio) -> DeathStep {
        if let Some(i) = self.special {
            return self.step_special(i, dt, confirm, scene, audio);
        }
        self.t += dt;
        let config = self.death.filter(|_| self.phase == DeathPhase::Wait).map(|i| scene.deaths[i].config.clone());
        if self.phase == DeathPhase::Wait && self.t >= config.as_ref().map_or(0.0, |c| c.delay) {
            if let Some(sound) = config.as_ref().and_then(|c| c.sound.as_ref()) {
                audio.play_sound(sound);
            }
            let talked = self.death.is_some_and(|i| std::mem::replace(&mut scene.deaths[i].talked, true));
            self.front = config.and_then(|c| match (&c.talk, &c.video) {
                (Some(t), _) if !talked => Some(Front::Talk(t.clone())),
                (_, v) => v.clone().map(Front::Video),
            });
            self.enter(DeathPhase::First, scene);
        }
        if confirm && self.phase != DeathPhase::Wait {
            if self.phase == DeathPhase::Confirm {
                return DeathStep::Retry;
            }
            self.silence();
            self.enter(DeathPhase::Confirm, scene);
        }
        if self.phase != DeathPhase::Wait {
            let phase = self.phase;
            let c = self.body(scene);
            let ended = c.step_anim(dt) || self.t >= FIRST_LIMIT;
            let art = c.has_sprite() && c.current_anim().starts_with("firstDeath");
            if phase == DeathPhase::First && if art { ended } else { self.t >= FIRST_BLANK } {
                self.enter(DeathPhase::Loop, scene);
            }
            if let Some((stage, cues)) = self.death.and_then(|i| scene.deaths[i].overlay.as_mut()) {
                let now = f64::from(self.t) * 1000.0;
                self.track.follow(&cues[self.phase as usize - 1], now, stage);
                stage.set_song_ms(now);
                stage.update(dt);
            }
            self.camera.update(dt);
        }
        self.play_music(audio);
        if self.phase == DeathPhase::Confirm && self.t >= CONFIRM_WAIT + FADE { DeathStep::Retry } else { DeathStep::Stay }
    }

    /// Toca a música da fase assim que ela estiver decodificada.
    fn play_music(&mut self, audio: &mut SongAudio) {
        let (i, looped) = match self.phase {
            DeathPhase::Loop => (0, true),
            DeathPhase::Confirm => (1, false),
            _ => return,
        };
        let Some(ready) = self.decoded(i) else { return };
        self.playing = ready.and_then(|d| audio.play_clip(if looped { d.loop_region(..) } else { d }));
    }

    /// Para a música desta tela (tentar de novo ou sair).
    pub fn silence(&mut self) {
        if let Some(mut h) = self.playing.take() {
            h.stop(Tween { duration: Duration::from_millis(30), ..Default::default() });
        }
    }

    /// A cena ainda está à mostra, parada?
    pub fn shows_scene(&self) -> bool {
        self.phase == DeathPhase::Wait
    }

    /// Quanto a tela já escureceu (0..=1).
    pub fn fade(&self, scene: &PlayScene) -> f32 {
        if let Some(d) = self.special.and_then(|i| scene.defeats[i].as_ref()) {
            let length = d.screen.choices.get(self.choice).map_or(1.0, |c| c.fade);
            return if self.phase == DeathPhase::Confirm { (self.leaving / length).clamp(0.0, 1.0) } else { 0.0 };
        }
        if self.phase == DeathPhase::Confirm { ((self.t - CONFIRM_WAIT) / FADE).clamp(0.0, 1.0) } else { 0.0 }
    }

    /// A tela inteira, terminando com a câmera da tela. `false` = não há arte nenhuma para mostrar (nada foi desenhado).
    pub fn render(&self, out: &mut RenderList, scene: &PlayScene) -> bool {
        if let Some(d) = self.special.and_then(|i| scene.defeats[i].as_ref()) {
            self.render_special(d, out, scene);
            return true;
        }
        let death = self.death.map(|i| &scene.deaths[i]);
        let c = death.and_then(|d| d.stand_in.as_ref()).unwrap_or(&scene.boyfriend);
        let overlay = death.and_then(|d| d.overlay.as_ref()).map(|o| &o.0);
        let body = c.has_sprite() && c.current_anim().to_lowercase().contains("death");
        if !body && overlay.is_none() {
            return false;
        }
        let screen = View::screen(out.logical());
        out.view(screen);
        out.rect(0.0, 0.0, VIRTUAL_W, VIRTUAL_H, 0x0000_00FF);
        out.view(self.camera.view());
        if body {
            c.render(out, self.at, 1.0);
        }
        if let Some(s) = overlay {
            s.render_layers_until(out, &self.camera, 0, i32::MAX);
        }
        out.view(screen);
        if let Some(s) = overlay {
            s.render_screen_layers(out, &self.camera);
        }
        if self.phase == DeathPhase::Loop {
            let hint = "Enter ou R: tentar de novo   |   Esc: sair";
            out.text(FontId::Ui, hint, VIRTUAL_W / 2.0, VIRTUAL_H - 18.0, 20.0, c32(Color::new(1.0, 1.0, 1.0, 0.45)), Align::Center);
        }
        true
    }

    fn render_special(&self, d: &Defeat, out: &mut RenderList, scene: &PlayScene) {
        let screen = View::screen(out.logical());
        if d.screen.over_scene {
            scene.render_world(out);
            out.view(scene.camera.view());
            d.stage.render_layers(out, &scene.camera, false);
            out.view(screen);
        } else {
            out.view(screen);
            out.rect(0.0, 0.0, VIRTUAL_W, VIRTUAL_H, 0x0000_00FF);
        }
        d.stage.render_screen_layers(out, &self.camera);
        if self.phase == DeathPhase::Loop {
            let hint = if d.screen.choices.len() > 1 { "Cima/Baixo: escolher   |   Enter: confirmar   |   Esc: sair" } else { "Enter ou R: tentar de novo   |   Esc: sair" };
            out.text(FontId::Ui, hint, VIRTUAL_W / 2.0, VIRTUAL_H - 18.0, 20.0, c32(Color::new(1.0, 1.0, 1.0, 0.45)), Align::Center);
        }
    }

    #[cfg(test)]
    pub(crate) fn view_of(&self) -> (Vec2, f32) {
        (self.camera.target, self.camera.default_zoom)
    }
}

impl Drop for GameOver {
    fn drop(&mut self) {
        self.silence();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finder(have: &[&str]) -> impl Fn(&str) -> Option<PathBuf> {
        let have: Vec<String> = have.iter().map(|s| s.to_string()).collect();
        move |rel| have.iter().any(|h| h == rel).then(|| PathBuf::from(rel))
    }

    fn names(c: &DeathConfig) -> [Option<&str>; 3] {
        [&c.sound, &c.music, &c.end].map(|p| p.as_ref().and_then(|p| p.file_name()?.to_str()))
    }

    const BASE: [&str; 5] = [
        "sounds/gameplay/gameover/fnf_loss_sfx.ogg",
        "music/gameplay/gameover/gameOver.ogg",
        "music/gameplay/gameover/gameOverEnd.ogg",
        "music/gameplay/gameover/gameOver-pixel.ogg",
        "music/gameplay/gameover/gameOverEnd-pixel-pico.ogg",
    ];

    #[test]
    fn audio_falls_back_one_piece_of_the_suffix_at_a_time() {
        let script = |music: &str, sound: &str| DeathScript { music: Some(music.into()), sound: Some(sound.into()), ..Default::default() };
        let pick = |s: DeathScript, have: &[&str]| DeathConfig::resolve(&DeathJson::default(), &s, &DeathFiles::default(), &finder(have));
        let c = pick(script("-pixel-pico", "-pixel-pico"), &BASE);
        assert_eq!(names(&c), [Some("fnf_loss_sfx.ogg"), Some("gameOver-pixel.ogg"), Some("gameOverEnd-pixel-pico.ogg")]);
        // Sufixo sem traço, sufixo que não existe, sufixo que é um caminho.
        for s in ["Palhaco", "-nada", "/../../x"] {
            assert_eq!(names(&pick(script(s, s), &BASE)), [Some("fnf_loss_sfx.ogg"), Some("gameOver.ogg"), Some("gameOverEnd.ogg")], "{s}");
        }
        // Layout da Psych, e nada.
        let psych = ["sounds/fnf_loss_sfx.ogg", "music/gameOver.ogg", "music/gameOverEnd.ogg", "music/triste.ogg"];
        assert_eq!(names(&pick(script("-x", "-x"), &psych)), [Some("fnf_loss_sfx.ogg"), Some("gameOver.ogg"), Some("gameOverEnd.ogg")]);
        assert_eq!(names(&pick(script("-x", "-x"), &[])), [None; 3]);
        // O chart pede um arquivo: ele vem primeiro, se existir.
        let asks = |m: &str| DeathFiles { music: Some(m.into()), ..Default::default() };
        let from_chart = |m: &str| DeathConfig::resolve(&DeathJson::default(), &DeathScript::default(), &asks(m), &finder(&psych));
        assert_eq!(names(&from_chart("triste"))[1], Some("triste.ogg"));
        assert_eq!(names(&from_chart("sumiu"))[1], Some("gameOver.ogg"));
    }

    #[test]
    fn character_json_and_script_choose_the_camera() {
        let json = |t: &str| DeathJson::parse(Some(&serde_json::from_str(t).unwrap()));
        let pico = json(r#"{"cameraOffsets": [10, -40], "cameraZoom": 0.8, "preTransitionDelay": 0.125}"#);
        assert_eq!(pico, DeathJson { camera_offset: [10.0, -40.0], camera_zoom: 0.8, delay: 0.125, quits: false });
        assert!(json(r#"{"afterVideo": "exit"}"#).quits && !json(r#"{"afterVideo": 3}"#).quits);
        for bad in ["{}", "null", "[1]", r#"{"cameraOffsets": "x", "cameraZoom": -2, "preTransitionDelay": -1}"#] {
            assert_eq!(json(bad), DeathJson::default(), "{bad}");
        }
        let script = DeathScript { camera: Some([-300.0, 0.0]), ..Default::default() };
        let c = DeathConfig::resolve(&pico, &script, &DeathFiles::default(), &finder(&[]));
        assert_eq!((c.camera_offset, c.camera_zoom, c.delay), ([-300.0, 0.0], 0.8, 0.125));
    }

    #[test]
    fn whoever_cannot_die_borrows_a_death() {
        assert_eq!(candidates("bfda", "bf", None), ["bfda", "bfda-dead", "bf", "bf-dead"]);
        assert_eq!(candidates("pico-dark-2", "pico", None), ["pico-dark-2", "pico-dark-2-dead", "pico-dark", "pico", "pico-dead", "bf", "bf-dead"]);
        assert_eq!(candidates("bf", "", Some("bf-pixel-dead"))[..2], ["bf-pixel-dead", "bf"]);
        assert!(!candidates("../x", "bf", Some("a/b")).iter().any(|n| n.contains('/')));
    }

    /// Um sprite que o script põe por cima aparece mesmo sem o personagem, segue as fases e a lista termina na câmera da tela.
    #[test]
    fn the_script_overlay_follows_the_phases() {
        use crate::gfx::{RenderCmd, LOGICAL_HD};
        use crate::stage_setup::{Change, Repeat, SetupAnim, SetupProp};
        let chart = crate::chart::Chart::from_json_str(r#"{"song":{"song":"T","bpm":120,"notes":[]}}"#).unwrap();
        let mut scene = PlayScene::placeholder(&chart);
        let anim = |n: &str| (n.to_string(), SetupAnim { prefix: n.into(), fps: 24.0, looped: false, indices: Vec::new() });
        let prop = SetupProp {
            anim_offsets: Vec::new(),
            bar: None,
            cut: None,
            adjust: None,
            atlas: false,
            flip_y: false,
            grid: None,
            gap: [0.0; 2],
            owner: None,
            image: "fim".into(), solid: None, pos: [100.0, 50.0], scale: [1.0; 2], scroll: [0.0; 2], z: 0, alpha: 0.0, blend: Default::default(), color: None,
            pixel: false, flip_x: false, anims: vec![anim("fica"), anim("entra")], playing: false, screen: false, over_notes: false, over_hud: false, mirror: None, dance_every: 0.0, repeat: [false; 2], velocity: [0.0; 2],
            angle: 0.0, text: None, video: None,
        };
        let setup = StageSetup { zoom: 1.0, props: vec![prop], ..Default::default() };
        let cue = |change: Change| Cue { at_ms: 0.0, seconds: 0.0, ease: crate::scene::Ease::Linear, repeat: Repeat::Once, from: None, change };
        let play = |n: &str| cue(Change::PropPlay(0, n.into(), 0));
        let cues = [Vec::new(), vec![play("fica"), cue(Change::PropAlpha(0, 1.0))], vec![play("entra")]];
        let mut death = Death::new("bf", DeathConfig { camera_zoom: 1.0, ..Default::default() });
        death.overlay = Some((Stage::of_setup(setup, 6), cues));
        scene.deaths.push(death);
        let mut audio = SongAudio::silent(1000.0);
        for _ in 0..2 {
            let mut over = GameOver::start(&mut scene, &audio);
            let mut step = |confirm: bool, dt: f32, scene: &mut PlayScene| {
                let end = over.step(dt, confirm, scene, &mut audio);
                let mut out = RenderList::default();
                out.begin(LOGICAL_HD);
                assert!(over.render(&mut out, scene));
                let last = out.cmds().iter().rev().find_map(|c| if let RenderCmd::SetView(v) = c { Some(*v) } else { None });
                assert_eq!(last, Some(View::screen(LOGICAL_HD)));
                let sprites = out.cmds().iter().filter(|c| matches!(c, RenderCmd::Quad { tex, .. } if tex.0 == 9)).count();
                let stage = &scene.deaths[0].overlay.as_ref().unwrap().0;
                (over.phase(), sprites, stage.layer_frame(0).map(|(a, f)| (a.to_owned(), f)), end)
            };
            let at = |p, n, a: &str, f| (p, n, Some((a.to_string(), f)), DeathStep::Stay);
            let first = step(false, 0.0, &mut scene);
            assert_eq!((first.0, first.3), (DeathPhase::First, DeathStep::Stay));
            assert_eq!(step(false, FIRST_BLANK, &mut scene), at(DeathPhase::Loop, 1, "fica", 0));
            assert_eq!(step(false, 0.13, &mut scene), at(DeathPhase::Loop, 1, "fica", 3));
            assert_eq!(step(false, 9.0, &mut scene), at(DeathPhase::Loop, 1, "fica", 5));
            assert_eq!(step(true, 0.0, &mut scene), at(DeathPhase::Confirm, 1, "entra", 0));
            assert_eq!(step(true, 0.0, &mut scene).3, DeathStep::Retry);
            scene.reset();
        }
    }

    fn scene_with(screen: Option<DefeatScreen>) -> PlayScene {
        let chart = crate::chart::Chart::from_json_str(r#"{"song":{"song":"T","bpm":120,"notes":[]}}"#).unwrap();
        let mut scene = PlayScene::placeholder(&chart);
        let found = screen.is_some();
        let setup = StageSetup { zoom: 1.0, defeats: vec![DefeatScreen::default()], defeat_at: vec![(f64::NEG_INFINITY, Some(0))], ..Default::default() };
        scene.stage.data.setup = Some(Box::new(setup));
        scene.defeats = vec![screen.map(Defeat::of)];
        scene.deaths.push(Death::new("bf", DeathConfig { camera_zoom: 1.0, video: (!found).then(|| "honk.mp4".into()), talk: (!found).then(|| "adeus".into()), ..Default::default() }));
        scene
    }

    fn two_choices() -> DefeatScreen {
        use crate::stage_setup::Choice;
        let choice = |leaves| Choice { fade: 0.4, leaves, ..Default::default() };
        DefeatScreen { name: "Tela".into(), accept_ms: 1000.0, choices: vec![choice(false), choice(true)], over_scene: true, hides_player: true, ..Default::default() }
    }

    #[test]
    fn a_screen_of_the_mod_replaces_the_common_one() {
        let mut scene = scene_with(Some(two_choices()));
        let mut audio = SongAudio::silent(1000.0);
        for leave in [false, true] {
            let mut over = GameOver::start(&mut scene, &audio);
            assert_eq!((over.special, scene.boyfriend.alpha), (Some(0), 0.0));
            // Antes da hora o Enter não vale.
            assert_eq!(over.step(0.5, true, &mut scene, &mut audio), DeathStep::Stay);
            assert_eq!((over.phase(), over.take_front()), (DeathPhase::First, None));
            over.turn(&mut scene);
            assert_eq!(over.choice(), 0);
            over.step(0.6, false, &mut scene, &mut audio);
            assert_eq!(over.phase(), DeathPhase::Loop);
            if leave {
                over.turn(&mut scene);
            }
            over.step(0.0, true, &mut scene, &mut audio);
            assert_eq!((over.phase(), over.fade(&scene)), (DeathPhase::Confirm, 0.0));
            assert_eq!(over.step(0.2, false, &mut scene, &mut audio), DeathStep::Stay);
            assert!((over.fade(&scene) - 0.5).abs() < 1e-3);
            let mut out = RenderList::default();
            out.begin(crate::gfx::LOGICAL_HD);
            assert!(over.render(&mut out, &scene));
            assert_eq!(over.step(0.3, false, &mut scene, &mut audio), if leave { DeathStep::Leave } else { DeathStep::Retry });
            drop(over);
            scene.reset();
            scene.boyfriend.alpha = 1.0;
        }
    }

    #[test]
    fn without_its_files_the_common_screen_comes_back() {
        // A tela do mod não carregou: vale a comum, com a conversa só na primeira vez e depois o vídeo.
        let mut scene = scene_with(None);
        let mut audio = SongAudio::silent(1000.0);
        for want in [Front::Talk("adeus".into()), Front::Video("honk.mp4".into())] {
            let mut over = GameOver::start(&mut scene, &audio);
            assert_eq!(over.special, None);
            assert_eq!(over.step(0.0, false, &mut scene, &mut audio), DeathStep::Stay);
            assert_eq!((over.take_front(), over.take_front()), (Some(want.clone()), None));
            over.front_ended(matches!(want, Front::Talk(_)), &mut scene);
            assert_eq!(over.phase(), if matches!(want, Front::Talk(_)) { DeathPhase::Confirm } else { DeathPhase::Loop });
            scene.reset();
        }
    }

    /// Uma imagem que falta derruba a tela inteira, e as que abriram são devolvidas.
    #[test]
    fn a_screen_with_a_missing_image_is_refused() {
        struct None0;
        impl TextureStore for None0 {
            fn load_image(&mut self, _: &std::path::Path, _: crate::gfx::Filter) -> Result<crate::gfx::Tex, crate::gfx::GfxError> {
                unreachable!()
            }
            fn upload_rgba(&mut self, _: u32, _: u32, _: &[u8], _: crate::gfx::Filter) -> Result<crate::gfx::Tex, crate::gfx::GfxError> {
                unreachable!()
            }
            fn release(&mut self, _: crate::gfx::TexId) {}
        }
        assert!(Defeat::load(&mut None0, DefeatScreen { name: "Vazia".into(), ..Default::default() }).is_none());
        let sound = DefeatScreen { sounds: vec![(0.0, "sounds/nao-existe.ogg".into(), 1.0)], ..Default::default() };
        assert!(Defeat::load(&mut None0, sound).is_none());
    }
}
