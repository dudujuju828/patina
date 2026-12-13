//! fit(): set a material's statistics to stated values instead of guessing ramp stops and offsets.
//!
//! Each target is reached by one adjustment that moves its statistic monotonically, solved by
//! bisection on the same pixels the checks read (the 256 x 256 grid, only where the material is still
//! its base kind), so the check that follows agrees with the fit:
//!
//! - brightness (mean sRGB 0..255): scale the colour in linear light (hue and saturation kept);
//! - color ("#hex", the mean colour): the same, per channel;
//! - saturation (top-1% saturation): move each pixel toward or away from its own grey, brightness kept;
//! - rough (mean roughness): add one offset, keeping the pattern's spread;
//! - spread (brightness p90 - p10): contrast in linear light around the geometric mean brightness.
//!
//! Colour targets move each other (a contrast change moves the mean; pulling colours toward grey
//! moves the mean colour), so when several are given they are solved in turns until all hold. The
//! search runs on the grid alone, as a list of operations; the whole image is computed once, at the end.
//!
//! `like` takes the colour targets from a picture (see `Picture`) and compares feature sizes.
//!
//! With no targets, the material's kind decides: whatever is outside the kind's band moves just inside
//! it, and the rest is left alone.

use crate::material::Material;
use crate::report::{kind_band, lum, Grid};
use std::sync::Arc;

#[derive(Clone, Default)]
pub struct Targets {
    pub brightness: Option<f32>,
    pub rough: Option<f32>,
    pub color: Option<[f32; 3]>,
    pub saturation: Option<f32>,
    pub spread: Option<f32>,
    /// Colours by brightness rank, from a picture (see `Picture::palette`), applied before the rest.
    pub palette: Option<Arc<Vec<[f32; 3]>>>,
}

/// What a reference picture shows, as fit() and the checks measure a material.
#[derive(Clone, Debug)]
pub struct Picture {
    pub w: usize,
    pub h: usize,
    /// Mean sRGB colour 0..1, mean brightness and brightness p90 - p10 (sRGB 0..255), top-1% saturation.
    pub mean: [f32; 3],
    pub brightness: f32,
    pub spread: f32,
    pub saturation: f32,
    pub saturation_median: f32,
    /// The picture's colours by brightness rank, in linear light: entry i is the mean colour of the
    /// pixels between brightness quantiles i/N and (i+1)/N.
    pub palette: Arc<Vec<[f32; 3]>>,
    /// Feature size as a share of the measured width (None: larger than a quarter of it).
    pub feature: Option<f32>,
}

/// Quantiles of `f(i)` for i in 0..n, values in lo..hi, from a parallel 8192-bin histogram (within
/// (hi - lo) / 8192 of the exact quantile).
fn quantiles(n: usize, lo: f32, hi: f32, qs: &[f32], f: &(dyn Fn(usize) -> f32 + Sync)) -> Vec<f32> {
    const B: usize = 8192;
    let scale = B as f32 / (hi - lo);
    let hist = crate::par::reduce(
        n,
        8192,
        |a, b| {
            let mut h = vec![0u32; B];
            for i in a..b {
                h[(((f(i) - lo) * scale) as usize).min(B - 1)] += 1;
            }
            h
        },
        |mut x, y| {
            if x.is_empty() {
                return y;
            }
            for (a, b) in x.iter_mut().zip(&y) {
                *a += b;
            }
            x
        },
        Vec::new(),
    );
    qs.iter()
        .map(|&q| {
            let want = ((n as f32 * q) as usize).min(n.saturating_sub(1)) as u32;
            let mut acc = 0u32;
            for (i, &c) in hist.iter().enumerate() {
                if acc + c > want {
                    // Spread the bin's values evenly across it.
                    let t = (want - acc) as f32 / c as f32;
                    return lo + (i as f32 + t) / scale;
                }
                acc += c;
            }
            hi
        })
        .collect()
}

fn spread_par(n: usize, f: &(dyn Fn(usize) -> f32 + Sync)) -> f32 {
    let q = quantiles(n, 0.0, 255.001, &[0.1, 0.9], f);
    q[1] - q[0]
}

const PALETTE: usize = 256;
const LUM_BINS: usize = 4096;

/// Colours by brightness rank (see `Picture::palette`): pixels sorted by brightness through a fine
/// histogram, then averaged in linear light in PALETTE equal shares.
fn palette_of(cols: &[[f32; 3]]) -> Vec<[f32; 3]> {
    let bin = |c: [f32; 3]| ((lum(c) / 255.001 * LUM_BINS as f32) as usize).min(LUM_BINS - 1);
    let mut count = vec![0usize; LUM_BINS];
    for &c in cols {
        count[bin(c)] += 1;
    }
    // Each brightness bin goes to the palette entry its middle rank falls in.
    let n = cols.len().max(1);
    let mut to = vec![0usize; LUM_BINS];
    let mut acc = 0usize;
    for b in 0..LUM_BINS {
        to[b] = (((acc + count[b] / 2) * PALETTE) / n).min(PALETTE - 1);
        acc += count[b];
    }
    let mut sum = vec![[0.0f64; 3]; PALETTE];
    let mut cnt = vec![0usize; PALETTE];
    for &c in cols {
        let e = to[bin(c)];
        let l = c.map(to_lin);
        for ch in 0..3 {
            sum[e][ch] += l[ch] as f64;
        }
        cnt[e] += 1;
    }
    // Entries no pixel fell in borrow from their neighbours.
    let mut pal: Vec<Option<[f32; 3]>> = (0..PALETTE).map(|e| (cnt[e] > 0).then(|| sum[e].map(|x| (x / cnt[e] as f64) as f32))).collect();
    for e in 0..PALETTE {
        if pal[e].is_none() {
            let near = (1..PALETTE).find_map(|d| pal.get(e.wrapping_sub(d)).copied().flatten().or_else(|| pal.get(e + d).copied().flatten()));
            pal[e] = near;
        }
    }
    pal.into_iter().map(|c| c.unwrap_or([0.5; 3])).collect()
}

/// Brightness spread: p90 - p10 of sRGB brightness.
fn spread_of(mut l: Vec<f32>) -> f32 {
    if l.is_empty() {
        return 0.0;
    }
    let n = l.len();
    let hi = *l.select_nth_unstable_by(((n as f32 * 0.9) as usize).min(n - 1), f32::total_cmp).1;
    let lo = *l.select_nth_unstable_by(((n as f32 * 0.1) as usize).min(n - 1), f32::total_cmp).1;
    hi - lo
}

/// Box-average a w x h plane down so its longer side is at most `max`.
fn shrink(v: &[f32], w: usize, h: usize, max: usize) -> (Vec<f32>, usize, usize) {
    let f = w.max(h).div_ceil(max).max(1);
    let (sw, sh) = (w / f, h / f);
    if f == 1 {
        return (v.to_vec(), w, h);
    }
    let out = (0..sw * sh)
        .map(|o| {
            let (x, y) = (o % sw * f, o / sw * f);
            let mut s = 0.0;
            for yy in y..y + f {
                s += v[yy * w + x..yy * w + x + f].iter().sum::<f32>();
            }
            s / (f * f) as f32
        })
        .collect();
    (out, sw, sh)
}

/// Feature size of a brightness plane as a share of its width: how far apart two points must be
/// before their brightness stops going together (correlation 0.5), after taking out shading larger
/// than a quarter of the plane. Scaled so that cells(scale=k) measures 1/k. `wrap`: the plane tiles.
/// None when the features are larger than a quarter of the width.
pub fn feature_size(l: &[f32], w: usize, h: usize, wrap: bool) -> Option<f32> {
    let (v, w, h) = shrink(l, w, h, 256);
    if w < 16 || h < 16 {
        return None;
    }
    // A tile has no lighting: take out its mean. A picture may be lit unevenly: take out shading
    // broader than half of it (a box blur of that radius).
    let r = if wrap { 0 } else { (w.min(h) / 2).max(1) as isize };
    // Box blur by running sums, edges clamped (only for a picture).
    let box1 = |src: &[f32], len: usize, stride: usize, count: usize, step: usize| -> Vec<f32> {
        let mut out = vec![0.0f32; src.len()];
        for line in 0..count {
            let at = |i: isize| src[line * step + (i.clamp(0, len as isize - 1) as usize) * stride] as f64;
            let mut sum: f64 = (-r..=r).map(at).sum();
            for i in 0..len as isize {
                out[line * step + i as usize * stride] = (sum / (2 * r + 1) as f64) as f32;
                sum += at(i + r + 1) - at(i - r);
            }
        }
        out
    };
    let blur = if wrap { Vec::new() } else { box1(&box1(&v, w, 1, h, w), h, w, w, 1) };
    let a: Vec<f32> = if wrap {
        let m = v.iter().sum::<f32>() / v.len() as f32;
        v.iter().map(|x| x - m).collect()
    } else {
        v.iter().zip(&blur).map(|(x, b)| x - b).collect()
    };
    let var: f64 = a.iter().map(|&x| (x * x) as f64).sum::<f64>() / a.len() as f64;
    if var < 1e-10 {
        return None;
    }
    let corr = |d: usize| -> f64 {
        let (mut s, mut n) = (0.0f64, 0usize);
        for y in 0..h {
            for x in 0..w {
                let p = a[y * w + x];
                if wrap || x + d < w {
                    s += (p * a[y * w + (x + d) % w]) as f64;
                    n += 1;
                }
                if wrap || y + d < h {
                    s += (p * a[(y + d) % h * w + x]) as f64;
                    n += 1;
                }
            }
        }
        s / n.max(1) as f64 / var
    };
    let mut prev = 1.0;
    for d in 1..=w.min(h) / 4 {
        let c = corr(d);
        if c < 0.5 {
            let at = (d - 1) as f64 + (prev - 0.5) / (prev - c).max(1e-9);
            return Some((at * FEATURE_SCALE / w as f64) as f32);
        }
        prev = c;
    }
    None
}

/// Correlation length to feature size: set so that cells(scale=k) measures 1/k (see the test).
const FEATURE_SCALE: f64 = 2.2;

impl Picture {
    /// Measure a picture, or the part of it inside `region` (x0, y0, x1, y1 as shares 0..1 of its width
    /// and height). Pixels more than half transparent are left out.
    pub fn measure(im: &crate::image::Image, region: Option<[f32; 4]>) -> Result<Picture, String> {
        let [x0, y0, x1, y1] = region.unwrap_or([0.0, 0.0, 1.0, 1.0]);
        if !(0.0..=1.0).contains(&x0) || !(0.0..=1.0).contains(&y0) || !(0.0..=1.0).contains(&x1) || !(0.0..=1.0).contains(&y1) || x1 <= x0 || y1 <= y0 {
            return Err(format!("region {x0},{y0},{x1},{y1} must be x0,y0,x1,y1 as shares 0..1 of the picture, with x1 > x0 and y1 > y0"));
        }
        let (px0, py0) = ((x0 * im.w as f32) as usize, (y0 * im.h as f32) as usize);
        let (px1, py1) = (((x1 * im.w as f32).ceil() as usize).min(im.w), ((y1 * im.h as f32).ceil() as usize).min(im.h));
        let (w, h) = (px1.saturating_sub(px0), py1.saturating_sub(py0));
        if w < 8 || h < 8 {
            return Err(format!("the region is only {w} x {h} pixels of the picture: too small to measure"));
        }
        let mut cols = Vec::with_capacity(w * h);
        let mut plane = Vec::with_capacity(w * h);
        for y in py0..py1 {
            for x in px0..px1 {
                let k = y * im.w + x;
                let c = im.rgb[k];
                plane.push(lum(c));
                if im.alpha[k] >= 0.5 {
                    cols.push(c);
                }
            }
        }
        if cols.len() < 64 {
            return Err("the picture is (almost) all transparent there".into());
        }
        let n = cols.len() as f64;
        let mean = cols.iter().fold([0.0f64; 3], |a, c| [a[0] + c[0] as f64, a[1] + c[1] as f64, a[2] + c[2] as f64]).map(|x| (x / n) as f32);
        let ls: Vec<f32> = cols.iter().map(|&c| lum(c)).collect();
        Ok(Picture {
            w,
            h,
            mean,
            brightness: lum(mean),
            spread: spread_of(ls),
            saturation: p99(cols.iter().map(|&c| sat(c)).collect()),
            saturation_median: quantiles(cols.len(), 0.0, 1.0001, &[0.5], &|i| sat(cols[i]))[0],
            palette: Arc::new(palette_of(&cols)),
            feature: feature_size(&plane, w, h, false),
        })
    }

    /// One line, for `patina inspect` and fit() notes.
    pub fn describe(&self) -> String {
        let c = self.mean.map(|x| (x * 255.0).round() as u8);
        let f = match self.feature {
            Some(f) => format!("features about {:.1}% of its width", f * 100.0),
            None => "features larger than a quarter of its width".into(),
        };
        format!(
            "mean colour #{:02x}{:02x}{:02x}, brightness {:.0}, spread {:.0} (p90 - p10), saturation {:.2} (median; top 1% {:.2}), {f}",
            c[0], c[1], c[2], self.brightness, self.spread, self.saturation_median, self.saturation
        )
    }
}

/// Pictures measured so far: (path, length, modified, region) -> measurement.
type PicCache = std::sync::Mutex<std::collections::HashMap<(std::path::PathBuf, u64, u128, [u32; 4]), Arc<Picture>>>;
static PICTURES: std::sync::OnceLock<PicCache> = std::sync::OnceLock::new();

thread_local! {
    /// The folder of the script being evaluated, when it came from a file.
    static BASE: std::cell::RefCell<Option<std::path::PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// Say which folder the script being evaluated is in (None: it did not come from a file).
pub fn set_base(file: Option<&std::path::Path>) {
    let dir = file.map(|f| f.parent().map(|d| d.to_path_buf()).unwrap_or_default());
    BASE.with(|b| *b.borrow_mut() = dir);
}

/// Resolve a picture path: as given if absolute, else beside the script if it is there, else in the
/// folder patina runs in.
pub fn picture_path(p: &str) -> std::path::PathBuf {
    let path = std::path::Path::new(p);
    if path.is_absolute() {
        return path.to_path_buf();
    }
    if let Some(beside) = BASE.with(|b| b.borrow().as_ref().map(|d| d.join(path))) {
        if beside.is_file() {
            return beside;
        }
    }
    std::env::current_dir().map(|d| d.join(path)).unwrap_or_else(|_| path.to_path_buf())
}

/// The file's length and modification time, for cache keys.
pub fn stamp(path: &std::path::Path) -> (u64, u128) {
    std::fs::metadata(path).map(|m| (m.len(), m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos()))).unwrap_or((0, 0))
}

/// Read and measure a picture, once per file version and region.
pub fn picture(p: &str, region: Option<[f32; 4]>) -> Result<Arc<Picture>, String> {
    let path = picture_path(p);
    if !path.is_file() {
        let beside = BASE.with(|b| b.borrow().as_ref().map(|d| format!(" or {}", d.join(p).display()))).unwrap_or_default();
        return Err(format!("cannot find the picture {}{beside} (a relative path is looked for beside the script, then in the folder patina runs in)", path.display()));
    }
    let (len, t) = stamp(&path);
    let key = (path.clone(), len, t, region.unwrap_or([0.0, 0.0, 1.0, 1.0]).map(f32::to_bits));
    let cache = PICTURES.get_or_init(Default::default);
    if let Some(pic) = cache.lock().unwrap().get(&key) {
        return Ok(pic.clone());
    }
    let im = crate::image::read(&path)?;
    let pic = Arc::new(Picture::measure(&im, region)?);
    let mut c = cache.lock().unwrap();
    if c.len() > 64 {
        c.clear();
    }
    c.insert(key, pic.clone());
    Ok(pic)
}

/// `patina inspect picture.png`: what fit(like=) would read off it, as text or JSON.
pub fn inspect_picture(path: &str, json: bool) -> Result<String, String> {
    use crate::json::Json;
    let pic = picture(path, None)?;
    if json {
        let c = pic.mean.map(|x| (x * 255.0).round() as u8);
        let r1 = |x: f32| Json::Num((x as f64 * 10.0).round() / 10.0);
        return Ok(Json::obj(vec![
            ("picture", Json::Str(path.to_string())),
            ("width_px", Json::Num(pic.w as f64)),
            ("height_px", Json::Num(pic.h as f64)),
            ("mean_color", Json::Str(format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2]))),
            ("brightness", r1(pic.brightness)),
            ("spread", r1(pic.spread)),
            ("saturation", Json::Num((pic.saturation as f64 * 1000.0).round() / 1000.0)),
            ("saturation_median", Json::Num((pic.saturation_median as f64 * 1000.0).round() / 1000.0)),
            ("feature_share", pic.feature.map_or(Json::Null, |f| Json::Num((f as f64 * 10000.0).round() / 10000.0))),
        ])
        .dump());
    }
    Ok(format!(
        "{path}: read at {} x {} px\n  {}\n  match a material to it: stone() | fit(like=\"{path}\", width=<metres it shows across>)",
        pic.w,
        pic.h,
        pic.describe()
    ))
}

/// A colour scaled in linear light so its brightness is `want` (sRGB 0..255).
pub fn with_brightness(c: [f32; 3], want: f32) -> [f32; 3] {
    let e = solve(-8.0, 8.0, want, &|e| lum(c.map(|v| to_srgb(to_lin(v) * 2f32.powf(e)))));
    c.map(|v| to_srgb(to_lin(v) * 2f32.powf(e)))
}

fn to_lin(x: f32) -> f32 {
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

fn to_srgb(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    if x <= 0.003_130_8 {
        x * 12.92
    } else {
        1.055 * x.powf(1.0 / 2.4) - 0.055
    }
}

/// sRGB from linear for the search: a table, linearly interpolated (within 1e-4 of the curve).
struct Srgb(Vec<f32>);

impl Srgb {
    const N: usize = 16384;
    fn new() -> Srgb {
        Srgb((0..=Self::N).map(|i| to_srgb(i as f32 / Self::N as f32)).collect())
    }
    #[inline]
    fn get(&self, x: f32) -> f32 {
        let t = x.clamp(0.0, 1.0) * Self::N as f32;
        let i = (t as usize).min(Self::N - 1);
        let f = t - i as f32;
        self.0[i] + (self.0[i + 1] - self.0[i]) * f
    }
}

/// Mean of `f` over the indices, across threads.
fn mean_of(on: &[usize], f: &(dyn Fn(usize) -> f64 + Sync)) -> f32 {
    let sum = crate::par::reduce(on.len(), 4096, |a, b| on[a..b].iter().map(|&k| f(k)).sum::<f64>(), |x, y| x + y, 0.0);
    (sum / on.len() as f64) as f32
}

fn sat(c: [f32; 3]) -> f32 {
    let mx = c[0].max(c[1]).max(c[2]);
    let mn = c[0].min(c[1]).min(c[2]);
    if mx < 1e-4 {
        0.0
    } else {
        (mx - mn) / mx
    }
}

fn luma(c: [f32; 3]) -> f32 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}

/// Linear colour with its brightness pushed away from (k > 1) or toward (k < 1) the geometric mean `yg`.
fn contrast(lin: [f32; 3], k: f32, yg: f32) -> [f32; 3] {
    let y = luma(lin);
    if y <= 1e-6 {
        return lin;
    }
    let f = (y / yg).powf(k - 1.0);
    lin.map(|v| (v * f).min(1.0))
}

/// One change to the colours, as solved on the grid. All work in linear light. Contrast and
/// saturation are followed by a per-channel scale that keeps the grid's linear means, so they hardly
/// move the mean colour and the turns between targets settle quickly.
enum Op {
    Contrast(f32, f32, [f32; 3]),
    Scale([f32; 3]),
    Sat(f32, [f32; 3]),
    /// Brightness rank (the material's own brightness distribution, LUM_BINS + 1 cumulative shares)
    /// to a picture's colour at that rank.
    Palette(Arc<Vec<f32>>, Arc<Vec<[f32; 3]>>),
}

fn scale3(l: [f32; 3], s: [f32; 3]) -> [f32; 3] {
    [(l[0] * s[0]).min(1.0), (l[1] * s[1]).min(1.0), (l[2] * s[2]).min(1.0)]
}

impl Op {
    fn apply(&self, l: [f32; 3]) -> [f32; 3] {
        match *self {
            Op::Contrast(k, yg, s) => scale3(contrast(l, k, yg), s),
            Op::Scale(s) => scale3(l, s),
            Op::Sat(t, s) => scale3(saturate_lin(l, t), s),
            Op::Palette(ref cdf, ref pal) => {
                let x = (lum(l.map(to_srgb)) / 255.001 * LUM_BINS as f32).clamp(0.0, LUM_BINS as f32 - 1e-3);
                let (b, f) = (x as usize, x.fract());
                let q = cdf[b] + (cdf[b + 1] - cdf[b]) * f;
                let p = (q * PALETTE as f32 - 0.5).clamp(0.0, (PALETTE - 1) as f32);
                let (i, g) = (p as usize, p.fract());
                let (a, c) = (pal[i], pal[(i + 1).min(PALETTE - 1)]);
                [0, 1, 2].map(|ch| a[ch] + (c[ch] - a[ch]) * g)
            }
        }
    }
}

/// Mean of each channel of `f(i)` over 0..n.
fn mean3(n: usize, f: &(dyn Fn(usize) -> [f32; 3] + Sync)) -> [f32; 3] {
    let s = crate::par::reduce(
        n,
        8192,
        |a, b| {
            (a..b).fold([0.0f64; 3], |x, i| {
                let c = f(i);
                [x[0] + c[0] as f64, x[1] + c[1] as f64, x[2] + c[2] as f64]
            })
        },
        |x, y| [x[0] + y[0], x[1] + y[1], x[2] + y[2]],
        [0.0; 3],
    );
    s.map(|x| (x / n.max(1) as f64) as f32)
}

/// The per-channel scale that brings `after`'s linear means back to `before`'s.
fn keep(before: [f32; 3], after: [f32; 3]) -> [f32; 3] {
    [0, 1, 2].map(|c| if after[c] > 1e-6 { before[c] / after[c] } else { 1.0 })
}

/// A linear colour moved toward its grey (t < 1) or away from it (t > 1), its luminance kept.
fn saturate_lin(l: [f32; 3], t: f32) -> [f32; 3] {
    let y = luma(l);
    l.map(|x| (y + (x - y) * t).clamp(0.0, 1.0))
}

/// The value of `x` in lo..hi (assumed increasing in x) whose measure is closest to `target`.
fn solve(lo: f32, hi: f32, target: f32, measure: &dyn Fn(f32) -> f32) -> f32 {
    bisect(lo, hi, 24, target, measure)
}

/// The same, trying the narrow range near..near2 first (with fewer steps) when it holds the target.
fn solve_near(near: (f32, f32), lo: f32, hi: f32, target: f32, measure: &dyn Fn(f32) -> f32) -> f32 {
    if measure(near.0) <= target && measure(near.1) >= target {
        bisect(near.0, near.1, 16, target, measure)
    } else {
        bisect(lo, hi, 24, target, measure)
    }
}

fn bisect(lo: f32, hi: f32, steps: usize, target: f32, measure: &dyn Fn(f32) -> f32) -> f32 {
    let (mut a, mut b) = (lo, hi);
    for _ in 0..steps {
        let m = 0.5 * (a + b);
        if measure(m) < target {
            a = m;
        } else {
            b = m;
        }
    }
    let (fa, fb) = ((measure(a) - target).abs(), (measure(b) - target).abs());
    if fa <= fb {
        a
    } else {
        b
    }
}

fn p99(mut v: Vec<f32>) -> f32 {
    if v.is_empty() {
        return 0.0;
    }
    let k = ((v.len() as f32 * 0.99) as usize).min(v.len() - 1);
    *v.select_nth_unstable_by(k, f32::total_cmp).1
}

/// A reference picture given to fit(): its measurement, the name to report it by, how many metres it
/// shows across (if said) and the material's tile in metres.
pub struct Like {
    pub pic: Arc<Picture>,
    pub name: String,
    pub width: Option<f32>,
    pub tile: f32,
}

fn size_text(m: f32) -> String {
    if m < 0.01 {
        format!("{:.1} mm", m * 1000.0)
    } else if m < 1.0 {
        format!("{:.0} cm", m * 100.0)
    } else {
        format!("{m:.1} m")
    }
}

/// Compare the material's feature size with the picture's.
fn features(m: &Material, n: usize, like: &Like) -> String {
    let plane: Vec<f32> = m.color.iter().map(|&c| lum(c)).collect();
    let mine = feature_size(&plane, n, n, true);
    let (Some(width), Some(pf)) = (like.width, like.pic.feature) else {
        return match (like.width, like.pic.feature) {
            (None, _) => "features: give width= (metres the picture shows across) to compare feature sizes".into(),
            _ => "features: the picture's are larger than a quarter of it, too large to compare".into(),
        };
    };
    let theirs = pf * width;
    let Some(mf) = mine else {
        return format!("features: picture about {}, this material's larger than a quarter of its tile ({}): make them smaller", size_text(theirs), size_text(like.tile));
    };
    let mine = mf * like.tile;
    let r = theirs / mine;
    if (0.8..=1.25).contains(&r) {
        format!("features match: picture about {}, this about {}", size_text(theirs), size_text(mine))
    } else {
        format!("features: picture about {}, this about {}: make them about {r:.2}x as large (the recipe's size or scale)", size_text(theirs), size_text(mine))
    }
}

/// Fit `m` (an n x n material). Returns the fitted material and one line saying what changed.
pub fn fit(m: &Material, n: usize, t: Targets, like: Option<&Like>) -> Result<(Material, String), String> {
    if t.color.is_some() && t.brightness.is_some() {
        return Err("give color or brightness, not both (a colour already sets the brightness)".into());
    }
    if let Some(r) = t.rough {
        if !(0.0..=1.0).contains(&r) {
            return Err(format!("rough={r} is outside 0..1"));
        }
    }
    if let Some(sp) = t.spread {
        if !(0.0..=255.0).contains(&sp) {
            return Err(format!("spread={sp} is outside 0..255 (it is p90 - p10 of the sRGB brightness)"));
        }
    }
    if let Some(s) = t.saturation {
        if !(0.0..=1.0).contains(&s) {
            return Err(format!("saturation={s} is outside 0..1 (it is the top 1% of (max - min) / max)"));
        }
    }
    // The pixels the checks read: the grid, where the material is still mostly its base kind.
    let g = Grid::new(n);
    let on: Vec<usize> = (0..g.len()).map(|s| g.idx(s)).filter(|&k| m.base_share.as_ref().is_none_or(|b| b[k] >= 0.5)).collect();
    if on.is_empty() {
        return Err("layers cover all of this material, so there is nothing of it left to fit; fit it before layering".into());
    }
    let cnt = on.len() as f64;
    let mean_r = |o: f32| mean_of(&on, &|k| (m.rough[k] + o).clamp(0.0, 1.0) as f64);
    let l0 = mean_of(&on, &|k| lum(m.color[k]) as f64);
    let r0 = mean_r(0.0);
    let s0 = p99(on.iter().map(|&k| sat(m.color[k])).collect());

    // With no targets, move whatever is outside the kind's band just inside it.
    let mut t = t;
    let auto = t.brightness.is_none() && t.rough.is_none() && t.color.is_none() && t.saturation.is_none() && t.spread.is_none() && t.palette.is_none();
    if auto {
        let Some(((rlo, rhi), (llo, lhi), _, smax)) = kind_band(&m.kind) else {
            return Err(if m.kind.is_empty() {
                "with no targets, fit() uses the material's kind, and this one has none: give a target (brightness=, rough=, color=, saturation=) or set kind".to_string()
            } else {
                format!("kind \"{}\" has no bands, so give a target (brightness=, rough=, color=, saturation=)", m.kind)
            });
        };
        let inside = |v: f32, lo: f32, hi: f32| {
            let w = (hi - lo) * 0.1;
            if v < lo {
                Some(lo + w)
            } else if v > hi {
                Some(hi - w)
            } else {
                None
            }
        };
        t.brightness = inside(l0, llo, lhi);
        t.rough = inside(r0, rlo, rhi);
        t.saturation = (s0 > smax).then_some((smax - 0.05).max(0.0));
        if t.brightness.is_none() && t.rough.is_none() && t.saturation.is_none() {
            return Ok((m.clone(), format!("fit: {} already in its bands (brightness {l0:.0}, roughness {r0:.2}, saturation {s0:.2}); nothing changed", m.kind)));
        }
    }

    let mut said = Vec::new();
    let tm = std::time::Instant::now();
    let timing = std::env::var("PATINA_TIMING").is_ok();
    let lut = Srgb::new();
    // The grid's colours in linear light, worked on in turns; `ops` records each change for the
    // whole image. `srgb(c)` is how the checks will see a colour.
    let mut grid: Vec<[f32; 3]> = crate::par::map(on.len(), |i| m.color[on[i]].map(to_lin));
    let srgb = |c: [f32; 3]| c.map(|v| lut.get(v));
    let mut ops: Vec<Op> = Vec::new();
    let pos: Vec<usize> = (0..on.len()).collect();
    let ng = grid.len();
    let sp0 = spread_par(ng, &|i| lum(m.color[on[i]]));
    let mean_target = t.color.is_some() || t.brightness.is_some();
    let n_colour = [t.spread.is_some(), mean_target, t.saturation.is_some(), t.palette.is_some()].iter().filter(|&&b| b).count();
    let rounds = if n_colour > 1 { 8 } else { 1 };
    let satq = |n: usize, f: &(dyn Fn(usize) -> f32 + Sync)| quantiles(n, 0.0, 1.0001, &[0.99], f)[0];
    // Colours from a picture: each pixel takes the picture's colour at its own brightness rank.
    if let Some(pal) = &t.palette {
        let mut cdf = vec![0.0f32; LUM_BINS + 1];
        for c in &grid {
            cdf[((lum(srgb(*c)) / 255.001 * LUM_BINS as f32) as usize).min(LUM_BINS - 1) + 1] += 1.0;
        }
        for b in 1..=LUM_BINS {
            cdf[b] += cdf[b - 1];
        }
        let total = cdf[LUM_BINS].max(1.0);
        let op = Op::Palette(Arc::new(cdf.iter().map(|&c| c / total).collect()), pal.clone());
        grid = crate::par::map(ng, |i| op.apply(grid[i]));
        ops.push(op);
    }
    // A colour target far less colourful than the material: first take the material's colourfulness
    // down to it, toward each pixel's own grey (grey stays grey, red brick turns less red). Left to the
    // per-channel scale alone, a red material brought to a beige mean turns its greys blue-green.
    if let Some(target) = t.color {
        let chroma = |c: [f32; 3]| {
            let y = luma(c);
            ((c[0] - y).powi(2) + (c[1] - y).powi(2) + (c[2] - y).powi(2)).sqrt()
        };
        let (have, want) = (chroma(mean3(ng, &|i| grid[i])), chroma(target.map(to_lin)));
        if have > 1e-4 && want < have {
            let op = Op::Sat(want / have, [1.0; 3]);
            grid = crate::par::map(ng, |i| op.apply(grid[i]));
            ops.push(op);
        }
    }
    let met = |g: &[[f32; 3]]| {
        let sp = t.spread.is_none_or(|w| (spread_par(ng, &|i| lum(srgb(g[i]))) - w).abs() <= 0.75);
        let sa = t.saturation.is_none_or(|w| (satq(ng, &|i| sat(srgb(g[i]))) - w).abs() <= 0.005);
        let me = match (t.color, t.brightness) {
            (Some(c), _) => (0..3).all(|ch| (mean_of(&pos, &|i| lut.get(g[i][ch]) as f64) - c[ch]).abs() * 255.0 <= 0.5),
            (None, Some(b)) => (mean_of(&pos, &|i| lum(srgb(g[i])) as f64) - b).abs() <= 0.5,
            _ => true,
        };
        sp && sa && me
    };
    // Mean colour or brightness: scale in linear light.
    let mean_step = |grid: &mut Vec<[f32; 3]>, ops: &mut Vec<Op>| {
        let op = if let Some(target) = t.color {
            let mut sc = [1.0f32; 3];
            for (ch, s) in sc.iter_mut().enumerate() {
                let mean_c = |x: f32| mean_of(&pos, &|i| lut.get(grid[i][ch] * x) as f64) * 255.0;
                *s = 2f32.powf(solve_near((-0.25, 0.25), -8.0, 8.0, target[ch] * 255.0, &|e| mean_c(2f32.powf(e))));
            }
            Op::Scale(sc)
        } else if let Some(want) = t.brightness {
            let e = solve_near((-0.25, 0.25), -8.0, 8.0, want, &|e| {
                let x = 2f32.powf(e);
                mean_of(&pos, &|i| lum(grid[i].map(|v| lut.get(v * x))) as f64)
            });
            Op::Scale([2f32.powf(e); 3])
        } else {
            return;
        };
        *grid = crate::par::map(ng, |i| op.apply(grid[i]));
        ops.push(op);
    };
    // First the mean, so contrast and saturation are set at the brightness they will end at.
    if n_colour > 1 {
        mean_step(&mut grid, &mut ops);
    }
    // Each round aims the spread and saturation steps past their targets by what the colour step
    // undid last time, so the turns settle in two or three rounds instead of creeping up.
    let (mut aim_sp, mut aim_sa) = (t.spread, t.saturation);
    for round in 0..rounds {
        if round > 0 {
            if met(&grid) {
                break;
            }
            if let (Some(a), Some(w)) = (aim_sp.as_mut(), t.spread) {
                *a = (*a + w - spread_par(ng, &|i| lum(srgb(grid[i])))).clamp(0.0, 255.0);
            }
            if let (Some(a), Some(w)) = (aim_sa.as_mut(), t.saturation) {
                *a = (*a + w - satq(ng, &|i| sat(srgb(grid[i])))).clamp(0.0, 1.0);
            }
        }
        let mut step = |op: Op, grid: &mut Vec<[f32; 3]>| {
            *grid = crate::par::map(ng, |i| op.apply(grid[i]));
            ops.push(op);
        };
        // With a mean colour to hold, contrast and saturation keep the channel means (the mean step
        // would undo any change to them anyway); alone, they may move them.
        let before = mean3(ng, &|i| grid[i]);
        let keep = |after: &dyn Fn() -> [f32; 3]| if mean_target { keep(before, after()) } else { [1.0; 3] };
        if let Some(want) = aim_sp {
            let yg = (crate::par::reduce(ng, 8192, |a, b| grid[a..b].iter().map(|c| (luma(*c).max(1e-4) as f64).ln()).sum::<f64>(), |x, y| x + y, 0.0) / ng as f64).exp() as f32;
            let op = |k: f32| Op::Contrast(k, yg, keep(&|| mean3(ng, &|i| contrast(grid[i], k, yg))));
            let near = if round > 0 { (0.8, 1.25) } else { (0.0, 6.0) };
            let k = solve_near(near, 0.0, 6.0, want, &|k| {
                let o = op(k);
                spread_par(ng, &|i| lum(srgb(o.apply(grid[i]))))
            });
            step(op(k), &mut grid);
        }
        if let Some(want) = aim_sa {
            let op = |t: f32| Op::Sat(t, keep(&|| mean3(ng, &|i| saturate_lin(grid[i], t))));
            let near = if round > 0 { (0.8, 1.25) } else { (0.0, 4.0) };
            let k_t = solve_near(near, 0.0, 4.0, want, &|t| {
                let o = op(t);
                satq(ng, &|i| sat(srgb(o.apply(grid[i]))))
            });
            step(op(k_t), &mut grid);
        }
        mean_step(&mut grid, &mut ops);
    }
    if timing {
        eprintln!("  fit: solved {} ops in {:.1}ms", ops.len(), tm.elapsed().as_secs_f64() * 1000.0);
    }
    let color: Arc<Vec<[f32; 3]>> = if ops.is_empty() {
        m.color.clone()
    } else {
        Arc::new(crate::par::map(n * n, |k| ops.iter().fold(m.color[k].map(to_lin), |c, op| op.apply(c)).map(to_srgb)))
    };
    if timing {
        eprintln!("  fit: applied in {:.1}ms", tm.elapsed().as_secs_f64() * 1000.0);
    }
    // Say what changed, measured on the finished colours.
    let fin: Vec<[f32; 3]> = on.iter().map(|&k| color[k]).collect();
    if let Some(target) = t.color {
        let got = fin.iter().fold([0.0f64; 3], |a, c| [a[0] + c[0] as f64, a[1] + c[1] as f64, a[2] + c[2] as f64]).map(|x| (x / cnt * 255.0).round() as u8);
        said.push(format!("mean colour #{:02x}{:02x}{:02x} (asked #{:02x}{:02x}{:02x})", got[0], got[1], got[2], (target[0] * 255.0).round() as u8, (target[1] * 255.0).round() as u8, (target[2] * 255.0).round() as u8));
    } else if let Some(want) = t.brightness {
        let got = (fin.iter().map(|&c| lum(c) as f64).sum::<f64>() / cnt) as f32;
        let reach = if (got - want).abs() > 1.0 { format!(" (asked {want:.0}: as far as the colours go)") } else { String::new() };
        said.push(format!("brightness {l0:.0} -> {got:.0}{reach}"));
    }
    if let Some(want) = t.spread {
        let got = spread_of(fin.iter().map(|&c| lum(c)).collect());
        let reach = if (got - want).abs() > 1.5 { format!(" (asked {want:.0}: as far as the colours go)") } else { String::new() };
        said.push(format!("spread {sp0:.0} -> {got:.0}{reach}"));
    }
    if let Some(want) = t.saturation {
        let got = p99(fin.iter().map(|&c| sat(c)).collect());
        let reach = if (got - want).abs() > 0.02 { format!(" (asked {want:.2})") } else { String::new() };
        said.push(format!("saturation {s0:.2} -> {got:.2}{reach}"));
    }
    if let Some(l) = like {
        // What the picture's colours brought along without being asked for.
        if t.spread.is_none() {
            said.push(format!("spread {sp0:.0} -> {:.0} (picture {:.0})", spread_of(fin.iter().map(|&c| lum(c)).collect()), l.pic.spread));
        }
        if t.saturation.is_none() {
            let med = |v: &[[f32; 3]]| quantiles(v.len(), 0.0, 1.0001, &[0.5], &|i| sat(v[i]))[0];
            said.push(format!("median saturation {:.2} -> {:.2} (picture {:.2})", med(&on.iter().map(|&k| m.color[k]).collect::<Vec<_>>()), med(&fin), l.pic.saturation_median));
        }
    }
    let mut rough = m.rough.clone();
    if let Some(want) = t.rough {
        let o = solve(-1.0, 1.0, want, &mean_r);
        rough = Arc::new(crate::par::map(n * n, |k| (m.rough[k] + o).clamp(0.0, 1.0)));
        let got = mean_r(o);
        let reach = if (got - want).abs() > 0.01 { format!(" (asked {want:.2})") } else { String::new() };
        said.push(format!("roughness {r0:.2} -> {got:.2}{reach}"));
    }
    let what = if m.kind.is_empty() { String::new() } else { format!(" {}", m.kind) };
    let why = match like {
        Some(l) => format!(" like {}", l.name),
        None if auto => " into its bands".into(),
        None => String::new(),
    };
    let out = Material { color, rough, ..m.clone() };
    if let Some(l) = like {
        said.push(features(&out, n, l));
    }
    if timing {
        eprintln!("  fit: done in {:.1}ms", tm.elapsed().as_secs_f64() * 1000.0);
    }
    Ok((out, format!("fit{what}{why}: {}", said.join(", "))))
}

#[cfg(test)]
mod tests {
    use crate::eval::Cache;
    use crate::report::{self, Severity};

    fn run(src: &str, cache: &mut Cache) -> (report::Report, Vec<String>) {
        let ev = crate::engine::evaluate(src, 256, 1.0, cache).unwrap_or_else(|e| panic!("{src}: {e}"));
        (report::build(&ev.mat, 256, &ev.layers), ev.fits)
    }

    #[test]
    fn fit_hits_its_targets_as_the_checks_measure_them() {
        let mut c = Cache::default();
        let (r, f) = run("out = stone() | fit(brightness=140, rough=0.6)", &mut c);
        assert!((r.albedo_l.mean - 140.0).abs() < 0.5, "{}", r.albedo_l.mean);
        assert!((r.rough.mean - 0.6).abs() < 0.005, "{}", r.rough.mean);
        assert_eq!(f.len(), 1);
        let (r, _) = run("out = rust() | fit(saturation=0.4)", &mut c);
        assert!((r.sat_p99 - 0.4).abs() < 0.01, "{}", r.sat_p99);
        let (_, f) = run("out = plaster() | fit(color=\"#8a6f55\")", &mut c);
        assert!(f[0].contains("mean colour #8a6f55"), "{f:?}");
        // As far as the colours go: a black material cannot be brightened by scaling, and says so.
        let (_, f) = run("out = material(color=\"#000000\") | fit(brightness=120)", &mut c);
        assert!(f[0].contains("as far as the colours go"), "{f:?}");
    }

    #[test]
    fn fit_with_no_targets_moves_a_material_into_its_kind() {
        let mut c = Cache::default();
        let src = "out = stone(light=\"#f0f0f0\", dark=\"#d0d0d0\", matte=0.2)";
        let (before, _) = run(src, &mut c);
        assert!(before.diags.iter().any(|d| d.code == "kind_albedo") && before.diags.iter().any(|d| d.code == "kind_rough"));
        let (after, f) = run(&format!("{src} | fit()"), &mut c);
        let warned: Vec<_> = after.diags.iter().filter(|d| d.sev >= Severity::Warn).map(|d| d.code).collect();
        assert!(warned.is_empty(), "{warned:?} {f:?}");
        // Already inside: nothing changes, and it says so.
        let (_, f) = run("out = stone() | fit()", &mut c);
        assert!(f[0].contains("nothing changed"), "{f:?}");
        let a = crate::engine::evaluate("out = stone()", 64, 1.0, &mut c).unwrap();
        let b = crate::engine::evaluate("out = stone() | fit()", 64, 1.0, &mut c).unwrap();
        assert_eq!(a.mat.color, b.mat.color);
    }

    #[test]
    fn fit_refuses_what_it_cannot_do() {
        let mut c = Cache::default();
        for (src, says) in [
            ("out = material(color=\"#808080\") | fit()", "has none"),
            ("out = stone() | fit(brightness=100, color=\"#808080\")", "not both"),
            ("out = stone() | fit(rough=1.5)", "outside 0..1"),
            ("out = stone() | layer(moss(), up()) | fit()", "before layers"),
        ] {
            let e = crate::engine::evaluate(src, 64, 1.0, &mut c).err().unwrap_or_else(|| panic!("{src} should fail"));
            assert!(e.contains(says), "{src}: {e}");
        }
    }

    #[test]
    fn a_cached_fit_still_reports_what_it_changed() {
        let mut c = Cache::default();
        let src = "out = stone() | fit(brightness=130)";
        let (_, first) = run(src, &mut c);
        let hits = c.hits;
        let (_, again) = run(src, &mut c);
        assert!(c.hits > hits, "the second run should come from the cache");
        assert_eq!(first, again);
    }

    /// A material's colours written as a PNG picture.
    fn picture_of(src: &str, n: usize, path: &std::path::Path) {
        let ev = crate::engine::evaluate(src, n, 1.0, &mut Cache::default()).unwrap();
        let samples: Vec<f32> = ev.mat.color.iter().flat_map(|c| *c).collect();
        std::fs::write(path, crate::png::encode(n, n, 3, false, &samples, true)).unwrap();
    }

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("patina_fit_test_{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d.join(name)
    }

    #[test]
    fn fit_like_takes_a_pictures_colours() {
        let pic = tmp("rust.png");
        picture_of("out = rust()", 256, &pic);
        let p = super::picture(&pic.to_string_lossy(), None).unwrap();
        let mut c = Cache::default();
        let src = format!("out = stone() | fit(like=\"{}\")", pic.to_string_lossy().replace('\\', "/"));
        let (_, f) = run(&src, &mut c);
        let hex = p.mean.map(|x| (x * 255.0).round() as u8);
        assert!(f[0].contains(&format!("mean colour #{:02x}{:02x}{:02x}", hex[0], hex[1], hex[2])), "{f:?}");
        assert!(f[0].contains("like rust.png"), "{f:?}");
        // Spread and saturation come along with the colours.
        let ev = crate::engine::evaluate(&src, 256, 1.0, &mut c).unwrap();
        let g = crate::report::Grid::new(256);
        let got_sp = super::spread_of((0..g.len()).map(|i| crate::report::lum(ev.mat.color[g.idx(i)])).collect());
        assert!((got_sp - p.spread).abs() < 4.0, "spread {got_sp} vs picture {}", p.spread);
        // Asked for outright, a number wins over the picture's.
        let (_, f) = run(&format!("out = stone() | fit(like=\"{}\", brightness=150)", pic.to_string_lossy().replace('\\', "/")), &mut c);
        assert!(!f[0].contains(&format!("#{:02x}{:02x}{:02x}", hex[0], hex[1], hex[2])), "{f:?}");
    }

    #[test]
    fn fit_like_compares_feature_sizes() {
        let pic = tmp("cells16.png");
        picture_of("out = material(color=ramp(cells(16, seed=3), \"#303030\", \"#d0d0d0\"))", 512, &pic);
        let p = pic.to_string_lossy().replace('\\', "/");
        let mut c = Cache::default();
        let (_, f) = run(&format!("out = material(color=ramp(cells(8), \"#303030\", \"#d0d0d0\")) | fit(like=\"{p}\", width=1)"), &mut c);
        let ratio: f32 = f[0].split("about ").last().and_then(|s| s.split('x').next()).and_then(|s| s.parse().ok()).unwrap_or_else(|| panic!("{f:?}"));
        assert!((0.4..0.65).contains(&ratio), "cells twice as large should be told to halve: {f:?}");
        let (_, f) = run(&format!("out = material(color=ramp(cells(16), \"#303030\", \"#d0d0d0\")) | fit(like=\"{p}\", width=1)"), &mut c);
        assert!(f[0].contains("features match"), "{f:?}");
        let (_, f) = run(&format!("out = material(color=ramp(cells(16), \"#303030\", \"#d0d0d0\")) | fit(like=\"{p}\")"), &mut c);
        assert!(f[0].contains("give width="), "{f:?}");
    }

    #[test]
    fn fit_like_finds_pictures_and_refuses_what_it_cannot_read() {
        let pic = tmp("plain.png");
        picture_of("out = plaster()", 64, &pic);
        let p = pic.to_string_lossy().replace('\\', "/");
        let mut c = Cache::default();
        for (src, says) in [
            ("out = stone() | fit(like=\"no_such_picture.png\")".to_string(), "cannot find the picture"),
            ("out = stone() | fit(width=2)".to_string(), "give it with like="),
            (format!("out = stone() | fit(like=\"{p}\", region=\"0.5,0.5,0.2\")"), "four numbers"),
            (format!("out = stone() | fit(like=\"{p}\", region=\"0.5,0.5,0.4,0.9\")"), "x1 > x0"),
            (format!("out = stone() | fit(like=\"{p}\", width=0)"), "above 0"),
        ] {
            let e = crate::engine::evaluate(&src, 64, 1.0, &mut c).err().unwrap_or_else(|| panic!("{src} should fail"));
            assert!(e.contains(says), "{src}: {e}");
        }
        // A region is measured on its own; a relative path is found beside the script.
        assert!(crate::engine::evaluate(&format!("out = stone() | fit(like=\"{p}\", region=\"0,0,0.5,0.5\")"), 64, 1.0, &mut c).is_ok());
        super::set_base(Some(&pic));
        let r = crate::engine::evaluate("out = stone() | fit(like=\"plain.png\")", 64, 1.0, &mut c);
        super::set_base(None);
        assert!(r.is_ok(), "{:?}", r.err());
    }

    #[test]
    fn a_changed_picture_is_read_again() {
        let pic = tmp("changing.png");
        let p = pic.to_string_lossy().replace('\\', "/");
        let src = format!("out = stone() | fit(like=\"{p}\")");
        let mut c = Cache::default();
        picture_of("out = material(color=\"#806040\")", 64, &pic);
        let (_, a) = run(&src, &mut c);
        picture_of("out = material(color=\"#405080\")", 96, &pic);
        let (_, b) = run(&src, &mut c);
        assert_ne!(a, b, "the second picture must not come from the cache");
        assert!(b[0].contains("#405080"), "{b:?}");
    }

}

