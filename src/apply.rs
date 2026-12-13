//! `patina apply`: put Patina materials onto a model's parts, by name.
//!
//! Each material is projected onto the surface from three directions (world X, Y and Z) and blended by
//! how much the surface faces each one, then baked into the part's own UV layout. So there are no seams
//! where projections meet, texture scale is in real metres whatever the UVs look like, and "up" in the
//! texture is up in the world (bark fissures run up the trunk). Normal maps are converted into each
//! part's tangent space, so they shade correctly in any glTF viewer or engine.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::engine;
use crate::eval::Cache;
use crate::gltf::{self, Glb, Mat4};
use crate::json::Json;
use crate::material::{self, Material};
use crate::noise::sample;
use crate::{par, png, render, report};

pub struct PartMap {
    /// Node, mesh or material name to match; "*" matches every part not matched otherwise.
    pub part: String,
    pub src: String,
    /// Where the script came from (file name, or "inline").
    pub label: String,
}

pub struct ApplyJob {
    pub model: PathBuf,
    pub out: PathBuf,
    pub maps: Vec<PartMap>,
    /// Baked texture size per part, in pixels.
    pub size: usize,
    /// Size the materials are evaluated at.
    pub material_size: usize,
    pub strict: bool,
    pub compress: bool,
}

pub struct PartResult {
    pub name: String,
    pub label: String,
    pub kind: String,
    pub triangles: usize,
    pub used: f32,
    pub px_per_m: f32,
    pub material_px_per_m: f32,
}

pub struct ApplyResult {
    pub parts: Vec<PartResult>,
    pub unmatched: Vec<String>,
    pub warnings: Vec<String>,
    pub ms: [f64; 4], // evaluate, bake, encode, write
}

impl ApplyResult {
    pub fn text(&self, out: &std::path::Path) -> String {
        let total: f64 = self.ms.iter().sum();
        let mut s =
            format!("OK [evaluate {:.1}ms, bake {:.1}ms, encode {:.1}ms, write {:.1}ms = {total:.1}ms] wrote {}\n", self.ms[0], self.ms[1], self.ms[2], self.ms[3], out.display());
        for p in &self.parts {
            s += &format!(
                "- {} <- {} ({}): {} triangles, {:.0}% of the texture used, {:.0} px/m (material {:.0} px/m)\n",
                p.name,
                p.label,
                if p.kind.is_empty() { "no kind" } else { &p.kind },
                p.triangles,
                p.used * 100.0,
                p.px_per_m,
                p.material_px_per_m
            );
        }
        if !self.unmatched.is_empty() {
            s += &format!("- unchanged (no --map matched): {}\n", self.unmatched.join(", "));
        }
        for w in &self.warnings {
            s += &format!("WARN {w}\n");
        }
        s
    }

    pub fn json(&self, out: &std::path::Path) -> String {
        let parts = self
            .parts
            .iter()
            .map(|p| {
                Json::obj(vec![
                    ("part", Json::Str(p.name.clone())),
                    ("script", Json::Str(p.label.clone())),
                    ("kind", Json::Str(p.kind.clone())),
                    ("triangles", Json::Num(p.triangles as f64)),
                    ("texture_used", Json::Num((p.used * 1000.0).round() as f64 / 1000.0)),
                    ("px_per_m", Json::Num(p.px_per_m.round() as f64)),
                    ("material_px_per_m", Json::Num(p.material_px_per_m.round() as f64)),
                ])
            })
            .collect();
        Json::obj(vec![
            ("ok", Json::Bool(true)),
            ("out", Json::Str(out.display().to_string().replace('\\', "/"))),
            ("parts", Json::Arr(parts)),
            ("unmatched", Json::Arr(self.unmatched.iter().map(|u| Json::Str(u.clone())).collect())),
            ("warnings", Json::Arr(self.warnings.iter().map(|u| Json::Str(u.clone())).collect())),
            (
                "ms",
                Json::obj(vec![
                    ("evaluate", Json::Num((self.ms[0] * 100.0).round() / 100.0)),
                    ("bake", Json::Num((self.ms[1] * 100.0).round() / 100.0)),
                    ("encode", Json::Num((self.ms[2] * 100.0).round() / 100.0)),
                    ("write", Json::Num((self.ms[3] * 100.0).round() / 100.0)),
                ]),
            ),
        ])
        .dump()
    }
}

struct Evaluated {
    label: String,
    mat: Arc<Material>,
    normals: Vec<[f32; 3]>,
    tile: f32,
}

fn xform_point(m: &Mat4, p: [f32; 3]) -> [f32; 3] {
    [m[0] * p[0] + m[4] * p[1] + m[8] * p[2] + m[12], m[1] * p[0] + m[5] * p[1] + m[9] * p[2] + m[13], m[2] * p[0] + m[6] * p[1] + m[10] * p[2] + m[14]]
}

fn xform_dir(m: &[f32; 9], d: [f32; 3]) -> [f32; 3] {
    norm([m[0] * d[0] + m[3] * d[1] + m[6] * d[2], m[1] * d[0] + m[4] * d[1] + m[7] * d[2], m[2] * d[0] + m[5] * d[1] + m[8] * d[2]])
}

fn norm(v: [f32; 3]) -> [f32; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if l < 1e-12 {
        [0.0, 0.0, 1.0]
    } else {
        [v[0] / l, v[1] / l, v[2] / l]
    }
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// Upper-left 3x3 of a matrix, and the cofactor matrix for normals (correct under non-uniform scale).
fn linear_parts(m: &Mat4) -> ([f32; 9], [f32; 9]) {
    let a = [m[0], m[1], m[2], m[4], m[5], m[6], m[8], m[9], m[10]]; // columns
    let c = |i: usize| [a[i * 3], a[i * 3 + 1], a[i * 3 + 2]];
    let (c0, c1, c2) = (c(0), c(1), c(2));
    let (n0, n1, n2) = (cross(c1, c2), cross(c2, c0), cross(c0, c1));
    (a, [n0[0], n0[1], n0[2], n1[0], n1[1], n1[2], n2[0], n2[1], n2[2]])
}

struct Baked {
    albedo: Vec<f32>,
    orm: Vec<f32>,
    normal: Vec<f32>,
    used: f32,
    overlap: f32,
    outside: f32,
    tris: usize,
    px_per_m: f32,
}

#[derive(Clone, Copy)]
struct Ptr(*mut f32, *mut u8);
unsafe impl Send for Ptr {}
unsafe impl Sync for Ptr {}

fn bake(g: &Glb, prim: &Json, world: &Mat4, ev: &Evaluated, r: usize, part: &str) -> Result<Baked, String> {
    let attrs = prim.get("attributes").ok_or("primitive has no attributes")?;
    let acc = |k: &str| attrs.get(k).and_then(|v| v.num()).map(|v| v as usize);
    if prim.get("mode").and_then(|m| m.num()).unwrap_or(4.0) != 4.0 {
        return Err(format!("part '{part}' is not made of triangles"));
    }
    let pos = g.floats(acc("POSITION").ok_or_else(|| format!("part '{part}' has no positions"))?, 3)?;
    let uv =
        g.floats(acc("TEXCOORD_0").ok_or_else(|| format!("part '{part}' has no UVs, so there is nowhere to bake the texture; unwrap it first (in Sculta: `| unwrap()`)"))?, 2)?;
    let nv = pos.len() / 3;
    if uv.len() / 2 != nv {
        return Err(format!("part '{part}': {} UVs for {nv} vertices; the file is damaged", uv.len() / 2));
    }
    let mut idx: Vec<u32> = match prim.get("indices").and_then(|v| v.num()) {
        Some(i) => g.indices(i as usize)?,
        None => (0..nv as u32).collect(),
    };
    if idx.iter().any(|&i| i as usize >= nv) {
        return Err(format!("part '{part}': an index points past the vertex list"));
    }
    idx.truncate(idx.len() / 3 * 3);
    if pos.iter().chain(uv.iter()).any(|v| !v.is_finite()) {
        return Err(format!("part '{part}': a position or UV is not a finite number; the file is damaged"));
    }
    let (lin, cof) = linear_parts(world);
    let p: Vec<[f32; 3]> = (0..nv).map(|i| xform_point(world, [pos[i * 3], pos[i * 3 + 1], pos[i * 3 + 2]])).collect();
    // Normals: from the file, or from the faces.
    let mut n: Vec<[f32; 3]> = match acc("NORMAL") {
        Some(a) => {
            let v = g.floats(a, 3)?;
            if v.len() / 3 != nv {
                return Err(format!("part '{part}': {} normals for {nv} vertices; the file is damaged", v.len() / 3));
            }
            (0..nv).map(|i| xform_dir(&cof, [v[i * 3], v[i * 3 + 1], v[i * 3 + 2]])).collect()
        }
        None => {
            let mut acc = vec![[0.0f32; 3]; nv];
            for t in idx.chunks(3) {
                let f = cross(sub(p[t[1] as usize], p[t[0] as usize]), sub(p[t[2] as usize], p[t[0] as usize]));
                for &k in t {
                    for c in 0..3 {
                        acc[k as usize][c] += f[c];
                    }
                }
            }
            acc.into_iter().map(norm).collect()
        }
    };
    // Tangents: from the file, or from the UVs.
    let tan: Vec<[f32; 4]> = match acc("TANGENT") {
        Some(a) => {
            let v = g.floats(a, 4)?;
            if v.len() / 4 != nv {
                return Err(format!("part '{part}': {} tangents for {nv} vertices; the file is damaged", v.len() / 4));
            }
            (0..nv)
                .map(|i| {
                    let t = xform_dir(&lin, [v[i * 4], v[i * 4 + 1], v[i * 4 + 2]]);
                    [t[0], t[1], t[2], if v[i * 4 + 3] < 0.0 { -1.0 } else { 1.0 }]
                })
                .collect()
        }
        None => {
            let (mut tu, mut tv) = (vec![[0.0f32; 3]; nv], vec![[0.0f32; 3]; nv]);
            for t in idx.chunks(3) {
                let (a, b, c) = (t[0] as usize, t[1] as usize, t[2] as usize);
                let (e1, e2) = (sub(p[b], p[a]), sub(p[c], p[a]));
                let (du1, dv1, du2, dv2) = (uv[b * 2] - uv[a * 2], uv[b * 2 + 1] - uv[a * 2 + 1], uv[c * 2] - uv[a * 2], uv[c * 2 + 1] - uv[a * 2 + 1]);
                let det = du1 * dv2 - du2 * dv1;
                if det.abs() < 1e-12 {
                    continue;
                }
                let f = 1.0 / det;
                // glTF UV v points down the image, so the bitangent (+v up) is the negative v direction.
                let sdir = [(e1[0] * dv2 - e2[0] * dv1) * f, (e1[1] * dv2 - e2[1] * dv1) * f, (e1[2] * dv2 - e2[2] * dv1) * f];
                let tdir = [(e2[0] * du1 - e1[0] * du2) * f, (e2[1] * du1 - e1[1] * du2) * f, (e2[2] * du1 - e1[2] * du2) * f];
                for &k in &[a, b, c] {
                    for q in 0..3 {
                        tu[k][q] += sdir[q];
                        tv[k][q] -= tdir[q];
                    }
                }
            }
            (0..nv)
                .map(|i| {
                    let t = norm(sub(tu[i], n[i].map(|x| x * dot(n[i], tu[i]))));
                    let w = if dot(cross(n[i], t), tv[i]) < 0.0 { -1.0 } else { 1.0 };
                    [t[0], t[1], t[2], w]
                })
                .collect()
        }
    };
    for v in n.iter_mut() {
        *v = norm(*v);
    }

    // Texel density: texture pixels per metre of surface.
    let (mut wa, mut ua, mut outside) = (0.0f64, 0.0f64, 0usize);
    for t in idx.chunks(3) {
        let (a, b, c) = (t[0] as usize, t[1] as usize, t[2] as usize);
        let f = cross(sub(p[b], p[a]), sub(p[c], p[a]));
        wa += 0.5 * dot(f, f).sqrt() as f64;
        ua += 0.5 * ((uv[b * 2] - uv[a * 2]) * (uv[c * 2 + 1] - uv[a * 2 + 1]) - (uv[c * 2] - uv[a * 2]) * (uv[b * 2 + 1] - uv[a * 2 + 1])).abs() as f64;
        for &k in &[a, b, c] {
            if !(-0.001..=1.001).contains(&uv[k * 2]) || !(-0.001..=1.001).contains(&uv[k * 2 + 1]) {
                outside += 1;
            }
        }
    }
    let px_per_m = if wa > 0.0 { (r as f64 * (ua / wa).sqrt()) as f32 } else { 0.0 };

    // Bin triangles into bands of rows so each band is filled by one thread (deterministic).
    const BAND: usize = 8;
    let bands = r.div_ceil(BAND);
    let mut binned: Vec<Vec<u32>> = vec![Vec::new(); bands];
    let tris = idx.len() / 3;
    for t in 0..tris {
        let ys = [0, 1, 2].map(|k| uv[idx[t * 3 + k] as usize * 2 + 1] * r as f32 - 0.5);
        let y0 = ys.iter().cloned().fold(f32::MAX, f32::min).ceil().max(0.0) as usize;
        let y1 = ys.iter().cloned().fold(f32::MIN, f32::max).floor().min(r as f32 - 1.0);
        if y1 < 0.0 || y0 >= r {
            continue;
        }
        for b in y0 / BAND..=(y1 as usize) / BAND {
            binned[b].push(t as u32);
        }
    }

    let t_r = Instant::now();
    let (s, tile) = (ev.mat.rough.len().isqrt(), ev.tile);
    let mut albedo = vec![0.0f32; r * r * 3];
    let mut orm = vec![0.0f32; r * r * 3];
    let mut nrm = vec![0.0f32; r * r * 3];
    let mut cov = vec![0u8; r * r];
    let overlaps = Mutex::new(0usize);
    let ptrs = [Ptr(albedo.as_mut_ptr(), cov.as_mut_ptr()), Ptr(orm.as_mut_ptr(), cov.as_mut_ptr()), Ptr(nrm.as_mut_ptr(), cov.as_mut_ptr())];
    par::for_range(bands, 1, &|b0, b1| {
        let pt = ptrs;
        let mut ov = 0usize;
        for band in b0..b1 {
            let (ylo, yhi) = (band * BAND, ((band + 1) * BAND).min(r));
            for &t in &binned[band] {
                let k = [idx[t as usize * 3] as usize, idx[t as usize * 3 + 1] as usize, idx[t as usize * 3 + 2] as usize];
                let q = k.map(|v| (uv[v * 2] * r as f32 - 0.5, uv[v * 2 + 1] * r as f32 - 0.5));
                let area = (q[1].0 - q[0].0) * (q[2].1 - q[0].1) - (q[2].0 - q[0].0) * (q[1].1 - q[0].1);
                if area.abs() < 1e-12 {
                    continue;
                }
                let xs = [q[0].0, q[1].0, q[2].0];
                let ys = [q[0].1, q[1].1, q[2].1];
                let x0 = xs.iter().cloned().fold(f32::MAX, f32::min).ceil().max(0.0) as usize;
                let x1 = xs.iter().cloned().fold(f32::MIN, f32::max).floor().min(r as f32 - 1.0);
                let y0 = (ys.iter().cloned().fold(f32::MAX, f32::min).ceil().max(0.0) as usize).max(ylo);
                let y1 = (ys.iter().cloned().fold(f32::MIN, f32::max).floor().min(r as f32 - 1.0) as isize).min(yhi as isize - 1);
                if x1 < 0.0 || y1 < y0 as isize {
                    continue;
                }
                for y in y0..=y1 as usize {
                    for x in x0..=x1 as usize {
                        let (fx, fy) = (x as f32, y as f32);
                        let e = |a: (f32, f32), b: (f32, f32)| (b.0 - a.0) * (fy - a.1) - (b.1 - a.1) * (fx - a.0);
                        let w0 = e(q[1], q[2]) / area;
                        let w1 = e(q[2], q[0]) / area;
                        let w2 = 1.0 - w0 - w1;
                        if w0 < -1e-4 || w1 < -1e-4 || w2 < -1e-4 {
                            continue;
                        }
                        let mixv =
                            |a: [f32; 3], b: [f32; 3], c: [f32; 3]| [a[0] * w0 + b[0] * w1 + c[0] * w2, a[1] * w0 + b[1] * w1 + c[1] * w2, a[2] * w0 + b[2] * w1 + c[2] * w2];
                        let wp = mixv(p[k[0]], p[k[1]], p[k[2]]);
                        let wn = norm(mixv(n[k[0]], n[k[1]], n[k[2]]));
                        let t3 = |i: usize| [tan[k[i]][0], tan[k[i]][1], tan[k[i]][2]];
                        let wt = mixv(t3(0), t3(1), t3(2));
                        let tw = tan[k[0]][3];
                        // Triplanar weights: how much the surface faces X, Y and Z.
                        let wx = wn[0].abs().powi(4);
                        let wy = wn[1].abs().powi(4);
                        let wz = wn[2].abs().powi(4);
                        let ws = (wx + wy + wz).max(1e-12);
                        let w = [wx / ws, wy / ws, wz / ws];
                        // Texture coordinates per projection; "up" in the texture is +Y in the world.
                        let uvs = [(wp[2] / tile, -wp[1] / tile), (wp[0] / tile, -wp[2] / tile), (wp[0] / tile, -wp[1] / tile)];
                        let (mut col, mut ro, mut me, mut nw) = ([0.0f32; 3], 0.0f32, 0.0f32, [0.0f32; 3]);
                        for pi in 0..3 {
                            if w[pi] < 1e-4 {
                                continue;
                            }
                            let (u, v) = (uvs[pi].0.rem_euclid(1.0), uvs[pi].1.rem_euclid(1.0));
                            let c = render::sample3(&ev.mat.color, s, u, v);
                            for ch in 0..3 {
                                col[ch] += w[pi] * c[ch];
                            }
                            ro += w[pi] * sample(&ev.mat.rough, s, u, v);
                            me += w[pi] * sample(&ev.mat.metal, s, u, v);
                            // Whiteout blend: each projection's tangent-space normal, swizzled into world space.
                            let tn = render::sample3(&ev.normals, s, u, v);
                            let wv = match pi {
                                0 => {
                                    let a = [tn[0] + wn[2], tn[1] + wn[1], tn[2].abs() * wn[0]];
                                    [a[2], a[1], a[0]]
                                }
                                1 => {
                                    let a = [tn[0] + wn[0], tn[1] + wn[2], tn[2].abs() * wn[1]];
                                    [a[0], a[2], a[1]]
                                }
                                _ => [tn[0] + wn[0], tn[1] + wn[1], tn[2].abs() * wn[2]],
                            };
                            for ch in 0..3 {
                                nw[ch] += w[pi] * wv[ch];
                            }
                        }
                        let nw = norm(nw);
                        // Into the part's tangent space (glTF: bitangent = cross(normal, tangent) * w).
                        let tt = norm(sub(wt, wn.map(|x| x * dot(wn, wt))));
                        let bt = cross(wn, tt).map(|x| x * tw);
                        let ts = norm([dot(nw, tt), dot(nw, bt), dot(nw, wn)]);
                        let o = y * r + x;
                        // SAFETY: rows y belong to this band only; each band is handled by one piece.
                        unsafe {
                            if *pt[0].1.add(o) != 0 {
                                ov += 1;
                            }
                            *pt[0].1.add(o) = 1;
                            for ch in 0..3 {
                                *pt[0].0.add(o * 3 + ch) = col[ch];
                                *pt[2].0.add(o * 3 + ch) = ts[ch] * 0.5 + 0.5;
                            }
                            *pt[1].0.add(o * 3) = 1.0;
                            *pt[1].0.add(o * 3 + 1) = ro;
                            *pt[1].0.add(o * 3 + 2) = me;
                        }
                    }
                }
            }
        }
        *overlaps.lock().unwrap() += ov;
    });
    let covered = cov.iter().filter(|&&c| c != 0).count();

    let raster_ms = t_r.elapsed().as_secs_f64() * 1000.0;
    let t_d = Instant::now();
    // Dilate: spread edge texels outward (8 texels) so filtering and mipmaps never pull in empty
    // texture. Only the growing border is touched, not the whole image.
    let nbrs = |o: usize| {
        let (x, y) = ((o % r) as isize, (o / r) as isize);
        [(-1isize, 0isize), (1, 0), (0, -1), (0, 1), (-1, -1), (1, -1), (-1, 1), (1, 1)].into_iter().filter_map(move |(dx, dy)| {
            let (nx, ny) = (x + dx, y + dy);
            (nx >= 0 && ny >= 0 && nx < r as isize && ny < r as isize).then(|| ny as usize * r + nx as usize)
        })
    };
    let flags = par::map(r * r, |o| u8::from(cov[o] == 0 && nbrs(o).any(|q| cov[q] != 0)));
    let mut frontier: Vec<usize> = (0..r * r).filter(|&o| flags[o] != 0).collect();
    let mut queued = flags;
    for _ in 0..8 {
        if frontier.is_empty() {
            break;
        }
        let vals = par::map(frontier.len(), |i| {
            let mut acc = [0.0f32; 9];
            let mut cnt = 0.0f32;
            for q in nbrs(frontier[i]) {
                if cov[q] == 0 {
                    continue;
                }
                for ch in 0..3 {
                    acc[ch] += albedo[q * 3 + ch];
                    acc[3 + ch] += orm[q * 3 + ch];
                    acc[6 + ch] += nrm[q * 3 + ch];
                }
                cnt += 1.0;
            }
            acc.map(|a| a / cnt.max(1.0))
        });
        for (i, &o) in frontier.iter().enumerate() {
            let v = &vals[i];
            albedo[o * 3..o * 3 + 3].copy_from_slice(&v[0..3]);
            orm[o * 3..o * 3 + 3].copy_from_slice(&v[3..6]);
            nrm[o * 3..o * 3 + 3].copy_from_slice(&v[6..9]);
        }
        for &o in &frontier {
            cov[o] = 1;
        }
        let mut next = Vec::new();
        for &o in &frontier {
            for q in nbrs(o) {
                if cov[q] == 0 && queued[q] == 0 {
                    queued[q] = 1;
                    next.push(q);
                }
            }
        }
        frontier = next;
    }
    if std::env::var("PATINA_TIMING").is_ok() {
        eprintln!("  {part}: raster+shade {raster_ms:.1}ms, dilate {:.1}ms", t_d.elapsed().as_secs_f64() * 1000.0);
    }
    // Anything still empty: neutral values.
    for o in 0..r * r {
        if cov[o] == 0 {
            orm[o * 3] = 1.0;
            orm[o * 3 + 1] = 0.5;
            nrm[o * 3..o * 3 + 3].copy_from_slice(&[0.5, 0.5, 1.0]);
        }
    }
    let overlap = *overlaps.lock().unwrap() as f32 / covered.max(1) as f32;
    Ok(Baked { albedo, orm, normal: nrm, used: covered as f32 / (r * r) as f32, overlap, outside: outside as f32 / idx.len().max(1) as f32, tris, px_per_m })
}

pub fn apply(job: &ApplyJob, cache: &mut Cache) -> Result<ApplyResult, String> {
    if job.maps.is_empty() {
        return Err("give at least one --map PART=script.pat (PART is a node, mesh or material name, or *)".into());
    }
    let t0 = Instant::now();
    let mut g = gltf::read(&job.model)?;
    let mut evs: Vec<Evaluated> = Vec::new();
    for m in &job.maps {
        if evs.iter().any(|e| e.label == m.label) {
            continue;
        }
        let ev = engine::evaluate(&m.src, job.material_size, 1.0, cache).map_err(|e| format!("{}: {e}", m.label))?;
        let rep = report::build(&ev.mat, job.material_size, &ev.layers);
        if job.strict && rep.has_errors() {
            return Err(format!("{} was refused by the strict checks, so nothing was written:\n{}", m.label, rep.text()));
        }
        let normals = material::normal_map(&ev.mat.height, job.material_size, ev.mat.normal_strength);
        evs.push(Evaluated { label: m.label.clone(), mat: ev.mat, normals, tile: ev.tile });
    }
    let eval_ms = t0.elapsed().as_secs_f64() * 1000.0;

    // Which primitives get which material.
    let t1 = Instant::now();
    let instances = gltf::mesh_instances(&g.json);
    let meshes = g.json.get("meshes").map(|m| m.arr().to_vec()).unwrap_or_default();
    let materials = g.json.get("materials").map(|m| m.arr().to_vec()).unwrap_or_default();
    let mut warnings = Vec::new();
    let mut unmatched = Vec::new();
    struct Task {
        mesh: usize,
        prim: usize,
        name: String,
        map: usize,
        world: Mat4,
    }
    let mut tasks: Vec<Task> = Vec::new();
    let mut matched_maps = vec![false; job.maps.len()];
    for (mi, mesh) in meshes.iter().enumerate() {
        let users: Vec<&(String, usize, Mat4)> = instances.iter().filter(|i| i.1 == mi).collect();
        let Some(first) = users.first() else { continue };
        if users.len() > 1 {
            warnings.push(format!("mesh {mi} is used by {} nodes; it was baked where '{}' stands, and the others share that texture", users.len(), first.0));
        }
        let mesh_name = mesh.get("name").and_then(|n| n.str()).unwrap_or("").to_string();
        for (pi, prim) in mesh.get("primitives").map(|p| p.arr().to_vec()).unwrap_or_default().iter().enumerate() {
            let mat_name =
                prim.get("material").and_then(|m| m.num()).and_then(|m| materials.get(m as usize)).and_then(|m| m.get("name")).and_then(|n| n.str()).unwrap_or("").to_string();
            let names: Vec<&str> = users.iter().map(|u| u.0.as_str()).chain([mesh_name.as_str(), mat_name.as_str()]).filter(|s| !s.is_empty()).collect();
            let label = names.first().map(|s| s.to_string()).unwrap_or_else(|| format!("mesh {mi}"));
            let hit = job.maps.iter().position(|m| names.iter().any(|n| *n == m.part)).or_else(|| job.maps.iter().position(|m| m.part == "*"));
            match hit {
                Some(k) => {
                    matched_maps[k] = true;
                    let name = if meshes[mi].get("primitives").map(|p| p.arr().len()).unwrap_or(1) > 1 { format!("{label}#{pi}") } else { label };
                    tasks.push(Task { mesh: mi, prim: pi, name, map: k, world: first.2 });
                }
                None => unmatched.push(label),
            }
        }
    }
    for (k, m) in job.maps.iter().enumerate() {
        if !matched_maps[k] {
            let mut names: Vec<String> = instances.iter().map(|i| i.0.clone()).filter(|s| !s.is_empty()).collect();
            names.extend(meshes.iter().filter_map(|m| m.get("name").and_then(|n| n.str()).map(String::from)));
            names.extend(materials.iter().filter_map(|m| m.get("name").and_then(|n| n.str()).map(String::from)));
            names.sort();
            names.dedup();
            return Err(format!(
                "--map {}=...: no node, mesh or material is called '{}'{}; the model has: {}",
                m.part,
                m.part,
                crate::eval::suggest(&m.part, names.iter().map(|s| s.as_str())),
                names.join(", ")
            ));
        }
    }

    // Bake every part at once (each bake also splits its own work across the pool).
    let results: Vec<Result<Baked, String>> = std::thread::scope(|sc| {
        let hs: Vec<_> = tasks
            .iter()
            .map(|t| {
                let (g, meshes, evs) = (&g, &meshes, &evs);
                sc.spawn(move || {
                    let prim = &meshes[t.mesh].get("primitives").unwrap().arr()[t.prim];
                    let ev = evs.iter().find(|e| e.label == job.maps[t.map].label).unwrap();
                    bake(g, prim, &t.world, ev, job.size, &t.name)
                })
            })
            .collect();
        hs.into_iter().map(|h| h.join().unwrap_or_else(|_| Err("bake panicked".into()))).collect()
    });
    let mut baked = Vec::new();
    for (t, b) in tasks.iter().zip(results) {
        let b = b?;
        let ev = evs.iter().find(|e| e.label == job.maps[t.map].label).unwrap();
        if b.outside > 0.01 {
            warnings.push(format!("{}: {:.0}% of its UVs fall outside 0..1, so parts of it were not baked; it needs a fresh unwrap", t.name, b.outside * 100.0));
        }
        if b.overlap > 0.02 {
            warnings.push(format!("{}: UV islands overlap on {:.0}% of the texture, so those surfaces share texture; unwrap it without overlaps", t.name, b.overlap * 100.0));
        }
        let mat_px = ev.mat.rough.len().isqrt() as f32 / ev.tile;
        if b.px_per_m > mat_px * 1.5 {
            warnings.push(format!(
                "{}: the bake has {:.0} px/m but the material only {:.0} px/m, so it will look soft; raise --material-size to {}",
                t.name,
                b.px_per_m,
                mat_px,
                ((b.px_per_m * ev.tile) as usize).next_power_of_two().min(8192)
            ));
        }
        baked.push(b);
    }
    let bake_ms = t1.elapsed().as_secs_f64() * 1000.0;

    // Encode every texture at once.
    let t2 = Instant::now();
    let r = job.size;
    let pngs: Vec<Vec<u8>> = std::thread::scope(|sc| {
        let hs: Vec<_> = baked.iter().flat_map(|b| [&b.albedo, &b.orm, &b.normal]).map(|px| sc.spawn(move || png::encode(r, r, 3, false, px, job.compress))).collect();
        hs.into_iter().map(|h| h.join().expect("encoder panicked")).collect()
    });
    let encode_ms = t2.elapsed().as_secs_f64() * 1000.0;

    let t3 = Instant::now();
    let sampler = {
        let s = g.json.arr_mut("samplers");
        s.push(Json::obj(vec![("magFilter", Json::Num(9729.0)), ("minFilter", Json::Num(9987.0))]));
        s.len() - 1
    };
    let mut parts = Vec::new();
    for (ti, t) in tasks.iter().enumerate() {
        let mut tex = [0usize; 3];
        for (k, suffix) in ["albedo", "orm", "normal"].iter().enumerate() {
            let view = g.add_view(&pngs[ti * 3 + k]);
            let images = g.json.arr_mut("images");
            images.push(Json::obj(vec![("name", Json::Str(format!("{}_{suffix}", t.name))), ("mimeType", Json::Str("image/png".into())), ("bufferView", Json::Num(view as f64))]));
            let img = images.len() - 1;
            let textures = g.json.arr_mut("textures");
            textures.push(Json::obj(vec![("source", Json::Num(img as f64)), ("sampler", Json::Num(sampler as f64))]));
            tex[k] = textures.len() - 1;
        }
        let ev = evs.iter().find(|e| e.label == job.maps[t.map].label).unwrap();
        let mats = g.json.arr_mut("materials");
        mats.push(Json::obj(vec![
            ("name", Json::Str(format!("{} (patina: {})", t.name, job.maps[t.map].label))),
            (
                "pbrMetallicRoughness",
                Json::obj(vec![
                    ("baseColorTexture", Json::obj(vec![("index", Json::Num(tex[0] as f64))])),
                    ("metallicRoughnessTexture", Json::obj(vec![("index", Json::Num(tex[1] as f64))])),
                    ("metallicFactor", Json::Num(1.0)),
                    ("roughnessFactor", Json::Num(1.0)),
                ]),
            ),
            ("normalTexture", Json::obj(vec![("index", Json::Num(tex[2] as f64))])),
        ]));
        let new_mat = mats.len() - 1;
        let meshes = g.json.get_mut("meshes").unwrap();
        if let Json::Arr(ms) = meshes {
            if let Some(Json::Arr(ps)) = ms[t.mesh].get_mut("primitives") {
                ps[t.prim].set("material", Json::Num(new_mat as f64));
            }
        }
        let b = &baked[ti];
        parts.push(PartResult {
            name: t.name.clone(),
            label: job.maps[t.map].label.clone(),
            kind: ev.mat.kind.clone(),
            triangles: b.tris,
            used: b.used,
            px_per_m: b.px_per_m,
            material_px_per_m: ev.mat.rough.len().isqrt() as f32 / ev.tile,
        });
    }
    if let Some(asset) = g.json.get_mut("asset") {
        let gen = asset.get("generator").and_then(|x| x.str()).unwrap_or("").to_string();
        asset.set("generator", Json::Str(if gen.is_empty() { "patina".into() } else { format!("{gen} + patina") }));
    }
    gltf::write(&job.out, &g)?;
    let write_ms = t3.elapsed().as_secs_f64() * 1000.0;
    Ok(ApplyResult { parts, unmatched, warnings, ms: [eval_ms, bake_ms, encode_ms, write_ms] })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A unit cube with each face in its own quarter of UV space (two faces share nothing).
    fn cube_glb(path: &std::path::Path) {
        let mut pos = Vec::new();
        let mut uv = Vec::new();
        let mut idx: Vec<u16> = Vec::new();
        let faces: [([f32; 3], [f32; 3], [f32; 3]); 6] = [
            ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
            ([-1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0, 0.0]),
            ([0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]),
            ([0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
            ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
            ([0.0, 0.0, -1.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]),
        ];
        for (f, (n, a, b)) in faces.iter().enumerate() {
            let (ox, oy) = ((f % 3) as f32 / 3.0, (f / 3) as f32 / 2.0);
            for (i, (s, t)) in [(-1.0f32, -1.0f32), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].iter().enumerate() {
                for c in 0..3 {
                    pos.push(n[c] * 0.5 + a[c] * s * 0.5 + b[c] * t * 0.5);
                }
                let _ = i;
                uv.push(ox + (s * 0.5 + 0.5) * 0.3 + 0.01);
                uv.push(oy + (t * 0.5 + 0.5) * 0.45 + 0.01);
            }
            let o = (f * 4) as u16;
            idx.extend_from_slice(&[o, o + 1, o + 2, o, o + 2, o + 3]);
        }
        let mut bin = Vec::new();
        for v in &pos {
            bin.extend_from_slice(&v.to_le_bytes());
        }
        let uv_off = bin.len();
        for v in &uv {
            bin.extend_from_slice(&v.to_le_bytes());
        }
        let ix_off = bin.len();
        for v in &idx {
            bin.extend_from_slice(&v.to_le_bytes());
        }
        let json = format!(
            r#"{{"asset":{{"version":"2.0"}},"scene":0,"scenes":[{{"nodes":[0]}}],"nodes":[{{"name":"Box","mesh":0,"translation":[0,2,0]}}],
            "meshes":[{{"name":"BoxMesh","primitives":[{{"attributes":{{"POSITION":0,"TEXCOORD_0":1}},"indices":2}}]}}],
            "buffers":[{{"byteLength":{}}}],
            "bufferViews":[{{"buffer":0,"byteOffset":0,"byteLength":{uv_off}}},{{"buffer":0,"byteOffset":{uv_off},"byteLength":{}}},{{"buffer":0,"byteOffset":{ix_off},"byteLength":{}}}],
            "accessors":[{{"bufferView":0,"componentType":5126,"count":24,"type":"VEC3"}},{{"bufferView":1,"componentType":5126,"count":24,"type":"VEC2"}},{{"bufferView":2,"componentType":5123,"count":36,"type":"SCALAR"}}]}}"#,
            bin.len(),
            ix_off - uv_off,
            bin.len() - ix_off
        );
        gltf::write(path, &Glb { json: crate::json::parse(&json).unwrap(), bin }).unwrap();
    }

    #[test]
    fn apply_textures_a_cube_and_keeps_its_geometry() {
        let dir = std::env::temp_dir().join(format!("patina_apply_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (src, out) = (dir.join("cube.glb"), dir.join("cube_out.glb"));
        cube_glb(&src);
        let job = ApplyJob {
            model: src.clone(),
            out: out.clone(),
            maps: vec![PartMap { part: "Box".into(), src: "out = stone()".into(), label: "stone".into() }],
            size: 128,
            material_size: 128,
            strict: true,
            compress: true,
        };
        let r = apply(&job, &mut Cache::default()).unwrap();
        assert_eq!(r.parts.len(), 1);
        assert_eq!(r.parts[0].triangles, 12);
        assert!(r.parts[0].used > 0.5, "six faces fill most of the texture, used {}", r.parts[0].used);
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
        let g = gltf::read(&out).unwrap();
        assert_eq!(g.json.get("images").unwrap().arr().len(), 3);
        let before = gltf::read(&src).unwrap();
        assert_eq!(g.floats(0, 3).unwrap(), before.floats(0, 3).unwrap(), "positions must not change");
        let mat = g.json.get("meshes").unwrap().arr()[0].get("primitives").unwrap().arr()[0].get("material").unwrap().num().unwrap() as usize;
        assert!(g.json.get("materials").unwrap().arr()[mat].get("normalTexture").is_some());
        // Every embedded image is a PNG.
        for im in g.json.get("images").unwrap().arr() {
            let v = im.get("bufferView").unwrap().num().unwrap() as usize;
            let bv = &g.json.get("bufferViews").unwrap().arr()[v];
            let o = bv.get("byteOffset").unwrap().num().unwrap() as usize;
            assert_eq!(&g.bin[o..o + 4], b"\x89PNG");
        }
        // Same input, same bytes.
        let out2 = dir.join("cube_out2.glb");
        apply(&ApplyJob { out: out2.clone(), ..job }, &mut Cache::default()).unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), std::fs::read(&out2).unwrap());
        // A wrong part name lists the real ones.
        let bad = ApplyJob {
            model: src,
            out: dir.join("x.glb"),
            maps: vec![PartMap { part: "Bx".into(), src: "out = stone()".into(), label: "s".into() }],
            size: 64,
            material_size: 64,
            strict: true,
            compress: true,
        };
        let e = apply(&bad, &mut Cache::default()).err().unwrap();
        assert!(e.contains("Box") && e.contains("BoxMesh"), "{e}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn fuzz_damaged_models_never_panic() {
        let n: usize = std::env::var("PATINA_FUZZ").ok().and_then(|v| v.parse().ok()).unwrap_or(300);
        let dir = std::env::temp_dir().join(format!("patina_glb_fuzz_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("cube.glb");
        cube_glb(&src);
        let good = std::fs::read(&src).unwrap();
        let jlen = u32::from_le_bytes([good[12], good[13], good[14], good[15]]) as usize;
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut rnd = |m: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % m.max(1) as u64) as usize
        };
        let mut cache = Cache::default();
        let (mut ok, mut err) = (0, 0);
        for i in 0..n {
            let mut d = good.clone();
            for _ in 0..1 + rnd(6) {
                if d.len() < good.len() {
                    break; // already truncated
                }
                match rnd(4) {
                    // A digit in the JSON changed: counts, offsets, indices, strides.
                    0 => {
                        let digits: Vec<usize> = (20..20 + jlen).filter(|&k| d[k].is_ascii_digit()).collect();
                        let k = digits[rnd(digits.len())];
                        d[k] = b"0123456789"[rnd(10)];
                    }
                    // Any byte of the geometry changed (positions, UVs, indices).
                    1 => {
                        let k = 20 + jlen + 8 + rnd(d.len() - 28 - jlen);
                        d[k] = rnd(256) as u8;
                    }
                    // A whole float made extreme or not-a-number.
                    2 => {
                        let k = (20 + jlen + 8 + rnd(d.len() - 32 - jlen)) & !3;
                        let v = [f32::NAN, f32::INFINITY, -1e30, 1e30, 0.0, -0.0][rnd(6)];
                        d[k..k + 4].copy_from_slice(&v.to_le_bytes());
                    }
                    // Truncated or a header field changed.
                    _ => {
                        if rnd(2) == 0 {
                            d.truncate(rnd(d.len()));
                        } else if d.len() > 16 {
                            let k = rnd(16);
                            d[k] = rnd(256) as u8;
                        }
                    }
                }
            }
            let path = dir.join("bad.glb");
            std::fs::write(&path, &d).unwrap();
            let job = ApplyJob {
                model: path,
                out: dir.join("bad_out.glb"),
                maps: vec![PartMap { part: "*".into(), src: "out = stone()".into(), label: "stone".into() }],
                size: 64,
                material_size: 32,
                strict: true,
                compress: false,
            };
            let t = Instant::now();
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| apply(&job, &mut cache))) {
                Ok(Ok(_)) => ok += 1,
                Ok(Err(_)) => err += 1,
                Err(p) => {
                    let msg = p.downcast_ref::<String>().cloned().or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default();
                    std::fs::write(dir.join(format!("panic_{i}.glb")), &d).ok();
                    panic!("damaged model {i} panicked: {msg} (kept in {})", dir.display());
                }
            }
            assert!(t.elapsed().as_secs_f64() < 2.0, "damaged model {i} took {:?}", t.elapsed());
        }
        eprintln!("glb fuzz: {n} damaged models, {ok} applied, {err} refused with an error");
        std::fs::remove_dir_all(&dir).ok();
    }
}
