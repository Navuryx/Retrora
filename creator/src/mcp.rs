//! The Creator Suite as an MCP server (`retrora-creator --mcp`): JSON-RPC 2.0 over stdin and stdout, one message per line, so an AI
//! assistant (Claude Code, Claude Desktop, any MCP client) can make cosmetics with the same code as the app: start from a real 1.8.1
//! outfit from the player's own build or a preset, swap parts between outfits, tint them, add shapes, see it rendered (standing or
//! mid-emote), and save outfit and emote packs.

use crate::modeler::{self, Camera, Project, Shape, PROJECT_FORMAT};
use crate::{emote, pack, paks::Paks, rig::Skeleton, skin};
use serde_json::{json, Value};
use std::io::{BufRead, Write};

const PROTOCOL: &str = "2024-11-05";
const CATEGORIES: [&str; 5] = ["Body", "Head", "Hat", "Backpack", "Part"];

/// The player's 1.8.1 build, opened on first use.
#[derive(Default)]
struct Server {
    game: Option<(Paks, Skeleton)>,
}

pub fn serve() {
    let mut server = Server::default();
    let stdin = std::io::stdin();
    let mut out = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            let _ = writeln!(out, "{}", json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": "not JSON"}}));
            continue;
        };
        if let Some(reply) = server.handle(&msg) {
            let _ = writeln!(out, "{reply}");
            let _ = out.flush();
        }
    }
}

impl Server {
    /// One message in, its reply out (none for a notification).
    fn handle(&mut self, msg: &Value) -> Option<Value> {
        let id = msg.get("id").cloned()?;
        let result = match msg["method"].as_str().unwrap_or("") {
            "initialize" => Ok(json!({
                "protocolVersion": PROTOCOL,
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "retrora-creator", "version": env!("CARGO_PKG_VERSION")},
                "instructions": "Make Retrora cosmetics. Start with list_outfits / list_presets, describe an outfit as a spec, check it with render_outfit, then save_outfit_pack or save_emote_pack."
            })),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({"tools": tools()})),
            "tools/call" => Ok(self.call(msg["params"]["name"].as_str().unwrap_or(""), &msg["params"]["arguments"])),
            other => Err(json!({"code": -32601, "message": format!("unknown method {other}")})),
        };
        Some(match result {
            Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
            Err(e) => json!({"jsonrpc": "2.0", "id": id, "error": e}),
        })
    }

    fn call(&mut self, name: &str, args: &Value) -> Value {
        let done = match name {
            "list_outfits" => Ok(vec![text(list_outfits(args["filter"].as_str().unwrap_or("")))]),
            "list_presets" => Ok(vec![text(json!({"outfit_presets": OUTFIT_PRESETS, "item_presets": ITEM_PRESETS, "emote_presets": EMOTE_PRESETS, "part_categories": CATEGORIES}).to_string())]),
            "shape_format" => Ok(vec![text(self.shape_format())]),
            "render_outfit" => self.render_outfit(args),
            "save_outfit_pack" => self.save_outfit_pack(args),
            "save_emote_pack" => self.save_emote_pack(args),
            other => Err(format!("unknown tool {other}")),
        };
        match done {
            Ok(content) => json!({"content": content, "isError": false}),
            Err(e) => json!({"content": [text(e)], "isError": true}),
        }
    }

    fn game(&mut self) -> Result<&(Paks, Skeleton), String> {
        if self.game.is_none() {
            let folder = crate::paks::find_181().ok_or("No 1.8.1 build found on this PC: install it from the Retrora launcher first.")?;
            let paks = Paks::open(&folder)?;
            let skeleton = Skeleton::read(&paks).ok_or("The 1.8.1 player skeleton could not be read from the build.")?;
            self.game = Some((paks, skeleton));
        }
        Ok(self.game.as_ref().unwrap())
    }

    fn shape_format(&mut self) -> String {
        let example = Shape { round: 0.3, ..Shape::new(modeler::Kind::Box, "Shoulder pad", [0.0, 20.0, 150.0], [14.0, 12.0, 6.0], [200, 40, 60]) };
        let bones: Vec<String> = self.game().map(|g| g.1.main().iter().map(|&b| g.1.names[b].clone()).collect()).unwrap_or_default();
        json!({
            "units": "centimetres; x forward, y to the player's right, z up; feet at z 0, top of the head about 180",
            "kinds": ["box", "sphere", "cylinder", "cone", "wedge", "ring"],
            "fields": {
                "name": "label", "kind": "one of kinds", "position": "[x,y,z] centre", "rotation": "[roll,pitch,yaw] degrees",
                "size": "[x,y,z] full size", "taper": "top width share, 1 = straight", "color": "[r,g,b] 0-255", "glow": "bool",
                "mirror": "bool: also on the other side (y flipped, left/right bone)", "round": "0-0.5 soft edges (box, cylinder; wedge and cone up to 0.3)",
                "bone": "a bone name to follow, or omit for the nearest", "bend": "false: rigid on its bone (hair, armour plates)"
            },
            "example": example,
            "bones": bones,
        })
        .to_string()
    }

    /// Builds the outfit a spec describes.
    fn build(&mut self, spec: &Value) -> Result<Vec<Shape>, String> {
        let base = spec["base"].as_str().unwrap_or("preset:Body");
        let mut shapes = if let Some(name) = base.strip_prefix("real:") {
            self.real(name)?
        } else if base == "empty" {
            Vec::new()
        } else {
            let name = base.strip_prefix("preset:").unwrap_or(base);
            let skeleton = self.game().ok().map(|g| g.1.clone());
            preset(name, skeleton.as_ref()).ok_or_else(|| format!("No preset called {name}. Presets: {}", OUTFIT_PRESETS.iter().chain(ITEM_PRESETS).copied().collect::<Vec<_>>().join(", ")))?
        };
        for swap in spec["swaps"].as_array().into_iter().flatten() {
            let from = swap["from"].as_str().ok_or("a swap needs \"from\": an outfit name")?;
            let parts: Vec<String> = swap["parts"].as_array().into_iter().flatten().filter_map(|p| p.as_str().map(str::to_string)).collect();
            let theirs = self.real(from)?;
            shapes.retain(|s| modeler::real_category(s).is_none_or(|c| !parts.iter().any(|p| p.eq_ignore_ascii_case(c))));
            shapes.extend(theirs.into_iter().filter(|s| modeler::real_category(s).is_some_and(|c| parts.iter().any(|p| p.eq_ignore_ascii_case(c)))));
        }
        for gone in spec["remove"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            let gone = gone.to_ascii_lowercase();
            shapes.retain(|s| !s.name.to_ascii_lowercase().contains(&gone));
        }
        for tint in spec["tints"].as_array().into_iter().flatten() {
            let part = tint["part"].as_str().unwrap_or("").to_ascii_lowercase();
            let color: [u8; 3] = serde_json::from_value(tint["color"].clone()).map_err(|_| "a tint's \"color\" is [r,g,b]")?;
            for s in shapes.iter_mut().filter(|s| s.name.to_ascii_lowercase().starts_with(&part) || s.name.to_ascii_lowercase().contains(&part)) {
                s.color = color;
            }
        }
        for add in spec["add"].as_array().into_iter().flatten() {
            let mut add = add.clone();
            // Leave out what a hand-written shape need not say.
            if let Some(o) = add.as_object_mut() {
                for (k, v) in [("rotation", json!([0.0, 0.0, 0.0])), ("taper", json!(1.0)), ("glow", json!(false)), ("mirror", json!(false)), ("segments", json!(24)), ("bend", json!(true))] {
                    o.entry(k).or_insert(v);
                }
            }
            shapes.push(serde_json::from_value(add).map_err(|e| format!("a shape in \"add\" is not right: {e}. Call shape_format for the fields."))?);
        }
        if shapes.is_empty() {
            return Err("The outfit has no parts.".into());
        }
        Ok(shapes)
    }

    fn real(&mut self, name: &str) -> Result<Vec<Shape>, String> {
        let all = skin::outfits();
        let want = name.to_ascii_lowercase();
        let outfit = all.iter().find(|o| o.name.to_ascii_lowercase() == want || o.id().eq_ignore_ascii_case(name)).or_else(|| all.iter().find(|o| o.name.to_ascii_lowercase().contains(&want))).ok_or_else(|| format!("No 1.8.1 outfit called {name}; list_outfits shows them."))?;
        let (paks, _) = self.game()?;
        Ok(modeler::real_outfit(&skin::load(paks, outfit)?))
    }

    fn picture(&mut self, shapes: &[Shape], args: &Value) -> Result<skin::Image, String> {
        let yaw = args["yaw"].as_f64().unwrap_or(0.45) as f32;
        if let Some(e) = args.get("emote").filter(|e| !e.is_null()) {
            let e = emote_of(e)?;
            let skeleton = self.game()?.1.clone();
            let time = args["time"].as_f64().map_or(e.length / 2.0, |t| t as f32);
            return Ok(emote::shop_icon(&e, &skeleton, shapes.to_vec(), modeler::smooth(), time, args["rarity"].as_str().unwrap_or("rare")));
        }
        let meshes: Vec<(Shape, modeler::Mesh)> = shapes.iter().map(|s| (s.clone(), modeler::mesh(s))).collect();
        Ok(modeler::render(&meshes, None, None, &Camera { yaw, pitch: -0.1, reach: 105.0, target: [0.0, 0.0, 95.0] }, args["size"].as_u64().unwrap_or(384).clamp(64, 1024) as usize).image)
    }

    fn render_outfit(&mut self, args: &Value) -> Result<Vec<Value>, String> {
        let shapes = self.build(&args["spec"])?;
        let img = self.picture(&shapes, args)?;
        let names: Vec<&str> = shapes.iter().map(|s| s.name.as_str()).collect();
        Ok(vec![
            json!({"type": "image", "data": crate::import::base64_encode(&img.png()?), "mimeType": "image/png"}),
            text(format!("{} parts: {}", shapes.len(), names.join(", "))),
        ])
    }

    fn save_outfit_pack(&mut self, args: &Value) -> Result<Vec<Value>, String> {
        let shapes = self.build(&args["spec"])?;
        let out = std::path::PathBuf::from(args["out"].as_str().ok_or("\"out\": the .zip to write")?);
        let name = args["name"].as_str().unwrap_or("Custom Outfit").to_string();
        let kind = args["kind"].as_str().unwrap_or("outfit").to_string();
        let skeleton = self.game()?.1.clone();
        let project = Project { format: PROJECT_FORMAT, name: name.clone(), kind: kind.clone(), rig: kind == "outfit", smooth: modeler::smooth(), shapes };
        let icon = self.picture(&project.shapes, &json!({"yaw": 0.45, "size": 256}))?;
        let rig = (kind == "outfit").then_some((&skeleton, project.smooth));
        let (meta, files) = modeler::pack_files(&project, rig, args["description"].as_str().unwrap_or(""), args["rarity"].as_str().unwrap_or("rare"), &icon)?;
        let problems = pack::check(&meta, &files);
        if !problems.is_empty() {
            return Err(format!("The pack did not check out: {problems:?}"));
        }
        pack::write(&out, &meta, &files)?;
        let project_path = out.with_extension("rmodel.json");
        std::fs::write(&project_path, serde_json::to_string_pretty(&project).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        Ok(vec![text(format!("Wrote {} ({name}, {kind}) and the project {} (open it in the Model Maker to keep editing).", out.display(), project_path.display()))])
    }

    fn save_emote_pack(&mut self, args: &Value) -> Result<Vec<Value>, String> {
        let mut e = emote_of(&args["emote"])?;
        if let Some(name) = args["name"].as_str() {
            e.name = name.to_string();
        }
        let out = std::path::PathBuf::from(args["out"].as_str().ok_or("\"out\": the .zip to write")?);
        let rarity = args["rarity"].as_str().unwrap_or("rare").to_string();
        let outfit = self.build(args.get("icon_outfit").filter(|v| !v.is_null()).unwrap_or(&json!({"base": "preset:Body"})))?;
        let skeleton = self.game()?.1.clone();
        let icon = emote::shop_icon(&e, &skeleton, outfit, modeler::smooth(), args["time"].as_f64().map_or(e.length / 2.0, |t| t as f32), &rarity);
        let song = match args["song"].as_str() {
            Some(p) => Some((std::path::Path::new(p).extension().and_then(|x| x.to_str()).unwrap_or("mp3").to_ascii_lowercase(), std::fs::read(p).map_err(|err| format!("{p}: {err}"))?)),
            None => None,
        };
        let (meta, files) = emote::pack_files(&e, &skeleton, args["description"].as_str().unwrap_or(""), &rarity, &icon, song.as_ref().map(|(x, d)| (x.as_str(), d.as_slice())))?;
        pack::write(&out, &meta, &files)?;
        Ok(vec![text(format!("Wrote {} ({}).", out.display(), e.name))])
    }
}

const OUTFIT_PRESETS: &[&str] = &["Body", "Knight", "Nightglass Ronin", "Cold Block", "Pixel Pal", "Starfall Pilot"];
const ITEM_PRESETS: &[&str] = &["Pickaxe", "Glider", "Back Bling"];
const EMOTE_PRESETS: &[&str] = &["Wave", "Block Bop", "Hoppin Dih", "Cheer"];

fn preset(name: &str, skeleton: Option<&Skeleton>) -> Option<Vec<Shape>> {
    Some(match name.to_ascii_lowercase().as_str() {
        "body" => modeler::base_body(skeleton),
        "knight" => modeler::knight(skeleton),
        "nightglass ronin" | "ronin" => modeler::ronin(skeleton),
        "cold block" => modeler::cold_block(skeleton),
        "pixel pal" => modeler::pixel_pal(skeleton),
        "starfall pilot" => modeler::star_pilot(skeleton),
        "pickaxe" => modeler::pickaxe(),
        "glider" => modeler::glider(),
        "back bling" | "backpack" => modeler::back_bling(),
        _ => return None,
    })
}

/// An emote by preset name, or a whole emote as JSON (the `.remote.json` format).
fn emote_of(v: &Value) -> Result<emote::Emote, String> {
    if let Some(name) = v.as_str() {
        return Ok(match name.to_ascii_lowercase().as_str() {
            "wave" => emote::wave(),
            "block bop" => emote::block_bop(),
            "hoppin dih" | "hop off" | "hop" => emote::hop(),
            "cheer" => emote::cheer(),
            _ => return Err(format!("No emote preset called {name}. Presets: {}", EMOTE_PRESETS.join(", "))),
        });
    }
    serde_json::from_value(v.clone()).map_err(|e| format!("\"emote\" is a preset name or an emote in the .remote.json format: {e}"))
}

fn list_outfits(filter: &str) -> String {
    let f = filter.to_ascii_lowercase();
    let names: Vec<Value> = skin::outfits().iter().filter(|o| f.is_empty() || o.name.to_ascii_lowercase().contains(&f)).map(|o| json!({"name": o.name, "id": o.id()})).collect();
    json!({"count": names.len(), "outfits": names}).to_string()
}

fn text(t: impl Into<String>) -> Value {
    json!({"type": "text", "text": t.into()})
}

fn tools() -> Value {
    let spec = json!({
        "type": "object",
        "description": "An outfit. base: \"real:<1.8.1 outfit name>\" (real mesh, textures, game skinning), \"preset:<name>\", or \"empty\". swaps: [{from: outfit name, parts: [Body|Head|Hat|Backpack|Part]}] replace those parts with another real outfit's. remove: [name substrings]. tints: [{part: name or category, color: [r,g,b]}] multiply the texture (white keeps it). add: [shapes, see shape_format].",
        "properties": {
            "base": {"type": "string"},
            "swaps": {"type": "array", "items": {"type": "object"}},
            "remove": {"type": "array", "items": {"type": "string"}},
            "tints": {"type": "array", "items": {"type": "object"}},
            "add": {"type": "array", "items": {"type": "object"}}
        }
    });
    json!([
        {"name": "list_outfits", "description": "The real 1.8.1 outfits that can be a base or lend parts.", "inputSchema": {"type": "object", "properties": {"filter": {"type": "string"}}}},
        {"name": "list_presets", "description": "Hand-built outfit, item and emote presets, and the part categories.", "inputSchema": {"type": "object", "properties": {}}},
        {"name": "shape_format", "description": "How to write a shape for spec.add: fields, units, an example, and the skeleton's bone names.", "inputSchema": {"type": "object", "properties": {}}},
        {"name": "render_outfit", "description": "Render an outfit spec to a PNG to look at. With emote (a preset name or emote JSON), it is posed at time seconds on a shop backdrop.", "inputSchema": {"type": "object", "required": ["spec"], "properties": {"spec": spec, "yaw": {"type": "number"}, "size": {"type": "integer"}, "emote": {}, "time": {"type": "number"}, "rarity": {"type": "string"}}}},
        {"name": "save_outfit_pack", "description": "Save an outfit spec as a Retrora cosmetic pack (.zip) plus its Model Maker project beside it.", "inputSchema": {"type": "object", "required": ["spec", "out", "name"], "properties": {"spec": spec, "out": {"type": "string", "description": "path of the .zip"}, "name": {"type": "string"}, "description": {"type": "string"}, "rarity": {"type": "string", "enum": ["uncommon", "rare", "epic", "legendary"]}, "kind": {"type": "string", "enum": ["outfit", "backpack", "pickaxe", "glider"]}}}},
        {"name": "save_emote_pack", "description": "Save an emote (preset name or emote JSON) as a pack, with a shop icon of icon_outfit doing it, and an optional song file.", "inputSchema": {"type": "object", "required": ["emote", "out"], "properties": {"emote": {}, "out": {"type": "string"}, "name": {"type": "string"}, "description": {"type": "string"}, "rarity": {"type": "string"}, "icon_outfit": spec, "time": {"type": "number"}, "song": {"type": "string", "description": "path of an mp3 or ogg"}}}}
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(server: &mut Server, method: &str, params: Value) -> Value {
        server.handle(&json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params})).unwrap()
    }

    #[test]
    fn it_speaks_mcp_and_builds_a_preset_with_an_added_shape() {
        let mut s = Server::default();
        assert_eq!(ask(&mut s, "initialize", json!({}))["result"]["protocolVersion"], PROTOCOL);
        assert!(s.handle(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).is_none(), "no reply to a notification");
        let tools = ask(&mut s, "tools/list", json!({}));
        assert_eq!(tools["result"]["tools"].as_array().unwrap().len(), 6);
        let shapes = s.build(&json!({"base": "preset:Cold Block", "tints": [{"part": "Hoodie", "color": [200, 30, 30]}], "add": [{"name": "Horn", "kind": "cone", "position": [0, 5, 185], "size": [4, 4, 10], "color": [250, 250, 250]}]})).unwrap();
        assert!(shapes.iter().any(|x| x.name == "Horn"));
        assert!(s.build(&json!({"base": "preset:Nope"})).is_err());
        let bad = ask(&mut s, "tools/call", json!({"name": "render_outfit", "arguments": {"spec": {"base": "empty"}}}));
        assert_eq!(bad["result"]["isError"], true);
        assert!(emote_of(&json!("Hoppin Dih")).is_ok());
    }
}
