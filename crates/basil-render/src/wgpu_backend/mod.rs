//! wgpu backend. In the browser it runs on WebGL2 (`Backends::GL`); natively it uses Metal,
//! Vulkan, or DX12, which is how the headless render tests run.

use crate::{FrameData, Renderer, ViewMode};
use bytemuck::{Pod, Zeroable};
use wgpu::util::DeviceExt;

const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// Byte order of an offscreen target, as returned by [`WgpuRenderer::read_pixels`]. Both are
/// 8-bit sRGB with alpha; BGRA matches what most native UI toolkits upload without swizzling.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PixelLayout {
    #[default]
    Rgba8,
    Bgra8,
}

impl PixelLayout {
    fn format(self) -> wgpu::TextureFormat {
        match self {
            PixelLayout::Rgba8 => wgpu::TextureFormat::Rgba8UnormSrgb,
            PixelLayout::Bgra8 => wgpu::TextureFormat::Bgra8UnormSrgb,
        }
    }
}
/// Sun shadow map resolution (render mode).
const SHADOW_SIZE: u32 = 2048;

#[derive(Debug, thiserror::Error)]
pub enum RenderError {
    #[error("no suitable GPU adapter: {0}")]
    Adapter(String),
    #[error("could not create GPU device: {0}")]
    Device(String),
    #[error("surface error: {0}")]
    Surface(String),
    #[error("pixel readback failed: {0}")]
    Readback(String),
    /// The surface had no texture to draw into this time (it timed out or is occluded). Nothing
    /// was drawn; try again on the next frame.
    #[error("the surface is not ready; nothing was drawn")]
    NotReady,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Globals {
    view_proj: [[f32; 4]; 4],
    inv_view_proj: [[f32; 4]; 4],
    light_view_proj: [[f32; 4]; 4],
    cam_forward: [f32; 4],
    cam_right: [f32; 4],
    cam_up: [f32; 4],
    grid_a: [f32; 4],
    grid_b: [f32; 4],
    grid_c: [f32; 4],
    marker: [f32; 4],
    target_info: [f32; 4],
    sun: [f32; 4],
    scene: [f32; 4],
    paper: [f32; 4],
    hull: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Vertex {
    pos: [f32; 3],
    normal: [f32; 3],
}

/// Unit cube centered on the origin: 24 vertices (flat normals) and 36 indices, CCW outward.
fn unit_cube() -> (Vec<Vertex>, Vec<u16>) {
    let faces: [([f32; 3], [f32; 3], [f32; 3]); 6] = [
        ([1., 0., 0.], [0., 1., 0.], [0., 0., 1.]),
        ([-1., 0., 0.], [0., -1., 0.], [0., 0., 1.]),
        ([0., 1., 0.], [0., 0., 1.], [1., 0., 0.]),
        ([0., -1., 0.], [0., 0., -1.], [1., 0., 0.]),
        ([0., 0., 1.], [1., 0., 0.], [0., 1., 0.]),
        ([0., 0., -1.], [-1., 0., 0.], [0., 1., 0.]),
    ];
    let mut vertices = Vec::with_capacity(24);
    let mut indices = Vec::with_capacity(36);
    for (n, u, v) in faces {
        let base = vertices.len() as u16;
        for (su, sv) in [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)] {
            let p = |i: usize| 0.5 * n[i] + 0.5 * su * u[i] + 0.5 * sv * v[i];
            vertices.push(Vertex {
                pos: [p(0), p(1), p(2)],
                normal: n,
            });
        }
        indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    (vertices, indices)
}

struct Pipelines {
    /// Inspect mode: washes of display color.
    boxes: wgpu::RenderPipeline,
    /// Inspect mode: faint washes for entities that don't exist at the current time.
    ghosts: wgpu::RenderPipeline,
    /// Wireframe mode: translucent component-colored washes on the nearest faces.
    fill: wgpu::RenderPipeline,
    /// Wireframe mode: depth only, to split visible from hidden lines.
    depth: wgpu::RenderPipeline,
    /// Render mode: shaded, hatched washes.
    lit: wgpu::RenderPipeline,
    /// Render mode: depth-only sun pass.
    shadow: wgpu::RenderPipeline,
    /// Tool handles, always on top.
    overlay: wgpu::RenderPipeline,
    /// See-through entities: far faces, then near faces, blended over everything opaque.
    glass_back: wgpu::RenderPipeline,
    glass_front: wgpu::RenderPipeline,
    paper: wgpu::RenderPipeline,
    ground: wgpu::RenderPipeline,
    grid: wgpu::RenderPipeline,
    marker: wgpu::RenderPipeline,
    /// Ink strokes where visible.
    lines: wgpu::RenderPipeline,
    /// Ink strokes where hidden behind geometry (wireframe hidden lines).
    lines_hidden: wgpu::RenderPipeline,
    /// Ink strokes on top of everything (annotations).
    lines_top: wgpu::RenderPipeline,
    /// A translucent hull over everything (selected group).
    hull: wgpu::RenderPipeline,
    /// Flat overlay triangles (tool handles, snap markers), last and on top.
    sketch: wgpu::RenderPipeline,
}

/// Vertex inputs of a pipeline.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Inputs {
    /// Generated from the vertex index (full-screen and billboard passes).
    None,
    /// Unit cube vertices + `BoxInstance`s.
    Boxes,
    /// `LineInstance`s (quad corners from the vertex index).
    Lines,
    /// Plain triangle positions (the hull overlay).
    Positions,
    /// `SketchVertex`es: position and color.
    Sketch,
}

/// What varies between pipelines; see `WgpuRenderer::build`.
struct PipelineSpec {
    label: &'static str,
    vs: &'static str,
    /// `None` = depth-only (shadow map).
    fs: Option<&'static str>,
    inputs: Inputs,
    /// Writes color (false for depth prepasses).
    color_write: bool,
    topology: wgpu::PrimitiveTopology,
    depth_write: bool,
    depth_compare: wgpu::CompareFunction,
    blend: Option<wgpu::BlendState>,
    cull: Option<wgpu::Face>,
    /// Needs the shadow map bind group.
    lit: bool,
}

enum Target {
    Surface {
        surface: wgpu::Surface<'static>,
        config: wgpu::SurfaceConfiguration,
    },
    Offscreen {
        texture: wgpu::Texture,
    },
}

pub struct WgpuRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    target: Target,
    format: wgpu::TextureFormat,
    /// Target is not sRGB, so shaders must encode their output.
    encode_srgb: bool,
    sample_count: u32,
    width: u32,
    height: u32,
    max_dim: u32,
    globals_buf: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    shadow_bind_group: wgpu::BindGroup,
    shadow_view: wgpu::TextureView,
    pipelines: Pipelines,
    cube_vb: wgpu::Buffer,
    cube_ib: wgpu::Buffer,
    cube_index_count: u32,
    instance_buf: wgpu::Buffer,
    instance_capacity: usize,
    line_buf: wgpu::Buffer,
    line_capacity: usize,
    hull_buf: wgpu::Buffer,
    hull_capacity: usize,
    sketch_buf: wgpu::Buffer,
    sketch_capacity: usize,
    msaa_view: Option<wgpu::TextureView>,
    depth_view: wgpu::TextureView,
    adapter_info: String,
}

async fn request_device(
    adapter: &wgpu::Adapter,
) -> Result<(wgpu::Device, wgpu::Queue), RenderError> {
    adapter
        .request_device(&wgpu::DeviceDescriptor {
            label: Some("basil"),
            required_features: wgpu::Features::empty(),
            // WebGL2 is the baseline; anything that runs there runs everywhere.
            required_limits: wgpu::Limits::downlevel_webgl2_defaults()
                .using_resolution(adapter.limits()),
            ..Default::default()
        })
        .await
        .map_err(|e| RenderError::Device(e.to_string()))
}

impl WgpuRenderer {
    /// A headless renderer that draws into an offscreen texture (tests, thumbnails, servers).
    pub async fn offscreen(width: u32, height: u32) -> Result<Self, RenderError> {
        Self::offscreen_with_layout(width, height, PixelLayout::Rgba8).await
    }

    /// An offscreen renderer whose pixels read back in `layout` byte order (for handing frames
    /// to a native UI toolkit).
    pub async fn offscreen_with_layout(
        width: u32,
        height: u32,
        layout: PixelLayout,
    ) -> Result<Self, RenderError> {
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: None,
                ..Default::default()
            })
            .await
            .map_err(|e| RenderError::Adapter(e.to_string()))?;
        let (device, queue) = request_device(&adapter).await?;
        let format = layout.format();
        let texture = Self::offscreen_texture(&device, format, width.max(1), height.max(1));
        Ok(Self::build(
            &adapter,
            device,
            queue,
            Target::Offscreen { texture },
            format,
            width,
            height,
        ))
    }

    /// A renderer that presents to `surface` (for example a canvas on WebGL2).
    pub async fn with_surface(
        instance: &wgpu::Instance,
        surface: wgpu::Surface<'static>,
        width: u32,
        height: u32,
    ) -> Result<Self, RenderError> {
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: Some(&surface),
                ..Default::default()
            })
            .await
            .map_err(|e| RenderError::Adapter(e.to_string()))?;
        let (device, queue) = request_device(&adapter).await?;
        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| f.is_srgb())
            .or_else(|| caps.formats.first().copied())
            .ok_or_else(|| RenderError::Surface("surface reports no formats".into()))?;
        let mut config = surface
            .get_default_config(&adapter, width.max(1), height.max(1))
            .ok_or_else(|| {
                RenderError::Surface("surface is not supported by the adapter".into())
            })?;
        config.format = format;
        config.present_mode = wgpu::PresentMode::AutoVsync;
        config.alpha_mode = caps
            .alpha_modes
            .first()
            .copied()
            .unwrap_or(wgpu::CompositeAlphaMode::Auto);
        config.view_formats = vec![];
        surface.configure(&device, &config);
        Ok(Self::build(
            &adapter,
            device,
            queue,
            Target::Surface { surface, config },
            format,
            width,
            height,
        ))
    }

    fn offscreen_texture(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
    ) -> wgpu::Texture {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("basil offscreen"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        })
    }

    fn build(
        adapter: &wgpu::Adapter,
        device: wgpu::Device,
        queue: wgpu::Queue,
        target: Target,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
    ) -> Self {
        let msaa_ok = |f: wgpu::TextureFormat| {
            adapter
                .get_texture_format_features(f)
                .flags
                .sample_count_supported(4)
        };
        let sample_count = if msaa_ok(format) && msaa_ok(DEPTH_FORMAT) {
            4
        } else {
            1
        };

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("basil shaders"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders.wgsl").into()),
        });
        let globals_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("globals"),
            size: std::mem::size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("globals"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("globals"),
            layout: &bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: globals_buf.as_entire_binding(),
            }],
        });
        // Group 1: the sun shadow map, used by render-mode pipelines.
        let shadow_view = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("sun shadow map"),
                size: wgpu::Extent3d {
                    width: SHADOW_SIZE,
                    height: SHADOW_SIZE,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: DEPTH_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&wgpu::TextureViewDescriptor::default());
        let shadow_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("shadow compare"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });
        let shadow_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("shadow"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                    count: None,
                },
            ],
        });
        let shadow_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("shadow"),
            layout: &shadow_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&shadow_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&shadow_sampler),
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("basil"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let lit_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("basil lit"),
            bind_group_layouts: &[Some(&bgl), Some(&shadow_bgl)],
            immediate_size: 0,
        });

        let vertex_attrs = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3];
        let instance_attrs = wgpu::vertex_attr_array![
            2 => Float32x3, 3 => Float32x3, 4 => Float32x3, 5 => Float32x2, 6 => Float32x4,
            7 => Float32x4
        ];
        let line_attrs = wgpu::vertex_attr_array![
            0 => Float32x3, 1 => Float32x3, 2 => Float32x4, 3 => Float32x4
        ];
        let position_attrs = wgpu::vertex_attr_array![0 => Float32x3];
        let position_buffers = [Some(wgpu::VertexBufferLayout {
            array_stride: 12,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &position_attrs,
        })];
        let sketch_attrs = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x4];
        let sketch_buffers = [Some(wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<crate::SketchVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &sketch_attrs,
        })];
        let line_buffers = [Some(wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<crate::LineInstance>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &line_attrs,
        })];
        let box_buffers = [
            Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<Vertex>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &vertex_attrs,
            }),
            Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<crate::BoxInstance>() as u64,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &instance_attrs,
            }),
        ];

        let spec = |label: &'static str, vs: &'static str, fs: &'static str| PipelineSpec {
            label,
            vs,
            fs: Some(fs),
            inputs: Inputs::None,
            color_write: true,
            topology: wgpu::PrimitiveTopology::TriangleList,
            depth_write: false,
            depth_compare: wgpu::CompareFunction::Less,
            blend: None,
            cull: None,
            lit: false,
        };
        let make = |p: PipelineSpec| {
            let depth_only = p.fs.is_none();
            let targets = [Some(wgpu::ColorTargetState {
                format,
                blend: p.blend,
                write_mask: if p.color_write {
                    wgpu::ColorWrites::ALL
                } else {
                    wgpu::ColorWrites::empty()
                },
            })];
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(p.label),
                layout: Some(if p.lit { &lit_layout } else { &layout }),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(p.vs),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: match p.inputs {
                        Inputs::None => &[],
                        Inputs::Boxes => &box_buffers,
                        Inputs::Lines => &line_buffers,
                        Inputs::Positions => &position_buffers,
                        Inputs::Sketch => &sketch_buffers,
                    },
                },
                primitive: wgpu::PrimitiveState {
                    topology: p.topology,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode: p.cull,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(p.depth_write),
                    depth_compare: Some(p.depth_compare),
                    stencil: wgpu::StencilState::default(),
                    // Slope-scaled bias against shadow acne (shadow pass only).
                    bias: if depth_only {
                        wgpu::DepthBiasState {
                            constant: 2,
                            slope_scale: 2.0,
                            clamp: 0.0,
                        }
                    } else {
                        wgpu::DepthBiasState::default()
                    },
                }),
                multisample: wgpu::MultisampleState {
                    count: if depth_only { 1 } else { sample_count },
                    mask: !0,
                    alpha_to_coverage_enabled: false,
                },
                fragment: p.fs.map(|fs| wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fs),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &targets,
                }),
                multiview_mask: None,
                cache: None,
            })
        };

        let blend = Some(wgpu::BlendState::ALPHA_BLENDING);
        let back = Some(wgpu::Face::Back);
        let boxes = Inputs::Boxes;
        let line = |label, depth_compare| PipelineSpec {
            inputs: Inputs::Lines,
            blend,
            depth_compare,
            ..spec(label, "vs_line", "fs_line")
        };
        let pipelines = Pipelines {
            boxes: make(PipelineSpec {
                inputs: boxes,
                depth_write: true,
                cull: back,
                ..spec("boxes", "vs_box", "fs_box")
            }),
            ghosts: make(PipelineSpec {
                inputs: boxes,
                blend,
                cull: back,
                ..spec("ghosts", "vs_box", "fs_ghost")
            }),
            fill: make(PipelineSpec {
                inputs: boxes,
                blend,
                cull: back,
                depth_compare: wgpu::CompareFunction::LessEqual,
                ..spec("wire fill", "vs_box", "fs_fill")
            }),
            depth: make(PipelineSpec {
                inputs: boxes,
                depth_write: true,
                color_write: false,
                cull: back,
                ..spec("wire depth", "vs_box", "fs_depth")
            }),
            lit: make(PipelineSpec {
                inputs: boxes,
                depth_write: true,
                cull: back,
                lit: true,
                ..spec("lit boxes", "vs_box", "fs_box_lit")
            }),
            shadow: make(PipelineSpec {
                inputs: boxes,
                fs: None,
                depth_write: true,
                ..spec("sun shadow", "vs_shadow", "")
            }),
            overlay: make(PipelineSpec {
                inputs: boxes,
                cull: back,
                depth_compare: wgpu::CompareFunction::Always,
                ..spec("overlay", "vs_box", "fs_overlay")
            }),
            glass_back: make(PipelineSpec {
                inputs: boxes,
                blend,
                cull: Some(wgpu::Face::Front),
                depth_compare: wgpu::CompareFunction::LessEqual,
                ..spec("glass (far faces)", "vs_box", "fs_glass")
            }),
            glass_front: make(PipelineSpec {
                inputs: boxes,
                blend,
                cull: back,
                depth_compare: wgpu::CompareFunction::LessEqual,
                ..spec("glass (near faces)", "vs_box", "fs_glass")
            }),
            paper: make(PipelineSpec {
                depth_compare: wgpu::CompareFunction::Always,
                ..spec("paper", "vs_paper", "fs_paper")
            }),
            ground: make(PipelineSpec {
                depth_write: true,
                lit: true,
                ..spec("ground", "vs_ground", "fs_ground")
            }),
            grid: make(PipelineSpec {
                blend,
                ..spec("grid", "vs_grid", "fs_grid")
            }),
            marker: make(PipelineSpec {
                blend,
                depth_compare: wgpu::CompareFunction::Always,
                ..spec("pivot marker", "vs_marker", "fs_marker")
            }),
            lines: make(line("ink", wgpu::CompareFunction::LessEqual)),
            lines_hidden: make(line("hidden ink", wgpu::CompareFunction::Greater)),
            lines_top: make(line("annotation ink", wgpu::CompareFunction::Always)),
            hull: make(PipelineSpec {
                inputs: Inputs::Positions,
                blend,
                cull: back,
                depth_compare: wgpu::CompareFunction::Always,
                ..spec("hull", "vs_hull", "fs_hull")
            }),
            sketch: make(PipelineSpec {
                inputs: Inputs::Sketch,
                blend,
                depth_compare: wgpu::CompareFunction::Always,
                ..spec("sketch", "vs_sketch", "fs_sketch")
            }),
        };

        let (cube_vertices, cube_indices) = unit_cube();
        let cube_vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("cube vertices"),
            contents: bytemuck::cast_slice(&cube_vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let cube_ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("cube indices"),
            contents: bytemuck::cast_slice(&cube_indices),
            usage: wgpu::BufferUsages::INDEX,
        });
        let instance_capacity = 64;
        let instance_buf = Self::instance_buffer(&device, instance_capacity);
        let line_capacity = 256;
        let line_buf = Self::line_buffer(&device, line_capacity);
        let hull_capacity = 256;
        let hull_buf = Self::hull_buffer(&device, hull_capacity);
        let sketch_capacity = 1024;
        let sketch_buf = Self::sketch_buffer(&device, sketch_capacity);

        let info = adapter.get_info();
        let max_dim = device.limits().max_texture_dimension_2d;
        let (width, height) = (width.clamp(1, max_dim), height.clamp(1, max_dim));
        let (msaa_view, depth_view) =
            Self::attachments(&device, format, sample_count, width, height);
        WgpuRenderer {
            device,
            queue,
            target,
            format,
            encode_srgb: !format.is_srgb(),
            sample_count,
            width,
            height,
            max_dim,
            globals_buf,
            bind_group,
            shadow_bind_group,
            shadow_view,
            pipelines,
            cube_vb,
            cube_ib,
            cube_index_count: cube_indices.len() as u32,
            instance_buf,
            instance_capacity,
            line_buf,
            line_capacity,
            hull_buf,
            hull_capacity,
            sketch_buf,
            sketch_capacity,
            msaa_view,
            depth_view,
            adapter_info: format!("{} ({:?})", info.name, info.backend),
        }
    }

    fn instance_buffer(device: &wgpu::Device, capacity: usize) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("box instances"),
            size: (capacity * std::mem::size_of::<crate::BoxInstance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    fn hull_buffer(device: &wgpu::Device, capacity: usize) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("hull triangles"),
            size: (capacity * 12) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    fn sketch_buffer(device: &wgpu::Device, capacity: usize) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sketch triangles"),
            size: (capacity * std::mem::size_of::<crate::SketchVertex>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    fn line_buffer(device: &wgpu::Device, capacity: usize) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ink strokes"),
            size: (capacity * std::mem::size_of::<crate::LineInstance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    fn attachments(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        sample_count: u32,
        width: u32,
        height: u32,
    ) -> (Option<wgpu::TextureView>, wgpu::TextureView) {
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let make = |label, format| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size,
                    mip_level_count: 1,
                    sample_count,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                    view_formats: &[],
                })
                .create_view(&wgpu::TextureViewDescriptor::default())
        };
        let msaa = (sample_count > 1).then(|| make("msaa color", format));
        (msaa, make("depth", DEPTH_FORMAT))
    }

    /// Adapter name and backend, for diagnostics.
    pub fn adapter_info(&self) -> &str {
        &self.adapter_info
    }

    pub fn sample_count(&self) -> u32 {
        self.sample_count
    }

    fn globals(&self, frame: &FrameData) -> Globals {
        let v4 = |v: glam::Vec3| [v.x, v.y, v.z, 0.0];
        let (grid_a, grid_b, grid_c) = match frame.grid {
            Some(g) => (
                [g.eye_mod[0], g.eye_mod[1], g.minor, g.eye_height],
                [g.origin_rel[0], g.origin_rel[1], g.fade_distance, g.extent],
                [g.lod_fade, 1.0, 0.0, 0.0],
            ),
            None => ([0.0; 4], [0.0; 4], [0.0; 4]),
        };
        let marker = frame.marker.map_or([0.0; 4], |m| {
            [m.offset[0], m.offset[1], m.offset[2], m.size]
        });
        let (light_view_proj, sun) = match frame.shadow {
            Some(s) => (s.light_view_proj, [s.sun.x, s.sun.y, s.sun.z, 1.0]),
            None => {
                let sun = crate::SUN_DIRECTION.normalize();
                (glam::Mat4::IDENTITY, [sun.x, sun.y, sun.z, 0.0])
            }
        };
        let ground_extent = (frame.eye_height.abs() * 100.0).max(2000.0);
        Globals {
            view_proj: frame.view_proj.to_cols_array_2d(),
            inv_view_proj: frame.inv_view_proj.to_cols_array_2d(),
            light_view_proj: light_view_proj.to_cols_array_2d(),
            cam_forward: v4(frame.forward),
            cam_right: v4(frame.right),
            cam_up: v4(frame.up),
            grid_a,
            grid_b,
            grid_c,
            marker,
            target_info: [
                self.width as f32,
                self.height as f32,
                if self.encode_srgb { 1.0 } else { 0.0 },
                // Physical pixels per logical pixel: line widths are given in logical pixels.
                (self.width as f32 / frame.viewport[0].max(1.0)).clamp(0.25, 8.0),
            ],
            sun,
            scene: [
                frame.eye_height,
                ground_extent,
                if frame.wire_fill { 1.0 } else { 0.0 },
                0.0,
            ],
            paper: [
                frame.background[0],
                frame.background[1],
                frame.background[2],
                1.0,
            ],
            hull: frame.hull_color,
        }
    }

    fn clear_color(&self, srgb: [f32; 3]) -> wgpu::Color {
        let conv = |c: f32| {
            let c = c as f64;
            if self.encode_srgb {
                c
            } else if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        wgpu::Color {
            r: conv(srgb[0]),
            g: conv(srgb[1]),
            b: conv(srgb[2]),
            a: 1.0,
        }
    }

    fn draw(&mut self, frame: &FrameData, target: &wgpu::TextureView) {
        self.queue.write_buffer(
            &self.globals_buf,
            0,
            bytemuck::bytes_of(&self.globals(frame)),
        );
        // Solid (or wireframe) boxes, then ghosts, then overlay, then glass, in one instance
        // buffer.
        let (n, ghosts, overlay) = (frame.boxes.len(), frame.ghosts.len(), frame.overlay.len());
        let glass = frame.glass.len();
        let total = n + ghosts + overlay + glass;
        if total > self.instance_capacity {
            self.instance_capacity = total.next_power_of_two();
            self.instance_buf = Self::instance_buffer(&self.device, self.instance_capacity);
        }
        let stride = std::mem::size_of::<crate::BoxInstance>() as u64;
        for (start, items) in [
            (0, &frame.boxes),
            (n, &frame.ghosts),
            (n + ghosts, &frame.overlay),
            (n + ghosts + overlay, &frame.glass),
        ] {
            if !items.is_empty() {
                self.queue.write_buffer(
                    &self.instance_buf,
                    start as u64 * stride,
                    bytemuck::cast_slice(items),
                );
            }
        }
        let instances = (total.max(1) as u64) * stride;

        // Ink strokes: visible outlines, hidden outlines, ghost outlines, annotations, hull.
        let line_sets = [
            &frame.edges,
            &frame.hidden_edges,
            &frame.ghost_edges,
            &frame.annotations,
            &frame.hull_edges,
        ];
        let line_total: usize = line_sets.iter().map(|l| l.len()).sum();
        if line_total > self.line_capacity {
            self.line_capacity = line_total.next_power_of_two();
            self.line_buf = Self::line_buffer(&self.device, self.line_capacity);
        }
        let line_stride = std::mem::size_of::<crate::LineInstance>() as u64;
        let mut ranges = [0..0u32, 0..0, 0..0, 0..0, 0..0];
        let mut at = 0usize;
        for (i, set) in line_sets.iter().enumerate() {
            if !set.is_empty() {
                self.queue.write_buffer(
                    &self.line_buf,
                    at as u64 * line_stride,
                    bytemuck::cast_slice(set),
                );
            }
            ranges[i] = at as u32..(at + set.len()) as u32;
            at += set.len();
        }
        let [edges, hidden_edges, ghost_edges, annotations, hull_edges] = ranges;
        let line_bytes = (line_total.max(1) as u64) * line_stride;
        let hull_vertices = frame.hull.len();
        if hull_vertices > self.hull_capacity {
            self.hull_capacity = hull_vertices.next_power_of_two();
            self.hull_buf = Self::hull_buffer(&self.device, self.hull_capacity);
        }
        if hull_vertices > 0 {
            self.queue
                .write_buffer(&self.hull_buf, 0, bytemuck::cast_slice(&frame.hull));
        }
        let sketch_vertices = frame.sketch.len();
        if sketch_vertices > self.sketch_capacity {
            self.sketch_capacity = sketch_vertices.next_power_of_two();
            self.sketch_buf = Self::sketch_buffer(&self.device, self.sketch_capacity);
        }
        if sketch_vertices > 0 {
            self.queue
                .write_buffer(&self.sketch_buf, 0, bytemuck::cast_slice(&frame.sketch));
        }

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("frame"),
            });

        // Sun shadow map (render mode).
        if frame.mode == ViewMode::Render && frame.shadow.is_some() && n > 0 {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("sun shadow"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.shadow_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.set_pipeline(&self.pipelines.shadow);
            pass.set_vertex_buffer(0, self.cube_vb.slice(..));
            pass.set_vertex_buffer(1, self.instance_buf.slice(..instances));
            pass.set_index_buffer(self.cube_ib.slice(..), wgpu::IndexFormat::Uint16);
            pass.draw_indexed(0..self.cube_index_count, 0, 0..n as u32);
        }

        {
            let (view, resolve_target) = match &self.msaa_view {
                Some(msaa) => (msaa, Some(target)),
                None => (target, None),
            };
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("scene"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(self.clear_color(frame.background)),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, &self.bind_group, &[]);
            let p = &self.pipelines;
            let solid = |pass: &mut wgpu::RenderPass<'_>,
                         pipeline: &wgpu::RenderPipeline,
                         range: std::ops::Range<u32>| {
                if range.is_empty() {
                    return;
                }
                pass.set_pipeline(pipeline);
                pass.set_vertex_buffer(0, self.cube_vb.slice(..));
                pass.set_vertex_buffer(1, self.instance_buf.slice(..instances));
                pass.set_index_buffer(self.cube_ib.slice(..), wgpu::IndexFormat::Uint16);
                pass.draw_indexed(0..self.cube_index_count, 0, range);
            };
            let strokes = |pass: &mut wgpu::RenderPass<'_>,
                           pipeline: &wgpu::RenderPipeline,
                           range: std::ops::Range<u32>| {
                if range.is_empty() {
                    return;
                }
                pass.set_pipeline(pipeline);
                pass.set_vertex_buffer(0, self.line_buf.slice(..line_bytes));
                pass.draw(0..6, range);
            };
            let grid = |pass: &mut wgpu::RenderPass<'_>| {
                if frame.grid.is_some() {
                    pass.set_pipeline(&p.grid);
                    pass.draw(0..6, 0..1);
                }
            };
            let boxes = 0..n as u32;

            // The sheet of paper under every mode.
            pass.set_pipeline(&p.paper);
            pass.draw(0..3, 0..1);
            match frame.mode {
                ViewMode::Inspect => {
                    solid(&mut pass, &p.boxes, boxes);
                    grid(&mut pass);
                    solid(&mut pass, &p.ghosts, n as u32..(n + ghosts) as u32);
                    strokes(&mut pass, &p.lines, ghost_edges);
                    strokes(&mut pass, &p.lines, edges);
                }
                ViewMode::Render => {
                    pass.set_bind_group(1, &self.shadow_bind_group, &[]);
                    pass.set_pipeline(&p.ground);
                    pass.draw(0..6, 0..1);
                    solid(&mut pass, &p.lit, boxes);
                    strokes(&mut pass, &p.lines, edges);
                }
                ViewMode::Wireframe => {
                    // X-ray: the grid shows through everything.
                    grid(&mut pass);
                    solid(&mut pass, &p.depth, boxes.clone());
                    solid(&mut pass, &p.fill, boxes);
                    strokes(&mut pass, &p.lines_hidden, hidden_edges);
                    strokes(&mut pass, &p.lines, edges);
                }
            }
            // Glass over everything opaque and every outline (which shows through it, tinted).
            let panes = (n + ghosts + overlay) as u32..total as u32;
            solid(&mut pass, &p.glass_back, panes.clone());
            solid(&mut pass, &p.glass_front, panes);
            if frame.marker.is_some() {
                pass.set_pipeline(&p.marker);
                pass.draw(0..6, 0..1);
            }
            if hull_vertices > 0 {
                pass.set_pipeline(&p.hull);
                pass.set_vertex_buffer(0, self.hull_buf.slice(..(hull_vertices as u64 * 12)));
                pass.draw(0..hull_vertices as u32, 0..1);
            }
            strokes(&mut pass, &p.lines_top, hull_edges);
            strokes(&mut pass, &p.lines_top, annotations);
            solid(
                &mut pass,
                &p.overlay,
                (n + ghosts) as u32..(n + ghosts + overlay) as u32,
            );
            if sketch_vertices > 0 {
                let bytes = (sketch_vertices * std::mem::size_of::<crate::SketchVertex>()) as u64;
                pass.set_pipeline(&p.sketch);
                pass.set_vertex_buffer(0, self.sketch_buf.slice(..bytes));
                pass.draw(0..sketch_vertices as u32, 0..1);
            }
        }
        self.queue.submit([encoder.finish()]);
    }

    /// Read back the offscreen target as tightly packed 8-bit sRGB pixels in the renderer's
    /// [`PixelLayout`] (RGBA unless created otherwise), rows top to bottom. Native only; blocks
    /// until the GPU finishes.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn read_pixels(&self) -> Result<Vec<u8>, RenderError> {
        let Target::Offscreen { texture } = &self.target else {
            return Err(RenderError::Readback(
                "only offscreen renderers can read back".into(),
            ));
        };
        let (w, h) = (self.width, self.height);
        let unpadded = w * 4;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded = unpadded.div_ceil(align) * align;
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: (padded * h) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded),
                    rows_per_image: Some(h),
                },
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit([encoder.finish()]);
        let slice = buffer.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|e| RenderError::Readback(e.to_string()))?;
        rx.recv()
            .map_err(|e| RenderError::Readback(e.to_string()))?
            .map_err(|e| RenderError::Readback(e.to_string()))?;
        let mut out = Vec::with_capacity((unpadded * h) as usize);
        {
            let data = slice
                .get_mapped_range()
                .map_err(|e| RenderError::Readback(format!("{e:?}")))?;
            for row in data.chunks(padded as usize) {
                out.extend_from_slice(&row[..unpadded as usize]);
            }
        }
        buffer.unmap();
        Ok(out)
    }
}

impl Renderer for WgpuRenderer {
    fn resize(&mut self, width: u32, height: u32) {
        let (width, height) = (width.clamp(1, self.max_dim), height.clamp(1, self.max_dim));
        if (width, height) == (self.width, self.height) {
            return;
        }
        self.width = width;
        self.height = height;
        match &mut self.target {
            Target::Surface { surface, config } => {
                config.width = width;
                config.height = height;
                surface.configure(&self.device, config);
            }
            Target::Offscreen { texture } => {
                *texture = Self::offscreen_texture(&self.device, self.format, width, height);
            }
        }
        let (msaa, depth) =
            Self::attachments(&self.device, self.format, self.sample_count, width, height);
        self.msaa_view = msaa;
        self.depth_view = depth;
    }

    fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    fn render(&mut self, frame: &FrameData) -> Result<(), RenderError> {
        match &self.target {
            Target::Offscreen { texture } => {
                let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
                self.draw(frame, &view);
                Ok(())
            }
            Target::Surface { surface, config } => {
                let mut acquired = surface.get_current_texture();
                if matches!(
                    acquired,
                    wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost
                ) {
                    surface.configure(&self.device, config);
                    acquired = surface.get_current_texture();
                }
                let surface_texture = match acquired {
                    wgpu::CurrentSurfaceTexture::Success(t)
                    | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
                    wgpu::CurrentSurfaceTexture::Timeout
                    | wgpu::CurrentSurfaceTexture::Occluded => {
                        return Err(RenderError::NotReady);
                    }
                    _ => {
                        return Err(RenderError::Surface(
                            "could not acquire a surface texture".into(),
                        ));
                    }
                };
                let view = surface_texture
                    .texture
                    .create_view(&wgpu::TextureViewDescriptor::default());
                self.draw(frame, &view);
                self.queue.present(surface_texture);
                Ok(())
            }
        }
    }
}
