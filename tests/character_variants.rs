//! Personagens variantes (`bf-car`, `gf-car`...) que um mod pede e ninguém fornece: usam o personagem comum
//! com sprite e ícone reais, não o boneco. O que o mod fornece continua vencendo a base.
//!
//! Um teste só: a pasta de trabalho e a lista de mods são globais do processo.

use std::fs;
use std::path::{Path, PathBuf};

use moonlua_engine::character::Character;
use moonlua_engine::gfx::{Filter, GfxError, Tex, TexId, TextureStore};
use moonlua_engine::healthicon::HealthIcon2D;

/// Não decodifica nada: guarda de onde veio cada textura.
#[derive(Default)]
struct Store {
    loaded: Vec<PathBuf>,
    live: usize,
}

impl TextureStore for Store {
    fn load_image(&mut self, path: &Path, _: Filter) -> Result<Tex, GfxError> {
        self.loaded.push(path.to_path_buf());
        self.live += 1;
        Ok(Tex { id: TexId(self.loaded.len() as u32), w: 300.0, h: 150.0 })
    }
    fn upload_rgba(&mut self, _: u32, _: u32, _: &[u8], _: Filter) -> Result<Tex, GfxError> {
        Err(GfxError::Size { w: 0, h: 0, reason: "não usado" })
    }
    fn release(&mut self, _: TexId) {
        self.live -= 1;
    }
}

impl Store {
    fn last(&self) -> String {
        self.loaded.last().map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_default()
    }
}

fn write(path: &str, text: &str) {
    let p = Path::new(path);
    fs::create_dir_all(p.parent().expect("pasta")).expect("mkdir");
    fs::write(p, text).expect("write");
}

/// JSON do v0.8 (+ folha Sparrow se `sheet`) em `root`.
fn character(root: &str, name: &str, icon: &str, sheet: bool) {
    write(
        &format!("{root}/data/characters/{name}.json"),
        &format!(
            r#"{{"assetPath": "shared:characters/{name}", "healthIcon": {{"id": "{icon}"}}, "animations": [{{"name": "idle", "prefix": "idle"}}]}}"#
        ),
    );
    if sheet {
        write(&format!("{root}/shared/images/characters/{name}.png"), "png");
        write(
            &format!("{root}/shared/images/characters/{name}.xml"),
            r#"<TextureAtlas imagePath="x.png"><SubTexture name="idle0000" x="0" y="0" width="10" height="10"/></TextureAtlas>"#,
        );
    }
}

#[test]
fn missing_variant_uses_the_plain_character() {
    let dir = std::env::temp_dir().join(format!("moonlua-variants-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("mkdir");
    std::env::set_current_dir(&dir).expect("chdir");

    // Base no layout real: dados em `preload/`, imagens em `shared/`.
    for n in ["bf", "gf"] {
        character("assets", n, n, true);
        fs::create_dir_all("assets/preload/data/characters").expect("mkdir");
        fs::rename(format!("assets/data/characters/{n}.json"), format!("assets/preload/data/characters/{n}.json")).expect("mv");
        write(&format!("assets/preload/images/icons/icon-{n}.png"), "png");
    }
    write("assets/preload/images/icons/icon-face.png", "png");
    character("mods/M", "bf-own", "bf-own", true); // variante completa no mod
    character("mods/M", "bf-half", "special", false); // só o JSON, sem o gráfico
    write("mods/M/_merge/data/characters/bf.json", r#"[{"op": "add", "path": "/animations/-", "value": {}}]"#);

    let mut st = Store::default();
    for (name, sheet, icon) in [
        ("bf", "assets/shared/images/characters/bf.png", "bf"),
        ("bf-car", "assets/shared/images/characters/bf.png", "bf"),
        ("gf-car", "assets/shared/images/characters/gf.png", "gf"),
        ("bf-own", "mods/M/shared/images/characters/bf-own.png", "bf-own"),
        ("bf-own-extra", "mods/M/shared/images/characters/bf-own.png", "bf-own"),
        ("bf-half", "assets/shared/images/characters/bf.png", "special"),
    ] {
        let mut c = Character::load_with(&mut st, name, true);
        assert!(c.has_sprite(), "{name} caiu no boneco");
        assert!(st.last().ends_with(sheet), "{name}: {}", st.last());
        assert_eq!((c.name.as_str(), c.data.healthicon.as_str()), (name, icon));
        c.release(&mut st);
    }

    let car = Character::load_with(&mut st, "bf-car", true).data;
    let _ = HealthIcon2D::load_with(&mut st, &car.healthicon, car.bar_color());
    assert!(st.last().ends_with("icons/icon-bf.png"), "{}", st.last());

    // Ninguém da família existe: boneco, sem textura presa.
    let live = st.live;
    assert!(!Character::load_with(&mut st, "zzz-car", false).has_sprite());
    assert_eq!(st.live, live);

    let _ = std::env::set_current_dir(std::env::temp_dir());
    let _ = fs::remove_dir_all(&dir);
}
