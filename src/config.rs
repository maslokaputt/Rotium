use anyhow::{Context, Result};
use directories::{BaseDirs, ProjectDirs};
use ratatui::style::Color;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const APP_QUALIFIER: &str = "xyz";
pub const APP_ORGANIZATION: &str = "maslodev";
pub const APP_NAME: &str = "rotium";

/// Resolve the mpv IPC socket path dynamically, always scoped to the current
/// user (runtime dir) or the current process (temp dir fallback).
pub fn runtime_socket_path() -> PathBuf {
    BaseDirs::new()
        .and_then(|d| d.runtime_dir().map(|p| p.join("rotium-mpv.sock")))
        .unwrap_or_else(|| {
            std::env::temp_dir().join(format!("rotium-{}-mpv.sock", std::process::id()))
        })
}

#[derive(Debug, Clone)]
pub struct AppPaths {
    pub config_file: PathBuf,
    pub data_dir: PathBuf,
    pub db_file: PathBuf,
    pub cache_dir: PathBuf,
    pub audio_dir: PathBuf,
    pub covers_dir: PathBuf,
    pub runtime_socket: PathBuf,
}

impl AppPaths {
    pub fn new() -> Result<Self> {
        let project = ProjectDirs::from(APP_QUALIFIER, APP_ORGANIZATION, APP_NAME)
            .context("could not resolve XDG project directories")?;
        let config_dir = project.config_dir().to_path_buf();
        let data_dir = project.data_dir().to_path_buf();
        let cache_dir = project.cache_dir().to_path_buf();
        let audio_dir = cache_dir.join("audio");
        let covers_dir = cache_dir.join("covers");
        let config_file = config_dir.join("config.toml");
        let db_file = data_dir.join("rotium.db");
        let runtime_socket = runtime_socket_path();

        for dir in [&config_dir, &data_dir, &cache_dir, &audio_dir, &covers_dir] {
            fs::create_dir_all(dir)
                .with_context(|| format!("failed to create directory {}", dir.display()))?;
        }
        if let Some(parent) = runtime_socket.parent() {
            let _ = fs::create_dir_all(parent);
        }

        Ok(Self {
            config_file,
            data_dir,
            db_file,
            cache_dir,
            audio_dir,
            covers_dir,
            runtime_socket,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeConfig {
    pub base: String,
    pub mauve: String,
    pub blue: String,
    pub text: String,
    pub surface: String,
    pub red: String,
    pub green: String,
    pub yellow: String,
}

impl Default for ThemeConfig {
    fn default() -> Self {
        Self {
            base: "#1e1e2e".into(),
            mauve: "#cba6f7".into(),
            blue: "#89b4fa".into(),
            text: "#cdd6f4".into(),
            surface: "#313244".into(),
            red: "#f38ba8".into(),
            green: "#a6e3a1".into(),
            yellow: "#f9e2af".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LastFmConfig {
    pub api_key: String,
    pub api_secret: String,
    pub session_key: String,
}

impl Default for LastFmConfig {
    fn default() -> Self {
        Self {
            api_key: String::new(),
            api_secret: String::new(),
            session_key: String::new(),
        }
    }
}

impl LastFmConfig {
    pub fn is_configured(&self) -> bool {
        !self.api_key.trim().is_empty()
            && !self.api_secret.trim().is_empty()
            && !self.session_key.trim().is_empty()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub volume: u8,
    pub download_on_play: bool,
    pub mpv_path: String,
    pub yt_dlp_path: String,
    pub scrobble_enabled: bool,
    pub kitty_theme_sync: bool,
    pub theme: ThemeConfig,
    pub lastfm: LastFmConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            volume: 70,
            download_on_play: true,
            mpv_path: "mpv".into(),
            yt_dlp_path: "yt-dlp".into(),
            scrobble_enabled: true,
            kitty_theme_sync: true,
            theme: ThemeConfig::default(),
            lastfm: LastFmConfig::default(),
        }
    }
}

impl Config {
    pub fn load(path: &Path) -> Self {
        match fs::read_to_string(path) {
            Ok(content) => match toml::from_str::<Config>(&content) {
                Ok(cfg) => cfg.sanitize(),
                Err(_) => Config::default(),
            },
            Err(_) => Config::default(),
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("failed to create {}", parent.display()))?;
        }
        let content = toml::to_string_pretty(self).context("failed to serialize config")?;
        fs::write(path, content)
            .with_context(|| format!("failed to write {}", path.display()))?;
        Ok(())
    }

    pub fn sanitize(mut self) -> Self {
        self.volume = self.volume.min(130);
        if self.mpv_path.trim().is_empty() {
            self.mpv_path = "mpv".into();
        }
        if self.yt_dlp_path.trim().is_empty() {
            self.yt_dlp_path = "yt-dlp".into();
        }
        self
    }
}

pub fn parse_hex_color(hex: &str, fallback: Color) -> Color {
    let s = hex.trim().trim_start_matches('#');
    if s.len() != 6 {
        return fallback;
    }
    let Ok(rgb) = u32::from_str_radix(s, 16) else {
        return fallback;
    };
    let r = ((rgb >> 16) & 0xff) as u8;
    let g = ((rgb >> 8) & 0xff) as u8;
    let b = (rgb & 0xff) as u8;
    Color::Rgb(r, g, b)
}

#[derive(Debug, Clone, Default)]
pub struct KittyTheme {
    pub foreground: Option<String>,
    pub background: Option<String>,
    pub selection_background: Option<String>,
    pub colors: [Option<String>; 16],
    pub transparent: bool,
}

impl KittyTheme {
    pub fn load() -> Option<Self> {
        let path = kitty_config_path()?;
        let mut theme = KittyTheme::default();
        theme.parse_file(&path, 0);
        Some(theme)
    }

    fn parse_file(&mut self, path: &Path, depth: usize) {
        if depth > 8 {
            return;
        }
        let Ok(content) = fs::read_to_string(path) else {
            return;
        };
        for raw in content.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut parts = line.splitn(2, char::is_whitespace);
            let Some(key) = parts.next() else { continue };
            let value = parts.next().map(str::trim).unwrap_or("");
            if value.is_empty() {
                continue;
            }
            if key == "include" {
                for include_path in expand_include(path.parent(), value) {
                    self.parse_file(&include_path, depth + 1);
                }
                continue;
            }
            match key {
                "foreground" => self.foreground = Some(value.to_string()),
                "background" => {
                    let lower = value.to_ascii_lowercase();
                    if lower == "transparent" || lower == "none" {
                        self.transparent = true;
                    } else {
                        self.background = Some(value.to_string());
                    }
                }
                "selection_background" => self.selection_background = Some(value.to_string()),
                "background_opacity" => {
                    if let Ok(opacity) = value.parse::<f32>() {
                        if opacity < 0.999 {
                            self.transparent = true;
                        }
                    }
                }
                "transparent" | "transparent_background" => {
                    let lower = value.to_ascii_lowercase();
                    if matches!(lower.as_str(), "yes" | "true" | "1" | "on") {
                        self.transparent = true;
                    }
                }
                _ => {
                    if let Some(idx_str) = key.strip_prefix("color") {
                        if let Ok(idx) = idx_str.parse::<usize>() {
                            if idx < 16 {
                                self.colors[idx] = Some(value.to_string());
                            }
                        }
                    }
                }
            }
        }
    }
}

fn kitty_config_path() -> Option<PathBuf> {
    if let Ok(dir) = std::env::var("KITTY_CONFIG_DIRECTORY") {
        let p = PathBuf::from(dir).join("kitty.conf");
        if p.is_file() {
            return Some(p);
        }
    }
    let base = BaseDirs::new()?;
    let p = base.config_dir().join("kitty").join("kitty.conf");
    if p.is_file() { Some(p) } else { None }
}

fn wildcard_match(pattern: &str, text: &str) -> bool {
    let (mut p, mut t) = (pattern.chars().peekable(), text.chars().peekable());
    let mut star: Option<(std::iter::Peekable<std::str::Chars<'_>>, std::iter::Peekable<std::str::Chars<'_>>)> = None;
    loop {
        match (p.peek(), t.peek()) {
            (Some('*'), Some(_)) => {
                p.next();
                star = Some((p.clone(), t.clone()));
            }
            (Some('?'), Some(_)) => {
                p.next();
                t.next();
            }
            (Some(pc), Some(tc)) if pc == tc => {
                p.next();
                t.next();
            }
            (None, None) => return true,
            _ => {
                if let Some((sp, st)) = star.take() {
                    p = sp;
                    t = st;
                    t.next();
                    star = Some((p.clone(), t.clone()));
                } else {
                    return false;
                }
            }
        }
    }
}

fn expand_include(base_dir: Option<&Path>, value: &str) -> Vec<PathBuf> {
    let raw = value.trim().trim_matches('"').trim_matches('\'');
    let expanded = if let Some(rest) = raw.strip_prefix("~/") {
        std::env::var_os("HOME")
            .map(|home| PathBuf::from(home).join(rest))
            .unwrap_or_else(|| PathBuf::from(raw))
    } else {
        PathBuf::from(raw)
    };
    let full = if expanded.is_absolute() {
        expanded
    } else if let Some(dir) = base_dir {
        dir.join(expanded)
    } else {
        expanded
    };
    let file_name = full
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_string();
    if full.to_string_lossy().contains('*') || full.to_string_lossy().contains('?') {
        let mut out = Vec::new();
        if let Some(dir) = full.parent() {
            if let Ok(entries) = fs::read_dir(dir) {
                for entry in entries.flatten() {
                    let name = entry.file_name();
                    let name = name.to_string_lossy();
                    if wildcard_match(&file_name, &name) {
                        out.push(entry.path());
                    }
                }
            }
        }
        out.sort();
        out
    } else if full.is_file() {
        vec![full]
    } else {
        Vec::new()
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub base: Color,
    pub mauve: Color,
    pub blue: Color,
    pub text: Color,
    pub surface: Color,
    pub red: Color,
    pub green: Color,
    pub yellow: Color,
    pub muted: Color,
    pub transparent: bool,
}

impl Palette {
    pub fn from_config(theme: &ThemeConfig) -> Self {
        let base = parse_hex_color(&theme.base, Color::Rgb(0x1e, 0x1e, 0x2e));
        Self {
            base,
            mauve: parse_hex_color(&theme.mauve, Color::Rgb(0xcb, 0xa6, 0xf7)),
            blue: parse_hex_color(&theme.blue, Color::Rgb(0x89, 0xb4, 0xfa)),
            text: parse_hex_color(&theme.text, Color::Rgb(0xcd, 0xd6, 0xf4)),
            surface: parse_hex_color(&theme.surface, Color::Rgb(0x31, 0x32, 0x44)),
            red: parse_hex_color(&theme.red, Color::Rgb(0xf3, 0x8b, 0xa8)),
            green: parse_hex_color(&theme.green, Color::Rgb(0xa6, 0xe3, 0xa1)),
            yellow: parse_hex_color(&theme.yellow, Color::Rgb(0xf9, 0xe2, 0xaf)),
            muted: Color::Rgb(0x6c, 0x70, 0x86),
            transparent: false,
        }
    }

    /// Resolve the active palette, optionally syncing colors and background
    /// transparency from the user's Kitty configuration.
    pub fn resolve(config: &Config) -> Self {
        let mut palette = Self::from_config(&config.theme);
        if !config.kitty_theme_sync {
            return palette;
        }
        let Some(kitty) = KittyTheme::load() else {
            return palette;
        };

        if let Some(bg) = kitty.background.as_deref() {
            palette.base = parse_hex_color(bg, palette.base);
        }
        if let Some(fg) = kitty.foreground.as_deref() {
            palette.text = parse_hex_color(fg, palette.text);
        }
        if let Some(c) = kitty.colors[5].as_deref() {
            palette.mauve = parse_hex_color(c, palette.mauve);
        }
        if let Some(c) = kitty.colors[4].as_deref() {
            palette.blue = parse_hex_color(c, palette.blue);
        }
        if let Some(c) = kitty.colors[1].as_deref() {
            palette.red = parse_hex_color(c, palette.red);
        }
        if let Some(c) = kitty.colors[2].as_deref() {
            palette.green = parse_hex_color(c, palette.green);
        }
        if let Some(c) = kitty.colors[3].as_deref() {
            palette.yellow = parse_hex_color(c, palette.yellow);
        }
        if let Some(c) = kitty.colors[8].as_deref() {
            palette.muted = parse_hex_color(c, palette.muted);
        }
        if let Some(c) = kitty.selection_background.as_deref().or(kitty.colors[0].as_deref()) {
            palette.surface = parse_hex_color(c, palette.surface);
        }
        if kitty.transparent {
            palette.base = Color::Reset;
            palette.transparent = true;
        }
        palette
    }
}
