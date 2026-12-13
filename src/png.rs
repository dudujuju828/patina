//! A minimal PNG writer (8- or 16-bit, grey or RGB) with real DEFLATE compression using fixed Huffman
//! codes and a small LZ77 matcher. No dependencies.

fn crc_table() -> &'static [u32; 256] {
    static T: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        let mut table = [0u32; 256];
        for (i, t) in table.iter_mut().enumerate() {
            let mut c = i as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            }
            *t = c;
        }
        table
    })
}

fn crc32(parts: &[&[u8]]) -> u32 {
    let table = crc_table();
    let mut c = 0xFFFF_FFFFu32;
    for data in parts {
        for &b in data.iter() {
            c = table[((c ^ b as u32) & 0xFF) as usize] ^ (c >> 8);
        }
    }
    c ^ 0xFFFF_FFFF
}

const MOD: u32 = 65521;

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for chunk in data.chunks(5552) {
        for &x in chunk {
            a += x as u32;
            b += a;
        }
        a %= MOD;
        b %= MOD;
    }
    (b << 16) | a
}

/// Adler-32 of A followed by B, from adler(A), adler(B) and B's length (as zlib's adler32_combine).
fn adler32_combine(a1: u32, a2: u32, len2: usize) -> u32 {
    let rem = (len2 % MOD as usize) as u64;
    let (s1a, s2a) = ((a1 & 0xFFFF) as u64, (a1 >> 16) as u64);
    let (s1b, s2b) = ((a2 & 0xFFFF) as u64, (a2 >> 16) as u64);
    let m = MOD as u64;
    let s1 = (s1a + s1b + m - 1) % m;
    let s2 = (s2a + s2b + rem * s1a % m + m - rem) % m;
    ((s2 << 16) | s1) as u32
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

/// One piece of a DEFLATE stream: a non-final fixed-Huffman block with LZ77 matches inside the piece,
/// ended by an empty stored block so the piece finishes on a byte boundary. Pieces made this way can be
/// compressed on different threads and simply concatenated (the same trick pigz uses).
fn deflate_piece(data: &[u8]) -> Vec<u8> {
    let mut b = Bits { out: Vec::with_capacity(data.len() / 3 + 16), acc: 0, n: 0 };
    b.put(0, 1); // not the final block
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
    b.put(0, 1); // empty stored block: not final,
    b.put(0, 2); // type 0,
    let mut out = b.finish(); // padded to a byte,
    out.extend_from_slice(&[0, 0, 0xFF, 0xFF]); // length 0
    out
}

/// Uncompressed DEFLATE piece (stored blocks): for when writing speed matters more than file size.
fn store_piece(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + data.len() / 65535 * 5 + 5);
    for c in data.chunks(65535) {
        out.push(0); // not final, stored (the 3 header bits, then padding to the byte)
        out.extend_from_slice(&(c.len() as u16).to_le_bytes());
        out.extend_from_slice(&(!(c.len() as u16)).to_le_bytes());
        out.extend_from_slice(c);
    }
    out
}

/// Write a PNG. `channels` is 1 (grey) or 3 (RGB); `samples` holds 0..1 values, row by row.
/// `compress`: false writes stored (uncompressed) data, several times faster but much larger.
/// Filtering, compression and checksums all run in parallel; the image data is split across several
/// IDAT chunks, one per compressed piece, which every PNG reader accepts.
pub fn write(path: &std::path::Path, w: usize, h: usize, channels: usize, bits16: bool, samples: &[f32], compress: bool) -> std::io::Result<()> {
    std::fs::write(path, encode(w, h, channels, bits16, samples, compress))
}

/// The PNG file's bytes (see `write`).
pub fn encode(w: usize, h: usize, channels: usize, bits16: bool, samples: &[f32], compress: bool) -> Vec<u8> {
    let bpp = channels * if bits16 { 2 } else { 1 };
    let stride = w * bpp + 1;
    let mut raw = vec![0u8; h * stride];
    crate::par::rows(&mut raw, stride, |y, row| {
        // PNG "sub" filter: store each byte minus the one a pixel to the left. Smooth images compress far better.
        row[0] = 1;
        let src = &samples[y * w * channels..(y + 1) * w * channels];
        for (x, &v) in src.iter().enumerate() {
            let v = v.clamp(0.0, 1.0);
            if bits16 {
                let q = (v * 65535.0 + 0.5) as u16;
                row[1 + 2 * x..3 + 2 * x].copy_from_slice(&q.to_be_bytes());
            } else {
                row[1 + x] = (v * 255.0 + 0.5) as u8;
            }
        }
        for k in (bpp..w * bpp).rev() {
            row[1 + k] = row[1 + k].wrapping_sub(row[1 + k - bpp]);
        }
    });
    // A fixed piece size, so the same image gives the same bytes on any machine and thread count.
    let piece = 1 << 17;
    let pieces: Vec<&[u8]> = raw.chunks(piece).collect();
    // Each piece: (compressed bytes, adler32 of its raw bytes).
    let done: std::sync::Mutex<Vec<(usize, Vec<u8>, u32)>> = std::sync::Mutex::new(Vec::new());
    crate::par::for_range(pieces.len(), 1, &|a, b| {
        for i in a..b {
            let z = if compress { deflate_piece(pieces[i]) } else { store_piece(pieces[i]) };
            let ad = adler32(pieces[i]);
            done.lock().unwrap().push((i, z, ad));
        }
    });
    let mut done = done.into_inner().unwrap();
    done.sort_by_key(|d| d.0);
    let mut adler = 1u32;
    for (i, _, ad) in &done {
        adler = adler32_combine(adler, *ad, pieces[*i].len());
    }
    // IDAT chunks: zlib header + piece 0, the other pieces, then the final empty block + Adler-32.
    let mut chunks: Vec<Vec<u8>> = done.into_iter().map(|d| d.1).collect();
    chunks[0].splice(0..0, [0x78u8, 0x01]);
    let mut tail = {
        let mut b = Bits { out: Vec::new(), acc: 0, n: 0 };
        b.put(1, 1); // final block
        b.put(1, 2); // fixed Huffman
        lit(&mut b, 256); // empty
        b.finish()
    };
    tail.extend_from_slice(&adler.to_be_bytes());
    chunks.push(tail);
    let crcs = crate::par::map(chunks.len(), |i| crc32(&[b"IDAT", &chunks[i]]));

    let total: usize = chunks.iter().map(|c| c.len() + 12).sum::<usize>() + 64;
    let mut f: Vec<u8> = Vec::with_capacity(total);
    f.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
    let put = |f: &mut Vec<u8>, kind: &[u8], data: &[u8], crc: u32| {
        f.extend_from_slice(&(data.len() as u32).to_be_bytes());
        f.extend_from_slice(kind);
        f.extend_from_slice(data);
        f.extend_from_slice(&crc.to_be_bytes());
    };
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&(w as u32).to_be_bytes());
    ihdr.extend_from_slice(&(h as u32).to_be_bytes());
    ihdr.extend_from_slice(&[if bits16 { 16 } else { 8 }, if channels == 3 { 2 } else { 0 }, 0, 0, 0]);
    put(&mut f, b"IHDR", &ihdr, crc32(&[b"IHDR", &ihdr]));
    for (c, crc) in chunks.iter().zip(crcs) {
        put(&mut f, b"IDAT", c, crc);
    }
    put(&mut f, b"IEND", &[], crc32(&[b"IEND"]));
    f
}
