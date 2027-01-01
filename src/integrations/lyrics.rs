use anyhow::Result;
use regex::Regex;
use serde::Deserialize;
use std::sync::LazyLock;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LyricLine {
    pub timestamp_ms: u64,
    pub text: String,
}

#[derive(Debug, Clone, Default)]
pub struct LyricsData {
    pub synced_lrc: Option<String>,
    pub plain_lyrics: Option<String>,
}

static BRACKET_NOISE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\s*[\(\[\{][^\)\]\}]*(official(\s+(video|audio|music\s+video|lyric[s]?))?|lyrics?|audio|video|visualizer|hd|4k|remaster(ed)?|feat\.?|ft\.?|m/v|color\s+coded|with\s+lyrics)[^\)\]\}]*[\)\]\}]",
    )
    .expect("valid title noise regex")
});

static DASH_NOISE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\s*[-–—]\s*(official\s+(video|audio|music\s+video)|lyrics?|audio|video|visualizer|hd|4k)\b.*$")
        .expect("valid dash noise regex")
});

static MULTI_SPACE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").unwrap());

static TIMESTAMP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\[(\d{1,3}):(\d{2})(?:[.:](\d{1,3}))?\]").expect("valid timestamp regex")
});

static OFFSET: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\[offset:\s*([+-]?\d+)\s*\]").expect("valid offset regex")
});

/// Strip common YouTube title noise like "(Official Video)", "[Lyrics]",
/// "(feat. Someone)", "HD", etc.
pub fn clean_title(title: &str) -> String {
    let mut s = title.to_string();
    loop {
        let next = BRACKET_NOISE.replace_all(&s, " ").to_string();
        if next == s {
            break;
        }
        s = next;
    }
    s = DASH_NOISE.replace_all(&s, " ").to_string();
    s = s.replace(['|', '×'], " ");
    // Remove stray trailing separators.
    s = s.trim_matches(|c: char| c.is_whitespace() || c == '-' || c == '–' || c == '—').to_string();
    MULTI_SPACE.replace_all(&s, " ").trim().to_string()
}

/// Parse LRC content into timestamped lines (milliseconds).
pub fn parse_lrc(lrc: &str) -> Vec<LyricLine> {
    let offset_ms: i64 = OFFSET
        .captures(lrc)
        .and_then(|c| c.get(1))
        .and_then(|m| m.as_str().parse::<i64>().ok())
        .unwrap_or(0);

    let mut lines = Vec::new();
    for raw_line in lrc.lines() {
        let mut timestamps = Vec::new();
        let mut last_end = 0usize;
        for cap in TIMESTAMP.captures_iter(raw_line) {
            let whole = cap.get(0).unwrap();
            last_end = whole.end();
            let minutes: u64 = cap[1].parse().unwrap_or(0);
            let seconds: u64 = cap[2].parse().unwrap_or(0);
            let frac_ms: u64 = match cap.get(3).map(|m| m.as_str()) {
                Some(frac) if frac.len() == 1 => frac.parse::<u64>().unwrap_or(0) * 100,
                Some(frac) if frac.len() == 2 => frac.parse::<u64>().unwrap_or(0) * 10,
                Some(frac) if frac.len() >= 3 => frac[..3].parse::<u64>().unwrap_or(0),
                _ => 0,
            };
            let ts = (minutes * 60 + seconds) * 1000 + frac_ms;
            let adjusted = (ts as i64 + offset_ms).max(0) as u64;
            timestamps.push(adjusted);
        }
        if timestamps.is_empty() {
            continue;
        }
        let text = raw_line[last_end..].trim().to_string();
        if text.is_empty() {
            continue;
        }
        for ts in timestamps {
            lines.push(LyricLine {
                timestamp_ms: ts,
                text: text.clone(),
            });
        }
    }
    lines.sort_by_key(|l| l.timestamp_ms);
    lines
}

/// Index of the currently active line for a playback position in milliseconds.
pub fn active_line(lines: &[LyricLine], position_ms: u64) -> Option<usize> {
    if lines.is_empty() {
        return None;
    }
    match lines.partition_point(|l| l.timestamp_ms <= position_ms) {
        0 => None,
        idx => Some(idx - 1),
    }
}

#[derive(Debug, Clone, Deserialize)]
struct LrclibResponse {
    #[serde(rename = "trackName")]
    track_name: Option<String>,
    #[serde(rename = "artistName")]
    artist_name: Option<String>,
    duration: Option<f64>,
    #[serde(rename = "syncedLyrics")]
    synced_lyrics: Option<String>,
    #[serde(rename = "plainLyrics")]
    plain_lyrics: Option<String>,
}

fn has_synced(resp: &LrclibResponse) -> bool {
    resp.synced_lyrics
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty())
}

fn has_plain(resp: &LrclibResponse) -> bool {
    resp.plain_lyrics
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty())
}

fn into_data(resp: LrclibResponse) -> LyricsData {
    LyricsData {
        synced_lrc: resp.synced_lyrics.filter(|s| !s.trim().is_empty()),
        plain_lyrics: resp.plain_lyrics.filter(|s| !s.trim().is_empty()),
    }
}

fn normalize_artist(artist: &str) -> String {
    let a = artist.trim();
    let a = a.strip_suffix(" - Topic").unwrap_or(a);
    a.trim().to_string()
}

/// Build likely LRCLIB title candidates from a noisy YouTube title.
/// Handles both "Artist - Song" and "Song (Official Video)" shapes.
pub fn title_variants(title: &str, artist: &str) -> Vec<String> {
    let cleaned = clean_title(title);
    let mut out = Vec::new();
    let mut push = |s: &str| {
        let s = s
            .trim()
            .trim_matches(|c: char| c == '-' || c == '–' || c == '—' || c == '|')
            .trim()
            .to_string();
        if !s.is_empty() && !out.contains(&s) {
            out.push(s);
        }
    };
    push(&cleaned);
    let artist_norm = normalize_artist(artist);
    let lower_cleaned = cleaned.to_lowercase();
    if !artist_norm.is_empty() {
        let lower_artist = artist_norm.to_lowercase();
        for sep in [" - ", " – ", " — ", ": ", " | "] {
            let prefix = format!("{lower_artist}{sep}");
            if lower_cleaned.starts_with(&prefix) {
                push(&cleaned[prefix.len()..]);
            }
        }
    }
    for sep in [" - ", " – ", " — "] {
        if let Some((_, right)) = cleaned.split_once(sep) {
            push(right);
        }
    }
    out
}

fn consider(
    resp: LrclibResponse,
    duration: f64,
    best: &mut Option<LrclibResponse>,
    best_score: &mut f64,
) {
    let synced = has_synced(&resp);
    let plain = has_plain(&resp);
    if !synced && !plain {
        return;
    }
    let mut score = if synced { 0.0 } else { 1000.0 };
    if duration > 0.0 {
        let candidate_duration = resp.duration.unwrap_or(duration);
        score += (candidate_duration - duration).abs();
    }
    if score < *best_score {
        *best_score = score;
        *best = Some(resp);
    }
}

pub async fn fetch_lyrics(
    client: &reqwest::Client,
    title: &str,
    artist: &str,
    duration: f64,
) -> Result<Option<LyricsData>> {
    let artist_name = normalize_artist(artist);
    let variants = title_variants(title, &artist_name);
    if variants.is_empty() {
        return Ok(None);
    }

    let ua = "rotium/0.1 (https://github.com/maslodev/rotium)";
    let mut best: Option<LrclibResponse> = None;
    let mut best_score = f64::INFINITY;

    for track_name in &variants {
        // 1. Exact lookup endpoint (can fail when YouTube duration differs).
        let mut params: Vec<(&str, String)> = vec![
            ("track_name", track_name.clone()),
            ("artist_name", artist_name.clone()),
        ];
        if duration > 0.0 {
            params.push(("duration", format!("{}", duration.round() as i64)));
        }
        if let Ok(get_resp) = client
            .get("https://lrclib.net/api/get")
            .query(&params)
            .header("User-Agent", ua)
            .send()
            .await
        {
            if get_resp.status().is_success() {
                if let Ok(resp) = get_resp.json::<LrclibResponse>().await {
                    if has_synced(&resp) {
                        return Ok(Some(into_data(resp)));
                    }
                    consider(resp, duration, &mut best, &mut best_score);
                }
            }
        }

        // 2. Tolerant search endpoint: pick the best synced match by duration.
        if let Ok(search_resp) = client
            .get("https://lrclib.net/api/search")
            .query(&[
                ("track_name", track_name.as_str()),
                ("artist_name", artist_name.as_str()),
            ])
            .header("User-Agent", ua)
            .send()
            .await
        {
            if search_resp.status().is_success() {
                if let Ok(results) = search_resp.json::<Vec<LrclibResponse>>().await {
                    for resp in results {
                        consider(resp, duration, &mut best, &mut best_score);
                    }
                }
            }
        }
    }

    if let Some(resp) = best {
        let data = into_data(resp);
        if data.synced_lrc.is_some() || data.plain_lyrics.is_some() {
            return Ok(Some(data));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_youtube_title_noise() {
        assert_eq!(
            clean_title("Daft Punk - Get Lucky (Official Video) [HD]"),
            "Daft Punk - Get Lucky"
        );
        assert_eq!(
            clean_title("Song Name (feat. Someone) [Lyrics]"),
            "Song Name"
        );
        assert_eq!(clean_title("Plain Title"), "Plain Title");
    }

    #[test]
    fn builds_title_variants_from_youtube_title() {
        let variants = title_variants(
            "Rick Astley - Never Gonna Give You Up (Official Video) (4K Remaster)",
            "Rick Astley",
        );
        assert!(variants.contains(&"Rick Astley - Never Gonna Give You Up".to_string()));
        assert!(variants.contains(&"Never Gonna Give You Up".to_string()));
    }

    #[test]
    fn parses_lrc_with_milliseconds() {
        let lrc = "[00:01.50]First line\n[00:03.250][00:04.00]Repeated\n[ar:Artist]\n";
        let lines = parse_lrc(lrc);
        assert_eq!(
            lines,
            vec![
                LyricLine { timestamp_ms: 1500, text: "First line".into() },
                LyricLine { timestamp_ms: 3250, text: "Repeated".into() },
                LyricLine { timestamp_ms: 4000, text: "Repeated".into() },
            ]
        );
        assert_eq!(active_line(&lines, 1600), Some(0));
        assert_eq!(active_line(&lines, 3500), Some(1));
        assert_eq!(active_line(&lines, 500), None);
    }
}
