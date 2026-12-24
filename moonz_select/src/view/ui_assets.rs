//! Assets compartilhados das duas telas. Tudo com fallback: se um sprite faltar,
//! `SpriteRef::missing == true` e a view desenha texto/forma no lugar.
//!
//! Nomes lógicos e prefixos conferidos com o pacote oficial do V-Slice (`funkin.assets`,
//! `preload/images/...`). Como o VFS faz overlay, um mod substitui qualquer um destes
//! simplesmente usando o mesmo caminho lógico. Pastas `Animation.json` (Adobe Animate)
//! são resolvidas pelo VFS da engine.

use crate::assets::{AssetBank, DigitSet, SpriteRef};
use crate::engine::Vfs;
use crate::ids::{AnimId, FontId};
use crate::state::data::Rank;

pub struct UiAssets {
    pub font: FontId,
    pub font_bold: FontId,
    /// `true` = `fonts/vcr` não existe em nenhuma raiz; `font`/`font_bold` = fonte embutida.
    pub font_fallback: bool,
    // ---- Character Select ----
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
}

impl UiAssets {
    pub fn load(bank: &mut AssetBank, vfs: &mut dyn Vfs) -> Self {
        // `assets/fonts/vcr.ttf` (Paths.font("vcr.ttf") no V-Slice). Sem ela: fonte embutida.
        let before = bank.fallbacks_used();
        let font = bank.font(vfs, &["fonts/vcr"]);
        let font_fallback = bank.fallbacks_used() != before;
        // Mesma fonte: o VFS deduplica (ou devolve a embutida de novo).
        let font_bold = if font_fallback { font } else { bank.font(vfs, &["fonts/vcr"]) };
        let s = |bank: &mut AssetBank, vfs: &mut dyn Vfs, path: &str, prefix: &str, nat: [f32; 2]| {
            bank.sprite(vfs, &[(path, prefix)], nat)
        };
        // `freeplay/rankbadges.xml`: frames `LOSS rank0000`, ..., `PERFECT rank0000`, `PERFECT rank GOLD0000`.
        // O `0` final separa `PERFECT rank` de `PERFECT rank GOLD`. Ordem = `Rank`.
        let rank_prefixes = ["LOSS rank0", "GOOD rank0", "GREAT rank0", "EXCELLENT rank0", "PERFECT rank0", "PERFECT rank GOLD"];
        let ranks = std::array::from_fn(|i| s(bank, vfs, "freeplay/rankbadges", rank_prefixes[i], [60.0, 60.0]));
        let cs_locked_portrait = bank.try_anim(vfs, &[("charSelect/lockedChill", "idle")]);
        let cs_locked_deny = cs_locked_portrait.and_then(|_| bank.try_anim(vfs, &[("charSelect/lockedChill", "cannot select Label")]));
        let new_badge_anim = bank.try_anim(vfs, &[("freeplay/freeplayCapsule/new", "NEW notif")]);
        let cs_backing_anim = bank.try_anim(vfs, &[("charSelect/dipshitBacking", "CHOOSE horizontal offset instance 1")]);
        let cs_blur_anim = bank.try_anim(vfs, &[("charSelect/dipshitBlur", "CHOOSE vertical offset instance 1")]);
        Self {
            font,
            font_bold,
            font_fallback,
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
            cs_bar: s(bank, vfs, "charSelect/barThing", "", [512.0, 80.0]),
            cs_cursor: s(bank, vfs, "charSelect/charSelector", "", [100.0, 100.0]),
            cs_cursor_confirm: bank.anim(vfs, &[("charSelect/charSelectorConfirm", "cursor ACCEPTED instance 1")], [100.0, 100.0]),
            cs_cursor_denied: bank.anim(vfs, &[("charSelect/charSelectorDenied", "cursor DENIED instance 1")], [100.0, 100.0]),
            // Atlas do Animate `charSelect/lock/` (rótulos `idle`, `selected`, `clicked`, `unlock`).
            cs_lock: bank.anim(vfs, &[("charSelect/lock", "idle")], [32.0, 32.0]),
            bpm_label: s(bank, vfs, "freeplay/freeplayCapsule/bpmtext", "", [60.0, 20.0]),
            diff_label: s(bank, vfs, "freeplay/freeplayCapsule/difficultytext", "", [90.0, 20.0]),
            new_badge: s(bank, vfs, "freeplay/freeplayCapsule/new", "NEW notif", [70.0, 30.0]),
            heart: s(bank, vfs, "freeplay/favHeart", "favorite heart", [50.0, 50.0]),
            // Atlas do Animate `freeplay/freeplayStars/` (linha do tempo principal, 1º quadro).
            star: s(bank, vfs, "freeplay/freeplayStars", "", [22.0, 22.0]),
            arrow: s(bank, vfs, "freeplay/freeplaySelector/freeplaySelector", "arrow pointer loop", [40.0, 40.0]),
            clear_box: s(bank, vfs, "freeplay/clearBox", "", [100.0, 60.0]),
            highscore: s(bank, vfs, "freeplay/highscore", "highscore small instance 1", [100.0, 30.0]),
            ranks,
            big_digits: bank.digits(vfs, "freeplay/freeplayCapsule/bignumbers", [26.0, 38.0]),
            small_digits: bank.digits(vfs, "freeplay/freeplayCapsule/smallnumbers", [10.0, 14.0]),
        }
    }
}
