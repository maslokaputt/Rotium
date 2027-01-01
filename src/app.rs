use crate::config::{AppPaths, Config, Palette};
use crate::db::{Db, Track};
use crate::integrations::lyrics::{LyricLine, parse_lrc};
use crate::integrations::{lastfm, lyrics as lyrics_integration, spotify, youtube};
use crate::player::cache::{CacheEvent, CacheManager};
use crate::player::mpv::{Mpv, MpvEvent};
use crate::ui::cover::CoverArt;
use crate::ui::settings::SettingsEditor;
use anyhow::Result;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use tokio::sync::mpsc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Library,
    Search,
    Lyrics,
    Import,
    Settings,
}

impl Tab {
    pub fn title(self) -> &'static str {
        match self {
            Tab::Library => "[1] Library/Queue",
            Tab::Search => "[2] Search",
            Tab::Lyrics => "[3] Lyrics",
            Tab::Import => "[4] Import",
            Tab::Settings => "[5] Settings",
        }
    }

    pub fn index(self) -> usize {
        match self {
            Tab::Library => 0,
            Tab::Search => 1,
            Tab::Lyrics => 2,
            Tab::Import => 3,
            Tab::Settings => 4,
        }
    }

    pub fn from_index(i: usize) -> Self {
        match i % 5 {
            0 => Tab::Library,
            1 => Tab::Search,
            2 => Tab::Lyrics,
            3 => Tab::Import,
            _ => Tab::Settings,
        }
    }

    pub fn next(self) -> Self {
        Tab::from_index(self.index() + 1)
    }

    pub fn prev(self) -> Self {
        Tab::from_index(self.index() + 4)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheBadge {
    None,
    Cached,
    Stream,
}

impl CacheBadge {
    pub fn label(self) -> &'static str {
        match self {
            CacheBadge::None => "[------]",
            CacheBadge::Cached => "[CACHED]",
            CacheBadge::Stream => "[STREAM]",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportMode {
    YouTube,
    Spotify,
    Csv,
}

impl ImportMode {
    pub fn label(self) -> &'static str {
        match self {
            ImportMode::YouTube => "YouTube playlist URL",
            ImportMode::Spotify => "Spotify playlist URL",
            ImportMode::Csv => "CSV file path",
        }
    }

    pub fn next(self) -> Self {
        match self {
            ImportMode::YouTube => ImportMode::Spotify,
            ImportMode::Spotify => ImportMode::Csv,
            ImportMode::Csv => ImportMode::YouTube,
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            ImportMode::YouTube => "https://www.youtube.com/playlist?list=...",
            ImportMode::Spotify => "https://open.spotify.com/playlist/...",
            ImportMode::Csv => "/path/to/playlist.csv",
        }
    }
}

#[derive(Debug, thiserror::Error)]
enum PlaybackError {
    #[error("mpv is not running")]
    MpvUnavailable,
    #[error("mpv error: {0}")]
    Mpv(String),
}

#[derive(Debug, Clone)]
pub enum AppEvent {
    SearchResults(std::result::Result<Vec<Track>, String>),
    PlaylistReady {
        name: String,
        tracks: Vec<Track>,
    },
    ImportReady {
        name: String,
        tracks: Vec<Track>,
    },
    ImportFailed(String),
    ImportProgress(String),
    LyricsLoaded {
        video_id: String,
        synced_lrc: Option<String>,
        plain_lyrics: Option<String>,
    },
    LyricsFailed {
        video_id: String,
        error: String,
    },
    StreamResolved {
        video_id: String,
        url: std::result::Result<String, String>,
    },
    DownloadFinished {
        video_id: String,
        path: String,
    },
    DownloadFailed {
        video_id: String,
        error: String,
    },
    CoverLoaded {
        video_id: String,
        art: CoverArt,
    },
    PlaybackTick {
        position: Option<f64>,
        duration: Option<f64>,
    },
    Mpv(MpvEvent),
    Status(String),
}

pub struct AppState {
    pub should_quit: bool,
    pub tab: Tab,
    pub config: Config,
    pub paths: AppPaths,
    pub palette: Palette,
    pub db: Db,
    pub mpv: Option<Mpv>,
    pub cache: CacheManager,
    pub http: reqwest::Client,
    pub tx: mpsc::UnboundedSender<AppEvent>,

    // Library / queue
    pub queue: Vec<Track>,
    pub queue_index: Option<usize>,
    pub queue_selected: usize,
    pub library_focus_queue: bool,
    pub library: Vec<Track>,
    pub library_selected: usize,
    pub history: Vec<Track>,

    // Search
    pub search_input: String,
    pub search_editing: bool,
    pub search_results: Vec<Track>,
    pub search_selected: usize,
    pub search_busy: bool,

    // Lyrics
    pub lyrics: Vec<LyricLine>,
    pub lyrics_plain: Option<String>,
    pub lyrics_video_id: Option<String>,
    pub lyrics_busy: bool,
    pub lyrics_scroll: i32,

    // Import
    pub import_mode: ImportMode,
    pub import_input: String,
    pub import_editing: bool,
    pub import_status: String,
    pub import_results: Vec<Track>,
    pub import_selected: usize,
    pub import_busy: bool,

    // Settings
    pub settings: SettingsEditor,

    // Playback
    pub status: String,
    pub now_playing: Option<Track>,
    pub playing: bool,
    pub paused: bool,
    pub position: f64,
    pub duration: f64,
    pub volume: u8,
    pub cache_badge: CacheBadge,
    pub cover: Option<Arc<CoverArt>>,
    pub cover_cache: HashMap<String, Arc<CoverArt>>,
    pub cover_video_id: Option<String>,
    pub lastfm_scrobbled: bool,
    pub poll_inflight: bool,
    pub pending_downloads: HashSet<String>,
    pub pending_play: Option<String>,
}

impl AppState {
    pub fn new(
        paths: AppPaths,
        config: Config,
        db: Db,
        mpv: Option<Mpv>,
        cache: CacheManager,
        tx: mpsc::UnboundedSender<AppEvent>,
        http: reqwest::Client,
    ) -> Self {
        let library = db.list_tracks().unwrap_or_default();
        let history = db.recent_history(50).unwrap_or_default();
        let palette = Palette::resolve(&config);
        let volume = config.volume;
        let mpv_available = mpv.is_some();

        // Forward cache worker events into the app event loop.
        let mut cache_events = cache.subscribe();
        let cache_tx = tx.clone();
        tokio::spawn(async move {
            loop {
                match cache_events.recv().await {
                    Ok(CacheEvent::Started { video_id }) => {
                        let _ = cache_tx.send(AppEvent::Status(format!(
                            "Downloading {video_id}..."
                        )));
                    }
                    Ok(CacheEvent::Finished { video_id, path }) => {
                        let _ = cache_tx.send(AppEvent::DownloadFinished { video_id, path });
                    }
                    Ok(CacheEvent::Failed { video_id, error }) => {
                        let _ = cache_tx.send(AppEvent::DownloadFailed { video_id, error });
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                }
            }
        });

        Self {
            should_quit: false,
            tab: Tab::Library,
            config,
            paths,
            palette,
            db,
            mpv,
            cache,
            http,
            tx,
            queue: Vec::new(),
            queue_index: None,
            queue_selected: 0,
            library_focus_queue: false,
            library,
            library_selected: 0,
            history,
            search_input: String::new(),
            search_editing: false,
            search_results: Vec::new(),
            search_selected: 0,
            search_busy: false,
            lyrics: Vec::new(),
            lyrics_plain: None,
            lyrics_video_id: None,
            lyrics_busy: false,
            lyrics_scroll: 0,
            import_mode: ImportMode::YouTube,
            import_input: String::new(),
            import_editing: false,
            import_status: "Enter a playlist URL or CSV path.".into(),
            import_results: Vec::new(),
            import_selected: 0,
            import_busy: false,
            settings: SettingsEditor::new(),
            status: if mpv_available {
                "Ready — mpv connected".into()
            } else {
                "mpv unavailable; playback disabled".into()
            },
            now_playing: None,
            playing: false,
            paused: false,
            position: 0.0,
            duration: 0.0,
            volume,
            cache_badge: CacheBadge::None,
            cover: None,
            cover_cache: HashMap::new(),
            cover_video_id: None,
            lastfm_scrobbled: false,
            poll_inflight: false,
            pending_downloads: HashSet::new(),
            pending_play: None,
        }
    }

    pub fn spawn_mpv_listener(&self) {
        let Some(mpv) = &self.mpv else { return };
        let mut events = mpv.client().subscribe();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            loop {
                match events.recv().await {
                    Ok(event) => {
                        if tx.send(AppEvent::Mpv(event)).is_err() {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                }
            }
        });
    }

    async fn reload_library(&mut self) {
        let db = self.db.clone();
        if let Ok(tracks) = tokio::task::spawn_blocking(move || db.list_tracks()).await {
            if let Ok(tracks) = tracks {
                self.library = tracks;
                if self.library_selected >= self.library.len() {
                    self.library_selected = self.library.len().saturating_sub(1);
                }
            }
        }
    }

    async fn toggle_pause(&mut self) {
        let Some(mpv) = self.mpv.clone() else { return };
        let new_paused = !self.paused;
        if mpv.set_pause(new_paused).await.is_ok() {
            self.paused = new_paused;
        }
    }

    async fn adjust_volume(&mut self, delta: i16) {
        let new_volume = (self.volume as i16 + delta).clamp(0, 130) as u8;
        self.volume = new_volume;
        if let Some(mpv) = self.mpv.clone() {
            let _ = mpv.set_volume(new_volume).await;
        }
    }

    async fn seek(&mut self, delta: f64) {
        if let Some(mpv) = self.mpv.clone() {
            let _ = mpv.seek_relative(delta).await;
        }
    }

    async fn handle_text_input(&mut self, key: KeyEvent, input: &mut String) -> bool {
        match key.code {
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                input.push(c);
                true
            }
            KeyCode::Backspace => {
                input.pop();
                true
            }
            _ => false,
        }
    }

    pub async fn handle_key(&mut self, key: KeyEvent) {
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.should_quit = true;
            return;
        }

        // --- Active text editing contexts ---
        if self.tab == Tab::Search && self.search_editing {
            match key.code {
                KeyCode::Enter => {
                    self.search_editing = false;
                    self.spawn_search();
                }
                KeyCode::Esc => self.search_editing = false,
                _ => {
                    let mut input = std::mem::take(&mut self.search_input);
                    self.handle_text_input(key, &mut input).await;
                    self.search_input = input;
                }
            }
            return;
        }

        if self.tab == Tab::Import && self.import_editing {
            match key.code {
                KeyCode::Enter => {
                    self.import_editing = false;
                    self.spawn_import();
                }
                KeyCode::Esc => self.import_editing = false,
                _ => {
                    let mut input = std::mem::take(&mut self.import_input);
                    self.handle_text_input(key, &mut input).await;
                    self.import_input = input;
                }
            }
            return;
        }

        if self.tab == Tab::Settings && self.settings.editing {
            match key.code {
                KeyCode::Enter => {
                    let idx = self.settings.selected;
                    let value = self.settings.input.clone();
                    match SettingsEditor::apply_value(&mut self.config, idx, &value) {
                        Ok(()) => {
                            self.settings.editing = false;
                            self.after_config_changed().await;
                        }
                        Err(e) => {
                            self.settings.message = Some(e);
                        }
                    }
                }
                KeyCode::Esc => {
                    self.settings.editing = false;
                }
                _ => {
                    let mut input = std::mem::take(&mut self.settings.input);
                    self.handle_text_input(key, &mut input).await;
                    self.settings.input = input;
                }
            }
            return;
        }

        // --- Global keys (not editing) ---
        match key.code {
            KeyCode::Char('q') => {
                self.should_quit = true;
                return;
            }
            KeyCode::Tab => {
                self.tab = self.tab.next();
                return;
            }
            KeyCode::BackTab => {
                self.tab = self.tab.prev();
                return;
            }
            KeyCode::Char(c @ '1'..='5') => {
                self.tab = Tab::from_index((c as usize) - ('1' as usize));
                return;
            }
            KeyCode::Char(' ') => {
                self.toggle_pause().await;
                return;
            }
            KeyCode::Char('+') | KeyCode::Char('=') => {
                self.adjust_volume(5).await;
                return;
            }
            KeyCode::Char('-') => {
                self.adjust_volume(-5).await;
                return;
            }
            KeyCode::Left => {
                self.seek(-5.0).await;
                return;
            }
            KeyCode::Right => {
                self.seek(5.0).await;
                return;
            }
            _ => {}
        }

        match self.tab {
            Tab::Library => self.handle_library_key(key).await,
            Tab::Search => self.handle_search_key(key).await,
            Tab::Lyrics => self.handle_lyrics_key(key).await,
            Tab::Import => self.handle_import_key(key).await,
            Tab::Settings => self.handle_settings_key(key).await,
        }
    }

    async fn handle_library_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('h') => self.library_focus_queue = true,
            KeyCode::Char('l') => self.library_focus_queue = false,
            KeyCode::Char('j') | KeyCode::Down => {
                if self.library_focus_queue {
                    if !self.queue.is_empty() {
                        self.queue_selected = (self.queue_selected + 1).min(self.queue.len() - 1);
                    }
                } else if !self.library.is_empty() {
                    self.library_selected = (self.library_selected + 1).min(self.library.len() - 1);
                }
            }
            KeyCode::Char('k') | KeyCode::Up => {
                if self.library_focus_queue {
                    self.queue_selected = self.queue_selected.saturating_sub(1);
                } else {
                    self.library_selected = self.library_selected.saturating_sub(1);
                }
            }
            KeyCode::Enter => {
                if self.library_focus_queue {
                    if let Some(track) = self.queue.get(self.queue_selected).cloned() {
                        self.queue_index = Some(self.queue_selected);
                        self.play_track(track).await;
                    }
                } else if let Some(track) = self.library.get(self.library_selected).cloned() {
                    self.queue = self.library.clone();
                    self.queue_index = Some(self.library_selected);
                    self.queue_selected = self.library_selected;
                    self.play_track(track).await;
                }
            }
            KeyCode::Char('a') => {
                if let Some(track) = self.library.get(self.library_selected).cloned() {
                    self.queue.push(track);
                    self.status = format!("Added to queue ({} tracks)", self.queue.len());
                }
            }
            KeyCode::Char('d') => {
                if self.library_focus_queue && self.queue_selected < self.queue.len() {
                    self.queue.remove(self.queue_selected);
                    if self.queue_selected >= self.queue.len() && !self.queue.is_empty() {
                        self.queue_selected = self.queue.len() - 1;
                    }
                    if self.queue.is_empty() {
                        self.queue_selected = 0;
                    }
                }
            }
            KeyCode::Char('r') => {
                self.reload_library().await;
                self.status = format!("Library reloaded ({} tracks)", self.library.len());
            }
            _ => {}
        }
    }

    fn spawn_search(&mut self) {
        let query = self.search_input.trim().to_string();
        if query.is_empty() {
            return;
        }
        self.search_busy = true;
        self.status = format!("Searching YouTube for \"{query}\"...");
        let yt_dlp = self.config.yt_dlp_path.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = youtube::search(&yt_dlp, &query, 15)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(AppEvent::SearchResults(result));
        });
    }

    async fn handle_search_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('i') | KeyCode::Char('e') | KeyCode::Char('/') => {
                self.search_editing = true;
            }
            KeyCode::Char('j') | KeyCode::Down => {
                if !self.search_results.is_empty() {
                    self.search_selected =
                        (self.search_selected + 1).min(self.search_results.len() - 1);
                }
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.search_selected = self.search_selected.saturating_sub(1);
            }
            KeyCode::Enter => {
                if let Some(track) = self.search_results.get(self.search_selected).cloned() {
                    self.enqueue_search_track(track, true).await;
                }
            }
            KeyCode::Char('a') => {
                if let Some(track) = self.search_results.get(self.search_selected).cloned() {
                    self.enqueue_search_track(track, false).await;
                }
            }
            _ => {}
        }
    }

    async fn enqueue_search_track(&mut self, track: Track, play: bool) {
        let _ = self.db.upsert_track(&track);
        self.queue.push(track.clone());
        let idx = self.queue.len() - 1;
        self.queue_selected = idx;
        self.status = format!("Queued: {} — {}", track.artist, track.title);
        if play {
            self.queue_index = Some(idx);
            self.play_track(track).await;
        }
        self.reload_library().await;
    }

    async fn handle_lyrics_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('j') | KeyCode::Down => self.lyrics_scroll += 1,
            KeyCode::Char('k') | KeyCode::Up => self.lyrics_scroll -= 1,
            KeyCode::Char('c') => self.lyrics_scroll = 0,
            KeyCode::Char('r') => {
                if let Some(track) = self.now_playing.clone() {
                    self.load_lyrics(&track, true).await;
                }
            }
            _ => {}
        }
    }

    fn spawn_import(&mut self) {
        let input = self.import_input.trim().to_string();
        if input.is_empty() {
            self.import_status = "Nothing to import — input is empty.".into();
            return;
        }
        if self.import_busy {
            return;
        }
        self.import_busy = true;
        self.import_results.clear();
        self.import_selected = 0;
        self.import_status = "Importing...".into();
        let tx = self.tx.clone();
        let http = self.http.clone();
        let yt_dlp = self.config.yt_dlp_path.clone();
        let mode = self.import_mode;

        tokio::spawn(async move {
            match mode {
                ImportMode::YouTube => {
                    let _ = tx.send(AppEvent::ImportProgress("Fetching YouTube playlist...".into()));
                    match youtube::playlist(&yt_dlp, &input).await {
                        Ok((name, tracks)) => {
                            let _ = tx.send(AppEvent::PlaylistReady { name, tracks });
                        }
                        Err(e) => {
                            let _ = tx.send(AppEvent::ImportFailed(e.to_string()));
                        }
                    }
                }
                ImportMode::Spotify => {
                    if !(input.starts_with("http://") || input.starts_with("https://")) {
                        let _ = tx.send(AppEvent::ImportFailed(
                            "Spotify import expects a public playlist URL".into(),
                        ));
                        return;
                    }
                    let _ = tx.send(AppEvent::ImportProgress("Fetching Spotify playlist...".into()));
                    match spotify::fetch_playlist(&http, &input).await {
                        Ok((name, spotify_tracks)) => {
                            let tracks =
                                resolve_spotify_tracks(&http, &yt_dlp, &tx, spotify_tracks).await;
                            if tracks.is_empty() {
                                let _ = tx.send(AppEvent::ImportFailed(
                                    "No tracks could be resolved on YouTube".into(),
                                ));
                            } else {
                                let _ = tx.send(AppEvent::ImportReady { name, tracks });
                            }
                        }
                        Err(e) => {
                            let _ = tx.send(AppEvent::ImportFailed(format!(
                                "Spotify import failed: {e}"
                            )));
                        }
                    }
                }
                ImportMode::Csv => {
                    let _ = tx.send(AppEvent::ImportProgress("Reading CSV file...".into()));
                    match tokio::fs::read_to_string(&input).await {
                        Ok(content) => {
                            let spotify_tracks = spotify::parse_csv(&content);
                            if spotify_tracks.is_empty() {
                                let _ = tx.send(AppEvent::ImportFailed(
                                    "No tracks found in CSV file".into(),
                                ));
                                return;
                            }
                            let name = Path::new(&input)
                                .file_stem()
                                .and_then(|s| s.to_str())
                                .unwrap_or("CSV Playlist")
                                .to_string();
                            let tracks =
                                resolve_spotify_tracks(&http, &yt_dlp, &tx, spotify_tracks).await;
                            if tracks.is_empty() {
                                let _ = tx.send(AppEvent::ImportFailed(
                                    "No tracks could be resolved on YouTube".into(),
                                ));
                            } else {
                                let _ = tx.send(AppEvent::ImportReady { name, tracks });
                            }
                        }
                        Err(e) => {
                            let _ = tx.send(AppEvent::ImportFailed(format!(
                                "Failed to read CSV: {e}"
                            )));
                        }
                    }
                }
            }
        });
    }

    async fn handle_import_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('m') => {
                self.import_mode = self.import_mode.next();
                self.import_status = format!("Mode: {}", self.import_mode.label());
            }
            KeyCode::Char('i') | KeyCode::Char('e') => {
                self.import_editing = true;
            }
            KeyCode::Char('j') | KeyCode::Down => {
                if !self.import_results.is_empty() {
                    self.import_selected =
                        (self.import_selected + 1).min(self.import_results.len() - 1);
                }
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.import_selected = self.import_selected.saturating_sub(1);
            }
            KeyCode::Enter => {
                if !self.import_editing {
                    if self.import_results.is_empty() {
                        self.spawn_import();
                    } else if let Some(track) =
                        self.import_results.get(self.import_selected).cloned()
                    {
                        self.queue.push(track.clone());
                        let idx = self.queue.len() - 1;
                        self.queue_index = Some(idx);
                        self.queue_selected = idx;
                        self.play_track(track).await;
                    }
                }
            }
            KeyCode::Char('a') => {
                if let Some(track) = self.import_results.get(self.import_selected).cloned() {
                    self.queue.push(track);
                    self.status = format!("Added to queue ({} tracks)", self.queue.len());
                }
            }
            _ => {}
        }
    }

    async fn handle_settings_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('j') | KeyCode::Down => {
                self.settings.next();
                self.settings.message = None;
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.settings.prev();
                self.settings.message = None;
            }
            KeyCode::Enter | KeyCode::Char(' ') => {
                let idx = self.settings.selected;
                if SettingsEditor::is_bool(idx) {
                    SettingsEditor::toggle_bool(&mut self.config, idx);
                    self.after_config_changed().await;
                } else {
                    self.settings.editing = true;
                    self.settings.input = SettingsEditor::raw_value(&self.config, idx);
                    self.settings.message = None;
                }
            }
            _ => {}
        }
    }

    async fn after_config_changed(&mut self) {
        match self.config.save(&self.paths.config_file) {
            Ok(()) => {
                self.settings.message = Some("Saved to config.toml".into());
            }
            Err(e) => {
                self.settings.message = Some(format!("Save failed: {e}"));
            }
        }
        self.palette = Palette::resolve(&self.config);
        self.volume = self.config.volume;
        if let Some(mpv) = self.mpv.clone() {
            let _ = mpv.set_volume(self.volume).await;
        }
    }

    fn load_cover(&mut self, track: &Track) {
        self.cover_video_id = Some(track.video_id.clone());
        if let Some(art) = self.cover_cache.get(&track.video_id) {
            self.cover = Some(art.clone());
            return;
        }
        self.cover = None;
        let Some(url) = track.thumbnail_url.clone() else {
            return;
        };
        let http = self.http.clone();
        let tx = self.tx.clone();
        let video_id = track.video_id.clone();
        tokio::spawn(async move {
            let Ok(resp) = http.get(&url).send().await else {
                return;
            };
            let Ok(bytes) = resp.bytes().await else {
                return;
            };
            let bytes = bytes.to_vec();
            let art = tokio::task::spawn_blocking(move || {
                CoverArt::from_bytes_fit(&bytes, 16, 6)
            })
            .await
            .ok()
            .flatten();
            if let Some(art) = art {
                let _ = tx.send(AppEvent::CoverLoaded { video_id, art });
            }
        });
    }

    async fn load_lyrics(&mut self, track: &Track, force: bool) {
        if !force
            && self.lyrics_video_id.as_deref() == Some(track.video_id.as_str())
            && self.lyrics_busy
        {
            return;
        }
        self.lyrics_video_id = Some(track.video_id.clone());
        self.lyrics = Vec::new();
        self.lyrics_plain = None;
        self.lyrics_scroll = 0;
        self.lyrics_busy = true;

        if !force {
            if let Ok(Some(row)) = self.db.get_lyrics(&track.video_id) {
                let has_synced = row.synced_lrc.is_some();
                if row.synced_lrc.is_some() || row.plain_lyrics.is_some() {
                    if let Some(synced) = row.synced_lrc.as_deref() {
                        self.lyrics = parse_lrc(synced);
                    }
                    self.lyrics_plain = row.plain_lyrics;
                    self.lyrics_busy = false;
                    if has_synced {
                        return;
                    }
                    // Only plain lyrics were cached: show them immediately and
                    // refresh in the background to look for a synced version.
                }
            }
        }

        let http = self.http.clone();
        let tx = self.tx.clone();
        let db = self.db.clone();
        let video_id = track.video_id.clone();
        let title = track.title.clone();
        let artist = track.artist.clone();
        let duration = track.duration;
        tokio::spawn(async move {
            match lyrics_integration::fetch_lyrics(&http, &title, &artist, duration).await {
                Ok(Some(data)) => {
                    let _ = db.save_lyrics(
                        &video_id,
                        &title,
                        &artist,
                        data.synced_lrc.as_deref(),
                        data.plain_lyrics.as_deref(),
                    );
                    let _ = tx.send(AppEvent::LyricsLoaded {
                        video_id,
                        synced_lrc: data.synced_lrc,
                        plain_lyrics: data.plain_lyrics,
                    });
                }
                Ok(None) => {
                    let _ = tx.send(AppEvent::LyricsFailed {
                        video_id,
                        error: "No lyrics found".into(),
                    });
                }
                Err(e) => {
                    let _ = tx.send(AppEvent::LyricsFailed {
                        video_id,
                        error: e.to_string(),
                    });
                }
            }
        });
    }

    fn apply_lyrics_data(
        &mut self,
        video_id: &str,
        synced_lrc: Option<String>,
        plain_lyrics: Option<String>,
    ) {
        if self.lyrics_video_id.as_deref() != Some(video_id) {
            return;
        }
        self.lyrics_busy = false;
        self.lyrics = synced_lrc
            .as_deref()
            .map(parse_lrc)
            .unwrap_or_default();
        self.lyrics_plain = plain_lyrics;
        self.lyrics_scroll = 0;
    }

    fn send_now_playing(&self, track: &Track) {
        if !(self.config.scrobble_enabled && self.config.lastfm.is_configured()) {
            return;
        }
        let http = self.http.clone();
        let config = self.config.lastfm.clone();
        let title = track.title.clone();
        let artist = track.artist.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            if let Err(e) = lastfm::update_now_playing(&http, &config, &title, &artist).await {
                let _ = tx.send(AppEvent::Status(format!("Last.fm: {e}")));
            }
        });
    }

    fn send_scrobble(&self, track: &Track) {
        if !(self.config.scrobble_enabled && self.config.lastfm.is_configured()) {
            return;
        }
        let http = self.http.clone();
        let config = self.config.lastfm.clone();
        let title = track.title.clone();
        let artist = track.artist.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            match lastfm::scrobble(&http, &config, &title, &artist).await {
                Ok(()) => {
                    let _ = tx.send(AppEvent::Status(format!("Scrobbled: {title}")));
                }
                Err(e) => {
                    let _ = tx.send(AppEvent::Status(format!("Last.fm scrobble failed: {e}")));
                }
            }
        });
    }

    async fn play_track(&mut self, mut track: Track) {
        if let Some(path) = self.cache.cached_file(&track.video_id) {
            let path_str = path.to_string_lossy().to_string();
            track.local_path = Some(path_str.clone());
            let _ = self.db.set_local_path(&track.video_id, &path_str);
        }

        self.now_playing = Some(track.clone());
        self.position = 0.0;
        self.duration = if track.duration > 0.0 { track.duration } else { 0.0 };
        self.paused = false;
        self.playing = false;
        self.lastfm_scrobbled = false;
        self.pending_play = None;
        self.lyrics_scroll = 0;
        let _ = self.db.add_history(&track);

        self.load_lyrics(&track, false).await;
        self.load_cover(&track);
        self.send_now_playing(&track);

        let local_path = track
            .local_path
            .clone()
            .filter(|p| Path::new(p).is_file())
            .or_else(|| {
                self.cache
                    .cached_file(&track.video_id)
                    .map(|p| p.to_string_lossy().to_string())
            });

        if let Some(path) = local_path {
            self.cache_badge = CacheBadge::Cached;
            if let Some(mpv) = self.mpv.clone() {
                match mpv.load(&path).await {
                    Ok(()) => {
                        let _ = mpv.set_pause(false).await;
                        self.playing = true;
                        self.status = format!("Playing cached: {} — {}", track.artist, track.title);
                    }
                    Err(e) => {
                        self.status = PlaybackError::Mpv(e.to_string()).to_string();
                    }
                }
            } else {
                self.status = PlaybackError::MpvUnavailable.to_string();
            }
            return;
        }

        // Not cached: stream it and optionally download in the background.
        self.cache_badge = CacheBadge::Stream;
        self.pending_play = Some(track.video_id.clone());
        self.status = format!("Resolving stream: {} — {}", track.artist, track.title);

        if self.config.download_on_play && !self.pending_downloads.contains(&track.video_id) {
            self.pending_downloads.insert(track.video_id.clone());
            self.cache.enqueue(track.clone());
        }

        let yt_dlp = self.config.yt_dlp_path.clone();
        let tx = self.tx.clone();
        let video_id = track.video_id.clone();
        tokio::spawn(async move {
            let url = youtube::stream_url(&yt_dlp, &video_id)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(AppEvent::StreamResolved { video_id, url });
        });
    }

    async fn advance_next(&mut self) {
        let Some(idx) = self.queue_index else { return };
        if idx + 1 < self.queue.len() {
            let next = idx + 1;
            self.queue_index = Some(next);
            self.queue_selected = next;
            let track = self.queue[next].clone();
            self.play_track(track).await;
        } else {
            self.playing = false;
            self.paused = true;
            self.position = 0.0;
            self.status = "Queue finished".into();
        }
    }

    pub async fn on_tick(&mut self) {
        if self.poll_inflight {
            return;
        }
        let Some(mpv) = self.mpv.clone() else { return };
        self.poll_inflight = true;
        let client = mpv.client();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let position = client.get_time_pos().await;
            let duration = client.get_duration().await;
            let _ = tx.send(AppEvent::PlaybackTick { position, duration });
        });
    }

    pub async fn handle_app_event(&mut self, event: AppEvent) {
        match event {
            AppEvent::SearchResults(Ok(results)) => {
                self.search_busy = false;
                let count = results.len();
                self.search_results = results;
                self.search_selected = 0;
                self.status = format!("Search returned {count} result(s)");
            }
            AppEvent::SearchResults(Err(e)) => {
                self.search_busy = false;
                self.status = format!("Search failed: {e}");
            }
            AppEvent::PlaylistReady { name, tracks } => {
                self.finish_import(name, tracks).await;
            }
            AppEvent::ImportReady { name, tracks } => {
                self.finish_import(name, tracks).await;
            }
            AppEvent::ImportFailed(e) => {
                self.import_busy = false;
                self.import_status = format!("Import failed: {e}");
                self.status = self.import_status.clone();
            }
            AppEvent::ImportProgress(msg) => {
                self.import_status = msg.clone();
                self.status = msg;
            }
            AppEvent::LyricsLoaded {
                video_id,
                synced_lrc,
                plain_lyrics,
            } => {
                self.apply_lyrics_data(&video_id, synced_lrc, plain_lyrics);
            }
            AppEvent::LyricsFailed { video_id, error } => {
                if self.lyrics_video_id.as_deref() == Some(video_id.as_str()) {
                    self.lyrics_busy = false;
                    if self.lyrics.is_empty() && self.lyrics_plain.is_none() {
                        self.status = format!("Lyrics: {error}");
                    }
                }
            }
            AppEvent::StreamResolved { video_id, url } => {
                if self.pending_play.as_deref() != Some(video_id.as_str()) {
                    return;
                }
                match url {
                    Ok(url) => {
                        self.pending_play = None;
                        if let Some(mpv) = self.mpv.clone() {
                            match mpv.load(&url).await {
                                Ok(()) => {
                                    let _ = mpv.set_pause(false).await;
                                    self.playing = true;
                                    if let Some(track) = &self.now_playing {
                                        self.status = format!(
                                            "Streaming: {} — {}",
                                            track.artist, track.title
                                        );
                                    }
                                }
                                Err(e) => self.status = format!("mpv load failed: {e}"),
                            }
                        }
                    }
                    Err(e) => {
                        self.pending_play = None;
                        self.status = format!("Stream resolution failed: {e}");
                    }
                }
            }
            AppEvent::DownloadFinished { video_id, path } => {
                self.pending_downloads.remove(&video_id);
                self.update_local_path(&video_id, &path);
                let is_current = self
                    .now_playing
                    .as_ref()
                    .is_some_and(|t| t.video_id == video_id);
                if is_current {
                    if let Some(current) = self.now_playing.as_mut() {
                        current.local_path = Some(path.clone());
                    }
                    self.cache_badge = CacheBadge::Cached;
                    // If the stream failed or has not started yet, switch to
                    // the freshly cached local file automatically.
                    if !self.playing {
                        self.pending_play = None;
                        if let Some(mpv) = self.mpv.clone() {
                            if mpv.load(&path).await.is_ok() {
                                let _ = mpv.set_pause(false).await;
                                self.playing = true;
                                self.paused = false;
                                self.status = format!("Playing cached: {video_id}");
                            }
                        }
                    }
                }
                self.status = format!("Cached: {video_id}");
            }
            AppEvent::DownloadFailed { video_id, error } => {
                self.pending_downloads.remove(&video_id);
                self.status = format!("Download failed ({video_id}): {error}");
            }
            AppEvent::CoverLoaded { video_id, art } => {
                let art = Arc::new(art);
                self.cover_cache.insert(video_id.clone(), art.clone());
                if self.cover_video_id.as_deref() == Some(video_id.as_str()) {
                    self.cover = Some(art);
                }
            }
            AppEvent::PlaybackTick { position, duration } => {
                self.poll_inflight = false;
                if let Some(pos) = position {
                    if pos >= 0.0 {
                        self.position = pos;
                    }
                }
                if let Some(dur) = duration {
                    if dur > 0.0 {
                        self.duration = dur;
                    }
                }
                if !self.lastfm_scrobbled
                    && self.playing
                    && self.duration > 0.0
                    && lastfm::should_scrobble(self.position, self.duration)
                {
                    self.lastfm_scrobbled = true;
                    if let Some(track) = self.now_playing.clone() {
                        self.send_scrobble(&track);
                    }
                }
            }
            AppEvent::Mpv(event) => match event {
                MpvEvent::FileLoaded => {}
                MpvEvent::EndFile { reason } => {
                    if reason == "eof" {
                        self.advance_next().await;
                    } else if reason == "error" {
                        self.status = "mpv could not play this track".into();
                    }
                }
            },
            AppEvent::Status(msg) => {
                self.status = msg;
            }
        }
    }

    fn update_local_path(&mut self, video_id: &str, path: &str) {
        for tracks in [&mut self.library, &mut self.queue, &mut self.import_results] {
            for t in tracks.iter_mut() {
                if t.video_id == video_id {
                    t.local_path = Some(path.to_string());
                }
            }
        }
    }

    async fn finish_import(&mut self, name: String, tracks: Vec<Track>) {
        self.import_busy = false;
        let count = tracks.len();
        self.import_status = format!("Imported \"{name}\": {count} track(s)");
        self.status = self.import_status.clone();
        self.import_results = tracks.clone();
        self.import_selected = 0;

        let db = self.db.clone();
        let name_for_db = name.clone();
        let tracks_for_db = tracks.clone();
        let result = tokio::task::spawn_blocking(move || -> Result<Vec<Track>> {
            for track in &tracks_for_db {
                db.upsert_track(track)?;
            }
            let playlist_id = db.create_playlist(&name_for_db, None)?;
            for (idx, track) in tracks_for_db.iter().enumerate() {
                db.add_playlist_track(playlist_id, idx, track)?;
            }
            db.list_tracks()
        })
        .await;
        if let Ok(Ok(library)) = result {
            self.library = library;
        }
    }

    pub async fn shutdown(&mut self) {
        if let Some(mpv) = self.mpv.clone() {
            mpv.shutdown().await;
        }
    }
}

async fn resolve_spotify_tracks(
    http: &reqwest::Client,
    yt_dlp: &str,
    tx: &mpsc::UnboundedSender<AppEvent>,
    spotify_tracks: Vec<spotify::SpotifyTrack>,
) -> Vec<Track> {
    let total = spotify_tracks.len();
    let mut out = Vec::new();
    for (idx, st) in spotify_tracks.into_iter().enumerate() {
        let _ = tx.send(AppEvent::ImportProgress(format!(
            "Matching on YouTube {}/{}: {} — {}",
            idx + 1,
            total,
            st.artist,
            st.title
        )));
        match youtube::resolve_track(yt_dlp, &st.title, &st.artist).await {
            Ok(track) => out.push(track),
            Err(e) => {
                let _ = tx.send(AppEvent::ImportProgress(format!(
                    "Skipped \"{}\": {}",
                    st.title, e
                )));
            }
        }
    }
    let _ = http;
    out
}
