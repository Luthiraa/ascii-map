use std::ops::Range;

use crate::{mesh::Vertex, view::Transform};

#[derive(Default)]
pub struct Geometry {
    pub vertices: Vec<Vertex>,
    pub labels: Vec<crate::labels::Label>,
    pub epoch: u64,
    pub batches: Vec<Batch>,
}

pub struct Batch {
    pub range: Range<u32>,
    low: [f32; 3],
    high: [f32; 3],
}

impl Geometry {
    pub fn partition(vertices: Vec<Vertex>) -> Self {
        const SIDE: usize = 24;
        let mut bins = std::array::from_fn::<_, { SIDE * SIDE }, _>(|_| Vec::new());
        for face in vertices.as_chunks::<3>().0 {
            let bin = |axis| {
                let mean =
                    (face[0].position[axis] + face[1].position[axis] + face[2].position[axis])
                        / 3.0;
                ((mean * SIDE as f32) as usize).min(SIDE - 1)
            };
            bins[bin(1) * SIDE + bin(0)].extend_from_slice(face);
        }
        let mut geometry = Self {
            vertices: Vec::with_capacity(vertices.len()),
            ..Self::default()
        };
        for bin in bins.iter().filter(|bin| !bin.is_empty()) {
            geometry.push(bin);
        }
        geometry
    }

    pub fn clear(&mut self) {
        self.vertices.clear();
        self.batches.clear();
        self.epoch = self.epoch.wrapping_add(1);
    }

    pub fn stamp(&self) -> (u64, usize) {
        (self.epoch, self.vertices.len())
    }

    pub fn push(&mut self, vertices: &[Vertex]) {
        if vertices.is_empty() {
            return;
        }
        let start = self.vertices.len() as u32;
        let mut low = vertices[0].position;
        let mut high = low;
        for vertex in vertices {
            for (axis, &p) in vertex.position.iter().enumerate() {
                low[axis] = low[axis].min(p);
                high[axis] = high[axis].max(p);
            }
        }
        self.vertices.extend_from_slice(vertices);
        self.batches.push(Batch {
            range: start..self.vertices.len() as u32,
            low,
            high,
        });
    }

    pub fn append(&mut self, tile: &Self, shift: [f32; 3]) {
        let start = self.vertices.len() as u32;
        self.vertices
            .extend(tile.vertices.iter().map(|vertex| Vertex {
                position: std::array::from_fn(|i| vertex.position[i] + shift[i]),
                ..*vertex
            }));
        self.batches.extend(tile.batches.iter().map(|batch| Batch {
            range: start + batch.range.start..start + batch.range.end,
            low: std::array::from_fn(|i| batch.low[i] + shift[i]),
            high: std::array::from_fn(|i| batch.high[i] + shift[i]),
        }));
    }

    pub fn visible(&self, camera: &Transform, out: &mut Vec<Range<u32>>) {
        out.clear();
        for batch in self.batches.iter().filter(|batch| batch.intersects(camera)) {
            if let Some(last) = out.last_mut()
                && last.end == batch.range.start
            {
                last.end = batch.range.end;
            } else {
                out.push(batch.range.clone());
            }
        }
    }
}

impl Batch {
    fn intersects(&self, camera: &Transform) -> bool {
        // Test clip-space extrema of the 3D bounding box for both screen axes.
        camera.rows[..2].iter().all(|row| {
            let mut low = row[3];
            let mut high = low;
            for (i, &coefficient) in row[..3].iter().enumerate() {
                let a = self.low[i] * coefficient;
                let b = self.high[i] * coefficient;
                low += a.min(b);
                high += a.max(b);
            }
            high >= -1.001 && low <= 1.001
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::View;

    #[test]
    fn keeps_a_visible_roof_when_its_ground_footprint_is_offscreen() {
        let view = View::new(0.0, 0.0, 14.0, false);
        let camera = view.transform([60, 20], view.origin());
        let face = |ground: f32, height: f32| {
            [
                [ground, ground, 0.0],
                [ground + 0.01, ground, height],
                [ground, ground + 0.01, height],
            ]
            .map(|position| Vertex {
                position,
                material: 12,
                bias: 0.0,
            })
        };
        let mut geometry = Geometry::default();
        geometry.push(&face(0.50, 0.0));
        geometry.push(&face(0.50, 0.75));
        let mut visible = Vec::new();
        geometry.visible(&camera, &mut visible);
        assert_eq!(visible, vec![3..6]);
    }
}
