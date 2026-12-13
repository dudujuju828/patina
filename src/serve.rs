//! `patina serve`: a Model Context Protocol server on stdin/stdout (one JSON-RPC message per line).
//!
//! It stays running, so there is no process start-up per call, and it keeps the step cache between
//! calls: when an agent edits one line of a script, only the steps that line feeds are recomputed.

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use crate::engine::{self, Job};
use crate::eval::Cache;
use crate::json::{self, Json};

const INSTRUCTIONS: &str = "Patina makes tileable PBR materials from short scripts. Call patina_spec once \
for the language and recipes. Iterate with patina_check (fast, writes nothing, returns the numbers and a \
preview image); it reuses every unchanged step from earlier calls, so small edits come back in \
milliseconds. When the numbers are right, call patina_bake to write the texture maps.";

fn tools() -> Json {
    let num = |d: &str| Json::Obj(vec![("type".into(), Json::Str("number".into())), ("description".into(), Json::Str(d.into()))]);
    let int = |d: &str| Json::Obj(vec![("type".into(), Json::Str("integer".into())), ("description".into(), Json::Str(d.into()))]);
    let st = |d: &str| Json::Obj(vec![("type".into(), Json::Str("string".into())), ("description".into(), Json::Str(d.into()))]);
    let bl = |d: &str| Json::Obj(vec![("type".into(), Json::Str("boolean".into())), ("description".into(), Json::Str(d.into()))]);
    let tool = |name: &str, desc: &str, props: Vec<(&str, Json)>, required: &[&str]| {
        Json::Obj(vec![
            ("name".into(), Json::Str(name.into())),
            ("description".into(), Json::Str(desc.into())),
            (
                "inputSchema".into(),
                Json::Obj(vec![
                    ("type".into(), Json::Str("object".into())),
                    ("properties".into(), Json::Obj(props.into_iter().map(|(k, v)| (k.to_string(), v)).collect())),
                    ("required".into(), Json::Arr(required.iter().map(|r| Json::Str(r.to_string())).collect())),
                ]),
            ),
        ])
    };
    Json::Arr(vec![
        tool("patina_spec", "The whole Patina language and its built-in recipes. Read once before writing scripts.", vec![], &[]),
        tool(
            "patina_check",
            "Evaluate a Patina material script and return its report as JSON (colour validity, roughness, metal, seam score, layer coverage, per-kind checks, errors with fixes, an output hash, timings) plus a preview image: colour, roughness, height and normal maps, then the material on spheres under two lights. Writes nothing. Unchanged steps from earlier calls are reused, so edits are fast.",
            vec![
                ("script", st("Patina source. `out = ...` (or the last assignment) is the material.")),
                ("size", int("Texture size in pixels, 16..8192 (default 512; 256 is faster for rough iteration).")),
                ("tile", num("Metres one texture covers (default 1).")),
                ("preview", bl("Return the preview image (default true).")),
            ],
            &["script"],
        ),
        tool(
            "patina_inspect",
            "Read a .glb model (its parts, triangles, UVs and sizes in metres: the part names for patina_apply) or a reference picture, .png or .jpg (its mean colour, brightness, spread, saturation and feature size: what fit(like=\"picture\") matches a material to). Returns JSON.",
            vec![("path", st("Path of the .glb model or the .png / .jpg picture (absolute, or relative to the folder the server runs in)."))],
            &["path"],
        ),
        tool(
            "patina_bake",
            "Evaluate a script and write albedo.png, roughness.png, metallic.png, height.png (16-bit), normal.png (OpenGL) and preview.png into out_dir. Refuses (writes nothing) if strict checks fail.",
            vec![
                ("script", st("Patina source.")),
                ("out_dir", st("Folder to write the maps into (created if missing).")),
                ("size", int("Texture size in pixels (default 1024).")),
                ("tile", num("Metres one texture covers (default 1).")),
                ("strict", bl("Refuse physically invalid materials (default true).")),
                ("fast", bl("Write uncompressed PNGs: several times faster, much larger files (default false).")),
            ],
            &["script", "out_dir"],
        ),
        tool(
            "patina_apply",
            "Put Patina materials onto a .glb model's parts and write a textured .glb. Each material is projected from world X, Y and Z, blended by surface direction (no seams, real-metre scale, texture 'up' = world up) and baked into the part's own UVs with tangent-space normal maps. Parts need UVs. Reports texel density, UV problems and timings.",
            vec![
                ("model", st("Path of the input .glb.")),
                ("out", st("Path of the textured .glb to write (default: <model>_patina.glb).")),
                (
                    "maps",
                    Json::obj(vec![
                        ("type", Json::Str("object".into())),
                        ("description", Json::Str("Part name (node, mesh or material; \"*\" = every other part) -> Patina script text, or a path to a .pat file.".into())),
                        ("additionalProperties", Json::obj(vec![("type", Json::Str("string".into()))])),
                    ]),
                ),
                ("size", int("Baked texture size per part (default 1024).")),
                ("material_size", int("Size the materials are evaluated at (default: chosen from the parts' texel density, 1024 or 2048).")),
                ("fast", bl("Store textures uncompressed: faster, larger file (default false).")),
                ("preview", bl("Return a picture of the textured model: two views, and the same views with each layer in its own colour (default true).")),
                ("write", bl("Write the textured model (default true). false = report and preview only, the fast loop while tuning: the model's geometry and sheltered() rays are kept between calls, so repeat applies cost little.")),
                ("ao", Json::obj(vec![("description", Json::Str("Ambient occlusion baked into the ORM texture's red channel: how far it sees in metres, or false for none (default: a twentieth of the model's size).".into()))])),
            ],
            &["model", "maps"],
        ),
    ])
}

fn text_content(s: String) -> Json {
    Json::Obj(vec![("type".into(), Json::Str("text".into())), ("text".into(), Json::Str(s))])
}

fn call(name: &str, args: &Json, cache: &mut Cache) -> Result<(Vec<Json>, bool), String> {
    crate::fit::set_base(None);
    let s = |k: &str| args.get(k).and_then(|v| v.str()).map(String::from);
    let n = |k: &str| args.get(k).and_then(|v| v.num());
    let b = |k: &str| args.get(k).and_then(|v| v.bool());
    match name {
        "patina_spec" => Ok((vec![text_content(format!("{}\nRecipes (written in Patina):\n{}", engine::spec(), engine::PRELUDE))], false)),
        "patina_inspect" => {
            let path = s("path").ok_or("'path' is required")?;
            let ext = std::path::Path::new(&path).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
            let out = if matches!(ext.as_str(), "png" | "jpg" | "jpeg") {
                crate::fit::inspect_picture(&path, true)
            } else {
                crate::apply::inspect(std::path::Path::new(&path), true)
            };
            match out {
                Ok(t) => Ok((vec![text_content(t.trim_end().to_string())], false)),
                Err(e) => Ok((vec![text_content(format!("{{\"ok\":false,\"error\":\"{}\"}}", engine::esc(&e)))], true)),
            }
        }
        "patina_check" | "patina_bake" => {
            let bake = name == "patina_bake";
            let src = s("script").ok_or("'script' is required")?;
            let size = n("size").unwrap_or(if bake { 1024.0 } else { 512.0 });
            if !(16.0..=8192.0).contains(&size) {
                return Err("'size' must be between 16 and 8192".into());
            }
            let out = if bake { Some(PathBuf::from(s("out_dir").ok_or("'out_dir' is required")?)) } else { None };
            let job = Job {
                src,
                size: size as usize,
                tile: n("tile").unwrap_or(1.0) as f32,
                strict: b("strict").unwrap_or(true),
                out,
                preview_file: true,
                compress: !b("fast").unwrap_or(false),
                preview_png: !bake && b("preview").unwrap_or(true),
            };
            cache.trim(engine::cache_budget());
            let (h0, m0) = (cache.hits, cache.misses);
            let o = engine::run(&job, cache);
            let reused = format!(",\"cache\":{{\"reused\":{},\"computed\":{},\"held_mb\":{}}}}}", cache.hits - h0, cache.misses - m0, cache.bytes() >> 20);
            let mut j = o.json();
            j.pop(); // reopen the object to add the cache numbers
            j.push_str(&reused);
            let mut content = vec![text_content(j)];
            if let Some(png) = &o.preview {
                content.push(Json::Obj(vec![
                    ("type".into(), Json::Str("image".into())),
                    ("data".into(), Json::Str(json::base64(png))),
                    ("mimeType".into(), Json::Str("image/png".into())),
                ]));
            }
            Ok((content, o.status != "OK"))
        }
        "patina_apply" => {
            let model = PathBuf::from(s("model").ok_or("'model' is required")?);
            let out = match s("out") {
                Some(o) => PathBuf::from(o),
                None => {
                    let stem = model.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "model".into());
                    model.with_file_name(format!("{stem}_patina.glb"))
                }
            };
            let mut maps = Vec::new();
            match args.get("maps") {
                Some(Json::Obj(pairs)) => {
                    for (part, v) in pairs {
                        let text = v.str().ok_or("each map value must be a string")?;
                        let (src, label) = if text.trim_end().ends_with(".pat") && std::path::Path::new(text.trim()).is_file() {
                            if maps.is_empty() {
                                crate::fit::set_base(Some(std::path::Path::new(text.trim())));
                            }
                            (std::fs::read_to_string(text.trim()).map_err(|e| e.to_string())?, text.trim().to_string())
                        } else {
                            (text.to_string(), format!("{part} script"))
                        };
                        maps.push(crate::apply::PartMap { part: part.clone(), src, label });
                    }
                }
                _ => return Err("'maps' must be an object: {\"PartName\": \"script or file.pat\"}".into()),
            }
            let size = n("size").unwrap_or(1024.0);
            let msize = n("material_size").unwrap_or(0.0);
            if !(16.0..=8192.0).contains(&size) || (msize != 0.0 && !(16.0..=8192.0).contains(&msize)) {
                return Err("sizes must be between 16 and 8192".into());
            }
            let job = crate::apply::ApplyJob {
                model,
                out: out.clone(),
                maps,
                size: size as usize,
                material_size: msize as usize,
                strict: true,
                compress: !b("fast").unwrap_or(false),
                preview: b("preview").unwrap_or(true),
                picture: false,
                write: b("write").unwrap_or(true),
                ao: match args.get("ao") {
                    Some(Json::Bool(false)) => 0.0,
                    Some(v) => v.num().map(|x| x.clamp(0.001, 100.0) as f32).unwrap_or(-1.0),
                    None => -1.0,
                },
            };
            cache.trim(engine::cache_budget());
            match crate::apply::apply(&job, cache) {
                Ok(r) => {
                    let mut content = vec![text_content(r.json(&out))];
                    if let Some(pv) = &r.preview {
                        content.push(Json::Obj(vec![
                            ("type".into(), Json::Str("image".into())),
                            ("data".into(), Json::Str(json::base64(&pv.png))),
                            ("mimeType".into(), Json::Str("image/png".into())),
                        ]));
                    }
                    Ok((content, false))
                }
                Err(e) => Ok((vec![text_content(format!("{{\"ok\":false,\"error\":\"{}\"}}", engine::esc(&e)))], true)),
            }
        }
        _ => Err(format!("unknown tool '{name}' (tools: patina_spec, patina_check, patina_inspect, patina_bake, patina_apply)")),
    }
}

pub fn serve() -> Result<ExitCode, String> {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    let mut cache = Cache::default();
    for line in stdin.lock().lines() {
        let line = line.map_err(|e| e.to_string())?;
        if line.trim().is_empty() {
            continue;
        }
        let reply = |id: &Json, body: (&str, Json)| Json::Obj(vec![("jsonrpc".into(), Json::Str("2.0".into())), ("id".into(), id.clone()), (body.0.into(), body.1)]);
        let err = |code: f64, msg: String| Json::Obj(vec![("code".into(), Json::Num(code)), ("message".into(), Json::Str(msg))]);
        let req = match json::parse(&line) {
            Ok(r) => r,
            Err(e) => {
                writeln!(stdout, "{}", reply(&Json::Null, ("error", err(-32700.0, format!("parse error: {e}")))).dump()).ok();
                stdout.flush().ok();
                continue;
            }
        };
        let Some(id) = req.get("id").cloned() else { continue }; // a notification: no reply
        let method = req.get("method").and_then(|m| m.str()).unwrap_or("");
        let params = req.get("params").cloned().unwrap_or(Json::Obj(vec![]));
        let resp = match method {
            "initialize" => {
                let version = params.get("protocolVersion").and_then(|v| v.str()).unwrap_or("2025-06-18").to_string();
                reply(
                    &id,
                    (
                        "result",
                        Json::Obj(vec![
                            ("protocolVersion".into(), Json::Str(version)),
                            ("capabilities".into(), Json::Obj(vec![("tools".into(), Json::Obj(vec![]))])),
                            ("serverInfo".into(), Json::Obj(vec![("name".into(), Json::Str("patina".into())), ("version".into(), Json::Str(env!("CARGO_PKG_VERSION").into()))])),
                            ("instructions".into(), Json::Str(INSTRUCTIONS.into())),
                        ]),
                    ),
                )
            }
            "ping" => reply(&id, ("result", Json::Obj(vec![]))),
            "tools/list" => reply(&id, ("result", Json::Obj(vec![("tools".into(), tools())]))),
            "tools/call" => {
                let name = params.get("name").and_then(|v| v.str()).unwrap_or("");
                let args = params.get("arguments").cloned().unwrap_or(Json::Obj(vec![]));
                let (content, is_error) = match call(name, &args, &mut cache) {
                    Ok(r) => r,
                    Err(e) => (vec![text_content(e)], true),
                };
                reply(&id, ("result", Json::Obj(vec![("content".into(), Json::Arr(content)), ("isError".into(), Json::Bool(is_error))])))
            }
            _ => reply(&id, ("error", err(-32601.0, format!("method not found: {method}")))),
        };
        writeln!(stdout, "{}", resp.dump()).map_err(|e| e.to_string())?;
        stdout.flush().map_err(|e| e.to_string())?;
    }
    Ok(ExitCode::SUCCESS)
}
