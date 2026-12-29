//! Quem é a GF de cada música, quando o chart não diz direito: `data/songcast.json`, do mod ou do overlay dele.
//!
//! Alguns mods da Psych leem só o `player3` do chart e deixam um `gfVersion` velho ao lado; a engine, como a Psych, lê o
//! `gfVersion` e punha em cena a GF errada (com as caixas de som, espremida atrás do BF). O arquivo diz a certa por pasta de música:
//!
//! ```json
//! {"girlfriend": {"its-a-me": "gfexenew", "demise": ""}}
//! ```
//!
//! Vazio = a música não tem GF. Sem o JSON ou a folha da que ele pede, fica a do chart, com um `WARN`.

use crate::character::CharacterData;
use crate::chart::Chart;
use crate::encounter::Asset;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::Path;

/// Arquivo do mod (`data/songcast.json`), só o nome.
pub const FILE: &str = "songcast.json";

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct SongCast {
    /// Pasta da música -> personagem.
    pub girlfriend: BTreeMap<String, String>,
    /// Pasta da música -> o Game Over que o mod escolhe no próprio código. O que o chart diz vale mais.
    pub game_over: BTreeMap<String, Defeat>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Defeat {
    pub character: Option<String>,
    pub sound: Option<String>,
    pub music: Option<String>,
    pub end: Option<String>,
}

impl SongCast {
    pub fn parse(text: &str) -> Option<Self> {
        serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| eprintln!("[cast] WARN: data/{FILE} ignorado: {e}")).ok()
    }

    /// Completa o Game Over de `chart`, a música da pasta `song`.
    pub fn set_defeat(&self, chart: &mut Chart, song: &str) {
        let song = crate::compat::song_path(song);
        let Some((_, d)) = self.game_over.iter().find(|(k, _)| crate::compat::song_path(k) == song) else { return };
        let to = &mut chart.files.death;
        let safe = d.character.as_ref().filter(|c| crate::script_entry::safe_name(c));
        for (own, file) in [(&mut to.character, safe), (&mut to.sound, d.sound.as_ref()), (&mut to.music, d.music.as_ref()), (&mut to.end, d.end.as_ref())] {
            if own.is_none() {
                *own = file.cloned();
            }
        }
    }

    /// Troca a GF de `chart`, a música da pasta `song`. `lacks(personagem)`: o que falta para ele aparecer. Devolve o aviso.
    pub fn set(&self, chart: &mut Chart, song: &str, lacks: &dyn Fn(&str) -> Option<String>) -> Option<String> {
        let song = crate::compat::song_path(song);
        let (_, want) = self.girlfriend.iter().find(|(k, _)| crate::compat::song_path(k) == song)?;
        let want = want.trim();
        if want.is_empty() {
            chart.gf = Some(String::new());
            return None;
        }
        let missing = if crate::script_entry::safe_name(want) { lacks(want) } else { Some("nome válido".into()) };
        let Some(missing) = missing else {
            chart.gf = Some(want.into());
            return None;
        };
        let stays = chart.gf.as_deref().unwrap_or("gf");
        Some(format!("[cast] WARN música=\"{song}\" pedido=\"{want}\" falta=\"{missing}\" ação=\"mantém {stays}\""))
    }
}

/// Aplica a `chart`, a música em `dir`, o arquivo do mod dono dela. Sem mod ou sem arquivo, nada muda.
pub fn apply(chart: &mut Chart, dir: &Path) {
    let Some(owner) = crate::assets::owner_of(dir).and_then(|i| crate::assets::mod_owners().get(i).cloned()) else { return };
    let text = crate::mods::data_file(&owner.dir, &format!("data/{FILE}")).and_then(|p| std::fs::read_to_string(p).ok());
    let (Some(cast), Some(song)) = (text.as_deref().and_then(SongCast::parse), dir.file_name()) else { return };
    let lacks = |id: &str| {
        let Some(data) = CharacterData::find_json(id) else { return Some(format!("characters/{id}.json")) };
        let image = data.image.split(',').next().unwrap_or_default().trim();
        (!crate::drift::mod_has(&owner.dir, Asset::Image(image))).then(|| format!("images/{image}.png"))
    };
    cast.set_defeat(chart, &song.to_string_lossy());
    if let Some(w) = cast.set(chart, &song.to_string_lossy(), &lacks) {
        crate::song::warn_once(w);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chart(extra: &str) -> Chart {
        Chart::from_json_str(&format!(r#"{{"song":{{"song":"Its a Me","bpm":100{extra},"notes":[{{"mustHitSection":true,"sectionNotes":[[0,1,0]]}}]}}}}"#)).expect("chart")
    }

    fn cast() -> SongCast {
        SongCast::parse(r#"{"girlfriend":{"Its a Me":"gfexenew","demise":"","ruim":"../gf"}}"#).expect("arquivo")
    }

    #[test]
    fn the_game_over_of_the_file_fills_what_the_chart_leaves_out() {
        let file = SongCast::parse(r#"{"gameOver":{"no-hope":{"character":"bfPowerdeath","sound":"POWERSTARDEATH"},"ruim":{"character":"../x"}}}"#).expect("arquivo");
        let mut c = chart(r#","gameOverSound":"meu""#);
        file.set_defeat(&mut c, "No Hope");
        assert_eq!((c.files.death.character.as_deref(), c.files.death.sound.as_deref(), c.files.death.music.as_deref()), (Some("bfPowerdeath"), Some("meu"), None));
        let mut c = chart("");
        file.set_defeat(&mut c, "ruim");
        assert_eq!(c.files.death.character, None);
    }

    #[test]
    fn the_file_beats_the_old_field_of_the_chart() {
        let mut c = chart(r#","gfVersion":"gf""#);
        assert_eq!(cast().set(&mut c, "its-a-me", &|_| None), None);
        assert_eq!(c.gf.as_deref(), Some("gfexenew"));
        assert_eq!(cast().set(&mut c, "demise", &|_| None), None);
        assert!(!c.has_girlfriend(), "vazio = sem GF");
        let mut other = chart(r#","gfVersion":"nene""#);
        assert_eq!((cast().set(&mut other, "outra", &|_| None), other.gf.as_deref()), (None, Some("nene")));
    }

    #[test]
    fn without_the_art_the_one_of_the_chart_stays() {
        let mut c = chart(r#","gfVersion":"gf""#);
        let w = cast().set(&mut c, "its-a-me", &|id| Some(format!("characters/{id}.json"))).expect("aviso");
        assert!(["WARN", "its-a-me", "characters/gfexenew.json", "mantém gf"].iter().all(|p| w.contains(p)), "{w}");
        assert_eq!(c.gf.as_deref(), Some("gf"));
        assert!(cast().set(&mut c, "ruim", &|_| None).is_some_and(|w| w.contains("nome válido")));
        assert_eq!(SongCast::parse(r#"{"gf":{}}"#), None, "um campo errado não passa calado");
    }
}
