//! O que uma tecla faz aparecer ou se mexer no cenário: sprites que um script cria com a música andando ([`super::live`]) e mudanças
//! dele nos que a carga já conhecia.
//!
//! Um sprite novo é um cenário de uma camada só, desenhado no lugar que ele tem na fila. A imagem é decodificada por uma thread da
//! carga adiantada ([`crate::preload`]): até ela chegar, o que muda nele espera numa lista, e a música não para. Recomeçar ou sair larga
//! tudo; as imagens voltam para a placa na próxima passada do `store`.

use super::track::{same_target, Target};
use super::{Change, Cue, Repeat, SetupProp, StageSetup};
use crate::gfx::{Filter, GfxError, RenderList, Tex, TexId, TextureStore};
use crate::stage::{Stage, StageCamera};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Sprites destes ao mesmo tempo, e quanto as imagens deles podem pesar. Passou disso, sai o mais velho que não se vê.
const MAX: usize = 48;
const MAX_BYTES: usize = 96 << 20;
/// Mudanças que esperam uma imagem.
const MAX_WAITING: usize = 400;

/// Quem vem logo antes dele na fila de desenho.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Above {
    Nothing,
    Prop(usize),
    Cast(usize),
}

/// De quem é uma mudança.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum On {
    /// Um prop da carga.
    Prop(usize),
    /// Um sprite que nasceu com a música andando.
    Guest(usize),
    /// Um personagem ou o HUD.
    Scene,
}

struct Guest {
    key: usize,
    prop: SetupProp,
    /// `(altura, depois do personagem dessa altura)`.
    place: (i32, bool),
    /// Uma camada só. `None` = a imagem ainda não chegou.
    stage: Option<Stage>,
    waiting: Vec<Cue>,
}

/// Uma mudança que leva tempo.
struct Moving {
    on: On,
    cue: Cue,
    from: [f32; 2],
}

/// As imagens deles: uma vez na placa cada uma, por mais sprites que a usem, e ficam lá até a música recomeçar ou acabar.
#[derive(Default)]
struct Shelf {
    images: Vec<(PathBuf, Filter, Tex)>,
}

impl Shelf {
    fn bytes(&self) -> usize {
        self.images.iter().map(|i| (i.2.w * i.2.h * 4.0) as usize).sum()
    }
}

struct Shared<'a> {
    shelf: &'a mut Shelf,
    store: &'a mut dyn TextureStore,
}

impl TextureStore for Shared<'_> {
    fn load_image(&mut self, path: &Path, filter: Filter) -> Result<Tex, GfxError> {
        if let Some(i) = self.shelf.images.iter().find(|i| i.0 == path && i.1 == filter) {
            return Ok(i.2);
        }
        if self.shelf.bytes() > MAX_BYTES {
            return Err(GfxError::Size { w: 0, h: 0, reason: "imagens demais criadas pelos scripts" });
        }
        let tex = self.store.load_image(path, filter)?;
        self.shelf.images.push((path.to_owned(), filter, tex));
        Ok(tex)
    }
    fn upload_rgba(&mut self, w: u32, h: u32, rgba: &[u8], filter: Filter) -> Result<Tex, GfxError> {
        let tex = self.store.upload_rgba(w, h, rgba, filter)?;
        self.shelf.images.push((PathBuf::new(), filter, tex));
        Ok(tex)
    }
    /// Quem devolve é a [`Shelf`], de uma vez.
    fn release(&mut self, _: TexId) {}
}

#[derive(Default)]
pub struct Guests {
    all: Vec<Guest>,
    moving: Vec<Moving>,
    /// Props da carga que um script de tecla já mexeu: dali em diante só ele fala deles.
    owned: BTreeSet<usize>,
    shelf: Shelf,
    /// Texturas à espera de um `store`.
    gone: Vec<TexId>,
    full: bool,
}

impl Guests {
    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }

    /// Quantos já têm imagem.
    pub fn shown(&self) -> usize {
        self.all.iter().filter(|g| g.stage.as_ref().is_some_and(|s| s.layer_now(0).1 > 0.0)).count()
    }

    /// Onde está o sprite `key` agora, e a opacidade dele.
    pub fn now(&self, key: usize) -> Option<([f32; 2], f32)> {
        self.all.iter().find(|g| g.key == key)?.stage.as_ref().map(|s| s.layer_now(0))
    }

    pub fn owns(&self, change: &Change) -> bool {
        change.prop().is_some_and(|i| self.owned.contains(&i))
    }

    /// Larga tudo. As texturas saem na próxima [`sync`](Self::sync).
    pub fn clear(&mut self) {
        self.all.clear();
        self.moving.clear();
        self.owned.clear();
        self.gone.extend(self.shelf.images.drain(..).map(|i| i.2.id));
        self.full = false;
    }

    pub fn release(&mut self, store: &mut dyn TextureStore) {
        self.clear();
        self.gone.drain(..).for_each(|t| store.release(t));
    }

    pub fn arrive(&mut self, key: usize, prop: SetupProp, place: (i32, bool)) {
        if self.all.iter().any(|g| g.key == key) {
            return;
        }
        if self.all.len() >= MAX {
            let hidden = self.all.iter().position(|g| g.waiting.is_empty() && g.stage.as_ref().is_some_and(|s| s.layer_now(0).1 <= 0.0));
            let Some(i) = hidden else {
                if !std::mem::replace(&mut self.full, true) {
                    eprintln!("[codename] WARN sprites criados por tecla: mais de {MAX} à vista ação=\"os novos ficam de fora\"");
                }
                return;
            };
            let old = self.all.remove(i);
            self.moving.retain(|m| m.on != On::Guest(old.key));
        }
        if let Some(p) = path_of(&prop) {
            crate::preload::want_images(&[p]);
        }
        let at = self.all.partition_point(|g| g.place <= place);
        self.all.insert(at, Guest { key, prop, place, stage: None, waiting: Vec::new() });
    }

    pub fn retext(&mut self, key: usize, text: String) {
        if let Some(g) = self.all.iter_mut().find(|g| g.key == key) {
            match &mut g.stage {
                Some(s) => s.retext(0, text),
                None => drop(g.prop.text.as_mut().map(|t| t.text = text)),
            }
        }
    }

    /// Começa uma mudança. `props`: o cenário da música.
    pub fn change(&mut self, on: On, cue: Cue, props: &mut Stage) {
        let from = match on {
            On::Prop(i) => {
                self.owned.insert(i);
                props.start(&cue)
            }
            On::Guest(key) => {
                let Some(g) = self.all.iter_mut().find(|g| g.key == key) else { return };
                match &mut g.stage {
                    Some(s) => s.start(&cue),
                    None => {
                        if g.waiting.len() < MAX_WAITING {
                            g.waiting.push(cue);
                        }
                        return;
                    }
                }
            }
            On::Scene => return,
        };
        if let Some(from) = from {
            self.moving.retain(|m| m.on != on || !same_target(&m.cue.change, &cue.change));
            self.moving.push(Moving { on, cue, from });
        }
    }

    /// Leva tudo até `now`, o tempo da música.
    pub fn step(&mut self, dt: f32, now: f64, props: &mut Stage) {
        for m in &self.moving {
            let k = m.cue.progress(now);
            match m.on {
                On::Prop(_) => props.set(&m.cue.change, m.from, k),
                On::Guest(key) => {
                    if let Some(s) = self.all.iter_mut().find(|g| g.key == key).and_then(|g| g.stage.as_mut()) {
                        s.set(&m.cue.change, m.from, k);
                    }
                }
                On::Scene => {}
            }
        }
        self.moving.retain(|m| !m.cue.is_over(now));
        for s in self.all.iter_mut().filter_map(|g| g.stage.as_mut()) {
            (s.calm, s.light, s.downscroll) = (props.calm, props.light, props.downscroll);
            s.set_song_ms(now);
            s.update(dt);
        }
    }

    /// A música voltou para `now` sem recomeçar: o que ainda andava chega ao fim.
    pub fn come_back(&mut self, now: f64, props: &mut Stage) {
        for m in &mut self.moving {
            m.cue.at_ms = now - if m.cue.repeat == Repeat::Once { f64::from(m.cue.seconds) * 1000.0 } else { 0.0 };
        }
        self.step(0.0, now, props);
    }

    /// Uma vez por quadro, fora do desenho: devolve o que saiu e põe na placa, no máximo um por vez, quem já tem a imagem pronta.
    pub fn sync(&mut self, store: &mut dyn TextureStore, fonts: &[String]) {
        self.gone.drain(..).for_each(|t| store.release(t));
        let known = |shelf: &Shelf, p: &Path| shelf.images.iter().any(|i| i.0 == p);
        let shelf = &mut self.shelf;
        let ready = self.all.iter_mut().filter(|g| g.stage.is_none()).find(|g| path_of(&g.prop).is_none_or(|p| known(shelf, &p) || !crate::preload::pending(&p)));
        let Some(g) = ready else { return };
        let setup = StageSetup { zoom: 1.0, props: vec![g.prop.clone()], ..Default::default() };
        let mut stage = Stage::of_props(&mut Shared { shelf, store }, "sprite de tecla", setup);
        stage.fonts = fonts.to_vec();
        g.stage = Some(stage);
        let key = g.key;
        for cue in std::mem::take(&mut g.waiting) {
            // Num sprite novo o cenário da música não entra: qualquer um serve.
            let Some(s) = self.all.iter_mut().find(|g| g.key == key).and_then(|g| g.stage.as_mut()) else { return };
            if let Some(from) = s.start(&cue) {
                // Uma mudança que já devia ter acabado conta para a seguinte.
                s.set(&cue.change, from, if cue.repeat == Repeat::Once { 1.0 } else { 0.0 });
                self.moving.retain(|m| m.on != On::Guest(key) || !same_target(&m.cue.change, &cue.change));
                self.moving.push(Moving { on: On::Guest(key), cue, from });
            }
        }
    }

    /// Os do mundo que ficam acima de `from` e até `to`, em ordem: `f(altura, sprite)`.
    pub fn world(&self, from: Option<(i32, bool)>, to: (i32, bool)) -> impl Iterator<Item = (i32, &Stage)> {
        self.all.iter().filter(move |g| !g.prop.screen && g.place <= to && from.is_none_or(|f| g.place > f)).filter_map(|g| Some((g.place.0, g.stage.as_ref()?)))
    }

    /// Os da câmera da tela, de um dos lados das notas.
    pub fn render_on_screen(&self, out: &mut RenderList, cam: &StageCamera, over_notes: bool) {
        self.all.iter().filter_map(|g| g.stage.as_ref()).for_each(|s| s.render_on_screen(out, cam, over_notes));
    }

    pub fn covers_notes(&self) -> bool {
        self.all.iter().any(|g| g.prop.screen && g.prop.over_notes && g.stage.is_some())
    }
}

/// A imagem que `prop` pede, se for uma só.
fn path_of(prop: &SetupProp) -> Option<PathBuf> {
    (!prop.image.is_empty() && !prop.atlas).then(|| crate::stage::find_layer_image(&prop.image, None)).flatten()
}
