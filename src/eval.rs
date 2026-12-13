//! Evaluates a program into values. Values are numbers, strings, fields (grayscale images),
//! colours (RGB images) and materials. Arithmetic broadcasts: number -> field -> colour.

use std::collections::HashMap;
use std::sync::Arc;

use crate::material::{parse_hex, ColorField, Field, Material};
use crate::noise;
use crate::par;
use crate::parser::{Arg, Expr, Param, Stmt};
use crate::surface::{MapOp, Mask, MatNode, Word};

#[derive(Clone)]
pub enum Value {
    Num(f32),
    Str(String),
    Field(Field),
    Color(ColorField),
    Mat(Arc<Material>),
    /// A grey value that depends on the model's surface (built from up(), edge(), ...).
    Mask(Arc<Mask>),
    /// A material layered by surface masks.
    SMat(Arc<MatNode>),
}

impl Value {
    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Num(_) => "number",
            Value::Str(_) => "string",
            Value::Field(_) => "field",
            Value::Color(_) => "colour",
            Value::Mat(_) | Value::SMat(_) => "material",
            Value::Mask(_) => "surface mask",
        }
    }
}

struct Def {
    params: Vec<Param>,
    body: Expr,
}

/// One `layer()` call that reached the output, for the coverage report.
/// What a cached step logged, replayed when the step is reused.
#[derive(Clone)]
pub enum Log {
    Layer(String, f32),
    Fit(String),
}

pub struct LayerLog {
    pub kind: String,
    pub coverage: f32,
}

/// Results of earlier built-in calls, keyed by what produced them (the call, its inputs' keys and the
/// size). A resident process keeps it between runs, so editing one line of a script only recomputes the
/// steps that line feeds.
#[derive(Default)]
pub struct Cache {
    /// key -> (value, log line it produced, last run that used it)
    map: HashMap<u64, (Value, Option<Log>, u64)>,
    cells: HashMap<u64, (Arc<noise::CellGrid>, u64)>,
    /// Per-texel maps worked out from a model (sheltered), keyed by the model's bytes, the part, the
    /// bake size and the word's parameter: an unchanged model never casts its rays twice.
    maps: HashMap<u64, (Arc<Vec<f32>>, u64)>,
    bytes: usize,
    run: u64,
    pub hits: usize,
    pub misses: usize,
}

#[allow(dead_code)] // used by the resident server
impl Cache {
    /// Start a new run. If the cache holds more than `budget` bytes, drop what the last run didn't use
    /// (older versions of an edited script), and everything if that is still too much.
    pub fn trim(&mut self, budget: usize) {
        self.run += 1;
        if self.bytes <= budget {
            return;
        }
        let keep = self.run - 1;
        self.map.retain(|_, e| e.2 >= keep);
        self.cells.retain(|_, e| e.1 >= keep);
        self.maps.retain(|_, e| e.1 >= keep);
        self.bytes = self.map.values().map(|e| value_bytes(&e.0)).sum::<usize>()
            + self.cells.values().map(|c| c.0.f1.len() * 12).sum::<usize>()
            + self.maps.values().map(|m| m.0.len() * 4).sum::<usize>();
        if self.bytes > budget {
            self.map.clear();
            self.cells.clear();
            self.maps.clear();
            self.bytes = 0;
        }
    }
    /// A per-texel model map computed by an earlier run, if there is one.
    pub fn model_map(&mut self, key: u64) -> Option<Arc<Vec<f32>>> {
        let run = self.run;
        self.maps.get_mut(&key).map(|e| {
            e.1 = run;
            e.0.clone()
        })
    }
    pub fn keep_model_map(&mut self, key: u64, m: Arc<Vec<f32>>) {
        self.bytes += m.len() * 4;
        self.maps.insert(key, (m, self.run));
    }
    pub fn bytes(&self) -> usize {
        self.bytes
    }
    pub fn entries(&self) -> usize {
        self.map.len()
    }
}

fn value_bytes(v: &Value) -> usize {
    match v {
        Value::Field(f) => f.len() * 4,
        Value::Color(c) => c.len() * 12,
        Value::Mat(m) => m.color.len() * 12 + (m.rough.len() + m.metal.len() + m.height.len()) * 4,
        _ => 16,
    }
}

/// Order-sensitive 64-bit key mixing.
pub fn mix(a: u64, b: u64) -> u64 {
    let mut h = (a ^ 0x9E37_79B9_7F4A_7C15).wrapping_add(b.wrapping_mul(0xBF58_476D_1CE4_E5B9));
    h = (h ^ (h >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h = (h ^ (h >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    h ^ (h >> 31)
}

pub fn hstr(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3))
}

fn key_num(x: f32) -> u64 {
    mix(1, x.to_bits() as u64)
}

type Env = HashMap<String, (Value, u64)>;

pub struct Ctx {
    pub n: usize,
    pub globals: Env,
    pub cache: Cache,
    defs: HashMap<String, Arc<Def>>,
    pub layers: Vec<LayerLog>,
    /// What each fit() call changed, in order.
    pub fits: Vec<String>,
    pub last: Option<String>,
    depth: usize,
    /// Time spent in each built-in call: (name, line, milliseconds).
    pub profile: Vec<(String, usize, f64)>,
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
    ("fit", &["m", "brightness", "rough", "color", "saturation", "spread", "like", "width", "region"]),
    ("bricks", &["rows", "per_row", "mortar", "seed"]),
    ("brick_tone", &["rows", "per_row", "seed"]),
    ("gradient", &["dir"]),
    ("invert", &["f"]),
    ("remap", &["f", "lo", "hi"]),
    ("levels", &["f", "lo", "hi"]),
    ("threshold", &["f", "t", "soft"]),
    ("cover", &["mask", "share", "soft"]),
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
    ("up", &[]),
    ("edge", &["width"]),
    ("crevice", &["width"]),
    ("near_ground", &["height"]),
    ("piece", &["seed"]),
    ("sheltered", &["distance"]),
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
    pub fn with_cache(n: usize, tile: f32, cache: Cache) -> Self {
        let mut globals = HashMap::new();
        globals.insert("tile".to_string(), (Value::Num(tile), key_num(tile)));
        Ctx { n, globals, cache, defs: HashMap::new(), layers: Vec::new(), fits: Vec::new(), last: None, depth: 0, profile: Vec::new() }
    }

    pub fn get(&self, name: &str) -> Option<&Value> {
        self.globals.get(name).map(|x| &x.0)
    }

    pub fn run(&mut self, stmts: &[Stmt], track_last: bool) -> Result<(), String> {
        for s in stmts {
            match s {
                Stmt::Def { name, params, body, line } => {
                    if BUILTINS.iter().any(|b| b.0 == name) {
                        return Err(format!("line {line}: '{name}' is a built-in function; pick another name"));
                    }
                    self.defs.insert(name.clone(), Arc::new(Def { params: params.clone(), body: body.clone() }));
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

    fn eval(&mut self, e: &Expr, locals: &Env) -> Result<(Value, u64), String> {
        match e {
            Expr::Num(n) => Ok((Value::Num(*n), key_num(*n))),
            Expr::Str(s) => Ok((Value::Str(s.clone()), mix(2, hstr(s)))),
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
                self.arith_cached('-', (Value::Num(0.0), key_num(0.0)), v, *line)
            }
            Expr::Bin { op, l, r, line } => {
                let a = self.eval(l, locals)?;
                let b = self.eval(r, locals)?;
                self.arith_cached(*op, a, b, *line)
            }
            Expr::Call { name, args, line } => {
                let (pos, kw) = self.eval_args(args, locals)?;
                if let Some(def) = self.defs.get(name).cloned() {
                    return self.call_def(name, &def, pos, kw, *line);
                }
                let mut key = mix(mix(3, hstr(name)), self.n as u64);
                for (_, k) in &pos {
                    key = mix(key, *k);
                }
                // A step that reads a picture is a new step when the picture changes (or the tile does).
                if name == "fit" {
                    let like = kw.iter().find(|(k, _)| k == "like").map(|(_, v)| &v.0).or(pos.get(6).map(|v| &v.0));
                    if let Some(Value::Str(p)) = like {
                        let path = crate::fit::picture_path(p);
                        let (len, t) = crate::fit::stamp(&path);
                        key = mix(mix(mix(key, hstr(&path.to_string_lossy())), len), t as u64 ^ (t >> 64) as u64);
                        key = mix(key, self.globals.get("tile").map_or(0, |v| v.1));
                    }
                }
                for (kname, (_, k)) in &kw {
                    key = mix(mix(key, hstr(kname)), *k);
                }
                let run = self.cache.run;
                if let Some((v, log, used)) = self.cache.map.get_mut(&key) {
                    *used = run;
                    let v = v.clone();
                    match log {
                        Some(Log::Layer(kind, coverage)) => self.layers.push(LayerLog { kind: kind.clone(), coverage: *coverage }),
                        Some(Log::Fit(s)) => self.fits.push(s.clone()),
                        None => {}
                    }
                    self.cache.hits += 1;
                    self.profile.push((format!("{name} (cached)"), *line, 0.0));
                    return Ok((v, key));
                }
                let t = std::time::Instant::now();
                let layers_before = self.layers.len();
                let fits_before = self.fits.len();
                let pos: Vec<Value> = pos.into_iter().map(|x| x.0).collect();
                let kw: Kw = kw.into_iter().map(|(k, v)| (k, v.0)).collect();
                let r = self.builtin(name, pos, kw);
                self.profile.push((name.clone(), *line, t.elapsed().as_secs_f64() * 1000.0));
                let v = r.map_err(|m| if m.starts_with("line ") { m } else { format!("line {line}: {name}(): {m}") })?;
                let log = match self.layers.get(layers_before) {
                    Some(l) => Some(Log::Layer(l.kind.clone(), l.coverage)),
                    None => self.fits.get(fits_before).map(|f| Log::Fit(f.clone())),
                };
                self.cache.misses += 1;
                self.cache.bytes += value_bytes(&v);
                self.cache.map.insert(key, (v.clone(), log, self.cache.run));
                Ok((v, key))
            }
        }
    }

    fn arith_cached(&mut self, op: char, a: (Value, u64), b: (Value, u64), line: usize) -> Result<(Value, u64), String> {
        let key = mix(mix(mix(4, op as u64), a.1), mix(b.1, self.n as u64));
        if let (Value::Num(_), Value::Num(_)) = (&a.0, &b.0) {
            return Ok((self.arith(op, a.0, b.0, line)?, key));
        }
        let run = self.cache.run;
        if let Some((v, _, used)) = self.cache.map.get_mut(&key) {
            *used = run;
            self.cache.hits += 1;
            return Ok((v.clone(), key));
        }
        let t = std::time::Instant::now();
        let v = self.arith(op, a.0, b.0, line)?;
        self.profile.push((format!("'{op}'"), line, t.elapsed().as_secs_f64() * 1000.0));
        self.cache.misses += 1;
        self.cache.bytes += value_bytes(&v);
        self.cache.map.insert(key, (v.clone(), None, self.cache.run));
        Ok((v, key))
    }

    fn eval_args(&mut self, args: &[Arg], locals: &Env) -> Result<(Vec<(Value, u64)>, Vec<(String, (Value, u64))>), String> {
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

    fn call_def(&mut self, name: &str, def: &Def, pos: Vec<(Value, u64)>, kw: Vec<(String, (Value, u64))>, line: usize) -> Result<(Value, u64), String> {
        if self.depth > 64 {
            return Err(format!("line {line}: recipes nested more than 64 deep (is '{name}' calling itself?)"));
        }
        if pos.len() > def.params.len() {
            return Err(format!("line {line}: {name}() takes {} arguments, got {}", def.params.len(), pos.len()));
        }
        let mut locals: Env = HashMap::new();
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

    /// A surface-layered material shown on the flat tile, with every surface word at its stand-in value.
    pub fn flatten(&mut self, node: &MatNode) -> Result<Arc<Material>, String> {
        let n = self.n;
        let v = match node {
            MatNode::Tile(m) => return Ok(m.clone()),
            MatNode::Layer { base, top, mask } => {
                let (b, t) = (self.flatten(base)?, self.flatten(top)?);
                self.builtin("layer", vec![Value::Mat(b), Value::Mat(t), Value::Field(mask.on_tile(n))], vec![])?
            }
            MatNode::Wet { m, amount } => {
                let m = self.flatten(m)?;
                self.builtin("wet", vec![Value::Mat(m), Value::Field(amount.on_tile(n))], vec![])?
            }
        };
        mat(&v, "material")
    }

    // ---------- conversions ----------

    fn field(&self, v: &Value, what: &str) -> Result<Field, String> {
        match v {
            Value::Num(x) => {
                let x = *x;
                Ok(Arc::new(par::map(self.n * self.n, |_| x)))
            }
            Value::Field(f) => Ok(f.clone()),
            Value::Mask(_) => Err(format!(
                "'{what}' got a surface mask (up, edge, crevice, near_ground or piece), which exists only on a model; use it as a layer mask or wet amount, or apply this step to the pattern before combining it with the word"
            )),
            other => Err(format!("'{what}' must be a number or a field, got a {}", other.type_name())),
        }
    }

    fn color(&self, v: &Value, what: &str) -> Result<ColorField, String> {
        match v {
            Value::Num(x) => {
                let x = *x;
                Ok(Arc::new(par::map(self.n * self.n, |_| [x; 3])))
            }
            Value::Field(f) => Ok(Arc::new(par::map(f.len(), |k| [f[k]; 3]))),
            Value::Color(c) => Ok(c.clone()),
            Value::Str(s) => match parse_hex(s) {
                Some(c) => Ok(Arc::new(par::map(self.n * self.n, |_| c))),
                None => Err(format!("'{what}': \"{s}\" is not a colour (use \"#rrggbb\" or \"#rgb\")")),
            },
            Value::Mat(_) | Value::SMat(_) => Err(format!("'{what}' must be a colour, got a material (use color_of(m))")),
            Value::Mask(_) => Err(format!("'{what}' must be a colour, got a surface mask; surface words (up, edge, ...) only go in layer masks and wet amounts")),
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
        if matches!(a, Value::Mask(_)) || matches!(b, Value::Mask(_)) {
            let (ma, mb) = (to_mask(&a, "left side").map_err(|m| format!("line {line}: {m}"))?, to_mask(&b, "right side").map_err(|m| format!("line {line}: {m}"))?);
            return Ok(Value::Mask(Arc::new(Mask::Bin(op, ma, mb))));
        }
        if matches!(a, Value::Mat(_) | Value::SMat(_)) || matches!(b, Value::Mat(_) | Value::SMat(_)) {
            return Err(format!("line {line}: can't use '{op}' on materials; combine them with layer(base, top, mask) or mix(a, b, t)"));
        }
        if let (Value::Num(x), Value::Num(y)) = (&a, &b) {
            return Ok(Value::Num(f(*x, *y)));
        }
        let colorish = |v: &Value| matches!(v, Value::Color(_) | Value::Str(_));
        if colorish(&a) || colorish(&b) {
            let ca = self.color(&a, "left side").map_err(|m| format!("line {line}: {m}"))?;
            let cb = self.color(&b, "right side").map_err(|m| format!("line {line}: {m}"))?;
            let out = par::map(ca.len(), |k| {
                let (p, q) = (ca[k], cb[k]);
                [f(p[0], q[0]), f(p[1], q[1]), f(p[2], q[2])]
            });
            return Ok(Value::Color(Arc::new(out)));
        }
        // A number on one side: map the field directly instead of spreading the number into an image.
        match (&a, &b) {
            (Value::Field(fa), Value::Num(y)) => {
                let y = *y;
                return Ok(Value::Field(Arc::new(par::map(fa.len(), |k| f(fa[k], y)))));
            }
            (Value::Num(x), Value::Field(fb)) => {
                let x = *x;
                return Ok(Value::Field(Arc::new(par::map(fb.len(), |k| f(x, fb[k])))));
            }
            _ => {}
        }
        let fa = self.field(&a, "left side").map_err(|m| format!("line {line}: {m}"))?;
        let fb = self.field(&b, "right side").map_err(|m| format!("line {line}: {m}"))?;
        Ok(Value::Field(Arc::new(par::map(fa.len(), |k| f(fa[k], fb[k])))))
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
                Some(Value::Num(x)) if x.is_finite() => Ok(*x),
                Some(Value::Num(x)) => Err(format!("'{}' is {x}; it must be a finite number", params[i])),
                Some(v) => Err(format!("'{}' must be a number, got a {}", params[i], v.type_name())),
            }
        };
        let need = |i: usize| -> Result<&Value, String> { a[i].as_ref().ok_or_else(|| format!("needs '{}'", params[i])) };
        let freq = |scale: f32, s: f32| -> i32 {
            let f = (scale * s).round();
            if f.is_finite() {
                f.clamp(1.0, 4096.0) as i32
            } else {
                1
            }
        };
        let fieldv = |me: &Ctx, i: usize, d: f32| -> Result<Field, String> {
            match &a[i] {
                None => Ok(Arc::new(par::map(n * n, |_| d))),
                Some(v) => me.field(v, params[i]),
            }
        };
        let map1 = |f: &Field, g: &(dyn Fn(f32) -> f32 + Sync)| -> Value { Value::Field(Arc::new(par::map(f.len(), |k| g(f[k])))) };

        let v = match name {
            "noise" | "ridged" => {
                let (scale, oct, seed, gain) = (num(0, 4.0)?, num(1, 1.0)?.max(1.0) as u32, num(2, 0.0)? as u32, num(3, 0.5)?);
                let (fx, fy) = (freq(scale, num(4, 1.0)?), freq(scale, num(5, 1.0)?));
                let ridged = name == "ridged";
                let mut f = noise::fbm_field(n, fx, fy, oct.min(12), gain, seed, ridged);
                noise::normalize(&mut f);
                Value::Field(Arc::new(f))
            }
            "cells" | "voronoi" | "cracks" => {
                let width = if name == "cracks" { num(1, 0.06)? } else { 0.0 };
                let o = usize::from(name == "cracks");
                let (scale, seed, jitter) = (num(0, 4.0)?, num(1 + o, 0.0)? as u32, num(2 + o, 1.0)?.clamp(0.0, 1.0));
                let (fx, fy) = (freq(scale, num(3 + o, 1.0)?), freq(scale, num(4 + o, 1.0)?));
                if fx as usize * fy as usize > 4_000_000 {
                    return Err(format!("{fx}x{fy} cells is too many (at most 4 million); lower the scale"));
                }
                // cells(), voronoi() and cracks() with the same scale, seed and jitter share one grid.
                let gkey = mix(mix(mix(5, n as u64), mix(fx as u64, fy as u64)), mix(jitter.to_bits() as u64, seed as u64));
                let run = self.cache.run;
                let grid = match self.cache.cells.get_mut(&gkey) {
                    Some(g) => {
                        g.1 = run;
                        g.0.clone()
                    }
                    None => {
                        let g = Arc::new(noise::cell_grid(n, fx, fy, jitter, seed));
                        self.cache.bytes += n * n * 12;
                        self.cache.cells.insert(gkey, (g.clone(), run));
                        g
                    }
                };
                let mut f = match name {
                    "cells" => grid.tone.clone(),
                    "voronoi" => grid.f1.clone(),
                    _ => {
                        let w = width.max(1e-4);
                        par::map(n * n, |k| {
                            let t = ((grid.f2[k] - grid.f1[k]) / w).clamp(0.0, 1.0);
                            1.0 - t * t * (3.0 - 2.0 * t)
                        })
                    }
                };
                if name != "cracks" {
                    noise::normalize(&mut f);
                }
                Value::Field(Arc::new(f))
            }
            "stripes" => {
                let fr = num(0, 8.0)?.round().clamp(1.0, 4096.0) as i32;
                let along_y = dir_y(&a[1], "x")?;
                Value::Field(Arc::new(noise::par_fill(n, |u, v| noise::stripes(u, v, fr, along_y))))
            }
            "bricks" | "brick_tone" => {
                let rows = num(0, 14.0)?.round().clamp(2.0, 2048.0) as i32;
                let rows = rows + rows % 2;
                let per_row = num(1, 4.0)?.round().clamp(1.0, 2048.0) as i32;
                let joints = name == "bricks";
                let (mortar, seed) = if joints { (num(2, 0.12)?.clamp(0.0, 0.9), num(3, 0.0)? as u32) } else { (0.0, num(2, 0.0)? as u32) };
                Value::Field(Arc::new(noise::par_fill(n, |u, v| {
                    let (j, t) = noise::bricks(u, v, rows, per_row, mortar, seed);
                    if joints {
                        j
                    } else {
                        t
                    }
                })))
            }
            "gradient" => {
                let along_y = dir_y(&a[0], "y")?;
                Value::Field(Arc::new(noise::par_fill(n, |u, v| if along_y { v } else { u })))
            }
            "invert" | "remap" | "levels" | "threshold" | "contrast" | "pow" | "clamp" => {
                let op = match name {
                    "invert" => MapOp::Invert,
                    "remap" => MapOp::Remap(num(1, 0.0)?, num(2, 1.0)?),
                    "levels" => MapOp::Levels(num(1, 0.0)?, num(2, 1.0)?),
                    "threshold" => MapOp::Threshold(num(1, 0.5)?, num(2, 0.05)?.max(1e-4)),
                    "contrast" => MapOp::Contrast(num(1, 1.5)?),
                    "pow" => MapOp::Pow(num(1, 2.0)?),
                    _ => {
                        let (lo, hi) = (num(1, 0.0)?, num(2, 1.0)?);
                        if lo > hi {
                            return Err(format!("lo ({lo}) is above hi ({hi}); swap them"));
                        }
                        MapOp::Clamp(lo, hi)
                    }
                };
                match need(0)? {
                    Value::Mask(m) => Value::Mask(Arc::new(Mask::Map(op, m.clone()))),
                    v => map1(&self.field(v, "f")?, &|x| op.apply(x)),
                }
            }
            "up" | "edge" | "crevice" | "near_ground" | "piece" | "sheltered" => {
                let (word, param, seed) = match name {
                    "up" => (Word::Up, 0.0, 0),
                    "edge" => (Word::Edge, num(0, 0.02)?.max(1e-4), 0),
                    "crevice" => (Word::Crevice, num(0, 0.02)?.max(1e-4), 0),
                    "near_ground" => (Word::NearGround, num(0, 0.3)?.max(1e-4), 0),
                    "sheltered" => (Word::Sheltered, num(0, 0.3)?.clamp(1e-3, 100.0), 0),
                    _ => (Word::Piece, 0.0, num(0, 0.0)? as u32),
                };
                Value::Mask(Arc::new(Mask::Word(word, param, seed)))
            }
            "cover" => {
                let share = num(1, 0.3)?.clamp(0.0, 1.0);
                let soft = num(2, 0.05)?.clamp(1e-4, 1.0);
                match need(0)? {
                    // A pattern: pick the threshold here, on the tile.
                    Value::Field(f) => {
                        let t = crate::surface::quantile_for(&mut f.to_vec(), share);
                        Value::Field(Arc::new(par::map(n * n, |k| MapOp::Threshold(t, soft).apply(f[k]))))
                    }
                    Value::Mask(m) => Value::Mask(Arc::new(Mask::Cover(m.clone(), share, soft))),
                    other => return Err(format!("cover() takes a field or surface mask, got a {}", other.type_name())),
                }
            }
            "blur" => {
                let r = ((num(1, 0.01)?.clamp(0.0, 1.0) * n as f32).round() as usize).clamp(1, n.max(2) / 2);
                Value::Field(Arc::new(noise::blur(&self.field(need(0)?, "f")?, n, r)))
            }
            "cavity" | "peaks" => {
                let f = self.field(need(0)?, "f")?;
                let r = ((num(1, 0.03)?.clamp(0.0, 1.0) * n as f32).round() as usize).clamp(1, n.max(2) / 2);
                let b = noise::blur(&f, n, r);
                let sign = if name == "cavity" { 1.0 } else { -1.0 };
                let d = par::map(n * n, |k| (sign * (b[k] - f[k])).max(0.0));
                let hi = par::reduce(d.len(), 65536, |s, e| d[s..e].iter().cloned().fold(0.0f32, f32::max), f32::max, 0.0).max(1e-6);
                Value::Field(Arc::new(par::map(n * n, |k| (d[k] / hi).sqrt())))
            }
            "warp" => {
                let f = self.field(need(0)?, "f")?;
                let by = self.field(need(1)?, "by")?;
                let amt = num(2, 0.05)?;
                let out = noise::par_fill(n, |u, v| {
                    let ox = noise::sample(&by, n, u, v) - 0.5;
                    let oy = noise::sample(&by, n, u + 0.37, v + 0.61) - 0.5;
                    noise::sample(&f, n, u + amt * ox, v + amt * oy)
                });
                Value::Field(Arc::new(out))
            }
            "max" | "min" if matches!(need(0)?, Value::Mask(_)) || matches!(need(1)?, Value::Mask(_)) => {
                let (x, y) = (to_mask(need(0)?, "a")?, to_mask(need(1)?, "b")?);
                Value::Mask(Arc::new(if name == "max" { Mask::Max(x, y) } else { Mask::Min(x, y) }))
            }
            "max" | "min" => {
                let (x, y) = (self.field(need(0)?, "a")?, self.field(need(1)?, "b")?);
                let mx = name == "max";
                Value::Field(Arc::new(par::map(n * n, |k| if mx { x[k].max(y[k]) } else { x[k].min(y[k]) })))
            }
            "mix" => {
                let (x, y) = (need(0)?.clone(), need(1)?.clone());
                let surfacey = |v: &Option<Value>| matches!(v, Some(Value::Mask(_) | Value::SMat(_)));
                if surfacey(&a[0]) || surfacey(&a[1]) || surfacey(&a[2]) {
                    let t = a[2].clone().unwrap_or(Value::Num(0.5));
                    return match (&x, &y) {
                        (Value::Mat(_) | Value::SMat(_), Value::Mat(_) | Value::SMat(_)) => self.builtin("layer", vec![x, y, t], vec![]),
                        _ => Ok(Value::Mask(Arc::new(Mask::Mix(to_mask(&x, "a")?, to_mask(&y, "b")?, to_mask(&t, "t")?)))),
                    };
                }
                let t = fieldv(self, 2, 0.5)?;
                match (&x, &y) {
                    (Value::Mat(_), Value::Mat(_)) => return self.builtin("layer", vec![x, y, Value::Field(t)], vec![]),
                    (Value::Color(_) | Value::Str(_), _) | (_, Value::Color(_) | Value::Str(_)) => {
                        let (ca, cb) = (self.color(&x, "a")?, self.color(&y, "b")?);
                        let out = par::map(n * n, |k| {
                            let s = t[k];
                            [ca[k][0] + (cb[k][0] - ca[k][0]) * s, ca[k][1] + (cb[k][1] - ca[k][1]) * s, ca[k][2] + (cb[k][2] - ca[k][2]) * s]
                        });
                        Value::Color(Arc::new(out))
                    }
                    _ => {
                        let (fa, fb) = (self.field(&x, "a")?, self.field(&y, "b")?);
                        Value::Field(Arc::new(par::map(n * n, |k| fa[k] + (fb[k] - fa[k]) * t[k])))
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
                let out = par::map(f.len(), |i| {
                    let t = f[i].clamp(0.0, 1.0) * segs;
                    let k = (t.floor() as usize).min(stops.len() - 2);
                    let s = t - k as f32;
                    let (p, q) = (stops[k], stops[k + 1]);
                    [p[0] + (q[0] - p[0]) * s, p[1] + (q[1] - p[1]) * s, p[2] + (q[2] - p[2]) * s]
                });
                Value::Color(Arc::new(out))
            }
            "rgb" => {
                let c = [num(0, 0.5)?, num(1, 0.5)?, num(2, 0.5)?];
                Value::Color(Arc::new(par::map(n * n, |_| c)))
            }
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
                Value::Mat(Arc::new(Material {
                    color,
                    rough: fieldv(self, 1, 0.5)?,
                    metal: fieldv(self, 2, 0.0)?,
                    height: fieldv(self, 3, 0.5)?,
                    normal_strength: num(4, 1.0)?,
                    kind,
                    base_share: None,
                }))
            }
            "layer" if matches!(need(0)?, Value::SMat(_)) || matches!(need(1)?, Value::SMat(_)) || matches!(a[2], Some(Value::Mask(_))) => {
                let mask = match &a[2] {
                    None => Arc::new(Mask::Num(1.0)),
                    Some(v) => to_mask(v, "mask")?,
                };
                Value::SMat(Arc::new(MatNode::Layer { base: node(need(0)?, "base")?, top: node(need(1)?, "top")?, mask }))
            }
            "wet" if matches!(need(0)?, Value::SMat(_)) || matches!(a[1], Some(Value::Mask(_))) => {
                let amount = match &a[1] {
                    None => Arc::new(Mask::Num(0.5)),
                    Some(v) => to_mask(v, "amount")?,
                };
                Value::SMat(Arc::new(MatNode::Wet { m: node(need(0)?, "m")?, amount }))
            }
            "layer" => {
                let base = mat(need(0)?, "base")?;
                let top = mat(need(1)?, "top")?;
                let m = fieldv(self, 2, 1.0)?;
                let lerp = |x: f32, y: f32, t: f32| x + (y - x) * t.clamp(0.0, 1.0);
                let color = par::map(n * n, |k| {
                    let (p, q, t) = (base.color[k], top.color[k], m[k]);
                    [lerp(p[0], q[0], t), lerp(p[1], q[1], t), lerp(p[2], q[2], t)]
                });
                let mixf = |x: &Field, y: &Field| -> Field { Arc::new(par::map(n * n, |k| lerp(x[k], y[k], m[k]))) };
                let coverage = (par::reduce(n * n, 65536, |s, e| m[s..e].iter().map(|x| x.clamp(0.0, 1.0) as f64).sum::<f64>(), |a, b| a + b, 0.0) / (n * n) as f64) as f32;
                let kind = if top.kind.is_empty() { "layer".to_string() } else { top.kind.clone() };
                self.layers.push(LayerLog { kind, coverage });
                // How much of each pixel is still the base kind, so range checks skip the layered parts.
                let bs = base.base_share.clone();
                let base_share = par::map(n * n, |k| bs.as_ref().map_or(1.0, |b| b[k]) * (1.0 - m[k].clamp(0.0, 1.0)));
                Value::Mat(Arc::new(Material {
                    color: Arc::new(color),
                    rough: mixf(&base.rough, &top.rough),
                    metal: mixf(&base.metal, &top.metal),
                    height: mixf(&base.height, &top.height),
                    normal_strength: lerp(base.normal_strength, top.normal_strength, coverage),
                    kind: base.kind.clone(),
                    base_share: Some(Arc::new(base_share)),
                }))
            }
            "wet" => {
                let m = mat(need(0)?, "m")?;
                let w = fieldv(self, 1, 0.5)?;
                let color = par::map(n * n, |k| {
                    let d = 1.0 - 0.35 * w[k].clamp(0.0, 1.0);
                    let c = m.color[k];
                    [c[0] * d, c[1] * d, c[2] * d]
                });
                let rough = par::map(n * n, |k| m.rough[k] * (1.0 - 0.6 * w[k].clamp(0.0, 1.0)));
                Value::Mat(Arc::new(Material { color: Arc::new(color), rough: Arc::new(rough), ..(*m).clone() }))
            }
            "fit" => {
                let m = match need(0)? {
                    Value::SMat(_) => return Err("fit() works on a material before layers placed by surface words: fit the recipe first, e.g. stone() | fit(brightness=120) | layer(moss(), up())".into()),
                    v => mat(v, "m")?,
                };
                let opt = |i: usize| -> Result<Option<f32>, String> { if a[i].is_some() { num(i, 0.0).map(Some) } else { Ok(None) } };
                let color = match &a[3] {
                    None => None,
                    Some(Value::Str(s)) => Some(parse_hex(s).ok_or_else(|| format!("\"{s}\" is not a colour (use \"#rrggbb\")"))?),
                    Some(other) => return Err(format!("'color' must be a \"#hex\" string, got a {}", other.type_name())),
                };
                let mut t = crate::fit::Targets { brightness: opt(1)?, rough: opt(2)?, color, saturation: opt(4)?, spread: opt(5)?, ..Default::default() };
                let like = match &a[6] {
                    None => {
                        if a[7].is_some() || a[8].is_some() {
                            return Err("width= and region= describe a reference picture: give it with like=\"picture.png\"".into());
                        }
                        None
                    }
                    Some(Value::Str(path)) => {
                        let region = match &a[8] {
                            None => None,
                            Some(Value::Str(r)) => {
                                let v: Vec<f32> = r.split([',', ' ']).filter(|x| !x.is_empty()).map(|x| x.trim().parse::<f32>()).collect::<Result<_, _>>().map_err(|_| format!("region=\"{r}\": write it as \"x0,y0,x1,y1\", shares 0..1 of the picture"))?;
                                Some(<[f32; 4]>::try_from(v).map_err(|_| format!("region=\"{r}\" needs four numbers: x0,y0,x1,y1 as shares 0..1 of the picture"))?)
                            }
                            Some(other) => return Err(format!("'region' must be a string \"x0,y0,x1,y1\", got a {}", other.type_name())),
                        };
                        let width = opt(7)?;
                        if width.is_some_and(|w| w <= 0.0) {
                            return Err("width= is the metres the picture shows across, so it must be above 0".into());
                        }
                        let tp = std::time::Instant::now();
                        let pic = crate::fit::picture(path, region)?;
                        if std::env::var("PATINA_TIMING").is_ok() {
                            eprintln!("  fit: picture in {:.1}ms", tp.elapsed().as_secs_f64() * 1000.0);
                        }
                        // The picture's numbers, unless a target was given outright.
                        if t.color.is_none() {
                            t.color = Some(match t.brightness.take() {
                                Some(b) => crate::fit::with_brightness(pic.mean, b),
                                None => pic.mean,
                            });
                        }
                        // Its colours by brightness rank; spread and saturation follow from them.
                        t.palette = Some(pic.palette.clone());
                        let name = std::path::Path::new(path).file_name().map_or_else(|| path.clone(), |f| f.to_string_lossy().to_string());
                        let tile = match self.get("tile") {
                            Some(Value::Num(x)) => *x,
                            _ => 1.0,
                        };
                        Some(crate::fit::Like { pic, name, width, tile })
                    }
                    Some(other) => return Err(format!("'like' must be a picture's path as a string, got a {}", other.type_name())),
                };
                let (fitted, said) = crate::fit::fit(&m, n, t, like.as_ref())?;
                self.fits.push(said);
                Value::Mat(Arc::new(fitted))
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

fn to_mask(v: &Value, what: &str) -> Result<Arc<Mask>, String> {
    match v {
        Value::Num(x) => Ok(Arc::new(Mask::Num(*x))),
        Value::Field(f) => Ok(Arc::new(Mask::Tile(f.clone()))),
        Value::Mask(m) => Ok(m.clone()),
        other => Err(format!("'{what}' must be a number, field or surface mask to combine with a surface word, got a {}", other.type_name())),
    }
}

fn node(v: &Value, what: &str) -> Result<Arc<MatNode>, String> {
    match v {
        Value::Mat(m) => Ok(Arc::new(MatNode::Tile(m.clone()))),
        Value::SMat(n) => Ok(n.clone()),
        other => Err(format!("'{what}' must be a material, got a {}", other.type_name())),
    }
}

fn mat(v: &Value, what: &str) -> Result<Arc<Material>, String> {
    match v {
        Value::Mat(m) => Ok(m.clone()),
        Value::SMat(_) => Err(format!("'{what}' is layered by surface words (up, edge, ...), so it has no single image; this step works only on materials without them")),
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
