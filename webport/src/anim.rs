//! A cooked 1.8.1 `AnimSequence` (UE 4.19, per-track compression): each bone track's rotation and translation keys,
//! sampled at any time. The native data after the tagged properties is: a guid flag and guid, strip flags, "cooked",
//! the four format bytes (key encoding 2 = per track), the track offsets (translation, rotation per track; -1 = none),
//! the scale offsets and strip size, the track-to-skeleton table, curve data, then the compressed byte stream.

use crate::package::{Package, Value};

#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    /// Where in the skeleton's bone tree this track drives.
    pub bone: usize,
    pub rotation: Vec<[f32; 4]>,
    pub rotation_frames: Option<Vec<f32>>,
    pub translation: Vec<[f32; 3]>,
    pub translation_frames: Option<Vec<f32>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Anim {
    pub frames: u32,
    pub length: f32,
    pub additive: bool,
    pub tracks: Vec<Track>,
}

fn f32_at(b: &[u8], p: usize) -> Option<f32> {
    Some(f32::from_le_bytes(b.get(p..p + 4)?.try_into().ok()?))
}

fn u32_at(b: &[u8], p: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(p..p + 4)?.try_into().ok()?))
}

fn u16_at(b: &[u8], p: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(p..p + 2)?.try_into().ok()?))
}

/// How many components a key stores for a format and component mask (x, y, z bits), as the engine's table has it.
fn components(format: u8, mask: u8) -> usize {
    match format {
        0 => 4,
        4 | 5 => 3,
        1 | 2 | 3 => [3, 1, 1, 2, 1, 2, 2, 3][mask as usize & 7],
        _ => 0,
    }
}

fn unpack_fixed(v: u32, bits: u32) -> f32 {
    let half = ((1u32 << (bits - 1)) - 1) as f32;
    (v as f32 - half) / half
}

/// One track's keys: `rotation` decides whether three components make a quaternion (w rebuilt) or a vector.
fn read_keys(stream: &[u8], offset: usize, frames: u32, rotation: bool) -> Option<(Vec<[f32; 4]>, Option<Vec<f32>>)> {
    let header = u32_at(stream, offset)?;
    let format = (header >> 28) as u8 & 0x0F;
    let flags = (header >> 24) as u8 & 0x0F;
    let keys = (header & 0x00FF_FFFF) as usize;
    let mask = if flags & 7 == 0 { 7 } else { flags & 7 };
    let n = components(format, flags & 7);
    let mut p = offset + 4;
    let (mut mins, mut ranges) = ([0.0f32; 3], [0.0f32; 3]);
    if format == 3 {
        let present: Vec<usize> = (0..3).filter(|k| mask & (1 << k) != 0).collect();
        for &k in &present {
            mins[k] = f32_at(stream, p)?;
            ranges[k] = f32_at(stream, p + 4)?;
            p += 8;
        }
    }
    let per_key = match format {
        0 | 1 | 5 => 4 * n,
        2 => 2 * n,
        3 | 4 => 4,
        _ => 0,
    };
    let mut out = Vec::with_capacity(keys);
    for k in 0..keys {
        let at = p + k * per_key;
        let mut v = [0.0f32; 3];
        match format {
            0 => {
                let q = [f32_at(stream, at)?, f32_at(stream, at + 4)?, f32_at(stream, at + 8)?, f32_at(stream, at + 12)?];
                out.push(q);
                continue;
            }
            1 | 5 => {
                let mut j = 0;
                for (c, slot) in v.iter_mut().enumerate() {
                    if format == 5 || mask & (1 << c) != 0 {
                        *slot = f32_at(stream, at + j * 4)?;
                        j += 1;
                    }
                }
            }
            2 => {
                let mut j = 0;
                for (c, slot) in v.iter_mut().enumerate() {
                    if mask & (1 << c) != 0 {
                        *slot = (u16_at(stream, at + j * 2)? as f32 - 32767.0) / 32767.0;
                        j += 1;
                    }
                }
            }
            3 | 4 => {
                let x = u32_at(stream, at)?;
                let raw = [unpack_fixed(x >> 21, 11), unpack_fixed((x >> 10) & 0x7FF, 11), unpack_fixed(x & 0x3FF, 10)];
                for c in 0..3 {
                    v[c] = if format == 3 { raw[c] * ranges[c] + mins[c] } else { raw[c] };
                }
            }
            _ => {}
        }
        if rotation {
            let w2 = 1.0 - v[0] * v[0] - v[1] * v[1] - v[2] * v[2];
            out.push([v[0], v[1], v[2], w2.max(0.0).sqrt()]);
        } else {
            out.push([v[0], v[1], v[2], 0.0]);
        }
    }
    let times = if flags & 8 != 0 && keys > 1 {
        let table = (p + keys * per_key + 3) & !3;
        let wide = frames >= 256;
        Some((0..keys).map(|k| if wide { u16_at(stream, table + k * 2).map(|f| f as f32) } else { stream.get(table + k).map(|&f| f as f32) }).collect::<Option<Vec<f32>>>()?)
    } else {
        None
    };
    Some((out, times))
}

/// The byte stream is the last length-prefixed array, four bytes before the end of the export.
fn byte_stream(data: &[u8], from: usize) -> Option<&[u8]> {
    let q = (from..data.len().saturating_sub(8)).find(|&q| u32_at(data, q).is_some_and(|v| v > 0 && q + 4 + v as usize + 4 == data.len()))?;
    data.get(q + 4..data.len() - 4)
}

fn align4(v: usize) -> usize {
    (v + 3) & !3
}

/// The cooked stream holds each track's chunks packed one after another (translation, rotation, scale), padded as if
/// they already stood at their offsets; the engine copies each to its offset before reading. This does the same.
fn transfer(src: &[u8], offsets: &[i32], scales: &[i32], strip: usize, frames: u32) -> Option<Vec<u8>> {
    let mut dst = vec![0u8; src.len()];
    let mut from = 0usize;
    for track in 0..offsets.len() / 2 {
        let places = [offsets[track * 2], offsets[track * 2 + 1], scales.get(track * strip.max(1)).copied().unwrap_or(-1)];
        for &place in &places {
            if place < 0 {
                continue;
            }
            let mut to = place as usize;
            let mut copy = |n: usize, from: &mut usize, to: &mut usize| -> Option<()> {
                dst.get_mut(*to..*to + n)?.copy_from_slice(src.get(*from..*from + n)?);
                *from += n;
                *to += n;
                Some(())
            };
            let header = u32_at(src, from)?;
            copy(4, &mut from, &mut to)?;
            let format = (header >> 28) as u8;
            let flags = (header >> 24) as u8 & 0x0F;
            let keys = (header & 0x00FF_FFFF) as usize;
            let n = [3usize, 1, 1, 2, 1, 2, 2, 3][flags as usize & 7];
            if format == 3 {
                copy(8 * n, &mut from, &mut to)?;
            }
            match format {
                1 => copy(4 * n * keys, &mut from, &mut to)?,
                2 => copy(2 * n * keys, &mut from, &mut to)?,
                3 | 4 | 5 => copy(4 * keys, &mut from, &mut to)?,
                _ => {}
            }
            if flags & 8 != 0 {
                let pad = align4(to) - to;
                copy(pad, &mut from, &mut to)?;
                copy(if frames < 256 { keys } else { keys * 2 }, &mut from, &mut to)?;
            }
            let pad = (align4(to) - to).min(src.len().saturating_sub(from)).min(src.len().saturating_sub(to));
            copy(pad, &mut from, &mut to)?;
        }
    }
    Some(dst)
}

pub fn read(pkg: &Package) -> Option<Anim> {
    read_checked(pkg).ok()
}

/// As `read`, saying where an animation could not be read.
pub fn read_checked(pkg: &Package) -> Result<Anim, String> {
    let e = pkg.exports.iter().find(|e| pkg.class_name(e) == "AnimSequence").ok_or("no AnimSequence")?;
    let data = pkg.export_bytes(e);
    let (props, end) = pkg.properties(data).ok_or("unreadable properties")?;
    let frames = match props.get("NumFrames") {
        Some(Value::Int(n)) => *n as u32,
        _ => 1,
    };
    let length = match props.get("SequenceLength") {
        Some(Value::Float(f)) => *f,
        _ => 0.0,
    };
    let additive = matches!(props.get("AdditiveAnimType"), Some(Value::Name(n)) if n != "AAT_None");
    let at = |p: usize, what: &str| u32_at(data, p).ok_or_else(|| format!("{what} runs past the end"));
    // The object's guid flag, the raw data's guid (always there), strip flags, "cooked".
    let mut p = end + 4 + 16 + 2 + 4;
    let formats = data.get(p..p + 4).ok_or("no formats")?;
    if formats[0] != 2 {
        return Err(format!("key encoding {} is not per-track", formats[0]));
    }
    p += 4;
    let n = at(p, "track offsets")? as usize;
    let offsets: Vec<i32> = (0..n).map(|k| at(p + 4 + k * 4, "track offset").map(|v| v as i32)).collect::<Result<_, _>>()?;
    p += 4 + n * 4;
    let ns = at(p, "scale offsets")? as usize;
    let scales: Vec<i32> = (0..ns).map(|k| at(p + 4 + k * 4, "scale offset").map(|v| v as i32)).collect::<Result<_, _>>()?;
    let strip = at(p + 4 + ns * 4, "strip size")? as usize;
    p += 4 + ns * 4 + 4;
    let mapped = at(p, "track map")? as usize;
    let bones: Vec<usize> = (0..mapped).map(|k| at(p + 4 + k * 4, "track map entry").map(|v| v as usize)).collect::<Result<_, _>>()?;
    p += 4 + mapped * 4;
    let packed = byte_stream(data, p).ok_or("no byte stream")?;
    let stream = transfer(packed, &offsets, &scales, strip, frames).ok_or("the per-track data does not fit its offsets")?;
    let mut tracks = Vec::with_capacity(bones.len());
    for (t, &bone) in bones.iter().enumerate() {
        let (to, ro) = (*offsets.get(t * 2).ok_or("track offset")?, *offsets.get(t * 2 + 1).ok_or("track offset")?);
        let (translation, translation_frames) = if to >= 0 { read_keys(&stream, to as usize, frames, false).ok_or(format!("track {t} translation"))? } else { (Vec::new(), None) };
        let (rotation, rotation_frames) = if ro >= 0 { read_keys(&stream, ro as usize, frames, true).ok_or(format!("track {t} rotation"))? } else { (Vec::new(), None) };
        tracks.push(Track { bone, rotation, rotation_frames, translation: translation.iter().map(|v| [v[0], v[1], v[2]]).collect(), translation_frames });
    }
    Ok(Anim { frames, length, additive, tracks })
}

/// Key `keys` at time `t` of `length` (seconds): the two keys either side and how far between them.
pub fn keys_at(count: usize, frames: u32, times: Option<&[f32]>, t: f32, length: f32) -> (usize, usize, f32) {
    if count <= 1 {
        return (0, 0, 0.0);
    }
    let frame = if length > 0.0 { (t.rem_euclid(length) / length) * (frames.max(2) - 1) as f32 } else { 0.0 };
    match times {
        Some(times) => {
            let next = times.iter().position(|&f| f > frame).unwrap_or(count - 1).max(1);
            let (a, b) = (times[next - 1], times[next]);
            (next - 1, next, if b > a { ((frame - a) / (b - a)).clamp(0.0, 1.0) } else { 0.0 })
        }
        None => {
            let pos = frame / (frames.max(2) - 1) as f32 * (count - 1) as f32;
            let a = (pos.floor() as usize).min(count - 1);
            (a, (a + 1).min(count - 1), pos - a as f32)
        }
    }
}
