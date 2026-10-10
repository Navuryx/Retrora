use crate::bridge;
use crate::game::{is_game_key, FrameInput, Game};
use crate::link::{self, Link};
use crate::online::Online;
use crate::pad::{Pad, PadSettings};
use crate::remote::PakSource;
use crate::solo::Settings;
use crate::stream::Config;
use crate::terrain::{is_fly_key, Camera, FlyInput, HeightMap, Mesh, VERTEX_SIZE};
use crate::world::{self, Live, MeshLayer, UPLOAD_BYTES_PER_FRAME};
use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;
use wgpu::util::DeviceExt;

const SHADER: &str = r#"
struct Frame {
    view_proj: mat4x4<f32>,
    eye: vec4<f32>,
    sun: vec4<f32>,
    params: vec4<f32>,
    overlay: vec4<f32>,
    storm: vec4<f32>,
};

@group(0) @binding(0) var<uniform> frame: Frame;
@group(0) @binding(1) var overlay_texture: texture_2d<f32>;
@group(0) @binding(2) var overlay_sampler: sampler;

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

@fragment
fn fs(i: Out) -> @location(0) vec4<f32> {
    let n = normalize(i.normal);
    let height = i.world.z - frame.params.x;
    let slope = 1.0 - n.z;
    var base = mix(vec3<f32>(0.30, 0.50, 0.20), vec3<f32>(0.46, 0.43, 0.38), smoothstep(0.2, 0.45, slope));
    base = mix(vec3<f32>(0.78, 0.72, 0.52), base, smoothstep(40.0, 300.0, height));
    if (i.water > 0.5) {
        base = vec3<f32>(0.10, 0.32, 0.55);
    }
    // The minimap is drawn north up: its x runs along world +Y from overlay.y, its y down from world x = overlay.x.
    let uv = vec2<f32>(i.world.y - frame.overlay.y, frame.overlay.x - i.world.x) / frame.overlay.z;
    let map = textureSample(overlay_texture, overlay_sampler, uv).rgb;
    let inside = frame.overlay.w * step(0.0, uv.x) * step(uv.x, 1.0) * step(0.0, uv.y) * step(uv.y, 1.0);
    base = mix(base, map, inside);
    let light = 0.35 + 0.65 * max(dot(n, frame.sun.xyz), 0.0);
    var color = base * light;
    let outside = frame.storm.w * step(frame.storm.z, distance(i.world.xy, frame.storm.xy));
    color = mix(color, color * vec3<f32>(0.55, 0.35, 0.85), outside * 0.6);
    let dist = distance(i.world, frame.eye.xyz);
    let fog = 1.0 - exp(-dist / frame.params.y);
    let sky = vec3<f32>(0.62, 0.78, 0.95);
    return vec4<f32>(mix(color, sky, fog * 0.85), 1.0);
}
"#;

const SKY: wgpu::Color = wgpu::Color { r: 0.62, g: 0.78, b: 0.95, a: 1.0 };
/// Behind the lobby, should its sky dome not cover the view: Fortnitemares night.
const LOBBY_BACK: wgpu::Color = wgpu::Color { r: 0.03, g: 0.04, b: 0.12, a: 1.0 };
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const UNIFORM_SIZE: u64 = 144;
const MAX_OVERLAY_SIDE: u32 = 8192;
const FOG_DISTANCE: f32 = 120_000.0;

struct Renderer {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    pipeline: wgpu::RenderPipeline,
    uniform: wgpu::Buffer,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    bind_group: wgpu::BindGroup,
    overlay: [f32; 4],
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    index_count: u32,
    depth: wgpu::TextureView,
    sea_level: f32,
    storm: [f32; 4],
    /// Drawing the lobby: no island terrain, a night sky.
    lobby: bool,
    layer: MeshLayer,
    backend: &'static str,
    first_frame_at: Option<f64>,
    triangles: u64,
}

#[derive(Default)]
struct Controls {
    held: HashSet<String>,
    pressed: Vec<String>,
    look: (f32, f32),
    stick: (f32, f32),
    lift: f32,
    fire: bool,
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
        self.fire = false;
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

fn js_error(text: impl std::fmt::Display) -> JsValue {
    JsValue::from_str(&text.to_string())
}

async fn fetch_bytes(url: &str) -> Result<Vec<u8>, JsValue> {
    let window = web_sys::window().ok_or_else(|| js_error("no window"))?;
    let response: web_sys::Response = JsFuture::from(window.fetch_with_str(url)).await?.dyn_into()?;
    if !response.ok() {
        return Err(js_error(format!("{url}: HTTP {}", response.status())));
    }
    let buffer = JsFuture::from(response.array_buffer()?).await?;
    Ok(js_sys::Uint8Array::new(&buffer).to_vec())
}

fn depth_view(device: &wgpu::Device, width: u32, height: u32) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("depth"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        })
        .create_view(&wgpu::TextureViewDescriptor::default())
}

fn upload_texture(device: &wgpu::Device, queue: &wgpu::Queue, rgba: &[u8], width: u32, height: u32) -> wgpu::TextureView {
    let size = wgpu::Extent3d { width, height, depth_or_array_layers: 1 };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("overlay"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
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

fn frame_bind_group(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, uniform: &wgpu::Buffer, texture: &wgpu::TextureView, sampler: &wgpu::Sampler) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("frame"),
        layout,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(texture) },
            wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(sampler) },
        ],
    })
}

fn canvas_size(canvas: &web_sys::HtmlCanvasElement, scale: f32) -> (u32, u32) {
    let ratio = web_sys::window().map(|w| w.device_pixel_ratio()).unwrap_or(1.0) * scale as f64;
    let w = ((canvas.client_width() as f64 * ratio) as u32).clamp(1, 4096);
    let h = ((canvas.client_height() as f64 * ratio) as u32).clamp(1, 4096);
    (w, h)
}

impl Renderer {
    async fn new(canvas: web_sys::HtmlCanvasElement, map: &HeightMap, force_gl: bool) -> Result<Renderer, JsValue> {
        let (width, height) = canvas_size(&canvas, 1.0);
        canvas.set_width(width);
        canvas.set_height(height);
        let (surface, adapter, backend) = open_gpu(canvas, force_gl).await?;
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor { label: Some("retrora-web"), required_limits: adapter.limits(), ..Default::default() })
            .await
            .map_err(js_error)?;
        let config = surface.get_default_config(&adapter, width, height).ok_or_else(|| js_error("the canvas cannot show this adapter's output"))?;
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
            ],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("overlay"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let blank = upload_texture(&device, &queue, &[255, 255, 255, 255], 1, 1);
        let bind_group = frame_bind_group(&device, &layout, &uniform, &blank, &sampler);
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
                targets: &[Some(wgpu::ColorTargetState { format: config.format, blend: None, write_mask: wgpu::ColorWrites::ALL })],
            }),
            primitive: wgpu::PrimitiveState { front_face: wgpu::FrontFace::Ccw, cull_mode: Some(wgpu::Face::Back), ..Default::default() },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Greater),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        let depth = depth_view(&device, width, height);
        let layer = MeshLayer::new(&device, &queue, &layout, config.format, DEPTH_FORMAT);
        Ok(Renderer {
            surface,
            device,
            queue,
            config,
            pipeline,
            uniform,
            layout,
            sampler,
            bind_group,
            overlay: [0.0, 0.0, 1.0, 0.0],
            vertices,
            indices,
            index_count: mesh.indices.len() as u32,
            depth,
            sea_level: map.sea_level(),
            storm: [0.0; 4],
            lobby: false,
            layer,
            backend,
            first_frame_at: None,
            triangles: 0,
        })
    }

    fn terrain_bytes(&self) -> u64 {
        self.vertices.size() + self.indices.size()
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
        self.bind_group = frame_bind_group(&self.device, &self.layout, &self.uniform, &view, &self.sampler);
        self.overlay = [rect[0], rect[1], rect[2], 1.0];
        Ok(())
    }

    fn resize(&mut self, width: u32, height: u32) {
        if (width, height) == (self.config.width, self.config.height) {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
        self.depth = depth_view(&self.device, width, height);
    }

    fn draw(&mut self, camera: &Camera) {
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t) | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.surface.configure(&self.device, &self.config);
                return;
            }
            _ => return,
        };
        let aspect = self.config.width as f32 / self.config.height as f32;
        let sun = [0.35f32, 0.25, 0.9];
        let len = (sun[0] * sun[0] + sun[1] * sun[1] + sun[2] * sun[2]).sqrt();
        let mut uniform = Vec::with_capacity(UNIFORM_SIZE as usize);
        let values = camera.view_proj(aspect).into_iter().chain([camera.position[0], camera.position[1], camera.position[2], 1.0]).chain([sun[0] / len, sun[1] / len, sun[2] / len, 0.0]).chain([
            self.sea_level,
            FOG_DISTANCE,
            if self.lobby { 1.0 } else { 0.0 },
            0.0,
        ]).chain(self.overlay).chain(self.storm);
        for v in values {
            uniform.extend_from_slice(&v.to_le_bytes());
        }
        self.queue.write_buffer(&self.uniform, 0, &uniform);

        let view = frame.texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("frame") });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("terrain"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(if self.lobby { LOBBY_BACK } else { SKY }), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(0.0), store: wgpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            if !self.lobby {
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(0, &self.bind_group, &[]);
                pass.set_vertex_buffer(0, self.vertices.slice(..));
                pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..self.index_count, 0, 0..1);
            }
            self.layer.draw(&mut pass, &self.bind_group, true);
        }
        self.queue.submit([encoder.finish()]);
        self.queue.present(frame);
        if self.first_frame_at.is_none() {
            self.first_frame_at = Some(world::now());
        }
    }
}

fn listen<E: JsCast + wasm_bindgen::convert::FromWasmAbi + 'static>(target: &web_sys::EventTarget, kind: &str, handler: impl FnMut(E) + 'static) -> Result<(), JsValue> {
    let closure = Closure::<dyn FnMut(E)>::new(handler);
    target.add_event_listener_with_callback(kind, closure.as_ref().unchecked_ref())?;
    closure.forget();
    Ok(())
}

fn wire_controls(window: &web_sys::Window, document: &web_sys::Document, canvas: &web_sys::HtmlCanvasElement, controls: &Rc<RefCell<Controls>>) -> Result<(), JsValue> {
    let c = controls.clone();
    listen(window, "keydown", move |e: web_sys::KeyboardEvent| {
        let code = e.code();
        if is_fly_key(&code) || is_game_key(&code) {
            e.prevent_default();
            if !e.repeat() {
                c.borrow_mut().key(&code, true);
            }
        }
    })?;
    let c = controls.clone();
    listen(window, "keyup", move |e: web_sys::KeyboardEvent| {
        c.borrow_mut().key(&e.code(), false);
    })?;
    let c = controls.clone();
    listen(window, "blur", move |_: web_sys::Event| {
        c.borrow_mut().release_all();
    })?;
    let target = canvas.clone();
    listen(canvas, "click", move |_: web_sys::MouseEvent| {
        target.request_pointer_lock();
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
                0 => c.borrow_mut().fire = true,
                2 => c.borrow_mut().aim = true,
                _ => {}
            }
        }
    })?;
    let c = controls.clone();
    listen(document, "mouseup", move |e: web_sys::MouseEvent| {
        match e.button() {
            0 => c.borrow_mut().fire = false,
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

fn request_frame(window: &web_sys::Window, callback: &Closure<dyn FnMut(f64)>) {
    let _ = window.request_animation_frame(callback.as_ref().unchecked_ref());
}

const PUMP_EVERY: u64 = 6;
const REBUILD_EVERY: u64 = 10;
const MIB: f64 = 1_048_576.0;
const WALL_DEPTH: f32 = 5_000.0;
const AIM_ZOOM: f32 = 0.6;

struct App {
    renderer: Renderer,
    map: HeightMap,
    camera: Camera,
    live: Option<Rc<RefCell<Live>>>,
    link: Option<Link>,
    game: Option<Game>,
    online: Option<Online>,
    /// The match as the `?fly=1&bridge=` viewer sees it.
    watch: bridge::Match,
    last_view_move: f64,
    paused: bool,
    sensitivity: f32,
    invert_y: bool,
    fov: f32,
    render_scale: f32,
    visible_actors: usize,
    frames: u64,
    fps: f32,
    /// Seconds into the lobby, while it is shown (the character's idle plays from it).
    lobby: Option<f32>,
}

fn add_match_meshes(r: &mut Renderer) {
    let (vertices, indices) = bridge::box_mesh();
    r.layer.add_mesh(&r.device, bridge::BOX_MESH, &vertices, &indices);
    let (vertices, indices) = bridge::wall_mesh();
    r.layer.add_mesh(&r.device, bridge::WALL_MESH, &vertices, &indices);
}

impl App {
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
        FrameInput { held, pressed, stick, fire: controls.fire || pad.fire, wheel: input.wheel + pad.wheel, aim: controls.aim || pad.aim, ..input }
    }

    fn aim_fov(&self, controls: &Controls, pad: &PadInput) -> f32 {
        if controls.aim || pad.aim { self.fov * AIM_ZOOM } else { self.fov }
    }

    fn play(&mut self, controls: &Controls, pad: PadInput, input: FrameInput, dt: f32) {
        let fov = self.aim_fov(controls, &pad);
        let paused = self.paused;
        let Some(game) = self.game.as_mut() else { return };
        game.sensitivity = self.sensitivity;
        game.invert_y = self.invert_y;
        if !paused {
            game.frame(&Self::merged(controls, &pad, input), dt, fov);
        }
        self.camera = game.camera(fov);
        let live = self.live.clone();
        let lengths = live.as_ref().map(|l| l.borrow().streamer.characters.lengths.clone()).unwrap_or_default();
        let ((instances, draws), ghost) = game.instances(&|p, first, n| live.as_ref().and_then(|l| l.borrow().streamer.prop_draws(p, first, n)), &lengths);
        let storm = game.storm();
        self.draw_match(&instances, draws, storm);
        self.draw_ghost(ghost, storm);
    }

    /// The online match never pauses: with the menu open your pawn just stands still.
    fn play_online(&mut self, controls: &Controls, pad: PadInput, input: FrameInput, dt: f32) {
        let fov = self.aim_fov(controls, &pad);
        let input = if self.paused { FrameInput::default() } else { Self::merged(controls, &pad, input) };
        let Some(online) = self.online.as_mut() else { return };
        online.sensitivity = self.sensitivity;
        online.invert_y = self.invert_y;
        online.frame(&input, dt, fov, link::seconds());
        self.camera = online.camera(fov);
        let live = self.live.clone();
        let lengths = live.as_ref().map(|l| l.borrow().streamer.characters.lengths.clone()).unwrap_or_default();
        let (instances, draws) = online.instances(&|p, first, n| live.as_ref().and_then(|l| l.borrow().streamer.prop_draws(p, first, n)), &lengths);
        let storm = online.storm();
        self.draw_match(&instances, draws, storm);
    }

    /// The lobby room through the party camera, you in it.
    fn show_lobby(&mut self, time: f32) {
        let aspect = self.renderer.config.width as f32 / self.renderer.config.height.max(1) as f32;
        self.camera.position = crate::lobby::shifted(crate::lobby::CAMERA);
        self.camera.yaw = crate::lobby::CAMERA_YAW;
        self.camera.pitch = crate::lobby::CAMERA_PITCH;
        self.camera.fov_y = crate::lobby::fov_y(aspect);
        let live = self.live.clone();
        let lengths = live.as_ref().map(|l| l.borrow().streamer.characters.lengths.clone()).unwrap_or_default();
        let (instances, draws) = crate::lobby::scene(&|p, first, n| live.as_ref().and_then(|l| l.borrow().streamer.prop_draws(p, first, n)), time, &lengths);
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
        let input = FrameInput { pressed: std::mem::take(&mut controls.pressed), look, wheel: std::mem::take(&mut controls.wheel), ..Default::default() };
        if self.online.is_some() {
            self.play_online(controls, pad, input, dt);
        } else if self.game.is_some() {
            self.play(controls, pad, input, dt);
        } else if let Some(t) = self.lobby {
            self.lobby = Some(t + dt);
            self.show_lobby(t + dt);
        } else {
            let saved = controls.stick;
            controls.stick = ((saved.0 + pad.stick.0).clamp(-1.0, 1.0), (saved.1 + pad.stick.1).clamp(-1.0, 1.0));
            self.fly(controls, look, dt);
            controls.stick = saved;
        }
        if dt > 0.0 {
            self.fps = self.fps * 0.9 + (1.0 / dt) * 0.1;
        }
        self.frames += 1;
        self.step_link();
        let Some(live) = self.live.clone() else { return };
        let r = &mut self.renderer;
        if self.frames % PUMP_EVERY == 0 {
            world::pump(&live, self.camera.position, r.terrain_bytes());
        }
        let applied = r.layer.apply(&r.device, &r.queue, &mut live.borrow_mut().jobs, UPLOAD_BYTES_PER_FRAME);
        if applied > 0 || self.frames % REBUILD_EVERY == 0 {
            let list = live.borrow().streamer.draw_list(self.camera.position, self.camera.forward());
            r.layer.set_world(&r.device, &r.queue, &list.instances, list.draws);
            r.triangles = list.triangles;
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
        let (instances, draws) = bridge::prop_scene(&actors, &self.watch.items, self.watch.you, None, &|p, first, n| live.as_ref().and_then(|l| l.borrow().streamer.prop_draws(p, first, n)), now as f32, &lengths);
        self.visible_actors = actors.iter().filter(|a| a.alive && Some(a.id) != self.watch.you).count();
        let storm = self.watch.storm.filter(|s| s.radius > 0.0);
        self.draw_match(&instances, draws, storm);
    }

    fn stats(&self) -> String {
        let cam = &self.camera;
        let ms = |t: Option<f64>| t.map(|t| format!("{t:.0}")).unwrap_or_else(|| "null".into());
        let world = self.live.as_ref().map(|l| world::stats_json(&l.borrow(), &self.renderer.layer, self.renderer.triangles)).unwrap_or_else(|| "null".into());
        format!(
            "{{\"backend\":\"{}\",\"first_frame_ms\":{},\"fps\":{:.1},\"frames\":{},\"camera\":[{:.0},{:.0},{:.0},{:.1},{:.1}],\"terrain_bytes\":{},\"world\":{}}}",
            self.renderer.backend,
            ms(self.renderer.first_frame_at),
            self.fps,
            self.frames,
            cam.position[0],
            cam.position[1],
            cam.position[2],
            cam.yaw,
            cam.pitch,
            self.renderer.terrain_bytes(),
            world
        )
    }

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

#[wasm_bindgen]
pub struct TerrainView {
    app: Rc<RefCell<App>>,
    controls: Rc<RefCell<Controls>>,
}

#[wasm_bindgen]
impl TerrainView {
    pub fn set_overlay(&self, rgba: &[u8], width: u32, height: u32, x0: f32, y0: f32, size: f32) -> Result<(), JsValue> {
        self.app.borrow_mut().renderer.set_overlay(rgba, width, height, [x0, y0, size]).map_err(js_error)
    }

    pub fn stream(&self, source: &PakSource, budget_mb: f64, radius: f32) -> Result<(), JsValue> {
        if !(budget_mb >= 64.0) || !(radius >= 1_000.0) {
            return Err(js_error("the budget must be at least 64 MB and the radius at least 1000 units"));
        }
        let config = Config { budget: (budget_mb * MIB) as u64, radius };
        let live = Live::new(source.state.clone(), config, world::now());
        let live = Rc::new(RefCell::new(live));
        for path in bridge::PROPS {
            live.borrow_mut().streamer.pin(path);
        }
        for path in crate::build::all_meshes() {
            live.borrow_mut().streamer.pin(&path);
        }
        live.borrow_mut().streamer.add_map_level(crate::lobby::LEVEL, crate::lobby::level_place());
        self.app.borrow_mut().live = Some(live);
        Ok(())
    }

    /// Debugging: the placed meshes around the camera, as JSON `[[path, radius, origin, scale], ...]`.
    pub fn around_camera(&self, limit: usize) -> String {
        let app = self.app.borrow();
        let Some(live) = app.live.as_ref() else { return "[]".into() };
        let found = live.borrow().streamer.around(app.camera.position, limit);
        serde_json::to_string(&found).unwrap_or_default()
    }

    pub fn stats(&self) -> String {
        self.app.borrow().stats()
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

    pub fn connect_bridge(&self, url: &str, token: &str, name: &str) -> Result<(), JsValue> {
        let link = Link::connect(url, token, name)?;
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
    pub fn start_online(&self, url: &str, token: &str, name: &str) -> Result<(), JsValue> {
        let link = Link::connect(url, token, name)?;
        let name: String = name.chars().filter(|c| !c.is_control()).take(24).collect();
        let mut app = self.app.borrow_mut();
        if let Some(old) = app.link.take() {
            old.close();
        }
        app.game = None;
        add_match_meshes(&mut app.renderer);
        let mut online = Online::new(app.map.clone(), if name.trim().is_empty() { "Player" } else { &name });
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
        serde_json::json!({ "state": state, "reason": reason, "welcomed": online.welcomed(), "waiting": online.waiting(), "error": online.feed.error, "url": link.url() }).to_string()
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

    pub fn start_solo(&self, actors_json: Option<String>, seed: f64, bots: u32, storm_speed: f32, name: &str) -> Result<(), JsValue> {
        if !seed.is_finite() || !storm_speed.is_finite() {
            return Err(js_error("the seed and storm speed must be numbers"));
        }
        let settings = Settings { bots: bots.clamp(0, 99), seed: seed.abs() as u64, storm_speed: storm_speed.clamp(0.1, 20.0) };
        let name: String = name.chars().filter(|c| !c.is_control()).take(24).collect();
        let mut app = self.app.borrow_mut();
        let mut game = Game::new(app.map.clone(), actors_json.as_deref(), settings, if name.trim().is_empty() { "Player" } else { &name });
        game.solo.terrain.solid = app.live.as_ref().map(|l| l.borrow().streamer.collision());
        add_match_meshes(&mut app.renderer);
        app.game = Some(game);
        app.paused = false;
        self.controls.borrow_mut().release_all();
        Ok(())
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

    pub fn hud_state(&self) -> String {
        let app = self.app.borrow();
        if let Some(online) = app.online.as_ref() {
            return online.hud_json();
        }
        app.game.as_ref().map(|g| g.hud_json()).unwrap_or_else(|| "null".into())
    }

    pub fn debug_state(&self) -> String {
        let app = self.app.borrow();
        if let Some(online) = app.online.as_ref() {
            return online.debug_json();
        }
        app.game.as_ref().map(|g| g.debug_json()).unwrap_or_else(|| "null".into())
    }

    /// Shows the lobby room (true) or goes back to the island view (false).
    pub fn set_lobby(&self, on: bool) {
        let mut app = self.app.borrow_mut();
        app.lobby = if on { Some(app.lobby.unwrap_or(0.0)) } else { None };
        app.renderer.lobby = on;
        if !on {
            let r = &mut app.renderer;
            r.layer.set_actors(&r.device, &r.queue, &[], Vec::new());
        }
    }

    pub fn pause(&self, on: bool) {
        self.app.borrow_mut().paused = on;
        self.controls.borrow_mut().release_all();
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
            self.app.borrow_mut().render_scale = scale.clamp(0.3, 1.0);
        }
    }

    pub fn key(&self, code: &str, down: bool) {
        self.controls.borrow_mut().key(code, down);
    }

    pub fn set_fire(&self, on: bool) {
        self.controls.borrow_mut().fire = on;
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

#[wasm_bindgen]
pub async fn start_terrain(canvas_id: String, data_url: String, hud_id: Option<String>, force_gl: bool) -> Result<TerrainView, JsValue> {
    let window = web_sys::window().ok_or_else(|| js_error("no window"))?;
    let document = window.document().ok_or_else(|| js_error("no document"))?;
    let canvas: web_sys::HtmlCanvasElement = document
        .get_element_by_id(&canvas_id)
        .ok_or_else(|| js_error(format!("no element #{canvas_id}")))?
        .dyn_into()
        .map_err(|_| js_error(format!("#{canvas_id} is not a canvas")))?;
    let hud = hud_id.and_then(|id| document.get_element_by_id(&id));

    let map = HeightMap::parse(&fetch_bytes(&data_url).await?).map_err(js_error)?;
    let renderer = Renderer::new(canvas.clone(), &map, force_gl).await?;
    let camera = Camera::overlooking(&map);
    let app = Rc::new(RefCell::new(App {
        renderer,
        map,
        camera,
        live: None,
        link: None,
        game: None,
        online: None,
        watch: bridge::Match::default(),
        last_view_move: 0.0,
        paused: false,
        sensitivity: 1.0,
        invert_y: false,
        fov: 70.0,
        render_scale: 1.0,
        visible_actors: 0,
        frames: 0,
        fps: 0.0,
        lobby: None,
    }));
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
        a.step(&mut controls.borrow_mut(), dt);
        let App { renderer, camera, .. } = &mut *a;
        renderer.resize(w, h);
        renderer.draw(camera);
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
