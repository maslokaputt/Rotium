use crate::config::LastFmConfig;
use anyhow::{Context, Result, bail};
use md5::{Digest, Md5};
use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

const API_URL: &str = "https://ws.audioscrobbler.com/2.0/";

/// Last.fm API signature: md5(sorted key+value concatenation + secret).
pub fn sign(params: &BTreeMap<String, String>, secret: &str) -> String {
    let mut base = String::new();
    for (key, value) in params {
        if key == "format" || key == "callback" || key == "api_sig" {
            continue;
        }
        base.push_str(key);
        base.push_str(value);
    }
    base.push_str(secret);
    let mut hasher = Md5::new();
    hasher.update(base.as_bytes());
    format!("{:x}", hasher.finalize())
}

/// Scrobble once playback reaches 50% of the duration or 4 minutes,
/// whichever comes first.
pub fn scrobble_threshold(duration_secs: f64) -> f64 {
    if duration_secs > 0.0 {
        (duration_secs * 0.5).min(240.0)
    } else {
        240.0
    }
}

pub fn should_scrobble(position_secs: f64, duration_secs: f64) -> bool {
    position_secs >= scrobble_threshold(duration_secs)
}

fn signed_params(config: &LastFmConfig, method: &str, extra: &[(&str, String)]) -> Result<Vec<(String, String)>> {
    if !config.is_configured() {
        bail!("Last.fm is not configured");
    }
    let mut params: BTreeMap<String, String> = BTreeMap::new();
    params.insert("api_key".into(), config.api_key.trim().into());
    params.insert("method".into(), method.into());
    params.insert("sk".into(), config.session_key.trim().into());
    for (k, v) in extra {
        params.insert((*k).to_string(), v.clone());
    }
    let sig = sign(&params, config.api_secret.trim());
    let mut out: Vec<(String, String)> = params.into_iter().collect();
    out.push(("api_sig".into(), sig));
    out.push(("format".into(), "json".into()));
    Ok(out)
}

async fn post(client: &reqwest::Client, params: Vec<(String, String)>) -> Result<()> {
    let resp = client
        .post(API_URL)
        .form(&params)
        .send()
        .await
        .context("Last.fm request failed")?;
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        bail!("Last.fm returned HTTP {}: {}", status, body);
    }
    if let Ok(json) = serde_json::from_str::<serde_json::Value>(&body) {
        if let Some(code) = json.get("error").and_then(|v| v.as_i64()) {
            let msg = json.get("message").and_then(|v| v.as_str()).unwrap_or("unknown error");
            bail!("Last.fm error {}: {}", code, msg);
        }
    }
    Ok(())
}

pub async fn update_now_playing(
    client: &reqwest::Client,
    config: &LastFmConfig,
    title: &str,
    artist: &str,
) -> Result<()> {
    let params = signed_params(
        config,
        "track.updateNowPlaying",
        &[
            ("artist", artist.to_string()),
            ("track", title.to_string()),
        ],
    )?;
    post(client, params).await
}

pub async fn scrobble(
    client: &reqwest::Client,
    config: &LastFmConfig,
    title: &str,
    artist: &str,
) -> Result<()> {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
        .to_string();
    let params = signed_params(
        config,
        "track.scrobble",
        &[
            ("artist", artist.to_string()),
            ("track", title.to_string()),
            ("timestamp", timestamp),
        ],
    )?;
    post(client, params).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signature_matches_lastfm_example() {
        // Classic Last.fm signature example.
        let mut params = BTreeMap::new();
        params.insert("api_key".into(), "xxx".into());
        params.insert("method".into(), "test.method".into());
        params.insert("sk".into(), "yyy".into());
        let sig = sign(&params, "secret");
        assert_eq!(sig.len(), 32);
        assert_eq!(sig, format!("{:x}", Md5::digest("api_keyxxxmethodtest.methodskyyysecret")));
    }

    #[test]
    fn scrobble_threshold_is_50_percent_or_4_minutes() {
        assert_eq!(scrobble_threshold(100.0), 50.0);
        assert_eq!(scrobble_threshold(1000.0), 240.0);
        assert!(should_scrobble(50.0, 100.0));
        assert!(!should_scrobble(49.9, 100.0));
        assert!(should_scrobble(240.0, 1000.0));
    }
}
