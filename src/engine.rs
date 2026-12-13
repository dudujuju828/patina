//! The pipeline shared by the command line, `patina watch` and `patina serve`: evaluate a script,
//! check the result, optionally write maps and a preview, and describe the outcome as text or JSON.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use crate::eval::{self, Cache, Ctx, LayerLog, Value};
use crate::material::{self, Material};
use crate::parser::Stmt;
use crate::report::{self, Report};
use crate::{lexer, par, parser, png, render};

pub const PRELUDE: &str = include_str!("prelude.pat");
const SPEC: &str = include_str!("spec.txt");

/// The language on one screen, with the kinds' ranges written from the table the checks use.
pub fn spec() -> String {
    SPEC.replace("{kinds}\n", &crate::report::kinds_text())
}

pub struct Evaluated {
    pub mat: Arc<Material>,
    pub name: String,
    pub layers: Vec<LayerLog>,
    /// What each fit() call changed.
    pub fits: Vec<String>,
    pub profile: Vec<(String, usize, f64)>,
    pub parse_ms: f64,
    pub eval_ms: f64,
    pub notes: Vec<String>,
    /// Metres one texture covers (the script may set `tile`).
    pub tile: f32,
    /// The output layered by surface words, if it uses them (`mat` is then its flat stand-in).
    pub tree: Option<Arc<crate::surface::MatNode>>,
    /// How `apply` projects patterns: "world" or "pieces" (each piece in its own frame).
    pub project: String,
}

fn prelude() -> Result<&'static [Stmt], String> {
    static P: OnceLock<Result<Vec<Stmt>, String>> = OnceLock::new();
    P.get_or_init(|| parser::Parser::new(lexer::lex(PRELUDE).map_err(|e| format!("prelude: {e}"))?).program().map_err(|e| format!("prelude: {e}")))
        .as_ref()
        .map(|v| v.as_slice())
        .map_err(|e| e.clone())
}

/// Parse and evaluate a script (after the prelude). `cache` carries results between runs; it is handed
/// back whatever happens.
pub fn evaluate(src: &str, size: usize, tile: f32, cache: &mut Cache) -> Result<Evaluated, String> {
    let mut ctx = Ctx::with_cache(size, tile, std::mem::take(cache));
    let r = evaluate_in(&mut ctx, src, size);
    *cache = std::mem::take(&mut ctx.cache);
    r
}

fn evaluate_in(ctx: &mut Ctx, src: &str, size: usize) -> Result<Evaluated, String> {
    let t0 = Instant::now();
    let prelude = prelude()?;
    let prog = parser::Parser::new(lexer::lex(src)?).program()?;
    let parse_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let t1 = Instant::now();
    ctx.run(prelude, false)?;
    ctx.layers.clear();
    ctx.fits.clear();
    ctx.run(&prog, true)?;
    let name = if ctx.globals.contains_key("out") { "out".to_string() } else { ctx.last.clone().ok_or("the script assigns nothing; end with `out = some_material`")? };
    let mut notes = Vec::new();
    let mut tree = None;
    let mat = match ctx.get(&name).cloned() {
        Some(Value::Mat(m)) => m,
        Some(Value::SMat(t)) => {
            let mut words = Vec::new();
            t.words(&mut words);
            let names: Vec<&str> = words.iter().map(|w| w.name()).collect();
            notes.push(format!(
                "uses surface words ({}): without a model they read as 0 (piece as 0.5), so layers they place don't show here; `patina apply` puts them on the real surface and reports their coverage per part",
                names.join(", ")
            ));
            let m = ctx.flatten(&t)?;
            tree = Some(t);
            m
        }
        Some(Value::Mask(_)) => return Err(format!("'{name}' is a surface mask; the output must be a material (use the mask in layer(base, top, mask))")),
        Some(Value::Color(c)) => {
            notes.push(format!("'{name}' is a colour, so it was wrapped as material(color={name}) with default roughness 0.5"));
            Arc::new(Material {
                color: c,
                rough: Arc::new(vec![0.5; size * size]),
                metal: Arc::new(vec![0.0; size * size]),
                height: Arc::new(vec![0.5; size * size]),
                normal_strength: 1.0,
                kind: String::new(),
                base_share: None,
            })
        }
        Some(Value::Field(f)) => {
            notes.push(format!("'{name}' is a field, so it was shown as a grey material (colour and height = {name})"));
            Arc::new(Material {
                color: Arc::new(f.iter().map(|&x| [x; 3]).collect()),
                rough: Arc::new(vec![0.5; size * size]),
                metal: Arc::new(vec![0.0; size * size]),
                height: f,
                normal_strength: 1.0,
                kind: String::new(),
                base_share: None,
            })
        }
        Some(other) => return Err(format!("'{name}' is a {}, but the output must be a material", other.type_name())),
        None => return Err(format!("'{name}' was never assigned")),
    };
    Ok(Evaluated {
        mat,
        name,
        layers: std::mem::take(&mut ctx.layers),
        fits: std::mem::take(&mut ctx.fits),
        profile: std::mem::take(&mut ctx.profile),
        parse_ms,
        eval_ms: t1.elapsed().as_secs_f64() * 1000.0,
        notes,
        tile: match ctx.get("tile") {
            Some(Value::Num(t)) if *t > 0.0 => *t,
            _ => 1.0,
        },
        tree,
        project: match ctx.get("project") {
            None => "world".to_string(),
            Some(Value::Str(s)) if s == "world" || s == "pieces" => s.clone(),
            Some(v) => {
                let shown = if let Value::Str(s) = v { format!("\"{s}\"") } else { format!("a {}", v.type_name()) };
                return Err(format!("project must be \"world\" (patterns fixed in world space) or \"pieces\" (each separate piece gets its own frame, long side along the pattern's x, e.g. wood grain along each board); got {shown}"));
            }
        },
    })
}

/// Fingerprint of the finished maps (colour, roughness, metal, height, quantised to 16 bits), so an agent
/// can tell whether an edit changed the result at all. The same on every machine and thread count.
pub fn output_hash(m: &Material) -> u64 {
    let nn = m.rough.len();
    let q = |x: f32| (x.clamp(0.0, 1.0) * 65535.0 + 0.5) as u64;
    par::reduce(
        nn,
        16384,
        |a, b| {
            let mut h = eval::mix(a as u64, b as u64);
            for k in a..b {
                let c = m.color[k];
                h = eval::mix(h, q(c[0]) | q(c[1]) << 16 | q(c[2]) << 32);
                h = eval::mix(h, q(m.rough[k]) | q(m.metal[k]) << 16 | q(m.height[k]) << 32);
            }
            h
        },
        eval::mix,
        0x5041_5449_4e41,
    )
}

pub fn write_maps(m: &Material, n: usize, dir: &Path, preview: bool, compress: bool) -> Result<Vec<String>, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("can't create {}: {e}", dir.display()))?;
    let dbg = std::env::var("PATINA_TIMING").is_ok();
    let t = Instant::now();
    let normals = material::normal_map(&m.height, n, m.normal_strength);
    let color: Vec<f32> = par::map(n * n * 3, |k| m.color[k / 3][k % 3]);
    let nm: Vec<f32> = par::map(n * n * 3, |k| normals[k / 3][k % 3] * 0.5 + 0.5);
    if dbg {
        eprintln!("  normals+pack {:.1}ms", t.elapsed().as_secs_f64() * 1000.0);
    }
    let t = Instant::now();
    let sheet = if preview { Some(render::preview(m, &normals, n)) } else { None };
    if dbg {
        eprintln!("  preview {:.1}ms", t.elapsed().as_secs_f64() * 1000.0);
    }
    let t = Instant::now();
    // (file, width, height, channels, 16-bit, samples)
    let mut jobs: Vec<(&str, usize, usize, usize, bool, &[f32])> = vec![
        ("albedo.png", n, n, 3, false, &color),
        ("roughness.png", n, n, 1, false, &m.rough),
        ("metallic.png", n, n, 1, false, &m.metal),
        ("height.png", n, n, 1, true, &m.height),
        ("normal.png", n, n, 3, false, &nm),
    ];
    if let Some((w, h, px)) = &sheet {
        jobs.push(("preview.png", *w, *h, 3, false, px));
    }
    // All files at once; each encoder also splits its own work across the pool.
    let results: Vec<Result<(), String>> = std::thread::scope(|s| {
        let handles: Vec<_> =
            jobs.iter().map(|&(name, w, h, ch, b16, px)| s.spawn(move || png::write(&dir.join(name), w, h, ch, b16, px, compress).map_err(|e| format!("{name}: {e}")))).collect();
        handles.into_iter().map(|h| h.join().unwrap_or_else(|_| Err("writer panicked".into()))).collect()
    });
    for r in results {
        r?;
    }
    if dbg {
        eprintln!("  png files {:.1}ms", t.elapsed().as_secs_f64() * 1000.0);
    }
    Ok(jobs.iter().map(|j| j.0.to_string()).collect())
}

/// Most memory the step cache may hold before it is emptied (PATINA_CACHE_MB, default 2048).
pub fn cache_budget() -> usize {
    std::env::var("PATINA_CACHE_MB").ok().and_then(|s| s.parse::<usize>().ok()).unwrap_or(2048) << 20
}

/// What to do with a script.
pub struct Job {
    pub src: String,
    pub size: usize,
    pub tile: f32,
    pub strict: bool,
    /// Write maps into this folder (None = check only).
    pub out: Option<PathBuf>,
    pub preview_file: bool,
    pub compress: bool,
    /// Also render the preview sheet into memory as PNG bytes (for agents that look at it directly).
    pub preview_png: bool,
}

pub struct Outcome {
    pub status: &'static str, // OK, REFUSED or ERROR
    pub error: Option<String>,
    pub ev: Option<Evaluated>,
    pub report: Option<Report>,
    pub hash: String,
    pub check_ms: f64,
    pub write_ms: f64,
    pub files: Vec<PathBuf>,
    pub preview: Option<Vec<u8>>,
    pub size: usize,
    pub tile: f32,
}

pub fn run(job: &Job, cache: &mut Cache) -> Outcome {
    let mut o = Outcome {
        status: "ERROR",
        error: None,
        ev: None,
        report: None,
        hash: String::new(),
        check_ms: 0.0,
        write_ms: 0.0,
        files: Vec::new(),
        preview: None,
        size: job.size,
        tile: job.tile,
    };
    let ev = match evaluate(&job.src, job.size, job.tile, cache) {
        Ok(e) => e,
        Err(e) => {
            o.error = Some(e);
            return o;
        }
    };
    let t = Instant::now();
    let rep = report::build(&ev.mat, job.size, &ev.layers);
    o.hash = format!("{:016x}", output_hash(&ev.mat));
    o.check_ms = t.elapsed().as_secs_f64() * 1000.0;
    let refused = job.strict && rep.has_errors();
    o.status = if refused { "REFUSED" } else { "OK" };
    let t = Instant::now();
    if !refused {
        if let Some(dir) = &job.out {
            match write_maps(&ev.mat, job.size, dir, job.preview_file, job.compress) {
                Ok(files) => o.files = files.iter().map(|f| dir.join(f)).collect(),
                Err(e) => {
                    o.status = "ERROR";
                    o.error = Some(e);
                }
            }
        }
    }
    if job.preview_png {
        let normals = material::normal_map(&ev.mat.height, job.size, ev.mat.normal_strength);
        let (w, h, px) = render::preview(&ev.mat, &normals, job.size);
        o.preview = Some(png::encode(w, h, 3, false, &px, true));
    }
    o.write_ms = t.elapsed().as_secs_f64() * 1000.0;
    o.ev = Some(ev);
    o.report = Some(rep);
    o
}

pub fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o
}

impl Outcome {
    pub fn exit_code(&self) -> u8 {
        match self.status {
            "OK" => 0,
            "REFUSED" => 3,
            _ => 2,
        }
    }

    pub fn json(&self) -> String {
        let (Some(ev), Some(rep)) = (&self.ev, &self.report) else {
            return format!("{{\"ok\":false,\"status\":\"ERROR\",\"error\":\"{}\"}}", esc(self.error.as_deref().unwrap_or("")));
        };
        let files = self.files.iter().map(|f| format!("\"{}\"", esc(&f.display().to_string().replace('\\', "/")))).collect::<Vec<_>>().join(",");
        let notes = ev.notes.iter().map(|n| format!("\"{}\"", esc(n))).collect::<Vec<_>>().join(",");
        let fits = ev.fits.iter().map(|n| format!("\"{}\"", esc(n))).collect::<Vec<_>>().join(",");
        let err = self.error.as_ref().map(|e| format!("\"error\":\"{}\",", esc(e))).unwrap_or_default();
        let extra = format!(
            "\"ok\":{},\"status\":\"{}\",{err}\"hash\":\"{}\",\"output\":\"{}\",\"size\":{},\"tile\":{},\"ms\":{{\"parse\":{:.2},\"eval\":{:.2},\"check\":{:.2},\"write\":{:.2}}},\"files\":[{files}],\"notes\":[{notes}],\"fits\":[{fits}],",
            self.status == "OK",
            self.status,
            self.hash,
            esc(&ev.name),
            self.size,
            self.tile,
            ev.parse_ms,
            ev.eval_ms,
            self.check_ms,
            self.write_ms,
        );
        rep.json(&extra)
    }

    pub fn text(&self, profile: bool) -> String {
        let (Some(ev), Some(rep)) = (&self.ev, &self.report) else {
            return format!("ERR: {}\n", self.error.as_deref().unwrap_or(""));
        };
        let mut s = format!(
            "{} [eval {:.1}ms, check {:.1}ms, write {:.1}ms] {}px, tile {}m, output '{}', hash {}\n",
            self.status, ev.eval_ms, self.check_ms, self.write_ms, self.size, self.tile, ev.name, self.hash
        );
        for n in &ev.notes {
            s += &format!("NOTE {n}\n");
        }
        for f in &ev.fits {
            s += &format!("FIT {f}\n");
        }
        if profile {
            let mut p = ev.profile.clone();
            p.sort_by(|a, b| b.2.total_cmp(&a.2));
            let total: f64 = p.iter().map(|x| x.2).sum();
            let cached = p.iter().filter(|x| x.0.ends_with("(cached)")).count();
            s += &format!("profile: {} steps ({cached} from cache), {total:.1}ms in them, {} threads; slowest (recipe lines are inside the prelude):\n", p.len(), par::threads());
            for (name, line, ms) in p.iter().take(12) {
                s += &format!("  {ms:7.2}ms  {name}() line {line}\n");
            }
        }
        s += &rep.text();
        if let Some(e) = &self.error {
            s += &format!("ERR: {e}\n");
        }
        if self.status == "REFUSED" {
            s += "nothing written (strict). Fix the ERROR lines, or pass --no-strict to write anyway.\n";
        } else if !self.files.is_empty() {
            let dir = self.files[0].parent().map(|p| p.display().to_string()).unwrap_or_default();
            let names: Vec<String> = self.files.iter().filter_map(|f| f.file_name().map(|x| x.to_string_lossy().to_string())).collect();
            s += &format!("wrote {} in {dir}\n", names.join(" "));
        }
        s
    }
}
