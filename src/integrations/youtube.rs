use crate::db::Track;
use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::time::Duration;
use tokio::process::Command;

async fn run_ytdlp(yt_dlp: &str, args: &[String], timeout_secs: u64) -> Result<String> {
    let mut cmd = Command::new(yt_dlp);
    cmd.args(args)
        .kill_on_drop(true)
        .stdin(std::process::Stdio::null());
    let output = tokio::time::timeout(Duration::from_secs(timeout_secs), cmd.output())
        .await
        .context("yt-dlp timed out")?
        .with_context(|| format!("failed to spawn {yt_dlp}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("yt-dlp failed: {}", stderr.trim());
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

fn entry_to_track(entry: &Value) -> Option<Track> {
    let video_id = entry
        .get("id")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())?
        .to_string();
    let title = entry
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("Unknown title")
        .to_string();
    let artist = entry
        .get("channel")
        .or_else(|| entry.get("uploader"))
        .or_else(|| entry.get("creator"))
        .or_else(|| entry.get("artist"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("Unknown artist")
        .to_string();
    let duration = entry
        .get("duration")
        .and_then(|v| v.as_f64())
        .or_else(|| entry.get("duration").and_then(|v| v.as_u64()).map(|v| v as f64))
        .unwrap_or(0.0);
    let thumbnail_url = entry
        .get("thumbnails")
        .and_then(|v| v.as_array())
        .and_then(|arr| arr.last())
        .and_then(|t| t.get("url"))
        .and_then(|v| v.as_str())
        .or_else(|| entry.get("thumbnail").and_then(|v| v.as_str()))
        .map(|s| s.to_string());
    let source_url = entry
        .get("webpage_url")
        .or_else(|| entry.get("url"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .or_else(|| Some(format!("https://www.youtube.com/watch?v={video_id}")));
    Some(Track {
        id: None,
        video_id,
        title,
        artist,
        duration,
        local_path: None,
        thumbnail_url,
        source_url,
    })
}

fn parse_entries(json: &Value) -> Vec<Track> {
    let entries = if let Some(arr) = json.get("entries").and_then(|v| v.as_array()) {
        arr.as_slice()
    } else if json.is_array() {
        json.as_array().map(|v| v.as_slice()).unwrap_or(&[])
    } else {
        &[]
    };
    entries.iter().filter_map(entry_to_track).collect()
}

/// Search YouTube using `ytsearch15:` via yt-dlp.
pub async fn search(yt_dlp: &str, query: &str, limit: usize) -> Result<Vec<Track>> {
    let query = query.trim();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let search_term = format!("ytsearch{}:{}", limit.max(1), query);
    let args = vec![
        "--flat-playlist".to_string(),
        "-J".to_string(),
        "--no-warnings".to_string(),
        search_term,
    ];
    let stdout = run_ytdlp(yt_dlp, &args, 45).await?;
    let json: Value = serde_json::from_str(&stdout).context("invalid yt-dlp search JSON")?;
    Ok(parse_entries(&json))
}

/// Import a YouTube playlist (`--flat-playlist -J`).
pub async fn playlist(yt_dlp: &str, url: &str) -> Result<(String, Vec<Track>)> {
    let url = url.trim();
    if url.is_empty() {
        bail!("empty playlist URL");
    }
    let args = vec![
        "--flat-playlist".to_string(),
        "-J".to_string(),
        "--no-warnings".to_string(),
        url.to_string(),
    ];
    let stdout = run_ytdlp(yt_dlp, &args, 90).await?;
    let json: Value = serde_json::from_str(&stdout).context("invalid yt-dlp playlist JSON")?;
    let name = json
        .get("title")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("YouTube Playlist")
        .to_string();
    let tracks = parse_entries(&json);
    Ok((name, tracks))
}

/// Resolve a free-form query to the first YouTube result.
pub async fn resolve_track(yt_dlp: &str, title: &str, artist: &str) -> Result<Track> {
    let query = if artist.trim().is_empty() || artist.eq_ignore_ascii_case("unknown artist") {
        title.to_string()
    } else {
        format!("{} {}", artist.trim(), title.trim())
    };
    let results = search(yt_dlp, &query, 1).await?;
    results
        .into_iter()
        .next()
        .context("no YouTube result found for query")
}

/// Obtain a direct audio stream URL for streaming playback.
pub async fn stream_url(yt_dlp: &str, video_id: &str) -> Result<String> {
    // Prefer YouTube's HLS audio-only manifests: direct DASH URLs are now
    // frequently rejected with HTTP 403 when fetched outside yt-dlp/mpv's hook.
    let args = vec![
        "-f".to_string(),
        "bestaudio[protocol^=m3u8]/bestaudio[protocol=m3u8_native]/bestaudio".to_string(),
        "-g".to_string(),
        "--no-playlist".to_string(),
        "--no-warnings".to_string(),
        format!("https://www.youtube.com/watch?v={video_id}"),
    ];
    let stdout = run_ytdlp(yt_dlp, &args, 45).await?;
    stdout
        .lines()
        .next()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .context("yt-dlp returned no stream URL")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_flat_playlist_entries() {
        let json = json!({
            "entries": [
                {"id": "abc", "title": "Song", "channel": "Artist", "duration": 123.0,
                 "thumbnails": [{"url": "http://img"}], "url": "https://youtu.be/abc"},
                {"title": "missing id"}
            ]
        });
        let tracks = parse_entries(&json);
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].video_id, "abc");
        assert_eq!(tracks[0].artist, "Artist");
        assert_eq!(tracks[0].duration, 123.0);
    }
}
