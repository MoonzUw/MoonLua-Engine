//! Descompressor DEFLATE (RFC 1951) em fluxo, só com `std`: memória fixa, qualquer tamanho de saída.

use super::{DlError, Result};
use std::io::Read;

const WINDOW: usize = 32 * 1024;
const OUT: usize = 64 * 1024;
const MAX_MATCH: usize = 258;
/// Códigos até este tamanho saem direto da tabela.
const FAST: u32 = 10;
const MAX_BITS: usize = 15;

const BAD: DlError = DlError::BadZip("dados comprimidos corrompidos");

const LEN_BASE: [u16; 29] =
    [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
const LEN_EXTRA: [u8; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145,
    8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] =
    [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];
const CODE_ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];

struct Bits<R> {
    src: R,
    buf: Vec<u8>,
    pos: usize,
    len: usize,
    acc: u64,
    n: u32,
}

impl<R: Read> Bits<R> {
    fn next_byte(&mut self) -> Result<Option<u8>> {
        if self.pos == self.len {
            self.len = self.src.read(&mut self.buf)?;
            self.pos = 0;
            if self.len == 0 {
                return Ok(None);
            }
        }
        let b = self.buf[self.pos];
        self.pos += 1;
        Ok(Some(b))
    }

    /// Enche o acumulador com o que houver (no fim da entrada sobram menos bits).
    fn refill(&mut self) -> Result<()> {
        while self.n <= 56 {
            let Some(b) = self.next_byte()? else { break };
            self.acc |= u64::from(b) << self.n;
            self.n += 8;
        }
        Ok(())
    }

    fn drop_bits(&mut self, k: u32) -> Result<()> {
        if k > self.n {
            return Err(BAD);
        }
        self.acc >>= k;
        self.n -= k;
        Ok(())
    }

    /// `k` ≤ 16.
    fn take(&mut self, k: u32) -> Result<u32> {
        if self.n < k {
            self.refill()?;
        }
        let v = (self.acc & ((1u64 << k) - 1)) as u32;
        self.drop_bits(k)?;
        Ok(v)
    }
}

/// Código de Huffman canônico: tabela para os curtos, busca por tamanho para o resto.
struct Huffman {
    /// `símbolo << 4 | tamanho`; 0 = código longo ou inexistente.
    fast: [u16; 1 << FAST],
    count: [u16; MAX_BITS + 1],
    symbol: [u16; 288],
}

impl Huffman {
    fn new(lengths: &[u8]) -> Result<Self> {
        let mut h = Self { fast: [0; 1 << FAST], count: [0; MAX_BITS + 1], symbol: [0; 288] };
        for &l in lengths {
            h.count[usize::from(l)] += 1;
        }
        let used = lengths.len() - usize::from(h.count[0]);
        h.count[0] = 0;
        let mut left = 1i32;
        for &c in &h.count[1..] {
            left = (left << 1) - i32::from(c);
            if left < 0 {
                return Err(BAD);
            }
        }
        // Incompleto só é válido com no máximo um código (bloco sem distâncias).
        if left > 0 && used > 1 {
            return Err(BAD);
        }
        let mut offs = [0u16; MAX_BITS + 2];
        let mut next = [0u32; MAX_BITS + 2];
        for l in 1..=MAX_BITS {
            offs[l + 1] = offs[l] + h.count[l];
            next[l + 1] = (next[l] + u32::from(h.count[l])) << 1;
        }
        for (sym, &l) in lengths.iter().enumerate().filter(|(_, l)| **l != 0) {
            let l = usize::from(l);
            h.symbol[usize::from(offs[l])] = sym as u16;
            offs[l] += 1;
            let code = next[l];
            next[l] += 1;
            if l as u32 <= FAST {
                let first = (code.reverse_bits() >> (32 - l)) as usize;
                for slot in h.fast[first..].iter_mut().step_by(1 << l) {
                    *slot = ((sym as u16) << 4) | l as u16;
                }
            }
        }
        Ok(h)
    }

    #[inline]
    fn decode<R: Read>(&self, b: &mut Bits<R>) -> Result<usize> {
        if b.n < MAX_BITS as u32 {
            b.refill()?;
        }
        let e = self.fast[(b.acc & ((1 << FAST) - 1)) as usize];
        if e != 0 {
            b.drop_bits(u32::from(e & 15))?;
            return Ok(usize::from(e >> 4));
        }
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for l in 1..=MAX_BITS {
            code |= ((b.acc >> (l - 1)) & 1) as i32;
            let count = i32::from(self.count[l]);
            if code - count < first {
                b.drop_bits(l as u32)?;
                return Ok(usize::from(self.symbol[(index + code - first) as usize]));
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err(BAD)
    }
}

/// Saída com a janela de 32 KiB na frente do que ainda não foi entregue.
struct Output<'a> {
    buf: Vec<u8>,
    /// Fim do que foi escrito e começo do que falta entregar.
    end: usize,
    sent: usize,
    sink: &'a mut dyn FnMut(&[u8]) -> Result<()>,
}

impl Output<'_> {
    fn flush(&mut self) -> Result<()> {
        (self.sink)(&self.buf[self.sent..self.end])?;
        self.sent = self.end;
        Ok(())
    }

    /// Garante espaço para mais um símbolo.
    #[inline]
    fn room(&mut self) -> Result<()> {
        if self.end >= OUT {
            self.flush()?;
            self.buf.copy_within(self.end - WINDOW..self.end, 0);
            self.end = WINDOW;
            self.sent = WINDOW;
        }
        Ok(())
    }

    #[inline]
    fn byte(&mut self, b: u8) -> Result<()> {
        self.room()?;
        self.buf[self.end] = b;
        self.end += 1;
        Ok(())
    }

    #[inline]
    fn copy(&mut self, dist: usize, len: usize) -> Result<()> {
        self.room()?;
        // Antes do 1º giro, `end` é tudo que já saiu; depois, a janela inteira está no buffer.
        if dist > self.end {
            return Err(BAD);
        }
        let from = self.end - dist;
        if dist >= len {
            self.buf.copy_within(from..from + len, self.end);
        } else {
            for i in 0..len {
                self.buf[self.end + i] = self.buf[from + i];
            }
        }
        self.end += len;
        Ok(())
    }
}

/// Descomprime `src` inteiro, entregando a saída aos pedaços. Erro do `sink` interrompe.
pub fn inflate(src: impl Read, sink: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<()> {
    let mut b = Bits { src, buf: vec![0; 32 * 1024], pos: 0, len: 0, acc: 0, n: 0 };
    let mut out = Output { buf: vec![0; OUT + MAX_MATCH], end: 0, sent: 0, sink };
    loop {
        let last = b.take(1)? == 1;
        match b.take(2)? {
            0 => stored(&mut b, &mut out)?,
            1 => {
                let mut l = [8u8; 288];
                l[144..256].fill(9);
                l[256..280].fill(7);
                // 30 e 31 completam o código, mas são inválidos como distância.
                block(&mut b, &mut out, &Huffman::new(&l)?, &Huffman::new(&[5u8; 32])?)?;
            }
            2 => {
                let (lit, dist) = dynamic(&mut b)?;
                block(&mut b, &mut out, &lit, &dist)?;
            }
            _ => return Err(BAD),
        }
        if last {
            return out.flush();
        }
    }
}

fn stored<R: Read>(b: &mut Bits<R>, out: &mut Output) -> Result<()> {
    b.drop_bits(b.n % 8)?;
    let len = b.take(16)?;
    if b.take(16)? != len ^ 0xFFFF {
        return Err(BAD);
    }
    for _ in 0..len {
        let v = b.take(8)? as u8;
        out.byte(v)?;
    }
    Ok(())
}

fn dynamic<R: Read>(b: &mut Bits<R>) -> Result<(Huffman, Huffman)> {
    let nlen = b.take(5)? as usize + 257;
    let ndist = b.take(5)? as usize + 1;
    let ncode = b.take(4)? as usize + 4;
    if nlen > 286 || ndist > 30 {
        return Err(BAD);
    }
    let mut code = [0u8; 19];
    for &i in &CODE_ORDER[..ncode] {
        code[i] = b.take(3)? as u8;
    }
    let code = Huffman::new(&code)?;
    let mut lens = [0u8; 286 + 30];
    let total = nlen + ndist;
    let mut i = 0;
    while i < total {
        let (value, times) = match code.decode(b)? {
            s @ 0..=15 => (s as u8, 1),
            16 if i > 0 => (lens[i - 1], 3 + b.take(2)?),
            17 => (0, 3 + b.take(3)?),
            18 => (0, 11 + b.take(7)?),
            _ => return Err(BAD),
        };
        let end = i + times as usize;
        lens.get_mut(i..end).filter(|_| end <= total).ok_or(BAD)?.fill(value);
        i = end;
    }
    // Sem o símbolo de fim o bloco nunca acabaria.
    if lens[256] == 0 {
        return Err(BAD);
    }
    Ok((Huffman::new(&lens[..nlen])?, Huffman::new(&lens[nlen..total])?))
}

fn block<R: Read>(b: &mut Bits<R>, out: &mut Output, lit: &Huffman, dist: &Huffman) -> Result<()> {
    loop {
        let s = lit.decode(b)?;
        if s < 256 {
            out.byte(s as u8)?;
            continue;
        }
        if s == 256 {
            return Ok(());
        }
        let s = s - 257;
        let len = usize::from(*LEN_BASE.get(s).ok_or(BAD)?) + b.take(u32::from(LEN_EXTRA[s]))? as usize;
        let d = dist.decode(b)?;
        let d = usize::from(*DIST_BASE.get(d).ok_or(BAD)?) + b.take(u32::from(DIST_EXTRA[d]))? as usize;
        out.copy(d, len)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(data: &[u8]) -> Result<Vec<u8>> {
        let mut v = Vec::new();
        inflate(data, &mut |c| {
            v.extend_from_slice(c);
            Ok(())
        })?;
        Ok(v)
    }

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len() / 2).map(|i| u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).expect("hex")).collect()
    }

    // Gerados com o zlib (Python, nível 9).
    const FIXED: &str = "4b4c4a4e44450a699915f9600200";
    const DYNAMIC: &str = "2591c901c43008035ba10473184cff8ded28fb3209020671ccad6ccddbe25ab6d55a973d373fc73c78abc8a2582468e2f2beb58c424f35ba2ade577663ed4e5ba36bdee17bf8ffc82fba6df5a5d00f1ddc69e5eae941734f4d298dbb9adb0268910c44fe4a0c10c611858b38ce5ae4298b3a0e1915d18a46ff9eb28b2e5591f41734e449bf2c3aa766e4302d1f737321a8034b89aa12be2a48ab61aed1b65ae31ef6b9ae85531b93b1ab9def285afef5214b95e326157da9eda14b3ffacdb932878a61a6cd65ee0c04b3b03c59ff02be57ba45c3fc1ef4ab3d501041899b6cb9ef7cb7925927beb88e0c6e14d88cd85d75ee918a4b3e7acb527f7237fe974e791e57f6c7e812b1df51befb64ddef40ba5aae0e58de6e3f";

    fn squares() -> Vec<u8> {
        (0..120).map(|i| format!("{} ", i * i)).collect::<String>().into_bytes()
    }

    #[test]
    fn decodes_the_three_block_types() {
        assert_eq!(run(&hex(FIXED)), Ok(b"abcabcabcabcabcabc fixo fixo".to_vec()));
        assert_eq!(run(&hex(DYNAMIC)), Ok(squares()));
        assert_eq!(run(&[1, 3, 0, 0xFC, 0xFF, b'a', b'b', b'c']), Ok(b"abc".to_vec()));
    }

    #[test]
    fn long_outputs_cross_the_window() {
        // Vários blocos "stored" de 65535 bytes, depois o fim.
        let mut data = Vec::new();
        let mut want = Vec::new();
        for k in 0..5u32 {
            data.extend_from_slice(&[u8::from(k == 4), 0xFF, 0xFF, 0, 0]);
            let part: Vec<u8> = (0..65535u32).map(|i| (i.wrapping_mul(31) ^ k) as u8).collect();
            data.extend_from_slice(&part);
            want.extend_from_slice(&part);
        }
        assert!(run(&data) == Ok(want));
    }

    #[test]
    fn broken_streams_are_errors() {
        let good = hex(DYNAMIC);
        for cut in 0..good.len() {
            assert!(run(&good[..cut]).is_err(), "cortado em {cut}");
        }
        // Cada bit trocado: qualquer resultado serve, menos panic ou laço infinito.
        for i in 0..good.len() * 8 {
            let mut bad = good.clone();
            bad[i / 8] ^= 1 << (i % 8);
            let _ = run(&bad);
        }
        assert!(run(&[7]).is_err(), "tipo 3");
        assert!(run(&[1, 3, 0, 0, 0]).is_err(), "tamanho sem o complemento");
        // Distância para antes do começo da saída (bloco fixo: casamento logo de cara).
        assert!(run(&[0x03 | 0x20 << 2, 0, 0, 0]).is_err());
    }

    #[test]
    fn sink_error_stops() {
        assert_eq!(inflate(&hex(FIXED)[..], &mut |_| Err(DlError::Cancelled)), Err(DlError::Cancelled));
    }
}
