//! The preview sheet: the four maps, then the material on a sphere under two very different lights.
//! If a material looks right under one light and wrong under the other, lighting has been painted
//! into its colour, or its roughness is wrong.

use crate::material::{linear_to_srgb, srgb_to_linear, Material};
use crate::noise::sample;

pub const PANEL: usize = 256;

fn norm(v: [f32; 3]) -> [f32; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-6);
    [v[0] / l, v[1] / l, v[2] / l]
}
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

struct Light {
    dir: [f32; 3],
    color: [f32; 3],
}

/// Shade one sphere panel: GGX specular + Lambert diffuse, metal/roughness workflow.
fn sphere(m: &Material, normals: &[[f32; 3]], n: usize, light: &Light, out: &mut [f32], ox: usize, sheet_w: usize) {
    let p = PANEL as f32;
    let ch = |k: usize| -> Vec<f32> { m.color.iter().map(|c| srgb_to_linear(c[k])).collect() };
    let (cr, cg, cb) = (ch(0), ch(1), ch(2));
    let nx: Vec<f32> = normals.iter().map(|v| v[0]).collect();
    let ny: Vec<f32> = normals.iter().map(|v| v[1]).collect();
    let nz: Vec<f32> = normals.iter().map(|v| v[2]).collect();
    let l = norm(light.dir);
    let view = [0.0, 0.0, 1.0];
    let h = norm([l[0] + view[0], l[1] + view[1], l[2] + view[2]]);
    for y in 0..PANEL {
        for x in 0..PANEL {
            let sx = (x as f32 + 0.5) / p * 2.0 - 1.0;
            let sy = 1.0 - (y as f32 + 0.5) / p * 2.0;
            let r2 = sx * sx + sy * sy;
            let o = (y * sheet_w + ox + x) * 3;
            if r2 >= 0.92 {
                let bg = 0.30 + 0.06 * (1.0 - (y as f32 / p));
                out[o..o + 3].copy_from_slice(&[bg, bg, bg]);
                continue;
            }
            let rr = 0.92f32.sqrt();
            let (px, py) = (sx / rr, sy / rr);
            let pz = (1.0 - px * px - py * py).max(0.0).sqrt();
            let nrm = [px, py, pz];
            let phi = px.atan2(pz);
            // Two repeats around, one from top to bottom.
            let u = (phi / std::f32::consts::TAU + 0.5) * 2.0;
            let v = py.clamp(-1.0, 1.0).acos() / std::f32::consts::PI;
            let t = norm([phi.cos(), 0.0, -phi.sin()]);
            let b = cross(nrm, t);
            let s = |f: &[f32]| sample(f, n, u.rem_euclid(1.0), v.rem_euclid(1.0));
            let tn = [s(&nx), s(&ny), s(&nz)];
            let nn = norm([
                t[0] * tn[0] + b[0] * tn[1] + nrm[0] * tn[2],
                t[1] * tn[0] + b[1] * tn[1] + nrm[1] * tn[2],
                t[2] * tn[0] + b[2] * tn[1] + nrm[2] * tn[2],
            ]);
            let albedo = [s(&cr), s(&cg), s(&cb)];
            let rough = s(&m.rough).clamp(0.03, 1.0);
            let metal = s(&m.metal).clamp(0.0, 1.0);
            let ndl = dot(nn, l).max(0.0);
            let ndv = dot(nn, view).max(1e-3);
            let ndh = dot(nn, h).max(0.0);
            let vdh = dot(view, h).max(0.0);
            let a2 = (rough * rough).powi(2);
            let d = a2 / (std::f32::consts::PI * (ndh * ndh * (a2 - 1.0) + 1.0).powi(2));
            let k = (rough + 1.0).powi(2) / 8.0;
            let g = (ndl / (ndl * (1.0 - k) + k)) * (ndv / (ndv * (1.0 - k) + k));
            let fw = (1.0 - vdh).powi(5);
            let mut px_out = [0.0; 3];
            for c in 0..3 {
                let f0 = 0.04 * (1.0 - metal) + albedo[c] * metal;
                let f = f0 + (1.0 - f0) * fw;
                let spec = d * g * f / (4.0 * ndl.max(1e-3) * ndv);
                let diffuse = albedo[c] * (1.0 - metal) / std::f32::consts::PI;
                let ambient = 0.10 * albedo[c] * (1.0 - metal) + 0.06 * f0;
                let lit = (diffuse + spec) * ndl * light.color[c] * 3.2 + ambient;
                px_out[c] = linear_to_srgb(lit / (1.0 + lit * 0.25));
            }
            out[o..o + 3].copy_from_slice(&px_out);
        }
    }
}

/// Six panels side by side: colour | roughness | height | normal | sphere, soft key light | sphere,
/// low raking light.
pub fn preview(m: &Material, normals: &[[f32; 3]], n: usize) -> (usize, usize, Vec<f32>) {
    let w = PANEL * 6;
    let mut out = vec![0.0f32; w * PANEL * 3];
    let step = n as f32 / PANEL as f32;
    for y in 0..PANEL {
        for x in 0..PANEL {
            let k = ((y as f32 * step) as usize).min(n - 1) * n + ((x as f32 * step) as usize).min(n - 1);
            let c = m.color[k];
            let nm = normals[k];
            let px = [
                c,
                [m.rough[k]; 3],
                [m.height[k]; 3],
                [nm[0] * 0.5 + 0.5, nm[1] * 0.5 + 0.5, nm[2] * 0.5 + 0.5],
            ];
            for (panel, v) in px.iter().enumerate() {
                let o = (y * w + panel * PANEL + x) * 3;
                out[o..o + 3].copy_from_slice(v);
            }
        }
    }
    let key = Light { dir: [-0.55, 0.6, 0.6], color: [1.0, 0.96, 0.9] };
    let raking = Light { dir: [0.95, -0.1, 0.25], color: [0.8, 0.88, 1.0] };
    sphere(m, normals, n, &key, &mut out, PANEL * 4, w);
    sphere(m, normals, n, &raking, &mut out, PANEL * 5, w);
    (w, PANEL, out)
}
