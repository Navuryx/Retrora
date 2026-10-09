//! The island from the build's own landscape (`tools/bake_heights.py` / `tools/webbake.py`, ported): every
//! `Athena_Terrain_LS_*` level's LandscapeStreamingProxy and its components' 128 x 128 BGRA8 heightmaps (height = R << 8 | G),
//! resampled onto a regular grid. And the cooked textures (mip 0), BC1 decoded, for the minimap.

use crate::package::{Package, Reader, Value};

pub const WATER_Z: f32 = -5312.0;
pub const SEA_FLOOR: f32 = WATER_Z - 1500.0;

/// One landscape component: its world origin, vertex spacing, quads per side and (quads + 1)^2 heights.
pub struct Component {
    pub origin: (f32, f32),
    pub step: (f32, f32),
    pub quads: usize,
    pub heights: Vec<f32>,
}

/// (format, width, height, mip 0 bytes) of a cooked Texture2D export.
pub fn texture_mip0(pkg: &Package, export: usize) -> Option<(String, usize, usize, Vec<u8>)> {
    let e = pkg.exports.get(export)?;
    let data = pkg.export_bytes(e);
    let (_, end) = pkg.properties(data)?;
    let mut r = Reader::new(data, end);
    if r.i32()? != 0 {
        r.guid()?;
    }
    r.take(4)?;
    if r.i32()? == 0 {
        return None; // not cooked
    }
    let format = pkg.fname(&mut r)?;
    r.i32()?;
    let (width, height, _slices) = (r.i32()? as usize, r.i32()? as usize, r.i32()?);
    r.fstring()?;
    r.i32()?;
    if r.i32()? < 1 {
        return None;
    }
    r.i32()?;
    let (flags, _count, size, offset) = (r.u32()?, r.i32()?, r.i32()? as usize, r.i64()?);
    if flags & 0x20 != 0 {
        return None; // mip 0 not stored
    }
    let pixels = if flags & 0x100 != 0 {
        let start = (offset + pkg.total_header + pkg.uexp.len() as i64 - 4).max(0) as usize;
        pkg.ubulk.get(start..start + size)?.to_vec()
    } else if flags & 0x40 != 0 {
        r.take(size)?.to_vec()
    } else {
        let start = (offset - pkg.total_header).max(0) as usize;
        pkg.uexp.get(start..start + size)?.to_vec()
    };
    Some((format, width, height, pixels))
}

fn vec3(v: Option<&Value>, default: (f32, f32, f32)) -> (f32, f32, f32) {
    match v {
        Some(Value::Vec3(x, y, z)) => (*x, *y, *z),
        _ => default,
    }
}

fn vec4(v: Option<&Value>) -> (f32, f32, f32, f32) {
    match v {
        Some(Value::Vec4(a, b, c, d)) => (*a, *b, *c, *d),
        _ => (0.0, 0.0, 0.0, 0.0),
    }
}

/// The landscape components in one level package.
pub fn read_level(pkg: &Package) -> Vec<Component> {
    let mut out = Vec::new();
    for proxy in &pkg.exports {
        if !matches!(pkg.class_name(proxy), "LandscapeStreamingProxy" | "Landscape") {
            continue;
        }
        let Some((props, _)) = pkg.properties(pkg.export_bytes(proxy)) else { continue };
        let Some(root_ref) = props.get("RootComponent").and_then(Value::reference).filter(|r| *r > 0) else { continue };
        let Some(root_export) = pkg.exports.get(root_ref as usize - 1) else { continue };
        let Some((root, _)) = pkg.properties(pkg.export_bytes(root_export)) else { continue };
        let loc = vec3(root.get("RelativeLocation"), (0.0, 0.0, 0.0));
        let scale = vec3(root.get("RelativeScale3D"), (1.0, 1.0, 1.0));
        let section = match props.get("LandscapeSectionOffset") {
            Some(Value::IntPoint(x, y)) => (*x, *y),
            _ => (0, 0),
        };
        let refs = match props.get("LandscapeComponents") {
            Some(Value::Refs(v)) => v.clone(),
            _ => continue,
        };
        for r in refs.into_iter().filter(|r| *r > 0) {
            let Some(comp) = pkg.exports.get(r as usize - 1) else { continue };
            let Some((c, _)) = pkg.properties(pkg.export_bytes(comp)) else { continue };
            let base = (c.get("SectionBaseX").and_then(Value::int).unwrap_or(0), c.get("SectionBaseY").and_then(Value::int).unwrap_or(0));
            let quads = c.get("ComponentSizeQuads").and_then(Value::int).unwrap_or(127).max(1) as usize;
            let bias = vec4(c.get("HeightmapScaleBias"));
            let Some(tex) = c.get("HeightmapTexture").and_then(Value::reference).filter(|t| *t > 0) else { continue };
            let Some((format, w, h, pixels)) = texture_mip0(pkg, tex as usize - 1) else { continue };
            if format != "PF_B8G8R8A8" || pixels.len() != w * h * 4 {
                continue;
            }
            let (ox, oy) = ((bias.2 * w as f32).round() as usize, (bias.3 * h as f32).round() as usize);
            let mut heights = Vec::with_capacity((quads + 1) * (quads + 1));
            for j in 0..=quads {
                for i in 0..=quads {
                    let t = ((oy + j) * w + (ox + i)) * 4;
                    let (g, rr) = (*pixels.get(t + 1).unwrap_or(&128) as i32, *pixels.get(t + 2).unwrap_or(&128) as i32);
                    heights.push(loc.2 + ((rr << 8 | g) - 32768) as f32 / 128.0 * scale.2);
                }
            }
            let origin = (loc.0 + (base.0 - section.0) as f32 * scale.0, loc.1 + (base.1 - section.1) as f32 * scale.1);
            out.push(Component { origin, step: (scale.0, scale.1), quads, heights });
        }
    }
    out
}

/// Every component, found by world position.
pub struct Terrain {
    components: Vec<Component>,
    origin: (f32, f32),
    size: (f32, f32),
    grid: std::collections::HashMap<(i64, i64), usize>,
}

impl Terrain {
    pub fn new(components: Vec<Component>) -> Option<Terrain> {
        let first = components.first()?;
        let size = (first.step.0 * first.quads as f32, first.step.1 * first.quads as f32);
        let ox = components.iter().map(|c| c.origin.0).fold(f32::MAX, f32::min);
        let oy = components.iter().map(|c| c.origin.1).fold(f32::MAX, f32::min);
        let mut grid = std::collections::HashMap::new();
        for (k, c) in components.iter().enumerate() {
            grid.insert((((c.origin.0 - ox) / size.0).round() as i64, ((c.origin.1 - oy) / size.1).round() as i64), k);
        }
        Some(Terrain { components, origin: (ox, oy), size, grid })
    }

    pub fn count(&self) -> usize {
        self.components.len()
    }

    pub fn bounds(&self) -> (f32, f32, f32, f32) {
        let x0 = self.components.iter().map(|c| c.origin.0).fold(f32::MAX, f32::min);
        let y0 = self.components.iter().map(|c| c.origin.1).fold(f32::MAX, f32::min);
        let x1 = self.components.iter().map(|c| c.origin.0).fold(f32::MIN, f32::max) + self.size.0;
        let y1 = self.components.iter().map(|c| c.origin.1).fold(f32::MIN, f32::max) + self.size.1;
        (x0, y0, x1, y1)
    }

    pub fn height(&self, x: f32, y: f32) -> Option<f32> {
        let kx = ((x - self.origin.0) / self.size.0).floor() as i64;
        let ky = ((y - self.origin.1) / self.size.1).floor() as i64;
        let c = &self.components[*self.grid.get(&(kx, ky))?];
        let q = c.quads;
        let fx = ((x - c.origin.0) / c.step.0).clamp(0.0, q as f32);
        let fy = ((y - c.origin.1) / c.step.1).clamp(0.0, q as f32);
        let (i, j) = ((fx as usize).min(q - 1), (fy as usize).min(q - 1));
        let (tx, ty) = (fx - i as f32, fy - j as f32);
        let n = q + 1;
        let h = &c.heights;
        let a = h[j * n + i] + (h[j * n + i + 1] - h[j * n + i]) * tx;
        let b = h[(j + 1) * n + i] + (h[(j + 1) * n + i + 1] - h[(j + 1) * n + i]) * tx;
        Some(a + (b - a) * ty)
    }

    /// A regular grid of heights every `step` units over the landscape's bounds (the sea floor where there is no landscape):
    /// (x0, y0, nx, ny, heights row by row, x fastest).
    pub fn bake(&self, step: f32) -> (f32, f32, usize, usize, Vec<f32>) {
        let (x0, y0, x1, y1) = self.bounds();
        let nx = ((x1 - x0) / step) as usize + 1;
        let ny = ((y1 - y0) / step) as usize + 1;
        let mut out = vec![SEA_FLOOR; nx * ny];
        for iy in 0..ny {
            let y = y0 + iy as f32 * step;
            for ix in 0..nx {
                if let Some(z) = self.height(x0 + ix as f32 * step, y) {
                    out[iy * nx + ix] = z;
                }
            }
        }
        (x0, y0, nx, ny, out)
    }
}

/// BC1 (DXT1) blocks to RGBA8.
pub fn decode_bc1(data: &[u8], width: usize, height: usize) -> Vec<u8> {
    let mut out = vec![0u8; width * height * 4];
    let (bw, bh) = (width / 4, height / 4);
    let rgb = |c: u16| -> [i32; 3] { [((c >> 11) & 31) as i32 * 255 / 31, ((c >> 5) & 63) as i32 * 255 / 63, (c & 31) as i32 * 255 / 31] };
    for by in 0..bh {
        for bx in 0..bw {
            let k = (by * bw + bx) * 8;
            let Some(b) = data.get(k..k + 8) else { return out };
            let c0 = u16::from_le_bytes([b[0], b[1]]);
            let c1 = u16::from_le_bytes([b[2], b[3]]);
            let idx = u32::from_le_bytes([b[4], b[5], b[6], b[7]]);
            let (a, z) = (rgb(c0), rgb(c1));
            let mut pal = [[0i32; 4]; 4];
            pal[0] = [a[0], a[1], a[2], 255];
            pal[1] = [z[0], z[1], z[2], 255];
            if c0 > c1 {
                pal[2] = [(2 * a[0] + z[0]) / 3, (2 * a[1] + z[1]) / 3, (2 * a[2] + z[2]) / 3, 255];
                pal[3] = [(a[0] + 2 * z[0]) / 3, (a[1] + 2 * z[1]) / 3, (a[2] + 2 * z[2]) / 3, 255];
            } else {
                pal[2] = [(a[0] + z[0]) / 2, (a[1] + z[1]) / 2, (a[2] + z[2]) / 2, 255];
                pal[3] = [0, 0, 0, 0];
            }
            for p in 0..16 {
                let s = ((idx >> (2 * p)) & 3) as usize;
                let (x, y) = (bx * 4 + p % 4, by * 4 + p / 4);
                let o = (y * width + x) * 4;
                for ch in 0..4 {
                    out[o + ch] = pal[s][ch] as u8;
                }
            }
        }
    }
    out
}

/// The largest stored mip of a cooked Texture2D export no bigger than `max_dim` on either side (or the smallest there is):
/// (format, width, height, bytes). Each mip is a bCooked flag, its bulk data header (flags, count, size, offset, the data
/// itself when inline), then its size.
pub fn texture_mip(pkg: &Package, export: usize, max_dim: usize) -> Option<(String, usize, usize, Vec<u8>)> {
    let e = pkg.exports.get(export)?;
    let data = pkg.export_bytes(e);
    let (_, end) = pkg.properties(data)?;
    let mut r = Reader::new(data, end);
    if r.i32()? != 0 {
        r.guid()?;
    }
    r.take(4)?;
    if r.i32()? == 0 {
        return None;
    }
    let format = pkg.fname(&mut r)?;
    r.i32()?;
    let (mut width, mut height, _slices) = (r.i32()?.max(1) as usize, r.i32()?.max(1) as usize, r.i32()?);
    r.fstring()?;
    r.i32()?;
    let mips = r.i32()?;
    let mut best: Option<(String, usize, usize, Vec<u8>)> = None;
    for _ in 0..mips.max(0) {
        r.i32()?; // bCooked
        let (flags, _count, size, offset) = (r.u32()?, r.i32()?, r.i32()?.max(0) as usize, r.i64()?);
        let inline = if flags & 0x40 != 0 { Some(r.take(size)?) } else { None };
        let (w, h) = (r.i32()?.max(1) as usize, r.i32()?.max(1) as usize);
        width = w;
        height = h;
        if flags & 0x20 != 0 || size == 0 {
            continue; // not stored
        }
        let bytes = if let Some(b) = inline {
            Some(b.to_vec())
        } else if flags & 0x100 != 0 {
            let start = (offset + pkg.total_header + pkg.uexp.len() as i64 - 4).max(0) as usize;
            pkg.ubulk.get(start..start + size).map(|s| s.to_vec())
        } else {
            let start = (offset - pkg.total_header).max(0) as usize;
            pkg.uexp.get(start..start + size).map(|s| s.to_vec())
        };
        let Some(bytes) = bytes else { continue };
        best = Some((format.clone(), w, h, bytes));
        if w.max(h) <= max_dim {
            break;
        }
    }
    let _ = (width, height);
    best
}

/// BC3 (DXT5) blocks to RGBA8: an alpha block (two end points, 3-bit indices) then a four-colour BC1 block.
pub fn decode_bc3(data: &[u8], width: usize, height: usize) -> Vec<u8> {
    let mut out = vec![0u8; width * height * 4];
    let (bw, bh) = (width.div_ceil(4), height.div_ceil(4));
    let rgb = |c: u16| -> [i32; 3] { [((c >> 11) & 31) as i32 * 255 / 31, ((c >> 5) & 63) as i32 * 255 / 63, (c & 31) as i32 * 255 / 31] };
    for by in 0..bh {
        for bx in 0..bw {
            let k = (by * bw + bx) * 16;
            let Some(b) = data.get(k..k + 16) else { return out };
            let (a0, a1) = (b[0] as i32, b[1] as i32);
            let mut alpha = [a0, a1, 0, 0, 0, 0, 0, 0];
            if a0 > a1 {
                for i in 1..7 {
                    alpha[i + 1] = ((7 - i as i32) * a0 + i as i32 * a1) / 7;
                }
            } else {
                for i in 1..5 {
                    alpha[i + 1] = ((5 - i as i32) * a0 + i as i32 * a1) / 5;
                }
                alpha[6] = 0;
                alpha[7] = 255;
            }
            let abits = (0..6).fold(0u64, |v, i| v | (b[2 + i] as u64) << (8 * i));
            let c0 = u16::from_le_bytes([b[8], b[9]]);
            let c1 = u16::from_le_bytes([b[10], b[11]]);
            let idx = u32::from_le_bytes([b[12], b[13], b[14], b[15]]);
            let (a, z) = (rgb(c0), rgb(c1));
            let pal = [a, z, [(2 * a[0] + z[0]) / 3, (2 * a[1] + z[1]) / 3, (2 * a[2] + z[2]) / 3], [(a[0] + 2 * z[0]) / 3, (a[1] + 2 * z[1]) / 3, (a[2] + 2 * z[2]) / 3]];
            for p in 0..16 {
                let (x, y) = (bx * 4 + p % 4, by * 4 + p / 4);
                if x >= width || y >= height {
                    continue;
                }
                let o = (y * width + x) * 4;
                let c = pal[((idx >> (2 * p)) & 3) as usize];
                out[o] = c[0] as u8;
                out[o + 1] = c[1] as u8;
                out[o + 2] = c[2] as u8;
                out[o + 3] = alpha[((abits >> (3 * p)) & 7) as usize] as u8;
            }
        }
    }
    out
}
