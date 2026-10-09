//! Cooked UE 4.16 static meshes: LOD 0 of `FStaticMeshRenderData` (positions, normals, the first UV channel, triangles and
//! their sections), read after the mesh's tagged properties.

use crate::package::{Package, Reader};

pub struct Section {
    pub material: i32,
    pub first_index: u32,
    pub triangles: u32,
}

pub struct Mesh {
    pub positions: Vec<f32>,
    pub normals: Vec<f32>,
    pub uvs: Vec<f32>,
    pub indices: Vec<u32>,
    pub sections: Vec<Section>,
    /// The materials' package indices, by section material index (`StaticMaterials`).
    pub materials: Vec<i32>,
    /// The materials' paths, by section material index (Fortnite's cook drops `MaterialInterface` from StaticMaterials, so
    /// these are the mesh's material imports in order when it does).
    pub material_paths: Vec<String>,
}

/// `TResourceArray::BulkSerialize`: element size, count, then the bytes.
fn bulk<'a>(r: &mut Reader<'a>) -> Option<(usize, &'a [u8])> {
    let size = r.i32()?.max(0) as usize;
    let count = r.i32()?.max(0) as usize;
    Some((count, r.take(size.checked_mul(count)?)?))
}

fn half(h: u16) -> f32 {
    let s = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let e = ((h >> 10) & 0x1f) as i32;
    let m = (h & 0x3ff) as f32;
    match e {
        0 => s * m * 2f32.powi(-24),
        31 => s * f32::INFINITY,
        _ => s * (1.0 + m / 1024.0) * 2f32.powi(e - 15),
    }
}

/// The mesh in a package (its first StaticMesh export).
pub fn read(pkg: &Package) -> Option<Mesh> {
    let e = pkg.exports.iter().find(|e| pkg.class_name(e) == "StaticMesh")?;
    let data = pkg.export_bytes(e);
    let (_, end) = pkg.properties(data)?;
    let materials = static_materials(pkg, data);
    let mut r = Reader::new(data, end);
    if r.i32()? != 0 {
        r.guid()?; // UObject's own guid, when it has one
    }
    r.take(2)?; // strip flags
    let cooked = r.i32()? != 0;
    if !cooked {
        return None;
    }
    r.i32()?; // BodySetup
    r.i32()?; // NavCollision
    r.guid()?; // LightingGuid
    let sockets = r.i32()?.max(0) as usize;
    r.take(sockets * 4)?;
    // FStaticMeshRenderData: the LODs (an indirect array), LOD 0 first.
    let lods = r.i32()?;
    if lods < 1 {
        return None;
    }
    r.take(2)?; // the LOD's strip flags
    let n_sections = r.i32()?.max(0) as usize;
    let mut sections = Vec::with_capacity(n_sections);
    for _ in 0..n_sections {
        let material = r.i32()?;
        let first_index = r.u32()?;
        let triangles = r.u32()?;
        r.u32()?; // min vertex
        r.u32()?; // max vertex
        r.i32()?; // collision
        r.i32()?; // shadow
        sections.push(Section { material, first_index, triangles });
    }
    r.f32()?; // MaxDeviation
    // Positions.
    let _stride = r.u32()?;
    let nv = r.u32()? as usize;
    let (count, pos) = bulk(&mut r)?;
    if count != nv || pos.len() != nv * 12 {
        return None;
    }
    let positions: Vec<f32> = pos.chunks(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
    // Tangents and UVs.
    r.take(2)?; // strip flags
    let n_uv = r.u32()? as usize;
    let _stride = r.u32()?;
    let nv2 = r.u32()? as usize;
    let full_uv = r.i32()? != 0;
    let high_tangents = r.i32()? != 0;
    let (count, verts) = bulk(&mut r)?;
    if nv2 != nv || count != nv || n_uv == 0 {
        return None;
    }
    let tangent = if high_tangents { 16 } else { 8 };
    let uv_size = if full_uv { 8 } else { 4 };
    let per = tangent + n_uv * uv_size;
    if verts.len() != nv * per {
        return None;
    }
    let mut normals = Vec::with_capacity(nv * 3);
    let mut uvs = Vec::with_capacity(nv * 2);
    for v in verts.chunks(per) {
        if high_tangents {
            let z = &v[8..16];
            for k in 0..3 {
                normals.push(i16::from_le_bytes([z[k * 2], z[k * 2 + 1]]) as f32 / 32767.0);
            }
        } else {
            let z = &v[4..8];
            for &b in &z[..3] {
                normals.push(b as f32 / 127.5 - 1.0);
            }
        }
        let t = &v[tangent..tangent + uv_size];
        if full_uv {
            uvs.push(f32::from_le_bytes([t[0], t[1], t[2], t[3]]));
            uvs.push(f32::from_le_bytes([t[4], t[5], t[6], t[7]]));
        } else {
            uvs.push(half(u16::from_le_bytes([t[0], t[1]])));
            uvs.push(half(u16::from_le_bytes([t[2], t[3]])));
        }
    }
    // Colours (skipped).
    r.take(2)?;
    let _stride = r.u32()?;
    let ncol = r.u32()?;
    if ncol > 0 {
        bulk(&mut r)?;
    }
    // Indices.
    let wide = r.i32()? != 0;
    let (_, raw) = bulk(&mut r)?;
    let indices: Vec<u32> = if wide {
        raw.chunks(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
    } else {
        raw.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]]) as u32).collect()
    };
    if indices.iter().any(|&i| i as usize >= nv) {
        return None;
    }
    let mut material_paths: Vec<String> = materials.iter().filter(|&&i| i < 0).map(|&i| pkg.import_path(i)).collect();
    if material_paths.is_empty() {
        material_paths = (0..pkg.imports.len())
            .filter(|&k| matches!(pkg.imports[k].class_name.as_str(), "MaterialInstanceConstant" | "Material"))
            .map(|k| pkg.import_path(-(k as i32) - 1))
            .collect();
    }
    Some(Mesh { positions, normals, uvs, indices, sections, materials, material_paths })
}

/// `StaticMaterials`: an array of FStaticMaterial structs (MaterialInterface first); read from the tagged property directly.
fn static_materials(pkg: &Package, data: &[u8]) -> Vec<i32> {
    let mut r = Reader::new(data, 0);
    let mut out = Vec::new();
    while let Some(name) = pkg.fname(&mut r) {
        if name == "None" {
            break;
        }
        let Some(ptype) = pkg.fname(&mut r) else { break };
        let (Some(size), Some(_)) = (r.i32(), r.i32()) else { break };
        let size = size as usize;
        let mut inner = String::new();
        match ptype.as_str() {
            "StructProperty" => {
                pkg.fname(&mut r);
                r.guid();
            }
            "BoolProperty" => {
                r.u8();
            }
            "ByteProperty" | "EnumProperty" | "ArrayProperty" | "SetProperty" => inner = pkg.fname(&mut r).unwrap_or_default(),
            "MapProperty" => {
                pkg.fname(&mut r);
                pkg.fname(&mut r);
            }
            _ => {}
        }
        if r.u8() == Some(1) {
            r.guid();
        }
        let start = r.p;
        if name == "StaticMaterials" && ptype == "ArrayProperty" && inner == "StructProperty" {
            // count, then the inner struct's tag (name, type, size, index, struct name, guid, has-guid), then the elements.
            let mut a = Reader::new(data, start);
            if let Some(n) = a.i32() {
                let _ = (pkg.fname(&mut a), pkg.fname(&mut a), a.i32(), a.i32(), pkg.fname(&mut a), a.guid(), a.u8());
                for _ in 0..n.max(0) {
                    // each element: tagged properties of FStaticMaterial
                    let mut mat = 0;
                    loop {
                        let Some(pn) = pkg.fname(&mut a) else { break };
                        if pn == "None" {
                            break;
                        }
                        let Some(pt) = pkg.fname(&mut a) else { break };
                        let (Some(ps), Some(_)) = (a.i32(), a.i32()) else { break };
                        if pt == "StructProperty" {
                            pkg.fname(&mut a);
                            a.guid();
                        } else if pt == "BoolProperty" {
                            a.u8();
                        } else if matches!(pt.as_str(), "ByteProperty" | "EnumProperty" | "ArrayProperty") {
                            pkg.fname(&mut a);
                        }
                        if a.u8() == Some(1) {
                            a.guid();
                        }
                        let at = a.p;
                        if pn == "MaterialInterface" && pt == "ObjectProperty" {
                            mat = a.i32().unwrap_or(0);
                        }
                        a.p = at + ps.max(0) as usize;
                    }
                    out.push(mat);
                }
            }
        }
        r.p = start + size;
    }
    out
}
