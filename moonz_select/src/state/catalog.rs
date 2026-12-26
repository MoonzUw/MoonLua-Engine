//! Construção do `Catalog` a partir de especificações com strings.
//! Roda **só em load**: aqui as strings viram IDs `u32` e os assets viram handles,
//! sempre com fallback (mod → padrão → placeholder). Nada aqui entra em panic.

use crate::assets::AssetBank;
use crate::engine::{RigMark, Vfs};
use crate::ids::*;
use crate::state::data::*;

/// Caminhos lógicos (sem extensão, relativos a `images/`) no layout oficial do V-Slice
/// (`funkin.assets`, biblioteca `preload`). O VFS aplica o overlay mod → deps → assets.
/// Só nomes que existem no pacote oficial; o que vem dos JSONs (`data/players/*.json`,
/// `data/ui/freeplay/styles/*.json`) não é deduzido aqui.
pub mod paths {
    pub const DEFAULT_KEY: &str = "bf";
    /// Ícone pixelado (Sparrow com `idle`/`confirm`): `freeplay/icons/bfpixel.{png,xml}`.
    /// É o mesmo ícone da grade do Character Select (`PixelatedIcon` no V-Slice).
    pub fn pixel_icon(k: &str) -> String { format!("freeplay/icons/{k}pixel") }
    /// Ícones pixelados de `k`, do nome inteiro ao mais genérico (`mom-car` -> `mom-car`, `mom`), como o `PixelatedIcon`
    /// do V-Slice: vale o nome mais longo que existir.
    pub fn pixel_icons(k: &str) -> Vec<String> { names(k).map(pixel_icon).collect() }
    /// Ícone da barra de vida (`icons/icon-<k>.png`, quadros lado a lado): o que os mods da Psych trazem.
    pub fn health_icons(k: &str) -> Vec<String> { names(k).map(|n| format!("icons/icon-{n}")).collect() }
    /// `k` e as versões dele sem cada `-sufixo`.
    pub fn names(k: &str) -> impl Iterator<Item = &str> {
        std::iter::successors(Some(k), |n| n.rsplit_once('-').map(|(base, _)| base).filter(|b| !b.is_empty()))
    }
    /// Ícone da grade do Character Select (= ícone pixelado).
    pub fn cs_icon(k: &str) -> String { pixel_icon(k) }
    /// Nametag: `charSelect/boyfriendNametag.png`, `charSelect/picoNametag.png`.
    /// O V-Slice troca `bf` por `boyfriend` só neste arquivo (`Nametag.hx`).
    pub fn nametag(k: &str) -> String {
        let name = if k == "bf" { "boyfriend" } else { k };
        format!("charSelect/{name}Nametag")
    }
    /// Retrato: atlas do Adobe Animate em `charSelect/<k>Chill/` (rótulos `idle`, `select`, `deselect`...).
    pub fn portrait(k: &str) -> String { format!("charSelect/{k}Chill") }
    /// Rótulo de dificuldade: `freeplay/freeplayeasy.png`, `freeplaynormal.png`, `freeplayhard.png`,
    /// `freeplayerect.png` (PNG simples) e `freeplaynightmare.{png,xml}` (Sparrow `idle`).
    pub fn diff_label(k: &str) -> String { format!("freeplay/freeplay{k}") }
    /// O mesmo rótulo nos mods da Psych: `menudifficulties/insane.png`.
    pub fn psych_diff_label(k: &str) -> String { format!("menudifficulties/{k}") }
}

/// Diferença máxima (px) entre as células assadas de `slidein` e `idle` para usar o slide-in.
pub const SLIDEIN_SIZE_TOLERANCE: f32 = 12.0;

/// Rótulos do retrato usados pela view (`<k>Chill`), na ordem do `CharSelectPlayer`.
pub const PORTRAIT_ANIMS: [&str; 7] = ["idle", "slidein", "slidein idle point", "slideout", "select", "deselect", "deselect loop start"];

pub struct StyleSpec<'a> {
    pub key: &'a str,
    pub bg: &'a str,
    pub capsule_atlas: &'a str,
    pub text_color: u32,
    pub start_delay: f32,
}

pub struct SkinSpec<'a> {
    pub name: &'a str,
    /// Chave do estilo registrado; vazio = padrão.
    pub style: &'a str,
    /// Sufixo do retrato (ex.: "Erect" → `charSelect/bfErectChill`); vazio = base.
    pub portrait_suffix: &'a str,
}

pub struct CharSpec<'a> {
    pub key: &'a str,
    pub name: &'a str,
    pub unlock: Unlock,
    pub grid_slot: u8,
    /// Chaves de outros personagens cujas músicas ele também joga (ele mesmo é implícito).
    pub plays: &'a [&'a str],
    pub show_unowned: bool,
    /// Atlas do DJ do Freeplay (`freeplayDJ.assetPath` do `data/players/<k>.json`,
    /// ex.: `freeplay/freeplay-boyfriend`). Vazio = sem DJ (a view desenha o substituto).
    pub dj_asset: &'a str,
    /// Atlas da GF do Character Select (`charSelect.gf.assetPath`, ex.: `charSelect/gfChill`).
    /// Vazio = sem GF (nada é desenhado; sem caminho deduzido).
    pub gf_asset: &'a str,
    /// Pode ser vazio (cria 1 skin padrão).
    pub skins: &'a [SkinSpec<'a>],
}

pub struct PreviewSpecStr<'a> {
    pub sound: &'a str,
    pub start_ms: u32,
    pub end_ms: u32,
}

pub struct EntrySpec<'a> {
    pub variation: &'a str,
    pub diff: &'a str,
    pub stars: u8,
    pub bpm: f32,
    /// Chaves de personagens que jogam esta entrada (já registrados). Vazio = todos.
    pub players: &'a [&'a str],
    pub preview: Option<PreviewSpecStr<'a>>,
}

pub struct SongSpec<'a> {
    pub key: &'a str,
    pub title: &'a str,
    pub week_label: &'a str,
    /// Chave do oponente para o ícone pixel (ex.: "dad").
    pub icon_key: &'a str,
    pub is_new: bool,
    pub entries: &'a [EntrySpec<'a>],
}

#[derive(Debug, PartialEq, Eq)]
pub enum BuildError {
    TooManyCharacters,
    DuplicateKey,
}

#[derive(Default)]
pub struct CatalogBuilder {
    cat: Option<Catalog>,
    chars: Interner,
    styles: Interner,
    diffs: Interner,
    vars: Interner,
    songs: Interner,
    pending_plays: Vec<Vec<Box<str>>>,
}

impl CatalogBuilder {
    pub fn new() -> Self {
        Self { cat: Some(Catalog::empty()), ..Default::default() }
    }

    fn cat(&mut self) -> &mut Catalog {
        self.cat.get_or_insert_with(Catalog::empty)
    }

    pub fn style(&mut self, bank: &mut AssetBank, vfs: &mut dyn Vfs, s: &StyleSpec) -> StyleId {
        if let Some(id) = self.styles.get(s.key) {
            return StyleId(id);
        }
        let id = self.styles.intern(s.key);
        let bg = bank.sprite(vfs, &[(s.bg, ""), ("freeplay/freeplayBGweek1-bf", "")], [1280.0, 720.0]).frame;
        let sel = bank
            .sprite(
                vfs,
                &[(s.capsule_atlas, "mp3 capsule w backing0"), ("freeplay/freeplayCapsule/capsule/freeplayCapsule", "mp3 capsule w backing0")],
                [612.0, 132.0],
            )
            .frame;
        let unsel = bank
            .sprite(
                vfs,
                &[
                    (s.capsule_atlas, "mp3 capsule w backing NOT SELECTED"),
                    ("freeplay/freeplayCapsule/capsule/freeplayCapsule", "mp3 capsule w backing NOT SELECTED"),
                ],
                [612.0, 132.0],
            )
            .frame;
        self.cat().styles.push(StyleDef {
            bg,
            capsule_selected: sel,
            capsule_unselected: unsel,
            text_color: s.text_color,
            start_delay: s.start_delay,
            numbers: None,
            selector: None,
        });
        StyleId(id)
    }

    pub fn difficulty(&mut self, bank: &mut AssetBank, vfs: &mut dyn Vfs, key: &str) -> DiffId {
        if let Some(id) = self.diffs.get(key) {
            return DiffId(id);
        }
        let id = self.diffs.intern(key);
        let p = paths::diff_label(key);
        let anim = bank.anim(vfs, &[(&p, ""), (&paths::psych_diff_label(key), "")], [220.0, 60.0]);
        let c = self.cat();
        c.diff_names.push(key.into());
        c.diff_sprites.push(anim);
        DiffId(id)
    }

    fn variation(&mut self, key: &str) -> VariationId {
        let before = self.vars.len();
        let id = self.vars.intern(key);
        if self.vars.len() != before {
            self.cat().variation_names.push(key.into());
        }
        VariationId(id)
    }

    pub fn character(&mut self, bank: &mut AssetBank, vfs: &mut dyn Vfs, s: &CharSpec) -> Result<CharId, BuildError> {
        if self.chars.get(s.key).is_some() {
            return Err(BuildError::DuplicateKey);
        }
        if self.chars.len() >= MAX_CHARS {
            return Err(BuildError::TooManyCharacters);
        }
        let id = CharId(self.chars.intern(s.key));
        let k = s.key;
        let d = paths::DEFAULT_KEY;
        let mut icons = paths::pixel_icons(k);
        icons.push(paths::cs_icon(d));
        let icon_of = |label| icons.iter().map(|p| (p.as_str(), label)).collect::<Vec<(&str, &str)>>();
        let icon_idle = bank.anim(vfs, &icon_of("idle"), [32.0, 32.0]);
        let icon_confirm = bank.anim(vfs, &icon_of("confirm"), [32.0, 32.0]);
        let nametag = bank
            .sprite(vfs, &[(&paths::nametag(k), ""), (&paths::nametag(d), "")], [300.0, 80.0])
            .frame;
        // Do personagem ou, sem retrato nenhum, do `bf`. Atlas do Animate vai por pedaços; Sparrow, por quadros.
        let own = |name: &str| paths::portrait(name);
        let portrait_rig = bank.rig(vfs, &own(k), &PORTRAIT_ANIMS, RigMark::None).filter(|r| r.anim("idle").is_some());
        let drawn = |bank: &mut AssetBank, vfs: &mut dyn Vfs| bank.try_anim(vfs, &[(&own(k), "idle")]).is_some();
        let portrait_rig = match portrait_rig {
            None if !drawn(bank, vfs) => bank.rig(vfs, &own(d), &PORTRAIT_ANIMS, RigMark::None).filter(|r| r.anim("idle").is_some()),
            r => r,
        };
        let has_rig = portrait_rig.is_some();
        let mut portrait = |bank: &mut AssetBank, label: &str| {
            if has_rig { AnimId::NONE } else { bank.anim(vfs, &[(&own(k), label), (&own(d), label)], [400.0, 500.0]) }
        };
        let portrait_idle = portrait(bank, "idle");
        let portrait_select = portrait(bank, "select");
        let portrait_deselect = portrait(bank, "deselect");
        // Só o atlas do próprio personagem: o slide-in do `bf` num retrato de outro ficaria errado.
        // O VFS assa cada rótulo numa célula própria, sem a origem da timeline; só dá para
        // trocar `slidein` → `idle` sem salto se as células tiverem o mesmo tamanho (no
        // pacote oficial: bf 787×407 vs 318×405 → não; cai no deslize + fade da view).
        let slidein = if has_rig { None } else { bank.try_anim(vfs, &[(&paths::portrait(k), "slidein")]) };
        let portrait_slidein = slidein.filter(|&a| {
            let full = |id| bank.frames(id).first().map(|f| f.full);
            match (full(a), full(portrait_idle)) {
                (Some(s), Some(i)) => (s[0] - i[0]).abs() <= SLIDEIN_SIZE_TOLERANCE && (s[1] - i[1]).abs() <= SLIDEIN_SIZE_TOLERANCE,
                _ => false,
            }
        });
        let gf_rig = if s.gf_asset.is_empty() { None } else { bank.rig(vfs, s.gf_asset, &["idle", "confirm", "deselect"], RigMark::None) };
        let gf_rig = gf_rig.filter(|r| r.anim("idle").is_some());
        let gf = if s.gf_asset.is_empty() || gf_rig.is_some() {
            None
        } else {
            bank.try_anim(vfs, &[(s.gf_asset, "idle")]).map(|idle| GfAnims {
                idle,
                confirm: bank.try_anim(vfs, &[(s.gf_asset, "confirm")]).unwrap_or(idle),
                deselect: bank.try_anim(vfs, &[(s.gf_asset, "deselect")]).unwrap_or(idle),
            })
        };
        // Rótulo `Idle` no Animate; `AnimateAtlas::find` aceita sem diferenciar maiúsculas.
        let dj_candidates: &[(&str, &str)] = if s.dj_asset.is_empty() { &[] } else { &[(s.dj_asset, "Idle")] };
        let dj_idle = if s.dj_asset.is_empty() { AnimId::NONE } else { bank.anim(vfs, dj_candidates, [400.0, 500.0]) };
        let icon_white = bank.frames(icon_idle).first().map(|f| f.tex).and_then(|t| bank.white(vfs, t));

        let default_style = StyleId(0);
        let mut skins: Vec<SkinDef> = Vec::with_capacity(s.skins.len().max(1));
        if s.skins.is_empty() {
            skins.push(SkinDef { name: "default".into(), style: default_style, portrait_idle });
        }
        for sk in s.skins {
            let style = if sk.style.is_empty() { default_style } else { self.styles.get(sk.style).map_or(default_style, StyleId) };
            let portrait = if sk.portrait_suffix.is_empty() || has_rig {
                portrait_idle
            } else {
                let p = paths::portrait(&format!("{k}{}", sk.portrait_suffix));
                bank.anim(vfs, &[(&p, "idle"), (&paths::portrait(k), "idle")], [400.0, 500.0])
            };
            skins.push(SkinDef { name: sk.name.into(), style, portrait_idle: portrait });
        }

        self.pending_plays.push(s.plays.iter().map(|&p| Box::from(p)).collect());
        let slot = s.grid_slot as usize;
        let cat = self.cat();
        cat.chars.push(CharacterDef {
            id,
            key: k.into(),
            name: s.name.into(),
            unlock: s.unlock,
            grid_slot: s.grid_slot.min(GRID_SLOTS as u8 - 1),
            icon_idle,
            icon_confirm,
            nametag,
            portrait_idle,
            portrait_select,
            portrait_deselect,
            portrait_slidein,
            gf,
            dj_idle,
            portrait_rig,
            gf_rig,
            dj: None,
            card: CardDef::default(),
            icon_white,
            owned_mask: 1u64 << id.0,
            show_unowned: s.show_unowned,
            skins: skins.into_boxed_slice(),
        });
        // Slot ocupado ou inválido: o personagem existe, mas não aparece na grade (sem panic).
        if slot < GRID_SLOTS && cat.grid[slot].is_none() {
            cat.grid[slot] = id;
        }
        Ok(id)
    }

    /// Registre **todos os personagens antes das músicas** (máscaras de jogadores).
    pub fn song(&mut self, bank: &mut AssetBank, vfs: &mut dyn Vfs, s: &SongSpec) -> SongId {
        if let Some(id) = self.songs.get(s.key) {
            return SongId(id);
        }
        let id = SongId(self.songs.intern(s.key));
        // Ícone pixelado do oponente -> ícone de vida dele (mods da Psych) -> o do `bf`.
        let pixel = paths::pixel_icons(s.icon_key);
        let own: Vec<(&str, &str)> = pixel.iter().map(|p| (p.as_str(), "idle")).collect();
        let health = paths::health_icons(s.icon_key);
        let icon = match bank.find_anim(vfs, &own).or_else(|| bank.first_of_strip(vfs, &health)) {
            Some(icon) => icon,
            None => bank.anim(vfs, &[(&paths::pixel_icon(paths::DEFAULT_KEY), "idle")], [32.0, 32.0]),
        };
        let all_mask = if self.chars.is_empty() { u64::MAX } else { (1u128 << self.chars.len()).wrapping_sub(1) as u64 };
        let mut entries = Vec::with_capacity(s.entries.len());
        for e in s.entries {
            let variation = self.variation(e.variation);
            let diff = self.difficulty(bank, vfs, e.diff);
            let players_mask = if e.players.is_empty() {
                all_mask
            } else {
                e.players.iter().filter_map(|p| self.chars.get(p)).fold(0u64, |m, i| m | (1u64 << i))
            };
            let preview = match &e.preview {
                Some(p) => vfs
                    .resolve_sound(p.sound)
                    .map_or(PreviewSpec::NONE, |sound| PreviewSpec { sound, start_ms: p.start_ms, end_ms: p.end_ms }),
                None => PreviewSpec::NONE,
            };
            entries.push(DiffEntry { variation, diff, stars: e.stars.min(15), bpm: e.bpm, players_mask, preview, album: NO_ALBUM });
        }
        self.cat().songs.push(SongDef {
            id,
            key: s.key.into(),
            title: s.title.into(),
            week_label: s.week_label.into(),
            icon,
            is_new: s.is_new,
            initial: initial_of(s.title),
            entries: entries.into_boxed_slice(),
        });
        id
    }

    pub fn finish(mut self) -> Catalog {
        let plays = std::mem::take(&mut self.pending_plays);
        let chars_i = std::mem::take(&mut self.chars);
        let mut cat = self.cat.take().unwrap_or_else(Catalog::empty);
        for (i, list) in plays.iter().enumerate() {
            for p in list {
                if let (Some(bit), Some(c)) = (chars_i.get(p), cat.chars.get_mut(i)) {
                    c.owned_mask |= 1u64 << bit;
                }
            }
        }
        cat
    }
}

#[cfg(test)]
mod tests {
    use super::paths;

    #[test]
    fn icon_names_get_more_generic() {
        assert_eq!(paths::pixel_icons("bf"), ["freeplay/icons/bfpixel"]);
        assert_eq!(paths::pixel_icons("a-b-c"), ["freeplay/icons/a-b-cpixel", "freeplay/icons/a-bpixel", "freeplay/icons/apixel"]);
        assert_eq!(paths::health_icons("mom-car"), ["icons/icon-mom-car", "icons/icon-mom"]);
        assert_eq!(paths::names("-x").collect::<Vec<_>>(), ["-x"]);
    }
}
