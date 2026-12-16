use std::ops::Range;

use anyhow::{Result, bail};
use clap::ValueEnum;

use crate::{mesh::Vertex, spatial::Geometry, view::Transform};

#[cfg(feature = "gpu")]
#[path = "gpu.rs"]
mod gpu;

#[derive(Clone, Copy, Default, ValueEnum)]
pub enum Choice {
    #[default]
    Auto,
    Cpu,
    Gpu,
}

pub struct Renderer {
    cpu: Cpu,
    ranges: Vec<Range<u32>>,
    previous: Option<FrameState>,
    strip: Vec<u8>,
    workers: usize,
    #[cfg(feature = "gpu")]
    gpu: Option<gpu::Gpu>,
    #[cfg(feature = "gpu")]
    require_gpu: bool,
    #[cfg(feature = "gpu")]
    initializing: Option<std::sync::mpsc::Receiver<Option<gpu::Gpu>>>,
}

impl Renderer {
    pub fn new(choice: Choice) -> Result<Self> {
        #[cfg(feature = "gpu")]
        let gpu = match choice {
            Choice::Cpu | Choice::Auto => None,
            Choice::Gpu => Some(gpu::Gpu::new(true)?),
        };
        #[cfg(not(feature = "gpu"))]
        if matches!(choice, Choice::Gpu) {
            bail!("GPU support was disabled at build time");
        }
        #[cfg(feature = "gpu")]
        let initializing = if matches!(choice, Choice::Auto) {
            let (sender, receiver) = std::sync::mpsc::channel();
            std::thread::Builder::new()
                .name("map-gpu".into())
                .spawn(move || {
                    let _ = sender.send(gpu::Gpu::new(false).ok());
                })
                .ok()
                .map(|_| receiver)
        } else {
            None
        };
        Ok(Self {
            cpu: Cpu::default(),
            ranges: Vec::new(),
            previous: None,
            strip: Vec::new(),
            workers: std::thread::available_parallelism().map_or(1, |n| n.get().min(4)),
            #[cfg(feature = "gpu")]
            gpu,
            #[cfg(feature = "gpu")]
            require_gpu: matches!(choice, Choice::Gpu),
            #[cfg(feature = "gpu")]
            initializing,
        })
    }

    pub fn refresh(&mut self) -> bool {
        #[cfg(feature = "gpu")]
        if let Some(initializing) = &self.initializing {
            match initializing.try_recv() {
                Ok(gpu) => {
                    self.initializing = None;
                    self.gpu = gpu;
                    self.previous = None;
                    return self.gpu.is_some();
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.initializing = None,
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        false
    }

    pub fn name(&self) -> &str {
        #[cfg(feature = "gpu")]
        if let Some(gpu) = &self.gpu {
            return &gpu.name;
        }
        "CPU"
    }

    pub fn draw(
        &mut self,
        geometry: &Geometry,
        transform: Transform,
        size: [u16; 2],
        cells: &mut Vec<u8>,
    ) -> Result<Option<[i16; 2]>> {
        self.refresh();
        let size = [size[0] * 2, size[1] * 4];
        let frame = FrameState {
            camera: transform,
            size,
            mesh_stamp: geometry.stamp(),
        };
        let last = self.previous.replace(frame);
        #[cfg(feature = "gpu")]
        let can_reuse = !self.require_gpu;
        #[cfg(not(feature = "gpu"))]
        let can_reuse = true;
        if let Some([dx, dy]) = last.and_then(|old| old.translation(frame)) {
            if dx == 0 && dy == 0 {
                return Ok(Some([0; 2]));
            }
            let [width, height] = size;
            let ax = dx.unsigned_abs();
            let ay = dy.unsigned_abs();
            if can_reuse && ax < width / 4 && ay < height / 4 {
                shift_samples(cells, width, height, dx, dy);
                let retained_y = if dy > 0 { ay } else { 0 };
                if ax > 0 {
                    let x = if dx > 0 { 0 } else { width - ax };
                    self.paint_strip(geometry, frame, cells, [x, retained_y, ax, height - ay]);
                }
                if ay > 0 {
                    let y = if dy > 0 { 0 } else { height - ay };
                    self.paint_strip(geometry, frame, cells, [0, y, width, ay]);
                }
                // Partial cells are valid for raster reuse, but only whole cells
                // can be shifted by the terminal or reused by the glyph compositor.
                return Ok((dx % 2 == 0 && dy % 4 == 0).then_some([dx / 2, dy / 4]));
            }
        }
        #[cfg(feature = "gpu")]
        if let Some(gpu) = &mut self.gpu {
            geometry.visible(&transform, &mut self.ranges);
            match gpu.draw(geometry, &self.ranges, transform, size, cells) {
                Ok(()) => return Ok(None),
                Err(error) if self.require_gpu => bail!("GPU rendering failed: {error:#}"),
                Err(_) => self.gpu = None,
            }
        }
        if self.workers > 1 && u32::from(size[0]) * u32::from(size[1]) >= 160_000 {
            self.cpu
                .draw_bands(geometry, transform, size, cells, self.workers);
        } else {
            geometry.visible(&transform, &mut self.ranges);
            self.cpu
                .draw_visible(geometry, &self.ranges, transform, size, cells);
        }
        Ok(None)
    }

    fn paint_strip(
        &mut self,
        geometry: &Geometry,
        frame: FrameState,
        cells: &mut [u8],
        [x, y, width, height]: [u16; 4],
    ) {
        let [full_width, full_height] = frame.size.map(f32::from);
        let [crop_width, crop_height] = [width, height].map(f32::from);
        let mut camera = frame.camera;
        camera.rows[0] = camera.rows[0].map(|v| v * full_width / crop_width);
        camera.rows[1] = camera.rows[1].map(|v| v * full_height / crop_height);
        camera.rows[0][3] += (full_width - 2.0 * f32::from(x)) / crop_width - 1.0;
        camera.rows[1][3] += (2.0 * f32::from(y) - full_height) / crop_height + 1.0;
        geometry.visible(&camera, &mut self.ranges);
        self.cpu.draw_visible(
            geometry,
            &self.ranges,
            camera,
            [width, height],
            &mut self.strip,
        );
        let stride = usize::from(frame.size[0]);
        let x = usize::from(x);
        for (j, row) in self.strip.chunks_exact(usize::from(width)).enumerate() {
            let start = (usize::from(y) + j) * stride + x;
            cells[start..start + row.len()].copy_from_slice(row);
        }
    }
}

#[derive(Clone, Copy)]
struct FrameState {
    camera: Transform,
    size: [u16; 2],
    mesh_stamp: (u64, usize),
}

impl FrameState {
    fn translation(self, next: Self) -> Option<[i16; 2]> {
        if self.size != next.size
            || self.mesh_stamp != next.mesh_stamp
            || self.camera.flat != next.camera.flat
            || (0..2).any(|i| self.camera.rows[i][..3] != next.camera.rows[i][..3])
        {
            return None;
        }
        let dx = (next.camera.rows[0][3] - self.camera.rows[0][3]) * f32::from(self.size[0]) * 0.5;
        let dy = (self.camera.rows[1][3] - next.camera.rows[1][3]) * f32::from(self.size[1]) * 0.5;
        if (dx - dx.round()).abs() > 0.005 || (dy - dy.round()).abs() > 0.005 {
            return None;
        }
        Some([dx.round() as i16, dy.round() as i16])
    }
}

fn shift_samples(samples: &mut [u8], width: u16, height: u16, dx: i16, dy: i16) {
    let [width, height] = [usize::from(width), usize::from(height)];
    let [sx, sy] = [
        usize::from(dx.unsigned_abs()),
        usize::from(dy.unsigned_abs()),
    ];
    if sy > 0 {
        let rows = sy * width;
        if dy > 0 {
            samples.copy_within(..(height - sy) * width, rows);
        } else {
            samples.copy_within(rows.., 0);
        }
    }
    if sx > 0 {
        for row in samples.chunks_exact_mut(width) {
            if dx > 0 {
                row.copy_within(..width - sx, sx);
            } else {
                row.copy_within(sx.., 0);
            }
        }
    }
}

#[derive(Default)]
struct Cpu {
    depths: Vec<f32>,
}

impl Cpu {
    fn draw_bands(
        &mut self,
        geometry: &Geometry,
        camera: Transform,
        size: [u16; 2],
        cells: &mut Vec<u8>,
        workers: usize,
    ) {
        self.clear(size, cells);
        let [width, height] = size.map(usize::from);
        let rows = height.div_ceil(workers);
        let chunk = rows * width;
        std::thread::scope(|scope| {
            for (i, (pixels, depths)) in cells
                .chunks_mut(chunk)
                .zip(self.depths.chunks_mut(chunk))
                .enumerate()
            {
                scope.spawn(move || {
                    let band = i * rows..i * rows + pixels.len() / width;
                    let mut cull = camera;
                    let band_height = band.len() as f32;
                    cull.rows[1] = cull.rows[1].map(|v| v * height as f32 / band_height);
                    cull.rows[1][3] +=
                        (2.0 * band.start as f32 - height as f32) / band_height + 1.0;
                    let mut ranges = Vec::new();
                    geometry.visible(&cull, &mut ranges);
                    for range in ranges {
                        let mesh = &geometry.vertices[range.start as usize..range.end as usize];
                        Self::draw(mesh, camera, size, band.clone(), pixels, depths);
                    }
                });
            }
        });
    }

    fn draw_visible(
        &mut self,
        geometry: &Geometry,
        ranges: &[Range<u32>],
        transform: Transform,
        size: [u16; 2],
        cells: &mut Vec<u8>,
    ) {
        self.clear(size, cells);
        for range in ranges {
            let vertices = &geometry.vertices[range.start as usize..range.end as usize];
            Self::draw(
                vertices,
                transform,
                size,
                0..usize::from(size[1]),
                cells,
                &mut self.depths,
            );
        }
    }

    fn clear(&mut self, [width, height]: [u16; 2], cells: &mut Vec<u8>) {
        cells.resize(usize::from(width) * usize::from(height), 0);
        cells.fill(0);
        self.depths.resize(cells.len(), 1.0);
        self.depths.fill(1.0);
    }

    fn draw(
        mesh: &[Vertex],
        transform: Transform,
        size: [u16; 2],
        rows: Range<usize>,
        cells: &mut [u8],
        depths: &mut [f32],
    ) {
        let width = usize::from(size[0]);
        let [sx, sy] = size.map(|v| f32::from(v) * 0.5);
        for face in mesh.as_chunks::<3>().0 {
            let mut material = face[0].material as u8;
            if transform.flat != 0 {
                match material & 31 {
                    10 | 11 => continue,
                    12 | 13 | 17 | 18 => material = (material & 224) | 9,
                    _ => {}
                }
            }
            let [row_x, row_y, row_z] = transform.rows;
            let project = |vertex: &Vertex| {
                let position = vertex.position;
                [
                    (project_axis(row_x, position) + 1.0) * sx,
                    (1.0 - project_axis(row_y, position)) * sy,
                ]
            };
            let [a, mut b, mut c] = face.each_ref().map(project);
            let bounds = |axis: usize, limit: usize| {
                let min = (a[axis].min(b[axis]).min(c[axis]) - 0.5).ceil() as usize;
                let max = (a[axis].max(b[axis]).max(c[axis]) + 0.5).floor() as usize;
                min..max.min(limit)
            };
            let xs = bounds(0, width);
            let ys = bounds(1, rows.end);
            let ys = ys.start.max(rows.start)..ys.end;
            if xs.is_empty() || ys.is_empty() {
                continue;
            }
            let mut area = edge(a, b, c);
            if area.abs() < 1e-6 {
                continue;
            }
            let [za, mut zb, mut zc] = face.each_ref().map(|vertex| {
                project_axis(row_z, vertex.position) - vertex.bias * transform.depth_bias
            });
            if area < 0.0 {
                std::mem::swap(&mut b, &mut c);
                std::mem::swap(&mut zb, &mut zc);
                area = -area;
            }
            let inv_area = area.recip();
            // For broad, thin triangles, intersect each scanline with the edges
            // before testing samples. The exact edge tests below still decide coverage.
            let scan = (xs.len() >= 12 && ys.len() >= 4).then(|| {
                [[a, b], [b, c], [c, a]].map(|[start, end]| {
                    let slope = (end[0] - start[0]) / (end[1] - start[1]);
                    (start, end, slope)
                })
            });
            for y in ys {
                let py = y as f32 + 0.5;
                let mut columns = xs.clone();
                if let Some(edges) = scan {
                    for ([ex, ey], [_, end_y], slope) in edges {
                        if ey != end_y {
                            let x = ex + (py - ey) * slope - 0.5;
                            // Keep one sample of slack for floating-point roundoff.
                            if end_y > ey {
                                columns.end = columns.end.min((x + 2.0) as usize);
                            } else {
                                columns.start = columns.start.max((x - 1.0) as usize);
                            }
                        }
                    }
                }
                for x in columns {
                    let point = [x as f32 + 0.5, py];
                    let u = edge(b, c, point);
                    let v = edge(c, a, point);
                    let w = edge(a, b, point);
                    if u >= 0.0 && v >= 0.0 && w >= 0.0 {
                        let depth = (u * za + v * zb + w * zc) * inv_area;
                        let index = (y - rows.start) * width + x;
                        if depth >= 0.0 && depth < depths[index] {
                            depths[index] = depth;
                            cells[index] = material;
                        }
                    }
                }
            }
        }
    }
}

fn project_axis([a, b, c, d]: [f32; 4], [x, y, z]: [f32; 3]) -> f32 {
    a * x + b * y + c * z + d
}

fn edge(a: [f32; 2], b: [f32; 2], point: [f32; 2]) -> f32 {
    (b[0] - a[0]) * (point[1] - a[1]) - (b[1] - a[1]) * (point[0] - a[0])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::View;

    #[test]
    fn reuses_samples_for_a_pan_in_both_axes() -> Result<()> {
        let mut view = View::new(0.0, 0.0, 14.0, false);
        let origin = view.origin();
        let size = [48, 22];
        let mut geometry = Geometry::default();
        geometry.push(
            &[
                [-0.12, -0.11, 0.04],
                [0.06, -0.11, 0.04],
                [0.19, 0.24, 0.04],
            ]
            .map(|position| Vertex {
                position,
                material: 12,
                bias: 0.0,
            }),
        );
        geometry.push(
            &[[-0.15, -0.21, 0.0], [0.05, 0.19, 0.0], [0.29, 0.04, 0.0]].map(|position| Vertex {
                position,
                material: 6,
                bias: 0.0,
            }),
        );
        let mut shifted = Vec::new();
        let mut renderer = Renderer::new(Choice::Cpu)?;
        renderer.draw(&geometry, view.transform(size, origin), size, &mut shifted)?;
        view.pan(3.0, -1.5);
        let camera = view.transform(size, origin);
        assert!(
            renderer
                .previous
                .unwrap()
                .translation(FrameState {
                    camera,
                    size: [96, 88],
                    mesh_stamp: geometry.stamp(),
                })
                .is_some()
        );
        renderer.draw(&geometry, camera, size, &mut shifted)?;
        let mut fresh = Vec::new();
        Renderer::new(Choice::Cpu)?.draw(&geometry, camera, size, &mut fresh)?;
        assert_eq!(shifted, fresh);
        Ok(())
    }

    #[test]
    fn depth_keeps_a_roof_in_front_of_the_road_below_it() {
        let view = View::new(0.0, 0.0, 14.0, false);
        let transform = view.transform([40, 20], view.origin());
        let triangle = |height, material| {
            [[-0.5, -0.5], [0.5, -0.5], [0.0, 0.5]].map(|[x, y]| Vertex {
                position: [x, y, height],
                material,
                bias: 0.0,
            })
        };
        let roof = triangle(0.1, 12);
        let road = triangle(0.0, 6);
        let mut cells = Vec::new();
        let mut cpu = Cpu::default();
        cpu.clear([40, 20], &mut cells);
        Cpu::draw(
            &[roof, road].concat(),
            transform,
            [40, 20],
            0..20,
            &mut cells,
            &mut cpu.depths,
        );
        let center = cells[10 * 40 + 20];
        assert_eq!(center, 12);
        cpu.clear([40, 20], &mut cells);
        Cpu::draw(
            &[road, roof].concat(),
            transform,
            [40, 20],
            0..20,
            &mut cells,
            &mut cpu.depths,
        );
        assert_eq!(cells[10 * 40 + 20], center);
    }

    #[test]
    fn bands_match_serial_rasterization_at_their_boundaries() {
        let view = View::new(0.0, 0.0, 14.6, false);
        let size = [172, 141];
        let camera = view.transform(size, view.origin());
        let triangles = [
            ([[-0.6, -0.5, 0.0], [0.6, 0.5, 0.0], [0.6, 0.56, 0.0]], 7),
            ([[-0.2, -0.2, 0.1], [0.2, -0.2, 0.1], [0.2, 0.3, 0.1]], 12),
            ([[-0.2, -0.2, 0.1], [0.2, 0.3, 0.1], [-0.2, 0.3, 0.1]], 12),
        ];
        let mut geometry = Geometry::default();
        for (points, material) in triangles {
            geometry.push(&points.map(|position| Vertex {
                position,
                material,
                bias: 0.0,
            }));
        }
        let mut cpu = Cpu::default();
        let mut ranges = Vec::new();
        let mut serial = Vec::new();
        let mut bands = Vec::new();
        geometry.visible(&camera, &mut ranges);
        cpu.draw_visible(&geometry, &ranges, camera, size, &mut serial);
        cpu.draw_bands(&geometry, camera, size, &mut bands, 4);
        assert_eq!(serial, bands);
    }
}
