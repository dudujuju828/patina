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
use crate::surface::{Mask, MatNode, Point, Word};
use crate::{par, png, report};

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
    /// Size the materials are evaluated at; 0 = chosen from the parts' texel density (1024 or 2048).
    pub material_size: usize,
    pub strict: bool,
    pub compress: bool,
    /// Render a look at the textured model (see `view`).
    pub preview: bool,
    /// Also render one catalogue picture of it (plain background, one view, 1024 px).
    pub picture: bool,
    /// Write the textured model. Without it, apply only reports (and previews): the fast loop.
    pub write: bool,
    /// Bake ambient occlusion into the ORM texture's red channel, seen out to this many metres:
    /// negative = a distance chosen from the model's size, 0 = none.
    pub ao: f32,
}

pub struct PartResult {
    pub name: String,
    pub label: String,
    pub kind: String,
    pub triangles: usize,
    pub used: f32,
    pub px_per_m: f32,
    pub material_px_per_m: f32,
    /// Separate pieces in the part (connected groups of triangles).
    pub pieces: usize,
    /// Each layer's kind and the share of the part it covers.
    pub layers: Vec<(String, f32)>,
    /// What each fit() in the part's script changed.
    pub fits: Vec<String>,
    /// Mean brightness (sRGB 0..255), roughness and metal of the finished part, layers included.
    pub surface: [f32; 3],
}

pub struct ApplyResult {
    /// Whether the model was written.
    pub wrote: bool,
    /// The distance ambient occlusion was baked out to (0 = none).
    pub ao: f32,
    pub parts: Vec<PartResult>,
    pub unmatched: Vec<String>,
    pub warnings: Vec<String>,
    pub ms: [f64; 4], // evaluate, bake, encode, write
    /// The preview PNG, the layer colours in it, and how long it took.
    pub preview: Option<Preview>,
    /// Where the CLI wrote the preview and the picture.
    pub preview_path: Option<std::path::PathBuf>,
    pub picture_path: Option<std::path::PathBuf>,
}

pub struct Preview {
    pub png: Vec<u8>,
    /// The catalogue picture, if asked for.
    pub picture: Option<Vec<u8>>,
    pub legend: Vec<(String, &'static str)>,
    pub ms: f64,
}

impl Preview {
    pub fn describe(&self) -> String {
        let mut s = format!("two views of the textured model ({:.0}ms)", self.ms);
        if !self.legend.is_empty() {
            s += "; bottom row: the same views with each layer in its colour (";
            s += &self.legend.iter().map(|(l, c)| format!("{c} = {l}")).collect::<Vec<_>>().join(", ");
            s += ")";
        }
        s
    }
}

impl ApplyResult {
    pub fn text(&self, out: &std::path::Path) -> String {
        let total: f64 = self.ms.iter().sum();
        let mut s = if self.wrote {
            format!("OK [evaluate {:.1}ms, bake {:.1}ms, encode {:.1}ms, write {:.1}ms = {total:.1}ms] wrote {}\n", self.ms[0], self.ms[1], self.ms[2], self.ms[3], out.display())
        } else {
            format!("OK [evaluate {:.1}ms, bake {:.1}ms = {total:.1}ms] checked; nothing written (drop --check to write the model)\n", self.ms[0], self.ms[1])
        };
        for p in &self.parts {
            s += &format!(
                "- {} <- {} ({}): {} triangles in {} piece{}, {:.0}% of the texture used, {:.0} px/m (material {:.0} px/m)\n",
                p.name,
                p.label,
                if p.kind.is_empty() { "no kind" } else { &p.kind },
                p.triangles,
                p.pieces,
                if p.pieces == 1 { "" } else { "s" },
                p.used * 100.0,
                p.px_per_m,
                p.material_px_per_m
            );
            for f in &p.fits {
                s += &format!("  - {f}\n");
            }
            for (k, c) in &p.layers {
                s += &format!("  - layer {k}: covers {:.1}% of {}\n", c * 100.0, p.name);
            }
            s += &format!(
                "  - surface: brightness {:.0}, roughness {:.2}, metal {:.2} (mean over the part, layers included)\n",
                p.surface[0], p.surface[1], p.surface[2]
            );
        }
        if !self.unmatched.is_empty() {
            s += &format!("- unchanged (no --map matched): {}\n", self.unmatched.join(", "));
        }
        if self.ao > 0.0 {
            let into = if self.wrote { "baked into each part's ORM texture" } else { "in the preview (and the ORM texture when written)" };
            s += &format!("- ambient occlusion {into}, seeing {} m (--ao M to change, --no-ao for none)\n", self.ao);
        }
        if let Some(p) = &self.picture_path {
            s += &format!("- picture {}: the model alone, one view, plain background\n", p.display().to_string().replace('\\', "/"));
        }
        if let (Some(pv), Some(_)) = (&self.preview, &self.preview_path) {
            match &self.preview_path {
                Some(p) => s += &format!("- preview {}: {}\n", p.display().to_string().replace('\\', "/"), pv.describe()),
                None => s += &format!("- preview: {}\n", pv.describe()),
            }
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
                    ("pieces", Json::Num(p.pieces as f64)),
                    ("fits", Json::Arr(p.fits.iter().map(|f| Json::Str(f.clone())).collect())),
                    (
                        "surface",
                        Json::obj(vec![
                            ("brightness", Json::Num((p.surface[0] as f64 * 10.0).round() / 10.0)),
                            ("roughness", Json::Num((p.surface[1] as f64 * 1000.0).round() / 1000.0)),
                            ("metal", Json::Num((p.surface[2] as f64 * 1000.0).round() / 1000.0)),
                        ]),
                    ),
                    (
                        "layers",
                        Json::Arr(
                            p.layers
                                .iter()
                                .map(|(k, c)| Json::obj(vec![("kind", Json::Str(k.clone())), ("coverage", Json::Num((*c as f64 * 10000.0).round() / 10000.0))]))
                                .collect(),
                        ),
                    ),
                ])
            })
            .collect();
        Json::obj(vec![
            ("ok", Json::Bool(true)),
            ("out", Json::Str(out.display().to_string().replace('\\', "/"))),
            ("ao_m", Json::Num(self.ao as f64)),
            ("parts", Json::Arr(parts)),
            ("unmatched", Json::Arr(self.unmatched.iter().map(|u| Json::Str(u.clone())).collect())),
            ("warnings", Json::Arr(self.warnings.iter().map(|u| Json::Str(u.clone())).collect())),
            (
                "preview",
                match &self.preview {
                    Some(pv) => Json::obj(vec![
                        ("file", self.preview_path.as_ref().map_or(Json::Null, |p| Json::Str(p.display().to_string().replace('\\', "/")))),
                        ("shows", Json::Str(pv.describe())),
                    ]),
                    None => Json::Null,
                },
            ),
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

/// A script ready to bake: its material tree with each tile material's normal map worked out once.
struct Shader {
    label: String,
    fits: Vec<String>,
    leaves: Vec<Leaf>,
    root: Node,
    /// Kind of the top material of each layer, by slot.
    slots: Vec<String>,
    words: Vec<Word>,
    /// Distances sheltered() is asked for.
    shelter: Vec<f32>,
    /// edge() (true) and crevice() (false) widths asked for: each gets a ray-measured fold map.
    folds: Vec<(bool, f32)>,
    /// cover() nodes, inner first: (key, inner mask, share).
    covers: Vec<(usize, Arc<crate::surface::Mask>, f32)>,
    tile: f32,
    pieces: bool,
    /// The flat stand-in, for kind and texel-density reports.
    flat: Arc<Material>,
}

struct Leaf {
    mat: Arc<Material>,
    normals: Vec<[f32; 3]>,
    s: usize,
}

enum Node {
    Leaf(usize),
    Layer { base: Box<Node>, top: Box<Node>, mask: Arc<Mask>, slot: usize },
    Wet { m: Box<Node>, amount: Arc<Mask> },
}

impl Shader {
    fn new(ev: &engine::Evaluated, label: &str, n: usize) -> Shader {
        fn build(t: &MatNode, leaves: &mut Vec<Leaf>, slots: &mut Vec<String>, n: usize) -> Node {
            match t {
                MatNode::Tile(m) => {
                    let i = match leaves.iter().position(|l| Arc::ptr_eq(&l.mat, m)) {
                        Some(i) => i,
                        None => {
                            leaves.push(Leaf { mat: m.clone(), normals: material::normal_map(&m.height, n, m.normal_strength), s: n });
                            leaves.len() - 1
                        }
                    };
                    Node::Leaf(i)
                }
                MatNode::Layer { base, top, mask } => {
                    let slot = slots.len();
                    let mut words = Vec::new();
                    mask.words(&mut words);
                    let kind = if top.kind().is_empty() { "layer".to_string() } else { top.kind() };
                    slots.push(if words.is_empty() { kind } else { format!("{kind} by {}", words.iter().map(|w| w.name()).collect::<Vec<_>>().join("+")) });
                    Node::Layer { base: Box::new(build(base, leaves, slots, n)), top: Box::new(build(top, leaves, slots, n)), mask: mask.clone(), slot }
                }
                MatNode::Wet { m, amount } => Node::Wet { m: Box::new(build(m, leaves, slots, n)), amount: amount.clone() },
            }
        }
        let tree = ev.tree.clone().unwrap_or_else(|| Arc::new(MatNode::Tile(ev.mat.clone())));
        let (mut leaves, mut slots) = (Vec::new(), Vec::new());
        let root = build(&tree, &mut leaves, &mut slots, n);
        let mut words = Vec::new();
        tree.words(&mut words);
        let mut uses = Vec::new();
        tree.uses(&mut uses);
        let shelter = uses.iter().filter(|u| u.0 == Word::Sheltered).map(|u| u.1).collect();
        let mut folds: Vec<(bool, f32)> = Vec::new();
        for u in uses.iter().filter(|u| matches!(u.0, Word::Edge | Word::Crevice)) {
            let f = (u.0 == Word::Edge, u.1);
            if !folds.contains(&f) {
                folds.push(f);
            }
        }
        let mut covers = Vec::new();
        tree.covers(&mut covers);
        Shader { label: label.to_string(), fits: ev.fits.clone(), leaves, root, slots, words, shelter, folds, covers, tile: ev.tile, pieces: ev.project == "pieces", flat: ev.mat.clone() }
    }
}

/// One shaded texel: colour, roughness, metal and a normal in projection space.
struct Shade {
    col: [f32; 3],
    rough: f32,
    metal: f32,
    nrm: [f32; 3],
}

/// The surface at one texel, as masks and tile leaves see it.
struct Texel<'a> {
    /// Position and normal in projection space (world, or the piece's own frame).
    ln: [f32; 3],
    w: [f32; 3],
    uv: [(f32, f32); 3],
    wp: [f32; 3],
    wn: [f32; 3],
    tri: usize,
    piece: u32,
    s: usize,
    /// Index of the texel, for maps worked out per texel (sheltered).
    o: usize,
    geo: &'a Geo,
    /// Thresholds of the shader's cover() nodes on this part, set inner first.
    covers: &'a [(usize, std::sync::OnceLock<(f32, f32)>)],
}

impl Point for Texel<'_> {
    fn cover(&self, key: usize) -> Option<(f32, f32)> {
        self.covers.iter().find(|c| c.0 == key).and_then(|c| c.1.get().copied())
    }

    fn tile(&self, f: &crate::material::Field) -> f32 {
        let mut v = 0.0;
        for pi in 0..3 {
            if self.w[pi] >= 1e-4 {
                v += self.w[pi] * sample(f, self.s, self.uv[pi].0, self.uv[pi].1);
            }
        }
        v
    }

    fn word(&self, w: Word, param: f32, seed: u32) -> f32 {
        let smooth_fall = |d: f32| {
            let t = (d / param).clamp(0.0, 1.0);
            1.0 - t * t * (3.0 - 2.0 * t)
        };
        match w {
            Word::Up => self.wn[1].max(0.0),
            Word::NearGround => smooth_fall(self.wp[1] - self.geo.ymin),
            Word::Sheltered => self.geo.shelter.iter().find(|m| m.0 == param.to_bits()).map_or(0.0, |m| m.1[self.o]),
            Word::Piece => (crate::eval::mix(crate::eval::mix(77, self.piece as u64), seed as u64) >> 40) as f32 / (1u64 << 24) as f32,
            Word::Edge | Word::Crevice => {
                let want_convex = w == Word::Edge;
                let (a, b) = (self.geo.tri_feat_start[self.tri] as usize, self.geo.tri_feat_start[self.tri + 1] as usize);
                let mut d = f32::MAX;
                for &e in &self.geo.tri_feat[a..b] {
                    let f = &self.geo.feats[e as usize];
                    if f.2 == want_convex {
                        d = d.min(seg_dist(self.wp, f.0, f.1));
                    }
                }
                let sharp = if d == f32::MAX { 0.0 } else { smooth_fall(d) };
                // Rounded and finely divided folds have no sharp feature edges: the rays find them.
                let rays = self.geo.folds.iter().find(|m| m.0 == want_convex && m.1 == param.to_bits()).map_or(0.0, |m| m.2[self.o]);
                sharp.max(rays)
            }
        }
    }
}

fn seg_dist(p: [f32; 3], a: [f32; 3], b: [f32; 3]) -> f32 {
    let ab = sub(b, a);
    let t = (dot(sub(p, a), ab) / dot(ab, ab).max(1e-20)).clamp(0.0, 1.0);
    let q = sub(p, [a[0] + ab[0] * t, a[1] + ab[1] * t, a[2] + ab[2] * t]);
    dot(q, q).sqrt()
}

/// The four texels and weights of a bilinear sample of a periodic n×n map at (u, v) in 0..1.
struct Tap {
    i: [usize; 4],
    tx: f32,
    ty: f32,
}

impl Tap {
    #[inline]
    fn new(n: usize, u: f32, v: f32) -> Tap {
        let x = u * n as f32 - 0.5;
        let y = v * n as f32 - 0.5;
        let (x0, y0) = (x.floor(), y.floor());
        let ni = n as i32;
        let (i, j) = (x0 as i32, y0 as i32);
        let (i0, i1) = (i.rem_euclid(ni) as usize, (i + 1).rem_euclid(ni) as usize);
        let (j0, j1) = (j.rem_euclid(ni) as usize * n, (j + 1).rem_euclid(ni) as usize * n);
        Tap { i: [j0 + i0, j0 + i1, j1 + i0, j1 + i1], tx: x - x0, ty: y - y0 }
    }
    #[inline]
    fn get(&self, f: &[f32]) -> f32 {
        let l = |a: f32, b: f32, t: f32| a + (b - a) * t;
        l(l(f[self.i[0]], f[self.i[1]], self.tx), l(f[self.i[2]], f[self.i[3]], self.tx), self.ty)
    }
    #[inline]
    fn get3(&self, f: &[[f32; 3]]) -> [f32; 3] {
        let (a, b, c, d) = (f[self.i[0]], f[self.i[1]], f[self.i[2]], f[self.i[3]]);
        let mut o = [0.0; 3];
        for k in 0..3 {
            let top = a[k] + (b[k] - a[k]) * self.tx;
            let bot = c[k] + (d[k] - c[k]) * self.tx;
            o[k] = top + (bot - top) * self.ty;
        }
        o
    }
}

/// The `soft` of the cover() node with this key, wherever it sits in the shader's tree.
fn find_cover(node: &Node, key: usize) -> Option<f32> {
    fn in_mask(m: &crate::surface::Mask, key: usize) -> Option<f32> {
        use crate::surface::Mask as M;
        match m {
            M::Cover(a, _, soft) => {
                if crate::surface::key(m) == key {
                    Some(*soft)
                } else {
                    in_mask(a, key)
                }
            }
            M::Bin(_, a, b) | M::Max(a, b) | M::Min(a, b) => in_mask(a, key).or_else(|| in_mask(b, key)),
            M::Map(_, a) => in_mask(a, key),
            M::Mix(a, b, t) => in_mask(a, key).or_else(|| in_mask(b, key)).or_else(|| in_mask(t, key)),
            _ => None,
        }
    }
    match node {
        Node::Leaf(_) => None,
        Node::Layer { base, top, mask, .. } => in_mask(mask, key).or_else(|| find_cover(top, key)).or_else(|| find_cover(base, key)),
        Node::Wet { m, amount } => in_mask(amount, key).or_else(|| find_cover(m, key)),
    }
}

/// The masks of the layers under a part of the tree that is hidden at this texel: counted (each
/// layer's coverage is its own mask's share, as `cover()` aims at) without shading anything.
fn count(node: &Node, tx: &Texel, cov: &mut [f64], ml: &mut [f32]) {
    match node {
        Node::Leaf(_) => {}
        Node::Layer { base, top, mask, slot } => {
            let m = mask.at(tx).clamp(0.0, 1.0);
            cov[*slot] += m as f64;
            ml[*slot] = m;
            count(base, tx, cov, ml);
            count(top, tx, cov, ml);
        }
        Node::Wet { m, .. } => count(m, tx, cov, ml),
    }
}

/// Shade one texel. `cov` sums each layer's mask over the part; `ml` gets this texel's masks.
fn shade(node: &Node, sh: &Shader, tx: &Texel, cov: &mut [f64], ml: &mut [f32]) -> Shade {
    match node {
        Node::Leaf(i) => {
            let l = &sh.leaves[*i];
            let (mut col, mut ro, mut me, mut nw) = ([0.0f32; 3], 0.0f32, 0.0f32, [0.0f32; 3]);
            let ln = tx.ln;
            for pi in 0..3 {
                let w = tx.w[pi];
                if w < 1e-4 {
                    continue;
                }
                let (u, v) = tx.uv[pi];
                // One set of bilinear taps shared by every map of the leaf (same arithmetic as
                // noise::sample and render::sample3, so the pixels are unchanged).
                let tp = Tap::new(l.s, u, v);
                let c = tp.get3(&l.mat.color);
                for ch in 0..3 {
                    col[ch] += w * c[ch];
                }
                ro += w * tp.get(&l.mat.rough);
                me += w * tp.get(&l.mat.metal);
                // Whiteout blend: each projection's tangent-space normal, swizzled into projection space.
                let tn = tp.get3(&l.normals);
                let wv = match pi {
                    0 => {
                        let a = [tn[0] + ln[2], tn[1] + ln[1], tn[2].abs() * ln[0]];
                        [a[2], a[1], a[0]]
                    }
                    1 => {
                        let a = [tn[0] + ln[0], tn[1] + ln[2], tn[2].abs() * ln[1]];
                        [a[0], a[2], a[1]]
                    }
                    _ => [tn[0] + ln[0], tn[1] + ln[1], tn[2].abs() * ln[2]],
                };
                for ch in 0..3 {
                    nw[ch] += w * wv[ch];
                }
            }
            Shade { col, rough: ro, metal: me, nrm: norm(nw) }
        }
        Node::Layer { base, top, mask, slot } => {
            let m = mask.at(tx).clamp(0.0, 1.0);
            cov[*slot] += m as f64;
            ml[*slot] = m;
            if m <= 0.0 {
                count(top, tx, cov, ml);
                return shade(base, sh, tx, cov, ml);
            }
            let t = shade(top, sh, tx, cov, ml);
            if m >= 1.0 {
                count(base, tx, cov, ml);
                return t;
            }
            let b = shade(base, sh, tx, cov, ml);
            let l = |x: f32, y: f32| x + (y - x) * m;
            Shade {
                col: [l(b.col[0], t.col[0]), l(b.col[1], t.col[1]), l(b.col[2], t.col[2])],
                rough: l(b.rough, t.rough),
                metal: l(b.metal, t.metal),
                nrm: norm([l(b.nrm[0], t.nrm[0]), l(b.nrm[1], t.nrm[1]), l(b.nrm[2], t.nrm[2])]),
            }
        }
        Node::Wet { m, amount } => {
            let a = amount.at(tx).clamp(0.0, 1.0);
            let mut s = shade(m, sh, tx, cov, ml);
            let d = 1.0 - 0.35 * a;
            s.col = s.col.map(|c| c * d);
            s.rough *= 1.0 - 0.6 * a;
            s
        }
    }
}

/// What the surface words and piece frames need from a part's geometry.
struct Geo {
    ymin: f32,
    piece_of_tri: Vec<u32>,
    /// Per piece: rows of the rotation into its frame, its centre, and a random offset.
    frames: Vec<([[f32; 3]; 3], [f32; 3], [f32; 3])>,
    feats: Vec<([f32; 3], [f32; 3], bool)>,
    tri_feat_start: Vec<u32>,
    tri_feat: Vec<u32>,
    /// sheltered() per texel, for each distance asked for (distance bits, values).
    shelter: Vec<(u32, Arc<Vec<f32>>)>,
    /// edge()/crevice() measured by rays, for each width asked for: (convex, width bits, values).
    folds: Vec<(bool, u32, Arc<Vec<f32>>)>,
}

/// Eigenvectors of a symmetric 3x3 matrix (Jacobi), sorted by eigenvalue, largest first.
fn eigen3(mut a: [[f64; 3]; 3]) -> [[f32; 3]; 3] {
    let mut v = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0f64]];
    for _ in 0..32 {
        let (mut p, mut q, mut big) = (0, 1, 0.0);
        for (i, j) in [(0, 1), (0, 2), (1, 2)] {
            if a[i][j].abs() > big {
                big = a[i][j].abs();
                p = i;
                q = j;
            }
        }
        if big < 1e-15 {
            break;
        }
        let th = 0.5 * (2.0 * a[p][q]).atan2(a[q][q] - a[p][p]);
        let (c, s) = (th.cos(), th.sin());
        for k in 0..3 {
            let (akp, akq) = (a[k][p], a[k][q]);
            a[k][p] = c * akp - s * akq;
            a[k][q] = s * akp + c * akq;
        }
        for k in 0..3 {
            let (apk, aqk) = (a[p][k], a[q][k]);
            a[p][k] = c * apk - s * aqk;
            a[q][k] = s * apk + c * aqk;
        }
        for k in 0..3 {
            let (vkp, vkq) = (v[k][p], v[k][q]);
            v[k][p] = c * vkp - s * vkq;
            v[k][q] = s * vkp + c * vkq;
        }
    }
    let mut order = [0usize, 1, 2];
    order.sort_by(|&i, &j| a[j][j].partial_cmp(&a[i][i]).unwrap_or(std::cmp::Ordering::Equal));
    let col = |i: usize| [v[0][i] as f32, v[1][i] as f32, v[2][i] as f32];
    let (e0, e1) = (norm(col(order[0])), norm(col(order[1])));
    let e2 = norm(cross(e0, e1));
    [e0, norm(cross(e2, e0)), e2]
}

fn build_geo(p: &[[f32; 3]], idx: &[u32], ymin: f32, want_frames: bool, want_feats: bool) -> Geo {
    let tris = idx.len() / 3;
    // Weld vertices that share a position (to a tenth of a millimetre).
    let mut ids: std::collections::HashMap<[i64; 3], u32> = std::collections::HashMap::new();
    let wid: Vec<u32> = p
        .iter()
        .map(|v| {
            let k = v.map(|x| (x as f64 * 1e4).round() as i64);
            let next = ids.len() as u32;
            *ids.entry(k).or_insert(next)
        })
        .collect();
    let nw = ids.len();
    // Pieces: groups of triangles connected through welded vertices.
    let mut parent: Vec<u32> = (0..nw as u32).collect();
    fn find(par: &mut [u32], mut x: u32) -> u32 {
        while par[x as usize] != x {
            par[x as usize] = par[par[x as usize] as usize];
            x = par[x as usize];
        }
        x
    }
    for t in 0..tris {
        let a = find(&mut parent, wid[idx[t * 3] as usize]);
        for k in 1..3 {
            let b = find(&mut parent, wid[idx[t * 3 + k] as usize]);
            if a != b {
                parent[b as usize] = a;
            }
        }
    }
    let mut label = vec![u32::MAX; nw];
    let mut pieces = 0u32;
    let piece_of_tri: Vec<u32> = (0..tris)
        .map(|t| {
            let r = find(&mut parent, wid[idx[t * 3] as usize]) as usize;
            if label[r] == u32::MAX {
                label[r] = pieces;
                pieces += 1;
            }
            label[r]
        })
        .collect();
    let mut frames = Vec::new();
    if want_frames {
        let mut acc = vec![(0.0f64, [0.0f64; 3], [[0.0f64; 3]; 3]); pieces as usize];
        for t in 0..tris {
            let (a, b, c) = (p[idx[t * 3] as usize], p[idx[t * 3 + 1] as usize], p[idx[t * 3 + 2] as usize]);
            let ar = 0.5 * dot(cross(sub(b, a), sub(c, a)), cross(sub(b, a), sub(c, a))).sqrt() as f64 + 1e-12;
            let cen = [(a[0] + b[0] + c[0]) / 3.0, (a[1] + b[1] + c[1]) / 3.0, (a[2] + b[2] + c[2]) / 3.0];
            let e = &mut acc[piece_of_tri[t] as usize];
            for q in [a, b, c, cen] {
                e.0 += ar;
                for i in 0..3 {
                    e.1[i] += ar * q[i] as f64;
                    for j in 0..3 {
                        e.2[i][j] += ar * q[i] as f64 * q[j] as f64;
                    }
                }
            }
        }
        for (pi, (w, s1, s2)) in acc.iter().enumerate() {
            let m = s1.map(|x| x / w);
            let mut cv = [[0.0f64; 3]; 3];
            for i in 0..3 {
                for j in 0..3 {
                    cv[i][j] = s2[i][j] / w - m[i] * m[j];
                }
            }
            let h = |k: u64| (crate::eval::mix(crate::eval::mix(91, pi as u64), k) >> 40) as f32 / (1u64 << 24) as f32 * 7.0;
            frames.push((eigen3(cv), m.map(|x| x as f32), [h(1), h(2), h(3)]));
        }
    }
    let (mut feats, mut tri_feat_start, mut tri_feat) = (Vec::new(), vec![0u32], Vec::new());
    if want_feats {
        let fnorm: Vec<[f32; 3]> =
            (0..tris).map(|t| norm(cross(sub(p[idx[t * 3 + 1] as usize], p[idx[t * 3] as usize]), sub(p[idx[t * 3 + 2] as usize], p[idx[t * 3] as usize])))).collect();
        let cen = |t: usize| {
            let (a, b, c) = (p[idx[t * 3] as usize], p[idx[t * 3 + 1] as usize], p[idx[t * 3 + 2] as usize]);
            [(a[0] + b[0] + c[0]) / 3.0, (a[1] + b[1] + c[1]) / 3.0, (a[2] + b[2] + c[2]) / 3.0]
        };
        let mut edges: std::collections::HashMap<(u32, u32), (Vec<u32>, [f32; 3], [f32; 3])> = std::collections::HashMap::new();
        let mut order: Vec<(u32, u32)> = Vec::new();
        for t in 0..tris {
            for k in 0..3 {
                let (va, vb) = (idx[t * 3 + k] as usize, idx[t * 3 + (k + 1) % 3] as usize);
                let (a, b) = (wid[va], wid[vb]);
                if a == b {
                    continue;
                }
                let key = (a.min(b), a.max(b));
                let e = edges.entry(key).or_insert_with(|| {
                    order.push(key);
                    (Vec::new(), p[va], p[vb])
                });
                e.0.push(t as u32);
            }
        }
        let mut at_vertex: Vec<Vec<u32>> = vec![Vec::new(); nw];
        let cos_limit = 25f32.to_radians().cos();
        for key in &order {
            let (ts, a, b) = &edges[key];
            let convex = match ts.as_slice() {
                [t] => {
                    let _ = t;
                    Some(true) // an open border reads as an edge
                }
                [t1, t2] => {
                    let (n1, n2) = (fnorm[*t1 as usize], fnorm[*t2 as usize]);
                    if dot(n1, n2) > cos_limit {
                        None
                    } else {
                        let side = dot(sub(cen(*t2 as usize), cen(*t1 as usize)), n1);
                        Some(side < 0.0)
                    }
                }
                _ => None,
            };
            if let Some(cv) = convex {
                let i = feats.len() as u32;
                feats.push((*a, *b, cv));
                at_vertex[key.0 as usize].push(i);
                at_vertex[key.1 as usize].push(i);
            }
        }
        for t in 0..tris {
            let start = tri_feat.len();
            for k in 0..3 {
                for &f in &at_vertex[wid[idx[t * 3 + k] as usize] as usize] {
                    if !tri_feat[start..].contains(&f) {
                        tri_feat.push(f);
                    }
                }
            }
            tri_feat_start.push(tri_feat.len() as u32);
        }
    } else {
        tri_feat_start = vec![0; tris + 1];
    }
    Geo { ymin, piece_of_tri, frames, feats, tri_feat_start, tri_feat, shelter: Vec::new(), folds: Vec::new() }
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
    pieces: usize,
    /// Share of the part each layer covers (slot order).
    coverage: Vec<f32>,
    view: Option<crate::view::ViewPart>,
    /// Things to tell the user about this part's bake.
    notes: Vec<String>,
    /// Model maps this bake had to compute, for the cache.
    fresh: Vec<(u64, Arc<Vec<f32>>)>,
    /// Whether the ORM's red channel holds baked ambient occlusion.
    occlusion: bool,
    /// Mean brightness (sRGB 0..255), roughness and metal over the part's texels, layers included.
    surface: [f32; 3],
}

#[derive(Clone, Copy)]
struct Ptr<T>(*mut T);
unsafe impl<T> Send for Ptr<T> {}
unsafe impl<T> Sync for Ptr<T> {}

/// Positions of a primitive in world space.
fn world_positions(g: &Glb, prim: &Json, world: &Mat4) -> Result<Vec<[f32; 3]>, String> {
    let a = prim.get("attributes").and_then(|a| a.get("POSITION")).and_then(|v| v.num()).ok_or("a part has no positions")? as usize;
    let pos = g.floats(a, 3)?;
    Ok((0..pos.len() / 3).map(|i| xform_point(world, [pos[i * 3], pos[i * 3 + 1], pos[i * 3 + 2]])).collect())
}

/// Fixed ray directions over a hemisphere around +z, cosine-weighted (denser towards the pole), so
/// every ray counts the same.
fn hemisphere(n: usize) -> Vec<[f32; 3]> {
    let golden = std::f32::consts::PI * (3.0 - 5f32.sqrt());
    (0..n)
        .map(|i| {
            let u = (i as f32 + 0.5) / n as f32;
            let (rad, phi) = (u.sqrt(), i as f32 * golden);
            [rad * phi.cos(), rad * phi.sin(), (1.0 - u).sqrt()]
        })
        .collect()
}

/// How much of the sky above a point (position p, normal n) the model blocks within `dist` metres.
fn shelter_at(bvh: &crate::bvh::Bvh, dirs: &[[f32; 3]], p: [f32; 3], n: [f32; 3], dist: f32, spin: f32) -> f32 {
    // A frame around the normal, turned by `spin` so neighbouring samples use different rays.
    let a = if n[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
    let t0 = norm(cross(n, a));
    let b0 = cross(n, t0);
    let (cs, sn) = (spin.cos(), spin.sin());
    let t = [t0[0] * cs + b0[0] * sn, t0[1] * cs + b0[1] * sn, t0[2] * cs + b0[2] * sn];
    let b = cross(n, t);
    let eps = (dist * 0.002).max(2e-4);
    let o = [p[0] + n[0] * eps, p[1] + n[1] * eps, p[2] + n[2] * eps];
    let mut blocked = 0.0;
    for d in dirs {
        let w = [t[0] * d[0] + b[0] * d[1] + n[0] * d[2], t[1] * d[0] + b[1] * d[1] + n[1] * d[2], t[2] * d[0] + b[2] * d[1] + n[2] * d[2]];
        if let Some(h) = bvh.hit(o, w, dist) {
            // Fade out over the far half so the result has no hard rim.
            let f = ((h / dist - 0.5) * 2.0).clamp(0.0, 1.0);
            blocked += 1.0 - f * f * (3.0 - 2.0 * f);
        }
    }
    blocked / dirs.len() as f32
}

/// How sharply the surface folds within `dist` metres of a point: for an outside edge (`inward`),
/// rays cast into the solid soon hit a face turned away from this one; for an inside corner, rays
/// cast outward do. Faces parallel to this one (a board's back, a roof overhead) do not count, so
/// thin parts and shelters are not folds. 0 on open flat or gently curved surface, 1 at a sharp fold.
fn fold_at(bvh: &crate::bvh::Bvh, dirs: &[[f32; 3]], p: [f32; 3], n: [f32; 3], dist: f32, spin: f32, inward: bool) -> f32 {
    let s = if inward { n.map(|x| -x) } else { n };
    let a = if s[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
    let t0 = norm(cross(s, a));
    let b0 = cross(s, t0);
    let (cs, sn) = (spin.cos(), spin.sin());
    let t = [t0[0] * cs + b0[0] * sn, t0[1] * cs + b0[1] * sn, t0[2] * cs + b0[2] * sn];
    let b = cross(s, t);
    let eps = (dist * 0.002).max(2e-4);
    let o = [p[0] + s[0] * eps, p[1] + s[1] * eps, p[2] + s[2] * eps];
    let mut fold = 0.0;
    for d in dirs {
        let w = [t[0] * d[0] + b[0] * d[1] + s[0] * d[2], t[1] * d[0] + b[1] * d[1] + s[1] * d[2], t[2] * d[0] + b[2] * d[1] + s[2] * d[2]];
        if let Some((h, hn)) = bvh.hit_normal(o, w, dist) {
            let f = ((h / dist - 0.5) * 2.0).clamp(0.0, 1.0);
            fold += (1.0 - dot(hn, n).abs()) * (1.0 - f * f * (3.0 - 2.0 * f));
        }
    }
    // Right on a right-angled fold about half the rays meet the other face.
    (2.0 * fold / dirs.len() as f32).min(1.0)
}

/// sheltered() for every covered texel: rays cast on a sparse grid of texels, then filled in from
/// the nearest grid samples that lie close by on the surface and face the same way (so values never
/// leak across UV seams); texels with no such sample cast their own rays.
type RayFn = dyn Fn(&crate::bvh::Bvh, &[[f32; 3]], [f32; 3], [f32; 3], f32, f32) -> f32 + Sync;

fn shelter_map(r: usize, covered: &[bool], geom: &(dyn Fn(usize) -> ([f32; 3], [f32; 3]) + Sync), bvh: &crate::bvh::Bvh, dist: f32) -> Vec<f32> {
    ray_map(r, covered, geom, bvh, dist, &shelter_at, 8.0, 32)
}

/// A per-texel map of `at` (rays against the model): cast on a sparse grid of texels and blended.
/// Samples are about dist/`per` apart on the surface, each casting `rays` rays.
#[allow(clippy::too_many_arguments)]
fn ray_map(r: usize, covered: &[bool], geom: &(dyn Fn(usize) -> ([f32; 3], [f32; 3]) + Sync), bvh: &crate::bvh::Bvh, dist: f32, at: &RayFn, per: f32, rays: usize) -> Vec<f32> {
    let dirs = hemisphere(rays);
    let spin = |o: usize| (crate::eval::mix(55, o as u64) >> 40) as f32 / (1u64 << 24) as f32 * std::f32::consts::TAU;
    // Space the ray samples about dist/per apart on the surface: measure how long a texel is there
    // (median over neighbouring covered texels), and pick the block size from that.
    let mut lens: Vec<f32> = (0..r * r)
        .step_by((r * r / 4000).max(1))
        .filter(|&o| o % r + 1 < r && covered[o] && covered[o + 1])
        .map(|o| {
            let (a, _) = geom(o);
            let (b, _) = geom(o + 1);
            let d = sub(a, b);
            dot(d, d).sqrt()
        })
        .filter(|l| *l > 0.0)
        .collect();
    lens.sort_by(f32::total_cmp);
    let texel = lens.get(lens.len() / 2).copied().unwrap_or(dist);
    let k = ((dist / per / texel).round() as usize).clamp(1, 32);
    let gw = r.div_ceil(k);
    // One sample per k×k block that has any covered texel: the covered texel nearest the block's centre,
    // so thin UV islands still get samples.
    let samples: Vec<Option<(f32, [f32; 3], [f32; 3])>> = par::map_grain(gw * gw, 64, |g| {
        let (bx, by) = (g % gw * k, g / gw * k);
        let c = (k as f32 - 1.0) * 0.5;
        let mut best: Option<(f32, usize)> = None;
        for y in by..(by + k).min(r) {
            for x in bx..(bx + k).min(r) {
                let o = y * r + x;
                if covered[o] {
                    let d = (x - bx) as f32 - c;
                    let e = (y - by) as f32 - c;
                    if best.is_none_or(|b| d * d + e * e < b.0) {
                        best = Some((d * d + e * e, o));
                    }
                }
            }
        }
        let (_, o) = best?;
        let (p, n) = geom(o);
        Some((at(bvh, &dirs, p, n, dist, spin(o)), p, n))
    });
    if k == 1 {
        return (0..r * r).map(|o| samples[o].map_or(0.0, |s| s.0)).collect();
    }
    // Every texel: a smooth blend of the samples in the 3×3 blocks around it that lie close by on the
    // surface and face the same way, so values never leak across UV seams or round sharp corners.
    let sigma2 = (dist * 0.2).max(1e-3).powi(2);
    let fallbacks = std::sync::atomic::AtomicUsize::new(0);
    let t_blend = Instant::now();
    let out = par::map_grain(r * r, 2048, |o| {
        if !covered[o] {
            return 0.0;
        }
        let (x, y) = (o % r, o / r);
        let (p, n) = geom(o);
        let (gx, gy) = (x / k, y / k);
        let (mut sum, mut wsum) = (0.0f32, 0.0f32);
        for sy in gy.saturating_sub(1)..(gy + 2).min(gw) {
            for sx in gx.saturating_sub(1)..(gx + 2).min(gw) {
                if let Some((v, sp, sn)) = samples[sy * gw + sx] {
                    let d = sub(sp, p);
                    let w = (-dot(d, d) / sigma2).exp() * dot(sn, n).max(0.0).powi(8);
                    sum += w * v;
                    wsum += w;
                }
            }
        }
        if wsum > 0.02 {
            sum / wsum
        } else {
            fallbacks.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            at(bvh, &dirs, p, n, dist, spin(o))
        }
    });
    if std::env::var("PATINA_TIMING").is_ok() {
        eprintln!(
            "    sheltered({dist}): block {k}, {} samples, {} fallback texels, blend {:.1}ms",
            samples.iter().filter(|s| s.is_some()).count(),
            fallbacks.into_inner(),
            t_blend.elapsed().as_secs_f64() * 1000.0
        );
    }
    out
}

/// The key of a fold map (edge or crevice by rays).
fn fold_key(part_key: u64, r: usize, convex: bool, width: f32) -> u64 {
    map_key(crate::eval::mix(part_key, if convex { 0xED6E } else { 0xC2E7 }), r, width)
}

/// The key of a model map (see `Cache::model_map`): the part's key, the bake size and the parameter.
fn map_key(part_key: u64, r: usize, param: f32) -> u64 {
    crate::eval::mix(crate::eval::mix(part_key, r as u64), param.to_bits() as u64)
}

#[allow(clippy::too_many_arguments)]
fn bake(
    g: &Glb,
    prim: &Json,
    world: &Mat4,
    sh: &Shader,
    r: usize,
    part: &str,
    ymin: f32,
    scene: Option<&crate::bvh::Bvh>,
    want_view: bool,
    part_key: u64,
    known: &std::collections::HashMap<u64, Arc<Vec<f32>>>,
    ao: f32,
) -> Result<Baked, String> {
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
    // Rasterise: which triangle each texel shows, and where in it.
    let mut texel_tri = vec![u32::MAX; r * r];
    let mut texel_bary = vec![[0.0f32; 2]; r * r];
    let overlaps = Mutex::new(0usize);
    let (tp, bp) = (Ptr(texel_tri.as_mut_ptr()), Ptr(texel_bary.as_mut_ptr()));
    par::for_range(bands, 1, &|b0, b1| {
        let (tp, bp) = (tp, bp);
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
                        if w0 < -1e-4 || w1 < -1e-4 || 1.0 - w0 - w1 < -1e-4 {
                            continue;
                        }
                        let o = y * r + x;
                        // SAFETY: rows y belong to this band only; each band is handled by one piece.
                        unsafe {
                            if *tp.0.add(o) != u32::MAX {
                                ov += 1;
                            }
                            *tp.0.add(o) = t;
                            *bp.0.add(o) = [w0, w1];
                        }
                    }
                }
            }
        }
        *overlaps.lock().unwrap() += ov;
    });
    let raster_ms = t_r.elapsed().as_secs_f64() * 1000.0;

    // What the words and frames need from the geometry.
    let t_g = Instant::now();
    let want_feats = sh.words.iter().any(|w| matches!(w, Word::Edge | Word::Crevice));
    let mut fresh = Vec::new();
    let mut geo = build_geo(&p, &idx, ymin, sh.pieces, want_feats);
    let mut ao_map: Option<Arc<Vec<f32>>> = None;
    if let (Some(bvh), true) = (scene, !sh.shelter.is_empty() || !sh.folds.is_empty() || ao > 0.0) {
        let covered: Vec<bool> = texel_tri.iter().map(|&t| t != u32::MAX).collect();
        let geom = |o: usize| {
            let t = texel_tri[o] as usize;
            let k = [idx[t * 3] as usize, idx[t * 3 + 1] as usize, idx[t * 3 + 2] as usize];
            let [w0, w1] = texel_bary[o];
            let w2 = 1.0 - w0 - w1;
            let mixv = |a: [f32; 3], b: [f32; 3], c: [f32; 3]| [a[0] * w0 + b[0] * w1 + c[0] * w2, a[1] * w0 + b[1] * w1 + c[1] * w2, a[2] * w0 + b[2] * w1 + c[2] * w2];
            (mixv(p[k[0]], p[k[1]], p[k[2]]), norm(mixv(n[k[0]], n[k[1]], n[k[2]])))
        };
        // Ambient occlusion is the same measure as sheltered(): how much of the sky the model hides.
        let mut dists = sh.shelter.clone();
        if ao > 0.0 && !dists.contains(&ao) {
            dists.push(ao);
        }
        for &d in &dists {
            let key = map_key(part_key, r, d);
            let m = match known.get(&key) {
                Some(m) => m.clone(),
                None => {
                    let m = Arc::new(shelter_map(r, &covered, &geom, bvh, d));
                    fresh.push((key, m.clone()));
                    m
                }
            };
            if d == ao {
                ao_map = Some(m.clone());
            }
            if sh.shelter.contains(&d) {
                geo.shelter.push((d.to_bits(), m));
            }
        }
        for &(convex, w) in &sh.folds {
            let key = fold_key(part_key, r, convex, w);
            let m = match known.get(&key) {
                Some(m) => m.clone(),
                None => {
                    let at = move |b: &crate::bvh::Bvh, dirs: &[[f32; 3]], p: [f32; 3], n: [f32; 3], d: f32, spin: f32| fold_at(b, dirs, p, n, d, spin, convex);
                    // Sharp edges come exactly from the mesh; the rays only add rounded folds, which
                    // a coarser, lighter sampling finds.
                    let m = Arc::new(ray_map(r, &covered, &geom, bvh, w, &at, 3.0, 32));
                    fresh.push((key, m.clone()));
                    m
                }
            };
            geo.folds.push((convex, w.to_bits(), m));
        }
    }
    let geo_ms = t_g.elapsed().as_secs_f64() * 1000.0;

    // Shade every covered texel by walking the material tree.
    let t_s = Instant::now();
    let mut albedo = vec![0.0f32; r * r * 3];
    let mut orm = vec![0.0f32; r * r * 3];
    let mut nrm = vec![0.0f32; r * r * 3];
    let mut cov: Vec<u8> = texel_tri.iter().map(|&t| u8::from(t != u32::MAX)).collect();
    let (ap, op, np) = (Ptr(albedo.as_mut_ptr()), Ptr(orm.as_mut_ptr()), Ptr(nrm.as_mut_ptr()));
    let slots = sh.slots.len();
    let mut masks = vec![0.0f32; if want_view { r * r * slots } else { 0 }];
    let mp = Ptr(masks.as_mut_ptr());
    let s = sh.leaves.first().map_or(1, |l| l.s);
    let tile = sh.tile;
    let covers: Vec<(usize, std::sync::OnceLock<(f32, f32)>)> = sh.covers.iter().map(|c| (c.0, std::sync::OnceLock::new())).collect();
    // Everything a texel's shading needs, from its triangle and barycentrics.
    let (geo_r, cov_r) = (&geo, &covers);
    let (p, n, tan, idx, texel_tri, texel_bary) = (&p, &n, &tan, &idx, &texel_tri, &texel_bary);
    let texel_at = move |o: usize| -> Option<(Texel<'_>, [f32; 3], f32)> {
        let t = texel_tri[o];
        if t == u32::MAX {
            return None;
        }
        let t = t as usize;
        let k = [idx[t * 3] as usize, idx[t * 3 + 1] as usize, idx[t * 3 + 2] as usize];
        let [w0, w1] = texel_bary[o];
        let w2 = 1.0 - w0 - w1;
        let mixv = |a: [f32; 3], b: [f32; 3], c: [f32; 3]| [a[0] * w0 + b[0] * w1 + c[0] * w2, a[1] * w0 + b[1] * w1 + c[1] * w2, a[2] * w0 + b[2] * w1 + c[2] * w2];
        let wp = mixv(p[k[0]], p[k[1]], p[k[2]]);
        let wn = norm(mixv(n[k[0]], n[k[1]], n[k[2]]));
        let t3 = |i: usize| [tan[k[i]][0], tan[k[i]][1], tan[k[i]][2]];
        let wt = mixv(t3(0), t3(1), t3(2));
        let tw = tan[k[0]][3];
        let piece = geo_r.piece_of_tri[t];
        // Projection space: the world, or the piece's own frame (long side along x).
        let (lp, ln) = if sh.pieces {
            let (rot, c, off) = &geo_r.frames[piece as usize];
            let d = sub(wp, *c);
            ([dot(rot[0], d) + off[0], dot(rot[1], d) + off[1], dot(rot[2], d) + off[2]], [dot(rot[0], wn), dot(rot[1], wn), dot(rot[2], wn)])
        } else {
            (wp, wn)
        };
        // Triplanar weights: how much the surface faces each axis of projection space.
        let (wx, wy, wz) = (ln[0].abs().powi(4), ln[1].abs().powi(4), ln[2].abs().powi(4));
        let ws = (wx + wy + wz).max(1e-12);
        // Texture coordinates per projection; "up" in the texture is +Y.
        let uvs = [(lp[2] / tile, -lp[1] / tile), (lp[0] / tile, -lp[2] / tile), (lp[0] / tile, -lp[1] / tile)];
        let tx = Texel { ln, w: [wx / ws, wy / ws, wz / ws], uv: uvs.map(|(u, v)| (u.rem_euclid(1.0), v.rem_euclid(1.0))), wp, wn, tri: t, piece, s, o, geo: geo_r, covers: cov_r };
        Some((tx, wt, tw))
    };
    // cover(): the threshold that leaves `share` of the part's surface above it, inner covers first.
    let mut notes = Vec::new();
    for (i, (key, inner, share)) in sh.covers.iter().enumerate() {
        let mut vals: Vec<f32> = par::map(r * r, |o| texel_at(o).map_or(f32::NAN, |(tx, ..)| inner.at(&tx))).into_iter().filter(|v| !v.is_nan()).collect();
        let mut t = crate::surface::quantile_for(&mut vals, *share);
        let lo = vals.iter().copied().fold(f32::MAX, f32::min);
        let soft = find_cover(&sh.root, *key).unwrap_or(0.05);
        let mut soft_here = crate::surface::cover_soft(&mut vals, soft);
        if t <= lo && *share < 1.0 {
            // The mask is flat (all at its lowest value) over more of the part than `share` leaves
            // uncovered: cover only what rises above it, and say so.
            soft_here = soft;
            t = lo + soft;
            let above = vals.iter().filter(|&&v| v > lo).count() as f32 / vals.len().max(1) as f32;
            notes.push(format!(
                "{part}: cover(..., {share}) can reach only about {:.0}%: the mask is flat at {lo:.2} over the rest of the part, so add a pattern or another word to it",
                above * 100.0
            ));
        }
        let _ = covers[i].1.set((t, soft_here));
    }
    let sums = par::reduce(
        r,
        8,
        |y0, y1| {
            let (ap, op, np, mp) = (ap, op, np, mp);
            let mut acc = vec![0.0f64; slots];
            let mut ml = vec![0.0f32; slots];
            for y in y0..y1 {
                for x in 0..r {
                    let o = y * r + x;
                    let Some((tx, wt, tw)) = texel_at(o) else { continue };
                    let (wn, piece) = (tx.wn, tx.piece);
                    if want_view {
                        ml.fill(0.0);
                    }
                    let sd = shade(&sh.root, sh, &tx, &mut acc, &mut ml);
                    if want_view {
                        // SAFETY: each texel's slots are written by the one thread shading that row.
                        unsafe { std::ptr::copy_nonoverlapping(ml.as_ptr(), mp.0.add(o * slots), slots) };
                    }
                    let nw = if sh.pieces {
                        let rot = &geo.frames[piece as usize].0;
                        norm([
                            rot[0][0] * sd.nrm[0] + rot[1][0] * sd.nrm[1] + rot[2][0] * sd.nrm[2],
                            rot[0][1] * sd.nrm[0] + rot[1][1] * sd.nrm[1] + rot[2][1] * sd.nrm[2],
                            rot[0][2] * sd.nrm[0] + rot[1][2] * sd.nrm[1] + rot[2][2] * sd.nrm[2],
                        ])
                    } else {
                        sd.nrm
                    };
                    // Into the part's tangent space (glTF: bitangent = cross(normal, tangent) * w).
                    let tt = norm(sub(wt, wn.map(|x| x * dot(wn, wt))));
                    let bt = cross(wn, tt).map(|x| x * tw);
                    let ts = norm([dot(nw, tt), dot(nw, bt), dot(nw, wn)]);
                    // SAFETY: each row is written by exactly one piece of the reduce.
                    unsafe {
                        for ch in 0..3 {
                            *ap.0.add(o * 3 + ch) = sd.col[ch];
                            *np.0.add(o * 3 + ch) = ts[ch] * 0.5 + 0.5;
                        }
                        *op.0.add(o * 3) = ao_map.as_ref().map_or(1.0, |m| 1.0 - m[o]);
                        *op.0.add(o * 3 + 1) = sd.rough;
                        *op.0.add(o * 3 + 2) = sd.metal;
                    }
                }
            }
            acc
        },
        |a, b| a.iter().zip(&b).map(|(x, y)| x + y).collect(),
        vec![0.0f64; slots],
    );
    let shade_ms = t_s.elapsed().as_secs_f64() * 1000.0;
    let covered = cov.iter().filter(|&&c| c != 0).count();
    let coverage: Vec<f32> = sums.iter().map(|&x| (x / covered.max(1) as f64) as f32).collect();
    // What the finished part averages, layers included: what a brief's numbers are about.
    let surface = {
        let s = par::reduce(
            r * r,
            65536,
            |a, b| {
                (a..b).filter(|&o| cov[o] != 0).fold([0.0f64; 3], |acc, o| {
                    let c = [albedo[o * 3], albedo[o * 3 + 1], albedo[o * 3 + 2]];
                    [acc[0] + crate::report::lum(c) as f64, acc[1] + orm[o * 3 + 1] as f64, acc[2] + orm[o * 3 + 2] as f64]
                })
            },
            |p, q| [p[0] + q[0], p[1] + q[1], p[2] + q[2]],
            [0.0; 3],
        );
        s.map(|x| (x / covered.max(1) as f64) as f32)
    };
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
        eprintln!("  {part}: raster {raster_ms:.1}ms, geometry {geo_ms:.1}ms, shade {shade_ms:.1}ms, dilate {:.1}ms", t_d.elapsed().as_secs_f64() * 1000.0);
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
    let pieces = geo.piece_of_tri.iter().max().map_or(0, |&m| m as usize + 1);
    let view = want_view.then(|| crate::view::ViewPart {
        p: p.clone(),
        n: n.clone(),
        t: tan.clone(),
        uv: (0..nv).map(|i| [uv[i * 2], uv[i * 2 + 1]]).collect(),
        idx: idx.clone(),
        r,
        albedo: albedo.clone(),
        orm: orm.clone(),
        normal: nrm.clone(),
        masks,
        labels: sh.slots.clone(),
    });
    Ok(Baked {
        surface,
        occlusion: ao_map.is_some(),
        fresh,
        albedo,
        orm,
        normal: nrm,
        used: covered as f32 / (r * r) as f32,
        overlap,
        outside: outside as f32 / idx.len().max(1) as f32,
        tris,
        px_per_m,
        pieces,
        coverage,
        view,
        notes,
    })
}

/// What a model holds, for choosing --map names and sizes: each part's name, triangles, UVs, size and
/// height range (metres, Y up), and the whole model's size.
pub fn inspect(path: &std::path::Path, json: bool) -> Result<String, String> {
    let g = gltf::read(path)?;
    let instances = gltf::mesh_instances(&g.json);
    let meshes = g.json.get("meshes").map(|m| m.arr().to_vec()).unwrap_or_default();
    let materials = g.json.get("materials").map(|m| m.arr().to_vec()).unwrap_or_default();
    let (mut glo, mut ghi) = ([f32::MAX; 3], [f32::MIN; 3]);
    let mut rows = Vec::new();
    for (name, mi, world) in &instances {
        let Some(mesh) = meshes.get(*mi) else { continue };
        let mesh_name = mesh.get("name").and_then(|n| n.str()).unwrap_or("").to_string();
        for prim in mesh.get("primitives").map(|p| p.arr().to_vec()).unwrap_or_default() {
            let Ok(p) = world_positions(&g, &prim, world) else { continue };
            let tris = match prim.get("indices").and_then(|v| v.num()) {
                Some(i) => g.indices(i as usize).map(|v| v.len() / 3).unwrap_or(0),
                None => p.len() / 3,
            };
            let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
            for q in &p {
                for k in 0..3 {
                    lo[k] = lo[k].min(q[k]);
                    hi[k] = hi[k].max(q[k]);
                }
            }
            for k in 0..3 {
                glo[k] = glo[k].min(lo[k]);
                ghi[k] = ghi[k].max(hi[k]);
            }
            let mat =
                prim.get("material").and_then(|m| m.num()).and_then(|m| materials.get(m as usize)).and_then(|m| m.get("name")).and_then(|n| n.str()).unwrap_or("").to_string();
            let uv = prim.get("attributes").and_then(|a| a.get("TEXCOORD_0")).is_some();
            rows.push((name.clone(), mesh_name.clone(), mat, tris, uv, lo, hi));
        }
    }
    if rows.is_empty() {
        return Err("the model has no meshes".into());
    }
    let r2 = |x: f32| (x as f64 * 1000.0).round() / 1000.0;
    if json {
        let parts = rows
            .iter()
            .map(|(n, m, mat, t, uv, lo, hi)| {
                Json::obj(vec![
                    ("node", Json::Str(n.clone())),
                    ("mesh", Json::Str(m.clone())),
                    ("material", Json::Str(mat.clone())),
                    ("triangles", Json::Num(*t as f64)),
                    ("uvs", Json::Bool(*uv)),
                    ("size_m", Json::Arr((0..3).map(|k| Json::Num(r2(hi[k] - lo[k]))).collect())),
                    ("height_m", Json::Arr(vec![Json::Num(r2(lo[1] - glo[1])), Json::Num(r2(hi[1] - glo[1]))])),
                ])
            })
            .collect();
        return Ok(Json::obj(vec![("size_m", Json::Arr((0..3).map(|k| Json::Num(r2(ghi[k] - glo[k]))).collect())), ("parts", Json::Arr(parts))]).dump());
    }
    let mut s = format!(
        "{}: {:.2} x {:.2} x {:.2} m (x wide, y tall, z deep), {} part{}\n",
        path.display(),
        ghi[0] - glo[0],
        ghi[1] - glo[1],
        ghi[2] - glo[2],
        rows.len(),
        if rows.len() == 1 { "" } else { "s" }
    );
    for (n, m, mat, t, uv, lo, hi) in &rows {
        let mut names = vec![format!("'{n}'")];
        if !m.is_empty() && m != n {
            names.push(format!("mesh '{m}'"));
        }
        if !mat.is_empty() {
            names.push(format!("material '{mat}'"));
        }
        s += &format!(
            "- {}: {t} triangles, {}, {:.2} x {:.2} x {:.2} m, from {:.2} to {:.2} m above the lowest point\n",
            names.join(", "),
            if *uv { "has UVs" } else { "NO UVs (can't be textured until unwrapped)" },
            hi[0] - lo[0],
            hi[1] - lo[1],
            hi[2] - lo[2],
            lo[1] - glo[1],
            hi[1] - glo[1]
        );
    }
    Ok(s)
}

/// Material detail that is enough for any game asset: 1024 px/m, a texel about 1 mm across (the usual
/// first-person texel density). Parts baked denser than this get no sharper material.
const ENOUGH_PX_PER_M: f32 = 1024.0;

/// Texture pixels per metre per pixel of bake size: sqrt(UV area / surface area); 0 if unknown.
fn uv_density(g: &Glb, prim: &Json, world: &Mat4) -> f32 {
    let Ok(p) = world_positions(g, prim, world) else { return 0.0 };
    let Some(ua) = prim.get("attributes").and_then(|a| a.get("TEXCOORD_0")).and_then(|v| v.num()) else { return 0.0 };
    let Ok(uv) = g.floats(ua as usize, 2) else { return 0.0 };
    let idx: Vec<u32> = match prim.get("indices").and_then(|v| v.num()) {
        Some(i) => g.indices(i as usize).unwrap_or_default(),
        None => (0..p.len() as u32).collect(),
    };
    let (mut wa, mut uva) = (0.0f64, 0.0f64);
    for t in idx.chunks_exact(3) {
        let (a, b, c) = (t[0] as usize, t[1] as usize, t[2] as usize);
        if a >= p.len() || b >= p.len() || c >= p.len() || c * 2 + 1 >= uv.len() || a * 2 + 1 >= uv.len() || b * 2 + 1 >= uv.len() {
            continue;
        }
        let f = cross(sub(p[b], p[a]), sub(p[c], p[a]));
        wa += 0.5 * dot(f, f).sqrt() as f64;
        uva += 0.5 * ((uv[b * 2] - uv[a * 2]) * (uv[c * 2 + 1] - uv[a * 2 + 1]) - (uv[c * 2] - uv[a * 2]) * (uv[b * 2 + 1] - uv[a * 2 + 1])).abs() as f64;
    }
    if wa > 0.0 && uva.is_finite() {
        (uva / wa).sqrt() as f32
    } else {
        0.0
    }
}

pub fn apply(job: &ApplyJob, cache: &mut Cache) -> Result<ApplyResult, String> {
    if job.maps.is_empty() {
        return Err("give at least one --map PART=script.pat (PART is a node, mesh or material name, or *)".into());
    }
    let mut g = gltf::read(&job.model)?;

    // Which primitives get which material.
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
            let has_uv = prim.get("attributes").and_then(|a| a.get("TEXCOORD_0")).is_some();
            let named = job.maps.iter().any(|m| names.iter().any(|n| *n == m.part));
            let hit = if !has_uv && !named && hit.is_some() {
                warnings.push(format!("{label} has no UVs, so '*' left it unchanged; unwrap it (in Sculta: `| unwrap()`) to texture it"));
                unmatched.push(label.clone());
                matched_maps[hit.unwrap()] = true;
                continue;
            } else {
                hit
            };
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

    // Evaluate each script once, at a size that keeps up with the densest part it goes on.
    let t_e = Instant::now();
    let mut evs: Vec<Shader> = Vec::new();
    for (mi, m) in job.maps.iter().enumerate() {
        if evs.iter().any(|e| e.label == m.label) {
            continue;
        }
        let density = tasks
            .iter()
            .filter(|t| job.maps[t.map].label == m.label || t.map == mi)
            .map(|t| uv_density(&g, &meshes[t.mesh].get("primitives").unwrap().arr()[t.prim], &t.world) * job.size as f32)
            .fold(0.0f32, f32::max);
        // A material needs no more than ENOUGH_PX_PER_M, however densely a small part is baked.
        let want = density.min(ENOUGH_PX_PER_M);
        let pick = |tile: f32| if job.material_size > 0 { job.material_size } else { ((want * tile / 1.5).ceil() as usize).next_power_of_two().clamp(1024, 2048) };
        let mut size = pick(1.0);
        let mut ev = engine::evaluate(&m.src, size, 1.0, cache).map_err(|e| format!("{}: {e}", m.label))?;
        if pick(ev.tile) != size {
            size = pick(ev.tile);
            ev = engine::evaluate(&m.src, size, 1.0, cache).map_err(|e| format!("{}: {e}", m.label))?;
        }
        let t_rep = Instant::now();
        let rep = report::build(&ev.mat, size, &ev.layers);
        let rep_ms = t_rep.elapsed().as_secs_f64() * 1000.0;
        if job.strict && rep.has_errors() {
            return Err(format!("{} was refused by the strict checks, so nothing was written:\n{}", m.label, rep.text()));
        }
        // The material's own range checks (its kind's roughness, brightness, saturation, metal), so an
        // apply says what a check would.
        for d in rep.diags.iter().filter(|d| d.sev == report::Severity::Warn) {
            warnings.push(format!("{}: {}", m.label, d.msg));
        }
        let t_sh = Instant::now();
        evs.push(Shader::new(&ev, &m.label, size));
        if std::env::var("PATINA_TIMING").is_ok() {
            eprintln!(
                "  {}: {size}px, evaluate {:.1}ms, checks {rep_ms:.1}ms, shader {:.1}ms",
                m.label,
                (t_rep - t_e).as_secs_f64() * 1000.0,
                t_sh.elapsed().as_secs_f64() * 1000.0
            );
        }
    }
    let eval_ms = t_e.elapsed().as_secs_f64() * 1000.0;
    let t1 = Instant::now();

    // The model's lowest point, for near_ground().
    let mut ymin = f32::MAX;
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for t in &tasks {
        let prim = &meshes[t.mesh].get("primitives").unwrap().arr()[t.prim];
        for q in world_positions(&g, prim, &t.world)? {
            ymin = ymin.min(q[1]);
            for k in 0..3 {
                lo[k] = lo[k].min(q[k]);
                hi[k] = hi[k].max(q[k]);
            }
        }
    }
    // Ambient occlusion out to a twentieth of the model's size (2 cm to 50 cm) unless told otherwise.
    let ao = if job.ao < 0.0 {
        let d = sub(hi, lo);
        let diag = if lo[0] <= hi[0] { dot(d, d).sqrt() } else { 1.0 };
        ((diag * 0.05 * 1000.0).round() / 1000.0).clamp(0.02, 0.5)
    } else {
        job.ao
    };
    // Occlusion rays see the whole model (every node, matched or not), built only if a script asks.
    let t_scene = Instant::now();
    let scene = if ao > 0.0 || evs.iter().any(|e| !e.shelter.is_empty() || !e.folds.is_empty()) {
        let mut tris = Vec::new();
        for (_, mi, world) in &instances {
            for prim in meshes.get(*mi).and_then(|m| m.get("primitives")).map(|p| p.arr().to_vec()).unwrap_or_default() {
                if prim.get("mode").and_then(|m| m.num()).unwrap_or(4.0) != 4.0 {
                    continue;
                }
                let Ok(p) = world_positions(&g, &prim, world) else { continue };
                let idx: Vec<u32> = match prim.get("indices").and_then(|v| v.num()) {
                    Some(i) => g.indices(i as usize).unwrap_or_default(),
                    None => (0..p.len() as u32).collect(),
                };
                for t in idx.chunks_exact(3) {
                    if t.iter().all(|&i| (i as usize) < p.len()) {
                        tris.push([p[t[0] as usize], p[t[1] as usize], p[t[2] as usize]]);
                    }
                }
            }
        }
        Some(crate::bvh::Bvh::new(tris))
    } else {
        None
    };
    if std::env::var("PATINA_TIMING").is_ok() && scene.is_some() {
        eprintln!("  scene for sheltered(): {:.1}ms", t_scene.elapsed().as_secs_f64() * 1000.0);
    }
    // Model maps from earlier runs (a resident server keeps them): keyed by the model's bytes.
    let model_key = {
        let mut h = crate::eval::hstr(&g.json.dump());
        for c in g.bin.chunks(8) {
            let mut b = [0u8; 8];
            b[..c.len()].copy_from_slice(c);
            h = crate::eval::mix(h, u64::from_le_bytes(b));
        }
        h
    };
    let part_keys: Vec<u64> = tasks
        .iter()
        .map(|t| {
            let w = t.world.iter().fold(crate::eval::mix(t.mesh as u64, t.prim as u64), |h, x| crate::eval::mix(h, x.to_bits() as u64));
            crate::eval::mix(model_key, w)
        })
        .collect();
    let mut known = std::collections::HashMap::new();
    for (t, &pk) in tasks.iter().zip(&part_keys) {
        let ev = evs.iter().find(|e| e.label == job.maps[t.map].label).unwrap();
        for &d in ev.shelter.iter().chain(std::iter::once(&ao).filter(|&&a| a > 0.0)) {
            let k = map_key(pk, job.size, d);
            if let Some(m) = cache.model_map(k) {
                known.insert(k, m);
            }
        }
        for &(convex, w) in &ev.folds {
            let k = fold_key(pk, job.size, convex, w);
            if let Some(m) = cache.model_map(k) {
                known.insert(k, m);
            }
        }
    }
    // Bake every part at once (each bake also splits its own work across the pool).
    let results: Vec<Result<Baked, String>> = std::thread::scope(|sc| {
        let hs: Vec<_> = tasks
            .iter()
            .map(|t| {
                let (g, meshes, evs, scene, known) = (&g, &meshes, &evs, &scene, &known);
                let pk = part_keys[tasks.iter().position(|x| std::ptr::eq(x, t)).unwrap()];
                sc.spawn(move || {
                    let prim = &meshes[t.mesh].get("primitives").unwrap().arr()[t.prim];
                    let ev = evs.iter().find(|e| e.label == job.maps[t.map].label).unwrap();
                    bake(g, prim, &t.world, ev, job.size, &t.name, ymin, scene.as_ref(), job.preview || job.picture, pk, known, ao)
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
        let mat_px = ev.flat.rough.len().isqrt() as f32 / ev.tile;
        // Small parts bake denser than any material needs (their few UVs get the whole bake): softness
        // is measured against what can be seen, not against the bake.
        if b.px_per_m.min(ENOUGH_PX_PER_M) > mat_px * 1.5 {
            warnings.push(format!(
                "{}: the bake has {:.0} px/m but the material only {:.0} px/m, so it will look soft; pass --material-size {} (or lower --size)",
                t.name,
                b.px_per_m,
                mat_px,
                ((b.px_per_m.min(ENOUGH_PX_PER_M) * ev.tile / 1.5).ceil() as usize).next_power_of_two().min(8192)
            ));
        }
        warnings.extend(b.notes.iter().cloned());
        for (k, m) in &b.fresh {
            cache.keep_model_map(*k, m.clone());
        }
        baked.push(b);
    }
    let bake_ms = t1.elapsed().as_secs_f64() * 1000.0;
    let preview = if job.preview || job.picture {
        let tp = Instant::now();
        let views: Vec<crate::view::ViewPart> = baked.iter_mut().filter_map(|b: &mut Baked| b.view.take()).collect();
        let (w, h, img, legend) = crate::view::render(&views);
        let png = png::encode(w, h, 3, false, &img, true);
        let picture = job.picture.then(|| {
            let (w, h, img) = crate::view::picture(&views, 1024);
            png::encode(w, h, 3, false, &img, true)
        });
        Some(Preview { png, picture, legend, ms: tp.elapsed().as_secs_f64() * 1000.0 })
    } else {
        None
    };

    // Encode every texture at once.
    let t2 = Instant::now();
    let r = job.size;
    let pngs: Vec<Vec<u8>> = if !job.write {
        Vec::new()
    } else {
        std::thread::scope(|sc| {
            let hs: Vec<_> = baked.iter().flat_map(|b| [&b.albedo, &b.orm, &b.normal]).map(|px| sc.spawn(move || png::encode(r, r, 3, false, px, job.compress))).collect();
            hs.into_iter().map(|h| h.join().expect("encoder panicked")).collect()
        })
    };
    let encode_ms = t2.elapsed().as_secs_f64() * 1000.0;

    let t3 = Instant::now();
    let sampler = {
        let s = g.json.arr_mut("samplers");
        s.push(Json::obj(vec![("magFilter", Json::Num(9729.0)), ("minFilter", Json::Num(9987.0))]));
        s.len() - 1
    };
    let mut parts = Vec::new();
    for (ti, t) in tasks.iter().enumerate() {
        let ev = evs.iter().find(|e| e.label == job.maps[t.map].label).unwrap();
        if job.write {
            let mut tex = [0usize; 3];
            for (k, suffix) in ["albedo", "orm", "normal"].iter().enumerate() {
                let view = g.add_view(&pngs[ti * 3 + k]);
                let images = g.json.arr_mut("images");
                images.push(Json::obj(vec![
                    ("name", Json::Str(format!("{}_{suffix}", t.name))),
                    ("mimeType", Json::Str("image/png".into())),
                    ("bufferView", Json::Num(view as f64)),
                ]));
                let img = images.len() - 1;
                let textures = g.json.arr_mut("textures");
                textures.push(Json::obj(vec![("source", Json::Num(img as f64)), ("sampler", Json::Num(sampler as f64))]));
                tex[k] = textures.len() - 1;
            }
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
            if baked[ti].occlusion {
                if let Some(m) = mats.last_mut() {
                    m.set("occlusionTexture", Json::obj(vec![("index", Json::Num(tex[1] as f64))]));
                }
            }
            let new_mat = mats.len() - 1;
            let meshes = g.json.get_mut("meshes").unwrap();
            if let Json::Arr(ms) = meshes {
                if let Some(Json::Arr(ps)) = ms[t.mesh].get_mut("primitives") {
                    ps[t.prim].set("material", Json::Num(new_mat as f64));
                }
            }
        }
        let b = &baked[ti];
        parts.push(PartResult {
            name: t.name.clone(),
            label: job.maps[t.map].label.clone(),
            kind: ev.flat.kind.clone(),
            triangles: b.tris,
            used: b.used,
            px_per_m: b.px_per_m,
            material_px_per_m: ev.flat.rough.len().isqrt() as f32 / ev.tile,
            pieces: b.pieces,
            layers: ev.slots.iter().cloned().zip(b.coverage.iter().cloned()).collect(),
            fits: ev.fits.clone(),
            surface: b.surface,
        });
    }
    if let Some(asset) = g.json.get_mut("asset") {
        let gen = asset.get("generator").and_then(|x| x.str()).unwrap_or("").to_string();
        asset.set("generator", Json::Str(if gen.is_empty() { "patina".into() } else { format!("{gen} + patina") }));
    }
    if job.write {
        gltf::write(&job.out, &g)?;
    }
    let write_ms = t3.elapsed().as_secs_f64() * 1000.0;
    Ok(ApplyResult { wrote: job.write, ao, parts, unmatched, warnings, ms: [eval_ms, bake_ms, encode_ms, write_ms], preview, preview_path: None, picture_path: None })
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
            preview: true,
            picture: true,
            write: true,
            ao: 0.0,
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
        // The finished surface is what the script asked for: a fitted stone keeps its fitted numbers.
        let fitted = PartMap { part: "Box".into(), src: "out = stone() | fit(brightness=90, rough=0.6)".into(), label: "fitted".into() };
        let fit_job = ApplyJob {
            model: src.clone(),
            out: dir.join("cube_fit.glb"),
            maps: vec![fitted],
            size: 128,
            material_size: 128,
            strict: true,
            compress: true,
            preview: false,
            picture: false,
            write: false,
            ao: 0.0,
        };
        let r = apply(&fit_job, &mut Cache::default()).unwrap();
        let s = r.parts[0].surface;
        assert!((s[0] - 90.0).abs() < 4.0 && (s[1] - 0.6).abs() < 0.02 && s[2] < 0.01, "surface {s:?}");
        assert_eq!(r.parts[0].fits.len(), 1);
        // A wrong part name lists the real ones.
        let bad = ApplyJob {
            model: src,
            out: dir.join("x.glb"),
            maps: vec![PartMap { part: "Bx".into(), src: "out = stone()".into(), label: "s".into() }],
            size: 64,
            material_size: 64,
            strict: true,
            compress: true,
            preview: false,
            picture: false,
            write: true,
            ao: 0.0,
        };
        let e = apply(&bad, &mut Cache::default()).err().unwrap();
        assert!(e.contains("Box") && e.contains("BoxMesh"), "{e}");
        std::fs::remove_dir_all(&dir).ok();
    }

    fn apply_cube(src: &str, size: usize) -> ApplyResult {
        let dir = std::env::temp_dir().join(format!("patina_words_{}_{}", std::process::id(), crate::eval::hstr(src)));
        std::fs::create_dir_all(&dir).unwrap();
        cube_glb(&dir.join("cube.glb"));
        let job = ApplyJob {
            model: dir.join("cube.glb"),
            out: dir.join("out.glb"),
            maps: vec![PartMap { part: "Box".into(), src: src.into(), label: "test".into() }],
            size,
            material_size: 64,
            strict: true,
            compress: false,
            preview: false,
            picture: false,
            write: true,
            ao: 0.0,
        };
        let r = apply(&job, &mut Cache::default()).unwrap();
        std::fs::remove_dir_all(&dir).ok();
        r
    }

    #[test]
    fn a_warm_cache_gives_the_same_model() {
        // The second apply reuses the model's sheltered() map and the material's steps; the written
        // model must not change by a byte. A check-only apply writes nothing.
        let dir = std::env::temp_dir().join(format!("patina_warm_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        cube_glb(&dir.join("cube.glb"));
        let job = |out: &str, write: bool| ApplyJob {
            model: dir.join("cube.glb"),
            out: dir.join(out),
            maps: vec![PartMap { part: "Box".into(), src: "out = stone() | layer(moss(), cover(sheltered(0.3) + up(), 0.3))".into(), label: "t".into() }],
            size: 96,
            material_size: 64,
            strict: true,
            compress: false,
            preview: true,
            picture: false,
            write,
            ao: -1.0,
        };
        let mut cache = Cache::default();
        apply(&job("cold.glb", true), &mut cache).unwrap();
        let r = apply(&job("check.glb", false), &mut cache).unwrap();
        assert!(!r.wrote && !dir.join("check.glb").exists() && r.preview.is_some());
        assert!(r.text(&dir.join("check.glb")).contains("nothing written"));
        apply(&job("warm.glb", true), &mut cache).unwrap();
        assert_eq!(std::fs::read(dir.join("cold.glb")).unwrap(), std::fs::read(dir.join("warm.glb")).unwrap());
        // Ambient occlusion is on by default: the material points its occlusion at the ORM texture.
        let g = gltf::read(&dir.join("warm.glb")).unwrap();
        let m = g.json.get("materials").unwrap().arr().last().unwrap().clone();
        assert_eq!(
            m.get("occlusionTexture").and_then(|o| o.get("index")).and_then(|i| i.num()),
            m.get("pbrMetallicRoughness").and_then(|p| p.get("metallicRoughnessTexture")).and_then(|t| t.get("index")).and_then(|i| i.num())
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn surface_words_measure_the_real_surface() {
        // up(): only the top face of the cube faces up, so a layer on up() covers a sixth of it.
        let r = apply_cube("out = stone() | layer(moss(), up())", 128);
        let (kind, c) = &r.parts[0].layers[0];
        assert_eq!(kind, "moss by up");
        assert!((c - 1.0 / 6.0).abs() < 0.02, "up covers {c}");
        // edge(): a band along every edge of a 1 m cube; crevice(): none, since a cube has no inside corners.
        let r = apply_cube("out = stone() | layer(moss(), edge(0.1)) | layer(rust(), crevice(0.1))", 128);
        let (e, c) = (r.parts[0].layers[1].1, r.parts[0].layers[0].1);
        assert!(e > 0.05 && e < 0.3, "edge covers {e}");
        assert!(c < 1e-6, "crevice covers {c}");
        // near_ground(): the cube's bottom face plus a band up its sides.
        let r = apply_cube("out = stone() | layer(moss(), near_ground(0.5) | threshold(0.5, soft=0.01))", 128);
        let g = r.parts[0].layers[0].1;
        assert!(g > 1.0 / 6.0 && g < 0.5, "near_ground covers {g}");
        assert_eq!(r.parts[0].pieces, 1);
    }

    #[test]
    fn surface_words_without_a_model_are_explained() {
        let ev = engine::evaluate("out = stone() | layer(moss(), up() | threshold(0.4))", 32, 1.0, &mut Cache::default()).unwrap();
        assert!(ev.notes.iter().any(|n| n.contains("surface words (up)")), "{:?}", ev.notes);
        assert!(ev.tree.is_some());
        let e = engine::evaluate("out = material(rough = blur(up()))", 32, 1.0, &mut Cache::default()).err().unwrap();
        assert!(e.contains("surface mask") && e.contains("exists only on a model"), "{e}");
        let e = engine::evaluate("project = \"boards\"\nout = stone()", 32, 1.0, &mut Cache::default()).err().unwrap();
        assert!(e.contains("\"world\"") && e.contains("\"pieces\""), "{e}");
    }

    #[test]
    fn cover_hits_the_share_asked_for() {
        let r = apply_cube("out = stone() | layer(moss(), cover(noise(4, octaves=3) * (0.5 + up()), 0.25))", 128);
        let c = r.parts[0].layers[0].1;
        assert!((c - 0.25).abs() < 0.02, "cover 0.25 gave {c}");
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
        // up() is flat at 0 on five of the cube's six faces: 50% can't be reached, and the report says so.
        let r = apply_cube("out = stone() | layer(moss(), cover(up(), 0.5))", 128);
        let c = r.parts[0].layers[0].1;
        assert!(c < 0.2, "flat mask covered {c}");
        assert!(r.warnings.iter().any(|w| w.contains("can reach only about 17%")), "{:?}", r.warnings);
        // On a pattern alone, cover() works in check too.
        let ev = engine::evaluate("out = stone() | layer(moss(), cover(noise(4), 0.3))", 128, 1.0, &mut Cache::default()).unwrap();
        let c = ev.layers.first().map(|l| l.coverage).unwrap_or(-1.0);
        assert!((c - 0.3).abs() < 0.03, "check coverage {c}");
    }

    #[test]
    fn preview_shows_the_model() {
        let dir = std::env::temp_dir().join(format!("patina_preview_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        cube_glb(&dir.join("cube.glb"));
        let job = ApplyJob {
            model: dir.join("cube.glb"),
            out: dir.join("out.glb"),
            maps: vec![PartMap { part: "*".into(), src: "out = stone() | layer(moss(), up())".into(), label: "t".into() }],
            size: 64,
            material_size: 64,
            strict: true,
            compress: false,
            preview: true,
            picture: true,
            write: true,
            ao: 0.0,
        };
        let r = apply(&job, &mut Cache::default()).unwrap();
        let pv = r.preview.expect("a preview");
        assert_eq!(&pv.png[1..4], b"PNG");
        assert_eq!(pv.legend.len(), 1);
        assert!(pv.describe().contains("red = moss by up"), "{}", pv.describe());
        assert_eq!(&pv.picture.as_ref().expect("a picture")[1..4], b"PNG");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn sheltered_sees_other_solids() {
        // A floor and a wall meeting at x = 0: a point in the corner is sheltered, one in the open is not.
        let mut tris = Vec::new();
        for (a, b, c, d) in [([0.0, 0.0, -1.0], [2.0, 0.0, -1.0], [2.0, 0.0, 1.0], [0.0, 0.0, 1.0]), ([0.0, 0.0, -1.0], [0.0, 2.0, -1.0], [0.0, 2.0, 1.0], [0.0, 0.0, 1.0])] {
            tris.push([a, b, c]);
            tris.push([a, c, d]);
        }
        let bvh = crate::bvh::Bvh::new(tris);
        let dirs = hemisphere(32);
        let corner = shelter_at(&bvh, &dirs, [0.02, 0.0, 0.0], [0.0, 1.0, 0.0], 0.3, 0.0);
        let open = shelter_at(&bvh, &dirs, [1.5, 0.0, 0.0], [0.0, 1.0, 0.0], 0.3, 0.0);
        assert!(corner > 0.3, "corner {corner}");
        assert!(open < 1e-6, "open {open}");
        // A lone box is never sheltered: nothing else blocks its sky.
        let r = apply_cube("out = stone() | layer(moss(), sheltered(0.3))", 128);
        assert!(r.parts[0].layers[0].1 < 1e-3, "{}", r.parts[0].layers[0].1);
    }

    #[test]
    fn pieces_get_their_own_frames() {
        let mut cv = [[0.0f64; 3]; 3];
        cv[0][0] = 1.0;
        cv[1][1] = 9.0;
        cv[2][2] = 4.0;
        let e = eigen3(cv);
        assert!(e[0][1].abs() > 0.999 && e[1][2].abs() > 0.999, "long axis first: {e:?}");
        // Two boxes that don't touch are two pieces; with project = "pieces" each gets its own pattern.
        let p = vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [5.0, 0.0, 0.0], [6.0, 0.0, 0.0], [5.0, 1.0, 0.0]];
        let g = build_geo(&p, &[0, 1, 2, 3, 4, 5], 0.0, true, true);
        assert_eq!(g.piece_of_tri, vec![0, 1]);
        assert_ne!(g.frames[0].2, g.frames[1].2, "pieces get different offsets");
        let r = apply_cube("project = \"pieces\"\nout = bark()", 64);
        assert_eq!(r.parts[0].pieces, 1);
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
                maps: vec![PartMap {
                    part: "*".into(),
                    src: "project = \"pieces\"\nout = stone() | layer(moss(), up() + edge(0.1) + crevice(0.1) + near_ground() + piece() + sheltered(0.2) | threshold(0.6))".into(),
                    label: "stone".into(),
                }],
                size: 64,
                material_size: 32,
                strict: true,
                compress: false,
                preview: true,
                picture: false,
                write: true,
                ao: -1.0,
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
