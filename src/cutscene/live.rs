//! O script da música e o do cenário rodando com a música andando: a cada step, a cada batida, a cada evento do chart e a cada quadro.
//! É o mesmo avaliador das cenas, com os mesmos sprites, e com o mesmo limite: só o que [`super::native`] conhece faz alguma coisa.
//!
//! Só entra o script `.hxc` de um **mod**, com algum gancho destes, que mais ninguém na engine já siga: as músicas e os cenários do jogo
//! têm código próprio ([`crate::stage_script`]), e há scripts lidos de outro jeito ([`crate::song_fx`], [`crate::stage_setup`]). O do
//! cenário roda antes do da música, como no V-Slice.
//!
//! Ganchos: `buildStage` (cenário), `onCreate`, `onCountdownStart`, `onSongEvent`, `onStepHit`, `onBeatHit`, `onUpdate`, `onGameOver` e
//! `onSongRetry`. Os de nota (`onNoteHit`, `onNoteMiss`) não: quem responde a uma nota são os personagens e os tipos dela.
//!
//! Enquanto a cena de antes prende o jogo, nada disto anda. O que ele muda no elenco e no HUD só é escrito quando muda, para não brigar com
//! quem mais mexe neles. Script que estoura um limite, ou que pesa quadro após quadro, para com um aviso, e a música segue sem ele.

use std::time::Instant;

use super::*;
use crate::chart::Chart;
use crate::color_adjust::draw_split;
use crate::gfx::View;
use crate::modchart::Lanes;
use crate::render::Layout;
use crate::rhythm::Conductor;
use crate::screen_fx::{FxPace, ScreenFx};
use eval::HOST;
use native::{SongClock, Strums, SHADER};

/// Os ganchos que fazem um script valer a pena com a música andando.
const HOOKS: [&str; 4] = ["onStepHit", "onBeatHit", "onSongEvent", "onUpdate"];
/// Sprites da câmera do HUD abaixo desta altura ficam por baixo das notas e da barra de vida (`healthBarBG.zIndex`).
const HUD_FLOOR: f64 = 800.0;
/// Steps que um quadro muito atrasado ainda alcança.
const MAX_STEPS: i64 = 64;
/// Um quadro do script mais longo que isto é pesado, e tantos seguidos o param.
const HEAVY_MS: f32 = 6.0;
const HEAVY_FRAMES: u32 = 90;

/// O que só o script que roda com a música guarda.
#[derive(Default)]
pub(super) struct Hooks {
    /// O script do cenário.
    pub stage: Option<Id>,
    /// O jogador morreu: nada dele aparece.
    pub hidden: bool,
    started: bool,
    story: bool,
    paused: bool,
    calm: bool,
    /// O último step entregue, e o próximo evento do chart.
    step: i64,
    event: usize,
    ms: f64,
    /// O que ele deixou no elenco e no HUD no último quadro.
    alpha: [f32; 3],
    hud: f32,
    heavy: u32,
    size: [[f64; 2]; 2],
}

fn wanted(class: &crate::stage_setup::parse::Class) -> bool {
    HOOKS.iter().any(|h| class.funcs.contains_key(*h))
}

impl Show {
    /// Os scripts desta música que rodam com ela. `None` = nenhum.
    pub fn perform(scene: &mut PlayScene, play: Play, chart: &Chart, difficulty: &str) -> Option<Box<Self>> {
        if chart.codename.is_some() {
            return None;
        }
        let song = chart.files.song.clone()?;
        let of_mod = |p: PathBuf| crate::assets::owner_of(&p).and_then(|_| crate::script_entry::read_script(&p));
        let read = |text: String| source::parse(&text).filter(wanted);
        let own = crate::script_entry::song_script_path(&song, chart.variation.as_deref()).and_then(of_mod).filter(|_| scene.fx.is_empty()).and_then(read);
        let free = scene.script.is_none() && scene.stage.data.setup.is_none();
        let stage = crate::script_entry::stage_script_file(&scene.stage.name).filter(|_| free).and_then(of_mod);
        // Os props que o script cria e move sozinho já vieram da leitura dele.
        let stage = stage.filter(|t| crate::stage_look::parse(t).script_props.is_empty()).and_then(|t| {
            // Um cenário que só leva um prop para a câmera do HUD também precisa rodar.
            let moves = t.contains("camHUD") || t.contains("camCutscene");
            source::parse(&t).filter(|c| wanted(c) || moves && c.funcs.contains_key("buildStage"))
        });
        if own.is_none() && stage.is_none() {
            return None;
        }
        let mut m = Machine::default();
        let variation = chart.variation.as_deref().filter(|v| !v.is_empty()).unwrap_or("default");
        let mut st = Stagehand::new(&mut m, scene, difficulty, variation);
        // As cenas são de `Show::open`: aqui o script acha que está fora do Story até a contagem passar.
        st.story = false;
        st.eager = true;
        st.song = Some(SongClock { conductor: Conductor::new(chart), ms: 0.0 });
        let what = match (&stage, &own) {
            (Some(_), Some(_)) => "os scripts do cenário e da música rodam",
            (Some(_), None) => "o script do cenário roda",
            _ => "o script da música roda",
        };
        let mut show = Box::new(Self::blank(m, st, &song, scene, false));
        (show.phase, show.opened, show.live.step) = (Phase::Song, true, -1);
        (show.live.alpha, show.live.hud) = (show.cast.map(|c| c.1), scene.hud_alpha);
        let Show { m, st, live, .. } = &mut *show;
        let cx = &mut Cx { scene, play, stage: st };
        let event = V::Obj(m.add(Kind::Event(false)));
        if let Some(class) = stage {
            m.refuel();
            let id = m.instance(class.into(), Vec::new(), cx);
            m.put(id, HOST, V::Obj(cx.stage.stage));
            live.stage = Some(id);
            m.event(id, "buildStage", Vec::new(), cx);
            m.event(id, "onCreate", vec![event.clone()], cx);
        }
        if let Some(class) = own {
            m.refuel();
            let id = m.instance(class.into(), Vec::new(), cx);
            m.put(cx.stage.play, "@song", V::Obj(id));
            m.event(id, "onCreate", vec![event], cx);
        }
        if let Some(why) = show.m.broken {
            eprintln!("[script] WARN música=\"{song}\" motivo=\"{why}\" ação=\"sem os efeitos do script\"");
            show.leave(scene);
            return None;
        }
        // O filtro da câmera agora é do script, que pode mudá-lo.
        if !show.st.filters[Cam::World as usize].is_null() {
            scene.stage.data.camera_filter = None;
        }
        (show.born, show.props) = (born(&show.m), scene.stage.states.clone());
        show.st.ask = Ask::default();
        eprintln!("[script] música=\"{song}\" variação=\"{variation}\": {what} com a música");
        Some(show)
    }

    /// A partida é do Story Mode.
    pub fn in_story(&mut self) {
        self.live.story = true;
    }

    /// Chama `name` no cenário e depois na música.
    fn both(&mut self, name: &str, args: &[V], scene: &mut PlayScene, play: Play) {
        let Show { m, st, live, .. } = self;
        let cx = &mut Cx { scene, play, stage: st };
        for id in [live.stage, m.raw(cx.stage.play, "@song").id()].into_iter().flatten() {
            m.event(id, name, args.to_vec(), cx);
        }
    }

    /// Um quadro da música em `song_ms` (negativo na contagem), depois de a cena andar.
    pub fn perform_tick(&mut self, dt: f32, song_ms: f64, chart: &Chart, scene: &mut PlayScene, play: Play) {
        if self.phase != Phase::Song || self.live.hidden {
            return;
        }
        let began = Instant::now();
        self.read(song_ms, scene);
        let event = V::Obj(self.st.tick);
        if !std::mem::replace(&mut self.live.started, true) {
            self.both("onCountdownStart", std::slice::from_ref(&event), scene, play);
            self.st.story = self.live.story;
        }
        // A música voltou: os steps e os eventos também.
        if song_ms + 500.0 < self.live.ms {
            (self.live.step, self.live.event) = (-1, chart.events.partition_point(|e| e.time_ms < song_ms));
        }
        self.live.ms = song_ms;
        while let Some(e) = chart.events.get(self.live.event).filter(|e| e.time_ms <= song_ms) {
            self.live.event += 1;
            let value = self.m.json(&e.value);
            let data = self.m.plain(&[("eventKind", V::str(&e.kind)), ("time", V::Num(e.time_ms)), ("value", value)]);
            self.m.put(self.st.tick, "eventData", data);
            self.both("onSongEvent", std::slice::from_ref(&event), scene, play);
        }
        let now = self.st.song.as_ref().filter(|_| song_ms >= 0.0).map_or(-1, |s| s.conductor.step_at(song_ms).floor() as i64);
        for step in (self.live.step + 1).max(now - MAX_STEPS)..=now {
            self.m.put(self.st.tick, "step", V::Num(step as f64));
            self.m.put(self.st.tick, "beat", V::Num(step.div_euclid(4) as f64));
            self.both("onStepHit", std::slice::from_ref(&event), scene, play);
            if step % 4 == 0 {
                self.both("onBeatHit", std::slice::from_ref(&event), scene, play);
            }
        }
        self.live.step = self.live.step.max(now);
        self.run(dt.min(MAX_DT), scene, play);
        // Contagem, vídeo e fim da música são do jogo e das cenas.
        self.st.ask = Ask::default();
        self.write(scene);
        self.sort();
        let spent = began.elapsed().as_secs_f32() * 1000.0;
        self.live.heavy = if spent > HEAVY_MS { self.live.heavy + 1 } else { 0 };
        let why = self.m.broken.or((self.live.heavy > HEAVY_FRAMES).then_some("pesado demais"));
        if let Some(why) = why {
            eprintln!("[script] WARN música=\"{}\" motivo=\"{why}\" ação=\"a música segue sem os efeitos do script\"", self.title);
            self.leave(scene);
            self.st.strums = [Strums::home(0), Strums::home(1)];
        }
    }

    /// O que a partida mudou desde o último quadro.
    fn read(&mut self, song_ms: f64, scene: &mut PlayScene) {
        if let Some(s) = &mut self.st.song {
            s.ms = song_ms;
        }
        self.m.put(self.st.music, "time", V::Num(song_ms.max(0.0)));
        self.live.calm = scene.script.calm;
        for who in 0..3 {
            if let Some(c) = actor(scene, who).filter(|c| c.alpha != self.live.alpha[who]) {
                (self.live.alpha[who], self.st.cast[who]) = (c.alpha, (f64::from(c.alpha), true));
            }
        }
        if scene.hud_alpha != self.live.hud {
            (self.live.hud, self.st.hud_alpha) = (scene.hud_alpha, f64::from(scene.hud_alpha));
        }
        if self.st.pan.is_none() {
            self.st.pos = scene.camera.pos;
        }
        if self.st.zooming.is_none() {
            self.st.zoom = scene.camera.zoom;
        }
    }

    /// Leva para a partida só o que o script mudou.
    fn write(&mut self, scene: &mut PlayScene) {
        for who in 0..3 {
            let (alpha, on) = self.st.cast[who];
            let now = if on { alpha as f32 } else { 0.0 };
            if now != self.live.alpha[who] && let Some(c) = actor(scene, who) {
                (c.alpha, self.live.alpha[who]) = (now, now);
            }
        }
        let hud = self.st.hud_alpha as f32;
        if hud != self.live.hud {
            (scene.hud_alpha, self.live.hud) = (hud, hud);
        }
        if self.st.pan.is_some() {
            scene.camera.pos = self.st.pos;
        }
        if self.st.zooming.is_some() {
            scene.camera.default_zoom = self.st.zoom;
        }
        scene.tint_hud(self.hud_adjust());
        for (size, id) in self.live.size.iter_mut().zip(self.st.strumlines) {
            *size = self.m.pair(id, "strumlineScale");
        }
    }

    /// O ajuste de cor que o script põe só no HUD.
    fn hud_adjust(&self) -> Option<crate::color_adjust::ColorAdjust> {
        let V::List(all) = &self.st.filters[Cam::Hud as usize] else { return None };
        all.borrow().iter().filter_map(V::id).find_map(|f| native::adjust_of(&self.m, &self.m.raw(f, "shader")))
    }

    /// Onde o script pôs as receptoras. `None` = no lugar delas.
    pub fn lanes(&self, layout: Layout) -> Option<Lanes> {
        let live = self.phase == Phase::Song && self.live.started;
        let moved = (0..2).any(|s| self.st.strums[s] != Strums::home(s) || self.live.size[s] != [1.0; 2]);
        (live && moved).then(|| {
            std::array::from_fn(|s| {
                let side = [crate::chart::Side::Opponent, crate::chart::Side::Player][s];
                let ends = [crate::chart::Direction::Left, crate::chart::Direction::Right].map(|d| layout.strum_x(side, d).unwrap_or(W / 2.0));
                self.st.strums[s].lanes(s, (ends[0] + ends[1]) / 2.0, self.live.size[s])
            })
        })
    }

    /// A pausa cala também os sons do script.
    pub fn pause_sounds(&mut self, on: bool) {
        if std::mem::replace(&mut self.live.paused, on) != on {
            for o in &mut self.m.objs {
                if let Kind::Sound(s) = &mut o.kind {
                    s.pause(on);
                }
            }
        }
    }

    /// O jogador morreu.
    pub fn perform_over(&mut self, scene: &mut PlayScene, play: Play) {
        if self.phase != Phase::Song || std::mem::replace(&mut self.live.hidden, true) {
            return;
        }
        let event = V::Obj(self.st.tick);
        self.both("onGameOver", &[event], scene, play);
        self.write(scene);
        self.hush();
    }

    /// A música recomeça, com a cena já no começo dela.
    pub fn perform_again(&mut self, scene: &mut PlayScene, play: Play) {
        if self.phase != Phase::Song {
            return;
        }
        self.hush();
        self.restore(scene);
        (self.live.alpha, self.live.hud) = (self.cast.map(|c| c.1), 1.0);
        self.st.strums = [Strums::home(0), Strums::home(1)];
        for id in self.st.strumlines {
            let size = self.m.point(1.0, 1.0);
            self.m.put(id, "strumlineScale", size);
        }
        for who in self.st.chars {
            self.m.put(who, "idleSuffix", V::Null);
        }
        (self.live.hidden, self.live.started, self.live.step, self.live.event, self.live.ms) = (false, false, -1, 0, f64::MIN);
        self.st.story = false;
        let event = V::Obj(self.st.tick);
        self.both("onSongRetry", &[event], scene, play);
        self.write(scene);
    }

    /// A cena do fim vai começar: ela espera o elenco e os props como a música os encontrou.
    pub fn perform_end(&mut self, scene: &mut PlayScene) {
        if self.phase == Phase::Song {
            self.leave(scene);
        }
    }

    /// Há uma cena guardada para depois da última nota?
    pub fn has_ending(&self) -> bool {
        matches!(self.phase, Phase::Rest | Phase::Tail) && self.has_outro
    }

    /// `true` = este sprite da câmera do HUD fica por baixo das notas e da barra de vida.
    pub(super) fn goes_under(&self, id: Id) -> bool {
        self.phase == Phase::Song && self.m.sprite(id).is_some_and(|s| s.cam == Cam::Hud && self.place(s).2 < HUD_FLOOR)
    }

    /// Os sprites do HUD que ficam por baixo das notas, com a câmera dele. Termina com a da tela.
    pub fn render_under_hud(&self, out: &mut RenderList, zoom: f32, angle: f32) {
        if self.phase != Phase::Song || !self.visible() || !self.screen.iter().any(|id| self.goes_under(*id)) {
            return;
        }
        out.view(View { angle, ..View::hud(out.logical(), zoom) });
        for &id in self.screen.iter().filter(|id| self.goes_under(**id)) {
            self.draw(out, id, self.st.hud_alpha as f32, &|p| p);
        }
        out.view(View::screen(out.logical()));
    }

    /// Os `filters` de uma câmera sobre o que já está na lista.
    pub(super) fn filter(&self, out: &mut RenderList, filters: &V) {
        let V::List(all) = filters else { return };
        for shader in all.borrow().iter().filter_map(V::id).map(|f| self.m.raw(f, "shader")) {
            if let Some(a) = native::adjust_of(&self.m, &shader) {
                a.draw_filter(out);
                continue;
            }
            let Some(id) = shader.id() else { continue };
            let (name, source) = (self.m.raw(id, SHADER), self.m.raw(id, "@glsl"));
            let set = |uniform: &str| self.m.raw(id, uniform).number();
            match name.text().and_then(ScreenFx::of_shader) {
                // As cores que se separam pulsam: ficam de fora com as luzes piscando desligadas.
                Some(ScreenFx::Split) if self.live.calm => {}
                Some(ScreenFx::Split) => draw_split(out, strength(source.text().unwrap_or(""), &set).unwrap_or(0.0)),
                Some(fx) => fx.render_at(out, strength(source.text().unwrap_or(""), &set).unwrap_or(fx.at_rest()), (self.live.ms / 1000.0) as f32, FxPace::default()),
                None => {}
            }
        }
    }
}

/// A força de um shader: o primeiro `uniform float` que o script escreveu, com a conta que o shader faz com ele (`força / 70.0`).
fn strength(source: &str, set: &dyn Fn(&str) -> Option<f64>) -> Option<f32> {
    let uniforms = source.split("uniform float ").skip(1).filter_map(|r| Some(r.split_once(';')?.0.trim()));
    let (name, v) = uniforms.filter_map(|n| Some((n, set(n)?))).next()?;
    let rest = source.split(';').filter(|s| !s.contains("uniform")).find_map(|s| {
        let (_, after) = s.split_once('=')?.1.split_once(name)?;
        let after = after.trim_start();
        let op = after.chars().next().filter(|c| matches!(c, '/' | '*'))?;
        let n = after[1..].trim_start();
        let end = n.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(n.len());
        n[..end].parse::<f64>().ok().filter(|n| *n != 0.0).map(|n| if op == '/' { 1.0 / n } else { n })
    });
    Some((v * rest.unwrap_or(1.0)) as f32).filter(|v| v.is_finite())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_strength_follows_the_sum_the_shader_does() {
        let src = "uniform float force;\nuniform float other;\nvoid main() { float f = force / 70.0; col = f; }";
        let set = |n: &str| (n == "force").then_some(0.7);
        assert!((strength(src, &set).unwrap() - 0.01).abs() < 1e-6);
        assert_eq!(strength("uniform float force; void main() { gl = force; }", &set), Some(0.7));
        assert_eq!((strength(src, &|_| None), strength("", &set)), (None, None));
    }

    #[test]
    fn strums_reach_the_middle_wherever_the_engine_puts_them() {
        let mut s = Strums::home(1);
        assert_eq!(s.lanes(1, 912.0, [1.0; 2]), [crate::modchart::Lane::default(); 4]);
        // `FlxG.width / 2 - width / 2` é o meio da tela, também com as setas nascendo noutro ponto.
        s.x = 640.0 - 224.0;
        let at = |center: f32| s.lanes(1, center, [1.0; 2])[0].dx + center;
        assert!((at(912.0) - 640.0).abs() < 1e-3 && (at(958.0) - 640.0).abs() < 1e-3 && (at(640.0) - 640.0).abs() < 1e-3);
        // Escondida, só a receptora some; a fileira inteira leva as notas junto.
        s.cols[2].visible = false;
        let l = s.lanes(1, 912.0, [1.25, 0.75]);
        assert_eq!((l[2].strum_alpha, l[2].alpha, l[1].strum_alpha, l[1].size), (0.0, 1.0, 1.0, [1.25, 0.75]));
        s.visible = false;
        assert_eq!(s.lanes(1, 912.0, [1.0; 2])[0].alpha, 0.0);
    }
}
