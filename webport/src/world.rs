use crate::remote::{self, Shared};
use crate::stream::{Config, Draw, Job, Request, Streamer, INSTANCE_FLOATS, VERTEX_BYTES};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use wgpu::util::DeviceExt;

pub(crate) const MESH_SHADER: &str = r#"
struct Frame {
    view_proj: mat4x4<f32>,
    eye: vec4<f32>,
    sun: vec4<f32>,
    params: vec4<f32>,
    overlay: vec4<f32>,
    storm: vec4<f32>,
};

@group(0) @binding(0) var<uniform> frame: Frame;
@group(1) @binding(0) var albedo: texture_2d<f32>;
@group(1) @binding(1) var albedo_sampler: sampler;

struct Out {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) tint: vec4<f32>,
};

@vertex
fn vs(
    @location(0) position: vec3<f32>,
    @location(1) normal: vec4<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) ax: vec3<f32>,
    @location(4) ay: vec3<f32>,
    @location(5) az: vec3<f32>,
    @location(6) at: vec3<f32>,
    @location(7) tint: vec4<f32>,
) -> Out {
    var o: Out;
    let world = ax * position.x + ay * position.y + az * position.z + at;
    o.clip = frame.view_proj * vec4<f32>(world, 1.0);
    o.world = world;
    o.normal = ax * normal.x + ay * normal.y + az * normal.z;
    o.uv = uv;
    o.tint = tint;
    return o;
}

@fragment
fn fs(i: Out) -> @location(0) vec4<f32> {
    let texel = textureSample(albedo, albedo_sampler, i.uv);
    if (texel.a < 0.35) {
        discard;
    }
    let n = normalize(i.normal);
    let light = 0.42 + 0.58 * abs(dot(n, frame.sun.xyz));
    var color = texel.rgb * i.tint.rgb * light;
    let outside = frame.storm.w * step(frame.storm.z, distance(i.world.xy, frame.storm.xy));
    color = mix(color, color * vec3<f32>(0.55, 0.35, 0.85), outside * 0.6);
    // The Fortnitemares lobby is a moonlit night in blue haze (params.z = 1 there).
    let night = frame.params.z;
    color = mix(color, color * vec3<f32>(0.55, 0.62, 0.92), night);
    return vec4<f32>(fogged(color, i.world, 1.0), i.tint.a);
}

fn haze(night: f32) -> vec3<f32> {
    return mix(vec3<f32>(0.62, 0.78, 0.95), vec3<f32>(0.27, 0.33, 0.46), night);
}

/// Distance fog toward the sky, or the lobby's haze; `amount` lets bright unlit things show through more.
fn fogged(color: vec3<f32>, world: vec3<f32>, amount: f32) -> vec3<f32> {
    let night = frame.params.z;
    let fog = 1.0 - exp(-distance(world, frame.eye.xyz) / mix(frame.params.y, 2600.0, night));
    return mix(color, haze(night), fog * 0.85 * amount);
}

/// Unlit materials: the texture at full brightness (matte paintings, the sky dome, signs).
@fragment
fn fs_unlit(i: Out) -> @location(0) vec4<f32> {
    let texel = textureSample(albedo, albedo_sampler, i.uv);
    if (texel.a < 0.35) {
        discard;
    }
    return vec4<f32>(fogged(texel.rgb * i.tint.rgb, i.world, 0.6), i.tint.a);
}

/// Translucent materials, by the texture's alpha; a texture with no alpha fades with its brightness.
@fragment
fn fs_blend(i: Out) -> @location(0) vec4<f32> {
    let texel = textureSample(albedo, albedo_sampler, i.uv);
    let bright = max(texel.r, max(texel.g, texel.b));
    let alpha = texel.a * clamp(bright * 2.0, 0.0, 1.0) * i.tint.a;
    return vec4<f32>(fogged(texel.rgb * i.tint.rgb, i.world, 0.4), alpha);
}

/// Additive materials: their light, added (halos, glows, flames).
@fragment
fn fs_add(i: Out) -> @location(0) vec4<f32> {
    let texel = textureSample(albedo, albedo_sampler, i.uv);
    return vec4<f32>(texel.rgb * texel.a * i.tint.rgb * i.tint.a, 1.0);
}
"#;

pub(crate) const UPLOAD_BYTES_PER_FRAME: u64 = 12 << 20;
const INSTANCE_BYTES: u64 = (INSTANCE_FLOATS * 4) as u64;

struct GpuMesh {
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
}

struct DrawSet {
    buffer: wgpu::Buffer,
    capacity: u64,
    draws: Vec<Draw>,
}

impl DrawSet {
    fn new(device: &wgpu::Device, label: &str) -> DrawSet {
        DrawSet { buffer: instance_buffer(device, label, INSTANCE_BYTES * 64), capacity: INSTANCE_BYTES * 64, draws: Vec::new() }
    }

    fn set(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, label: &str, instances: &[f32], draws: Vec<Draw>) {
        let bytes: Vec<u8> = instances.iter().flat_map(|v| v.to_le_bytes()).collect();
        if bytes.len() as u64 > self.capacity {
            self.capacity = (bytes.len() as u64).next_power_of_two();
            self.buffer = instance_buffer(device, label, self.capacity);
        }
        if !bytes.is_empty() {
            queue.write_buffer(&self.buffer, 0, &bytes);
        }
        self.draws = draws;
    }
}

fn instance_buffer(device: &wgpu::Device, label: &str, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size, usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false })
}

pub(crate) struct MeshLayer {
    pipeline: wgpu::RenderPipeline,
    blend_pipeline: wgpu::RenderPipeline,
    /// Per material look (`materials::LOOK_*`): unlit, translucent and additive pipelines.
    unlit_pipeline: wgpu::RenderPipeline,
    material_blend_pipeline: wgpu::RenderPipeline,
    add_pipeline: wgpu::RenderPipeline,
    /// Each uploaded texture's look; a draw is drawn the way its texture's material is.
    looks: HashMap<u32, u8>,
    texture_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    white: wgpu::BindGroup,
    meshes: HashMap<u32, GpuMesh>,
    textures: HashMap<u32, wgpu::BindGroup>,
    world: DrawSet,
    actors: DrawSet,
    translucent: DrawSet,
    pub gpu_bytes: u64,
}

fn texture_bind_group(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, view: &wgpu::TextureView, sampler: &wgpu::Sampler) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("albedo"),
        layout,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(view) },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(sampler) },
        ],
    })
}

fn upload_mips(device: &wgpu::Device, queue: &wgpu::Queue, mips: &[(u32, u32, Vec<u8>)]) -> wgpu::TextureView {
    let (width, height) = (mips[0].0, mips[0].1);
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("albedo"),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: mips.len() as u32,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    for (level, (w, h, rgba)) in mips.iter().enumerate() {
        queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &texture, mip_level: level as u32, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            rgba,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4 * w), rows_per_image: Some(*h) },
            wgpu::Extent3d { width: *w, height: *h, depth_or_array_layers: 1 },
        );
    }
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}

impl MeshLayer {
    pub(crate) fn new(device: &wgpu::Device, queue: &wgpu::Queue, frame_layout: &wgpu::BindGroupLayout, format: wgpu::TextureFormat, depth: wgpu::TextureFormat) -> MeshLayer {
        let texture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("albedo"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry { binding: 1, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
            ],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("albedo"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let white = texture_bind_group(device, &texture_layout, &upload_mips(device, queue, &[(1, 1, vec![255, 255, 255, 255])]), &sampler);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("meshes"), source: wgpu::ShaderSource::Wgsl(MESH_SHADER.into()) });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("meshes"),
            bind_group_layouts: &[Some(frame_layout), Some(&texture_layout)],
            ..Default::default()
        });
        let vertex = wgpu::vertex_attr_array![0 => Float32x3, 1 => Snorm8x4, 2 => Float32x2];
        let instance = wgpu::vertex_attr_array![3 => Float32x3, 4 => Float32x3, 5 => Float32x3, 6 => Float32x3, 7 => Float32x4];
        let pipeline_with = |fragment: &str, blending: Option<wgpu::BlendState>| {
            let blend = blending.is_some();
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(if blend { "translucent meshes" } else { "meshes" }),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs"),
                    compilation_options: Default::default(),
                    buffers: &[
                        Some(wgpu::VertexBufferLayout { array_stride: VERTEX_BYTES as u64, step_mode: wgpu::VertexStepMode::Vertex, attributes: &vertex }),
                        Some(wgpu::VertexBufferLayout { array_stride: INSTANCE_BYTES, step_mode: wgpu::VertexStepMode::Instance, attributes: &instance }),
                    ],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fragment),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: blending,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState { cull_mode: None, ..Default::default() },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: depth,
                    depth_write_enabled: Some(!blend),
                    depth_compare: Some(wgpu::CompareFunction::Greater),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let pipeline_for = |blend: bool| pipeline_with("fs", blend.then_some(wgpu::BlendState::ALPHA_BLENDING));
        let pipeline = pipeline_for(false);
        let blend_pipeline = pipeline_for(true);
        let unlit_pipeline = pipeline_with("fs_unlit", None);
        let material_blend_pipeline = pipeline_with("fs_blend", Some(wgpu::BlendState::ALPHA_BLENDING));
        let additive = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add };
        let add_pipeline = pipeline_with("fs_add", Some(wgpu::BlendState { color: additive, alpha: additive }));
        MeshLayer {
            pipeline,
            blend_pipeline,
            unlit_pipeline,
            material_blend_pipeline,
            add_pipeline,
            looks: HashMap::new(),
            texture_layout,
            sampler,
            white,
            meshes: HashMap::new(),
            textures: HashMap::new(),
            world: DrawSet::new(device, "world instances"),
            actors: DrawSet::new(device, "actor instances"),
            translucent: DrawSet::new(device, "translucent instances"),
            gpu_bytes: 0,
        }
    }

    pub(crate) fn add_mesh(&mut self, device: &wgpu::Device, id: u32, vertices: &[u8], indices: &[u32]) {
        let index_bytes: Vec<u8> = indices.iter().flat_map(|i| i.to_le_bytes()).collect();
        let mesh = GpuMesh {
            vertices: device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("mesh vertices"), contents: vertices, usage: wgpu::BufferUsages::VERTEX }),
            indices: device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("mesh indices"), contents: &index_bytes, usage: wgpu::BufferUsages::INDEX }),
        };
        self.gpu_bytes += vertices.len() as u64 + index_bytes.len() as u64;
        if let Some(old) = self.meshes.insert(id, mesh) {
            self.gpu_bytes = self.gpu_bytes.saturating_sub(old.vertices.size() + old.indices.size());
        }
    }

    pub(crate) fn apply(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, jobs: &mut VecDeque<Job>, byte_limit: u64) -> usize {
        let mut spent = 0u64;
        let mut done = 0;
        while spent < byte_limit {
            let Some(job) = jobs.pop_front() else { break };
            done += 1;
            match job {
                Job::Mesh { id, vertices, indices } => {
                    spent += vertices.len() as u64 + indices.len() as u64 * 4;
                    self.add_mesh(device, id, &vertices, &indices);
                }
                Job::Texture { id, mips, look } => {
                    let bytes: u64 = mips.iter().map(|m| m.2.len() as u64).sum();
                    spent += bytes;
                    let view = upload_mips(device, queue, &mips);
                    self.textures.insert(id, texture_bind_group(device, &self.texture_layout, &view, &self.sampler));
                    self.looks.insert(id, look);
                    self.gpu_bytes += bytes;
                }
                Job::DropMesh(id) => {
                    if let Some(old) = self.meshes.remove(&id) {
                        self.gpu_bytes = self.gpu_bytes.saturating_sub(old.vertices.size() + old.indices.size());
                        old.vertices.destroy();
                        old.indices.destroy();
                    }
                }
                Job::DropTexture(id) => {
                    self.textures.remove(&id);
                    self.looks.remove(&id);
                }
            }
        }
        done
    }

    pub(crate) fn set_world(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, instances: &[f32], draws: Vec<Draw>) {
        self.world.set(device, queue, "world instances", instances, draws);
    }

    pub(crate) fn set_actors(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, instances: &[f32], draws: Vec<Draw>) {
        self.actors.set(device, queue, "actor instances", instances, draws);
    }

    pub(crate) fn set_translucent(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, instances: &[f32], draws: Vec<Draw>) {
        self.translucent.set(device, queue, "translucent instances", instances, draws);
    }

    fn look_of(&self, d: &Draw) -> u8 {
        d.texture.and_then(|t| self.looks.get(&t).copied()).unwrap_or(crate::materials::LOOK_LIT)
    }

    fn draw_set(&self, pass: &mut wgpu::RenderPass<'_>, set: &DrawSet) {
        self.draw_looks(pass, set, None);
    }

    /// The draws of `set` whose material has `look` (all of them for `None`).
    fn draw_looks(&self, pass: &mut wgpu::RenderPass<'_>, set: &DrawSet, look: Option<u8>) {
        for d in set.draws.iter().filter(|d| look.is_none_or(|l| self.look_of(d) == l)) {
            let Some(mesh) = self.meshes.get(&d.mesh) else { continue };
            let first = d.first_instance as u64 * INSTANCE_BYTES;
            let end = first + d.instance_count as u64 * INSTANCE_BYTES;
            if d.instance_count == 0 || end > set.capacity {
                continue;
            }
            let texture = d.texture.and_then(|t| self.textures.get(&t)).unwrap_or(&self.white);
            pass.set_bind_group(1, texture, &[]);
            pass.set_vertex_buffer(0, mesh.vertices.slice(..));
            pass.set_vertex_buffer(1, set.buffer.slice(first..end));
            pass.set_index_buffer(mesh.indices.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(d.first_index..d.first_index + d.index_count, 0, 0..d.instance_count);
        }
    }

    /// Draws the streamed island (unless `world` is false, as in the lobby), the actors, then the see-through things.
    pub(crate) fn draw(&self, pass: &mut wgpu::RenderPass<'_>, frame: &wgpu::BindGroup, world: bool) {
        use crate::materials::{LOOK_ADD, LOOK_BLEND, LOOK_LIT, LOOK_UNLIT};
        let sets: Vec<&DrawSet> = if world { vec![&self.world, &self.actors] } else { vec![&self.actors] };
        for (pipeline, look) in [(&self.pipeline, LOOK_LIT), (&self.unlit_pipeline, LOOK_UNLIT), (&self.material_blend_pipeline, LOOK_BLEND), (&self.add_pipeline, LOOK_ADD)] {
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, frame, &[]);
            for set in &sets {
                self.draw_looks(pass, set, Some(look));
            }
        }
        pass.set_pipeline(&self.blend_pipeline);
        pass.set_bind_group(0, frame, &[]);
        self.draw_set(pass, &self.translucent);
    }

    pub(crate) fn counts(&self) -> (usize, usize, usize) {
        (self.meshes.len(), self.textures.len(), self.world.draws.len() + self.actors.draws.len() + self.translucent.draws.len())
    }
}

pub(crate) const MAX_IN_FLIGHT: usize = 24;

pub(crate) struct Live {
    pub streamer: Streamer,
    pub source: Shared,
    pub jobs: VecDeque<Job>,
    pub in_flight: usize,
    pub started_at: f64,
    pub first_mesh_at: Option<f64>,
    pub settled_at: Option<f64>,
    pub errors: Vec<String>,
    pub dirty: bool,
    camera: [f32; 3],
    terrain_bytes: u64,
}

impl Live {
    pub(crate) fn new(source: Shared, config: Config, now: f64) -> Live {
        remote::set_cache_budget(&source, (config.budget / 8).min(192 << 20) as usize);
        Live {
            streamer: Streamer::new(config),
            source,
            jobs: VecDeque::new(),
            in_flight: 0,
            started_at: now,
            first_mesh_at: None,
            settled_at: None,
            errors: Vec::new(),
            dirty: true,
            camera: [0.0; 3],
            terrain_bytes: 0,
        }
    }
}

pub(crate) fn now() -> f64 {
    web_sys::window().and_then(|w| w.performance()).map(|p| p.now()).unwrap_or(0.0)
}

async fn fetch_one(live: Rc<RefCell<Live>>, request: Request) {
    let source = live.borrow().source.clone();
    let result = remote::fetch_request(&source, &request).await;
    let (camera, terrain_bytes) = {
        let mut l = live.borrow_mut();
        l.in_flight = l.in_flight.saturating_sub(1);
        match result {
            Ok(pkg) => l.streamer.add(&request, pkg.as_ref()),
            Err(e) => {
                if l.errors.len() < 20 {
                    l.errors.push(e);
                }
                l.streamer.failed(&request);
            }
        }
        let jobs = l.streamer.take_jobs();
        if jobs.iter().any(|j| matches!(j, Job::Mesh { .. })) && l.first_mesh_at.is_none() {
            l.first_mesh_at = Some(now());
        }
        l.jobs.extend(jobs);
        l.dirty = true;
        (l.camera, l.terrain_bytes)
    };
    pump(&live, camera, terrain_bytes);
}

pub(crate) fn pump(live: &Rc<RefCell<Live>>, camera: [f32; 3], extra_bytes: u64) {
    let requests = {
        let mut l = live.borrow_mut();
        l.camera = camera;
        l.terrain_bytes = extra_bytes;
        l.streamer.extra_bytes = extra_bytes + remote::cache_used(&l.source) as u64;
        let free = MAX_IN_FLIGHT.saturating_sub(l.in_flight);
        let requests = if free > 0 { l.streamer.plan(camera, free) } else { Vec::new() };
        l.in_flight += requests.len();
        let jobs = l.streamer.take_jobs();
        l.jobs.extend(jobs);
        if requests.is_empty() && l.in_flight == 0 && l.jobs.is_empty() && l.settled_at.is_none() {
            l.settled_at = Some(now());
        }
        requests
    };
    for r in requests {
        wasm_bindgen_futures::spawn_local(fetch_one(live.clone(), r));
    }
}

pub(crate) fn stats_json(l: &Live, layer: &MeshLayer, triangles: u64) -> String {
    let fetched = remote::fetched(&l.source);
    let memory = l.streamer.memory();
    let c = l.streamer.counts();
    let (gpu_meshes, gpu_textures, draws) = layer.counts();
    let ms = |t: Option<f64>| t.map(|t| format!("{:.0}", t)).unwrap_or_else(|| "null".into());
    format!(
        concat!(
            "{{\"requests\":{},\"fetched_bytes\":{},\"memory_hits\":{},\"stored_hits\":{},",
            "\"budget_bytes\":{},\"used_bytes\":{},\"mesh_bytes\":{},\"texture_bytes\":{},\"placement_bytes\":{},\"extra_bytes\":{},\"gpu_bytes\":{},",
            "\"meshes_ready\":{},\"meshes_known\":{},\"textures_ready\":{},\"textures_known\":{},\"placements\":{},\"map_levels\":{},",
            "\"gpu_meshes\":{},\"gpu_textures\":{},\"draws\":{},\"triangles\":{},\"in_flight\":{},\"queued_jobs\":{},\"evictions\":{},",
            "\"stream_started_ms\":{:.0},\"first_mesh_ms\":{},\"settled_ms\":{},\"characters\":{},\"bus\":{},\"errors\":{}}}"
        ),
        fetched.requests,
        fetched.bytes,
        fetched.memory_hits,
        fetched.stored_hits,
        l.streamer.config.budget,
        memory.total(),
        memory.meshes,
        memory.textures,
        memory.placements,
        memory.extra,
        layer.gpu_bytes,
        c[0],
        c[1],
        c[2],
        c[3],
        c[4],
        c[5],
        gpu_meshes,
        gpu_textures,
        draws,
        triangles,
        l.in_flight,
        l.jobs.len(),
        l.streamer.evictions,
        l.started_at,
        ms(l.first_mesh_at),
        ms(l.settled_at),
        l.streamer.has_poses(),
        crate::bridge::BUS.iter().all(|p| l.streamer.prop_draws(p, 0, 0).is_some()),
        serde_json::to_string(&l.errors).unwrap_or_else(|_| "[]".into()),
    )
}
