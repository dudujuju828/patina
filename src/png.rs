//! A minimal PNG writer (8- or 16-bit, grey or RGB) with real DEFLATE compression using fixed Huffman
//! codes and a small LZ77 matcher. No dependencies.

use std::io::Write;

fn crc32(data: &[u8]) -> u32 {
    let mut table = [0u32; 256];
    for (i, t) in table.iter_mut().enumerate() {
        let mut c = i as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
        }
        *t = c;
    }
    let mut c = 0xFFFF_FFFFu32;
    for &b in data {
        c = table[((c ^ b as u32) & 0xFF) as usize] ^ (c >> 8);
    }
    c ^ 0xFFFF_FFFF
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for chunk in data.chunks(5552) {
        for &x in chunk {
            a += x as u32;
            b += a;
        }
        a %= 65521;
        b %= 65521;
    }
    (b << 16) | a
}

struct Bits {
    out: Vec<u8>,
    acc: u64,
    n: u32,
}

impl Bits {
    fn put(&mut self, v: u32, len: u32) {
        self.acc |= (v as u64) << self.n;
        self.n += len;
        while self.n >= 8 {
            self.out.push(self.acc as u8);
            self.acc >>= 8;
            self.n -= 8;
        }
    }
    /// Huffman codes are written most-significant bit first.
    fn put_rev(&mut self, code: u32, len: u32) {
        let mut r = 0;
        for i in 0..len {
            r |= ((code >> i) & 1) << (len - 1 - i);
        }
        self.put(r, len);
    }
    fn finish(mut self) -> Vec<u8> {
        if self.n > 0 {
            self.out.push(self.acc as u8);
        }
        self.out
    }
}

fn lit(b: &mut Bits, v: u32) {
    match v {
        0..=143 => b.put_rev(0x30 + v, 8),
        144..=255 => b.put_rev(0x190 + v - 144, 9),
        256..=279 => b.put_rev(v - 256, 7),
        _ => b.put_rev(0xC0 + v - 280, 8),
    }
}

const LEN_BASE: [u32; 29] = [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
const LEN_EXTRA: [u32; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
const DIST_BASE: [u32; 30] = [1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577];
const DIST_EXTRA: [u32; 30] = [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];

/// DEFLATE with one fixed-Huffman block and a hash-chain LZ77 matcher (window 32 KB).
fn deflate(data: &[u8]) -> Vec<u8> {
    let mut b = Bits { out: Vec::with_capacity(data.len() / 3), acc: 0, n: 0 };
    b.put(1, 1); // final block
    b.put(1, 2); // fixed Huffman
    const HBITS: u32 = 15;
    let mut head = vec![u32::MAX; 1 << HBITS];
    let mut prev = vec![u32::MAX; data.len()];
    let hash = |i: usize| -> usize {
        let v = (data[i] as u32) | ((data[i + 1] as u32) << 8) | ((data[i + 2] as u32) << 16);
        (v.wrapping_mul(0x9E37_79B1) >> (32 - HBITS)) as usize
    };
    let mut i = 0;
    while i < data.len() {
        let (mut best_len, mut best_dist) = (0usize, 0usize);
        if i + 2 < data.len() {
            let h = hash(i);
            let mut cand = head[h];
            let mut tries = 8;
            while cand != u32::MAX && tries > 0 {
                let c = cand as usize;
                let dist = i - c;
                if dist > 32768 {
                    break;
                }
                let max = (data.len() - i).min(258);
                let mut l = 0;
                while l < max && data[c + l] == data[i + l] {
                    l += 1;
                }
                if l > best_len {
                    best_len = l;
                    best_dist = dist;
                    if l == max {
                        break;
                    }
                }
                cand = prev[c];
                tries -= 1;
            }
            prev[i] = head[h];
            head[h] = i as u32;
        }
        if best_len >= 3 {
            let li = LEN_BASE.iter().rposition(|&x| x as usize <= best_len).unwrap_or(0);
            lit(&mut b, 257 + li as u32);
            b.put(best_len as u32 - LEN_BASE[li], LEN_EXTRA[li]);
            let di = DIST_BASE.iter().rposition(|&x| x as usize <= best_dist).unwrap_or(0);
            b.put_rev(di as u32, 5);
            b.put(best_dist as u32 - DIST_BASE[di], DIST_EXTRA[di]);
            for k in i + 1..i + best_len {
                if k + 2 < data.len() {
                    let h = hash(k);
                    prev[k] = head[h];
                    head[h] = k as u32;
                }
            }
            i += best_len;
        } else {
            lit(&mut b, data[i] as u32);
            i += 1;
        }
    }
    lit(&mut b, 256);
    b.finish()
}

/// Write a PNG. `channels` is 1 (grey) or 3 (RGB); `samples` holds 0..1 values, row by row.
pub fn write(path: &std::path::Path, w: usize, h: usize, channels: usize, bits16: bool, samples: &[f32]) -> std::io::Result<()> {
    let bpp = channels * if bits16 { 2 } else { 1 };
    let mut raw = Vec::with_capacity(h * (w * bpp + 1));
    for y in 0..h {
        // PNG "sub" filter: store each byte minus the one a pixel to the left. Smooth images compress far better.
        raw.push(1u8);
        let start = raw.len();
        for x in 0..w * channels {
            let v = samples[y * w * channels + x].clamp(0.0, 1.0);
            if bits16 {
                let q = (v * 65535.0 + 0.5) as u16;
                raw.extend_from_slice(&q.to_be_bytes());
            } else {
                raw.push((v * 255.0 + 0.5) as u8);
            }
        }
        for k in (bpp..w * bpp).rev() {
            raw[start + k] = raw[start + k].wrapping_sub(raw[start + k - bpp]);
        }
    }
    let mut z = vec![0x78, 0x01];
    z.extend(deflate(&raw));
    z.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut f = std::io::BufWriter::new(std::fs::File::create(path)?);
    f.write_all(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A])?;
    let chunk = |f: &mut std::io::BufWriter<std::fs::File>, kind: &[u8], data: &[u8]| -> std::io::Result<()> {
        f.write_all(&(data.len() as u32).to_be_bytes())?;
        let mut c = kind.to_vec();
        c.extend_from_slice(data);
        f.write_all(&c)?;
        f.write_all(&crc32(&c).to_be_bytes())
    };
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&(w as u32).to_be_bytes());
    ihdr.extend_from_slice(&(h as u32).to_be_bytes());
    ihdr.extend_from_slice(&[if bits16 { 16 } else { 8 }, if channels == 3 { 2 } else { 0 }, 0, 0, 0]);
    chunk(&mut f, b"IHDR", &ihdr)?;
    chunk(&mut f, b"IDAT", &z)?;
    chunk(&mut f, b"IEND", &[])?;
    f.flush()
}
