//! Surface words and the values built from them.
//!
//! Patterns live on a flat, repeating tile. Words such as `up()` or `edge()` describe a model's surface,
//! which exists only when `patina apply` puts a material on a part. So a script that uses them builds a
//! small expression (a [`Mask`]) instead of an image, and `layer()` with such a mask builds a tree of
//! materials (a [`MatNode`]). `apply` evaluates both once per texel of the part; anywhere else the words
//! read as 0 (piece() as 0.5), so the script can still be checked.

use std::sync::Arc;

use crate::material::{Field, Material};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Word {
    /// How much the surface faces up: 0 on walls and undersides, 1 on flat tops.
    Up,
    /// 1 on convex edges and corners, fading to 0 at `width` metres from them.
    Edge,
    /// 1 in concave folds and inside corners, fading to 0 at `width` metres.
    Crevice,
    /// 1 at the model's lowest point, fading to 0 at `height` metres above it.
    NearGround,
    /// One random value per separate piece of the part (each board of a bench, each stone).
    Piece,
    /// How enclosed the surface is: the share of the open sky above it that other surfaces (of any part
    /// of the model) block within `distance` metres. 1 deep in a corner or under a seat, 0 in the open.
    Sheltered,
}

impl Word {
    pub fn name(self) -> &'static str {
        match self {
            Word::Up => "up",
            Word::Edge => "edge",
            Word::Crevice => "crevice",
            Word::NearGround => "near_ground",
            Word::Piece => "piece",
            Word::Sheltered => "sheltered",
        }
    }

    pub fn standin(self) -> f32 {
        if self == Word::Piece {
            0.5
        } else {
            0.0
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum MapOp {
    Invert,
    Remap(f32, f32),
    Levels(f32, f32),
    Threshold(f32, f32),
    Contrast(f32),
    Pow(f32),
    Clamp(f32, f32),
}

impl MapOp {
    pub fn apply(self, x: f32) -> f32 {
        match self {
            MapOp::Invert => 1.0 - x,
            MapOp::Remap(lo, hi) => lo + x * (hi - lo),
            MapOp::Levels(lo, hi) => ((x - lo) / (hi - lo).max(1e-6)).clamp(0.0, 1.0),
            MapOp::Threshold(t, soft) => {
                let s = ((x - (t - soft)) / (2.0 * soft)).clamp(0.0, 1.0);
                s * s * (3.0 - 2.0 * s)
            }
            MapOp::Contrast(k) => ((x - 0.5) * k + 0.5).clamp(0.0, 1.0),
            MapOp::Pow(e) => x.max(0.0).powf(e),
            MapOp::Clamp(lo, hi) => x.max(lo).min(hi),
        }
    }
}

pub fn arith(op: char, x: f32, y: f32) -> f32 {
    match op {
        '+' => x + y,
        '-' => x - y,
        '*' => x * y,
        _ => {
            if y.abs() < 1e-9 {
                0.0
            } else {
                x / y
            }
        }
    }
}

/// A grey value that depends on the surface.
pub enum Mask {
    Num(f32),
    /// A pattern from the tile, projected onto the surface where it is used.
    Tile(Field),
    Word(Word, f32, u32),
    Bin(char, Arc<Mask>, Arc<Mask>),
    Map(MapOp, Arc<Mask>),
    Max(Arc<Mask>, Arc<Mask>),
    Min(Arc<Mask>, Arc<Mask>),
    Mix(Arc<Mask>, Arc<Mask>, Arc<Mask>),
    /// cover(mask, share, soft): a threshold chosen on the model so the result covers `share` of the part.
    Cover(Arc<Mask>, f32, f32),
}

/// cover()'s edge softness on a part: `soft` in the mask's own units, narrowed for a mask whose
/// values span less than 0..1 (so a faint mask still covers about the share asked for). `vals` must
/// be the part's values; they are reordered.
pub fn cover_soft(vals: &mut [f32], soft: f32) -> f32 {
    if vals.len() < 2 {
        return soft;
    }
    let spread = quantile_for(vals, 0.05) - quantile_for(vals, 0.95);
    (soft * spread.clamp(0.0, 1.0)).max(soft * 0.02)
}

/// Where a cover() node stands among a shader's covers: its address, used as a key while applying.
pub fn key(m: &Mask) -> usize {
    m as *const Mask as usize
}

/// The value at the (1 - share) quantile of `v`: thresholding there leaves about `share` above it.
pub fn quantile_for(v: &mut [f32], share: f32) -> f32 {
    if v.is_empty() {
        return 0.5;
    }
    let k = (((1.0 - share) * v.len() as f32) as usize).min(v.len() - 1);
    *v.select_nth_unstable_by(k, f32::total_cmp).1
}

/// What a mask needs from the point being shaded.
pub trait Point {
    fn word(&self, w: Word, param: f32, seed: u32) -> f32;
    fn tile(&self, f: &Field) -> f32;
    /// The threshold and edge softness worked out on this part for the cover() node with this key.
    fn cover(&self, _key: usize) -> Option<(f32, f32)> {
        None
    }
}

impl Mask {
    pub fn at(&self, p: &dyn Point) -> f32 {
        match self {
            Mask::Num(x) => *x,
            Mask::Tile(f) => p.tile(f),
            Mask::Word(w, param, seed) => p.word(*w, *param, *seed),
            Mask::Bin(op, a, b) => arith(*op, a.at(p), b.at(p)),
            Mask::Map(op, a) => op.apply(a.at(p)),
            Mask::Max(a, b) => a.at(p).max(b.at(p)),
            Mask::Min(a, b) => a.at(p).min(b.at(p)),
            Mask::Mix(a, b, t) => {
                let (x, y) = (a.at(p), b.at(p));
                x + (y - x) * t.at(p)
            }
            Mask::Cover(a, ..) => match p.cover(key(self)) {
                Some((t, soft)) => MapOp::Threshold(t, soft).apply(a.at(p)),
                None => 0.0,
            },
        }
    }

    /// The mask on the flat tile, with every word at its stand-in value.
    pub fn on_tile(&self, n: usize) -> Field {
        match self {
            Mask::Num(x) => Arc::new(vec![*x; n * n]),
            Mask::Tile(f) => f.clone(),
            Mask::Word(w, ..) => Arc::new(vec![w.standin(); n * n]),
            Mask::Bin(op, a, b) => {
                let (x, y) = (a.on_tile(n), b.on_tile(n));
                Arc::new(crate::par::map(n * n, |k| arith(*op, x[k], y[k])))
            }
            Mask::Map(op, a) => {
                let x = a.on_tile(n);
                Arc::new(crate::par::map(n * n, |k| op.apply(x[k])))
            }
            Mask::Max(a, b) | Mask::Min(a, b) => {
                let (x, y) = (a.on_tile(n), b.on_tile(n));
                let mx = matches!(self, Mask::Max(..));
                Arc::new(crate::par::map(n * n, |k| if mx { x[k].max(y[k]) } else { x[k].min(y[k]) }))
            }
            Mask::Mix(a, b, t) => {
                let (x, y, t) = (a.on_tile(n), b.on_tile(n), t.on_tile(n));
                Arc::new(crate::par::map(n * n, |k| x[k] + (y[k] - x[k]) * t[k]))
            }
            Mask::Cover(a, share, soft) => {
                let mut w = Vec::new();
                a.words(&mut w);
                if !w.is_empty() {
                    // The words aren't there to measure: like them, read as 0.
                    return Arc::new(vec![0.0; n * n]);
                }
                let x = a.on_tile(n);
                let mut v = x.to_vec();
                let t = quantile_for(&mut v, *share);
                let s = cover_soft(&mut v, *soft);
                Arc::new(crate::par::map(n * n, |k| MapOp::Threshold(t, s).apply(x[k])))
            }
        }
    }

    /// Every cover() node in the mask, inner ones first: (key, inner mask, share).
    pub fn covers(&self, out: &mut Vec<(usize, Arc<Mask>, f32)>) {
        match self {
            Mask::Bin(_, a, b) | Mask::Max(a, b) | Mask::Min(a, b) => {
                a.covers(out);
                b.covers(out);
            }
            Mask::Map(_, a) => a.covers(out),
            Mask::Mix(a, b, t) => {
                a.covers(out);
                b.covers(out);
                t.covers(out);
            }
            Mask::Cover(a, share, _) => {
                a.covers(out);
                if !out.iter().any(|c| c.0 == key(self)) {
                    out.push((key(self), a.clone(), *share));
                }
            }
            _ => {}
        }
    }

    /// Every distinct (word, parameter) the mask uses.
    pub fn uses(&self, out: &mut Vec<(Word, f32)>) {
        match self {
            Mask::Word(w, p, _) => {
                if !out.iter().any(|(a, b)| a == w && b.to_bits() == p.to_bits()) {
                    out.push((*w, *p))
                }
            }
            Mask::Bin(_, a, b) | Mask::Max(a, b) | Mask::Min(a, b) => {
                a.uses(out);
                b.uses(out);
            }
            Mask::Map(_, a) | Mask::Cover(a, ..) => a.uses(out),
            Mask::Mix(a, b, t) => {
                a.uses(out);
                b.uses(out);
                t.uses(out);
            }
            _ => {}
        }
    }

    pub fn words(&self, out: &mut Vec<Word>) {
        match self {
            Mask::Word(w, ..) => {
                if !out.contains(w) {
                    out.push(*w)
                }
            }
            Mask::Bin(_, a, b) | Mask::Max(a, b) | Mask::Min(a, b) => {
                a.words(out);
                b.words(out);
            }
            Mask::Map(_, a) | Mask::Cover(a, ..) => a.words(out),
            Mask::Mix(a, b, t) => {
                a.words(out);
                b.words(out);
                t.words(out);
            }
            _ => {}
        }
    }
}

/// A material that depends on the surface: tile materials layered by surface masks.
pub enum MatNode {
    Tile(Arc<Material>),
    Layer { base: Arc<MatNode>, top: Arc<MatNode>, mask: Arc<Mask> },
    Wet { m: Arc<MatNode>, amount: Arc<Mask> },
}

impl MatNode {
    /// The kind a layer of this material reports (its base material's kind).
    pub fn kind(&self) -> String {
        match self {
            MatNode::Tile(m) => m.kind.clone(),
            MatNode::Layer { base, .. } => base.kind(),
            MatNode::Wet { m, .. } => m.kind(),
        }
    }

    pub fn uses(&self, out: &mut Vec<(Word, f32)>) {
        match self {
            MatNode::Tile(_) => {}
            MatNode::Layer { base, top, mask } => {
                base.uses(out);
                top.uses(out);
                mask.uses(out);
            }
            MatNode::Wet { m, amount } => {
                m.uses(out);
                amount.uses(out);
            }
        }
    }

    pub fn covers(&self, out: &mut Vec<(usize, Arc<Mask>, f32)>) {
        match self {
            MatNode::Tile(_) => {}
            MatNode::Layer { base, top, mask } => {
                base.covers(out);
                top.covers(out);
                mask.covers(out);
            }
            MatNode::Wet { m, amount } => {
                m.covers(out);
                amount.covers(out);
            }
        }
    }

    pub fn words(&self, out: &mut Vec<Word>) {
        match self {
            MatNode::Tile(_) => {}
            MatNode::Layer { base, top, mask } => {
                base.words(out);
                top.words(out);
                mask.words(out);
            }
            MatNode::Wet { m, amount } => {
                m.words(out);
                amount.words(out);
            }
        }
    }
}
