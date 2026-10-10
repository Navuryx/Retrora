//! Cooked UE 4.16 skeletal meshes (characters): the reference skeleton and LOD 0's skinned vertices, read after the mesh's
//! tagged properties. Bytes as `USkeletalMesh::Serialize` writes them for a cooked client.

use crate::package::{Package, Reader};

pub struct Bone {
    pub name: String,
    pub parent: i32,
    /// The reference pose relative to the parent: rotation (x, y, z, w), translation, scale.
    pub rotation: [f32; 4],
    pub translation: [f32; 3],
    pub scale: [f32; 3],
}

pub struct SkelHeader {
    /// Each material slot's material (package index).
    pub materials: Vec<i32>,
    pub bones: Vec<Bone>,
    /// Where the LOD models start in the export.
    pub lod_offset: usize,
}

/// A `Skeleton` asset's bones (names, parents, reference pose): what an animation's track numbers refer to.
pub fn skeleton_bones(pkg: &Package) -> Option<Vec<Bone>> {
    let e = pkg.exports.iter().find(|e| pkg.class_name(e) == "Skeleton")?;
    let data = pkg.export_bytes(e);
    let (_, end) = pkg.properties(data)?;
    let mut r = Reader::new(data, end);
    if r.i32()? != 0 {
        r.guid()?;
    }
    read_bones(pkg, &mut r)
}

fn read_bones(pkg: &Package, r: &mut Reader) -> Option<Vec<Bone>> {
    let nb = r.i32()?.max(0) as usize;
    if nb > 2_000 {
        return None;
    }
    let mut bones = Vec::with_capacity(nb);
    for _ in 0..nb {
        let name = pkg.fname(r)?;
        let parent = r.i32()?;
        bones.push(Bone { name, parent, rotation: [0.0, 0.0, 0.0, 1.0], translation: [0.0; 3], scale: [1.0; 3] });
    }
    let np = r.i32()?.max(0) as usize;
    for k in 0..np {
        let f: Vec<f32> = (0..10).map(|_| r.f32()).collect::<Option<Vec<_>>>()?;
        if let Some(b) = bones.get_mut(k) {
            b.rotation = [f[0], f[1], f[2], f[3]];
            b.translation = [f[4], f[5], f[6]];
            b.scale = [f[7], f[8], f[9]];
        }
    }
    let nm = r.i32()?.max(0) as usize;
    for _ in 0..nm {
        pkg.fname(r)?;
        r.i32()?;
    }
    Some(bones)
}

/// Everything up to the LOD models: bounds, materials, the reference skeleton.
pub fn read_header(pkg: &Package, data: &[u8]) -> Option<SkelHeader> {
    let (_, end) = pkg.properties(data)?;
    let mut r = Reader::new(data, end);
    if r.i32()? != 0 {
        r.guid()?;
    }
    r.take(2)?; // strip flags
    r.take(28)?; // ImportedBounds: origin, extent, radius
    let n = r.i32()?.max(0) as usize;
    let mut materials = Vec::with_capacity(n);
    for _ in 0..n {
        materials.push(r.i32()?);
        pkg.fname(&mut r)?; // slot name
        r.take(8 + 16)?; // UV channel data: two flags, four densities
    }
    let bones = read_bones(pkg, &mut r)?;
    Some(SkelHeader { materials, bones, lod_offset: r.p })
}

pub struct SkelSection {
    pub material: u16,
    pub base_index: u32,
    pub triangles: u32,
    pub base_vertex: u32,
    pub vertices: u32,
    /// Section-local bone index -> skeleton bone.
    pub bone_map: Vec<u16>,
}

/// LOD 0's sections and indices; returns them and where the reader stopped.
pub fn read_sections(data: &[u8], at: usize) -> Option<(Vec<SkelSection>, Vec<u32>, usize)> {
    let mut r = Reader::new(data, at);
    let lods = r.i32()?;
    if lods < 1 {
        return None;
    }
    r.take(2)?; // strip flags
    let n = r.i32()?.max(0) as usize;
    let mut sections = Vec::with_capacity(n);
    for _ in 0..n {
        r.u16()?; // the section's strip flags
        let material = r.u16()?;
        let base_index = r.u32()?;
        let triangles = r.u32()?;
        r.u8()?; // triangle sorting
        r.i32()?; // disabled
        r.u16()?; // cloth section
        r.u8()?; // cloth LOD flag
        r.i32()?; // recompute tangent
        r.i32()?; // cast shadow
        let base_vertex = r.u32()?;
        let nb = r.i32()?.max(0) as usize;
        let bone_map = (0..nb).map(|_| r.u16()).collect::<Option<Vec<_>>>()?;
        let vertices = r.u32()?;
        r.i32()?; // max bone influences
        r.take(16)?; // cloth asset and its data
        sections.push(SkelSection { material, base_index, triangles, base_vertex, vertices, bone_map });
    }
    let size = r.u8()? as usize;
    let elem = r.i32()?.max(0) as usize;
    let count = r.i32()?.max(0) as usize;
    let raw = r.take(elem * count)?;
    let indices: Vec<u32> = if size == 4 { raw.chunks(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect() } else { raw.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]]) as u32).collect() };
    let active = r.i32()?.max(0) as usize;
    r.take(active * 2)?;
    r.i32()?; // legacy chunks (none)
    r.i32()?; // size
    let required = r.i32()?.max(0) as usize;
    r.take(required * 2)?;
    let map = r.i32()?.max(0) as usize; // MeshToImportVertexMap
    r.take(map * 4)?;
    r.i32()?; // MaxImportVertex
    Some((sections, indices, r.p))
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

/// LOD 0 of a skeletal mesh, ready to draw: vertices in the reference pose, and each vertex's eight bones (skeleton indices)
/// and weights.
pub struct SkelMesh {
    pub bones: Vec<Bone>,
    pub positions: Vec<f32>,
    pub normals: Vec<f32>,
    pub uvs: Vec<f32>,
    pub indices: Vec<u32>,
    pub sections: Vec<SkelSection>,
    pub material_paths: Vec<String>,
    pub skin_bones: Vec<u8>,
    pub skin_weights: Vec<u8>,
}

impl SkelMesh {
    /// LOD 0 with `positions` and `normals` in place of its own (a pose), as a plain mesh.
    pub fn as_static(&self, positions: Vec<f32>, normals: Vec<f32>) -> crate::mesh::Mesh {
        let sections = self.sections.iter().map(|s| crate::mesh::Section { material: s.material as i32, first_index: s.base_index, triangles: s.triangles }).collect();
        crate::mesh::Mesh { positions, normals, uvs: self.uvs.clone(), indices: self.indices.clone(), sections, materials: vec![-1; self.material_paths.len()], material_paths: self.material_paths.clone() }
    }

    /// LOD 0 in its reference pose, as a plain mesh the streamer draws like any static one.
    pub fn into_static(self) -> crate::mesh::Mesh {
        let sections = self.sections.iter().map(|s| crate::mesh::Section { material: s.material as i32, first_index: s.base_index, triangles: s.triangles }).collect();
        let materials = vec![-1; self.material_paths.len()];
        crate::mesh::Mesh { positions: self.positions, normals: self.normals, uvs: self.uvs, indices: self.indices, sections, materials, material_paths: self.material_paths }
    }
}

pub fn read(pkg: &Package) -> Option<SkelMesh> {
    let e = pkg.exports.iter().find(|e| pkg.class_name(e) == "SkeletalMesh")?;
    let data = pkg.export_bytes(e);
    let header = read_header(pkg, data)?;
    let (sections, indices, at) = read_sections(data, header.lod_offset)?;
    let mut r = Reader::new(data, at);
    r.i32()?; // the LOD's texture coordinate count
    r.take(2)?; // the vertex buffer's strip flags
    let n_uv = r.u32()?.max(1) as usize;
    let full_uv = r.i32()? != 0;
    r.take(24)?; // mesh extension, origin
    let elem = r.i32()?.max(0) as usize;
    let nv = r.i32()?.max(0) as usize;
    let verts = r.take(elem * nv)?;
    let uv_size = if full_uv { 8 } else { 4 };
    if elem != 8 + 12 + n_uv * uv_size {
        return None;
    }
    let (mut positions, mut normals, mut uvs) = (Vec::with_capacity(nv * 3), Vec::with_capacity(nv * 3), Vec::with_capacity(nv * 2));
    for v in verts.chunks(elem) {
        for &b in &v[4..7] {
            normals.push(b as f32 / 127.5 - 1.0);
        }
        for k in 0..3 {
            positions.push(f32::from_le_bytes([v[8 + k * 4], v[9 + k * 4], v[10 + k * 4], v[11 + k * 4]]));
        }
        let t = &v[20..20 + uv_size];
        if full_uv {
            uvs.push(f32::from_le_bytes([t[0], t[1], t[2], t[3]]));
            uvs.push(f32::from_le_bytes([t[4], t[5], t[6], t[7]]));
        } else {
            uvs.push(half(u16::from_le_bytes([t[0], t[1]])));
            uvs.push(half(u16::from_le_bytes([t[2], t[3]])));
        }
    }
    // The skin weights: strip flags, whether there are eight influences, the vertex count, then per vertex the bones and weights.
    r.take(2)?;
    r.i32()?;
    r.u32()?;
    let welem = r.i32()?.max(0) as usize;
    let wn = r.i32()?.max(0) as usize;
    let weights = r.take(welem * wn)?;
    if wn != nv || (welem != 8 && welem != 16) {
        return None;
    }
    let per = welem / 2;
    let mut skin_bones = vec![0u8; nv * 8];
    let mut skin_weights = vec![0u8; nv * 8];
    for s in &sections {
        for v in s.base_vertex as usize..(s.base_vertex + s.vertices) as usize {
            let w = &weights[v * welem..(v + 1) * welem];
            for k in 0..per {
                skin_bones[v * 8 + k] = s.bone_map.get(w[k] as usize).copied().unwrap_or(0) as u8;
                skin_weights[v * 8 + k] = w[per + k];
            }
        }
    }
    let material_paths = header.materials.iter().map(|&m| if m < 0 { pkg.import_path(m) } else { String::new() }).collect();
    Some(SkelMesh { bones: header.bones, positions, normals, uvs, indices, sections, material_paths, skin_bones, skin_weights })
}
