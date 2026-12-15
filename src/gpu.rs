use anyhow::{Context, Result, bail, ensure};
use wgpu::*;

use crate::{mesh::Vertex, spatial::Geometry, view::Transform};

pub struct Gpu {
    pub name: String,
    device: Device,
    queue: Queue,
    pipeline: RenderPipeline,
    uniform: Buffer,
    binding: BindGroup,
    vertices: Buffer,
    uploaded: Option<(u64, usize)>,
    target: Option<Target>,
}

impl Gpu {
    pub fn new(allow_software: bool) -> Result<Self> {
        let instance = Instance::new(
            &InstanceDescriptor {
                backends: Backends::PRIMARY,
                ..Default::default()
            }
            .with_env(),
        );
        let adapter =
            pollster::block_on(instance.request_adapter(&RequestAdapterOptions::default()))
                .context("no Vulkan, Metal or Direct3D 12 adapter available")?;
        let info = adapter.get_info();
        let software = info.device_type == DeviceType::Cpu;
        if !allow_software && software {
            bail!("only a software graphics adapter is available");
        }
        let (device, queue) = pollster::block_on(adapter.request_device(
            &DeviceDescriptor {
                label: Some("ascii-map"),
                required_limits: Limits::downlevel_defaults(),
                ..Default::default()
            },
            None,
        ))?;
        let shader = device.create_shader_module(include_wgsl!("map.wgsl"));
        let pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("ASCII cell rasterizer"),
            layout: None,
            vertex: VertexState {
                module: &shader,
                entry_point: Some("project"),
                compilation_options: Default::default(),
                buffers: &[VertexBufferLayout {
                    array_stride: std::mem::size_of::<Vertex>() as u64,
                    step_mode: VertexStepMode::Vertex,
                    attributes: &vertex_attr_array![0 => Float32x3, 1 => Uint32, 2 => Float32],
                }],
            },
            fragment: Some(FragmentState {
                module: &shader,
                entry_point: Some("rasterize"),
                compilation_options: Default::default(),
                targets: &[Some(ColorTargetState {
                    format: TextureFormat::R8Uint,
                    blend: None,
                    write_mask: ColorWrites::ALL,
                })],
            }),
            primitive: PrimitiveState::default(),
            depth_stencil: Some(DepthStencilState {
                format: TextureFormat::Depth32Float,
                depth_write_enabled: true,
                depth_compare: CompareFunction::Less,
                stencil: StencilState::default(),
                bias: DepthBiasState::default(),
            }),
            multisample: MultisampleState::default(),
            multiview: None,
            cache: None,
        });
        let uniform = device.create_buffer(&BufferDescriptor {
            label: Some("camera"),
            size: std::mem::size_of::<Transform>() as u64,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let binding = device.create_bind_group(&BindGroupDescriptor {
            label: Some("camera binding"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            }],
        });
        let vertices = vertex_buffer(&device, 4);
        let name = if software {
            format!("{:?} software", info.backend)
        } else {
            format!("{:?} GPU", info.backend)
        };
        Ok(Self {
            name,
            device,
            queue,
            pipeline,
            uniform,
            binding,
            vertices,
            uploaded: None,
            target: None,
        })
    }

    pub fn draw(
        &mut self,
        geometry: &Geometry,
        ranges: &[std::ops::Range<u32>],
        transform: Transform,
        size: [u16; 2],
        cells: &mut Vec<u8>,
    ) -> Result<()> {
        if self
            .target
            .as_ref()
            .is_none_or(|target| target.size != size)
        {
            self.target = Some(Target::new(&self.device, size));
        }
        let moved = self.upload(geometry)?;
        let target = self.target.as_ref().unwrap();
        self.queue
            .write_buffer(&self.uniform, 0, bytemuck::bytes_of(&transform));

        let mut encoder = self
            .device
            .create_command_encoder(&CommandEncoderDescriptor::default());
        if let Some((previous, bytes)) = moved {
            encoder.copy_buffer_to_buffer(&previous, 0, &self.vertices, 0, bytes);
        }
        {
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("ASCII cells"),
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: &target.color,
                    resolve_target: None,
                    ops: Operations {
                        load: LoadOp::Clear(Color::TRANSPARENT),
                        store: StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                    view: &target.depth,
                    depth_ops: Some(Operations {
                        load: LoadOp::Clear(1.0),
                        store: StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            if !ranges.is_empty() {
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(0, &self.binding, &[]);
                pass.set_vertex_buffer(0, self.vertices.slice(..));
                for range in ranges {
                    pass.draw(range.clone(), 0..1);
                }
            }
        }
        encoder.copy_texture_to_buffer(
            target.texture.as_image_copy(),
            TexelCopyBufferInfo {
                buffer: &target.readback,
                layout: TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(target.stride),
                    rows_per_image: None,
                },
            },
            target.texture.size(),
        );
        let submission = self.queue.submit([encoder.finish()]);
        let slice = target.readback.slice(..);
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        slice.map_async(MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        self.device
            .poll(Maintain::WaitForSubmissionIndex(submission));
        receiver.recv()??;
        let mapped = slice.get_mapped_range();
        cells.clear();
        for row in mapped.chunks_exact(target.stride as usize) {
            cells.extend_from_slice(&row[..usize::from(size[0])]);
        }
        drop(mapped);
        target.readback.unmap();
        Ok(())
    }
    fn upload(&mut self, geometry: &Geometry) -> Result<Option<(Buffer, u64)>> {
        let current = geometry.stamp();
        if self.uploaded == Some(current) {
            return Ok(None);
        }
        let size = std::mem::size_of::<Vertex>() as u64;
        let needed = current.1 as u64 * size;
        let limit = self.device.limits().max_buffer_size;
        ensure!(
            needed <= limit,
            "scene is larger than the GPU vertex buffer limit"
        );
        let uploaded = self
            .uploaded
            .filter(|&(epoch, count)| epoch == current.0 && count <= current.1)
            .map_or(0, |(_, count)| count);
        let offset = uploaded as u64 * size;
        let moved = if self.vertices.size() < needed {
            let capacity = needed.next_power_of_two().min(limit);
            let previous =
                std::mem::replace(&mut self.vertices, vertex_buffer(&self.device, capacity));
            (offset != 0).then_some((previous, offset))
        } else {
            None
        };
        if offset < needed {
            self.queue.write_buffer(
                &self.vertices,
                offset,
                bytemuck::cast_slice(&geometry.vertices[uploaded..]),
            );
        }
        self.uploaded = Some(current);
        Ok(moved)
    }
}

fn vertex_buffer(device: &Device, size: u64) -> Buffer {
    device.create_buffer(&BufferDescriptor {
        label: Some("map triangles"),
        size,
        usage: BufferUsages::VERTEX | BufferUsages::COPY_DST | BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    })
}

struct Target {
    size: [u16; 2],
    stride: u32,
    texture: Texture,
    color: TextureView,
    depth: TextureView,
    readback: Buffer,
}

impl Target {
    fn new(device: &Device, size: [u16; 2]) -> Self {
        let [width, height] = size.map(u32::from);
        let stride = width.div_ceil(COPY_BYTES_PER_ROW_ALIGNMENT) * COPY_BYTES_PER_ROW_ALIGNMENT;
        let desc = TextureDescriptor {
            label: Some("two by four samples per terminal cell"),
            size: Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::R8Uint,
            usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
            view_formats: &[],
        };
        let texture = device.create_texture(&desc);
        let color = texture.create_view(&TextureViewDescriptor::default());
        let depth = device
            .create_texture(&TextureDescriptor {
                label: Some("cell depths"),
                format: TextureFormat::Depth32Float,
                usage: TextureUsages::RENDER_ATTACHMENT,
                ..desc
            })
            .create_view(&TextureViewDescriptor::default());
        let readback = device.create_buffer(&BufferDescriptor {
            label: Some("terminal cell readback"),
            size: u64::from(stride) * u64::from(height),
            usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            size,
            stride,
            texture,
            color,
            depth,
            readback,
        }
    }
}
