//! O que o gateway pede para o campo `secure`: AES-128 em CBC (PKCS#7), IV aleatório na frente, tudo em Base64.
//!
//! Só cifra, sem crate nova. Segundo o próprio Newgrounds isto só disfarça o tráfego: a chave vai junto com o jogo. Não
//! use para guardar segredos.

use std::hash::{BuildHasher, Hasher, RandomState};

type Block = [u8; 16];

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const SBOX: [u8; 256] = sbox();

const fn double(x: u8) -> u8 {
    (x << 1) ^ (if x & 0x80 != 0 { 0x1b } else { 0 })
}

/// Percorre o corpo com o gerador 3 (`p`) e o inverso dele (`q`), aplicando a transformação afim.
const fn sbox() -> [u8; 256] {
    let mut s = [0u8; 256];
    s[0] = 0x63;
    let (mut p, mut q) = (1u8, 1u8);
    loop {
        p ^= double(p);
        q ^= q << 1;
        q ^= q << 2;
        q ^= q << 4;
        if q & 0x80 != 0 {
            q ^= 0x09;
        }
        s[p as usize] = q ^ q.rotate_left(1) ^ q.rotate_left(2) ^ q.rotate_left(3) ^ q.rotate_left(4) ^ 0x63;
        if p == 1 {
            return s;
        }
    }
}

fn xor(a: &mut Block, b: &Block) {
    a.iter_mut().zip(b).for_each(|(a, b)| *a ^= b);
}

/// Próxima chave de rodada.
fn next_key(k: &Block, rcon: u8) -> Block {
    let mut n = *k;
    for i in 0..4 {
        n[i] ^= SBOX[k[12 + (i + 1) % 4] as usize];
    }
    n[0] ^= rcon;
    for i in 4..16 {
        n[i] ^= n[i - 4];
    }
    n
}

fn encrypt_block(key: &Block, b: &mut Block) {
    let (mut k, mut rcon) = (*key, 1u8);
    xor(b, &k);
    for round in 1..=10 {
        // SubBytes + ShiftRows.
        let old = *b;
        for (i, v) in b.iter_mut().enumerate() {
            *v = SBOX[old[(i + 4 * (i % 4)) % 16] as usize];
        }
        if round < 10 {
            for c in b.chunks_exact_mut(4) {
                let (all, first) = (c[0] ^ c[1] ^ c[2] ^ c[3], c[0]);
                for i in 0..4 {
                    let next = if i == 3 { first } else { c[i + 1] };
                    c[i] ^= all ^ double(c[i] ^ next);
                }
            }
        }
        k = next_key(&k, rcon);
        rcon = double(rcon);
        xor(b, &k);
    }
}

/// IV + texto cifrado.
fn cbc(key: &Block, iv: Block, text: &[u8]) -> Vec<u8> {
    let pad = 16 - text.len() % 16;
    let mut plain = text.to_vec();
    plain.resize(text.len() + pad, pad as u8);
    let (mut out, mut last) = (iv.to_vec(), iv);
    for chunk in plain.chunks_exact(16) {
        last.iter_mut().zip(chunk).for_each(|(a, b)| *a ^= b);
        encrypt_block(key, &mut last);
        out.extend_from_slice(&last);
    }
    out
}

/// A `std` semeia o `RandomState` com o gerador do sistema.
fn random_iv() -> Block {
    let half = || RandomState::new().build_hasher().finish().to_le_bytes();
    let mut iv = [0; 16];
    iv[..8].copy_from_slice(&half());
    iv[8..].copy_from_slice(&half());
    iv
}

pub(super) fn secure(key: &Block, text: &str) -> String {
    to_base64(&cbc(key, random_iv(), text.as_bytes()))
}

fn to_base64(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = c.iter().fold(0u32, |n, b| n << 8 | u32::from(*b)) << (8 * (3 - c.len()));
        for i in 0..4 {
            out.push(if i <= c.len() { ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

/// A chave do painel (Base64 de 16 bytes). `None` = outro formato.
pub(super) fn parse_key(text: &str) -> Option<Block> {
    let digits = text.trim().strip_suffix("==").filter(|t| t.len() == 22)?;
    let (mut key, mut n, mut bits, mut at) = ([0u8; 16], 0u32, 0, 0);
    for c in digits.bytes() {
        n = n << 6 | ALPHABET.iter().position(|a| *a == c)? as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            *key.get_mut(at)? = (n >> bits) as u8;
            at += 1;
        }
    }
    Some(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "K34VFiiu0qar9xWICc9PPA==";

    fn iv() -> Block {
        std::array::from_fn(|i| i as u8)
    }

    #[test]
    fn block_matches_fips_197() {
        // FIPS 197, apêndice C.1.
        let mut b: Block = std::array::from_fn(|i| (i * 0x11) as u8);
        encrypt_block(&iv(), &mut b);
        assert_eq!(b, [0x69, 0xc4, 0xe0, 0xd8, 0x6a, 0x7b, 0x04, 0x30, 0xd8, 0xcd, 0xb7, 0x80, 0x70, 0xb4, 0xc5, 0x5a]);
    }

    #[test]
    fn message_matches_openssl() {
        // printf '{"component":"x"}' | openssl enc -aes-128-cbc -K 2b7e...4f3c -iv 0001...0e0f
        let key = parse_key(KEY).expect("chave");
        assert_eq!(to_base64(&cbc(&key, iv(), br#"{"component":"x"}"#)), "AAECAwQFBgcICQoLDA0OD5QNB1Lw4kcK17yw2JmKw4HM6wU0bLR8B9YKHM/2a1Rr");
        // Bloco exato ganha um bloco inteiro de preenchimento.
        assert_eq!(cbc(&key, iv(), &[0; 16]).len(), 48);
    }

    #[test]
    fn base64_padding() {
        assert_eq!(["", "f", "fo", "foo"].map(|t| to_base64(t.as_bytes())), ["", "Zg==", "Zm8=", "Zm9v"]);
    }

    #[test]
    fn only_a_16_byte_key_is_accepted() {
        assert_eq!(parse_key(&format!(" {KEY}\n")).expect("chave")[..3], [0x2b, 0x7e, 0x15]);
        for k in ["", "abc", "K34VFiiu0qar9xWICc9PPA", "K34VFiiu0qar9xWICc9P*A==", "K34VFiiu0qar9xWICc9PPAAA=="] {
            assert!(parse_key(k).is_none(), "{k}");
        }
    }

    #[test]
    fn every_message_gets_its_own_iv() {
        let key = parse_key(KEY).expect("chave");
        assert_ne!(secure(&key, "a"), secure(&key, "a"));
    }
}
