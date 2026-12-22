//! Puts the CPU-rasterized frame on screen.
//!
//! wgpu owns only the surface: the frame lives in a storage buffer (a
//! texture would force 256-byte row alignment on the rasterizer) and a
//! single oversized triangle's fragment shader unpacks it. The surface
//! format is deliberately non-sRGB — the rasterizer's bytes are already
//! display-ready, and an sRGB surface would re-encode and brighten them.

use std::error::Error;
use std::sync::Arc;

use winit::window::Window;

pub const FRAME_SHADER: &str = "
struct Dims {
    frame_w: u32,
    frame_h: u32,
    surface_w: u32,
    surface_h: u32,
}

@group(0) @binding(0) var<uniform> dims: Dims;
@group(0) @binding(1) var<storage, read> frame: array<u32>;

@vertex
fn vs(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let x = f32(i32(index / 2u)) * 4.0 - 1.0;
    let y = f32(i32(index & 1u)) * 4.0 - 1.0;
    return vec4<f32>(x, y, 0.0, 1.0);
}

@fragment
fn fs(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let x = min(u32(position.x * f32(dims.frame_w) / f32(dims.surface_w)), dims.frame_w - 1u);
    let y = min(u32(position.y * f32(dims.frame_h) / f32(dims.surface_h)), dims.frame_h - 1u);
    let pixel = frame[y * dims.frame_w + x];
    return vec4<f32>(
        f32(pixel & 0xffu) / 255.0,
        f32((pixel >> 8u) & 0xffu) / 255.0,
        f32((pixel >> 16u) & 0xffu) / 255.0,
        1.0,
    );
}
";

pub struct Presenter {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    bind_group: wgpu::BindGroup,
    uniform: wgpu::Buffer,
    frame: wgpu::Buffer,
    config: wgpu::SurfaceConfiguration,
}

impl Presenter {
    pub fn new(window: Arc<Window>) -> Result<Self, Box<dyn Error>> {
        let size = window.inner_size();
        let instance = wgpu::Instance::default();
        let surface = instance.create_surface(window)?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
            power_preference: wgpu::PowerPreference::default(),
        }))
        .ok_or("no compatible graphics adapter found")?;
        let (device, queue) = pollster::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("inboxctl_device"),
                // Adapter limits, not downlevel defaults: the frame is one
                // storage buffer, which outgrows the default cap on large
                // displays.
                required_limits: adapter.limits(),
                required_features: wgpu::Features::empty(),
            },
            None,
        ))?;

        let capabilities = surface.get_capabilities(&adapter);
        let format = capabilities
            .formats
            .iter()
            .copied()
            .find(|format| !format.is_srgb())
            .unwrap_or(wgpu::TextureFormat::Bgra8Unorm);
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: 1,
            alpha_mode: capabilities.alpha_modes[0],
            view_formats: Vec::new(),
        };
        surface.configure(&device, &config);

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("inboxctl_frame_shader"),
            source: wgpu::ShaderSource::Wgsl(FRAME_SHADER.into()),
        });
        let bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("inboxctl_frame_bindings"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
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
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: true },
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                ],
            });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("inboxctl_frame_layout"),
            bind_group_layouts: &[&bind_group_layout],
            push_constant_ranges: &[],
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("inboxctl_frame_pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState { module: &shader, entry_point: "vs", buffers: &[] },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: "fs",
                targets: &[Some(format.into())],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
        });

        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("inboxctl_frame_dims"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let frame = Self::frame_buffer(&device, config.width, config.height);
        let bind_group = Self::bind_frame(&device, &bind_group_layout, &uniform, &frame);

        Ok(Presenter {
            surface,
            device,
            queue,
            pipeline,
            bind_group_layout,
            bind_group,
            uniform,
            frame,
            config,
        })
    }

    fn frame_buffer(device: &wgpu::Device, width: u32, height: u32) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("inboxctl_frame"),
            size: u64::from(width) * u64::from(height) * 4,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    fn bind_frame(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        uniform: &wgpu::Buffer,
        frame: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("inboxctl_frame_bindings"),
            layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: frame.as_entire_binding() },
            ],
        })
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
        // The shader indexes only frame_w * frame_h entries, so the buffer
        // may be larger than the frame: grow-only, sparing every shrinking
        // live-resize tick a buffer creation and rebind.
        let needed = u64::from(width) * u64::from(height) * 4;
        if self.frame.size() < needed {
            self.frame = Self::frame_buffer(&self.device, width, height);
            self.bind_group =
                Self::bind_frame(&self.device, &self.bind_group_layout, &self.uniform, &self.frame);
        }
    }

    /// Uploads the whole frame and presents it. `pixels` must be RGBA rows
    /// of exactly `width * height` pixels.
    pub fn present(
        &mut self,
        pixels: &[u8],
        width: u32,
        height: u32,
    ) -> Result<(), Box<dyn Error>> {
        if width == 0 || height == 0 {
            return Ok(());
        }
        let dims = [width, height, self.config.width, self.config.height];
        let mut dim_bytes = [0_u8; 16];
        for (chunk, value) in dim_bytes.as_chunks_mut::<4>().0.iter_mut().zip(dims) {
            chunk.copy_from_slice(&value.to_le_bytes());
        }
        self.queue.write_buffer(&self.uniform, 0, &dim_bytes);
        self.queue.write_buffer(&self.frame, 0, pixels);

        let surface_texture = match self.surface.get_current_texture() {
            Ok(texture) => texture,
            Err(wgpu::SurfaceError::Outdated | wgpu::SurfaceError::Lost) => {
                self.surface.configure(&self.device, &self.config);
                return Ok(());
            }
            Err(error) => return Err(error.into()),
        };
        let view = surface_texture.texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("inboxctl_frame_pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    // The triangle covers every pixel; clearing first would
                    // be a wasted pass over the target.
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        self.queue.submit([encoder.finish()]);
        surface_texture.present();
        Ok(())
    }
}
