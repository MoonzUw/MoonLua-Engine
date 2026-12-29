//! Idioma dos poucos textos que o Select escreve com fonte (o resto é arte). Quem o embute escolhe com [`set_english`].

use std::sync::atomic::{AtomicBool, Ordering};

static ENGLISH: AtomicBool = AtomicBool::new(false);

pub fn set_english(on: bool) {
    ENGLISH.store(on, Ordering::Relaxed);
}

/// `pt` até alguém escolher o inglês.
pub fn tr(pt: &'static str, en: &'static str) -> &'static str {
    if ENGLISH.load(Ordering::Relaxed) { en } else { pt }
}

#[cfg(test)]
mod tests {
    #[test]
    fn portuguese_until_someone_chooses() {
        assert_eq!(super::tr("Aleatória", "Random"), "Aleatória");
        super::set_english(true);
        assert_eq!(super::tr("Aleatória", "Random"), "Random");
        super::set_english(false);
    }
}
