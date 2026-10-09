use crate::terrain::{is_fly_key, Camera, FlyInput, HeightMap, Mesh, VERTEX_SIZE};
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
    let uv = (i.world.xy - frame.overlay.xy) / frame.overlay.z;
    let map = textureSample(overlay_texture, overlay_sampler, uv).rgb;
    let inside = frame.overlay.w * step(0.0, uv.x) * step(uv.x, 1.0) * step(0.0, uv.y) * step(uv.y, 1.0);
    base = mix(base, map, inside);
    let light = 0.35 + 0.65 * max(dot(n, frame.sun.xyz), 0.0);
    let dist = distance(i.world, frame.eye.xyz);
    let fog = 1.0 - exp(-dist / frame.params.y);
    let sky = vec3<f32>(0.62, 0.78, 0.95);
    return vec4<f32>(mix(base * light, sky, fog * 0.85), 1.0);
}
"#;

const SKY: wgpu::Color = wgpu::Color { r: 0.62, g: 0.78, b: 0.95, a: 1.0 };
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const UNIFORM_SIZE: u64 = 128;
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
}

#[derive(Default)]
struct Controls {
    held: HashSet<String>,
    look: (f32, f32),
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

fn canvas_size(canvas: &web_sys::HtmlCanvasElement) -> (u32, u32) {
    let ratio = web_sys::window().map(|w| w.device_pixel_ratio()).unwrap_or(1.0);
    let w = ((canvas.client_width() as f64 * ratio) as u32).clamp(1, 4096);
    let h = ((canvas.client_height() as f64 * ratio) as u32).clamp(1, 4096);
    (w, h)
}

impl Renderer {
    async fn new(canvas: web_sys::HtmlCanvasElement, map: &HeightMap) -> Result<Renderer, JsValue> {
        let (width, height) = canvas_size(&canvas);
        canvas.set_width(width);
        canvas.set_height(height);
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = wgpu::Backends::BROWSER_WEBGPU;
        let instance = wgpu::Instance::new(descriptor);
        let surface = instance.create_surface(wgpu::SurfaceTarget::Canvas(canvas)).map_err(js_error)?;
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: Some(&surface),
                force_fallback_adapter: false,
                apply_limit_buckets: false,
            })
            .await
            .map_err(|e| js_error(format!("this browser has no WebGPU adapter: {e}")))?;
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
        })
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
            0.0,
            0.0,
        ]).chain(self.overlay);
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
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(SKY), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(0.0), store: wgpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.set_vertex_buffer(0, self.vertices.slice(..));
            pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..self.index_count, 0, 0..1);
        }
        self.queue.submit([encoder.finish()]);
        self.queue.present(frame);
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
        if is_fly_key(&e.code()) {
            e.prevent_default();
            c.borrow_mut().held.insert(e.code());
        }
    })?;
    let c = controls.clone();
    listen(window, "keyup", move |e: web_sys::KeyboardEvent| {
        c.borrow_mut().held.remove(&e.code());
    })?;
    let c = controls.clone();
    listen(window, "blur", move |_: web_sys::Event| {
        c.borrow_mut().held.clear();
    })?;
    let target = canvas.clone();
    listen(canvas, "click", move |_: web_sys::MouseEvent| {
        target.request_pointer_lock();
    })?;
    let c = controls.clone();
    let doc = document.clone();
    let locked_to: web_sys::Element = canvas.clone().into();
    listen(document, "mousemove", move |e: web_sys::MouseEvent| {
        if doc.pointer_lock_element().as_ref() == Some(&locked_to) {
            let mut c = c.borrow_mut();
            c.look.0 += e.movement_x() as f32;
            c.look.1 += e.movement_y() as f32;
        }
    })?;
    Ok(())
}

fn request_frame(window: &web_sys::Window, callback: &Closure<dyn FnMut(f64)>) {
    let _ = window.request_animation_frame(callback.as_ref().unchecked_ref());
}

#[wasm_bindgen]
pub struct TerrainView {
    renderer: Rc<RefCell<Renderer>>,
}

#[wasm_bindgen]
impl TerrainView {
    pub fn set_overlay(&self, rgba: &[u8], width: u32, height: u32, x0: f32, y0: f32, size: f32) -> Result<(), JsValue> {
        self.renderer.borrow_mut().set_overlay(rgba, width, height, [x0, y0, size]).map_err(js_error)
    }
}

#[wasm_bindgen]
pub async fn start_terrain(canvas_id: String, data_url: String, hud_id: Option<String>) -> Result<TerrainView, JsValue> {
    let window = web_sys::window().ok_or_else(|| js_error("no window"))?;
    let document = window.document().ok_or_else(|| js_error("no document"))?;
    let canvas: web_sys::HtmlCanvasElement = document
        .get_element_by_id(&canvas_id)
        .ok_or_else(|| js_error(format!("no element #{canvas_id}")))?
        .dyn_into()
        .map_err(|_| js_error(format!("#{canvas_id} is not a canvas")))?;
    let hud = hud_id.and_then(|id| document.get_element_by_id(&id));

    let map = HeightMap::parse(&fetch_bytes(&data_url).await?).map_err(js_error)?;
    let renderer = Rc::new(RefCell::new(Renderer::new(canvas.clone(), &map).await?));
    let camera = Rc::new(RefCell::new(Camera::overlooking(&map)));
    let controls = Rc::new(RefCell::new(Controls::default()));
    wire_controls(&window, &document, &canvas, &controls)?;

    let view = TerrainView { renderer: renderer.clone() };
    let frame: Rc<RefCell<Option<Closure<dyn FnMut(f64)>>>> = Rc::new(RefCell::new(None));
    let next = frame.clone();
    let loop_window = window.clone();
    let mut last = None::<f64>;
    let mut frames = 0u32;
    *frame.borrow_mut() = Some(Closure::new(move |now: f64| {
        let dt = last.map(|t| ((now - t) / 1000.0) as f32).unwrap_or(0.0);
        last = Some(now);
        {
            let mut cam = camera.borrow_mut();
            let mut c = controls.borrow_mut();
            let (dx, dy) = std::mem::take(&mut c.look);
            cam.look(dx, dy);
            cam.fly(FlyInput::from_keys(|code| c.held.contains(code)), dt);
        }
        let (w, h) = canvas_size(&canvas);
        if (w, h) != (canvas.width(), canvas.height()) {
            canvas.set_width(w);
            canvas.set_height(h);
        }
        let mut r = renderer.borrow_mut();
        r.resize(w, h);
        r.draw(&camera.borrow());
        frames += 1;
        if let (Some(hud), true) = (&hud, frames % 15 == 0) {
            let cam = camera.borrow();
            let fps = if dt > 0.0 { 1.0 / dt } else { 0.0 };
            hud.set_text_content(Some(&format!(
                "x {:.0}  y {:.0}  z {:.0}  yaw {:.0}  pitch {:.0}  {:.0} fps",
                cam.position[0], cam.position[1], cam.position[2], cam.yaw, cam.pitch, fps
            )));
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
