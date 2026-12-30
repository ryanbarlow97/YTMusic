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

        let bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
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
/// Renders four slowly drifting, domain-warped organic light lobes that breathe
/// smoothly with bass and RMS energy, crossfade seamlessly across track
/// changes, and honor a strict dark-mode luminance ceiling (`<= 0.36`) so crisp
/// white lyrics remain effortlessly readable.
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
    fn from_primitive(
        primitive: &FlowPrimitive,
        dimensions: [f32; 2],
        is_srgb: bool,
    ) -> Self {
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

    let c0 = mix(u.colors_a[0].rgb, u.colors_b[0].rgb, blend);
    let c1 = mix(u.colors_a[1].rgb, u.colors_b[1].rgb, blend);
    let c2 = mix(u.colors_a[2].rgb, u.colors_b[2].rgb, blend);
    let c3 = clamp(mix(c0, c2, 0.45) * 0.82 + c1 * 0.24, vec3<f32>(0.0), vec3<f32>(1.0));

    var p = (in.uv - vec2<f32>(0.5, 0.5)) * vec2<f32>(aspect, 1.0);
    let dist = length(p);
    let breath = 1.0 - bass * 0.09 * smoothstep(1.15, 0.0, dist);
    p = p * breath;

    let slow_t = t * 0.36;
    var q = p * 1.06;
    for (var i: i32 = 1; i <= 4; i = i + 1) {
        let fi = f32(i);
        let amp = 0.32 / fi;
        q = q + amp * vec2<f32>(
            sin(fi * 1.46 * q.y + slow_t * (0.84 + 0.18 * fi) + fi * 1.73),
            cos(fi * 1.34 * q.x - slow_t * (0.71 + 0.22 * fi) + fi * 2.41),
        );
    }

    let n_shift = vec2<f32>(
        organic_noise(q * 0.85 + vec2<f32>(slow_t * 0.14, -slow_t * 0.11)),
        organic_noise(q * 0.85 + vec2<f32>(-slow_t * 0.12 + 4.3, slow_t * 0.15 + 1.9)),
    );
    let w = mix(p, q * 0.66, 0.56) + n_shift * 0.14;

    let span_x = clamp(aspect, 0.7, 1.85) * 0.52;
    let pos0 = vec2<f32>(
        cos(slow_t * 0.43 + 0.4) * span_x - 0.12,
        sin(slow_t * 0.31 + 1.1) * 0.32 - 0.07,
    );
    let pos1 = vec2<f32>(
        sin(slow_t * 0.37 + 2.3) * span_x + 0.14,
        cos(slow_t * 0.41 + 0.5) * 0.34 + 0.04,
    );
    let pos2 = vec2<f32>(
        cos(slow_t * 0.29 + 4.1) * (span_x * 0.88) - 0.05,
        sin(slow_t * 0.47 + 3.2) * 0.30 + 0.12,
    );
    let pos3 = vec2<f32>(
        sin(slow_t * 0.51 + 1.7) * (span_x * 0.55),
        cos(slow_t * 0.35 + 2.8) * 0.22 - 0.03,
    );

    let radius_scale = 1.0 + bass * 0.20 + energy * 0.10;
    let d0 = length(w - pos0) / (0.78 * radius_scale);
    let d1 = length(w - pos1) / (0.82 * radius_scale);
    let d2 = length(w - pos2) / (0.74 * radius_scale);
    let d3 = length(w - pos3) / (0.68 * (1.0 + bass * 0.26 + energy * 0.08));

    let m0 = exp(-d0 * d0 * 1.42);
    let m1 = exp(-d1 * d1 * 1.38);
    let m2 = exp(-d2 * d2 * 1.46);
    let m3 = exp(-d3 * d3 * 1.50);

    let fold = 0.5 + 0.5 * sin(q.x * 1.85 + q.y * 2.15 + slow_t * 0.35);
    let fold_alt = 0.5 + 0.5 * cos(q.y * 1.55 - q.x * 1.35 - slow_t * 0.28);

    let w0 = m0 * (0.90 + 0.20 * fold);
    let w1 = m1 * (0.88 + 0.22 * (1.0 - fold));
    let w2 = m2 * (0.86 + 0.24 * fold_alt);
    let w3 = m3 * (0.70 + 0.30 * bass + 0.14 * energy);

    let weight_sum = w0 + w1 + w2 + w3;
    let field_color = (c0 * w0 + c1 * w1 + c2 * w2 + c3 * w3) / max(weight_sum, 0.0001);
    let field_density = clamp(weight_sum * 0.68, 0.0, 1.0);

    let warmth = vec3<f32>(
        1.0 + bass * 0.06,
        1.0 + bass * 0.02,
        1.0 - bass * 0.03,
    );
    let center_swell = bass * 0.25 * smoothstep(1.10, 0.05, dist);

    var color: vec3<f32>;
    if (is_dark) {
        let base_dark = vec3<f32>(0.030, 0.029, 0.034);
        let light_gain = 0.56 + 0.22 * fold + 0.12 * energy + center_swell;
        color = mix(base_dark, field_color * warmth * light_gain, 0.28 + 0.72 * field_density);

        let vignette = mix(1.0, 0.56, smoothstep(0.32, 1.28, dist));
        color = max(color * vignette, vec3<f32>(0.0));

        // C1-smooth luminance shoulder keeps peak luminance strictly <= 0.36.
        let lum = dot(color, vec3<f32>(0.2126, 0.7152, 0.0722));
        let knee = 0.20;
        let ceiling = 0.355;
        if (lum > knee) {
            let span = ceiling - knee;
            let excess = lum - knee;
            let target_lum = knee + span * (excess / (excess + span));
            color = color * (target_lum / lum);
        }
        color = clamp(color, vec3<f32>(0.0), vec3<f32>(1.0));
    } else {
        let base_light = vec3<f32>(0.955, 0.952, 0.962);
        let pastel = mix(field_color * warmth, vec3<f32>(1.0), 0.44);
        let tint_strength = clamp(
            (0.18 + 0.14 * field_density + 0.06 * energy + center_swell * 0.30)
                * mix(0.86, 1.0, fold),
            0.0,
            0.40,
        );
        let edge_lift = mix(1.0, 0.78, smoothstep(0.35, 1.30, dist));
        color = mix(base_light, pastel, tint_strength * edge_lift);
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
/// Renders a subtle, ultra-smooth top-left / top-right diffused radial artwork
/// wash over `well`, fading gracefully toward the bottom with fine 1/255
/// dithering to eliminate banding in dark gradients.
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
    fn from_primitive(
        primitive: &GlowPrimitive,
        dimensions: [f32; 2],
        is_srgb: bool,
    ) -> Self {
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
        let aspect = clamp(width / height, 0.6, 2.4);
        let aspect_scale = sqrt(aspect * 0.75);

        let drift = t * 0.14;
        let uv = in.uv;

        let p0 = vec2<f32>(0.12 + 0.024 * sin(drift * 0.9), -0.05 + 0.015 * cos(drift * 0.7));
        let p1 = vec2<f32>(0.88 + 0.024 * cos(drift * 0.8 + 1.4), -0.04 + 0.015 * sin(drift * 0.6 + 0.9));
        let p2 = vec2<f32>(0.50 + 0.030 * sin(drift * 0.5 + 2.6), -0.10 + 0.015 * cos(drift * 0.75 + 2.1));

        let r0 = vec2<f32>(0.58 / aspect_scale, 0.56);
        let r1 = vec2<f32>(0.62 / aspect_scale, 0.58);
        let r2 = vec2<f32>(0.54 / aspect_scale, 0.46);

        let d0 = (uv - p0) / r0;
        let d1 = (uv - p1) / r1;
        let d2 = (uv - p2) / r2;

        let w0 = exp(-dot(d0, d0) * 1.65);
        let w1 = exp(-dot(d1, d1) * 1.60);
        let w2 = exp(-dot(d2, d2) * 1.85) * 0.65;

        let w_sum = w0 + w1 + w2;
        let c0 = clamp(u.colors[0].rgb, vec3<f32>(0.0), vec3<f32>(1.0));
        let c1 = clamp(u.colors[1].rgb, vec3<f32>(0.0), vec3<f32>(1.0));
        let c2 = clamp(u.colors[2].rgb, vec3<f32>(0.0), vec3<f32>(1.0));

        let wash_raw = (c0 * w0 + c1 * w1 + c2 * w2) / max(w_sum, 0.0001);

        let vertical_fade = smoothstep(0.94, 0.0, uv.y);
        let vertical_curve = vertical_fade * sqrt(vertical_fade);
        let coverage = clamp(w_sum * 0.82, 0.0, 1.0) * vertical_curve * intensity;

        let wash_lum = dot(wash_raw, vec3<f32>(0.2126, 0.7152, 0.0722));

        if (is_dark) {
            let vivid = clamp(mix(vec3<f32>(wash_lum), wash_raw, 1.18), vec3<f32>(0.0), vec3<f32>(1.0));
            let bright_damp = mix(1.0, 0.42, smoothstep(0.35, 0.88, wash_lum));
            let mix_amt = coverage * 0.30 * bright_damp;
            color = mix(well, vivid, mix_amt);
        } else {
            let pastel = mix(wash_raw, vec3<f32>(1.0), 0.36);
            let dark_damp = mix(0.68, 1.0, smoothstep(0.08, 0.45, wash_lum));
            let mix_amt = coverage * 0.22 * dark_damp;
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
