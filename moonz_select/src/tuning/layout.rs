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

    /// O ícone ocupa 128 px na célula (`setGraphicSize(128)`): o meio dele fica a 64 px do canto. \[src\]
    pub const ICON_CENTER: f32 = 64.0;
    /// `offset` do cadeado (`Lock.hx`): o canto da linha do tempo dele cai em `célula - offset`. \[src\]
    pub const LOCK_OFFSET: (f32, f32) = (230.0, 110.0);
    /// Cor do cadeado de cada célula. \[src\] `Lock.colors`
    pub const LOCK_COLORS: [u32; 9] =
        [0x31F2A5FF, 0x20ECCDFF, 0x24D9E8FF, 0x20ECCDFF, 0x20C8D4FF, 0x209BDDFF, 0x209BDDFF, 0x2362C9FF, 0x243FB9FF];

    /// Cursor: `charSelect/charSelector.png` (124×112), centrado em `110·cursor + centro da tela + (-16, -48)`. \[src\]
    pub const CURSOR_W: f32 = 124.0;
    pub const CURSOR_H: f32 = 112.0;
    pub const CURSOR_FACTOR: f32 = 110.0;
    pub const CURSOR_OFFSET: (f32, f32) = (-16.0, -48.0);
    /// Canto dos cursores de confirmar e negar em relação ao principal. \[src\]
    pub const CURSOR_OVERLAY: (f32, f32) = (-2.0, -4.0);

    /// Quanto cada camada acompanha a câmera (`scrollFactor`). \[src\]
    pub const SCROLL_BG: f32 = 0.1;
    pub const SCROLL_CROWD: f32 = 0.3;
    pub const SCROLL_CURTAINS: f32 = 1.4;
    pub const SCROLL_SPEAKERS: f32 = 1.8;
    pub const SPEAKERS_X: f32 = -10.0;
    pub const SPEAKERS_SCALE: f32 = 1.05;
    pub const STAGE_POS: (f32, f32) = (-2.0, 1.0);
    /// A câmera começa 150 px acima e desce; depois anda 10 px por célula do cursor. \[src\]
    pub const CAMERA_START: f32 = -150.0;
    pub const CAMERA_STEP: f32 = 10.0;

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
    pub const EXIT_DY_NAMETAG: f32 = 80.0;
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
    /// Meio e escala da nametag. \[src\] `Nametag.midpoint`, `scale.set(0.77)`
    pub const NAMETAG_MID: (f32, f32) = (1008.0, 100.0);
    pub const NAMETAG_SCALE: f32 = 0.77;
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
    /// `intendedY(i) = i*(h*0.8 + 10) + 120`. \[src\] No V-Slice `intendedX(i) = 270 + 60*sin(i)`; aqui a coluna fica mais à
    /// direita e quase reta, para o ícone (que começa em `x + 60`) não cobrir a seta de dificuldade (até 376) nem a mesa do DJ
    /// (até 385), e a cápsula acabar (em `x + 551`) antes do recorde e da capa (920).
    pub const CURVE_BASE_X: f32 = 340.0;
    pub const CURVE_AMPL_X: f32 = 14.0;
    pub const ROW_GAP: f32 = 10.0;
    pub const LIST_TOP_Y: f32 = 120.0;
    /// Recorte da lista: acima disto ficam as letras e o HIGHSCORE; à esquerda, a seta de dificuldade e o DJ.
    pub const LIST_CLIP_Y: f32 = 124.0;
    pub const LIST_CLIP_X: f32 = 384.0;
    /// Maior ícone de cápsula, já na escala.
    pub const ICON_MAX: (f32, f32) = (112.0, 112.0);
    /// Ajustes das extremidades (capsules fora da tela). \[src\]
    pub const Y_OFFSET_ABOVE: f32 = 50.0; // capsuleIndex < 0 => `y -= +50`
    pub const Y_OFFSET_BELOW: f32 = -10.0; // capsuleIndex > 4 => `y -= -10`
    pub const Y_EXTRA_ABOVE_SELECTED: f32 = -100.0; // `index < curSelected` => `y -= 100`
    /// Capsule não-selecionado desloca 5 px. \[src\]
    /// `capsule.offset.x` do Flixel (desenha em `x - offset`, ou seja, +5 px à direita).
    pub const UNSELECTED_OFFSET_X: f32 = -5.0;
    pub const UNSELECTED_TINT: u32 = 0xFFFFFFFF;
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
    pub const PIXEL_ICON_SCALE: f32 = 2.0; // \[src\]
    /// Quadro maior que isto é um ícone de vida (150 px), não um pixelado (32 a 100 px).
    pub const HEALTH_ICON_MIN: f32 = 120.0;
    /// `capsule.width * 0.26`: logo depois do ícone, que termina em x = 160. \[src\]
    pub const TITLE: (f32, f32) = (612.0 * 0.26, 45.0);
    /// Largura de cada letra da `5by7`, em fração do tamanho.
    pub const TITLE_ADVANCE: f32 = 0.6;
    pub const WEEK_FONT: f32 = 18.0; // \[src\] 20 × 0.9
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
    /// Recorde: 7 algarismos do estilo (`numbersAsset`) a 40%, de 45 em 45 px. O `y` soma o do grupo e o de cada um. \[src\]
    pub const SCORE_POS: (f32, f32) = (353.0, 120.0);
    pub const SCORE_STEP: f32 = 45.0;
    pub const SCORE_SCALE: f32 = 0.4;
    pub const SCORE_DIGITS: usize = 7;
    pub const SCORE_FONT: f32 = 40.0; // \[est\]
    /// Caixa de clear%: `width - (notch + 115), 65`; texto em `width - (notch + 95), 87`. \[src\]
    pub const CLEAR_BOX: (f32, f32) = (115.0, 65.0);
    pub const CLEAR_TEXT: (f32, f32) = (95.0, 87.0);
    pub const CLEAR_FONT: f32 = 36.0; // \[est\]
    /// LetterSort: `(cutout*0.75 + 400, 75)`. \[src\]
    pub const LETTER_SORT: (f32, f32) = (400.0, 75.0);
    pub const LETTER_W: f32 = 80.0; // \[src\]
    pub const LETTER_FONT: f32 = 28.0; // \[est\]
    /// Seletor de dificuldade: setas em `(cutout*0.44 + 20 | +325, groupY - 10)`; grupo em y=80. \[src\]
    pub const DIFF_GROUP_Y: f32 = 80.0;
    pub const DIFF_ARROW_LEFT_X: f32 = 20.0;
    pub const DIFF_ARROW_RIGHT_X: f32 = 325.0;
    pub const DIFF_ARROW_DY: f32 = -10.0;
    pub const DIFF_SPRITE_X: f32 = 90.0; // \[src\] `x = 90 + cutout*0.44`
    /// Largura livre entre as setas.
    pub const DIFF_ROOM: f32 = 238.0;
    /// Para onde o nome da dificuldade sai e de onde o novo vem. \[src\]
    pub const DIFF_OUT_LEFT: f32 = -320.0;
    pub const DIFF_OUT_RIGHT: f32 = 500.0;
    /// Bolinhas das dificuldades (`refreshDots`). \[src\]
    pub const DOTS: (f32, f32) = (260.0, 170.0);
    pub const DOTS_OFFSET: f32 = 14.7;
    pub const DOTS_STEP: f32 = 30.0;
    pub const DOTS_PER_ROW: u32 = 8;
    /// Disco, título e estrelas: `x` = distância da borda direita. \[src\] `AlbumRoll`, `FreeplayFlames`
    pub const ALBUM: (f32, f32) = (360.0, 220.0);
    pub const ALBUM_TITLE: (f32, f32) = (355.0, 500.0);
    pub const STARS: (f32, f32) = (330.0, 209.0);
    pub const FLAME: (f32, f32) = (367.0, 91.0);
    pub const FLAME_STEP: (f32, f32) = (29.0, 6.0);
    /// Dica do meio da faixa de cima. \[src\] `charSelectHint`
    pub const HINT: (f32, f32) = (592.0, 18.0);
    pub const HINT_FONT: f32 = 32.0;
    pub const HINT_TEXT: &str = "Press [ TAB ] to change characters";
    pub const HINT_TEXT_PT: &str = "[ TAB ] troca o personagem";
    pub const DIFF_STARS_COUNT: usize = 15;
    pub const DIFF_STAR_SIZE: f32 = 22.0; // \[est\]
    /// DJ: no V-Slice o pivô é a origem do símbolo no atlas Animate (`cutout*0.44 + 640, 366`),
    /// que não corresponde ao canto de um frame Sparrow. Aqui ancoramos pelo centro-base. \[est\]
    pub const DJ_BOTTOM_CENTER: (f32, f32) = (330.0, 720.0);
    pub const DJ_MAX_H: f32 = 560.0; // \[est\]
    /// Cartão atrás do DJ (`pinkBack.png`: 524 px); a arte de fundo começa a 74% dele, com a borda inclinada 90 px (na
    /// escala da imagem) até embaixo. \[src\]
    pub const BACKING_W: f32 = 524.0;
    pub const BACKING_START: f32 = 0.74;
    pub const BACKING_SLANT: f32 = 90.0;
    /// Faixa laranja. \[src\]
    pub const CARD_BAR_Y: f32 = 440.0;
    pub const CARD_BAR_H: f32 = 75.0;
    pub const SCROLL_TEXT_GAP: f32 = 20.0;
    pub const CONFIRM_GLOW: (f32, f32) = (-30.0, 240.0);
    pub const GLOWING_TEXT: (f32, f32) = (-8.0, 115.0);
    pub const BACKING_TEXT: (f32, f32) = (-320.0, 120.0);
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
    pub const WEEK_TEXT: u32 = 0x21242EFF; // \[src\]
    pub const CAPSULE_TEXT: u32 = 0x00CCFFFF; // \[src\] `capsuleTextColors` do BF
    pub const LOCK_GRAY: u32 = 0x606070FF; // \[est\]
    pub const SCORE: u32 = 0xFFFFFFFF;
}
