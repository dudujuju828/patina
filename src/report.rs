//! The numbers an agent reads after every run, and the strict checks that refuse impossible materials.

use crate::eval::LayerLog;
use crate::material::Material;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Severity {
    Note,
    Warn,
    Error,
}

pub struct Diag {
    pub sev: Severity,
    pub code: &'static str,
    pub msg: String,
}

pub struct Stats {
    pub p01: f32,
    pub mean: f32,
    pub p99: f32,
}

pub struct Report {
    pub kind: String,
    pub albedo_l: Stats,
    pub sat_p99: f32,
    pub valid_albedo: f32,
    pub rough: Stats,
    pub metal_mean: f32,
    pub metal_partial: f32,
    pub height_range: f32,
    pub seam: f32,
    pub layers: Vec<(String, f32)>,
    pub diags: Vec<Diag>,
}

/// Expected ranges per material kind: (kind, roughness lo..hi, mean albedo luminance lo..hi in sRGB
/// 0..255, metal expected, max saturation). Roughly what scanned material libraries show.
/// Per kind: (name, mean roughness band, mean brightness band in sRGB 0..255, metal, top-1% saturation cap).
/// Measured kinds come from 2,799 CC0 scans (ambientCG and Poly Haven), written by
/// tools/measure_scans.py: the 5th..95th percentile of mean roughness and brightness across a kind's
/// scans and the 90th percentile of its top-1% saturation, so nine in ten real scans pass. See
/// docs/measured_ranges.md.
const KINDS: &[(&str, (f32, f32), (f32, f32), bool, f32)] = &[
    ("stone", (0.40, 0.90), (55.0, 170.0), false, 0.65),    // 167 scans
    ("moss", (0.8, 1.0), (30.0, 150.0), false, 0.85),       // hand-set: 4 scans
    ("bark", (0.50, 1.00), (60.0, 160.0), false, 0.70),     // 39 scans
    ("plaster", (0.50, 1.00), (100.0, 215.0), false, 0.55), // 32 scans
    ("matte", (0.75, 1.0), (30.0, 240.0), false, 1.0),      // generic
    ("wood", (0.35, 0.90), (35.0, 165.0), false, 0.85),     // 232 scans
    ("rust", (0.50, 0.95), (45.0, 125.0), false, 0.95),     // 21 scans
    // Roughness and saturation from 107 scans. Brightness stays physical: every bare metal reflects
    // over half the light (sRGB about 180 up); scans go lower only where dirt and oxide are still
    // marked as metal, and 120 already allows for some.
    ("metal", (0.05, 0.65), (120.0, 255.0), true, 0.65),
    ("polished", (0.0, 0.35), (30.0, 240.0), false, 1.0),   // generic
    ("foliage", (0.45, 0.95), (25.0, 140.0), false, 0.8),   // hand-set: 13 scans
    ("scale", (0.35, 0.85), (20.0, 110.0), false, 0.3),     // hand-set: oxide scale on forged iron
    ("brick", (0.50, 0.95), (65.0, 170.0), false, 0.75),    // 199 scans
    ("concrete", (0.50, 0.95), (60.0, 180.0), false, 0.55), // 144 scans
    ("ground", (0.45, 0.95), (70.0, 190.0), false, 0.75),   // 167 scans (soil, mud, forest floor)
    ("fabric", (0.40, 0.90), (25.0, 215.0), false, 0.95),   // 170 scans (cloth, carpet, leather)
    ("asphalt", (0.50, 0.95), (55.0, 135.0), false, 0.55),  // 93 scans
    ("snow", (0.35, 0.95), (125.0, 240.0), false, 0.35),    // 31 scans
];

/// The spec's lines on kinds: each kind's roughness and mean-brightness band, wrapped to fit.
pub fn kinds_text() -> String {
    let fmt = |x: f32| {
        let s = format!("{x:.2}");
        let s = s.trim_end_matches('0').trim_end_matches('.');
        if s.is_empty() { "0".to_string() } else { s.strip_prefix('0').filter(|t| !t.is_empty()).unwrap_or(s).to_string() }
    };
    let mut out = String::from("  kind enables range checks (roughness, mean brightness 0..255; measured from CC0 scans, see\n  docs/measured_ranges.md):");
    let mut line = out.len() - out.rfind('\n').unwrap_or(0);
    for (k, (rlo, rhi), (llo, lhi), metal, _) in KINDS {
        let item = format!(" {k}{} {}-{} {:.0}-{:.0},", if *metal { " (metallic)" } else { "" }, fmt(*rlo), fmt(*rhi), llo, lhi);
        if line + item.len() > 110 {
            out += "\n ";
            line = 1;
        }
        out += &item;
        line += item.len();
    }
    out.pop();
    out.push('\n');
    out
}

/// A kind's bands: (roughness lo..hi, mean brightness lo..hi in sRGB 0..255, metal, saturation cap).
pub fn kind_band(kind: &str) -> Option<((f32, f32), (f32, f32), bool, f32)> {
    KINDS.iter().find(|k| k.0 == kind).map(|k| (k.1, k.2, k.3, k.4))
}

pub fn known_kinds() -> Vec<&'static str> {
    KINDS.iter().map(|k| k.0).collect()
}

/// Mean and 1st/99th percentiles from a 4096-bin histogram (exact to 1/4096 of the value range), in
/// linear time instead of a sort. With `keep`, only pixels where keep[k] >= 0.5 count.
/// Distribution statistics read a fixed grid of at most 256 x 256 pixels (every `step`-th pixel each
/// way): percentiles and means of a texture barely change, and the check stays fast at any size.
/// (The seam check still reads every border pixel.)
pub(crate) struct Grid {
    n: usize,
    step: usize,
    m: usize,
}

impl Grid {
    pub(crate) fn new(n: usize) -> Grid {
        let step = (n / 256).max(1);
        Grid { n, step, m: n.div_ceil(step) }
    }
    pub(crate) fn len(&self) -> usize {
        self.m * self.m
    }
    pub(crate) fn idx(&self, s: usize) -> usize {
        ((s / self.m) * self.step).min(self.n - 1) * self.n + ((s % self.m) * self.step).min(self.n - 1)
    }
}

fn stats_masked(v: &[f32], keep: Option<&[f32]>) -> (Stats, usize) {
    let n = (v.len() as f64).sqrt() as usize;
    let g = Grid::new(n);
    let on = |k: usize| keep.map_or(true, |m| m[k] >= 0.5);
    let (lo, hi, sum, cnt) = crate::par::reduce(
        g.len(),
        16384,
        |a, b| {
            let mut r = (f32::MAX, f32::MIN, 0.0f64, 0usize);
            for s in a..b {
                let k = g.idx(s);
                if on(k) {
                    let x = v[k];
                    r = (r.0.min(x), r.1.max(x), r.2 + x as f64, r.3 + 1);
                }
            }
            r
        },
        |p, q| (p.0.min(q.0), p.1.max(q.1), p.2 + q.2, p.3 + q.3),
        (f32::MAX, f32::MIN, 0.0, 0),
    );
    if cnt == 0 {
        return (Stats { p01: 0.0, mean: 0.0, p99: 0.0 }, 0);
    }
    let mean = (sum / cnt as f64) as f32;
    if hi - lo < 1e-9 {
        return (Stats { p01: lo, mean, p99: hi }, cnt);
    }
    const BINS: usize = 4096;
    let scale = (BINS - 1) as f32 / (hi - lo);
    let hist = crate::par::reduce(
        g.len(),
        16384,
        |a, b| {
            let mut h = vec![0u32; BINS];
            for s in a..b {
                let k = g.idx(s);
                if on(k) {
                    h[((v[k] - lo) * scale) as usize] += 1;
                }
            }
            h
        },
        |mut p, q| {
            if p.is_empty() {
                return q;
            }
            p.iter_mut().zip(q).for_each(|(a, b)| *a += b);
            p
        },
        Vec::new(),
    );
    let at = |p: f64| {
        let target = ((cnt - 1) as f64 * p) as u64;
        let mut acc = 0u64;
        for (b, &c) in hist.iter().enumerate() {
            acc += c as u64;
            if acc > target {
                return lo + b as f32 / scale;
            }
        }
        hi
    };
    (Stats { p01: at(0.01), mean, p99: at(0.99) }, cnt)
}

fn stats(v: &[f32]) -> Stats {
    stats_masked(v, None).0
}

pub(crate) fn lum(c: [f32; 3]) -> f32 {
    (0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]) * 255.0
}

/// Seam score: the average difference across the tile's wrap-around border, divided by the largest
/// average difference across any ordinary column or row border inside the tile. A seamless texture
/// scores 1.0 or less (its wrap border is just another border); a visible seam scores far above 1.
fn seam_score(f: &[f32], n: usize) -> f32 {
    // col[i]: total |f(i) - f(i+1)| down the whole border after column i; row[j] likewise across rows.
    let (col, row) = crate::par::reduce(
        n,
        (n / 32).max(8),
        |j0, j1| {
            let mut col = vec![0.0f64; n];
            let mut row = vec![0.0f64; n];
            for j in j0..j1 {
                let r = &f[j * n..(j + 1) * n];
                let below = &f[((j + 1) % n) * n..((j + 1) % n + 1) * n];
                let mut rs = 0.0f64;
                for i in 0..n {
                    col[i] += (r[i] - r[(i + 1) % n]).abs() as f64;
                    rs += (r[i] - below[i]).abs() as f64;
                }
                row[j] = rs;
            }
            (col, row)
        },
        |p, q| {
            if p.0.is_empty() {
                return q;
            }
            let col = p.0.iter().zip(&q.0).map(|(a, b)| a + b).collect();
            let row = p.1.iter().zip(&q.1).map(|(a, b)| a + b).collect();
            (col, row)
        },
        (Vec::new(), Vec::new()),
    );
    let score = |b: &[f64]| -> f32 {
        let wrap = b[n - 1];
        let worst_inner = b[..n - 1].iter().cloned().fold(0.0f64, f64::max);
        if worst_inner < 1e-9 {
            if wrap < 1e-9 {
                1.0
            } else {
                99.0
            }
        } else {
            ((wrap / worst_inner) as f32).max(0.0)
        }
    };
    score(&col).max(score(&row))
}

pub fn build(m: &Material, n: usize, layers: &[LayerLog]) -> Report {
    let mut diags = Vec::new();
    let nn = n * n;
    let lums: Vec<f32> = crate::par::map(nn, |k| lum(m.color[k]));
    let albedo_l = stats(&lums);
    let sats_all: Vec<f32> = crate::par::map(nn, |k| {
        let c = m.color[k];
        let mx = c[0].max(c[1]).max(c[2]);
        let mn = c[0].min(c[1]).min(c[2]);
        if mx < 1e-4 {
            0.0
        } else {
            (mx - mn) / mx
        }
    });
    let sat_p99 = stats(&sats_all).p99;
    let rough = stats(&m.rough);
    let g = Grid::new(n);
    let (msum, mpart) = crate::par::reduce(
        g.len(),
        16384,
        |a, b| {
            (a..b).fold((0.0f64, 0usize), |(s, c), i| {
                let x = m.metal[g.idx(i)];
                (s + x as f64, c + usize::from(x > 0.1 && x < 0.9))
            })
        },
        |p, q| (p.0 + q.0, p.1 + q.1),
        (0.0, 0),
    );
    let metal_mean = (msum / g.len() as f64) as f32;
    let metal_partial = mpart as f32 / g.len() as f32;
    let hs = stats(&m.height);
    let height_range = hs.p99 - hs.p01;

    // Non-metal albedo: 98% of 2,606 real non-metal scans keep 90% of their pixels within sRGB 15..245,
    // so outside that is shading painted in (lighting belongs to the renderer); 94% keep within
    // 30..240, and outside that is rare but real (black rubber, leather, white porcelain, snow).
    let (nonmetal, ok, ok_wide) = crate::par::reduce(
        g.len(),
        16384,
        |a, b| {
            let (mut nm, mut ok, mut wide) = (0usize, 0usize, 0usize);
            for i in a..b {
                let k = g.idx(i);
                if m.metal[k] < 0.5 {
                    nm += 1;
                    ok += usize::from((30.0..=240.0).contains(&lums[k]));
                    wide += usize::from((15.0..=245.0).contains(&lums[k]));
                }
            }
            (nm, ok, wide)
        },
        |p, q| (p.0 + q.0, p.1 + q.1, p.2 + q.2),
        (0, 0, 0),
    );
    let valid_albedo = if nonmetal == 0 { 1.0 } else { ok as f32 / nonmetal as f32 };
    let bad = 1.0 - valid_albedo;
    let bad_wide = if nonmetal == 0 { 0.0 } else { 1.0 - ok_wide as f32 / nonmetal as f32 };
    if bad_wide > 0.10 {
        diags.push(Diag {
            sev: Severity::Error,
            code: "albedo_range",
            msg: format!(
                "{:.0}% of non-metal colour is outside sRGB 15..245, which 98% of real scanned materials stay within (shading painted into the colour?); brighten the darkest ramp stop or darken the brightest",
                bad_wide * 100.0
            ),
        });
    } else if bad > 0.10 {
        diags.push(Diag {
            sev: Severity::Warn,
            code: "albedo_range",
            msg: format!(
                "{:.0}% of non-metal colour is outside sRGB 30..240, darker or brighter than 94% of real scanned materials (fine for black rubber, leather, white porcelain or snow)",
                bad * 100.0
            ),
        });
    }

    if metal_partial > 0.25 {
        diags.push(Diag {
            sev: Severity::Error,
            code: "metal_partial",
            msg: format!("{:.0}% of the surface is part-metal (0.1..0.9); real surfaces are metal or not, so use 0 or 1 and blend only at edges", metal_partial * 100.0),
        });
    } else if metal_partial > 0.05 {
        diags.push(Diag {
            sev: Severity::Warn,
            code: "metal_partial",
            msg: format!("{:.0}% of the surface is part-metal; fine at rust edges, wrong over large areas", metal_partial * 100.0),
        });
    }

    if rough.p01 < 0.02 {
        diags.push(Diag { sev: Severity::Warn, code: "rough_zero", msg: "some roughness is ~0 (perfect mirror); almost nothing real is that smooth".into() });
    }

    let seam = seam_score(&lums, n).max(seam_score(&m.height, n)).max(seam_score(&m.rough, n));
    if seam > 3.0 {
        diags.push(Diag { sev: Severity::Error, code: "seam", msg: format!("tile edges don't match (seam score {seam:.1}; 1.0 or less is seamless); a non-repeating pattern such as gradient() was used, so the texture will show lines when it repeats") });
    } else if seam > 1.5 {
        diags.push(Diag { sev: Severity::Warn, code: "seam", msg: format!("tile edges may show a faint line (seam score {seam:.2})") });
    }

    if height_range < 0.02 {
        diags.push(Diag { sev: Severity::Note, code: "flat", msg: "height is nearly flat, so the normal map shows no relief".into() });
    }

    if m.kind.is_empty() {
        diags.push(Diag { sev: Severity::Note, code: "no_kind", msg: format!("no kind given, so no range checks; set kind= to one of {}", known_kinds().join(", ")) });
    } else if let Some(&(_, (rlo, rhi), (llo, lhi), metal, smax)) = KINDS.iter().find(|k| k.0 == m.kind) {
        // Only judge the pixels that are still mostly the base kind (layers such as moss or rust on
        // top are their own kinds).
        let keep = m.base_share.as_deref().map(|v| v.as_slice());
        let (rs, cnt) = stats_masked(&m.rough, keep);
        let share = cnt as f32 / Grid::new(n).len() as f32;
        if share < 0.05 {
            diags.push(Diag {
                sev: Severity::Note,
                code: "kind_hidden",
                msg: format!("layers cover {:.0}% of the {}, so its range checks were skipped", (1.0 - share) * 100.0, m.kind),
            });
        } else {
            let r = rs.mean;
            let l = stats_masked(&lums, keep).0.mean;
            let mm = stats_masked(&m.metal, keep).0.mean;
            let sp = stats_masked(&sats_all, keep).0.p99;
            let scope = if share < 0.999 { format!(" (checked on the {:.0}% not covered by layers)", share * 100.0) } else { String::new() };
            if r < rlo || r > rhi {
                diags.push(Diag { sev: Severity::Warn, code: "kind_rough", msg: format!("{} usually has roughness {rlo:.2}..{rhi:.2}; this averages {r:.2}{scope}; `| fit()` moves it inside, or fit(rough={:.2})", m.kind, r.clamp(rlo + (rhi - rlo) * 0.1, rhi - (rhi - rlo) * 0.1)) });
            }
            if l < llo || l > lhi {
                diags.push(Diag {
                    sev: Severity::Warn,
                    code: "kind_albedo",
                    msg: format!("{} usually has mean brightness {llo:.0}..{lhi:.0} (sRGB); this is {l:.0}{scope}; `| fit()` moves it inside, or fit(brightness={:.0})", m.kind, l.clamp(llo + (lhi - llo) * 0.1, lhi - (lhi - llo) * 0.1)),
                });
            }
            if metal && mm < 0.8 {
                diags.push(Diag { sev: Severity::Warn, code: "kind_metal", msg: format!("{} should be metal (metal=1); this averages {mm:.2}{scope}", m.kind) });
            }
            if !metal && mm > 0.2 {
                diags.push(Diag { sev: Severity::Warn, code: "kind_metal", msg: format!("{} is not a metal, but metal averages {mm:.2}{scope}", m.kind) });
            }
            if sp > smax {
                diags.push(Diag {
                    sev: Severity::Warn,
                    code: "kind_saturation",
                    msg: format!("{} is rarely this saturated (top 1% saturation {sp:.2}, usual max {smax:.2}){scope}; `| fit()` tones it down, or fit(saturation={:.2})", m.kind, (smax - 0.05).max(0.0)),
                });
            }
        }
    } else {
        diags.push(Diag {
            sev: Severity::Note,
            code: "unknown_kind",
            msg: format!("kind \"{}\" has no range checks yet{}", m.kind, crate::eval::suggest(&m.kind, known_kinds().into_iter())),
        });
    }

    diags.sort_by(|a, b| b.sev.cmp(&a.sev));
    Report {
        kind: m.kind.clone(),
        albedo_l,
        sat_p99,
        valid_albedo,
        rough,
        metal_mean,
        metal_partial,
        height_range,
        seam,
        layers: layers.iter().map(|l| (l.kind.clone(), l.coverage)).collect(),
        diags,
    }
}

impl Report {
    pub fn has_errors(&self) -> bool {
        self.diags.iter().any(|d| d.sev == Severity::Error)
    }

    pub fn text(&self) -> String {
        let kind = if self.kind.is_empty() { "-".to_string() } else { self.kind.clone() };
        let mut s = format!("kind={kind}\n");
        s += &format!(
            "- color: L {:.0}..{:.0} mean {:.0} (sRGB)  sat<={:.2}  valid {:.1}%\n",
            self.albedo_l.p01,
            self.albedo_l.p99,
            self.albedo_l.mean,
            self.sat_p99,
            self.valid_albedo * 100.0
        );
        s += &format!("- rough: {:.2}..{:.2} mean {:.2}\n", self.rough.p01, self.rough.p99, self.rough.mean);
        s += &format!("- metal: mean {:.2}  part-metal {:.1}%\n", self.metal_mean, self.metal_partial * 100.0);
        s += &format!("- height: range {:.2}\n", self.height_range);
        s += &format!("- tiling: seam {:.2} (<=1.0 seamless)\n", self.seam);
        for (k, c) in &self.layers {
            s += &format!("- layer {k}: covers {:.1}%\n", c * 100.0);
        }
        for d in &self.diags {
            let tag = match d.sev {
                Severity::Error => "ERROR",
                Severity::Warn => "WARN",
                Severity::Note => "NOTE",
            };
            s += &format!("{tag} [{}] {}\n", d.code, d.msg);
        }
        s
    }

    pub fn json(&self, extra: &str) -> String {
        let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
        let st = |s: &Stats| format!("{{\"p01\":{:.4},\"mean\":{:.4},\"p99\":{:.4}}}", s.p01, s.mean, s.p99);
        let layers: Vec<String> = self.layers.iter().map(|(k, c)| format!("{{\"kind\":\"{}\",\"coverage\":{:.4}}}", esc(k), c)).collect();
        let diags: Vec<String> = self
            .diags
            .iter()
            .map(|d| {
                let sev = match d.sev {
                    Severity::Error => "error",
                    Severity::Warn => "warn",
                    Severity::Note => "note",
                };
                format!("{{\"severity\":\"{sev}\",\"code\":\"{}\",\"message\":\"{}\"}}", d.code, esc(&d.msg))
            })
            .collect();
        format!(
            "{{{extra}\"kind\":\"{}\",\"albedo_luminance\":{},\"saturation_p99\":{:.4},\"albedo_valid\":{:.4},\"roughness\":{},\"metal_mean\":{:.4},\"metal_partial\":{:.4},\"height_range\":{:.4},\"seam\":{:.4},\"layers\":[{}],\"diagnostics\":[{}]}}",
            esc(&self.kind),
            st(&self.albedo_l),
            self.sat_p99,
            self.valid_albedo,
            st(&self.rough),
            self.metal_mean,
            self.metal_partial,
            self.height_range,
            self.seam,
            layers.join(","),
            diags.join(",")
        )
    }
}
