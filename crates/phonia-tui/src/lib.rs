//! The terminal interface of phonia.
//!
//! It is a client of the daemon and never touches audio, so it builds and tests without ALSA.
//! The shape is a small Elm: [`app::update`] turns a message into a change of the [`app::State`]
//! and a list of things to do, and [`view::draw`] paints a state. Both are pure, so they are
//! tested with plain values and ratatui's `TestBackend`; only [`run`] talks to the terminal.
//! `draw` also returns the scroll offset it drew the main panel's list at (see
//! [`view::keep_in_view`]), which `paint` below stores back onto `State` with
//! [`app::State::remember_scroll`] right after drawing -- the one place outside `update` allowed
//! to change `State`, and only ever with what the frame just drawn already shows.

pub mod app;
pub mod browse;
pub mod conn;
pub mod covers;
pub mod cursor;
pub mod daemon;
pub mod graphics;
pub mod home;
pub mod input;
pub mod keymap;
pub mod library;
pub mod list;
pub mod lyrics;
pub mod search;
pub mod theme;
pub mod view;

use anyhow::{Context, Result, bail};
use app::{Cmd, Msg, State, TICK};
use covers::{Covers, Outcome};
use crossterm::event::{Event, EventStream, KeyEventKind};
use futures_util::StreamExt;
use phonia_ipc::{Client, ClientInfo};
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use theme::Theme;
use tokio::signal::unix::{Signal, SignalKind, signal};
use tokio::sync::{Notify, mpsc};

/// Runs the interface until the user quits. Takes over the terminal, and gives it back whatever
/// happens: on an error, and on a panic too.
pub async fn run(
    socket: PathBuf,
    config: Option<&Path>,
    cover_mode: graphics::CoverMode,
) -> Result<()> {
    if !std::io::stdout().is_terminal() || !std::io::stdin().is_terminal() {
        bail!("phonia tui needs a terminal; use `phonia ctl` for scripts and pipes");
    }
    // Fails before the terminal is touched at all, so a bad theme.toml never flashes the
    // alternate screen just to quit right back out of it.
    let theme = Theme::load()?;
    // Installed before starting (or not) a daemon of our own, so a signal arriving mid-startup
    // can't slip past before there is anywhere to catch it.
    let mut hangup = signal(SignalKind::hangup()).context("installing the SIGHUP handler")?;
    let mut terminate =
        signal(SignalKind::terminate()).context("installing the SIGTERM handler")?;
    let owned = daemon::start_if_absent(&socket, config).await?;
    // Installs a panic hook that restores the terminal before the message is printed.
    let mut terminal = ratatui::init();
    // Queries the terminal for graphics support, per `graphics::setup`'s own requirement: after
    // entering the alternate screen (just above), before reading any terminal event (below).
    let picker = graphics::setup(cover_mode);
    let result = event_loop(
        &mut terminal,
        socket,
        picker,
        theme,
        &mut hangup,
        &mut terminate,
    )
    .await;
    // Before restore: after a hangup the terminal may already be gone, and ratatui::restore()'s
    // own eprintln on failure must not skip stopping a daemon we own.
    if let Some(owned) = owned {
        owned.stop().await;
    }
    // Not `ratatui::restore()`: on a real hangup the tty is gone, so its own failed-restore
    // `eprintln!` would also fail to write, panic, and abort the process via the panic hook's
    // second failing `restore()` -- a crash that only became reachable once SIGHUP stopped being
    // instantly fatal.
    let _ = ratatui::try_restore();
    result
}

async fn event_loop(
    terminal: &mut ratatui::DefaultTerminal,
    socket: PathBuf,
    picker: Option<ratatui_image::picker::Picker>,
    theme: Theme,
    hangup: &mut Signal,
    terminate: &mut Signal,
) -> Result<()> {
    let image_cell_size = picker.as_ref().map(|picker| {
        let size = picker.font_size();
        (size.width, size.height)
    });
    let mut state = State {
        image_cell_size,
        ..State::default()
    };
    let mut covers = ScreenCovers {
        main: Covers::new(picker.clone()),
        playback: Covers::new(picker.clone()),
        overlay: Covers::new(picker),
    };
    let size = terminal.size()?;
    app::update(&mut state, Msg::Resize(size.width, size.height));
    let mut events = EventStream::new();
    let (messages, mut from_daemon) = mpsc::unbounded_channel();
    let (requests, requests_rx) = mpsc::unbounded_channel();
    let (cover_done, mut cover_results) = mpsc::unbounded_channel::<CoverResult>();
    let retry = Arc::new(Notify::new());
    // Stops the connection task however the loop ends.
    let _connection = AbortOnDrop(conn::spawn(
        connector(socket),
        messages,
        retry.clone(),
        requests_rx,
    ));
    let mut tick = tokio::time::interval(TICK);
    paint(terminal, &mut state, &theme, &covers)?;
    maybe_fetch_covers(&state, &mut covers, terminal.size()?, &cover_done);

    while !state.quit {
        let msg = tokio::select! {
            _ = hangup.recv() => break,
            _ = terminate.recv() => break,
            _ = tick.tick() => Msg::Tick,
            Some(msg) = from_daemon.recv() => msg,
            Some((region, url, cells, outcome)) = cover_results.recv() => {
                // Not an `app::Msg`: covers are a resource for drawing, not app state (see
                // `covers.rs`), so this redraws directly instead of going through `app::update`.
                match region {
                    CoverRegion::Main => &mut covers.main,
                    CoverRegion::Playback => &mut covers.playback,
                    CoverRegion::Overlay => &mut covers.overlay,
                }.finish(url, cells, outcome);
                paint(terminal, &mut state, &theme, &covers)?;
                continue;
            }
            event = events.next() => match event {
                Some(Ok(Event::Key(key))) if key.kind != KeyEventKind::Release => Msg::Key(key),
                Some(Ok(Event::Resize(columns, rows))) => Msg::Resize(columns, rows),
                Some(Ok(_)) => continue,
                Some(Err(error)) => return Err(error.into()),
                // The terminal closed under us.
                None => break,
            },
        };
        let effects = app::update(&mut state, msg);
        for command in effects.commands {
            match command {
                Cmd::Quit => state.quit = true,
                Cmd::RetryNow => retry.notify_one(),
                // The connection task is gone if the daemon is unreachable; nothing to do then,
                // since the interface itself already refuses to send in that case.
                Cmd::Send(request) => {
                    let _ = requests.send((None, request));
                }
                Cmd::Request { tag, request } => {
                    let _ = requests.send((Some(tag), request));
                }
            }
        }
        maybe_fetch_covers(&state, &mut covers, terminal.size()?, &cover_done);
        // Painting is the expensive part: only when something changed.
        if effects.redraw && !state.quit {
            paint(terminal, &mut state, &theme, &covers)?;
        }
    }
    Ok(())
}

/// Draws one frame and stores back where it left the main panel's list scrolled to, so the next
/// one picks up from there instead of recomputing the window from nothing (see the module doc).
fn paint(
    terminal: &mut ratatui::DefaultTerminal,
    state: &mut State,
    theme: &Theme,
    covers: &ScreenCovers,
) -> Result<()> {
    let mut shown = None;
    terminal.draw(|frame| {
        shown = view::draw_with_overlay(
            state,
            theme,
            &covers.main,
            &covers.playback,
            &covers.overlay,
            frame,
        );
    })?;
    if let Some(scroll) = shown {
        state.remember_scroll(scroll);
    }
    Ok(())
}

struct ScreenCovers {
    main: Covers,
    playback: Covers,
    overlay: Covers,
}

enum CoverRegion {
    Main,
    Playback,
    Overlay,
}

type CoverResult = (CoverRegion, String, ratatui::layout::Size, Outcome);

/// Every region resolves its request from the same geometry used by the renderer.
fn maybe_fetch_covers(
    state: &State,
    covers: &mut ScreenCovers,
    terminal_size: ratatui::layout::Size,
    done: &mpsc::UnboundedSender<CoverResult>,
) {
    let full = ratatui::layout::Rect::new(0, 0, terminal_size.width, terminal_size.height);
    if let Some(wanted) = view::now_playing_cover(state, &covers.overlay, full) {
        fetch_cover(
            wanted,
            CoverRegion::Overlay,
            &mut covers.overlay,
            [&covers.playback, &covers.main],
            done,
        );
    }
    if !view::fits_screen(full) {
        return;
    }
    if let Some(wanted) = covers::wanted(state, &covers.main, view::content_area(state, full)) {
        fetch_cover(
            wanted,
            CoverRegion::Main,
            &mut covers.main,
            [&covers.playback, &covers.overlay],
            done,
        );
    }
    if let Some(wanted) = view::playback_cover(state, full) {
        fetch_cover(
            wanted,
            CoverRegion::Playback,
            &mut covers.playback,
            [&covers.main, &covers.overlay],
            done,
        );
    }
}

fn fetch_cover(
    covers::Wanted { url, cells }: covers::Wanted,
    region: CoverRegion,
    covers: &mut Covers,
    other: [&Covers; 2],
    done: &mpsc::UnboundedSender<CoverResult>,
) {
    let Some(picker) = covers.picker().cloned() else {
        return;
    };
    if !covers.start(&url, cells) {
        return;
    }
    let held = covers
        .bytes(&url)
        .or_else(|| other.into_iter().find_map(|cache| cache.bytes(&url)));
    let done = done.clone();
    tokio::spawn(async move {
        let outcome = covers::fetch(url.clone(), picker, cells, covers::http_source(), held).await;
        let _ = done.send((region, url, cells, outcome));
    });
}
struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Connects to the daemon's socket as `phonia-tui`.
fn connector(socket: PathBuf) -> conn::Connector {
    let info = ClientInfo {
        name: "phonia-tui".to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
    };
    Arc::new(move || {
        let socket = socket.clone();
        let info = info.clone();
        Box::pin(async move { Client::connect(Some(&socket), info).await })
    })
}
