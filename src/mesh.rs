use anyhow::{Result, ensure};
use prost::Message;

use crate::{
    labels::{Kind, Label, Name},
    view::{MAX_HEIGHT, TileId, WORLD_METRES},
};
use std::sync::Arc;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Vertex {
    pub position: [f32; 3],
    pub material: u32,
    pub bias: f32,
}

#[repr(u32)]
#[derive(Clone, Copy)]
enum Surface {
    Green = 1,
    Wood,
    Water,
    Stream,
    Path,
    Road,
    Highway,
    Rail,
    Footprint,
    WallDark,
    WallLight,
    Roof,
    RoofTall,
    RoofSlate = 17,
    RoofPale,
}

impl Surface {
    fn bias(self) -> f32 {
        match self {
            Self::Green => 0.0001,
            Self::Wood => 0.0002,
            // Polygonal water hides its own centerline. Narrow streams on land stay visible.
            Self::Stream => 0.00025,
            Self::Water => 0.0003,
            Self::Path => 0.0005,
            Self::Road | Self::Rail => 0.0006,
            Self::Highway => 0.0007,
            _ => 0.0008,
        }
    }
}

#[derive(Message)]
struct Tile {
    #[prost(message, repeated, tag = "3")]
    layers: Vec<Layer>,
}

#[derive(Message)]
struct Layer {
    #[prost(string, tag = "1")]
    name: String,
    #[prost(message, repeated, tag = "2")]
    features: Vec<Feature>,
    #[prost(string, repeated, tag = "3")]
    keys: Vec<String>,
    #[prost(message, repeated, tag = "4")]
    values: Vec<Value>,
    #[prost(uint32, optional, tag = "5")]
    extent: Option<u32>,
}

#[derive(Message)]
struct Feature {
    #[prost(uint64, tag = "1")]
    id: u64,
    #[prost(uint32, repeated, packed = "true", tag = "2")]
    tags: Vec<u32>,
    #[prost(uint32, tag = "3")]
    kind: u32,
    #[prost(uint32, repeated, packed = "true", tag = "4")]
    geometry: Vec<u32>,
}

#[derive(Message)]
struct Value {
    #[prost(string, optional, tag = "1")]
    text: Option<String>,
    #[prost(float, optional, tag = "2")]
    float: Option<f32>,
    #[prost(double, optional, tag = "3")]
    double: Option<f64>,
    #[prost(int64, optional, tag = "4")]
    int: Option<i64>,
    #[prost(uint64, optional, tag = "5")]
    uint: Option<u64>,
    #[prost(sint64, optional, tag = "6")]
    sint: Option<i64>,
    #[prost(bool, optional, tag = "7")]
    boolean: Option<bool>,
}

impl Value {
    fn number(&self) -> Option<f32> {
        self.float
            .or_else(|| self.double.map(|v| v as f32))
            .or_else(|| self.int.map(|v| v as f32))
            .or_else(|| self.uint.map(|v| v as f32))
            .or_else(|| self.sint.map(|v| v as f32))
            .or_else(|| {
                self.text
                    .as_deref()?
                    .trim()
                    .trim_end_matches(" m")
                    .parse()
                    .ok()
            })
            .filter(|v| v.is_finite())
    }
}

impl Layer {
    fn tag<'a>(&'a self, feature: &Feature, key: &str) -> Option<&'a Value> {
        let indices = feature.tags.as_chunks::<2>().0.iter().find(|pair| {
            self.keys
                .get(pair[0] as usize)
                .is_some_and(|candidate| candidate == key)
        })?;
        self.values.get(indices[1] as usize)
    }

    fn text<'a>(&'a self, feature: &Feature, key: &str) -> Option<&'a str> {
        self.tag(feature, key)?.text.as_deref()
    }
}

pub fn decode(bytes: &[u8], id: TileId) -> Result<(Vec<Vertex>, Vec<Label>)> {
    let tile = Tile::decode(bytes)?;
    let n = f64::from(1 << id.z);
    let latitude = (std::f64::consts::PI * (1.0 - (f64::from(id.y) + 0.5) * 2.0 / n))
        .sinh()
        .atan();
    let metres = (n / (WORLD_METRES * latitude.cos())) as f32;
    let mut mesh = Vec::new();
    let mut labels = Vec::new();
    let overrides = crate::landmarks::overrides(id);

    for layer in tile.layers {
        let extent = layer.extent.unwrap_or(4096);
        ensure!(extent > 0, "vector tile layer has zero extent");
        for feature in &layer.features {
            let class = layer.text(feature, "class").unwrap_or("");
            map_label(&layer, feature, class, extent, &mut labels)?;
            match (layer.name.as_str(), feature.kind) {
                ("building", 3) => {
                    let height = layer
                        .tag(feature, "render_height")
                        .and_then(Value::number)
                        .filter(|v| *v > 0.0)
                        .unwrap_or(8.0)
                        .min(MAX_HEIGHT);
                    let base = layer
                        .tag(feature, "render_min_height")
                        .and_then(Value::number)
                        .unwrap_or(0.0)
                        .clamp(0.0, height);
                    let hidden = layer.tag(feature, "hide_3d").is_some_and(|v| {
                        v.boolean == Some(true)
                            || v.text.as_deref() == Some("true")
                            || v.number() == Some(1.0)
                    });
                    let rings = paths(feature, extent)?;
                    let replaced = height >= 35.0
                        && !overrides.is_empty()
                        && rings.iter().any(|ring| {
                            overrides.iter().any(|item| {
                                !ring.is_empty()
                                    && ring.iter().all(|point| {
                                        (point[0] - item.center[0]).hypot(point[1] - item.center[1])
                                            < item.radius
                                    })
                            })
                        });
                    // The one-byte raster sample also carries a small building ID.
                    let group = (feature.id.wrapping_mul(0x9e3779b97f4a7c15) >> 61) as u8;
                    let shape = if hidden || replaced {
                        Polygon {
                            group,
                            ..Polygon::ground(Surface::Footprint)
                        }
                    } else {
                        Polygon {
                            group,
                            roof: match height {
                                90.0.. => Surface::RoofTall,
                                0.0..16.0 if feature.id % 5 < 2 => Surface::RoofSlate,
                                32.0.. if feature.id % 5 < 2 => Surface::RoofPale,
                                _ => Surface::Roof,
                            },
                            top: height * metres,
                            base: base * metres,
                        }
                    };
                    polygons(&mut mesh, rings, shape);
                }
                ("water", 3) => {
                    polygons(
                        &mut mesh,
                        paths(feature, extent)?,
                        Polygon::ground(Surface::Water),
                    );
                }
                ("park" | "landcover" | "landuse", 3) => {
                    let surface = match class {
                        "wood" | "forest" => Surface::Wood,
                        "park" | "grass" | "garden" | "recreation_ground" | "cemetery"
                        | "meadow" | "farmland" | "wetland" | "scrub" | "golf_course" | "pitch"
                        | "village_green" | "nature_reserve" | "playground" => Surface::Green,
                        _ if layer.name == "park" => Surface::Green,
                        _ => continue,
                    };
                    polygons(&mut mesh, paths(feature, extent)?, Polygon::ground(surface));
                }
                ("transportation" | "road" | "waterway", 2) => {
                    let structure = layer.text(feature, "brunnel");
                    if structure == Some("tunnel") {
                        continue;
                    }
                    let (surface, nominal_width, minimum_width) = if layer.name == "waterway" {
                        (Surface::Stream, 4.0, 0.003)
                    } else {
                        match class {
                            "motorway" | "trunk" => (Surface::Highway, 23.0, 0.009),
                            "primary" => (Surface::Highway, 15.0, 0.007),
                            "secondary" | "tertiary" => (Surface::Road, 10.0, 0.005),
                            "rail" | "transit" => (Surface::Rail, 4.0, 0.003),
                            "path" | "track" => (Surface::Path, 2.5, 0.002),
                            "service" => (Surface::Path, 4.0, 0.002),
                            "ferry" => continue,
                            _ => (Surface::Road, 7.5, 0.004),
                        }
                    };
                    let local_detail = id.z == crate::view::MAX_TILE_ZOOM;
                    let width = if local_detail {
                        nominal_width * metres
                    } else {
                        minimum_width
                    };
                    let elevation = if local_detail && structure == Some("bridge") {
                        5.0 * metres
                    } else {
                        0.0
                    };
                    for line in paths(feature, extent)? {
                        for segment in line.windows(2) {
                            road(&mut mesh, segment[0], segment[1], width, elevation, surface);
                        }
                    }
                }
                ("transportation", 3) if matches!(class, "pier" | "pedestrian") => {
                    polygons(
                        &mut mesh,
                        paths(feature, extent)?,
                        Polygon::ground(Surface::Road),
                    );
                }
                _ => {}
            }
        }
    }
    Ok((mesh, labels))
}

fn map_label(
    layer: &Layer,
    feature: &Feature,
    class: &str,
    extent: u32,
    out: &mut Vec<Label>,
) -> Result<()> {
    let (kind, min_zoom) = match (layer.name.as_str(), feature.kind, class) {
        ("transportation_name", 2, "motorway" | "trunk" | "primary") => (Kind::Arterial, 11.0),
        ("transportation_name", 2, "secondary" | "tertiary") => (Kind::Street, 13.2),
        (
            "transportation_name",
            2,
            "minor" | "residential" | "unclassified" | "living_street" | "pedestrian",
        ) => (Kind::Street, 14.0),
        ("transportation_name", 2, "service" | "path" | "track") => (Kind::Street, 16.0),
        ("place", 1, "city" | "town" | "village") => (Kind::Place, 0.0),
        ("place", 1, "suburb" | "neighbourhood" | "quarter") => (Kind::Place, 13.0),
        ("water_name", 1 | 2, _) => (Kind::Water, 0.0),
        ("waterway", 2, "river" | "canal") => (Kind::Water, 11.0),
        ("park", 1 | 3, _) | ("poi", 1, "park") => (Kind::Park, 13.0),
        ("poi", 1, "railway" | "subway") => (Kind::Station, 15.0),
        _ => return Ok(()),
    };
    if layer.text(feature, "brunnel") == Some("tunnel") {
        return Ok(());
    }
    let name = ["name", "name:en", "name_en", "name:latin", "name_int"]
        .into_iter()
        .find_map(|key| layer.text(feature, key).and_then(Name::new))
        .or_else(|| {
            (kind == Kind::Arterial)
                .then(|| layer.text(feature, "ref").and_then(Name::new))
                .flatten()
        });
    let Some(name) = name else {
        return Ok(());
    };
    let name = Arc::new(name);
    for path in paths(feature, extent)? {
        if feature.kind == 3 {
            if let Some(anchor) = park_anchor(&path) {
                Label::add_path(out, &[anchor], &name, kind, min_zoom, false);
            }
        } else {
            Label::add_path(out, &path, &name, kind, min_zoom, feature.kind == 2);
        }
    }
    Ok(())
}

fn park_anchor(ring: &[Point]) -> Option<Point> {
    let [mut low, mut high] = [f32::INFINITY, f32::NEG_INFINITY];
    for p in ring {
        low = low.min(p[1]);
        high = high.max(p[1]);
    }
    let y = (low + high) * 0.5;
    let signed_area: f32 = edges(ring).map(|(a, b)| a[0] * b[1] - b[0] * a[1]).sum();
    if signed_area <= 0.0 {
        return None;
    }
    let mut crossings: Vec<f32> = edges(ring)
        .filter(|(a, b)| (a[1] > y) != (b[1] > y))
        .map(|(a, b)| a[0] + (b[0] - a[0]) * (y - a[1]) / (b[1] - a[1]))
        .collect();
    crossings.sort_unstable_by(f32::total_cmp);
    let span = crossings
        .as_chunks::<2>()
        .0
        .iter()
        .max_by(|a, b| (a[1] - a[0]).total_cmp(&(b[1] - b[0])))?;
    Some([(span[0] + span[1]) * 0.5, y])
}

type Point = [f32; 2];
type Position = [f32; 3];

fn paths(feature: &Feature, extent: u32) -> Result<Vec<Vec<Point>>> {
    let mut paths = Vec::<Vec<Point>>::new();
    let mut commands = feature.geometry.iter().copied();
    let mut point = [0_i64; 2];
    while let Some(command) = commands.next() {
        let count = command >> 3;
        ensure!(count > 0, "empty vector tile geometry command");
        match command & 7 {
            kind @ (1 | 2) => {
                for _ in 0..count {
                    for coord in &mut point {
                        let zigzag = commands
                            .next()
                            .ok_or_else(|| anyhow::anyhow!("truncated vector tile path"))?;
                        *coord += i64::from(zigzag >> 1) ^ -i64::from(zigzag & 1);
                    }
                    let position = point.map(|coord| coord as f32 / extent as f32);
                    if kind == 1 {
                        paths.push(vec![position]);
                    } else if let Some(path) = paths.last_mut() {
                        path.push(position);
                    }
                }
            }
            7 => {}
            _ => anyhow::bail!("unknown vector tile geometry command"),
        }
    }
    Ok(paths)
}

#[derive(Clone, Copy)]
struct Polygon {
    roof: Surface,
    group: u8,
    top: f32,
    base: f32,
}

impl Polygon {
    fn ground(roof: Surface) -> Self {
        Self {
            roof,
            group: 0,
            top: 0.0,
            base: 0.0,
        }
    }
}

fn polygons(mesh: &mut Vec<Vertex>, rings: Vec<Vec<Point>>, shape: Polygon) {
    let mut group = Vec::new();
    for ring in rings {
        if ring.len() < 3 {
            continue;
        }
        let area: f32 = edges(&ring).map(|(a, b)| a[0] * b[1] - b[0] * a[1]).sum();
        // MVT exterior rings are clockwise in screen coordinates.
        if area > 0.0 {
            polygon(mesh, &group, shape);
            group.clear();
        }
        if area != 0.0 && (area > 0.0 || !group.is_empty()) {
            group.push(ring);
        }
    }
    polygon(mesh, &group, shape);
}

fn polygon(mesh: &mut Vec<Vertex>, rings: &[Vec<Point>], shape: Polygon) {
    if rings.is_empty() {
        return;
    }
    let mut xy = Vec::new();
    let mut holes = Vec::new();
    for (index, ring) in rings.iter().enumerate() {
        if index > 0 {
            holes.push(xy.len() / 2);
        }
        xy.extend(ring.iter().flatten().map(|&value| f64::from(value)));
    }
    let Ok(indices) = earcutr::earcut(&xy, &holes, 2) else {
        return;
    };
    for face in indices.as_chunks::<3>().0 {
        let points = std::array::from_fn(|i| {
            let offset = face[i] * 2;
            [xy[offset] as f32, xy[offset + 1] as f32, shape.top]
        });
        triangle_group(mesh, points, shape.roof, shape.group);
    }
    if shape.top > shape.base {
        for ring in rings {
            for (a, b) in edges(ring) {
                let [dx, dy] = [b[0] - a[0], b[1] - a[1]];
                // Rings put the solid on the right of each edge. Light from the
                // southeast strikes the east walls more directly than the south walls.
                let light = 0.80 * dy + 0.60 * dx > 0.25 * dx.hypot(dy);
                let surface = if light {
                    Surface::WallLight
                } else {
                    Surface::WallDark
                };
                let [a0, b0] = [at(a, shape.base), at(b, shape.base)];
                let [a1, b1] = [at(a, shape.top), at(b, shape.top)];
                triangle_group(mesh, [a0, b0, b1], surface, shape.group);
                triangle_group(mesh, [a0, b1, a1], surface, shape.group);
            }
        }
    }
}

fn edges(ring: &[Point]) -> impl Iterator<Item = (Point, Point)> {
    ring.iter()
        .copied()
        .zip(ring.iter().copied().cycle().skip(1))
}

fn at([x, y]: Point, z: f32) -> Position {
    [x, y, z]
}

fn road(mesh: &mut Vec<Vertex>, a: Point, b: Point, width: f32, elevation: f32, surface: Surface) {
    let [dx, dy] = [b[0] - a[0], b[1] - a[1]];
    let length = dx.hypot(dy);
    if length == 0.0 {
        return;
    }
    let half = width * 0.5 / length;
    let [nx, ny] = [-dy * half, dx * half];
    let [tx, ty] = [dx * half, dy * half];
    let a0 = [a[0] + nx - tx, a[1] + ny - ty, elevation];
    let a1 = [a[0] - nx - tx, a[1] - ny - ty, elevation];
    let b0 = [b[0] + nx + tx, b[1] + ny + ty, elevation];
    let b1 = [b[0] - nx + tx, b[1] - ny + ty, elevation];
    triangle(mesh, [a0, a1, b0], surface);
    triangle(mesh, [b0, a1, b1], surface);
}

fn triangle(mesh: &mut Vec<Vertex>, points: [Position; 3], surface: Surface) {
    triangle_group(mesh, points, surface, 0);
}

fn triangle_group(mesh: &mut Vec<Vertex>, points: [Position; 3], surface: Surface, group: u8) {
    let vertex = |position| Vertex {
        position,
        material: surface as u32 | (u32::from(group) << 5),
        bias: surface.bias(),
    };
    if points
        .iter()
        .all(|p| (0.0..=1.0).contains(&p[0]) && (0.0..=1.0).contains(&p[1]))
    {
        mesh.extend(points.map(vertex));
        return;
    }

    // Clip the finished faces, so a building spanning two tiles has no wall at the seam.
    let mut a = [[0.0; 3]; 8];
    let mut b = a;
    a[..3].copy_from_slice(&points);
    let mut len = 3;
    for (axis, edge, sign) in [(0, 0.0, 1.0), (0, 1.0, -1.0), (1, 0.0, 1.0), (1, 1.0, -1.0)] {
        let mut out = 0;
        let mut previous = a[len - 1];
        let mut last = (previous[axis] - edge) * sign;
        for &current in &a[..len] {
            let next = (current[axis] - edge) * sign;
            if (last < 0.0) != (next < 0.0) {
                let t = last / (last - next);
                b[out] = std::array::from_fn(|i| previous[i] + t * (current[i] - previous[i]));
                b[out][axis] = edge;
                out += 1;
            }
            if next >= 0.0 {
                b[out] = current;
                out += 1;
            }
            previous = current;
            last = next;
        }
        if out < 3 {
            return;
        }
        std::mem::swap(&mut a, &mut b);
        len = out;
    }
    for i in 1..len - 1 {
        mesh.extend([a[0], a[i], a[i + 1]].map(vertex));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_courtyard_walls_and_keeps_roof_open() {
        let mut mesh = Vec::new();
        polygons(
            &mut mesh,
            vec![
                vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
                vec![[0.25, 0.25], [0.25, 0.75], [0.75, 0.75], [0.75, 0.25]],
            ],
            Polygon {
                roof: Surface::Roof,
                group: 0,
                top: 1.0,
                base: 0.2,
            },
        );
        let area: f32 = mesh
            .as_chunks::<3>()
            .0
            .iter()
            .filter(|face| face[0].material == Surface::Roof as u32)
            .map(|face| {
                let [a, b, c] = [face[0].position, face[1].position, face[2].position];
                ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])).abs() * 0.5
            })
            .sum();
        assert!((area - 0.75).abs() < 1e-5);
        assert!(mesh.iter().any(|v| v.position[2] == 0.2));
    }

    #[test]
    fn clips_buffered_geometry_to_tile_without_extruding_the_cut() {
        let mut mesh = Vec::new();
        triangle(
            &mut mesh,
            [[-0.5, 0.2, 0.2], [0.5, 0.2, 0.2], [0.5, 0.8, 0.2]],
            Surface::Roof,
        );
        assert_eq!(mesh.len(), 6);
        assert!(
            mesh.iter()
                .all(|v| v.position[0] >= 0.0 && v.position[2] == 0.2)
        );
    }
}
