use crate::package::{Package, Props, Value};
use crate::scene::package_of;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MaterialInfo {
    pub parent: Option<String>,
    pub diffuse: Option<String>,
    pub mask: Option<String>,
    pub masked: Option<bool>,
    pub water: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Surface {
    pub diffuse: Option<String>,
    pub mask: Option<String>,
    pub masked: bool,
    pub water: bool,
}

impl Surface {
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
    info.water = parameters(props, "VectorParameterValues").iter().any(|(n, _)| n.eq_ignore_ascii_case("Water_Color"));
    if let Some(Value::Struct(o)) = props.get("BasePropertyOverrides") {
        if matches!(o.get("bOverride_BlendMode"), Some(Value::Bool(true))) {
            if let Some(Value::Name(b)) = o.get("BlendMode") {
                info.masked = Some(blend_masked(b));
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
    let water = pkg.exports.iter().filter(|e| pkg.class_name(e) == "MaterialExpressionVectorParameter").any(|e| {
        pkg.properties(pkg.export_bytes(e)).is_some_and(|(p, _)| matches!(p.get("ParameterName"), Some(Value::Name(n)) if n.eq_ignore_ascii_case("Water_Color")))
    });
    MaterialInfo { parent: None, diffuse: diffuse.map(|t| lower(t)), mask: None, masked: Some(masked), water }
}

/// An instance whose own export was not read (too big to fetch): its parent and diffuse guessed from what it imports.
fn from_imports(pkg: &Package) -> MaterialInfo {
    let imported = |classes: &[&str]| (0..pkg.imports.len()).filter(|&k| classes.contains(&pkg.imports[k].class_name.as_str())).map(|k| pkg.import_path(-(k as i32) - 1)).collect::<Vec<_>>();
    let parent = imported(&["Material", "MaterialInstanceConstant"]).first().map(|p| lower(p));
    let textures = imported(&["Texture2D"]);
    let name = |t: &String| t.rsplit(['.', '/']).next().unwrap_or("").to_string();
    let diffuse = textures.iter().find(|t| diffuse_by_name(&name(t)) && !is_data_texture(t)).map(|t| lower(t));
    MaterialInfo { parent, diffuse, mask: None, masked: None, water: false }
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
        let complete = surface.diffuse.is_some() && masked.is_some() && (masked == Some(false) || surface.mask.is_some());
        match info.parent {
            Some(p) if walks_on(complete, surface.water, &p) => current = p,
            _ => break,
        }
    }
    surface.masked = masked.unwrap_or(false);
    Chain::Ready(surface)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn info(parent: Option<&str>, diffuse: Option<&str>, mask: Option<&str>, masked: Option<bool>) -> MaterialInfo {
        MaterialInfo { parent: parent.map(String::from), diffuse: diffuse.map(String::from), mask: mask.map(String::from), masked, water: false }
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
    }
}
