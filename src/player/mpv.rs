use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::process::{Child, Command};
use tokio::sync::{broadcast, mpsc, oneshot};

#[derive(Debug, Clone)]
pub enum MpvEvent {
    FileLoaded,
    EndFile { reason: String },
}

#[derive(Clone)]
pub struct MpvClient {
    socket_path: PathBuf,
    writer: mpsc::Sender<String>,
    pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>>,
    next_id: Arc<AtomicU64>,
    events: broadcast::Sender<MpvEvent>,
    connected: Arc<AtomicBool>,
}

impl MpvClient {
    pub async fn connect(socket_path: &Path) -> Result<Self> {
        let stream = UnixStream::connect(socket_path)
            .await
            .with_context(|| format!("failed to connect to mpv socket {}", socket_path.display()))?;
        let (read_half, write_half) = stream.into_split();
        let (writer_tx, writer_rx) = mpsc::channel::<String>(128);
        let pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let (events_tx, _) = broadcast::channel(128);
        let connected = Arc::new(AtomicBool::new(true));

        tokio::spawn(writer_task(write_half, writer_rx, connected.clone()));
        tokio::spawn(reader_task(
            read_half,
            pending.clone(),
            events_tx.clone(),
            connected.clone(),
        ));

        Ok(Self {
            socket_path: socket_path.to_path_buf(),
            writer: writer_tx,
            pending,
            next_id: Arc::new(AtomicU64::new(1)),
            events: events_tx,
            connected,
        })
    }

    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::SeqCst)
    }

    pub fn subscribe(&self) -> broadcast::Receiver<MpvEvent> {
        self.events.subscribe()
    }

    pub async fn command(&self, command: Value) -> Result<Value> {
        if !self.is_connected() {
            bail!("mpv IPC connection is closed");
        }
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(id, tx);
        let line = json!({
            "command": command,
            "request_id": id,
        })
        .to_string()
            + "\n";
        if self.writer.send(line).await.is_err() {
            self.pending.lock().unwrap().remove(&id);
            bail!("mpv IPC writer closed");
        }
        let response = match tokio::time::timeout(Duration::from_secs(2), rx).await {
            Ok(Ok(value)) => value,
            Ok(Err(_)) => bail!("mpv IPC response channel closed"),
            Err(_) => {
                self.pending.lock().unwrap().remove(&id);
                bail!("mpv IPC request timed out");
            }
        };
        if let Some(err) = response.get("error").and_then(|v| v.as_str()) {
            if err != "success" {
                bail!("mpv command error: {err}");
            }
        }
        Ok(response)
    }

    pub async fn load(&self, url: &str) -> Result<()> {
        self.command(json!(["loadfile", url, "replace"])).await?;
        Ok(())
    }

    pub async fn stop(&self) -> Result<()> {
        self.command(json!(["stop"])).await?;
        Ok(())
    }

    pub async fn set_pause(&self, pause: bool) -> Result<()> {
        self.command(json!(["set_property", "pause", pause])).await?;
        Ok(())
    }

    pub async fn seek_relative(&self, seconds: f64) -> Result<()> {
        self.command(json!(["seek", seconds, "relative"])).await?;
        Ok(())
    }

    pub async fn set_volume(&self, volume: u8) -> Result<()> {
        self.command(json!(["set_property", "volume", volume])).await?;
        Ok(())
    }

    pub async fn get_time_pos(&self) -> Option<f64> {
        match self.command(json!(["get_property", "time-pos"])).await {
            Ok(v) => v.get("data").and_then(|d| d.as_f64()),
            Err(_) => None,
        }
    }

    pub async fn get_duration(&self) -> Option<f64> {
        match self.command(json!(["get_property", "duration"])).await {
            Ok(v) => v.get("data").and_then(|d| d.as_f64()),
            Err(_) => None,
        }
    }

    pub async fn get_pause(&self) -> Option<bool> {
        match self.command(json!(["get_property", "pause"])).await {
            Ok(v) => v.get("data").and_then(|d| d.as_bool()),
            Err(_) => None,
        }
    }
}

async fn writer_task(
    mut write_half: OwnedWriteHalf,
    mut rx: mpsc::Receiver<String>,
    connected: Arc<AtomicBool>,
) {
    while let Some(line) = rx.recv().await {
        if write_half.write_all(line.as_bytes()).await.is_err() {
            break;
        }
        if write_half.flush().await.is_err() {
            break;
        }
    }
    connected.store(false, Ordering::SeqCst);
}

async fn reader_task(
    read_half: OwnedReadHalf,
    pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>>,
    events: broadcast::Sender<MpvEvent>,
    connected: Arc<AtomicBool>,
) {
    let mut lines = BufReader::new(read_half).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let Ok(value) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if let Some(request_id) = value.get("request_id").and_then(|v| v.as_u64()) {
            if let Some(tx) = pending.lock().unwrap().remove(&request_id) {
                let _ = tx.send(value);
            }
            continue;
        }
        if let Some(event_name) = value.get("event").and_then(|v| v.as_str()) {
            let event = match event_name {
                "file-loaded" => Some(MpvEvent::FileLoaded),
                "end-file" => Some(MpvEvent::EndFile {
                    reason: value
                        .get("reason")
                        .and_then(|v| v.as_str())
                        .unwrap_or("eof")
                        .to_string(),
                }),
                _ => None,
            };
            if let Some(event) = event {
                let _ = events.send(event);
            }
        }
    }
    connected.store(false, Ordering::SeqCst);
    pending.lock().unwrap().clear();
}

struct Ownership {
    child: Mutex<Option<Child>>,
    owns_socket: bool,
    socket_path: PathBuf,
    lock_path: Option<PathBuf>,
}

impl Drop for Ownership {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.child.lock() {
            if let Some(child) = guard.as_mut() {
                let _ = child.start_kill();
            }
        }
        if self.owns_socket {
            let _ = fs::remove_file(&self.socket_path);
            if let Some(lock) = &self.lock_path {
                let _ = fs::remove_file(lock);
            }
        }
    }
}

#[derive(Clone)]
pub struct Mpv {
    client: MpvClient,
    ownership: Arc<Ownership>,
}

fn pid_is_alive(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

enum LockOutcome {
    Acquired,
    HeldByOther,
}

fn try_acquire_lock(lock_path: &Path) -> LockOutcome {
    for _ in 0..3 {
        match OpenOptions::new().write(true).create_new(true).open(lock_path) {
            Ok(mut file) => {
                let _ = write!(file, "{}", std::process::id());
                return LockOutcome::Acquired;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                let pid = fs::read_to_string(lock_path)
                    .ok()
                    .and_then(|s| s.trim().parse::<u32>().ok());
                match pid {
                    Some(pid) if pid_is_alive(pid) => return LockOutcome::HeldByOther,
                    _ => {
                        // Stale lock from a dead process.
                        let _ = fs::remove_file(lock_path);
                    }
                }
            }
            Err(_) => return LockOutcome::Acquired,
        }
    }
    LockOutcome::Acquired
}

impl Mpv {
    pub async fn start(socket_path: PathBuf, mpv_path: &str, volume: u8) -> Result<Self> {
        // 1. An already active mpv instance on our socket? Reuse it.
        if let Ok(client) = MpvClient::connect(&socket_path).await {
            return Ok(Self {
                client,
                ownership: Arc::new(Ownership {
                    child: Mutex::new(None),
                    owns_socket: false,
                    socket_path,
                    lock_path: None,
                }),
            });
        }

        let lock_path = socket_path.with_extension("lock");
        if let Some(parent) = lock_path.parent() {
            let _ = fs::create_dir_all(parent);
        }

        // 2. Coordinate spawning with other instances via an atomic lock file.
        match try_acquire_lock(&lock_path) {
            LockOutcome::HeldByOther => {
                // Another instance is currently spawning mpv; wait for its socket.
                for _ in 0..50 {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    if let Ok(client) = MpvClient::connect(&socket_path).await {
                        return Ok(Self {
                            client,
                            ownership: Arc::new(Ownership {
                                child: Mutex::new(None),
                                owns_socket: false,
                                socket_path,
                                lock_path: None,
                            }),
                        });
                    }
                }
                bail!("another rotium instance owns the mpv socket but is not reachable");
            }
            LockOutcome::Acquired => {}
        }

        // 3. We own the lock now; remove any stale socket left by a crashed mpv.
        if socket_path.exists() {
            let _ = fs::remove_file(&socket_path);
        }

        let mut cmd = Command::new(mpv_path);
        cmd.arg("--idle")
            .arg("--no-video")
            .arg(format!("--input-ipc-server={}", socket_path.display()))
            .arg(format!("--volume={volume}"))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(e) => {
                let _ = fs::remove_file(&lock_path);
                return Err(e).with_context(|| format!("failed to spawn {mpv_path}"));
            }
        };

        // 4. Wait for the socket to accept connections.
        let mut connected = None;
        for _ in 0..100 {
            if let Ok(Some(status)) = child.try_wait() {
                let _ = fs::remove_file(&lock_path);
                let _ = fs::remove_file(&socket_path);
                bail!("mpv exited early with status {status}");
            }
            if let Ok(client) = MpvClient::connect(&socket_path).await {
                connected = Some(client);
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let Some(client) = connected else {
            let _ = child.start_kill();
            let _ = fs::remove_file(&lock_path);
            let _ = fs::remove_file(&socket_path);
            bail!("timed out waiting for mpv IPC socket");
        };

        Ok(Self {
            client,
            ownership: Arc::new(Ownership {
                child: Mutex::new(Some(child)),
                owns_socket: true,
                socket_path,
                lock_path: Some(lock_path),
            }),
        })
    }

    pub fn client(&self) -> MpvClient {
        self.client.clone()
    }

    pub fn is_owner(&self) -> bool {
        self.ownership.owns_socket
    }

    pub async fn shutdown(&self) {
        if !self.ownership.owns_socket {
            // The mpv instance belongs to another rotium process: leave it alone.
            return;
        }
        let _ = tokio::time::timeout(
            Duration::from_millis(500),
            self.client.command(json!(["quit"])),
        )
        .await;

        let child = self.ownership.child.lock().unwrap().take();
        if let Some(mut child) = child {
            let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
            let _ = child.start_kill();
            let _ = tokio::time::timeout(Duration::from_secs(1), child.wait()).await;
        }
        let _ = fs::remove_file(&self.ownership.socket_path);
        if let Some(lock) = &self.ownership.lock_path {
            let _ = fs::remove_file(lock);
        }
    }

    pub async fn set_pause(&self, pause: bool) -> Result<()> {
        self.client.set_pause(pause).await
    }

    pub async fn set_volume(&self, volume: u8) -> Result<()> {
        self.client.set_volume(volume).await
    }

    pub async fn load(&self, url: &str) -> Result<()> {
        self.client.load(url).await
    }

    pub async fn stop(&self) -> Result<()> {
        self.client.stop().await
    }

    pub async fn seek_relative(&self, seconds: f64) -> Result<()> {
        self.client.seek_relative(seconds).await
    }
}
