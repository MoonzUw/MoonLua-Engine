//! Tempos. `logic` é lido pelo `state`; `anim` só pela `view`.

/// Regras de interação (afetam comportamento, não só visual).
pub mod logic {
    /// Atraso entre parar de navegar e tocar o preview. \[src\] `FADE_IN_DELAY`.
    pub const PREVIEW_DEBOUNCE: f32 = 0.25;
    /// Intervalo mínimo entre dois `request` ao backend (anti spike de I/O no Android). \[est\]
    pub const PREVIEW_MIN_GAP: f32 = 0.12;
    /// Volume base do preview. \[src\] `previewVolume`.
    pub const PREVIEW_VOLUME: f32 = 0.7;
    /// Fade-in/out do preview, em segundos. \[src\] `fadeIn(2,..)` / `fadeOut(2,..)`.
    pub const PREVIEW_FADE_IN: f32 = 2.0;
    pub const PREVIEW_FADE_OUT: f32 = 2.0;
    /// Fade rápido ao sair de uma música para outra. \[est\]
    pub const PREVIEW_SWITCH_FADE: f32 = 0.12;

    /// Character Select: segurar direção por 0.5 s ativa o auto-repeat. \[src\] `initSpam`.
    pub const CS_HOLD_INIT: f32 = 0.5;
    /// Passo do auto-repeat (V-Slice dispara em `onStepHit`, música a 90 BPM => 1/6 s). \[est\]
    pub const CS_SPAM_STEP: f32 = 60.0 / 90.0 / 4.0;
    /// Confirmar -> ir ao Freeplay. \[src\] `selectTimer.start(1.5, goToFreeplay)`.
    pub const CS_CONFIRM_DELAY: f32 = 1.5;
    /// Música do CharSelect ao confirmar: pitch->0.1 em 1.0 s, volume->0 em 1.5 s. \[src\]
    pub const CS_MUSIC_PITCH_SECS: f32 = 1.0;
    pub const CS_MUSIC_VOLUME_SECS: f32 = 1.5;
    /// Tempo (s) até aceitar input após entrar. \[est\]
    pub const CS_INPUT_UNLOCK: f32 = 0.8;
    /// Duração da animação de cadeado quebrando (`NewlyUnlocked`). \[est\]
    pub const CS_UNLOCK: f32 = 1.2;
    /// Duração da saída (back / ir ao Freeplay) antes da troca de tela. \[src\] tweens de 0.8 s.
    pub const CS_EXIT: f32 = 0.8;

    /// Freeplay: segurar Up/Down; 0.9 s até auto-repeat, depois 1 passo a cada 0.07 s. \[src\]
    pub const FP_HOLD_INIT: f32 = 0.9;
    pub const FP_HOLD_STEP: f32 = 0.07;
    /// Delay entre confirmar e iniciar a música (flicker do capsule + DJ). \[src\] `style.startDelay` (bf=1.0).
    pub const FP_CONFIRM_DELAY: f32 = 1.0;
    /// Duração da saída do Freeplay (back). \[src\] `longestTimer` varia ~0.45–0.9; usamos o teto. \[est\]
    pub const FP_EXIT: f32 = 0.9;
    /// Intro do Freeplay (DJ + capsules entrando) antes de aceitar input. \[est\]
    pub const FP_INTRO: f32 = 0.9;
    /// Intro quando vindo do Character Select (V-Slice pula parte). \[est\]
    pub const FP_INTRO_FROM_CS: f32 = 0.5;
}

/// Animações visuais.
pub mod anim {
    // ---------- Capsule (SongMenuItem) ----------
    /// Frame-rate do jump-in/out dos capsules. \[src\] `1/24`.
    pub const CAPSULE_FPS: f32 = 24.0;
    /// `smoothLerpPrecision(.., duration, precision=1/100)`. \[src\]
    pub const CAPSULE_X_DURATION: f32 = 0.256;
    pub const CAPSULE_Y_DURATION: f32 = 0.192;
    pub const SMOOTH_PRECISION: f32 = 0.01;
    /// Squash & stretch do jump-in: `scale.x = v; scale.y = 1/v`. \[src\] `xFrames`.
    pub const JUMP_IN_SQUASH: [f32; 7] = [1.7, 1.8, 0.85, 0.85, 0.97, 0.97, 1.0];
    /// Posição X do jump-in como fração da largura da tela. \[src\] `xPosLerpLol`.
    pub const JUMP_IN_X: [f32; 7] = [0.0, 0.0, 0.16, 0.16, 0.22, 0.22, 0.245];
    /// Jump-out. \[src\] `xPosOutLerpLol` (usa o mesmo `xFrames`).
    pub const JUMP_OUT_X: [f32; 5] = [0.245, 0.75, 0.98, 0.98, 1.2];
    /// Atraso entre capsules no jump-in escalonado (s por capsule). \[est\] V-Slice usa `i * 1/24 * 2`.
    pub const JUMP_IN_STAGGER: f32 = 2.0 / 24.0;
    /// Pulso de beat no capsule selecionado (escala extra) e decaimento. \[est\]
    pub const BEAT_BUMP: f32 = 0.025;
    pub const BEAT_DECAY: f32 = 6.0;

    // ---------- Score / números ----------
    /// Recorde e porcentagem sobem até o valor. \[src\] `lerpScoreDisplays`
    pub const SCORE_LERP_DURATION: f32 = 0.2;
    pub const CLEAR_LERP_DURATION: f32 = 0.5;
    /// Setas do seletor de dificuldade: deslocamento em tween ao trocar. \[src\] 0.2 s.
    pub const DIFF_SWITCH: f32 = 0.2;

    // ---------- Intro/outro do Freeplay ----------
    pub const FP_PANEL_SLIDE: f32 = 0.6; // \[src\] quartOut 0.6 em `grpDifficulties`
    pub const FP_OVERHANG_SLIDE: f32 = 0.3; // \[src\] quartOut 0.3

    // ---------- Character Select ----------
    /// `cursors.lerpToLocation`: cursor principal 0.1 s; rastros azul-claro 0.202 s e azul-escuro 0.404 s. \[src\]
    pub const CS_CURSOR_DURATION: f32 = 0.1;
    pub const CS_CURSOR_LIGHT_DURATION: f32 = 0.202;
    pub const CS_CURSOR_DARK_DURATION: f32 = 0.404;
    /// Pulso de cor do cursor principal (PINGPONG 0.2 s entre 0xFFFF00 e 0xFFCC00). \[src\]
    pub const CS_CURSOR_PULSE: f32 = 0.2;
    /// Escala do ícone: normal 2.0, selecionado 2.6. \[src\]
    pub const CS_ICON_SCALE: f32 = 2.0;
    pub const CS_ICON_SCALE_SELECTED: f32 = 2.6;
    /// Suavização da escala do ícone (V-Slice troca em 1 frame/bop de 24fps). \[est\]
    pub const CS_ICON_SCALE_DURATION: f32 = 0.08;
    /// Tweens de entrada (expoOut). \[src\]
    pub const CS_BAR_IN: f32 = 1.3;
    pub const CS_BACKING_IN: f32 = 1.1;
    pub const CS_TITLE_IN: f32 = 1.0;
    pub const CS_BLUR_IN: f32 = 1.2;
    pub const CS_NAMETAG_IN: f32 = 1.0;
    pub const CS_GRID_IN: f32 = 1.0; // grpIcons: y -300, expoOut 1.0
    /// Entrada em camadas (cortinas → luzes → personagens). \[est\]
    /// Cortinas assentam antes de as luzes terminarem de acender (descida de −140 px). \[est\]
    pub const CS_CURTAINS_IN: f32 = 0.9;
    /// "Liga" as luzes: atraso desde a entrada e duração da rampa. \[est\]
    pub const CS_LIGHT_GF_DELAY: f32 = 0.30;
    pub const CS_LIGHT_PLAYER_DELAY: f32 = 0.45;
    pub const CS_LIGHT_FADE: f32 = 0.45;
    /// Duas piscadas de lâmpada: janelas "acesa" como fração da rampa; fora delas a luz
    /// cai para `CS_LIGHT_BLINK_DIM` do valor atual. Termina sempre acesa. \[est\]
    pub const CS_LIGHT_BLINKS: [(f32, f32); 3] = [(0.0, 0.22), (0.38, 0.52), (0.68, 1.0)];
    pub const CS_LIGHT_BLINK_DIM: f32 = 0.2;
    /// Retrato e GF aparecem depois das luzes (sem atlas `slidein`: fade + deslize). \[est\]
    pub const CS_CHARS_DELAY: f32 = 0.35;
    pub const CS_CHARS_FADE: f32 = 0.30;
    /// Fade ao trocar a GF (bf ↔ pico troca gf ↔ nene). \[est\]
    pub const CS_GF_SWAP: f32 = 0.25;
    /// FPS dos loops do título (`dipshitBacking`/`dipshitBlur`). \[src\] 24 fps.
    pub const CS_BACKING_FPS: f32 = 24.0;
    /// Tweens de saída (backIn). \[src\]
    pub const CS_OUT: f32 = 0.8;
    /// FPS dos preview/portrait. \[est\]
    /// Um quadro do Animate: quem entra no lugar do outro espera isto. \[src\] `set_curChar`
    pub const CS_SWAP_FRAME: f32 = 1.0 / 24.0;
    /// Descida da câmera na entrada. \[src\]
    pub const CS_CAMERA_IN: f32 = 1.5;
    /// Depois de desistir, a pose volta ao `idle` neste tempo. \[src\]
    pub const CS_DESELECT: f32 = 1.0;
    /// `stayFunky-metadata.json`.
    pub const CS_MUSIC_BPM: f32 = 90.0;
    /// `PixelatedIcon`.
    pub const CS_ICON_FPS: f32 = 10.0;
    pub const CS_PORTRAIT_FPS: f32 = 24.0;
    /// Shake de "negado" no cursor ao tentar escolher personagem trancado. \[est\]
    pub const CS_DENY: f32 = 0.35;
}
