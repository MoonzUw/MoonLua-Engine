//! Geometria. Espaço lógico 1280×720 (o do V-Slice); a engine escala/letterboxa.
//!
//! `\[src\]` = copiado do V-Slice. `\[est\]` = estimativa (veja `tuning/mod.rs`).

/// Métricas da tela. `cutout_x` = `FullScreenScaleMode.gameCutoutSize.x` do V-Slice
/// (0 em 16:9; > 0 em telas ultrawide) e `notch_x` = `gameNotchSize.x`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScreenMetrics {
    pub width: f32,
    pub height: f32,
    pub cutout_x: f32,
    pub notch_x: f32,
}

impl ScreenMetrics {
    pub const HD: Self = Self { width: 1280.0, height: 720.0, cutout_x: 0.0, notch_x: 0.0 };
    /// `cutoutSize` do CharSelect. \[src\] `gameCutoutSize.x / 2`
    #[inline] pub fn cs_cutout(&self) -> f32 { self.cutout_x * 0.5 }
    /// `CUTOUT_WIDTH` do Freeplay. \[src\] `gameCutoutSize.x / 1.5`
    #[inline] pub fn fp_cutout(&self) -> f32 { self.cutout_x / 1.5 }
}

impl Default for ScreenMetrics {
    fn default() -> Self { Self::HD }
}

// ===================================================================
// Character Select
// ===================================================================
pub mod char_select {
    /// Origem da grade 3×3 (somada ao `cutoutSize`). \[src\] `grpIcons.x = cutoutSize + 450; y = 120`
    pub const GRID_X: f32 = 450.0;
    pub const GRID_Y: f32 = 120.0;
    /// Espaçamento entre ícones. \[src\] `grpXSpread = 107`, `grpYSpread = 127`
    pub const SPREAD_X: f32 = 107.0;
    pub const SPREAD_Y: f32 = 127.0;
    /// Hitbox de toque, centrada no ícone. \[est\]
    pub const HITBOX_W: f32 = 100.0;
    pub const HITBOX_H: f32 = 100.0;
    /// Quadro lógico do ícone pixel antes da escala: `freeplay/icons/<id>pixel.xml`
    /// tem `frameWidth/Height = 50`. O centro do ícone na célula é `cell + ICON_BASE/2`.
    pub const ICON_BASE: f32 = 50.0;

    /// Cursor: `charSelect/charSelector.png` (124×112). O alvo é o centro do ícone do slot
    /// ativo (mesma conta da grade), então cursor e ícone nunca se desalinham.
    /// (O V-Slice usa `cursorFactor = 110` + offsets próprios porque a grade dele é outra.)
    pub const CURSOR_W: f32 = 124.0;
    pub const CURSOR_H: f32 = 112.0;

    // Elementos de fundo. `x` é somado ao cutout. Y final = y + delta de entrada.
    pub const BG: (f32, f32) = (-153.0, -140.0); // \[src\]
    pub const CURTAINS: (f32, f32) = (-212.0, -99.0); // \[src\]
    pub const FG_BLUR: (f32, f32) = (-125.0, 170.0); // \[src\]
    pub const CHAR_LIGHT_PLAYER: (f32, f32) = (800.0, 250.0); // \[src\]
    pub const CHAR_LIGHT_GF: (f32, f32) = (180.0, 240.0); // \[src\]
    pub const DIPSHIT_BLUR: (f32, f32) = (419.0, -65.0); // \[src\]
    pub const DIPSHIT_BACKING: (f32, f32) = (423.0, -17.0); // \[src\]
    pub const CHOOSE_TITLE: (f32, f32) = (426.0, -13.0); // \[src\]
    /// Offsets iniciais Y (começam fora e sobem em `expoOut`). \[src\]
    pub const START_DY_BACKING: f32 = 210.0;
    pub const START_DY_TITLE: f32 = 200.0;
    pub const START_DY_BLUR: f32 = 220.0;
    pub const START_DY_GRID: f32 = 300.0;
    pub const START_DY_BAR: f32 = 80.0;
    pub const START_DY_NAMETAG: f32 = 200.0;
    /// Cortinas descem de cima na entrada (e voltam para cima na saída). \[est\]
    pub const START_DY_CURTAINS: f32 = -140.0;
    /// Barra inferior (`barthing`): escala X 2.5, Y +80 no início. \[src\]
    pub const BAR_SCALE_X: f32 = 2.5;
    /// Altura do `barThing` (atlas do Animate: caixa de 100 px). Desenhada em multiply
    /// (o V-Slice usa `BlendMode.MULTIPLY`), então tinge o palco em vez de cobri-lo.
    pub const BAR_H: f32 = 100.0;
    /// Retrato do personagem (preview animado) e GF; origem = `(cutout, 0)`. \[src\]
    pub const PLAYER_POS: (f32, f32) = (0.0, 0.0);
    pub const GF_POS: (f32, f32) = (0.0, 0.0);
    /// Âncora (centro) do retrato quando o atlas não traz offset próprio. \[est\]
    pub const PORTRAIT_CENTER: (f32, f32) = (900.0, 420.0);
    pub const PORTRAIT_H: f32 = 560.0; // \[est\]
    /// GF (`charSelect/gfChill`, `neneChill`): o VFS assa o atlas do Animate sem a origem da
    /// timeline, então ela é ancorada pelo centro e cabe numa caixa no canto esquerdo.
    /// Quadros assados medidos no pacote: gfChill 447×359, neneChill 558×439.
    /// Caixa `GF_MAX` com centro em `GF_CENTER` = x 10..410, base ≈ 630 (atrás da barra):
    /// fica à esquerda do cursor no slot 0 (≥ 413) e longe do retrato (≥ 740). \[est\]
    pub const GF_CENTER: (f32, f32) = (210.0, 470.0);
    pub const GF_MAX: (f32, f32) = (400.0, 400.0);
    /// Retrato de slot trancado (`charSelect/lockedChill`, quadro assado 668×423): mesmo
    /// centro do retrato, altura limitada a `LOCKED_H`. \[est\]
    pub const LOCKED_H: f32 = 440.0;
    /// Nametag: ponto médio, centrado na barra inferior. \[src\] midpoint.y += 200 na intro.
    /// \[est\] posição final e altura máxima (as artes têm 163–187 px; cabem na barra).
    pub const NAMETAG_MID: (f32, f32) = (640.0, 720.0 - BAR_H * 0.5);
    pub const NAMETAG_MAX_H: f32 = 84.0;
    pub const NAMETAG_FONT: f32 = 44.0; // \[est\]
    /// Hitbox do personagem (toque confirma). \[src\] `(w*0.65, h*0.2, 300, 500)`
    pub const CHAR_HITBOX: (f32, f32, f32, f32) = (0.65, 0.2, 300.0, 500.0);
    /// Botão voltar (mobile). \[src\] `x = width - 230`
    pub const BACK_BTN: (f32, f32, f32, f32) = (-230.0, -200.0, 200.0, 140.0);
}

// ===================================================================
// Freeplay
// ===================================================================
pub mod freeplay {
    /// Fração do `CUTOUT_WIDTH` usada nas posições. \[src\]
    pub const DJ_POS_MULTI: f32 = 0.44;
    pub const SONGS_POS_MULTI: f32 = 0.75;

    // ---------- Capsule ----------
    /// Frame do capsule (atlas `freeplayCapsule.xml`): 612×132. \[src\]
    pub const CAPSULE_W: f32 = 612.0;
    pub const CAPSULE_H: f32 = 132.0;
    /// `realScaled`. \[src\]
    pub const CAPSULE_SCALE: f32 = 0.8;
    /// `intendedX(i) = 270 + 60*sin(i)`; `intendedY(i) = i*(h*0.8 + 10) + 120`. \[src\]
    pub const CURVE_BASE_X: f32 = 270.0;
    pub const CURVE_AMPL_X: f32 = 60.0;
    pub const ROW_GAP: f32 = 10.0;
    pub const LIST_TOP_Y: f32 = 120.0;
    /// Ajustes das extremidades (capsules fora da tela). \[src\]
    pub const Y_OFFSET_ABOVE: f32 = 50.0; // capsuleIndex < 0 => `y -= +50`
    pub const Y_OFFSET_BELOW: f32 = -10.0; // capsuleIndex > 4 => `y -= -10`
    pub const Y_EXTRA_ABOVE_SELECTED: f32 = -100.0; // `index < curSelected` => `y -= 100`
    /// Capsule não-selecionado desloca 5 px; tinta cinza (grayscale 0.8 no V-Slice). \[src\]
    /// `capsule.offset.x` do Flixel (desenha em `x - offset`, ou seja, +5 px à direita).
    pub const UNSELECTED_OFFSET_X: f32 = -5.0;
    /// Substitui o shader de grayscale (caro no Android) por tint multiplicativo. \[est\]
    pub const UNSELECTED_TINT: u32 = 0xB8B8B8FF;
    pub const SELECTED_TINT: u32 = 0xFFFFFFFF;
    pub const TEXT_ALPHA_UNSELECTED: f32 = 0.6; // \[src\]
    pub const RANK_ALPHA_UNSELECTED: f32 = 0.7; // \[src\]

    // Offsets internos do capsule (relativos a `x,y` do grupo). \[src\] SongMenuItem.hx
    pub const BPM_LABEL: (f32, f32) = (144.0, 87.0);
    pub const DIFF_LABEL: (f32, f32) = (414.0, 87.0);
    pub const WEEK_LABEL: (f32, f32) = (291.0, 88.0);
    pub const NEW_BADGE: (f32, f32) = (454.0, 9.0);
    pub const LABEL_SCALE: f32 = 0.9;
    /// Dígitos grandes (rating 0..15), 2 casas: x = 466 + i*30, y = 32.
    pub const RATING_DIGITS: (f32, f32, f32) = (466.0, 32.0, 30.0);
    /// Dígitos pequenos (BPM), 3 casas: x = 185 + i*11 (186/191 conforme centena), y = 88.5.
    pub const BPM_DIGITS: (f32, f32, f32) = (185.0, 88.5, 11.0);
    pub const BPM_DIGIT_SHIFT_1XX: f32 = 186.0;
    pub const BPM_DIGIT_SHIFT_DEFAULT: f32 = 191.0;
    pub const RANK_POS: (f32, f32) = (420.0, 41.0);
    pub const PIXEL_ICON: (f32, f32) = (160.0, 35.0);
    pub const PIXEL_ICON_SIZE: f32 = 64.0; // \[est\]
    /// Quadro maior que isto é um ícone de vida (150 px), não um pixelado (32 a 100 px).
    pub const HEALTH_ICON_MIN: f32 = 120.0;
    /// Folga entre o ícone pixel e o título. \[est\]
    pub const TITLE_ICON_GAP: f32 = 8.0;
    /// O título começa depois do ícone (no V-Slice é `capsule.width * 0.26` = 159, que cai
    /// embaixo do ícone em x = 160 com este layout). As larguras de clip abaixo mantêm a
    /// borda direita original (`159 + 290 / 245 / 210`).
    pub const TITLE: (f32, f32) = (PIXEL_ICON.0 + PIXEL_ICON_SIZE + TITLE_ICON_GAP, 45.0);
    const TITLE_RIGHT_BASE: f32 = 612.0 * 0.26 + 290.0;
    const TITLE_RIGHT_ONE_BADGE: f32 = 612.0 * 0.26 + 245.0;
    const TITLE_RIGHT_TWO_BADGES: f32 = 612.0 * 0.26 + 210.0;
    pub const TITLE_FONT: f32 = 40.0 * 0.8; // \[src\] `40 * realScaled`
    pub const FAV_POS_Y: f32 = 40.0;
    pub const FAV_X_WITH_RANK: f32 = 370.0;
    pub const FAV_X_NO_RANK: f32 = 405.0;
    pub const FAV_SIZE: f32 = 50.0;
    /// Largura de recorte do título (borda direita do `checkClip` do V-Slice).
    pub const CLIP_BASE: f32 = TITLE_RIGHT_BASE - TITLE.0;
    pub const CLIP_ONE_BADGE: f32 = TITLE_RIGHT_ONE_BADGE - TITLE.0;
    pub const CLIP_TWO_BADGES: f32 = TITLE_RIGHT_TWO_BADGES - TITLE.0;

    // ---------- Painel ----------
    /// Barra preta superior (overhang): 164 px de altura, y final = -100. \[src\]
    pub const OVERHANG_H: f32 = 164.0;
    pub const OVERHANG_Y: f32 = -100.0;
    pub const TOP_LEFT_TEXT: (f32, f32) = (8.0, 8.0); // \[src\] "FREEPLAY", 48 pt
    pub const TOP_LEFT_FONT: f32 = 48.0;
    /// "highscore" sprite: `width - (notch + 420), 70`. \[src\] O quadro `highscore small`
    /// tem 289×43.
    pub const HIGHSCORE_LABEL: (f32, f32) = (420.0, 70.0);
    pub const HIGHSCORE_LABEL_H: f32 = 43.0;
    /// Score: 7 dígitos em texto **abaixo** do rótulo (o V-Slice usa o atlas `digital_numbers`
    /// em `width - (notch + 353), 60`; em texto VCR isso caía por cima do "HIGHSCORE").
    /// `x` = distância da borda direita, alinhado com o rótulo; `y` = topo. \[est\]
    pub const SCORE_POS: (f32, f32) = (HIGHSCORE_LABEL.0 - 8.0, HIGHSCORE_LABEL.1 + HIGHSCORE_LABEL_H + 4.0);
    pub const SCORE_DIGITS: usize = 7;
    pub const SCORE_FONT: f32 = 40.0; // \[est\]
    /// Caixa de clear%: `width - (notch + 115), 65`; texto em `width - (notch + 95), 87`. \[src\]
    pub const CLEAR_BOX: (f32, f32) = (115.0, 65.0);
    pub const CLEAR_TEXT: (f32, f32) = (95.0, 87.0);
    pub const CLEAR_FONT: f32 = 36.0; // \[est\]
    /// LetterSort: `(cutout*0.75 + 400, 75)`. \[src\]
    pub const LETTER_SORT: (f32, f32) = (400.0, 75.0);
    pub const LETTER_W: f32 = 52.0; // \[est\]
    pub const LETTER_FONT: f32 = 28.0; // \[est\]
    /// Seletor de dificuldade: setas em `(cutout*0.44 + 20 | +325, groupY - 10)`; grupo em y=80. \[src\]
    pub const DIFF_GROUP_Y: f32 = 80.0;
    pub const DIFF_ARROW_LEFT_X: f32 = 20.0;
    pub const DIFF_ARROW_RIGHT_X: f32 = 325.0;
    pub const DIFF_ARROW_DY: f32 = -10.0;
    pub const DIFF_SPRITE_X: f32 = 90.0; // \[src\] `x = 90 + cutout*0.44`
    pub const DIFF_STARS: (f32, f32) = (90.0, 140.0); // \[est\]
    pub const DIFF_STARS_COUNT: usize = 15;
    pub const DIFF_STAR_SIZE: f32 = 22.0; // \[est\]
    /// DJ: no V-Slice o pivô é a origem do símbolo no atlas Animate (`cutout*0.44 + 640, 366`),
    /// que não corresponde ao canto de um frame Sparrow. Aqui ancoramos pelo centro-base. \[est\]
    pub const DJ_BOTTOM_CENTER: (f32, f32) = (330.0, 720.0);
    pub const DJ_MAX_H: f32 = 560.0; // \[est\]
    /// Card traseiro rosa: largura `pinkBack.width * 0.74` define onde começa o BG. \[src\]
    pub const BACKING_START_X: f32 = 0.0; // \[est\]
    pub const BACKING_W: f32 = 640.0; // \[est\]
    /// Hitbox de toque dos capsules. \[src\] `(cutout*0.75 + 380, 150, cutout + 590, 576)`
    pub const CAPSULE_HITBOX: (f32, f32, f32, f32) = (380.0, 150.0, 590.0, 576.0);
    /// DJ hitbox (toque no DJ volta ao char select). \[src\]
    pub const DJ_HITBOX: (f32, f32, f32, f32) = (0.0, 320.0, 400.0, 400.0);
    pub const BACK_BTN: (f32, f32, f32, f32) = (-230.0, -200.0, 200.0, 140.0);

    /// Quantos slots além da tela ainda são desenhados (culling). \[est\]
    pub const CULL_MARGIN: f32 = 40.0;
}

/// Texto genérico.
pub mod text {
    /// Folga do scissor em volta da faixa de clip (px lógicos). O backend corta o texto
    /// na última letra inteira que cabe em `clip_w`; esta folga só evita que o
    /// antialias/a inclinação dessa letra seja aparado pelo scissor.
    pub const CLIP_PAD: f32 = 4.0;
}

/// Paleta fallback quando o `FreeplayStyle` do mod não define cor.
pub mod colors {
    pub const WHITE: u32 = 0xFFFFFFFF;
    /// Cursor do Character Select. \[src\] CharSelectCursors.hx
    pub const CURSOR_MAIN_A: u32 = 0xFFFF00FF;
    pub const CURSOR_MAIN_B: u32 = 0xFFCC00FF;
    pub const CURSOR_LIGHT: u32 = 0x3EBBFFFF;
    pub const CURSOR_DARK: u32 = 0x3C74F7FF;
    pub const BLACK: u32 = 0x000000FF;
    pub const PINK_BACK: u32 = 0xFFD863FF; // \[est\] cartão do BF
    pub const PANEL_DARK: u32 = 0x14141CFF; // \[est\]
    pub const CAPSULE_TEXT: u32 = 0x00CCFFFF; // \[src\] `capsuleTextColors` do BF
    pub const LOCK_GRAY: u32 = 0x606070FF; // \[est\]
    pub const SCORE: u32 = 0xFFFFFFFF;
}
