//! [`Vfs`] que troca o nome de uma animação que o `moonz_select` pede com um nome fixo pelo que o atlas tem de verdade.

use moonz_select::engine::{SpriteFrame, Vfs};
use moonz_select::ids::{FontId, SoundId, TextureId};

/// Pedidos de `from` no atlas `atlas` tentam `to` primeiro; o resto passa direto.
pub struct AliasVfs<'a> {
    pub inner: &'a mut dyn Vfs,
    pub atlas: &'a str,
    pub from: &'a str,
    pub to: &'a str,
}

impl Vfs for AliasVfs<'_> {
    fn load_frames(&mut self, atlas: &str, prefix: &str) -> Option<Box<[SpriteFrame]>> {
        if atlas == self.atlas && prefix == self.from && self.to != self.from {
            if let Some(f) = self.inner.load_frames(atlas, self.to) {
                return Some(f);
            }
        }
        self.inner.load_frames(atlas, prefix)
    }
    fn load_texture(&mut self, logical: &str) -> Option<TextureId> {
        self.inner.load_texture(logical)
    }
    fn load_font(&mut self, logical: &str) -> Option<FontId> {
        self.inner.load_font(logical)
    }
    fn resolve_sound(&mut self, logical: &str) -> Option<SoundId> {
        self.inner.resolve_sound(logical)
    }
    fn release_texture(&mut self, id: TextureId) {
        self.inner.release_texture(id)
    }
    fn release_font(&mut self, id: FontId) {
        self.inner.release_font(id)
    }
    fn placeholder_texture(&mut self) -> TextureId {
        self.inner.placeholder_texture()
    }
    fn default_font(&mut self) -> FontId {
        self.inner.default_font()
    }
    fn texture_size(&self, id: TextureId) -> (f32, f32) {
        self.inner.texture_size(id)
    }
}
