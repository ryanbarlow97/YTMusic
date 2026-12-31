//! A picture of the window that is laid over it again, so that things fade as a whole. iced can only fade
//! single colours and pictures.
//!
//! Kept before something is drawn and laid over it with a strength of 0.3, that something is there to
//! seven tenths. Kept in one frame and laid over later ones, the window goes over from one look to another.

use std::collections::HashMap;

use iced::advanced::Renderer as _;
use iced::widget::shader;
use iced::{Rectangle, Renderer, wgpu};
use iced_wgpu::primitive::Renderer as _;

/// Frames without use after which a picture is let go.
const IDLE_FRAMES: u32 = 8;

/// Whether anything can fade here. Without a graphics card there are no shaders.
pub const fn can_fade(renderer: &Renderer) -> bool {
    !matches!(renderer, Renderer::Secondary(_))
}

/// Takes the picture called `name` of all that is drawn until now.
pub fn keep(renderer: &mut Renderer, name: &'static str, window: Rectangle) {
    draw(renderer, window, Veil { name, laid: None });
}

/// Lays the picture called `name` over all that is drawn until now.
pub fn lay(renderer: &mut Renderer, name: &'static str, window: Rectangle, strength: f32) {
    let laid = Some(strength.clamp(0.0, 1.0));
    draw(renderer, window, Veil { name, laid });
}

fn draw(renderer: &mut Renderer, window: Rectangle, veil: Veil) {
    if can_fade(renderer) {
        renderer.with_layer(window, |renderer| renderer.draw_primitive(window, veil));
    }
}

#[derive(Debug)]
struct Veil {
    name: &'static str,
    /// How strongly the picture is laid over the window, or none if it is taken.
    laid: Option<f32>,
}

const WGSL: &str = r"
@group(0) @binding(0) var picture: texture_2d<f32>;
@group(0) @binding(1) var<uniform> strength: vec4<f32>;

@vertex
fn vs_window(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let at = vec2<f32>(f32(index & 1u), f32(index >> 1u));
    return vec4<f32>(at.x * 2.0 - 1.0, 1.0 - at.y * 2.0, 0.0, 1.0);
}

@fragment
fn fs_window(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let colour = textureLoad(picture, vec2<i32>(at.xy), 0).rgb;
    return vec4<f32>(colour, 1.0) * strength.x;
}
";

struct Picture {
    texture: wgpu::Texture,
    strength: wgpu::Buffer,
    group: wgpu::BindGroup,
    idle: u32,
}

struct VeilPipeline {
    format: wgpu::TextureFormat,
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
    pictures: HashMap<&'static str, Picture>,
}

impl VeilPipeline {
    fn picture(&self, device: &wgpu::Device, width: u32, height: u32) -> Picture {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ytmusic_veil"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let strength = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ytmusic_veil"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ytmusic_veil"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: strength.as_entire_binding(),
                },
            ],
        });
        Picture {
            texture,
            strength,
            group,
            idle: 0,
        }
    }
}

impl shader::Pipeline for VeilPipeline {
    fn new(device: &wgpu::Device, _queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty,
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ytmusic_veil"),
            entries: &[
                entry(
                    0,
                    wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                ),
                entry(
                    1,
                    wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                ),
            ],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ytmusic_veil"),
            source: wgpu::ShaderSource::Wgsl(WGSL.into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ytmusic_veil"),
            bind_group_layouts: &[&layout],
            push_constant_ranges: &[],
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ytmusic_veil"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_window"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..wgpu::PrimitiveState::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_window"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            multiview: None,
            cache: None,
        });
        Self {
            format,
            layout,
            pipeline,
            pictures: HashMap::new(),
        }
    }

    fn trim(&mut self) {
        self.pictures.retain(|_, picture| {
            picture.idle += 1;
            picture.idle <= IDLE_FRAMES
        });
    }
}

impl shader::Primitive for Veil {
    type Pipeline = VeilPipeline;

    fn prepare(
        &self,
        pipeline: &mut VeilPipeline,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        _bounds: &Rectangle,
        viewport: &shader::Viewport,
    ) {
        let window = viewport.physical_size();
        let fits = |picture: &Picture| {
            picture.texture.width() == window.width && picture.texture.height() == window.height
        };
        if self.laid.is_none() && !pipeline.pictures.get(self.name).is_some_and(fits) {
            let picture = pipeline.picture(device, window.width.max(1), window.height.max(1));
            pipeline.pictures.insert(self.name, picture);
        }
        if let Some(picture) = pipeline.pictures.get_mut(self.name) {
            picture.idle = 0;
            if let Some(strength) = self.laid {
                // One of another size would be out of place
                let strength = if fits(picture) { strength } else { 0.0 };
                queue.write_buffer(
                    &picture.strength,
                    0,
                    bytemuck::bytes_of(&[strength, 0.0, 0.0, 0.0]),
                );
            }
        }
    }

    fn render(
        &self,
        pipeline: &VeilPipeline,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        clip: &Rectangle<u32>,
    ) {
        let Some(picture) = pipeline.pictures.get(self.name) else {
            return;
        };
        if self.laid.is_none() {
            let window = target.texture();
            let fits = window.size() == picture.texture.size();
            if fits && window.usage().contains(wgpu::TextureUsages::COPY_SRC) {
                encoder.copy_texture_to_texture(
                    window.as_image_copy(),
                    picture.texture.as_image_copy(),
                    window.size(),
                );
            }
            return;
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("ytmusic_veil"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_scissor_rect(clip.x, clip.y, clip.width, clip.height);
        pass.set_pipeline(&pipeline.pipeline);
        pass.set_bind_group(0, &picture.group, &[]);
        pass.draw(0..4, 0..1);
    }
}
