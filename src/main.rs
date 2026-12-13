//! patina: an AI-native procedural material language. Text in; PBR maps, a preview and a report out.

mod apply;
mod bvh;
mod engine;
mod eval;
mod fit;
#[cfg(test)]
mod fuzz;
mod gltf;
mod image;
mod json;
mod lexer;
mod material;
mod noise;
mod par;
mod parser;
mod png;
mod render;
mod report;
mod serve;
mod surface;
mod view;

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

const USAGE: &str = "procedural PBR materials for AI agents

USAGE:
  patina eval  <file.pat|-> [--out DIR] [--size PX] [--tile M] [--json] [--no-strict] [--no-preview]
  patina check <file.pat|-> [--size PX] [--tile M] [--json]     report only, write nothing
  patina apply <model.glb> --map PART=file.pat [--map ...] [--out out.glb] [--size PX] [--material-size PX]
               [--preview FILE.png | --no-preview] [--picture FILE.png] [--check] [--ao M | --no-ao]
                                                                  put materials on a model's parts (by node,
                                                                  mesh or material name; * = the rest) and
                                                                  write <out>_preview.png: look at it.
                                                                  --picture: one plain catalogue view, 1024 px.
                                                                  --check: report and preview only, write no model.
                                                                  Bakes ambient occlusion (--ao M to set how far
                                                                  it sees, --no-ao for none)
  patina inspect <model.glb> [--json]                             the model's parts (names for --map), sizes,
                                                                  heights and whether each has UVs
  patina watch <file.pat> [--out DIR]                             re-run on every save, reusing unchanged steps
  patina serve                                                    MCP server for agents (stdin/stdout): tools
                                                                  patina_spec, _check, _bake, _apply
  patina bench <file.pat|-> [--tile M]                           timings at 256 to 2048 px
  patina spec                                                     the whole language on one screen
  patina prelude                                                  the built-in recipes (stone, moss, bark...)

eval writes albedo.png, roughness.png, metallic.png, height.png (16-bit), normal.png (OpenGL) and
preview.png (maps + two lit spheres) into DIR (default: out). Exit codes: 0 ok, 2 script error,
3 refused by strict checks (nothing written).";

struct Opts {
    cmd: String,
    file: Option<String>,
    out: PathBuf,
    size: usize,
    tile: f32,
    json: bool,
    strict: bool,
    preview: bool,
    profile: bool,
    compress: bool,
    maps: Vec<String>,
    material_size: Option<usize>,
    preview_path: Option<PathBuf>,
    picture: Option<PathBuf>,
    check_only: bool,
    ao: f32,
    out_set: bool,
    size_set: bool,
}

fn parse_args() -> Result<Opts, String> {
    let mut args = std::env::args().skip(1);
    let cmd = args.next().unwrap_or_else(|| "help".into());
    let mut o = Opts {
        cmd,
        file: None,
        out: PathBuf::from("out"),
        size: 512,
        tile: 1.0,
        json: false,
        strict: true,
        preview: true,
        profile: false,
        compress: true,
        maps: Vec::new(),
        material_size: None,
        preview_path: None,
        picture: None,
        check_only: false,
        ao: -1.0,
        out_set: false,
        size_set: false,
    };
    while let Some(a) = args.next() {
        match a.as_str() {
            "--out" | "-o" => {
                o.out = PathBuf::from(args.next().ok_or("--out needs a path")?);
                o.out_set = true;
            }
            "--map" | "-m" => o.maps.push(args.next().ok_or("--map needs PART=script.pat")?),
            "--material-size" => o.material_size = Some(args.next().ok_or("--material-size needs a number")?.parse().map_err(|_| "--material-size must be a whole number")?),
            "--size" => {
                o.size = args.next().ok_or("--size needs a number")?.parse().map_err(|_| "--size must be a whole number of pixels")?;
                if !(16..=8192).contains(&o.size) {
                    return Err("--size must be between 16 and 8192".into());
                }
                o.size_set = true;
            }
            "--tile" => o.tile = args.next().ok_or("--tile needs metres")?.parse().map_err(|_| "--tile must be a number of metres")?,
            "--json" => o.json = true,
            "--no-strict" => o.strict = false,
            "--strict" => o.strict = true,
            "--no-preview" => o.preview = false,
            "--check" => o.check_only = true,
            "--no-ao" => o.ao = 0.0,
            "--ao" => {
                let v: f32 = args.next().ok_or("--ao needs a distance in metres")?.parse().map_err(|_| "--ao needs a distance in metres")?;
                if !(0.001..=100.0).contains(&v) {
                    return Err("--ao must be between 0.001 and 100 metres".into());
                }
                o.ao = v;
            }
            "--picture" => o.picture = Some(PathBuf::from(args.next().ok_or("--picture needs a .png path")?)),
            "--preview" => {
                o.preview_path = Some(PathBuf::from(args.next().ok_or("--preview needs a .png path")?));
                o.preview = true;
            }
            "--profile" => o.profile = true,
            "--fast" => o.compress = false,
            s if s.starts_with("--") => return Err(format!("unknown option {s}")),
            s => o.file = Some(s.to_string()),
        }
    }
    Ok(o)
}

fn read_source(file: &Option<String>) -> Result<String, String> {
    match file.as_deref() {
        None => Err("give a .pat file, or - to read from stdin".into()),
        Some("-") => {
            let mut s = String::new();
            std::io::Read::read_to_string(&mut std::io::stdin(), &mut s).map_err(|e| e.to_string())?;
            Ok(s)
        }
        Some(p) => {
            fit::set_base(Some(std::path::Path::new(p)));
            std::fs::read_to_string(p).map_err(|e| format!("can't read {p}: {e}"))
        }
    }
}

/// Re-run a script every time it is saved, reusing every unchanged step from the cache.
fn watch(o: &Opts) -> Result<ExitCode, String> {
    let path = o.file.clone().ok_or("watch needs a .pat file")?;
    let mut cache = eval::Cache::default();
    let mut last = None;
    println!("watching {path} (Ctrl+C to stop)");
    fit::set_base(Some(std::path::Path::new(&path)));
    loop {
        let stamp = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        if stamp.is_some() && stamp != last {
            last = stamp;
            if let Ok(src) = std::fs::read_to_string(&path) {
                cache.trim(engine::cache_budget());
                let job =
                    engine::Job { src, size: o.size, tile: o.tile, strict: o.strict, out: Some(o.out.clone()), preview_file: o.preview, compress: o.compress, preview_png: false };
                let out = engine::run(&job, &mut cache);
                print!("{}", out.text(o.profile));
                println!("cache: {} steps, {} MB\n", cache.entries(), cache.bytes() >> 20);
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(30));
    }
}

fn run() -> Result<ExitCode, String> {
    let o = parse_args()?;
    par::warm();
    match o.cmd.as_str() {
        "spec" => {
            print!("{}", engine::spec());
            Ok(ExitCode::SUCCESS)
        }
        "prelude" => {
            print!("{}", engine::PRELUDE);
            Ok(ExitCode::SUCCESS)
        }
        "--version" | "-V" | "version" => {
            println!("patina {}", env!("CARGO_PKG_VERSION"));
            Ok(ExitCode::SUCCESS)
        }
        "eval" | "check" => {
            let src = read_source(&o.file)?;
            let job = engine::Job {
                src,
                size: o.size,
                tile: o.tile,
                strict: o.strict,
                out: if o.cmd == "eval" { Some(o.out.clone()) } else { None },
                preview_file: o.preview,
                compress: o.compress,
                preview_png: false,
            };
            let mut cache = eval::Cache::default();
            let out = engine::run(&job, &mut cache);
            if o.json {
                println!("{}", out.json());
            } else {
                print!("{}", out.text(o.profile));
            }
            Ok(ExitCode::from(out.exit_code()))
        }
        "watch" => watch(&o),
        // For testing the picture reader against other decoders: size, then an 8 x 8 grid of mean
        // colours (0..255), one file per line. Not in the usage on purpose.
        "_imgstat" => {
            for f in std::env::args().skip(2) {
                match image::read(std::path::Path::new(&f)) {
                    Ok(im) => {
                        let mut s = format!("{f}\t{} {}", im.w, im.h);
                        for gy in 0..8 {
                            for gx in 0..8 {
                                let (x0, x1, y0, y1) = (gx * im.w / 8, (gx + 1) * im.w / 8, gy * im.h / 8, (gy + 1) * im.h / 8);
                                let mut acc = [0.0f64; 3];
                                let mut n = 0.0;
                                for y in y0..y1.max(y0 + 1).min(im.h) {
                                    for x in x0..x1.max(x0 + 1).min(im.w) {
                                        let c = im.rgb[y * im.w + x];
                                        acc = [acc[0] + c[0] as f64, acc[1] + c[1] as f64, acc[2] + c[2] as f64];
                                        n += 1.0;
                                    }
                                }
                                s += &format!(" {:.2} {:.2} {:.2}", acc[0] / n * 255.0, acc[1] / n * 255.0, acc[2] / n * 255.0);
                            }
                        }
                        println!("{s}");
                    }
                    Err(e) => println!("{f}\tERR {e}"),
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        "inspect" => {
            let model = PathBuf::from(o.file.clone().ok_or("inspect needs a .glb model or a picture")?);
            let ext = model.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
            if matches!(ext.as_str(), "png" | "jpg" | "jpeg") {
                println!("{}", fit::inspect_picture(&model.to_string_lossy(), o.json)?);
                return Ok(ExitCode::SUCCESS);
            }
            println!("{}", apply::inspect(&model, o.json)?.trim_end());
            Ok(ExitCode::SUCCESS)
        }
        "apply" => {
            let model = PathBuf::from(o.file.clone().ok_or("apply needs a .glb model")?);
            let mut maps = Vec::new();
            for m in &o.maps {
                let (part, file) = m.split_once('=').ok_or_else(|| format!("--map {m}: write it as PART=script.pat"))?;
                let src = std::fs::read_to_string(file).map_err(|e| format!("--map {m}: can't read {file}: {e}"))?;
                if maps.is_empty() {
                    // Pictures named in the scripts are looked for beside the first one.
                    fit::set_base(Some(std::path::Path::new(file)));
                }
                let label = std::path::Path::new(file).file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_else(|| file.to_string());
                maps.push(apply::PartMap { part: part.to_string(), src, label });
            }
            let out = if o.out_set {
                o.out.clone()
            } else {
                let stem = model.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "model".into());
                model.with_file_name(format!("{stem}_patina.glb"))
            };
            let job = apply::ApplyJob {
                model,
                out: out.clone(),
                maps,
                size: if o.size_set { o.size } else { 1024 },
                material_size: o.material_size.unwrap_or(0),
                strict: o.strict,
                compress: o.compress,
                preview: o.preview,
                picture: o.picture.is_some(),
                write: !o.check_only,
                ao: o.ao,
            };
            match apply::apply(&job, &mut eval::Cache::default()) {
                Ok(mut r) => {
                    if let Some(pv) = &r.preview {
                        let path = o.preview_path.clone().unwrap_or_else(|| {
                            let stem = out.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "model".into());
                            out.with_file_name(format!("{stem}_preview.png"))
                        });
                        if o.preview {
                            std::fs::write(&path, &pv.png).map_err(|e| format!("can't write the preview {}: {e}", path.display()))?;
                            r.preview_path = Some(path);
                        }
                        if let (Some(pic), Some(path)) = (&pv.picture, &o.picture) {
                            std::fs::write(path, pic).map_err(|e| format!("can't write the picture {}: {e}", path.display()))?;
                            r.picture_path = Some(path.clone());
                        }
                    }
                    if o.json {
                        println!("{}", r.json(&out));
                    } else {
                        print!("{}", r.text(&out));
                    }
                    Ok(ExitCode::SUCCESS)
                }
                Err(e) => {
                    if o.json {
                        println!("{{\"ok\":false,\"error\":\"{}\"}}", engine::esc(&e));
                    } else {
                        eprintln!("ERR: {e}");
                    }
                    Ok(ExitCode::from(if e.contains("refused") { 3 } else { 2 }))
                }
            }
        }
        "serve" => serve::serve(),
        "bench" => {
            let src = read_source(&o.file)?;
            println!("size   eval_ms  check_ms  write_ms  (best of 5, fresh cache each run; includes parsing)");
            for size in [256usize, 512, 1024, 2048] {
                let (mut be, mut bc, mut bw) = (f64::MAX, f64::MAX, f64::MAX);
                for _ in 0..5 {
                    let mut cache = eval::Cache::default();
                    let ev = engine::evaluate(&src, size, o.tile, &mut cache)?;
                    let t = Instant::now();
                    let _ = report::build(&ev.mat, size, &ev.layers);
                    let c = t.elapsed().as_secs_f64() * 1000.0;
                    let dir = std::env::temp_dir().join(format!("patina-bench-{}", std::process::id()));
                    let t = Instant::now();
                    engine::write_maps(&ev.mat, size, &dir, false, o.compress)?;
                    let w = t.elapsed().as_secs_f64() * 1000.0;
                    let _ = std::fs::remove_dir_all(&dir);
                    be = be.min(ev.parse_ms + ev.eval_ms);
                    bc = bc.min(c);
                    bw = bw.min(w);
                }
                println!("{size:<6} {be:>8.1} {bc:>9.1} {bw:>9.1}");
            }
            Ok(ExitCode::SUCCESS)
        }
        _ => {
            println!("patina {}: {USAGE}", env!("CARGO_PKG_VERSION"));
            Ok(if o.cmd == "help" || o.cmd == "--help" || o.cmd == "-h" { ExitCode::SUCCESS } else { ExitCode::from(2) })
        }
    }
}

fn main() -> ExitCode {
    // Evaluation recurses as deep as an expression is nested (capped by the parser). The main
    // thread's stack is only 1 MB on Windows, so the work runs on a thread with room to spare.
    let work = std::thread::Builder::new().stack_size(256 << 20).spawn(|| match run() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("ERR: {e}");
            ExitCode::from(2)
        }
    });
    match work.map(|h| h.join()) {
        Ok(Ok(c)) => c,
        _ => {
            eprintln!("ERR: internal error (please report it with the script that caused it)");
            ExitCode::from(70)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(src: &str) -> report::Report {
        let ev = engine::evaluate(src, 64, 1.0, &mut eval::Cache::default()).expect("script should evaluate");
        report::build(&ev.mat, 64, &ev.layers)
    }

    #[test]
    fn every_example_evaluates() {
        for entry in std::fs::read_dir("examples").unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|e| e != "pat") {
                continue;
            }
            let src = std::fs::read_to_string(&path).unwrap();
            fit::set_base(Some(&path));
            let rep = check(&src);
            let name = path.file_stem().unwrap().to_string_lossy().to_string();
            assert_eq!(rep.has_errors(), name == "mistakes", "{name}: unexpected strict result\n{}", rep.text());
        }
    }

    #[test]
    fn same_script_same_pixels() {
        let a = engine::evaluate("out = stone(seed=4) | layer(moss(), noise(3) | threshold(0.6))", 64, 1.0, &mut eval::Cache::default()).unwrap();
        let b = engine::evaluate("out = stone(seed=4) | layer(moss(), noise(3) | threshold(0.6))", 64, 1.0, &mut eval::Cache::default()).unwrap();
        assert_eq!(a.mat.color.as_slice(), b.mat.color.as_slice());
        assert_eq!(a.mat.height.as_slice(), b.mat.height.as_slice());
    }

    #[test]
    fn patterns_tile_and_gradients_do_not() {
        for p in ["noise(5, octaves=4)", "ridged(3, octaves=3, sy=0.25)", "cells(6)", "cracks(4)", "stripes(7)"] {
            let rep = check(&format!("out = material(color = {p} | ramp(\"#404040\", \"#c0c0c0\"), height = {p})"));
            assert!(rep.seam <= 1.5, "{p} should tile, seam {}", rep.seam);
        }
        let rep = check("out = material(color = gradient() | ramp(\"#404040\", \"#c0c0c0\"))");
        assert!(rep.seam > 3.0 && rep.has_errors());
    }

    #[test]
    fn fast_noise_matches_reference() {
        let n = 64;
        let fast = noise::fbm_field(n, 5, 3, 4, 0.5, 9, true);
        for j in (0..n).step_by(7) {
            for i in (0..n).step_by(5) {
                let (u, v) = ((i as f32 + 0.5) / n as f32, (j as f32 + 0.5) / n as f32);
                let r = noise::fbm(u, v, 5, 3, 4, 0.5, 9, true);
                assert!((fast[j * n + i] - r).abs() < 1e-5, "pixel {i},{j}: {} vs {r}", fast[j * n + i]);
            }
        }
    }

    #[test]
    fn deep_or_long_expressions_are_refused_not_crashed() {
        let mut c = eval::Cache::default();
        for src in [
            format!("out = {}1{}", "(".repeat(100_000), ")".repeat(100_000)),
            format!("out = {}noise(){}", "invert(".repeat(20_000), ")".repeat(20_000)),
            format!("out = 1{}", " + 1".repeat(200_000)),
            format!("out = {}1", "-".repeat(50_000)),
            format!("out = noise(){}", " | invert()".repeat(50_000)),
        ] {
            let e = engine::evaluate(&src, 32, 1.0, &mut c).err().expect("should be refused");
            assert!(e.contains("split it into named steps"), "{e}");
        }
        // Just under the cap still works (on a big stack, as main runs it).
        let ok = format!("out = {}noise(){}", "invert(".repeat(900), ")".repeat(900));
        let h = std::thread::Builder::new().stack_size(256 << 20).spawn(move || engine::evaluate(&ok, 32, 1.0, &mut eval::Cache::default()).is_ok()).unwrap();
        assert!(h.join().unwrap());
    }

    #[test]
    fn helpful_errors() {
        let e = engine::evaluate("out = mos()", 16, 1.0, &mut eval::Cache::default()).err().unwrap();
        assert!(e.contains("did you mean 'moss'"), "{e}");
        let e = engine::evaluate("out = moss(clumps=0.02)", 16, 1.0, &mut eval::Cache::default()).err().unwrap();
        assert!(e.contains("did you mean 'clump'"), "{e}");
        let e = engine::evaluate("a = stone()\nout = a * 2", 16, 1.0, &mut eval::Cache::default()).err().unwrap();
        assert!(e.contains("layer("), "{e}");
    }

    #[test]
    fn layers_are_checked_as_their_own_kind() {
        // Rust on iron must not trigger "metal should be metal" for the rusty parts.
        let rep = check("out = iron() | layer(rust(), noise(3, seed=4) | threshold(0.5, soft=0.01))");
        assert!(!rep.diags.iter().any(|d| d.code == "kind_metal"), "{}", rep.text());
    }
}

#[cfg(test)]
mod cache_tests {
    use super::*;

    #[test]
    fn cache_reuses_unchanged_steps_and_gives_identical_results() {
        let base = std::fs::read_to_string("examples/mossy_stone.pat").unwrap();
        let edited = base.replace("threshold(0.45", "threshold(0.5");
        let mut cache = eval::Cache::default();
        let cold = engine::evaluate(&base, 64, 1.0, &mut cache).unwrap();
        let misses = cache.misses;
        let warm = engine::evaluate(&edited, 64, 1.0, &mut cache).unwrap();
        assert!(cache.misses - misses < misses / 2, "an edit should recompute only a few steps");
        // A warm result must equal a cold one, bit for bit.
        let fresh = engine::evaluate(&edited, 64, 1.0, &mut eval::Cache::default()).unwrap();
        assert_eq!(engine::output_hash(&warm.mat), engine::output_hash(&fresh.mat));
        assert_ne!(engine::output_hash(&warm.mat), engine::output_hash(&cold.mat));
    }

    #[test]
    fn cache_stays_within_budget() {
        let mut cache = eval::Cache::default();
        for seed in 0..20 {
            cache.trim(8 << 20);
            engine::evaluate(&format!("out = stone(seed={seed})"), 128, 1.0, &mut cache).unwrap();
        }
        cache.trim(8 << 20);
        assert!(cache.bytes() <= 8 << 20, "cache holds {} bytes", cache.bytes());
    }
}
