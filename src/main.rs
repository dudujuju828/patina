//! patina: an AI-native procedural material language. Text in; PBR maps, a preview and a report out.

mod eval;
mod lexer;
mod material;
mod noise;
mod parser;
mod png;
mod render;
mod report;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;
use std::time::Instant;

use eval::{Ctx, Value};
use material::Material;

const PRELUDE: &str = include_str!("prelude.pat");
const SPEC: &str = include_str!("spec.txt");

const USAGE: &str = "patina 0.1.0: procedural PBR materials for AI agents

USAGE:
  patina eval  <file.pat|-> [--out DIR] [--size PX] [--tile M] [--json] [--no-strict] [--no-preview]
  patina check <file.pat|-> [--size PX] [--tile M] [--json]     report only, write nothing
  patina bench <file.pat|-> [--tile M]                           timings at 256, 512, 1024 px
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
}

fn parse_args() -> Result<Opts, String> {
    let mut args = std::env::args().skip(1);
    let cmd = args.next().unwrap_or_else(|| "help".into());
    let mut o = Opts { cmd, file: None, out: PathBuf::from("out"), size: 512, tile: 1.0, json: false, strict: true, preview: true };
    while let Some(a) = args.next() {
        match a.as_str() {
            "--out" | "-o" => o.out = PathBuf::from(args.next().ok_or("--out needs a folder")?),
            "--size" => {
                o.size = args.next().ok_or("--size needs a number")?.parse().map_err(|_| "--size must be a whole number of pixels")?;
                if !(16..=8192).contains(&o.size) {
                    return Err("--size must be between 16 and 8192".into());
                }
            }
            "--tile" => o.tile = args.next().ok_or("--tile needs metres")?.parse().map_err(|_| "--tile must be a number of metres")?,
            "--json" => o.json = true,
            "--no-strict" => o.strict = false,
            "--strict" => o.strict = true,
            "--no-preview" => o.preview = false,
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
        Some(p) => std::fs::read_to_string(p).map_err(|e| format!("can't read {p}: {e}")),
    }
}

struct Evaluated {
    mat: Rc<Material>,
    name: String,
    ctx: Ctx,
    parse_ms: f64,
    eval_ms: f64,
    notes: Vec<String>,
}

fn evaluate(src: &str, size: usize, tile: f32) -> Result<Evaluated, String> {
    let t0 = Instant::now();
    let prelude = parser::Parser::new(lexer::lex(PRELUDE).map_err(|e| format!("prelude: {e}"))?).program().map_err(|e| format!("prelude: {e}"))?;
    let prog = parser::Parser::new(lexer::lex(src)?).program()?;
    let parse_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let t1 = Instant::now();
    let mut ctx = Ctx::new(size, tile);
    ctx.run(&prelude, false)?;
    ctx.layers.clear();
    ctx.run(&prog, true)?;
    let name = if ctx.globals.contains_key("out") { "out".to_string() } else { ctx.last.clone().ok_or("the script assigns nothing; end with `out = some_material`")? };
    let mut notes = Vec::new();
    let mat = match ctx.globals.get(&name).cloned() {
        Some(Value::Mat(m)) => m,
        Some(Value::Color(c)) => {
            notes.push(format!("'{name}' is a colour, so it was wrapped as material(color={name}) with default roughness 0.5"));
            Rc::new(Material { color: c, rough: Rc::new(vec![0.5; size * size]), metal: Rc::new(vec![0.0; size * size]), height: Rc::new(vec![0.5; size * size]), normal_strength: 1.0, kind: String::new(), base_share: None })
        }
        Some(Value::Field(f)) => {
            notes.push(format!("'{name}' is a field, so it was shown as a grey material (colour and height = {name})"));
            Rc::new(Material { color: Rc::new(f.iter().map(|&x| [x; 3]).collect()), rough: Rc::new(vec![0.5; size * size]), metal: Rc::new(vec![0.0; size * size]), height: f, normal_strength: 1.0, kind: String::new(), base_share: None })
        }
        Some(other) => return Err(format!("'{name}' is a {}, but the output must be a material", other.type_name())),
        None => return Err(format!("'{name}' was never assigned")),
    };
    Ok(Evaluated { mat, name, ctx, parse_ms, eval_ms: t1.elapsed().as_secs_f64() * 1000.0, notes })
}

fn write_maps(m: &Material, n: usize, dir: &Path, preview: bool) -> Result<Vec<String>, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("can't create {}: {e}", dir.display()))?;
    let io = |e: std::io::Error| e.to_string();
    let normals = material::normal_map(&m.height, n, m.normal_strength);
    let color: Vec<f32> = m.color.iter().flat_map(|c| c.iter().copied()).collect();
    png::write(&dir.join("albedo.png"), n, n, 3, false, &color).map_err(io)?;
    png::write(&dir.join("roughness.png"), n, n, 1, false, &m.rough).map_err(io)?;
    png::write(&dir.join("metallic.png"), n, n, 1, false, &m.metal).map_err(io)?;
    png::write(&dir.join("height.png"), n, n, 1, true, &m.height).map_err(io)?;
    let nm: Vec<f32> = normals.iter().flat_map(|v| [v[0] * 0.5 + 0.5, v[1] * 0.5 + 0.5, v[2] * 0.5 + 0.5]).collect();
    png::write(&dir.join("normal.png"), n, n, 3, false, &nm).map_err(io)?;
    let mut files = vec!["albedo.png", "roughness.png", "metallic.png", "height.png", "normal.png"];
    if preview {
        let (w, h, px) = render::preview(m, &normals, n);
        png::write(&dir.join("preview.png"), w, h, 3, false, &px).map_err(io)?;
        files.push("preview.png");
    }
    Ok(files.into_iter().map(String::from).collect())
}

fn run() -> Result<ExitCode, String> {
    let o = parse_args()?;
    match o.cmd.as_str() {
        "spec" => {
            print!("{SPEC}");
            Ok(ExitCode::SUCCESS)
        }
        "prelude" => {
            print!("{PRELUDE}");
            Ok(ExitCode::SUCCESS)
        }
        "--version" | "-V" | "version" => {
            println!("patina 0.1.0");
            Ok(ExitCode::SUCCESS)
        }
        "eval" | "check" => {
            let src = read_source(&o.file)?;
            let ev = match evaluate(&src, o.size, o.tile) {
                Ok(e) => e,
                Err(e) => {
                    if o.json {
                        println!("{{\"ok\":false,\"error\":\"{}\"}}", e.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n"));
                    } else {
                        eprintln!("ERR: {e}");
                    }
                    return Ok(ExitCode::from(2));
                }
            };
            let t2 = Instant::now();
            let rep = report::build(&ev.mat, o.size, &ev.ctx.layers);
            let check_ms = t2.elapsed().as_secs_f64() * 1000.0;
            let refused = o.strict && rep.has_errors();
            let mut files = Vec::new();
            let mut write_ms = 0.0;
            if o.cmd == "eval" && !refused {
                let t3 = Instant::now();
                files = write_maps(&ev.mat, o.size, &o.out, o.preview)?;
                write_ms = t3.elapsed().as_secs_f64() * 1000.0;
            }
            let status = if refused { "REFUSED" } else { "OK" };
            if o.json {
                let extra = format!(
                    "\"ok\":{},\"status\":\"{status}\",\"output\":\"{}\",\"size\":{},\"tile\":{},\"ms\":{{\"parse\":{:.2},\"eval\":{:.2},\"check\":{:.2},\"write\":{:.2}}},\"files\":[{}],\"notes\":[{}],",
                    !refused,
                    ev.name,
                    o.size,
                    o.tile,
                    ev.parse_ms,
                    ev.eval_ms,
                    check_ms,
                    write_ms,
                    files.iter().map(|f| format!("\"{}\"", o.out.join(f).display().to_string().replace('\\', "/"))).collect::<Vec<_>>().join(","),
                    ev.notes.iter().map(|n| format!("\"{}\"", n.replace('"', "\\\""))).collect::<Vec<_>>().join(",")
                );
                println!("{}", rep.json(&extra));
            } else {
                println!(
                    "{status} [eval {:.1}ms, check {:.1}ms, write {:.1}ms] {}px, tile {}m, output '{}'",
                    ev.eval_ms, check_ms, write_ms, o.size, o.tile, ev.name
                );
                for n in &ev.notes {
                    println!("NOTE {n}");
                }
                print!("{}", rep.text());
                if refused {
                    println!("nothing written (strict). Fix the ERROR lines, or pass --no-strict to write anyway.");
                } else if !files.is_empty() {
                    println!("wrote {} in {}", files.join(" "), o.out.display());
                }
            }
            Ok(if refused { ExitCode::from(3) } else { ExitCode::SUCCESS })
        }
        "bench" => {
            let src = read_source(&o.file)?;
            println!("size   eval_ms  check_ms  write_ms  (best of 3, includes parsing the prelude)");
            for size in [256usize, 512, 1024] {
                let (mut be, mut bc, mut bw) = (f64::MAX, f64::MAX, f64::MAX);
                for _ in 0..3 {
                    let ev = evaluate(&src, size, o.tile)?;
                    let t = Instant::now();
                    let _ = report::build(&ev.mat, size, &ev.ctx.layers);
                    let c = t.elapsed().as_secs_f64() * 1000.0;
                    let dir = std::env::temp_dir().join(format!("patina-bench-{}", std::process::id()));
                    let t = Instant::now();
                    write_maps(&ev.mat, size, &dir, false)?;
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
            println!("{USAGE}");
            Ok(if o.cmd == "help" || o.cmd == "--help" || o.cmd == "-h" { ExitCode::SUCCESS } else { ExitCode::from(2) })
        }
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("ERR: {e}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(src: &str) -> report::Report {
        let ev = evaluate(src, 64, 1.0).expect("script should evaluate");
        report::build(&ev.mat, 64, &ev.ctx.layers)
    }

    #[test]
    fn every_example_evaluates() {
        for entry in std::fs::read_dir("examples").unwrap() {
            let path = entry.unwrap().path();
            let src = std::fs::read_to_string(&path).unwrap();
            let rep = check(&src);
            let name = path.file_stem().unwrap().to_string_lossy().to_string();
            assert_eq!(rep.has_errors(), name == "mistakes", "{name}: unexpected strict result\n{}", rep.text());
        }
    }

    #[test]
    fn same_script_same_pixels() {
        let a = evaluate("out = stone(seed=4) | layer(moss(), noise(3) | threshold(0.6))", 64, 1.0).unwrap();
        let b = evaluate("out = stone(seed=4) | layer(moss(), noise(3) | threshold(0.6))", 64, 1.0).unwrap();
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
    fn helpful_errors() {
        let e = evaluate("out = mos()", 16, 1.0).err().unwrap();
        assert!(e.contains("did you mean 'moss'"), "{e}");
        let e = evaluate("out = moss(clumps=0.02)", 16, 1.0).err().unwrap();
        assert!(e.contains("did you mean 'clump'"), "{e}");
        let e = evaluate("a = stone()\nout = a * 2", 16, 1.0).err().unwrap();
        assert!(e.contains("layer("), "{e}");
    }

    #[test]
    fn layers_are_checked_as_their_own_kind() {
        // Rust on iron must not trigger "metal should be metal" for the rusty parts.
        let rep = check("out = iron() | layer(rust(), noise(3, seed=4) | threshold(0.5, soft=0.01))");
        assert!(!rep.diags.iter().any(|d| d.code == "kind_metal"), "{}", rep.text());
    }
}
