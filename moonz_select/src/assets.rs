//! Carga de assets com **fallback-first** e descarregamento garantido.
//!
//! Nenhuma função aqui entra em panic: se nada resolver, o resultado é a textura
//! placeholder do VFS (com tamanho natural fornecido pelo chamador).

use crate::engine::{Rig, RigMark, Rect, SpriteFrame, Vfs};
use crate::ids::{AnimId, FontId, TextureId};

/// Referência a um sprite que pode estar ausente. Se `missing`, a view desenha
/// um substituto (texto/forma) em vez do placeholder xadrez.
#[derive(Clone, Copy, Debug)]
pub struct SpriteRef {
    pub frame: SpriteFrame,
    pub missing: bool,
}

impl SpriteRef {
    /// Sem sprite nenhum (há outra arte no lugar).
    pub const NONE: Self = Self {
        frame: SpriteFrame { tex: TextureId::NONE, src: Rect::new(0.0, 0.0, 0.0, 0.0), off: [0.0; 2], full: [1.0; 2], rotated: false },
        missing: true,
    };
}

/// Conjunto de dígitos 0-9 (atlas) com fallback para texto.
#[derive(Clone, Copy, Debug)]
pub struct DigitSet {
    pub frames: [SpriteFrame; 10],
    pub ok: bool,
}

/// Dono de todos os handles temporários carregados para as telas de seleção.
/// `release_all` devolve tudo ao VFS ao sair.
pub struct AssetBank {
    placeholder: TextureId,
    default_font: FontId,
    textures: Vec<TextureId>,
    fonts: Vec<FontId>,
    anims: Vec<Box<[SpriteFrame]>>,
    fallbacks_used: u32,
}

impl AssetBank {
    pub fn new(vfs: &mut dyn Vfs) -> Self {
        Self {
            placeholder: vfs.placeholder_texture(),
            default_font: vfs.default_font(),
            textures: Vec::with_capacity(64),
            fonts: Vec::with_capacity(4),
            anims: Vec::with_capacity(64),
            fallbacks_used: 0,
        }
    }

    pub fn placeholder(&self) -> TextureId { self.placeholder }
    pub fn default_font(&self) -> FontId { self.default_font }
    /// Quantos assets caíram em fallback (útil para log/diagnóstico de mods).
    pub fn fallbacks_used(&self) -> u32 { self.fallbacks_used }

    fn placeholder_frame(&self, natural: [f32; 2]) -> SpriteFrame {
        SpriteFrame {
            tex: self.placeholder,
            // `src` com o tamanho natural: o quad do placeholder sai do tamanho que o
            // asset real teria (o backend preenche a área, não amostra os 8×8 da textura).
            src: Rect::new(0.0, 0.0, natural[0], natural[1]),
            off: [0.0, 0.0],
            full: natural,
            rotated: false,
        }
    }

    /// Primeira textura que carregar entre `candidates` (ordem = prioridade).
    pub fn texture(&mut self, vfs: &mut dyn Vfs, candidates: &[&str]) -> Option<TextureId> {
        for c in candidates {
            if let Some(id) = vfs.load_texture(c) {
                self.textures.push(id);
                return Some(id);
            }
        }
        None
    }

    /// Sprite estático (primeiro frame do atlas que casar com `prefix`).
    /// `candidates` = `(atlas, prefix)` em ordem de prioridade.
    pub fn sprite(&mut self, vfs: &mut dyn Vfs, candidates: &[(&str, &str)], natural: [f32; 2]) -> SpriteRef {
        if let Some(frames) = self.try_frames(vfs, candidates) {
            return SpriteRef { frame: frames[0], missing: false };
        }
        if let Some(frame) = self.try_whole_texture(vfs, candidates) {
            return SpriteRef { frame, missing: false };
        }
        self.fallbacks_used += 1;
        SpriteRef { frame: self.placeholder_frame(natural), missing: true }
    }

    /// Animação registrada no banco. Nunca devolve `AnimId::NONE`.
    /// Sem atlas, aceita uma textura simples com o mesmo nome como animação de 1 frame
    /// (ex.: `freeplay/freeplayeasy.png` do V-Slice, que não tem XML).
    pub fn anim(&mut self, vfs: &mut dyn Vfs, candidates: &[(&str, &str)], natural: [f32; 2]) -> AnimId {
        let frames = match self.try_frames(vfs, candidates) {
            Some(f) => f,
            None => match self.try_whole_texture(vfs, candidates) {
                Some(f) => vec![f].into_boxed_slice(),
                None => {
                    self.fallbacks_used += 1;
                    vec![self.placeholder_frame(natural)].into_boxed_slice()
                }
            },
        };
        let id = AnimId(self.anims.len() as u32);
        self.anims.push(frames);
        id
    }

    /// Atlas do Animate por pedaços ([`Vfs::load_rig`]); o banco guarda as texturas para o `release_all`.
    pub fn rig(&mut self, vfs: &mut dyn Vfs, atlas: &str, labels: &[&str], mark: RigMark) -> Option<Rig> {
        let r = vfs.load_rig(atlas, labels, mark).filter(|r| !r.anims.is_empty())?;
        self.textures.extend_from_slice(&r.textures);
        Some(r)
    }

    /// Silhueta branca de `tex` ([`Vfs::load_white`]).
    pub fn white(&mut self, vfs: &mut dyn Vfs, tex: TextureId) -> Option<TextureId> {
        let w = vfs.load_white(tex).filter(|_| tex != self.placeholder)?;
        self.textures.push(w);
        Some(w)
    }

    /// Imagem simples opcional: sem placeholder nem contagem de fallback.
    pub fn image(&mut self, vfs: &mut dyn Vfs, path: &str) -> Option<SpriteFrame> {
        self.try_whole_texture(vfs, &[(path, "")])
    }

    /// Fonte opcional.
    pub fn try_font(&mut self, vfs: &mut dyn Vfs, path: &str) -> Option<FontId> {
        let id = vfs.load_font(path)?;
        self.fonts.push(id);
        Some(id)
    }

    /// Animação **só se o atlas existir** (Sparrow ou Animate). Sem placeholder e sem aceitar
    /// a textura inteira: um PNG de spritesheet sem XML não vira "animação" de 1 quadro.
    /// Para camadas opcionais (GF, backing animado, slide-in) que simplesmente não aparecem.
    pub fn try_anim(&mut self, vfs: &mut dyn Vfs, candidates: &[(&str, &str)]) -> Option<AnimId> {
        let frames = self.try_frames(vfs, candidates)?;
        let id = AnimId(self.anims.len() as u32);
        self.anims.push(frames);
        Some(id)
    }

    /// Como [`anim`](Self::anim), mas `None` (sem placeholder nem contagem de fallback) quando nada resolve.
    pub fn find_anim(&mut self, vfs: &mut dyn Vfs, candidates: &[(&str, &str)]) -> Option<AnimId> {
        let frames = match self.try_frames(vfs, candidates) {
            Some(f) => f,
            None => vec![self.try_whole_texture(vfs, candidates)?].into_boxed_slice(),
        };
        let id = AnimId(self.anims.len() as u32);
        self.anims.push(frames);
        Some(id)
    }

    /// Primeiro quadro de uma tira de quadros quadrados lado a lado (ícones de vida: normal, perdendo, ganhando).
    pub fn first_of_strip(&mut self, vfs: &mut dyn Vfs, candidates: &[String]) -> Option<AnimId> {
        let tex = candidates.iter().find_map(|c| vfs.load_texture(c))?;
        self.textures.push(tex);
        let (w, h) = vfs.texture_size(tex);
        let count = if h > 0.0 { (w / h).floor().max(1.0) } else { 1.0 };
        let id = AnimId(self.anims.len() as u32);
        self.anims.push(vec![SpriteFrame::whole(tex, w / count, h)].into_boxed_slice());
        Some(id)
    }

    /// `true` se a animação caiu no placeholder (nenhum candidato resolveu).
    pub fn is_placeholder(&self, id: AnimId) -> bool {
        self.frames(id).first().is_none_or(|f| f.tex == self.placeholder)
    }

    /// Duração (s) de uma animação a `fps`. `0.0` para `AnimId` inválido.
    pub fn duration(&self, id: AnimId, fps: f32) -> f32 {
        if fps <= 0.0 { 0.0 } else { self.frames(id).len() as f32 / fps }
    }

    /// Frames de uma animação. `AnimId` inválido devolve 1 frame placeholder (sem panic).
    pub fn frames(&self, id: AnimId) -> &[SpriteFrame] {
        match self.anims.get(id.idx()) {
            Some(f) if !f.is_empty() => f,
            _ => &[],
        }
    }

    /// Frame no tempo `t` (segundos) a `fps`; `looped` controla repetição. Sem alocação.
    pub fn frame_at(&self, id: AnimId, t: f32, fps: f32, looped: bool) -> Option<SpriteFrame> {
        let fr = self.frames(id);
        if fr.is_empty() {
            return None;
        }
        let i = (t.max(0.0) * fps) as usize;
        let i = if looped { i % fr.len() } else { i.min(fr.len() - 1) };
        Some(fr[i])
    }

    /// Dígitos 0-9 de um atlas Sparrow cujos frames se chamam `ZERO`, `ONE` ... `NINE`
    /// (convenção dos `freeplay/freeplayCapsule/{big,small}numbers.xml` do V-Slice).
    pub fn digits(&mut self, vfs: &mut dyn Vfs, atlas: &str, natural: [f32; 2]) -> DigitSet {
        const NAMES: [&str; 10] = ["ZERO", "ONE", "TWO", "THREE", "FOUR", "FIVE", "SIX", "SEVEN", "EIGHT", "NINE"];
        let ph = self.placeholder_frame(natural);
        let mut frames = [ph; 10];
        let mut ok = true;
        for (slot, prefix) in frames.iter_mut().zip(NAMES) {
            match self.try_frames(vfs, &[(atlas, prefix)]) {
                // Os algarismos do recorde acendem numa animação curta: vale o último quadro.
                Some(f) => *slot = f[f.len() - 1],
                None => { ok = false; break; }
            }
        }
        if !ok {
            self.fallbacks_used += 1;
            frames = [ph; 10];
        }
        DigitSet { frames, ok }
    }

    pub fn font(&mut self, vfs: &mut dyn Vfs, candidates: &[&str]) -> FontId {
        for c in candidates {
            if let Some(id) = vfs.load_font(c) {
                self.fonts.push(id);
                return id;
            }
        }
        self.fallbacks_used += 1;
        self.default_font
    }

    /// Primeira textura simples (sem atlas) entre os candidatos, como frame inteiro.
    fn try_whole_texture(&mut self, vfs: &mut dyn Vfs, candidates: &[(&str, &str)]) -> Option<SpriteFrame> {
        for (atlas, _) in candidates {
            if let Some(id) = vfs.load_texture(atlas) {
                self.textures.push(id);
                let (w, h) = vfs.texture_size(id);
                return Some(SpriteFrame::whole(id, w, h));
            }
        }
        None
    }

    fn try_frames(&mut self, vfs: &mut dyn Vfs, candidates: &[(&str, &str)]) -> Option<Box<[SpriteFrame]>> {
        for (atlas, prefix) in candidates {
            if let Some(frames) = vfs.load_frames(atlas, prefix).filter(|f| !f.is_empty()) {
                // Contrato: cada `load_frames` retém 1 ref da textura do 1º frame.
                self.textures.push(frames[0].tex);
                return Some(frames);
            }
        }
        None
    }

    /// Devolve todos os handles ao VFS. Chamar ao sair das telas. Idempotente.
    pub fn release_all(&mut self, vfs: &mut dyn Vfs) {
        for t in self.textures.drain(..) {
            if t != self.placeholder {
                vfs.release_texture(t);
            }
        }
        for f in self.fonts.drain(..) {
            vfs.release_font(f);
        }
        self.anims.clear();
    }
}
