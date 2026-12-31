//! Native `wgpu` WGSL fragment shaders for the fullscreen Stage living light
//! (`FlowShader` / `FlowGridShader`) and the main-window / miniplayer ambient
//! artwork wash (`GlowShader`).

use std::collections::HashMap;
use std::num::NonZeroU64;
use std::sync::atomic::{AtomicU64, Ordering};

use bytemuck::{Pod, Zeroable};
use iced::advanced::image::Id as ImageId;
use iced::widget::{image, shader};
use iced::{Color, Element, Length, Rectangle, mouse, wgpu};

const INITIAL_UNIFORM_SLOTS: usize = 8;

/// Default brightness scalar for `FlowShader` matching Electron `LivingLight.vue` (`dim = 0.62`).
pub const DEFAULT_FLOW_DIM: f32 = 0.62;

static NEXT_INSTANCE_ID: AtomicU64 = AtomicU64::new(1);

pub(crate) fn next_instance_id() -> u64 {
    NEXT_INSTANCE_ID.fetch_add(1, Ordering::Relaxed)
}

/// Converts an `iced::Color` (sRGB RGBA) into a `[f32; 4]` uniform-ready color.
#[inline]
pub fn color_to_f32(c: Color) -> [f32; 4] {
    [c.r, c.g, c.b, c.a]
}

/// Creates a full-bleed `FlowShader` element for the Stage living-light backdrop.
pub fn flow_widget<Message: 'static>(shader_state: FlowShader) -> Element<'static, Message> {
    shader(shader_state)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

/// Creates a full-bleed `FlowShader` element driven by actual `8x8` blurred album-sleeve
/// color grids (`grid_a` -> `grid_b` crossfaded by `shader_state.blend`), falling back
/// smoothly to a rich 3-color field synthesized from `colors_a` / `colors_b` whenever
/// either grid is `None`.
pub fn flow_widget_with_grids<Message: 'static>(
    shader_state: FlowShader,
    grid_a: Option<[[f32; 4]; 64]>,
    grid_b: Option<[[f32; 4]; 64]>,
) -> Element<'static, Message> {
    shader(shader_state.with_grids(grid_a, grid_b))
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

/// Creates a full-bleed `GlowShader` element for the ambient window/miniplayer backdrop.
pub fn glow_widget<Message: 'static>(shader_state: GlowShader) -> Element<'static, Message> {
    shader(shader_state)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

#[inline]
fn sanitize_unit(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

#[inline]
fn sanitize_dim(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 2.0)
    } else {
        DEFAULT_FLOW_DIM
    }
}

#[inline]
fn sanitize_time(t: f32) -> f32 {
    if t.is_finite() { t } else { 0.0 }
}

#[inline]
fn sanitize_color(c: [f32; 4]) -> [f32; 4] {
    [
        sanitize_unit(c[0]),
        sanitize_unit(c[1]),
        sanitize_unit(c[2]),
        sanitize_unit(c[3]),
    ]
}

#[inline]
fn sanitize_palette(colors: [[f32; 4]; 3]) -> [[f32; 4]; 3] {
    [
        sanitize_color(colors[0]),
        sanitize_color(colors[1]),
        sanitize_color(colors[2]),
    ]
}

fn sanitize_grid(grid: [[f32; 4]; 64]) -> [[f32; 4]; 64] {
    std::array::from_fn(|i| sanitize_color(grid[i]))
}

/// Synthesizes a rich `8x8` multi-tonal color grid from a 3-color palette so `FLOW_WGSL`
/// produces velvety ink-in-water folds even before a real album-sleeve grid is decoded.
pub fn synthesize_flow_grid(colors: [[f32; 4]; 3]) -> [[f32; 4]; 64] {
    let p = sanitize_palette(colors);
    let c0 = p[0];
    let c1 = p[1];
    let c2 = p[2];

    // Deep tonal shadow pocket and lifted warm highlight for natural sleeve contrast.
    let shadow = [
        (c0[0] * 0.36).clamp(0.0, 1.0),
        (c0[1] * 0.36).clamp(0.0, 1.0),
        (c0[2] * 0.36).clamp(0.0, 1.0),
    ];
    let lift = [
        ((c0[0] * 0.65 + c1[0] * 0.35) * 1.28).clamp(0.0, 1.0),
        ((c0[1] * 0.65 + c1[1] * 0.35) * 1.28).clamp(0.0, 1.0),
        ((c0[2] * 0.65 + c1[2] * 0.35) * 1.28).clamp(0.0, 1.0),
    ];

    let mut grid = [[0.0_f32; 4]; 64];
    for gy in 0..8 {
        let v = (gy as f32 + 0.5) / 8.0;
        for gx in 0..8 {
            let u = (gx as f32 + 0.5) / 8.0;

            let d0 = (u - 0.30).powi(2) + (v - 0.32).powi(2);
            let d1 = (u - 0.76).powi(2) + (v - 0.28).powi(2);
            let d2 = (u - 0.64).powi(2) + (v - 0.76).powi(2);
            let d3 = (u - 0.20).powi(2) + (v - 0.78).powi(2);
            let d4 = (u - 0.50).powi(2) + (v - 0.48).powi(2);

            let w0 = (-d0 * 5.0).exp() * 1.15;
            let w1 = (-d1 * 5.4).exp() * 1.05;
            let w2 = (-d2 * 5.2).exp() * 1.00;
            let w3 = (-d3 * 4.8).exp() * 0.95;
            let w4 = (-d4 * 6.5).exp() * 0.75;
            let inv_sum = 1.0 / (w0 + w1 + w2 + w3 + w4).max(0.0001);

            let mut rgb = [0.0_f32; 3];
            for (ch, dst) in rgb.iter_mut().enumerate() {
                *dst =
                    ((c0[ch] * w0 + c1[ch] * w1 + c2[ch] * w2 + shadow[ch] * w3 + lift[ch] * w4)
                        * inv_sum)
                        .clamp(0.0, 1.0);
            }

            // Gentle luma-preserving saturation boost matching glow.ts's vivid sleeve feel
            // while keeping neutral grey fallback seeds calm.
            let luma = 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
            grid[gy * 8 + gx] = [
                (luma + (rgb[0] - luma) * 1.35).clamp(0.0, 1.0),
                (luma + (rgb[1] - luma) * 1.35).clamp(0.0, 1.0),
                (luma + (rgb[2] - luma) * 1.35).clamp(0.0, 1.0),
                1.0,
            ];
        }
    }
    grid
}

#[inline]
fn align_up(value: u32, alignment: u32) -> u32 {
    let align = alignment.max(1);
    value.div_ceil(align) * align
}

#[inline]
pub(crate) fn physical_dimensions(bounds: &Rectangle, viewport: &shader::Viewport) -> [f32; 2] {
    let scale = viewport.scale_factor();
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let w = (bounds.width * scale).max(1.0);
    let h = (bounds.height * scale).max(1.0);
    [
        if w.is_finite() { w } else { 1.0 },
        if h.is_finite() { h } else { 1.0 },
    ]
}

/// Dynamic uniform buffer pool allowing multiple shader instances in the same
/// frame or across windows to bind independent uniforms without overwriting
/// each other between `prepare` and `draw`.
pub(crate) struct UniformPool<U: Pod> {
    buffer: wgpu::Buffer,
    pub(crate) bind_group_layout: wgpu::BindGroupLayout,
    pub(crate) bind_group: wgpu::BindGroup,
    stride: u32,
    capacity: usize,
    staged: Vec<U>,
    offsets: HashMap<u64, u32>,
    label: &'static str,
}

impl<U: Pod> UniformPool<U> {
    pub(crate) fn new(device: &wgpu::Device, label: &'static str) -> Self {
        let uniform_size = std::mem::size_of::<U>() as u32;
        let min_align = device.limits().min_uniform_buffer_offset_alignment;
        let stride = align_up(uniform_size, min_align);
        let capacity = INITIAL_UNIFORM_SLOTS;

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some(label),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: NonZeroU64::new(u64::from(uniform_size)),
                },
                count: None,
            }],
        });

        let (buffer, bind_group) =
            Self::allocate_buffer(device, &bind_group_layout, stride, capacity, label);

        Self {
            buffer,
            bind_group_layout,
            bind_group,
            stride,
            capacity,
            staged: Vec::with_capacity(capacity),
            offsets: HashMap::with_capacity(capacity),
            label,
        }
    }

    fn allocate_buffer(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        stride: u32,
        capacity: usize,
        label: &'static str,
    ) -> (wgpu::Buffer, wgpu::BindGroup) {
        let uniform_size = std::mem::size_of::<U>() as u64;
        let total_size = u64::from(stride) * (capacity as u64);

        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: total_size,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &buffer,
                    offset: 0,
                    size: NonZeroU64::new(uniform_size),
                }),
            }],
        });

        (buffer, bind_group)
    }

    pub(crate) fn prepare_slot(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        instance_id: u64,
        data: U,
    ) {
        if let Some(&offset) = self.offsets.get(&instance_id) {
            let slot = (offset / self.stride) as usize;
            if let Some(entry) = self.staged.get_mut(slot) {
                *entry = data;
            }
            queue.write_buffer(&self.buffer, u64::from(offset), bytemuck::bytes_of(&data));
            return;
        }

        let slot = self.staged.len();
        self.staged.push(data);

        if slot >= self.capacity {
            let new_capacity = (self.capacity * 2).max(slot + 1);
            let (buffer, bind_group) = Self::allocate_buffer(
                device,
                &self.bind_group_layout,
                self.stride,
                new_capacity,
                self.label,
            );
            self.buffer = buffer;
            self.bind_group = bind_group;
            self.capacity = new_capacity;

            for (idx, item) in self.staged.iter().enumerate() {
                let offset = u64::from(self.stride) * (idx as u64);
                queue.write_buffer(&self.buffer, offset, bytemuck::bytes_of(item));
            }
        } else {
            let offset = u64::from(self.stride) * (slot as u64);
            queue.write_buffer(&self.buffer, offset, bytemuck::bytes_of(&data));
        }

        let byte_offset = self.stride * (slot as u32);
        self.offsets.insert(instance_id, byte_offset);
    }

    pub(crate) fn offset_for(&self, instance_id: u64) -> Option<u32> {
        self.offsets.get(&instance_id).copied()
    }

    pub(crate) fn trim(&mut self) {
        self.staged.clear();
        self.offsets.clear();
    }
}

pub(crate) fn build_fullscreen_pipeline(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    bind_group_layouts: &[&wgpu::BindGroupLayout],
    wgsl_source: &str,
    label: &'static str,
) -> wgpu::RenderPipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(wgsl_source.into()),
    });

    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts,
        push_constant_ranges: &[],
    });

    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_main"),
            buffers: &[],
            compilation_options: Default::default(),
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs_main"),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: Default::default(),
        }),
        multiview: None,
        cache: None,
    })
}

// ============================================================================
// FlowShader — Fullscreen Stage Living Light (exact `flow.ts` ink-in-water port)
// ============================================================================

/// Fullscreen Stage living-light shader program.
///
/// Ports Electron `flow.ts` verbatim into WGSL: 4-iteration domain-warped ink-in-water
/// flow sampling a smooth bicubic `8x8` blurred album-sleeve color grid (or a rich
/// synthesized field from `colors_a`/`colors_b` when grids aren't supplied), swelling
/// from the center with `bass`, glowing with `folds` and `energy`, dimming white sleeves
/// for lyric legibility, and finishing with subtle vignette and `1/160` film grain.
#[derive(Debug, Clone)]
pub struct FlowShader {
    pub colors_a: [[f32; 4]; 3],
    pub colors_b: [[f32; 4]; 3],
    pub blend: f32,
    pub time: f32,
    pub bass: f32,
    pub energy: f32,
    pub dark: bool,
}

impl Default for FlowShader {
    fn default() -> Self {
        let fallback = [
            [0.18, 0.14, 0.28, 1.0],
            [0.10, 0.18, 0.26, 1.0],
            [0.24, 0.12, 0.18, 1.0],
        ];
        Self {
            colors_a: fallback,
            colors_b: fallback,
            blend: 1.0,
            time: 0.0,
            bass: 0.0,
            energy: 0.0,
            dark: true,
        }
    }
}

impl FlowShader {
    /// Attaches optional `8x8` blurred album-sleeve color grids (`grid_a` -> `grid_b`)
    /// for direct ink-in-water sleeve texture sampling while sharing the same GPU pipeline.
    pub fn with_grids(
        self,
        grid_a: Option<[[f32; 4]; 64]>,
        grid_b: Option<[[f32; 4]; 64]>,
    ) -> FlowGridShader {
        FlowGridShader {
            flow: self,
            grid_a,
            grid_b,
            dim: None,
        }
    }
}

/// Sleeve-grid-backed variant of [`FlowShader`] sharing the exact same [`FlowPipeline`].
#[derive(Debug, Clone, Default)]
pub struct FlowGridShader {
    pub flow: FlowShader,
    pub grid_a: Option<[[f32; 4]; 64]>,
    pub grid_b: Option<[[f32; 4]; 64]>,
    /// Optional override for `flow.ts`'s `dim` uniform (defaults to [`DEFAULT_FLOW_DIM`] = `0.62`).
    pub dim: Option<f32>,
}

/// GPU primitive produced per frame by [`FlowShader`] and [`FlowGridShader`].
#[derive(Debug, Clone)]
pub struct FlowPrimitive {
    instance_id: u64,
    colors_a: [[f32; 4]; 3],
    colors_b: [[f32; 4]; 3],
    grid_a: Option<[[f32; 4]; 64]>,
    grid_b: Option<[[f32; 4]; 64]>,
    blend: f32,
    time: f32,
    bass: f32,
    energy: f32,
    dark: bool,
    dim: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct FlowUniforms {
    grid_a: [[f32; 4]; 64],
    grid_b: [[f32; 4]; 64],
    // [blend, time, bass, energy]
    params: [f32; 4],
    // [width, height, dark (1.0/0.0), is_srgb (1.0/0.0)]
    viewport: [f32; 4],
    // [dim, 0.0, 0.0, 0.0]
    extra: [f32; 4],
}

impl FlowUniforms {
    fn from_primitive(primitive: &FlowPrimitive, dimensions: [f32; 2], is_srgb: bool) -> Self {
        let grid_a = match primitive.grid_a {
            Some(grid) => sanitize_grid(grid),
            None => synthesize_flow_grid(primitive.colors_a),
        };
        let grid_b = match primitive.grid_b {
            Some(grid) => sanitize_grid(grid),
            None => synthesize_flow_grid(primitive.colors_b),
        };
        Self {
            grid_a,
            grid_b,
            params: [
                sanitize_unit(primitive.blend),
                sanitize_time(primitive.time),
                sanitize_unit(primitive.bass),
                sanitize_unit(primitive.energy),
            ],
            viewport: [
                dimensions[0],
                dimensions[1],
                if primitive.dark { 1.0 } else { 0.0 },
                if is_srgb { 1.0 } else { 0.0 },
            ],
            extra: [sanitize_dim(primitive.dim), 0.0, 0.0, 0.0],
        }
    }
}

/// Shared `wgpu` pipeline state for [`FlowPrimitive`].
pub struct FlowPipeline {
    render_pipeline: wgpu::RenderPipeline,
    uniforms: UniformPool<FlowUniforms>,
    is_srgb: bool,
}

const FLOW_WGSL: &str = r#"
struct FlowUniforms {
    grid_a: array<vec4<f32>, 64>,
    grid_b: array<vec4<f32>, 64>,
    // x = blend (0..1), y = time (s), z = bass (0..1), w = energy (0..1)
    params: vec4<f32>,
    // x = width (px), y = height (px), z = dark (1.0/0.0), w = is_srgb (1.0/0.0)
    viewport: vec4<f32>,
    // x = dim (default 0.62), y/z/w = reserved
    extra: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> u: FlowUniforms;

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VertexOutput {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0,  1.0),
        vec2<f32>(-1.0, -3.0),
        vec2<f32>( 3.0,  1.0),
    );
    var uvs = array<vec2<f32>, 3>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(0.0, 2.0),
        vec2<f32>(2.0, 0.0),
    );
    var out: VertexOutput;
    out.clip_position = vec4<f32>(positions[idx], 0.0, 1.0);
    out.uv = uvs[idx];
    return out;
}

fn srgb_channel_to_linear(v: f32) -> f32 {
    if (v < 0.04045) {
        return v / 12.92;
    }
    return pow((v + 0.055) / 1.055, 2.4);
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    let s = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
    return vec3<f32>(
        srgb_channel_to_linear(s.r),
        srgb_channel_to_linear(s.g),
        srgb_channel_to_linear(s.b),
    );
}

fn grain(p: vec2<f32>) -> f32 {
    return fract(sin(dot(p, vec2<f32>(12.9898, 78.233))) * 43758.5453);
}

// Non-negative C2-smooth cubic B-spline weights (never rings or overshoots).
fn bspline_weights(t: f32) -> vec4<f32> {
    let t2 = t * t;
    let t3 = t2 * t;
    let omt = 1.0 - t;
    return vec4<f32>(
        (omt * omt * omt) / 6.0,
        (3.0 * t3 - 6.0 * t2 + 4.0) / 6.0,
        (-3.0 * t3 + 3.0 * t2 + 3.0 * t + 1.0) / 6.0,
        t3 / 6.0,
    );
}

fn sample_sleeve_row(
    y: i32,
    x0: i32,
    x1: i32,
    x2: i32,
    x3: i32,
    wx: vec4<f32>,
    blend: f32,
) -> vec3<f32> {
    let row = u32(y) * 8u;
    let i0 = row + u32(x0);
    let i1 = row + u32(x1);
    let i2 = row + u32(x2);
    let i3 = row + u32(x3);
    let c0 = mix(u.grid_a[i0].rgb, u.grid_b[i0].rgb, blend);
    let c1 = mix(u.grid_a[i1].rgb, u.grid_b[i1].rgb, blend);
    let c2 = mix(u.grid_a[i2].rgb, u.grid_b[i2].rgb, blend);
    let c3 = mix(u.grid_a[i3].rgb, u.grid_b[i3].rgb, blend);
    return c0 * wx.x + c1 * wx.y + c2 * wx.z + c3 * wx.w;
}

fn sample_sleeve_grid(uv: vec2<f32>, blend: f32) -> vec3<f32> {
    let coord = clamp(uv, vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 1.0)) * 8.0 - vec2<f32>(0.5, 0.5);
    let base_f = floor(coord);
    let frac = coord - base_f;
    let bx = i32(base_f.x);
    let by = i32(base_f.y);

    let wx = bspline_weights(frac.x);
    let wy = bspline_weights(frac.y);

    let x0 = clamp(bx - 1, 0, 7);
    let x1 = clamp(bx, 0, 7);
    let x2 = clamp(bx + 1, 0, 7);
    let x3 = clamp(bx + 2, 0, 7);

    let y0 = clamp(by - 1, 0, 7);
    let y1 = clamp(by, 0, 7);
    let y2 = clamp(by + 1, 0, 7);
    let y3 = clamp(by + 2, 0, 7);

    let r0 = sample_sleeve_row(y0, x0, x1, x2, x3, wx, blend);
    let r1 = sample_sleeve_row(y1, x0, x1, x2, x3, wx, blend);
    let r2 = sample_sleeve_row(y2, x0, x1, x2, x3, wx, blend);
    let r3 = sample_sleeve_row(y3, x0, x1, x2, x3, wx, blend);

    return r0 * wy.x + r1 * wy.y + r2 * wy.z + r3 * wy.w;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let mixed = smoothstep(0.0, 1.0, clamp(u.params.x, 0.0, 1.0));
    // Match LivingLight.vue time integration rate (~0.28x real seconds during playback).
    let time = u.params.y * 0.28;
    let bass = clamp(u.params.z, 0.0, 1.0);
    let energy = clamp(u.params.w, 0.0, 1.0);

    let width = max(u.viewport.x, 1.0);
    let height = max(u.viewport.y, 1.0);
    let aspect = width / height;
    let is_dark = u.viewport.z > 0.5;
    let is_srgb = u.viewport.w > 0.5;
    let dim = max(u.extra.x, 0.0);

    // Exact flow.ts ink-in-water fragment shader:
    var p = (in.uv - vec2<f32>(0.5, 0.5)) * vec2<f32>(aspect, 1.0);
    let away = length(p);
    // WGSL requires low < high for smoothstep; (1.0 - smoothstep(0.0, 1.1, away)) == GLSL smoothstep(1.1, 0.0, away).
    p = p * (1.0 - bass * 0.10 * (1.0 - smoothstep(0.0, 1.1, away)));

    var q = p * 1.15;
    for (var i: i32 = 1; i < 5; i = i + 1) {
        let n = f32(i);
        q = q + (0.42 / n) * vec2<f32>(
            sin(n * 1.55 * q.y + time * (0.9 + 0.17 * n) + n * 1.9),
            cos(n * 1.35 * q.x - time * (0.7 + 0.21 * n) + n * 2.7),
        );
    }

    let s = vec2<f32>(0.5, 0.5) + 0.44 * sin(q * 1.05);
    var c = sample_sleeve_grid(s, mixed);

    let folds = 0.5 + 0.5 * sin(q.x * 1.9 + q.y * 2.3);
    // (1.0 - smoothstep(0.05, 1.0, away)) == GLSL smoothstep(1.0, 0.05, away).
    var light = dim * (0.72 + 0.34 * folds + 0.16 * energy + 0.62 * bass * (1.0 - smoothstep(0.05, 1.0, away)));
    // White sleeves would leave white lyrics unreadable.
    light = light * mix(1.0, 0.58, smoothstep(0.3, 0.85, dot(c, vec3<f32>(0.2126, 0.7152, 0.0722))));
    c = c * light * mix(1.0, 0.62, smoothstep(0.35, 1.25, away));

    if (!is_dark) {
        let base_light = vec3<f32>(0.955, 0.952, 0.960);
        c = mix(base_light, clamp(c * 1.25 + vec3<f32>(0.18), vec3<f32>(0.0), vec3<f32>(1.0)), 0.38);
    }

    let t_frac = fract(time);
    let g = (grain(in.clip_position.xy + vec2<f32>(t_frac, t_frac)) - 0.5) / 160.0;
    var color = clamp(c + vec3<f32>(g), vec3<f32>(0.0), vec3<f32>(1.0));

    if (is_srgb) {
        color = srgb_to_linear(color);
    }

    return vec4<f32>(color, 1.0);
}
"#;

impl shader::Pipeline for FlowPipeline {
    fn new(device: &wgpu::Device, _queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let uniforms = UniformPool::<FlowUniforms>::new(device, "ytmusic_flow_uniforms");
        let render_pipeline = build_fullscreen_pipeline(
            device,
            format,
            &[&uniforms.bind_group_layout],
            FLOW_WGSL,
            "ytmusic_flow_pipeline",
        );

        Self {
            render_pipeline,
            uniforms,
            is_srgb: format.is_srgb(),
        }
    }

    fn trim(&mut self) {
        self.uniforms.trim();
    }
}

impl shader::Primitive for FlowPrimitive {
    type Pipeline = FlowPipeline;

    fn prepare(
        &self,
        pipeline: &mut Self::Pipeline,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bounds: &Rectangle,
        viewport: &shader::Viewport,
    ) {
        let dims = physical_dimensions(bounds, viewport);
        let data = FlowUniforms::from_primitive(self, dims, pipeline.is_srgb);
        pipeline
            .uniforms
            .prepare_slot(device, queue, self.instance_id, data);
    }

    fn draw(&self, pipeline: &Self::Pipeline, render_pass: &mut wgpu::RenderPass<'_>) -> bool {
        let Some(offset) = pipeline.uniforms.offset_for(self.instance_id) else {
            return false;
        };
        render_pass.set_pipeline(&pipeline.render_pipeline);
        render_pass.set_bind_group(0, &pipeline.uniforms.bind_group, &[offset]);
        render_pass.draw(0..3, 0..1);
        true
    }
}

impl<Message> shader::Program<Message> for FlowShader {
    type State = ();
    type Primitive = FlowPrimitive;

    fn draw(
        &self,
        _state: &Self::State,
        _cursor: mouse::Cursor,
        _bounds: Rectangle,
    ) -> Self::Primitive {
        FlowPrimitive {
            instance_id: next_instance_id(),
            colors_a: self.colors_a,
            colors_b: self.colors_b,
            grid_a: None,
            grid_b: None,
            blend: self.blend,
            time: self.time,
            bass: self.bass,
            energy: self.energy,
            dark: self.dark,
            dim: DEFAULT_FLOW_DIM,
        }
    }
}

impl<Message> shader::Program<Message> for FlowGridShader {
    type State = ();
    type Primitive = FlowPrimitive;

    fn draw(
        &self,
        _state: &Self::State,
        _cursor: mouse::Cursor,
        _bounds: Rectangle,
    ) -> Self::Primitive {
        FlowPrimitive {
            instance_id: next_instance_id(),
            colors_a: self.flow.colors_a,
            colors_b: self.flow.colors_b,
            grid_a: self.grid_a,
            grid_b: self.grid_b,
            blend: self.flow.blend,
            time: self.flow.time,
            bass: self.flow.bass,
            energy: self.flow.energy,
            dark: self.flow.dark,
            dim: self.dim.unwrap_or(DEFAULT_FLOW_DIM),
        }
    }
}

// ============================================================================
// GlowShader — Main Window & Miniplayer Ambient Backdrop
// ============================================================================

/// Main-window and miniplayer ambient backdrop shader program.
///
/// Serves both as a lush standalone ambient glow and as a seamless fallback before
/// a blurred artwork `Ambient` texture is cached: washes the room with a warm,
/// full-bleed multi-lobe bloom anchored by `colors[0..3]` at Electron `.room`
/// luminance (`opacity: 0.6` dark / `0.4` light) while keeping idle neutral-seed
/// obsidian crisp and adding triangular-PDF `1/255` dithering against banding.
#[derive(Debug, Clone)]
pub struct GlowShader {
    pub well: [f32; 4],
    pub colors: [[f32; 4]; 3],
    pub intensity: f32,
    pub dark: bool,
    pub time: f32,
}

impl Default for GlowShader {
    fn default() -> Self {
        Self {
            well: [0.039, 0.035, 0.035, 1.0],
            colors: [
                [0.18, 0.14, 0.28, 1.0],
                [0.10, 0.18, 0.26, 1.0],
                [0.24, 0.12, 0.18, 1.0],
            ],
            intensity: 0.0,
            dark: true,
            time: 0.0,
        }
    }
}

/// GPU primitive produced per frame by [`GlowShader`].
#[derive(Debug, Clone)]
pub struct GlowPrimitive {
    instance_id: u64,
    well: [f32; 4],
    colors: [[f32; 4]; 3],
    intensity: f32,
    dark: bool,
    time: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct GlowUniforms {
    well: [f32; 4],
    colors: [[f32; 4]; 3],
    // [intensity, time, dark (1.0/0.0), is_srgb (1.0/0.0)]
    params: [f32; 4],
    // [width, height, 0.0, 0.0]
    viewport: [f32; 4],
}

impl GlowUniforms {
    fn from_primitive(primitive: &GlowPrimitive, dimensions: [f32; 2], is_srgb: bool) -> Self {
        Self {
            well: sanitize_color(primitive.well),
            colors: sanitize_palette(primitive.colors),
            params: [
                sanitize_unit(primitive.intensity),
                sanitize_time(primitive.time),
                if primitive.dark { 1.0 } else { 0.0 },
                if is_srgb { 1.0 } else { 0.0 },
            ],
            viewport: [dimensions[0], dimensions[1], 0.0, 0.0],
        }
    }
}

/// Shared `wgpu` pipeline state for [`GlowPrimitive`].
pub struct GlowPipeline {
    render_pipeline: wgpu::RenderPipeline,
    uniforms: UniformPool<GlowUniforms>,
    is_srgb: bool,
}

/// The backdrop at one place of the window, shared by [`GlowShader`] and [`CornerMask`].
const GLOW_COLOUR_WGSL: &str = r#"
struct GlowUniforms {
    well: vec4<f32>,
    colors: array<vec4<f32>, 3>,
    // x = intensity (0..1), y = time (s), z = dark (1.0/0.0), w = is_srgb (1.0/0.0)
    params: vec4<f32>,
    // x = width (px), y = height (px), z = 0.0, w = 0.0
    viewport: vec4<f32>,
};

fn srgb_channel_to_linear(v: f32) -> f32 {
    if (v < 0.04045) {
        return v / 12.92;
    }
    return pow((v + 0.055) / 1.055, 2.4);
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    let s = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
    return vec3<f32>(
        srgb_channel_to_linear(s.r),
        srgb_channel_to_linear(s.g),
        srgb_channel_to_linear(s.b),
    );
}

fn ign(pixel: vec2<f32>) -> f32 {
    let magic = vec3<f32>(0.06711056, 0.00583715, 52.9829189);
    return fract(magic.z * fract(dot(pixel, magic.xy)));
}

fn glow_colour(g: GlowUniforms, uv: vec2<f32>, pixel: vec2<f32>) -> vec3<f32> {
    let intensity = clamp(g.params.x, 0.0, 1.0);
    let t = g.params.y;
    let is_dark = g.params.z > 0.5;
    let well = clamp(g.well.rgb, vec3<f32>(0.0), vec3<f32>(1.0));

    var color = well;

    if (intensity > 0.0005) {
        let width = max(g.viewport.x, 1.0);
        let height = max(g.viewport.y, 1.0);
        let aspect = clamp(width / height, 0.65, 2.4);

        let drift = t * 0.06;

        // Full-room blurred-sleeve color lobes mirroring Electron's `.room { opacity: 0.6 }`.
        let p0 = vec2<f32>(
            0.34 + 0.055 * sin(drift * 0.65),
            0.22 + 0.035 * cos(drift * 0.50),
        );
        let p1 = vec2<f32>(
            0.76 + 0.060 * cos(drift * 0.52 + 1.1),
            0.28 + 0.045 * sin(drift * 0.44 + 0.7),
        );
        let p2 = vec2<f32>(
            0.54 + 0.065 * sin(drift * 0.48 + 2.4),
            0.74 + 0.040 * cos(drift * 0.56 + 1.9),
        );

        let d0 = (uv - p0) / vec2<f32>(0.76, 0.64);
        let d1 = (uv - p1) / vec2<f32>(0.72, 0.60);
        let d2 = (uv - p2) / vec2<f32>(0.82, 0.62);

        let g0 = exp(-dot(d0, d0) * 1.15);
        let g1 = exp(-dot(d1, d1) * 1.25);
        let g2 = exp(-dot(d2, d2) * 1.20);

        let w0 = g0 * 1.30 + 0.28;
        let w1 = g1 * 0.85;
        let w2 = g2 * 0.78;

        let c0 = clamp(g.colors[0].rgb, vec3<f32>(0.0), vec3<f32>(1.0));
        let c1 = clamp(g.colors[1].rgb, vec3<f32>(0.0), vec3<f32>(1.0));
        let c2 = clamp(g.colors[2].rgb, vec3<f32>(0.0), vec3<f32>(1.0));

        let wash_raw = (c0 * w0 + c1 * w1 + c2 * w2) / max(w0 + w1 + w2, 0.0001);

        // Full-window room envelope: rich overhead canopy tapering gracefully into
        // warm atmospheric presence behind the sidebar, main pane, and player dock.
        let y_env = mix(1.0, 0.58, smoothstep(0.05, 1.0, uv.y));
        let dx = (uv.x - 0.5) * 2.0;
        let wide = smoothstep(0.8, 2.0, aspect);
        let edge_drop = mix(0.20, 0.30, wide);
        let x_env = (1.0 - edge_drop) + edge_drop * exp(-dx * dx * 1.10);

        let lobe_presence = clamp(g0 * 0.50 + g1 * 0.28 + g2 * 0.22, 0.0, 1.0);
        let canopy = mix(0.76, 1.04, lobe_presence);
        let room_env = clamp(y_env * x_env * canopy, 0.0, 1.0);

        let wash_lum = dot(wash_raw, vec3<f32>(0.2126, 0.7152, 0.0722));
        let max_ch = max(wash_raw.r, max(wash_raw.g, wash_raw.b));
        let min_ch = min(wash_raw.r, min(wash_raw.g, wash_raw.b));
        let chroma = max_ch - min_ch;
        // Keep idle/neutral grey seeds subtle while unleashing full color for real artwork.
        let chroma_presence = smoothstep(0.0, 0.08, chroma);

        // Luma-preserving saturation boost echoing glow.ts's saturate(1.75).
        let saturated = clamp(
            vec3<f32>(wash_lum) + (wash_raw - vec3<f32>(wash_lum)) * 1.45,
            vec3<f32>(0.0),
            vec3<f32>(1.0),
        );

        if (is_dark) {
            let glare_damp = mix(1.0, 0.62, smoothstep(0.42, 0.88, wash_lum));
            let ambient_wash = saturated * (0.90 * glare_damp);
            let strength = mix(0.14, 0.60, chroma_presence);
            let mix_amt = clamp(room_env * strength * intensity, 0.0, 0.62);
            color = mix(well, ambient_wash, mix_amt);
        } else {
            let pastel = mix(saturated, vec3<f32>(1.0), 0.18);
            let strength = mix(0.10, 0.40, chroma_presence);
            let mix_amt = clamp(room_env * strength * intensity, 0.0, 0.40);
            color = mix(well, pastel, mix_amt);
        }

        let dither = (ign(pixel) + ign(pixel + vec2<f32>(17.0, 31.0)) - 1.0) / 255.0;
        color = clamp(color + vec3<f32>(dither), vec3<f32>(0.0), vec3<f32>(1.0));
    }

    if (g.params.w > 0.5) {
        color = srgb_to_linear(color);
    }
    return color;
}
"#;

const GLOW_WGSL: &str = r#"
@group(0) @binding(0)
var<uniform> u: GlowUniforms;

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VertexOutput {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0,  1.0),
        vec2<f32>(-1.0, -3.0),
        vec2<f32>( 3.0,  1.0),
    );
    var uvs = array<vec2<f32>, 3>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(0.0, 2.0),
        vec2<f32>(2.0, 0.0),
    );
    var out: VertexOutput;
    out.clip_position = vec4<f32>(positions[idx], 0.0, 1.0);
    out.uv = uvs[idx];
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    return vec4<f32>(
        glow_colour(u, in.uv, in.clip_position.xy),
        clamp(u.well.a, 0.0, 1.0),
    );
}
"#;

impl shader::Pipeline for GlowPipeline {
    fn new(device: &wgpu::Device, _queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let uniforms = UniformPool::<GlowUniforms>::new(device, "ytmusic_glow_uniforms");
        let render_pipeline = build_fullscreen_pipeline(
            device,
            format,
            &[&uniforms.bind_group_layout],
            &[GLOW_COLOUR_WGSL, GLOW_WGSL].concat(),
            "ytmusic_glow_pipeline",
        );

        Self {
            render_pipeline,
            uniforms,
            is_srgb: format.is_srgb(),
        }
    }

    fn trim(&mut self) {
        self.uniforms.trim();
    }
}

impl shader::Primitive for GlowPrimitive {
    type Pipeline = GlowPipeline;

    fn prepare(
        &self,
        pipeline: &mut Self::Pipeline,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bounds: &Rectangle,
        viewport: &shader::Viewport,
    ) {
        let dims = physical_dimensions(bounds, viewport);
        let data = GlowUniforms::from_primitive(self, dims, pipeline.is_srgb);
        pipeline
            .uniforms
            .prepare_slot(device, queue, self.instance_id, data);
    }

    fn draw(&self, pipeline: &Self::Pipeline, render_pass: &mut wgpu::RenderPass<'_>) -> bool {
        let Some(offset) = pipeline.uniforms.offset_for(self.instance_id) else {
            return false;
        };
        render_pass.set_pipeline(&pipeline.render_pipeline);
        render_pass.set_bind_group(0, &pipeline.uniforms.bind_group, &[offset]);
        render_pass.draw(0..3, 0..1);
        true
    }
}

impl<Message> shader::Program<Message> for GlowShader {
    type State = ();
    type Primitive = GlowPrimitive;

    fn draw(
        &self,
        _state: &Self::State,
        _cursor: mouse::Cursor,
        _bounds: Rectangle,
    ) -> Self::Primitive {
        GlowPrimitive::from(self)
    }
}

impl From<&GlowShader> for GlowPrimitive {
    fn from(glow: &GlowShader) -> Self {
        Self {
            instance_id: next_instance_id(),
            well: glow.well,
            colors: glow.colors,
            intensity: glow.intensity,
            dark: glow.dark,
            time: glow.time,
        }
    }
}

// ============================================================================
// CornerMask — round corners for a pane whose content scrolls
// ============================================================================

/// One picture of the backdrop, stretched to cover the window.
#[derive(Debug, Clone)]
pub struct BackdropImage {
    pub handle: image::Handle,
    pub opacity: f32,
}

/// Paints the backdrop over the four corners of a pane, outside their curve.
///
/// Iced clips to rectangles only, so whatever scrolls to the edge of a rounded pane would square its
/// corners off. The backdrop has to be described just as it is drawn behind the pane.
#[derive(Debug, Clone)]
pub struct CornerMask {
    pub radius: f32,
    /// What is drawn when there are no pictures, and the colour below them.
    pub glow: GlowShader,
    pub images: Vec<BackdropImage>,
}

/// Creates a [`CornerMask`] over the full size of the pane it is stacked on.
pub fn corner_mask<Message: 'static>(mask: CornerMask) -> Element<'static, Message> {
    shader(mask).width(Length::Fill).height(Length::Fill).into()
}

/// GPU primitive produced per frame by [`CornerMask`].
#[derive(Debug, Clone)]
pub struct CornerPrimitive {
    instance_id: u64,
    mask: CornerMask,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct CornerUniforms {
    glow: GlowUniforms,
    // The pane in physical pixels
    pane: [f32; 4],
    // [radius, pictured (1.0/0.0), 0.0, 0.0]
    shape: [f32; 4],
    // The backdrop at the four ends of each corner square, for one corner after the other
    colours: [[f32; 4]; 16],
}

/// Shared `wgpu` pipeline state for [`CornerPrimitive`].
pub struct CornerPipeline {
    render_pipeline: wgpu::RenderPipeline,
    uniforms: UniformPool<CornerUniforms>,
    is_srgb: bool,
}

const CORNER_WGSL: &str = r#"
struct CornerUniforms {
    glow: GlowUniforms,
    pane: vec4<f32>,
    // x = radius (px), y = pictured (1.0/0.0)
    shape: vec4<f32>,
    colours: array<vec4<f32>, 16>,
};

@group(0) @binding(0)
var<uniform> u: CornerUniforms;

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    // Place inside the corner square, 0 to 1 from its top left
    @location(0) at: vec2<f32>,
    @location(1) @interpolate(flat) corner: u32,
};

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VertexOutput {
    var ends = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 1.0),
    );
    let corner = idx / 6u;
    let at = ends[idx % 6u];
    let side = vec2<f32>(f32(corner % 2u), f32(corner / 2u));
    let size = u.shape.x / u.pane.zw;
    let place = side * (1.0 - size) + at * size;

    var out: VertexOutput;
    out.clip_position = vec4<f32>(place.x * 2.0 - 1.0, 1.0 - place.y * 2.0, 0.0, 1.0);
    out.at = at;
    out.corner = corner;
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let pixel = in.clip_position.xy;
    let side = vec2<f32>(f32(in.corner % 2u), f32(in.corner / 2u));
    let centre = u.pane.xy + mix(vec2<f32>(u.shape.x), u.pane.zw - u.shape.x, side);
    // The rest of what iced leaves of the pane along its own rounded edge
    let outside = clamp(0.5 + length(pixel - centre) - u.shape.x, 0.0, 1.0);

    let first = in.corner * 4u;
    let pictured = mix(
        mix(u.colours[first].rgb, u.colours[first + 1u].rgb, in.at.x),
        mix(u.colours[first + 2u].rgb, u.colours[first + 3u].rgb, in.at.x),
        in.at.y,
    );
    let glow = glow_colour(u.glow, pixel / u.glow.viewport.xy, pixel);
    return vec4<f32>(select(glow, pictured, u.shape.y > 0.5), outside);
}
"#;

fn to_linear(v: f32) -> f32 {
    if v < 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

/// The colour of a picture that covers a window, at a place given in shares of the window.
fn covering_colour(
    (width, height, pixels): (u32, u32, &[u8]),
    window: [f32; 2],
    at: [f32; 2],
    is_srgb: bool,
) -> [f32; 3] {
    let size = [width as f32, height as f32];
    let scale = (window[0] / size[0]).max(window[1] / size[1]);
    let texel = |axis: usize| {
        let place = (at[axis] - 0.5) * window[axis] / scale + size[axis] / 2.0 - 0.5;
        let place = place.clamp(0.0, size[axis] - 1.0);
        (place.floor() as usize, place.fract())
    };
    let ((x, right), (y, down)) = (texel(0), texel(1));
    let sample = |x: usize, y: usize, channel: usize| {
        let (x, y) = (x.min(width as usize - 1), y.min(height as usize - 1));
        let value = pixels
            .get((y * width as usize + x) * 4 + channel)
            .map_or(0.0, |v| f32::from(*v) / 255.0);
        if is_srgb { to_linear(value) } else { value }
    };
    std::array::from_fn(|channel| {
        let row = |y| sample(x, y, channel) * (1.0 - right) + sample(x + 1, y, channel) * right;
        row(y) * (1.0 - down) + row(y + 1) * down
    })
}

impl CornerUniforms {
    fn new(mask: &CornerMask, pane: Rectangle, window: [f32; 2], is_srgb: bool) -> Self {
        let glow = GlowPrimitive::from(&mask.glow);
        // Iced puts the pane on whole pixels
        let (x, y) = (pane.x.round(), pane.y.round());
        let (w, h) = (
            ((pane.x + pane.width).round() - x).max(1.0),
            ((pane.y + pane.height).round() - y).max(1.0),
        );
        let radius = mask.radius.min(w / 2.0).min(h / 2.0).max(1.0);

        let mut colours = [[0.0, 0.0, 0.0, 1.0]; 16];
        for (index, colour) in colours.iter_mut().enumerate() {
            let (corner, end) = (index / 4, index % 4);
            let along = |far: usize, end: usize, length: f32| {
                far as f32 * (length - radius) + end as f32 * radius
            };
            let at = [
                (x + along(corner % 2, end % 2, w)) / window[0],
                (y + along(corner / 2, end / 2, h)) / window[1],
            ];
            let well = sanitize_color(mask.glow.well);
            for channel in 0..3 {
                colour[channel] = if is_srgb {
                    to_linear(well[channel])
                } else {
                    well[channel]
                };
            }
            for picture in &mask.images {
                let image::Handle::Rgba {
                    width,
                    height,
                    pixels,
                    ..
                } = &picture.handle
                else {
                    continue;
                };
                let over = covering_colour((*width, *height, pixels), window, at, is_srgb);
                let opacity = sanitize_unit(picture.opacity);
                for channel in 0..3 {
                    colour[channel] += (over[channel] - colour[channel]) * opacity;
                }
            }
        }

        Self {
            glow: GlowUniforms::from_primitive(&glow, window, is_srgb),
            pane: [x, y, w, h],
            shape: [
                radius,
                if mask.images.is_empty() { 0.0 } else { 1.0 },
                0.0,
                0.0,
            ],
            colours,
        }
    }
}

impl shader::Pipeline for CornerPipeline {
    fn new(device: &wgpu::Device, _queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let uniforms = UniformPool::<CornerUniforms>::new(device, "ytmusic_corner_uniforms");
        let render_pipeline = build_fullscreen_pipeline(
            device,
            format,
            &[&uniforms.bind_group_layout],
            &[GLOW_COLOUR_WGSL, CORNER_WGSL].concat(),
            "ytmusic_corner_pipeline",
        );

        Self {
            render_pipeline,
            uniforms,
            is_srgb: format.is_srgb(),
        }
    }

    fn trim(&mut self) {
        self.uniforms.trim();
    }
}

impl shader::Primitive for CornerPrimitive {
    type Pipeline = CornerPipeline;

    fn prepare(
        &self,
        pipeline: &mut Self::Pipeline,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bounds: &Rectangle,
        viewport: &shader::Viewport,
    ) {
        let scale = viewport.scale_factor();
        let window = viewport.physical_size();
        let mask = CornerMask {
            radius: self.mask.radius * scale,
            ..self.mask.clone()
        };
        let data = CornerUniforms::new(
            &mask,
            *bounds * scale,
            [window.width.max(1) as f32, window.height.max(1) as f32],
            pipeline.is_srgb,
        );
        pipeline
            .uniforms
            .prepare_slot(device, queue, self.instance_id, data);
    }

    fn draw(&self, pipeline: &Self::Pipeline, render_pass: &mut wgpu::RenderPass<'_>) -> bool {
        let Some(offset) = pipeline.uniforms.offset_for(self.instance_id) else {
            return false;
        };
        render_pass.set_pipeline(&pipeline.render_pipeline);
        render_pass.set_bind_group(0, &pipeline.uniforms.bind_group, &[offset]);
        render_pass.draw(0..24, 0..1);
        true
    }
}

impl<Message> shader::Program<Message> for CornerMask {
    type State = ();
    type Primitive = CornerPrimitive;

    fn draw(
        &self,
        _state: &Self::State,
        _cursor: mouse::Cursor,
        _bounds: Rectangle,
    ) -> Self::Primitive {
        CornerPrimitive {
            instance_id: next_instance_id(),
            mask: self.clone(),
        }
    }
}

// ============================================================================
// FadingPhoto — a photo without a lower edge
// ============================================================================

/// A photo that covers its space and goes out like a light towards the lower end.
#[derive(Debug, Clone)]
pub struct FadingPhoto {
    pub photo: image::Handle,
    /// What stays in view of a photo of another shape, from its left and top (0) to the other end (1).
    pub focus: [f32; 2],
    /// Where it starts to fade and where it is gone, in shares of the height.
    pub fade: [f32; 2],
}

impl FadingPhoto {
    /// The part of a photo that shows, as its place and size in shares of the whole.
    fn crop(&self, photo: [f32; 2], space: [f32; 2]) -> [f32; 4] {
        let scale = (space[0] / photo[0]).max(space[1] / photo[1]);
        let size: [f32; 2] = std::array::from_fn(|axis| space[axis] / (photo[axis] * scale));
        [
            (1.0 - size[0]) * self.focus[0],
            (1.0 - size[1]) * self.focus[1],
            size[0],
            size[1],
        ]
    }
}

/// GPU primitive produced per frame by [`FadingPhoto`].
#[derive(Debug, Clone)]
pub struct PhotoPrimitive {
    instance_id: u64,
    photo: FadingPhoto,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct PhotoUniforms {
    crop: [f32; 4],
    // [starts to fade, is gone, 0.0, 0.0]
    fade: [f32; 4],
}

struct PhotoTexture {
    bind_group: wgpu::BindGroup,
    size: [f32; 2],
}

/// Shared `wgpu` pipeline state for [`PhotoPrimitive`].
pub struct PhotoPipeline {
    render_pipeline: wgpu::RenderPipeline,
    uniforms: UniformPool<PhotoUniforms>,
    texture_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    is_srgb: bool,
    /// The ones shown last, the latest first. There is nothing for one that cannot be read.
    textures: Vec<(ImageId, Option<PhotoTexture>)>,
}

const PHOTOS_KEPT: usize = 3;

const PHOTO_WGSL: &str = r#"
struct PhotoUniforms {
    crop: vec4<f32>,
    fade: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> u: PhotoUniforms;
@group(1) @binding(0)
var photo: texture_2d<f32>;
@group(1) @binding(1)
var photo_sampler: sampler;

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VertexOutput {
    let uv = vec2<f32>(f32(idx & 2u), f32((idx << 1u) & 2u));
    var out: VertexOutput;
    out.clip_position = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
    out.uv = uv;
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let colour = textureSampleLevel(photo, photo_sampler, u.crop.xy + in.uv * u.crop.zw, 0.0);
    let left = clamp((u.fade.y - in.uv.y) / max(u.fade.y - u.fade.x, 0.0001), 0.0, 1.0);
    return vec4<f32>(colour.rgb, colour.a * left);
}
"#;

impl PhotoPipeline {
    fn load(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        handle: &image::Handle,
    ) -> Option<PhotoTexture> {
        let (width, height, pixels) = match handle {
            image::Handle::Rgba {
                width,
                height,
                pixels,
                ..
            } => (*width, *height, pixels.to_vec()),
            image::Handle::Bytes(_, bytes) => {
                let photo = ::image::load_from_memory(bytes).ok()?.into_rgba8();
                (photo.width(), photo.height(), photo.into_raw())
            }
            image::Handle::Path(_, path) => {
                let photo = ::image::open(path).ok()?.into_rgba8();
                (photo.width(), photo.height(), photo.into_raw())
            }
        };
        let most = device.limits().max_texture_dimension_2d;
        if width == 0 || height == 0 || width > most || height > most {
            return None;
        }
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ytmusic_photo"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: if self.is_srgb {
                wgpu::TextureFormat::Rgba8UnormSrgb
            } else {
                wgpu::TextureFormat::Rgba8Unorm
            },
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            texture.as_image_copy(),
            &pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4 * width),
                rows_per_image: None,
            },
            size,
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ytmusic_photo"),
            layout: &self.texture_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        Some(PhotoTexture {
            bind_group,
            size: [width as f32, height as f32],
        })
    }

    fn texture(&self, id: ImageId) -> Option<&PhotoTexture> {
        let (_, texture) = self.textures.iter().find(|(known, _)| *known == id)?;
        texture.as_ref()
    }
}

impl shader::Pipeline for PhotoPipeline {
    fn new(device: &wgpu::Device, _queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let uniforms = UniformPool::<PhotoUniforms>::new(device, "ytmusic_photo_uniforms");
        let texture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ytmusic_photo"),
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
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let render_pipeline = build_fullscreen_pipeline(
            device,
            format,
            &[&uniforms.bind_group_layout, &texture_layout],
            PHOTO_WGSL,
            "ytmusic_photo_pipeline",
        );
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ytmusic_photo"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..wgpu::SamplerDescriptor::default()
        });

        Self {
            render_pipeline,
            uniforms,
            texture_layout,
            sampler,
            is_srgb: format.is_srgb(),
            textures: Vec::new(),
        }
    }

    fn trim(&mut self) {
        self.uniforms.trim();
    }
}

impl shader::Primitive for PhotoPrimitive {
    type Pipeline = PhotoPipeline;

    fn prepare(
        &self,
        pipeline: &mut Self::Pipeline,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bounds: &Rectangle,
        viewport: &shader::Viewport,
    ) {
        let id = self.photo.photo.id();
        let known = pipeline.textures.iter().position(|(known, _)| *known == id);
        let entry = match known {
            Some(place) => pipeline.textures.remove(place),
            None => (id, pipeline.load(device, queue, &self.photo.photo)),
        };
        pipeline.textures.insert(0, entry);
        pipeline.textures.truncate(PHOTOS_KEPT);

        if let Some(texture) = pipeline.texture(id) {
            let data = PhotoUniforms {
                crop: self
                    .photo
                    .crop(texture.size, physical_dimensions(bounds, viewport)),
                fade: [self.photo.fade[0], self.photo.fade[1], 0.0, 0.0],
            };
            pipeline
                .uniforms
                .prepare_slot(device, queue, self.instance_id, data);
        }
    }

    fn draw(&self, pipeline: &Self::Pipeline, render_pass: &mut wgpu::RenderPass<'_>) -> bool {
        let Some((offset, texture)) = pipeline
            .uniforms
            .offset_for(self.instance_id)
            .zip(pipeline.texture(self.photo.photo.id()))
        else {
            return true;
        };
        render_pass.set_pipeline(&pipeline.render_pipeline);
        render_pass.set_bind_group(0, &pipeline.uniforms.bind_group, &[offset]);
        render_pass.set_bind_group(1, &texture.bind_group, &[]);
        render_pass.draw(0..3, 0..1);
        true
    }
}

impl<Message> shader::Program<Message> for FadingPhoto {
    type State = ();
    type Primitive = PhotoPrimitive;

    fn draw(
        &self,
        _state: &Self::State,
        _cursor: mouse::Cursor,
        _bounds: Rectangle,
    ) -> Self::Primitive {
        PhotoPrimitive {
            instance_id: next_instance_id(),
            photo: self.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{align_of, offset_of, size_of};

    #[test]
    fn flow_uniforms_wgsl_layout_is_16_byte_aligned() {
        assert_eq!(size_of::<FlowUniforms>(), 2096);
        assert_eq!(size_of::<FlowUniforms>() % 16, 0);
        assert_eq!(offset_of!(FlowUniforms, grid_a), 0);
        assert_eq!(offset_of!(FlowUniforms, grid_b), 1024);
        assert_eq!(offset_of!(FlowUniforms, params), 2048);
        assert_eq!(offset_of!(FlowUniforms, viewport), 2064);
        assert_eq!(offset_of!(FlowUniforms, extra), 2080);
        assert!(align_of::<FlowUniforms>() <= 16);
    }

    #[test]
    fn glow_uniforms_wgsl_layout_is_16_byte_aligned() {
        assert_eq!(size_of::<GlowUniforms>(), 96);
        assert_eq!(size_of::<GlowUniforms>() % 16, 0);
        assert_eq!(offset_of!(GlowUniforms, well), 0);
        assert_eq!(offset_of!(GlowUniforms, colors), 16);
        assert_eq!(offset_of!(GlowUniforms, params), 64);
        assert_eq!(offset_of!(GlowUniforms, viewport), 80);
        assert!(align_of::<GlowUniforms>() <= 16);
    }

    #[test]
    fn corner_uniforms_wgsl_layout_is_16_byte_aligned() {
        assert_eq!(size_of::<CornerUniforms>(), 384);
        assert_eq!(offset_of!(CornerUniforms, pane), 96);
        assert_eq!(offset_of!(CornerUniforms, shape), 112);
        assert_eq!(offset_of!(CornerUniforms, colours), 128);
    }

    #[test]
    fn corners_take_the_colour_of_the_backdrop_behind_them() {
        // Left half black, right half white, in a window of the same shape
        let pixels: Vec<u8> = (0..8 * 4)
            .flat_map(|i| [if i % 8 < 4 { 0 } else { 255 }; 4])
            .collect();
        let mask = CornerMask {
            radius: 16.0,
            glow: GlowShader {
                well: [1.0, 0.0, 0.0, 1.0],
                ..GlowShader::default()
            },
            images: vec![BackdropImage {
                handle: image::Handle::from_rgba(8, 4, pixels),
                opacity: 0.5,
            }],
        };
        let pane = Rectangle {
            x: 10.0,
            y: 10.0,
            width: 780.0,
            height: 380.0,
        };
        let data = CornerUniforms::new(&mask, pane, [800.0, 400.0], false);
        assert_eq!(data.pane, [10.0, 10.0, 780.0, 380.0]);
        for left in [0..4, 8..12] {
            assert!(data.colours[left].iter().all(|c| c[..3] == [0.5, 0.0, 0.0]));
        }
        for right in [4..8, 12..16] {
            assert!(
                data.colours[right]
                    .iter()
                    .all(|c| c[..3] == [1.0, 0.5, 0.5])
            );
        }
    }

    #[test]
    fn photo_is_cropped_around_its_focus() {
        let photo = FadingPhoto {
            photo: image::Handle::from_rgba(1, 1, vec![0_u8; 4]),
            focus: [0.5, 0.18],
            fade: [0.38, 0.96],
        };
        // Twice as wide as its space: the sides go, evenly
        assert_eq!(
            photo.crop([400.0, 100.0], [200.0, 100.0]),
            [0.25, 0.0, 0.5, 1.0]
        );
        // Twice as tall: most of what goes is below
        let [x, y, width, height] = photo.crop([100.0, 200.0], [300.0, 300.0]);
        assert_eq!((x, width, height), (0.0, 1.0, 0.5));
        assert!((y - 0.09).abs() < 0.0001);
    }

    #[test]
    fn covering_colour_crops_the_longer_side() {
        // Four columns over a square window: only the middle two show
        let pixels: Vec<u8> = [0_u8, 50, 200, 255].iter().flat_map(|v| [*v; 4]).collect();
        let square = |x| covering_colour((4, 1, &pixels), [100.0, 100.0], [x, 0.5], false)[0];
        assert!((square(0.5) - 125.0 / 255.0).abs() < 0.001);
        let tall = |x| covering_colour((4, 1, &pixels), [100.0, 50.0], [x, 0.5], false)[0];
        assert!((tall(0.25) - 50.0 / 255.0).abs() < 0.001);
        assert!((tall(0.75) - 200.0 / 255.0).abs() < 0.001);
    }

    #[test]
    fn color_to_f32_preserves_rgba_channels() {
        let c = Color::from_rgba(0.25, 0.5, 0.75, 0.8);
        assert_eq!(color_to_f32(c), [0.25, 0.5, 0.75, 0.8]);
    }

    #[test]
    fn uniform_sanitization_clamps_non_finite_and_out_of_range_values() {
        let mut bad_grid = [[0.25, 0.5, 0.75, 1.0]; 64];
        bad_grid[0] = [f32::NAN, -0.5, 2.0, 1.0];
        let mut bad_grid_b = [[0.5, 0.25, 0.25, 1.0]; 64];
        bad_grid_b[0] = [0.5, f32::INFINITY, 0.25, f32::NEG_INFINITY];

        let flow = FlowPrimitive {
            instance_id: 1,
            colors_a: [[f32::NAN, -0.5, 2.0, 1.0]; 3],
            colors_b: [[0.5, f32::INFINITY, 0.25, f32::NEG_INFINITY]; 3],
            grid_a: Some(bad_grid),
            grid_b: Some(bad_grid_b),
            blend: 1.5,
            time: f32::NAN,
            bass: -0.2,
            energy: f32::INFINITY,
            dark: true,
            dim: f32::NAN,
        };
        let fu = FlowUniforms::from_primitive(&flow, [1920.0, 1080.0], true);
        assert_eq!(fu.grid_a[0], [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(fu.grid_b[0], [0.5, 0.0, 0.25, 0.0]);
        assert_eq!(fu.params, [1.0, 0.0, 0.0, 0.0]);
        assert_eq!(fu.viewport, [1920.0, 1080.0, 1.0, 1.0]);
        assert_eq!(fu.extra, [DEFAULT_FLOW_DIM, 0.0, 0.0, 0.0]);

        let glow = GlowPrimitive {
            instance_id: 2,
            well: [-1.0, 0.5, 3.0, 1.0],
            colors: [[0.2, 0.4, 0.6, 1.0]; 3],
            intensity: 2.5,
            dark: false,
            time: 12.5,
        };
        let gu = GlowUniforms::from_primitive(&glow, [1280.0, 720.0], false);
        assert_eq!(gu.well, [0.0, 0.5, 1.0, 1.0]);
        assert_eq!(gu.params, [1.0, 12.5, 0.0, 0.0]);
        assert_eq!(gu.viewport, [1280.0, 720.0, 0.0, 0.0]);
    }

    #[test]
    fn synthesize_flow_grid_produces_bounded_spatial_variation() {
        let grid = synthesize_flow_grid([
            [0.8, 0.2, 0.2, 1.0],
            [0.2, 0.7, 0.3, 1.0],
            [0.2, 0.3, 0.8, 1.0],
        ]);
        for cell in grid {
            assert_eq!(cell[3], 1.0);
            for ch in cell {
                assert!(ch.is_finite() && (0.0..=1.0).contains(&ch));
            }
        }
        // Top-left lobe favors colors[0] (red), top-right favors colors[1] (green)
        assert!(grid[8 + 2][0] > grid[8 + 2][1]);
        assert!(grid[8 + 6][1] > grid[8 + 6][0]);
    }

    #[test]
    fn align_up_rounds_to_uniform_offset_boundaries() {
        assert_eq!(align_up(96, 256), 256);
        assert_eq!(align_up(128, 256), 256);
        assert_eq!(align_up(256, 256), 256);
        assert_eq!(align_up(257, 256), 512);
        assert_eq!(align_up(2096, 256), 2304);
        assert_eq!(align_up(128, 64), 128);
        assert_eq!(align_up(96, 32), 96);
    }

    #[test]
    fn widget_constructors_build_elements() {
        let _flow: Element<'static, ()> = flow_widget(FlowShader::default());
        let _flow_grid: Element<'static, ()> = flow_widget_with_grids(
            FlowShader::default(),
            None,
            Some([[0.2, 0.3, 0.4, 1.0]; 64]),
        );
        let _glow: Element<'static, ()> = glow_widget(GlowShader::default());
    }
}
