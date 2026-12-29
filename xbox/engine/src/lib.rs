//! Retrora for Xbox's engine (retrora_engine.dll).
//!
//! The Xbox app (xbox/RetroraXbox/App.cpp) loads this from its package and calls it on its UI
//! thread: `start` with its swap chain panel and the folder a build was downloaded to, then
//! `frame` once per display refresh with the controller's state, `query` for what the overlay
//! shows, `command` for the menus, and `stop`. Underneath it is the same engine as the browser
//! version (webport), compiled natively and drawing with DirectX 12.
//!
//! Every call catches panics: a panic becomes an error the app shows, never a crash through C.

#[cfg(all(windows, target_env = "msvc"))]
mod delay_load;
mod map_look;

use retrora_web::{open_local, start_native, PakSource, TerrainView};
use std::cell::RefCell;
use std::ffi::{c_char, c_void, CStr};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;

/// What the streamer may hold in memory. Mobile (iOS/Android) uses a conservative cap to avoid
/// Jetsam/OOM kills; Xbox Developer Mode gives a game several GB.
#[cfg(any(target_os = "ios", target_os = "android"))]
const STREAM_BUDGET_MB: f64 = 256.0;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
const STREAM_BUDGET_MB: f64 = 1024.0;
const DEFAULT_RADIUS: f32 = 60_000.0;
/// The loading screen gives up waiting for the first meshes after this long and shows the lobby anyway.
const LOADING_LIMIT_SECONDS: f64 = 25.0;

/// What `frame` reports.
const STATE_LOADING: i32 = 0;
const STATE_LOBBY: i32 = 1;
const STATE_MATCH: i32 = 2;
const STATE_FAILED: i32 = -1;

struct Engine {
    view: TerrainView,
    _source: PakSource,
    build: String,
    zero_build: bool,
    actors: Option<String>,
    name: String,
    width: u32,
    height: u32,
    in_match: bool,
    since_start: f64,
    loaded: bool,
    audio: AudioTracker,
}

#[derive(Default)]
struct HudSnap {
    phase: String,
    weapon: String,
    slot: u64,
    loaded: Option<u64>,
    reloading: bool,
    hit: bool,
    health: f64,
    grounded: bool,
    pos: [f64; 2],
    materials: u64,
    jump_events: u64,
    land_events: u64,
    harvest_swings: u64,
    fire_events: u64,
    edit_events: u64,
    break_events: u64,
    ended: bool,
}

#[derive(Default)]
struct AudioTracker {
    clock: f64,
    now: f64,
    step_at: f64,
    storm_at: f64,
    drop_played: bool,
    active_loop: Option<&'static str>,
    prev: Option<HudSnap>,
    pending: Vec<String>,
}

fn weapon_fire_sound(weapon: &str) -> Option<&'static str> {
    match weapon {
        "Assault Rifle" | "Striker AR" | "Enforcer AR" => Some("rifle"),
        "Pump Shotgun" | "Hammer Pump Shotgun" => Some("pump_shotgun"),
        "Tactical Shotgun" | "Frenzy Auto Shotgun" => Some("tactical_shotgun"),
        "Pistol" | "Ranger Pistol" => Some("pistol"),
        "Submachine Gun" | "Thunder Burst SMG" => Some("submachine_gun"),
        "Revolver" => Some("revolver"),
        _ => None,
    }
}

impl AudioTracker {
    fn set_loop(&mut self, want: Option<&'static str>) {
        if self.active_loop != want {
            self.active_loop = want;
            self.pending.push(match want {
                Some("lobby") => "loop:lobby".into(),
                Some("bus") => "loop:bus".into(),
                _ => "loop:stop".into(),
            });
        }
    }

    fn push(&mut self, cue: impl Into<String>) {
        if self.pending.len() < 32 {
            self.pending.push(cue.into());
        }
    }

    fn step(&mut self, dt: f64, state: i32, view: &TerrainView) {
        self.now += dt;
        self.clock += dt;
        if state == STATE_LOADING {
            self.set_loop(None);
            self.prev = None;
            return;
        }
        if state == STATE_LOBBY {
            self.drop_played = false;
            self.prev = None;
            self.set_loop(Some("lobby"));
            return;
        }
        if self.clock < 0.05 && self.prev.is_some() {
            return;
        }
        self.clock = 0.0;
        let raw = view.hud_state();
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) else { return };
        if v.is_null() || v["waiting"].as_bool() == Some(true) {
            self.drop_played = false;
            self.prev = None;
            self.set_loop(Some("lobby"));
            return;
        }
        let phase = v["phase"].as_str().unwrap_or("").to_string();
        let cur = HudSnap {
            phase: phase.clone(),
            weapon: v["weapon"].as_str().unwrap_or("").to_string(),
            slot: v["slot"].as_u64().unwrap_or(0),
            loaded: v["loaded"].as_u64(),
            reloading: v["reloading"].as_bool().unwrap_or(false),
            hit: v["hit"].as_bool().unwrap_or(false),
            health: v["health"].as_f64().unwrap_or(100.0),
            grounded: v["grounded"].as_bool().unwrap_or(false),
            pos: [v["pos"][0].as_f64().unwrap_or(0.0), v["pos"][1].as_f64().unwrap_or(0.0)],
            materials: v["materials"].as_array().map(|a| a.iter().filter_map(|x| x.as_u64()).sum()).unwrap_or(0),
            jump_events: v["jump_events"].as_u64().unwrap_or(0),
            land_events: v["land_events"].as_u64().unwrap_or(0),
            harvest_swings: v["harvest_swings"].as_u64().unwrap_or(0),
            fire_events: v["fire_events"].as_u64().unwrap_or(0),
            edit_events: v["edit_events"].as_u64().unwrap_or(0),
            break_events: v["break_events"].as_u64().unwrap_or(0),
            ended: !v["ended"].is_null(),
        };
        if cur.phase == "bus" {
            self.drop_played = false;
            self.set_loop(Some("bus"));
        } else {
            self.set_loop(None);
        }
        if let Some(prev) = self.prev.take() {
            if cur.phase != prev.phase {
                if prev.phase == "bus" && matches!(cur.phase.as_str(), "skydive" | "glide") && !self.drop_played {
                    self.push("drop");
                    self.drop_played = true;
                }
                if cur.phase == "glide" {
                    self.push("glider");
                }
                if prev.phase == "glide" && matches!(cur.phase.as_str(), "ground" | "skydive") {
                    self.push("glider_close");
                }
            }
            let on_foot = matches!(cur.phase.as_str(), "ground" | "warmup");
            if prev.phase != "bus" && cur.jump_events != prev.jump_events && on_foot {
                self.push("jump");
            }
            let landed = cur.land_events != prev.land_events;
            if landed && on_foot {
                self.push("land");
            }
            if cur.harvest_swings != prev.harvest_swings && cur.weapon == "Pickaxe" {
                self.push(format!("pickaxe_swing_{:02}", 1 + (cur.harvest_swings % 4)));
            }
            if cur.weapon == "Pickaxe" && cur.hit && !prev.hit {
                self.push("pickaxe");
            }
            if let Some(fire) = weapon_fire_sound(&cur.weapon) {
                let ammo_drop = cur.weapon == prev.weapon
                    && cur.slot == prev.slot
                    && !cur.reloading
                    && cur.loaded.zip(prev.loaded).is_some_and(|(a, b)| a < b);
                if cur.fire_events != prev.fire_events || ammo_drop {
                    self.push(fire);
                }
            }
            if cur.reloading && !prev.reloading {
                self.push("ui");
            }
            if cur.edit_events != prev.edit_events || cur.materials < prev.materials {
                self.push("build");
            }
            if cur.break_events != prev.break_events {
                self.push("llama_break");
            }
            if cur.health < prev.health {
                self.push("hurt");
            }
            if !landed && cur.grounded && prev.grounded && on_foot {
                let moved = (cur.pos[0] - prev.pos[0]).hypot(cur.pos[1] - prev.pos[1]);
                if moved > 9.0 && self.now >= self.step_at {
                    self.push("footstep");
                    self.step_at = self.now + 0.42;
                }
            }
            if cur.ended && !prev.ended && v["ended"]["won"].as_bool() == Some(true) {
                self.push("victory");
            }
        }
        if cur.phase == "ground" && !v["storm"].is_null() {
            let cx = v["storm"]["center"][0].as_f64().unwrap_or(0.0);
            let cy = v["storm"]["center"][1].as_f64().unwrap_or(0.0);
            let r = v["storm"]["radius"].as_f64().unwrap_or(f64::INFINITY);
            if (cur.pos[0] - cx).hypot(cur.pos[1] - cy) > r && self.now >= self.storm_at {
                self.push("storm");
                self.storm_at = self.now + 4.0;
            }
        }
        self.prev = Some(cur);
    }
}

thread_local! {
    static ENGINE: RefCell<Option<Engine>> = const { RefCell::new(None) };
    static ERROR: RefCell<String> = const { RefCell::new(String::new()) };
}

fn set_error(text: impl Into<String>) {
    ERROR.with(|e| *e.borrow_mut() = text.into());
}

fn panic_text(panic: Box<dyn std::any::Any + Send>) -> String {
    panic.downcast_ref::<String>().cloned().or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_else(|| "the engine failed".into())
}

/// Copies `text` into the caller's buffer, NUL-terminated and cut to fit. Returns the bytes `text`
/// needs (without the NUL), so a caller with too small a buffer can ask again.
fn write_out(text: &str, out: *mut c_char, out_len: u32) -> u32 {
    if !out.is_null() && out_len > 0 {
        let room = (out_len - 1) as usize;
        let mut n = text.len().min(room);
        while n > 0 && !text.is_char_boundary(n) {
            n -= 1;
        }
        // SAFETY: the caller gives a buffer of `out_len` bytes.
        unsafe {
            std::ptr::copy_nonoverlapping(text.as_ptr(), out as *mut u8, n);
            *out.add(n) = 0;
        }
    }
    text.len() as u32
}

fn read_in(text: *const c_char) -> String {
    if text.is_null() {
        return String::new();
    }
    // SAFETY: the caller passes a NUL-terminated string.
    unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned()
}

struct Settings {
    sensitivity: f32,
    invert_y: bool,
    view_distance: f32,
    zero_build: bool,
    name: String,
    pak_dir: Option<PathBuf>,
    content_build: Option<String>,
}

fn parse_settings(json: &str) -> Settings {
    let value: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    let number = |key: &str, fallback: f64| value[key].as_f64().filter(|v| v.is_finite()).unwrap_or(fallback);
    let name: String = value["name"].as_str().unwrap_or("Player").chars().filter(|c| !c.is_control()).take(24).collect();
    let pak_dir = value["pak_dir"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    Settings {
        sensitivity: number("sensitivity", 1.0) as f32,
        invert_y: value["invert_y"].as_bool().unwrap_or(false),
        view_distance: number("view_distance", DEFAULT_RADIUS as f64) as f32,
        zero_build: value["zero_build"].as_bool().unwrap_or(false),
        name: if name.trim().is_empty() { "Player".into() } else { name },
        pak_dir,
        content_build: value["content_build"].as_str().map(str::to_owned),
    }
}

/// The running engine's view, for a native host that feeds the keyboard and mouse itself (the desktop app, `native181`): `key` by
/// the browser's `KeyboardEvent.code` names, `look`, `set_fire`, `set_aim`, `pause`. `None` before `start` or after `stop`.
pub fn with_view<R>(f: impl FnOnce(&TerrainView) -> R) -> Option<R> {
    ENGINE.with(|e| e.borrow().as_ref().map(|engine| f(&engine.view)))
}

/// Starts the engine on any surface: the Xbox app's swap chain panel, or a desktop window (the
/// `desktop` example, which checks the engine against a real build on a PC).
///
/// # Safety
/// `target` must stay valid until [`retrora_engine_stop`].
pub unsafe fn start_with(target: wgpu::SurfaceTargetUnsafe, width: u32, height: u32, build_dir: &str, settings: &str) -> Result<(), String> {
    let engine = unsafe { start(target, width, height, build_dir, settings)? };
    ENGINE.with(|e| *e.borrow_mut() = Some(engine));
    Ok(())
}

/// Heights file and build id for a downloaded engine folder: Winterfest 2023 (28.01) or Season 1 (1.8.1).
fn heights_for_build(dir: &std::path::Path, requested: Option<&str>) -> Result<(String, Vec<u8>), String> {
    let beside = |name: &str| std::env::current_exe().ok().and_then(|exe| exe.parent().map(|d| d.join(name)));
    for (build, file) in [("28.01", "heights-28.01.bin"), ("1.8.1", "heights-1.8.1.bin")] {
        if requested.is_some_and(|requested| requested != build) {
            continue;
        }
        match std::fs::read(dir.join(file)).or_else(|first| beside(file).map(std::fs::read).unwrap_or(Err(first))) {
            Ok(bytes) => return Ok((build.into(), bytes)),
            Err(_) => continue,
        }
    }
    match requested {
        Some(build @ ("28.01" | "1.8.1")) => Err(format!("heights-{build}.bin is missing from the selected build")),
        Some(_) => Err("Choose content build 1.8.1 or 28.01".into()),
        None => Err("heights-28.01.bin or heights-1.8.1.bin is missing from the build; download the build again".into()),
    }
}

fn actors_for_build(dir: &PathBuf, build: &str) -> Option<String> {
    let file = if build == "28.01" { "map-actors-28.01.json" } else { "map-actors-1.8.1.json" };
    let beside = std::env::current_exe().ok().and_then(|exe| exe.parent().map(|d| d.join(file)));
    std::fs::read_to_string(dir.join(file))
        .ok()
        .or_else(|| beside.and_then(|p| std::fs::read_to_string(p).ok()))
        .or_else(|| {
            if build == "28.01" {
                Some(include_str!("../../../data/map-actors-28.01.json").to_owned())
            } else {
                Some(include_str!("../../../data/map-actors-1.8.1.json").to_owned())
            }
        })
}

fn world_bundle_for_build(dir: &PathBuf) -> Option<Vec<u8>> {
    let file = "world-1.8.1.bin";
    let beside = std::env::current_exe().ok().and_then(|exe| exe.parent().map(|d| d.join(file)));
    std::fs::read(dir.join(file))
        .ok()
        .or_else(|| beside.and_then(|p| std::fs::read(p).ok()))
}

fn load_chapter5_recruit(view: &retrora_web::TerrainView, dir: &std::path::Path) -> Result<(), String> {
    use std::io::Read;

    let read = |name: &str| -> Result<Vec<u8>, String> {
        let file = std::fs::File::open(dir.join(name)).map_err(|error| format!("{name}: {error}"))?;
        let mut bytes = Vec::new();
        file.take(retrora_web::portable::MAX_FILE_BYTES as u64 + 1).read_to_end(&mut bytes)
            .map_err(|error| format!("{name}: {error}"))?;
        if bytes.len() > retrora_web::portable::MAX_FILE_BYTES {
            return Err(format!("{name} exceeds the asset size limit"));
        }
        Ok(bytes)
    };
    let body = retrora_web::portable::read_original(
        &read("recruit-body-28.01.glb")?, retrora_web::bridge::BODY, &[read("recruit-body-28.01.png")?],
    )?;
    let head = retrora_web::portable::read_original(
        &read("recruit-head-28.01.glb")?, retrora_web::bridge::HEAD,
        &[read("recruit-hair-28.01.png")?, read("recruit-head-28.01.png")?],
    )?;
    view.install_chapter5_recruit(body, head)
}

unsafe fn start(target: wgpu::SurfaceTargetUnsafe, width: u32, height: u32, build_dir: &str, settings: &str) -> Result<Engine, String> {
    let parsed = parse_settings(settings);
    let dir = PathBuf::from(build_dir);
    // Beside the paks (as the Xbox app downloads a build), or beside the program: the desktop app (`native181`) runs straight from an
    // installed build's Content\Paks and ships the height map itself, so nothing is written into the build.
    let (build, heights) = heights_for_build(&dir, parsed.content_build.as_deref())?;
    let actors = actors_for_build(&dir, &build);
    let zero_build = parsed.zero_build && build == "28.01";
    let source = match open_local(&dir, &build) {
        Ok(src) if src.pak_count() > 0 => src,
        Ok(src) => match parsed.pak_dir.as_deref().filter(|p| p.is_dir()).and_then(|p| open_local(p, &build).ok()).filter(|s| s.pak_count() > 0) {
            Some(companion) => companion,
            None => src,
        },
        Err(first) => match parsed.pak_dir.as_deref().filter(|p| p.is_dir()) {
            Some(p) => open_local(p, &build).map_err(|_| first)?,
            None => return Err(first),
        },
    };
    let has_paks = source.pak_count() > 0;
    // SAFETY: the caller keeps the surface's target alive until `stop`.
    let view = unsafe { start_native(target, width, height, &heights)? };
    view.set_match_rules(&build, zero_build, actors.clone());
    let radius = parsed.view_distance.clamp(10_000.0, 80_000.0);
    view.stream(&source, STREAM_BUDGET_MB, radius)?;
    let mut world_bundle_loaded = false;
    if let Some(bundle) = world_bundle_for_build(&dir) {
        match view.install_world_bundle(&bundle) {
            Ok(_) => world_bundle_loaded = true,
            Err(e) => eprintln!("retrora engine: world bundle: {e}"),
        }
    }
    if build == "28.01" {
        // Install Helios scenery after `view.stream` (and any world bundle) so `live` exists.
        view.set_match_rules(&build, zero_build, actors.clone());
        let executable = std::env::current_exe().ok();
        let assets = if dir.join("recruit-body-28.01.glb").is_file() {
            dir.as_path()
        } else {
            executable.as_deref().and_then(std::path::Path::parent).unwrap_or(&dir)
        };
        if let Err(error) = load_chapter5_recruit(&view, assets) {
            eprintln!("retrora engine: Chapter 5 Recruit: {error}");
        }
    }
    // The Season 1 Athena map image and grass texture live in the 1.8.1 paks; Chapter 5 (28.01) bakes its Helios biome overlay directly from heights.
    let look_problems = if build == "28.01" {
        map_look::apply_helios(&view)
    } else if has_paks {
        map_look::apply(&view, &source)
    } else {
        Vec::new()
    };
    for problem in look_problems {
        eprintln!("retrora engine: {problem}");
    }
    view.set_sensitivity(parsed.sensitivity);
    view.set_invert_y(parsed.invert_y);
    view.set_pad_settings(parsed.sensitivity, parsed.invert_y, 0.15);
    view.set_lobby(true);
    let loaded = build == "28.01" && !has_paks && !world_bundle_loaded;
    Ok(Engine { view, _source: source, build, zero_build, actors, name: parsed.name, width: width.max(1), height: height.max(1), in_match: false, since_start: 0.0, loaded, audio: AudioTracker::default() })
}

/// Starts the engine. Returns 0, or non-zero with the reason in `error`.
#[no_mangle]
pub extern "C" fn retrora_engine_start(panel: *mut c_void, width: u32, height: u32, build_dir: *const c_char, settings: *const c_char, error: *mut c_char, error_len: u32) -> i32 {
    let (dir, settings) = (read_in(build_dir), read_in(settings));
    let result = catch_unwind(AssertUnwindSafe(|| {
        if panel.is_null() {
            return Err("no display panel".to_string());
        }
        // SAFETY: the app keeps the panel alive until `stop`.
        #[cfg(windows)]
        return unsafe { start(wgpu::SurfaceTargetUnsafe::SwapChainPanel(panel), width, height, &dir, &settings) };
        // Elsewhere (the iPhone app, ios/engine) the host starts the engine on its own surface with `start_with`.
        #[cfg(not(windows))]
        Err(format!("retrora_engine_start takes an Xbox swap chain panel; use start_with on this platform ({width}x{height}, {dir}, {} bytes of settings)", settings.len()))
    }))
    .unwrap_or_else(|panic| Err(panic_text(panic)));
    match result {
        Ok(engine) => {
            ENGINE.with(|e| *e.borrow_mut() = Some(engine));
            set_error("");
            0
        }
        Err(why) => {
            write_out(&why, error, error_len);
            set_error(why);
            1
        }
    }
}

/// One frame. `axes` are 4 floats and `buttons` 17, in the browser Gamepad API's standard layout.
/// Returns 0 loading, 1 lobby, 2 in a match, -1 failed (`query("error")` says why).
#[no_mangle]
pub extern "C" fn retrora_engine_frame(dt: f64, axes: *const f32, buttons: *const f32) -> i32 {
    // SAFETY: the app passes arrays of these lengths.
    let (axes, buttons) = unsafe {
        (
            if axes.is_null() { vec![0.0; 4] } else { std::slice::from_raw_parts(axes, 4).to_vec() },
            if buttons.is_null() { vec![0.0; 17] } else { std::slice::from_raw_parts(buttons, 17).to_vec() },
        )
    };
    let dt = if dt.is_finite() { dt.clamp(0.0, 0.25) } else { 0.0 };
    let result = catch_unwind(AssertUnwindSafe(|| {
        ENGINE.with(|e| {
            let mut slot = e.borrow_mut();
            let Some(f) = slot.as_mut() else { return STATE_FAILED };
            f.view.set_pad(axes, buttons);
            f.view.frame(dt as f32, f.width, f.height);
            f.since_start += dt;
            if !f.loaded && (f.view.first_meshes_in() || f.since_start > LOADING_LIMIT_SECONDS) {
                f.loaded = true;
            }
            let state = if !f.loaded {
                STATE_LOADING
            } else if f.in_match {
                STATE_MATCH
            } else {
                STATE_LOBBY
            };
            f.audio.step(dt, state, &f.view);
            state
        })
    }));
    match result {
        Ok(state) => state,
        Err(panic) => {
            set_error(panic_text(panic));
            ENGINE.with(|e| e.borrow_mut().take());
            STATE_FAILED
        }
    }
}

#[no_mangle]
pub extern "C" fn retrora_engine_resize(width: u32, height: u32) {
    ENGINE.with(|e| {
        if let Some(f) = e.borrow_mut().as_mut() {
            f.width = width.max(1);
            f.height = height.max(1);
        }
    });
}

/// `hud` (the match HUD as JSON, `null` outside one), `stats`, `online` (the match socket's state, `null`
/// outside an online match), `nearest` (the nearest other player in the match, by name and distance), `loading` (a line for the loading
/// screen) or `error`. Returns the bytes the answer needs.
#[no_mangle]
pub extern "C" fn retrora_engine_query(what: *const c_char, out: *mut c_char, out_len: u32) -> u32 {
    let what = read_in(what);
    let answer = catch_unwind(AssertUnwindSafe(|| {
        if what == "error" {
            return ERROR.with(|e| e.borrow().clone());
        }
        ENGINE.with(|e| {
            let mut slot = e.borrow_mut();
            let Some(f) = slot.as_mut() else { return String::new() };
            match what.as_str() {
                "hud" => f.view.hud_state(),
                "stats" => f.view.stats(),
                "online" => f.view.online_status(),
                "nearest" => f.view.debug_state(),
                "audio" => {
                    let json = serde_json::to_string(&f.audio.pending).unwrap_or_else(|_| "[]".into());
                    if !out.is_null() && (out_len as usize) > json.len() {
                        f.audio.pending.clear();
                    }
                    json
                }
                "loading" => {
                    let problems = f.view.stream_errors();
                    if let Some(first) = problems.first() {
                        format!("Loading the lobby (a file could not be read: {first})")
                    } else {
                        "Loading the lobby".to_string()
                    }
                }
                _ => String::new(),
            }
        })
    }))
    .unwrap_or_else(panic_text);
    write_out(&answer, out, out_len)
}

fn command(json: &str) -> Result<(), String> {
    let value: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("bad command: {e}"))?;
    ENGINE.with(|e| {
        let mut slot = e.borrow_mut();
        let f = slot.as_mut().ok_or("the game is not running")?;
        match value["cmd"].as_str().unwrap_or("") {
            "solo" => {
                let experience = value["experience"].as_str().unwrap_or("battle_royale");
                let (creative, storm_speed) = match experience {
                    "battle_royale" => (false, 1.0),
                    "creative" if f.build == "28.01" => (true, 1.0),
                    "storm_sprint" if f.build == "28.01" => (false, 2.0),
                    _ => return Err("This experience is unavailable for the current build.".into()),
                };
                if creative {
                    f.zero_build = false;
                    f.view.set_match_rules(&f.build, false, f.actors.clone());
                } else if let Some(zb) = value["zero_build"].as_bool() {
                    f.zero_build = zb && f.build == "28.01";
                    f.view.set_match_rules(&f.build, f.zero_build, f.actors.clone());
                }
                let bots = if creative { 0 } else { value["bots"].as_f64().unwrap_or(49.0).clamp(1.0, 99.0) as u32 };
                let seed = value["seed"].as_f64().unwrap_or(1.0);
                f.view.start_solo(f.actors.clone(), seed, bots, storm_speed, &f.name)?;
                if creative {
                    f.view.begin_creative_practice()?;
                } else if let Some(level) = value["difficulty"].as_str().filter(|s| !s.trim().is_empty()) {
                    f.view.set_solo_bot_difficulty(level)?;
                }
                f.view.set_lobby(false);
                f.in_match = true;
                Ok(())
            }
            "online" => {
                if let Some(zb) = value["zero_build"].as_bool() {
                    f.zero_build = zb && f.build == "28.01";
                    f.view.set_match_rules(&f.build, f.zero_build, f.actors.clone());
                }
                // The shared match the browser version plays, at `url`, signed in with `token`.
                let url = value["url"].as_str().unwrap_or("wss://eu.retrora.org/match/");
                let token = value["token"].as_str().unwrap_or("");
                let mode = value["mode"].as_str().unwrap_or("solo");
                let fill = value["fill"].as_bool().unwrap_or(false);
                f.view.start_online(url, token, &f.name, mode, fill)?;
                // The lobby stays on screen while the socket joins (the real client's
                // matchmaking); the app sends `lobby` off once the server has welcomed the player.
                f.in_match = true;
                Ok(())
            }
            "rules" => {
                f.zero_build = value["zero_build"].as_bool().unwrap_or(false) && f.build == "28.01";
                f.view.set_match_rules(&f.build, f.zero_build, f.actors.clone());
                Ok(())
            }
            "loadout" => {
                let outfit = value["outfit"].as_str().unwrap_or("");
                let pickaxe = value["pickaxe"].as_str().unwrap_or("");
                let glider = value["glider"].as_str().unwrap_or("");
                f.view.set_loadout(outfit, pickaxe, glider);
                Ok(())
            }
            "difficulty" => {
                let level = value["level"].as_str().unwrap_or("mixed");
                f.view.set_solo_bot_difficulty(level)?;
                Ok(())
            }
            "admin" => {
                // An admin command (`tp:<x>,<y>`, `heal`, ...): offline it runs at once, online the match server decides.
                let said = f.view.admin(value["command"].as_str().unwrap_or(""));
                let reply: serde_json::Value = serde_json::from_str(&said).unwrap_or_default();
                if reply["ok"].as_bool() == Some(false) {
                    return Err(reply["message"].as_str().unwrap_or("the admin command was refused").to_string());
                }
                Ok(())
            }
            "lobby" => {
                f.view.set_lobby(value["on"].as_bool().unwrap_or(true));
                Ok(())
            }
            "leave" => {
                f.view.leave_online();
                f.view.leave_solo();
                f.view.clear_pad();
                f.view.set_lobby(true);
                f.in_match = false;
                Ok(())
            }
            "pause" => {
                f.view.pause(value["on"].as_bool().unwrap_or(false));
                Ok(())
            }
            other => Err(format!("unknown command {other:?}")),
        }
    })
}

/// A menu's command as JSON: `{"cmd":"solo","bots":n,"seed":s}`,
/// `{"cmd":"online","url":..,"token":..,"mode":"solo"}`, `{"cmd":"lobby","on":bool}`, `{"cmd":"leave"}`,
/// `{"cmd":"pause","on":bool}`. Returns 0, or non-zero with the reason in `out`.
#[no_mangle]
pub extern "C" fn retrora_engine_command(json: *const c_char, out: *mut c_char, out_len: u32) -> i32 {
    let json = read_in(json);
    match catch_unwind(AssertUnwindSafe(|| command(&json))).unwrap_or_else(|panic| Err(panic_text(panic))) {
        Ok(()) => {
            write_out("", out, out_len);
            0
        }
        Err(why) => {
            write_out(&why, out, out_len);
            1
        }
    }
}

/// Ends the game and lets go of the panel and the build's files.
#[no_mangle]
pub extern "C" fn retrora_engine_stop() {
    let _ = catch_unwind(AssertUnwindSafe(|| ENGINE.with(|e| e.borrow_mut().take())));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_are_cut_to_the_buffer_and_report_their_full_length() {
        let mut buffer = [1 as c_char; 6];
        assert_eq!(write_out("héllo world", buffer.as_mut_ptr(), buffer.len() as u32), 12);
        let written = unsafe { CStr::from_ptr(buffer.as_ptr()) }.to_str().unwrap();
        assert_eq!(written, "héll");
    }

    #[test]
    fn settings_fall_back_when_missing_or_wrong() {
        let s = parse_settings(r#"{"sensitivity":"fast","name":"\u0007"}"#);
        assert_eq!((s.sensitivity, s.invert_y, s.zero_build, s.name.as_str()), (1.0, false, false, "Player"));
        let s = parse_settings(r#"{"sensitivity":2.5,"invert_y":true,"view_distance":30000,"zero_build":true,"name":"Ada"}"#);
        assert_eq!((s.sensitivity, s.invert_y, s.view_distance, s.zero_build, s.name.as_str()), (2.5, true, 30000.0, true, "Ada"));
    }

    #[test]
    fn build_files_select_2801_helios_or_181_athena_cleanly() {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("retrora-xbox-test-{stamp}"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("heights-1.8.1.bin"), [1u8, 2, 3, 4]).unwrap();
        std::fs::write(dir.join("map-actors-1.8.1.json"), r#"{"pois":["Pleasant Park"]}"#).unwrap();
        let (b1, h1) = heights_for_build(&dir, None).unwrap();
        assert_eq!(b1, "1.8.1");
        assert_eq!(h1, vec![1, 2, 3, 4]);
        assert!(actors_for_build(&dir, &b1).unwrap().contains("Pleasant Park"));

        std::fs::write(dir.join("heights-28.01.bin"), [9u8, 8, 7, 6]).unwrap();
        std::fs::write(dir.join("map-actors-28.01.json"), r#"{"pois":["Lavish Lair"]}"#).unwrap();
        let (b28, h28) = heights_for_build(&dir, None).unwrap();
        assert_eq!(b28, "28.01");
        assert_eq!(h28, vec![9, 8, 7, 6]);
        assert!(actors_for_build(&dir, &b28).unwrap().contains("Lavish Lair"));
        std::fs::remove_file(dir.join("map-actors-28.01.json")).unwrap();
        let bundled: serde_json::Value = serde_json::from_str(&actors_for_build(&dir, &b28).unwrap()).unwrap();
        assert_eq!(bundled["build"], "28.01");
        assert_eq!(heights_for_build(&dir, Some("1.8.1")).unwrap(), (b1, h1));
        assert_eq!(heights_for_build(&dir, Some("28.01")).unwrap(), (b28, h28));
        assert!(heights_for_build(&dir, Some("3.6")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn calls_without_a_running_game_fail_politely() {
        assert_eq!(retrora_engine_frame(0.016, std::ptr::null(), std::ptr::null()), STATE_FAILED);
        assert!(command(r#"{"cmd":"leave"}"#).is_err());
        retrora_engine_stop();
    }
}
