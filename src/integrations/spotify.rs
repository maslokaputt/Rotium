use anyhow::{Context, Result, bail};
use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpotifyTrack {
    pub title: String,
    pub artist: String,
}

const BROWSER_UA: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0 Safari/537.36";

static NEXT_DATA_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?s)<script[^>]*id="__NEXT_DATA__"[^>]*>(.*?)</script>"#).unwrap()
});
static TITLE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?s)<title>(.*?)</title>"#).unwrap()
});
static PAIR_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#""(?:title|name)"\s*:\s*"((?:[^"\\]|\\.)*)"\s*,\s*"(?:subtitle|artist|artists)"\s*:\s*"((?:[^"\\]|\\.)*)""#)
        .unwrap()
});
static UNICODE_ESC_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\\u([0-9a-fA-F]{4})"#).unwrap());

fn unescape_unicode(s: &str) -> String {
    let s = UNICODE_ESC_RE.replace_all(s, |caps: &regex::Captures| {
        let hex = &caps[1];
        u32::from_str_radix(hex, 16)
            .ok()
            .and_then(char::from_u32)
            .map(|c| c.to_string())
            .unwrap_or_default()
    });
    s.replace("\\\"", "\"").replace("\\/", "/").replace("\\n", " ")
}

fn unescape_html(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#x27;", "'")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
}

fn clean_artist(s: &str) -> String {
    let s = s.trim();
    // Embed subtitles look like "Artist • Album" or "Artist, Other".
    let first = s.split('•').next().unwrap_or(s).trim();
    first.to_string()
}

fn collect_track_objects(value: &Value, out: &mut Vec<SpotifyTrack>) {
    match value {
        Value::Object(map) => {
            if let Some(title) = map.get("title").or_else(|| map.get("name")).and_then(|v| v.as_str()) {
                let artist = map
                    .get("subtitle")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
                    .or_else(|| {
                        map.get("artists")
                            .and_then(|v| v.as_array())
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(|a| a.get("name").and_then(|n| n.as_str()))
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            })
                    })
                    .or_else(|| {
                        map.get("artist")
                            .and_then(|v| v.as_str())
                            .map(|s| s.to_string())
                    });
                if let Some(artist) = artist.filter(|s| !s.trim().is_empty()) {
                    if map.get("isLocal").and_then(|v| v.as_bool()) == Some(true) {
                        // local files are still valid metadata entries
                    }
                    let track = SpotifyTrack {
                        title: unescape_unicode(title).trim().to_string(),
                        artist: clean_artist(&unescape_unicode(&artist)),
                    };
                    if !track.title.is_empty() && !out.contains(&track) {
                        out.push(track);
                    }
                }
            }
            for v in map.values() {
                collect_track_objects(v, out);
            }
        }
        Value::Array(arr) => {
            for v in arr {
                collect_track_objects(v, out);
            }
        }
        _ => {}
    }
}

pub fn extract_embed_tracks(html: &str) -> (Option<String>, Vec<SpotifyTrack>) {
    if let Some(caps) = NEXT_DATA_RE.captures(html) {
        let raw = caps.get(1).map(|m| m.as_str()).unwrap_or("");
        if let Ok(json) = serde_json::from_str::<Value>(raw) {
            let mut tracks = Vec::new();
            if let Some(entity) = json.pointer("/props/pageProps/state/data/entity") {
                collect_track_objects(entity, &mut tracks);
            } else {
                collect_track_objects(&json, &mut tracks);
            }
            let name = json
                .pointer("/props/pageProps/state/data/entity/name")
                .and_then(|v| v.as_str())
                .map(|s| unescape_unicode(s));
            if !tracks.is_empty() {
                return (name, tracks);
            }
        }
    }

    // Fallback: pull title/subtitle pairs from inline JSON.
    let mut tracks = Vec::new();
    for caps in PAIR_RE.captures_iter(html) {
        let title = unescape_unicode(&caps[1]).trim().to_string();
        let artist = clean_artist(&unescape_unicode(&caps[2]));
        let track = SpotifyTrack { title, artist };
        if !track.title.is_empty() && !track.artist.is_empty() && !tracks.contains(&track) {
            tracks.push(track);
        }
    }
    let name = TITLE_RE
        .captures(html)
        .map(|c| unescape_html(c[1].trim()))
        .filter(|s| !s.is_empty());
    (name, tracks)
}

/// Fetch a public Spotify playlist through its embed page (no API key needed).
pub async fn fetch_playlist(client: &reqwest::Client, url: &str) -> Result<(String, Vec<SpotifyTrack>)> {
    let url = url.trim();
    if url.is_empty() {
        bail!("empty Spotify URL");
    }
    let playlist_id = url
        .split("/playlist/")
        .nth(1)
        .and_then(|rest| rest.split(['?', '/', '#']).next())
        .map(|s| s.to_string());

    let mut urls = vec![url.to_string()];
    if let Some(id) = playlist_id {
        urls.insert(0, format!("https://open.spotify.com/embed/playlist/{id}"));
    }

    let mut last_err = None;
    for candidate in urls {
        match client
            .get(&candidate)
            .header("User-Agent", BROWSER_UA)
            .header("Accept-Language", "en-US,en;q=0.9")
            .send()
            .await
        {
            Ok(resp) => {
                if !resp.status().is_success() {
                    last_err = Some(format!("Spotify returned HTTP {}", resp.status()));
                    continue;
                }
                let html = resp.text().await.context("failed to read Spotify HTML")?;
                let (name, tracks) = extract_embed_tracks(&html);
                if !tracks.is_empty() {
                    return Ok((name.unwrap_or_else(|| "Spotify Playlist".into()), tracks));
                }
                last_err = Some("no tracks found in Spotify page".into());
            }
            Err(e) => last_err = Some(e.to_string()),
        }
    }
    bail!("{}", last_err.unwrap_or_else(|| "failed to fetch Spotify playlist".into()))
}

fn parse_csv_line(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = line.chars().peekable();
    let mut in_quotes = false;
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                if in_quotes && chars.peek() == Some(&'"') {
                    chars.next();
                    cur.push('"');
                } else {
                    in_quotes = !in_quotes;
                }
            }
            ',' if !in_quotes => {
                out.push(cur.trim().to_string());
                cur.clear();
            }
            _ => cur.push(c),
        }
    }
    out.push(cur.trim().to_string());
    out
}

/// Parse exported CSV files (generic track/artist columns or Spotify export).
pub fn parse_csv(content: &str) -> Vec<SpotifyTrack> {
    let mut lines = content.lines().map(str::trim).filter(|l| !l.is_empty());
    let Some(first) = lines.next() else {
        return Vec::new();
    };
    let first_fields = parse_csv_line(first.trim_start_matches('\u{feff}'));
    let lower: Vec<String> = first_fields.iter().map(|f| f.to_lowercase()).collect();
    let title_idx = lower.iter().position(|f| {
        f == "track" || f == "title" || f == "track name" || f == "name" || f == "song"
    });
    let artist_idx = lower.iter().position(|f| {
        f == "artist" || f == "artist name" || f == "artist name(s)" || f == "artists" || f == "artist(s)"
    });

    let has_header = title_idx.is_some() || artist_idx.is_some();
    let mut tracks = Vec::new();
    let mut process = |fields: Vec<String>, ti: usize, ai: usize| {
        let title = fields.get(ti).cloned().unwrap_or_default().trim().to_string();
        let artist = fields.get(ai).cloned().unwrap_or_default().trim().to_string();
        if !title.is_empty() {
            let track = SpotifyTrack {
                title,
                artist: if artist.is_empty() { "Unknown artist".into() } else { artist },
            };
            if !tracks.contains(&track) {
                tracks.push(track);
            }
        }
    };

    let ti = title_idx.unwrap_or(0);
    let ai = artist_idx.unwrap_or(1);
    if has_header {
        for line in lines {
            process(parse_csv_line(line), ti, ai);
        }
    } else {
        process(first_fields, ti, ai);
        for line in lines {
            process(parse_csv_line(line), ti, ai);
        }
    }
    tracks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_generic_and_spotify_csv() {
        let generic = "track,artist\nSong A,Artist A\n\"Song, B\",Artist B\n";
        let parsed = parse_csv(generic);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[1].title, "Song, B");

        let spotify = "Track Name,Artist Name(s),Album Name\nSong C,Artist C,Album\n";
        let parsed = parse_csv(spotify);
        assert_eq!(parsed, vec![SpotifyTrack { title: "Song C".into(), artist: "Artist C".into() }]);
    }

    #[test]
    fn extracts_tracks_from_next_data() {
        let html = r#"<html><head><title>My Playlist</title></head><body>
        <script id="__NEXT_DATA__" type="application/json">{"props":{"pageProps":{"state":{"data":{"entity":{"name":"My Playlist","trackList":[{"title":"One","subtitle":"Artist One"},{"title":"Two","subtitle":"Artist Two"}]}}}}}}</script>
        </body></html>"#;
        let (name, tracks) = extract_embed_tracks(html);
        assert_eq!(name.as_deref(), Some("My Playlist"));
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0].artist, "Artist One");
    }
}
