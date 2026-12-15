use std::f64::consts::PI;

pub const WORLD_METRES: f64 = 40_075_016.686;
pub const MAX_TILE_ZOOM: u8 = 14;
pub const MAX_HEIGHT: f32 = 1000.0;
const MERCATOR_LIMIT: f64 = 85.051_128_779_806_6;
const CELL_ASPECT: f32 = 0.5;

pub fn mercator(lat: f64, lon: f64) -> [f64; 2] {
    [
        (lon / 360.0 + 0.5).rem_euclid(1.0),
        (0.5 - lat
            .clamp(-MERCATOR_LIMIT, MERCATOR_LIMIT)
            .to_radians()
            .tan()
            .asinh()
            / (2.0 * PI))
            .clamp(0.0, 1.0),
    ]
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct TileId {
    pub z: u8,
    pub x: u32,
    pub y: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Placement {
    pub id: TileId,
    pub x: i32,
}

pub struct View {
    pub center: [f64; 2],
    pub zoom: f64,
    pub bearing: f32,
    pub pitch: f32,
    pub flat: bool,
}

impl View {
    pub fn new(lat: f64, lon: f64, zoom: f64, flat: bool) -> Self {
        Self {
            center: mercator(lat, lon),
            zoom,
            bearing: 45.0,
            pitch: 49.0,
            flat,
        }
    }

    pub fn coords(&self) -> (f64, f64) {
        let [x, y] = self.center;
        (
            ((PI * (1.0 - 2.0 * y)).sinh().atan()).to_degrees(),
            x * 360.0 - 180.0,
        )
    }

    pub fn tile_zoom(&self) -> u8 {
        if self.zoom >= 13.25 {
            MAX_TILE_ZOOM
        } else {
            self.zoom.floor() as u8
        }
    }

    fn cells_per_tile(&self) -> f32 {
        48.0 * 2.0_f32.powf((self.zoom - f64::from(self.tile_zoom())) as f32)
    }

    fn angles(&self) -> (f32, f32, f32, f32) {
        if self.flat {
            (0.0, 1.0, 1.0, 0.0)
        } else {
            let (sin, cos) = self.bearing.to_radians().sin_cos();
            let (up, down) = self.pitch.to_radians().sin_cos();
            (sin, cos, up, down)
        }
    }

    pub fn pan(&mut self, horizontal: f32, vertical: f32) {
        let (sin, cos, up, _) = self.angles();
        let scale = f64::from(self.cells_per_tile()) * f64::from(1 << self.tile_zoom());
        let across = horizontal * CELL_ASPECT;
        let forward = vertical / up;
        self.center[0] =
            (self.center[0] + f64::from(across * cos + forward * sin) / scale).rem_euclid(1.0);
        self.center[1] =
            (self.center[1] + f64::from(-across * sin + forward * cos) / scale).clamp(0.0, 1.0);
    }

    pub fn origin(&self) -> [i32; 2] {
        let n = f64::from(1 << self.tile_zoom());
        self.center.map(|p| (p * n).floor() as i32)
    }

    pub fn tiles(&self, width: u16, height: u16) -> Vec<Placement> {
        let z = self.tile_zoom();
        let n = 1 << z;
        let [x, y] = self.center.map(|p| p * f64::from(n));
        let (sin, cos, up, down) = self.angles();
        let scale = self.cells_per_tile();
        let across = f32::from(width) * CELL_ASPECT / (2.0 * scale);
        let forward = f32::from(height) / (2.0 * scale * up);
        let metres_per_tile = WORLD_METRES * self.coords().0.to_radians().cos() / f64::from(n);
        let overhead = f64::from(MAX_HEIGHT * down / up) / metres_per_tile;
        let extent_x = f64::from(cos.abs() * across + sin.abs() * forward);
        let extent_y = f64::from(sin.abs() * across + cos.abs() * forward);
        let shift_x = overhead * f64::from(sin);
        let shift_y = overhead * f64::from(cos);
        let min_x = (x - extent_x + shift_x.min(0.0)).floor() as i32;
        let max_x = (x + extent_x + shift_x.max(0.0)).floor() as i32;
        let min_y = ((y - extent_y + shift_y.min(0.0)).floor() as i32).max(0);
        let max_y = ((y + extent_y + shift_y.max(0.0)).floor() as i32).min(n - 1);

        let mut tiles = Vec::new();
        for ty in min_y..=max_y {
            for tx in min_x..=max_x {
                tiles.push(Placement {
                    id: TileId {
                        z,
                        x: tx.rem_euclid(n) as u32,
                        y: ty as u32,
                    },
                    x: tx,
                });
            }
        }
        tiles.sort_by_key(|p| {
            let dx = f64::from(p.x) + 0.5 - x;
            let dy = f64::from(p.id.y) + 0.5 - y;
            ((dx * dx + dy * dy) * 1_000_000.0) as u64
        });
        tiles
    }

    pub fn transform(&self, size: [u16; 2], origin: [i32; 2]) -> Transform {
        let (sin, cos, up, down) = self.angles();
        let n = f64::from(1 << self.tile_zoom());
        let [x, y] = std::array::from_fn(|i| (self.center[i] * n - f64::from(origin[i])) as f32);
        let scale = self.cells_per_tile();
        let sx = 2.0 * scale / (f32::from(size[0]) * CELL_ASPECT);
        let sy = 2.0 * scale / f32::from(size[1]);
        let tile_metres = WORLD_METRES * self.coords().0.to_radians().cos() / n;
        let tallest = if self.flat {
            0.0
        } else {
            MAX_HEIGHT / tile_metres as f32
        };
        let depth_range = (f32::from(size[1]) * down / (2.0 * scale) + tallest) / up;
        let far = 0.49 / (1.0 + depth_range);
        Transform {
            rows: [
                [cos * sx, -sin * sx, 0.0, (y * sin - x * cos) * sx],
                [
                    -sin * up * sy,
                    -cos * up * sy,
                    if self.flat { 0.0 } else { down * sy },
                    (x * sin + y * cos) * up * sy,
                ],
                [
                    -sin * down * far,
                    -cos * down * far,
                    if self.flat { 0.0 } else { -up * far },
                    0.5 + (x * sin + y * cos) * down * far,
                ],
            ],
            depth_bias: far,
            flat: u32::from(self.flat),
            padding: [0; 2],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Transform {
    pub rows: [[f32; 4]; 3],
    pub depth_bias: f32,
    pub flat: u32,
    padding: [u32; 2],
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_tiles_across_the_date_line() {
        let view = View::new(0.0, 179.9999, 14.0, false);
        let tiles = view.tiles(120, 40);
        assert!(tiles.iter().any(|p| p.id.x == 0 && p.x == 16384));
        assert!(tiles.iter().any(|p| p.id.x == 16383 && p.x == 16383));
    }

    #[test]
    fn panning_tracks_the_screen_axes() {
        let mut view = View::new(43.6446, -79.3849, 15.0, false);
        let origin = view.origin();
        let before = view.transform([120, 40], origin);
        view.pan(10.0, 0.0);
        let after = view.transform([120, 40], origin);
        assert!((after.rows[0][3] - before.rows[0][3] + 20.0 / 120.0).abs() < 1e-5);
        assert!((after.rows[1][3] - before.rows[1][3]).abs() < 1e-5);
    }
}
