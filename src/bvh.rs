//! A bounding-volume hierarchy over a model's triangles, for occlusion rays (`sheltered()`).

pub struct Bvh {
    nodes: Vec<Node>,
    tris: Vec<[[f32; 3]; 3]>,
}

struct Node {
    lo: [f32; 3],
    hi: [f32; 3],
    /// Leaf: first triangle and count. Inner: left child index (right is left + 1) and count 0.
    start: u32,
    count: u32,
}

const LEAF: usize = 4;

impl Bvh {
    pub fn new(mut tris: Vec<[[f32; 3]; 3]>) -> Bvh {
        tris.retain(|t| t.iter().all(|v| v.iter().all(|x| x.is_finite())));
        let mut nodes = Vec::with_capacity(tris.len() * 2 / LEAF + 1);
        nodes.push(Node { lo: [0.0; 3], hi: [0.0; 3], start: 0, count: 0 });
        let n = tris.len();
        build(&mut nodes, &mut tris, 0, 0, n, 0);
        Bvh { nodes, tris }
    }

    /// Distance to the nearest triangle hit along `d` (unit) from `o`, if closer than `tmax`.
    pub fn hit(&self, o: [f32; 3], d: [f32; 3], tmax: f32) -> Option<f32> {
        self.nearest(o, d, tmax).map(|h| h.0)
    }

    /// The nearest hit's distance and its triangle's unit normal (either side).
    pub fn hit_normal(&self, o: [f32; 3], d: [f32; 3], tmax: f32) -> Option<(f32, [f32; 3])> {
        self.nearest(o, d, tmax).map(|(h, i)| {
            let t = &self.tris[i];
            let e1 = [t[1][0] - t[0][0], t[1][1] - t[0][1], t[1][2] - t[0][2]];
            let e2 = [t[2][0] - t[0][0], t[2][1] - t[0][1], t[2][2] - t[0][2]];
            let n = [e1[1] * e2[2] - e1[2] * e2[1], e1[2] * e2[0] - e1[0] * e2[2], e1[0] * e2[1] - e1[1] * e2[0]];
            let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt().max(1e-30);
            (h, [n[0] / l, n[1] / l, n[2] / l])
        })
    }

    fn nearest(&self, o: [f32; 3], d: [f32; 3], tmax: f32) -> Option<(f32, usize)> {
        if self.tris.is_empty() {
            return None;
        }
        let inv = d.map(|x| if x.abs() < 1e-12 { 1e12f32.copysign(x) } else { 1.0 / x });
        let mut best = tmax;
        let mut found = None;
        let mut stack = [0u32; 64];
        let mut sp = 1;
        while sp > 0 {
            sp -= 1;
            let node = &self.nodes[stack[sp] as usize];
            if !slab(node, o, inv, best) {
                continue;
            }
            if node.count > 0 {
                for i in node.start as usize..(node.start + node.count) as usize {
                    if let Some(h) = tri_hit(&self.tris[i], o, d) {
                        if h < best {
                            best = h;
                            found = Some(i);
                        }
                    }
                }
            } else if sp + 2 <= stack.len() {
                stack[sp] = node.start;
                stack[sp + 1] = node.start + 1;
                sp += 2;
            }
        }
        found.map(|i| (best, i))
    }
}

fn bounds(tris: &[[[f32; 3]; 3]]) -> ([f32; 3], [f32; 3]) {
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for t in tris {
        for v in t {
            for k in 0..3 {
                lo[k] = lo[k].min(v[k]);
                hi[k] = hi[k].max(v[k]);
            }
        }
    }
    (lo, hi)
}

fn build(nodes: &mut Vec<Node>, tris: &mut [[[f32; 3]; 3]], at: usize, start: usize, end: usize, depth: usize) {
    let (lo, hi) = bounds(&tris[start..end]);
    nodes[at].lo = lo;
    nodes[at].hi = hi;
    if end - start <= LEAF || depth > 48 {
        nodes[at].start = start as u32;
        nodes[at].count = (end - start) as u32;
        return;
    }
    // Split at the median centroid along the widest axis of the centroids.
    let cen = |t: &[[f32; 3]; 3], k: usize| t[0][k] + t[1][k] + t[2][k];
    let (mut clo, mut chi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for t in &tris[start..end] {
        for k in 0..3 {
            clo[k] = clo[k].min(cen(t, k));
            chi[k] = chi[k].max(cen(t, k));
        }
    }
    let axis = (0..3).max_by(|&a, &b| (chi[a] - clo[a]).total_cmp(&(chi[b] - clo[b]))).unwrap_or(0);
    let mid = (start + end) / 2;
    tris[start..end].select_nth_unstable_by(mid - start, |a, b| cen(a, axis).total_cmp(&cen(b, axis)));
    let left = nodes.len();
    nodes.push(Node { lo: [0.0; 3], hi: [0.0; 3], start: 0, count: 0 });
    nodes.push(Node { lo: [0.0; 3], hi: [0.0; 3], start: 0, count: 0 });
    nodes[at].start = left as u32;
    nodes[at].count = 0;
    build(nodes, tris, left, start, mid, depth + 1);
    build(nodes, tris, left + 1, mid, end, depth + 1);
}

fn slab(n: &Node, o: [f32; 3], inv: [f32; 3], tmax: f32) -> bool {
    let (mut t0, mut t1) = (0.0f32, tmax);
    for k in 0..3 {
        let (a, b) = ((n.lo[k] - o[k]) * inv[k], (n.hi[k] - o[k]) * inv[k]);
        t0 = t0.max(a.min(b));
        t1 = t1.min(a.max(b));
    }
    t0 <= t1
}

/// Möller–Trumbore, both faces, ignoring hits closer than a tenth of a millimetre.
fn tri_hit(t: &[[f32; 3]; 3], o: [f32; 3], d: [f32; 3]) -> Option<f32> {
    let sub = |a: [f32; 3], b: [f32; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let cross = |a: [f32; 3], b: [f32; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let (e1, e2) = (sub(t[1], t[0]), sub(t[2], t[0]));
    let p = cross(d, e2);
    let det = dot(e1, p);
    if det.abs() < 1e-12 {
        return None;
    }
    let inv = 1.0 / det;
    let s = sub(o, t[0]);
    let u = dot(s, p) * inv;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = cross(s, e1);
    let v = dot(d, q) * inv;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let h = dot(e2, q) * inv;
    (h > 1e-4).then_some(h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rays_find_the_nearest_triangle() {
        // Two horizontal squares at heights 1 and 2, many small triangles each.
        let mut tris = Vec::new();
        for z in [1.0f32, 2.0] {
            for i in 0..10 {
                for j in 0..10 {
                    let (x, y) = (i as f32 * 0.1, j as f32 * 0.1);
                    tris.push([[x, y, z], [x + 0.1, y, z], [x, y + 0.1, z]]);
                    tris.push([[x + 0.1, y, z], [x + 0.1, y + 0.1, z], [x, y + 0.1, z]]);
                }
            }
        }
        let b = Bvh::new(tris);
        let up = b.hit([0.53, 0.47, 0.0], [0.0, 0.0, 1.0], 10.0).unwrap();
        assert!((up - 1.0).abs() < 1e-5, "{up}");
        assert!(b.hit([0.53, 0.47, 0.0], [0.0, 0.0, 1.0], 0.5).is_none(), "beyond tmax");
        assert!(b.hit([0.53, 0.47, 0.0], [0.0, 0.0, -1.0], 10.0).is_none(), "nothing below");
        assert!(b.hit([1.5, 1.5, 0.0], [0.0, 0.0, 1.0], 10.0).is_none(), "beside the squares");
        let down = b.hit([0.21, 0.33, 3.0], [0.0, 0.0, -1.0], 10.0).unwrap();
        assert!((down - 1.0).abs() < 1e-5, "{down}");
    }
}
