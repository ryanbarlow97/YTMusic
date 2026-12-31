//! YTMusic: the finished picture in the way that a screen with gamma 2.2 expects it.
//!
//! Colours are meant as sRGB, which is lighter than gamma 2.2 where it is dark. KWin says which of the two
//! a screen has, and Chrome converts what it draws.
use std::sync::atomic::{AtomicBool, Ordering};

static GAMMA_22: AtomicBool = AtomicBool::new(false);

/// Converts every frame from now on.
pub fn use_gamma_22() {
    GAMMA_22.store(true, Ordering::Relaxed);
}

pub(crate) fn is_converted(format: wgpu::TextureFormat) -> bool {
    GAMMA_22.load(Ordering::Relaxed) && !format.is_srgb()
}

const WGSL: &str = "
@group(0) @binding(0) var picture: texture_2d<f32>;

@vertex
fn vs(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let at = vec2<f32>(f32(index & 1u), f32(index >> 1u));
    return vec4<f32>(at * 4.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let srgb = textureLoad(picture, vec2<i32>(at.xy), 0);
    let light = select(
        pow((srgb.rgb + 0.055) / 1.055, vec3<f32>(2.4)),
        srgb.rgb / 12.92,
        srgb.rgb <= vec3<f32>(0.04045),
    );
    return vec4<f32>(pow(light, vec3<f32>(1.0 / 2.2)), srgb.a);
}
";

/// The picture of a window before it is converted.
pub(crate) struct Screen {
    pub(crate) view: wgpu::TextureView,
    group: wgpu::BindGroup,
    pipeline: wgpu::RenderPipeline,
}

impl Screen {
    pub(crate) fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        size: wgpu::Extent3d,
    ) -> Self {
        let view = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("iced_wgpu.screen"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            })
            .create_view(&wgpu::TextureViewDescriptor::default());
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("iced_wgpu.screen"),
            source: wgpu::ShaderSource::Wgsl(WGSL.into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("iced_wgpu.screen"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs"),
                targets: &[Some(format.into())],
                compilation_options: Default::default(),
            }),
            multiview: None,
            cache: None,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("iced_wgpu.screen"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            }],
        });
        Self {
            view,
            group,
            pipeline,
        }
    }

    pub(crate) fn fits(&self, frame: &wgpu::Texture) -> bool {
        let own = self.view.texture();
        own.size() == frame.size() && own.format() == frame.format()
    }

    pub(crate) fn convert(&self, encoder: &mut wgpu::CommandEncoder, frame: &wgpu::TextureView) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("iced_wgpu.screen"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: frame,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.group, &[]);
        pass.draw(0..3, 0..1);
    }
}
