use crate::bridge;
#[cfg(target_arch = "wasm32")]
use crate::game::is_game_key;
use crate::game::{FrameInput, Game};
use crate::link::{self, Link};
use crate::online::Online;
use crate::pad::{Pad, PadSettings};
use crate::remote::PakSource;
use crate::solo::Settings;
use crate::stream::Config;
#[cfg(target_arch = "wasm32")]
use crate::terrain::is_fly_key;
use crate::terrain::{Camera, FlyInput, HeightMap, Mesh, VERTEX_SIZE};
use crate::world::{self, Live, MeshLayer, UPLOAD_BYTES_PER_FRAME};
use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::prelude::*;
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::JsCast;
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_futures::JsFuture;
use wgpu::util::DeviceExt;

/// A failure as the caller is shown it: a JS value for the page, text for the native build (Retrora for Xbox).
#[cfg(target_arch = "wasm32")]
type Fail = JsValue;
#[cfg(not(target_arch = "wasm32"))]
type Fail = String;

const SHADER: &str = concat!(include_str!("lighting.wgsl"), r#"
struct Frame {
    view_proj: mat4x4<f32>,
    eye: vec4<f32>,
    sun: vec4<f32>,
    params: vec4<f32>,
    overlay: vec4<f32>,
    storm: vec4<f32>,
    ground: vec4<f32>,
    shadow_view_proj: mat4x4<f32>,
    shadow_params: vec4<f32>,
    paint: vec4<f32>,
    lobby_lights: vec4<f32>,
};

@group(0) @binding(0) var<uniform> frame: Frame;
@group(0) @binding(1) var overlay_texture: texture_2d<f32>;
@group(0) @binding(2) var overlay_sampler: sampler;
@group(0) @binding(3) var ground_texture: texture_2d<f32>;
@group(0) @binding(4) var ground_sampler: sampler;
@group(0) @binding(5) var cliff_texture: texture_2d<f32>;
@group(0) @binding(6) var grass_normal: texture_2d<f32>;
@group(0) @binding(7) var cliff_normal: texture_2d<f32>;

struct Out {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) water: f32,
};

@vertex
fn vs(@location(0) position: vec3<f32>, @location(1) normal: vec3<f32>, @location(2) water: f32) -> Out {
    var o: Out;
    o.clip = frame.view_proj * vec4<f32>(position, 1.0);
    o.world = position;
    o.normal = normal;
    o.water = water;
    return o;
}

@vertex
fn vs_shadow(@location(0) position: vec3<f32>) -> @builtin(position) vec4<f32> {
    return frame.shadow_view_proj * vec4<f32>(position, 1.0);
}

fn linear_color(color: vec3<f32>) -> vec3<f32> {
    return select(color / 12.92, pow((color + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4)), color > vec3<f32>(0.04045));
}

fn display_color(color: vec3<f32>) -> vec3<f32> {
    let value = max(color, vec3<f32>(0.0));
    let encoded = select(value * 12.92, 1.055 * pow(value, vec3<f32>(1.0 / 2.4)) - vec3<f32>(0.055), value > vec3<f32>(0.0031308));
    return select(value, encoded, frame.params.w > 0.5);
}

@fragment
fn fs(i: Out) -> @location(0) vec4<f32> {
    var n = normalize(i.normal);
    let height = i.world.z - frame.params.x;
    let slope = 1.0 - n.z;
    var base = mix(vec3<f32>(0.30, 0.50, 0.20), vec3<f32>(0.46, 0.43, 0.38), smoothstep(0.2, 0.45, slope));
    base = mix(vec3<f32>(0.78, 0.72, 0.52), base, smoothstep(40.0, 300.0, height));
    if (i.water > 0.5) {
        base = vec3<f32>(0.10, 0.32, 0.55);
    }
    let uv = vec2<f32>(i.world.y - frame.overlay.y, frame.overlay.x - i.world.x) / frame.overlay.z;
    let map = textureSample(overlay_texture, overlay_sampler, uv).rgb;
    let inside = frame.overlay.w * step(0.0, uv.x) * step(uv.x, 1.0) * step(0.0, uv.y) * step(uv.y, 1.0);
    base = mix(linear_color(base), map, inside);
    let detail = textureSample(ground_texture, ground_sampler, i.world.xy / frame.ground.y);
    let land = smoothstep(40.0, 300.0, height) * (1.0 - clamp(i.water, 0.0, 1.0));
    let near = 1.0 - smoothstep(6000.0, 24000.0, distance(i.world, frame.eye.xyz));
    let green = smoothstep(0.0, 0.06, base.g - max(base.r, base.b));
    let grass = (1.0 - smoothstep(0.12, 0.38, slope)) * land * mix(1.0, green, inside);
    let macro_luminance = dot(base, vec3<f32>(0.2126, 0.7152, 0.0722));
    let grass_color = detail.rgb * clamp(macro_luminance / 0.16, 0.65, 1.35);
    base = mix(base, grass_color, frame.ground.x * grass * near * detail.a * 0.85);
    let paint = landscape_weights(i.world);
    base = mix(base, landscape_color(i.world, detail.rgb, paint), paint.a * land);
    let weights_raw = pow(abs(n), vec3<f32>(4.0));
    let weights = weights_raw / max(dot(weights_raw, vec3<f32>(1.0)), 0.0001);
    let rock_x = textureSample(cliff_texture, ground_sampler, i.world.yz / 1024.0).rgb;
    let rock_y = textureSample(cliff_texture, ground_sampler, i.world.xz / 1024.0).rgb;
    let rock_z = textureSample(cliff_texture, ground_sampler, i.world.xy / 1024.0).rgb;
    let rock = smoothstep(0.12, 0.42, slope) * land * frame.ground.z;
    base = mix(base, rock_x * weights.x + rock_y * weights.y + rock_z * weights.z, rock);
    let grass_detail = textureSample(grass_normal, ground_sampler, i.world.xy / frame.ground.y).xy * 2.0 - 1.0;
    let normal_x = textureSample(cliff_normal, ground_sampler, i.world.yz / 1024.0).xy * 2.0 - 1.0;
    let normal_y = textureSample(cliff_normal, ground_sampler, i.world.xz / 1024.0).xy * 2.0 - 1.0;
    let normal_z = textureSample(cliff_normal, ground_sampler, i.world.xy / 1024.0).xy * 2.0 - 1.0;
    let grass_relief = f32(u32(frame.ground.w) & 1u) * grass * frame.ground.x * (1.0 - dot(paint.rgb, vec3<f32>(1.0)) * paint.a);
    let rock_relief = f32((u32(frame.ground.w) >> 1u) & 1u) * rock;
    let relief = vec3<f32>(grass_detail, 0.0) * grass_relief
        + (vec3<f32>(0.0, normal_x) * weights.x + vec3<f32>(normal_y.x, 0.0, normal_y.y) * weights.y + vec3<f32>(normal_z, 0.0) * weights.z) * rock_relief;
    n = normalize(n + (relief - n * dot(n, relief)) * near * 0.65);
    let light = 0.22 + 0.24 * (n.z * 0.5 + 0.5) + 0.72 * max(dot(n, frame.sun.xyz), 0.0) * sun_visibility(i.world, n);
    var color = base * light;
    let outside = frame.storm.w * step(frame.storm.z, distance(i.world.xy, frame.storm.xy));
    color = mix(color, color * vec3<f32>(0.55, 0.35, 0.85), outside * 0.6);
    let delta = i.world - frame.eye.xyz;
    let sky = daylight_haze(delta / max(length(delta), 0.001));
    var surface = color;
    if (i.water >= 0.99) {
        let water_base = daylight_water(i.world);
        surface = mix(water_base, water_base * vec3<f32>(0.55, 0.35, 0.85), outside * 0.6);
    }
    return vec4<f32>(display_color(mix(surface, sky, daylight_fog_amount(i.world))), 1.0);
}

struct SkyOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) direction: vec3<f32>,
};

@vertex
fn vs_daylight(@builtin(vertex_index) index: u32) -> SkyOut {
    var corners = array<vec2<f32>, 3>(vec2<f32>(-1.0, -1.0), vec2<f32>(3.0, -1.0), vec2<f32>(-1.0, 3.0));
    let point = corners[index];
    let right = vec3<f32>(frame.view_proj[0][0], frame.view_proj[1][0], frame.view_proj[2][0]);
    let up = vec3<f32>(frame.view_proj[0][1], frame.view_proj[1][1], frame.view_proj[2][1]);
    let forward = vec3<f32>(frame.view_proj[0][3], frame.view_proj[1][3], frame.view_proj[2][3]);
    var output: SkyOut;
    output.clip = vec4<f32>(point, 0.0, 1.0);
    output.direction = forward + right * point.x / dot(right, right) + up * point.y / dot(up, up);
    return output;
}

@fragment
fn fs_daylight(input: SkyOut) -> @location(0) vec4<f32> {
    return vec4<f32>(display_color(daylight_sky(normalize(input.direction))), 1.0);
}

@fragment
fn fs_locker(input: SkyOut) -> @location(0) vec4<f32> {
    let size = max(frame.shadow_params.zw, vec2<f32>(1.0));
    let center = size * vec2<f32>(0.29, 0.18);
    let radius = length(max(center, size - center));
    let weight = clamp(distance(input.clip.xy, center) / radius, 0.0, 1.0);
    let light = linear_color(vec3<f32>(0.612, 0.769, 0.867));
    let middle = linear_color(vec3<f32>(0.341, 0.537, 0.749));
    let dark = linear_color(vec3<f32>(0.141, 0.239, 0.459));
    let first = mix(light, middle, clamp(weight / 0.46, 0.0, 1.0));
    return vec4<f32>(display_color(mix(first, dark, clamp((weight - 0.46) / 0.54, 0.0, 1.0))), 1.0);
}
"#);

const SKY: wgpu::Color = wgpu::Color { r: 0.62, g: 0.78, b: 0.95, a: 1.0 };
/// Behind the lobby: the night haze (its sky dome is engine content the paks do not hold).
const LOBBY_BACK: wgpu::Color = wgpu::Color { r: 0.12, g: 0.15, b: 0.24, a: 1.0 };
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const UNIFORM_SIZE: u64 = 272;
const MAX_OVERLAY_SIDE: u32 = 8192;
const FOG_DISTANCE: f32 = 120_000.0;

struct Renderer {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    post: crate::post::Post,
    pipeline: wgpu::RenderPipeline,
    daylight_pipeline: wgpu::RenderPipeline,
    locker_pipeline: wgpu::RenderPipeline,
    shadow_pipeline: wgpu::RenderPipeline,
    shadow_frame: wgpu::BindGroup,
    shadow_view: wgpu::TextureView,
    shadow_sampler: wgpu::Sampler,
    shadows_enabled: bool,
    uniform: wgpu::Buffer,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    overlay_view: wgpu::TextureView,
    ground_view: wgpu::TextureView,
    ground_layers: [wgpu::TextureView; 3],
    ground_bytes: [u64; 4],
    ground_sampler: wgpu::Sampler,
    ground: [f32; 4],
    paint: [f32; 4],
    paint_view: wgpu::TextureView,
    paint_bytes: u64,
    landscape_surface: wgpu::Texture,
    landscape_surface_view: wgpu::TextureView,
    landscape_surface_side: u32,
    landscape_surface_ready: u8,
    landscape_surface_bytes: u64,
    lobby_noise_view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
    overlay: [f32; 4],
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    index_count: u32,
    depth: wgpu::TextureView,
    multisample_color: Option<wgpu::TextureView>,
    sample_count: u32,
    sea_level: f32,
    storm: [f32; 4],
    /// Drawing the lobby: no island terrain, a night sky.
    lobby: bool,
    store_backdrop: bool,
    locker_preview: Option<[f32; 4]>,
    locker_draws: usize,
    lobby_time: f32,
    lobby_occupied: u32,
    lobby_hovered: i32,
    lobby_safe_area: [f32; 2],
    layer: MeshLayer,
    backend: &'static str,
    adapter_name: String,
    first_frame_at: Option<f64>,
    triangles: u64,
}

#[derive(Default)]
struct Controls {
    typing: bool,
    held: HashSet<String>,
    pressed: Vec<String>,
    look: (f32, f32),
    stick: (f32, f32),
    lift: f32,
    fire: bool,
    fire_queued: bool,
    wheel: i32,
    aim: bool,
    pad: Pad,
    pad_input: Option<(Vec<f32>, Vec<f32>)>,
    pad_settings: PadSettings,
}

/// What the controller adds to this frame, on top of the keyboard, mouse and touch.
#[derive(Default)]
struct PadInput {
    held: Vec<&'static str>,
    pressed: Vec<&'static str>,
    stick: (f32, f32),
    look: (f32, f32),
    fire: bool,
    aim: bool,
    wheel: i32,
}

impl Controls {
    fn set_fire(&mut self, on: bool) {
        self.fire_queued |= on && !self.fire;
        self.fire = on;
    }

    fn key(&mut self, code: &str, down: bool) {
        if down {
            if self.held.insert(code.to_string()) {
                self.pressed.push(code.to_string());
            }
        } else {
            self.held.remove(code);
        }
    }

    fn release_all(&mut self) {
        self.held.clear();
        self.pressed.clear();
        self.look = (0.0, 0.0);
        self.stick = (0.0, 0.0);
        self.lift = 0.0;
        self.wheel = 0;
        self.fire = false;
        self.fire_queued = false;
        self.aim = false;
        self.pad.release();
        self.pad_input = None;
    }

    fn pad_frame(&mut self, dt: f32) -> PadInput {
        let Some((axes, buttons)) = self.pad_input.as_ref() else { return PadInput::default() };
        let f = self.pad.frame(axes, buttons, dt, &self.pad_settings);
        PadInput { held: f.held, pressed: f.pressed, stick: f.stick, look: f.look, fire: f.fire, aim: f.aim, wheel: f.wheel }
    }
}

#[cfg(target_arch = "wasm32")]
async fn open_gpu(canvas: web_sys::HtmlCanvasElement, force_gl: bool) -> Result<(wgpu::Surface<'static>, wgpu::Adapter, &'static str), JsValue> {
    let options = |surface| wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: surface,
        force_fallback_adapter: false,
        apply_limit_buckets: false,
    };
    let has_webgpu = web_sys::window().map(|w| js_sys::Reflect::has(&w.navigator(), &JsValue::from_str("gpu")).unwrap_or(false)).unwrap_or(false);
    if has_webgpu && !force_gl {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = wgpu::Backends::BROWSER_WEBGPU;
        let instance = wgpu::Instance::new(descriptor);
        if let Ok(adapter) = instance.request_adapter(&options(None)).await {
            let surface = instance.create_surface(wgpu::SurfaceTarget::Canvas(canvas)).map_err(js_error)?;
            return Ok((surface, adapter, "webgpu"));
        }
    }
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = wgpu::Backends::GL;
    let instance = wgpu::Instance::new(descriptor);
    let surface = instance.create_surface(wgpu::SurfaceTarget::Canvas(canvas)).map_err(js_error)?;
    let adapter = instance
        .request_adapter(&options(Some(&surface)))
        .await
        .map_err(|e| js_error(format!("this browser has neither WebGPU nor WebGL2: {e}")))?;
    Ok((surface, adapter, "webgl2"))
}

#[cfg(target_arch = "wasm32")]
fn js_error(text: impl std::fmt::Display) -> Fail {
    JsValue::from_str(&text.to_string())
}

#[cfg(not(target_arch = "wasm32"))]
fn js_error(text: impl std::fmt::Display) -> Fail {
    text.to_string()
}

#[cfg(target_arch = "wasm32")]
async fn fetch_bytes(url: &str) -> Result<Vec<u8>, JsValue> {
    let window = web_sys::window().ok_or_else(|| js_error("no window"))?;
    let response: web_sys::Response = JsFuture::from(window.fetch_with_str(url)).await?.dyn_into()?;
    if !response.ok() {
        return Err(js_error(format!("{url}: HTTP {}", response.status())));
    }
    let buffer = JsFuture::from(response.array_buffer()?).await?;
    Ok(js_sys::Uint8Array::new(&buffer).to_vec())
}

fn depth_view(device: &wgpu::Device, width: u32, height: u32, sample_count: u32) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("depth"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        })
        .create_view(&wgpu::TextureViewDescriptor::default())
}

fn multisample_view(device: &wgpu::Device, config: &wgpu::SurfaceConfiguration, sample_count: u32) -> Option<wgpu::TextureView> {
    (sample_count > 1).then(|| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("antialiasing color"),
            size: wgpu::Extent3d { width: config.width, height: config.height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count,
            dimension: wgpu::TextureDimension::D2,
            format: config.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        }).create_view(&wgpu::TextureViewDescriptor::default())
    })
}

fn upload_texture(device: &wgpu::Device, queue: &wgpu::Queue, rgba: &[u8], width: u32, height: u32) -> wgpu::TextureView {
    upload_rgba(device, queue, rgba, width, height, wgpu::TextureFormat::Rgba8UnormSrgb)
}

fn upload_rgba(device: &wgpu::Device, queue: &wgpu::Queue, rgba: &[u8], width: u32, height: u32, format: wgpu::TextureFormat) -> wgpu::TextureView {
    let size = wgpu::Extent3d { width, height, depth_or_array_layers: 1 };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("overlay"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo { texture: &texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
        rgba,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4 * width), rows_per_image: Some(height) },
        size,
    );
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}

fn landscape_surface_texture(device: &wgpu::Device, side: u32) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("landscape surfaces"),
        size: wgpu::Extent3d { width: side, height: side, depth_or_array_layers: 3 },
        mip_level_count: side.ilog2() + 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

fn frame_bind_group(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, uniform: &wgpu::Buffer, texture: &wgpu::TextureView, sampler: &wgpu::Sampler, ground: &wgpu::TextureView, ground_sampler: &wgpu::Sampler, layers: &[wgpu::TextureView; 3], shadow: &wgpu::TextureView, shadow_sampler: &wgpu::Sampler, paint: &wgpu::TextureView, surfaces: &wgpu::TextureView, lobby_noise: &wgpu::TextureView) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("frame"),
        layout,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(texture) },
            wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(sampler) },
            wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(ground) },
            wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::Sampler(ground_sampler) },
            wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(&layers[0]) },
            wgpu::BindGroupEntry { binding: 6, resource: wgpu::BindingResource::TextureView(&layers[1]) },
            wgpu::BindGroupEntry { binding: 7, resource: wgpu::BindingResource::TextureView(&layers[2]) },
            wgpu::BindGroupEntry { binding: 8, resource: wgpu::BindingResource::TextureView(shadow) },
            wgpu::BindGroupEntry { binding: 9, resource: wgpu::BindingResource::Sampler(shadow_sampler) },
            wgpu::BindGroupEntry { binding: 10, resource: wgpu::BindingResource::TextureView(paint) },
            wgpu::BindGroupEntry { binding: 11, resource: wgpu::BindingResource::TextureView(surfaces) },
            wgpu::BindGroupEntry { binding: 12, resource: wgpu::BindingResource::TextureView(lobby_noise) },
        ],
    })
}

#[cfg(any(target_arch = "wasm32", test))]
fn render_dimensions(width: i32, height: i32, pixel_ratio: f64, scale: f32) -> (u32, u32) {
    let scale = if scale.is_finite() { scale.clamp(0.3, 1.0) as f64 } else { 1.0 };
    let pixel_ratio = if pixel_ratio.is_finite() && pixel_ratio > 0.0 { pixel_ratio.min(8.0) } else { 1.0 };
    let low_quality = scale < 0.75;
    let density = if low_quality { pixel_ratio.min(1.0) } else { pixel_ratio };
    let width = width.max(1) as f64 * density * scale;
    let height = height.max(1) as f64 * density * scale;
    let mut reduction = (4096.0 / width).min(4096.0 / height).min(1.0);
    if low_quality {
        reduction = reduction.min((1280.0 * 720.0 / (width * height)).sqrt());
    }
    ((width * reduction).floor().clamp(1.0, 4096.0) as u32, (height * reduction).floor().clamp(1.0, 4096.0) as u32)
}

#[cfg(target_arch = "wasm32")]
fn canvas_size(canvas: &web_sys::HtmlCanvasElement, scale: f32) -> (u32, u32) {
    let ratio = web_sys::window().map(|w| w.device_pixel_ratio()).unwrap_or(1.0);
    render_dimensions(canvas.client_width(), canvas.client_height(), ratio, scale)
}

impl Renderer {
    #[cfg(target_arch = "wasm32")]
    async fn new(canvas: web_sys::HtmlCanvasElement, map: &HeightMap, force_gl: bool) -> Result<Renderer, JsValue> {
        let (width, height) = canvas_size(&canvas, 1.0);
        canvas.set_width(width);
        canvas.set_height(height);
        let (surface, adapter, backend) = open_gpu(canvas, force_gl).await?;
        Self::with_surface(surface, adapter, width, height, map, backend).await
    }

    /// Everything after the surface: the page's canvas and the Xbox app's swap chain panel share this.
    async fn with_surface(surface: wgpu::Surface<'static>, adapter: wgpu::Adapter, width: u32, height: u32, map: &HeightMap, backend: &'static str) -> Result<Renderer, Fail> {
        let info = adapter.get_info();
        let adapter_name = format!("{} ({:?})", info.name, info.device_type);
        let (device, queue) = adapter
            // BC1/BC3 sampling where the GPU has it (every desktop GPU; S3TC on WebGL2): the cooked textures upload as they are.
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("retrora-web"),
                required_features: adapter.features() & wgpu::Features::TEXTURE_COMPRESSION_BC,
                required_limits: adapter.limits(),
                ..Default::default()
            })
            .await
            .map_err(js_error)?;
        let config = surface.get_default_config(&adapter, width, height).ok_or_else(|| js_error("the canvas cannot show this adapter's output"))?;
        let hdr = adapter.get_texture_format_features(wgpu::TextureFormat::Rgba16Float);
        let scene_format = if hdr.allowed_usages.contains(wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING) && hdr.flags.contains(wgpu::TextureFormatFeatureFlags::FILTERABLE) { wgpu::TextureFormat::Rgba16Float } else { wgpu::TextureFormat::Rgba8UnormSrgb };
        let mut scene_config = config.clone();
        scene_config.format = scene_format;
        let color_flags = adapter.get_texture_format_features(scene_format).flags;
        let depth_flags = adapter.get_texture_format_features(DEPTH_FORMAT).flags;
        let sample_count = if color_flags.contains(wgpu::TextureFormatFeatureFlags::MULTISAMPLE_X4 | wgpu::TextureFormatFeatureFlags::MULTISAMPLE_RESOLVE)
            && depth_flags.contains(wgpu::TextureFormatFeatureFlags::MULTISAMPLE_X4) { 4 } else { 1 };
        surface.configure(&device, &config);

        let mesh = Mesh::build(map);
        let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("terrain vertices"),
            contents: &mesh.vertex_bytes(),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let indices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("terrain indices"),
            contents: &mesh.index_bytes(),
            usage: wgpu::BufferUsages::INDEX,
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("frame"),
            size: UNIFORM_SIZE,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("frame"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 7,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry { binding: 8, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Depth, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false }, count: None },
                wgpu::BindGroupLayoutEntry { binding: 9, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison), count: None },
                wgpu::BindGroupLayoutEntry { binding: 10, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false }, count: None },
                wgpu::BindGroupLayoutEntry { binding: 11, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2Array, multisampled: false }, count: None },
                wgpu::BindGroupLayoutEntry { binding: 12, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false }, count: None },
            ],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("overlay"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let blank = upload_texture(&device, &queue, &[255, 255, 255, 255], 1, 1);
        let ground_view = upload_texture(&device, &queue, &[255, 255, 255, 255], 1, 1);
        let ground_layers = [
            upload_texture(&device, &queue, &[255, 255, 255, 255], 1, 1),
            upload_texture(&device, &queue, &[128, 128, 255, 255], 1, 1),
            upload_texture(&device, &queue, &[128, 128, 255, 255], 1, 1),
        ];
        let ground_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ground detail"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: if adapter.get_downlevel_capabilities().flags.contains(wgpu::DownlevelFlags::ANISOTROPIC_FILTERING) { 16 } else { 1 },
            ..Default::default()
        });
        let shadow_view = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("sun shadows"), size: wgpu::Extent3d { width: crate::lighting::SHADOW_SIZE, height: crate::lighting::SHADOW_SIZE, depth_or_array_layers: 1 },
            mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING, view_formats: &[],
        }).create_view(&wgpu::TextureViewDescriptor::default());
        let shadow_sampler = device.create_sampler(&wgpu::SamplerDescriptor { label: Some("sun shadow comparison"), compare: Some(wgpu::CompareFunction::LessEqual), mag_filter: wgpu::FilterMode::Linear, min_filter: wgpu::FilterMode::Linear, ..Default::default() });
        let paint_view = upload_rgba(&device, &queue, &[0; 4], 1, 1, wgpu::TextureFormat::Rgba8Unorm);
        let landscape_surface = landscape_surface_texture(&device, 1);
        let landscape_surface_view = landscape_surface.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() });
        let (noise_width, noise_height, noise_rgba) = crate::lobby::fog_noise()?;
        let lobby_noise_view = upload_rgba(&device, &queue, &noise_rgba, noise_width, noise_height, wgpu::TextureFormat::Rgba8Unorm);
        let bind_group = frame_bind_group(&device, &layout, &uniform, &blank, &sampler, &ground_view, &ground_sampler, &ground_layers, &shadow_view, &shadow_sampler, &paint_view, &landscape_surface_view, &lobby_noise_view);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("terrain"), source: wgpu::ShaderSource::Wgsl(SHADER.into()) });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("terrain"),
            bind_group_layouts: &[Some(&layout)],
            ..Default::default()
        });
        let attributes = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("terrain"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout { array_stride: VERTEX_SIZE as u64, step_mode: wgpu::VertexStepMode::Vertex, attributes: &attributes })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState { format: scene_format, blend: None, write_mask: wgpu::ColorWrites::ALL })],
            }),
            primitive: wgpu::PrimitiveState { front_face: wgpu::FrontFace::Ccw, cull_mode: Some(wgpu::Face::Back), ..Default::default() },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Greater),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState { count: sample_count, ..Default::default() },
            multiview_mask: None,
            cache: None,
        });
        let daylight_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("daylight sky"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState { module: &shader, entry_point: Some("vs_daylight"), compilation_options: Default::default(), buffers: &[] },
            fragment: Some(wgpu::FragmentState { module: &shader, entry_point: Some("fs_daylight"), compilation_options: Default::default(), targets: &[Some(wgpu::ColorTargetState { format: scene_format, blend: None, write_mask: wgpu::ColorWrites::ALL })] }),
            primitive: Default::default(),
            depth_stencil: Some(wgpu::DepthStencilState { format: DEPTH_FORMAT, depth_write_enabled: Some(false), depth_compare: Some(wgpu::CompareFunction::Always), stencil: Default::default(), bias: Default::default() }),
            multisample: wgpu::MultisampleState { count: sample_count, ..Default::default() },
            multiview_mask: None,
            cache: None,
        });
        let locker_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("locker background"), layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState { module: &shader, entry_point: Some("vs_daylight"), compilation_options: Default::default(), buffers: &[] },
            fragment: Some(wgpu::FragmentState { module: &shader, entry_point: Some("fs_locker"), compilation_options: Default::default(), targets: &[Some(wgpu::ColorTargetState { format: scene_format, blend: None, write_mask: wgpu::ColorWrites::ALL })] }),
            primitive: Default::default(),
            depth_stencil: Some(wgpu::DepthStencilState { format: DEPTH_FORMAT, depth_write_enabled: Some(false), depth_compare: Some(wgpu::CompareFunction::Always), stencil: Default::default(), bias: Default::default() }),
            multisample: wgpu::MultisampleState { count: sample_count, ..Default::default() },
            multiview_mask: None, cache: None,
        });
        let depth = depth_view(&device, width, height, sample_count);
        let shadow_layout = crate::lighting::shadow_layout(&device);
        let shadow_frame = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("sun shadow frame"), layout: &shadow_layout, entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() }] });
        let shadow_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("sun terrain shadow"), bind_group_layouts: &[Some(&shadow_layout)], ..Default::default() });
        let shadow_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sun terrain shadow"), layout: Some(&shadow_pipeline_layout),
            vertex: wgpu::VertexState { module: &shader, entry_point: Some("vs_shadow"), compilation_options: Default::default(), buffers: &[Some(wgpu::VertexBufferLayout { array_stride: VERTEX_SIZE as u64, step_mode: wgpu::VertexStepMode::Vertex, attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32] })] },
            fragment: None, primitive: wgpu::PrimitiveState { cull_mode: None, ..Default::default() }, depth_stencil: Some(crate::lighting::shadow_depth()), multisample: Default::default(), multiview_mask: None, cache: None,
        });
        let post = crate::post::Post::new(&device, &queue, &layout, width, height, scene_format, config.format);
        let multisample_color = multisample_view(&device, &scene_config, sample_count);
        let anisotropy = if adapter.get_downlevel_capabilities().flags.contains(wgpu::DownlevelFlags::ANISOTROPIC_FILTERING) { 16 } else { 1 };
        let layer = MeshLayer::new(&device, &queue, &layout, &shadow_layout, scene_format, DEPTH_FORMAT, anisotropy, sample_count, &post.depth).map_err(Fail::from)?;
        Ok(Renderer {
            surface,
            device,
            queue,
            config,
            post,
            pipeline,
            daylight_pipeline,
            locker_pipeline,
            shadow_pipeline,
            shadow_frame,
            shadow_view,
            shadow_sampler,
            shadows_enabled: true,
            uniform,
            layout,
            sampler,
            overlay_view: blank,
            ground_view,
            ground_layers,
            ground_bytes: [4; 4],
            ground_sampler,
            ground: [0.0, 1200.0, 0.0, 0.0],
            paint: [0.0, 0.0, 1.0, 0.0],
            paint_view,
            paint_bytes: 4,
            landscape_surface,
            landscape_surface_view,
            landscape_surface_side: 1,
            landscape_surface_ready: 0,
            landscape_surface_bytes: 12,
            lobby_noise_view,
            bind_group,
            overlay: [0.0, 0.0, 1.0, 0.0],
            vertices,
            indices,
            index_count: mesh.indices.len() as u32,
            depth,
            multisample_color,
            sample_count,
            sea_level: map.sea_level(),
            storm: [0.0; 4],
            lobby: false,
            store_backdrop: false,
            locker_preview: None,
            locker_draws: 0,
            lobby_time: 0.0,
            lobby_occupied: 1,
            lobby_hovered: -1,
            lobby_safe_area: [0.0, 1.0],
            layer,
            backend,
            adapter_name,
            first_frame_at: None,
            triangles: 0,
        })
    }

    fn terrain_bytes(&self) -> u64 {
        let pixels = self.config.width as u64 * self.config.height as u64;
        let color_bytes = if self.post.format == wgpu::TextureFormat::Rgba16Float { 8 } else { 4 };
        let multisample = if self.multisample_color.is_some() { pixels * self.sample_count as u64 * color_bytes } else { 0 };
        self.vertices.size() + self.indices.size() + self.ground_bytes.iter().sum::<u64>() + self.paint_bytes + self.landscape_surface_bytes + 1024 * 1024 * 4 + self.post.bytes() + multisample + pixels * self.sample_count as u64 * 4 + self.layer.fog_bytes()
    }

    fn set_overlay(&mut self, rgba: &[u8], width: u32, height: u32, rect: [f32; 3]) -> Result<(), String> {
        if !(1..=MAX_OVERLAY_SIDE).contains(&width) || !(1..=MAX_OVERLAY_SIDE).contains(&height) {
            return Err(format!("overlay of {width} x {height} is outside 1..{MAX_OVERLAY_SIDE}"));
        }
        if rgba.len() != (width * height * 4) as usize {
            return Err(format!("overlay has {} bytes, {width} x {height} RGBA needs {}", rgba.len(), width * height * 4));
        }
        if !(rect[2] > 0.0) {
            return Err("overlay size must be positive".into());
        }
        let view = upload_texture(&self.device, &self.queue, rgba, width, height);
        self.bind_group = frame_bind_group(&self.device, &self.layout, &self.uniform, &view, &self.sampler, &self.ground_view, &self.ground_sampler, &self.ground_layers, &self.shadow_view, &self.shadow_sampler, &self.paint_view, &self.landscape_surface_view, &self.lobby_noise_view);
        self.overlay_view = view;
        self.overlay = [rect[0], rect[1], rect[2], 1.0];
        Ok(())
    }

    fn set_ground_layer(&mut self, layer: u32, rgba: &[u8], width: u32, height: u32) -> Result<(), String> {
        if layer > 3 {
            return Err("Unknown terrain material layer.".into());
        }
        let limit = self.device.limits().max_texture_dimension_2d.min(4096);
        if width == 0 || height == 0 || width > limit || height > limit || rgba.len() != width as usize * height as usize * 4 {
            return Err(format!("Ground texture must contain valid RGBA pixels within {limit} x {limit}."));
        }
        let mips = crate::stream::mip_chain(width, height, rgba.to_vec());
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ground detail"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: mips.len() as u32,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: if layer < 2 { wgpu::TextureFormat::Rgba8UnormSrgb } else { wgpu::TextureFormat::Rgba8Unorm },
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        for (level, (width, height, pixels)) in mips.iter().enumerate() {
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo { texture: &texture, mip_level: level as u32, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
                pixels,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4 * width), rows_per_image: Some(*height) },
                wgpu::Extent3d { width: *width, height: *height, depth_or_array_layers: 1 },
            );
        }
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.ground_bytes[layer as usize] = mips.iter().map(|(_, _, pixels)| pixels.len() as u64).sum();
        if layer == 0 {
            self.ground_view = view;
            self.ground[0] = 1.0;
        } else {
            self.ground_layers[layer as usize - 1] = view;
            if layer == 1 {
                self.ground[2] = 1.0;
            } else {
                self.ground[3] = ((self.ground[3] as u32) | (1 << (layer - 2))) as f32;
            }
        }
        self.bind_group = frame_bind_group(&self.device, &self.layout, &self.uniform, &self.overlay_view, &self.sampler, &self.ground_view, &self.ground_sampler, &self.ground_layers, &self.shadow_view, &self.shadow_sampler, &self.paint_view, &self.landscape_surface_view, &self.lobby_noise_view);
        Ok(())
    }

    fn set_terrain_paint(&mut self, data: &[u8]) -> Result<(), String> {
        let atlas = crate::landscape::PaintAtlas::parse(data)?;
        if atlas.side > self.device.limits().max_texture_dimension_2d { return Err("Landscape paint exceeds the graphics device's texture limit.".into()) }
        self.paint_view = upload_rgba(&self.device, &self.queue, &atlas.rgba, atlas.side, atlas.side, wgpu::TextureFormat::Rgba8Unorm);
        self.paint = [atlas.origin[0], atlas.origin[1], atlas.span, 1.0];
        self.paint_bytes = atlas.rgba.len() as u64;
        self.bind_group = frame_bind_group(&self.device, &self.layout, &self.uniform, &self.overlay_view, &self.sampler, &self.ground_view, &self.ground_sampler, &self.ground_layers, &self.shadow_view, &self.shadow_sampler, &self.paint_view, &self.landscape_surface_view, &self.lobby_noise_view);
        Ok(())
    }

    fn set_landscape_surface(&mut self, layer: u32, rgba: &[u8], width: u32, height: u32, side: u32) -> Result<(), String> {
        let limit = self.device.limits().max_texture_dimension_2d.min(2048);
        if layer >= 3 || side == 0 || side > limit { return Err("Landscape surface layer or texture size is invalid.".into()) }
        let pixels = crate::landscape::resample(rgba, width, height, side)?;
        let mips = crate::stream::mip_chain(side, side, pixels);
        if self.landscape_surface_side != side {
            self.landscape_surface = landscape_surface_texture(&self.device, side);
            self.landscape_surface_view = self.landscape_surface.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() });
            self.landscape_surface_side = side;
            self.landscape_surface_ready = 0;
        }
        for (level, (width, height, pixels)) in mips.iter().enumerate() {
            self.queue.write_texture(wgpu::TexelCopyTextureInfo { texture: &self.landscape_surface, mip_level: level as u32, origin: wgpu::Origin3d { x: 0, y: 0, z: layer }, aspect: wgpu::TextureAspect::All }, pixels, wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(width * 4), rows_per_image: Some(*height) }, wgpu::Extent3d { width: *width, height: *height, depth_or_array_layers: 1 });
        }
        self.landscape_surface_bytes = mips.iter().map(|mip| mip.2.len() as u64).sum::<u64>() * 3;
        self.landscape_surface_ready |= 1 << layer;
        self.bind_group = frame_bind_group(&self.device, &self.layout, &self.uniform, &self.overlay_view, &self.sampler, &self.ground_view, &self.ground_sampler, &self.ground_layers, &self.shadow_view, &self.shadow_sampler, &self.paint_view, &self.landscape_surface_view, &self.lobby_noise_view);
        Ok(())
    }

    fn resize(&mut self, width: u32, height: u32) {
        if (width, height) == (self.config.width, self.config.height) {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
        self.depth = depth_view(&self.device, width, height, self.sample_count);
        self.post.resize(&self.device, width, height);
        self.layer.resize_fog_depth(&self.device, &self.post.depth);
        let mut scene_config = self.config.clone();
        scene_config.format = self.post.format;
        self.multisample_color = multisample_view(&self.device, &scene_config, self.sample_count);
    }

    fn draw(&mut self, camera: &Camera, delta_seconds: f32) -> bool {
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t) | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.surface.configure(&self.device, &self.config);
                return false;
            }
            _ => return false,
        };
        let viewport = self.locker_preview.map(|rect| [rect[0] * self.config.width as f32, rect[1] * self.config.height as f32, rect[2] * self.config.width as f32, rect[3] * self.config.height as f32]);
        let aspect = viewport.map(|rect| rect[2] / rect[3].max(1.0)).unwrap_or(self.config.width as f32 / self.config.height as f32);
        let sun = if self.lobby && !self.store_backdrop && self.locker_preview.is_none() { crate::lobby::sun_direction() } else { crate::lighting::SUN };
        let len = (sun[0] * sun[0] + sun[1] * sun[1] + sun[2] * sun[2]).sqrt();
        let visual_time = if self.lobby { self.lobby_time } else { (world::now() * 0.001) as f32 };
        let mut paint = self.paint;
        paint[3] *= if self.landscape_surface_ready == 7 && self.ground[0] > 0.0 { 1.0 } else { 0.0 };
        let mut uniform = Vec::with_capacity(UNIFORM_SIZE as usize);
        let values = camera.view_proj(aspect).into_iter().chain([camera.position[0], camera.position[1], camera.position[2], self.lobby_occupied as f32]).chain([sun[0] / len, sun[1] / len, sun[2] / len, visual_time]).chain([
            self.sea_level,
            FOG_DISTANCE,
            if self.lobby && !self.store_backdrop && self.locker_preview.is_none() { 1.0 } else { 0.0 },
            0.0,
        ]).chain(self.overlay).chain(self.storm).chain(self.ground).chain(crate::lighting::shadow_matrix_with_sun(camera.position, sun)).chain([
            if self.shadows_enabled && !self.store_backdrop && self.locker_preview.is_none() { 1.0 } else { 0.0 }, 1.0 / crate::lighting::SHADOW_SIZE as f32, self.config.width as f32, self.config.height as f32,
        ]).chain(paint).chain([self.lobby_hovered as f32, 0.0, 0.0, 0.0]);
        for v in values {
            uniform.extend_from_slice(&v.to_le_bytes());
        }
        self.queue.write_buffer(&self.uniform, 0, &uniform);

        let view = frame.texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut background = if self.lobby { LOBBY_BACK } else { SKY };
        {
            let linear = |value: f64| if value <= 0.04045 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) };
            background.r = linear(background.r);
            background.g = linear(background.g);
            background.b = linear(background.b);
        }
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("frame") });
        if self.lobby && !self.store_backdrop && self.locker_preview.is_none() {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("lobby geometry depth"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &self.post.depth, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store } })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: &self.post.depth_test, depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(0.0), store: wgpu::StoreOp::Store }), stencil_ops: None }),
                ..Default::default()
            });
            self.layer.draw_scene_depth(&mut pass, &self.bind_group);
        }
        if self.shadows_enabled && !self.store_backdrop && self.locker_preview.is_none() {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("sun shadows"), color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: &self.shadow_view, depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }), stencil_ops: None }),
                ..Default::default()
            });
            pass.set_pipeline(&self.shadow_pipeline);
            pass.set_bind_group(0, &self.shadow_frame, &[]);
            pass.set_vertex_buffer(0, self.vertices.slice(..));
            pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);
            if !self.lobby { pass.draw_indexed(0..self.index_count, 0, 0..1); }
            self.layer.draw_shadows(&mut pass, &self.shadow_frame);
        }
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("terrain"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: self.multisample_color.as_ref().unwrap_or(&self.post.scene),
                    depth_slice: None,
                    resolve_target: self.multisample_color.as_ref().map(|_| &self.post.scene),
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(background), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(0.0), store: wgpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            if !self.lobby {
                pass.set_pipeline(&self.daylight_pipeline);
                pass.set_bind_group(0, &self.bind_group, &[]);
                pass.draw(0..3, 0..1);
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(0, &self.bind_group, &[]);
                pass.set_vertex_buffer(0, self.vertices.slice(..));
                pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..self.index_count, 0, 0..1);
            }
            if let Some(rect) = viewport {
                pass.set_pipeline(&self.locker_pipeline);
                pass.set_bind_group(0, &self.bind_group, &[]);
                pass.draw(0..3, 0..1);
                pass.set_viewport(rect[0], rect[1], rect[2], rect[3], 0.0, 1.0);
            }
            if viewport.is_none() || self.layer.actors_ready() {
                self.layer.draw(&mut pass, &self.bind_group, viewport.is_none());
            }
        }
        self.post.render(&self.queue, &mut encoder, &view, &self.bind_group, self.lobby && !self.store_backdrop && self.locker_preview.is_none(), delta_seconds);
        self.queue.submit([encoder.finish()]);
        self.queue.present(frame);
        if self.first_frame_at.is_none() {
            self.first_frame_at = Some(world::now());
        }
        true
    }
}

#[cfg(target_arch = "wasm32")]
fn listen<E: JsCast + wasm_bindgen::convert::FromWasmAbi + 'static>(target: &web_sys::EventTarget, kind: &str, handler: impl FnMut(E) + 'static) -> Result<(), JsValue> {
    let closure = Closure::<dyn FnMut(E)>::new(handler);
    target.add_event_listener_with_callback(kind, closure.as_ref().unchecked_ref())?;
    closure.forget();
    Ok(())
}

#[cfg(target_arch = "wasm32")]
fn wire_controls(window: &web_sys::Window, document: &web_sys::Document, canvas: &web_sys::HtmlCanvasElement, controls: &Rc<RefCell<Controls>>) -> Result<(), JsValue> {
    let c = controls.clone();
    listen(window, "keydown", move |event: web_sys::Event| {
        let Some(e) = event.dyn_ref::<web_sys::KeyboardEvent>() else { return };
        let code = e.code();
        if is_fly_key(&code) || is_game_key(&code) {
            e.prevent_default();
            if !e.repeat() {
                c.borrow_mut().key(&code, true);
            }
        }
    })?;
    let c = controls.clone();
    listen(window, "keyup", move |event: web_sys::Event| {
        let Some(e) = event.dyn_ref::<web_sys::KeyboardEvent>() else { return };
        c.borrow_mut().key(&e.code(), false);
    })?;
    let c = controls.clone();
    listen(window, "blur", move |_: web_sys::Event| {
        c.borrow_mut().release_all();
    })?;
    let target = canvas.clone();
    let pointer_document = document.clone();
    listen(canvas, "click", move |_: web_sys::MouseEvent| {
        if pointer_document.pointer_lock_element().is_none() { target.request_pointer_lock(); }
    })?;
    let locked = {
        let doc = document.clone();
        let canvas: web_sys::Element = canvas.clone().into();
        move || doc.pointer_lock_element().as_ref() == Some(&canvas)
    };
    let (c, is_locked) = (controls.clone(), locked.clone());
    listen(document, "mousemove", move |e: web_sys::MouseEvent| {
        if is_locked() {
            let mut c = c.borrow_mut();
            c.look.0 += e.movement_x() as f32;
            c.look.1 += e.movement_y() as f32;
        }
    })?;
    let (c, is_locked) = (controls.clone(), locked.clone());
    listen(document, "mousedown", move |e: web_sys::MouseEvent| {
        if is_locked() {
            match e.button() {
                0 => c.borrow_mut().set_fire(true),
                2 => c.borrow_mut().aim = true,
                _ => {}
            }
        }
    })?;
    let c = controls.clone();
    listen(document, "mouseup", move |e: web_sys::MouseEvent| {
        match e.button() {
            0 => c.borrow_mut().set_fire(false),
            2 => c.borrow_mut().aim = false,
            _ => {}
        }
    })?;
    listen(canvas, "contextmenu", move |e: web_sys::MouseEvent| {
        e.prevent_default();
    })?;
    let (c, is_locked) = (controls.clone(), locked.clone());
    listen(document, "wheel", move |e: web_sys::WheelEvent| {
        if is_locked() && e.delta_y() != 0.0 {
            c.borrow_mut().wheel += e.delta_y().signum() as i32;
        }
    })?;
    let (c, is_locked) = (controls.clone(), locked);
    listen(document, "pointerlockchange", move |_: web_sys::Event| {
        if !is_locked() {
            c.borrow_mut().release_all();
        }
    })?;
    Ok(())
}

#[cfg(target_arch = "wasm32")]
fn request_frame(window: &web_sys::Window, callback: &Closure<dyn FnMut(f64)>) {
    let _ = window.request_animation_frame(callback.as_ref().unchecked_ref());
}

const PUMP_INTERVAL_MS: f64 = 100.0;
const REBUILD_INTERVAL_MS: f64 = 1000.0 / 6.0;
const MIB: f64 = 1_048_576.0;
const WALL_DEPTH: f32 = 5_000.0;
const AIM_ZOOM: f32 = 0.6;

fn interval_due(last: &mut Option<f64>, now: f64, period_ms: f64) -> bool {
    if !now.is_finite() || last.is_some_and(|previous| now - previous < period_ms) { return false }
    *last = Some(now);
    true
}

struct App {
    renderer: Renderer,
    map: HeightMap,
    camera: Camera,
    preview_camera: Option<Camera>,
    live: Option<Rc<RefCell<Live>>>,
    link: Option<Link>,
    game: Option<Game>,
    bot_policy_generation: u32,
    online: Option<Online>,
    /// The match as the `?fly=1&bridge=` viewer sees it.
    watch: bridge::Match,
    last_view_move: f64,
    paused: bool,
    render_visible: bool,
    presented_frames: u64,
    sensitivity: f32,
    invert_y: bool,
    fov: f32,
    render_scale: f32,
    visible_actors: usize,
    frames: u64,
    fps: f32,
    step_cpu_ms: f64,
    submit_cpu_ms: f64,
    last_pump_at: Option<f64>,
    last_rebuild_at: Option<f64>,
    last_world_camera: Option<Camera>,
    last_world_aspect: f32,
    /// Seconds into the lobby, while it is shown (the character's idle plays from it).
    lobby: Option<f32>,
    lobby_store: bool,
    lobby_emote_started_at: Option<f32>,
    lobby_emote_pose: u8,
    lobby_party: Vec<crate::protocol::Actor>,
    outfit: Option<String>,
    locker_outfit: Option<String>,
    pickaxe: Option<String>,
    glider: Option<String>,
    release_build: String,
    zero_build: bool,
    helios_scenery_installed: bool,
    buildfight: bool,
}

fn add_match_meshes(r: &mut Renderer) {
    let (vertices, indices) = bridge::box_mesh();
    r.layer.add_mesh(&r.device, bridge::BOX_MESH, &vertices, &indices);
    let (vertices, indices) = bridge::wall_mesh();
    r.layer.add_mesh(&r.device, bridge::WALL_MESH, &vertices, &indices);
    let ((wall_vertices, wall_indices), (tile_vertices, tile_indices), (roof_vertices, roof_indices), (stair_vertices, stair_indices)) = crate::build::edit_panel_meshes();
    r.layer.add_mesh(&r.device, crate::build::EDIT_WALL_MESH, &wall_vertices, &wall_indices);
    r.layer.add_mesh(&r.device, crate::build::EDIT_TILE_MESH, &tile_vertices, &tile_indices);
    r.layer.add_mesh(&r.device, crate::build::EDIT_ROOF_MESH, &roof_vertices, &roof_indices);
    r.layer.add_mesh(&r.device, crate::build::EDIT_STAIR_MESH, &stair_vertices, &stair_indices);
}

impl App {
    fn render_frame(&mut self, controls: &mut Controls, dt: f32, width: u32, height: u32) {
        let started = world::now();
        self.step(controls, dt);
        if self.lobby.is_some() && self.game.is_none() && self.online.is_none() {
            if let Some(camera) = self.preview_camera { self.camera = camera; }
        }
        let stepped = world::now();
        self.renderer.resize(width.max(1), height.max(1));
        if self.render_visible {
            if self.renderer.draw(&self.camera, dt) { self.presented_frames += 1; }
        } else {
            self.renderer.queue.submit([]);
        }
        self.step_cpu_ms = (stepped - started).max(0.0);
        self.submit_cpu_ms = (world::now() - stepped).max(0.0);
    }

    fn fly(&mut self, controls: &Controls, look: (f32, f32), dt: f32) {
        let pitch_sign = if self.invert_y { -1.0 } else { 1.0 };
        self.camera.look(look.0 * self.sensitivity, look.1 * self.sensitivity * pitch_sign);
        self.camera.fov_y = self.fov;
        let mut input = FlyInput::from_keys(|code| controls.held.contains(code));
        input.forward = (input.forward - controls.stick.1).clamp(-1.0, 1.0);
        input.right = (input.right + controls.stick.0).clamp(-1.0, 1.0);
        input.up = (input.up + controls.lift).clamp(-1.0, 1.0);
        self.camera.fly(input, dt);
    }

    /// Keyboard, mouse, touch and controller together, as one frame's input.
    fn merged(controls: &Controls, pad: &PadInput, input: FrameInput) -> FrameInput {
        let mut held = controls.held.clone();
        held.extend(pad.held.iter().map(|c| c.to_string()));
        let mut pressed = input.pressed;
        pressed.extend(pad.pressed.iter().map(|c| c.to_string()));
        let stick = ((controls.stick.0 + pad.stick.0).clamp(-1.0, 1.0), (controls.stick.1 + pad.stick.1).clamp(-1.0, 1.0));
        FrameInput { held, pressed, stick, fire: input.fire || controls.fire || pad.fire, wheel: input.wheel + pad.wheel, aim: controls.aim || pad.aim, ..input }
    }

    fn aim_fov(&self, controls: &Controls, pad: &PadInput) -> f32 {
        let can_aim = self.game.as_ref().map(|game| &game.you.inventory).or_else(|| self.online.as_ref().map(|online| &online.you.inventory)).is_none_or(|inventory| inventory.stats().ammo.is_some());
        if can_aim && (controls.aim || pad.aim) { self.fov * AIM_ZOOM } else { self.fov }
    }

    fn play(&mut self, controls: &Controls, pad: PadInput, input: FrameInput, dt: f32) {
        let fov = self.aim_fov(controls, &pad);
        let paused = self.paused;
        let Some(game) = self.game.as_mut() else { return };
        game.sensitivity = self.sensitivity;
        game.invert_y = self.invert_y;
        if !paused {
            let input = if controls.typing { FrameInput::default() } else { Self::merged(controls, &pad, input) };
            game.frame(&input, dt, fov);
        }
        self.camera = game.camera(fov);
        let live = self.live.clone();
        let chapter5 = self.release_build == "28.01";
        let lengths = live.as_ref().map(|l| l.borrow().streamer.characters.lengths.clone()).unwrap_or_default();
        let ((instances, draws), ghost) = game.instances_with_attachments(
            &|p, first, n| live.as_ref().and_then(|l| l.borrow().streamer.match_prop_draws(p, first, n, chapter5)),
            &lengths,
            &|actor, pose, frame, left| live.as_ref().and_then(|l| l.borrow().streamer.characters.attachment_offset(actor.outfit.as_deref(), pose, frame, left)),
        );
        let storm = game.storm();
        self.draw_match(&instances, draws, storm);
        self.draw_ghost(ghost, storm);
    }

    /// The online match never pauses: with the menu open your pawn just stands still.
    fn play_online(&mut self, controls: &Controls, pad: PadInput, input: FrameInput, dt: f32) {
        let fov = self.aim_fov(controls, &pad);
        let input = if self.paused || controls.typing { FrameInput::default() } else { Self::merged(controls, &pad, input) };
        let Some(online) = self.online.as_mut() else { return };
        online.sensitivity = self.sensitivity;
        online.invert_y = self.invert_y;
        online.frame(&input, dt, fov, link::seconds());
        self.camera = online.camera(fov);
        let live = self.live.clone();
        let chapter5 = self.release_build == "28.01";
        let lengths = live.as_ref().map(|l| l.borrow().streamer.characters.lengths.clone()).unwrap_or_default();
        let ((instances, draws), ghost) = online.instances_with_attachments(
            &|p, first, n| live.as_ref().and_then(|l| l.borrow().streamer.match_prop_draws(p, first, n, chapter5)),
            &lengths,
            &|actor, pose, frame, left| live.as_ref().and_then(|l| l.borrow().streamer.characters.attachment_offset(actor.outfit.as_deref(), pose, frame, left)),
        );
        let storm = online.storm();
        self.draw_match(&instances, draws, storm);
        self.draw_ghost(ghost, storm);
    }

    /// The lobby room through the party camera, you in it.
    fn preview_outfit(&self) -> Option<&str> {
        self.locker_outfit.as_deref().or(self.outfit.as_deref()).filter(|outfit| !outfit.is_empty())
    }

    fn show_lobby(&mut self, time: f32) {
        self.renderer.lobby_time = time;
        self.renderer.lobby_occupied = 1 + self.lobby_party.len().min(3) as u32;
        self.renderer.store_backdrop = self.lobby_store;
        if let Some(rect) = self.renderer.locker_preview {
            let aspect = rect[2] * self.renderer.config.width as f32 / (rect[3] * self.renderer.config.height.max(1) as f32);
            self.camera = crate::lobby::preview_camera(aspect);
            let live = self.live.clone();
            let lengths = live.as_ref().map(|live| live.borrow().streamer.characters.lengths.clone()).unwrap_or_default();
            let (instances, draws) = crate::lobby::preview_scene(&|path, first, count| live.as_ref().and_then(|live| live.borrow().streamer.prop_draws(path, first, count)), time, &lengths, self.preview_outfit().map(str::to_owned));
            self.renderer.locker_draws = draws.len();
            self.draw_match(&instances, draws, None);
            return;
        }
        let aspect = self.renderer.config.width as f32 / self.renderer.config.height.max(1) as f32;
        if self.lobby_emote_started_at.is_some_and(|start| crate::protocol::emote_expired(self.lobby_emote_pose, time - start)) {
            self.lobby_emote_started_at = None;
        }
        if self.lobby_store {
            self.camera.position = crate::lobby::shifted(crate::lobby::STORE_CAMERA);
            self.camera.yaw = crate::lobby::STORE_CAMERA_YAW;
            self.camera.pitch = crate::lobby::STORE_CAMERA_PITCH;
            self.camera.fov_y = crate::lobby::store_fov_y(aspect);
            self.draw_match(&[], Vec::new(), None);
            return;
        }
        self.camera = crate::lobby::framed_camera(aspect, self.renderer.lobby_safe_area);
        let live = self.live.clone();
        let lengths = live.as_ref().map(|l| l.borrow().streamer.characters.lengths.clone()).unwrap_or_default();
        for member in &mut self.lobby_party {
            if member.emote_started_at.is_some_and(|start| crate::protocol::emote_expired(member.pose, time - start)) {
                member.emote_started_at = None;
                member.pose = crate::lobby::idle_pose(member.outfit.as_deref());
            }
        }
        let (mut instances, mut draws) = crate::lobby::scene_with_party_hover(&|path, first, count| live.as_ref().and_then(|live| {
            let live = live.borrow();
            live.streamer.preview_prop_draws(path, first, count)
        }), time, &lengths, self.outfit.clone(), self.pickaxe.clone(), self.glider.clone(), self.lobby_emote_started_at, self.lobby_emote_pose, &self.lobby_party, usize::try_from(self.renderer.lobby_hovered).ok());
        if let Some(live) = &live {
            let (ghosts, ghost_draws) = live.borrow_mut().streamer.lobby_sequence_draws(time, (instances.len() / crate::stream::INSTANCE_FLOATS) as u32);
            instances.extend(ghosts);
            draws.extend(ghost_draws);
        }
        self.draw_match(&instances, draws, None);
    }

    /// The see-through things: the storm's wall, and a piece about to be built.
    fn draw_ghost(&mut self, ghost: (Vec<f32>, Vec<crate::stream::Draw>), storm: Option<bridge::StormView>) {
        let r = &mut self.renderer;
        let (mut wall, mut draws) = bridge::wall_instances(storm.as_ref(), r.sea_level - WALL_DEPTH);
        let offset = (wall.len() / crate::stream::INSTANCE_FLOATS) as u32;
        wall.extend(ghost.0);
        draws.extend(ghost.1.into_iter().map(|d| crate::stream::Draw { first_instance: d.first_instance + offset, ..d }));
        r.layer.set_translucent(&r.device, &r.queue, &wall, draws);
    }

    fn draw_match(&mut self, instances: &[f32], draws: Vec<crate::stream::Draw>, storm: Option<bridge::StormView>) {
        let r = &mut self.renderer;
        r.layer.set_actors(&r.device, &r.queue, instances, draws);
        let (wall, draws) = bridge::wall_instances(storm.as_ref(), r.sea_level - WALL_DEPTH);
        r.layer.set_translucent(&r.device, &r.queue, &wall, draws);
        r.storm = storm.map(|s| [s.center[0], s.center[1], s.radius.max(1.0), 1.0]).unwrap_or([0.0; 4]);
    }

    fn step(&mut self, controls: &mut Controls, dt: f32) {
        let pad = controls.pad_frame(dt);
        let mut look = std::mem::take(&mut controls.look);
        // The game scales look by the mouse sensitivity and inverts it with the mouse setting; the pad has its own.
        let sens = self.sensitivity.max(0.05);
        let flip = if self.invert_y { -1.0 } else { 1.0 };
        look.0 += pad.look.0 / sens;
        look.1 += pad.look.1 / sens * flip;
        let input = FrameInput { pressed: std::mem::take(&mut controls.pressed), fire: std::mem::take(&mut controls.fire_queued), look, wheel: std::mem::take(&mut controls.wheel), ..Default::default() };
        if self.lobby.is_some() && (input.fire || controls.fire || pad.fire || pad.aim
            || controls.stick.0.abs() + controls.stick.1.abs() + pad.stick.0.abs() + pad.stick.1.abs() > 0.01
            || controls.held.iter().any(|key| matches!(key.as_str(), "KeyW" | "KeyA" | "KeyS" | "KeyD" | "Space" | "ArrowUp" | "ArrowDown" | "ArrowLeft" | "ArrowRight"))) {
            self.lobby_emote_started_at = None;
        }
        if self.online.is_some() {
            self.play_online(controls, pad, input, dt);
        } else if self.game.is_some() {
            self.play(controls, pad, input, dt);
        } else if self.lobby.is_none() {
            let saved = controls.stick;
            controls.stick = ((saved.0 + pad.stick.0).clamp(-1.0, 1.0), (saved.1 + pad.stick.1).clamp(-1.0, 1.0));
            self.fly(controls, look, dt);
            controls.stick = saved;
        }
        // The lobby stays on screen while matchmaking: the joined match runs underneath until the page leaves the lobby.
        if let Some(t) = self.lobby {
            self.lobby = Some(t + dt);
            self.show_lobby(t + dt);
        }
        if dt > 0.0 {
            self.fps = self.fps * 0.9 + (1.0 / dt) * 0.1;
        }
        self.frames += 1;
        self.step_link();
        let mut own_poses = vec![crate::characters::IDLE];
        if self.lobby.is_some() {
            own_poses.push(if self.lobby_emote_started_at.is_some() { self.lobby_emote_pose } else { crate::lobby::idle_pose(self.outfit.as_deref()) });
        }
        for player in [self.game.as_ref().map(|game| &game.you), self.online.as_ref().map(|online| &online.you)].into_iter().flatten() {
            let actor = player.actor(crate::protocol::ActorKind::Player);
            own_poses.push(crate::characters::actor_pose(&actor));
            if matches!(player.phase, crate::player::Phase::Warmup | crate::player::Phase::Ground) {
                own_poses.extend(crate::characters::jump_poses(actor.held.as_deref()));
                  if actor.pickaxe.as_deref().is_some_and(crate::leviathan::matches) {
                      own_poses.extend([crate::leviathan::IDLE, crate::leviathan::EQUIP]);
                  }
                let paired = actor.pickaxe.as_deref().and_then(crate::custom_cosmetics::offhand_mesh).is_some();
                  let leviathan = actor.held.as_deref().is_some_and(crate::leviathan::matches);
                  if leviathan {
                      own_poses.extend(crate::leviathan::clips().iter().filter(|clip| crate::leviathan::embedded_paths().contains(&clip.path)).map(|clip| clip.pose));
                  }
                  own_poses.extend(if leviathan { [74, 75] } else { crate::transitions::poses(if paired && player.inventory.current() == crate::weapons::WeaponKind::Pickaxe { None } else { actor.held.as_deref() }) });
                  if player.inventory.current() == crate::weapons::WeaponKind::Pickaxe && !leviathan {
                    own_poses.extend(if paired {
                        [crate::characters::PAIRED_HARVEST, crate::characters::PAIRED_HARVEST_LEFT]
                    } else {
                        [crate::characters::HARVEST, crate::characters::HARVEST_ALTERNATE]
                    });
                    if !paired { own_poses.extend(crate::harvesting::clips().iter().map(|clip| clip.pose)); }
                }
                if player.crouched {
                    own_poses.push(crate::characters::CROUCH_WALK);
                    own_poses.push(crate::characters::CROUCH_SPRINT);
                    if leviathan {
                        own_poses.extend([50, 51]);
                    }
                    own_poses.extend((1..8).filter_map(|direction| crate::protocol::direction_pose(true, direction)));
                }
                if player.aiming && player.inventory.stats().ammo.is_some() {
                    own_poses.push(crate::protocol::aim_pose(player.crouched, None));
                    own_poses.extend((0..8).map(|direction| crate::protocol::aim_pose(player.crouched, Some(direction))));
                }
            }
            if matches!(player.phase, crate::player::Phase::Warmup | crate::player::Phase::Bus) {
                own_poses.push(crate::characters::DIVE);
                let mut gliding = actor;
                gliding.pose = crate::characters::GLIDE;
                own_poses.push(crate::characters::actor_pose(&gliding));
            }
        }
        let mut outfits = vec![(self.outfit.clone(), own_poses)];
        if self.renderer.locker_preview.is_some() && self.locker_outfit.is_some() {
            let outfit = self.preview_outfit();
            outfits.push((outfit.map(str::to_owned), vec![crate::lobby::idle_pose(outfit)]));
        }
        if self.lobby.is_some() {
            outfits.extend(self.lobby_party.iter().map(|member| (member.outfit.clone(), vec![crate::characters::actor_pose(member)])));
        }
        let mut equipped = if self.game.is_some() || self.online.is_some() || self.watch.you.is_some() {
            vec![(self.pickaxe.clone(), self.glider.clone())]
        } else { Vec::new() };
        let actor_radius = self.live.as_ref().map(|live| live.borrow().streamer.config.radius * 1.2).unwrap_or(crate::stream::DEFAULT_RADIUS * 1.2).max(30_000.0);
        let camera = self.camera.position;
        for actors in [self.game.as_ref().and_then(|game| game.feed.snapshots.latest()), self.online.as_ref().and_then(|online| online.feed.snapshots.latest()), self.watch.snapshots.latest()].into_iter().flatten() {
            let nearby = actors.iter().filter(|actor| actor.alive && crate::stream::distance(actor.pos, camera) <= actor_radius);
            outfits.extend(nearby.clone().map(|actor| (actor.outfit.clone(), vec![crate::characters::actor_pose(actor)])));
            equipped.extend(nearby.map(|actor| (actor.pickaxe.clone(), actor.glider.clone())));
        }
        let mut equipment = Vec::new();
        for (pickaxe, glider) in equipped {
            equipment.extend(pickaxe.as_deref().and_then(|template| crate::custom_cosmetics::equipment(template, false)));
            equipment.extend(pickaxe.as_deref().and_then(crate::custom_cosmetics::offhand_mesh));
            equipment.extend(glider.as_deref().and_then(|template| crate::custom_cosmetics::equipment(template, true)));
        }
        if self.online.is_some() || self.game.is_some() {
            equipment.push("/game/gadgets/assets/vindertech_gliderchute/meshes/sk_m_vindertech_gliderchute".to_string());
        }
        if let Some(live) = &self.live {
            let mut live = live.borrow_mut();
            live.streamer.set_default_character_poses(outfits.iter().flat_map(|(_, poses)| poses.iter().copied()).collect());
            let mut requested: std::collections::HashMap<String, std::collections::HashSet<u8>> = std::collections::HashMap::new();
            let mut meshes = std::collections::HashSet::new();
            for (template, poses) in outfits {
                let Some(template) = template else { continue };
                if let Some(parts) = crate::character_catalog::mesh_parts(Some(&template)) {
                    for path in parts {
                        meshes.insert(path);
                    }
                }
                if let Some(parts) = crate::character_catalog::part_assets(Some(&template)) {
                    for path in parts {
                        live.streamer.pin_character_part(&path);
                        requested.entry(path).or_default().extend(poses.iter().copied());
                    }
                }
            }
            meshes.extend(equipment);
            live.streamer.set_character_meshes(meshes);
            live.streamer.set_character_poses(requested);
        }
        let Some(live) = self.live.clone() else { return };
        let route = if self.lobby.is_none() {
            self.game.as_ref().filter(|game| matches!(game.you.phase, crate::player::Phase::Warmup | crate::player::Phase::Bus))
                .map(|game| (game.solo.bus.from, game.solo.bus.to))
                .or_else(|| self.online.as_ref().filter(|online| matches!(online.you.phase, crate::player::Phase::Warmup | crate::player::Phase::Bus))
                    .and_then(|online| online.feed.bus.as_ref()).map(|bus| (bus.from, bus.to)))
        } else { None };
        let prefetch: Vec<_> = route.into_iter().flat_map(|(from, to)| [0.25, 0.5, 0.75].map(|fraction| {
            let x = from[0] + (to[0] - from[0]) * fraction;
            let y = from[1] + (to[1] - from[1]) * fraction;
            [x, y, self.map.height_at(x, y).unwrap_or(self.map.sea_level())]
        })).collect();
        live.borrow_mut().streamer.set_prefetch(&prefetch);
        let r = &mut self.renderer;
        let now = world::now();
        if interval_due(&mut self.last_pump_at, now, PUMP_INTERVAL_MS) {
            world::pump(&live, self.camera.position, r.terrain_bytes());
        }
        let aspect = r.config.width as f32 / r.config.height.max(1) as f32;
        let view_changed = self.last_world_camera.is_none_or(|previous| {
            let moved = (0..3).map(|axis| (self.camera.position[axis] - previous.position[axis]).powi(2)).sum::<f32>() > 64.0 * 64.0;
            let (before, after) = (previous.forward(), self.camera.forward());
            let turned = (0..3).map(|axis| before[axis] * after[axis]).sum::<f32>() < 1.0_f32.to_radians().cos();
            moved || turned || (previous.fov_y - self.camera.fov_y).abs() > 0.01 || (self.last_world_aspect - aspect).abs() > 0.0001
        });
        if view_changed {
            let mut state = live.borrow_mut();
            state.streamer.prepare_view(self.camera.position);
            let jobs = state.streamer.take_jobs();
            state.jobs.extend(jobs);
        }
        let applied = r.layer.apply(&r.device, &r.queue, &mut live.borrow_mut().jobs, UPLOAD_BYTES_PER_FRAME);
        if applied > 0 || view_changed || interval_due(&mut self.last_rebuild_at, now, REBUILD_INTERVAL_MS) {
            self.last_rebuild_at = Some(now);
            self.last_world_camera = Some(self.camera);
            self.last_world_aspect = aspect;
            let list = live.borrow().streamer.draw_list_view(&self.camera, aspect);
            r.layer.set_world(&r.device, &r.queue, &list.instances, list.draws);
            r.triangles = list.triangles;
            if r.shadows_enabled && !r.store_backdrop && r.locker_preview.is_none() {
                let shadows = live.borrow().streamer.shadow_list(self.camera.position);
                r.layer.set_shadow_world(&r.device, &r.queue, &shadows.instances, shadows.draws);
            }
        }
    }

    /// Trades messages with the match server: into the online match, or into the viewer's picture of it.
    fn step_link(&mut self) {
        let Some(link) = self.link.as_ref() else { return };
        let now = link::seconds();
        if let Some(online) = self.online.as_mut() {
            for message in link.take() {
                online.receive(message, now);
            }
            for message in online.take_outbox() {
                link.send(&message);
            }
            return;
        }
        for message in link.take() {
            self.watch.apply(message, now);
        }
        if self.watch.you.is_some() && now - self.last_view_move >= bridge::MOVE_INTERVAL {
            self.last_view_move = now;
            let c = &self.camera;
            link.send(&bridge::ClientMessage::Move { seq: self.frames as u32, pos: c.position, yaw: c.yaw, pitch: c.pitch, pose: 0 });
        }
        let actors = self.watch.snapshots.sample(now);
        let live = self.live.clone();
        let lengths = live.as_ref().map(|l| l.borrow().streamer.characters.lengths.clone()).unwrap_or_default();
        let (instances, draws) = bridge::prop_scene_with_attachments(
            &actors, &self.watch.items, self.watch.you, None,
            &|p, first, n| live.as_ref().and_then(|l| l.borrow().streamer.preview_prop_draws(p, first, n)),
            now as f32, &lengths,
            &|actor, pose, frame, left| live.as_ref().and_then(|l| l.borrow().streamer.characters.attachment_offset(actor.outfit.as_deref(), pose, frame, left)),
        );
        self.visible_actors = actors.iter().filter(|a| a.alive && Some(a.id) != self.watch.you).count();
        let storm = self.watch.storm.filter(|s| s.radius > 0.0);
        self.draw_match(&instances, draws, storm);
    }

    fn stats(&self) -> String {
        let cam = &self.camera;
        let ms = |t: Option<f64>| t.map(|t| format!("{t:.0}")).unwrap_or_else(|| "null".into());
        let world = self.live.as_ref().map(|l| world::stats_json(&l.borrow(), &self.renderer.layer, self.renderer.triangles)).unwrap_or_else(|| "null".into());
        format!(
            "{{\"backend\":\"{}\",\"adapter\":{},\"step_cpu_ms\":{:.2},\"submit_cpu_ms\":{:.2},\"first_frame_ms\":{},\"fps\":{:.1},\"frames\":{},\"render_visible\":{},\"presented_frames\":{},\"camera\":[{:.0},{:.0},{:.0},{:.1},{:.1}],\"terrain_bytes\":{},\"world\":{}}}",
            self.renderer.backend,
            serde_json::to_string(&self.renderer.adapter_name).unwrap_or_else(|_| "null".into()),
            self.step_cpu_ms,
            self.submit_cpu_ms,
            ms(self.renderer.first_frame_at),
            self.fps,
            self.frames,
            self.render_visible,
            self.presented_frames,
            cam.position[0],
            cam.position[1],
            cam.position[2],
            cam.yaw,
            cam.pitch,
            self.renderer.terrain_bytes(),
            world
        )
    }

    /// The page's debug line (the native build has its own overlay).
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    fn hud(&self) -> String {
        let cam = &self.camera;
        let mut text = format!(
            "{}  x {:.0}  y {:.0}  z {:.0}  yaw {:.0}  pitch {:.0}  {:.0} fps",
            self.renderer.backend, cam.position[0], cam.position[1], cam.position[2], cam.yaw, cam.pitch, self.fps
        );
        if let Some(live) = &self.live {
            let l = live.borrow();
            let c = l.streamer.counts();
            let fetched = crate::remote::fetched(&l.source);
            text.push_str(&format!(
                "  |  meshes {}/{}  textures {}/{}  {:.0} MB fetched  {:.0}/{:.0} MB used  {:.1}M tris",
                c[0],
                c[1],
                c[2],
                c[3],
                fetched.bytes as f64 / MIB,
                l.streamer.memory().total() as f64 / MIB,
                l.streamer.config.budget as f64 / MIB,
                self.renderer.triangles as f64 / 1e6
            ));
        }
        if self.link.is_some() {
            let left = self.online.as_ref().map(|o| o.feed.players_left).unwrap_or(self.watch.players_left);
            text.push_str(&format!("  |  match: {} in view, {} left", self.visible_actors, left));
        }
        text
    }
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub struct TerrainView {
    app: Rc<RefCell<App>>,
    controls: Rc<RefCell<Controls>>,
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
impl TerrainView {
    pub fn set_ground_texture(&self, rgba: &[u8], width: u32, height: u32) -> Result<(), Fail> {
        self.set_ground_layer(0, rgba, width, height)
    }
    pub fn set_ground_layer(&self, layer: u32, rgba: &[u8], width: u32, height: u32) -> Result<(), Fail> {
        self.app.borrow_mut().renderer.set_ground_layer(layer, rgba, width, height).map_err(js_error)
    }
    pub fn set_terrain_paint(&self, bytes: &[u8]) -> Result<(), Fail> {
        self.app.borrow_mut().renderer.set_terrain_paint(bytes).map_err(js_error)
    }

    pub fn set_landscape_surface(&self, layer: u32, rgba: &[u8], width: u32, height: u32, side: u32) -> Result<(), Fail> {
        self.app.borrow_mut().renderer.set_landscape_surface(layer, rgba, width, height, side).map_err(js_error)
    }

    pub fn set_overlay(&self, rgba: &[u8], width: u32, height: u32, x0: f32, y0: f32, size: f32) -> Result<(), Fail> {
        self.app.borrow_mut().renderer.set_overlay(rgba, width, height, [x0, y0, size]).map_err(js_error)
    }

    pub fn stream(&self, source: &PakSource, budget_mb: f64, radius: f32) -> Result<(), Fail> {
        if !(budget_mb >= 64.0) || !(radius >= 1_000.0) {
            return Err(js_error("the budget must be at least 64 MB and the radius at least 1000 units"));
        }
        let non_athena = self.app.borrow().release_build != "1.8.1";
        let config = Config { budget: (budget_mb * MIB) as u64, radius };
        let mut live = Live::new(source.state.clone(), config, world::now());
        if non_athena {
            live.streamer.set_map_levels(&[]);
        }
        live.streamer.set_lobby_only(true);
        live.streamer.set_texture_limit(self.app.borrow().renderer.device.limits().max_texture_dimension_2d);
        live.streamer.set_block_compression(self.app.borrow().renderer.device.features().contains(wgpu::Features::TEXTURE_COMPRESSION_BC));
        let live = Rc::new(RefCell::new(live));
        if !non_athena {
            live.borrow_mut().streamer.add_map_level(crate::lobby::LEVEL, crate::lobby::level_place());
        }
        for path in [bridge::BODY, bridge::HEAD, crate::lobby::PAD, crate::lobby::PAD_LIGHT] {
            live.borrow_mut().streamer.pin(path);
        }
        self.app.borrow_mut().live = Some(live);
        Ok(())
    }

    pub fn set_match_rules(&self, release: &str, zero_build: bool, actors_json: Option<String>) {
        let mut app = self.app.borrow_mut();
        app.release_build = if app.buildfight || release.trim() == "28.01" {
            "28.01".into()
        } else if matches!(release.trim(), "12.00" | "12.0.0" | "ch2s2") {
            "12.00".into()
        } else {
            "1.8.1".into()
        };
        let ch5 = app.release_build == "28.01";
        let non_athena = app.release_build != "1.8.1";
        let zb = zero_build && ch5 && !app.buildfight;
        app.zero_build = zb;
        if non_athena && !app.buildfight && !app.helios_scenery_installed {
            if let Some(live) = app.live.clone() {
                live.borrow_mut().streamer.install_helios_scenery(&app.map, actors_json.as_deref());
                app.helios_scenery_installed = true;
            }
        }
        if let Some(game) = app.game.as_mut() {
            game.set_rules(ch5, zb);
        }
        if let Some(online) = app.online.as_mut() {
            online.set_rules(ch5, zb);
        }
    }

    pub fn prepare_match_assets(&self) {
        let app = self.app.borrow();
        let Some(live) = &app.live else { return };
        let center = app.map.center();
        let non_athena = app.release_build != "1.8.1";
        let mut live = live.borrow_mut();
        if non_athena {
            live.streamer.set_map_levels(&[]);
        }
        live.streamer.set_lobby_only(false);
        for path in bridge::PROPS {
            live.streamer.pin(path);
        }
        for path in crate::build::all_meshes() {
            live.streamer.pin(&path);
        }
        live.streamer.install_backdrop(center);
    }

    /// Debugging: the placed meshes around the camera, as JSON `[[path, radius, origin, scale], ...]`.
    pub fn around_camera(&self, limit: usize) -> String {
        let app = self.app.borrow();
        let Some(live) = app.live.as_ref() else { return "[]".into() };
        let found = live.borrow().streamer.around(app.camera.position, limit);
        serde_json::to_string(&found).unwrap_or_default()
    }

    /// Debugging: every streamed mesh whose path holds `filter`, with its load state and each section's texture.
    pub fn mesh_report(&self, filter: &str) -> Vec<String> {
        let app = self.app.borrow();
        app.live.as_ref().map(|l| l.borrow().streamer.mesh_report(filter)).unwrap_or_default()
    }

    pub fn flight_art_ready(&self) -> bool {
        let app = self.app.borrow();
        let Some(player) = app.game.as_ref().map(|game| &game.you).or_else(|| app.online.as_ref().map(|online| &online.you)) else { return false };
        let mut actor = player.actor(crate::protocol::ActorKind::Player);
        actor.pose = crate::characters::GLIDE;
        let glide = crate::characters::actor_pose(&actor);
        let parts = crate::character_catalog::part_assets(app.outfit.as_deref());
        let mut keys = Vec::new();
        for pose in [crate::characters::DIVE, glide] {
            if let Some(parts) = &parts {
                keys.extend(parts.iter().map(|path| crate::characters::skin_key(pose, 0, path)));
            } else {
                keys.extend(["body", "head"].map(|part| crate::characters::key(pose, 0, part)));
            }
        }
        let glider = app.glider.as_deref().and_then(|template| crate::custom_cosmetics::equipment(template, true)).unwrap_or_else(|| crate::bridge::GLIDER.into());
        keys.push(crate::characters::glider_key(0, &glider));
        keys.extend(crate::bridge::BUS.iter().map(|path| (*path).to_string()));
        let Some(live) = &app.live else { return false };
        let live = live.borrow();
        keys.iter().all(|key| live.streamer.mesh_art_ready(key))
    }

    pub fn stats(&self) -> String {
        self.app.borrow().stats()
    }

    pub fn install_world_bundle(&self, bytes: &[u8]) -> Result<u32, Fail> {
        let bundle = crate::startup181::Bundle::decode(bytes).map_err(js_error)?;
        let count = bundle.packages.len() as u32;
        let app = self.app.borrow();
        let live = app.live.as_ref().ok_or_else(|| js_error("The original game files are not open."))?;
        let mut live = live.borrow_mut();
        live.streamer.prepare_world_variants(&bundle.packages).map_err(js_error)?;
        live.streamer.prepare_world_packages(bundle.packages.iter().map(|(path, _)| path.clone()));
        crate::remote::install_world_packages(&live.source, bundle.packages);
        live.streamer.prepare_world_textures(bundle.textures);
        Ok(count)
    }

    #[cfg(all(not(target_arch = "wasm32"), feature = "native"))]
    pub fn install_chapter5_recruit(&self, body: crate::portable::Model, head: crate::portable::Model) -> Result<(), Fail> {
        let app = self.app.borrow();
        let live = app.live.as_ref().filter(|_| app.release_build == "28.01")
            .ok_or_else(|| js_error("Open the Chapter 5 match source first."))?;
        live.borrow_mut().streamer.install_chapter5_recruit(body, head);
        Ok(())
    }

    #[cfg(all(target_arch = "wasm32", feature = "winterfest"))]
    pub fn install_chapter5_wood_material(&self, width: u32, height: u32, diffuse: Vec<u8>, normal: Vec<u8>) -> Result<(), JsValue> {
        if !(1..=2048).contains(&width) || !(1..=2048).contains(&height) {
            return Err(JsValue::from_str("The original build textures exceed the texture limit."));
        }
        let expected = (width * height * 4) as usize;
        if diffuse.len() != expected || normal.len() != expected {
            return Err(JsValue::from_str("The original build texture dimensions do not match their pixels."));
        }
        let app = self.app.borrow();
        let live = app.live.as_ref().filter(|_| app.release_build == "28.01").ok_or_else(|| JsValue::from_str("Open the Chapter 5 match source first."))?;
        live.borrow_mut().streamer.install_chapter5_wood_material(width, height, diffuse, normal);
        Ok(())
    }

    #[cfg(all(target_arch = "wasm32", feature = "winterfest"))]
    pub fn install_chapter5_build_mesh(&self, path: &str, bytes: &[u8], sha256: &str) -> Result<(), JsValue> {
        let app = self.app.borrow();
        let live = app.live.as_ref().filter(|_| app.release_build == "28.01").ok_or_else(|| JsValue::from_str("Open the Chapter 5 match source first."))?;
        if !path.starts_with("/game/packages/pbw/wood/l1/") || !crate::build::all_meshes().iter().any(|entry| entry == path) || bytes.len() > 1024 * 1024 {
            return Err(JsValue::from_str("This original Chapter 5 wood mesh is unsupported."));
        }
        let material = "/Game/Packages/PBW/Wood/Materials/Wood_lvl1_Static".to_owned();
        let mesh = crate::winterfest_mesh::read_glb(bytes, sha256, &[material]).map_err(|error| JsValue::from_str(&error))?;
        live.borrow_mut().streamer.install_chapter5_build_mesh(path, mesh.geometry);
        Ok(())
    }

    pub fn world_art_state(&self) -> String {
        let app = self.app.borrow();
        let Some(live) = &app.live else { return "null".into() };
        let live = live.borrow();
        let draws = live.streamer.draw_list_view(&app.camera, app.renderer.config.width as f32 / app.renderer.config.height.max(1) as f32);
        serde_json::json!({
            "ready_sections": draws.draws.len(),
            "textured_sections": draws.draws.iter().filter(|draw| draw.texture.is_some()).count(),
            "pending_materials": draws.pending_materials,
            "pending_assets": draws.pending_assets,
            "pending_uploads": app.renderer.layer.pending_draw_uploads(&draws.draws),
            "queued_jobs": live.jobs.len(),
            "in_flight": live.in_flight,
        }).to_string()
    }

    pub fn backend(&self) -> String {
        self.app.borrow().renderer.backend.to_string()
    }

    pub fn set_camera(&self, x: f32, y: f32, z: f32, yaw: f32, pitch: f32) {
        let mut app = self.app.borrow_mut();
        app.camera.position = [x, y, z];
        app.camera.yaw = yaw;
        app.camera.pitch = pitch.clamp(-89.0, 89.0);
    }

    pub fn set_preview_camera(&self, x: f32, y: f32, z: f32, yaw: f32, pitch: f32, fov: f32) -> bool {
        if ![x, y, z, yaw, pitch, fov].iter().all(|value| value.is_finite()) || [x, y, z].iter().any(|value| value.abs() > 10_000_000.0) { return false }
        let mut app = self.app.borrow_mut();
        if app.lobby.is_none() || app.game.is_some() || app.online.is_some() { return false }
        let mut camera = app.camera;
        camera.position = [x, y, z];
        camera.yaw = yaw.rem_euclid(360.0);
        camera.pitch = pitch.clamp(-89.0, 89.0);
        camera.fov_y = fov.clamp(15.0, 100.0);
        camera.near = 2.0;
        app.preview_camera = Some(camera);
        true
    }

    pub fn clear_preview_camera(&self) {
        self.app.borrow_mut().preview_camera = None;
    }

    pub fn ground(&self, x: f32, y: f32) -> f32 {
        self.app.borrow().map.ground_at(x, y).unwrap_or(f32::NAN)
    }

    pub fn set_lift(&self, v: f32) {
        self.controls.borrow_mut().lift = if v.is_finite() { v.clamp(-1.0, 1.0) } else { 0.0 };
    }

    pub fn set_stick(&self, x: f32, y: f32) {
        let clamp = |v: f32| if v.is_finite() { v.clamp(-1.0, 1.0) } else { 0.0 };
        self.controls.borrow_mut().stick = (clamp(x), clamp(y));
    }

    pub fn look(&self, dx: f32, dy: f32) {
        if dx.is_finite() && dy.is_finite() {
            let mut c = self.controls.borrow_mut();
            c.look.0 += dx;
            c.look.1 += dy;
        }
    }

    pub fn connect_bridge(&self, url: &str, token: &str, name: &str) -> Result<(), Fail> {
        let release_build = self.app.borrow().release_build.clone();
        let link = Link::connect(url, token, name, &release_build, crate::protocol::MatchMode::Solo, false, false)?;
        let mut app = self.app.borrow_mut();
        if let Some(old) = app.link.take() {
            old.close();
        }
        add_match_meshes(&mut app.renderer);
        app.link = Some(link);
        app.watch = bridge::Match::default();
        Ok(())
    }

    /// Joins the shared online match at `url` as `name`, signed in with `token`.
    pub fn start_online(&self, url: &str, token: &str, name: &str, mode: &str, fill: bool) -> Result<(), Fail> {
        let mode = match mode {
            "duo" => crate::protocol::MatchMode::Duo,
            "trio" => crate::protocol::MatchMode::Trio,
            "squad" => crate::protocol::MatchMode::Squad,
            _ => crate::protocol::MatchMode::Solo,
        };
        let (release_build, zero_build) = {
            let app = self.app.borrow();
            (app.release_build.clone(), app.zero_build)
        };
        let link = Link::connect(url, token, name, &release_build, mode, fill, zero_build)?;
        self.prepare_match_assets();
        let name: String = name.chars().filter(|c| !c.is_control()).take(24).collect();
        let mut app = self.app.borrow_mut();
        if let Some(old) = app.link.take() {
            old.close();
        }
        app.game = None;
        add_match_meshes(&mut app.renderer);
        let mut online = Online::new(app.map.clone(), if name.trim().is_empty() { "Player" } else { &name });
        online.set_rules(release_build == "28.01", zero_build);
        online.you.outfit = app.outfit.clone();
        online.you.pickaxe = app.pickaxe.clone();
        online.you.glider = app.glider.clone();
        online.set_solid(app.live.as_ref().map(|l| l.borrow().streamer.collision()));
        app.online = Some(online);
        app.link = Some(link);
        app.paused = false;
        self.controls.borrow_mut().release_all();
        Ok(())
    }

    /// `{"state": connecting|open|closed, "reason", "welcomed", "waiting", "error"}`, or null outside an online match.
    pub fn online_status(&self) -> String {
        let app = self.app.borrow();
        let (Some(link), Some(online)) = (app.link.as_ref(), app.online.as_ref()) else { return "null".into() };
        let (state, reason) = link.status();
        serde_json::json!({ "state": state, "reason": reason, "welcomed": online.welcomed(), "you": online.feed.you, "match": online.feed.match_id, "mode": online.feed.mode, "team": online.feed.team, "waiting": online.waiting(), "error": online.feed.error, "url": link.url() }).to_string()
    }

    pub fn leave_online(&self) {
        let mut app = self.app.borrow_mut();
        if app.online.take().is_none() {
            return;
        }
        if let Some(link) = app.link.take() {
            link.close();
        }
        app.paused = false;
        let r = &mut app.renderer;
        r.layer.set_actors(&r.device, &r.queue, &[], Vec::new());
        r.layer.set_translucent(&r.device, &r.queue, &[], Vec::new());
        r.storm = [0.0; 4];
    }

    pub fn supports_outfit(&self, template: &str) -> bool {
        crate::character_catalog::mesh_parts(Some(template)).is_some() && crate::character_catalog::part_assets(Some(template)).is_some()
    }

    pub fn supports_custom_cosmetic(&self, slot: &str, template: &str) -> bool {
        match slot {
            "outfit" => crate::custom_cosmetics::outfit(template).is_some(),
            "pickaxe" => crate::custom_cosmetics::equipment(template, false).is_some(),
            "glider" => crate::custom_cosmetics::equipment(template, true).is_some(),
            _ => false,
        }
    }

    pub fn set_loadout(&self, outfit: &str, pickaxe: &str, glider: &str) {
        let clean = |value: &str| {
            let value: String = value.chars().filter(|c| !c.is_control()).take(160).collect();
            (!value.is_empty()).then_some(value)
        };
        let mut app = self.app.borrow_mut();
        app.outfit = clean(outfit);
        app.pickaxe = clean(pickaxe);
        app.glider = clean(glider);
        let (outfit, pickaxe, glider) = (app.outfit.clone(), app.pickaxe.clone(), app.glider.clone());
        if let Some(game) = app.game.as_mut() {
            game.you.outfit = outfit.clone();
            game.you.pickaxe = pickaxe.clone();
            game.you.glider = glider.clone();
        }
        if let Some(online) = app.online.as_mut() {
            online.you.outfit = outfit;
            online.you.pickaxe = pickaxe;
            online.you.glider = glider;
        }
    }

    pub fn start_solo(&self, actors_json: Option<String>, seed: f64, bots: u32, storm_speed: f32, name: &str) -> Result<(), Fail> {
        if !seed.is_finite() || !storm_speed.is_finite() {
            return Err(js_error("the seed and storm speed must be numbers"));
        }
        let buildfight = self.app.borrow().buildfight;
        let settings = Settings { bots: if buildfight { 1 } else { bots.clamp(0, 99) }, seed: seed.abs() as u64, storm_speed: storm_speed.clamp(0.1, 20.0) };
        self.prepare_match_assets();
        let name: String = name.chars().filter(|c| !c.is_control()).take(24).collect();
        let mut app = self.app.borrow_mut();
        let ch5 = app.release_build == "28.01";
        let non_athena = app.release_build != "1.8.1";
        let zero_build = app.zero_build;
        if non_athena && !buildfight && !app.helios_scenery_installed {
            let map = app.map.clone();
            if let Some(live) = &app.live {
                live.borrow_mut().streamer.install_helios_scenery(&map, actors_json.as_deref());
                app.helios_scenery_installed = true;
            }
        }
        let mut game = Game::new(app.map.clone(), if buildfight { None } else { actors_json.as_deref() }, settings, if name.trim().is_empty() { "Player" } else { &name });
        game.set_rules(ch5, zero_build);
        app.bot_policy_generation = app.bot_policy_generation.wrapping_add(1);
        game.you.outfit = app.outfit.clone();
        game.you.pickaxe = app.pickaxe.clone();
        game.you.glider = app.glider.clone();
        game.solo.terrain.solid = app.live.as_ref().map(|l| l.borrow().streamer.collision());
        if let Some(world) = &game.solo.terrain.solid {
            let mut world = world.borrow_mut();
            world.reset_props();
            world.set_dynamic_containers(true);
        }
        if buildfight {
            game.begin_buildfight().map_err(js_error)?;
        }
        add_match_meshes(&mut app.renderer);
        app.game = Some(game);
        app.paused = false;
        self.controls.borrow_mut().release_all();
        Ok(())
    }

    pub fn begin_creative_practice(&self) -> Result<(), Fail> {
        let mut app = self.app.borrow_mut();
        if app.release_build != "28.01" || app.online.is_some() || app.zero_build {
            return Err(js_error("Creative Practice requires a local Chapter 5 building session."));
        }
        let game = app.game.as_mut().ok_or_else(|| js_error("Start a local session first."))?;
        if game.solo.settings.bots != 0 {
            return Err(js_error("Creative Practice requires a session without bots."));
        }
        game.begin_creative_practice();
        Ok(())
    }

    pub fn toggle_practice_flight(&self) -> bool {
        let mut app = self.app.borrow_mut();
        if app.online.is_some() || app.paused {
            return false;
        }
        app.game.as_mut().is_some_and(Game::toggle_practice_flight)
    }

    pub fn set_solo_bot_difficulty(&self, difficulty: &str) -> Result<(), Fail> {
        let mut app = self.app.borrow_mut();
        let game = app.game.as_mut().ok_or_else(|| js_error("Start a local match before choosing bot difficulty."))?;
        game.solo.set_bot_difficulty(difficulty).map_err(js_error)
    }

    pub fn bot_policy_model(&self) -> String {
        crate::bot_policy::ENCODED.into()
    }

    pub fn bot_policy_batch(&self) -> String {
        let app = self.app.borrow();
        let Some(game) = &app.game else { return "null".into() };
        serde_json::json!({ "generation": app.bot_policy_generation, "tick": game.solo.policy_tick(), "requests": game.solo.bot_policy.requests, "enabled": game.solo.bot_policy.enabled, "applied": game.solo.bot_policy.applied }).to_string()
    }

    pub fn enable_bot_policy(&self, generation: u32, enabled: bool) -> bool {
        let mut app = self.app.borrow_mut();
        if app.bot_policy_generation != generation { return false }
        let Some(game) = app.game.as_mut() else { return false };
        game.solo.bot_policy.enabled = enabled;
        true
    }

    pub fn apply_bot_policy(&self, generation: u32, tick: f64, actions: &str) -> bool {
        if !tick.is_finite() || tick < 0.0 || tick.fract() != 0.0 || tick > 9_007_199_254_740_991.0 || actions.len() > 4096 { return false }
        let Ok(actions) = serde_json::from_str::<Vec<[u32; 2]>>(actions) else { return false };
        let mut app = self.app.borrow_mut();
        if app.bot_policy_generation != generation { return false }
        let Some(game) = app.game.as_mut() else { return false };
        let now = game.solo.policy_tick();
        game.solo.bot_policy.apply(tick as u64, now, &actions)
    }

    pub fn leave_solo(&self) {
        let mut app = self.app.borrow_mut();
        app.game = None;
        app.paused = false;
        let r = &mut app.renderer;
        r.layer.set_actors(&r.device, &r.queue, &[], Vec::new());
        r.layer.set_translucent(&r.device, &r.queue, &[], Vec::new());
        r.storm = [0.0; 4];
    }

    /// An admin panel command: offline it runs at once (see `Game::admin`), online it goes to the server, which answers
    /// with the new switches (shown in the HUD). `{"ok":..,"message":..}`.
    pub fn admin(&self, command: &str) -> String {
        let mut app = self.app.borrow_mut();
        if let Some(online) = app.online.as_mut() {
            online.admin(command);
            return serde_json::json!({ "ok": true, "message": "Sent to the match server" }).to_string();
        }
        let result = match app.game.as_mut() {
            Some(game) => game.admin(command),
            None => Err("not in a match".to_string()),
        };
        match result {
            Ok(m) => serde_json::json!({ "ok": true, "message": m }),
            Err(m) => serde_json::json!({ "ok": false, "message": m }),
        }
        .to_string()
    }

    pub fn inventory_action(&self, from: u32, to: u32) -> bool {
        let mut app = self.app.borrow_mut();
        let destination = (to != 0).then_some(to);
        if let Some(online) = app.online.as_mut() { return online.inventory_action(from, destination) }
        app.game.as_mut().is_some_and(|game| game.inventory_action(from as usize, destination.map(|slot| slot as usize)))
    }

    pub fn hud_state(&self) -> String {
        let app = self.app.borrow();
        if let Some(online) = app.online.as_ref() {
            return online.hud_json();
        }
        app.game.as_ref().map(|g| g.hud_json()).unwrap_or_else(|| "null".into())
    }

    pub fn emote_elapsed(&self) -> Option<f32> {
        let app = self.app.borrow();
        if let Some(time) = app.lobby {
            return app.lobby_emote_started_at.map(|start| (time - start).max(0.0));
        }
        if let Some(online) = &app.online { return online.emote_elapsed() }
        app.game.as_ref().and_then(|game| game.you.emote_started_at.map(|start| (game.solo.time - start).max(0.0)))
    }

    pub fn debug_state(&self) -> String {
        let app = self.app.borrow();
        if let Some(online) = app.online.as_ref() {
            return online.debug_json();
        }
        app.game.as_ref().map(|g| g.debug_json()).unwrap_or_else(|| "null".into())
    }

    pub fn lobby_anchors(&self) -> String {
        let app = self.app.borrow();
        let size = &app.renderer.config;
        let aspect = size.width as f32 / size.height.max(1) as f32;
        let camera = crate::lobby::framed_camera(aspect, app.renderer.lobby_safe_area);
        serde_json::to_string(&crate::lobby::party_anchors_with_camera(aspect, camera)).unwrap_or_else(|_| "[]".into())
    }

    pub fn set_lobby_safe_area(&self, top: f32, bottom: f32) -> bool {
        let Some(bounds) = crate::lobby::safe_area(top, bottom) else { return false };
        self.app.borrow_mut().renderer.lobby_safe_area = bounds;
        true
    }

    pub fn lobby_sequence_state(&self) -> String {
        let app = self.app.borrow();
        let time = app.lobby.unwrap_or(0.0);
        let Some(live) = &app.live else { return "{}".into() };
        let live = live.borrow();
        let states = live.streamer.lobby_sequence.states(time);
        let ready: Vec<_> = states.iter().filter(|state| state.visible && live.streamer.preview_prop_draws(&format!("lobby-sequence/{}", state.actor.to_ascii_lowercase()), 0, 1).is_some())
            .map(|state| state.actor.clone()).collect();
        serde_json::json!({ "time": time, "actors": states, "ready": ready }).to_string()
    }

    pub fn set_lobby_hovered(&self, slot: i32) {
        let mut app = self.app.borrow_mut();
        let renderer = &mut app.renderer;
        renderer.lobby_hovered = if renderer.lobby && !renderer.store_backdrop && renderer.locker_preview.is_none() && (0..4).contains(&slot) { slot } else { -1 };
    }

    pub fn lobby_lighting_state(&self) -> String {
        let app = self.app.borrow();
        serde_json::json!({ "hovered": app.renderer.lobby_hovered, "occupied": app.renderer.lobby_occupied }).to_string()
    }

    /// Shows the lobby room (true) or goes back to the island view (false).
    pub fn set_lobby(&self, on: bool) {
        let mut app = self.app.borrow_mut();
        if !on { app.renderer.locker_preview = None; }
        app.renderer.lobby_hovered = -1;
        app.preview_camera = None;
        app.lobby_emote_started_at = None;
        app.lobby = if on { Some(app.lobby.unwrap_or(0.0)) } else { None };
        if !on { app.lobby_store = false; }
        app.renderer.lobby = on;
        if on && app.game.is_none() && app.online.is_none() {
            if let Some(live) = &app.live { live.borrow_mut().streamer.set_lobby_only(true); }
        }
        if !on {
            let r = &mut app.renderer;
            r.layer.set_actors(&r.device, &r.queue, &[], Vec::new());
        }
    }

    pub fn set_lobby_store(&self, on: bool) {
        let mut app = self.app.borrow_mut();
        if on { app.renderer.locker_preview = None; }
        if app.lobby_store == on { return }
        app.lobby_store = on;
        if on {
            if let Some(live) = &app.live {
                live.borrow_mut().streamer.add_map_level(crate::lobby::STORE_LEVEL, crate::lobby::level_place());
            }
        }
        app.last_pump_at = None;
        app.last_rebuild_at = None;
    }

    pub fn set_locker_preview(&self, left: f32, top: f32, width: f32, height: f32) -> bool {
        let mut app = self.app.borrow_mut();
        if [left, top, width, height] == [0.0; 4] {
            app.renderer.locker_preview = None;
            return true;
        }
        if app.lobby.is_none() { return false; }
        let Some(rect) = crate::lobby::preview_viewport([left, top, width, height]) else { return false; };
        app.renderer.locker_preview = Some(rect);
        app.preview_camera = None;
        app.lobby_store = false;
        true
    }

    pub fn set_locker_preview_outfit(&self, outfit: Option<String>) {
        let mut app = self.app.borrow_mut();
        if app.locker_outfit != outfit {
            app.locker_outfit = outfit;
            app.renderer.locker_draws = 0;
        }
    }

    pub fn locker_preview_state(&self) -> String {
        let app = self.app.borrow();
        serde_json::json!({"viewport": app.renderer.locker_preview, "outfit": app.preview_outfit(), "draws": if app.renderer.locker_preview.is_some() && app.renderer.layer.actors_ready() { app.renderer.locker_draws } else { 0 }}).to_string()
    }

    pub fn pause(&self, on: bool) {
        self.app.borrow_mut().paused = on;
        self.controls.borrow_mut().release_all();
    }

    pub fn set_render_visible(&self, on: bool) {
        self.app.borrow_mut().render_visible = on;
    }

    pub fn text_input(&self, on: bool) {
        let mut controls = self.controls.borrow_mut();
        controls.release_all();
        controls.typing = on;
    }

    pub fn emote(&self, command: &str) -> bool {
        if !matches!(command, "dance" | "pony" | "hoppindih" | "stop") {
            return false;
        }
        let pose = match command {
            "pony" => crate::protocol::PONY_POSE,
            "hoppindih" => crate::protocol::HOPPINDIH_POSE,
            _ => crate::protocol::DANCE_POSE,
        };
        let mut app = self.app.borrow_mut();
        if let Some(now) = app.lobby {
            if command != "stop" && app.lobby_emote_started_at.is_some() { return false }
            app.lobby_emote_pose = pose;
            app.lobby_emote_started_at = (command != "stop").then_some(now);
            return true;
        }
        if let Some(online) = app.online.as_mut() {
            return if command == "stop" { online.emote(false) } else { online.play_emote(pose) };
        }
        let Some(game) = app.game.as_mut() else { return false };
        if command == "stop" {
            game.you.emote_started_at = None;
            true
        } else {
            game.you.start_emote(game.solo.time, pose)
        }
    }

    pub fn emote_name(&self) -> String {
        let app = self.app.borrow();
        let pose = if app.lobby.is_some() { app.lobby_emote_pose }
            else if let Some(online) = &app.online { online.you.emote_pose }
            else { app.game.as_ref().map_or(crate::protocol::DANCE_POSE, |game| game.you.emote_pose) };
        match pose { crate::protocol::PONY_POSE => "pony".into(), crate::protocol::HOPPINDIH_POSE => "hoppindih".into(), _ => "dance".into() }
    }

    pub fn set_lobby_party(&self, json: &str) -> Result<(), Fail> {
        let mut app = self.app.borrow_mut();
        let time = app.lobby.unwrap_or(0.0);
        app.lobby_party = crate::lobby::party_members(json, time).map_err(js_error)?;
        Ok(())
    }

    pub fn set_sensitivity(&self, scale: f32) {
        if scale.is_finite() {
            self.app.borrow_mut().sensitivity = scale.clamp(0.05, 5.0);
        }
    }

    pub fn set_invert_y(&self, on: bool) {
        self.app.borrow_mut().invert_y = on;
    }

    pub fn set_fov(&self, degrees: f32) {
        if degrees.is_finite() {
            self.app.borrow_mut().fov = degrees.clamp(50.0, 110.0);
        }
    }

    pub fn set_render_scale(&self, scale: f32) {
        if scale.is_finite() {
            let mut app = self.app.borrow_mut();
            app.render_scale = scale.clamp(0.3, 1.0);
            app.renderer.shadows_enabled = scale >= 0.75;
        }
    }

    pub fn set_stream_budget(&self, budget_mb: f64) {
        if !budget_mb.is_finite() || !(64.0..=4096.0).contains(&budget_mb) {
            return;
        }
        if let Some(live) = &self.app.borrow().live {
            let budget = (budget_mb * MIB) as u64;
            let mut live = live.borrow_mut();
            live.streamer.set_budget(budget);
            crate::remote::set_cache_budget(&live.source, (budget / 8).min(192 << 20) as usize);
            crate::remote::set_texture_budget(&live.source, budget);
        }
    }

    pub fn set_view_distance(&self, radius: f32) {
        if !radius.is_finite() {
            return;
        }
        let app = self.app.borrow();
        if let Some(live) = &app.live {
            live.borrow_mut().streamer.config.radius = radius.clamp(10_000.0, 80_000.0);
        }
    }

    pub fn key(&self, code: &str, down: bool) {
        self.controls.borrow_mut().key(code, down);
    }

    pub fn set_fire(&self, on: bool) {
        self.controls.borrow_mut().set_fire(on);
    }

    pub fn cancel_fire(&self) {
        let mut controls = self.controls.borrow_mut();
        controls.fire = false;
        controls.fire_queued = false;
    }

    pub fn set_aim(&self, on: bool) {
        self.controls.borrow_mut().aim = on;
    }

    /// The controller this frame, as the Gamepad API gives it (`axes`, then each button's value 0..1).
    pub fn set_pad(&self, axes: Vec<f32>, buttons: Vec<f32>) {
        self.controls.borrow_mut().pad_input = Some((axes, buttons));
    }

    /// No controller (unplugged, or a menu has it): let go of everything it held.
    pub fn clear_pad(&self) {
        let mut c = self.controls.borrow_mut();
        c.pad.release();
        c.pad_input = None;
    }

    pub fn set_pad_settings(&self, sensitivity: f32, invert_y: bool, deadzone: f32) {
        let ok = |v: f32, d: f32| if v.is_finite() { v } else { d };
        self.controls.borrow_mut().pad_settings = PadSettings { sensitivity: ok(sensitivity, 1.0).clamp(0.1, 5.0), invert_y, deadzone: ok(deadzone, 0.15).clamp(0.0, 0.9) };
    }

    pub fn leave_bridge(&self) {
        if let Some(link) = self.app.borrow_mut().link.take() {
            link.close();
        }
    }

    pub fn bridge_status(&self) -> String {
        let app = self.app.borrow();
        let Some(link) = app.link.as_ref() else { return "null".into() };
        let (state, reason) = link.status();
        let w = &app.watch;
        serde_json::json!({ "url": link.url(), "state": state, "reason": reason, "you": w.you, "match": w.match_id, "messages": w.messages, "players_left": w.players_left, "visible_actors": app.visible_actors, "items": w.items.len(), "storm": w.storm, "feed": w.feed, "ended": w.ended, "error": w.error }).to_string()
    }

    pub fn set_storm(&self, x: f32, y: f32, radius: f32) {
        let on = radius.is_finite() && radius > 0.0;
        self.app.borrow_mut().renderer.storm = if on { [x, y, radius, 1.0] } else { [0.0; 4] };
    }
}

impl App {
    /// A fresh view of the island from above, nothing streamed yet.
    fn new(renderer: Renderer, map: HeightMap) -> App {
        let camera = Camera::overlooking(&map);
        App {
            renderer,
            map,
            camera,
            preview_camera: None,
            live: None,
            link: None,
            game: None,
            bot_policy_generation: 0,
            online: None,
            watch: bridge::Match::default(),
            last_view_move: 0.0,
            paused: false,
            render_visible: true,
            presented_frames: 0,
            sensitivity: 1.0,
            invert_y: false,
            fov: 70.0,
            render_scale: 1.0,
            visible_actors: 0,
            frames: 0,
            fps: 0.0,
            step_cpu_ms: 0.0,
            submit_cpu_ms: 0.0,
            last_pump_at: None,
            last_rebuild_at: None,
            last_world_camera: None,
            last_world_aspect: 0.0,
            lobby: None,
            lobby_store: false,
            lobby_emote_started_at: None,
            lobby_emote_pose: crate::protocol::DANCE_POSE,
            lobby_party: Vec::new(),
            outfit: None,
            locker_outfit: None,
            pickaxe: None,
            glider: None,
            release_build: "1.8.1".into(),
            zero_build: false,
            helios_scenery_installed: false,
            buildfight: false,
        }
    }
}

/// Polls a future that is already finished or finishes without waiting: wgpu's native requests do.
#[cfg(not(target_arch = "wasm32"))]
fn block_on<F: std::future::Future>(future: F) -> F::Output {
    use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};
    fn raw() -> RawWaker {
        RawWaker::new(std::ptr::null(), &VTABLE)
    }
    static VTABLE: RawWakerVTable = RawWakerVTable::new(|_| raw(), |_| {}, |_| {}, |_| {});
    let waker = unsafe { Waker::from_raw(raw()) };
    let mut context = Context::from_waker(&waker);
    let mut future = std::pin::pin!(future);
    loop {
        if let Poll::Ready(value) = future.as_mut().poll(&mut context) {
            return value;
        }
        std::thread::yield_now();
    }
}

/// The native build's start (Retrora for Xbox): DX12 into `target` (the app's swap chain panel), the
/// island from `heights` (heights-1.8.1.bin). The caller then streams, and calls [`TerrainView::frame`]
/// once per display refresh.
///
/// # Safety
/// `target` must stay valid for as long as the view lives.
#[cfg(not(target_arch = "wasm32"))]
pub unsafe fn start_native(target: wgpu::SurfaceTargetUnsafe, width: u32, height: u32, heights: &[u8]) -> Result<TerrainView, String> {
    let map = HeightMap::parse(heights).map_err(|e| format!("heights-1.8.1.bin: {e}"))?;
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    #[cfg(target_vendor = "apple")]
    let (backends, backend_name, no_adapter) = (wgpu::Backends::METAL, "metal", "no Metal graphics adapter");
    #[cfg(target_os = "android")]
    let (backends, backend_name, no_adapter) = (wgpu::Backends::VULKAN | wgpu::Backends::GL, "vulkan", "no Vulkan/GLES graphics adapter");
    #[cfg(not(any(target_vendor = "apple", target_os = "android")))]
    let (backends, backend_name, no_adapter) = (wgpu::Backends::DX12, "dx12", "no DirectX 12 graphics adapter");
    descriptor.backends = backends;
    let instance = wgpu::Instance::new(descriptor);
    let surface = unsafe { instance.create_surface_unsafe(target) }.map_err(|e| format!("the display surface could not be made: {e}"))?;
    let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: Some(&surface),
        force_fallback_adapter: false,
        apply_limit_buckets: false,
    }))
    .map_err(|e| format!("{no_adapter}: {e}"))?;
    let renderer = block_on(Renderer::with_surface(surface, adapter, width.max(1), height.max(1), &map, backend_name))?;
    Ok(TerrainView { app: Rc::new(RefCell::new(App::new(renderer, map))), controls: Rc::new(RefCell::new(Controls::default())) })
}

#[cfg(not(target_arch = "wasm32"))]
impl TerrainView {
    /// One frame drawn at `width` x `height` pixels: what the page's animation-frame callback does.
    pub fn frame(&self, dt: f32, width: u32, height: u32) {
        self.app.borrow_mut().render_frame(&mut self.controls.borrow_mut(), dt, width, height);
    }

    /// Whether the streamed world has anything to draw yet (the loading screen waits for it).
    pub fn first_meshes_in(&self) -> bool {
        self.app.borrow().live.as_ref().is_some_and(|l| l.borrow().first_mesh_at.is_some())
    }

    /// Read failures so far (a damaged or missing pak shows up here).
    pub fn stream_errors(&self) -> Vec<String> {
        self.app.borrow().live.as_ref().map(|l| l.borrow().errors.clone()).unwrap_or_default()
    }
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen]
pub async fn start_terrain(canvas_id: String, data_url: String, hud_id: Option<String>, force_gl: bool, buildfight: bool) -> Result<TerrainView, JsValue> {
    static PANIC_REPORTING: std::sync::Once = std::sync::Once::new();
    PANIC_REPORTING.call_once(|| std::panic::set_hook(Box::new(|error| web_sys::console::error_1(&error.to_string().into()))));
    let window = web_sys::window().ok_or_else(|| js_error("no window"))?;
    let document = window.document().ok_or_else(|| js_error("no document"))?;
    let canvas: web_sys::HtmlCanvasElement = document
        .get_element_by_id(&canvas_id)
        .ok_or_else(|| js_error(format!("no element #{canvas_id}")))?
        .dyn_into()
        .map_err(|_| js_error(format!("#{canvas_id} is not a canvas")))?;
    let hud = hud_id.and_then(|id| document.get_element_by_id(&id));

    let map = if buildfight { crate::buildfight::BuildFight::new().map } else { HeightMap::parse(&fetch_bytes(&data_url).await?).map_err(js_error)? };
    let renderer = Renderer::new(canvas.clone(), &map, force_gl).await?;
    let mut state = App::new(renderer, map);
    state.buildfight = buildfight;
    if buildfight { state.release_build = "28.01".into(); }
    let app = Rc::new(RefCell::new(state));
    let controls = Rc::new(RefCell::new(Controls::default()));
    wire_controls(&window, &document, &canvas, &controls)?;

    let view = TerrainView { app: app.clone(), controls: controls.clone() };
    let frame: Rc<RefCell<Option<Closure<dyn FnMut(f64)>>>> = Rc::new(RefCell::new(None));
    let next = frame.clone();
    let loop_window = window.clone();
    let mut last = None::<f64>;
    *frame.borrow_mut() = Some(Closure::new(move |now: f64| {
        let dt = last.map(|t| ((now - t) / 1000.0) as f32).unwrap_or(0.0);
        last = Some(now);
        let scale = app.borrow().render_scale;
        let (w, h) = canvas_size(&canvas, scale);
        if (w, h) != (canvas.width(), canvas.height()) {
            canvas.set_width(w);
            canvas.set_height(h);
        }
        let mut a = app.borrow_mut();
        a.render_frame(&mut controls.borrow_mut(), dt, w, h);
        if let (Some(hud), true) = (&hud, a.frames % 15 == 0) {
            hud.set_text_content(Some(&a.hud()));
        }
        if let Some(cb) = next.borrow().as_ref() {
            request_frame(&loop_window, cb);
        }
    }));
    if let Some(cb) = frame.borrow().as_ref() {
        request_frame(&window, cb);
    }
    Ok(view)
}

#[cfg(test)]
mod input_tests {
    use super::*;

    #[test]
    fn low_quality_bounds_pixel_work_independently_of_display_density() {
        for (width, height) in [(1280, 720), (1920, 1080), (3840, 2160), (844, 390), (2560, 1080)] {
            let expected = render_dimensions(width, height, 1.0, 0.6);
            for ratio in [1.0, 1.5, 2.0, 3.0] {
                let size = render_dimensions(width, height, ratio, 0.6);
                assert_eq!(size, expected);
                assert!(u64::from(size.0) * u64::from(size.1) <= 1280 * 720);
                assert!((size.0 as f64 / size.1 as f64 - width as f64 / height as f64).abs() < 0.01);
            }
        }
    }

    #[test]
    fn full_quality_retains_density_and_limits_dimensions_without_stretching() {
        assert_eq!(render_dimensions(1280, 720, 2.0, 1.0), (2560, 1440));
        assert_eq!(render_dimensions(7680, 2160, 2.0, 1.0), (4096, 1152));
        assert_eq!(render_dimensions(2160, 7680, 2.0, 1.0), (1152, 4096));
        assert_eq!(render_dimensions(0, 0, f64::NAN, f32::NAN), (1, 1));
        assert_eq!(render_dimensions(1280, 720, f64::INFINITY, 1.0), (1280, 720));
        assert_eq!(render_dimensions(1280, 720, -1.0, 1.0), (1280, 720));
    }

    #[test]
    fn streaming_cadence_survives_slow_frames_without_replaying_missed_work() {
        let mut last = None;
        let frames = [0.0, 16.0, 32.0, 99.0, 100.0, 1100.0, 1100.0, 1116.0, 1200.0];
        let work: Vec<_> = frames.into_iter().filter(|now| interval_due(&mut last, *now, PUMP_INTERVAL_MS)).collect();
        assert_eq!(work, vec![0.0, 100.0, 1100.0, 1200.0]);
        assert!(!interval_due(&mut last, f64::NAN, PUMP_INTERVAL_MS));
        assert_eq!(last, Some(1200.0));
    }

    #[test]
    fn a_fire_tap_between_frames_is_consumed_once_and_focus_loss_discards_it() {
        let mut controls = Controls::default();
        controls.set_fire(true);
        controls.set_fire(false);
        let input = FrameInput { fire: std::mem::take(&mut controls.fire_queued), ..Default::default() };
        assert!(App::merged(&controls, &PadInput::default(), input).fire);
        assert!(!App::merged(&controls, &PadInput::default(), FrameInput::default()).fire);
        controls.set_fire(true);
        controls.release_all();
        assert!(!controls.fire_queued);
        assert!(!App::merged(&controls, &PadInput::default(), FrameInput::default()).fire);
    }
}
