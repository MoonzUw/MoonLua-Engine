//! Efeitos que o script (`.hxc`) de uma música do V-Slice faz com a câmera, as receptoras e o cenário. O script não é
//! executado: só se reconhecem estes formatos, com os números de cada um:
//!
//! * câmera que balança: `FlxTween.tween(camGame, {angle: ...})` que recomeça ao acabar (e o HUD, se o script também o gira);
//! * receptoras em onda: `y` com `A * Math.sin((tempo + coluna * fase) * Math.PI)`;
//! * receptoras que giram num evento do chart: `{angle: 360}` chamado por `eventKind == "..."`;
//! * tremor ao acertar uma nota: `camGame.shake(...)` em `onNoteHit`;
//! * Girlfriend e props que sobem e descem: `{y: base - n}` e `{y: base + n}` um depois do outro.

use crate::chart::Side;
use crate::hx_read::{calls, field, is_word, Script};
use crate::scene::Ease;

/// Deslocamento vertical e giro (radianos) das receptoras: `[oponente, jogador][coluna]`.
pub type StrumShift = [[(f32, f32); 4]; 2];

#[derive(Debug, Clone, Copy, PartialEq)]
struct Sway {
    /// Ângulos em graus, na ordem.
    angles: [f32; 2],
    secs: f32,
    ease: Ease,
    hud: bool,
}

/// `amplitude * sen((canção_ms * bpm * rate + coluna * step + start) * PI)`, com `bpm` só se o script o usa.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Wave {
    amplitude: f32,
    rate: f32,
    uses_bpm: bool,
    step: f32,
}

#[derive(Debug, Clone, PartialEq)]
struct Spin {
    event: String,
    degrees: f32,
    secs: f32,
    ease: Ease,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Shake {
    /// `None` = os dois lados.
    side: Option<Side>,
    intensity: f32,
    secs: f32,
}

/// Quem sobe e desce.
#[derive(Debug, Clone, PartialEq)]
pub enum Swinger {
    Girlfriend,
    Prop(String),
}

#[derive(Debug, Clone, PartialEq)]
struct Swing {
    who: Vec<Swinger>,
    /// Positivo = começa subindo.
    height: f32,
    /// Duração de cada metade, em beats.
    beats: f32,
    ease: Ease,
}

#[derive(Debug, Clone, Default, PartialEq)]
struct Spec {
    sway: Option<Sway>,
    wave: Option<Wave>,
    spin: Option<Spin>,
    shake: Option<Shake>,
    swing: Option<Swing>,
}

/// Os efeitos de uma música e onde cada um está.
#[derive(Debug, Clone, Default)]
pub struct SongFx {
    spec: Spec,
    /// Segundos desde que a cena abriu.
    clock: f32,
    /// Segundos desde o último giro.
    spin_age: Option<f32>,
    /// Segundos do sobe e desce: só anda com a contagem ou a música.
    swing_clock: f32,
}

/// Vai de `from` para `a`, depois `b`, `a`, `b`..., cada trecho em `secs`.
fn alternate(clock: f32, secs: f32, ease: Ease, a: f32, b: f32) -> f32 {
    if secs <= 0.0 {
        return 0.0;
    }
    let turn = (clock / secs).floor();
    let to_first = turn as i64 % 2 == 0;
    let to = if to_first { a } else { b };
    let from = match turn as i64 {
        0 => 0.0,
        _ => if to_first { b } else { a },
    };
    from + (to - from) * ease.apply(clock / secs - turn)
}

impl SongFx {
    /// Os efeitos do script de `song` na variação `variation`.
    pub fn of_song(song: &str, variation: Option<&str>) -> Self {
        let spec = crate::script_entry::song_script_for(song, variation).map(|t| Spec::parse(&Script::parse(&t))).unwrap_or_default();
        if spec != Spec::default() {
            eprintln!("[song] efeitos de `{song}` lidos do script: {}", spec.names().join(", "));
        }
        Self { spec, ..Self::default() }
    }

    pub fn is_empty(&self) -> bool {
        self.spec == Spec::default()
    }

    pub fn reset(&mut self) {
        (self.clock, self.spin_age, self.swing_clock) = (0.0, None, 0.0);
    }

    /// `swings`: a contagem já começou.
    pub fn update(&mut self, dt: f32, swings: bool) {
        self.clock += dt;
        if swings {
            self.swing_clock += dt;
        }
        if let (Some(age), Some(s)) = (&mut self.spin_age, &self.spec.spin) {
            *age += dt;
            if *age >= s.secs {
                self.spin_age = None;
            }
        }
    }

    /// Evento do chart.
    pub fn on_event(&mut self, kind: &str) {
        if self.spec.spin.as_ref().is_some_and(|s| s.event == kind) {
            self.spin_age = Some(0.0);
        }
    }

    /// Tremor `(força, segundos)` de uma nota acertada.
    pub fn on_hit(&self, side: Side) -> Option<(f32, f32)> {
        self.spec.shake.filter(|s| s.side.is_none_or(|w| w == side)).map(|s| (s.intensity, s.secs))
    }

    /// Giro da câmera do jogo e do HUD, em radianos.
    pub fn angles(&self) -> [f32; 2] {
        let Some(s) = self.spec.sway else { return [0.0; 2] };
        let a = alternate(self.clock, s.secs, s.ease, s.angles[0], s.angles[1]).to_radians();
        [a, if s.hud { a } else { 0.0 }]
    }

    /// Deslocamento das receptoras em `song_ms`.
    pub fn strums(&self, song_ms: f64, bpm: f64) -> StrumShift {
        let mut out = StrumShift::default();
        let spin = self.spec.spin.as_ref().zip(self.spin_age).map_or(0.0, |(s, age)| (s.degrees * s.ease.apply(age / s.secs)).to_radians());
        for (i, s) in out.iter_mut().flatten().enumerate() {
            s.1 = spin;
            if let Some(w) = self.spec.wave {
                let t = song_ms * w.rate as f64 * if w.uses_bpm { bpm } else { 1.0 };
                s.0 = w.amplitude * ((t + (i as f32 * w.step) as f64) * std::f64::consts::PI).sin() as f32;
            }
        }
        out
    }

    /// Quem sobe e desce e quanto (`y` para baixo), com beats de `beat_secs`.
    pub fn swing(&self, beat_secs: f32) -> Option<(&[Swinger], f32)> {
        let s = self.spec.swing.as_ref()?;
        Some((&s.who, alternate(self.swing_clock, s.beats * beat_secs, s.ease, -s.height, s.height)))
    }
}

const BEAT: &str = "Conductor.instance.beatLengthMs";
const SONG: &str = "Conductor.instance.songPosition";
const BPM: &str = "Conductor.instance.bpm";

impl Spec {
    fn names(&self) -> Vec<&'static str> {
        let all = [
            (self.sway.is_some(), "balanço da câmera"),
            (self.wave.is_some(), "onda nas setas"),
            (self.spin.is_some(), "giro das setas"),
            (self.shake.is_some(), "tremor nas notas"),
            (self.swing.is_some(), "cenário subindo e descendo"),
        ];
        all.into_iter().filter(|(on, _)| *on).map(|(_, n)| n).collect()
    }

    fn parse(s: &Script) -> Self {
        Self { sway: sway(s), wave: wave(s), spin: spin(s), shake: shake(s), swing: swing(s) }
    }
}

fn ease_of(options: Option<&&str>) -> Ease {
    let name = options.and_then(|o| field(o, "ease")).and_then(|e| e.rsplit('.').next()).unwrap_or("linear");
    Ease::parse(name, "")
}

fn small(n: f32, max: f32) -> Option<f32> {
    (n.is_finite() && n > 0.0 && n <= max).then_some(n)
}

fn sway(s: &Script) -> Option<Sway> {
    s.functions().find_map(|(name, body)| {
        let tweens = calls(body, "FlxTween.tween");
        let of = |camera: &str| tweens.iter().find(|t| t.first().is_some_and(|w| w.ends_with(camera)) && t.get(1).is_some_and(|p| field(p, "angle").is_some()));
        let t = of("camGame").or_else(|| of("FlxG.camera"))?;
        // Só o que recomeça sozinho é balanço.
        let again = tweens.iter().any(|t| t.get(3).and_then(|o| field(o, "onComplete")).is_some_and(|f| !calls(f, name).is_empty()));
        let angle = field(t[1], "angle")?;
        let value = s.value(body, angle).unwrap_or(angle);
        let (_, sides) = value.split_once('?')?;
        let (a, b) = sides.split_once(':')?;
        let side = |e: &str| s.number(body, e.trim(), &[]).filter(|n| n.abs() <= 45.0);
        let secs = small(s.number(body, t.get(2)?, &[])?, 60.0)?;
        again.then_some(Sway { angles: [side(a)?, side(b)?], secs, ease: ease_of(t.get(3)), hud: of("camHUD").is_some() })
    })
}

fn wave(s: &Script) -> Option<Wave> {
    s.functions().find_map(|(name, body)| {
        let (before, _) = body.split_once("Math.sin(")?;
        if !body.contains("strumlineNotes") || !body.contains(".y =") {
            return None;
        }
        let inner = *calls(body, "Math.sin").first()?.first()?;
        // `5 * Math.sin(` ou `Math.sin(...)` com a força numa variável.
        let factor = before.rsplit(['=', '+', ';', '(']).next()?.trim().strip_suffix('*')?.trim();
        let amplitude = s.number(body, factor, &[]).filter(|a| a.abs() <= 500.0)?;
        let names: Vec<&str> = inner.split(|c: char| !(is_word(c) || c == '.')).filter(|w| w.starts_with(char::is_alphabetic) && *w != "Math.PI").collect();
        // O tempo sai da posição da música, aqui mesmo ou em quem chama.
        let from_song = |b: &'_ str, e: &'_ str| [Some(e), s.value(b, e)].into_iter().flatten().find(|v| v.contains(SONG)).map(str::to_owned);
        let time_of = |n: &str| from_song(body, n).or_else(|| s.passed(name, n).into_iter().find_map(|(b, a)| from_song(b, a)));
        let (time, expr) = names.iter().find_map(|n| Some((*n, time_of(n)?)))?;
        let column = names.iter().copied().find(|n| *n != time)?;
        let at = |t: f32, c: f32| s.number(body, inner, &[(time, t), (column, c), ("Math.PI", 1.0)]);
        let rate = s.number(body, &expr, &[(SONG, 1000.0), (BPM, 100.0)])? / 1000.0;
        let uses_bpm = expr.contains(BPM);
        let rate = (at(1.0, 0.0)? - at(0.0, 0.0)?) * if uses_bpm { rate / 100.0 } else { rate };
        Some(Wave { amplitude, rate, uses_bpm, step: at(0.0, 1.0)? - at(0.0, 0.0)? })
    })
}

fn spin(s: &Script) -> Option<Spin> {
    let handler = s.body("onSongEvent")?;
    let (_, name) = handler.split_once("eventKind ==")?;
    let event = crate::script_entry::quoted(name.trim_start())?.0.to_owned();
    s.reachable("onSongEvent").into_iter().find_map(|(_, body)| {
        let t = calls(body, "FlxTween.tween").into_iter().find(|t| t.get(1).is_some_and(|p| field(p, "angle").is_some()))?;
        if !body.contains("strumlineNotes") {
            return None;
        }
        let degrees = s.number(body, field(t[1], "angle")?, &[]).filter(|d| d.abs() <= 3600.0)?;
        Some(Spin { event: event.clone(), degrees, secs: small(s.number(body, t.get(2)?, &[])?, 60.0)?, ease: ease_of(t.get(3)) })
    })
}

fn shake(s: &Script) -> Option<Shake> {
    let body = s.body("onNoteHit")?;
    let args = calls(body, "shake").into_iter().next()?;
    let intensity = small(s.number(body, args.first()?, &[])?, 0.2)?;
    let secs = small(args.get(1).map_or(Some(0.5), |a| s.number(body, a, &[]))?, 10.0)?;
    let side = body.find("getMustHitNote()").map(|i| {
        let condition = body[..i].rsplit(['(', '&', '|']).next().unwrap_or("");
        if condition.trim_start().starts_with('!') { Side::Opponent } else { Side::Player }
    });
    Some(Shake { side, intensity, secs })
}

fn swing(s: &Script) -> Option<Swing> {
    // `{y: base - n}` numa função que chama a que faz `{y: base + n}`, e ela chama esta de volta.
    let half = |body: &str| -> Option<(Vec<Swinger>, f32, f32, Ease)> {
        let mut who = Vec::new();
        let mut shape = None;
        for t in calls(body, "FlxTween.tween") {
            let Some(y) = t.get(1).and_then(|p| field(p, "y")) else { continue };
            let (sign, delta) = match (y.split_once('-'), y.split_once('+')) {
                (Some((_, d)), None) => (1.0, d),
                (None, Some((_, d))) => (-1.0, d),
                _ => continue,
            };
            let source = s.value(body, t[0]).unwrap_or(t[0]);
            let swinger = if source.contains("getGirlfriend()") {
                Swinger::Girlfriend
            } else {
                let Some(args) = calls(source, "getNamedProp").into_iter().next() else { continue };
                let Some((prop, _)) = args.first().and_then(|a| crate::script_entry::quoted(a)) else { continue };
                Swinger::Prop(prop.to_owned())
            };
            let height = sign * small(s.number(body, delta.trim(), &[])?, 500.0)?;
            // Segundos por milissegundo de beat = milhares de beats.
            let secs = s.number(body, t.get(2)?, &[(BEAT, 1000.0)])?;
            shape = Some((height, small(secs, 1000.0)?, ease_of(t.get(3))));
            who.push(swinger);
        }
        let (height, secs, ease) = shape?;
        Some((who, height, secs, ease))
    };
    s.functions().find_map(|(name, body)| {
        let (who, height, beats, ease) = half(body)?;
        let back = s.functions().any(|(other, b)| other != name && !calls(body, other).is_empty() && !calls(b, name).is_empty() && half(b).is_some_and(|h| h.1 == -height));
        back.then_some(Swing { who, height, beats, ease })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::EaseDir;

    /// Os mesmos formatos de uma música real de mod, com outros nomes e números.
    const SCRIPT: &str = r#"
        class X extends Song {
          var right:Bool = true; var lift:Float = 12.0;
          function onCreate(event) { sway(); }
          function onCountdownStart(event) { up(); }
          function onUpdate(event) {
            var beatTime:Float = (Conductor.instance.songPosition / 900) * (Conductor.instance.bpm / 50);
            wave(game.opponentStrumline, beatTime, 0);
          }
          function wave(line, time:Float, offset:Int) {
            for (i in 0...line.strumlineNotes.members.length) {
              var column:Int = i + offset;
              var dy:Float = 5 * Math.sin((time + column * 0.25) * Math.PI);
              strum.y = base.get(strum) + dy;
            }
          }
          function sway() {
            var target:Float = right ? 2.0 : -3.0;
            FlxTween.tween(game.camGame, {angle: target}, 1.5, {ease: FlxEase.linear});
            FlxTween.tween(game.camHUD, {angle: target}, 1.5, {ease: FlxEase.linear, onComplete: function(_) { right = !right; sway(); }});
          }
          override function onNoteHit(event) {
            if (!event.note.noteData.getMustHitNote()) { game.camGame.shake(0.008, 0.2); }
          }
          override function onSongEvent(event) { if (event.eventData.eventKind == "Twirl") { twirl(); } }
          function twirl() {
            var all = game.playerStrumline.strumlineNotes.members;
            FlxTween.tween(strum, {angle: 360}, 0.4, {ease: FlxEase.quintOut});
          }
          function up() {
            var secs:Float = Conductor.instance.beatLengthMs / 200.0;
            var gf = PlayState.instance.currentStage.getGirlfriend(); var bg = stage.getNamedProp('hill');
            FlxTween.tween(gf, {y: gfY - lift}, secs, {ease: FlxEase.sineInOut, onComplete: function(_) { down(); }});
            FlxTween.tween(bg, {y: bgY - lift}, secs, {ease: FlxEase.sineInOut});
          }
          function down() {
            var secs:Float = Conductor.instance.beatLengthMs / 200.0;
            var gf = PlayState.instance.currentStage.getGirlfriend();
            FlxTween.tween(gf, {y: gfY + lift}, secs, {ease: FlxEase.sineInOut, onComplete: function(_) { up(); }});
          }
        }"#;

    fn fx(script: &str) -> SongFx {
        SongFx { spec: Spec::parse(&Script::parse(script)), ..Default::default() }
    }

    #[test]
    fn reads_every_effect() {
        let s = fx(SCRIPT).spec;
        assert_eq!(s.sway, Some(Sway { angles: [2.0, -3.0], secs: 1.5, ease: Ease::Linear, hud: true }));
        let w = s.wave.unwrap();
        assert!((w.amplitude - 5.0).abs() < 1e-6 && (w.step - 0.25).abs() < 1e-5 && w.uses_bpm, "{w:?}");
        assert!((w.rate - 1.0 / 45_000.0).abs() < 1e-8, "{w:?}");
        assert_eq!(s.spin, Some(Spin { event: "Twirl".into(), degrees: 360.0, secs: 0.4, ease: Ease::Power(5, EaseDir::Out) }));
        assert_eq!(s.shake, Some(Shake { side: Some(Side::Opponent), intensity: 0.008, secs: 0.2 }));
        assert_eq!(s.swing, Some(Swing { who: vec![Swinger::Girlfriend, Swinger::Prop("hill".into())], height: 12.0, beats: 5.0, ease: Ease::Sine(EaseDir::InOut) }));
    }

    #[test]
    fn plays_them_like_the_script() {
        let mut f = fx(SCRIPT);
        assert_eq!(f.angles(), [0.0, 0.0]);
        f.update(0.75, false);
        assert!((f.angles()[0].to_degrees() - 1.0).abs() < 1e-3);
        f.update(1.5, false);
        assert!((f.angles()[1].to_degrees() + 0.5).abs() < 1e-3, "no meio do caminho de 2 para -3");
        // Só anda depois da contagem.
        assert_eq!(f.swing(0.5).unwrap().1, 0.0);
        f.update(2.5, true);
        assert!((f.swing(0.5).unwrap().1 + 12.0).abs() < 1e-3);
        f.update(2.5, true);
        assert!((f.swing(0.5).unwrap().1 - 12.0).abs() < 1e-3);
        // 189 BPM aos 10 s: seno de (42 + coluna / 4) * PI.
        let s = f.strums(10_000.0, 189.0);
        assert!(s[0][0].0.abs() < 1e-2 && (s[0][2].0 - 5.0).abs() < 1e-2 && s[1][0].0.abs() < 1e-2, "{s:?}");
        f.on_event("Outro");
        assert_eq!(f.strums(0.0, 100.0)[0][0].1, 0.0);
        f.on_event("Twirl");
        f.update(0.1, true);
        assert!(f.strums(0.0, 100.0)[1][3].1 > 3.0);
        f.update(0.4, true);
        assert_eq!(f.strums(0.0, 100.0)[1][3].1, 0.0);
        assert_eq!((f.on_hit(Side::Opponent), f.on_hit(Side::Player)), (Some((0.008, 0.2)), None));
        f.reset();
        assert_eq!((f.angles()[0], f.swing(0.5).unwrap().1), (0.0, 0.0));
    }

    #[test]
    fn leaves_other_scripts_alone() {
        for s in [
            "",
            // Um giro só, que não recomeça.
            "function a() { var t = b ? 1 : -1; FlxTween.tween(camGame, {angle: t}, 1); }",
            "function a() { FlxTween.tween(x, {y: y0 - 5}, 1, {onComplete: function(_) { a(); }}); }",
            "function onBeatHit(e) { FlxG.camera.shake(0.01, 3); }",
            "function onNoteHit(e) { camGame.shake(force, 0.2); }",
            "function onSongEvent(e) { if (e.eventData.eventKind == \"X\") go(); }",
        ] {
            assert!(fx(s).is_empty(), "{s}");
        }
    }
}
