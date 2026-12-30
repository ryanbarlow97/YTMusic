//! Native `wgpu` WGSL fragment shaders for the fullscreen Stage living light
//! (`FlowShader`) and the main-window / miniplayer ambient artwork wash
//! (`GlowShader`).

use std::collections::HashMap;
use std::num::NonZeroU64;
use std::sync::atomic::{AtomicU64, Ordering};

use bytemuck::{Pod, Zeroable};
use iced::widget::shader;
use iced::{Color, Element, Length, Rectangle, mouse, wgpu};

const INITIAL_UNIFORM_SLOTS: usize = 8;

static NEXT_INSTANCE_ID: AtomicU64 = AtomicU64::new(1);

fn next_instance_id() -> u64 {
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

#[inline]
fn align_up(value: u32, alignment: u32) -> u32 {
    let align = alignment.max(1);
    value.div_ceil(align) * align
}

#[inline]
fn physical_dimensions(bounds: &Rectangle, viewport: &shader::Viewport) -> [f32; 2] {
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
struct UniformPool<U: Pod> {
    buffer: wgpu::Buffer,
    bind_group_layout: wgpu::BindGroupLayout,
    bind_group: wgpu::BindGroup,
    stride: u32,
    capacity: usize,
    staged: Vec<U>,
    offsets: HashMap<u64, u32>,
    label: &'static str,
}

impl<U: Pod> UniformPool<U> {
    fn new(device: &wgpu::Device, label: &'static str) -> Self {
        let uniform_size = std::mem::size_of::<U>() as u32;
        let min_align = device.limits().min_uniform_buffer_offset_alignment;
        let stride = align_up(uniform_size, min_align);
        let capacity = INITIAL_UNIFORM_SLOTS;

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some(label),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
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

    fn prepare_slot(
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

    fn offset_for(&self, instance_id: u64) -> Option<u32> {
        self.offsets.get(&instance_id).copied()
    }

    fn trim(&mut self) {
        self.staged.clear();
        self.offsets.clear();
    }
}

fn build_fullscreen_pipeline(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    bind_group_layout: &wgpu::BindGroupLayout,
    wgsl_source: &str,
    label: &'static str,
) -> wgpu::RenderPipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(wgsl_source.into()),
    });

    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: &[bind_group_layout],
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
// FlowShader — Fullscreen Stage Living Light
// ============================================================================

/// Fullscreen Stage living-light shader program.
///
/// Renders a true 4-octave domain-warped organic liquid-light field over a deep
/// `#0a0909` outer room base, breathing warmly in the center with bass/kick and
/// RMS energy, crossfading smoothly across track changes via `smoothstep`, and
/// honoring a C1-smooth Rec.709 luminance shoulder (`<= 0.30`) so pure white
/// Stage titles and lyrics pop with cinema-grade contrast.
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

/// GPU primitive produced per frame by [`FlowShader`].
#[derive(Debug, Clone)]
pub struct FlowPrimitive {
    instance_id: u64,
    colors_a: [[f32; 4]; 3],
    colors_b: [[f32; 4]; 3],
    blend: f32,
    time: f32,
    bass: f32,
    energy: f32,
    dark: bool,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct FlowUniforms {
    colors_a: [[f32; 4]; 3],
    colors_b: [[f32; 4]; 3],
    // [blend, time, bass, energy]
    params: [f32; 4],
    // [width, height, dark (1.0/0.0), is_srgb (1.0/0.0)]
    viewport: [f32; 4],
}

impl FlowUniforms {
    fn from_primitive(primitive: &FlowPrimitive, dimensions: [f32; 2], is_srgb: bool) -> Self {
        Self {
            colors_a: sanitize_palette(primitive.colors_a),
            colors_b: sanitize_palette(primitive.colors_b),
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
    colors_a: array<vec4<f32>, 3>,
    colors_b: array<vec4<f32>, 3>,
    // x = blend (0..1), y = time (s), z = bass (0..1), w = energy (0..1)
    params: vec4<f32>,
    // x = width (px), y = height (px), z = dark (1.0/0.0), w = is_srgb (1.0/0.0)
    viewport: vec4<f32>,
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

fn ign(pixel: vec2<f32>) -> f32 {
    let magic = vec3<f32>(0.06711056, 0.00583715, 52.9829189);
    return fract(magic.z * fract(dot(pixel, magic.xy)));
}

fn hash22(p: vec2<f32>) -> vec2<f32> {
    let h = vec2<f32>(
        dot(p, vec2<f32>(127.1, 311.7)),
        dot(p, vec2<f32>(269.5, 183.3)),
    );
    return fract(sin(h) * 43758.5453123) * 2.0 - vec2<f32>(1.0);
}

fn organic_noise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u_s = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);

    let a = dot(hash22(i + vec2<f32>(0.0, 0.0)), f - vec2<f32>(0.0, 0.0));
    let b = dot(hash22(i + vec2<f32>(1.0, 0.0)), f - vec2<f32>(1.0, 0.0));
    let c = dot(hash22(i + vec2<f32>(0.0, 1.0)), f - vec2<f32>(0.0, 1.0));
    let d = dot(hash22(i + vec2<f32>(1.0, 1.0)), f - vec2<f32>(1.0, 1.0));

    return mix(mix(a, b, u_s.x), mix(c, d, u_s.x), u_s.y);
}

fn sample_liquid_palette(
    s: vec2<f32>,
    c0: vec3<f32>,
    c1: vec3<f32>,
    c2: vec3<f32>,
    shadow: vec3<f32>,
) -> vec3<f32> {
    let d0 = s - vec2<f32>(0.34, 0.36);
    let d1 = s - vec2<f32>(0.74, 0.32);
    let d2 = s - vec2<f32>(0.62, 0.74);
    let d3 = s - vec2<f32>(0.22, 0.76);

    let w0 = exp(-dot(d0, d0) * 5.2) * 1.18;
    let w1 = exp(-dot(d1, d1) * 5.6) * 0.96;
    let w2 = exp(-dot(d2, d2) * 5.6) * 0.94;
    let w3 = exp(-dot(d3, d3) * 5.0) * 1.25;

    let w_sum = max(w0 + w1 + w2 + w3, 0.0001);
    let deep_trough = mix(shadow, c0 * 0.30, 0.32);
    return (c0 * w0 + c1 * w1 + c2 * w2 + deep_trough * w3) / w_sum;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let blend = smoothstep(0.0, 1.0, clamp(u.params.x, 0.0, 1.0));
    let t = u.params.y;
    let bass = clamp(u.params.z, 0.0, 1.0);
    let energy = clamp(u.params.w, 0.0, 1.0);

    let width = max(u.viewport.x, 1.0);
    let height = max(u.viewport.y, 1.0);
    let aspect = width / height;
    let is_dark = u.viewport.z > 0.5;
    let is_srgb = u.viewport.w > 0.5;

    let c0 = clamp(mix(u.colors_a[0].rgb, u.colors_b[0].rgb, blend), vec3<f32>(0.0), vec3<f32>(1.0));
    let c1 = clamp(mix(u.colors_a[1].rgb, u.colors_b[1].rgb, blend), vec3<f32>(0.0), vec3<f32>(1.0));
    let c2 = clamp(mix(u.colors_a[2].rgb, u.colors_b[2].rgb, blend), vec3<f32>(0.0), vec3<f32>(1.0));

    var p = (in.uv - vec2<f32>(0.5, 0.5)) * vec2<f32>(aspect, 1.0);
    let dist = length(p);
    let center_mask = 1.0 - smoothstep(0.04, 1.08, dist);
    let breath = 1.0 - bass * 0.095 * center_mask;
    p = p * breath;

    // Lazy 4-octave iterative domain warp for velvety, slow-shifting fluid clouds.
    let flow_t = t * 0.24;
    var q = p * 1.12;
    for (var i: i32 = 1; i <= 4; i = i + 1) {
        let n = f32(i);
        let amp = 0.40 / n;
        let q_prev = q;
        q = q + amp * vec2<f32>(
            sin(n * 1.52 * q_prev.y + flow_t * (0.86 + 0.16 * n) + n * 1.87),
            cos(n * 1.34 * q_prev.x - flow_t * (0.68 + 0.20 * n) + n * 2.63),
        );
    }

    let n_shift = vec2<f32>(
        organic_noise(q * 0.62 + vec2<f32>(flow_t * 0.12, -flow_t * 0.09)),
        organic_noise(q * 0.62 + vec2<f32>(-flow_t * 0.10 + 5.7, flow_t * 0.13 + 2.3)),
    );
    let q_org = q + n_shift * 0.22;

    let s = vec2<f32>(0.5, 0.5) + 0.44 * sin(q_org * 1.02);

    let folds = 0.5 + 0.5 * sin(q_org.x * 1.85 + q_org.y * 2.25);
    let silk = 0.5 + 0.5 * cos(q_org.y * 1.45 - q_org.x * 1.65 + flow_t * 0.20);
    let fold_sculpt = mix(0.66, 1.12, folds * 0.72 + silk * 0.28);

    let warm_tint = vec3<f32>(
        1.0 + bass * 0.09 * center_mask,
        1.0 + bass * 0.03 * center_mask,
        1.0 - bass * 0.04 * center_mask,
    );
    let bass_bloom = bass * 0.46 * center_mask;

    var color: vec3<f32>;
    if (is_dark) {
        // Deep #0a0909 Stage outer room base.
        let room_base = vec3<f32>(0.0392, 0.0353, 0.0353);
        let cloud_raw = sample_liquid_palette(s, c0, c1, c2, room_base);

        let raw_lum = dot(cloud_raw, vec3<f32>(0.2126, 0.7152, 0.0722));
        let white_damp = mix(1.0, 0.56, smoothstep(0.30, 0.85, raw_lum));

        let light_gain = 0.68 * white_damp * (fold_sculpt + 0.18 * energy + bass_bloom);
        let vignette = mix(1.0, 0.22, smoothstep(0.26, 1.16, dist));

        let cloud_excess = max(cloud_raw - room_base, vec3<f32>(0.0));
        let c0_peak = max(c0.r, max(c0.g, c0.b));
        let warm_center = mix(c0, vec3<f32>(1.0, 0.92, 0.84), 0.18)
            * (bass * 0.045 * center_mask * smoothstep(0.0, 0.08, c0_peak));
        color = room_base + cloud_excess * warm_tint * light_gain * vignette + warm_center;

        // Soft per-channel shoulder tames ultra-saturated blue/violet peaks.
        let max_ch = max(color.r, max(color.g, color.b));
        let ch_knee = 0.62;
        let ch_ceil = 0.82;
        if (max_ch > ch_knee) {
            let ch_span = ch_ceil - ch_knee;
            let ch_excess = max_ch - ch_knee;
            let target_ch = ch_knee + ch_span * (ch_excess / (ch_excess + ch_span));
            color = color * (target_ch / max_ch);
        }

        // C1-smooth Rec.709 luminance shoulder keeps peak luminance strictly <= 0.30
        // (<= 0.295 pre-dither) so pure white Stage titles and lyrics pop cleanly.
        let lum = dot(color, vec3<f32>(0.2126, 0.7152, 0.0722));
        let knee = 0.17;
        let ceiling = 0.295;
        if (lum > knee) {
            let span = ceiling - knee;
            let excess = lum - knee;
            let target_lum = knee + span * (excess / (excess + span));
            color = color * (target_lum / lum);
        }
        color = clamp(color, vec3<f32>(0.0), vec3<f32>(1.0));
    } else {
        let base_light = vec3<f32>(0.955, 0.952, 0.960);
        let cloud_raw = sample_liquid_palette(s, c0, c1, c2, base_light);
        let pastel = mix(cloud_raw * warm_tint, vec3<f32>(1.0), 0.46);
        let tint_strength = clamp(
            0.16 + 0.12 * fold_sculpt + 0.05 * energy + bass_bloom * 0.22,
            0.0,
            0.36,
        );
        let edge_fade = mix(1.0, 0.72, smoothstep(0.35, 1.32, dist));
        color = mix(base_light, pastel, tint_strength * edge_fade);
        color = clamp(color, vec3<f32>(0.0), vec3<f32>(1.0));
    }

    let dither = (ign(in.clip_position.xy) + ign(in.clip_position.xy + vec2<f32>(17.0, 31.0)) - 1.0) / 255.0;
    color = clamp(color + vec3<f32>(dither), vec3<f32>(0.0), vec3<f32>(1.0));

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
            &uniforms.bind_group_layout,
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
            blend: self.blend,
            time: self.time,
            bass: self.bass,
            energy: self.energy,
            dark: self.dark,
        }
    }
}

// ============================================================================
// GlowShader — Main Window & Miniplayer Ambient Backdrop
// ============================================================================

/// Main-window and miniplayer ambient backdrop shader program.
///
/// Keeps `well` deep and rich while washing the upper ~55% of the window with a
/// wide, ultra-soft, low-contrast diffused bloom anchored by `colors[0]` with
/// subtle `colors[1]`/`colors[2]` drift, fading organically into `well` toward
/// the bottom and outer edges with triangular-PDF 1/255 dithering to prevent
/// banding.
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

const GLOW_WGSL: &str = r#"
struct GlowUniforms {
    well: vec4<f32>,
    colors: array<vec4<f32>, 3>,
    // x = intensity (0..1), y = time (s), z = dark (1.0/0.0), w = is_srgb (1.0/0.0)
    params: vec4<f32>,
    // x = width (px), y = height (px), z = 0.0, w = 0.0
    viewport: vec4<f32>,
};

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

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let intensity = clamp(u.params.x, 0.0, 1.0);
    let t = u.params.y;
    let is_dark = u.params.z > 0.5;
    let is_srgb = u.params.w > 0.5;

    let well = clamp(u.well.rgb, vec3<f32>(0.0), vec3<f32>(1.0));
    let alpha = clamp(u.well.a, 0.0, 1.0);

    var color = well;

    if (intensity > 0.0005) {
        let width = max(u.viewport.x, 1.0);
        let height = max(u.viewport.y, 1.0);
        let aspect = clamp(width / height, 0.65, 2.4);

        let uv = in.uv;
        let drift = t * 0.08;

        // Wide overhead bloom anchored by colors[0] with gentle warm/cool drift.
        let p0 = vec2<f32>(
            0.50 + 0.055 * sin(drift * 0.65),
            0.06 + 0.025 * cos(drift * 0.50),
        );
        let p1 = vec2<f32>(
            0.26 + 0.065 * cos(drift * 0.52 + 1.1),
            0.14 + 0.035 * sin(drift * 0.44 + 0.7),
        );
        let p2 = vec2<f32>(
            0.74 + 0.065 * sin(drift * 0.48 + 2.4),
            0.16 + 0.035 * cos(drift * 0.56 + 1.9),
        );

        let d0 = (uv - p0) / vec2<f32>(0.78, 0.52);
        let d1 = (uv - p1) / vec2<f32>(0.66, 0.46);
        let d2 = (uv - p2) / vec2<f32>(0.66, 0.46);

        let g0 = exp(-dot(d0, d0) * 1.10);
        let g1 = exp(-dot(d1, d1) * 1.25);
        let g2 = exp(-dot(d2, d2) * 1.25);

        let w0 = g0 * 1.25 + 0.25;
        let w1 = g1 * 0.48;
        let w2 = g2 * 0.46;

        let c0 = clamp(u.colors[0].rgb, vec3<f32>(0.0), vec3<f32>(1.0));
        let c1 = clamp(u.colors[1].rgb, vec3<f32>(0.0), vec3<f32>(1.0));
        let c2 = clamp(u.colors[2].rgb, vec3<f32>(0.0), vec3<f32>(1.0));

        let wash_raw = (c0 * w0 + c1 * w1 + c2 * w2) / max(w0 + w1 + w2, 0.0001);

        // Wash upper ~55% and dissolve smoothly into `well` toward bottom and edges.
        let y_bell = exp(-uv.y * uv.y * 2.85);
        let y_tail = 1.0 - smoothstep(0.0, 0.90, uv.y);
        let vertical_env = y_bell * y_tail;

        let dx = (uv.x - 0.5) * 2.0;
        let wide = smoothstep(0.8, 2.0, aspect);
        let edge_strength = mix(0.56, 0.70, wide);
        let edge_env = (1.0 - edge_strength) + edge_strength * exp(-dx * dx * 1.35);

        let g_blend = g0 * 0.60 + g1 * 0.20 + g2 * 0.20;
        let canopy = mix(0.76, 1.0, g_blend);
        let bloom = vertical_env * edge_env * canopy * intensity;

        let wash_lum = dot(wash_raw, vec3<f32>(0.2126, 0.7152, 0.0722));
        let max_ch = max(wash_raw.r, max(wash_raw.g, wash_raw.b));

        if (is_dark) {
            let softened = mix(vec3<f32>(wash_lum), wash_raw, 0.88);
            let energy_ref = max(wash_lum, max_ch * 0.55);
            let glare_damp = mix(1.0, 0.52, smoothstep(0.26, 0.72, energy_ref));
            let ambient_wash = softened * (0.58 * glare_damp);
            let mix_amt = clamp(bloom * 0.48, 0.0, 0.48);
            color = mix(well, ambient_wash, mix_amt);
        } else {
            let pastel = mix(wash_raw, vec3<f32>(1.0), 0.24);
            let dark_damp = mix(0.72, 1.0, smoothstep(0.10, 0.48, wash_lum));
            let mix_amt = clamp(bloom * 0.30 * dark_damp, 0.0, 0.30);
            color = mix(well, pastel, mix_amt);
        }

        let dither = (ign(in.clip_position.xy) + ign(in.clip_position.xy + vec2<f32>(17.0, 31.0)) - 1.0) / 255.0;
        color = clamp(color + vec3<f32>(dither), vec3<f32>(0.0), vec3<f32>(1.0));
    }

    if (is_srgb) {
        color = srgb_to_linear(color);
    }

    return vec4<f32>(color, alpha);
}
"#;

impl shader::Pipeline for GlowPipeline {
    fn new(device: &wgpu::Device, _queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let uniforms = UniformPool::<GlowUniforms>::new(device, "ytmusic_glow_uniforms");
        let render_pipeline = build_fullscreen_pipeline(
            device,
            format,
            &uniforms.bind_group_layout,
            GLOW_WGSL,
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
        GlowPrimitive {
            instance_id: next_instance_id(),
            well: self.well,
            colors: self.colors,
            intensity: self.intensity,
            dark: self.dark,
            time: self.time,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{align_of, offset_of, size_of};

    #[test]
    fn flow_uniforms_wgsl_layout_is_16_byte_aligned() {
        assert_eq!(size_of::<FlowUniforms>(), 128);
        assert_eq!(size_of::<FlowUniforms>() % 16, 0);
        assert_eq!(offset_of!(FlowUniforms, colors_a), 0);
        assert_eq!(offset_of!(FlowUniforms, colors_b), 48);
        assert_eq!(offset_of!(FlowUniforms, params), 96);
        assert_eq!(offset_of!(FlowUniforms, viewport), 112);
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
    fn color_to_f32_preserves_rgba_channels() {
        let c = Color::from_rgba(0.25, 0.5, 0.75, 0.8);
        assert_eq!(color_to_f32(c), [0.25, 0.5, 0.75, 0.8]);
    }

    #[test]
    fn uniform_sanitization_clamps_non_finite_and_out_of_range_values() {
        let flow = FlowPrimitive {
            instance_id: 1,
            colors_a: [[f32::NAN, -0.5, 2.0, 1.0]; 3],
            colors_b: [[0.5, f32::INFINITY, 0.25, f32::NEG_INFINITY]; 3],
            blend: 1.5,
            time: f32::NAN,
            bass: -0.2,
            energy: f32::INFINITY,
            dark: true,
        };
        let fu = FlowUniforms::from_primitive(&flow, [1920.0, 1080.0], true);
        assert_eq!(fu.colors_a[0], [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(fu.colors_b[0], [0.5, 0.0, 0.25, 0.0]);
        assert_eq!(fu.params, [1.0, 0.0, 0.0, 0.0]);
        assert_eq!(fu.viewport, [1920.0, 1080.0, 1.0, 1.0]);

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
    fn align_up_rounds_to_uniform_offset_boundaries() {
        assert_eq!(align_up(96, 256), 256);
        assert_eq!(align_up(128, 256), 256);
        assert_eq!(align_up(256, 256), 256);
        assert_eq!(align_up(257, 256), 512);
        assert_eq!(align_up(128, 64), 128);
        assert_eq!(align_up(96, 32), 96);
    }

    #[test]
    fn widget_constructors_build_elements() {
        let _flow: Element<'static, ()> = flow_widget(FlowShader::default());
        let _glow: Element<'static, ()> = glow_widget(GlowShader::default());
    }
}
