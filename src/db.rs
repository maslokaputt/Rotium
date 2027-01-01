use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct Track {
    pub id: Option<i64>,
    pub video_id: String,
    pub title: String,
    pub artist: String,
    pub duration: f64,
    pub local_path: Option<String>,
    pub thumbnail_url: Option<String>,
    pub source_url: Option<String>,
}

impl Track {
    pub fn new(video_id: impl Into<String>, title: impl Into<String>, artist: impl Into<String>) -> Self {
        let video_id = video_id.into();
        Self {
            id: None,
            source_url: Some(format!("https://www.youtube.com/watch?v={video_id}")),
            video_id,
            title: title.into(),
            artist: artist.into(),
            duration: 0.0,
            local_path: None,
            thumbnail_url: None,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct LyricsRow {
    pub video_id: String,
    pub track_name: String,
    pub artist_name: String,
    pub synced_lrc: Option<String>,
    pub plain_lyrics: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Playlist {
    pub id: i64,
    pub name: String,
    pub source: Option<String>,
}

#[derive(Clone)]
pub struct Db {
    conn: Arc<Mutex<Connection>>,
}

impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).ok();
        }
        let conn = Connection::open(path)
            .with_context(|| format!("failed to open database {}", path.display()))?;
        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        db.init()?;
        Ok(db)
    }

    #[cfg(test)]
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        db.init()?;
        Ok(db)
    }

    pub fn init(&self) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute_batch(
            r#"
            PRAGMA journal_mode = WAL;
            PRAGMA foreign_keys = ON;

            CREATE TABLE IF NOT EXISTS tracks (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                video_id TEXT NOT NULL UNIQUE,
                title TEXT NOT NULL,
                artist TEXT NOT NULL DEFAULT '',
                duration REAL NOT NULL DEFAULT 0,
                local_path TEXT,
                thumbnail_url TEXT,
                source_url TEXT,
                added_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS lyrics (
                video_id TEXT PRIMARY KEY,
                track_name TEXT NOT NULL DEFAULT '',
                artist_name TEXT NOT NULL DEFAULT '',
                synced_lrc TEXT,
                plain_lyrics TEXT,
                updated_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS playlists (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL UNIQUE,
                source TEXT,
                created_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS playlist_tracks (
                playlist_id INTEGER NOT NULL,
                video_id TEXT NOT NULL,
                title TEXT NOT NULL DEFAULT '',
                artist TEXT NOT NULL DEFAULT '',
                position INTEGER NOT NULL,
                PRIMARY KEY (playlist_id, position),
                FOREIGN KEY (playlist_id) REFERENCES playlists(id) ON DELETE CASCADE
            );

            CREATE TABLE IF NOT EXISTS history (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                video_id TEXT NOT NULL,
                title TEXT NOT NULL DEFAULT '',
                artist TEXT NOT NULL DEFAULT '',
                played_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS downloads (
                video_id TEXT PRIMARY KEY,
                path TEXT NOT NULL,
                status TEXT NOT NULL,
                updated_at INTEGER NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_tracks_title ON tracks(title);
            CREATE INDEX IF NOT EXISTS idx_history_played ON history(played_at DESC);
            "#,
        )
        .context("failed to initialize database schema")?;
        Ok(())
    }

    pub fn upsert_track(&self, track: &Track) -> Result<i64> {
        let now = now_epoch();
        let conn = self.conn.lock().unwrap();
        conn.execute(
            r#"INSERT INTO tracks (video_id, title, artist, duration, local_path, thumbnail_url, source_url, added_at)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
               ON CONFLICT(video_id) DO UPDATE SET
                   title = excluded.title,
                   artist = excluded.artist,
                   duration = CASE WHEN excluded.duration > 0 THEN excluded.duration ELSE tracks.duration END,
                   local_path = COALESCE(excluded.local_path, tracks.local_path),
                   thumbnail_url = COALESCE(excluded.thumbnail_url, tracks.thumbnail_url),
                   source_url = COALESCE(excluded.source_url, tracks.source_url)"#,
            params![
                track.video_id,
                track.title,
                track.artist,
                track.duration,
                track.local_path,
                track.thumbnail_url,
                track.source_url,
                now
            ],
        )?;
        let id: i64 = conn.query_row(
            "SELECT id FROM tracks WHERE video_id = ?1",
            params![track.video_id],
            |row| row.get(0),
        )?;
        Ok(id)
    }

    pub fn get_track(&self, video_id: &str) -> Result<Option<Track>> {
        let conn = self.conn.lock().unwrap();
        let track = conn
            .query_row(
                "SELECT id, video_id, title, artist, duration, local_path, thumbnail_url, source_url FROM tracks WHERE video_id = ?1",
                params![video_id],
                map_track,
            )
            .optional()?;
        Ok(track)
    }

    pub fn list_tracks(&self) -> Result<Vec<Track>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, video_id, title, artist, duration, local_path, thumbnail_url, source_url FROM tracks ORDER BY artist COLLATE NOCASE, title COLLATE NOCASE",
        )?;
        let rows = stmt.query_map([], map_track)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn search_tracks(&self, query: &str) -> Result<Vec<Track>> {
        let pattern = format!("%{}%", query.trim());
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, video_id, title, artist, duration, local_path, thumbnail_url, source_url
             FROM tracks
             WHERE title LIKE ?1 COLLATE NOCASE OR artist LIKE ?1 COLLATE NOCASE
             ORDER BY title COLLATE NOCASE LIMIT 100",
        )?;
        let rows = stmt.query_map(params![pattern], map_track)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn set_local_path(&self, video_id: &str, path: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE tracks SET local_path = ?1 WHERE video_id = ?2",
            params![path, video_id],
        )?;
        conn.execute(
            r#"INSERT INTO downloads (video_id, path, status, updated_at)
               VALUES (?1, ?2, 'done', ?3)
               ON CONFLICT(video_id) DO UPDATE SET path = excluded.path, status = 'done', updated_at = excluded.updated_at"#,
            params![video_id, path, now_epoch()],
        )?;
        Ok(())
    }

    pub fn save_lyrics(&self, video_id: &str, track_name: &str, artist_name: &str, synced: Option<&str>, plain: Option<&str>) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            r#"INSERT INTO lyrics (video_id, track_name, artist_name, synced_lrc, plain_lyrics, updated_at)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6)
               ON CONFLICT(video_id) DO UPDATE SET
                   track_name = excluded.track_name,
                   artist_name = excluded.artist_name,
                   synced_lrc = excluded.synced_lrc,
                   plain_lyrics = excluded.plain_lyrics,
                   updated_at = excluded.updated_at"#,
            params![video_id, track_name, artist_name, synced, plain, now_epoch()],
        )?;
        Ok(())
    }

    pub fn get_lyrics(&self, video_id: &str) -> Result<Option<LyricsRow>> {
        let conn = self.conn.lock().unwrap();
        let row = conn
            .query_row(
                "SELECT video_id, track_name, artist_name, synced_lrc, plain_lyrics FROM lyrics WHERE video_id = ?1",
                params![video_id],
                |row| {
                    Ok(LyricsRow {
                        video_id: row.get(0)?,
                        track_name: row.get(1)?,
                        artist_name: row.get(2)?,
                        synced_lrc: row.get(3)?,
                        plain_lyrics: row.get(4)?,
                    })
                },
            )
            .optional()?;
        Ok(row)
    }

    pub fn add_history(&self, track: &Track) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO history (video_id, title, artist, played_at) VALUES (?1, ?2, ?3, ?4)",
            params![track.video_id, track.title, track.artist, now_epoch()],
        )?;
        // Keep history bounded.
        conn.execute(
            "DELETE FROM history WHERE id NOT IN (SELECT id FROM history ORDER BY played_at DESC, id DESC LIMIT 500)",
            [],
        )?;
        Ok(())
    }

    pub fn recent_history(&self, limit: usize) -> Result<Vec<Track>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT video_id, title, artist, played_at FROM history ORDER BY played_at DESC, id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], |row| {
            let video_id: String = row.get(0)?;
            Ok(Track {
                id: None,
                source_url: Some(format!("https://www.youtube.com/watch?v={video_id}")),
                video_id,
                title: row.get(1)?,
                artist: row.get(2)?,
                duration: 0.0,
                local_path: None,
                thumbnail_url: None,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn create_playlist(&self, name: &str, source: Option<&str>) -> Result<i64> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO playlists (name, source, created_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(name) DO UPDATE SET source = COALESCE(excluded.source, playlists.source)",
            params![name, source, now_epoch()],
        )?;
        let id: i64 = conn.query_row(
            "SELECT id FROM playlists WHERE name = ?1",
            params![name],
            |row| row.get(0),
        )?;
        conn.execute("DELETE FROM playlist_tracks WHERE playlist_id = ?1", params![id])?;
        Ok(id)
    }

    pub fn add_playlist_track(&self, playlist_id: i64, position: usize, track: &Track) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO playlist_tracks (playlist_id, video_id, title, artist, position)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![playlist_id, track.video_id, track.title, track.artist, position as i64],
        )?;
        Ok(())
    }

    pub fn list_playlists(&self) -> Result<Vec<Playlist>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT id, name, source FROM playlists ORDER BY name COLLATE NOCASE")?;
        let rows = stmt.query_map([], |row| {
            Ok(Playlist {
                id: row.get(0)?,
                name: row.get(1)?,
                source: row.get(2)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn playlist_tracks(&self, playlist_id: i64) -> Result<Vec<Track>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT video_id, title, artist FROM playlist_tracks WHERE playlist_id = ?1 ORDER BY position",
        )?;
        let rows = stmt.query_map(params![playlist_id], |row| {
            let video_id: String = row.get(0)?;
            Ok(Track {
                id: None,
                source_url: Some(format!("https://www.youtube.com/watch?v={video_id}")),
                video_id,
                title: row.get(1)?,
                artist: row.get(2)?,
                duration: 0.0,
                local_path: None,
                thumbnail_url: None,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }
}

fn map_track(row: &rusqlite::Row<'_>) -> rusqlite::Result<Track> {
    Ok(Track {
        id: row.get(0)?,
        video_id: row.get(1)?,
        title: row.get(2)?,
        artist: row.get(3)?,
        duration: row.get(4)?,
        local_path: row.get(5)?,
        thumbnail_url: row.get(6)?,
        source_url: row.get(7)?,
    })
}

fn now_epoch() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
