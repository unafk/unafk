//! Draws the picture. A decoded frame is NV12; its two planes go to the GPU
//! as they are, and a small shader turns them into colours, so nothing is
//! converted on the CPU. A frame is uploaded once, when it is new.

use std::sync::Arc;

use eframe::egui;
use eframe::egui_wgpu::{self, wgpu};
use unafk_core::Frame;

// Limited-range BT.709, which is what the hosts send: luma 16–235, chroma
// 16–240 around 128.
const Y_FLOOR: f32 = 16.0 / 255.0;
const Y_GAIN: f32 = 255.0 / 219.0;
const C_ZERO: f32 = 128.0 / 255.0;
const C_GAIN: f32 = 255.0 / 224.0;
const R_V: f32 = 1.5748;
const G_U: f32 = -0.1873;
const G_V: f32 = -0.4681;
const B_U: f32 = 1.8556;

/// What the shader computes, for one pixel: 0–1 in, 0–1 out before clamping.
#[cfg(test)]
fn rgb(y: f32, u: f32, v: f32) -> [f32; 3] {
    let l = (y - Y_FLOOR) * Y_GAIN;
    let (u, v) = ((u - C_ZERO) * C_GAIN, (v - C_ZERO) * C_GAIN);
    [l + R_V * v, l + G_U * u + G_V * v, l + B_U * u]
}

fn shader(to_linear: bool) -> String {
    format!(
        r#"
struct Out {{
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
}};

// One triangle that covers the viewport, which egui sets to the picture's place.
@vertex
fn vs(@builtin(vertex_index) i: u32) -> Out {{
    let p = vec2<f32>(f32(i32(i & 1u) * 4 - 1), f32(i32(i >> 1u) * 4 - 1));
    var o: Out;
    o.pos = vec4<f32>(p, 0.0, 1.0);
    o.uv = vec2<f32>((p.x + 1.0) * 0.5, (1.0 - p.y) * 0.5);
    return o;
}}

@group(0) @binding(0) var luma: texture_2d<f32>;
@group(0) @binding(1) var chroma: texture_2d<f32>;
@group(0) @binding(2) var smp: sampler;

@fragment
fn fs(in: Out) -> @location(0) vec4<f32> {{
    let l = (textureSample(luma, smp, in.uv).r - {Y_FLOOR}) * {Y_GAIN};
    let c = (textureSample(chroma, smp, in.uv).rg - vec2<f32>({C_ZERO})) * {C_GAIN};
    var rgb = clamp(vec3<f32>(l + {R_V} * c.y, l + ({G_U}) * c.x + ({G_V}) * c.y, l + {B_U} * c.x), vec3<f32>(0.0), vec3<f32>(1.0));
    if ({to_linear}) {{
        // The target stores linear light and encodes it itself.
        rgb = pow(rgb, vec3<f32>(2.2));
    }}
    return vec4<f32>(rgb, 1.0);
}}
"#
    )
}

struct Planes {
    w: u32,
    h: u32,
    luma: wgpu::Texture,
    chroma: wgpu::Texture,
    bind: wgpu::BindGroup,
}

/// Lives in egui's renderer for as long as the window does.
pub struct Video {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    planes: Option<Planes>,
    /// The serial of the frame the textures hold.
    serial: u64,
}

/// Builds the pipeline and hands it to egui's renderer.
pub fn install(state: &egui_wgpu::RenderState) {
    let device = &state.device;
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("unafk picture"),
        source: wgpu::ShaderSource::Wgsl(shader(state.target_format.is_srgb()).into()),
    });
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
        label: Some("unafk picture"),
        entries: &[
            texture(0),
            texture(1),
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ],
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("unafk picture"),
        bind_group_layouts: &[Some(&layout)],
        immediate_size: 0,
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("unafk picture"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState { module: &module, entry_point: Some("vs"), buffers: &[], compilation_options: Default::default() },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs"),
            targets: &[Some(wgpu::ColorTargetState { format: state.target_format, blend: None, write_mask: wgpu::ColorWrites::ALL })],
            compilation_options: Default::default(),
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    });
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("unafk picture"),
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });
    state.renderer.write().callback_resources.insert(Video { pipeline, layout, sampler, planes: None, serial: 0 });
}

impl Video {
    fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, frame: &Frame, serial: u64) {
        let (w, h) = (frame.w, frame.h);
        let (cw, ch) = (w / 2, h.div_ceil(2));
        if w == 0 || h == 0 || cw == 0 || frame.nv12.len() < (w * h + w * ch) as usize {
            return;
        }
        if self.planes.as_ref().is_some_and(|p| (p.w, p.h) == (w, h)) && self.serial == serial {
            return;
        }
        if !self.planes.as_ref().is_some_and(|p| (p.w, p.h) == (w, h)) {
            let plane = |label, width, height, format| {
                device.create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                })
            };
            let luma = plane("unafk luma", w, h, wgpu::TextureFormat::R8Unorm);
            let chroma = plane("unafk chroma", cw, ch, wgpu::TextureFormat::Rg8Unorm);
            let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("unafk picture"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&luma.create_view(&Default::default())) },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&chroma.create_view(&Default::default())) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                ],
            });
            self.planes = Some(Planes { w, h, luma, chroma, bind });
        }
        let Some(p) = &self.planes else { return };
        let write = |texture: &wgpu::Texture, data: &[u8], row: u32, width, height| {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo { texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
                data,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(height) },
                wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            );
        };
        write(&p.luma, frame.y(), w, w, h);
        // A chroma row is `w` bytes: `w / 2` pairs.
        write(&p.chroma, &frame.uv()[..(w * ch) as usize], w, cw, ch);
        self.serial = serial;
    }
}

/// One paint of the picture: egui calls it while drawing the window.
pub struct Paint {
    pub frame: Arc<Frame>,
    pub serial: u64,
}

impl egui_wgpu::CallbackTrait for Paint {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        _screen: &egui_wgpu::ScreenDescriptor,
        _encoder: &mut wgpu::CommandEncoder,
        resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        if let Some(video) = resources.get_mut::<Video>() {
            video.upload(device, queue, &self.frame, self.serial);
        }
        Vec::new()
    }

    fn paint(&self, _info: egui::PaintCallbackInfo, pass: &mut wgpu::RenderPass<'static>, resources: &egui_wgpu::CallbackResources) {
        let Some(video) = resources.get::<Video>() else { return };
        let Some(planes) = &video.planes else { return };
        pass.set_pipeline(&video.pipeline);
        pass.set_bind_group(0, &planes.bind, &[]);
        pass.draw(0..3, 0..1);
    }
}

/// Where a `w`×`h` picture goes inside `area`: as large as fits, centred.
pub fn letterbox(area: egui::Rect, w: u32, h: u32) -> egui::Rect {
    if w == 0 || h == 0 || area.width() <= 0.0 || area.height() <= 0.0 {
        return area;
    }
    let scale = (area.width() / w as f32).min(area.height() / h as f32);
    egui::Rect::from_center_size(area.center(), egui::vec2(w as f32 * scale, h as f32 * scale))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn black_white_and_grey() {
        let close = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.004);
        assert!(close(rgb(16.0 / 255.0, C_ZERO, C_ZERO), [0.0, 0.0, 0.0]));
        assert!(close(rgb(235.0 / 255.0, C_ZERO, C_ZERO), [1.0, 1.0, 1.0]));
        let grey = rgb(126.0 / 255.0, C_ZERO, C_ZERO);
        assert!(grey[0] == grey[1] && grey[1] == grey[2]);
    }

    #[test]
    fn agrees_with_the_screenshot_conversion() {
        // `Frame::rgba` is what an assistant's screenshot is made with; the
        // window must show the same colours.
        for (y, u, v) in [(81u8, 90u8, 240u8), (145, 54, 34), (41, 240, 110), (180, 128, 128), (60, 200, 60)] {
            let frame = Frame { w: 2, h: 2, nv12: vec![y, y, y, y, u, v] };
            let cpu = frame.rgba();
            let gpu = rgb(y as f32 / 255.0, u as f32 / 255.0, v as f32 / 255.0);
            for i in 0..3 {
                let shown = gpu[i].clamp(0.0, 1.0) * 255.0;
                assert!((shown - cpu[i] as f32).abs() <= 1.5, "{y},{u},{v}: {shown} and {}", cpu[i]);
            }
        }
    }

    #[test]
    fn the_shader_is_valid() {
        use eframe::wgpu::naga;
        for to_linear in [false, true] {
            let module = naga::front::wgsl::parse_str(&shader(to_linear)).expect("the shader parses");
            naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty())
                .validate(&module)
                .expect("the shader is valid");
            assert_eq!(module.entry_points.len(), 2);
        }
    }

    #[test]
    fn letterboxing() {
        let area = egui::Rect::from_min_size(egui::pos2(0.0, 44.0), egui::vec2(1000.0, 1000.0));
        let r = letterbox(area, 1920, 1080);
        assert_eq!(r.width(), 1000.0);
        assert!((r.height() - 562.5).abs() < 0.01);
        assert_eq!(r.center(), area.center());
        let wide = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(4000.0, 1080.0));
        assert_eq!(letterbox(wide, 1920, 1080).width(), 1920.0);
    }
}
