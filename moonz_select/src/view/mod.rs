//! Parte 2 — camada visual. Lê o `state` e escreve num `DrawList` reutilizado.

pub mod anim;
pub mod char_select;
pub mod freeplay;
pub mod painter;
pub mod ui_assets;

pub use char_select::CharSelectView;
pub use freeplay::FreeplayView;
pub use painter::{Align, Blend, DrawCmd, DrawList, Painter};
pub use ui_assets::UiAssets;
