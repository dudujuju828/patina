//! A material is four aligned images: colour (sRGB, 0..1), roughness, metalness and height. The normal
//! map is derived from height, so it can never disagree with it.

use std::sync::Arc;

pub type Field = Arc<Vec<f32>>;
pub type ColorField = Arc<Vec<[f32; 3]>>;

#[derive(Clone)]
pub struct Material {
    pub color: ColorField,
    pub rough: Field,
    pub metal: Field,
    pub height: Field,
    /// Multiplies the relief the normal map shows. 1.0 means height 0..1 spans 2% of the tile.
    pub normal_strength: f32,
    pub kind: String,
    /// Share of each pixel that is still the base `kind` after layering (None = all of it).
    /// Range checks for the kind only look at pixels that are mostly base.
    pub base_share: Option<Field>,
}

/// Relief depth for normal_strength 1: height 1.0 = 2% of the tile width (2 cm on a 1 m tile).
pub const RELIEF: f32 = 0.02;

/// Tangent-space normal map from height, OpenGL convention (green = up), wrapping at the edges.
pub fn normal_map(height: &[f32], n: usize, strength: f32) -> Vec<[f32; 3]> {
    let k = strength * RELIEF * n as f32 * 0.5;
    crate::par::map(n * n, |idx| {
        let (i, j) = (idx % n, idx / n);
        let (l, r) = ((i + n - 1) % n, (i + 1) % n);
        let (u, d) = ((j + n - 1) % n, (j + 1) % n);
        let dx = (height[j * n + r] - height[j * n + l]) * k;
        let dy_down = (height[d * n + i] - height[u * n + i]) * k;
        let (nx, ny, nz) = (-dx, dy_down, 1.0f32);
        let len = (nx * nx + ny * ny + nz * nz).sqrt();
        [nx / len, ny / len, nz / len]
    })
}

pub fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

pub fn linear_to_srgb(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

pub fn parse_hex(s: &str) -> Option<[f32; 3]> {
    let h = s.strip_prefix('#')?;
    let digits: Vec<u32> = h.chars().map(|c| c.to_digit(16)).collect::<Option<_>>()?;
    match digits.len() {
        6 => Some([
            (digits[0] * 16 + digits[1]) as f32 / 255.0,
            (digits[2] * 16 + digits[3]) as f32 / 255.0,
            (digits[4] * 16 + digits[5]) as f32 / 255.0,
        ]),
        3 => Some([digits[0] as f32 / 15.0, digits[1] as f32 / 15.0, digits[2] as f32 / 15.0]),
        _ => None,
    }
}
