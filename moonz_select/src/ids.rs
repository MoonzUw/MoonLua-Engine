//! Handles inteiros (`u32`). Strings só existem em tempo de load; no hot path
//! tudo é comparado/indexado por estes IDs.

use std::collections::HashMap;

macro_rules! id32 {
    ($(#[$m:meta])* $name:ident) => {
        $(#[$m])*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(pub u32);
        impl $name {
            /// Sentinela "sem valor".
            pub const NONE: Self = Self(u32::MAX);
            #[inline] pub const fn is_none(self) -> bool { self.0 == u32::MAX }
            #[inline] pub const fn idx(self) -> usize { self.0 as usize }
        }
    };
}

id32!(/// Textura residente na GPU (gerida pelo VFS da engine).
      TextureId);
id32!(/// Fonte.
      FontId);
id32!(/// Fonte sonora (stream/arquivo resolvido pelo VFS).
      SoundId);
id32!(/// Personagem jogável (índice denso em `Catalog::chars`, máx. 64).
      CharId);
id32!(/// Música (índice denso em `Catalog::songs`).
      SongId);
id32!(/// Variação/mix (default, erect, pico, ...).
      VariationId);
id32!(/// Dificuldade (easy, normal, hard, ...).
      DiffId);
id32!(/// Estilo visual do Freeplay (`FreeplayStyle` do V-Slice).
      StyleId);
id32!(/// Animação (lista de frames) no `AssetBank`.
      AnimId);

/// Interner de strings → `u32`. Usado somente no load/mod-scan.
#[derive(Default)]
pub struct Interner {
    map: HashMap<Box<str>, u32>,
    names: Vec<Box<str>>,
}

impl Interner {
    pub fn intern(&mut self, s: &str) -> u32 {
        if let Some(&id) = self.map.get(s) {
            return id;
        }
        let id = self.names.len() as u32;
        let b: Box<str> = s.into();
        self.names.push(b.clone());
        self.map.insert(b, id);
        id
    }
    pub fn get(&self, s: &str) -> Option<u32> { self.map.get(s).copied() }
    pub fn name(&self, id: u32) -> &str { self.names.get(id as usize).map_or("", |s| s) }
    pub fn len(&self) -> usize { self.names.len() }
    pub fn is_empty(&self) -> bool { self.names.is_empty() }
}
