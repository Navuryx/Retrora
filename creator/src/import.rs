//! Importing models made elsewhere (Blender's File > Export > glTF 2.0 or Wavefront OBJ) into the Model Maker: one part per
//! material (glTF primitive, OBJ object and material), each with its colour, turned into the game's axes and centimetres.
//! Each part keeps its colour texture and texture coordinates (PNG or JPEG). Bones and animation are not read: rigging is the
//! Model Maker's.

use std::path::Path;

/// One part of an imported model, in the Model Maker's space (centimetres, X forward, Y right, Z up), wound outward.
#[derive(Clone, Debug, Default)]
pub struct Part {
    pub name: String,
    pub color: [u8; 3],
    pub positions: Vec<[f32; 3]>,
    pub indices: Vec<u32>,
    /// Texture coordinates per vertex, when the part has a texture (origin top left, as glTF and images have it).
    pub uvs: Vec<[f32; 2]>,
    /// The material's colour picture (glTF `baseColorTexture`, OBJ `map_Kd`), PNG or JPEG.
    pub texture: Option<crate::skin::Image>,
}

/// More than this and the CPU view would crawl: decimate in Blender first.
pub const MAX_TRIANGLES: usize = 300_000;

/// Reads a .glb, .gltf or .obj.
pub fn read(path: &Path) -> Result<Vec<Part>, String> {
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let data = std::fs::read(path).map_err(|e| format!("Could not read {}: {e}", path.display()))?;
    let parts = match ext.as_str() {
        "glb" | "gltf" => gltf(&data, path.parent())?,
        "obj" => {
            // Only files beside the model: a .mtl or a picture is a plain file name, never a path out of its folder.
            let beside = |name: &str| {
                let safe = !name.contains(['/', '\\', ':']) && !name.starts_with('.');
                safe.then(|| path.parent().map(|d| d.join(name))).flatten()
            };
            obj_with(&String::from_utf8_lossy(&data), |n| beside(n).and_then(|p| std::fs::read_to_string(p).ok()), |n| beside(n).and_then(|p| std::fs::read(p).ok()))?
        }
        "fbx" | "blend" => return Err("Export it from Blender as glTF 2.0 (.glb) or OBJ: File > Export. FBX and .blend files are not read.".into()),
        _ => return Err("Choose a .glb, .gltf or .obj file.".into()),
    };
    let parts: Vec<Part> = parts.into_iter().filter(|p| !p.indices.is_empty()).collect();
    let triangles: usize = parts.iter().map(|p| p.indices.len() / 3).sum();
    if parts.is_empty() {
        return Err("That file has no triangles to import.".into());
    }
    if triangles > MAX_TRIANGLES {
        return Err(format!("That model has {triangles} triangles; the Model Maker takes up to {MAX_TRIANGLES}. Lower it in Blender with a Decimate modifier."));
    }
    Ok(parts)
}

/// A linear colour (glTF, Blender's .mtl) as 8-bit sRGB.
fn srgb(linear: [f32; 3]) -> [u8; 3] {
    linear.map(|c| (c.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0).round() as u8)
}

/// Swaps each triangle's last two corners: both formats are right-handed and the game's axes are not, so after turning the axes a
/// counter-clockwise front would face in.
fn wind_for_the_game(indices: &mut [u32]) {
    for tri in indices.chunks_exact_mut(3) {
        tri.swap(1, 2);
    }
}

// ---- glTF -----------------------------------------------------------------------------------------------------------------------

/// glTF's metres (+Y up, +Z forward, +X left) as the game's centimetres.
fn from_gltf(g: [f32; 3]) -> [f32; 3] {
    [g[2] * 100.0, -g[0] * 100.0, g[1] * 100.0]
}

pub fn base64_encode(data: &[u8]) -> String {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for k in 0..4 {
            out.push(if k > c.len() { '=' } else { TABLE[(n >> (18 - 6 * k) & 63) as usize] as char });
        }
    }
    out
}

/// A PNG or JPEG's pixels.
fn picture(data: &[u8]) -> Option<crate::skin::Image> {
    crate::modeler::Texture::decode(data).ok().map(|t| t.image)
}

pub fn base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in text.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b'\r' | b'\n' | b' ' => continue,
            _ => return None,
        } as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

type Mat4 = [f32; 16];

const IDENTITY: Mat4 = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];

/// Column-major a * b.
fn mat_mul(a: &Mat4, b: &Mat4) -> Mat4 {
    let mut out = [0.0; 16];
    for c in 0..4 {
        for r in 0..4 {
            out[c * 4 + r] = (0..4).map(|k| a[k * 4 + r] * b[c * 4 + k]).sum();
        }
    }
    out
}

/// A node's own transform: its matrix, or its translation, rotation and scale.
fn node_matrix(node: &serde_json::Value) -> Mat4 {
    let floats = |v: &serde_json::Value| v.as_array().map(|a| a.iter().map(|x| x.as_f64().unwrap_or(0.0) as f32).collect::<Vec<f32>>());
    if let Some(m) = floats(&node["matrix"]).filter(|m| m.len() == 16) {
        return m.try_into().unwrap_or(IDENTITY);
    }
    let t = floats(&node["translation"]).filter(|v| v.len() == 3).unwrap_or(vec![0.0; 3]);
    let q = floats(&node["rotation"]).filter(|v| v.len() == 4).unwrap_or(vec![0.0, 0.0, 0.0, 1.0]);
    let s = floats(&node["scale"]).filter(|v| v.len() == 3).unwrap_or(vec![1.0; 3]);
    let (x, y, z, w) = (q[0], q[1], q[2], q[3]);
    let r = [
        1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y + z * w), 2.0 * (x * z - y * w),
        2.0 * (x * y - z * w), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z + x * w),
        2.0 * (x * z + y * w), 2.0 * (y * z - x * w), 1.0 - 2.0 * (x * x + y * y),
    ];
    [
        r[0] * s[0], r[1] * s[0], r[2] * s[0], 0.0,
        r[3] * s[1], r[4] * s[1], r[5] * s[1], 0.0,
        r[6] * s[2], r[7] * s[2], r[8] * s[2], 0.0,
        t[0], t[1], t[2], 1.0,
    ]
}

fn transform(m: &Mat4, p: [f32; 3]) -> [f32; 3] {
    [0, 1, 2].map(|r| m[r] * p[0] + m[4 + r] * p[1] + m[8 + r] * p[2] + m[12 + r])
}

fn determinant3(m: &Mat4) -> f32 {
    m[0] * (m[5] * m[10] - m[9] * m[6]) - m[4] * (m[1] * m[10] - m[9] * m[2]) + m[8] * (m[1] * m[6] - m[5] * m[2])
}

struct Gltf<'a> {
    json: serde_json::Value,
    buffers: Vec<std::borrow::Cow<'a, [u8]>>,
}

impl Gltf<'_> {
    /// An image's bytes: from a buffer view, a data URI, or a file beside the .gltf.
    fn image_bytes(&self, image: usize, folder: Option<&Path>) -> Option<Vec<u8>> {
        let img = &self.json["images"][image];
        if let Some(view_index) = img["bufferView"].as_u64() {
            let view = &self.json["bufferViews"][view_index as usize];
            let buffer = self.buffers.get(view["buffer"].as_u64()? as usize)?;
            let start = view["byteOffset"].as_u64().unwrap_or(0) as usize;
            return buffer.get(start..start + view["byteLength"].as_u64()? as usize).map(<[u8]>::to_vec);
        }
        let uri = img["uri"].as_str()?;
        if uri.starts_with("data:") {
            return base64(uri.split_once(";base64,")?.1);
        }
        let name = uri.replace("%20", " ");
        (!name.contains(['/', '\\', ':']) && !name.starts_with('.')).then_some(())?;
        std::fs::read(folder?.join(name)).ok()
    }

    /// An accessor's elements as floats, `width` per element (any component type, normalized or not).
    fn read(&self, accessor: usize, width: usize) -> Option<Vec<f32>> {
        let a = &self.json["accessors"][accessor];
        let count = a["count"].as_u64()? as usize;
        let kind = a["componentType"].as_u64()?;
        let size = match kind {
            5120 | 5121 => 1,
            5122 | 5123 => 2,
            5125 | 5126 => 4,
            _ => return None,
        };
        let Some(view_index) = a["bufferView"].as_u64() else { return Some(vec![0.0; count * width]) };
        let view = &self.json["bufferViews"][view_index as usize];
        let buffer = self.buffers.get(view["buffer"].as_u64()? as usize)?;
        let start = view["byteOffset"].as_u64().unwrap_or(0) as usize + a["byteOffset"].as_u64().unwrap_or(0) as usize;
        let stride = view["byteStride"].as_u64().map(|s| s as usize).filter(|&s| s > 0).unwrap_or(size * width);
        let normalized = a["normalized"].as_bool().unwrap_or(false);
        let mut out = Vec::with_capacity(count * width);
        for i in 0..count {
            for c in 0..width {
                let at = start + i * stride + c * size;
                let b = buffer.get(at..at + size)?;
                out.push(match kind {
                    5126 => f32::from_le_bytes(b.try_into().ok()?),
                    5125 => u32::from_le_bytes(b.try_into().ok()?) as f32,
                    5123 => u16::from_le_bytes(b.try_into().ok()?) as f32 / if normalized { 65535.0 } else { 1.0 },
                    5122 => i16::from_le_bytes(b.try_into().ok()?) as f32 / if normalized { 32767.0 } else { 1.0 },
                    5121 => b[0] as f32 / if normalized { 255.0 } else { 1.0 },
                    _ => b[0] as i8 as f32 / if normalized { 127.0 } else { 1.0 },
                });
            }
        }
        Some(out)
    }

    /// Indices read exactly (an index past 2^24 would not survive a float).
    fn indices(&self, accessor: usize) -> Option<Vec<u32>> {
        let a = &self.json["accessors"][accessor];
        let count = a["count"].as_u64()? as usize;
        let size = match a["componentType"].as_u64()? {
            5121 => 1,
            5123 => 2,
            5125 => 4,
            _ => return None,
        };
        let view = &self.json["bufferViews"][a["bufferView"].as_u64()? as usize];
        let buffer = self.buffers.get(view["buffer"].as_u64()? as usize)?;
        let start = view["byteOffset"].as_u64().unwrap_or(0) as usize + a["byteOffset"].as_u64().unwrap_or(0) as usize;
        let stride = view["byteStride"].as_u64().map(|s| s as usize).filter(|&s| s > 0).unwrap_or(size);
        (0..count)
            .map(|i| {
                let b = buffer.get(start + i * stride..start + i * stride + size)?;
                Some(match size {
                    1 => b[0] as u32,
                    2 => u16::from_le_bytes(b.try_into().ok()?) as u32,
                    _ => u32::from_le_bytes(b.try_into().ok()?),
                })
            })
            .collect()
    }
}

/// A .glb or .gltf: every triangle primitive of every mesh node in the scene, placed by its nodes.
pub fn gltf(data: &[u8], folder: Option<&Path>) -> Result<Vec<Part>, String> {
    let bad = |what: &str| format!("That glTF {what}.");
    let (json, bin): (serde_json::Value, Option<&[u8]>) = if data.starts_with(b"glTF") {
        let u32_at = |at: usize| data.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize);
        let json_len = u32_at(12).ok_or_else(|| bad("is cut short"))?;
        let json = data.get(20..20 + json_len).ok_or_else(|| bad("is cut short"))?;
        let bin = u32_at(20 + json_len).and_then(|len| data.get(28 + json_len..28 + json_len + len));
        (serde_json::from_slice(json).map_err(|e| format!("That glTF's JSON does not read: {e}"))?, bin)
    } else {
        (serde_json::from_slice(data).map_err(|e| format!("That glTF's JSON does not read: {e}"))?, None)
    };
    if json["asset"]["version"].as_str().is_some_and(|v| !v.starts_with('2')) {
        return Err("Only glTF 2.0 is read.".into());
    }
    let mut buffers = Vec::new();
    for (i, buffer) in json["buffers"].as_array().cloned().unwrap_or_default().iter().enumerate() {
        let bytes: std::borrow::Cow<[u8]> = match buffer["uri"].as_str() {
            None if i == 0 => bin.map(std::borrow::Cow::Borrowed).ok_or_else(|| bad("has no binary chunk"))?,
            None => return Err(bad("has a buffer with no data")),
            Some(uri) if uri.starts_with("data:") => {
                let encoded = uri.split_once(";base64,").map(|x| x.1).ok_or_else(|| bad("has a data URI that is not base64"))?;
                std::borrow::Cow::Owned(base64(encoded).ok_or_else(|| bad("has a broken data URI"))?)
            }
            Some(uri) => {
                // A file beside the .gltf, never a path out of its folder.
                let name = uri.replace("%20", " ");
                if name.contains(['/', '\\', ':']) || name.starts_with('.') {
                    return Err(format!("That glTF's buffer {uri} is not a file beside it. Export as .glb instead."));
                }
                let path = folder.map(|f| f.join(&name)).ok_or_else(|| bad("needs its .bin file beside it"))?;
                std::borrow::Cow::Owned(std::fs::read(&path).map_err(|_| format!("{} is missing beside the .gltf. Export as .glb instead.", name))?)
            }
        };
        buffers.push(bytes);
    }
    let file = Gltf { json, buffers };
    let json = &file.json;
    let mut parts = Vec::new();
    let roots: Vec<usize> = match json["scenes"][json["scene"].as_u64().unwrap_or(0) as usize]["nodes"].as_array() {
        Some(nodes) => nodes.iter().filter_map(|n| n.as_u64().map(|n| n as usize)).collect(),
        // No scene: every node that is nobody's child.
        None => {
            let nodes = json["nodes"].as_array().map_or(0, |n| n.len());
            let children: Vec<u64> = json["nodes"].as_array().into_iter().flatten().flat_map(|n| n["children"].as_array().cloned().unwrap_or_default()).filter_map(|c| c.as_u64()).collect();
            (0..nodes).filter(|i| !children.contains(&(*i as u64))).collect()
        }
    };
    // Walked in file order (a stack, so pushed last to first).
    let mut stack: Vec<(usize, Mat4, usize)> = roots.into_iter().rev().map(|n| (n, IDENTITY, 0)).collect();
    while let Some((n, parent, depth)) = stack.pop() {
        let node = &json["nodes"][n];
        if depth > 64 || node.is_null() {
            continue;
        }
        let world = mat_mul(&parent, &node_matrix(node));
        for child in node["children"].as_array().into_iter().flatten().filter_map(|c| c.as_u64()).rev() {
            stack.push((child as usize, world, depth + 1));
        }
        let Some(mesh_index) = node["mesh"].as_u64() else { continue };
        let mesh = &json["meshes"][mesh_index as usize];
        // A skinned mesh is drawn where its bones put it; its node's own transform does not count (the glTF rules).
        let place = if node["skin"].is_null() { world } else { IDENTITY };
        let flipped = determinant3(&place) < 0.0;
        let mesh_name = mesh["name"].as_str().or(node["name"].as_str()).unwrap_or("Part").to_string();
        for (pi, prim) in mesh["primitives"].as_array().into_iter().flatten().enumerate() {
            if prim["mode"].as_u64().unwrap_or(4) != 4 {
                continue;
            }
            let Some(pos_accessor) = prim["attributes"]["POSITION"].as_u64() else { continue };
            let Some(raw) = file.read(pos_accessor as usize, 3) else { return Err(bad("has positions that do not read")) };
            let positions: Vec<[f32; 3]> = raw.chunks_exact(3).map(|c| from_gltf(transform(&place, [c[0], c[1], c[2]]))).collect();
            let mut indices = match prim["indices"].as_u64() {
                Some(a) => file.indices(a as usize).ok_or_else(|| bad("has indices that do not read"))?,
                None => (0..positions.len() as u32).collect(),
            };
            indices.truncate(indices.len() / 3 * 3);
            if indices.iter().any(|&i| i as usize >= positions.len()) {
                return Err(bad("has an index past its vertices"));
            }
            if flipped {
                wind_for_the_game(&mut indices);
            }
            wind_for_the_game(&mut indices);
            let material = prim["material"].as_u64().map(|m| &json["materials"][m as usize]);
            let texture = material
                .and_then(|m| m["pbrMetallicRoughness"]["baseColorTexture"]["index"].as_u64())
                .and_then(|t| json["textures"][t as usize]["source"].as_u64())
                .and_then(|i| file.image_bytes(i as usize, folder))
                .and_then(|bytes| picture(&bytes));
            let uvs: Vec<[f32; 2]> = match (texture.is_some(), prim["attributes"]["TEXCOORD_0"].as_u64()) {
                (true, Some(a)) => file.read(a as usize, 2).map(|v| v.chunks_exact(2).map(|c| [c[0], c[1]]).collect()).unwrap_or_default(),
                _ => Vec::new(),
            };
            let texture = texture.filter(|_| uvs.len() == positions.len());
            let factor = material
                .and_then(|m| m["pbrMetallicRoughness"]["baseColorFactor"].as_array())
                .map(|f| [0, 1, 2].map(|k| f.get(k).and_then(|x| x.as_f64()).unwrap_or(1.0) as f32))
                .unwrap_or(if texture.is_some() { [1.0, 1.0, 1.0] } else { [0.8, 0.8, 0.8] });
            let name = match material.and_then(|m| m["name"].as_str()) {
                Some(m) if m != mesh_name => format!("{mesh_name} {m}"),
                _ if pi > 0 => format!("{mesh_name} {}", pi + 1),
                _ => mesh_name.clone(),
            };
            parts.push(Part { name: name.chars().take(40).collect(), color: srgb(factor), positions, indices, uvs, texture });
        }
    }
    Ok(parts)
}

// ---- OBJ ------------------------------------------------------------------------------------------------------------------------

/// OBJ as Blender writes it (+Y up, -Z forward, metres) as the game's centimetres.
fn from_obj(v: [f32; 3]) -> [f32; 3] {
    [-v[2] * 100.0, v[0] * 100.0, v[1] * 100.0]
}

/// A .obj: a part per object (or group) and material; colours and colour pictures (`Kd`, `map_Kd`) from the .mtl it names, read
/// with `mtl` (a picture is looked for by its file name beside the model, wherever Blender wrote it was).
#[cfg(test)]
pub fn obj(text: &str, mtl: impl Fn(&str) -> Option<String>) -> Result<Vec<Part>, String> {
    obj_with(text, mtl, |_| None)
}

pub fn obj_with(text: &str, mtl: impl Fn(&str) -> Option<String>, file: impl Fn(&str) -> Option<Vec<u8>>) -> Result<Vec<Part>, String> {
    let mut vertices: Vec<[f32; 3]> = Vec::new();
    let mut coords: Vec<[f32; 2]> = Vec::new();
    let mut colors: std::collections::HashMap<String, [u8; 3]> = Default::default();
    let mut maps: std::collections::HashMap<String, String> = Default::default();
    // (object, material) -> its triangles as (vertex, texture coordinate) pairs.
    let mut order: Vec<(String, String)> = Vec::new();
    let mut faces: std::collections::HashMap<(String, String), Vec<(u32, Option<u32>)>> = Default::default();
    let (mut object, mut material) = ("Part".to_string(), String::new());
    for (n, line) in text.lines().enumerate() {
        let mut words = line.split_whitespace();
        let Some(tag) = words.next() else { continue };
        match tag {
            "v" => {
                let c: Vec<f32> = words.take(3).filter_map(|w| w.parse().ok()).collect();
                if c.len() != 3 {
                    return Err(format!("Line {} of the OBJ has a vertex that does not read.", n + 1));
                }
                vertices.push([c[0], c[1], c[2]]);
            }
            "vt" => {
                let c: Vec<f32> = words.take(2).filter_map(|w| w.parse().ok()).collect();
                // OBJ's v runs up from the bottom; pictures run down from the top.
                coords.push([c.first().copied().unwrap_or(0.0), 1.0 - c.get(1).copied().unwrap_or(0.0)]);
            }
            "o" | "g" => object = words.collect::<Vec<_>>().join(" ").chars().take(30).collect(),
            "usemtl" => material = words.collect::<Vec<_>>().join(" "),
            "mtllib" => {
                for name in words {
                    let Some(text) = mtl(name) else { continue };
                    let mut current = String::new();
                    for l in text.lines() {
                        let mut w = l.split_whitespace();
                        match w.next() {
                            Some("newmtl") => current = w.collect::<Vec<_>>().join(" "),
                            Some("Kd") => {
                                let c: Vec<f32> = w.take(3).filter_map(|x| x.parse().ok()).collect();
                                if c.len() == 3 {
                                    colors.insert(current.clone(), srgb([c[0], c[1], c[2]]));
                                }
                            }
                            Some("map_Kd") => {
                                // The last word is the path (options such as -s come first); only its file name is used.
                                if let Some(path) = w.last() {
                                    let name = path.rsplit(['/', '\\']).next().unwrap_or(path).to_string();
                                    maps.insert(current.clone(), name);
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            "f" => {
                let corners: Option<Vec<(u32, Option<u32>)>> = words
                    .map(|w| {
                        let mut it = w.split('/');
                        let index = |s: Option<&str>, len: usize| -> Option<Option<u32>> {
                            match s.filter(|s| !s.is_empty()) {
                                None => Some(None),
                                Some(s) => {
                                    let i: i64 = s.parse().ok()?;
                                    let i = if i < 0 { len as i64 + i } else { i - 1 };
                                    (0..len as i64).contains(&i).then_some(Some(i as u32))
                                }
                            }
                        };
                        let v = index(it.next(), vertices.len())??;
                        let t = index(it.next(), coords.len())?;
                        Some((v, t))
                    })
                    .collect();
                let corners = corners.ok_or_else(|| format!("Line {} of the OBJ has a face that does not read.", n + 1))?;
                let key = (object.clone(), material.clone());
                if !faces.contains_key(&key) {
                    order.push(key.clone());
                }
                let list = faces.entry(key).or_default();
                for k in 1..corners.len().saturating_sub(1) {
                    list.extend_from_slice(&[corners[0], corners[k], corners[k + 1]]);
                }
            }
            _ => {}
        }
    }
    let mut parts = Vec::new();
    for key in order {
        let global = &faces[&key];
        let (object, material) = key.clone();
        let texture = maps.get(&material).and_then(|name| file(name)).and_then(|bytes| picture(&bytes));
        let textured = texture.is_some() && global.iter().all(|c| c.1.is_some());
        // Only the corners this part uses, renumbered; a corner is its vertex and, textured, its coordinate.
        let mut local: std::collections::HashMap<(u32, Option<u32>), u32> = Default::default();
        let (mut positions, mut uvs) = (Vec::new(), Vec::new());
        let mut indices: Vec<u32> = global
            .iter()
            .map(|&(v, t)| {
                let key = (v, if textured { t } else { None });
                *local.entry(key).or_insert_with(|| {
                    positions.push(from_obj(vertices[v as usize]));
                    if let (true, Some(t)) = (textured, t) {
                        uvs.push(coords[t as usize]);
                    }
                    positions.len() as u32 - 1
                })
            })
            .collect();
        wind_for_the_game(&mut indices);
        let name = if material.is_empty() || material == "None" { object.clone() } else { format!("{object} {material}") };
        let color = if textured { [255, 255, 255] } else { colors.get(&material).copied().unwrap_or([200, 200, 200]) };
        parts.push(Part { name: name.chars().take(40).collect(), color, positions, indices, uvs, texture: texture.filter(|_| textured) });
    }
    Ok(parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn volume(p: &Part) -> f32 {
        p.indices
            .chunks_exact(3)
            .map(|t| {
                let (a, b, c) = (p.positions[t[0] as usize], p.positions[t[1] as usize], p.positions[t[2] as usize]);
                (a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0]) + a[2] * (b[0] * c[1] - b[1] * c[0])) / 6.0
            })
            .sum()
    }

    /// A 1 m cube as Blender writes it (counter-clockwise from outside), shifted forward (-Z) and up.
    const CUBE: &str = "mtllib cube.mtl\no Cube\nv -0.5 0 -1.5\nv 0.5 0 -1.5\nv 0.5 1 -1.5\nv -0.5 1 -1.5\nv -0.5 0 -0.5\nv 0.5 0 -0.5\nv 0.5 1 -0.5\nv -0.5 1 -0.5\nusemtl Red\n\
        f 1 4 3 2\nf 5 6 7 8\nf 1 2 6 5\nf 2 3 7 6\nf 3 4 8 7\nf 4 1 5 8\n";

    #[test]
    fn an_obj_cube_faces_out_in_front_and_takes_its_colour() {
        let parts = obj(CUBE, |name| (name == "cube.mtl").then(|| "newmtl Red\nKd 1.0 0.0 0.0\n".to_string())).unwrap();
        assert_eq!(parts.len(), 1);
        let p = &parts[0];
        assert_eq!((p.name.as_str(), p.color), ("Cube Red", [255, 0, 0]));
        assert_eq!((p.positions.len(), p.indices.len()), (8, 36));
        assert!((volume(p) - 1_000_000.0).abs() < 1.0, "1 m³ in cm³, facing out: {}", volume(p));
        // Blender's -Z is forward: the cube sits 50 to 150 cm in front, from the floor up to 100 cm.
        let xs: Vec<f32> = p.positions.iter().map(|v| v[0]).collect();
        assert!(xs.iter().all(|&x| (50.0..=150.0).contains(&x)), "{xs:?}");
        assert!(p.positions.iter().all(|v| (0.0..=100.0).contains(&v[2])));
    }

    #[test]
    fn an_obj_brings_its_texture_by_file_name_wherever_blender_wrote_it() {
        // Blender writes map_Kd with the full path it saved from; only the file name, beside the model, is read.
        let png = crate::skin::Image { w: 1, h: 1, rgba: vec![10, 200, 30, 255] }.png().unwrap();
        let text = "mtllib t.mtl\nv 0 0 0\nv 1 0 0\nv 0 1 0\nvt 0 0\nvt 1 0\nvt 0 1\nusemtl Skin\nf 1/1 2/2 3/3\n";
        let parts = obj_with(
            text,
            |n| (n == "t.mtl").then(|| "newmtl Skin\nKd 0.5 0.5 0.5\nmap_Kd -s 1 1 1 C:\\Users\\me\\Desktop\\skin.png\n".to_string()),
            |n| (n == "skin.png").then(|| png.clone()),
        )
        .unwrap();
        let p = &parts[0];
        assert_eq!(p.texture.as_ref().map(|t| t.rgba.clone()), Some(vec![10, 200, 30, 255]));
        assert_eq!(p.color, [255, 255, 255], "a textured part shows its picture untinted");
        // OBJ's v is flipped to the picture's top-down rows.
        assert_eq!(p.uvs, vec![[0.0, 1.0], [1.0, 1.0], [0.0, 0.0]]);
        assert!(base64(&base64_encode(b"any bytes!")).unwrap() == b"any bytes!");
    }

    #[test]
    fn a_glb_comes_back_as_it_went_out() {
        // The Model Maker's own export, read back: the same parts, sizes and places, facing out.
        let shapes: Vec<crate::modeler::Shape> = vec![
            crate::modeler::Shape::new(crate::modeler::Kind::Box, "Crate", [30.0, -10.0, 20.0], [20.0, 30.0, 40.0], [200, 100, 50]),
            crate::modeler::Shape::new(crate::modeler::Kind::Sphere, "Ball", [0.0, 25.0, 150.0], [16.0, 16.0, 16.0], [20, 200, 90]),
        ];
        let data = crate::modeler::glb("Test", &shapes, None).unwrap();
        let parts = gltf(&data, None).unwrap();
        assert_eq!(parts.len(), 2);
        for (part, shape) in parts.iter().zip(&shapes) {
            assert_eq!(part.name, shape.name);
            for k in 0..3 {
                assert!((part.color[k] as i32 - shape.color[k] as i32).abs() <= 1, "{:?} {:?}", part.color, shape.color);
                let lo = part.positions.iter().map(|p| p[k]).fold(f32::MAX, f32::min);
                let hi = part.positions.iter().map(|p| p[k]).fold(f32::MIN, f32::max);
                assert!(((lo + hi) / 2.0 - shape.position[k]).abs() < 0.01 && (hi - lo - shape.size[k]).abs() < 0.01, "{} axis {k}: {lo}..{hi}", shape.name);
            }
            assert!(volume(part) > 0.0, "{} faces in", part.name);
        }
    }

    #[test]
    fn a_gltf_with_its_buffer_inline_and_a_moved_node_reads() {
        // One triangle, base64 in a data URI, under a node moved 1 m up (glTF +Y).
        let floats: Vec<u8> = [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0].iter().flat_map(|f| f.to_le_bytes()).collect();
        const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let encoded: String = floats.chunks(3).flat_map(|c| {
            let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
            let mut s: Vec<char> = (0..4).map(|k| TABLE[(n >> (18 - 6 * k) & 63) as usize] as char).collect();
            if c.len() < 3 { s[3] = '='; }
            if c.len() < 2 { s[2] = '='; }
            s
        }).collect();
        let json = serde_json::json!({
            "asset": { "version": "2.0" },
            "scenes": [{ "nodes": [0] }],
            "nodes": [{ "translation": [0.0, 1.0, 0.0], "children": [1] }, { "mesh": 0 }],
            "meshes": [{ "name": "Tri", "primitives": [{ "attributes": { "POSITION": 0 } }] }],
            "accessors": [{ "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3" }],
            "bufferViews": [{ "buffer": 0, "byteLength": 36 }],
            "buffers": [{ "byteLength": 36, "uri": format!("data:application/octet-stream;base64,{encoded}") }],
        });
        let parts = gltf(&serde_json::to_vec(&json).unwrap(), None).unwrap();
        assert_eq!(parts[0].positions, vec![[0.0, 0.0, 100.0], [0.0, -100.0, 100.0], [100.0, 0.0, 100.0]]);
        assert_eq!(parts[0].indices, vec![0, 2, 1]);
    }

    #[test]
    fn what_is_not_read_says_why() {
        let dir = std::env::temp_dir();
        for (name, want) in [("model.fbx", "glTF 2.0"), ("model.txt", ".glb, .gltf or .obj")] {
            let path = dir.join(format!("retrora-import-{}-{name}", std::process::id()));
            std::fs::write(&path, b"x").unwrap();
            let e = read(&path).unwrap_err();
            let _ = std::fs::remove_file(&path);
            assert!(e.contains(want), "{e}");
        }
        assert!(gltf(b"glTF\x02\x00\x00\x00", None).is_err());
        assert!(obj("v 0 0 0\nf 1 2 3\n", |_| None).is_err(), "a face past the vertices");
    }
}
