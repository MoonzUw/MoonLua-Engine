//! O mapa de nomes do mundo de faz de conta: campos de um objeto, variáveis de uma função, funções de um script.
//!
//! A montagem de uma música pergunta milhões de campos pelo nome. O sorteio de sempre do `HashMap` existe para aguentar chaves mal
//! intencionadas, e sozinho gastava a maior parte do tempo de carga. Aqui os nomes são poucos por objeto e saem de um script com limite de
//! contas: basta espalhá-los.

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::rc::Rc;

pub type Names<V> = HashMap<Rc<str>, V, BuildHasherDefault<NameHasher>>;

#[derive(Default)]
pub struct NameHasher(u64);

/// Ímpar e com os bits espalhados: a parte de fora da proporção áurea em 64 bits.
const MIX: u64 = 0x9E37_79B9_7F4A_7C15;

impl NameHasher {
    fn mix(&mut self, v: u64) {
        self.0 = (self.0.rotate_left(23) ^ v).wrapping_mul(MIX);
    }
}

impl Hasher for NameHasher {
    fn write(&mut self, bytes: &[u8]) {
        let mut rest = bytes;
        while let Some((word, more)) = rest.split_first_chunk::<8>() {
            self.mix(u64::from_le_bytes(*word));
            rest = more;
        }
        if !rest.is_empty() {
            let mut word = [0; 8];
            word[..rest.len()].copy_from_slice(rest);
            self.mix(u64::from_le_bytes(word));
        }
        self.mix(bytes.len() as u64);
    }

    /// O fim de texto que o `str` acrescenta: o tamanho já entrou na conta.
    fn write_u8(&mut self, _: u8) {}

    fn finish(&self) -> u64 {
        // O `HashMap` usa os bits de cima e os de baixo.
        self.0 ^ (self.0 >> 32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::hash::BuildHasher;

    #[test]
    fn names_that_look_alike_are_told_apart() {
        let b = BuildHasherDefault::<NameHasher>::default();
        let names: Vec<String> = (0..4000).map(|i| format!("campo{i}")).chain(["x", "y", "", "alpha", "scale.x", "scale.y", "scrollFactor"].map(String::from)).collect();
        let seen: std::collections::BTreeSet<u64> = names.iter().map(|n| b.hash_one(n.as_str())).collect();
        assert_eq!(seen.len(), names.len());
        let mut m = Names::default();
        for (i, n) in names.iter().enumerate() {
            m.insert(n.as_str().into(), i);
        }
        assert!(names.iter().enumerate().all(|(i, n)| m.get(n.as_str()) == Some(&i)));
    }
}
