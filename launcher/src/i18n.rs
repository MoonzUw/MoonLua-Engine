//! Idiomas do launcher e do instalador: `en` (padrão), `pt` e `es`.
//!
//! Os textos ficam ao lado do código que os usa, com as três versões lado a lado:
//! `tr!(lang, "en {x}", "pt {x}", "es {x}")` devolve `String` e `ts!(lang, "en", "pt", "es")` devolve `&'static str`.
//! Trocar `Config::language` vale na hora: nada é guardado já traduzido, exceto linhas que já foram para o console.

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    #[default]
    En,
    Pt,
    Es,
}

impl Lang {
    pub const ALL: [Lang; 3] = [Lang::Pt, Lang::En, Lang::Es];

    /// Código gravado no `launcher.toml`.
    #[cfg(test)]
    pub fn id(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Pt => "pt",
            Lang::Es => "es",
        }
    }
    pub fn short(self) -> &'static str {
        match self {
            Lang::En => "EN",
            Lang::Pt => "PT",
            Lang::Es => "ES",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Lang::En => "English",
            Lang::Pt => "Português",
            Lang::Es => "Español",
        }
    }
}

/// `String` no idioma pedido; aceita argumentos de `format!` (os três textos devem usar os mesmos).
macro_rules! tr {
    ($l:expr, $en:literal, $pt:literal, $es:literal $(, $a:expr)* $(,)?) => {
        match $l {
            $crate::i18n::Lang::En => format!($en $(, $a)*),
            $crate::i18n::Lang::Pt => format!($pt $(, $a)*),
            $crate::i18n::Lang::Es => format!($es $(, $a)*),
        }
    };
}

/// `&'static str` no idioma pedido.
macro_rules! ts {
    ($l:expr, $en:expr, $pt:expr, $es:expr $(,)?) => {
        match $l {
            $crate::i18n::Lang::En => $en,
            $crate::i18n::Lang::Pt => $pt,
            $crate::i18n::Lang::Es => $es,
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_english_and_ids_roundtrip() {
        assert_eq!(Lang::default(), Lang::En);
        for l in Lang::ALL {
            assert_eq!(toml::from_str::<std::collections::BTreeMap<String, Lang>>(&format!("language = \"{}\"", l.id())).ok().and_then(|m| m.get("language").copied()), Some(l));
        }
    }

    #[test]
    fn macros_pick_the_language() {
        let n = 3;
        assert_eq!(tr!(Lang::En, "{n} files", "{n} arquivos", "{n} archivos"), "3 files");
        assert_eq!(tr!(Lang::Pt, "{} files", "{} arquivos", "{} archivos", n), "3 arquivos");
        assert_eq!(ts!(Lang::Es, "Home", "Início", "Inicio"), "Inicio");
    }
}
