//! Scripts do NightmareVision (`.hxs`/`.hx`): o cenário da pasta `stages/` é um JSON só com os lugares, e quem monta as camadas é o
//! `onLoad()` do script de mesmo nome.
//!
//! O dialeto é o dos scripts soltos da Codename ([`super`]) com outros nomes e outras regras: roda no mesmo mundo, e aqui fica
//! só o que muda. `add()` é atrás dos personagens e `foreground.add()`, na frente; `personagem.load(id)` troca quem está no lugar;
//! `new Character(x, y, id)` é um sprite que canta quando o chart o chama; `PsychVideoSprite` é um vídeo no meio da música.
//!
//! O que depende de quem joga (dreno de vida por nota especial, esquivas, medidores) é da thread que acompanha a partida
//! ([`super::super::live`]): aqui, na carga, esses ganchos não rodam. As cutscenes do modo história não são acompanhadas.

use super::*;

/// Objetos inertes no fim da fila do jogo: lá, as setas e o HUD. Os scripts contam de trás para a frente a partir deles.
const TAIL: usize = 8;
/// Quanto se espera por um vídeo que não se consegue medir.
const VIDEO_S: f64 = 4.0;
/// Nomes dos ganchos dele e os da Codename que correspondem.
const HOOKS: [(&str, &str); 7] = [
    ("onCreate", "create"),
    ("onCreatePost", "postCreate"),
    ("onUpdate", "update"),
    ("onUpdatePost", "postUpdate"),
    ("onStepHit", "stepHit"),
    ("onBeatHit", "beatHit"),
    ("onSectionHit", "measureHit"),
];

/// Evento que a própria engine de lá resolve.
pub(super) const CAMERA_ZOOM: &str = "Camera Zoom";

/// O valor de `Function_Stop`.
const STOP: &str = "@stop";

/// O que só este dialeto guarda.
#[derive(Default)]
pub(super) struct Night {
    /// Personagens que os scripts chamam pelo nome, em minúsculas.
    pub people: BTreeMap<String, CharacterData>,
    videos: HashMap<usize, (PathBuf, Option<f64>)>,
    /// Um pano por cor translúcida de `flash`.
    flashes: HashMap<(usize, u32), usize>,
    subtitle: Option<usize>,
    /// Quem canta em cada lado, na última pergunta.
    muted: [bool; 2],
    /// Ponto da câmera de cada lado, quando quem canta não é o do lugar.
    focus: [Option<[f32; 2]>; 2],
    /// `(quando, quem)`: legendas e vídeos que somem sozinhos.
    vanish: Vec<(f64, usize)>,
    held: Option<[f32; 2]>,
    /// Ajuste da câmera que o JSON do cenário dá a cada lado.
    pub eyes: [[f32; 2]; 2],
    /// Os três lugares do cenário, e se o oponente é a GF.
    homes: [[f32; 2]; 3],
    gf_sings: bool,
    pub swaps: Vec<Swap>,
    /// `tipo caminho`, do que os scripts pediram e não existe.
    pub absent: BTreeSet<(&'static str, String)>,
    /// O que aqui sai diferente do mod.
    pub gaps: BTreeSet<&'static str>,
}

impl Night {
    pub fn of(people: BTreeMap<String, CharacterData>) -> Self {
        Self { people, ..Self::default() }
    }
}

/// O texto usa algum personagem pelo nome?
pub(crate) fn names_people(src: &str) -> bool {
    ["Character(", ".load(", "loadFromJson(", "Subtitle"].iter().any(|k| src.contains(k))
}

/// Textos entre aspas de um script: os candidatos a nome de personagem.
pub(crate) fn literals(src: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for line in src.lines() {
        for quote in ['"', '\''] {
            out.extend(line.split(quote).skip(1).step_by(2).filter(|s| !s.is_empty() && s.len() < 64).map(str::to_owned));
        }
    }
    out
}

/// Os `boyfriend.load("x")`, `dad.load("x")` e `gf.load("x")` do texto: `(lugar, personagem)`.
pub(super) fn loads_of(src: &str) -> Vec<(&'static str, String)> {
    const SEATS: [(&str, &str); 3] = [("boyfriend", "bf"), ("dad", "dad"), ("gf", "gf")];
    src.match_indices(".load(")
        .filter_map(|(i, m)| {
            let of = src[..i].rsplit(|c: char| !c.is_alphanumeric() && c != '_').next()?;
            let who = SEATS.iter().find(|s| s.0 == of)?.1;
            let quote = src[i + m.len()..].trim_start();
            let id = quote.split(['"', '\'']).nth(1).filter(|_| quote.starts_with(['"', '\'']))?;
            Some((who, id.to_owned()))
        })
        .collect()
}

/// Um gancho do NightmareVision também atende pelo nome que a Codename lhe dá.
pub(super) fn rename_hooks(class: &mut Class) {
    for (theirs, ours) in HOOKS {
        if let Some(f) = class.funcs.get(theirs).cloned() {
            class.funcs.insert(ours.into(), f);
        }
    }
}

impl World<'_> {
    pub(in crate::stage_setup) fn is_night(&self) -> bool {
        self.loose.as_ref().is_some_and(|l| l.night.is_some())
    }

    pub(super) fn night(&mut self) -> &mut Night {
        self.free().night.get_or_insert_with(Default::default)
    }

    fn plain_obj(&mut self, fields: Vec<(&str, Value)>) -> Value {
        Value::Obj(self.object(Kind::Plain, fields))
    }

    fn miss(&mut self, what: &'static str, path: &str) {
        self.night().absent.insert((what, path.to_owned()));
    }

    /// Objetos e nomes que os scripts esperam, depois de o mundo comum estar pronto.
    pub(super) fn night_furnish(&mut self, input: &Input) {
        let (chart, stage) = (input.chart, input.stage);
        self.night().eyes = [stage.camera_boyfriend, stage.camera_opponent];
        self.night().homes = [stage.boyfriend, stage.opponent, stage.girlfriend];
        let front = self.object(Kind::Group(Rc::default()), Vec::new());
        self.enter(None, Some(&Value::Obj(front)));
        for _ in 0..TAIL {
            let end = self.object(Kind::Plain, Vec::new());
            self.enter(None, Some(&Value::Obj(end)));
        }
        let other = Value::Obj(self.object(Kind::Camera { world: false }, vec![("alpha", Num(1.0)), ("zoom", Num(1.0)), ("visible", Value::Bool(true))]));
        let sections = chart.sections.iter().take(4096).map(|s| s.must_hit).collect::<Vec<_>>();
        let sections = sections.into_iter().map(|m| self.plain_obj(vec![("mustHitSection", Value::Bool(m))])).collect();
        let song = self.plain_obj(vec![("song", text(&chart.name)), ("notes", list(sections)), ("stage", text(chart.stage.as_deref().unwrap_or_default()))]);
        let icon = self.plain_obj(vec![("x", Num(0.0)), ("y", Num(0.0))]);
        let hud = self.plain_obj(vec![("style", text("")), ("icon", icon)]);
        let follow = self.point(SCREEN[0] / 2.0, SCREEN[1] / 2.0);
        let mods = self.plain_obj(vec![("@mods", Null)]);
        let seats = [("boyfriendGroup", PLAYER), ("dadGroup", OPPONENT), ("gfGroup", GIRLFRIEND)].map(|(n, who)| (n, self.plain_obj(vec![("@seat", Num(who as f64))])));
        let mut fields = vec![
            ("foreground", Value::Obj(front)),
            ("fgLayer", Value::Obj(front)),
            ("camOther", other),
            ("SONG", song.clone()),
            ("hud", hud),
            ("camFollow", follow),
            ("isCameraOnForcedPos", Value::Bool(false)),
            ("modManager", mods),
            ("startingSong", Value::Bool(false)),
            ("mustHitSection", Value::Bool(chart.sections.first().is_some_and(|s| s.must_hit))),
            ("curSection", Num(0.0)),
            ("songMisses", Num(0.0)),
            ("healthGain", Num(1.0)),
            ("healthLoss", Num(1.0)),
            ("useSingArrays", Value::Bool(false)),
        ];
        fields.extend(seats);
        for (k, v) in fields {
            self.objs[self.play].fields.insert(k.into(), v);
        }
        // Fora do modo história, e com a abertura já vista: o que os scripts montam para ela fica de fora.
        if let Some(Value::Obj(p)) = self.globals.get("PlayState").cloned() {
            for (k, v) in [("isStoryMode", Value::Bool(false)), ("seenCutscene", Value::Bool(true)), ("introSequence", Value::Bool(false)), ("isPixelStage", Value::Bool(false)), ("SONG", song)] {
                self.objs[p].fields.insert(k.into(), v);
            }
        }
        if let Some(Value::Obj(g)) = self.globals.get("FlxG").cloned() {
            self.put(g, "updateFramerate", 60.0);
        }
        let yes = || Value::Bool(true);
        let no = || Value::Bool(false);
        let prefs = vec![
            ("globalAntialiasing", yes()), ("shaders", yes()), ("flashing", yes()), ("camZooms", yes()), ("easyMechanics", yes()),
            ("lowQuality", no()), ("cutscenes", no()), ("downScroll", no()), ("middleScroll", no()), ("highBitrate", no()),
        ];
        let prefs = self.plain_obj(prefs);
        self.globals.insert("ClientPrefs", prefs);
        self.globals.insert("Function_Stop", text(STOP));
    }

    /// Dados de um personagem, se algum script o citou.
    fn person(&mut self, id: &str) -> Option<CharacterData> {
        let d = self.night().people.get(&id.to_lowercase()).cloned();
        if d.is_none() && !id.is_empty() {
            self.miss("personagem", &format!("characters/{id}.json"));
        }
        d
    }

    /// Funções soltas. `None` = não é daqui.
    pub(super) fn night_call(&mut self, name: &str, args: &[Value]) -> Option<Value> {
        let word = |i: usize| args.get(i).and_then(Value::text);
        Some(match name {
            "add" => {
                self.enter_behind(args.first());
                Null
            }
            "newShader" => {
                let name = word(0).map_or(Null, Value::Str);
                self.plain_obj(vec![("@shader", name)])
            }
            "snapCamFollowToPos" => self.follow_to(args),
            "addHaxeLibrary" | "setVar" | "getVar" | "triggerEventNote" => Null,
            _ => return None,
        })
    }

    fn follow_to(&mut self, args: &[Value]) -> Value {
        if let (Value::Obj(p), Some(x), Some(y)) = (self.field(self.play, "camFollow"), args.first().and_then(Value::num), args.get(1).and_then(Value::num)) {
            self.put(p, "x", x);
            self.put(p, "y", y);
        }
        Null
    }

    /// `add()`: o cenário vem antes dos três personagens.
    fn enter_behind(&mut self, what: Option<&Value>) {
        let first = self.place_of(&self.cast.map(|c| c.unwrap_or(usize::MAX)));
        self.enter(first.map(|i| i as f64), what);
    }

    /// Lugar na fila do jogo do primeiro de `ids`.
    fn place_of(&self, ids: &[usize]) -> Option<usize> {
        self.loose.as_ref()?.members.borrow().iter().position(|v| matches!(v, Value::Obj(o) if ids.contains(o)))
    }

    /// Some daqui a `seconds`.
    fn hide_later(&mut self, id: usize, seconds: f64) {
        let Some(now) = self.now else { return };
        self.night().vanish.push((now + seconds * 1000.0, id));
    }

    /// Quem já devia ter sumido some.
    pub(super) fn night_vanish(&mut self) {
        let now = self.time();
        let mut gone = Vec::new();
        self.night().vanish.retain(|(at, id)| *at > now + 0.5 || { gone.push(*id); false });
        gone.iter().for_each(|id| self.hide(&Value::Obj(*id)));
    }

    /// Quando o próximo some.
    pub(super) fn next_vanish(&self) -> Option<f64> {
        self.loose.as_ref()?.night.as_ref()?.vanish.iter().map(|v| v.0).reduce(f64::min)
    }

    pub(super) fn night_static(&mut self, class: &str, name: &str, args: &[Value]) -> Option<Value> {
        let n = |i: usize| args.get(i).and_then(Value::num);
        let word = |i: usize| args.get(i).and_then(Value::text);
        Some(match (class, name) {
            ("Paths", "image") => {
                let path = library_path(args)?;
                if self.art.image(&path).is_none() {
                    self.miss("imagem", &format!("images/{path}.png"));
                }
                text(&path)
            }
            ("Paths", "getSparrowAtlas" | "getMultiAtlas") => {
                let path = library_path(args)?;
                if self.art.image(&path).is_none() {
                    self.miss("folha", &format!("images/{path}.png"));
                } else if self.art.sheet(&path, None).is_none() {
                    self.miss("atlas", &format!("images/{path}.xml"));
                }
                Value::Sheet(path.as_str().into())
            }
            ("ExUtils", "addShader") => {
                if let Some(cam @ Value::Obj(_)) = args.get(1) {
                    self.method(&cam.clone(), "addShader", vec![args[0].clone()]);
                }
                Null
            }
            ("FlxColor", "fromString") => {
                let s = word(0)?;
                let hex = s.trim().trim_start_matches('#').trim_start_matches("0x");
                let v = u32::from_str_radix(hex, 16).ok()?;
                Num(f64::from(if hex.len() <= 6 { v | 0xFF00_0000 } else { v }))
            }
            ("Subtitles", "createSubtitle") => {
                self.subtitle(&word(0).unwrap_or_else(|| "".into()), &word(1).unwrap_or_else(|| "".into()), n(2).unwrap_or(2.0));
                Null
            }
            ("StringTools", "startsWith") => Value::Bool(word(0)?.starts_with(&*word(1)?)),
            ("StringTools", "endsWith") => Value::Bool(word(0)?.ends_with(&*word(1)?)),
            ("Character", _) => Null,
            _ => return None,
        })
    }

    /// Uma legenda no pé da tela, na cor de quem fala.
    fn subtitle(&mut self, who: &str, words: &str, seconds: f64) {
        let old = self.night().subtitle.take();
        if let Some(o) = old {
            self.objs[o].fields.insert("visible".into(), Value::Bool(false));
        }
        if words.trim().is_empty() {
            return;
        }
        let Value::Obj(id) = self.create("FlxText", &[Num(140.0), Num(500.0), Num(1000.0), text(words.trim()), Num(32.0)]) else { return };
        let ink = self.night().people.get(&who.trim().to_lowercase()).map_or([255; 3], |d| d.healthbar_colors);
        if let Some(s) = self.sprite_mut(id) {
            s.text = Some((32.0, ink, true));
        }
        let camera = list(vec![self.field(self.play, "camOther")]);
        self.objs[id].fields.insert("cameras".into(), camera);
        self.enter(None, Some(&Value::Obj(id)));
        self.night().subtitle = Some(id);
        self.hide_later(id, seconds.clamp(0.1, 30.0));
    }

    pub(super) fn night_create(&mut self, class: &str, args: &[Value]) -> Option<Value> {
        let n = |i: usize| args.get(i).and_then(Value::num).unwrap_or(0.0);
        Some(match class {
            "Character" | "FNFSprite" => {
                let id = self.sprite(n(0), n(1));
                if let Some(who) = args.get(2).and_then(Value::text) {
                    self.wear(id, &who);
                }
                Value::Obj(id)
            }
            "PsychVideoSprite" => {
                let id = self.sprite(0.0, 0.0);
                self.objs[id].fields.insert("@video".into(), Null);
                Value::Obj(id)
            }
            "BlurFilter" => self.plain_obj(vec![("@shader", text("blur")), ("blurX", Num(n(0))), ("blurY", Num(n(1)))]),
            "FlxRect" => self.plain_obj(vec![("x", Num(n(0))), ("y", Num(n(1))), ("width", Num(n(2))), ("height", Num(n(3)))]),
            _ => return None,
        })
    }

    /// `load(id)`: quem tem lugar na cena é trocado por ela; um solto passa a ter a folha e as animações do outro.
    fn wear(&mut self, id: usize, who: &str) {
        let Some(data) = self.person(who) else { return };
        let seat = self.cast.iter().position(|c| *c == Some(id));
        let size = size_of(self.art, &data);
        // O lugar que o script vê é o do sprite: ele fica, e o que muda é o ajuste do personagem.
        self.reset_size(id, size);
        self.put_pair(id, "scale", [f64::from(data.scale); 2]);
        let image = data.sheets().first().cloned().unwrap_or_default();
        if data.sheets().len() > 1 && seat.is_none() {
            self.night().gaps.insert("personagem solto em várias folhas usa só a primeira");
        }
        let player = self.field(id, "isPlayer").truth();
        let f = &mut self.objs[id].fields;
        f.insert("curCharacter".into(), text(who));
        f.insert("isPlayer".into(), Value::Bool(player));
        if seat.is_none() {
            f.insert("flipX".into(), Value::Bool(data.flip_x != player));
        }
        f.entry("idleSuffix".into()).or_insert_with(|| text(""));
        let anims = data.animations.iter().map(|a| (Rc::from(a.anim.as_str()), SetupAnim { prefix: a.name.clone(), fps: a.fps, looped: a.looped, indices: a.indices.clone() })).collect();
        if let Some(s) = self.sprite_mut(id) {
            (s.anims, s.image, s.sheet, s.playing) = (anims, image.clone(), true, None);
            s.character = seat.map(|_| (who.to_owned(), true, false));
        }
        let hold = self.beat_ms(1.0) / 4.0 * 1.1 * f64::from(data.sing_duration);
        let worn = self.free().extras.get(&id).map_or(0, |e| e.worn + 1);
        let extra = Extra {
            global: if seat.is_some() { data.position } else { [0.0; 2] },
            eye: data.camera_position.map(f64::from),
            offsets: data.animations.iter().map(|a| (a.anim.clone(), a.offsets.map(|v| v / data.scale.max(0.01)))).collect(),
            atlas: data.render == RenderKind::AnimateAtlas,
            hold_ms: hold,
            rest_at: 0.0,
            worn,
        };
        self.free().extras.insert(id, extra);
        if seat.is_none() {
            self.update_hitbox(id);
        }
        if let Some(seat) = seat {
            let at_ms = self.time();
            let names = ["bf", "dad", "gf"];
            self.night().swaps.push(Swap { who: names[seat].into(), id: who.to_owned(), at_ms, script: "load() num .hxs".into() });
            self.enter_seat(id, seat, who);
        } else {
            if self.art.sheet(&image, None).is_none() && data.render == RenderKind::Sparrow {
                self.miss("folha", &format!("images/{image}.png"));
            }
            let first = ["idle", "danceLeft", "danceRight"].into_iter().find(|n| data.animations.iter().any(|a| a.anim == *n)).map(str::to_owned);
            if let Some(first) = first.or_else(|| Some(data.animations.first()?.anim.clone())) {
                self.animation_method(id, "play", &[text(&first), Value::Bool(true)]);
            }
        }
    }

    /// `who` entra em `seat` com a cor e a opacidade que o objeto dele tem agora: na cena cada personagem guarda as suas, e quem volta
    /// traria as de quando saiu.
    fn enter_seat(&mut self, id: usize, seat: usize, who: &str) {
        self.shout_out(Change::Wear(seat, who.to_owned()));
        if self.tween_of(id, &["color"]).is_none() {
            let tint = rgb_of(&self.field(id, "color")).unwrap_or([255; 3]);
            self.shout_out(Change::CharTint(seat, tint));
        }
        if self.tween_of(id, &["alpha"]).is_none() {
            let alpha = self.seen(id);
            self.shout_out(Change::CharAlpha(seat, alpha));
        }
    }

    pub(super) fn shout_out(&mut self, change: Change) {
        if let Some(at_ms) = self.now {
            self.faded.push(Cue { at_ms, seconds: 0.0, ease: Ease::Linear, repeat: Repeat::Once, from: None, change });
        }
    }

    pub(super) fn night_method(&mut self, id: usize, name: &str, args: &[Value]) -> Option<Value> {
        let n = |i: usize| args.get(i).and_then(Value::num);
        let word = |i: usize| args.get(i).and_then(Value::text);
        let marked = |w: &Self, k: &str| w.objs[id].fields.contains_key(k);
        match &self.objs[id].kind {
            Kind::Group(m) if matches!(name, "add" | "insert") => {
                let what = args.last()?;
                let mut m = m.borrow_mut();
                m.retain(|v| !v.same(what));
                let at = if name == "insert" { n(0).map_or(m.len(), |i| (i.max(0.0) as usize).min(m.len())) } else { m.len() };
                m.insert(at, what.clone());
                return Some(Null);
            }
            Kind::Plain if id == self.play && matches!(name, "add" | "insert" | "remove" | "snapCamFollowToPos") => {
                let name: Rc<str> = name.into();
                return Some(self.loose_call(id, &name, None, args.to_vec()));
            }
            // `boyfriendGroup.insert(0, x)`: logo atrás do personagem; `add`, logo na frente.
            Kind::Plain if marked(self, "@seat") => {
                let who = self.cast[(self.number(id, "@seat") as usize).min(2)]?;
                let at = self.place_of(&[who])?;
                let at = if name == "insert" && n(0) == Some(0.0) { at } else { at + 1 };
                self.enter(Some(at as f64), args.last());
                return Some(Null);
            }
            Kind::Plain if marked(self, "@mods") => return Some(self.night_mod(name, args)),
            Kind::Plain if marked(self, "@shader") => {
                return Some(match name {
                    "getFloat" | "getBool" | "getInt" => self.field(id, &word(0)?),
                    "setFloat" | "setBool" | "setInt" | "setFloatArray" => {
                        self.objs[id].fields.insert(word(0)?, args.get(1).cloned().unwrap_or(Null));
                        Null
                    }
                    _ => return None,
                });
            }
            Kind::Camera { .. } if name == "flash" => {
                let rgb = n(0).unwrap_or(4_294_967_295.0) as i64 as u32;
                let ink = f64::from(rgb >> 24) / 255.0;
                if !(0.004..0.98).contains(&ink) {
                    return None;
                }
                self.tint_flash(id, rgb, ink, n(1).unwrap_or(1.0));
                return Some(Null);
            }
            Kind::Sprite(_) => {}
            _ => return None,
        }
        if marked(self, "@video") {
            return self.video_method(id, name, args);
        }
        match name {
            "load" | "loadFromJson" => {
                if let Some(who) = word(0) {
                    self.wear(id, &who);
                }
            }
            "dance" => {
                if self.cast.contains(&Some(id)) {
                    if let Some(s) = self.sprite_mut(id) {
                        s.playing = Some("idle".into());
                    }
                    return Some(Null);
                }
                let suffix = self.field(id, "idleSuffix").text().unwrap_or_else(|| "".into());
                let s = self.sprite_of(id)?;
                let has = |n: &str| s.anims.iter().any(|a| &*a.0 == n);
                let twist = if s.playing.as_deref() == Some("danceLeft") { "danceRight" } else { "danceLeft" };
                let next = [format!("idle{suffix}"), "idle".into(), twist.into()].into_iter().find(|n| has(n));
                if let Some(next) = next {
                    self.animation_method(id, "play", &[text(&next), Value::Bool(true)]);
                }
            }
            "getPosition" => {
                let (x, y) = (self.number(id, "x"), self.number(id, "y"));
                return Some(self.point(x, y));
            }
            // Também aceita um ponto.
            "setPosition" => {
                let Some(Value::Obj(p)) = args.first() else { return None };
                let (x, y) = (self.number(*p, "x"), self.number(*p, "y"));
                self.put(id, "x", x);
                self.put(id, "y", y);
            }
            "preload" => {}
            _ => return None,
        }
        Some(Null)
    }

    /// Um clarão que deixa ver o que está atrás: um pano daquela cor que se apaga.
    fn tint_flash(&mut self, camera: usize, rgb: u32, ink: f64, seconds: f64) {
        let known = self.night().flashes.get(&(camera, rgb)).copied();
        let cloth = known.unwrap_or_else(|| {
            let id = self.sprite(0.0, 0.0);
            self.sprite_method(id, "makeGraphic", &[Num(SCREEN[0]), Num(SCREEN[1]), Num(f64::from(rgb | 0xFF00_0000))]);
            let other = self.field(self.play, "camOther");
            self.objs[id].fields.insert("cameras".into(), list(vec![other]));
            self.enter(None, Some(&Value::Obj(id)));
            self.night().flashes.insert((camera, rgb), id);
            id
        });
        self.put(cloth, "alpha", ink);
        let goal = self.plain_obj(vec![("alpha", Num(0.0))]);
        self.tween(&[Value::Obj(cloth), goal, Num(seconds)]);
    }

    fn video_method(&mut self, id: usize, name: &str, args: &[Value]) -> Option<Value> {
        let call = |w: &mut Self, key: &str| {
            let f = w.field(id, key);
            w.call_value(&f, Vec::new());
        };
        match name {
            "addCallback" => {
                let key = match &*args.first().and_then(Value::text)? {
                    "onEnd" => "@onEnd",
                    "onFormat" => "@onFormat",
                    _ => return Some(Null),
                };
                self.objs[id].fields.insert(key.into(), args.get(1).cloned().unwrap_or(Null));
            }
            "load" => {
                let asked = args.first().and_then(Value::text)?;
                match self.art.video(&asked) {
                    Some((file, size)) => {
                        let length = self.art.video_ms(&file);
                        self.night().videos.insert(id, (file, length));
                        self.reset_size(id, size.map(f64::from));
                        if let Some(s) = self.sprite_mut(id) {
                            s.solid = Some([0; 3]);
                        }
                        call(self, "@onFormat");
                    }
                    None => self.miss("vídeo", &format!("videos/{asked}.mp4")),
                }
            }
            "play" => {
                let Some(now) = self.now else { return Some(Null) };
                self.put(id, "@since", now);
                let known = self.night().videos.get(&id).map(|v| v.1.map_or(VIDEO_S, |ms| ms / 1000.0));
                // Sem o arquivo, o que ele chamaria no fim vem já: uma cortina atrás dele não pode ficar fechada.
                let end = self.field(id, "@onEnd");
                let wait = known.unwrap_or(0.0).clamp(0.02, 600.0);
                if matches!(end, Value::Func(_)) {
                    let t = self.object(Kind::Timer, Vec::new());
                    self.start_timer(t, &[Num(wait), end]);
                }
                self.hide_later(id, wait);
            }
            "pause" | "resume" | "stop" | "restart" => {}
            _ => return None,
        }
        Some(Null)
    }

    /// O vídeo que o sprite mostra, depois de mandado tocar.
    pub(super) fn night_video(&self, id: usize) -> Option<SetupVideo> {
        let start_ms = self.field(id, "@since").num()?;
        let (file, _) = self.loose.as_ref()?.night.as_ref()?.videos.get(&id)?;
        Some(SetupVideo { file: file.clone(), size: self.sprite_of(id)?.frame.map(|v| v as f32), start_ms, looped: false })
    }

    /// Um vídeo que ainda não toca não aparece.
    pub(super) fn night_hides(&self, id: usize) -> bool {
        let f = &self.objs[id].fields;
        f.contains_key("@video") && !f.contains_key("@since")
    }

    /// Até que coluna da imagem um sprite cortado por `clipRect` aparece, em pixels dela.
    pub(super) fn night_cut(&self, id: usize) -> Option<f32> {
        if !self.is_night() {
            return None;
        }
        let Value::Obj(r) = self.objs[id].fields.get("clipRect")? else { return None };
        Some((self.number(*r, "x") + self.number(*r, "width")).clamp(0.0, 16_384.0) as f32)
    }

    /// Algum script respondeu `Function_Stop` a `f`?
    pub(super) fn night_stops(&mut self, f: &str) -> bool {
        let all = self.free().scripts.clone();
        let all: Vec<usize> = all.into_iter().filter(|s| self.class_of(*s).is_some_and(|c| c.funcs.contains_key(f))).collect();
        all.into_iter().any(|s| self.call_script(s, f, Vec::new()).text().is_some_and(|t| &*t == STOP))
    }

    /// Um acerto ou um erro de verdade: `goodNoteHit(nota)` ou `noteMiss(nota)`.
    pub(in crate::stage_setup) fn struck(&mut self, hit: bool, kind: Option<&str>, dir: usize) {
        self.budget = EVENT_BUDGET;
        let note = self.plain_obj(vec![("noteType", text(kind.unwrap_or_default())), ("isSustainNote", Value::Bool(false)), ("noteData", Num(dir as f64)), ("strumID", Num(dir as f64))]);
        self.tell(if hit { "goodNoteHit" } else { "noteMiss" }, &[note]);
    }

    /// A vida, no mundo que acompanha a partida: a diferença vai para o jogo, seja qual for o gancho. Na carga ela não é contada.
    pub(super) fn night_health(&mut self, op: &str, v: &Value) {
        let Some(n) = v.num().filter(|n| n.is_finite()) else { return };
        if !self.free().listening {
            return;
        }
        let old = self.number(self.play, "health");
        let to = match op {
            "+=" => old + n,
            "-=" => old - n,
            _ => n,
        };
        self.put(self.play, "health", to.min(2.0));
        if let Some(at_ms) = self.now.filter(|_| to.min(2.0) != old) {
            let change = Change::Health { by: (to.min(2.0) - old).clamp(-4.0, 2.0) as f32, floor: 0.0 };
            self.free().kept.0.push(Cue { at_ms, seconds: 0.0, ease: Ease::Linear, repeat: Repeat::Once, from: None, change });
        }
    }

    /// `modManager`: os nomes dele nos da Codename, com o jogador na linha 1.
    fn night_mod(&mut self, name: &str, args: &[Value]) -> Value {
        let Some(asked) = args.first().and_then(Value::text) else { return Null };
        let low = asked.to_lowercase();
        let middle = |s: &str| s.trim_start_matches(|c: char| c.is_alphabetic()).trim_end_matches(|c: char| c.is_alphabetic()).to_owned();
        let which = if let Some(rest) = low.strip_prefix("transform") {
            format!("{}{}", rest.trim_start_matches(|c: char| c.is_ascii_digit()), middle(&low))
        } else if low.starts_with("receptor") && low.ends_with("angle") {
            format!("confusionoffset{}", middle(&low))
        } else if low.starts_with("note") && low.ends_with("angle") {
            return Null; // aqui as notas giram com a receptora
        } else {
            low
        };
        let line = |v: Option<&Value>| v.and_then(Value::num).map_or(-1.0, |p| if p < 0.0 { -1.0 } else { 1.0 - p.min(1.0) });
        let see = |v: f64| if which.starts_with("alpha") { 1.0 - v } else { v };
        match name {
            "setValue" => {
                let Some(v) = args.get(1).and_then(Value::num) else { return Null };
                self.modchart("setPercent", &[text(&which), Num(see(v)), Num(line(args.get(2)))])
            }
            "getValue" => {
                let v = self.modchart("getPercent", &[text(&which), Num(line(args.get(1)).max(0.0))]);
                v.num().map_or(Null, |v| Num(see(v)))
            }
            // `queueSet(step, nome, valor, lado)`, `queueEase(step, fim, nome, valor, curva, lado)`
            "queueSet" | "queueEase" => {
                self.night().gaps.insert("modManager.queue*");
                Null
            }
            _ => Null,
        }
    }

    /// Quem canta uma nota de cada lado: o personagem do lugar, ou os que o script pôs na lista.
    pub(super) fn night_singers(&self, line: usize, own: &[usize]) -> Vec<usize> {
        if !self.field(self.play, "useSingArrays").truth() {
            return own.to_vec();
        }
        let Value::List(l) = self.field(self.play, if line == 1 { "playerSingArray" } else { "opponentSingArray" }) else { return own.to_vec() };
        l.borrow().iter().filter_map(|v| if let Value::Obj(o) = v { Some(*o) } else { None }).collect()
    }

    /// Depois de cada instante: a câmera presa e quem não canta mais do próprio lugar.
    pub(super) fn night_settle(&mut self) {
        if self.field(self.play, "useSingArrays").truth() {
            for (who, line) in [(PLAYER, 1), (OPPONENT, 0)] {
                let Some(seat) = self.cast[who] else { continue };
                let quiet = !self.night_singers(line, &[seat]).contains(&seat);
                if self.night().muted[who] != quiet {
                    self.night().muted[who] = quiet;
                    self.shout_out(Change::Mute(who, quiet));
                }
            }
        }
        self.night_focus();
        let held = self.field(self.play, "isCameraOnForcedPos").truth();
        let at = if let (true, Value::Obj(p)) = (held, self.field(self.play, "camFollow")) { Some([self.number(p, "x") as f32, self.number(p, "y") as f32]) } else { None };
        if at != self.night().held {
            self.night().held = at;
            self.shout_out(Change::Camera(at));
        }
    }
}

impl World<'_> {
    /// Está à vista, ou só apagado?
    pub(super) fn night_shows(&self, id: usize) -> bool {
        !self.night_hides(id) && !matches!(self.field(id, "visible"), Value::Bool(false))
    }

    /// Um evento do chart: `onEvent(nome, valor1, valor2)`.
    pub(super) fn night_event(&mut self, name: &str, e: &crate::chart::SongEvent) {
        let (v1, v2) = crate::lua_runtime::event_values(e);
        // A troca é da cena; aqui os scripts passam a ver quem entrou. Ele nasce no lugar do cenário, e não onde o outro estava; um
        // oponente que é a GF fica no lugar dela, e ela some, como na Psych.
        if name == crate::scene::CHANGE_CHARACTER {
            let who = crate::scene::psych_who(&v1);
            if let (Some(id), Some(new)) = (self.cast[who], self.night().people.get(&v2.trim().to_lowercase()).cloned()) {
                let as_gf = who == OPPONENT && v2.trim().to_lowercase().starts_with("gf");
                let home = self.night().homes[if as_gf { GIRLFRIEND } else { who }];
                for (f, i) in [("x", 0), ("y", 1)] {
                    self.put(id, f, f64::from(home[i] + new.position[i]));
                }
                if who == OPPONENT && self.night().gf_sings != as_gf {
                    self.night().gf_sings = as_gf;
                    if let Some(gf) = self.cast[GIRLFRIEND] {
                        self.objs[gf].fields.insert("visible".into(), Value::Bool(!as_gf));
                    }
                }
                let size = size_of(self.art, &new);
                self.reset_size(id, size);
                self.objs[id].fields.insert("curCharacter".into(), text(v2.trim()));
                if let Some(e) = self.free().extras.get_mut(&id) {
                    (e.global, e.eye) = (new.position, new.camera_position.map(f64::from));
                }
                // É outro objeto: a cor do anterior não passa para ele.
                self.objs[id].fields.remove("color");
                self.enter_seat(id, who, v2.trim());
            }
        }
        // `Camera Zoom`: vezes o zoom de agora, na hora ou em `segundos[, curva]`.
        if name == CAMERA_ZOOM && let Ok(by) = v1.trim().parse::<f64>() {
            let mut how = v2.split(',').map(str::trim);
            let (seconds, ease) = (how.next().and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0), how.next().unwrap_or("linear").to_owned());
            let to = (self.field(self.play, "defaultCamZoom").num().unwrap_or(1.0) * by).clamp(0.05, 10.0);
            if seconds > 0.0 {
                let goal = self.plain_obj(vec![("defaultCamZoom", Num(to))]);
                let options = self.plain_obj(vec![("ease", text(&ease))]);
                self.tween(&[Value::Obj(self.play), goal, Num(seconds), options]);
            } else {
                self.put(self.play, "defaultCamZoom", to);
            }
        }
        self.tell("onEvent", &[text(name), text(&v1), text(&v2)]);
    }

    /// Uma seção nova do chart.
    pub(super) fn night_section(&mut self, section: i64) {
        self.put(self.play, "curSection", section as f64);
        let Value::Obj(song) = self.field(self.play, "SONG") else { return };
        let Value::List(all) = self.field(song, "notes") else { return };
        let turn = if let Some(Value::Obj(s)) = all.borrow().get(section.max(0) as usize) { self.field(*s, "mustHitSection") } else { return };
        self.objs[self.play].fields.insert("mustHitSection".into(), turn);
    }

    /// A cada step: quem é solto e já segurou a nota descansa. `still`: ninguém tem `onUpdate`, e o zoom volta por aqui.
    pub(super) fn night_rest(&mut self, still: bool) {
        let now = self.time();
        let tired: Vec<usize> = self.free().extras.iter().filter(|(_, e)| e.rest_at > 0.0 && e.rest_at <= now).map(|e| *e.0).collect();
        for id in tired {
            if !self.cast.contains(&Some(id)) && self.sprite_of(id).is_some_and(|s| s.playing.as_deref().is_some_and(|p| p.starts_with("sing"))) {
                let _ = self.night_method(id, "dance", &[]);
            }
            if let Some(e) = self.free().extras.get_mut(&id) {
                e.rest_at = 0.0;
            }
        }
        if still {
            let step = self.beat_ms(0.25).clamp(10.0, 1000.0);
            for _ in 0..(step / FRAME_MS) as u32 {
                self.zoom_back();
            }
            self.free().glide = (step / 1000.0) as f32;
        }
    }

    /// Dois tweens ao mesmo tempo num sprite, um por eixo: o que vai e volta para sempre cede ao que chega.
    pub(super) fn night_axes(&mut self, id: usize) {
        let of = |w: &Self, f: &str| w.tween_of(id, &[f]).map(|t| (t.repeat, t.from));
        let (x, y) = (of(self, "x"), of(self, "y"));
        let (Some(x), Some(y)) = (x, y) else { return };
        let (axis, from) = match (x.0 == Repeat::Once, y.0 == Repeat::Once) {
            (false, true) => ("x", x.1),
            (true, false) => ("y", y.1),
            _ => return,
        };
        self.put(id, axis, from);
        self.tweens.retain(|t| t.id != id || &*t.field != axis);
        self.night().gaps.insert("um vai-e-vem junto de outro movimento do mesmo sprite fica parado");
    }

    /// O primeiro da lista de quem canta leva a câmera.
    fn night_focus(&mut self) {
        for (who, line) in [(PLAYER, 1), (OPPONENT, 0)] {
            let Some(seat) = self.cast[who] else { continue };
            let lead = self.night_singers(line, &[seat]).first().copied().unwrap_or(seat);
            // Enquanto é sempre o do lugar, a conta é da cena.
            if lead == seat && self.night().focus[who].is_none() {
                continue;
            }
            let Some(eye) = self.free().extras.get(&lead).map(|e| e.eye) else { continue };
            let Some(frame) = self.sprite_of(lead).map(|s| s.frame) else { continue };
            let k = self.pair(lead, "scale");
            let stage = self.night().eyes[who];
            let side = if who == PLAYER { [-100.0 - eye[0], -100.0 + eye[1]] } else { [150.0 + eye[0], -100.0 + eye[1]] };
            let at: [f32; 2] = [("x", 0), ("y", 1)].map(|(f, i)| (self.number(lead, f) + frame[i] * k[i].abs() / 2.0 + side[i]) as f32 + stage[i]);
            let old = self.night().focus[who].replace(at);
            for (aim, i) in [(Aim::X, 0), (Aim::Y, 1)] {
                if old.is_none_or(|o| (o[i] - at[i]).abs() > 0.5) {
                    self.shout_out(Change::Focus(who, aim, at[i]));
                }
            }
        }
    }
}

/// Os personagens que os scripts e os eventos de troca citam.
pub(super) fn people_of(input: &Input) -> BTreeMap<String, CharacterData> {
    /// Um script não tem tantos nomes assim.
    const MANY: usize = 400;
    let mut names: BTreeSet<String> = input.scripts.iter().filter(|(_, s)| names_people(s)).flat_map(|(_, s)| literals(s)).collect();
    for e in &input.chart.events {
        let (v1, v2) = crate::lua_runtime::event_values(e);
        // `Quem:texto` das legendas.
        names.extend([v1.split(':').next().unwrap_or_default().trim().to_owned(), v2.trim().to_owned()]);
    }
    let fits = |n: &String| n.len() < 48 && !n.contains(['/', ' ']) && crate::script_entry::safe_name(n);
    names.into_iter().filter(fits).take(MANY).filter_map(|n| Some((n.to_lowercase(), (input.character)(&n)?))).collect()
}

/// O que faltou e o que sai diferente, para o log.
pub(super) fn report(night: &Night, song: &str, stage: &str) -> Vec<String> {
    let mut out: Vec<String> = night.absent.iter().take(40).map(|(kind, path)| {
        format!("[nmv] WARN música=\"{song}\" cenário=\"{stage}\" falta={kind} pedido=\"{path}\" procurado=\"{}\" ação=\"fica sem ele\"", crate::assets::searched(path))
    }).collect();
    if !night.gaps.is_empty() {
        out.push(format!("[nmv] música=\"{song}\" cenário=\"{stage}\" diferente=\"{}\"", night.gaps.iter().copied().collect::<Vec<_>>().join("; ")));
    }
    out
}
