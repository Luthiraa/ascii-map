use std::{collections::HashSet, sync::Arc};
use unicode_width::UnicodeWidthChar;

use crate::{
    glyphs::Cell,
    terminal::{LABEL_AREA, LABEL_FG, LABEL_ROAD, LABEL_WATER, ROUTE_FG},
    view::Transform,
};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Place,
    Park,
    Water,
    Arterial,
    Street,
    Station,
}

pub struct Label {
    pub name: Arc<Name>,
    pub kind: Kind,
    pub min_zoom: f32,
    pub point: [f32; 2],
    pub along: Option<[f32; 2]>,
}

impl Label {
    pub fn add_path(
        out: &mut Vec<Self>,
        path: &[[f32; 2]],
        name: &Arc<Name>,
        kind: Kind,
        min_zoom: f32,
        line: bool,
    ) {
        let mut add = |point: [f32; 2], along| {
            if point.iter().all(|p| (0.0..1.0).contains(p)) {
                out.push(Self {
                    name: Arc::clone(name),
                    kind,
                    min_zoom,
                    point,
                    along,
                });
            }
        };
        if !line {
            if let Some(&point) = path.first() {
                add(point, None);
            }
            return;
        }
        // Sample along the actual feature. Long streets can still get a label
        // when the middle of their geometry is outside the viewport.
        let mut until = 0.018;
        let mut added = false;
        let mut longest: Option<([f32; 2], [f32; 2], f32)> = None;
        for pair in path.windows(2) {
            let [a, b] = [pair[0], pair[1]];
            let d = [b[0] - a[0], b[1] - a[1]];
            let length = d[0].hypot(d[1]);
            // A vector-tile segment stays close to its tile and its buffer.
            if length > 4.0 {
                until = 0.018;
                continue;
            }
            if longest.is_none_or(|(_, _, max)| length > max) {
                longest = Some((a, d, length));
            }
            while until < length {
                let t = until / length;
                add([a[0] + d[0] * t, a[1] + d[1] * t], Some(d));
                added = true;
                until += 0.075;
            }
            until -= length;
        }
        if !added
            && let Some((a, d, length)) = longest
            && length > 0.0
        {
            add([a[0] + d[0] * 0.5, a[1] + d[1] * 0.5], Some(d));
        }
    }
}

pub struct Name {
    text: String,
    ascii: String,
    key: String,
}

impl Name {
    pub fn new(value: &str) -> Option<Self> {
        // Native scripts without a Latin label are left to the other name tags.
        if !value
            .chars()
            .all(|c| c <= '\u{024f}' || matches!(c, '’' | '‘' | '–' | '—' | '·'))
        {
            return None;
        }
        let text: String = value.chars().filter(|&c| c.width() == Some(1)).collect();
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let ascii = deunicode::deunicode(&text);
        let key = name_key(&ascii);
        (!key.is_empty() && (2..=48).contains(&text.chars().count()) && ascii.len() <= 48)
            .then_some(Self { text, ascii, key })
    }
}

fn name_key(value: &str) -> String {
    value
        .bytes()
        .filter(u8::is_ascii_alphanumeric)
        .map(|byte| char::from(byte.to_ascii_lowercase()))
        .collect()
}

pub fn draw<'a>(
    labels: impl Iterator<Item = (&'a Label, [f32; 2])>,
    camera: &Transform,
    size: [u16; 2],
    zoom: f64,
    ascii: bool,
    landmark_names: &[&str],
    cells: &mut [Cell],
) {
    let [width, height] = size.map(i32::from);
    let [half_w, half_h] = size.map(|s| f32::from(s) * 0.5);
    let [horizontal, vertical, _] = camera.rows;
    let mut visible = Vec::new();
    for (label, [dx, dy]) in labels.filter(|(l, _)| zoom >= f64::from(l.min_zoom)) {
        let [x, y] = [label.point[0] + dx, label.point[1] + dy];
        let sx = (1.0 + x * horizontal[0] + horizontal[3]) * half_w;
        let sy = (1.0 - y * vertical[1] - vertical[3]) * half_h;
        if sx >= 1.0 && sy >= 1.0 && sx < half_w * 2.0 - 1.0 && sy < half_h * 2.0 - 1.0 {
            let distance = (sx - half_w).abs() + (sy - half_h).abs();
            visible.push((label, sx as i32, sy as i32, distance as u32));
        }
    }
    visible.sort_unstable_by_key(|(label, x, y, distance)| {
        (label.kind, *distance, *y, *x, label.name.key.as_str())
    });
    let mut occupied = Vec::new();
    let landmarks: Vec<_> = landmark_names.iter().map(|name| name_key(name)).collect();
    let mut shown: HashSet<_> = landmarks.iter().map(String::as_str).collect();
    let budget = (width * height / 170).max(1) as usize;
    for (label, x, y, _) in visible {
        if shown.contains(label.name.key.as_str()) {
            continue;
        }
        let text = if ascii {
            &label.name.ascii
        } else {
            &label.name.text
        };
        let len = text.chars().count() as i32 + 2;
        let centered = x - len / 2;
        let right = x + 1;
        let left = x - len;
        let candidates = match label.along {
            Some([dx, dy])
                if matches!(label.kind, Kind::Arterial | Kind::Street)
                    && (dy * vertical[1] * half_h).abs() > (dx * horizontal[0] * half_w).abs() =>
            {
                [(right, y), (left, y), (right, y - 1), (left, y + 1)]
            }
            Some(_) if matches!(label.kind, Kind::Arterial | Kind::Street) => {
                [(centered, y - 1), (centered, y + 1), (right, y), (left, y)]
            }
            _ => [(centered, y), (centered, y - 1), (right, y), (left, y)],
        };
        let Some((start, row)) = candidates.into_iter().find(|&(start, row)| {
            start >= 0
                && start + len <= width
                && row >= 0
                && row < height
                && !occupied.iter().any(|&[y, lo, hi]: &[i32; 3]| {
                    (y - row).abs() <= 1 && lo < start + len + 1 && hi + 1 > start
                })
                && (row.saturating_sub(1).max(0)..=(row + 1).min(height - 1)).all(|test_row| {
                    let start = (test_row * width + start) as usize;
                    !cells[start..start + len as usize]
                        .iter()
                        .any(|cell| matches!(cell.fg, LABEL_FG | ROUTE_FG))
                })
        }) else {
            continue;
        };
        let tint = match label.kind {
            Kind::Place | Kind::Station => LABEL_FG,
            Kind::Park => LABEL_AREA,
            Kind::Water => LABEL_WATER,
            Kind::Arterial | Kind::Street => LABEL_ROAD,
        };
        let offset = (row * width + start) as usize;
        for (cell, symbol) in cells[offset..offset + len as usize].iter_mut().zip(
            std::iter::once(' ')
                .chain(text.chars())
                .chain(std::iter::once(' ')),
        ) {
            *cell = Cell {
                symbol,
                fg: tint,
                bg: 0,
            };
        }
        occupied.push([row, start, start + len]);
        shown.insert(label.name.key.as_str());
        if shown.len() >= budget {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::View;

    #[test]
    fn names_keep_accents_and_have_a_safe_ascii_fallback() {
        let name = Name::new("Rue de l’Université").unwrap();
        assert_eq!(name.text, "Rue de l’Université");
        assert_eq!(name.ascii, "Rue de l'Universite");
        assert_eq!(name_key("Champ-de-Mars"), name_key("Champ de Mars"));
        assert!(Name::new("港区").is_none());
        assert!(
            !Name::new("King\u{1b} Street")
                .unwrap()
                .text
                .contains('\u{1b}')
        );
    }

    #[test]
    fn duplicate_street_names_use_one_label_and_never_overwrite_a_landmark() {
        let make = |name, point| Label {
            name: Arc::new(Name::new(name).unwrap()),
            point,
            kind: Kind::Street,
            min_zoom: 14.0,
            along: Some([1.0, 0.0]),
        };
        let labels = [
            make("King Street", [-0.12, -0.10]),
            make("King-Street", [0.12, 0.10]),
            make("Champ-de-Mars", [0.1, -0.1]),
        ];
        let view = View::new(0.0, 0.0, 14.5, true);
        let size = [80, 24];
        let camera = view.transform(size, view.origin());
        let mut cells = vec![
            Cell {
                symbol: ' ',
                fg: 0,
                bg: 0
            };
            80 * 24
        ];
        draw(
            labels.iter().map(|label| (label, [0.0; 2])),
            &camera,
            size,
            view.zoom,
            true,
            &["Champ de Mars"],
            &mut cells,
        );
        assert_eq!(
            cells
                .iter()
                .filter(|cell| cell.fg == LABEL_ROAD && cell.symbol == 'K')
                .count(),
            1
        );
        assert!(!cells.iter().any(|cell| cell.symbol == 'C'));
    }
}
