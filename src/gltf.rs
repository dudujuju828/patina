//! Reading and writing binary glTF (.glb): just what `patina apply` needs. Geometry is read, never
//! rewritten; new textures are appended to the binary chunk and new materials to the JSON.

use crate::json::{self, Json};

pub struct Glb {
    pub json: Json,
    pub bin: Vec<u8>,
}

pub fn read(path: &std::path::Path) -> Result<Glb, String> {
    let d = std::fs::read(path).map_err(|e| format!("can't read {}: {e}", path.display()))?;
    let u32at = |o: usize| -> Result<u32, String> { d.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).ok_or_else(|| "file is truncated".to_string()) };
    if d.len() < 20 || &d[0..4] != b"glTF" {
        return Err(format!("{} is not a binary glTF (.glb) file", path.display()));
    }
    if u32at(4)? != 2 {
        return Err("only glTF 2.0 is supported".into());
    }
    let jlen = (u32at(12)? as usize).min(d.len());
    if u32at(16)? != 0x4E4F_534A {
        return Err("the first chunk of the .glb is not JSON".into());
    }
    let jtext = std::str::from_utf8(d.get(20..20 + jlen).ok_or("JSON chunk is truncated")?).map_err(|_| "JSON chunk is not UTF-8")?;
    let json = json::parse(jtext.trim_end_matches(['\0', ' '])).map_err(|e| format!("bad glTF JSON: {e}"))?;
    let mut bin = Vec::new();
    let o = 20 + jlen;
    if d.len() >= o + 8 && u32at(o + 4)? == 0x004E_4942 {
        let blen = u32at(o)? as usize;
        bin = d.get(o + 8..(o + 8).saturating_add(blen)).ok_or("binary chunk is truncated")?.to_vec();
    }
    Ok(Glb { json, bin })
}

pub fn write(path: &std::path::Path, g: &Glb) -> Result<(), String> {
    let mut js = g.json.dump().into_bytes();
    while js.len() % 4 != 0 {
        js.push(b' ');
    }
    let mut bin = g.bin.clone();
    while bin.len() % 4 != 0 {
        bin.push(0);
    }
    let total = 12 + 8 + js.len() + if bin.is_empty() { 0 } else { 8 + bin.len() };
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(js.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x4E4F_534Au32.to_le_bytes());
    out.extend_from_slice(&js);
    if !bin.is_empty() {
        out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        out.extend_from_slice(&0x004E_4942u32.to_le_bytes());
        out.extend_from_slice(&bin);
    }
    std::fs::write(path, out).map_err(|e| format!("can't write {}: {e}", path.display()))
}

impl Glb {
    fn num(j: Option<&Json>, what: &str) -> Result<usize, String> {
        j.and_then(|v| v.num()).map(|n| n as usize).ok_or_else(|| format!("glTF is missing '{what}'"))
    }

    /// Bytes of an accessor's elements: (data, element count, components, component type, stride).
    fn view(&self, acc_i: usize) -> Result<(&[u8], usize, usize, u32, usize), String> {
        let acc = self.json.get("accessors").and_then(|a| a.arr().get(acc_i)).ok_or_else(|| format!("accessor {acc_i} does not exist"))?;
        if acc.get("sparse").is_some() {
            return Err("sparse accessors are not supported".into());
        }
        let count = Self::num(acc.get("count"), "accessor.count")?;
        let comps = match acc.get("type").and_then(|t| t.str()) {
            Some("SCALAR") => 1,
            Some("VEC2") => 2,
            Some("VEC3") => 3,
            Some("VEC4") => 4,
            other => return Err(format!("accessor type {other:?} is not supported")),
        };
        let ctype = Self::num(acc.get("componentType"), "accessor.componentType")? as u32;
        let csize = match ctype {
            5120 | 5121 => 1,
            5122 | 5123 => 2,
            5125 | 5126 => 4,
            _ => return Err(format!("component type {ctype} is not supported")),
        };
        let bv_i = Self::num(acc.get("bufferView"), "accessor.bufferView")?;
        let bv = self.json.get("bufferViews").and_then(|a| a.arr().get(bv_i)).ok_or("bufferView does not exist")?;
        if bv.get("buffer").and_then(|b| b.num()).unwrap_or(0.0) != 0.0 {
            return Err("only the .glb's own binary buffer is supported".into());
        }
        let start = bv.get("byteOffset").and_then(|v| v.num()).unwrap_or(0.0) as usize + acc.get("byteOffset").and_then(|v| v.num()).unwrap_or(0.0) as usize;
        let stride = bv.get("byteStride").and_then(|v| v.num()).map(|s| s as usize).unwrap_or(comps * csize);
        if stride < comps * csize && count > 1 {
            return Err(format!("accessor {acc_i}: byteStride is smaller than one element"));
        }
        let need = if count == 0 { Some(0) } else { (count - 1).checked_mul(stride).and_then(|v| v.checked_add(comps * csize)) };
        let end = need.and_then(|v| v.checked_add(start)).ok_or("accessor reaches past the end of the buffer")?;
        let data = self.bin.get(start..end).ok_or("accessor reaches past the end of the buffer")?;
        Ok((data, count, comps, ctype, stride))
    }

    /// A float accessor as flat f32s (`comps` per element).
    pub fn floats(&self, acc_i: usize, want_comps: usize) -> Result<Vec<f32>, String> {
        let (data, count, comps, ctype, stride) = self.view(acc_i)?;
        if ctype != 5126 || comps != want_comps {
            return Err(format!("accessor {acc_i}: expected {want_comps} floats per element"));
        }
        let mut out = Vec::with_capacity(count * comps);
        for e in 0..count {
            for c in 0..comps {
                let o = e * stride + c * 4;
                out.push(f32::from_le_bytes([data[o], data[o + 1], data[o + 2], data[o + 3]]));
            }
        }
        Ok(out)
    }

    pub fn indices(&self, acc_i: usize) -> Result<Vec<u32>, String> {
        let (data, count, comps, ctype, stride) = self.view(acc_i)?;
        if comps != 1 || !matches!(ctype, 5121 | 5123 | 5125) {
            return Err("indices must be unsigned 8, 16 or 32-bit scalars".into());
        }
        Ok((0..count)
            .map(|e| {
                let o = e * stride;
                match ctype {
                    5121 => data[o] as u32,
                    5123 => u16::from_le_bytes([data[o], data[o + 1]]) as u32,
                    _ => u32::from_le_bytes([data[o], data[o + 1], data[o + 2], data[o + 3]]),
                }
            })
            .collect())
    }

    /// Append bytes to the binary chunk as a new bufferView; returns its index.
    pub fn add_view(&mut self, bytes: &[u8]) -> usize {
        while self.bin.len() % 4 != 0 {
            self.bin.push(0);
        }
        let off = self.bin.len();
        self.bin.extend_from_slice(bytes);
        let views = self.json.arr_mut("bufferViews");
        views.push(Json::obj(vec![("buffer", Json::Num(0.0)), ("byteOffset", Json::Num(off as f64)), ("byteLength", Json::Num(bytes.len() as f64))]));
        let n = views.len() - 1;
        let len = self.bin.len();
        let bufs = self.json.arr_mut("buffers");
        if bufs.is_empty() {
            bufs.push(Json::obj(vec![]));
        }
        bufs[0].set("byteLength", Json::Num(len as f64));
        n
    }
}

pub type Mat4 = [f32; 16]; // column-major, as glTF stores it

pub fn mul(a: &Mat4, b: &Mat4) -> Mat4 {
    let mut o = [0.0; 16];
    for c in 0..4 {
        for r in 0..4 {
            o[c * 4 + r] = (0..4).map(|k| a[k * 4 + r] * b[c * 4 + k]).sum();
        }
    }
    o
}

pub const IDENTITY: Mat4 = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];

fn local_matrix(node: &Json) -> Mat4 {
    if let Some(m) = node.get("matrix") {
        let v: Vec<f32> = m.arr().iter().filter_map(|x| x.num()).map(|x| x as f32).collect();
        if v.len() == 16 {
            let mut o = [0.0; 16];
            o.copy_from_slice(&v);
            return o;
        }
    }
    let get = |k: &str, d: &[f32]| -> Vec<f32> {
        node.get(k).map(|a| a.arr().iter().filter_map(|x| x.num()).map(|x| x as f32).collect()).filter(|v: &Vec<f32>| v.len() == d.len()).unwrap_or_else(|| d.to_vec())
    };
    let t = get("translation", &[0.0, 0.0, 0.0]);
    let q = get("rotation", &[0.0, 0.0, 0.0, 1.0]);
    let s = get("scale", &[1.0, 1.0, 1.0]);
    let (x, y, z, w) = (q[0], q[1], q[2], q[3]);
    let r = [
        1.0 - 2.0 * (y * y + z * z),
        2.0 * (x * y + z * w),
        2.0 * (x * z - y * w),
        0.0,
        2.0 * (x * y - z * w),
        1.0 - 2.0 * (x * x + z * z),
        2.0 * (y * z + x * w),
        0.0,
        2.0 * (x * z + y * w),
        2.0 * (y * z - x * w),
        1.0 - 2.0 * (x * x + y * y),
        0.0,
        0.0,
        0.0,
        0.0,
        1.0,
    ];
    let mut m = r;
    for c in 0..3 {
        for k in 0..3 {
            m[c * 4 + k] *= s[c];
        }
    }
    m[12] = t[0];
    m[13] = t[1];
    m[14] = t[2];
    m
}

/// Every node that shows a mesh: (node name, mesh index, world matrix), walking the default scene.
pub fn mesh_instances(json: &Json) -> Vec<(String, usize, Mat4)> {
    let nodes = json.get("nodes").map(|n| n.arr().to_vec()).unwrap_or_default();
    let scene_i = json.get("scene").and_then(|s| s.num()).unwrap_or(0.0) as usize;
    let roots: Vec<usize> = match json.get("scenes").and_then(|s| s.arr().get(scene_i)).and_then(|s| s.get("nodes")) {
        Some(r) => r.arr().iter().filter_map(|x| x.num()).map(|x| x as usize).collect(),
        None => (0..nodes.len()).collect(),
    };
    let mut out = Vec::new();
    let mut stack: Vec<(usize, Mat4, usize)> = roots.into_iter().map(|r| (r, IDENTITY, 0)).collect();
    while let Some((i, parent, depth)) = stack.pop() {
        let Some(node) = nodes.get(i) else { continue };
        if depth > 64 {
            continue;
        }
        let world = mul(&parent, &local_matrix(node));
        if let Some(m) = node.get("mesh").and_then(|m| m.num()) {
            out.push((node.get("name").and_then(|n| n.str()).unwrap_or("").to_string(), m as usize, world));
        }
        for c in node.get("children").map(|c| c.arr().to_vec()).unwrap_or_default() {
            if let Some(ci) = c.num() {
                stack.push((ci as usize, world, depth + 1));
            }
        }
    }
    out
}
