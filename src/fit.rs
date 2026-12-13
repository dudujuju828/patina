//! fit(): set a material's statistics to stated values instead of guessing ramp stops and offsets.
//!
//! Each target is reached by one adjustment that moves its statistic monotonically, solved by
//! bisection on the same pixels the checks read (the 256 x 256 grid, only where the material is still
//! its base kind), so the check that follows agrees with the fit:
//!
//! - brightness (mean sRGB 0..255): scale the colour in linear light (hue and saturation kept);
//! - color ("#hex", the mean colour): the same, per channel;
//! - saturation (top-1% saturation): move each pixel toward or away from its own grey, brightness kept;
//! - rough (mean roughness): add one offset, keeping the pattern's spread.
//!
//! With no targets, the material's kind decides: whatever is outside the kind's band moves just inside
//! it, and the rest is left alone.

use crate::material::Material;
use crate::report::{kind_band, lum, Grid};
use std::sync::Arc;

#[derive(Default, Clone, Copy)]
pub struct Targets {
    pub brightness: Option<f32>,
    pub rough: Option<f32>,
    pub color: Option<[f32; 3]>,
    pub saturation: Option<f32>,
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

/// Move a colour toward its grey (t < 1) or away from it (t > 1), keeping its brightness where it can.
fn saturate(c: [f32; 3], t: f32) -> [f32; 3] {
    let y = (0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]).clamp(0.0, 1.0);
    c.map(|x| (y + (x - y) * t).clamp(0.0, 1.0))
}

/// The value of `x` in lo..hi (assumed increasing in x) whose measure is closest to `target`.
fn solve(lo: f32, hi: f32, target: f32, measure: &dyn Fn(f32) -> f32) -> f32 {
    let (mut a, mut b) = (lo, hi);
    for _ in 0..32 {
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

/// Fit `m` (an n x n material). Returns the fitted material and one line saying what changed.
pub fn fit(m: &Material, n: usize, t: Targets) -> Result<(Material, String), String> {
    if t.color.is_some() && t.brightness.is_some() {
        return Err("give color or brightness, not both (a colour already sets the brightness)".into());
    }
    if let Some(r) = t.rough {
        if !(0.0..=1.0).contains(&r) {
            return Err(format!("rough={r} is outside 0..1"));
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
    let auto = t.brightness.is_none() && t.rough.is_none() && t.color.is_none() && t.saturation.is_none();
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

    let mut color: Arc<Vec<[f32; 3]>> = m.color.clone();
    let mut said = Vec::new();
    let lut = Srgb::new();
    // The grid's colours in linear light, by position in `on`.
    let lin: Vec<[f32; 3]> = on.iter().map(|&k| m.color[k].map(to_lin)).collect();
    let pos: Vec<usize> = (0..on.len()).collect();
    // Colour or brightness: scale in linear light, per channel for a colour.
    if let Some(target) = t.color {
        let mut s = [1.0f32; 3];
        for (ch, sc) in s.iter_mut().enumerate() {
            let want = target[ch] * 255.0;
            let mean_c = |x: f32| mean_of(&pos, &|i| lut.get(lin[i][ch] * x) as f64) * 255.0;
            *sc = 2f32.powf(solve(-8.0, 8.0, want, &|e| mean_c(2f32.powf(e))));
        }
        let lin: Vec<[f32; 3]> = crate::par::map(n * n, |k| {
            let c = m.color[k];
            [to_srgb(to_lin(c[0]) * s[0]), to_srgb(to_lin(c[1]) * s[1]), to_srgb(to_lin(c[2]) * s[2])]
        });
        color = Arc::new(lin);
        let got = on.iter().fold([0.0f64; 3], |a, &k| [a[0] + color[k][0] as f64, a[1] + color[k][1] as f64, a[2] + color[k][2] as f64]).map(|x| (x / cnt * 255.0).round() as u8);
        said.push(format!("mean colour #{:02x}{:02x}{:02x} (asked #{:02x}{:02x}{:02x})", got[0], got[1], got[2], (target[0] * 255.0).round() as u8, (target[1] * 255.0).round() as u8, (target[2] * 255.0).round() as u8));
    } else if let Some(want) = t.brightness {
        let e = solve(-8.0, 8.0, want, &|e| {
            let x = 2f32.powf(e);
            mean_of(&pos, &|i| lum(lin[i].map(|v| lut.get(v * x))) as f64)
        });
        let x = 2f32.powf(e);
        color = Arc::new(crate::par::map(n * n, |k| m.color[k].map(|v| to_srgb(to_lin(v) * x))));
        let got = (on.iter().map(|&k| lum(color[k]) as f64).sum::<f64>() / cnt) as f32;
        let reach = if (got - want).abs() > 1.0 { format!(" (asked {want:.0}: as far as the colours go)") } else { String::new() };
        said.push(format!("brightness {l0:.0} -> {got:.0}{reach}"));
    }
    // Saturation: toward or away from each pixel's grey.
    if let Some(want) = t.saturation {
        let base = color.clone();
        let cur = p99(on.iter().map(|&k| sat(base[k])).collect());
        let k_t = solve(0.0, 4.0, want, &|x| p99(on.iter().map(|&k| sat(saturate(base[k], x))).collect()));
        color = Arc::new(crate::par::map(n * n, |k| saturate(base[k], k_t)));
        let got = p99(on.iter().map(|&k| sat(color[k])).collect());
        let reach = if (got - want).abs() > 0.02 { format!(" (asked {want:.2})") } else { String::new() };
        said.push(format!("saturation {cur:.2} -> {got:.2}{reach}"));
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
    let why = if auto { " into its bands" } else { "" };
    Ok((Material { color, rough, ..m.clone() }, format!("fit{what}{why}: {}", said.join(", "))))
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
}
