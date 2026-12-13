//! Periodic pattern generators. Every frequency is a whole number of repeats across the tile, so every
//! pattern tiles seamlessly by construction. Values are deterministic: a pixel depends only on its
//! position and the seed (threads only split the work).

use std::f32::consts::TAU;

pub fn hash(x: i32, y: i32, seed: u32) -> u32 {
    let mut h = (x as u32).wrapping_mul(0x8da6_b343) ^ (y as u32).wrapping_mul(0xd816_3841) ^ seed.wrapping_mul(0xcb1a_b31f);
    h ^= h >> 13;
    h = h.wrapping_mul(0x5bd1_e995);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2c1b_3c6d);
    h ^= h >> 12;
    h
}

pub fn rand01(h: u32) -> f32 {
    (h >> 8) as f32 / 16_777_216.0
}

fn fade(t: f32) -> f32 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Fill an n×n field in parallel; `f(u, v)` gets the pixel centre in 0..1.
pub fn par_fill<F: Fn(f32, f32) -> f32 + Sync>(n: usize, f: F) -> Vec<f32> {
    let mut out = vec![0.0f32; n * n];
    let threads = std::thread::available_parallelism().map(|x| x.get()).unwrap_or(4).clamp(1, 16);
    let rows_per = n.div_ceil(threads).max(1);
    let inv = 1.0 / n as f32;
    std::thread::scope(|s| {
        for (ci, chunk) in out.chunks_mut(rows_per * n).enumerate() {
            let f = &f;
            s.spawn(move || {
                let j0 = ci * rows_per;
                for (k, px) in chunk.iter_mut().enumerate() {
                    let (i, j) = (k % n, j0 + k / n);
                    *px = f((i as f32 + 0.5) * inv, (j as f32 + 0.5) * inv);
                }
            });
        }
    });
    out
}

const GRAD: [(f32, f32); 8] = [
    (1.0, 0.0),
    (-1.0, 0.0),
    (0.0, 1.0),
    (0.0, -1.0),
    (0.7071, 0.7071),
    (-0.7071, 0.7071),
    (0.7071, -0.7071),
    (-0.7071, -0.7071),
];

/// Periodic gradient (Perlin) noise, roughly -0.7..0.7, repeating fx times across and fy times down.
pub fn perlin(u: f32, v: f32, fx: i32, fy: i32, seed: u32) -> f32 {
    let (x, y) = (u * fx as f32, v * fy as f32);
    let (x0, y0) = (x.floor(), y.floor());
    let (tx, ty) = (x - x0, y - y0);
    let (ix, iy) = (x0 as i32, y0 as i32);
    let g = |gx: i32, gy: i32, dx: f32, dy: f32| {
        let (a, b) = GRAD[(hash((ix + gx).rem_euclid(fx), (iy + gy).rem_euclid(fy), seed) & 7) as usize];
        a * dx + b * dy
    };
    let (sx, sy) = (fade(tx), fade(ty));
    lerp(
        lerp(g(0, 0, tx, ty), g(1, 0, tx - 1.0, ty), sx),
        lerp(g(0, 1, tx, ty - 1.0), g(1, 1, tx - 1.0, ty - 1.0), sx),
        sy,
    )
}

/// Fractal noise: `octaves` layers, each twice the frequency and `gain` times the strength.
/// `ridged` folds each layer (1 - |n|) for sharp crests, as in bark and cracked rock.
pub fn fbm(u: f32, v: f32, fx: i32, fy: i32, octaves: u32, gain: f32, seed: u32, ridged: bool) -> f32 {
    let (mut sum, mut amp, mut fxo, mut fyo) = (0.0, 1.0, fx, fy);
    for o in 0..octaves {
        let n = perlin(u, v, fxo, fyo, seed.wrapping_add(o * 101));
        sum += amp * if ridged { 1.0 - (n * 1.4).abs() } else { n };
        amp *= gain;
        fxo *= 2;
        fyo *= 2;
    }
    sum
}

pub struct CellHit {
    pub f1: f32,
    pub f2: f32,
    pub id: u32,
}

/// Periodic Voronoi cells: distance to the nearest and second-nearest feature point, and the nearest
/// cell's id. Distances are in cell units, so cells stretch when fx and fy differ.
pub fn cells(u: f32, v: f32, fx: i32, fy: i32, jitter: f32, seed: u32) -> CellHit {
    let (x, y) = (u * fx as f32, v * fy as f32);
    let (ix, iy) = (x.floor() as i32, y.floor() as i32);
    let mut hit = CellHit { f1: f32::MAX, f2: f32::MAX, id: 0 };
    for dy in -2..=2 {
        for dx in -2..=2 {
            let (cx, cy) = (ix + dx, iy + dy);
            let h = hash(cx.rem_euclid(fx), cy.rem_euclid(fy), seed);
            let px = cx as f32 + 0.5 + jitter * (rand01(h) - 0.5);
            let py = cy as f32 + 0.5 + jitter * (rand01(hash(h as i32, 7, seed)) - 0.5);
            let d = ((px - x).powi(2) + (py - y).powi(2)).sqrt();
            if d < hit.f1 {
                hit.f2 = hit.f1;
                hit.f1 = d;
                hit.id = h;
            } else if d < hit.f2 {
                hit.f2 = d;
            }
        }
    }
    hit
}

pub fn stripes(u: f32, v: f32, freq: i32, along_y: bool) -> f32 {
    let t = if along_y { v } else { u };
    0.5 + 0.5 * (TAU * freq as f32 * t).sin()
}

/// Stretch values so the field spans exactly 0..1 (every pattern output does this, so ranges are
/// predictable).
pub fn normalize(f: &mut [f32]) {
    let (mut lo, mut hi) = (f32::MAX, f32::MIN);
    for &x in f.iter() {
        lo = lo.min(x);
        hi = hi.max(x);
    }
    let range = hi - lo;
    if range < 1e-6 {
        f.iter_mut().for_each(|x| *x = 0.5);
    } else {
        f.iter_mut().for_each(|x| *x = (*x - lo) / range);
    }
}

/// Wrap-around box blur, radius in pixels, run twice (close to a Gaussian).
pub fn blur(f: &[f32], n: usize, r: usize) -> Vec<f32> {
    let r = r.max(1).min(n / 2);
    let mut a = f.to_vec();
    let mut b = vec![0.0; n * n];
    let w = 1.0 / (2 * r + 1) as f32;
    for _ in 0..2 {
        for j in 0..n {
            let row = &a[j * n..(j + 1) * n];
            let mut s: f32 = (0..=2 * r).map(|k| row[(k + n - r) % n]).sum();
            for i in 0..n {
                b[j * n + i] = s * w;
                s += row[(i + r + 1) % n] - row[(i + n - r) % n];
            }
        }
        for i in 0..n {
            let mut s: f32 = (0..=2 * r).map(|k| b[((k + n - r) % n) * n + i]).sum();
            for j in 0..n {
                a[j * n + i] = s * w;
                s += b[((j + r + 1) % n) * n + i] - b[((j + n - r) % n) * n + i];
            }
        }
    }
    a
}

/// Bilinear sample of a periodic field at (u, v) in 0..1, wrapping at the edges.
pub fn sample(f: &[f32], n: usize, u: f32, v: f32) -> f32 {
    let x = u * n as f32 - 0.5;
    let y = v * n as f32 - 0.5;
    let (x0, y0) = (x.floor(), y.floor());
    let (tx, ty) = (x - x0, y - y0);
    let ni = n as i32;
    let at = |i: i32, j: i32| f[(j.rem_euclid(ni) as usize) * n + i.rem_euclid(ni) as usize];
    let (i, j) = (x0 as i32, y0 as i32);
    lerp(lerp(at(i, j), at(i + 1, j), tx), lerp(at(i, j + 1), at(i + 1, j + 1), tx), ty)
}
