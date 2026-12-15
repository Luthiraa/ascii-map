#[derive(Clone, Copy, Default, Debug, Eq, PartialEq)]
pub struct Cell {
    pub symbol: char,
    pub fg: u8,
    pub bg: u8,
}

// The palette is shared by both renderers. Each color describes a physical surface.
pub const PALETTE: [[u8; 3]; 21] = [
    [19, 26, 34],    // ground
    [39, 69, 53],    // park
    [33, 62, 49],    // trees
    [18, 53, 76],    // water
    [71, 130, 160],  // stream
    [83, 103, 100],  // path
    [123, 141, 150], // street
    [198, 153, 88],  // arterial
    [124, 103, 137], // rail
    [53, 66, 79],    // footprint
    [56, 68, 83],    // shaded wall
    [96, 115, 132],  // lit wall
    [188, 191, 183], // roof
    [209, 188, 156], // tall roof
    [227, 234, 223], // silver landmark
    [133, 157, 173], // shaded landmark
    [240, 164, 104], // warm landmark
    [175, 172, 160], // slate roof
    [200, 207, 202], // pale roof
    [43, 82, 104],   // water texture
    [120, 132, 138], // same-height roof seam
];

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
        if shift.is_some() {
            // Match the phase of the sparse water and park texture to the translated map.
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
            let exposed_y = dy > 0 && y < sy || dy < 0 && y >= height - sy;
            let cols = if shift.is_none() || exposed_y {
                0..width
            } else if dx < 0 {
                width - sx..width
            } else {
                0..sx
            };
            if cols.is_empty() {
                continue;
            }
            let start = y * stride * 4;
            let row0 = &samples[start..start + stride];
            let row1 = &samples[start + stride..start + stride * 2];
            let row2 = &samples[start + stride * 2..start + stride * 3];
            let row3 = &samples[start + stride * 3..start + stride * 4];
            for x in cols {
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
                cells[x] = resolve(dots, x + self.phase[0], y + self.phase[1], ascii, color);
            }
        }
        &self.cells
    }
}

fn resolve(raw: [u8; 8], x: usize, y: usize, ascii: bool, color: bool) -> Cell {
    let samples = raw.map(|sample| sample & 31);
    let first = samples[0];
    if samples.iter().all(|&material| material == first) {
        if color
            && !ascii
            && matches!(first, 9 | 12 | 13 | 17 | 18)
            && let Some(mask) = roof_seam(raw)
        {
            return Cell {
                symbol: mosaic(mask),
                fg: 20,
                bg: first,
            };
        }
        return solid(first, x, y, ascii, color);
    }

    let mut footprints = [0_u8; PLAIN.len()];
    let mut present = 0_u32;
    for (i, material) in samples.into_iter().enumerate() {
        footprints[usize::from(material)] |= 1 << i;
        present |= 1 << material;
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
            14..=16 => 18,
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

    // A terminal cell can show two colors. Keep nearby facets of the same
    // surface together when several materials meet in that cell.
    if family(fg) != family(bg) {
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
    if matches!(fg, 4..=8 | 14..=16) && mask.count_ones() <= 3 {
        return Cell {
            symbol: mosaic(mask),
            fg,
            bg,
        };
    }
    let fill = BLOCK_FIT[usize::from(mask)];
    if fill == 0 && mask != 0 && matches!(fg, 9..=18) {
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

fn roof_seam(samples: [u8; 8]) -> Option<u8> {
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
        let [a, b] = [samples[i] >> 5, samples[j] >> 5];
        if a != b {
            seam |= 1 << if a > b { i } else { j };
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
        3 if (x + y * 5).is_multiple_of(17) => Some(('⠒', 19)),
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
                fg: 20,
                bg: 12
            }
        );
        assert_eq!(resolve([west; 8], 0, 0, false, true).symbol, ' ');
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
}
