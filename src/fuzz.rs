//! Fuzzing without dependencies: random edits of the examples and random calls of every built-in.
//! No script may panic, and none may take long. `cargo test --release fuzz` runs a quick pass;
//! `PATINA_FUZZ=20000 cargo test --release fuzz -- --nocapture` runs a long one.

use crate::engine;
use crate::eval::{Cache, BUILTINS};
use std::time::Instant;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
    fn pick<'a, T>(&mut self, v: &'a [T]) -> &'a T {
        &v[self.below(v.len())]
    }
}

const ATOMS: &[&str] = &[
    "0",
    "1",
    "-1",
    "0.5",
    "1e9",
    "-1e9",
    "1e-9",
    "1e30",
    "-0",
    "nan",
    "inf",
    "99999999999999999999",
    "\"#ff0000\"",
    "\"#zz\"",
    "\"\"",
    "\"stone\"",
    "f",
    "c",
    "m",
    "(",
    ")",
    "[",
    "]",
    ",",
    "=",
    "|",
    "+",
    "-",
    "*",
    "/",
    "\n",
    "#",
    ".",
    "\"",
    "def",
    "out",
    "tile",
];

fn number(r: &mut Rng) -> String {
    match r.below(8) {
        0 => r.pick(&["0", "-1", "1e9", "-1e9", "1e30", "1e-30", "4097", "65536", "-0.0"]).to_string(),
        1 => format!("{}", r.below(10)),
        _ => format!("{:.3}", (r.below(4000) as f32 / 1000.0)),
    }
}

/// A random expression of a value, `depth` calls deep.
fn expr(r: &mut Rng, depth: usize) -> String {
    if depth == 0 || r.below(4) == 0 {
        return match r.below(6) {
            0 => format!("\"#{:06x}\"", r.next() & 0xffffff),
            1 => r.pick(&["f", "c", "m"]).to_string(),
            _ => number(r),
        };
    }
    let (name, params) = r.pick(BUILTINS);
    let mut args = Vec::new();
    for p in params.iter() {
        // A reference picture: the example one (found beside the examples), or none.
        let picture = match *p {
            "like" => Some("\"pictures/brick_wall_02.jpg\"".to_string()),
            "region" => Some(format!("\"{}\"", r.pick(&["0,0,0.5,0.5", "0.2,0.1,0.9,0.8", "0,0,1", "0.5,0.5,0.4,0.9"]))),
            "width" => Some(number(r)),
            _ => None,
        };
        if let Some(v) = picture {
            if r.below(3) == 0 {
                args.push(format!("{p}={v}"));
            }
            continue;
        }
        match r.below(4) {
            0 => {}
            1 => args.push(format!("{p}={}", expr(r, depth - 1))),
            _ => args.push(expr(r, depth - 1)),
        }
    }
    if r.below(10) == 0 {
        args.push(format!("bogus={}", number(r)));
    }
    let call = format!("{name}({})", args.join(", "));
    match r.below(6) {
        0 => format!("{} {} {}", expr(r, depth - 1), r.pick(&["+", "-", "*", "/"]), call),
        1 => format!("{} | {name}()", expr(r, depth - 1)),
        _ => call,
    }
}

fn generated(r: &mut Rng) -> String {
    let mut s = String::new();
    if r.below(3) == 0 {
        s += &format!("tile = {}\n", number(r));
    }
    for v in ["f", "c", "m"] {
        if r.below(2) == 0 {
            s += &format!("{v} = {}\n", expr(r, 3));
        }
    }
    if r.below(4) == 0 {
        s += "def g(x, k=1):\n    x * k\n";
    }
    s += &format!("out = {}\n", expr(r, 4));
    s
}

fn mutated(r: &mut Rng, base: &str) -> String {
    let mut s: Vec<char> = base.chars().collect();
    for _ in 0..1 + r.below(4) {
        let at = r.below(s.len() + 1);
        match r.below(3) {
            0 if at < s.len() => {
                s.remove(at);
            }
            1 => s.splice(at..at, r.pick(ATOMS).chars()).for_each(drop),
            _ => {
                let a = r.below(s.len() + 1);
                let b = (a + r.below(12)).min(s.len());
                let piece: Vec<char> = s[a..b].to_vec();
                s.splice(at.min(s.len())..at.min(s.len()), piece).for_each(drop);
            }
        }
    }
    s.into_iter().collect()
}

#[test]
fn fuzz_no_script_panics_or_hangs() {
    let n: usize = std::env::var("PATINA_FUZZ").ok().and_then(|v| v.parse().ok()).unwrap_or(400);
    let mut bases = Vec::new();
    for e in std::fs::read_dir("examples").unwrap() {
        let path = e.unwrap().path();
        if path.extension().is_some_and(|x| x == "pat") {
            bases.push(std::fs::read_to_string(path).unwrap());
        }
    }
    bases.push(engine::PRELUDE.to_string());
    let mut r = Rng(0x9e37_79b9_7f4a_7c15);
    let mut cache = Cache::default();
    crate::fit::set_base(Some(std::path::Path::new("examples/any.pat")));
    let (mut ok, mut err, mut slowest, mut slowest_src) = (0, 0, 0.0f64, String::new());
    for i in 0..n {
        let src = if i % 2 == 0 {
            generated(&mut r)
        } else {
            let base = r.pick(&bases).clone();
            mutated(&mut r, &base)
        };
        let size = match std::env::var("PATINA_FUZZ_SIZE") {
            Ok(s) => s.parse().unwrap_or(64),
            Err(_) => *r.pick(&[16usize, 32, 64]),
        };
        cache.trim(256 << 20);
        let t = Instant::now();
        let res =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| engine::evaluate(&src, size, 1.0, &mut cache).map(|ev| crate::report::build(&ev.mat, size, &ev.layers))));
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        match res {
            Ok(Ok(_)) => ok += 1,
            Ok(Err(_)) => err += 1,
            Err(p) => {
                let msg = p.downcast_ref::<String>().cloned().or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default();
                panic!("case {i} panicked: {msg}\n--- script ---\n{src}\n--------------");
            }
        }
        if ms > slowest {
            slowest = ms;
            slowest_src = src.clone();
        }
        // Even at these sizes nothing should take long; a hang shows up here.
        assert!(ms < 2000.0, "case {i} took {ms:.0} ms:\n{src}");
    }
    eprintln!("fuzz: {n} scripts, {ok} ran, {err} gave errors, slowest {slowest:.1} ms:\n{slowest_src}");
    assert!(ok > n / 10, "too few fuzz scripts ran ({ok} of {n}); the generator is off");
}
