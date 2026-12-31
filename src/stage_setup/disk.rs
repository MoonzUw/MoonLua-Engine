//! A montagem com os arquivos de verdade: scripts do mod do cenário e medidas lidas do cabeçalho dos PNGs e dos atlas.

use super::{character, run, Art, Cast, CharFacts, DeathScript, Draft, IconArt, Scripts, StageSetup, PLAYER};
use crate::character::{CharacterData, RenderKind};
use crate::sparrow::SparrowAtlas;
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::rc::Rc;

struct Disk<'a> {
    directory: Option<&'a str>,
    atlases: RefCell<HashMap<PathBuf, Option<Rc<SparrowAtlas>>>>,
}

/// Largura e altura no cabeçalho de um PNG, sem decodificar a imagem.
pub(crate) fn png_size(path: &Path) -> Option<[f32; 2]> {
    let mut head = [0u8; 24];
    std::fs::File::open(path).ok()?.read_exact(&mut head).ok()?;
    if !head.starts_with(b"\x89PNG") {
        return None;
    }
    let at = |i: usize| u32::from_be_bytes([head[i], head[i + 1], head[i + 2], head[i + 3]]) as f32;
    Some([at(16), at(20)])
}

impl Disk<'_> {
    fn atlas(&self, xml: PathBuf) -> Option<Rc<SparrowAtlas>> {
        let mut all = self.atlases.borrow_mut();
        all.entry(xml).or_insert_with_key(|p| SparrowAtlas::from_file(p).ok().map(Rc::new)).clone()
    }
}

fn frame(atlas: &SparrowAtlas, prefix: Option<&str>, indices: &[u32]) -> Option<[f32; 2]> {
    let first = match prefix {
        None => Some(0),
        Some(p) if indices.is_empty() => atlas.frames_with_prefix(p).first().copied(),
        Some(p) => atlas.frames_by_indices(p, indices).first().copied(),
    };
    Some(atlas.frames.get(first?)?.logical_size().into())
}

/// O que o script de um personagem faz com a caixa dele: `(updateHitbox vazio, offset zerado a cada quadro)`.
pub fn script_quirks(script: &str) -> (bool, bool) {
    let s = crate::hx_read::Script::parse(script);
    let frozen = s.body("updateHitbox").is_some_and(|b| {
        let first = b.trim_start();
        first.is_empty() || first.starts_with("return")
    });
    let zeroed = s.body("onUpdate").is_some_and(|b| ["x", "y"].iter().all(|a| b.contains(&format!("this.offset.{a} = 0;"))));
    (frozen, zeroed)
}

impl Art for Disk<'_> {
    fn image(&self, path: &str) -> Option<[f32; 2]> {
        png_size(&crate::stage::find_layer_image(path, self.directory)?)
    }

    fn sheet(&self, path: &str, prefix: Option<&str>) -> Option<[f32; 2]> {
        let xml = crate::stage::find_layer_image(path, self.directory)?.with_extension("xml");
        frame(&*self.atlas(xml)?, prefix, &[])
    }

    fn frames(&self, path: &str, prefix: &str) -> usize {
        let xml = crate::stage::find_layer_image(path, self.directory).map(|p| p.with_extension("xml"));
        xml.and_then(|x| self.atlas(x)).map_or(0, |a| a.frames_with_prefix(prefix).len())
    }

    fn pose(&self, character: &str, anim: &str) -> Option<(usize, f32, bool)> {
        let d = CharacterData::find_json(character).filter(|d| d.render == RenderKind::Sparrow)?;
        let a = d.animations.iter().rfind(|a| a.anim == anim)?;
        let sheets = a.sheet.clone().into_iter().chain(d.sheets());
        let frames = sheets.filter_map(|s| self.atlas(crate::assets::find_sparrow(&s).1?)).find_map(|t| {
            let n = if a.indices.is_empty() { t.frames_with_prefix(&a.name).len() } else { a.indices.len() };
            (n > 0).then_some(n)
        })?;
        Some((frames, a.fps, a.looped))
    }

    fn script(&self, character: &str) -> Option<String> {
        crate::script_entry::character_script(character)
    }

    fn video(&self, name: &str) -> Option<(PathBuf, [f32; 2])> {
        let file = crate::video::find_video(name)?;
        let size = crate::video::frame_size(&file).unwrap_or([1280.0, 720.0]);
        Some((file, size))
    }

    fn video_ms(&self, file: &Path) -> Option<f64> {
        crate::video::length_ms(file)
    }

    fn character(&self, id: &str) -> Option<CharFacts> {
        let d = CharacterData::find_json(id).filter(|d| d.vslice && d.render == RenderKind::Sparrow)?;
        let atlas = self.atlas(crate::assets::find_sparrow(d.sheets().first()?).1?)?;
        let start = d.starting_animation.as_deref().into_iter().chain(["idle", "danceRight", "danceLeft"]);
        let idle = start.filter_map(|n| d.animations.iter().rfind(|a| a.anim == n)).find_map(|a| frame(&atlas, Some(&a.name), &a.indices));
        let sheet_frame = frame(&atlas, None, &[])?;
        let (frozen_hitbox, zero_offset) = crate::script_entry::character_script(id).map_or((false, false), |s| script_quirks(&s));
        Some(CharFacts {
            scale: d.scale,
            offsets: d.global_offset,
            camera: d.camera_position,
            sheet_frame,
            idle_frame: idle.unwrap_or(sheet_frame),
            frozen_hitbox,
            zero_offset,
        })
    }
}

/// Medidas das imagens dos mods, para quem monta cenários por outro caminho.
pub fn disk_art() -> impl Art {
    Disk { directory: None, atlases: RefCell::default() }
}

/// [`run`] com os arquivos do mod em que o script do cenário está.
pub fn for_stage(draft: &Draft, cast: &Cast, directory: Option<&str>) -> Option<StageSetup> {
    let stage = crate::script_entry::stage_script(draft.name)?;
    let song = crate::script_entry::song_script_for(&cast.song, Some(&cast.variation));
    let modules = crate::script_entry::camera_modules(draft.name);
    let scripts = Scripts { stage: &stage, song: song.as_deref(), modules, library: crate::script_entry::loose_scripts(draft.name) };
    super::with_deep_stack(|| run(&scripts, draft, cast, &Disk { directory, atlases: RefCell::default() }))
}

/// O ícone que o script do personagem monta. `None` = ele usa o comum.
pub fn icon_of(name: &str, player: bool) -> Option<IconArt> {
    let script = crate::script_entry::character_script(name)?;
    super::with_deep_stack(|| character::icon(&script, player, &Disk { directory: None, atlases: RefCell::default() }))
}

/// [`super::note_script`] com os arquivos do jogo.
pub fn note_script_on_disk(src: &str, kind: &str) -> Option<super::NoteScript> {
    super::with_deep_stack(|| super::note_script(src, kind, &Disk { directory: None, atlases: RefCell::default() }))
}

/// O que o `playAnimation` do script do personagem troca, antes de a música mexer em alguma coisa.
pub fn voice_named(name: &str, player: bool) -> super::Voice {
    let Some(script) = crate::script_entry::character_script(name) else { return Default::default() };
    super::with_deep_stack(|| Some(super::voice(&script, name, player, &Disk { directory: None, atlases: RefCell::default() }))).unwrap_or_default()
}

/// A tela de título do primeiro mod ativo que tem uma.
pub fn title_of_mods() -> Option<super::TitleScreen> {
    let mods = crate::script_entry::modules_by_mod("TitleState");
    mods.iter().find_map(|scripts| super::with_deep_stack(|| super::title(scripts, &Disk { directory: None, atlases: RefCell::default() })))
}

/// O que os scripts pedem para o Game Over do jogador de `cast` neste cenário.
pub fn death_of(stage: &str, cast: &Cast) -> DeathScript {
    const MARK: &str = "GameOverSubState";
    let player = cast.names[PLAYER].as_deref().unwrap_or_default();
    let own = crate::script_entry::character_script(player).filter(|s| s.contains(MARK) || s.contains("getDeathCameraOffsets"));
    let song = crate::script_entry::song_script_for(&cast.song, Some(&cast.variation));
    let mut others = crate::script_entry::mod_modules(stage, player, MARK);
    others.extend([crate::script_entry::stage_script(stage), song].into_iter().flatten().filter(|s| s.contains(MARK)));
    if own.is_none() && others.is_empty() {
        return DeathScript::default();
    }
    let disk = || Disk { directory: None, atlases: RefCell::default() };
    super::with_deep_stack(|| Some(character::death(own.as_deref(), &others, stage, cast, &disk()))).unwrap_or_default()
}
