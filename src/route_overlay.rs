use crate::{
    glyphs::Cell,
    terminal::ROUTE_FG,
    view::{Transform, View, mercator},
};

fn wrap_delta(x: f64) -> f64 {
    (x + 0.5).rem_euclid(1.0) - 0.5
}

pub fn fit(view: &mut View, points: &[[f64; 2]], size: [u16; 2]) {
    let Some(&[lat, lon]) = points.first() else {
        return;
    };
    let reference = mercator(lat, lon)[0];
    let mut low = [f64::INFINITY; 2];
    let mut high = [f64::NEG_INFINITY; 2];
    for &[lat, lon] in points {
        let [x, y] = mercator(lat, lon);
        for (axis, value) in [reference + wrap_delta(x - reference), y]
            .into_iter()
            .enumerate()
        {
            low[axis] = low[axis].min(value);
            high[axis] = high[axis].max(value);
        }
    }
    view.center = [
        (0.5 * (low[0] + high[0])).rem_euclid(1.0),
        0.5 * (low[1] + high[1]),
    ];
    let scales = [96.0, 48.0];
    view.zoom = (0..2)
        .map(|i| (0.78 * f64::from(size[i]) / ((high[i] - low[i]).max(1e-9) * scales[i])).log2())
        .fold(17.0, f64::min)
        .clamp(0.0, 17.0);
    view.flat = true;
}

pub fn draw(
    view: &View,
    camera: &Transform,
    origin: [i32; 2],
    size: [u16; 2],
    cells: &mut [Cell],
    points: &[[f64; 2]],
    pin: Option<[f64; 2]>,
) {
    let n = f64::from(1 << view.tile_zoom());
    let project = |[lat, lon]: [f64; 2]| {
        let [mut x, y] = mercator(lat, lon);
        x = view.center[0] + wrap_delta(x - view.center[0]);
        let [x, y] = [
            (x * n - f64::from(origin[0])) as f32,
            (y * n - f64::from(origin[1])) as f32,
        ];
        let dot = |row: [f32; 4]| row[0] * x + row[1] * y + row[3];
        [
            (1.0 + dot(camera.rows[0])) * f32::from(size[0]) * 0.5 - 0.5,
            (1.0 - dot(camera.rows[1])) * f32::from(size[1]) * 0.5 - 0.5,
        ]
    };
    let mut put = |[x, y]: [f32; 2], symbol| {
        let [x, y] = [x.round() as i32, y.round() as i32];
        if (0..i32::from(size[0])).contains(&x) && (0..i32::from(size[1])).contains(&y) {
            cells[y as usize * usize::from(size[0]) + x as usize] = Cell {
                symbol,
                fg: ROUTE_FG,
                bg: 0,
            };
        }
    };
    let mut projected = points.iter().copied().map(project);
    if let Some(first) = projected.next() {
        let mut previous = first;
        let half_world = f32::from(size[0]) * camera.rows[0][0].abs() * n as f32 * 0.25;
        for next in projected {
            if (next[0] - previous[0]).abs() > half_world {
                previous = next;
                continue;
            }
            if let Some((a, b)) = clip_line(previous, next, size) {
                let d = [b[0] - a[0], b[1] - a[1]];
                let steps = d[0].abs().max(d[1].abs()).ceil() as u32;
                let symbol = if d[0].abs() > d[1].abs() * 2.0 {
                    '-'
                } else if d[1].abs() > d[0].abs() * 2.0 {
                    '|'
                } else if d[0] * d[1] >= 0.0 {
                    '\\'
                } else {
                    '/'
                };
                for i in 0..=steps {
                    let t = i as f32 / steps.max(1) as f32;
                    put([a[0] + t * d[0], a[1] + t * d[1]], symbol);
                }
            }
            previous = next;
        }
        put(first, 'A');
        put(previous, 'B');
    } else if let Some(point) = pin {
        put(project(point), '+');
    }
}

fn clip_line(a: [f32; 2], b: [f32; 2], size: [u16; 2]) -> Option<([f32; 2], [f32; 2])> {
    let mut start = 0.0_f32;
    let mut end = 1.0_f32;
    let d = [b[0] - a[0], b[1] - a[1]];
    for i in 0..2 {
        let high = f32::from(size[i] - 1);
        if d[i] == 0.0 {
            if a[i] < 0.0 || a[i] > high {
                return None;
            }
        } else {
            let near = -a[i] / d[i];
            let far = (high - a[i]) / d[i];
            start = start.max(near.min(far));
            end = end.min(near.max(far));
            if start > end {
                return None;
            }
        }
    }
    Some((
        [a[0] + d[0] * start, a[1] + d[1] * start],
        [a[0] + d[0] * end, a[1] + d[1] * end],
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_route_crossing_the_date_line_fits_locally() {
        let mut view = View::new(0.0, 0.0, 10.0, false);
        fit(&mut view, &[[0.1, 179.9], [0.1, -179.9]], [100, 40]);
        assert!(view.flat);
        assert!(view.coords().1.abs() > 179.99);
        assert!(view.zoom > 9.0);
    }

    #[test]
    fn clips_a_segment_that_crosses_the_map_with_both_endpoints_offscreen() {
        assert_eq!(
            clip_line([-100.0, 5.0], [100.0, 5.0], [10, 10]),
            Some(([0.0, 5.0], [9.0, 5.0]))
        );
    }
}
