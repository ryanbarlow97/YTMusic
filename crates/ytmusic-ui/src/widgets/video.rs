//! The picture of a music video.
//!
//! It is taken from a [`VideoScreen`] each time the window draws, and asks for the next drawing when its next
//! picture is due. The graphics card turns light and colours into what a screen shows.

use std::time::Instant;

use bytemuck::{Pod, Zeroable};
use iced::widget::shader::{self, Action};
use iced::{Element, Event, Length, Rectangle, Size, mouse, wgpu, window};
use ytmusic_audio::{Picture, VideoScreen};

use crate::shaders::{
    UniformPool, build_fullscreen_pipeline, next_instance_id, physical_dimensions,
};

/// Shapes that are almost the same would leave a black line along an edge.
const SAME_SHAPE: f32 = 0.02;

/// How much a picture takes up of a space each way, if its shape is that many times as wide as the space's.
fn shares(shape: f32) -> [f32; 2] {
    if (shape - 1.0).abs() < SAME_SHAPE {
        [shape.max(1.0), (1.0 / shape).max(1.0)]
    } else {
        [shape.min(1.0), (1.0 / shape).min(1.0)]
    }
}

/// The part of `space` that [`video`] shows a picture of this shape (width over height) in.
pub fn fitted(space: Size, shape: f32) -> Size {
    let [width, height] = shares(shape / (space.width / space.height));
    Size::new(space.width * width.min(1.0), space.height * height.min(1.0))
}

/// Shows all of a video, on black where it has another shape.
pub fn video<'a, Message: 'a>(
    screen: &VideoScreen,
    size: Size,
    radius: f32,
) -> Element<'a, Message> {
    iced::widget::shader(Video {
        screen: screen.clone(),
        radius,
    })
    .width(Length::Fixed(size.width))
    .height(Length::Fixed(size.height))
    .into()
}

struct Video {
    screen: VideoScreen,
    radius: f32,
}

impl<Message> shader::Program<Message> for Video {
    type State = ();
    type Primitive = VideoPrimitive;

    fn update(
        &self,
        _state: &mut Self::State,
        event: &Event,
        _bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Option<Action<Message>> {
        let Event::Window(window::Event::RedrawRequested(_)) = event else {
            return None;
        };
        let left = self.screen.stays_for()?;
        Some(Action::request_redraw_at(Instant::now() + left))
    }

    fn draw(&self, _: &Self::State, _: mouse::Cursor, _: Rectangle) -> Self::Primitive {
        VideoPrimitive {
            instance_id: next_instance_id(),
            screen: self.screen.clone(),
            radius: self.radius,
        }
    }
}

#[derive(Debug)]
struct VideoPrimitive {
    instance_id: u64,
    screen: VideoScreen,
    radius: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
struct Look {
    /// Where the picture is in its space, as place and size in shares of that.
    place: [f32; 4],
    /// The size of the space and the radius of its corners in pixels, and whether colours are linear.
    space: [f32; 4],
    /// The size of the light, and how many looks are taken at it for one pixel each way.
    light: [f32; 4],
    /// What black is, and how far light and colours go.
    range: [f32; 4],
}

impl Look {
    fn new(picture: &Picture, space: [f32; 2], radius: f32, linear: bool) -> Self {
        /// Each look takes in two dots, so this is enough for a picture that is 12 times as large.
        const MOST_LOOKS: f32 = 6.0;
        let size = [picture.width as f32, picture.height as f32];
        let share = shares((size[0] / size[1]) / (space[0] / space[1]));
        let looks: [f32; 2] = std::array::from_fn(|axis| {
            let dots = size[axis] / (space[axis] * share[axis]);
            (dots / 2.0).ceil().clamp(1.0, MOST_LOOKS)
        });
        let range = if picture.full_range {
            [0.0, 1.0, 1.0, 0.0]
        } else {
            [16.0 / 255.0, 255.0 / 219.0, 255.0 / 224.0, 0.0]
        };
        Self {
            place: [
                (1.0 - share[0]) / 2.0,
                (1.0 - share[1]) / 2.0,
                share[0],
                share[1],
            ],
            space: [space[0], space[1], radius, if linear { 1.0 } else { 0.0 }],
            light: [size[0], size[1], looks[0], looks[1]],
            range,
        }
    }
}

const VIDEO_WGSL: &str = r#"
struct Look {
    place: vec4<f32>,
    space: vec4<f32>,
    light: vec4<f32>,
    range: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> look: Look;
@group(1) @binding(0)
var light: texture_2d<f32>;
@group(1) @binding(1)
var blue: texture_2d<f32>;
@group(1) @binding(2)
var red: texture_2d<f32>;
@group(1) @binding(3)
var smooth_sampler: sampler;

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

fn linear(colour: vec3<f32>) -> vec3<f32> {
    let low = colour / 12.92;
    let high = pow((colour + 0.055) / 1.055, vec3<f32>(2.4));
    return select(high, low, colour <= vec3<f32>(0.04045));
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let pixel = in.uv * look.space.xy;
    let half = look.space.xy * 0.5;
    let radius = min(look.space.z, min(half.x, half.y));
    let corner = abs(pixel - half) - (half - radius);
    let outside = length(max(corner, vec2<f32>(0.0))) + min(max(corner.x, corner.y), 0.0) - radius;
    var alpha = 1.0;
    if radius > 0.0 {
        alpha = clamp(0.5 - outside, 0.0, 1.0);
    }

    // A pixel that is part picture and part black gets some of both
    let at = (in.uv - look.place.xy) / look.place.zw;
    let step = 1.0 / (look.space.xy * look.place.zw);
    let inside = clamp(min(at, 1.0 - at) / step + 0.5, vec2<f32>(0.0), vec2<f32>(1.0));
    let there = inside.x * inside.y;

    // Several looks for a picture that is shown much smaller than it is, or thin lines would flicker
    let looks = vec2<i32>(look.light.zw);
    var sum = vec3<f32>(0.0);
    for (var y = 0; y < looks.y; y += 1) {
        for (var x = 0; x < looks.x; x += 1) {
            let off = (vec2<f32>(f32(x), f32(y)) + 0.5) / look.light.zw - 0.5;
            let p = clamp(at + off * step, vec2<f32>(0.0), vec2<f32>(1.0));
            // Colours belong to the left one of each two dots
            let c = p + vec2<f32>(0.5 / look.light.x, 0.0);
            sum += vec3<f32>(
                textureSampleLevel(light, smooth_sampler, p, 0.0).r,
                textureSampleLevel(blue, smooth_sampler, c, 0.0).r,
                textureSampleLevel(red, smooth_sampler, c, 0.0).r,
            );
        }
    }
    let seen = sum / (look.light.z * look.light.w);
    let l = (seen.x - look.range.x) * look.range.y;
    let b = (seen.y - 128.0 / 255.0) * look.range.z;
    let r = (seen.z - 128.0 / 255.0) * look.range.z;
    var colour = vec3<f32>(l + 1.5748 * r, l - 0.1873 * b - 0.4681 * r, l + 1.8556 * b);
    colour = clamp(colour, vec3<f32>(0.0), vec3<f32>(1.0)) * there;
    if look.space.w > 0.5 {
        colour = linear(colour);
    }
    return vec4<f32>(colour, alpha);
}
"#;

struct Planes {
    textures: [wgpu::Texture; 3],
    bind_group: wgpu::BindGroup,
    size: (u32, u32),
    number: u64,
}

struct VideoPipeline {
    render_pipeline: wgpu::RenderPipeline,
    uniforms: UniformPool<Look>,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    linear: bool,
    planes: Option<Planes>,
}

impl VideoPipeline {
    fn planes(&self, device: &wgpu::Device, picture: &Picture) -> Planes {
        let (width, height) = (picture.width, picture.height);
        let colour = picture.colour_size();
        let textures = [(width, height), colour, colour].map(|(width, height)| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some("ytmusic_video"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::R8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            })
        });
        let views = textures
            .each_ref()
            .map(|texture| texture.create_view(&wgpu::TextureViewDescriptor::default()));
        let view = |binding: u32| wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::TextureView(&views[binding as usize]),
        };
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ytmusic_video"),
            layout: &self.layout,
            entries: &[
                view(0),
                view(1),
                view(2),
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        Planes {
            textures,
            bind_group,
            size: (width, height),
            number: u64::MAX,
        }
    }
}

fn upload(queue: &wgpu::Queue, planes: &Planes, picture: &Picture) {
    let mut rest = picture.planes.as_slice();
    for texture in &planes.textures {
        let size = texture.size();
        let (plane, after) = rest.split_at((size.width * size.height) as usize);
        rest = after;
        queue.write_texture(
            texture.as_image_copy(),
            plane,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(size.width),
                rows_per_image: None,
            },
            size,
        );
    }
}

impl shader::Pipeline for VideoPipeline {
    fn new(device: &wgpu::Device, _queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let uniforms = UniformPool::<Look>::new(device, "ytmusic_video_look");
        let texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ytmusic_video"),
            entries: &[
                texture(0),
                texture(1),
                texture(2),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let render_pipeline = build_fullscreen_pipeline(
            device,
            format,
            &[&uniforms.bind_group_layout, &layout],
            VIDEO_WGSL,
            "ytmusic_video_pipeline",
        );
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ytmusic_video"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..wgpu::SamplerDescriptor::default()
        });
        Self {
            render_pipeline,
            uniforms,
            layout,
            sampler,
            linear: format.is_srgb(),
            planes: None,
        }
    }

    fn trim(&mut self) {
        self.uniforms.trim();
    }
}

impl shader::Primitive for VideoPrimitive {
    type Pipeline = VideoPipeline;

    fn prepare(
        &self,
        pipeline: &mut Self::Pipeline,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bounds: &Rectangle,
        viewport: &shader::Viewport,
    ) {
        let Some(picture) = self.screen.picture() else {
            pipeline.planes = None;
            return;
        };
        let size = (picture.width, picture.height);
        let mut planes = pipeline
            .planes
            .take()
            .filter(|planes| planes.size == size)
            .unwrap_or_else(|| pipeline.planes(device, &picture));
        if planes.number != picture.number {
            upload(queue, &planes, &picture);
            planes.number = picture.number;
        }
        pipeline.planes = Some(planes);

        let look = Look::new(
            &picture,
            physical_dimensions(bounds, viewport),
            self.radius * viewport.scale_factor(),
            pipeline.linear,
        );
        pipeline
            .uniforms
            .prepare_slot(device, queue, self.instance_id, look);
    }

    fn draw(&self, pipeline: &Self::Pipeline, render_pass: &mut wgpu::RenderPass<'_>) -> bool {
        if let Some((offset, planes)) = pipeline
            .uniforms
            .offset_for(self.instance_id)
            .zip(pipeline.planes.as_ref())
        {
            render_pass.set_pipeline(&pipeline.render_pipeline);
            render_pass.set_bind_group(0, &pipeline.uniforms.bind_group, &[offset]);
            render_pass.set_bind_group(1, &planes.bind_group, &[]);
            render_pass.draw(0..3, 0..1);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(width: u32, height: u32) -> Picture {
        Picture {
            number: 1,
            width,
            height,
            at_secs: 0.0,
            full_range: false,
            planes: Vec::new(),
        }
    }

    #[test]
    fn all_of_a_video_shows_without_thin_lines_next_to_it() {
        let place =
            |width, height| Look::new(&picture(width, height), [1600.0, 900.0], 18.0, false).place;
        assert_eq!(place(1920, 1080), [0.0, 0.0, 1.0, 1.0]);
        // 4:3 has black at the sides, a wide one above and below
        assert_eq!(place(1440, 1080), [0.125, 0.0, 0.75, 1.0]);
        let wide = place(1920, 800);
        assert_eq!((wide[0], wide[2]), (0.0, 1.0));
        assert!((wide[3] - 800.0 / 1080.0).abs() < 1e-4);
        // One line less than it should have: covers the space instead
        let almost = place(1920, 1072);
        assert!(almost[0] < 0.0 && almost[2] > 1.0 && almost[3] == 1.0);
    }

    #[test]
    fn the_room_for_a_picture_is_known_without_drawing_it() {
        let wide = 16.0 / 9.0;
        let of = |width, height, shape| {
            let room = fitted(Size::new(width, height), shape);
            (room.width.round(), room.height.round())
        };
        assert_eq!(of(320.0, 320.0, wide), (320.0, 180.0));
        assert_eq!(of(640.0, 320.0, wide), (569.0, 320.0));
        // Almost the same shape leaves nothing free
        assert_eq!(of(320.0, 182.0, wide), (320.0, 182.0));
    }

    #[test]
    fn small_ones_are_looked_at_more_often() {
        let looks = |space: [f32; 2]| {
            let light = Look::new(&picture(1920, 1080), space, 0.0, false).light;
            (light[2], light[3])
        };
        assert_eq!(looks([1920.0, 1080.0]), (1.0, 1.0));
        assert_eq!(looks([2560.0, 1440.0]), (1.0, 1.0));
        assert_eq!(looks([320.0, 180.0]), (3.0, 3.0));
        assert_eq!(looks([32.0, 18.0]), (6.0, 6.0));
        assert_eq!(std::mem::size_of::<Look>(), 64);
    }
}
