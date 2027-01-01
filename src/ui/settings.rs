use crate::config::{Config, Palette};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};

pub const FIELD_COUNT: usize = 13;

pub const FIELD_NAMES: [&str; FIELD_COUNT] = [
    "Volume",
    "Download on play",
    "Scrobble enabled",
    "mpv path",
    "yt-dlp path",
    "Last.fm API key",
    "Last.fm API secret",
    "Last.fm session key",
    "Theme base",
    "Theme mauve",
    "Theme blue",
    "Theme text",
    "Sync Kitty theme",
];

#[derive(Debug, Clone)]
pub struct SettingsEditor {
    pub selected: usize,
    pub editing: bool,
    pub input: String,
    pub message: Option<String>,
}

impl Default for SettingsEditor {
    fn default() -> Self {
        Self::new()
    }
}

impl SettingsEditor {
    pub fn new() -> Self {
        Self {
            selected: 0,
            editing: false,
            input: String::new(),
            message: None,
        }
    }

    pub fn next(&mut self) {
        self.selected = (self.selected + 1) % FIELD_COUNT;
    }

    pub fn prev(&mut self) {
        self.selected = (self.selected + FIELD_COUNT - 1) % FIELD_COUNT;
    }

    pub fn is_bool(idx: usize) -> bool {
        matches!(idx, 1 | 2 | 12)
    }

    pub fn raw_value(config: &Config, idx: usize) -> String {
        match idx {
            0 => config.volume.to_string(),
            1 => config.download_on_play.to_string(),
            2 => config.scrobble_enabled.to_string(),
            3 => config.mpv_path.clone(),
            4 => config.yt_dlp_path.clone(),
            5 => config.lastfm.api_key.clone(),
            6 => config.lastfm.api_secret.clone(),
            7 => config.lastfm.session_key.clone(),
            8 => config.theme.base.clone(),
            9 => config.theme.mauve.clone(),
            10 => config.theme.blue.clone(),
            11 => config.theme.text.clone(),
            12 => config.kitty_theme_sync.to_string(),
            _ => String::new(),
        }
    }

    pub fn display_value(config: &Config, idx: usize) -> String {
        match idx {
            0 => format!("{}%", config.volume),
            1 => if config.download_on_play { "ON".into() } else { "OFF".into() },
            2 => if config.scrobble_enabled { "ON".into() } else { "OFF".into() },
            12 => if config.kitty_theme_sync { "ON".into() } else { "OFF".into() },
            6 | 7 => {
                let v = Self::raw_value(config, idx);
                if v.is_empty() {
                    "(not set)".into()
                } else {
                    "•".repeat(v.chars().count().min(24))
                }
            }
            _ => {
                let v = Self::raw_value(config, idx);
                if v.is_empty() { "(not set)".into() } else { v }
            }
        }
    }

    pub fn toggle_bool(config: &mut Config, idx: usize) {
        match idx {
            1 => config.download_on_play = !config.download_on_play,
            2 => config.scrobble_enabled = !config.scrobble_enabled,
            12 => config.kitty_theme_sync = !config.kitty_theme_sync,
            _ => {}
        }
    }

    pub fn apply_value(config: &mut Config, idx: usize, value: &str) -> Result<(), String> {
        let v = value.trim();
        match idx {
            0 => {
                let volume: u8 = v.parse().map_err(|_| "volume must be a number 0-130".to_string())?;
                config.volume = volume.min(130);
            }
            1 => {
                config.download_on_play = matches!(v.to_ascii_lowercase().as_str(), "on" | "true" | "1" | "yes");
            }
            2 => {
                config.scrobble_enabled = matches!(v.to_ascii_lowercase().as_str(), "on" | "true" | "1" | "yes");
            }
            3 => {
                if v.is_empty() {
                    return Err("mpv path cannot be empty".into());
                }
                config.mpv_path = v.to_string();
            }
            4 => {
                if v.is_empty() {
                    return Err("yt-dlp path cannot be empty".into());
                }
                config.yt_dlp_path = v.to_string();
            }
            5 => config.lastfm.api_key = v.to_string(),
            6 => config.lastfm.api_secret = v.to_string(),
            7 => config.lastfm.session_key = v.to_string(),
            8 => config.theme.base = v.to_string(),
            9 => config.theme.mauve = v.to_string(),
            10 => config.theme.blue = v.to_string(),
            11 => config.theme.text = v.to_string(),
            12 => {
                config.kitty_theme_sync = matches!(
                    v.to_ascii_lowercase().as_str(),
                    "on" | "true" | "1" | "yes"
                );
            }
            _ => {}
        }
        Ok(())
    }
}

pub fn draw_settings(
    frame: &mut Frame,
    area: Rect,
    config: &Config,
    editor: &SettingsEditor,
    palette: &Palette,
) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(palette.blue))
        .title(" ◈ SETTINGS — config.toml ")
        .title_style(Style::default().fg(palette.blue).add_modifier(Modifier::BOLD))
        .style(Style::default().bg(palette.base).fg(palette.text));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }

    let mut lines: Vec<Line> = Vec::new();
    for idx in 0..FIELD_COUNT {
        let selected = idx == editor.selected;
        let marker = if selected { "▸ " } else { "  " };
        let label_style = if selected {
            Style::default().fg(palette.mauve).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(palette.text)
        };
        let value_text = if selected && editor.editing {
            format!("{}█", editor.input)
        } else {
            SettingsEditor::display_value(config, idx)
        };
        let value_style = if selected && editor.editing {
            Style::default().fg(palette.yellow).add_modifier(Modifier::BOLD)
        } else if selected {
            Style::default().fg(palette.blue)
        } else {
            Style::default().fg(palette.muted)
        };
        lines.push(Line::from(vec![
            Span::styled(format!("{marker}{:<20}", FIELD_NAMES[idx]), label_style),
            Span::styled(value_text, value_style),
        ]));
    }

    let visible = inner.height as usize;
    let start = editor.selected.saturating_sub(visible.saturating_sub(1));
    let visible_lines: Vec<Line> = lines.into_iter().skip(start).take(visible).collect();
    frame.render_widget(
        Paragraph::new(visible_lines).style(Style::default().bg(palette.base)),
        Rect {
            x: inner.x + 1,
            width: inner.width.saturating_sub(2),
            ..inner
        },
    );

    if let Some(msg) = &editor.message {
        if inner.height > 1 {
            let status_line = Line::from(Span::styled(
                msg.clone(),
                Style::default().fg(palette.green),
            ));
            frame.render_widget(
                Paragraph::new(status_line),
                Rect::new(inner.x + 1, inner.y + inner.height - 1, inner.width.saturating_sub(2), 1),
            );
        }
    }
}
