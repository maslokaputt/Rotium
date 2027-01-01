use crate::config::Palette;
use crate::integrations::lyrics::{LyricLine, active_line};
use ratatui::Frame;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};

pub fn draw_lyrics(
    frame: &mut Frame,
    area: Rect,
    lines: &[LyricLine],
    plain_lyrics: Option<&str>,
    position_ms: u64,
    scroll: i32,
    busy: bool,
    palette: &Palette,
    title: &str,
) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(palette.mauve))
        .title(format!(" ◈ LYRICS — {} ", title))
        .title_style(Style::default().fg(palette.mauve).add_modifier(Modifier::BOLD))
        .style(Style::default().bg(palette.base).fg(palette.text));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.height == 0 || inner.width == 0 {
        return;
    }

    if busy && lines.is_empty() {
        let p = Paragraph::new("Searching for lyrics...")
            .alignment(Alignment::Center)
            .style(Style::default().fg(palette.muted));
        frame.render_widget(p, inner);
        return;
    }

    if lines.is_empty() {
        if let Some(plain) = plain_lyrics.filter(|s| !s.trim().is_empty()) {
            let text: Vec<Line> = plain
                .lines()
                .map(|l| Line::from(Span::styled(l.to_string(), Style::default().fg(palette.text))))
                .collect();
            let p = Paragraph::new(text)
                .alignment(Alignment::Center)
                .style(Style::default().bg(palette.base));
            frame.render_widget(p, inner);
        } else {
            let p = Paragraph::new("No lyrics available for this track.")
                .alignment(Alignment::Center)
                .style(Style::default().fg(palette.muted));
            frame.render_widget(p, inner);
        }
        return;
    }

    let active = active_line(lines, position_ms);
    let height = inner.height as usize;
    let base_start = match active {
        Some(idx) => idx.saturating_sub(height / 2),
        None => 0,
    };
    let start = (base_start as i32 + scroll).max(0) as usize;

    let mut out = Vec::new();
    for (idx, line) in lines.iter().enumerate().skip(start).take(height) {
        let style = match active {
            Some(a) if idx == a => Style::default()
                .fg(palette.mauve)
                .add_modifier(Modifier::BOLD),
            Some(a) if idx < a => Style::default().fg(palette.muted),
            Some(_) => Style::default().fg(palette.text),
            None => Style::default().fg(palette.muted),
        };
        let prefix = if Some(idx) == active { "▶ " } else { "  " };
        out.push(Line::from(Span::styled(
            format!("{prefix}{}", line.text),
            style,
        )));
    }
    let p = Paragraph::new(out)
        .alignment(Alignment::Center)
        .style(Style::default().bg(palette.base));
    frame.render_widget(p, inner);
}
