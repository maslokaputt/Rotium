// Some module APIs (DB CRUD helpers, theme colors, IPC helpers) form a reusable
// surface that the TUI does not exercise on every code path yet.
#![allow(dead_code)]

mod app;
mod config;
mod db;
mod integrations;
mod player;
mod ui;

use anyhow::Result;
use app::AppState;
use config::{AppPaths, Config};
use crossterm::cursor::{Hide, Show};
use crossterm::event::{Event, EventStream, KeyEventKind};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use db::Db;
use futures_util::StreamExt;
use player::cache::CacheManager;
use player::mpv::Mpv;
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use std::io::{self, Stdout};
use std::sync::OnceLock;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::MissedTickBehavior;

static TERMINAL_READY: OnceLock<()> = OnceLock::new();

fn restore_terminal() {
    let _ = disable_raw_mode();
    let _ = execute!(io::stdout(), LeaveAlternateScreen, Show);
}

fn install_panic_hook() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if TERMINAL_READY.get().is_some() {
            restore_terminal();
        }
        default_hook(info);
    }));
}

fn init_terminal() -> Result<Terminal<CrosstermBackend<Stdout>>> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, Hide)?;
    let _ = TERMINAL_READY.set(());
    let backend = CrosstermBackend::new(stdout);
    let terminal = Terminal::new(backend)?;
    Ok(terminal)
}

#[tokio::main]
async fn main() -> Result<()> {
    install_panic_hook();

    let paths = AppPaths::new()?;
    let config = Config::load(&paths.config_file);
    let db = Db::open(&paths.db_file)?;

    let http = reqwest::Client::builder()
        .user_agent("rotium/0.1 (https://github.com/maslodev/rotium)")
        .timeout(Duration::from_secs(25))
        .build()?;

    let mpv = match Mpv::start(
        paths.runtime_socket.clone(),
        &config.mpv_path,
        config.volume,
    )
    .await
    {
        Ok(mpv) => Some(mpv),
        Err(e) => {
            eprintln!("rotium: mpv unavailable: {e}");
            None
        }
    };

    let cache = CacheManager::new(
        paths.audio_dir.clone(),
        db.clone(),
        config.yt_dlp_path.clone(),
    );

    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut app = AppState::new(paths, config, db, mpv, cache, tx, http);
    app.spawn_mpv_listener();

    let mut terminal = init_terminal()?;
    let mut event_stream = EventStream::new();
    let mut tick = tokio::time::interval(Duration::from_millis(250));
    tick.set_missed_tick_behavior(MissedTickBehavior::Skip);

    loop {
        terminal.draw(|frame| ui::layout::draw(frame, &app))?;

        tokio::select! {
            maybe_event = event_stream.next() => {
                match maybe_event {
                    Some(Ok(Event::Key(key))) if key.kind == KeyEventKind::Press => {
                        app.handle_key(key).await;
                    }
                    Some(Ok(_)) => {}
                    Some(Err(_)) | None => {
                        app.should_quit = true;
                    }
                }
            }
            Some(app_event) = rx.recv() => {
                app.handle_app_event(app_event).await;
            }
            _ = tick.tick() => {
                app.on_tick().await;
            }
        }

        if app.should_quit {
            break;
        }
    }

    app.shutdown().await;
    restore_terminal();
    terminal.show_cursor()?;
    Ok(())
}
