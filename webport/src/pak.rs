//! UE4 pak files as 1.8.1 ships them (`tools/extract_cosmetics.py` `read_index` / `extract_entry`, ported): the footer at the
//! end, a plaintext index, and entries that are stored or zlib blocks. The page reads only the bytes it needs from each pak
//! (`File.slice`), so everything here works on byte slices.

pub const PAK_MAGIC: u32 = 0x5A6F_12E1;

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn i32_at(b: &[u8], at: usize) -> Option<i32> {
    u32_at(b, at).map(|v| v as i32)
}

fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

/// Where a pak's index is: (version, index offset, index size), from the last bytes of the file (45 or 44 of them).
pub fn footer(tail: &[u8]) -> Option<(u32, u64, u64)> {
    for footer_len in [45usize, 44] {
        if tail.len() < footer_len {
            continue;
        }
        let foot = &tail[tail.len() - footer_len..];
        let base = footer_len - 44;
        if u32_at(foot, base)? == PAK_MAGIC {
            return Some((u32_at(foot, base + 4)?, u64_at(foot, base + 8)?, u64_at(foot, base + 16)?));
        }
    }
    None
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub offset: u64,
    pub csize: u64,
    pub usize: u64,
    pub method: u32,
    pub blocks: Vec<(u64, u64)>,
}

fn fstring(b: &[u8], pos: &mut usize) -> Option<String> {
    let n = i32_at(b, *pos)?;
    *pos += 4;
    if n < 0 {
        let n = (-n) as usize;
        let units: Vec<u16> = b.get(*pos..*pos + n * 2)?.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        *pos += n * 2;
        Some(String::from_utf16_lossy(&units).trim_end_matches('\0').to_string())
    } else {
        let n = n as usize;
        let s: String = b.get(*pos..*pos + n)?.iter().map(|&c| c as char).collect();
        *pos += n;
        Some(s.trim_end_matches('\0').to_string())
    }
}

/// The index: its mount point and entries. An encrypted index is refused (its first "length" is noise).
pub fn parse_index(index: &[u8], version: u32) -> Result<(String, Vec<Entry>), String> {
    let first = i32_at(index, 0).ok_or("the index is empty")?;
    if !(1..4096).contains(&first.abs()) {
        return Err("the index looks encrypted".into());
    }
    let mut pos = 0;
    let mount = fstring(index, &mut pos).ok_or("no mount point")?;
    let count = i32_at(index, pos).ok_or("no entry count")?;
    pos += 4;
    if !mount.ends_with('/') || count < 0 || count as usize * 40 > index.len() {
        return Err("the index looks encrypted".into());
    }
    let mut entries = Vec::with_capacity(count as usize);
    // The count is a limit, not a promise (1.8.1's says a few more than there are).
    for _ in 0..count {
        let Some(name) = fstring(index, &mut pos) else { break };
        let (Some(offset), Some(csize), Some(usize_), Some(method)) = (u64_at(index, pos), u64_at(index, pos + 8), u64_at(index, pos + 16), u32_at(index, pos + 24)) else {
            break;
        };
        pos += 28;
        if version <= 1 {
            pos += 8;
        }
        pos += 20; // sha1
        let mut blocks = Vec::new();
        if version >= 3 && method != 0 {
            let Some(nb) = u32_at(index, pos) else { break };
            pos += 4;
            if pos + 16 * nb as usize > index.len() {
                break;
            }
            for _ in 0..nb {
                blocks.push((u64_at(index, pos).unwrap_or(0), u64_at(index, pos + 8).unwrap_or(0)));
                pos += 16;
            }
        }
        if version >= 3 {
            pos += 5; // encrypted flag, block size
        }
        entries.push(Entry { name, offset, csize, usize: usize_, method, blocks });
    }
    Ok((mount, entries))
}

/// The entry header the pak repeats in front of the data.
pub fn header_len(version: u32, e: &Entry) -> u64 {
    let mut n = 8 + 8 + 8 + 4 + 20;
    if version >= 3 && e.method != 0 {
        n += 4 + 16 * e.blocks.len() as u64;
    }
    if version >= 3 {
        n += 5;
    }
    n
}

/// The bytes of the pak to read for an entry: (start, length). Generous for compressed entries, whose block offsets are read
/// relative to the entry either way (see [`extract`]).
pub fn span(version: u32, e: &Entry) -> (u64, u64) {
    let hdr = header_len(version, e);
    if e.method == 0 {
        return (e.offset, hdr + e.usize);
    }
    let last = e.blocks.iter().map(|b| b.1).max().unwrap_or(e.csize);
    (e.offset, hdr + last.max(e.csize) + hdr)
}

/// An entry's bytes, from what [`span`] said to read (starting at the entry's offset).
pub fn extract(version: u32, e: &Entry, raw: &[u8]) -> Option<Vec<u8>> {
    let hdr = header_len(version, e) as usize;
    if e.method == 0 {
        return raw.get(hdr..hdr + e.usize as usize).map(|s| s.to_vec());
    }
    let mut out = Vec::with_capacity(e.usize as usize);
    for &(bs, be) in &e.blocks {
        let len = be.saturating_sub(bs) as usize;
        // Block offsets count from the entry (newer paks), or from the data after its header; whichever starts a zlib stream.
        let mut done = false;
        for at in [bs as usize, hdr + bs as usize] {
            let Some(chunk) = raw.get(at..(at + len).min(raw.len())) else { continue };
            if chunk.len() < 2 || chunk[0] != 0x78 {
                continue;
            }
            if let Ok(data) = miniz_oxide::inflate::decompress_to_vec_zlib(chunk) {
                out.extend_from_slice(&data);
                done = true;
                break;
            }
        }
        if !done {
            return None;
        }
        if out.len() >= e.usize as usize {
            break;
        }
    }
    out.truncate(e.usize as usize);
    Some(out)
}
