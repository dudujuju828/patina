//! A quick look at a textured model, for agents: `patina apply --preview` renders the baked parts from
//! two sides with a software rasterizer (a few tens of milliseconds), plus the same views with every
//! layer painted in its own colour, so "where did the moss go?" has an answer without Blender.

use crate::material::{linear_to_srgb, srgb_to_linear};
use crate::par;

/// One baked part, in world space (glTF: Y up), with its maps.
pub struct ViewPart {
    pub p: Vec<[f32; 3]>,
    pub n: Vec<[f32; 3]>,
    pub t: Vec<[f32; 4]>,
    pub uv: Vec<[f32; 2]>,
    pub idx: Vec<u32>,
    pub r: usize,
    /// sRGB 0..1, r*r*3.
    pub albedo: Vec<f32>,
    /// occlusion, roughness, metal; r*r*3.
    pub orm: Vec<f32>,
    /// Tangent-space normal, encoded 0..1; r*r*3.
    pub normal: Vec<f32>,
    /// Each layer's mask per texel, r*r*labels.len(); and the layer labels ("moss by up").
    pub masks: Vec<f32>,
    pub labels: Vec<String>,
}

/// Colours for layers in the layer view, in order of first appearance across parts.
pub const LAYER_COLOURS: [([f32; 3], &str); 6] = [
    ([0.90, 0.15, 0.10], "red"),
    ([0.10, 0.45, 0.95], "blue"),
    ([0.98, 0.80, 0.10], "yellow"),
    ([0.85, 0.20, 0.85], "magenta"),
    ([0.10, 0.80, 0.75], "cyan"),
    ([0.98, 0.50, 0.05], "orange"),
];

const PANEL: usize = 512;
const SS: usize = 2;

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn norm(v: [f32; 3]) -> [f32; 3] {
    let l = dot(v, v).sqrt();
    if l > 1e-12 {
        [v[0] / l, v[1] / l, v[2] / l]
    } else {
        [0.0, 1.0, 0.0]
    }
}

/// Bilinear sample of an r*r*3 map at glTF UV (u, v), clamped at the edges.
fn tex3(m: &[f32], r: usize, u: f32, v: f32) -> [f32; 3] {
    let x = (u * r as f32 - 0.5).clamp(0.0, r as f32 - 1.0);
    let y = (v * r as f32 - 0.5).clamp(0.0, r as f32 - 1.0);
    let (x0, y0) = (x.floor() as usize, y.floor() as usize);
    let (x1, y1) = ((x0 + 1).min(r - 1), (y0 + 1).min(r - 1));
    let (tx, ty) = (x - x0 as f32, y - y0 as f32);
    let at = |x: usize, y: usize, c: usize| m[(y * r + x) * 3 + c];
    let mut o = [0.0; 3];
    for (c, oc) in o.iter_mut().enumerate() {
        let a = at(x0, y0, c) + (at(x1, y0, c) - at(x0, y0, c)) * tx;
        let b = at(x0, y1, c) + (at(x1, y1, c) - at(x0, y1, c)) * tx;
        *oc = a + (b - a) * ty;
    }
    o
}

struct Cam {
    eye: [f32; 3],
    right: [f32; 3],
    up: [f32; 3],
    fwd: [f32; 3],
    focal: f32,
}

impl Cam {
    fn new(centre: [f32; 3], radius: f32, azimuth_deg: f32, elevation_deg: f32) -> Cam {
        let (az, el) = (azimuth_deg.to_radians(), elevation_deg.to_radians());
        // glTF: Y up; azimuth measured around Y from +Z (the model's front).
        let dir = [el.cos() * az.sin(), el.sin(), el.cos() * az.cos()];
        let fov = 30f32.to_radians();
        let dist = radius / (fov * 0.5).sin() * 1.02;
        let eye = [centre[0] + dir[0] * dist, centre[1] + dir[1] * dist, centre[2] + dir[2] * dist];
        let fwd = norm(sub(centre, eye));
        let right = norm(cross(fwd, [0.0, 1.0, 0.0]));
        let up = cross(right, fwd);
        Cam { eye, right, up, fwd, focal: 1.0 / (fov * 0.5).tan() }
    }
    /// Screen x, y in pixels (size s) and view depth.
    fn project(&self, p: [f32; 3], s: f32) -> [f32; 3] {
        let d = sub(p, self.eye);
        let z = dot(d, self.fwd).max(1e-4);
        let x = dot(d, self.right) * self.focal / z;
        let y = dot(d, self.up) * self.focal / z;
        [(x * 0.5 + 0.5) * s, (0.5 - y * 0.5) * s, z]
    }
}

/// Which triangle of which part each pixel sees, and where in it (perspective-correct barycentrics).
fn raster(parts: &[ViewPart], cam: &Cam, s: usize) -> Vec<(u32, u32, [f32; 2])> {
    let mut depth = vec![f32::MAX; s * s];
    let mut vis = vec![(u32::MAX, 0u32, [0.0f32; 2]); s * s];
    for (pi, part) in parts.iter().enumerate() {
        let sp: Vec<[f32; 3]> = part.p.iter().map(|&p| cam.project(p, s as f32)).collect();
        for (ti, t) in part.idx.chunks_exact(3).enumerate() {
            let (a, b, c) = (sp[t[0] as usize], sp[t[1] as usize], sp[t[2] as usize]);
            let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
            if area.abs() < 1e-9 {
                continue;
            }
            let x0 = a[0].min(b[0]).min(c[0]).floor().max(0.0) as usize;
            let x1 = (a[0].max(b[0]).max(c[0]).ceil() as usize).min(s);
            let y0 = a[1].min(b[1]).min(c[1]).floor().max(0.0) as usize;
            let y1 = (a[1].max(b[1]).max(c[1]).ceil() as usize).min(s);
            let (ia, ib, ic) = (1.0 / a[2], 1.0 / b[2], 1.0 / c[2]);
            for y in y0..y1 {
                let py = y as f32 + 0.5;
                for x in x0..x1 {
                    let px = x as f32 + 0.5;
                    let w0 = ((b[0] - px) * (c[1] - py) - (b[1] - py) * (c[0] - px)) / area;
                    let w1 = ((c[0] - px) * (a[1] - py) - (c[1] - py) * (a[0] - px)) / area;
                    let w2 = 1.0 - w0 - w1;
                    if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                        continue;
                    }
                    let iz = w0 * ia + w1 * ib + w2 * ic;
                    let z = 1.0 / iz;
                    let o = y * s + x;
                    if z < depth[o] {
                        depth[o] = z;
                        vis[o] = (pi as u32, ti as u32, [w0 * ia * z, w1 * ib * z]);
                    }
                }
            }
        }
    }
    vis
}

/// One view: the lit model, and (with `layers`) its layer view, from a single raster pass.
fn panel(parts: &[ViewPart], cam: &Cam, layers: bool, colour_of: &[Vec<usize>], ps: usize, plain: bool) -> (Vec<f32>, Vec<f32>) {
    let s = ps * SS;
    let vis = raster(parts, cam, s);
    let lit = shade_panel(parts, cam, &vis, false, colour_of, ps, plain);
    let lay = if layers { shade_panel(parts, cam, &vis, true, colour_of, ps, plain) } else { Vec::new() };
    (lit, lay)
}

#[allow(clippy::too_many_arguments)]
fn shade_panel(parts: &[ViewPart], cam: &Cam, vis: &[(u32, u32, [f32; 2])], layers: bool, colour_of: &[Vec<usize>], ps: usize, plain: bool) -> Vec<f32> {
    let s = ps * SS;
    let key = norm([
        cam.right[0] * -0.6 + cam.up[0] * 0.9 - cam.fwd[0] * 0.5,
        cam.right[1] * -0.6 + cam.up[1] * 0.9 - cam.fwd[1] * 0.5,
        cam.right[2] * -0.6 + cam.up[2] * 0.9 - cam.fwd[2] * 0.5,
    ]);
    let fill = norm([cam.right[0] * 0.8 - cam.fwd[0] * 0.3, cam.right[1] * 0.8 - cam.fwd[1] * 0.3 + 0.2, cam.right[2] * 0.8 - cam.fwd[2] * 0.3]);
    let mut big = vec![0.0f32; s * s * 3];
    par::rows(&mut big, s * 3, |y, row| {
        for x in 0..s {
            let (pi, ti, [b0, b1]) = vis[y * s + x];
            let o = x * 3;
            if pi == u32::MAX {
                let bg = if plain { 0.93 } else { 0.86 - 0.10 * (y as f32 / s as f32) };
                row[o..o + 3].copy_from_slice(&[bg, bg, bg]);
                continue;
            }
            let part = &parts[pi as usize];
            let k = [part.idx[ti as usize * 3] as usize, part.idx[ti as usize * 3 + 1] as usize, part.idx[ti as usize * 3 + 2] as usize];
            let b2 = 1.0 - b0 - b1;
            let lerp3 = |a: [f32; 3], b: [f32; 3], c: [f32; 3]| [a[0] * b0 + b[0] * b1 + c[0] * b2, a[1] * b0 + b[1] * b1 + c[1] * b2, a[2] * b0 + b[2] * b1 + c[2] * b2];
            let pos = lerp3(part.p[k[0]], part.p[k[1]], part.p[k[2]]);
            let view = norm(sub(cam.eye, pos));
            let mut ng = norm(lerp3(part.n[k[0]], part.n[k[1]], part.n[k[2]]));
            let t4 = |i: usize| [part.t[k[i]][0], part.t[k[i]][1], part.t[k[i]][2]];
            let mut tg = norm(lerp3(t4(0), t4(1), t4(2)));
            if dot(ng, view) < 0.0 {
                ng = ng.map(|v| -v);
                tg = tg.map(|v| -v);
            }
            let u = part.uv[k[0]][0] * b0 + part.uv[k[1]][0] * b1 + part.uv[k[2]][0] * b2;
            let v = part.uv[k[0]][1] * b0 + part.uv[k[1]][1] * b1 + part.uv[k[2]][1] * b2;
            let r = part.r;
            let tn = tex3(&part.normal, r, u, v).map(|c| c * 2.0 - 1.0);
            let bt = cross(ng, tg).map(|c| c * part.t[k[0]][3]);
            let mut nn = norm([tg[0] * tn[0] + bt[0] * tn[1] + ng[0] * tn[2], tg[1] * tn[0] + bt[1] * tn[1] + ng[1] * tn[2], tg[2] * tn[0] + bt[2] * tn[1] + ng[2] * tn[2]]);
            if dot(nn, view) < 0.0 {
                nn = ng;
            }
            let c = tex3(&part.albedo, r, u, v);
            let orm = tex3(&part.orm, r, u, v);
            let (ao, rough, metal) = (orm[0].clamp(0.0, 1.0), orm[1].clamp(0.04, 1.0), orm[2].clamp(0.0, 1.0));
            let mut albedo = c.map(srgb_to_linear);
            let (rough, metal) = if layers {
                // Layer view: the surface in grey, each layer painted over it in its colour.
                let luma = 0.2126 * albedo[0] + 0.7152 * albedo[1] + 0.0722 * albedo[2];
                let g = 0.18 + 0.35 * luma.sqrt();
                albedo = [g, g, g];
                let n_l = part.labels.len();
                if n_l > 0 {
                    let tx = ((u * r as f32) as usize).min(r - 1);
                    let ty = ((v * r as f32) as usize).min(r - 1);
                    let base = (ty * r + tx) * n_l;
                    for (li, &ci) in colour_of[pi as usize].iter().enumerate() {
                        let m = part.masks[base + li].clamp(0.0, 1.0);
                        let lc = LAYER_COLOURS[ci % LAYER_COLOURS.len()].0.map(srgb_to_linear);
                        for ch in 0..3 {
                            albedo[ch] += (lc[ch] - albedo[ch]) * m;
                        }
                    }
                }
                (0.8, 0.0)
            } else {
                (rough, metal)
            };
            let mut lit = [0.0f32; 3];
            for (l, e) in [(key, 2.6f32), (fill, 0.9)] {
                let ndl = dot(nn, l).max(0.0);
                if ndl <= 0.0 {
                    continue;
                }
                let h = norm([l[0] + view[0], l[1] + view[1], l[2] + view[2]]);
                let ndv = dot(nn, view).max(1e-3);
                let ndh = dot(nn, h).max(0.0);
                let vdh = dot(view, h).max(0.0);
                let a2 = (rough * rough).powi(2);
                let d = a2 / (std::f32::consts::PI * (ndh * ndh * (a2 - 1.0) + 1.0).powi(2));
                let kk = (rough + 1.0).powi(2) / 8.0;
                let gg = (ndl / (ndl * (1.0 - kk) + kk)) * (ndv / (ndv * (1.0 - kk) + kk));
                let fw = (1.0 - vdh).powi(5);
                for ch in 0..3 {
                    let f0 = 0.04 * (1.0 - metal) + albedo[ch] * metal;
                    let f = f0 + (1.0 - f0) * fw;
                    let spec = d * gg * f / (4.0 * ndl.max(1e-3) * ndv);
                    lit[ch] += ((albedo[ch] * (1.0 - metal) / std::f32::consts::PI) + spec) * ndl * e;
                }
            }
            let sky = 0.5 + 0.5 * nn[1];
            for ch in 0..3 {
                let f0 = 0.04 * (1.0 - metal) + albedo[ch] * metal;
                let amb = (0.32 * albedo[ch] * (1.0 - metal) + 0.25 * f0) * (0.55 + 0.45 * sky) * (0.4 + 0.6 * ao);
                let l = lit[ch] + amb;
                row[o + ch] = linear_to_srgb(l / (1.0 + l * 0.25));
            }
        }
    });
    // Downsample SS x SS to the panel.
    let mut out = vec![0.0f32; ps * ps * 3];
    par::rows(&mut out, ps * 3, |y, row| {
        for x in 0..ps {
            for ch in 0..3 {
                let mut acc = 0.0;
                for dy in 0..SS {
                    for dx in 0..SS {
                        acc += big[((y * SS + dy) * s + x * SS + dx) * 3 + ch];
                    }
                }
                row[x * 3 + ch] = acc / (SS * SS) as f32;
            }
        }
    });
    out
}

fn bounds(parts: &[ViewPart]) -> ([f32; 3], f32) {
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for p in parts.iter().flat_map(|p| p.p.iter()) {
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    if lo[0] > hi[0] {
        lo = [0.0; 3];
        hi = [1.0; 3];
    }
    ([(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5, (lo[2] + hi[2]) * 0.5], (dot(sub(hi, lo), sub(hi, lo)).sqrt() * 0.5).max(1e-3))
}

/// One picture of the model for a catalogue: front-left from a little above, evenly lit, plain
/// light background, `size` pixels square.
pub fn picture(parts: &[ViewPart], size: usize) -> (usize, usize, Vec<f32>) {
    let (centre, radius) = bounds(parts);
    let cam = Cam::new(centre, radius, -40.0, 22.0);
    let (img, _) = panel(parts, &cam, false, &vec![Vec::new(); parts.len()], size, true);
    (size, size, img)
}

/// Render the parts: two views (front-left and back-right, from a little above); with layers, a second
/// row shows the same views with each layer in its colour. Returns (width, height, sRGB samples) and
/// the legend: (layer label, colour name) in colour order.
pub fn render(parts: &[ViewPart]) -> (usize, usize, Vec<f32>, Vec<(String, &'static str)>) {
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for p in parts.iter().flat_map(|p| p.p.iter()) {
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    if lo[0] > hi[0] {
        lo = [0.0; 3];
        hi = [1.0; 3];
    }
    let centre = [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5, (lo[2] + hi[2]) * 0.5];
    let radius = (dot(sub(hi, lo), sub(hi, lo)).sqrt() * 0.5).max(1e-3);
    // Every distinct layer label gets one colour, wherever it appears.
    let mut legend: Vec<String> = Vec::new();
    let colour_of: Vec<Vec<usize>> = parts
        .iter()
        .map(|p| {
            p.labels
                .iter()
                .map(|l| {
                    if let Some(i) = legend.iter().position(|x| x == l) {
                        i
                    } else {
                        legend.push(l.clone());
                        legend.len() - 1
                    }
                })
                .collect()
        })
        .collect();
    let cams = [Cam::new(centre, radius, -40.0, 22.0), Cam::new(centre, radius, 140.0, 22.0)];
    let rows = if legend.is_empty() { 1 } else { 2 };
    let (w, h) = (PANEL * 2, PANEL * rows);
    let mut img = vec![0.0f32; w * h * 3];
    // Both views at once; each spreads its own shading over the pool.
    let views: Vec<(Vec<f32>, Vec<f32>)> = std::thread::scope(|sc| {
        let hs: Vec<_> = cams.iter().map(|cam| sc.spawn(|| panel(parts, cam, rows == 2, &colour_of, PANEL, false))).collect();
        hs.into_iter().map(|h| h.join().expect("preview panel")).collect()
    });
    for (ci, (lit, lay)) in views.iter().enumerate() {
        for (row, p) in [lit, lay].into_iter().enumerate().take(rows) {
            for y in 0..PANEL {
                let dst = ((row * PANEL + y) * w + ci * PANEL) * 3;
                img[dst..dst + PANEL * 3].copy_from_slice(&p[y * PANEL * 3..(y + 1) * PANEL * 3]);
            }
        }
    }
    let legend = legend.into_iter().enumerate().map(|(i, l)| (l, LAYER_COLOURS[i % LAYER_COLOURS.len()].1)).collect();
    (w, h, img, legend)
}
