use bytemuck::{Pod, Zeroable};
use iced::widget::{column, container, shader, text};
use iced::{Element, Length, Rectangle, Task, Theme, window};
use lucide_icons::LUCIDE_FONT_BYTES;

#[derive(Debug, Clone)]
enum Message {
    WindowOpened(window::Id),
}

#[derive(Default)]
struct SmokeApp {
    main_window: Option<window::Id>,
}

#[derive(Debug, Clone)]
struct GlowProgram;

#[derive(Debug, Clone)]
struct GlowPrimitive {
    color: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct Uniforms {
    color: [f32; 4],
}

struct GlowPipeline {
    pipeline: iced::wgpu::RenderPipeline,
    uniform_buf: iced::wgpu::Buffer,
    bind_group: iced::wgpu::BindGroup,
}

const WGSL_SRC: &str = r#"
struct Uniforms {
    color: vec4<f32>,
};
@group(0) @binding(0) var<uniform> u: Uniforms;

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> @builtin(position) vec4<f32> {
    var pos = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -3.0),
        vec2<f32>(-1.0,  1.0),
        vec2<f32>( 3.0,  1.0)
    );
    return vec4<f32>(pos[idx], 0.0, 1.0);
}

@fragment
fn fs_main() -> @location(0) vec4<f32> {
    return u.color;
}
"#;

impl shader::Pipeline for GlowPipeline {
    fn new(
        device: &iced::wgpu::Device,
        _queue: &iced::wgpu::Queue,
        format: iced::wgpu::TextureFormat,
    ) -> Self {
        let shader = device.create_shader_module(iced::wgpu::ShaderModuleDescriptor {
            label: Some("smoke_glow"),
            source: iced::wgpu::ShaderSource::Wgsl(WGSL_SRC.into()),
        });
        let uniform_buf = device.create_buffer(&iced::wgpu::BufferDescriptor {
            label: Some("smoke_uniforms"),
            size: std::mem::size_of::<Uniforms>() as u64,
            usage: iced::wgpu::BufferUsages::UNIFORM | iced::wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let layout = device.create_bind_group_layout(&iced::wgpu::BindGroupLayoutDescriptor {
            label: Some("smoke_bgl"),
            entries: &[iced::wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: iced::wgpu::ShaderStages::FRAGMENT,
                ty: iced::wgpu::BindingType::Buffer {
                    ty: iced::wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let bind_group = device.create_bind_group(&iced::wgpu::BindGroupDescriptor {
            label: Some("smoke_bg"),
            layout: &layout,
            entries: &[iced::wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buf.as_entire_binding(),
            }],
        });
        let pipeline_layout = device.create_pipeline_layout(&iced::wgpu::PipelineLayoutDescriptor {
            label: Some("smoke_pl"),
            bind_group_layouts: &[&layout],
            push_constant_ranges: &[],
        });
        let pipeline = device.create_render_pipeline(&iced::wgpu::RenderPipelineDescriptor {
            label: Some("smoke_rp"),
            layout: Some(&pipeline_layout),
            vertex: iced::wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            primitive: iced::wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: iced::wgpu::MultisampleState::default(),
            fragment: Some(iced::wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(iced::wgpu::ColorTargetState {
                    format,
                    blend: Some(iced::wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: iced::wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            multiview: None,
            cache: None,
        });
        Self {
            pipeline,
            uniform_buf,
            bind_group,
        }
    }
}

impl shader::Primitive for GlowPrimitive {
    type Pipeline = GlowPipeline;

    fn prepare(
        &self,
        pipeline: &mut Self::Pipeline,
        _device: &iced::wgpu::Device,
        queue: &iced::wgpu::Queue,
        _bounds: &Rectangle,
        _viewport: &shader::Viewport,
    ) {
        queue.write_buffer(
            &pipeline.uniform_buf,
            0,
            bytemuck::bytes_of(&Uniforms { color: self.color }),
        );
    }

    fn draw(
        &self,
        pipeline: &Self::Pipeline,
        render_pass: &mut iced::wgpu::RenderPass<'_>,
    ) -> bool {
        render_pass.set_pipeline(&pipeline.pipeline);
        render_pass.set_bind_group(0, &pipeline.bind_group, &[]);
        render_pass.draw(0..3, 0..1);
        true
    }
}

impl shader::Program<Message> for GlowProgram {
    type State = ();
    type Primitive = GlowPrimitive;

    fn draw(
        &self,
        _state: &Self::State,
        _cursor: iced::mouse::Cursor,
        _bounds: Rectangle,
    ) -> Self::Primitive {
        GlowPrimitive {
            color: [0.12, 0.08, 0.14, 1.0],
        }
    }
}

fn boot() -> (SmokeApp, Task<Message>) {
    let (_id, open) = window::open(window::Settings::default());
    (SmokeApp::default(), open.map(Message::WindowOpened))
}

fn update(app: &mut SmokeApp, message: Message) -> Task<Message> {
    match message {
        Message::WindowOpened(id) => {
            app.main_window = Some(id);
            Task::none()
        }
    }
}

fn view(_app: &SmokeApp, _id: window::Id) -> Element<'_, Message> {
    container(column![
        lucide_icons::iced::icon_music().size(24),
        text("YTMusic Native Smoke Build"),
        shader(GlowProgram).width(Length::Fill).height(Length::Fill),
    ])
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

fn main() -> iced::Result {
    iced::daemon(boot, update, view)
        .title(|_: &SmokeApp, _| "YTMusic".to_string())
        .theme(|_: &SmokeApp, _| Theme::Dark)
        .font(LUCIDE_FONT_BYTES)
        .run()
}
