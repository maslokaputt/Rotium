use crate::app::{AppState, CacheBadge, Tab};
use crate::config::Palette;
use crate::db::Track;
use crate::ui::cover::CoverArt;
use crate::ui::lyrics::draw_lyrics;
use crate::ui::settings::draw_settings;
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph, Wrap};
use tui_big_text::{BigText, PixelSize};

fn panel_block<'a>(title: &'a str, color: ratatui::style::Color, palette: &Palette) -> Block<'a> {
    Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(color))
        .title(format!(" {title} "))
        .title_style(Style::default().fg(color).add_modifier(Modifier::BOLD))
        .style(Style::default().bg(palette.base).fg(palette.text))
}

fn truncate(s: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    let count = s.chars().count();
    if count <= max {
        s.to_string()
    } else if max <= 1 {
        "…".to_string()
    } else {
        let mut out: String = s.chars().take(max - 1).collect();
        out.push('…');
        out
    }
}

pub fn format_time(seconds: f64) -> String {
    let total = seconds.max(0.0) as u64;
    format!("{:02}:{:02}", total / 60, total % 60)
}

pub fn draw(frame: &mut Frame, app: &AppState) {
    let area = frame.area();
    let palette = app.palette;

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(4),
            Constraint::Min(6),
            Constraint::Length(9),
            Constraint::Length(1),
        ])
        .split(area);

    draw_header(frame, chunks[0], app);
    draw_body(frame, chunks[1], app);
    draw_player_bar(frame, chunks[2], app);
    draw_footer(frame, chunks[3], app, palette);
}

fn draw_header(frame: &mut Frame, area: Rect, app: &AppState) {
    let palette = app.palette;
    // "ROTIUM": HalfHeight is 48 columns wide (6 glyphs * 8), Quadrant 24.
    // Pick the largest variant that leaves room for the tab bar so the logo
    // is never clipped.
    let (logo_width, mode) = if area.width >= 112 {
        (48u16, 2u8)
    } else if area.width >= 88 {
        (24u16, 1u8)
    } else {
        (8u16, 0u8)
    };
    let chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Length(logo_width), Constraint::Min(10)])
        .split(area);

    match mode {
        2 => {
            let big = BigText::builder()
                .pixel_size(PixelSize::HalfHeight)
                .style(Style::default().fg(palette.mauve).bg(palette.base))
                .lines(vec![Line::from("ROTIUM")])
                .build();
            frame.render_widget(big, chunks[0]);
        }
        1 => {
            let big = BigText::builder()
                .pixel_size(PixelSize::Quadrant)
                .style(Style::default().fg(palette.mauve).bg(palette.base))
                .lines(vec![Line::from("ROTIUM")])
                .build();
            frame.render_widget(big, chunks[0]);
        }
        _ => {
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    "ROTIUM",
                    Style::default()
                        .fg(palette.mauve)
                        .bg(palette.base)
                        .add_modifier(Modifier::BOLD),
                )))
                .style(Style::default().bg(palette.base)),
                chunks[0],
            );
        }
    }

    let mut tab_spans: Vec<Span> = Vec::new();
    for idx in 0..5 {
        let tab = Tab::from_index(idx);
        let active = tab == app.tab;
        let active_fg = if palette.transparent { palette.surface } else { palette.base };
        let style = if active {
            Style::default()
                .fg(active_fg)
                .bg(palette.mauve)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(palette.muted).bg(palette.base)
        };
        let compact = tab.title().replace("] ", "]");
        tab_spans.push(Span::styled(compact, style));
        tab_spans.push(Span::raw(" "));
    }
    let right_lines = vec![
        Line::from(tab_spans),
        Line::from(Span::styled(
            format!(
                "♪ {}   vol {}%   {}",
                if app.playing {
                    if app.paused { "PAUSED" } else { "PLAYING" }
                } else {
                    "STOPPED"
                },
                app.volume,
                app.cache_badge.label()
            ),
            Style::default().fg(palette.blue),
        )),
    ];
    let right = Paragraph::new(right_lines)
        .alignment(Alignment::Right)
        .style(Style::default().bg(palette.base).fg(palette.text));
    frame.render_widget(right, chunks[1]);
}

fn draw_body(frame: &mut Frame, area: Rect, app: &AppState) {
    match app.tab {
        Tab::Library => draw_library(frame, area, app),
        Tab::Search => draw_search(frame, area, app),
        Tab::Lyrics => draw_lyrics_tab(frame, area, app),
        Tab::Import => draw_import(frame, area, app),
        Tab::Settings => draw_settings(frame, area, &app.config, &app.settings, &app.palette),
    }
}

fn draw_track_list(
    frame: &mut Frame,
    area: Rect,
    title: &str,
    tracks: &[Track],
    selected: usize,
    focused: bool,
    active_video_id: Option<&str>,
    palette: &Palette,
) {
    let border_color = if focused { palette.mauve } else { palette.blue };
    let block = panel_block(title, border_color, palette);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    if tracks.is_empty() {
        frame.render_widget(
            Paragraph::new(if focused {
                "Empty — search for tracks or import a playlist."
            } else {
                "Empty"
            })
            .style(Style::default().fg(palette.muted).bg(palette.base)),
            inner,
        );
        return;
    }
    let height = inner.height as usize;
    let start = if selected >= height {
        selected + 1 - height
    } else {
        0
    };
    let mut lines = Vec::new();
    for (idx, track) in tracks.iter().enumerate().skip(start).take(height) {
        let is_sel = idx == selected;
        let is_active = active_video_id == Some(track.video_id.as_str());
        let marker = if is_active { "▶" } else { " " };
        let selected_fg = if palette.transparent { palette.surface } else { palette.base };
        let style = if is_sel && focused {
            Style::default()
                .fg(selected_fg)
                .bg(palette.mauve)
                .add_modifier(Modifier::BOLD)
        } else if is_sel {
            Style::default().bg(palette.surface).fg(palette.text)
        } else if is_active {
            Style::default().fg(palette.mauve)
        } else {
            Style::default().fg(palette.text)
        };
        let dur = if track.duration > 0.0 {
            format_time(track.duration)
        } else {
            "--:--".into()
        };
        let max_text = inner.width.saturating_sub(12) as usize;
        let label = truncate(&format!("{} — {}", track.artist, track.title), max_text);
        lines.push(Line::from(Span::styled(
            format!("{marker} {label:<width$} {dur}", width = max_text),
            style,
        )));
    }
    frame.render_widget(
        Paragraph::new(lines).style(Style::default().bg(palette.base)),
        inner,
    );
}

fn draw_library(frame: &mut Frame, area: Rect, app: &AppState) {
    let palette = app.palette;
    let chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(34), Constraint::Percentage(66)])
        .split(area);

    let left = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Percentage(58), Constraint::Percentage(42)])
        .split(chunks[0]);

    draw_track_list(
        frame,
        left[0],
        &format!("QUEUE ({})", app.queue.len()),
        &app.queue,
        app.queue_selected,
        app.library_focus_queue,
        app.now_playing.as_ref().map(|t| t.video_id.as_str()),
        &palette,
    );
    draw_track_list(
        frame,
        left[1],
        "HISTORY",
        &app.history,
        0,
        false,
        None,
        &palette,
    );
    draw_track_list(
        frame,
        chunks[1],
        &format!("LIBRARY ({})", app.library.len()),
        &app.library,
        app.library_selected,
        !app.library_focus_queue,
        app.now_playing.as_ref().map(|t| t.video_id.as_str()),
        &palette,
    );
}

fn draw_search(frame: &mut Frame, area: Rect, app: &AppState) {
    let palette = app.palette;
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Length(1),
            Constraint::Min(3),
        ])
        .split(area);

    let input_text = if app.search_editing {
        format!("{}█", app.search_input)
    } else {
        app.search_input.clone()
    };
    let input_block = panel_block("SEARCH (yt-dlp ytsearch15:)", palette.mauve, &palette);
    let input = Paragraph::new(input_text)
        .block(input_block)
        .style(Style::default().fg(palette.text).bg(palette.base));
    frame.render_widget(input, chunks[0]);

    let hint = if app.search_editing {
        "Type a query — Enter to search, Esc to cancel"
    } else if app.search_busy {
        "Searching..."
    } else {
        "i/e: edit query   j/k: move   Enter: play   a: queue   Space: pause"
    };
    frame.render_widget(
        Paragraph::new(hint).style(Style::default().fg(palette.muted).bg(palette.base)),
        chunks[1],
    );

    let title = if app.search_busy {
        "RESULTS — searching...".to_string()
    } else {
        format!("RESULTS ({})", app.search_results.len())
    };
    draw_track_list(
        frame,
        chunks[2],
        &title,
        &app.search_results,
        app.search_selected,
        !app.search_editing,
        app.now_playing.as_ref().map(|t| t.video_id.as_str()),
        &palette,
    );
}

fn draw_lyrics_tab(frame: &mut Frame, area: Rect, app: &AppState) {
    let title = app
        .now_playing
        .as_ref()
        .map(|t| format!("{} — {}", t.artist, t.title))
        .unwrap_or_else(|| "Nothing playing".into());
    draw_lyrics(
        frame,
        area,
        &app.lyrics,
        app.lyrics_plain.as_deref(),
        (app.position * 1000.0) as u64,
        app.lyrics_scroll,
        app.lyrics_busy,
        &app.palette,
        &title,
    );
}

fn draw_import(frame: &mut Frame, area: Rect, app: &AppState) {
    let palette = app.palette;
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(3),
            Constraint::Length(1),
            Constraint::Min(3),
        ])
        .split(area);

    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("Mode: ", Style::default().fg(palette.muted)),
            Span::styled(
                app.import_mode.label(),
                Style::default()
                    .fg(palette.mauve)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled("   (m: cycle mode)", Style::default().fg(palette.muted)),
        ]))
        .style(Style::default().bg(palette.base)),
        chunks[0],
    );

    let input_text = if app.import_editing {
        format!("{}█", app.import_input)
    } else if app.import_input.is_empty() {
        app.import_mode.hint().to_string()
    } else {
        app.import_input.clone()
    };
    let input_style = if app.import_input.is_empty() && !app.import_editing {
        Style::default().fg(palette.muted).bg(palette.base)
    } else {
        Style::default().fg(palette.text).bg(palette.base)
    };
    let input = Paragraph::new(input_text)
        .style(input_style)
        .block(panel_block("SOURCE", palette.blue, &palette));
    frame.render_widget(input, chunks[1]);

    frame.render_widget(
        Paragraph::new(app.import_status.clone())
            .wrap(Wrap { trim: true })
            .style(Style::default().fg(palette.yellow).bg(palette.base)),
        chunks[2],
    );

    draw_track_list(
        frame,
        chunks[3],
        &format!("IMPORTED ({})", app.import_results.len()),
        &app.import_results,
        app.import_selected,
        !app.import_editing,
        app.now_playing.as_ref().map(|t| t.video_id.as_str()),
        &palette,
    );
}

fn draw_player_bar(frame: &mut Frame, area: Rect, app: &AppState) {
    let palette = app.palette;
    let block = panel_block("NOW PLAYING", palette.mauve, &palette);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }

    let cover_width = inner.width.min(18);
    let chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Length(cover_width), Constraint::Min(10)])
        .split(inner);

    // Cover art area (half-block pixel art).
    let cover_area = chunks[0];
    let art: Option<CoverArt> = if let Some(cover) = &app.cover {
        Some((**cover).clone())
    } else if app.now_playing.is_some() {
        Some(CoverArt::placeholder(
            cover_area.width.saturating_sub(2).max(4),
            cover_area.height.max(2),
            palette.mauve,
            palette.surface,
        ))
    } else {
        None
    };
    if let Some(art) = art {
        let art_area = Rect {
            x: cover_area.x,
            y: cover_area.y,
            width: cover_area.width.saturating_sub(2),
            height: cover_area.height,
        };
        frame.render_widget(&art, art_area);
    } else {
        frame.render_widget(
            Paragraph::new("♪")
                .alignment(Alignment::Center)
                .style(Style::default().fg(palette.muted).bg(palette.base)),
            cover_area,
        );
    }

    let info = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(1),
        ])
        .split(chunks[1]);

    let (title, artist) = match &app.now_playing {
        Some(t) => (t.title.clone(), t.artist.clone()),
        None => ("Nothing playing".into(), "—".into()),
    };

    frame.render_widget(
        Paragraph::new(Span::styled(
            format!("♪ {}", title),
            Style::default().fg(palette.mauve).add_modifier(Modifier::BOLD),
        ))
        .style(Style::default().bg(palette.base)),
        info[0],
    );
    frame.render_widget(
        Paragraph::new(artist).style(Style::default().fg(palette.blue).bg(palette.base)),
        info[1],
    );

    // Pixel progress bar.
    let duration = app.duration.max(0.0);
    let pos = app.position.clamp(0.0, duration.max(0.0));
    let ratio = if duration > 0.0 { (pos / duration).clamp(0.0, 1.0) } else { 0.0 };
    let time_label = format!("{} / {}", format_time(app.position), format_time(duration));
    let bar_width = info[2].width.saturating_sub(time_label.chars().count() as u16 + 3).max(4) as usize;
    let filled = ((ratio * bar_width as f64).round() as usize).min(bar_width);
    let bar = format!("{}{}", "█".repeat(filled), "░".repeat(bar_width - filled));
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(bar, Style::default().fg(palette.mauve)),
            Span::raw(" "),
            Span::styled(time_label, Style::default().fg(palette.text)),
        ]))
        .style(Style::default().bg(palette.base)),
        info[2],
    );

    let state = if app.playing {
        if app.paused { "⏸ PAUSED" } else { "▶ PLAYING" }
    } else if app.now_playing.is_some() {
        "… BUFFERING"
    } else {
        "■ STOPPED"
    };
    let badge_style = match app.cache_badge {
        CacheBadge::Cached => Style::default().fg(palette.green),
        CacheBadge::Stream => Style::default().fg(palette.yellow),
        CacheBadge::None => Style::default().fg(palette.muted),
    };
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(state, Style::default().fg(palette.green)),
            Span::raw("   "),
            Span::styled(app.cache_badge.label(), badge_style.add_modifier(Modifier::BOLD)),
            Span::raw("   "),
            Span::styled(format!("VOL {}%", app.volume), Style::default().fg(palette.blue)),
        ]))
        .style(Style::default().bg(palette.base)),
        info[3],
    );

    frame.render_widget(
        Paragraph::new(truncate(&app.status, info[4].width as usize))
            .style(Style::default().fg(palette.muted).bg(palette.base)),
        info[4],
    );
}

fn draw_footer(frame: &mut Frame, area: Rect, app: &AppState, palette: Palette) {
    let hints = match app.tab {
        Tab::Library => "1-5/Tab tabs  h/l focus  j/k move  Enter play  a queue  d remove  r reload  Space pause  ←/→ seek  +/- vol  q quit",
        Tab::Search => "1-5/Tab tabs  i edit  Enter search/play  a queue  j/k move  Space pause  +/- vol  q quit",
        Tab::Lyrics => "1-5/Tab tabs  j/k scroll  c center  r refetch  Space pause  ←/→ seek  q quit",
        Tab::Import => "1-5/Tab tabs  m mode  i edit  Enter import/play  a queue  j/k move  q quit",
        Tab::Settings => "1-5/Tab tabs  j/k move  Enter edit/toggle  Esc cancel  q quit",
    };
    frame.render_widget(
        Paragraph::new(Span::styled(
            truncate(hints, area.width as usize),
            Style::default().fg(palette.muted).bg(palette.base),
        )),
        area,
    );
}
