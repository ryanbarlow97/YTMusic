//! Frosted glass: a surface with what lies behind it showing through, blurred, as `backdrop-filter` in
//! Electron's `tokens.css`.
//!
//! A shader can only read what is already drawn, so the glass is made in the middle of a frame: what lies
//! under the surface is copied, made four times smaller, blurred and drawn back with the tint over it.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use bytemuck::{Pod, Zeroable};
use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad, Renderer as _};
use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Shell, Widget, overlay};
use iced::widget::shader;
use iced::{
    Background, Border, Color, Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector,
    mouse, wgpu,
};
use iced_wgpu::primitive::Renderer as _;

use crate::theme::Palette;

/// How many times smaller the picture is that gets blurred.
const SMALLER: f32 = 4.0;
/// Frames without use after which the textures of a surface are let go.
const IDLE_FRAMES: u32 = 240;

/// How a sheet of glass looks. The defaults are Electron's `.glass`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frost {
    /// Of the text on it.
    ink: Color,
    tint: Color,
    blur: f32,
    saturation: f32,
    radius: f32,
    floats: bool,
    dark: bool,
}

impl Frost {
    /// The player bar's glass.
    #[must_use]
    pub fn new(palette: Palette, radius: f32) -> Self {
        Self {
            ink: palette.ink,
            tint: palette
                .ground
                .scale_alpha(if palette.dark { 0.64 } else { 0.8 }),
            blur: 28.0,
            saturation: 1.7,
            radius,
            floats: true,
            dark: palette.dark,
        }
    }

    /// Glass of another colour, as thick as `alpha` says.
    #[must_use]
    pub const fn tint(mut self, color: Color, alpha: f32) -> Self {
        self.tint = Color { a: alpha, ..color };
        self
    }

    #[must_use]
    pub const fn blur(mut self, blur: f32, saturation: f32) -> Self {
        self.blur = blur;
        self.saturation = saturation;
        self
    }

    /// Glass that lies on something and casts no shadow.
    #[must_use]
    pub const fn flat(mut self) -> Self {
        self.floats = false;
        self
    }

    /// Offset, blur and strength of the two shadows (`--shadow-float`).
    const fn shadows(self) -> [[f32; 3]; 2] {
        match (self.floats, self.dark) {
            (false, _) => [[0.0, 1.0, 0.0]; 2],
            (true, true) => [[18.0, 50.0, 0.5], [4.0, 14.0, 0.3]],
            (true, false) => [[16.0, 44.0, 0.2], [3.0, 10.0, 0.1]],
        }
    }

    /// How far the shadows reach past the surface.
    fn reach(self) -> f32 {
        let [offset, blur, strength] = self.shadows()[0];
        if strength > 0.0 {
            offset + 1.5 * blur
        } else {
            1.0
        }
    }
}

/// Puts `content` on a sheet of glass of its size.
pub fn frosted<'a, Message: 'a>(
    frost: Frost,
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    Element::new(Frosted {
        frost,
        content: content.into(),
    })
}

struct Frosted<'a, Message> {
    frost: Frost,
    content: Element<'a, Message>,
}

impl<Message> Widget<Message, Theme, Renderer> for Frosted<'_, Message> {
    fn tag(&self) -> tree::Tag {
        self.content.as_widget().tag()
    }

    fn state(&self) -> tree::State {
        self.content.as_widget().state()
    }

    fn children(&self) -> Vec<Tree> {
        self.content.as_widget().children()
    }

    fn diff(&self, tree: &mut Tree) {
        self.content.as_widget().diff(tree);
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content.as_widget_mut().layout(tree, renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(tree, layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        self.content.as_widget_mut().update(
            tree, event, layout, cursor, renderer, clipboard, shell, viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content
            .as_widget()
            .mouse_interaction(tree, layout, cursor, viewport, renderer)
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let style = renderer::Style {
            text_color: self.frost.ink,
        };
        if matches!(renderer, Renderer::Secondary(_)) {
            // Without a graphics card there are no shaders
            renderer.fill_quad(
                Quad {
                    bounds,
                    border: Border::default().rounded(self.frost.radius),
                    ..Quad::default()
                },
                Background::Color(Color {
                    a: 1.0,
                    ..self.frost.tint
                }),
            );
        } else {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            renderer.draw_primitive(
                bounds.expand(self.frost.reach()),
                Pane {
                    id: NEXT.fetch_add(1, Ordering::Relaxed),
                    frost: self.frost,
                },
            );
        }
        // Boxes are drawn before shaders within a layer
        renderer.with_layer(*viewport, |renderer| {
            self.content
                .as_widget()
                .draw(tree, renderer, theme, &style, layout, cursor, viewport);
        });
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        self.content
            .as_widget_mut()
            .overlay(tree, layout, renderer, viewport, translation)
    }
}

/// One sheet of glass in one frame.
#[derive(Debug)]
struct Pane {
    id: u64,
    frost: Frost,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
struct Uniforms {
    /// The surface in the window's pixels
    pane: [f32; 4],
    /// The part of the window that was copied
    copied: [f32; 4],
    tint: [f32; 4],
    /// Width and height of the window, how far the shadows reach, the size of a point in pixels
    window: [f32; 4],
    /// Radius, saturation, the blur of the small picture, 1 when dark
    look: [f32; 4],
    /// Offset, spread and strength of each shadow
    shadows: [[f32; 4]; 2],
}

impl Uniforms {
    fn new(frost: Frost, pane: Rectangle<u32>, window: Size<u32>, scale: f32) -> Option<Self> {
        let copied = Rectangle {
            width: (pane.x + pane.width)
                .min(window.width)
                .checked_sub(pane.x)?,
            height: (pane.y + pane.height)
                .min(window.height)
                .checked_sub(pane.y)?,
            ..pane
        };
        if copied.width == 0 || copied.height == 0 {
            return None;
        }
        let rect = |r: Rectangle<u32>| [r.x as f32, r.y as f32, r.width as f32, r.height as f32];
        let [near, far] = frost
            .shadows()
            .map(|[offset, blur, strength]| [offset * scale, blur / 2.0 * scale, strength, 0.0]);
        Some(Self {
            pane: rect(pane),
            copied: rect(copied),
            tint: [frost.tint.r, frost.tint.g, frost.tint.b, frost.tint.a],
            window: [
                window.width as f32,
                window.height as f32,
                frost.reach() * scale,
                scale,
            ],
            look: [
                (frost.radius * scale).min(pane.width.min(pane.height) as f32 / 2.0),
                frost.saturation,
                frost.blur * scale / SMALLER,
                if frost.dark { 1.0 } else { 0.0 },
            ],
            shadows: [near, far],
        })
    }
}

const WGSL: &str = r#"
struct Uniforms {
    pane: vec4<f32>,
    copied: vec4<f32>,
    tint: vec4<f32>,
    window: vec4<f32>,
    look: vec4<f32>,
    shadows: array<vec4<f32>, 2>,
};

@group(0) @binding(0) var<uniform> u: Uniforms;
@group(0) @binding(1) var picture: texture_2d<f32>;
@group(0) @binding(2) var mirrored: sampler;

struct Place {
    @builtin(position) position: vec4<f32>,
    @location(0) at: vec2<f32>,
};

fn corner(index: u32) -> vec2<f32> {
    return vec2<f32>(f32(index & 1u), f32(index >> 1u));
}

@vertex
fn vs_whole(@builtin(vertex_index) index: u32) -> Place {
    let at = corner(index);
    return Place(vec4<f32>(at.x * 2.0 - 1.0, 1.0 - at.y * 2.0, 0.0, 1.0), at);
}

@fragment
fn fs_shrink(in: Place) -> @location(0) vec4<f32> {
    let texel = 1.0 / vec2<f32>(textureDimensions(picture));
    return 0.25 * (
        textureSampleLevel(picture, mirrored, in.at + texel * vec2<f32>(-1.0, -1.0), 0.0)
        + textureSampleLevel(picture, mirrored, in.at + texel * vec2<f32>(1.0, -1.0), 0.0)
        + textureSampleLevel(picture, mirrored, in.at + texel * vec2<f32>(-1.0, 1.0), 0.0)
        + textureSampleLevel(picture, mirrored, in.at + texel * vec2<f32>(1.0, 1.0), 0.0)
    );
}

fn blurred(at: vec2<f32>, along: vec2<f32>) -> vec4<f32> {
    let spread = max(u.look.z, 0.1);
    let texel = along / vec2<f32>(textureDimensions(picture));
    var sum = textureSampleLevel(picture, mirrored, at, 0.0);
    var total = 1.0;
    // Two neighbours at a time, from the place between them that has the right mix
    for (var i = 1.0; i <= ceil(3.0 * spread); i += 2.0) {
        let near = exp(-0.5 * i * i / (spread * spread));
        let far = exp(-0.5 * (i + 1.0) * (i + 1.0) / (spread * spread));
        let both = near + far;
        let step = texel * (i + far / both);
        sum += both * (textureSampleLevel(picture, mirrored, at + step, 0.0)
            + textureSampleLevel(picture, mirrored, at - step, 0.0));
        total += 2.0 * both;
    }
    return sum / total;
}

@fragment
fn fs_across(in: Place) -> @location(0) vec4<f32> {
    return blurred(in.at, vec2<f32>(1.0, 0.0));
}

@fragment
fn fs_down(in: Place) -> @location(0) vec4<f32> {
    return blurred(in.at, vec2<f32>(0.0, 1.0));
}

@vertex
fn vs_pane(@builtin(vertex_index) index: u32) -> Place {
    let at = u.pane.xy - u.window.z + corner(index) * (u.pane.zw + 2.0 * u.window.z);
    let share = at / u.window.xy;
    return Place(vec4<f32>(share.x * 2.0 - 1.0, 1.0 - share.y * 2.0, 0.0, 1.0), at);
}

// How much of a pixel lies in a rounded box around the middle
fn covered(at: vec2<f32>, half: vec2<f32>, radius: f32) -> f32 {
    let q = abs(at) - half + radius;
    let away = min(max(q.x, q.y), 0.0) + length(max(q, vec2<f32>(0.0))) - radius;
    return clamp(0.5 - away, 0.0, 1.0);
}

fn erf(x: vec2<f32>) -> vec2<f32> {
    let a = abs(x);
    var r = 1.0 + (0.278393 + (0.230389 + 0.078108 * (a * a)) * a) * a;
    r *= r;
    return sign(x) - sign(x) / (r * r);
}

// The shadow of a rounded box: exact across, eight steps down
fn shadow(at: vec2<f32>, half: vec2<f32>, spread: f32, radius: f32) -> f32 {
    let low = clamp(-3.0 * spread, at.y - half.y, at.y + half.y);
    let high = clamp(3.0 * spread, at.y - half.y, at.y + half.y);
    let step = (high - low) / 8.0;
    var sum = 0.0;
    for (var i = 0; i < 8; i++) {
        let y = low + step * (f32(i) + 0.5);
        let bend = min(half.y - radius - abs(at.y - y), 0.0);
        let side = half.x - radius + sqrt(max(0.0, radius * radius - bend * bend));
        let ends = 0.5 + 0.5 * erf((at.x + vec2<f32>(-side, side)) * (sqrt(0.5) / spread));
        sum += (ends.y - ends.x) * exp(-0.5 * y * y / (spread * spread)) * step;
    }
    return sum / (sqrt(6.2831853) * spread);
}

@fragment
fn fs_pane(in: Place) -> @location(0) vec4<f32> {
    let half = u.pane.zw / 2.0;
    let at = in.at - u.pane.xy - half;
    let radius = u.look.x;
    let point = u.window.w;
    let inside = covered(at, half, radius);

    // Once shrunk and blurred, `backdrop-filter: saturate()`, then the tint
    let behind = textureSampleLevel(picture, mirrored, (in.at - u.copied.xy) / u.copied.zw, 0.0).rgb;
    let grey = dot(behind, vec3<f32>(0.213, 0.715, 0.072));
    var glass = clamp(mix(vec3<f32>(grey), behind, u.look.y), vec3<f32>(0.0), vec3<f32>(1.0));
    glass = mix(glass, u.tint.rgb, u.tint.a);

    // `--rim`: a line all round, and light on the upper edge
    let dark = u.look.w > 0.5;
    let line = 1.0 - covered(at, half - point, max(radius - point, 0.0));
    glass = mix(glass, vec3<f32>(select(0.0, 1.0, dark)), 0.05 * line);
    let edge = 1.0 - covered(at - vec2<f32>(0.0, point), half, radius);
    glass = mix(glass, vec3<f32>(1.0), select(0.9, 0.09, dark) * edge);

    var light = 1.0;
    for (var i = 0; i < 2; i++) {
        let s = u.shadows[i];
        if (s.z > 0.0 && inside < 1.0) {
            light *= 1.0 - s.z * shadow(at - vec2<f32>(0.0, s.x), half, s.y, radius);
        }
    }
    return vec4<f32>(glass * inside, inside + (1.0 - inside) * (1.0 - light));
}
"#;

/// What is needed to draw one sheet of glass, kept for the next frame.
struct Slot {
    size: (u32, u32),
    uniforms: wgpu::Buffer,
    copy: wgpu::Texture,
    small: [wgpu::TextureView; 2],
    /// The copy, then the two small pictures
    groups: [wgpu::BindGroup; 3],
    origin: (u32, u32),
    is_used: bool,
    idle: u32,
}

struct FrostPipeline {
    format: wgpu::TextureFormat,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    shrink: wgpu::RenderPipeline,
    across: wgpu::RenderPipeline,
    down: wgpu::RenderPipeline,
    pane: wgpu::RenderPipeline,
    slots: Vec<Slot>,
    drawn: HashMap<u64, usize>,
}

impl FrostPipeline {
    fn slot(&self, device: &wgpu::Device, size: (u32, u32)) -> Slot {
        let texture = |width, height, usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some("ytmusic_frost"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.format,
                usage: usage | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
        };
        let view = |texture: &wgpu::Texture| texture.create_view(&Default::default());
        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ytmusic_frost"),
            size: size_of::<Uniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let copy = texture(size.0, size.1, wgpu::TextureUsages::COPY_DST);
        let small = [0, 1].map(|_| {
            view(&texture(
                size.0.div_ceil(SMALLER as u32),
                size.1.div_ceil(SMALLER as u32),
                wgpu::TextureUsages::RENDER_ATTACHMENT,
            ))
        });
        let group = |picture: &wgpu::TextureView| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ytmusic_frost"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: uniforms.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(picture),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                ],
            })
        };
        let groups = [group(&view(&copy)), group(&small[0]), group(&small[1])];
        Slot {
            size,
            uniforms,
            copy,
            small,
            groups,
            origin: (0, 0),
            is_used: false,
            idle: 0,
        }
    }
}

impl shader::Pipeline for FrostPipeline {
    fn new(device: &wgpu::Device, _queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ytmusic_frost"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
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
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ytmusic_frost"),
            source: wgpu::ShaderSource::Wgsl(WGSL.into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ytmusic_frost"),
            bind_group_layouts: &[&layout],
            push_constant_ranges: &[],
        });
        let pipeline = |vertex, fragment, blend| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(fragment),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some(vertex),
                    buffers: &[],
                    compilation_options: Default::default(),
                },
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleStrip,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(fragment),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: Default::default(),
                }),
                multiview: None,
                cache: None,
            })
        };
        Self {
            format,
            // Chrome blurs a surface with what it covers, mirrored at its edges
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("ytmusic_frost"),
                address_mode_u: wgpu::AddressMode::MirrorRepeat,
                address_mode_v: wgpu::AddressMode::MirrorRepeat,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            shrink: pipeline("vs_whole", "fs_shrink", None),
            across: pipeline("vs_whole", "fs_across", None),
            down: pipeline("vs_whole", "fs_down", None),
            pane: pipeline(
                "vs_pane",
                "fs_pane",
                Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
            ),
            layout,
            slots: Vec::new(),
            drawn: HashMap::new(),
        }
    }

    fn trim(&mut self) {
        self.drawn.clear();
        for slot in &mut self.slots {
            slot.idle = if slot.is_used { 0 } else { slot.idle + 1 };
            slot.is_used = false;
        }
        self.slots.retain(|slot| slot.idle < IDLE_FRAMES);
    }
}

impl shader::Primitive for Pane {
    type Pipeline = FrostPipeline;

    fn prepare(
        &self,
        pipeline: &mut FrostPipeline,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bounds: &Rectangle,
        viewport: &shader::Viewport,
    ) {
        let scale = viewport.scale_factor();
        let Some(uniforms) = on_pixels(bounds.shrink(self.frost.reach()) * scale)
            .and_then(|pane| Uniforms::new(self.frost, pane, viewport.physical_size(), scale))
        else {
            return;
        };
        let [x, y, width, height] = uniforms.copied.map(|v| v as u32);
        let free = |slot: &Slot| !slot.is_used && slot.size == (width, height);
        let index = pipeline.slots.iter().position(free).unwrap_or_else(|| {
            let slot = pipeline.slot(device, (width, height));
            pipeline.slots.push(slot);
            pipeline.slots.len() - 1
        });
        let slot = &mut pipeline.slots[index];
        slot.is_used = true;
        slot.origin = (x, y);
        queue.write_buffer(&slot.uniforms, 0, bytemuck::bytes_of(&uniforms));
        pipeline.drawn.insert(self.id, index);
    }

    fn render(
        &self,
        pipeline: &FrostPipeline,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        clip: &Rectangle<u32>,
    ) {
        let Some(slot) = pipeline
            .drawn
            .get(&self.id)
            .and_then(|at| pipeline.slots.get(*at))
        else {
            return;
        };
        let window = target.texture();
        let (x, y) = slot.origin;
        let is_within = x + slot.size.0 <= window.width() && y + slot.size.1 <= window.height();
        let can_copy = window.usage().contains(wgpu::TextureUsages::COPY_SRC) && is_within;
        if can_copy {
            encoder.copy_texture_to_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: window,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x, y, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                slot.copy.as_image_copy(),
                slot.copy.size(),
            );
        }

        let mut pass = |onto, load, clip: Option<&Rectangle<u32>>, drawn: Option<(_, usize)>| {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ytmusic_frost"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: onto,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            if let Some(clip) = clip {
                pass.set_scissor_rect(clip.x, clip.y, clip.width, clip.height);
            }
            if let Some((pipeline, picture)) = drawn {
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, &slot.groups[picture], &[]);
                pass.draw(0..4, 0..1);
            }
        };
        let [first, second] = &slot.small;
        let Color { r, g, b, .. } = self.frost.tint;
        let plain = wgpu::LoadOp::Clear(wgpu::Color {
            r: r.into(),
            g: g.into(),
            b: b.into(),
            a: 1.0,
        });
        if can_copy {
            pass(first, plain, None, Some((&pipeline.shrink, 0)));
            pass(second, plain, None, Some((&pipeline.across, 1)));
            pass(first, plain, None, Some((&pipeline.down, 2)));
        } else {
            // Nothing shines through, which is a plain surface
            pass(first, plain, None, None);
        }
        let over = wgpu::LoadOp::Load;
        pass(target, over, Some(clip), Some((&pipeline.pane, 1)));
    }
}

/// The whole pixels that iced would put a box on.
fn on_pixels(bounds: Rectangle) -> Option<Rectangle<u32>> {
    let (left, top) = (bounds.x.round().max(0.0), bounds.y.round().max(0.0));
    let right = (bounds.x + bounds.width).round();
    let bottom = (bounds.y + bounds.height).round();
    (right > left && bottom > top).then_some(Rectangle {
        x: left as u32,
        y: top as u32,
        width: (right - left) as u32,
        height: (bottom - top) as u32,
    })
}
