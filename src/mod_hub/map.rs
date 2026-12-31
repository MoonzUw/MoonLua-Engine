//! O mapa por onde se anda nos menus de um mod: um desenho dividido em casas, paredes, e lugares que abrem uma tela, contam alguma coisa
//! ou começam uma semana. Quem diz onde está cada um é o `map` de `data/screens.json`. Aqui só se anda; quem abre as telas é a
//! [`super::ModHub`].

use super::Page;
use serde::Deserialize;

const MAX_THINGS: usize = 500;

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Hero {
    /// Quadros lado a lado, sem XML. Quem anda para a direita é o de lado, virado.
    pub image: String,
    pub frame: [f32; 2],
    /// Quantos pontos ele sobe em relação à casa.
    pub lift: f32,
    pub down: Vec<u32>,
    pub side: Vec<u32>,
    pub up: Vec<u32>,
    pub fps: f32,
}

impl Default for Hero {
    fn default() -> Self {
        Self { image: String::new(), frame: [16.0, 16.0], lift: 0.0, down: vec![0], side: vec![0], up: vec![0], fps: 9.0 }
    }
}

/// Um lugar do mapa: `[x, y, largura, altura]` em casas.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Spot {
    pub at: [i32; 4],
    /// Acontece ao pisar nele; sem isto, ele é uma parede e responde ao confirmar de frente.
    pub step: bool,
    /// `weeks`, `shop`, `songs`, `dex`, `talk`, `credits` ou `options` (as opções da engine).
    pub open: String,
    /// Começa esta semana, `wait` segundos depois de `sound`.
    pub week: String,
    pub sound: String,
    pub wait: f32,
    pub text: String,
}

impl Spot {
    pub fn page(&self) -> Option<Page> {
        match self.open.as_str() {
            "weeks" => Some(Page::Weeks),
            "shop" => Some(Page::Shop),
            "songs" => Some(Page::Songs),
            "dex" => Some(Page::Dex),
            "talk" => Some(Page::Talk),
            "credits" => Some(Page::Credits),
            _ => None,
        }
    }

    /// Abre as opções da engine?
    pub fn opens_options(&self) -> bool {
        self.open == "options"
    }

    fn does_something(&self) -> bool {
        self.page().is_some() || self.opens_options() || !self.week.is_empty() || !self.text.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Map {
    pub image: String,
    /// Ladrilho que aparece em volta dele.
    pub under: String,
    pub music: String,
    /// Moldura das placas.
    pub panel: String,
    /// Lado de uma casa, em pontos da imagem.
    pub tile: f32,
    pub zoom: f32,
    /// Até onde a câmera mostra: `[esquerda, topo, direita, baixo]` em pontos da imagem. Vazio = a imagem inteira.
    pub bounds: Option<[f32; 4]>,
    pub start: [i32; 2],
    /// Casas por segundo.
    pub speed: f32,
    pub hero: Hero,
    pub walls: Vec<[i32; 4]>,
    pub spots: Vec<Spot>,
}

impl Default for Map {
    fn default() -> Self {
        Self {
            image: String::new(),
            under: String::new(),
            music: String::new(),
            panel: String::new(),
            tile: 16.0,
            zoom: 4.0,
            bounds: None,
            start: [0, 0],
            speed: 5.0,
            hero: Hero::default(),
            walls: Vec::new(),
            spots: Vec::new(),
        }
    }
}

fn inside(r: &[i32; 4], p: [i32; 2]) -> bool {
    let (dx, dy) = (i64::from(p[0]) - i64::from(r[0]), i64::from(p[1]) - i64::from(r[1]));
    dx >= 0 && dy >= 0 && dx < i64::from(r[2]) && dy < i64::from(r[3])
}

impl Map {
    /// Tira o que não serve. `false` = não há para onde ir.
    pub fn check(&mut self) -> bool {
        let number = |v: &mut f32, low: f32, high: f32, or: f32| *v = if v.is_finite() { v.clamp(low, high) } else { or };
        number(&mut self.tile, 4.0, 256.0, 16.0);
        number(&mut self.zoom, 0.25, 16.0, 4.0);
        number(&mut self.speed, 0.5, 30.0, 5.0);
        number(&mut self.hero.fps, 1.0, 60.0, 9.0);
        self.hero.frame.iter_mut().for_each(|v| number(v, 1.0, 1024.0, 16.0));
        self.bounds = self.bounds.filter(|b| b.iter().all(|v| v.is_finite()) && b[2] > b[0] && b[3] > b[1]);
        self.walls.truncate(MAX_THINGS);
        self.spots.truncate(MAX_THINGS);
        for s in &mut self.spots {
            number(&mut s.wait, 0.0, 15.0, 0.0);
        }
        !self.image.is_empty() && self.spots.iter().any(Spot::does_something)
    }

    pub fn blocked(&self, p: [i32; 2]) -> bool {
        self.walls.iter().any(|w| inside(w, p)) || self.spots.iter().any(|s| !s.step && inside(&s.at, p))
    }
}

/// Quem anda.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Walker {
    /// A casa em que está (ou de que está saindo).
    pub tile: [i32; 2],
    /// Para onde olha.
    pub facing: [i32; 2],
    moving: bool,
    /// Quanto do caminho até a próxima casa já andou, 0 a 1.
    done: f32,
    steps: f32,
}

impl Walker {
    pub fn at(tile: [i32; 2]) -> Self {
        Self { tile, facing: [0, 1], moving: false, done: 0.0, steps: 0.0 }
    }

    /// Em casas, com o que falta para a próxima.
    pub fn pos(&self) -> [f32; 2] {
        std::array::from_fn(|i| self.tile[i] as f32 + if self.moving { self.facing[i] as f32 * self.done } else { 0.0 })
    }

    /// Anda `dt` segundos para onde `way` aponta. Devolve o lugar em que acabou de pisar. Um lugar de pisar o faz parar.
    pub fn walk(&mut self, map: &Map, way: [i32; 2], dt: f32) -> Option<usize> {
        let mut left = if dt.is_finite() { (dt * map.speed).clamp(0.0, 3.0) } else { 0.0 };
        self.steps = if self.moving || way != [0, 0] { self.steps + dt.clamp(0.0, 1.0) } else { 0.0 };
        loop {
            if !self.moving {
                // Uma direção de cada vez.
                let way = if way[0] != 0 { [way[0].signum(), 0] } else { [0, way[1].signum()] };
                if way == [0, 0] {
                    return None;
                }
                self.facing = way;
                let to = [self.tile[0].saturating_add(way[0]), self.tile[1].saturating_add(way[1])];
                if map.blocked(to) || left <= 0.0 {
                    return None;
                }
                (self.moving, self.done) = (true, 0.0);
            }
            let step = left.min(1.0 - self.done);
            self.done += step;
            left -= step;
            if self.done < 0.9999 {
                return None;
            }
            self.tile = [self.tile[0] + self.facing[0], self.tile[1] + self.facing[1]];
            (self.moving, self.done) = (false, 0.0);
            if let Some(i) = map.spots.iter().position(|s| s.step && inside(&s.at, self.tile)) {
                return Some(i);
            }
        }
    }

    /// Volta para a casa de antes: o lugar em que pisou não acontece outra vez.
    pub fn step_back(&mut self) {
        self.tile = [self.tile[0] - self.facing[0], self.tile[1] - self.facing[1]];
        self.facing = self.facing.map(|v| -v);
        (self.moving, self.done) = (false, 0.0);
    }

    /// O lugar logo à frente que responde ao confirmar.
    pub fn ahead(&self, map: &Map) -> Option<usize> {
        let to = [self.tile[0] + self.facing[0], self.tile[1] + self.facing[1]];
        map.spots.iter().position(|s| !self.moving && !s.step && inside(&s.at, to))
    }

    /// O quadro da folha, e se ele é virado.
    pub fn frame(&self, hero: &Hero) -> (u32, bool) {
        let row = if self.facing[0] != 0 { &hero.side } else if self.facing[1] < 0 { &hero.up } else { &hero.down };
        let i = if self.moving && row.len() > 1 { (self.steps * hero.fps) as usize % row.len() } else { 0 };
        (row.get(i).copied().unwrap_or(0), self.facing[0] > 0)
    }
}

/// O canto da câmera em pontos da imagem, com `at` (o meio de quem anda) no centro de uma tela de `view` pontos. Num eixo em que a
/// tela é maior que os limites, eles ficam no meio.
pub fn camera(at: [f32; 2], view: [f32; 2], bounds: [f32; 4]) -> [f32; 2] {
    std::array::from_fn(|i| {
        let (low, high) = (bounds[i], bounds[i + 2] - view[i]);
        if high < low { (low + high) / 2.0 } else { (at[i] - view[i] / 2.0).clamp(low, high) }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map() -> Map {
        serde_json::from_str(
            r#"{"image": "m", "speed": 4, "walls": [[0, 0, 1, 9]], "hero": {"down": [1, 0], "side": [7, 6], "up": [4]},
                "spots": [{"at": [3, 1, 1, 1], "step": true, "open": "weeks"}, {"at": [1, 3, 1, 1], "text": "oi"}, {"at": [9, 9, 1, 1]}]}"#,
        )
        .expect("mapa")
    }

    #[test]
    fn walls_stop_and_places_answer() {
        let mut m = map();
        assert!(m.check());
        let mut w = Walker::at([1, 1]);
        assert_eq!((w.walk(&m, [-1, 0], 1.0), w.tile, w.facing), (None, [1, 1], [-1, 0]), "a parede só o faz olhar");
        // Um quarto de segundo por casa; largar a tecla no meio termina o passo.
        assert_eq!(w.walk(&m, [1, 0], 0.125), None);
        assert_eq!((w.tile, w.pos()), ([1, 1], [1.5, 1.0]));
        assert_eq!(w.walk(&m, [0, 0], 0.125), None);
        assert_eq!((w.tile, w.pos()), ([2, 1], [2.0, 1.0]));
        // Pisou: conta uma vez, mesmo com tempo de sobra.
        assert_eq!((w.walk(&m, [1, 0], 0.7), w.tile), (Some(0), [3, 1]));
        w.step_back();
        assert_eq!((w.tile, w.facing, w.walk(&m, [0, 0], 1.0)), ([2, 1], [-1, 0], None));
        // De frente para a placa.
        let mut w = Walker::at([1, 1]);
        w.walk(&m, [0, 1], 5.0);
        assert_eq!((w.tile, w.ahead(&m)), ([1, 2], Some(1)));
        assert_eq!(Walker::at([5, 5]).ahead(&m), None);
        for dt in [f32::NAN, f32::INFINITY, -1.0] {
            w.walk(&m, [1, 0], dt);
            assert!(w.pos().iter().all(|v| v.is_finite()));
        }
    }

    #[test]
    fn the_hero_turns_and_the_camera_stays_in_the_picture() {
        let m = map();
        let mut w = Walker::at([5, 5]);
        assert_eq!(w.frame(&m.hero), (1, false));
        w.walk(&m, [1, 0], 0.13);
        assert_eq!(w.frame(&m.hero), (6, true));
        assert_eq!(camera([0.0, 500.0], [100.0, 100.0], [0.0, 0.0, 400.0, 300.0]), [0.0, 200.0]);
        assert_eq!(camera([50.0, 50.0], [500.0, 100.0], [0.0, 0.0, 400.0, 300.0]), [-50.0, 0.0]);
    }

    #[test]
    fn a_map_with_bad_numbers_is_mended_and_one_that_leads_nowhere_is_not_a_map() {
        let mut m = map();
        (m.zoom, m.speed, m.tile, m.bounds) = (f32::NAN, -5.0, 0.0, Some([5.0, 0.0, 1.0, 9.0]));
        assert!(m.check());
        assert_eq!((m.zoom, m.speed, m.tile, m.bounds), (4.0, 0.5, 4.0, None));
        m.spots.retain(|s| !s.does_something());
        assert!(!m.check() && !Map::default().check());
        assert!(serde_json::from_str::<Map>(r#"{"paredes": []}"#).is_err());
    }
}
