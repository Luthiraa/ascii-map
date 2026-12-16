use std::{
    io::{self, Write},
    ops::Range,
};

use crossterm::{
    cursor::{MoveRight, MoveTo},
    queue,
    style::{Attribute, Colors, SetAttribute, SetColors},
};
use ratatui_core::{
    buffer::{Buffer, Cell},
    layout::Rect,
    style::{Color, Modifier},
};

pub struct Ansi<W> {
    writer: W,
    scroll: bool,
    output: Vec<u8>,
    direct: bool,
}

impl<W: Write> Ansi<W> {
    pub fn new(writer: W) -> Self {
        #[cfg(windows)]
        let direct = !crossterm::ansi_support::supports_ansi();
        #[cfg(not(windows))]
        let direct = false;
        let term = std::env::var("TERM").unwrap_or_default();
        let scroll = [
            "xterm",
            "screen",
            "tmux",
            "foot",
            "alacritty",
            "kitty",
            "wezterm",
            "rxvt",
        ]
        .iter()
        .any(|prefix| term.starts_with(prefix));
        Self {
            writer,
            scroll: scroll && !direct,
            direct,
            output: Vec::with_capacity(64 * 1024),
        }
    }

    pub fn writer(&mut self) -> &mut W {
        &mut self.writer
    }

    pub fn shift(&mut self, buffer: &mut Buffer, map: Rect, [dx, dy]: [i16; 2]) -> io::Result<()> {
        let [sx, sy] = [dx.unsigned_abs(), dy.unsigned_abs()];
        if !self.scroll || (sx == 0 && sy == 0) || sx >= map.width || sy >= map.height {
            return Ok(());
        }

        // Scroll within the map rows only, leaving the title and controls in place.
        if sy != 0 {
            let command = if dy < 0 { 'S' } else { 'T' };
            write!(
                self.writer,
                "\x1b[{};{}r\x1b[{sy}{command}\x1b[r",
                map.top() + 1,
                map.bottom()
            )?;
        }

        if sx != 0 {
            let command = if dx < 0 { 'P' } else { '@' };
            let top = map.top() + if dy > 0 { sy } else { 0 };
            let bottom = map.bottom() - if dy < 0 { sy } else { 0 };
            for y in top..bottom {
                write!(self.writer, "\x1b[{};1H\x1b[{sx}{command}", y + 1)?;
            }
        }

        shift_rows(buffer, map, [dx, dy]);
        Ok(())
    }

    pub fn draw(
        &mut self,
        previous: &Buffer,
        next: &Buffer,
        retained: Option<Rect>,
    ) -> io::Result<()> {
        let area = next.area;
        if area.width == 0 {
            return Ok(());
        }
        if let Some(map) = retained {
            // Side panels and the footer contain only single-column glyphs.
            let cells = outside_map(area, map).flatten().filter_map(|index| {
                let cell = &next.content[index];
                let width = usize::from(area.width);
                differs(&previous.content[index], cell)
                    .then(|| ((index % width) as u16, (index / width) as u16, cell))
            });
            return self.write_diff(cells);
        }
        // All map glyphs and UI characters occupy one terminal column.
        let width = usize::from(area.width);
        let cells = previous
            .content
            .chunks_exact(width)
            .zip(next.content.chunks_exact(width))
            .enumerate()
            .flat_map(|(y, (before, after))| {
                before
                    .iter()
                    .zip(after)
                    .enumerate()
                    .filter_map(move |(x, (old, cell))| {
                        differs(old, cell).then_some((x as u16, y as u16, cell))
                    })
            });
        self.write_diff(cells)
    }

    fn write_diff<'a>(
        &mut self,
        cells: impl Iterator<Item = (u16, u16, &'a Cell)>,
    ) -> io::Result<()> {
        if self.direct {
            return encode_diff(&mut self.writer, cells, false);
        }
        self.output.clear();
        encode_diff(&mut self.output, cells, true)?;
        self.writer.write_all(&self.output)
    }
}

fn differs(before: &Cell, after: &Cell) -> bool {
    before != after && (before.bg != after.bg || before.symbol() != " " || after.symbol() != " ")
}

pub fn outside_map(area: Rect, map: Rect) -> impl Iterator<Item = Range<usize>> {
    let width = usize::from(area.width);
    let top = usize::from(map.top());
    let bottom = usize::from(map.bottom());
    // Merge the full-width rows above and below the map into two ranges.
    let side = (top..bottom)
        .filter(move |_| map.width < area.width)
        .map(move |y| y * width + usize::from(map.right())..(y + 1) * width);
    std::iter::once(0..top * width)
        .chain(side)
        .chain(std::iter::once(
            bottom * width..usize::from(area.height) * width,
        ))
}

fn encode_diff<'a>(
    out: &mut impl Write,
    cells: impl Iterator<Item = (u16, u16, &'a Cell)>,
    ansi: bool,
) -> io::Result<()> {
    let mut fg = Color::Reset;
    let mut bg = Color::Reset;
    let mut bold = false;
    let mut cursor: Option<(u16, u16)> = None;
    for (x, y, cell) in cells {
        match cursor {
            Some(pos) if pos == (x, y) => {}
            Some((px, py)) if y == py && x > px && x - px <= 9 => queue!(out, MoveRight(x - px))?,
            _ => queue!(out, MoveTo(x, y))?,
        }
        let symbol = cell.symbol();
        if symbol != " " {
            let next_bold = cell.modifier.contains(Modifier::BOLD);
            if bold != next_bold {
                bold = next_bold;
                queue!(
                    out,
                    SetAttribute(if bold {
                        Attribute::Bold
                    } else {
                        Attribute::NormalIntensity
                    })
                )?;
            }
        }
        let change_fg = symbol != " " && cell.fg != fg;
        let change_bg = cell.bg != bg;
        if change_fg || change_bg {
            if change_fg {
                fg = cell.fg;
            }
            if change_bg {
                bg = cell.bg;
            }
            let foreground = change_fg.then_some(fg);
            let background = change_bg.then_some(bg);
            if ansi {
                write_color(out, foreground, background)?;
            } else {
                queue!(
                    out,
                    SetColors(Colors {
                        foreground: foreground.map(native),
                        background: background.map(native),
                    })
                )?;
            }
        }
        out.write_all(symbol.as_bytes())?;
        // The viewer emits single-column glyphs and ASCII chrome.
        cursor = Some((x + 1, y));
    }
    if cursor.is_some() {
        queue!(out, SetAttribute(Attribute::Reset))?;
    }
    Ok(())
}

fn write_color(
    out: &mut impl Write,
    foreground: Option<Color>,
    background: Option<Color>,
) -> io::Result<()> {
    // An SGR command can update both colors in one escape sequence.
    let mut sequence = [0; 36];
    sequence[..2].copy_from_slice(b"\x1b[");
    let mut len = 2;
    for (base, color) in [(b'3', foreground), (b'4', background)] {
        let Some(color) = color else { continue };
        if len > 2 {
            sequence[len] = b';';
            len += 1;
        }
        sequence[len] = base;
        len += 1;
        if let Color::Rgb(r, g, b) = color {
            sequence[len..len + 3].copy_from_slice(b"8;2");
            len += 3;
            for value in [r, g, b] {
                sequence[len] = b';';
                len += 1;
                if value >= 100 {
                    sequence[len] = b'0' + value / 100;
                    len += 1;
                }
                if value >= 10 {
                    sequence[len] = b'0' + value / 10 % 10;
                    len += 1;
                }
                sequence[len] = b'0' + value % 10;
                len += 1;
            }
        } else {
            sequence[len] = b'9';
            len += 1;
        }
    }
    sequence[len] = b'm';
    out.write_all(&sequence[..=len])
}

fn shift_rows(buffer: &mut Buffer, area: Rect, [dx, dy]: [i16; 2]) {
    let width = usize::from(area.width);
    let cells =
        &mut buffer.content[usize::from(area.top()) * width..usize::from(area.bottom()) * width];
    let vertical = usize::from(dy.unsigned_abs()) * width;
    if dy > 0 {
        cells.rotate_right(vertical);
        cells[..vertical].fill(Cell::EMPTY);
    } else if dy < 0 {
        cells.rotate_left(vertical);
        let start = cells.len() - vertical;
        cells[start..].fill(Cell::EMPTY);
    }

    let horizontal = usize::from(dx.unsigned_abs());
    for row in cells.chunks_exact_mut(width) {
        if dx > 0 {
            row.rotate_right(horizontal);
            row[..horizontal].fill(Cell::EMPTY);
        } else if dx < 0 {
            row.rotate_left(horizontal);
            row[width - horizontal..].fill(Cell::EMPTY);
        }
    }
}

pub fn native(color: Color) -> crossterm::style::Color {
    match color {
        Color::Rgb(r, g, b) => crossterm::style::Color::Rgb { r, g, b },
        _ => crossterm::style::Color::Reset,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combines_two_full_rgb_colors_and_resets_independently() -> io::Result<()> {
        let mut bytes = Vec::new();
        write_color(
            &mut bytes,
            Some(Color::Rgb(255, 100, 201)),
            Some(Color::Rgb(255, 199, 100)),
        )?;
        write_color(&mut bytes, None, Some(Color::Reset))?;
        write_color(&mut bytes, Some(Color::Rgb(0, 9, 10)), None)?;
        assert_eq!(
            bytes,
            b"\x1b[38;2;255;100;201;48;2;255;199;100m\x1b[49m\x1b[38;2;0;9;10m"
        );
        Ok(())
    }

    #[test]
    fn moves_only_map_rows_and_discards_cells_at_the_edges() {
        let mut buf = Buffer::with_lines(["head", "abcd", "efgh", "ijkl", "foot"]);
        shift_rows(&mut buf, Rect::new(0, 1, 4, 3), [-1, 1]);
        let rows: Vec<String> = buf
            .content
            .as_chunks::<4>()
            .0
            .iter()
            .map(|row| row.iter().map(Cell::symbol).collect())
            .collect();
        assert_eq!(rows, ["head", "    ", "bcd ", "fgh ", "foot"]);
    }
}
