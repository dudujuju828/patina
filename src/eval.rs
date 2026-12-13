//! Evaluates a program into values. Values are numbers, strings, fields (grayscale images),
//! colours (RGB images) and materials. Arithmetic broadcasts: number -> field -> colour.

use std::collections::HashMap;
use std::rc::Rc;

use crate::material::{parse_hex, ColorField, Field, Material};
use crate::noise;
use crate::parser::{Arg, Expr, Param, Stmt};

#[derive(Clone)]
pub enum Value {
    Num(f32),
    Str(String),
    Field(Field),
    Color(ColorField),
    Mat(Rc<Material>),
}

impl Value {
    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Num(_) => "number",
            Value::Str(_) => "string",
            Value::Field(_) => "field",
            Value::Color(_) => "colour",
            Value::Mat(_) => "material",
        }
    }
}

struct Def {
    params: Vec<Param>,
    body: Expr,
}

/// One `layer()` call that reached the output, for the coverage report.
pub struct LayerLog {
    pub kind: String,
    pub coverage: f32,
}

pub struct Ctx {
    pub n: usize,
    pub globals: HashMap<String, Value>,
    defs: HashMap<String, Rc<Def>>,
    pub layers: Vec<LayerLog>,
    pub last: Option<String>,
    depth: usize,
}

/// Every built-in function and its parameters, in positional order. Drives argument checking,
/// "did you mean" suggestions and `patina spec`.
pub const BUILTINS: &[(&str, &[&str])] = &[
    ("noise", &["scale", "octaves", "seed", "gain", "sx", "sy"]),
    ("ridged", &["scale", "octaves", "seed", "gain", "sx", "sy"]),
    ("cells", &["scale", "seed", "jitter", "sx", "sy"]),
    ("voronoi", &["scale", "seed", "jitter", "sx", "sy"]),
    ("cracks", &["scale", "width", "seed", "jitter", "sx", "sy"]),
    ("stripes", &["freq", "dir"]),
    ("gradient", &["dir"]),
    ("invert", &["f"]),
    ("remap", &["f", "lo", "hi"]),
    ("levels", &["f", "lo", "hi"]),
    ("threshold", &["f", "t", "soft"]),
    ("contrast", &["f", "k"]),
    ("pow", &["f", "e"]),
    ("clamp", &["f", "lo", "hi"]),
    ("blur", &["f", "radius"]),
    ("warp", &["f", "by", "amount"]),
    ("cavity", &["f", "radius"]),
    ("peaks", &["f", "radius"]),
    ("max", &["a", "b"]),
    ("min", &["a", "b"]),
    ("mix", &["a", "b", "t"]),
    ("ramp", &["f", "c0", "c1", "c2", "c3", "c4", "c5", "c6", "c7"]),
    ("rgb", &["r", "g", "b"]),
    ("material", &["color", "rough", "metal", "height", "normal", "kind"]),
    ("layer", &["base", "top", "mask"]),
    ("wet", &["m", "amount"]),
    ("color_of", &["m"]),
    ("rough_of", &["m"]),
    ("metal_of", &["m"]),
    ("height_of", &["m"]),
];

/// Closest name by edit distance, for "did you mean" hints.
pub fn suggest<'a>(word: &str, candidates: impl Iterator<Item = &'a str>) -> String {
    fn dist(a: &str, b: &str) -> usize {
        let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
        let mut prev: Vec<usize> = (0..=b.len()).collect();
        for i in 1..=a.len() {
            let mut cur = vec![i; b.len() + 1];
            for j in 1..=b.len() {
                let cost = usize::from(a[i - 1] != b[j - 1]);
                cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
            }
            prev = cur;
        }
        prev[b.len()]
    }
    let best = candidates.map(|c| (dist(word, c), c)).min_by_key(|x| x.0);
    match best {
        Some((d, c)) if d <= 2 || (d <= 3 && word.len() > 6) => format!(" (did you mean '{c}'?)"),
        _ => String::new(),
    }
}

type Kw = Vec<(String, Value)>;

impl Ctx {
    pub fn new(n: usize, tile: f32) -> Self {
        let mut globals = HashMap::new();
        globals.insert("tile".to_string(), Value::Num(tile));
        Ctx { n, globals, defs: HashMap::new(), layers: Vec::new(), last: None, depth: 0 }
    }

    pub fn run(&mut self, stmts: &[Stmt], track_last: bool) -> Result<(), String> {
        for s in stmts {
            match s {
                Stmt::Def { name, params, body, line } => {
                    if BUILTINS.iter().any(|b| b.0 == name) {
                        return Err(format!("line {line}: '{name}' is a built-in function; pick another name"));
                    }
                    self.defs.insert(name.clone(), Rc::new(Def { params: params.clone(), body: body.clone() }));
                }
                Stmt::Assign { name, expr } => {
                    let v = self.eval(expr, &HashMap::new())?;
                    self.globals.insert(name.clone(), v);
                    if track_last {
                        self.last = Some(name.clone());
                    }
                }
            }
        }
        Ok(())
    }

    fn eval(&mut self, e: &Expr, locals: &HashMap<String, Value>) -> Result<Value, String> {
        match e {
            Expr::Num(n) => Ok(Value::Num(*n)),
            Expr::Str(s) => Ok(Value::Str(s.clone())),
            Expr::Var(name, line) => {
                if let Some(v) = locals.get(name).or_else(|| self.globals.get(name)) {
                    return Ok(v.clone());
                }
                let names = locals.keys().chain(self.globals.keys()).map(|s| s.as_str());
                let hint = suggest(name, names);
                let call_hint = if self.defs.contains_key(name) || BUILTINS.iter().any(|b| b.0 == name) {
                    format!(" ('{name}' is a function: call it with {name}(...))")
                } else {
                    String::new()
                };
                Err(format!("line {line}: unknown name '{name}'{hint}{call_hint}"))
            }
            Expr::Neg(x, line) => {
                let v = self.eval(x, locals)?;
                self.arith('-', Value::Num(0.0), v, *line)
            }
            Expr::Bin { op, l, r, line } => {
                let a = self.eval(l, locals)?;
                let b = self.eval(r, locals)?;
                self.arith(*op, a, b, *line)
            }
            Expr::Call { name, args, line } => {
                let (pos, kw) = self.eval_args(args, locals)?;
                if let Some(def) = self.defs.get(name).cloned() {
                    return self.call_def(name, &def, pos, kw, *line);
                }
                self.builtin(name, pos, kw).map_err(|m| {
                    if m.starts_with("line ") {
                        m
                    } else {
                        format!("line {line}: {name}(): {m}")
                    }
                })
            }
        }
    }

    fn eval_args(&mut self, args: &[Arg], locals: &HashMap<String, Value>) -> Result<(Vec<Value>, Kw), String> {
        let (mut pos, mut kw) = (Vec::new(), Vec::new());
        for a in args {
            let v = self.eval(&a.value, locals)?;
            match &a.name {
                Some(n) => kw.push((n.clone(), v)),
                None => pos.push(v),
            }
        }
        Ok((pos, kw))
    }

    fn call_def(&mut self, name: &str, def: &Def, pos: Vec<Value>, kw: Kw, line: usize) -> Result<Value, String> {
        if self.depth > 64 {
            return Err(format!("line {line}: recipes nested more than 64 deep (is '{name}' calling itself?)"));
        }
        if pos.len() > def.params.len() {
            return Err(format!("line {line}: {name}() takes {} arguments, got {}", def.params.len(), pos.len()));
        }
        let mut locals = HashMap::new();
        for (p, v) in def.params.iter().zip(pos) {
            locals.insert(p.name.clone(), v);
        }
        for (k, v) in kw {
            if !def.params.iter().any(|p| p.name == k) {
                let hint = suggest(&k, def.params.iter().map(|p| p.name.as_str()));
                return Err(format!("line {line}: {name}() has no parameter '{k}'{hint}"));
            }
            locals.insert(k, v);
        }
        for p in &def.params {
            if !locals.contains_key(&p.name) {
                match &p.default {
                    Some(d) => {
                        let v = self.eval(d, &locals)?;
                        locals.insert(p.name.clone(), v);
                    }
                    None => return Err(format!("line {line}: {name}() needs a value for '{}'", p.name)),
                }
            }
        }
        self.depth += 1;
        let out = self.eval(&def.body, &locals);
        self.depth -= 1;
        out.map_err(|m| format!("{m}\n  in recipe {name}() called at line {line}"))
    }

    // ---------- conversions ----------

    fn field(&self, v: &Value, what: &str) -> Result<Field, String> {
        match v {
            Value::Num(x) => Ok(Rc::new(vec![*x; self.n * self.n])),
            Value::Field(f) => Ok(f.clone()),
            other => Err(format!("'{what}' must be a number or a field, got a {}", other.type_name())),
        }
    }

    fn color(&self, v: &Value, what: &str) -> Result<ColorField, String> {
        match v {
            Value::Num(x) => Ok(Rc::new(vec![[*x; 3]; self.n * self.n])),
            Value::Field(f) => Ok(Rc::new(f.iter().map(|&x| [x; 3]).collect())),
            Value::Color(c) => Ok(c.clone()),
            Value::Str(s) => match parse_hex(s) {
                Some(c) => Ok(Rc::new(vec![c; self.n * self.n])),
                None => Err(format!("'{what}': \"{s}\" is not a colour (use \"#rrggbb\" or \"#rgb\")")),
            },
            Value::Mat(_) => Err(format!("'{what}' must be a colour, got a material (use color_of(m))")),
        }
    }

    fn arith(&self, op: char, a: Value, b: Value, line: usize) -> Result<Value, String> {
        let f = |x: f32, y: f32| match op {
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
        };
        if matches!(a, Value::Mat(_)) || matches!(b, Value::Mat(_)) {
            return Err(format!("line {line}: can't use '{op}' on materials; combine them with layer(base, top, mask) or mix(a, b, t)"));
        }
        if let (Value::Num(x), Value::Num(y)) = (&a, &b) {
            return Ok(Value::Num(f(*x, *y)));
        }
        let colorish = |v: &Value| matches!(v, Value::Color(_) | Value::Str(_));
        if colorish(&a) || colorish(&b) {
            let ca = self.color(&a, "left side").map_err(|m| format!("line {line}: {m}"))?;
            let cb = self.color(&b, "right side").map_err(|m| format!("line {line}: {m}"))?;
            let out = ca.iter().zip(cb.iter()).map(|(p, q)| [f(p[0], q[0]), f(p[1], q[1]), f(p[2], q[2])]).collect();
            return Ok(Value::Color(Rc::new(out)));
        }
        let fa = self.field(&a, "left side").map_err(|m| format!("line {line}: {m}"))?;
        let fb = self.field(&b, "right side").map_err(|m| format!("line {line}: {m}"))?;
        Ok(Value::Field(Rc::new(fa.iter().zip(fb.iter()).map(|(x, y)| f(*x, *y)).collect())))
    }

    // ---------- built-ins ----------

    fn builtin(&mut self, name: &str, pos: Vec<Value>, kw: Kw) -> Result<Value, String> {
        let Some((_, params)) = BUILTINS.iter().find(|b| b.0 == name) else {
            let names = BUILTINS.iter().map(|b| b.0).chain(self.defs.keys().map(|s| s.as_str()));
            return Err(format!("unknown function{}", suggest(name, names)));
        };
        if pos.len() > params.len() {
            return Err(format!("takes at most {} arguments ({}), got {}", params.len(), params.join(", "), pos.len()));
        }
        let mut a: Vec<Option<Value>> = vec![None; params.len()];
        for (i, v) in pos.into_iter().enumerate() {
            a[i] = Some(v);
        }
        for (k, v) in kw {
            match params.iter().position(|p| *p == k) {
                Some(i) => a[i] = Some(v),
                None => return Err(format!("has no parameter '{k}'{} (parameters: {})", suggest(&k, params.iter().copied()), params.join(", "))),
            }
        }
        let n = self.n;
        let num = |i: usize, d: f32| -> Result<f32, String> {
            match &a[i] {
                None => Ok(d),
                Some(Value::Num(x)) => Ok(*x),
                Some(v) => Err(format!("'{}' must be a number, got a {}", params[i], v.type_name())),
            }
        };
        let need = |i: usize| -> Result<&Value, String> { a[i].as_ref().ok_or_else(|| format!("needs '{}'", params[i])) };
        let freq = |scale: f32, s: f32| -> i32 { ((scale * s).round() as i32).max(1) };
        let fieldv = |me: &Ctx, i: usize, d: f32| -> Result<Field, String> {
            match &a[i] {
                None => Ok(Rc::new(vec![d; n * n])),
                Some(v) => me.field(v, params[i]),
            }
        };
        let map1 = |f: &Field, g: &dyn Fn(f32) -> f32| -> Value { Value::Field(Rc::new(f.iter().map(|&x| g(x)).collect())) };

        let v = match name {
            "noise" | "ridged" => {
                let (scale, oct, seed, gain) = (num(0, 4.0)?, num(1, 1.0)?.max(1.0) as u32, num(2, 0.0)? as u32, num(3, 0.5)?);
                let (fx, fy) = (freq(scale, num(4, 1.0)?), freq(scale, num(5, 1.0)?));
                let ridged = name == "ridged";
                let mut f = noise::par_fill(n, |u, v| noise::fbm(u, v, fx, fy, oct.min(12), gain, seed, ridged));
                noise::normalize(&mut f);
                Value::Field(Rc::new(f))
            }
            "cells" | "voronoi" | "cracks" => {
                let width = if name == "cracks" { num(1, 0.06)? } else { 0.0 };
                let o = usize::from(name == "cracks");
                let (scale, seed, jitter) = (num(0, 4.0)?, num(1 + o, 0.0)? as u32, num(2 + o, 1.0)?.clamp(0.0, 1.0));
                let (fx, fy) = (freq(scale, num(3 + o, 1.0)?), freq(scale, num(4 + o, 1.0)?));
                let kind = name.to_string();
                let mut f = noise::par_fill(n, |u, v| {
                    let h = noise::cells(u, v, fx, fy, jitter, seed);
                    match kind.as_str() {
                        "cells" => noise::rand01(h.id),
                        "voronoi" => h.f1,
                        _ => {
                            let e = h.f2 - h.f1;
                            let t = (e / width.max(1e-4)).clamp(0.0, 1.0);
                            1.0 - t * t * (3.0 - 2.0 * t)
                        }
                    }
                });
                if kind != "cracks" {
                    noise::normalize(&mut f);
                }
                Value::Field(Rc::new(f))
            }
            "stripes" => {
                let fr = num(0, 8.0)?.round().max(1.0) as i32;
                let along_y = dir_y(&a[1], "x")?;
                Value::Field(Rc::new(noise::par_fill(n, |u, v| noise::stripes(u, v, fr, along_y))))
            }
            "gradient" => {
                let along_y = dir_y(&a[0], "y")?;
                Value::Field(Rc::new(noise::par_fill(n, |u, v| if along_y { v } else { u })))
            }
            "invert" => map1(&self.field(need(0)?, "f")?, &|x| 1.0 - x),
            "remap" => {
                let (lo, hi) = (num(1, 0.0)?, num(2, 1.0)?);
                map1(&self.field(need(0)?, "f")?, &|x| lo + x * (hi - lo))
            }
            "levels" => {
                let (lo, hi) = (num(1, 0.0)?, num(2, 1.0)?);
                let r = (hi - lo).max(1e-6);
                map1(&self.field(need(0)?, "f")?, &|x| ((x - lo) / r).clamp(0.0, 1.0))
            }
            "threshold" => {
                let (t, soft) = (num(1, 0.5)?, num(2, 0.05)?.max(1e-4));
                map1(&self.field(need(0)?, "f")?, &|x| {
                    let s = ((x - (t - soft)) / (2.0 * soft)).clamp(0.0, 1.0);
                    s * s * (3.0 - 2.0 * s)
                })
            }
            "contrast" => {
                let k = num(1, 1.5)?;
                map1(&self.field(need(0)?, "f")?, &|x| ((x - 0.5) * k + 0.5).clamp(0.0, 1.0))
            }
            "pow" => {
                let e = num(1, 2.0)?;
                map1(&self.field(need(0)?, "f")?, &|x| x.max(0.0).powf(e))
            }
            "clamp" => {
                let (lo, hi) = (num(1, 0.0)?, num(2, 1.0)?);
                map1(&self.field(need(0)?, "f")?, &|x| x.clamp(lo, hi))
            }
            "blur" => {
                let r = ((num(1, 0.01)? * n as f32).round() as usize).max(1);
                Value::Field(Rc::new(noise::blur(&self.field(need(0)?, "f")?, n, r)))
            }
            "cavity" | "peaks" => {
                let f = self.field(need(0)?, "f")?;
                let r = ((num(1, 0.03)? * n as f32).round() as usize).max(1);
                let b = noise::blur(&f, n, r);
                let sign = if name == "cavity" { 1.0 } else { -1.0 };
                let mut d: Vec<f32> = b.iter().zip(f.iter()).map(|(m, x)| (sign * (m - x)).max(0.0)).collect();
                let hi = d.iter().cloned().fold(0.0f32, f32::max).max(1e-6);
                d.iter_mut().for_each(|x| *x = (*x / hi).sqrt());
                Value::Field(Rc::new(d))
            }
            "warp" => {
                let f = self.field(need(0)?, "f")?;
                let by = self.field(need(1)?, "by")?;
                let amt = num(2, 0.05)?;
                let inv = 1.0 / n as f32;
                let mut out = vec![0.0; n * n];
                for j in 0..n {
                    for i in 0..n {
                        let (u, v) = ((i as f32 + 0.5) * inv, (j as f32 + 0.5) * inv);
                        let ox = noise::sample(&by, n, u, v) - 0.5;
                        let oy = noise::sample(&by, n, u + 0.37, v + 0.61) - 0.5;
                        out[j * n + i] = noise::sample(&f, n, u + amt * ox, v + amt * oy);
                    }
                }
                Value::Field(Rc::new(out))
            }
            "max" | "min" => {
                let (x, y) = (self.field(need(0)?, "a")?, self.field(need(1)?, "b")?);
                let mx = name == "max";
                Value::Field(Rc::new(x.iter().zip(y.iter()).map(|(p, q)| if mx { p.max(*q) } else { p.min(*q) }).collect()))
            }
            "mix" => {
                let (x, y) = (need(0)?.clone(), need(1)?.clone());
                let t = fieldv(self, 2, 0.5)?;
                match (&x, &y) {
                    (Value::Mat(_), Value::Mat(_)) => return self.builtin("layer", vec![x, y, Value::Field(t)], vec![]),
                    (Value::Color(_) | Value::Str(_), _) | (_, Value::Color(_) | Value::Str(_)) => {
                        let (ca, cb) = (self.color(&x, "a")?, self.color(&y, "b")?);
                        let out = (0..n * n)
                            .map(|k| {
                                let s = t[k];
                                [ca[k][0] + (cb[k][0] - ca[k][0]) * s, ca[k][1] + (cb[k][1] - ca[k][1]) * s, ca[k][2] + (cb[k][2] - ca[k][2]) * s]
                            })
                            .collect();
                        Value::Color(Rc::new(out))
                    }
                    _ => {
                        let (fa, fb) = (self.field(&x, "a")?, self.field(&y, "b")?);
                        Value::Field(Rc::new((0..n * n).map(|k| fa[k] + (fb[k] - fa[k]) * t[k]).collect()))
                    }
                }
            }
            "ramp" => {
                let f = self.field(need(0)?, "f")?;
                let stops: Vec<[f32; 3]> = a[1..]
                    .iter()
                    .enumerate()
                    .filter_map(|(i, v)| v.as_ref().map(|v| (i, v)))
                    .map(|(i, v)| match v {
                        Value::Str(s) => parse_hex(s).ok_or_else(|| format!("\"{s}\" is not a colour (use \"#rrggbb\")")),
                        Value::Color(c) => Ok(c[0]),
                        other => Err(format!("colour stop {} must be a \"#hex\" string, got a {}", i + 1, other.type_name())),
                    })
                    .collect::<Result<_, _>>()?;
                if stops.len() < 2 {
                    return Err("needs a field and at least two colours, e.g. ramp(f, \"#202020\", \"#e0e0e0\")".into());
                }
                let segs = (stops.len() - 1) as f32;
                let out = f
                    .iter()
                    .map(|&x| {
                        let t = x.clamp(0.0, 1.0) * segs;
                        let k = (t.floor() as usize).min(stops.len() - 2);
                        let s = t - k as f32;
                        let (p, q) = (stops[k], stops[k + 1]);
                        [p[0] + (q[0] - p[0]) * s, p[1] + (q[1] - p[1]) * s, p[2] + (q[2] - p[2]) * s]
                    })
                    .collect();
                Value::Color(Rc::new(out))
            }
            "rgb" => Value::Color(Rc::new(vec![[num(0, 0.5)?, num(1, 0.5)?, num(2, 0.5)?]; n * n])),
            "material" => {
                let color = match &a[0] {
                    None => self.color(&Value::Str("#808080".into()), "color")?,
                    Some(v) => self.color(v, "color")?,
                };
                let kind = match &a[5] {
                    None => String::new(),
                    Some(Value::Str(s)) => s.clone(),
                    Some(v) => return Err(format!("'kind' must be a string like \"stone\", got a {}", v.type_name())),
                };
                Value::Mat(Rc::new(Material {
                    color,
                    rough: fieldv(self, 1, 0.5)?,
                    metal: fieldv(self, 2, 0.0)?,
                    height: fieldv(self, 3, 0.5)?,
                    normal_strength: num(4, 1.0)?,
                    kind,
                    base_share: None,
                }))
            }
            "layer" => {
                let base = mat(need(0)?, "base")?;
                let top = mat(need(1)?, "top")?;
                let m = fieldv(self, 2, 1.0)?;
                let lerp = |x: f32, y: f32, t: f32| x + (y - x) * t.clamp(0.0, 1.0);
                let color = (0..n * n)
                    .map(|k| {
                        let (p, q, t) = (base.color[k], top.color[k], m[k]);
                        [lerp(p[0], q[0], t), lerp(p[1], q[1], t), lerp(p[2], q[2], t)]
                    })
                    .collect();
                let mixf = |x: &Field, y: &Field| -> Field { Rc::new((0..n * n).map(|k| lerp(x[k], y[k], m[k])).collect()) };
                let coverage = m.iter().map(|x| x.clamp(0.0, 1.0)).sum::<f32>() / (n * n) as f32;
                let kind = if top.kind.is_empty() { "layer".to_string() } else { top.kind.clone() };
                self.layers.push(LayerLog { kind, coverage });
                // How much of each pixel is still the base kind, so range checks skip the layered parts.
                let base_share = (0..n * n).map(|k| base.base_share.as_ref().map_or(1.0, |b| b[k]) * (1.0 - m[k].clamp(0.0, 1.0))).collect();
                Value::Mat(Rc::new(Material {
                    color: Rc::new(color),
                    rough: mixf(&base.rough, &top.rough),
                    metal: mixf(&base.metal, &top.metal),
                    height: mixf(&base.height, &top.height),
                    normal_strength: lerp(base.normal_strength, top.normal_strength, coverage),
                    kind: base.kind.clone(),
                    base_share: Some(Rc::new(base_share)),
                }))
            }
            "wet" => {
                let m = mat(need(0)?, "m")?;
                let w = fieldv(self, 1, 0.5)?;
                let color = (0..n * n)
                    .map(|k| {
                        let d = 1.0 - 0.35 * w[k].clamp(0.0, 1.0);
                        let c = m.color[k];
                        [c[0] * d, c[1] * d, c[2] * d]
                    })
                    .collect();
                let rough = (0..n * n).map(|k| m.rough[k] * (1.0 - 0.6 * w[k].clamp(0.0, 1.0))).collect();
                Value::Mat(Rc::new(Material { color: Rc::new(color), rough: Rc::new(rough), ..(*m).clone() }))
            }
            "color_of" => Value::Color(mat(need(0)?, "m")?.color.clone()),
            "rough_of" => Value::Field(mat(need(0)?, "m")?.rough.clone()),
            "metal_of" => Value::Field(mat(need(0)?, "m")?.metal.clone()),
            "height_of" => Value::Field(mat(need(0)?, "m")?.height.clone()),
            _ => unreachable!(),
        };
        Ok(v)
    }
}

fn mat(v: &Value, what: &str) -> Result<Rc<Material>, String> {
    match v {
        Value::Mat(m) => Ok(m.clone()),
        other => Err(format!("'{what}' must be a material, got a {} (make one with material(...) or a recipe like stone())", other.type_name())),
    }
}

fn dir_y(v: &Option<Value>, default: &str) -> Result<bool, String> {
    let s = match v {
        None => default.to_string(),
        Some(Value::Str(s)) => s.clone(),
        Some(other) => return Err(format!("'dir' must be \"x\" or \"y\", got a {}", other.type_name())),
    };
    match s.as_str() {
        "x" => Ok(false),
        "y" => Ok(true),
        _ => Err(format!("'dir' must be \"x\" or \"y\", got \"{s}\"")),
    }
}
