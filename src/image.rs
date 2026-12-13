//! Reading reference pictures: PNG (every colour type and bit depth, interlaced or not) and baseline
//! JPEG (Huffman, any chroma subsampling, restart markers, grey or colour). Dependency-free, and
//! written so that a damaged or hostile file gives an error, never a panic or a huge allocation.
//!
//! Only statistics are taken from a reference, so a large picture is read at about 1000-1500 px
//! (pixels averaged 2 x 2 or 4 x 4; a JPEG over 12000 px from each block's average), which also keeps
//! the memory a damaged or hostile file can claim small.

/// An image in sRGB 0..1, with alpha (1 where the file has none).
pub struct Image {
    pub w: usize,
    pub h: usize,
    pub rgb: Vec<[f32; 3]>,
    pub alpha: Vec<f32>,
}

const MAX_PIXELS: usize = 120_000_000;
/// The most uncompressed PNG data read (a tiny compressed file can claim far more).
const MAX_RAW: usize = 400 << 20;

/// Pictures are read at about this many pixels on their longer side, at most (statistics only).
const READ_SIDE: usize = 1536;

/// How many pixels to average along each side so the longer side is at most READ_SIDE: 1, 2, 4 or 8.
fn factor(w: usize, h: usize) -> usize {
    let mut f = 1;
    while f < 8 && w.max(h) / f > READ_SIDE {
        f *= 2;
    }
    f
}

pub fn read(path: &std::path::Path) -> Result<Image, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    decode(&bytes).map_err(|e| format!("{}: {e}", path.display()))
}

pub fn decode(b: &[u8]) -> Result<Image, String> {
    if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        png(b)
    } else if b.starts_with(&[0xFF, 0xD8]) {
        jpeg(b)
    } else {
        Err("not a PNG or JPEG picture".into())
    }
}

// ---------------------------------------------------------------- inflate (RFC 1951)

struct BitsLsb<'a> {
    d: &'a [u8],
    pos: usize, // in bits
}

impl BitsLsb<'_> {
    fn bit(&mut self) -> Result<u32, String> {
        let byte = *self.d.get(self.pos >> 3).ok_or("compressed data ends early")?;
        let v = (byte >> (self.pos & 7)) & 1;
        self.pos += 1;
        Ok(v as u32)
    }
    fn bits(&mut self, n: u32) -> Result<u32, String> {
        let mut v = 0;
        for i in 0..n {
            v |= self.bit()? << i;
        }
        Ok(v)
    }
}

/// Canonical Huffman code: how many codes of each length, and the symbols in code order.
struct Huff {
    count: [u16; 16],
    sym: Vec<u16>,
}

impl Huff {
    fn new(lengths: &[u8]) -> Result<Huff, String> {
        let mut count = [0u16; 16];
        for &l in lengths {
            if l > 15 {
                return Err("bad code length".into());
            }
            count[l as usize] += 1;
        }
        count[0] = 0;
        let mut offs = [0u16; 16];
        for i in 1..15 {
            offs[i + 1] = offs[i] + count[i];
        }
        let mut sym = vec![0u16; lengths.len()];
        for (s, &l) in lengths.iter().enumerate() {
            if l != 0 {
                let o = &mut offs[l as usize];
                *sym.get_mut(*o as usize).ok_or("bad code lengths")? = s as u16;
                *o += 1;
            }
        }
        Ok(Huff { count, sym })
    }
    fn decode(&self, b: &mut BitsLsb) -> Result<u16, String> {
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for len in 1..16 {
            code |= b.bit()? as i32;
            let c = self.count[len] as i32;
            if code - c < first {
                return self.sym.get((index + code - first) as usize).copied().ok_or_else(|| "bad compressed code".to_string());
            }
            index += c;
            first += c;
            first <<= 1;
            code <<= 1;
        }
        Err("bad compressed code".into())
    }
}

const LBASE: [u16; 29] = [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
const LEXT: [u8; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
const DBASE: [u16; 30] = [1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577];
const DEXT: [u8; 30] = [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];

/// Inflate a raw deflate stream, refusing to produce more than `limit` bytes.
fn inflate(d: &[u8], limit: usize) -> Result<Vec<u8>, String> {
    let mut out: Vec<u8> = Vec::with_capacity(limit.min(1 << 26));
    let mut b = BitsLsb { d, pos: 0 };
    loop {
        let last = b.bit()?;
        match b.bits(2)? {
            0 => {
                b.pos = b.pos.div_ceil(8) * 8;
                let p = b.pos / 8;
                let hdr = d.get(p..p + 4).ok_or("stored block ends early")?;
                let len = u16::from_le_bytes([hdr[0], hdr[1]]) as usize;
                let data = d.get(p + 4..p + 4 + len).ok_or("stored block ends early")?;
                if out.len() + len > limit {
                    return Err("picture data is larger than its header says".into());
                }
                out.extend_from_slice(data);
                b.pos = (p + 4 + len) * 8;
            }
            t @ (1 | 2) => {
                let (lit, dist) = if t == 1 {
                    let mut l = [0u8; 288];
                    l[..144].fill(8);
                    l[144..256].fill(9);
                    l[256..280].fill(7);
                    l[280..].fill(8);
                    (Huff::new(&l)?, Huff::new(&[5u8; 30])?)
                } else {
                    let nlen = b.bits(5)? as usize + 257;
                    let ndist = b.bits(5)? as usize + 1;
                    let ncode = b.bits(4)? as usize + 4;
                    if nlen > 286 || ndist > 30 {
                        return Err("bad compressed block".into());
                    }
                    const ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];
                    let mut cl = [0u8; 19];
                    for &o in ORDER.iter().take(ncode) {
                        cl[o] = b.bits(3)? as u8;
                    }
                    let ch = Huff::new(&cl)?;
                    let mut lens = vec![0u8; nlen + ndist];
                    let mut i = 0;
                    while i < nlen + ndist {
                        let s = ch.decode(&mut b)?;
                        let (val, rep) = match s {
                            0..=15 => (s as u8, 1),
                            16 => (*lens.get(i.wrapping_sub(1)).ok_or("bad compressed block")?, 3 + b.bits(2)? as usize),
                            17 => (0, 3 + b.bits(3)? as usize),
                            _ => (0, 11 + b.bits(7)? as usize),
                        };
                        if i + rep > nlen + ndist {
                            return Err("bad compressed block".into());
                        }
                        lens[i..i + rep].fill(val);
                        i += rep;
                    }
                    (Huff::new(&lens[..nlen])?, Huff::new(&lens[nlen..])?)
                };
                loop {
                    let s = lit.decode(&mut b)? as usize;
                    if s < 256 {
                        if out.len() >= limit {
                            return Err("picture data is larger than its header says".into());
                        }
                        out.push(s as u8);
                    } else if s == 256 {
                        break;
                    } else {
                        let k = s - 257;
                        let len = *LBASE.get(k).ok_or("bad length code")? as usize + b.bits(LEXT[k] as u32)? as usize;
                        let ds = dist.decode(&mut b)? as usize;
                        let dd = *DBASE.get(ds).ok_or("bad distance code")? as usize + b.bits(DEXT[ds] as u32)? as usize;
                        if dd > out.len() || out.len() + len > limit {
                            return Err("bad back-reference in compressed data".into());
                        }
                        let start = out.len() - dd;
                        for j in 0..len {
                            let v = out[start + j];
                            out.push(v);
                        }
                    }
                }
            }
            _ => return Err("bad compressed block type".into()),
        }
        if last == 1 {
            return Ok(out);
        }
    }
}

// ---------------------------------------------------------------- PNG

fn png(b: &[u8]) -> Result<Image, String> {
    let mut p = 8;
    let (mut w, mut h, mut depth, mut ctype, mut interlace) = (0usize, 0usize, 0u8, 0u8, 0u8);
    let mut pal: Vec<[u8; 3]> = Vec::new();
    let mut trns: Vec<u8> = Vec::new();
    let mut idat = Vec::new();
    loop {
        let len = u32::from_be_bytes(b.get(p..p + 4).ok_or("PNG ends early")?.try_into().unwrap()) as usize;
        let ty = b.get(p + 4..p + 8).ok_or("PNG ends early")?;
        let data = b.get(p + 8..p + 8 + len).ok_or("PNG chunk ends early")?;
        match ty {
            b"IHDR" => {
                if data.len() < 13 {
                    return Err("bad PNG header".into());
                }
                w = u32::from_be_bytes(data[0..4].try_into().unwrap()) as usize;
                h = u32::from_be_bytes(data[4..8].try_into().unwrap()) as usize;
                depth = data[8];
                ctype = data[9];
                interlace = data[12];
            }
            b"PLTE" => pal = data.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect(),
            b"tRNS" => trns = data.to_vec(),
            b"IDAT" => idat.extend_from_slice(data),
            b"IEND" => break,
            _ => {}
        }
        p += 12 + len;
    }
    if w == 0 || h == 0 || w.saturating_mul(h) > MAX_PIXELS {
        return Err(format!("PNG size {w}x{h} is empty or too large"));
    }
    let ch = match ctype {
        0 => 1,
        2 => 3,
        3 => 1,
        4 => 2,
        6 => 4,
        _ => return Err(format!("unknown PNG colour type {ctype}")),
    };
    let ok_depth = match ctype {
        0 => matches!(depth, 1 | 2 | 4 | 8 | 16),
        3 => matches!(depth, 1 | 2 | 4 | 8),
        _ => matches!(depth, 8 | 16),
    };
    if !ok_depth {
        return Err(format!("PNG colour type {ctype} cannot have {depth}-bit samples"));
    }
    if ctype == 3 && pal.is_empty() {
        return Err("palette PNG without a palette".into());
    }
    if idat.len() < 2 || idat[0] & 0x0F != 8 {
        return Err("PNG data is not zlib-compressed".into());
    }
    let bits = depth as usize * ch;
    let row_bytes = |pw: usize| (pw * bits).div_ceil(8);
    // Adam7 passes: (x0, y0, dx, dy); a single pass when not interlaced.
    let passes: Vec<(usize, usize, usize, usize)> = if interlace == 1 {
        vec![(0, 0, 8, 8), (4, 0, 8, 8), (0, 4, 4, 8), (2, 0, 4, 4), (0, 2, 2, 4), (1, 0, 2, 2), (0, 1, 1, 2)]
    } else {
        vec![(0, 0, 1, 1)]
    };
    let dims: Vec<(usize, usize)> = passes.iter().map(|&(x0, y0, dx, dy)| ((w + dx - 1 - x0.min(w)) / dx, (h + dy - 1 - y0.min(h)) / dy)).collect();
    let total: usize = dims.iter().map(|&(pw, ph)| if pw == 0 || ph == 0 { 0 } else { ph * (row_bytes(pw) + 1) }).sum();
    if total > MAX_RAW {
        return Err(format!("PNG of {w} x {h} is too large to read; save a smaller copy (statistics need about {READ_SIDE} px)"));
    }
    let raw = inflate(&idat[2..], total)?;
    if raw.len() < total {
        return Err("PNG data ends early".into());
    }
    let bpp = bits.div_ceil(8).max(1);
    // Averaged f x f while reading.
    let shrink = factor(w, h);
    let (ow, oh) = (w.div_ceil(shrink), h.div_ceil(shrink));
    let mut rgb = vec![[0.0f32; 3]; ow * oh];
    let mut alpha = vec![0.0f32; ow * oh];
    let mut count = vec![0u16; ow * oh];
    let maxv = ((1u32 << depth) - 1) as f32;
    let mut at = 0;
    for (pi, &(x0, y0, dx, dy)) in passes.iter().enumerate() {
        let (pw, ph) = dims[pi];
        if pw == 0 || ph == 0 {
            continue;
        }
        let rb = row_bytes(pw);
        let mut prev = vec![0u8; rb];
        let mut cur = vec![0u8; rb];
        for y in 0..ph {
            let f = raw[at];
            cur.copy_from_slice(&raw[at + 1..at + 1 + rb]);
            at += rb + 1;
            for i in 0..rb {
                let a = if i >= bpp { cur[i - bpp] as i32 } else { 0 };
                let up = prev[i] as i32;
                let c = if i >= bpp { prev[i - bpp] as i32 } else { 0 };
                let add = match f {
                    0 => 0,
                    1 => a,
                    2 => up,
                    3 => (a + up) / 2,
                    4 => {
                        let pp = a + up - c;
                        let (pa, pb, pc) = ((pp - a).abs(), (pp - up).abs(), (pp - c).abs());
                        if pa <= pb && pa <= pc {
                            a
                        } else if pb <= pc {
                            up
                        } else {
                            c
                        }
                    }
                    _ => return Err(format!("bad PNG row filter {f}")),
                };
                cur[i] = (cur[i] as i32 + add) as u8;
            }
            let sample = |x: usize, s: usize| -> u32 {
                if depth == 16 {
                    let o = (x * ch + s) * 2;
                    (cur[o] as u32) << 8 | cur[o + 1] as u32
                } else if depth == 8 {
                    cur[x * ch + s] as u32
                } else {
                    let bit = (x * ch + s) * depth as usize;
                    ((cur[bit / 8] >> (8 - depth as usize - bit % 8)) as u32) & ((1 << depth) - 1)
                }
            };
            for x in 0..pw {
                let (ix, iy) = (x0 + x * dx, y0 + y * dy);
                if ix >= w || iy >= h {
                    continue;
                }
                let k = iy / shrink * ow + ix / shrink;
                let (c, a) = match ctype {
                    0 => {
                        let g = sample(x, 0) as f32 / maxv;
                        let a = if trns.len() >= 2 && sample(x, 0) == u16::from_be_bytes([trns[0], trns[1]]) as u32 { 0.0 } else { 1.0 };
                        ([g; 3], a)
                    }
                    2 => ([sample(x, 0) as f32 / maxv, sample(x, 1) as f32 / maxv, sample(x, 2) as f32 / maxv], 1.0),
                    3 => {
                        let i = sample(x, 0) as usize;
                        let c = *pal.get(i).ok_or("PNG pixel outside its palette")?;
                        ([c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0], trns.get(i).map_or(1.0, |&t| t as f32 / 255.0))
                    }
                    4 => {
                        let g = sample(x, 0) as f32 / maxv;
                        ([g; 3], sample(x, 1) as f32 / maxv)
                    }
                    _ => ([sample(x, 0) as f32 / maxv, sample(x, 1) as f32 / maxv, sample(x, 2) as f32 / maxv], sample(x, 3) as f32 / maxv),
                };
                for ch in 0..3 {
                    rgb[k][ch] += c[ch];
                }
                alpha[k] += a;
                count[k] += 1;
            }
            std::mem::swap(&mut prev, &mut cur);
        }
    }
    for k in 0..ow * oh {
        let n = count[k].max(1) as f32;
        rgb[k] = rgb[k].map(|v| v / n);
        alpha[k] /= n;
    }
    Ok(Image { w: ow, h: oh, rgb, alpha })
}

// ---------------------------------------------------------------- JPEG (baseline)

const ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58,
    59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

struct JHuff {
    count: [u16; 17],
    sym: Vec<u8>,
}

struct BitsMsb<'a> {
    d: &'a [u8],
    p: usize,
    acc: u32,
    n: u32,
}

impl BitsMsb<'_> {
    fn bit(&mut self) -> Result<u32, String> {
        if self.n == 0 {
            let byte = *self.d.get(self.p).ok_or("JPEG data ends early")?;
            if byte == 0xFF {
                match self.d.get(self.p + 1) {
                    Some(0) => self.p += 2,
                    // A marker: feed zeros, as decoders do, and let the caller stop.
                    _ => {
                        self.acc = 0;
                        self.n = 8;
                        return Ok(0);
                    }
                }
            } else {
                self.p += 1;
            }
            self.acc = byte as u32;
            self.n = 8;
        }
        self.n -= 1;
        Ok((self.acc >> self.n) & 1)
    }
    fn bits(&mut self, k: u32) -> Result<i32, String> {
        let mut v = 0i32;
        for _ in 0..k {
            v = (v << 1) | self.bit()? as i32;
        }
        Ok(v)
    }
    fn decode(&mut self, h: &JHuff) -> Result<u8, String> {
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for len in 1..17 {
            code |= self.bit()? as i32;
            let c = h.count[len] as i32;
            if code - c < first {
                return h.sym.get((index + code - first) as usize).copied().ok_or_else(|| "bad JPEG code".to_string());
            }
            index += c;
            first = (first + c) << 1;
            code <<= 1;
        }
        Err("bad JPEG code".into())
    }
    /// Skip to the byte after the next RSTn marker.
    fn restart(&mut self) {
        self.n = 0;
        while self.p + 1 < self.d.len() {
            if self.d[self.p] == 0xFF && (0xD0..=0xD7).contains(&self.d[self.p + 1]) {
                self.p += 2;
                return;
            }
            self.p += 1;
        }
    }
}

fn extend(v: i32, k: u32) -> i32 {
    if k == 0 {
        0
    } else if v < 1 << (k - 1) {
        v - (1 << k) + 1
    } else {
        v
    }
}

struct Comp {
    id: u8,
    h: usize,
    v: usize,
    tq: usize,
    td: usize,
    ta: usize,
}

fn idct(blk: &[f32; 64], out: &mut [f32; 64]) {
    static COS: std::sync::OnceLock<[[f32; 8]; 8]> = std::sync::OnceLock::new();
    let c = COS.get_or_init(|| {
        let mut t = [[0.0f32; 8]; 8];
        for (x, row) in t.iter_mut().enumerate() {
            for (u, v) in row.iter_mut().enumerate() {
                let cu = if u == 0 { std::f32::consts::FRAC_1_SQRT_2 } else { 1.0 };
                *v = cu * ((2 * x + 1) as f32 * u as f32 * std::f32::consts::PI / 16.0).cos() / 2.0;
            }
        }
        t
    });
    let mut tmp = [0.0f32; 64];
    for y in 0..8 {
        for x in 0..8 {
            let mut s = 0.0;
            for u in 0..8 {
                s += c[x][u] * blk[y * 8 + u];
            }
            tmp[y * 8 + x] = s;
        }
    }
    for x in 0..8 {
        for y in 0..8 {
            let mut s = 0.0;
            for v in 0..8 {
                s += c[y][v] * tmp[v * 8 + x];
            }
            out[y * 8 + x] = s;
        }
    }
}

fn jpeg(b: &[u8]) -> Result<Image, String> {
    let mut q = [[1.0f32; 64]; 4];
    let mut dc: [Option<JHuff>; 4] = [None, None, None, None];
    let mut ac: [Option<JHuff>; 4] = [None, None, None, None];
    let mut comps: Vec<Comp> = Vec::new();
    let (mut w, mut h) = (0usize, 0usize);
    let mut restart = 0usize;
    let mut adobe_rgb = false;
    let mut p = 2;
    loop {
        while b.get(p) == Some(&0xFF) && b.get(p + 1) == Some(&0xFF) {
            p += 1;
        }
        if b.get(p) != Some(&0xFF) {
            return Err("bad JPEG marker".into());
        }
        let m = *b.get(p + 1).ok_or("JPEG ends early")?;
        p += 2;
        if m == 0xD9 {
            return Err("JPEG has no image data".into());
        }
        let len = u16::from_be_bytes(b.get(p..p + 2).ok_or("JPEG ends early")?.try_into().unwrap()) as usize;
        let seg = b.get(p + 2..p + len).ok_or("JPEG segment ends early")?;
        match m {
            0xDB => {
                let mut s = seg;
                while !s.is_empty() {
                    let (pq, tq) = ((s[0] >> 4) as usize, (s[0] & 15) as usize);
                    let n = if pq == 1 { 128 } else { 64 };
                    let vals = s.get(1..1 + n).ok_or("bad JPEG quantisation table")?;
                    let t = q.get_mut(tq).ok_or("bad JPEG quantisation table")?;
                    for i in 0..64 {
                        t[ZIGZAG[i]] = if pq == 1 { u16::from_be_bytes([vals[i * 2], vals[i * 2 + 1]]) as f32 } else { vals[i] as f32 };
                    }
                    s = &s[1 + n..];
                }
            }
            0xC4 => {
                let mut s = seg;
                while !s.is_empty() {
                    let (tc, th) = (s[0] >> 4, (s[0] & 15) as usize);
                    let lens = s.get(1..17).ok_or("bad JPEG Huffman table")?;
                    let mut count = [0u16; 17];
                    for i in 0..16 {
                        count[i + 1] = lens[i] as u16;
                    }
                    let n: usize = lens.iter().map(|&x| x as usize).sum();
                    let sym = s.get(17..17 + n).ok_or("bad JPEG Huffman table")?.to_vec();
                    let t = JHuff { count, sym };
                    if th > 3 {
                        return Err("bad JPEG Huffman table".into());
                    }
                    if tc == 0 {
                        dc[th] = Some(t);
                    } else {
                        ac[th] = Some(t);
                    }
                    s = &s[17 + n..];
                }
            }
            0xC0 | 0xC1 => {
                if seg.len() < 6 || seg[0] != 8 {
                    return Err("only 8-bit JPEGs can be read".into());
                }
                h = u16::from_be_bytes([seg[1], seg[2]]) as usize;
                w = u16::from_be_bytes([seg[3], seg[4]]) as usize;
                let n = seg[5] as usize;
                for i in 0..n {
                    let c = seg.get(6 + i * 3..9 + i * 3).ok_or("bad JPEG frame header")?;
                    let (hh, vv) = ((c[1] >> 4) as usize, (c[1] & 15) as usize);
                    if !(1..=4).contains(&hh) || !(1..=4).contains(&vv) || c[2] > 3 {
                        return Err("bad JPEG sampling factors".into());
                    }
                    comps.push(Comp { id: c[0], h: hh, v: vv, tq: c[2] as usize, td: 0, ta: 0 });
                }
                if n != 1 && n != 3 {
                    return Err(format!("JPEG with {n} colour components (CMYK?) cannot be read; save it as RGB"));
                }
            }
            0xC2 | 0xC6 | 0xCA => return Err("progressive JPEG cannot be read yet; save it as PNG or as a baseline JPEG".into()),
            0xC3 | 0xC5 | 0xC7 | 0xC9 | 0xCB | 0xCD | 0xCE | 0xCF => return Err("this kind of JPEG (lossless or arithmetic-coded) cannot be read; save it as PNG".into()),
            0xDD => restart = u16::from_be_bytes(seg.get(0..2).ok_or("bad JPEG restart interval")?.try_into().unwrap()) as usize,
            0xEE => adobe_rgb = seg.len() >= 12 && &seg[0..5] == b"Adobe" && seg[11] == 0,
            0xDA => {
                if comps.is_empty() || w == 0 || h == 0 {
                    return Err("JPEG scan before its frame header".into());
                }
                if w.saturating_mul(h) > MAX_PIXELS {
                    return Err(format!("JPEG size {w}x{h} is too large"));
                }
                let ns = *seg.first().ok_or("bad JPEG scan header")? as usize;
                if ns != comps.len() {
                    return Err("JPEG scans that hold only some colour components cannot be read; save it as a baseline JPEG or PNG".into());
                }
                for i in 0..ns {
                    let s = seg.get(1 + i * 2..3 + i * 2).ok_or("bad JPEG scan header")?;
                    let c = comps.iter_mut().find(|c| c.id == s[0]).ok_or("JPEG scan names an unknown component")?;
                    c.td = (s[1] >> 4) as usize;
                    c.ta = (s[1] & 15) as usize;
                    if c.td > 3 || c.ta > 3 {
                        return Err("bad JPEG scan header".into());
                    }
                }
                return jpeg_scan(&b[p + len..], w, h, &comps, &q, &dc, &ac, restart, adobe_rgb);
            }
            _ => {}
        }
        p += len;
    }
}

#[allow(clippy::too_many_arguments)]
fn jpeg_scan(d: &[u8], w: usize, h: usize, comps: &[Comp], q: &[[f32; 64]; 4], dc: &[Option<JHuff>; 4], ac: &[Option<JHuff>; 4], restart: usize, adobe_rgb: bool) -> Result<Image, String> {
    let hmax = comps.iter().map(|c| c.h).max().unwrap_or(1);
    let vmax = comps.iter().map(|c| c.v).max().unwrap_or(1);
    let (mcux, mcuy) = (w.div_ceil(8 * hmax), h.div_ceil(8 * vmax));
    // Only statistics are taken from a picture: read it at about READ_SIDE px on its longer side,
    // averaging f x f pixels (f = 1, 2, 4), or for a huge picture from each block's average (f = 8).
    let f = factor(w, h);
    let sc = 8 / f; // output pixels per block side
    let bdims: Vec<(usize, usize)> = comps.iter().map(|c| (mcux * c.h, mcuy * c.v)).collect();
    let mut planes: Vec<Vec<f32>> = bdims.iter().map(|&(bw, bh)| vec![0.0f32; bw * sc * bh * sc]).collect();
    // One row of MCUs' coefficients at a time, then its inverse DCTs in parallel.
    let mut row: Vec<Vec<[i16; 64]>> = comps.iter().enumerate().map(|(ci, c)| vec![[0i16; 64]; bdims[ci].0 * c.v]).collect();
    let mut bits = BitsMsb { d, p: 0, acc: 0, n: 0 };
    let mut pred = vec![0i32; comps.len()];
    let mut since = 0usize;
    for my in 0..mcuy {
        for r in row.iter_mut() {
            r.fill([0; 64]);
        }
        for mx in 0..mcux {
            if restart > 0 && since == restart {
                bits.restart();
                pred.fill(0);
                since = 0;
            }
            since += 1;
            for (ci, c) in comps.iter().enumerate() {
                let dct = dc[c.td].as_ref().ok_or("JPEG uses a missing Huffman table")?;
                let act = ac[c.ta].as_ref().ok_or("JPEG uses a missing Huffman table")?;
                let (bw, _) = bdims[ci];
                for by in 0..c.v {
                    for bx in 0..c.h {
                        let blk = &mut row[ci][by * bw + mx * c.h + bx];
                        let t = bits.decode(dct)? as u32;
                        if t > 16 {
                            return Err("bad JPEG DC value".into());
                        }
                        pred[ci] = pred[ci].wrapping_add(extend(bits.bits(t)?, t)).clamp(-32768, 32767);
                        blk[0] = pred[ci] as i16;
                        let mut k = 1;
                        while k < 64 {
                            let rs = bits.decode(act)?;
                            let (r, s) = ((rs >> 4) as usize, (rs & 15) as u32);
                            if s == 0 {
                                if r == 15 {
                                    k += 16;
                                    continue;
                                }
                                break;
                            }
                            k += r;
                            if k > 63 {
                                return Err("bad JPEG coefficients".into());
                            }
                            blk[ZIGZAG[k]] = extend(bits.bits(s)?, s).clamp(-32768, 32767) as i16;
                            k += 1;
                        }
                    }
                }
            }
        }
        for (ci, c) in comps.iter().enumerate() {
            let (bw, _) = bdims[ci];
            let qt = &q[c.tq];
            let blocks = &row[ci];
            let out: Vec<[f32; 64]> = crate::par::map_grain(blocks.len(), 16, |b| {
                let mut o = [0.0f32; 64];
                if f == 8 {
                    o[0] = blocks[b][0] as f32 * qt[0] / 8.0 + 128.0;
                    return o;
                }
                let mut blk = [0.0f32; 64];
                for i in 0..64 {
                    blk[i] = blocks[b][i] as f32 * qt[i];
                }
                let mut px = [0.0f32; 64];
                idct(&blk, &mut px);
                for yy in 0..sc {
                    for xx in 0..sc {
                        let mut s = 0.0;
                        for dy in 0..f {
                            for dx in 0..f {
                                s += px[(yy * f + dy) * 8 + xx * f + dx];
                            }
                        }
                        o[yy * sc + xx] = s / (f * f) as f32 + 128.0;
                    }
                }
                o
            });
            let pw = bw * sc;
            for (b, o) in out.iter().enumerate() {
                let (bx, by) = (b % bw, my * c.v + b / bw);
                for yy in 0..sc {
                    let at = (by * sc + yy) * pw + bx * sc;
                    planes[ci][at..at + sc].copy_from_slice(&o[yy * sc..yy * sc + sc]);
                }
            }
        }
    }
    let pdims: Vec<(usize, usize)> = bdims.iter().map(|&(bw, bh)| (bw * sc, bh * sc)).collect();
    let (ow, oh) = (w.div_ceil(f), h.div_ceil(f));
    let rgb = crate::par::map(ow * oh, |o| {
        let (x, y) = (o % ow, o / ow);
        let s = |ci: usize| {
            let c = &comps[ci];
            let (pw, ph) = pdims[ci];
            let (sx, sy) = ((x * c.h / hmax).min(pw - 1), (y * c.v / vmax).min(ph - 1));
            planes[ci][sy * pw + sx]
        };
        let c = if comps.len() == 1 {
            let g = s(0);
            [g, g, g]
        } else if adobe_rgb {
            [s(0), s(1), s(2)]
        } else {
            let (yy, cb, cr) = (s(0), s(1) - 128.0, s(2) - 128.0);
            [yy + 1.402 * cr, yy - 0.344_136 * cb - 0.714_136 * cr, yy + 1.772 * cb]
        };
        c.map(|v| (v / 255.0).clamp(0.0, 1.0))
    });
    Ok(Image { w: ow, h: oh, alpha: vec![1.0; ow * oh], rgb })
}

#[cfg(test)]
mod tests {
    use super::*;

    const BRICK: &[u8] = include_bytes!("../examples/pictures/brick_wall_02.jpg");

    fn mean(im: &Image) -> [f64; 3] {
        let n = im.rgb.len() as f64;
        im.rgb.iter().fold([0.0; 3], |a, c| [a[0] + c[0] as f64, a[1] + c[1] as f64, a[2] + c[2] as f64]).map(|x| x / n * 255.0)
    }

    #[test]
    fn a_jpeg_reads_as_other_decoders_read_it() {
        let im = decode(BRICK).unwrap();
        assert_eq!((im.w, im.h), (512, 512));
        // Pillow's mean of the same file.
        let want = [162.161, 142.545, 117.961];
        let got = mean(&im);
        for ch in 0..3 {
            assert!((got[ch] - want[ch]).abs() < 0.3, "{got:?} vs {want:?}");
        }
    }

    #[test]
    fn pngs_of_each_layout_read_back() {
        let (w, h) = (37, 23);
        // The ones Patina's own PNG writer makes (grey and RGB, 8 and 16 bits).
        for (channels, bits16) in [(1, false), (3, false), (3, true), (1, true)] {
            let samples: Vec<f32> = (0..w * h * channels).map(|i| ((i * 7919) % 255) as f32 / 255.0).collect();
            let im = decode(&crate::png::encode(w, h, channels, bits16, &samples, true)).unwrap_or_else(|e| panic!("{channels} {bits16}: {e}"));
            assert_eq!((im.w, im.h), (w, h));
            for p in [0, 5, w * h - 1] {
                let s = &samples[p * channels..p * channels + channels];
                let rgb = if channels < 3 { [s[0]; 3] } else { [s[0], s[1], s[2]] };
                for ch in 0..3 {
                    assert!((im.rgb[p][ch] - rgb[ch]).abs() < 0.003, "{channels} {bits16} px {p}");
                }
            }
        }
    }

    /// A PNG built by hand: raw rows (filter byte 0 added here), stored deflate, any colour type.
    fn raw_png(w: usize, h: usize, depth: u8, ctype: u8, rows: &[u8], extra: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
        let rb = rows.len() / h;
        let mut raw = Vec::new();
        for y in 0..h {
            raw.push(0);
            raw.extend_from_slice(&rows[y * rb..(y + 1) * rb]);
        }
        let mut z = vec![0x78, 0x01];
        for (i, c) in raw.chunks(65535).enumerate() {
            z.push(u8::from(i == raw.len().div_ceil(65535) - 1));
            z.extend_from_slice(&(c.len() as u16).to_le_bytes());
            z.extend_from_slice(&(!(c.len() as u16)).to_le_bytes());
            z.extend_from_slice(c);
        }
        z.extend_from_slice(&[0, 0, 0, 0]); // checksum (not checked)
        let chunk = |t: &[u8; 4], d: &[u8]| [&(d.len() as u32).to_be_bytes()[..], t, d, &[0, 0, 0, 0]].concat();
        let mut ihdr = (w as u32).to_be_bytes().to_vec();
        ihdr.extend_from_slice(&(h as u32).to_be_bytes());
        ihdr.extend_from_slice(&[depth, ctype, 0, 0, 0]);
        let mut f = b"\x89PNG\r\n\x1a\n".to_vec();
        f.extend(chunk(b"IHDR", &ihdr));
        for (t, d) in extra {
            f.extend(chunk(t, d));
        }
        f.extend(chunk(b"IDAT", &z));
        f.extend(chunk(b"IEND", &[]));
        f
    }

    #[test]
    fn rgba_palette_and_one_bit_pngs_read_back() {
        // RGBA: alpha kept.
        let im = decode(&raw_png(2, 1, 8, 6, &[255, 0, 0, 255, 0, 0, 255, 0], &[])).unwrap();
        assert_eq!((im.rgb[0], im.alpha[0], im.rgb[1], im.alpha[1]), ([1.0, 0.0, 0.0], 1.0, [0.0, 0.0, 1.0], 0.0));
        // Palette with transparency, 2-bit indices: pixels 0, 1, 2, 1.
        let pal = vec![(b"PLTE", vec![10, 20, 30, 200, 100, 0, 0, 255, 0]), (b"tRNS", vec![255, 0])];
        let im = decode(&raw_png(4, 1, 2, 3, &[0b00_01_10_01], &pal)).unwrap();
        assert_eq!(im.rgb[1], [200.0 / 255.0, 100.0 / 255.0, 0.0]);
        assert_eq!((im.alpha[0], im.alpha[1], im.alpha[2]), (1.0, 0.0, 1.0));
        // One-bit grey: 1, 0, 1, 1, 0, 0, 0, 1.
        let im = decode(&raw_png(8, 1, 1, 0, &[0b1011_0001], &[])).unwrap();
        let g: Vec<f32> = im.rgb.iter().map(|c| c[0]).collect();
        assert_eq!(g, vec![1.0, 0.0, 1.0, 1.0, 0.0, 0.0, 0.0, 1.0]);
        // A header that claims more than the data holds is refused, not trusted.
        assert!(decode(&raw_png(9000, 9000, 8, 2, &[0; 3], &[])).is_err());
    }

    #[test]
    fn fuzz_damaged_pictures_never_panic() {
        let n: usize = std::env::var("PATINA_FUZZ").ok().and_then(|v| v.parse().ok()).unwrap_or(300);
        let samples: Vec<f32> = (0..64 * 48 * 3).map(|i| ((i * 31) % 256) as f32 / 255.0).collect();
        let png = crate::png::encode(64, 48, 3, false, &samples, true);
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for i in 0..n {
            let src: &[u8] = if i % 2 == 0 { BRICK } else { &png };
            let mut b = src.to_vec();
            match next() % 4 {
                0 => b.truncate((next() as usize) % b.len()),
                1 => {
                    for _ in 0..1 + next() % 8 {
                        let k = (next() as usize) % b.len();
                        b[k] = next() as u8;
                    }
                }
                2 => {
                    // Damage a header byte (sizes, tables, sampling).
                    let k = (next() as usize) % b.len().min(700);
                    b[k] = next() as u8;
                }
                _ => {
                    let k = (next() as usize) % b.len();
                    b.insert(k, next() as u8);
                }
            }
            let r = std::panic::catch_unwind(|| decode(&b).map(|im| im.rgb.len()));
            assert!(r.is_ok(), "damaged picture {i} panicked");
        }
    }
}
