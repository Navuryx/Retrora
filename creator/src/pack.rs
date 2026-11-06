//! Cosmetic packs (`docs/cosmetic-packs.md`): the checks the server makes on upload, and writing and reading the zip.

use serde::{Deserialize, Serialize};
use std::io::{Read, Write};

pub const FORMAT: u32 = 1;
pub const KINDS: [&str; 19] = [
    "outfit", "backpack", "pickaxe", "glider", "contrail", "emote", "wrap", "banner", "loadingscreen", "music", "spray", "emoji", "toy", "hat",
    "pet", "victorypose", "bus", "consumableemote", "charactercosmetic",
];
pub const RARITIES: [&str; 18] = [
    "common", "uncommon", "rare", "epic", "legendary", "mythic", "exotic", "transcendent", "marvel", "dc", "icon", "dark", "frozen", "lava",
    "shadow", "slurp", "starwars", "gaminglegends",
];
pub const TEXTURE_MAX_BYTES: usize = 1 << 20;

/// The audio formats a pack's `audio` payload may be (the server's `cosmetic_packs.rs` checks the same), by extension: MP3, Ogg (Vorbis or Opus), WAV, FLAC, M4A/AAC.
pub const AUDIO_EXTENSIONS: [&str; 8] = ["mp3", "ogg", "oga", "opus", "wav", "flac", "m4a", "aac"];
/// A whole song as WAV or FLAC is tens of MB; a long one more.
pub const MAX_AUDIO_BYTES: usize = 64 * 1024 * 1024;

/// What audio the bytes are, read from their start (never from the name): "mp3", "ogg", "wav", "flac", "m4a" or "aac".
pub fn audio_format(data: &[u8]) -> Option<&'static str> {
    let at = |i: usize, s: &[u8]| data.get(i..i + s.len()) == Some(s);
    if at(0, b"ID3") || (data.len() > 2 && data[0] == 0xFF && data[1] & 0xE6 == 0xE2) {
        // An ID3 tag, or an MPEG audio frame (sync bits, layer III or II).
        Some("mp3")
    } else if at(0, b"OggS") {
        Some("ogg")
    } else if at(0, b"RIFF") && at(8, b"WAVE") {
        Some("wav")
    } else if at(0, b"fLaC") {
        Some("flac")
    } else if at(4, b"ftyp") {
        Some("m4a")
    } else if data.len() > 2 && data[0] == 0xFF && data[1] & 0xF6 == 0xF0 {
        // ADTS AAC.
        Some("aac")
    } else {
        None
    }
}

pub const TEXTURE_MAX_SIDE: u32 = 1024;

/// The official item a kind is drawn on when a build has no assets of the pack's own.
pub fn default_base(kind: &str) -> &'static str {
    match kind {
        "outfit" => "AthenaCharacter:CID_005_Athena_Commando_M_Default",
        "pickaxe" => "AthenaPickaxe:DefaultPickaxe",
        "glider" => "AthenaGlider:DefaultGlider",
        // Dance Moves, the emote every 1.8.1 player has.
        "emote" => "AthenaDance:EID_DanceMoves",
        // The first back bling (Season 2), which the server knows.
        "backpack" => "AthenaBackpack:BID_001_BlueSquire",
        // The lobby music every Retrora player has (the server's own default).
        "music" => "AthenaMusicPack:Retrora_Default",
        _ => "",
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Payload {
    #[serde(rename = "type")]
    pub kind: String,
    pub file: String,
    /// The official material a painted texture replaces (the Skin Studio's `texture` and `material-texture` payloads).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<String>,
}

/// `cosmetic.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Meta {
    pub format: u32,
    pub kind: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "common")]
    pub rarity: String,
    #[serde(default)]
    pub base: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    #[serde(default)]
    pub everyone: bool,
    pub payloads: Vec<Payload>,
}

fn common() -> String {
    "common".into()
}

/// (width, height) of a PNG, from its header.
pub fn png_size(data: &[u8]) -> Option<(u32, u32)> {
    if data.len() < 24 || &data[..8] != b"\x89PNG\r\n\x1a\n" || &data[12..16] != b"IHDR" {
        return None;
    }
    Some((u32::from_be_bytes(data[16..20].try_into().ok()?), u32::from_be_bytes(data[20..24].try_into().ok()?)))
}

/// What the server would refuse about a pack, as sentences (empty when it is fine). `files` is what the zip will hold.
pub fn check(meta: &Meta, files: &[(String, Vec<u8>)]) -> Vec<String> {
    let mut problems = Vec::new();
    if meta.format != FORMAT {
        problems.push(format!("The format must be {FORMAT}."));
    }
    if !KINDS.contains(&meta.kind.as_str()) {
        problems.push("Pick a kind.".into());
    }
    if meta.name.trim().is_empty() || meta.name.chars().count() > 40 {
        problems.push("The name needs 1 to 40 characters.".into());
    }
    if meta.description.chars().count() > 200 {
        problems.push("The description is at most 200 characters.".into());
    }
    if !RARITIES.contains(&meta.rarity.as_str()) {
        problems.push("Pick a rarity.".into());
    }
    if !meta.base.contains(':') {
        problems.push("The base item must be an official template id, like AthenaCharacter:CID_005_Athena_Commando_M_Default.".into());
    }
    if !(1..=64).contains(&meta.payloads.len()) {
        problems.push("A pack needs at least a texture or another file (1 to 64).".into());
    }
    for p in &meta.payloads {
        let parts: Vec<&str> = p.file.split(['/', '\\']).collect();
        if parts.contains(&"..") || p.file.contains(':') || p.file.starts_with(['/', '\\']) {
            problems.push(format!("{} must be a plain path inside the zip.", p.file));
        }
        if !files.iter().any(|(name, _)| name == &p.file) {
            problems.push(format!("{} is missing from the pack.", p.file));
        }
    }
    let audio: Vec<&Payload> = meta.payloads.iter().filter(|p| p.kind == "audio").collect();
    if audio.len() > 1 {
        problems.push("At most one audio file per pack.".into());
    }
    if let Some((name, data)) = audio.first().and_then(|a| files.iter().find(|(n, _)| n == &a.file)) {
        let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
        if !AUDIO_EXTENSIONS.contains(&ext.as_str()) {
            problems.push(format!("The audio must be one of: {}.", AUDIO_EXTENSIONS.join(", ")));
        } else if audio_format(data).is_none() {
            problems.push("The audio file is not MP3, Ogg, WAV, FLAC or M4A/AAC inside.".into());
        }
        if data.len() > MAX_AUDIO_BYTES {
            problems.push(format!("The audio is over {} MB.", MAX_AUDIO_BYTES / (1024 * 1024)));
        }
    }
    let textures: Vec<&Payload> = meta.payloads.iter().filter(|p| p.kind == "texture").collect();
    if textures.len() > 1 {
        problems.push("At most one texture per pack.".into());
    }
    if meta.payloads.iter().any(|p| p.kind == "pak") && meta.template.as_deref().unwrap_or("").is_empty() {
        problems.push("A pack with a pak needs its own template id.".into());
    }
    if let Some(texture) = textures.first().and_then(|t| files.iter().find(|(n, _)| n == &t.file)) {
        match png_size(&texture.1) {
            None => problems.push("The texture must be a PNG.".into()),
            Some((w, h)) if !(w.is_power_of_two() && h.is_power_of_two()) || w.max(h) > TEXTURE_MAX_SIDE => {
                problems.push(format!("The texture is {w}x{h}: each side must be a power of two (256, 512, 1024) up to {TEXTURE_MAX_SIDE}."))
            }
            _ => {}
        }
        if texture.1.len() > TEXTURE_MAX_BYTES {
            problems.push("The texture is over 1 MB.".into());
        }
    }
    problems.dedup();
    problems
}

/// Writes the zip (cosmetic.json first), refusing a pack the server would.
pub fn write(path: &std::path::Path, meta: &Meta, files: &[(String, Vec<u8>)]) -> Result<(), String> {
    let problems = check(meta, files);
    if !problems.is_empty() {
        return Err(problems.join(" "));
    }
    let file = std::fs::File::create(path).map_err(|e| format!("Could not save {}: {e}", path.display()))?;
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default();
    let json = serde_json::to_vec_pretty(meta).map_err(|e| e.to_string())?;
    for (name, data) in std::iter::once(("cosmetic.json", json.as_slice())).chain(files.iter().map(|(n, d)| (n.as_str(), d.as_slice()))) {
        zip.start_file(name, options).map_err(|e| e.to_string())?;
        zip.write_all(data).map_err(|e| e.to_string())?;
    }
    zip.finish().map_err(|e| e.to_string())?;
    Ok(())
}

/// A pack's cosmetic.json and its other files.
pub fn read(path: &std::path::Path) -> Result<(Meta, Vec<(String, Vec<u8>)>), String> {
    let file = std::fs::File::open(path).map_err(|e| format!("Could not open {}: {e}", path.display()))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|_| "That is not a zip.".to_string())?;
    let mut meta = None;
    let mut files = Vec::new();
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| e.to_string())?;
        if entry.is_dir() || entry.size() > 1 << 30 {
            continue;
        }
        let mut data = Vec::new();
        entry.read_to_end(&mut data).map_err(|e| e.to_string())?;
        if entry.name() == "cosmetic.json" {
            meta = Some(serde_json::from_slice::<Meta>(&data).map_err(|e| format!("cosmetic.json does not read: {e}"))?);
        } else {
            files.push((entry.name().to_string(), data));
        }
    }
    Ok((meta.ok_or("The zip has no cosmetic.json, so it is not a Retrora pack.")?, files))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A valid PNG header of the given size (the checks read only the header).
    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut out = b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR".to_vec();
        out.extend_from_slice(&w.to_be_bytes());
        out.extend_from_slice(&h.to_be_bytes());
        out.extend_from_slice(&[8, 6, 0, 0, 0]);
        out
    }

    fn meta() -> Meta {
        Meta {
            format: 1,
            kind: "outfit".into(),
            name: "Umbral".into(),
            description: "A dark coat and a glowing blade.".into(),
            rarity: "dark".into(),
            base: default_base("outfit").into(),
            template: None,
            everyone: false,
            payloads: vec![Payload { kind: "texture".into(), file: "texture.png".into(), material: None }],
        }
    }

    #[test]
    fn a_pack_round_trips() {
        let files = vec![("texture.png".to_string(), png(512, 512))];
        let path = std::env::temp_dir().join(format!("retrora-pack-{}.zip", std::process::id()));
        write(&path, &meta(), &files).unwrap();
        let (back, got) = read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!((back, got), (meta(), files));
    }

    #[test]
    fn what_the_server_refuses_is_named() {
        let ok = vec![("texture.png".to_string(), png(256, 256))];
        assert!(check(&meta(), &ok).is_empty());
        assert!(!check(&meta(), &[("texture.png".into(), png(500, 512))]).is_empty(), "not a power of two");
        assert!(!check(&meta(), &[("texture.png".into(), png(2048, 2048))]).is_empty(), "too big");
        assert!(!check(&meta(), &[]).is_empty(), "the texture is missing");
        assert!(!check(&Meta { name: "x".repeat(41), ..meta() }, &ok).is_empty());
        assert!(!check(&Meta { base: "CID_005".into(), ..meta() }, &ok).is_empty());
        assert!(!check(&Meta { payloads: vec![Payload { kind: "texture".into(), file: "../x.png".into(), material: None }], ..meta() }, &ok).is_empty());
        assert_eq!(png_size(&png(8, 4)), Some((8, 4)));
        // A music pack's track: a real MP3 is fine; a renamed program, or a .mid, is not.
        let music = |file: &str, data: &[u8]| {
            let meta = Meta { kind: "music".into(), base: "AthenaMusicPack:MusicPack_000_Default".into(), payloads: vec![Payload { kind: "audio".into(), file: file.into(), material: None }], ..meta() };
            check(&meta, &[(file.to_string(), data.to_vec())])
        };
        assert!(music("theme.mp3", b"ID3\x04\x00").is_empty(), "{:?}", music("theme.mp3", b"ID3\x04\x00"));
        assert!(!music("theme.mp3", b"MZ\x90").is_empty());
        assert!(!music("theme.mid", b"MThd").is_empty());
    }
}
