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
    let inv = 1.0 / n as f32;
    crate::par::rows(&mut out, n, |j, row| {
        let v = (j as f32 + 0.5) * inv;
        for (i, px) in row.iter_mut().enumerate() {
            *px = f((i as f32 + 0.5) * inv, v);
        }
    });
    out
}

const GRAD: [(f32, f32); 8] = [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0), (0.7071, 0.7071), (-0.7071, 0.7071), (0.7071, -0.7071), (-0.7071, -0.7071)];

/// Periodic gradient (Perlin) noise (the reference version; `fbm_field` is the fast one, and a test
/// keeps them equal), roughly -0.7..0.7, repeating fx times across and fy times down.
#[allow(dead_code)]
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
    lerp(lerp(g(0, 0, tx, ty), g(1, 0, tx - 1.0, ty), sx), lerp(g(0, 1, tx, ty - 1.0), g(1, 1, tx - 1.0, ty - 1.0), sx), sy)
}

/// Fractal noise: `octaves` layers, each twice the frequency and `gain` times the strength.
/// `ridged` folds each layer (1 - |n|) for sharp crests, as in bark and cracked rock.
#[allow(dead_code)]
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

/// Periodic Voronoi cells over a whole n×n tile: per pixel, the distance to the nearest and
/// second-nearest feature point (in cell units) and the nearest cell's random tone (0..1).
/// Feature points are computed once per cell into a padded table, so each pixel only measures distances.
/// Fractal noise for a whole n×n tile, row by row. Per octave the gradient grid is precomputed (when it
/// is small enough) and the row's vertical terms are worked out once, so each pixel costs four table
/// reads and a few multiplies per octave. Same values as `fbm` at the pixel centres.
pub fn fbm_field(n: usize, fx: i32, fy: i32, octaves: u32, gain: f32, seed: u32, ridged: bool) -> Vec<f32> {
    struct Oct {
        fx: i32,
        fy: i32,
        amp: f32,
        seed: u32,
        grads: Option<Vec<u8>>,
    }
    let mut octs = Vec::new();
    let (mut amp, mut fxo, mut fyo) = (1.0f32, fx, fy);
    for o in 0..octaves {
        let sd = seed.wrapping_add(o * 101);
        let grads = if (fxo as usize) * (fyo as usize) <= 1 << 20 {
            let mut g = Vec::with_capacity((fxo * fyo) as usize);
            for y in 0..fyo {
                for x in 0..fxo {
                    g.push((hash(x, y, sd) & 7) as u8);
                }
            }
            Some(g)
        } else {
            None
        };
        octs.push(Oct { fx: fxo, fy: fyo, amp, seed: sd, grads });
        amp *= gain;
        fxo = fxo.saturating_mul(2).min(1 << 20);
        fyo = fyo.saturating_mul(2).min(1 << 20);
    }
    let inv = 1.0 / n as f32;
    let mut out = vec![0.0f32; n * n];
    crate::par::rows(&mut out, n, |j, row| {
        let v = (j as f32 + 0.5) * inv;
        for o in &octs {
            let y = v * o.fy as f32;
            let y0 = y.floor();
            let ty = y - y0;
            let iy = (y0 as i32).clamp(0, o.fy - 1);
            let iy1 = if iy + 1 >= o.fy { 0 } else { iy + 1 };
            let sy = fade(ty);
            let step = o.fx as f32 * inv;
            for (i, px) in row.iter_mut().enumerate() {
                let x = (i as f32 + 0.5) * step;
                let x0 = x.floor();
                let tx = x - x0;
                let ix = (x0 as i32).clamp(0, o.fx - 1);
                let ix1 = if ix + 1 >= o.fx { 0 } else { ix + 1 };
                let gi = |gx: i32, gy: i32| -> usize {
                    match &o.grads {
                        Some(g) => g[(gy * o.fx + gx) as usize] as usize,
                        None => (hash(gx, gy, o.seed) & 7) as usize,
                    }
                };
                let d = |g: usize, dx: f32, dy: f32| GRAD[g].0 * dx + GRAD[g].1 * dy;
                let sx = fade(tx);
                let a = lerp(d(gi(ix, iy), tx, ty), d(gi(ix1, iy), tx - 1.0, ty), sx);
                let b = lerp(d(gi(ix, iy1), tx, ty - 1.0), d(gi(ix1, iy1), tx - 1.0, ty - 1.0), sx);
                let nv = lerp(a, b, sy);
                *px += o.amp * if ridged { 1.0 - (nv * 1.4).abs() } else { nv };
            }
        }
    });
    out
}

pub struct CellGrid {
    pub f1: Vec<f32>,
    pub f2: Vec<f32>,
    pub tone: Vec<f32>,
}

pub fn cell_grid(n: usize, fx: i32, fy: i32, jitter: f32, seed: u32) -> CellGrid {
    let pw = (fx + 4) as usize;
    let mut pts: Vec<(f32, f32, f32)> = Vec::with_capacity(pw * (fy + 4) as usize);
    for cy in -2..fy + 2 {
        for cx in -2..fx + 2 {
            let h = hash(cx.rem_euclid(fx), cy.rem_euclid(fy), seed);
            let px = cx as f32 + 0.5 + jitter * (rand01(h) - 0.5);
            let py = cy as f32 + 0.5 + jitter * (rand01(hash(h as i32, 7, seed)) - 0.5);
            pts.push((px, py, rand01(h)));
        }
    }
    let nn = n * n;
    let (mut f1, mut f2, mut tone) = (vec![0.0f32; nn], vec![0.0f32; nn], vec![0.0f32; nn]);
    let inv = 1.0 / n as f32;
    #[derive(Clone, Copy)]
    struct P(*mut f32, *mut f32, *mut f32);
    unsafe impl Send for P {}
    unsafe impl Sync for P {}
    let out = P(f1.as_mut_ptr(), f2.as_mut_ptr(), tone.as_mut_ptr());
    crate::par::for_range(n, (n / (crate::par::threads() * 4)).max(1), &|j0, j1| {
        let o = out;
        for j in j0..j1 {
            let y = (j as f32 + 0.5) * inv * fy as f32;
            let iy = (y.floor() as i32).clamp(0, fy - 1);
            for i in 0..n {
                let x = (i as f32 + 0.5) * inv * fx as f32;
                let ix = (x.floor() as i32).clamp(0, fx - 1);
                let (mut d1, mut d2, mut t) = (f32::MAX, f32::MAX, 0.0);
                for dy in 0..5 {
                    let row = ((iy + dy) as usize) * pw + ix as usize;
                    for p in &pts[row..row + 5] {
                        let d = (p.0 - x) * (p.0 - x) + (p.1 - y) * (p.1 - y);
                        if d < d1 {
                            d2 = d1;
                            d1 = d;
                            t = p.2;
                        } else if d < d2 {
                            d2 = d;
                        }
                    }
                }
                let k = j * n + i;
                // SAFETY: each row j is written by exactly one piece.
                unsafe {
                    *o.0.add(k) = d1.sqrt();
                    *o.1.add(k) = d2.sqrt();
                    *o.2.add(k) = t;
                }
            }
        }
    });
    CellGrid { f1, f2, tone }
}

pub fn stripes(u: f32, v: f32, freq: i32, along_y: bool) -> f32 {
    let t = if along_y { v } else { u };
    0.5 + 0.5 * (TAU * freq as f32 * t).sin()
}

/// A running bond of `rows` courses (even, so the half-brick offset tiles) of `per_row` bricks:
/// (1 on the mortar joints fading to 0 over half a joint, one random tone per brick in 0..1).
/// `mortar` is the joint's width as a share of a course's height.
pub fn bricks(u: f32, v: f32, rows: i32, per_row: i32, mortar: f32, seed: u32) -> (f32, f32) {
    let y = v * rows as f32;
    let r = (y.floor() as i32).rem_euclid(rows);
    let fy = y - y.floor();
    let x = u * per_row as f32 + if r % 2 == 1 { 0.5 } else { 0.0 };
    let c = (x.floor() as i32).rem_euclid(per_row);
    let fx = x - x.floor();
    // Distance to the nearest joint, in course heights.
    let d = fy.min(1.0 - fy).min(fx.min(1.0 - fx) * rows as f32 / per_row as f32);
    let half = mortar * 0.5;
    let t = ((d - half) / (half + 1e-4)).clamp(0.0, 1.0);
    let joint = 1.0 - t * t * (3.0 - 2.0 * t);
    let tone = (hash(c, r, seed ^ 0xB71C) >> 8) as f32 / (1u32 << 24) as f32;
    (joint, tone)
}

/// Stretch values so the field spans exactly 0..1 (every pattern output does this, so ranges are
/// predictable).
pub fn normalize(f: &mut [f32]) {
    let (lo, hi) = crate::par::reduce(
        f.len(),
        65536,
        |a, b| f[a..b].iter().fold((f32::MAX, f32::MIN), |(lo, hi), &x| (lo.min(x), hi.max(x))),
        |p, q| (p.0.min(q.0), p.1.max(q.1)),
        (f32::MAX, f32::MIN),
    );
    let range = hi - lo;
    let n = f.len();
    let ptr = SyncPtr(f.as_mut_ptr());
    crate::par::for_range(n, 65536, &|a, b| {
        let p = ptr;
        for k in a..b {
            // SAFETY: disjoint pieces of f.
            unsafe { *p.0.add(k) = if range < 1e-6 { 0.5 } else { (*p.0.add(k) - lo) / range } };
        }
    });
}

#[derive(Clone, Copy)]
struct SyncPtr(*mut f32);
unsafe impl Send for SyncPtr {}
unsafe impl Sync for SyncPtr {}

/// Transpose an n×n field (in parallel), so column passes can run as row passes.
fn transpose(f: &[f32], n: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; n * n];
    crate::par::rows(&mut out, n, |j, row| {
        for (i, x) in row.iter_mut().enumerate() {
            *x = f[i * n + j];
        }
    });
    out
}

/// One wrap-around box-blur pass along rows.
fn box_rows(f: &[f32], n: usize, r: usize) -> Vec<f32> {
    let w = 1.0 / (2 * r + 1) as f32;
    let mut out = vec![0.0f32; n * n];
    crate::par::rows(&mut out, n, |j, o| {
        let row = &f[j * n..(j + 1) * n];
        let mut s: f32 = (0..=2 * r).map(|k| row[(k + n - r) % n]).sum();
        for i in 0..n {
            o[i] = s * w;
            s += row[(i + r + 1) % n] - row[(i + n - r) % n];
        }
    });
    out
}

/// Wrap-around box blur, radius in pixels, run twice each way (close to a Gaussian).
pub fn blur(f: &[f32], n: usize, r: usize) -> Vec<f32> {
    let r = r.max(1).min(n / 2);
    let a = box_rows(&box_rows(f, n, r), n, r);
    let t = transpose(&a, n);
    let b = box_rows(&box_rows(&t, n, r), n, r);
    transpose(&b, n)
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
