use image::imageops::FilterType;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::widgets::Widget;

#[derive(Debug, Clone, Copy)]
pub struct CoverCell {
    pub ch: char,
    pub fg: Color,
    pub bg: Color,
}

#[derive(Debug, Clone)]
pub struct CoverArt {
    pub cols: u16,
    pub rows: u16,
    cells: Vec<CoverCell>,
}

fn blend(r: u8, g: u8, b: u8, a: u8, bg: (u8, u8, u8)) -> Color {
    if a == 255 {
        return Color::Rgb(r, g, b);
    }
    let alpha = a as f32 / 255.0;
    let rr = (r as f32 * alpha + bg.0 as f32 * (1.0 - alpha)).round() as u8;
    let gg = (g as f32 * alpha + bg.1 as f32 * (1.0 - alpha)).round() as u8;
    let bb = (b as f32 * alpha + bg.2 as f32 * (1.0 - alpha)).round() as u8;
    Color::Rgb(rr, gg, bb)
}

impl CoverArt {
    /// Decode image bytes and build a half-block (`▀`) pixel-art representation
    /// that fits within `max_cols` x `max_rows` terminal cells.
    pub fn from_bytes_fit(bytes: &[u8], max_cols: u16, max_rows: u16) -> Option<Self> {
        let img = image::load_from_memory(bytes).ok()?;
        let w = img.width().max(1);
        let h = img.height().max(1);
        let max_cols = max_cols.max(1);
        let max_rows = max_rows.max(1);

        // Each terminal cell is 2 vertical pixels.
        let mut pixel_h = max_cols as f32 * h as f32 / w as f32;
        let mut pixel_w = max_cols as f32;
        if (pixel_h / 2.0).ceil() > max_rows as f32 {
            pixel_h = (max_rows as f32 * 2.0).floor();
            pixel_w = (pixel_h * w as f32 / h as f32).floor().max(1.0);
        }
        let pixel_w = (pixel_w.round() as u32).clamp(1, max_cols as u32);
        let pixel_h = (pixel_h.round() as u32).clamp(2, max_rows as u32 * 2);
        let rgba = img.resize_exact(pixel_w, pixel_h, FilterType::Triangle).to_rgba8();

        let cols = rgba.width() as u16;
        let cell_rows = rgba.height().div_ceil(2) as u16;
        let mut cells = Vec::with_capacity((cols * cell_rows) as usize);
        let bg_base = (0x1e, 0x1e, 0x2e);

        for row in 0..cell_rows {
            for col in 0..cols {
                let upper_y = row * 2;
                let lower_y = upper_y + 1;
                let up = rgba.get_pixel(col as u32, upper_y as u32);
                let fg = blend(up[0], up[1], up[2], up[3], bg_base);
                let bg = if lower_y < rgba.height() as u16 {
                    let low = rgba.get_pixel(col as u32, lower_y as u32);
                    blend(low[0], low[1], low[2], low[3], bg_base)
                } else {
                    Color::Rgb(bg_base.0, bg_base.1, bg_base.2)
                };
                cells.push(CoverCell {
                    ch: '▀',
                    fg,
                    bg,
                });
            }
        }
        Some(Self {
            cols,
            rows: cell_rows,
            cells,
        })
    }

    pub fn placeholder(cols: u16, rows: u16, accent: Color, base: Color) -> Self {
        let cols = cols.max(1);
        let rows = rows.max(1);
        let mut cells = Vec::with_capacity((cols * rows) as usize);
        for row in 0..rows {
            for col in 0..cols {
                let border = row == 0 || col == 0 || row + 1 == rows || col + 1 == cols;
                let inner = !border && ((col + row) % 2 == 0);
                cells.push(CoverCell {
                    ch: '▀',
                    fg: if border {
                        accent
                    } else if inner {
                        accent
                    } else {
                        base
                    },
                    bg: base,
                });
            }
        }
        Self { cols, rows, cells }
    }
}

impl Widget for &CoverArt {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if area.width == 0 || area.height == 0 {
            return;
        }
        let draw_cols = self.cols.min(area.width);
        let draw_rows = self.rows.min(area.height);
        for row in 0..draw_rows {
            for col in 0..draw_cols {
                let idx = (row * self.cols + col) as usize;
                let cell = self.cells[idx];
                let x = area.x + col;
                let y = area.y + row;
                if let Some(buf_cell) = buf.cell_mut((x, y)) {
                    buf_cell.set_symbol(&cell.ch.to_string());
                }
                buf.set_style(
                    Rect::new(x, y, 1, 1),
                    Style::default().fg(cell.fg).bg(cell.bg),
                );
            }
        }
    }
}
