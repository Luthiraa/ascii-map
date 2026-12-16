use std::f32::consts::{SQRT_2, TAU};

use crate::{
    glyphs::{Cell, is_landmark},
    mesh::Vertex,
    spatial::Geometry,
    terminal::{LABEL_FG, ROUTE_FG},
    view::{MAX_TILE_ZOOM, TileId, Transform, View, WORLD_METRES, mercator},
};

struct Landmark {
    name: &'static str,
    lat: f64,
    lon: f64,
    height: f32,
    model: Option<Tower>,
}

#[derive(Clone, Copy)]
enum Tower {
    Cn,
    Eiffel,
    Tokyo,
}

const LANDMARKS: &[Landmark] = &[
    Landmark {
        name: "CN Tower",
        lat: 43.64256,
        lon: -79.38708,
        height: 553.33,
        model: Some(Tower::Cn),
    },
    Landmark {
        name: "Rogers Centre",
        lat: 43.64143,
        lon: -79.38934,
        height: 0.0,
        model: None,
    },
    Landmark {
        name: "Lake Ontario",
        lat: 43.6382,
        lon: -79.3816,
        height: 0.0,
        model: None,
    },
    Landmark {
        name: "Central Park",
        lat: 40.7690,
        lon: -73.9750,
        height: 0.0,
        model: None,
    },
    Landmark {
        name: "Columbus Circle",
        lat: 40.76805,
        lon: -73.98189,
        height: 0.0,
        model: None,
    },
    Landmark {
        name: "Chicago River",
        lat: 41.88724,
        lon: -87.63030,
        height: 0.0,
        model: None,
    },
    Landmark {
        name: "Wrigley Building",
        lat: 41.88904,
        lon: -87.62470,
        height: 0.0,
        model: None,
    },
    Landmark {
        name: "Tower Bridge",
        lat: 51.50550,
        lon: -0.07540,
        height: 0.0,
        model: None,
    },
    Landmark {
        name: "Tower of London",
        lat: 51.50812,
        lon: -0.07614,
        height: 0.0,
        model: None,
    },
    Landmark {
        name: "Eiffel Tower",
        lat: 48.85837,
        lon: 2.29448,
        height: 330.0,
        model: Some(Tower::Eiffel),
    },
    Landmark {
        name: "Champ de Mars",
        lat: 48.85574,
        lon: 2.29862,
        height: 0.0,
        model: None,
    },
    Landmark {
        name: "Tokyo Tower",
        lat: 35.65861,
        lon: 139.74556,
        height: 333.0,
        model: Some(Tower::Tokyo),
    },
    Landmark {
        name: "Shiba Park",
        lat: 35.65684,
        lon: 139.74960,
        height: 0.0,
        model: None,
    },
];

impl Landmark {
    fn position(&self, zoom: u8, origin: [i32; 2]) -> [f32; 2] {
        let world = f64::from(1 << zoom);
        let [x, y] = mercator(self.lat, self.lon);
        let x = x * world - f64::from(origin[0]);
        let y = y * world - f64::from(origin[1]);
        [
            ((x + world * 0.5).rem_euclid(world) - world * 0.5) as f32,
            y as f32,
        ]
    }

    fn factor(&self, zoom: u8) -> f32 {
        (f64::from(1 << zoom) / (WORLD_METRES * self.lat.to_radians().cos())) as f32
    }
}

pub struct Override {
    pub center: [f32; 2],
    pub radius: f32,
}

pub fn overrides(id: TileId) -> Vec<Override> {
    if id.z < MAX_TILE_ZOOM {
        return Vec::new();
    }
    LANDMARKS
        .iter()
        .filter_map(|landmark| {
            let radius_m = match landmark.model? {
                Tower::Cn => 32.0,
                Tower::Eiffel => 85.0,
                Tower::Tokyo => 58.0,
            };
            let center = landmark.position(id.z, [id.x as i32, id.y as i32]);
            let radius = radius_m * landmark.factor(id.z);
            center
                .iter()
                .all(|&c| c >= -radius && c <= 1.0 + radius)
                .then_some(Override { center, radius })
        })
        .collect()
}

pub fn append_models(geometry: &mut Geometry, origin: [i32; 2], zoom: u8) {
    if zoom < MAX_TILE_ZOOM {
        return;
    }
    for landmark in LANDMARKS.iter().filter(|item| item.model.is_some()) {
        let [x, y] = landmark.position(zoom, origin);
        if x.abs() > 8.0 || y.abs() > 8.0 {
            continue;
        }
        let mut vertices = Vec::new();
        match landmark.model.unwrap() {
            Tower::Cn => {
                shaft(
                    &mut vertices,
                    &[
                        (0.0, 16.0),
                        (310.0, 5.4),
                        (333.0, 5.1),
                        (344.0, 16.5),
                        (351.0, 18.0),
                        (358.0, 15.0),
                        (363.0, 5.0),
                        (435.0, 3.7),
                        (443.0, 7.0),
                        (450.0, 6.5),
                        (455.0, 2.0),
                        (553.33, 1.35),
                    ],
                    12,
                    14,
                    15,
                );
            }
            Tower::Eiffel => {
                lattice(
                    &mut vertices,
                    &[
                        (0.0, 46.0),
                        (35.0, 29.5),
                        (57.0, 21.0),
                        (115.0, 12.0),
                        (210.0, 6.0),
                        (276.0, 3.4),
                    ],
                    &[(57.0, 1.35), (115.0, 1.3), (276.0, 1.2)],
                    330.0,
                    false,
                );
            }
            Tower::Tokyo => {
                lattice(
                    &mut vertices,
                    &[
                        (0.0, 38.0),
                        (60.0, 21.5),
                        (115.0, 9.5),
                        (150.0, 6.5),
                        (250.0, 3.5),
                    ],
                    &[(150.0, 1.75), (250.0, 1.65)],
                    333.0,
                    true,
                );
            }
        };
        let scale = landmark.factor(zoom);
        for vertex in &mut vertices {
            let [east, south, z] = vertex.position;
            vertex.position = [x + east * scale, y + south * scale, z * scale];
        }
        geometry.push(&vertices);
    }
}

pub fn labels(
    view: &View,
    size: [u16; 2],
    camera: &Transform,
    origin: [i32; 2],
    cells: &mut [Cell],
) -> Vec<&'static str> {
    let mut names = Vec::new();
    if view.tile_zoom() < MAX_TILE_ZOOM {
        return names;
    }
    let [width, height] = size.map(usize::from);
    let mut occupied = [[-1_i32; 3]; 16];
    let mut used = 0;
    for landmark in LANDMARKS {
        let [x, y] = landmark.position(view.tile_zoom(), origin);
        let z = if view.flat {
            0.0
        } else {
            landmark.height * landmark.factor(view.tile_zoom())
        };
        let dot = |r: [f32; 4]| r[0] * x + r[1] * y + r[2] * z + r[3];
        let sx = ((1.0 + dot(camera.rows[0])) * width as f32 * 0.5) as i32;
        let sy = ((1.0 - dot(camera.rows[1])) * height as f32 * 0.5) as i32;
        if sx < 0 || sy < 0 || sx >= width as i32 || sy >= height as i32 {
            continue;
        }
        let len = landmark.name.len() as i32 + 2;
        let candidates = [
            (sx + 1, sy.saturating_sub(1)),
            (sx - len, sy.saturating_sub(1)),
            (sx - len / 2, sy - 2),
            (sx + 1, sy + 1),
        ];
        let Some((left, row)) = candidates.into_iter().find(|&(left, row)| {
            left >= 0
                && left + len <= width as i32
                && row >= 0
                && row < height as i32
                && !occupied[..used]
                    .iter()
                    .any(|&[other_row, lo, hi]| row == other_row && left <= hi && left + len >= lo)
                && {
                    let start = row as usize * width + left as usize;
                    !cells[start..start + len as usize].iter().any(|cell| {
                        cell.fg == ROUTE_FG || is_landmark(cell.fg) || is_landmark(cell.bg)
                    })
                }
        }) else {
            continue;
        };
        occupied[used] = [row, left, left + len];
        used += 1;
        names.push(landmark.name);
        let start = row as usize * width + left as usize;
        for (cell, symbol) in cells[start..start + len as usize].iter_mut().zip(
            std::iter::once(' ')
                .chain(landmark.name.chars())
                .chain(std::iter::once(' ')),
        ) {
            *cell = Cell {
                symbol,
                fg: LABEL_FG,
                bg: 0,
            };
        }
    }
    names
}

fn shaft(mesh: &mut Vec<Vertex>, profile: &[(f32, f32)], sides: usize, light: u32, shade: u32) {
    let point = |n: usize, (z, radius): (f32, f32)| {
        let (sin, cos) = (TAU * n as f32 / sides as f32).sin_cos();
        [radius * cos, radius * sin, z]
    };
    for pair in profile.windows(2) {
        for side in 0..sides {
            let [a, b] = [point(side, pair[0]), point(side + 1, pair[0])];
            let [c, d] = [point(side, pair[1]), point(side + 1, pair[1])];
            let material = if a[0] * 0.8 - a[1] * 0.6 > 0.0 {
                light
            } else {
                shade
            };
            quad(mesh, a, b, c, d, material);
            let top = *profile.last().unwrap();
            if pair[1] == top {
                face(mesh, [c, d, [0.0, 0.0, top.0]], light);
            }
        }
    }
}

fn lattice(
    mesh: &mut Vec<Vertex>,
    levels: &[(f32, f32)],
    decks: &[(f32, f32)],
    tip: f32,
    tokyo: bool,
) {
    let point = |corner: usize, (z, radius): (f32, f32)| {
        let angle = (corner as f32 * 0.25 + 0.125) * TAU;
        let (sin, cos) = angle.sin_cos();
        [radius * cos * SQRT_2, radius * sin * SQRT_2, z]
    };
    for (tier, pair) in levels.windows(2).enumerate() {
        let material = if tokyo && tier % 2 == 1 { 14 } else { 16 };
        for i in 0..4 {
            let a = point(i, pair[0]);
            let b = point((i + 1) % 4, pair[0]);
            let c = point(i, pair[1]);
            let d = point((i + 1) % 4, pair[1]);
            beam(mesh, a, c, 3.5, material);
            beam(mesh, c, d, 2.2, material);
            if pair[0].0 > 0.0 {
                beam(mesh, a, d, 1.15, 15);
                beam(mesh, b, c, 1.15, 15);
            }
        }
    }
    for &(z, flare) in decks {
        if let Some(&(_, radius)) = levels.iter().find(|&&(height, _)| height == z) {
            let r = radius * flare;
            shaft(
                mesh,
                &[(z - 4.0, r * 0.86), (z - 2.0, r), (z + 3.0, r)],
                8,
                if tokyo { 14 } else { 16 },
                15,
            );
        }
    }
    let (top, radius) = *levels.last().unwrap();
    shaft(
        mesh,
        &[(top, radius), (top + 12.0, 1.5), (tip, 0.65)],
        6,
        16,
        15,
    );
}

fn beam(mesh: &mut Vec<Vertex>, a: [f32; 3], b: [f32; 3], radius: f32, material: u32) {
    let delta = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let length = (delta[0] * delta[0] + delta[1] * delta[1] + delta[2] * delta[2]).sqrt();
    let across = if delta[0].abs() + delta[1].abs() < 0.01 {
        [radius, 0.0, 0.0]
    } else {
        let s = radius / delta[0].hypot(delta[1]);
        [-delta[1] * s, delta[0] * s, 0.0]
    };
    let second = [
        -delta[2] * across[1] / length,
        delta[2] * across[0] / length,
        (delta[0] * across[1] - delta[1] * across[0]) / length,
    ];
    let point = |base: [f32; 3], n| {
        let (u, v) = [(1.0, 1.0), (-1.0, 1.0), (-1.0, -1.0), (1.0, -1.0)][n];
        std::array::from_fn(|i| base[i] + across[i] * u + second[i] * v)
    };
    for i in 0..4 {
        quad(
            mesh,
            point(a, i),
            point(a, (i + 1) % 4),
            point(b, i),
            point(b, (i + 1) % 4),
            material,
        );
    }
}

fn quad(mesh: &mut Vec<Vertex>, a: [f32; 3], b: [f32; 3], c: [f32; 3], d: [f32; 3], material: u32) {
    face(mesh, [a, b, c], material);
    face(mesh, [c, b, d], material);
}

fn face(mesh: &mut Vec<Vertex>, points: [[f32; 3]; 3], material: u32) {
    mesh.extend(points.map(|position| Vertex {
        position,
        material,
        bias: 0.0010,
    }));
}
