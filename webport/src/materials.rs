use crate::package::{Package, Props, Value};
use crate::scene::package_of;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MaterialInfo {
    pub parent: Option<String>,
    pub diffuse: Option<String>,
    pub mask: Option<String>,
    pub masked: Option<bool>,
    pub water: bool,
    /// The foliage master's `Gradient_BottomColor` and `Gradient_TopColor` (linear): it paints grey leaf textures with them.
    pub gradient: Option<([f32; 3], [f32; 3])>,
    /// `ShadingModel` is `MSM_Unlit` (a base material's own, or an instance's override).
    pub unlit: Option<bool>,
    /// `BlendMode` as a look: [`LOOK_BLEND`] for translucent, [`LOOK_ADD`] for additive, [`LOOK_LIT`] otherwise.
    pub blend: Option<u8>,
    /// An emissive or glow colour parameter (linear, may be over 1): what a texture-less glow card shines.
    pub emissive: Option<[f32; 3]>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Surface {
    pub diffuse: Option<String>,
    pub mask: Option<String>,
    pub masked: bool,
    pub water: bool,
    pub gradient: Option<([f32; 3], [f32; 3])>,
    /// How it is drawn: [`LOOK_LIT`], [`LOOK_UNLIT`], [`LOOK_BLEND`] or [`LOOK_ADD`].
    pub look: u8,
    pub emissive: Option<[f32; 3]>,
}

/// A glow card's texture: shader-only glow materials (a candle's M_FakeVolumeGlow) have none, so a soft disc is made in
/// the material's emissive colour (the `#rrggbb` of its key).
pub const GLOW_TEXTURE: &str = "/retrora/glow";

/// A soft round glow, `colour` at the centre fading to nothing at the rim; alpha carries the falloff.
pub fn glow_texture(colour: [u8; 3]) -> (u32, u32, Vec<u8>) {
    let side = 64u32;
    let mut rgba = Vec::with_capacity((side * side * 4) as usize);
    for y in 0..side {
        for x in 0..side {
            let (dx, dy) = ((x as f32 + 0.5) / side as f32 * 2.0 - 1.0, (y as f32 + 0.5) / side as f32 * 2.0 - 1.0);
            let falloff = (1.0 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0);
            // Faint and tight: a dozen cards overlap around one candle, and the engine does not turn them to face you.
            let a = (falloff.powi(4) * 0.09 * 255.0) as u8;
            rgba.extend_from_slice(&[colour[0], colour[1], colour[2], a]);
        }
    }
    (side, side, rgba)
}

fn emissive_parameter(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.contains("emissive") || n.contains("glow") && n.contains("col")
}

/// Lit by the sun (most of the world).
pub const LOOK_LIT: u8 = 0;
/// Shows its texture at full brightness: matte paintings, signs, the sky.
pub const LOOK_UNLIT: u8 = 1;
/// See-through, blended by the texture's alpha: the moon, fog cards.
pub const LOOK_BLEND: u8 = 2;
/// Adds its light: glows, halos, flames.
pub const LOOK_ADD: u8 = 3;

fn blend_look(name: &str) -> u8 {
    match name {
        "BLEND_Translucent" | "BLEND_Modulate" | "BLEND_AlphaComposite" => LOOK_BLEND,
        "BLEND_Additive" => LOOK_ADD,
        _ => LOOK_LIT,
    }
}

/// A texture key's look (`...!2`), and the key without it.
pub fn split_look(key: &str) -> (&str, u8) {
    match key.rsplit_once('!') {
        Some((rest, look)) => (rest, look.parse().unwrap_or(LOOK_LIT)),
        None => (key, LOOK_LIT),
    }
}

/// What a grey texel is multiplied by (linear, 0-255 of full): mostly the top colour, some of the bottom, at the top's brightness.
fn tint_of((bottom, top): ([f32; 3], [f32; 3])) -> [u8; 3] {
    let peak = top.iter().cloned().fold(1e-4, f32::max);
    let c = |k: usize| ((0.35 * bottom[k] + 0.65 * top[k]) / peak).clamp(0.0, 1.0);
    [0, 1, 2].map(|k| (c(k) * 255.0).round() as u8)
}

/// A texture key with a tint (`path#rrggbb`) back into the package path and the tint.
pub fn split_tint(key: &str) -> (&str, Option<[u8; 3]>) {
    let key = split_look(key).0;
    let Some((path, hex)) = key.split_once('#') else { return (key, None) };
    let byte = |k: usize| hex.get(k..k + 2).and_then(|h| u8::from_str_radix(h, 16).ok());
    match (byte(0), byte(2), byte(4)) {
        (Some(r), Some(g), Some(b)) => (path, Some([r, g, b])),
        _ => (path, None),
    }
}

/// Paints a grey texture with `tint`, in linear light; a texture that already has colour is left alone.
pub fn apply_tint(rgba: &mut [u8], tint: [u8; 3]) {
    let texels = rgba.len() / 4;
    if texels == 0 {
        return;
    }
    let chroma: u64 = rgba.chunks_exact(4).map(|p| (p[0].max(p[1]).max(p[2]) - p[0].min(p[1]).min(p[2])) as u64).sum();
    if chroma / texels as u64 > 12 {
        return;
    }
    let to_linear: Vec<f32> = (0..256).map(|v| (v as f32 / 255.0).powf(2.2)).collect();
    let lut: Vec<[u8; 256]> = tint
        .iter()
        .map(|&t| {
            let f = t as f32 / 255.0;
            let mut row = [0u8; 256];
            for (v, out) in row.iter_mut().enumerate() {
                *out = ((to_linear[v] * f).powf(1.0 / 2.2) * 255.0).round() as u8;
            }
            row
        })
        .collect();
    for p in rgba.chunks_exact_mut(4) {
        for k in 0..3 {
            p[k] = lut[k][p[k] as usize];
        }
    }
}

/// Water's texture: cooked water materials keep no colour of their own (it is all shader), so one is made.
pub const WATER_TEXTURE: &str = "/retrora/water";

/// Lake water: 1.8.1's Loot Lake teal, with a faint ripple so it does not read as a flat sheet.
pub fn water_texture() -> (u32, u32, Vec<u8>) {
    let side = 32u32;
    let mut rgba = Vec::with_capacity((side * side * 4) as usize);
    for y in 0..side {
        for x in 0..side {
            let a = (x as f32 / side as f32 * std::f32::consts::TAU).sin();
            let b = ((x + 2 * y) as f32 / side as f32 * std::f32::consts::TAU).cos();
            let v = 0.5 * (a + b) * 9.0;
            rgba.extend_from_slice(&[(46.0 + v) as u8, (128.0 + v) as u8, (158.0 + v) as u8, 255]);
        }
    }
    (side, side, rgba)
}

impl Surface {
    /// The texture this surface draws with: its diffuse, plus the tint when the material paints it.
    pub fn texture(&self) -> Option<String> {
        if self.water {
            return Some(WATER_TEXTURE.to_string());
        }
        if let (None, Some(c)) = (&self.diffuse, self.emissive) {
            let peak = c.iter().cloned().fold(1e-4, f32::max);
            let [r, g, b] = c.map(|v| ((v / peak).clamp(0.0, 1.0) * 255.0).round() as u8);
            return Some(format!("{GLOW_TEXTURE}#{r:02x}{g:02x}{b:02x}!{LOOK_ADD}"));
        }
        let diffuse = self.diffuse.clone()?;
        let key = match self.gradient {
            Some(g) => {
                let [r, gr, b] = tint_of(g);
                format!("{diffuse}#{r:02x}{gr:02x}{b:02x}")
            }
            None => diffuse,
        };
        Some(if self.look == LOOK_LIT { key } else { format!("{key}!{}", self.look) })
    }

    pub fn texture_key(&self) -> Option<String> {
        let diffuse = self.diffuse.clone()?;
        match (&self.mask, self.masked) {
            (Some(mask), true) => Some(format!("{diffuse}|{mask}")),
            _ => Some(diffuse),
        }
    }
}

pub fn split_key(key: &str) -> (&str, Option<&str>) {
    match key.split_once('|') {
        Some((diffuse, mask)) => (diffuse, Some(mask)),
        None => (key, None),
    }
}

const PARENT_DEPTH: usize = 10;

fn lower(path: &str) -> String {
    package_of(path).to_ascii_lowercase()
}

pub fn is_data_texture(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    ["pivotpos", "xvector", "_uv_2", "parentindex", "noise", "flowmap", "lut"].iter().any(|k| n.contains(k))
}

fn is_diffuse_parameter(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    !n.contains("damage") && !n.contains("detail") && ["diffuse", "basecolor", "base color", "base_color", "albedo"].iter().any(|k| n.contains(k))
}

fn is_mask_parameter(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    !n.contains("damage") && (n == "masktexture" || n.contains("opacity") || n.contains("alphamask") || n.contains("alpha mask"))
}

fn diffuse_by_name(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.ends_with("_d") || n.contains("diffuse") || n.contains("basecolor") || n.contains("albedo") || n.ends_with("_color") || n.ends_with("_bc") || n.ends_with("_col")
}

fn not_colour(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    is_data_texture(&n) || ["_n", "normal", "_s", "_m", "mask", "_r", "rough", "_e", "emiss", "_ao", "spec", "_h", "height"].iter().any(|k| n.ends_with(k) || n.contains(k) && k.len() > 3)
}

fn parameters(props: &Props, key: &str) -> Vec<(String, Value)> {
    let Some(Value::Structs(list)) = props.get(key) else { return Vec::new() };
    list.iter()
        .filter_map(|p| match p.get("ParameterName") {
            Some(Value::Name(n)) => Some((n.clone(), p.get("ParameterValue").cloned().unwrap_or(Value::Other))),
            _ => None,
        })
        .collect()
}

fn blend_masked(blend: &str) -> bool {
    matches!(blend, "BLEND_Masked")
}

fn read_instance(pkg: &Package, props: &Props) -> MaterialInfo {
    let mut info = MaterialInfo { parent: props.get("Parent").and_then(Value::reference).filter(|i| *i < 0).map(|i| lower(&pkg.import_path(i))), ..Default::default() };
    for (name, value) in parameters(props, "TextureParameterValues") {
        let Some(t) = value.reference().filter(|i| *i < 0).map(|i| pkg.import_path(i)) else { continue };
        if is_data_texture(&t) {
            continue;
        }
        if info.diffuse.is_none() && is_diffuse_parameter(&name) {
            info.diffuse = Some(lower(&t));
        } else if info.mask.is_none() && is_mask_parameter(&name) {
            info.mask = Some(lower(&t));
        }
    }
    let vectors = parameters(props, "VectorParameterValues");
    info.water = vectors.iter().any(|(n, _)| n.eq_ignore_ascii_case("Water_Color"));
    let colour = |name: &str| {
        vectors.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).and_then(|(_, v)| match v {
            Value::Vec4(r, g, b, _) => Some([*r, *g, *b]),
            _ => None,
        })
    };
    if let (Some(bottom), Some(top)) = (colour("Gradient_BottomColor"), colour("Gradient_TopColor")) {
        info.gradient = Some((bottom, top));
    }
    info.emissive = vectors.iter().find(|(n, _)| emissive_parameter(n)).and_then(|(_, v)| match v {
        Value::Vec4(r, g, b, _) => Some([*r, *g, *b]),
        _ => None,
    });
    if let Some(Value::Struct(o)) = props.get("BasePropertyOverrides") {
        if matches!(o.get("bOverride_BlendMode"), Some(Value::Bool(true))) {
            if let Some(Value::Name(b)) = o.get("BlendMode") {
                info.masked = Some(blend_masked(b));
                info.blend = Some(blend_look(b));
            }
        }
        if matches!(o.get("bOverride_ShadingModel"), Some(Value::Bool(true))) {
            if let Some(Value::Name(s)) = o.get("ShadingModel") {
                info.unlit = Some(s == "MSM_Unlit");
            }
        }
    }
    info
}

fn read_base(pkg: &Package, props: &Props) -> MaterialInfo {
    let textures: Vec<String> = (0..pkg.imports.len()).filter(|&k| pkg.imports[k].class_name == "Texture2D").map(|k| pkg.import_path(-(k as i32) - 1)).collect();
    let name = |t: &String| t.rsplit(['.', '/']).next().unwrap_or("").to_string();
    let diffuse = textures.iter().find(|t| diffuse_by_name(&name(t)) && !is_data_texture(t)).or_else(|| textures.iter().find(|t| !not_colour(&name(t))));
    let masked = match props.get("BlendMode") {
        Some(Value::Name(b)) => blend_masked(b),
        _ => false,
    };
    // A cooked material keeps no expressions, so its name is the other sign (Water_Shallow_New, M_Athena_Water_Ocean).
    let named_water = pkg.exports.iter().any(|e| {
        let n = e.name.to_ascii_lowercase();
        pkg.class_name(e) == "Material" && (n.starts_with("water_") || n.contains("_water_") || n.ends_with("_water"))
    });
    let water = named_water
        || pkg.exports.iter().filter(|e| pkg.class_name(e) == "MaterialExpressionVectorParameter").any(|e| {
            pkg.properties(pkg.export_bytes(e)).is_some_and(|(p, _)| matches!(p.get("ParameterName"), Some(Value::Name(n)) if n.eq_ignore_ascii_case("Water_Color")))
        });
    let emissive = pkg.exports.iter().filter(|e| pkg.class_name(e) == "MaterialExpressionVectorParameter").find_map(|e| {
        let (p, _) = pkg.properties(pkg.export_bytes(e))?;
        match (p.get("ParameterName"), p.get("DefaultValue")) {
            (Some(Value::Name(n)), Some(Value::Vec4(r, g, b, _))) if emissive_parameter(n) => Some([*r, *g, *b]),
            _ => None,
        }
    });
    // A base material always says how it shades and blends: a cooked one keeps `ShadingModel` and `BlendMode` when they
    // are not the defaults (lit, opaque).
    let unlit = matches!(props.get("ShadingModel"), Some(Value::Name(s)) if s == "MSM_Unlit");
    let blend = match props.get("BlendMode") {
        Some(Value::Name(b)) => blend_look(b),
        _ => LOOK_LIT,
    };
    MaterialInfo { parent: None, diffuse: diffuse.map(|t| lower(t)), mask: None, masked: Some(masked), water, gradient: None, unlit: Some(unlit), blend: Some(blend), emissive }
}

/// An instance whose own export was not read (too big to fetch): its parent and diffuse guessed from what it imports.
fn from_imports(pkg: &Package) -> MaterialInfo {
    let imported = |classes: &[&str]| (0..pkg.imports.len()).filter(|&k| classes.contains(&pkg.imports[k].class_name.as_str())).map(|k| pkg.import_path(-(k as i32) - 1)).collect::<Vec<_>>();
    let parent = imported(&["Material", "MaterialInstanceConstant"]).first().map(|p| lower(p));
    let textures = imported(&["Texture2D"]);
    let name = |t: &String| t.rsplit(['.', '/']).next().unwrap_or("").to_string();
    let diffuse = textures.iter().find(|t| diffuse_by_name(&name(t)) && !is_data_texture(t)).map(|t| lower(t));
    MaterialInfo { parent, diffuse, mask: None, masked: None, water: false, gradient: None, unlit: None, blend: None, emissive: None }
}

pub fn read(pkg: &Package) -> Option<MaterialInfo> {
    let instance = |c: &str| matches!(c, "MaterialInstanceConstant" | "LandscapeMaterialInstanceConstant");
    if let Some(e) = pkg.exports.iter().find(|e| instance(pkg.class_name(e))) {
        return Some(match pkg.properties(pkg.export_bytes(e)) {
            Some((props, _)) => read_instance(pkg, &props),
            None => from_imports(pkg),
        });
    }
    let e = pkg.exports.iter().find(|e| pkg.class_name(e) == "Material")?;
    let (props, _) = pkg.properties(pkg.export_bytes(e)).unwrap_or_default();
    Some(read_base(pkg, &props))
}

pub enum Chain {
    Ready(Surface),
    Need(String),
}

fn walks_on(complete: bool, water: bool, parent: &str) -> bool {
    !complete || !water && parent.contains("water")
}

pub fn resolve(start: &str, lookup: impl Fn(&str) -> Option<Option<MaterialInfo>>) -> Chain {
    let mut surface = Surface::default();
    let mut masked: Option<bool> = None;
    let mut unlit: Option<bool> = None;
    let mut blend: Option<u8> = None;
    let mut current = start.to_string();
    for _ in 0..PARENT_DEPTH {
        let info = match lookup(&current) {
            None => return Chain::Need(current),
            Some(None) => break,
            Some(Some(info)) => info,
        };
        if surface.diffuse.is_none() {
            surface.diffuse = info.diffuse.clone();
        }
        if surface.mask.is_none() {
            surface.mask = info.mask.clone();
        }
        if masked.is_none() {
            masked = info.masked;
        }
        surface.water |= info.water;
        if surface.gradient.is_none() {
            surface.gradient = info.gradient;
        }
        if unlit.is_none() {
            unlit = info.unlit;
        }
        if surface.emissive.is_none() {
            surface.emissive = info.emissive;
        }
        if blend.is_none() {
            blend = info.blend;
        }
        // How it shades is only known once the walk reaches the base material (or an override says so).
        let complete = surface.diffuse.is_some() && masked.is_some() && (masked == Some(false) || surface.mask.is_some()) && unlit.is_some() && blend.is_some();
        match info.parent {
            Some(p) if walks_on(complete, surface.water, &p) => current = p,
            _ => break,
        }
    }
    surface.masked = masked.unwrap_or(false);
    surface.look = match (blend.unwrap_or(LOOK_LIT), unlit.unwrap_or(false)) {
        (LOOK_LIT, true) => LOOK_UNLIT,
        (look, _) => look,
    };
    Chain::Ready(surface)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn info(parent: Option<&str>, diffuse: Option<&str>, mask: Option<&str>, masked: Option<bool>) -> MaterialInfo {
        MaterialInfo { parent: parent.map(String::from), diffuse: diffuse.map(String::from), mask: mask.map(String::from), masked, water: false, gradient: None, unlit: Some(false), blend: Some(LOOK_LIT), emissive: None }
    }

    #[test]
    fn a_leaf_material_takes_its_diffuse_and_mask_from_its_parents() {
        let table: HashMap<&str, Option<MaterialInfo>> = HashMap::from([
            ("/game/leaves_01", Some(info(Some("/game/leaves_02"), None, None, None))),
            ("/game/leaves_02", Some(info(Some("/game/storm"), Some("/game/t_pine_d"), None, Some(true)))),
            ("/game/storm", Some(info(Some("/game/master"), Some("/game/t_other_d"), Some("/game/t_pine_m"), None))),
        ]);
        let get = |p: &str| table.get(p).cloned();
        let Chain::Ready(s) = resolve("/game/leaves_01", get) else { panic!("the chain is known") };
        assert_eq!(s.diffuse.as_deref(), Some("/game/t_pine_d"));
        assert_eq!(s.mask.as_deref(), Some("/game/t_pine_m"));
        assert!(s.masked);
        assert_eq!(s.texture_key().as_deref(), Some("/game/t_pine_d|/game/t_pine_m"));
        assert_eq!(split_key("/game/t_pine_d|/game/t_pine_m"), ("/game/t_pine_d", Some("/game/t_pine_m")));
    }

    #[test]
    fn an_unread_parent_is_asked_for_and_an_opaque_material_ignores_masks() {
        let table: HashMap<&str, Option<MaterialInfo>> = HashMap::from([("/game/a", Some(info(Some("/game/base"), None, Some("/game/t_m"), None)))]);
        let Chain::Need(p) = resolve("/game/a", |p| table.get(p).cloned()) else { panic!("the parent is unknown") };
        assert_eq!(p, "/game/base");
        let table: HashMap<&str, Option<MaterialInfo>> = HashMap::from([("/game/a", Some(info(None, Some("/game/t_d"), Some("/game/t_m"), Some(false))))]);
        let Chain::Ready(s) = resolve("/game/a", |p| table.get(p).cloned()) else { panic!() };
        assert_eq!(s.texture_key().as_deref(), Some("/game/t_d"));
        let Chain::Ready(s) = resolve("/game/missing", |_| Some(None)) else { panic!() };
        assert_eq!(s, Surface::default());
    }

    #[test]
    fn data_textures_and_damage_maps_are_not_colours() {
        assert!(is_data_texture("/Game/Trees/Tree_Pine_01_rgb_PivotPos_a_ParentIndexInt_UV_2"));
        assert!(is_diffuse_parameter("Base Color") && is_diffuse_parameter("Diffuse"));
        assert!(!is_diffuse_parameter("Damage reveal texture") && !is_diffuse_parameter("Damage_Diffuse"));
        assert!(is_mask_parameter("MaskTexture") && !is_mask_parameter("Mask R_Height_Inverted G_AO_Inverted"));
        assert!(diffuse_by_name("T_Athena_Bus_D") && not_colour("T_Athena_Bus_N"));
    }

    #[test]
    fn real_tree_and_bus_materials_resolve_when_the_paks_are_here() {
        let Some(root) = crate::tests_support::local_paks() else { return };
        let library = crate::tests_support::local_library(&root);
        let read = |p: &str| crate::tests_support::package(&library, &root, p).and_then(|pkg| read(&pkg));
        let bus = read("/game/athena/aircraft/materials/mi_athena_bus").unwrap();
        assert_eq!(bus.diffuse.as_deref(), Some("/game/athena/aircraft/textures/t_athena_bus_d"));
        let mut cache: HashMap<String, Option<MaterialInfo>> = HashMap::new();
        let leaves = "/game/environments/props/trees/materials/pp2/mi_pine_01_ambient_leaves";
        let surface = loop {
            match resolve(leaves, |p| cache.get(p).cloned()) {
                Chain::Ready(s) => break s,
                Chain::Need(p) => {
                    let found = read(&p);
                    cache.insert(p, found);
                }
            }
        };
        assert_eq!(surface.diffuse.as_deref(), Some("/game/environments/props/trees/textures/t_tree_pine01_d"));
        assert_eq!(surface.mask.as_deref(), Some("/game/environments/props/trees/textures/t_tree_pine01_m"));
        assert!(surface.masked);
        let ocean = read("/game/athena/environments/materials/m_athena_water_ocean").unwrap();
        assert!(ocean.water);
        // The Fortnitemares lobby's backdrop: the castle matte is unlit, the moon translucent, the halo additive.
        let look = |p: &str| {
            let info = read(p).unwrap();
            let surface_look = match (info.blend.unwrap(), info.unlit.unwrap()) {
                (LOOK_LIT, true) => LOOK_UNLIT,
                (l, _) => l,
            };
            surface_look
        };
        assert_eq!(look("/game/environments/hexmap/zones/spooky/forest/m_lobbymatte"), LOOK_UNLIT);
        assert_eq!(look("/game/packages/vistaassets/moon/trv_moon"), LOOK_BLEND);
        assert_eq!(look("/game/ui/foundation/lobby/materials/m_lobby_halo"), LOOK_ADD);
    }

    #[test]
    fn a_texture_key_carries_its_look_and_the_fetch_strips_it() {
        let s = Surface { diffuse: Some("/game/t_moon".into()), look: LOOK_BLEND, ..Default::default() };
        let key = s.texture().unwrap();
        assert_eq!(key, "/game/t_moon!2");
        assert_eq!(split_look(&key), ("/game/t_moon", LOOK_BLEND));
        assert_eq!(split_tint(&key).0, "/game/t_moon");
        let tinted = Surface { diffuse: Some("/game/t_leaf".into()), gradient: Some(([0.0; 3], [0.1, 0.2, 0.1])), look: LOOK_UNLIT, ..Default::default() }.texture().unwrap();
        assert_eq!(split_tint(&tinted).0, "/game/t_leaf");
        assert!(split_tint(&tinted).1.is_some());
    }

    #[test]
    fn grey_leaves_are_painted_with_the_gradient_and_coloured_ones_are_not() {
        let surface = Surface { diffuse: Some("/game/t_canopy_d".into()), gradient: Some(([0.018, 0.065, 0.0125], [0.08, 0.19, 0.0456])), ..Default::default() };
        let key = surface.texture().unwrap();
        let (path, tint) = split_tint(&key);
        assert_eq!(path, "/game/t_canopy_d");
        let tint = tint.unwrap();
        assert!(tint[1] > tint[0] && tint[1] > tint[2], "green leads: {tint:?}");
        let mut grey = vec![190, 190, 190, 255, 120, 120, 120, 255];
        apply_tint(&mut grey, tint);
        assert!(grey[1] > grey[0] && grey[1] > grey[2] && grey[3] == 255, "{grey:?}");
        let mut green = vec![40, 160, 30, 255];
        apply_tint(&mut green, tint);
        assert_eq!(green, vec![40, 160, 30, 255]);
        assert_eq!(Surface { diffuse: Some("/game/t_d".into()), ..Default::default() }.texture().as_deref(), Some("/game/t_d"));
    }
}
