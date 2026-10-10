use std::cell::RefCell;
use wasm_bindgen::prelude::*;

pub const SKIN_SIZE: u32 = 512;
pub const SKIN_REGIONS: [(&str, [f32; 4]); 4] = [
    ("head", [0.0, 0.0, 0.5, 0.5]),
    ("body", [0.5, 0.0, 1.0, 0.5]),
    ("arms", [0.0, 0.5, 0.5, 1.0]),
    ("legs", [0.5, 0.5, 1.0, 1.0]),
];
const MAX_SIDE: u32 = 1024;

pub fn region_uv(part: &str) -> Option<[f32; 4]> {
    SKIN_REGIONS.iter().find(|(name, _)| *name == part).map(|(_, uv)| *uv)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Skin {
    pub id: i64,
    pub base: String,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

thread_local! {
    static SKIN: RefCell<Option<Skin>> = const { RefCell::new(None) };
    static FRESH: RefCell<bool> = const { RefCell::new(false) };
}

pub fn set_skin(skin: Option<Skin>) {
    SKIN.with(|s| *s.borrow_mut() = skin);
    FRESH.with(|f| *f.borrow_mut() = true);
}

pub fn current_skin() -> Option<Skin> {
    SKIN.with(|s| s.borrow().clone())
}

pub fn take_skin_change() -> Option<Option<Skin>> {
    let fresh = FRESH.with(|f| std::mem::replace(&mut *f.borrow_mut(), false));
    fresh.then(current_skin)
}

#[wasm_bindgen]
pub fn custom_skin_info() -> String {
    match current_skin() {
        Some(s) => serde_json::json!({ "id": s.id, "name": s.name, "base": s.base, "width": s.width, "height": s.height }).to_string(),
        None => "null".into(),
    }
}

fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let p = a as i16 + b as i16 - c as i16;
    let (pa, pb, pc) = ((p - a as i16).abs(), (p - b as i16).abs(), (p - c as i16).abs());
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

fn unfilter(raw: &[u8], row: usize, height: usize, bpp: usize) -> Result<Vec<u8>, String> {
    let mut out = vec![0u8; row * height];
    for y in 0..height {
        let line = &raw[y * (row + 1)..(y + 1) * (row + 1)];
        let (kind, src) = (line[0], &line[1..]);
        for x in 0..row {
            let a = if x >= bpp { out[y * row + x - bpp] } else { 0 };
            let b = if y > 0 { out[(y - 1) * row + x] } else { 0 };
            let c = if y > 0 && x >= bpp { out[(y - 1) * row + x - bpp] } else { 0 };
            let predicted = match kind {
                0 => 0,
                1 => a,
                2 => b,
                3 => ((a as u16 + b as u16) / 2) as u8,
                4 => paeth(a, b, c),
                _ => return Err("bad PNG filter".into()),
            };
            out[y * row + x] = src[x].wrapping_add(predicted);
        }
    }
    Ok(out)
}

pub fn decode_png(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    if !bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Err("not a PNG".into());
    }
    let (mut header, mut palette, mut alpha, mut data): (Option<&[u8]>, &[u8], &[u8], Vec<u8>) = (None, &[], &[], Vec::new());
    let mut at = 8;
    while at + 12 <= bytes.len() {
        let len = be32(&bytes[at..]) as usize;
        let end = at + 12 + len;
        if end > bytes.len() {
            return Err("truncated PNG".into());
        }
        let body = &bytes[at + 8..at + 8 + len];
        match &bytes[at + 4..at + 8] {
            b"IHDR" => header = Some(body),
            b"PLTE" => palette = body,
            b"tRNS" => alpha = body,
            b"IDAT" => data.extend_from_slice(body),
            b"IEND" => break,
            _ => {}
        }
        at = end;
    }
    let h = header.filter(|h| h.len() == 13).ok_or("PNG has no header")?;
    let (width, height, depth, color) = (be32(h), be32(&h[4..]), h[8] as usize, h[9]);
    if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE || h[12] != 0 {
        return Err("unsupported PNG size or interlacing".into());
    }
    let channels = match color {
        0 | 3 => 1,
        2 => 3,
        4 => 2,
        6 => 4,
        _ => return Err("unsupported PNG colour type".into()),
    };
    let (w, hgt) = (width as usize, height as usize);
    let row = (w * channels * depth).div_ceil(8);
    let raw = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&data, (row + 1) * hgt).map_err(|_| "bad PNG data")?;
    if raw.len() != (row + 1) * hgt {
        return Err("PNG data is the wrong size".into());
    }
    let pixels = unfilter(&raw, row, hgt, (channels * depth / 8).max(1))?;
    let sample = |line: &[u8], index: usize| -> u8 {
        match depth {
            8 => line[index],
            16 => line[index * 2],
            _ => {
                let bit = index * depth;
                let v = (line[bit / 8] >> (8 - depth - bit % 8)) & ((1u8 << depth) - 1);
                if color == 3 { v } else { (v as u16 * 255 / ((1u16 << depth) - 1)) as u8 }
            }
        }
    };
    let mut rgba = Vec::with_capacity(w * hgt * 4);
    for y in 0..hgt {
        let line = &pixels[y * row..(y + 1) * row];
        for x in 0..w {
            let s = |c: usize| sample(line, x * channels + c);
            let px = match color {
                0 => [s(0), s(0), s(0), 255],
                2 => [s(0), s(1), s(2), 255],
                3 => {
                    let i = s(0) as usize;
                    let rgb = palette.get(i * 3..i * 3 + 3).ok_or("PNG palette index out of range")?;
                    [rgb[0], rgb[1], rgb[2], alpha.get(i).copied().unwrap_or(255)]
                }
                4 => [s(0), s(0), s(0), s(1)],
                _ => [s(0), s(1), s(2), s(3)],
            };
            rgba.extend_from_slice(&px);
        }
    }
    Ok((width, height, rgba))
}

pub fn skin_from_equipped(equipped: &serde_json::Value, png: &[u8]) -> Result<Skin, String> {
    let custom = &equipped["custom"];
    let (width, height, rgba) = decode_png(png)?;
    Ok(Skin {
        id: custom["id"].as_i64().unwrap_or(0),
        base: custom["base"].as_str().unwrap_or("").to_string(),
        name: custom["name"].as_str().unwrap_or("").to_string(),
        width,
        height,
        rgba,
    })
}

#[cfg(target_arch = "wasm32")]
async fn fetch(url: &str, token: Option<&str>) -> Result<web_sys::Response, JsValue> {
    use wasm_bindgen::JsCast;
    let window = web_sys::window().ok_or_else(|| JsValue::from_str("no window"))?;
    let init = web_sys::RequestInit::new();
    init.set_method("GET");
    init.set_mode(web_sys::RequestMode::Cors);
    let request = web_sys::Request::new_with_str_and_init(url, &init)?;
    if let Some(t) = token {
        request.headers().set("Authorization", &format!("Bearer {t}"))?;
    }
    let response: web_sys::Response = wasm_bindgen_futures::JsFuture::from(window.fetch_with_request(&request)).await?.dyn_into()?;
    if !response.ok() {
        return Err(JsValue::from_str(&format!("{url}: HTTP {}", response.status())));
    }
    Ok(response)
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen]
pub async fn load_custom_skin(api_base: String, token: String) -> Result<bool, JsValue> {
    use wasm_bindgen_futures::JsFuture;
    let api = api_base.trim_end_matches('/');
    let response = fetch(&format!("{api}/api/v1/cosmetics/equipped"), Some(&token)).await?;
    let text = JsFuture::from(response.text()?).await?.as_string().unwrap_or_default();
    let equipped: serde_json::Value = serde_json::from_str(&text).map_err(|e| JsValue::from_str(&e.to_string()))?;
    let Some(path) = equipped["custom"]["texture_url"].as_str() else {
        set_skin(None);
        return Ok(false);
    };
    let response = fetch(&format!("{api}{path}"), None).await?;
    let buffer = JsFuture::from(response.array_buffer()?).await?;
    let png = js_sys::Uint8Array::new(&buffer).to_vec();
    let skin = skin_from_equipped(&equipped, &png).map_err(|e| JsValue::from_str(&e))?;
    set_skin(Some(skin));
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(kind: &[u8], data: &[u8]) -> Vec<u8> {
        let mut out = (data.len() as u32).to_be_bytes().to_vec();
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        out.extend_from_slice(&[0, 0, 0, 0]);
        out
    }

    fn png(width: u32, height: u32, color: u8, depth: u8, raw: &[u8], extra: &[(&[u8], &[u8])]) -> Vec<u8> {
        let mut ihdr = width.to_be_bytes().to_vec();
        ihdr.extend_from_slice(&height.to_be_bytes());
        ihdr.extend_from_slice(&[depth, color, 0, 0, 0]);
        let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        out.extend(chunk(b"IHDR", &ihdr));
        for (kind, data) in extra {
            out.extend(chunk(kind, data));
        }
        out.extend(chunk(b"IDAT", &miniz_oxide::deflate::compress_to_vec_zlib(raw, 6)));
        out.extend(chunk(b"IEND", &[]));
        out
    }

    #[test]
    fn rgba_rows_with_up_and_sub_filters_decode() {
        let raw = [0, 10, 20, 30, 255, 40, 50, 60, 128, 2, 0, 0, 0, 0, 0, 0, 0, 0];
        let (w, h, rgba) = decode_png(&png(2, 2, 6, 8, &raw, &[])).unwrap();
        assert_eq!((w, h), (2, 2));
        assert_eq!(&rgba[..8], &[10, 20, 30, 255, 40, 50, 60, 128]);
        assert_eq!(&rgba[8..], &[10, 20, 30, 255, 40, 50, 60, 128]);
        let sub = [1, 10, 20, 30, 255, 5, 5, 5, 0];
        let (_, _, rgba) = decode_png(&png(2, 1, 6, 8, &sub, &[])).unwrap();
        assert_eq!(rgba, vec![10, 20, 30, 255, 15, 25, 35, 255]);
    }

    #[test]
    fn palette_images_use_their_transparency() {
        let raw = [0, 0b0001_0000];
        let plte: &[u8] = &[255, 0, 0, 0, 0, 255];
        let trns: &[u8] = &[255, 7];
        let (_, _, rgba) = decode_png(&png(2, 1, 3, 4, &raw, &[(b"PLTE", plte), (b"tRNS", trns)])).unwrap();
        assert_eq!(rgba, vec![0, 0, 255, 7, 255, 0, 0, 255]);
    }

    #[test]
    fn junk_is_refused() {
        assert!(decode_png(b"not a png").is_err());
        assert!(decode_png(&png(2, 2, 6, 8, &[0, 1, 2], &[])).is_err());
    }

    #[test]
    fn regions_cover_the_skin_layout() {
        assert_eq!(region_uv("legs"), Some([0.5, 0.5, 1.0, 1.0]));
        assert_eq!(region_uv("tail"), None);
    }

    #[test]
    fn a_new_skin_is_handed_over_once() {
        let skin = Skin { id: 3, base: "AthenaCharacter:CID_028_Athena_Commando_F".into(), name: "Gold".into(), width: 1, height: 1, rgba: vec![1, 2, 3, 4] };
        set_skin(Some(skin.clone()));
        assert_eq!(take_skin_change(), Some(Some(skin)));
        assert_eq!(take_skin_change(), None);
        assert!(custom_skin_info().contains("\"id\":3"));
    }
}
