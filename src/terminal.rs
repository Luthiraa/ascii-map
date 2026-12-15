use std::io::{self, BufWriter, Write};

use crate::{
    ansi::{Ansi, native},
    glyphs::{Cell, PALETTE},
};
use crossterm::{
    cursor::{Hide, MoveTo, Show},
    event::{DisableBracketedPaste, EnableBracketedPaste},
    execute, queue,
    style::{ResetColor, SetBackgroundColor, SetForegroundColor},
    terminal::{
        BeginSynchronizedUpdate, Clear, ClearType, DisableLineWrap, EnableLineWrap,
        EndSynchronizedUpdate, EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode,
        enable_raw_mode,
    },
};
use ratatui_core::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::Widget,
};

pub const CHROME_ROWS: u16 = 3;
const BAR: Color = Color::Rgb(24, 33, 45);
const SUBTLE: Color = Color::Rgb(151, 175, 194);
const TITLE: Color = Color::Rgb(137, 229, 211);
const PAPER: Color = Color::Rgb(237, 240, 233);
const CHROME: Style = Style::new().fg(SUBTLE).bg(BAR);
pub const LABEL_FG: u8 = PALETTE.len() as u8;
pub const LABEL_ROAD: u8 = LABEL_FG + 1;
pub const LABEL_WATER: u8 = LABEL_FG + 2;
pub const LABEL_AREA: u8 = LABEL_FG + 3;
pub const ROUTE_FG: u8 = LABEL_FG + 4;

fn rgb(index: u8) -> Color {
    match index {
        LABEL_FG => PAPER,
        LABEL_ROAD => Color::Rgb(225, 218, 199),
        LABEL_WATER => Color::Rgb(146, 204, 232),
        LABEL_AREA => Color::Rgb(151, 209, 165),
        ROUTE_FG => Color::Rgb(91, 245, 221),
        _ => {
            let [r, g, b] = PALETTE[usize::from(index)];
            Color::Rgb(r, g, b)
        }
    }
}

fn paint(cell: &Cell) -> (Color, Color) {
    let bg = rgb(cell.bg);
    let fg = if cell.symbol == ' ' { bg } else { rgb(cell.fg) };
    (fg, bg)
}

pub fn snapshot(out: &mut impl Write, width: u16, cells: &[Cell], color: bool) -> io::Result<()> {
    for row in cells.chunks_exact(usize::from(width)) {
        let mut style = None;
        for cell in row {
            let (fg, bg) = paint(cell);
            if color && style != Some((fg, bg)) {
                queue!(
                    out,
                    SetForegroundColor(native(fg)),
                    SetBackgroundColor(native(bg))
                )?;
                style = Some((fg, bg));
            }
            out.write_all(cell.symbol.encode_utf8(&mut [0; 4]).as_bytes())?;
        }
        if color {
            queue!(out, ResetColor)?;
        }
        out.write_all(b"\n")?;
    }
    Ok(())
}

pub struct Terminal {
    ansi: Ansi<BufWriter<io::Stdout>>,
    color: bool,
    bracketed_paste: bool,
    previous: Buffer,
    next: Buffer,
}

pub struct Frame<'a> {
    pub size: [u16; 2],
    pub content: [u16; 2],
    pub panel: &'a [String],
    pub cells: &'a [Cell],
    pub title: &'a str,
    pub detail: &'a str,
    pub status: &'a str,
    pub footer: &'a str,
    pub pan: Option<[i16; 2]>,
}

impl Terminal {
    pub fn open(color: bool) -> io::Result<Self> {
        enable_raw_mode()?;
        #[cfg(windows)]
        let bracketed_paste = crossterm::ansi_support::supports_ansi();
        #[cfg(not(windows))]
        let bracketed_paste = true;
        let mut terminal = Self {
            ansi: Ansi::new(BufWriter::with_capacity(128 * 1024, io::stdout())),
            color,
            bracketed_paste,
            previous: Buffer::empty(Rect::ZERO),
            next: Buffer::empty(Rect::ZERO),
        };
        execute!(
            terminal.ansi.writer(),
            EnterAlternateScreen,
            DisableLineWrap,
            Hide,
            ResetColor
        )?;
        if terminal.bracketed_paste {
            execute!(terminal.ansi.writer(), EnableBracketedPaste)?;
        }
        Ok(terminal)
    }

    pub fn frame(&mut self, model: Frame<'_>) -> io::Result<()> {
        let [width, height] = model.size;
        let color = self.color;
        let map_area = Rect::new(0, 1, width, height);
        let [total_width, total_height] = model.content;
        let area = Rect::new(0, 0, total_width, total_height + CHROME_ROWS);
        let pan = model.pan.map(|delta| (map_area, delta));
        self.draw(area, pan, |buffer| {
            let chrome = if color { CHROME } else { Style::default() };
            Line::from(vec![
                Span::styled(
                    model.title,
                    if color {
                        chrome.fg(TITLE).add_modifier(Modifier::BOLD)
                    } else {
                        chrome
                    },
                ),
                Span::raw(model.detail),
            ])
            .style(chrome)
            .render(Rect::new(0, 0, total_width, 1), buffer);
            Canvas {
                width,
                cells: model.cells,
                color,
            }
            .render(map_area, buffer);
            if !model.panel.is_empty() {
                let panel = if width < total_width {
                    Rect::new(width, 1, total_width - width, height)
                } else {
                    Rect::new(0, height + 1, width, total_height - height)
                };
                let panel_style = if color {
                    Style::new().fg(PAPER).bg(Color::Rgb(24, 35, 46))
                } else {
                    Style::default()
                };
                buffer.set_style(panel, panel_style);
                for (row, text) in model
                    .panel
                    .iter()
                    .take(usize::from(panel.height))
                    .enumerate()
                {
                    let style = if color && (row == 0 || text.starts_with('>')) {
                        panel_style.fg(TITLE).add_modifier(Modifier::BOLD)
                    } else {
                        panel_style
                    };
                    Line::raw(text.as_str()).style(style).render(
                        Rect::new(
                            panel.x + 1,
                            panel.y + row as u16,
                            panel.width.saturating_sub(2),
                            1,
                        ),
                        buffer,
                    );
                }
            }
            Line::raw(model.status)
                .style(chrome)
                .render(Rect::new(0, total_height + 1, total_width, 1), buffer);
            Line::raw(model.footer)
                .style(chrome)
                .render(Rect::new(0, total_height + 2, total_width, 1), buffer);
        })
    }

    pub fn message(&mut self, size: [u16; 2], lines: &[&str]) -> io::Result<()> {
        let color = self.color;
        let area = Rect::new(0, 0, size[0], size[1]);
        self.draw(area, None, |buffer| {
            let style = if color { CHROME } else { Style::default() };
            for (row, text) in lines.iter().take(usize::from(size[1])).enumerate() {
                Line::raw(*text)
                    .style(style)
                    .render(Rect::new(0, row as u16, size[0], 1), buffer);
            }
        })
    }

    fn draw(
        &mut self,
        area: Rect,
        pan: Option<(Rect, [i16; 2])>,
        render: impl FnOnce(&mut Buffer),
    ) -> io::Result<()> {
        queue!(self.ansi.writer(), BeginSynchronizedUpdate)?;
        let result = self.draw_inner(area, pan, render);
        let finish = execute!(self.ansi.writer(), EndSynchronizedUpdate);
        result.and(finish)
    }

    fn draw_inner(
        &mut self,
        area: Rect,
        pan: Option<(Rect, [i16; 2])>,
        render: impl FnOnce(&mut Buffer),
    ) -> io::Result<()> {
        if self.previous.area != area {
            queue!(
                self.ansi.writer(),
                ResetColor,
                Clear(ClearType::All),
                MoveTo(0, 0)
            )?;
            self.previous.resize(area);
            self.previous.reset();
            self.next.resize(area);
        } else if let Some((map, delta)) = pan {
            self.ansi.shift(&mut self.previous, map, delta)?;
        }
        self.next.reset();
        render(&mut self.next);
        self.ansi.draw(&self.previous, &self.next)?;
        std::mem::swap(&mut self.previous, &mut self.next);
        Ok(())
    }
}

struct Canvas<'a> {
    width: u16,
    cells: &'a [Cell],
    color: bool,
}

impl Widget for Canvas<'_> {
    fn render(self, area: Rect, buffer: &mut Buffer) {
        for (y, row) in self.cells.chunks_exact(usize::from(self.width)).enumerate() {
            let start = usize::from(area.y) * usize::from(buffer.area.width)
                + usize::from(area.x)
                + y * usize::from(buffer.area.width);
            let target = &mut buffer.content[start..start + row.len()];
            for (cell, pixel) in target.iter_mut().zip(row) {
                cell.set_char(pixel.symbol);
                if self.color {
                    let (fg, bg) = paint(pixel);
                    cell.fg = fg;
                    cell.bg = bg;
                }
            }
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        if self.bracketed_paste {
            let _ = queue!(self.ansi.writer(), DisableBracketedPaste);
        }
        let _ = execute!(
            self.ansi.writer(),
            EndSynchronizedUpdate,
            ResetColor,
            Show,
            EnableLineWrap,
            LeaveAlternateScreen
        );
        let _ = disable_raw_mode();
    }
}
