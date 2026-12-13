//! A small persistent thread pool. Starting threads costs tens of microseconds each on Windows, and a
//! script makes dozens of parallel calls, so workers are started once and reused.
//!
//! Work is handed out in fixed-size pieces through an atomic counter, so results never depend on which
//! thread ran what: output is identical for any thread count.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

type Job = Box<dyn FnOnce() + Send + 'static>;

struct Pool {
    tx: Mutex<Sender<Job>>,
    workers: usize,
}

fn pool() -> &'static Pool {
    static POOL: OnceLock<Pool> = OnceLock::new();
    POOL.get_or_init(|| {
        let workers = threads().saturating_sub(1);
        let (tx, rx) = channel::<Job>();
        let rx = Arc::new(Mutex::new(rx));
        for _ in 0..workers {
            let rx = rx.clone();
            std::thread::spawn(move || loop {
                let job = match rx.lock().unwrap().recv() {
                    Ok(j) => j,
                    Err(_) => return,
                };
                job();
            });
        }
        Pool { tx: Mutex::new(tx), workers }
    })
}

/// Start the worker threads now (so their start-up isn't charged to the first real job).
pub fn warm() {
    let _ = pool();
}

/// Threads to use: PATINA_THREADS if set, otherwise every core (at most 64).
pub fn threads() -> usize {
    static N: OnceLock<usize> = OnceLock::new();
    *N.get_or_init(|| {
        std::env::var("PATINA_THREADS").ok().and_then(|s| s.parse().ok()).unwrap_or_else(|| std::thread::available_parallelism().map(|x| x.get()).unwrap_or(4)).clamp(1, 64)
    })
}

/// Run `f(start, end)` over 0..total in pieces of `grain`, on all threads, and wait for all of it.
pub fn for_range(total: usize, grain: usize, f: &(dyn Fn(usize, usize) + Sync)) {
    let grain = grain.max(1);
    let pieces = total.div_ceil(grain);
    let p = pool();
    if pieces <= 1 || p.workers == 0 {
        let mut s = 0;
        while s < total {
            f(s, (s + grain).min(total));
            s += grain;
        }
        return;
    }
    let next = AtomicUsize::new(0);
    let panicked = AtomicBool::new(false);
    let run = || loop {
        let s = next.fetch_add(grain, Ordering::Relaxed);
        if s >= total {
            break;
        }
        if catch_unwind(AssertUnwindSafe(|| f(s, (s + grain).min(total)))).is_err() {
            panicked.store(true, Ordering::Relaxed);
        }
    };
    let helpers = p.workers.min(pieces - 1);
    // (finished, active): helpers that start after the caller has finished do nothing, and the caller
    // only waits for helpers that actually started. So the caller never waits on a job still sitting in
    // the queue, and nested or concurrent calls can't deadlock.
    let state = Arc::new((Mutex::new((false, 0usize)), Condvar::new()));
    {
        let run_ref: &(dyn Fn() + Sync) = &run;
        // SAFETY: a helper only calls `run_static` after registering as active while `finished` is
        // false, and the caller waits (below) until no helper is active before returning, so the
        // borrowed closure outlives every call.
        let run_static: &'static (dyn Fn() + Sync) = unsafe { std::mem::transmute(run_ref) };
        let tx = p.tx.lock().unwrap();
        for _ in 0..helpers {
            let state = state.clone();
            tx.send(Box::new(move || {
                let (m, c) = &*state;
                {
                    let mut st = m.lock().unwrap();
                    if st.0 {
                        return;
                    }
                    st.1 += 1;
                }
                run_static();
                let mut st = m.lock().unwrap();
                st.1 -= 1;
                if st.1 == 0 {
                    c.notify_all();
                }
            }))
            .expect("thread pool stopped");
        }
    }
    run();
    let (m, c) = &*state;
    let mut st = m.lock().unwrap();
    st.0 = true;
    while st.1 > 0 {
        st = c.wait(st).unwrap();
    }
    if panicked.load(Ordering::Relaxed) {
        panic!("a worker thread panicked");
    }
}

/// Raw pointer that may cross threads; each piece writes a disjoint range.
struct Ptr<T>(*mut T);
impl<T> Clone for Ptr<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for Ptr<T> {}
unsafe impl<T> Send for Ptr<T> {}
unsafe impl<T> Sync for Ptr<T> {}

/// Build a Vec of `len` items in parallel, `f(k)` for each index.
pub fn map<T: Copy + Send + Sync>(len: usize, f: impl Fn(usize) -> T + Sync) -> Vec<T> {
    map_grain(len, (len / (threads() * 4)).max(4096), f)
}

/// `map` with pieces of `grain` items: small for costly items (ray casts), so the work stays balanced.
pub fn map_grain<T: Copy + Send + Sync>(len: usize, grain: usize, f: impl Fn(usize) -> T + Sync) -> Vec<T> {
    // Not zero-filled first: every slot is written exactly once below, by the thread that owns it, so
    // the memory is also first touched on the thread that uses it.
    let mut out: Vec<T> = Vec::with_capacity(len);
    let ptr = Ptr(out.as_mut_ptr());
    let grain = grain.max(1);
    for_range(len, grain, &|s, e| {
        let p = ptr;
        for k in s..e {
            // SAFETY: pieces are disjoint and within capacity; each slot is written before set_len.
            unsafe { p.0.add(k).write(f(k)) };
        }
    });
    // SAFETY: for_range returns only after every piece has run (it re-panics if any panicked).
    unsafe { out.set_len(len) };
    out
}

/// Fill rows of an n-wide image in parallel: `f(j, row)` writes row j.
pub fn rows<T: Send + Sync>(data: &mut [T], width: usize, f: impl Fn(usize, &mut [T]) + Sync) {
    let height = data.len() / width.max(1);
    let ptr = Ptr(data.as_mut_ptr());
    let grain = (height / (threads() * 4)).max(1);
    for_range(height, grain, &|s, e| {
        let p = ptr;
        for j in s..e {
            // SAFETY: each row is a disjoint slice inside `data`.
            let row = unsafe { std::slice::from_raw_parts_mut(p.0.add(j * width), width) };
            f(j, row);
        }
    });
}

/// Parallel reduction: `f(start, end)` returns a partial result for each piece, combined with `join`.
pub fn reduce<T: Send>(total: usize, grain: usize, f: impl Fn(usize, usize) -> T + Sync, join: impl Fn(T, T) -> T, empty: T) -> T {
    let parts: Mutex<Vec<(usize, T)>> = Mutex::new(Vec::new());
    for_range(total, grain, &|s, e| {
        let r = f(s, e);
        parts.lock().unwrap().push((s, r));
    });
    let mut parts = parts.into_inner().unwrap();
    parts.sort_by_key(|p| p.0); // fixed order, so float sums are the same on every run
    parts.into_iter().fold(empty, |acc, (_, r)| join(acc, r))
}
