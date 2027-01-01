use crate::db::{Db, Track};
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::process::Command;
use tokio::sync::{broadcast, mpsc};

#[derive(Debug, Clone)]
pub enum CacheEvent {
    Started { video_id: String },
    Finished { video_id: String, path: String },
    Failed { video_id: String, error: String },
}

#[derive(Clone)]
pub struct CacheManager {
    audio_dir: PathBuf,
    queue_tx: mpsc::UnboundedSender<Track>,
    events: broadcast::Sender<CacheEvent>,
}

impl CacheManager {
    pub fn new(audio_dir: PathBuf, db: Db, yt_dlp_path: String) -> Self {
        let (queue_tx, mut queue_rx) = mpsc::unbounded_channel::<Track>();
        let (events, _) = broadcast::channel(128);
        let worker_events = events.clone();
        let worker_dir = audio_dir.clone();
        tokio::spawn(async move {
            while let Some(track) = queue_rx.recv().await {
                let video_id = track.video_id.clone();
                let _ = worker_events.send(CacheEvent::Started {
                    video_id: video_id.clone(),
                });
                let result = download_track(&yt_dlp_path, &worker_dir, &track).await;
                match result {
                    Ok(path) => {
                        let path_str = path.to_string_lossy().to_string();
                        if let Err(e) = db.set_local_path(&video_id, &path_str) {
                            let _ = worker_events.send(CacheEvent::Failed {
                                video_id,
                                error: format!("db error: {e}"),
                            });
                            continue;
                        }
                        let _ = worker_events.send(CacheEvent::Finished {
                            video_id,
                            path: path_str,
                        });
                    }
                    Err(e) => {
                        let _ = worker_events.send(CacheEvent::Failed {
                            video_id,
                            error: e.to_string(),
                        });
                    }
                }
            }
        });
        Self {
            audio_dir,
            queue_tx,
            events,
        }
    }

    pub fn enqueue(&self, track: Track) {
        let _ = self.queue_tx.send(track);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<CacheEvent> {
        self.events.subscribe()
    }

    pub fn cached_file(&self, video_id: &str) -> Option<PathBuf> {
        cached_file(&self.audio_dir, video_id)
    }
}

pub fn sanitize_video_id(video_id: &str) -> String {
    video_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect()
}

pub fn cached_file(audio_dir: &Path, video_id: &str) -> Option<PathBuf> {
    let id = sanitize_video_id(video_id);
    if id.is_empty() {
        return None;
    }
    let path = audio_dir.join(format!("{id}.opus"));
    if path.is_file() { Some(path) } else { None }
}

pub async fn download_track(yt_dlp: &str, audio_dir: &Path, track: &Track) -> Result<PathBuf> {
    let id = sanitize_video_id(&track.video_id);
    if id.is_empty() {
        bail!("invalid video id");
    }
    let final_path = audio_dir.join(format!("{id}.opus"));
    if final_path.is_file() {
        return Ok(final_path);
    }
    tokio::fs::create_dir_all(audio_dir).await.ok();

    let template = audio_dir.join(format!("{id}.tmp.%(ext)s"));
    let url = track
        .source_url
        .clone()
        .unwrap_or_else(|| format!("https://www.youtube.com/watch?v={}", track.video_id));

    let mut cmd = Command::new(yt_dlp);
    cmd.arg("-f")
        .arg("bestaudio")
        .arg("-x")
        .arg("--audio-format")
        .arg("opus")
        .arg("--no-playlist")
        .arg("--no-warnings")
        .arg("-o")
        .arg(&template)
        .arg(&url)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);

    let output = tokio::time::timeout(Duration::from_secs(600), cmd.output())
        .await
        .context("yt-dlp download timed out")?
        .with_context(|| format!("failed to spawn {yt_dlp}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("yt-dlp download failed: {}", stderr.trim());
    }

    let tmp_path = audio_dir.join(format!("{id}.tmp.opus"));
    let source = if tmp_path.is_file() {
        tmp_path
    } else {
        // Look for any produced temp file with the right prefix.
        let prefix = format!("{id}.tmp.");
        let mut found = None;
        if let Ok(mut entries) = tokio::fs::read_dir(audio_dir).await {
            while let Ok(Some(entry)) = entries.next_entry().await {
                let name = entry.file_name().to_string_lossy().to_string();
                if name.starts_with(&prefix) {
                    found = Some(entry.path());
                    break;
                }
            }
        }
        found.context("yt-dlp did not produce an output file")?
    };

    tokio::fs::rename(&source, &final_path)
        .await
        .with_context(|| format!("failed to move {} to {}", source.display(), final_path.display()))?;
    Ok(final_path)
}
