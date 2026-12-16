#[derive(Clone, Copy, Default, Debug, Eq, PartialEq)]
pub struct Cell {
    pub symbol: char,
    pub fg: u8,
    pub bg: u8,
}

// The palette is shared by both renderers. Each color describes a physical surface.
pub const PALETTE: [[u8; 3]; 26] = [
    [20, 25, 35],    // ground
    [31, 88, 66],    // park
    [22, 66, 55],    // trees
    [23, 73, 119],   // water
    [69, 157, 216],  // stream
    [95, 129, 119],  // path
    [132, 149, 165], // street
    [233, 186, 110], // arterial
    [141, 115, 166], // rail
    [56, 71, 93],    // footprint
    [45, 58, 80],    // shaded wall
    [106, 133, 163], // lit wall
    [217, 218, 208], // roof
    [233, 213, 187], // tall roof
    [254, 249, 236], // silver landmark
    [177, 201, 219], // shaded landmark
    [255, 150, 88],  // warm landmark
    [167, 182, 193], // slate roof
    [227, 231, 224], // pale roof
    [35, 96, 148],   // water texture
    [104, 125, 144], // same-height roof seam
    [77, 98, 123],   // adjacent footprints
    [34, 93, 72],    // tree crowns
    [66, 86, 112],   // windows in shade
    [81, 106, 135],  // windows on lit walls
    [26, 40, 59],    // facade seam
];

const WATER_TEXTURE: u8 = 19;
const ROOF_SEAM: u8 = 20;
const FOOTPRINT_SEAM: u8 = 21;
const CANOPY: u8 = 22;
const DARK_WINDOWS: u8 = 23;
const LIGHT_WINDOWS: u8 = 24;
const FACADE_SEAM: u8 = 25;

const PLAIN: [char; 19] = [
    ' ', '.', ':', '~', '~', '.', '-', '=', '+', '#', '.', ':', '#', '@', '#', ':', '@', '*', '%',
];
#[cfg(test)]
const DOTS: [u8; 8] = [1, 8, 2, 16, 4, 32, 64, 128];

#[derive(Default)]
pub struct Surface {
    cells: Vec<Cell>,
    phase: [usize; 2],
}

impl Surface {
    pub fn compose(
        &mut self,
        samples: &[u8],
        [width, height]: [u16; 2],
        ascii: bool,
        color: bool,
        shift: Option<[i16; 2]>,
    ) -> &[Cell] {
        let [width, height] = [usize::from(width), usize::from(height)];
        let stride = width * 2;
        self.cells.resize(width * height, Cell::default());
        let [dx, dy] = shift.unwrap_or([0; 2]);
        let [sx, sy] = [
            usize::from(dx.unsigned_abs()),
            usize::from(dy.unsigned_abs()),
        ];
        let seams = color && !ascii;
        if shift.is_some() {
            // Keep surface textures aligned with the translated map.
            const PERIOD: i32 = 4 * 11 * 17 * 19;
            self.phase = [
                (self.phase[0] as i32 - i32::from(dx)).rem_euclid(PERIOD) as usize,
                (self.phase[1] as i32 - i32::from(dy)).rem_euclid(PERIOD) as usize,
            ];
            if dy > 0 {
                self.cells.copy_within(..(height - sy) * width, sy * width);
            } else if dy < 0 {
                self.cells.copy_within(sy * width.., 0);
            }
            if dx != 0 {
                for row in self.cells.chunks_exact_mut(width) {
                    if dx > 0 {
                        row.copy_within(..width - sx, sx);
                    } else {
                        row.copy_within(sx.., 0);
                    }
                }
            }
        }
        for (y, cells) in self.cells.chunks_exact_mut(width).enumerate() {
            // Seams use the samples above and to the left. Rebuild the retained
            // cells whose neighbor was added or removed by the pan as well.
            let exposed_y = dy > 0 && y < sy + usize::from(seams)
                || dy < 0 && (y >= height - sy || seams && y == 0);
            let cols = if shift.is_none() || exposed_y {
                0..width
            } else if dx < 0 {
                width - sx..width
            } else {
                0..sx + usize::from(seams && dx > 0)
            };
            let left_edge = seams && dx < 0 && cols.start > 0;
            if cols.is_empty() && !left_edge {
                continue;
            }
            let start = y * stride * 4;
            let row0 = &samples[start..start + stride];
            let row1 = &samples[start + stride..start + stride * 2];
            let row2 = &samples[start + stride * 2..start + stride * 3];
            let row3 = &samples[start + stride * 3..start + stride * 4];
            for x in left_edge.then_some(0).into_iter().chain(cols) {
                let col = x * 2;
                let dots = [
                    row0[col],
                    row0[col + 1],
                    row1[col],
                    row1[col + 1],
                    row2[col],
                    row2[col + 1],
                    row3[col],
                    row3[col + 1],
                ];
                let mut cell = resolve(dots, x + self.phase[0], y + self.phase[1], ascii, color);
                if seams
                    && ((cell.fg == cell.bg && is_building(cell.bg))
                        || matches!(cell.fg, DARK_WINDOWS | LIGHT_WINDOWS))
                {
                    let mut mask = 0_u8;
                    if x > 0 {
                        for (i, row) in [row0, row1, row2, row3].into_iter().enumerate() {
                            if building_edge(row[col], row[col - 1]) {
                                mask |= 1 << (i * 2);
                            }
                        }
                    }
                    if y > 0 {
                        let above = start - stride + col;
                        for i in 0..2 {
                            if building_edge(row0[col + i], samples[above + i]) {
                                mask |= 1 << i;
                            }
                        }
                    }
                    if mask.count_ones() >= 2 {
                        cell = seam_cell(mask, cell.bg);
                    }
                }
                cells[x] = cell;
            }
        }
        &self.cells
    }
}

fn resolve(raw: [u8; 8], x: usize, y: usize, ascii: bool, color: bool) -> Cell {
    if u64::from_ne_bytes(raw) == u64::from_ne_bytes([raw[0]; 8]) {
        return solid(raw[0] & 31, x, y, ascii, color);
    }
    let samples = raw.map(|sample| sample & 31);
    let first = samples[0];
    if samples.iter().all(|&material| material == first) {
        if color
            && !ascii
            && is_building(first)
            && let Some(mask) = building_seam(raw)
        {
            return seam_cell(mask, first);
        }
        return solid(first, x, y, ascii, color);
    }

    let mut footprints = [0_u8; PLAIN.len()];
    let mut present = 0_u32;
    for (i, material) in samples.into_iter().enumerate() {
        footprints[usize::from(material)] |= 1 << i;
        present |= 1 << material;
    }

    if present & LANDMARK_BITS != 0 {
        return landmark_edge(&footprints, present, ascii, color);
    }
    if color
        && !ascii
        && samples.iter().all(|&material| is_roof(material))
        && let Some(mask) = building_seam(raw)
    {
        return seam_cell(mask, first);
    }

    let urban = present >> 9 != 0;
    let mut strongest = [0; 2];
    let mut scores = [0; 2];
    let mut remaining = present;
    while remaining != 0 {
        let material = remaining.trailing_zeros() as usize;
        remaining &= remaining - 1;
        let coverage = footprints[material].count_ones();
        let priority = match material {
            4..=8 if !urban => 8,
            6..=8 if coverage >= 2 => 2,
            _ => 0,
        };
        let score = coverage * 2 + priority;
        if score > scores[0] {
            strongest[1] = strongest[0];
            scores[1] = scores[0];
            strongest[0] = material;
            scores[0] = score;
        } else if score > scores[1] {
            strongest[1] = material;
            scores[1] = score;
        }
    }
    let [fg, bg] = strongest.map(|material| material as u8);
    let mut mask = footprints[usize::from(fg)];
    if ascii {
        return Cell {
            symbol: ascii_edge(mask, fg),
            fg,
            bg: 0,
        };
    }
    if !color {
        return Cell {
            symbol: mosaic(mask),
            fg,
            bg: 0,
        };
    }

    // A terminal cell can show two colors. Assign the unrepresented samples to
    // the closer surface so a third color doesn't always erode the foreground.
    if urban && present.count_ones() > 2 {
        let mut closer = present & FOREGROUND_MATCHES[usize::from(fg)][usize::from(bg)];
        while closer != 0 {
            mask |= footprints[closer.trailing_zeros() as usize];
            closer &= closer - 1;
        }
    } else if family(fg) != family(bg) {
        for (i, material) in samples.into_iter().enumerate() {
            if family(fg) == family(material) {
                mask |= 1 << i;
            }
        }
    }

    let (mask, fg, bg) = if mask.count_ones() > 4 {
        (!mask, bg, fg)
    } else {
        (mask, fg, bg)
    };
    let fill = BLOCK_FIT[usize::from(mask)];
    let thin_feature = matches!(fg, 4..=8) && mask.count_ones() <= 3;
    let fg_building = (9..=18).contains(&fg);
    let bg_building = (9..=18).contains(&bg);
    let lost_corner = (fg_building || bg_building) && fill == 0;
    let stepped_outline = fg_building != bg_building && (fill ^ mask).count_ones() > 1;
    if thin_feature || lost_corner || stepped_outline {
        return Cell {
            symbol: mosaic(mask),
            fg,
            bg,
        };
    }
    if matches!(fill, 0x03 | 0x3f) {
        return Cell {
            symbol: mosaic(!fill),
            fg: bg,
            bg: fg,
        };
    }
    Cell {
        symbol: mosaic(fill),
        fg,
        bg,
    }
}

const LANDMARK_BITS: u32 = 0b111 << 14;

pub fn is_landmark(material: u8) -> bool {
    matches!(material, 14..=16)
}

fn landmark_edge(footprints: &[u8; PLAIN.len()], present: u32, ascii: bool, color: bool) -> Cell {
    let outline = footprints[14] | footprints[15] | footprints[16];
    let fg = [14, 15, 16]
        .into_iter()
        .max_by_key(|&tone| (footprints[tone].count_ones(), tone != 15))
        .unwrap();
    if !color || ascii {
        let symbol = if ascii {
            ascii_edge(outline, fg as u8)
        } else {
            mosaic(outline)
        };
        return Cell {
            symbol,
            fg: fg as u8,
            bg: 0,
        };
    }
    let mut background = present & !LANDMARK_BITS;
    if background == 0 {
        // Keep the actual contour between light and shade inside the tower.
        background = present & !(1 << fg);
    }
    let mut bg = 0;
    let mut coverage = 0;
    while background != 0 {
        let material = background.trailing_zeros() as usize;
        background &= background - 1;
        let count = footprints[material].count_ones();
        if count > coverage {
            bg = material;
            coverage = count;
        }
    }
    if outline != u8::MAX && fg == 14 && matches!(bg, 12 | 13 | 17 | 18) {
        // Leave a shaded rim where a silver tower overlaps a pale roof.
        bg = usize::from(ROOF_SEAM);
    }
    let mask = if outline == u8::MAX {
        footprints[fg]
    } else {
        outline
    };
    let (mask, fg, bg) = if mask.count_ones() > 4 {
        (!mask, bg, fg)
    } else {
        (mask, fg, bg)
    };
    Cell {
        symbol: mosaic(mask),
        fg: fg as u8,
        bg: bg as u8,
    }
}

fn is_roof(material: u8) -> bool {
    matches!(material, 9 | 12 | 13 | 17 | 18)
}

fn is_building(material: u8) -> bool {
    matches!(material, 9..=13 | 17 | 18)
}

fn building_edge(a: u8, b: u8) -> bool {
    let [first, second] = [a & 31, b & 31];
    a >> 5 != b >> 5 && (first == second || is_roof(first) && is_roof(second))
}

fn seam_cell(mask: u8, material: u8) -> Cell {
    let seam = match material {
        9 => FOOTPRINT_SEAM,
        10 | 11 => FACADE_SEAM,
        _ => ROOF_SEAM,
    };
    if mask == 0x03 {
        return Cell {
            symbol: '▆',
            fg: material,
            bg: seam,
        };
    }
    Cell {
        symbol: mosaic(mask),
        fg: seam,
        bg: material,
    }
}

// The palette and material families are fixed. Resolve a color collision with
// the same distance rule for every sample of a third material.
const FOREGROUND_MATCHES: [[u32; PLAIN.len()]; PLAIN.len()] = {
    let mut matches = [[0; PLAIN.len()]; PLAIN.len()];
    let mut fg = 0;
    while fg < PLAIN.len() {
        let mut bg = 0;
        while bg < PLAIN.len() {
            let mut material = 0;
            while material < PLAIN.len() {
                let same_fg = family(material as u8) == family(fg as u8);
                let same_bg = family(material as u8) == family(bg as u8);
                if material != fg
                    && material != bg
                    && (same_fg && !same_bg
                        || same_fg == same_bg
                            && color_distance(material, fg) < color_distance(material, bg))
                {
                    matches[fg][bg] |= 1 << material;
                }
                material += 1;
            }
            bg += 1;
        }
        fg += 1;
    }
    matches
};

const fn color_distance(a: usize, b: usize) -> i32 {
    let [r, g, blue] = PALETTE[a];
    let [cr, cg, cb] = PALETTE[b];
    let r = r as i32 - cr as i32;
    let g = g as i32 - cg as i32;
    let blue = blue as i32 - cb as i32;
    r * r + g * g + blue * blue
}

const fn family(material: u8) -> u8 {
    match material {
        0..=2 => 0,
        3 | 4 => 1,
        5 | 6 => 2,
        7 => 6,
        8 => 7,
        9 | 12 | 13 | 17 | 18 => 3,
        10 | 11 => 4,
        _ => 5,
    }
}

// Keep the nearest closed shape for filled surfaces. One-row bands retain narrow
// horizontal boundaries and quadrant blocks keep corners and diagonal joints solid.
const BLOCK_FIT: [u8; 256] = {
    const BLOCKS: [u8; 20] = [
        0, 0x05, 0x0a, 0x50, 0xa0, 0x03, 0xc0, 0x0f, 0xf0, 0x55, 0xaa, 0x5a, 0xa5, 0xfc, 0x3f,
        0x5f, 0xaf, 0xf5, 0xfa, 0xff,
    ];
    let mut fits = [0; 256];
    let mut mask = 0;
    while mask < 256 {
        let mut i = 0;
        let mut best = u32::MAX;
        while i < BLOCKS.len() {
            let block = BLOCKS[i];
            let lost = (mask as u8 & !block).count_ones();
            let added = (block & !(mask as u8)).count_ones();
            let score = (lost + added) * 3 + added;
            if score < best {
                best = score;
                fits[mask] = block;
            }
            i += 1;
        }
        mask += 1;
    }
    fits
};

fn building_seam(samples: [u8; 8]) -> Option<u8> {
    let mut seam = 0_u8;
    for (i, j) in [
        (0, 1),
        (2, 3),
        (4, 5),
        (6, 7),
        (0, 2),
        (1, 3),
        (2, 4),
        (3, 5),
        (4, 6),
        (5, 7),
    ] {
        if building_edge(samples[i], samples[j]) {
            seam |= 1 << j;
        }
    }
    (2..=4).contains(&seam.count_ones()).then_some(seam)
}

fn solid(material: u8, x: usize, y: usize, ascii: bool, color: bool) -> Cell {
    if ascii {
        let symbol = match material {
            1 | 2 if (x + 2 * y) & 3 != 0 => ' ',
            3 if (x + 3 * y) % 11 > 1 => '.',
            _ => PLAIN[usize::from(material)],
        };
        return Cell {
            symbol,
            fg: material,
            bg: 0,
        };
    }
    let pattern = match material {
        3 if (x + y * 5).is_multiple_of(17) => Some(('⠒', WATER_TEXTURE)),
        2 if color && (x + 3 * y).is_multiple_of(11) => Some(('⠴', CANOPY)),
        10 if color && (x + (y >> 1)) & 3 == 0 && y & 1 == 0 => Some(('⠒', DARK_WINDOWS)),
        11 if color && (x + (y >> 1)) & 3 == 0 && y & 1 == 0 => Some(('⠒', LIGHT_WINDOWS)),
        _ => None,
    };
    if color {
        let (symbol, fg) = pattern.unwrap_or((' ', material));
        Cell {
            symbol,
            fg,
            bg: material,
        }
    } else {
        let symbol = pattern.map_or(
            match material {
                0..=3 => ' ',
                10 => '⠄',
                11 => '⠒',
                12 | 17 | 18 => '⠶',
                13..=16 => '⣿',
                _ => PLAIN[usize::from(material)],
            },
            |(symbol, _)| symbol,
        );
        Cell {
            symbol,
            fg: material,
            bg: 0,
        }
    }
}

fn mosaic(mask: u8) -> char {
    match mask {
        0x00 => ' ',
        0x0f => '▀',
        0xf0 => '▄',
        0xc0 => '▂',
        0xfc => '▆',
        0x55 => '▌',
        0xaa => '▐',
        0x05 => '▘',
        0x0a => '▝',
        0x50 => '▖',
        0xa0 => '▗',
        0x5a => '▞',
        0xa5 => '▚',
        0x5f => '▛',
        0xaf => '▜',
        0xf5 => '▙',
        0xfa => '▟',
        0xff => '█',
        _ => {
            // Braille stores its upper three rows column-first and its last row row-first.
            let dots = (mask & 0xe1)
                | ((mask & 0x02) << 2)
                | ((mask & 0x08) << 1)
                | ((mask & 0x04) >> 1)
                | ((mask & 0x10) >> 2);
            char::from_u32(0x2800 + u32::from(dots)).unwrap()
        }
    }
}

fn ascii_edge(mask: u8, material: u8) -> char {
    let count = mask.count_ones();
    if count >= 6 {
        return PLAIN[usize::from(material)];
    }
    match (mask & 0x55 != 0, mask & 0xaa != 0) {
        (true, true) if mask == 0x0f => '^',
        (true, true) if mask == 0xf0 => '_',
        (true, true) if mask & 0x03 != 0 && mask & 0xc0 != 0 => {
            if (mask & 0x41).count_ones() > (mask & 0x82).count_ones() {
                '|'
            } else if mask & 1 != 0 {
                '\\'
            } else {
                '/'
            }
        }
        (true, true) => '-',
        _ if count >= 3 => '|',
        _ if mask & 0x0f != 0 => '\'',
        _ => '.',
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shifted_glyphs_match_a_full_composite_with_the_same_texture_phase() {
        let size = [10, 6];
        let [stride, rows] = [20, 24];
        let source: Vec<u8> = (0..stride * rows)
            .map(|i| {
                if i / stride > 15 {
                    3
                } else if i % stride < 12 {
                    11
                } else {
                    12
                }
            })
            .collect();
        let mut surface = Surface::default();
        surface.compose(&source, size, false, true, None);
        let mut moved = vec![0; source.len()];
        for y in 0..rows - 4 {
            for x in 2..stride {
                moved[y * stride + x] = source[(y + 4) * stride + x - 2];
            }
        }
        surface.compose(&moved, size, false, true, Some([1, -1]));
        let mut full = Surface {
            phase: surface.phase,
            ..Surface::default()
        };
        assert_eq!(
            &surface.cells,
            full.compose(&moved, size, false, true, None)
        );
    }

    #[test]
    fn places_each_dot_in_its_original_subcell() {
        for (i, dot) in DOTS.into_iter().enumerate() {
            assert_eq!(mosaic(1 << i) as u32, 0x2800 + u32::from(dot));
        }
        assert_eq!(mosaic(0x0f), '▀');
        assert_eq!(mosaic(0xf0), '▄');
    }

    #[test]
    fn adjoining_roofs_keep_a_seam_when_their_surface_colors_match() {
        let west = 12 | (2 << 5);
        let east = 12 | (5 << 5);
        let cell = resolve(
            [west, east, west, east, west, east, west, east],
            0,
            0,
            false,
            true,
        );
        assert_eq!(
            cell,
            Cell {
                symbol: '▐',
                fg: ROOF_SEAM,
                bg: 12
            }
        );
        assert_eq!(resolve([west; 8], 0, 0, false, true).symbol, ' ');
    }

    #[test]
    fn roof_seams_follow_cell_boundaries_and_update_when_panning() {
        let left = 12 | (5 << 5);
        let right = 12 | (2 << 5);
        let source = [left, left, right, right].repeat(8);
        let mut surface = Surface::default();
        let cells = surface.compose(&source, [2, 2], false, true, None);
        assert_eq!(cells[0].symbol, ' ');
        assert_eq!(cells[1], seam_cell(0x55, 12));

        let cells = surface.compose(&[right; 32], [2, 2], false, true, Some([-1, 0]));
        assert!(cells.iter().all(|cell| cell.symbol == ' '));

        let cells = surface.compose(&source, [2, 2], false, true, Some([1, 0]));
        assert_eq!(cells[1], seam_cell(0x55, 12));

        let stacked = [[left; 16], [right; 16]].concat();
        let cells = surface.compose(&stacked, [2, 2], false, true, None);
        assert_eq!(cells[2], seam_cell(0x03, 12));

        let cells = surface.compose(&[right; 32], [2, 2], false, true, Some([0, -1]));
        assert!(cells.iter().all(|cell| cell.symbol == ' '));

        let cells = surface.compose(&stacked, [2, 2], false, true, Some([0, 1]));
        assert_eq!(cells[2], seam_cell(0x03, 12));
    }

    #[test]
    fn filled_faces_use_connected_shapes_at_an_angled_edge() {
        let cell = resolve([12, 12, 12, 10, 10, 10, 10, 10], 0, 0, false, true);
        assert_eq!(
            cell,
            Cell {
                symbol: '▘',
                fg: 12,
                bg: 10
            }
        );
    }

    #[test]
    fn a_single_road_sample_survives_against_land() {
        let cell = resolve([0, 0, 0, 6, 0, 0, 0, 0], 0, 0, false, true);
        assert_eq!(cell.symbol, '⠐');
        assert_eq!(cell.fg, 6);
    }

    #[test]
    fn a_thin_landmark_keeps_both_tones_visible_as_one_outline() {
        let cell = resolve([12, 16, 3, 15, 12, 12, 12, 12], 0, 0, false, true);
        assert_eq!(cell.symbol, mosaic(0b1010));
        assert_eq!(cell.fg, 16);
        assert_eq!(cell.bg, 12);
    }
}
