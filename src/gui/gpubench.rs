//! What the GPU costs to put a painted frame on screen.
//!
//! [`super::uibench`] times the thread that paints and stops at the pixel
//! buffer; this carries that buffer the rest of the way. It builds the same
//! pipeline [`super::present::Presenter`] builds — the same shader, the same
//! storage buffer, the same non-sRGB target format — against an offscreen
//! texture instead of a window's surface, so the blit can be measured on a
//! machine with no window server. An ssh session on macOS is one of those:
//! `launchctl managername` answers `Background` and anything wanting a
//! display fails outright, which is why the measuring machine cannot open
//! the real window.
//!
//! Two numbers come back per frame, and they answer different questions.
//! The GPU timestamps around the render pass are what the hardware spent
//! rasterizing the triangle that unpacks the frame. The wall time from
//! writing the buffer to the queue reporting the work done is what the
//! window's thread would wait for if it waited, which it does not — it is
//! the upper bound on the blit, upload included.
//!
//! What is missing against a real window is the surface: no swapchain, no
//! `Fifo` wait on the display's vertical blank, no compositor. Those set
//! *when* a frame appears; this measures what it costs to produce.

use std::error::Error;
use std::time::{Duration, Instant};

use super::present::FRAME_SHADER;

/// One frame's trip through the GPU.
pub struct Blit {
    /// Uploading the frame and handing the work to the queue: the part the
    /// window's thread actually blocks on.
    pub submit: Duration,
    /// Upload and submit plus waiting for the queue to report the work
    /// finished. The whole blit, measured from outside.
    pub complete: Duration,
    /// The render pass itself, from the GPU's own clock. `None` where the
    /// adapter has no timestamp queries.
    pub gpu: Option<Duration>,
}

/// The presenter's pipeline pointed at a texture instead of a surface.
pub struct Blitter {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::RenderPipeline,
    bind_group: wgpu::BindGroup,
    uniform: wgpu::Buffer,
    frame: wgpu::Buffer,
    target: wgpu::Texture,
    view: wgpu::TextureView,
    /// Query set, its resolve target and a mappable copy of it. Absent on
    /// an adapter without timestamp queries, which leaves [`Blit::gpu`]
    /// empty rather than refusing to measure.
    timing: Option<(wgpu::QuerySet, wgpu::Buffer, wgpu::Buffer)>,
    period: f32,
    width: u32,
    height: u32,
    /// The adapter, for the run to name what it measured on.
    pub adapter: String,
    pub backend: String,
}

/// Bytes per row in a texture-to-buffer copy have to be a multiple of this.
const COPY_ALIGNMENT: u32 = 256;

impl Blitter {
    pub fn new(width: u32, height: u32) -> Result<Self, Box<dyn Error>> {
        let instance = wgpu::Instance::default();
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            compatible_surface: None,
            force_fallback_adapter: false,
            power_preference: wgpu::PowerPreference::HighPerformance,
        }))
        .ok_or("no graphics adapter found")?;
        let info = adapter.get_info();
        // Timestamps are asked for only where the adapter has them: Metal
        // exposes them per counter-sampling support, and a device request
        // for a missing feature fails outright.
        let features = adapter.features() & wgpu::Features::TIMESTAMP_QUERY;
        let (device, queue) = pollster::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("inboxctl_gpubench_device"),
                required_limits: adapter.limits(),
                required_features: features,
            },
            None,
        ))?;

        let format = wgpu::TextureFormat::Bgra8Unorm;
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
        let frame = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("inboxctl_frame"),
            size: u64::from(width) * u64::from(height) * 4,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("inboxctl_frame_bindings"),
            layout: &bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: frame.as_entire_binding() },
            ],
        });

        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("inboxctl_offscreen_surface"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());

        let timing = features.contains(wgpu::Features::TIMESTAMP_QUERY).then(|| {
            let set = device.create_query_set(&wgpu::QuerySetDescriptor {
                label: Some("inboxctl_frame_timestamps"),
                ty: wgpu::QueryType::Timestamp,
                count: 2,
            });
            let resolved = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("inboxctl_frame_timestamps_resolved"),
                size: 16,
                usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            });
            let readable = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("inboxctl_frame_timestamps_read"),
                size: 16,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            (set, resolved, readable)
        });

        Ok(Blitter {
            period: queue.get_timestamp_period(),
            device,
            queue,
            pipeline,
            bind_group,
            uniform,
            frame,
            target,
            view,
            timing,
            width,
            height,
            adapter: info.name,
            backend: format!("{:?}", info.backend),
        })
    }

    pub fn has_gpu_clock(&self) -> bool {
        self.timing.is_some()
    }

    /// Uploads one painted frame and draws it, the way the window does.
    pub fn blit(&mut self, pixels: &[u8]) -> Result<Blit, Box<dyn Error>> {
        let dims = [self.width, self.height, self.width, self.height];
        let mut dim_bytes = [0_u8; 16];
        for (chunk, value) in dim_bytes.as_chunks_mut::<4>().0.iter_mut().zip(dims) {
            chunk.copy_from_slice(&value.to_le_bytes());
        }

        let start = Instant::now();
        self.queue.write_buffer(&self.uniform, 0, &dim_bytes);
        self.queue.write_buffer(&self.frame, 0, pixels);
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        {
            let timestamp_writes =
                self.timing.as_ref().map(|(set, _, _)| wgpu::RenderPassTimestampWrites {
                    query_set: set,
                    beginning_of_pass_write_index: Some(0),
                    end_of_pass_write_index: Some(1),
                });
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("inboxctl_frame_pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes,
                occlusion_query_set: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        if let Some((set, resolved, readable)) = &self.timing {
            encoder.resolve_query_set(set, 0..2, resolved, 0);
            encoder.copy_buffer_to_buffer(resolved, 0, readable, 0, 16);
        }
        let submission = self.queue.submit([encoder.finish()]);
        let submit = start.elapsed();
        self.device.poll(wgpu::Maintain::WaitForSubmissionIndex(submission));
        let complete = start.elapsed();

        let gpu = match &self.timing {
            // Reading the resolved pair costs a map and an unmap, which is
            // why it happens after both durations are taken.
            Some((_, _, readable)) => {
                let slice = readable.slice(..);
                slice.map_async(wgpu::MapMode::Read, |_| {});
                self.device.poll(wgpu::Maintain::Wait);
                let ticks = {
                    let bytes = slice.get_mapped_range();
                    let read = |at: usize| {
                        u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap_or_default())
                    };
                    read(8).saturating_sub(read(0))
                };
                readable.unmap();
                Some(Duration::from_nanos((ticks as f64 * f64::from(self.period)) as u64))
            }
            None => None,
        };
        Ok(Blit { submit, complete, gpu })
    }

    /// The pixels the GPU actually produced, read back off the target.
    ///
    /// This is the frame as it would have reached the screen, and the only
    /// way to see one on a machine that cannot open a window: a run that
    /// writes these out has proof it rendered something, rather than a
    /// timing for a pass that drew nothing.
    pub fn capture(&self) -> Result<Vec<u8>, Box<dyn Error>> {
        let unpadded = self.width * 4;
        let padded = unpadded.div_ceil(COPY_ALIGNMENT) * COPY_ALIGNMENT;
        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("inboxctl_frame_readback"),
            size: u64::from(padded) * u64::from(self.height),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        encoder.copy_texture_to_buffer(
            wgpu::ImageCopyTexture {
                texture: &self.target,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::ImageCopyBuffer {
                buffer: &readback,
                layout: wgpu::ImageDataLayout {
                    offset: 0,
                    bytes_per_row: Some(padded),
                    rows_per_image: Some(self.height),
                },
            },
            wgpu::Extent3d { width: self.width, height: self.height, depth_or_array_layers: 1 },
        );
        self.queue.submit([encoder.finish()]);
        let slice = readback.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        self.device.poll(wgpu::Maintain::Wait);
        let mut rgba = Vec::with_capacity((unpadded * self.height) as usize);
        {
            let bytes = slice.get_mapped_range();
            for row in 0..self.height as usize {
                let at = row * padded as usize;
                // The target is BGRA and a PNG wants RGBA.
                for pixel in bytes[at..at + unpadded as usize].as_chunks::<4>().0.iter() {
                    rgba.extend_from_slice(&[pixel[2], pixel[1], pixel[0], 255]);
                }
            }
        }
        readback.unmap();
        Ok(rgba)
    }
}
