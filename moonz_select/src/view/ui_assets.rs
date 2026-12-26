//! Assets compartilhados das duas telas. Tudo com fallback: se um sprite faltar,
//! `SpriteRef::missing == true` e a view desenha texto/forma no lugar.
//!
//! Nomes lógicos e prefixos conferidos com o pacote oficial do V-Slice (`funkin.assets`,
//! `preload/images/...`). Como o VFS faz overlay, um mod substitui qualquer um destes
//! simplesmente usando o mesmo caminho lógico. Pastas `Animation.json` (Adobe Animate)
//! são resolvidas pelo VFS da engine.

use crate::assets::{AssetBank, DigitSet, SpriteRef};
use crate::engine::{Rig, RigMark, SpriteFrame, Vfs};
use crate::ids::{AnimId, FontId};
use crate::state::data::Rank;

/// Prefixos dos algarismos nos atlas de texto (`fonts/*.xml`).
const DIGIT_NAMES: [&str; 10] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];

pub struct UiAssets {
    pub font: FontId,
    pub font_bold: FontId,
    /// `true` = `fonts/vcr` não existe em nenhuma raiz; `font`/`font_bold` = fonte embutida.
    pub font_fallback: bool,
    /// `5by7`, `5by7_b` e `YoureGone-Regular` (sem elas, a VCR). O `bool` diz se a baixa é a de verdade: a linha de base muda.
    pub title: FontId,
    pub title_bold: FontId,
    pub title_real: bool,
    pub week: FontId,
    pub week_real: bool,
    // ---- Character Select ----
    pub cs_crowd: Option<Rig>,
    pub cs_stage: Option<Rig>,
    pub cs_speakers: Option<Rig>,
    pub cs_bar_rig: Option<Rig>,
    /// Cadeado da grade: a camada `color` sai marcada para receber a cor da célula.
    pub cs_lock_rig: Option<Rig>,
    pub cs_locked_rig: Option<Rig>,
    pub cs_locked_tag: Option<SpriteFrame>,
    pub cs_bg: SpriteRef,
    pub cs_curtains: SpriteRef,
    pub cs_light: SpriteRef,
    pub cs_fg_blur: SpriteRef,
    pub cs_title: SpriteRef,
    pub cs_backing: SpriteRef,
    pub cs_blur: SpriteRef,
    /// Loops do V-Slice: `dipshitBacking.xml` (`CHOOSE horizontal offset instance 1`) e
    /// `dipshitBlur.xml` (`CHOOSE vertical offset instance 1`). `None` = sem XML: a view usa
    /// o sprite estático (`cs_backing`/`cs_blur`) ou o retângulo substituto.
    pub cs_backing_anim: Option<AnimId>,
    pub cs_blur_anim: Option<AnimId>,
    pub cs_bar: SpriteRef,
    pub cs_cursor: SpriteRef,
    pub cs_cursor_confirm: AnimId,
    pub cs_cursor_denied: AnimId,
    pub cs_lock: AnimId,
    /// Retrato dos slots trancados: atlas `charSelect/lockedChill/` (rótulos `idle` e
    /// `cannot select Label`). `None` = sem atlas: a view amplia o cadeado da grade.
    pub cs_locked_portrait: Option<AnimId>,
    pub cs_locked_deny: Option<AnimId>,
    // ---- Freeplay ----
    pub bpm_label: SpriteRef,
    pub diff_label: SpriteRef,
    pub new_badge: SpriteRef,
    /// Loop `NEW notif` (45 quadros em `new.xml`); `None` = quadro estático de `new_badge`.
    pub new_badge_anim: Option<AnimId>,
    pub heart: SpriteRef,
    pub star: SpriteRef,
    pub arrow: SpriteRef,
    pub clear_box: SpriteRef,
    pub highscore: SpriteRef,
    pub ranks: [SpriteRef; Rank::COUNT],
    pub big_digits: DigitSet,
    pub small_digits: DigitSet,
    pub pink_back: Option<SpriteFrame>,
    pub card_glow: Option<SpriteFrame>,
    pub confirm_glow: Option<SpriteFrame>,
    pub confirm_glow2: Option<SpriteFrame>,
    pub glowing_text: Option<SpriteFrame>,
    pub backing_text: Option<Rig>,
    pub stars_rig: Option<Rig>,
    pub flame: Option<AnimId>,
    pub album_rig: Option<Rig>,
    /// Letras do filtro (`freeplay/sortedLetters`), uma animação por entrada de `FILTER_LABELS`.
    pub letters: Option<Rig>,
    pub mini_arrow: Option<SpriteFrame>,
    pub dot: Option<SpriteFrame>,
    /// Quadros `0`..`9` de `fonts/freeplay-clear`.
    pub clear_digits: Option<[SpriteFrame; 10]>,
    pub numbers: DigitSet,
}

/// Símbolos de `freeplay/sortedLetters` na ordem de `FILTER_LABELS`.
pub const LETTER_ANIMS: [&str; 12] = [
    "fav move", "ALL move", "AB move", "CD move", "EH move", "IL move", "MN move", "OR move", "S move", "T move", "UZ move", "# move",
];
/// Símbolo da capa em `freeplay/albumRoll/freeplayAlbum`.
pub const ALBUM_ART: &str = "album art placeholder";

impl UiAssets {
    pub fn load(bank: &mut AssetBank, vfs: &mut dyn Vfs) -> Self {
        // `assets/fonts/vcr.ttf` (Paths.font("vcr.ttf") no V-Slice). Sem ela: fonte embutida.
        let before = bank.fallbacks_used();
        let font = bank.font(vfs, &["fonts/vcr"]);
        let font_fallback = bank.fallbacks_used() != before;
        // Mesma fonte: o VFS deduplica (ou devolve a embutida de novo).
        let font_bold = if font_fallback { font } else { bank.font(vfs, &["fonts/vcr"]) };
        let title = bank.try_font(vfs, "fonts/5by7");
        let title_bold = bank.try_font(vfs, "fonts/5by7_b").or(title);
        let week = bank.try_font(vfs, "fonts/YoureGone-Regular");
        let all = |bank: &mut AssetBank, vfs: &mut dyn Vfs, p: &str| bank.rig(vfs, p, &[""], RigMark::None);
        let cs_locked_rig = bank
            .rig(vfs, "charSelect/lockedChill", &["idle", "slidein", "slideout", "cannot select Label"], RigMark::None)
            .filter(|r| r.anim("idle").is_some());
        let cs_lock_rig = bank.rig(vfs, "charSelect/lock", &["idle", "selected", "clicked"], RigMark::WhiteLayer("color"));
        let stars_rig = all(bank, vfs, "freeplay/freeplayStars");
        let cs_bar_rig = all(bank, vfs, "charSelect/barThing");
        let clear = DIGIT_NAMES.iter().map(|d| {
            let a = bank.try_anim(vfs, &[("fonts/freeplay-clear", d)])?;
            bank.frames(a).first().copied()
        });
        let clear_digits = clear.collect::<Option<Vec<_>>>().and_then(|v| v.try_into().ok());
        let s = |bank: &mut AssetBank, vfs: &mut dyn Vfs, path: &str, prefix: &str, nat: [f32; 2]| {
            bank.sprite(vfs, &[(path, prefix)], nat)
        };
        // `freeplay/rankbadges.xml`: frames `LOSS rank0000`, ..., `PERFECT rank0000`, `PERFECT rank GOLD0000`.
        // O `0` final separa `PERFECT rank` de `PERFECT rank GOLD`. Ordem = `Rank`.
        let rank_prefixes = ["LOSS rank0", "GOOD rank0", "GREAT rank0", "EXCELLENT rank0", "PERFECT rank0", "PERFECT rank GOLD"];
        let ranks = std::array::from_fn(|i| s(bank, vfs, "freeplay/rankbadges", rank_prefixes[i], [60.0, 60.0]));
        let cs_locked_portrait = if cs_locked_rig.is_some() { None } else { bank.try_anim(vfs, &[("charSelect/lockedChill", "idle")]) };
        let cs_locked_deny = cs_locked_portrait.and_then(|_| bank.try_anim(vfs, &[("charSelect/lockedChill", "cannot select Label")]));
        let new_badge_anim = bank.try_anim(vfs, &[("freeplay/freeplayCapsule/new", "NEW notif")]);
        let cs_backing_anim = bank.try_anim(vfs, &[("charSelect/dipshitBacking", "CHOOSE horizontal offset instance 1")]);
        let cs_blur_anim = bank.try_anim(vfs, &[("charSelect/dipshitBlur", "CHOOSE vertical offset instance 1")]);
        Self {
            font,
            font_bold,
            font_fallback,
            title: title.unwrap_or(font_bold),
            title_bold: title_bold.unwrap_or(font_bold),
            title_real: title.is_some(),
            week: week.unwrap_or(font),
            week_real: week.is_some(),
            cs_crowd: all(bank, vfs, "charSelect/crowd"),
            cs_stage: all(bank, vfs, "charSelect/charSelectStage"),
            cs_speakers: all(bank, vfs, "charSelect/charSelectSpeakers"),
            cs_locked_tag: bank.image(vfs, "charSelect/lockedNametag"),
            pink_back: bank.image(vfs, "freeplay/pinkBack"),
            card_glow: bank.image(vfs, "freeplay/cardGlow"),
            confirm_glow: bank.image(vfs, "freeplay/confirmGlow"),
            confirm_glow2: bank.image(vfs, "freeplay/confirmGlow2"),
            glowing_text: bank.image(vfs, "freeplay/glowingText"),
            backing_text: all(bank, vfs, "freeplay/backing-text-yeah"),
            flame: bank.try_anim(vfs, &[("freeplay/freeplayFlame", "fire loop full instance 1")]),
            album_rig: bank.rig(vfs, "freeplay/albumRoll/freeplayAlbum", &["intro", "switch", "idle"], RigMark::Symbol(ALBUM_ART)),
            letters: bank.rig(vfs, "freeplay/sortedLetters", &LETTER_ANIMS, RigMark::None).filter(|r| r.anims.len() == LETTER_ANIMS.len()),
            mini_arrow: bank.image(vfs, "freeplay/miniArrow"),
            dot: bank.image(vfs, "freeplay/seperator"),
            clear_digits,
            numbers: bank.digits(vfs, "digital_numbers", [139.0, 197.0]),
            cs_backing_anim,
            cs_blur_anim,
            cs_locked_portrait,
            cs_locked_deny,
            new_badge_anim,
            cs_bg: s(bank, vfs, "charSelect/charSelectBG", "", [1280.0, 720.0]),
            cs_curtains: s(bank, vfs, "charSelect/curtains", "", [1280.0, 720.0]),
            cs_light: s(bank, vfs, "charSelect/charLight", "", [300.0, 400.0]),
            cs_fg_blur: s(bank, vfs, "charSelect/foregroundBlur", "", [1280.0, 300.0]),
            cs_title: s(bank, vfs, "charSelect/chooseDipshit", "", [420.0, 90.0]),
            cs_backing: s(bank, vfs, "charSelect/dipshitBacking", "", [440.0, 120.0]),
            cs_blur: s(bank, vfs, "charSelect/dipshitBlur", "", [440.0, 140.0]),
            // Atlas do Animate `charSelect/barThing/` (linha do tempo principal, 1º quadro).
            cs_bar: if cs_bar_rig.is_some() { SpriteRef::NONE } else { s(bank, vfs, "charSelect/barThing", "", [512.0, 80.0]) },
            cs_cursor: s(bank, vfs, "charSelect/charSelector", "", [100.0, 100.0]),
            cs_cursor_confirm: bank.anim(vfs, &[("charSelect/charSelectorConfirm", "cursor ACCEPTED instance 1")], [100.0, 100.0]),
            cs_cursor_denied: bank.anim(vfs, &[("charSelect/charSelectorDenied", "cursor DENIED instance 1")], [100.0, 100.0]),
            // Atlas do Animate `charSelect/lock/` (rótulos `idle`, `selected`, `clicked`, `unlock`).
            cs_lock: if cs_lock_rig.is_some() { AnimId::NONE } else { bank.anim(vfs, &[("charSelect/lock", "idle")], [32.0, 32.0]) },
            cs_bar_rig,
            cs_lock_rig,
            cs_locked_rig,
            bpm_label: s(bank, vfs, "freeplay/freeplayCapsule/bpmtext", "", [60.0, 20.0]),
            diff_label: s(bank, vfs, "freeplay/freeplayCapsule/difficultytext", "", [90.0, 20.0]),
            new_badge: s(bank, vfs, "freeplay/freeplayCapsule/new", "NEW notif", [70.0, 30.0]),
            heart: s(bank, vfs, "freeplay/favHeart", "favorite heart", [50.0, 50.0]),
            // Atlas do Animate `freeplay/freeplayStars/` (linha do tempo principal, 1º quadro).
            star: if stars_rig.is_some() { SpriteRef::NONE } else { s(bank, vfs, "freeplay/freeplayStars", "", [22.0, 22.0]) },
            stars_rig,
            arrow: s(bank, vfs, "freeplay/freeplaySelector/freeplaySelector", "arrow pointer loop", [40.0, 40.0]),
            clear_box: s(bank, vfs, "freeplay/clearBox", "", [100.0, 60.0]),
            highscore: s(bank, vfs, "freeplay/highscore", "highscore small instance 1", [100.0, 30.0]),
            ranks,
            big_digits: bank.digits(vfs, "freeplay/freeplayCapsule/bignumbers", [26.0, 38.0]),
            small_digits: bank.digits(vfs, "freeplay/freeplayCapsule/smallnumbers", [10.0, 14.0]),
        }
    }
}
