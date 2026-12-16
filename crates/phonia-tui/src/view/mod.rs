//! Painting a state onto the screen.

mod browse;
mod help;
mod home;
mod library;
mod lyrics;
mod now_playing_cover;
mod search;

/// How far the help can scroll on a screen `rows` tall.
pub fn help_overflow(rows: u16) -> usize {
    help::overflow(rows)
}

/// The rows the Lyrics panel's own body has, inside `state.size`: the main panel, less its
/// border. Shared with `app::scroll_lyrics` so the two cannot disagree about how much there is to
/// scroll (the notice and the footer, when either shows, take their own row out of this in turn --
/// see `lyrics::body_rows`).
pub fn lyrics_panel_rows(state: &State) -> usize {
    usize::from(content_area(state, Rect::new(0, 0, state.size.0, state.size.1)).height)
}

use crate::app::{Connection, Focus, Section, State, seconds_left};
use crate::covers::{self, Covers};
use crate::theme::Theme;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect, Size};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use ratatui_image::{FontSize, Image};
use std::ops::RangeInclusive;

/// The columns the sidebar takes: the longest section name and room for the border and the mark.
const SIDEBAR_WIDTH: u16 = 14;
/// The top border and four lines of playback information.
const BAR_HEIGHT: u16 = 5;
const PLAYBACK_COVER_ROWS: u16 = 8;
const EXPANDED_BAR_HEIGHT: u16 = 9;
const MIN_PLAYBACK_TEXT_COLUMNS: u16 = 20;

/// The cover geometry is independent of the state of its download.
pub fn playback_cover(state: &State, screen: Rect) -> Option<covers::Wanted> {
    if !fits_screen(screen)
        || screen.height < EXPANDED_BAR_HEIGHT + 5
        || state.connection != Connection::Connected
    {
        return None;
    }
    let (width, height) = state.image_cell_size?;
    let font_size = FontSize::new(width, height);
    let columns = covers::square_columns(PLAYBACK_COVER_ROWS, font_size)?;
    if columns
        > screen
            .width
            .saturating_sub(covers::COVER_GAP_COLS + MIN_PLAYBACK_TEXT_COLUMNS)
    {
        return None;
    }
    let cover = state.status.as_ref()?.track.as_ref()?.cover.as_deref();
    let cells = Size::new(columns, PLAYBACK_COVER_ROWS);
    let url = covers::track_cover_url(cover, cells, font_size)?;
    Some(covers::Wanted { url, cells })
}

/// The three areas of the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Areas {
    pub sidebar: Rect,
    pub main: Rect,
    pub bar: Rect,
}

/// Below this many columns the sections list is not worth 14 of the few there are: the panel's
/// own title still names the section, and the digits 1-5 still switch it (#175).
pub(crate) const NARROW_COLUMNS: u16 = 60;
/// The smallest screen the interface is laid out for. phonia is designed for 80x24 (#175); under
/// this the panels would be borders around nothing, so it says so instead of drawing a ruin.
const MIN_COLUMNS: u16 = 40;
const MIN_ROWS: u16 = 10;

pub(crate) fn fits_screen(area: Rect) -> bool {
    area.width >= MIN_COLUMNS && area.height >= MIN_ROWS
}

fn areas(area: Rect, cover: Option<&covers::Wanted>) -> Areas {
    let bar_height = cover.map_or(BAR_HEIGHT, |_| EXPANDED_BAR_HEIGHT);
    let [top, bar] =
        Layout::vertical([Constraint::Min(0), Constraint::Length(bar_height)]).areas(area);
    let sidebar_width = if area.width >= NARROW_COLUMNS {
        SIDEBAR_WIDTH
    } else {
        0
    };
    let [sidebar, main] =
        Layout::horizontal([Constraint::Length(sidebar_width), Constraint::Min(0)]).areas(top);
    Areas { sidebar, main, bar }
}

/// The area a panel's content is laid out in: the main panel, inside its own border. The run
/// loop's cover fetching and every draw path must agree on this to the cell -- `Image` draws
/// nothing at all, rather than clipping, when the encoded protocol is larger than the area it is
/// given. That reverses the deliberate approximation recorded in `docs/DECISIONS.md` on
/// 2026-10-01: the border is load-bearing, not a rounding error.
pub fn content_area(state: &State, area: Rect) -> Rect {
    Block::bordered().inner(areas(area, playback_cover(state, area).as_ref()).main)
}

pub(crate) fn now_playing_cover(
    state: &State,
    covers: &Covers,
    full: Rect,
) -> Option<covers::Wanted> {
    now_playing_cover::Overlay::new(state, covers, full)?.wanted()
}

/// Paints `state` onto `frame`, and returns the scroll offset the main panel's list was drawn
/// at, if it has one (`None` on Lyrics, when the terminal is too small to draw the list, or
/// while the cover window has focus) -- the caller stores it back onto the matching `Cursor` with
/// `State::remember_scroll`, so the next render starts from where this one left off rather than
/// recomputing the window from nothing. Still a pure read of `state`: drawing itself never
/// mutates it.
pub fn draw(
    state: &State,
    theme: &Theme,
    covers: &Covers,
    playback_covers: &Covers,
    frame: &mut Frame,
) -> Option<usize> {
    draw_with_overlay(
        state,
        theme,
        covers,
        playback_covers,
        &Covers::disabled(),
        frame,
    )
}

pub(crate) fn draw_with_overlay(
    state: &State,
    theme: &Theme,
    covers: &Covers,
    playback_covers: &Covers,
    overlay_covers: &Covers,
    frame: &mut Frame,
) -> Option<usize> {
    let screen = frame.area();
    let overlay = now_playing_cover::Overlay::new(state, overlay_covers, screen);
    if !fits_screen(screen) {
        draw_too_small(theme, frame);
        if let Some(overlay) = overlay {
            overlay.draw(theme, overlay_covers, frame);
        }
        return None;
    }
    let occluded = overlay.as_ref().map(|overlay| overlay.area);
    let cover = playback_cover(state, screen);
    let areas = areas(screen, cover.as_ref());
    draw_sidebar(state, theme, frame, areas.sidebar);
    let shown = draw_main(state, theme, covers, frame, areas.main, occluded);
    draw_bar(
        state,
        theme,
        playback_covers,
        cover.as_ref(),
        frame,
        areas.bar,
        occluded,
    );
    if let Some(overlay) = overlay {
        overlay.draw(theme, overlay_covers, frame);
        return None;
    } else if state.help {
        help::draw(theme, state.help_scroll, frame);
    }
    shown
}

/// Some graphics protocols draw the whole image from a single cell. Suppress any image
/// that crosses the overlay boundary before it can be encoded in the frame.
fn draw_background_image(
    frame: &mut Frame,
    protocol: &ratatui_image::protocol::Protocol,
    area: Rect,
    occluded: Option<Rect>,
) {
    let size = protocol.size();
    let image = Rect::new(area.x, area.y, size.width, size.height);
    if occluded.is_none_or(|overlay| !overlay.intersects(image)) {
        frame.render_widget(Image::new(protocol), area);
    }
}

fn draw_too_small(theme: &Theme, frame: &mut Frame) {
    let screen = frame.area();
    let text = format!(
        "Terminal too small.\nphonia needs {MIN_COLUMNS}x{MIN_ROWS}; this is {}x{}.\nq quit",
        screen.width, screen.height
    );
    let area = help::centered(screen, 36, 5);
    frame.render_widget(
        Paragraph::new(text)
            .style(theme.text)
            .wrap(Wrap { trim: true }),
        area,
    );
}

/// The border of a panel: bright when it has the focus.
fn panel<'a>(title: &'a str, focused: bool, theme: &Theme) -> Block<'a> {
    let (border, title_style) = if focused {
        (theme.accent, theme.accent)
    } else {
        (theme.dim, theme.title)
    };
    Block::bordered()
        .border_style(border)
        .title(Span::styled(format!(" {title} "), title_style))
}

fn draw_sidebar(state: &State, theme: &Theme, frame: &mut Frame, area: Rect) {
    // Deliberate: `areas` gives the sidebar no width when the screen is narrow.
    if area.width == 0 {
        return;
    }
    let focused = state.focus == Focus::Sidebar;
    let lines: Vec<Line> = Section::ALL
        .iter()
        .enumerate()
        .map(|(index, section)| {
            let selected = index == state.sidebar.selected();
            // The selected section is marked even when the focus is elsewhere, so it is clear
            // what the main panel is showing.
            let style = match (selected, focused) {
                (true, true) => theme.selected,
                (true, false) => theme.accent,
                (false, _) => theme.text,
            };
            Line::styled(format!(" {} {}", index + 1, section.title()), style)
        })
        .collect();
    frame.render_widget(
        Paragraph::new(lines).block(panel("phonia", focused, theme)),
        area,
    );
}

fn draw_main(
    state: &State,
    theme: &Theme,
    covers: &Covers,
    frame: &mut Frame,
    area: Rect,
    occluded: Option<Rect>,
) -> Option<usize> {
    let focused = state.focus == Focus::Main;
    // Home, likewise, may have an album, a playlist or a folder opened from one of its blocks.
    if state.section() == Section::Home {
        let crumbs = state.home_views.titles();
        let title = std::iter::once(Section::Home.title())
            .chain(crumbs)
            .collect::<Vec<_>>()
            .join(" \u{203a} ");
        let block = panel(&title, focused, theme);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        return if state.home_views.is_empty() {
            home::draw(state, theme, focused, frame, inner)
        } else {
            browse::draw(
                state,
                &state.home_views,
                theme,
                covers,
                frame,
                inner,
                occluded,
            )
        };
    }
    // The search has its own layout inside the panel: the line, the tabs and the results, or an
    // album or a playlist opened from one of them.
    if state.section() == Section::Search {
        let crumbs = state.search_views.titles();
        let title = std::iter::once(Section::Search.title())
            .chain(crumbs)
            .collect::<Vec<_>>()
            .join(" \u{203a} ");
        let block = panel(&title, focused, theme);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        return if state.search_views.is_empty() {
            search::draw(state, theme, frame, inner)
        } else {
            browse::draw(
                state,
                &state.search_views,
                theme,
                covers,
                frame,
                inner,
                occluded,
            )
        };
    }
    // The library, likewise, may have an album or a playlist opened from it.
    if state.section() == Section::Library {
        let crumbs = state.library_views.titles();
        let title = std::iter::once(Section::Library.title())
            .chain(crumbs)
            .collect::<Vec<_>>()
            .join(" \u{203a} ");
        let block = panel(&title, focused, theme);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        return if state.library_views.is_empty() {
            library::draw(state, theme, frame, inner)
        } else {
            browse::draw(
                state,
                &state.library_views,
                theme,
                covers,
                frame,
                inner,
                occluded,
            )
        };
    }
    if state.section() == Section::Lyrics {
        let title = match state
            .status
            .as_ref()
            .and_then(|status| status.track.as_ref())
        {
            Some(track) => format!(
                "Lyrics \u{203a} {}",
                phonia_ipc::fmt::track_name(track.title.as_deref(), track.artist.as_deref(), None)
            ),
            None => "Lyrics".to_string(),
        };
        let block = panel(&title, focused, theme);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        lyrics::draw(state, theme, frame, inner);
        return None;
    }
    // The queue fills its panel.
    let title = match &state.queue {
        Some(queue) => format!("Queue ({})", queue.items.len()),
        None => "Queue".to_string(),
    };
    let block = panel(&title, focused, theme);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    draw_queue(state, theme, frame, inner, focused)
}

/// The queue's entries in queue order.
fn draw_queue(
    state: &State,
    theme: &Theme,
    frame: &mut Frame,
    area: Rect,
    focused: bool,
) -> Option<usize> {
    let Some(queue) = &state.queue else {
        frame.render_widget(
            Paragraph::new(vec![Line::styled("Not connected yet.", theme.dim)]),
            area,
        );
        return None;
    };
    let rows = usize::from(area.height);
    // The window tracks the cursor whether or not the queue has the focus, so switching focus
    // away and back never moves it; only the highlight depends on focus.
    let start = keep_in_view(
        state.queue_cursor.scroll(),
        state.queue_cursor.selected(),
        queue.items.len(),
        rows,
    );
    let marked = focused.then(|| state.queue_cursor.marked());
    frame.render_widget(
        Paragraph::new(queue_lines(queue, marked, start, rows, theme)),
        area,
    );
    Some(start)
}

/// Where the window should start so `cursor` stays on screen among `rows`, moving as little as
/// possible from `scroll` (where it was last drawn): held while the cursor is still inside it,
/// moved by exactly enough to bring it back in view when it crosses the top or the bottom edge.
/// Never leaves the window showing past the end of a `len`-long list.
pub fn keep_in_view(scroll: usize, cursor: usize, len: usize, rows: usize) -> usize {
    let rows = rows.max(1);
    let scroll = if cursor < scroll {
        cursor
    } else if cursor >= scroll + rows {
        cursor + 1 - rows
    } else {
        scroll
    };
    scroll.min(len.saturating_sub(rows))
}

/// The queue in queue order, as many rows as fit starting at `start`, with the entry playing
/// marked and, when the list has the focus, every row `marked` covers highlighted (just the one
/// under the cursor outside a block selection, since [`crate::cursor::Cursor::marked`] is then a
/// range of one).
fn queue_lines<'a>(
    queue: &phonia_ipc::Queue,
    marked: Option<RangeInclusive<usize>>,
    start: usize,
    rows: usize,
    theme: &Theme,
) -> Vec<Line<'a>> {
    if queue.items.is_empty() {
        return vec![Line::styled("The queue is empty.", theme.dim)];
    }
    queue
        .items
        .iter()
        .enumerate()
        .skip(start)
        .take(rows.max(1))
        .map(|(index, item)| {
            let current = queue.current == Some(item.id);
            let marker = if current { ">" } else { " " };
            let name = phonia_ipc::fmt::track_name_and_album(
                item.title.as_deref(),
                item.artist.as_deref(),
                item.album.as_deref(),
                Some(&item.source),
            );
            let length = item
                .duration_ms
                .map(|ms| format!("  [{}]", phonia_ipc::fmt::ms(ms)))
                .unwrap_or_default();
            let style = if marked
                .as_ref()
                .is_some_and(|marked| marked.contains(&index))
            {
                theme.selected
            } else if current {
                theme.accent
            } else {
                theme.text
            };
            Line::styled(format!("{marker} {:>2}. {name}{length}", index + 1), style)
        })
        .collect()
}

/// What is playing: the state, the track, and how it is being delivered.
fn connected_line<'a>(state: &State, theme: &Theme) -> Line<'a> {
    if let Some(reason) = &state.last_error {
        return Line::styled(format!("Could not do that: {reason}"), theme.error);
    }
    if let Some(notice) = &state.notice {
        return Line::styled(notice.clone(), theme.accent);
    }
    let Some(status) = &state.status else {
        return Line::styled("Connected", theme.text);
    };
    let name = match &status.track {
        Some(track) => phonia_ipc::fmt::track_name(
            track.title.as_deref(),
            track.artist.as_deref(),
            track.source.as_deref(),
        ),
        None => "Nothing playing".to_string(),
    };
    // Format, rate and quality move to the signal-path line below, next to the device they
    // actually reached: saying them here too would mean every playing track reads them twice.
    Line::styled(format!("{}  {name}", state_word(status.state)), theme.text)
}

/// The signal path: what is playing, through what format, to which device, with the bit-perfect
/// verdict -- or as much of that as is known yet, down to nothing at all with no connection.
fn signal_lines<'a>(
    state: &State,
    theme: &Theme,
    width: u16,
    separate_verdict: bool,
) -> (Line<'a>, Line<'a>) {
    // The daemon's own last word on why playback just failed (e.g. a track the DAC refuses) takes
    // priority over anything `status` itself says: `TrackEnded` has likely already cleared the
    // track this error was about, so without this check the line would just go blank or show
    // whatever output was last known, losing the one thing worth saying right now.
    if let Some(error) = &state.playback_error {
        let text = truncate(&format!("\u{2716} {error}"), usize::from(width));
        return (Line::styled(text, theme.error), Line::default());
    }
    let Some(status) = &state.status else {
        return (Line::raw(""), Line::default());
    };
    if let phonia_ipc::Output::Released { by } = &status.output {
        let text = match by {
            Some(by) => format!("Output released to {by}: resume to take it back"),
            None => "Output released: resume to take it back".to_string(),
        };
        return (Line::styled(text, theme.dim), Line::default());
    }
    let Some(track) = &status.track else {
        let Some(route) = &status.route else {
            return (Line::raw(""), Line::default());
        };
        let mode = match route.mode {
            phonia_ipc::OutputMode::Exclusive => "exclusive",
            phonia_ipc::OutputMode::Shared => "shared, not bit-perfect",
            phonia_ipc::OutputMode::Unknown => "?",
        };
        return (
            Line::styled(format!("Output: {} ({mode})", route.description), theme.dim),
            Line::default(),
        );
    };

    let mut path = match &track.quality {
        Some(quality) => format!("TIDAL {}", quality.delivered),
        None if track
            .source
            .as_deref()
            .is_some_and(|s| s.starts_with("tidal:")) =>
        {
            "TIDAL".to_string()
        }
        None => "file".to_string(),
    };
    if let Some(spec) = &status.spec {
        path.push(' ');
        path.push_str(&format!(
            "{}-bit / {}",
            spec.bits_per_sample,
            phonia_ipc::fmt::sample_rate(spec.sample_rate)
        ));
        if spec.channels != 2 {
            path.push_str(&format!(" {}ch", spec.channels));
        }
    }

    let Some(report) = status
        .sink_report
        .as_ref()
        .filter(|report| report.applies_to(status))
    else {
        let device = status
            .route
            .as_ref()
            .map(|route| format!(" {}", route.description))
            .unwrap_or_default();
        return (
            Line::styled(format!("{path} \u{2192}{device}"), theme.dim),
            Line::default(),
        );
    };

    let mut route_text = report.negotiated_format.clone();
    if let Some(rate) = report.resampled_to {
        route_text.push(' ');
        route_text.push_str(&phonia_ipc::fmt::sample_rate(rate));
    }
    // The verdict already says SHARED, so a route that just wraps the device (#222) shows the
    // device alone.
    let device = match &status.route {
        Some(route) if !route.description.contains(&report.device) => {
            format!("{} ({})", route.description, report.device)
        }
        _ => report.device.clone(),
    };
    let full_path = format!("{path} \u{2192} {route_text} \u{2192} {device}");

    let verdict = phonia_ipc::fmt::verdict(report);
    let verdict_style = if report.bit_perfect {
        theme.accent
    } else if report.mode == Some(phonia_ipc::OutputMode::Shared) {
        theme.warn
    } else {
        theme.error
    };

    if separate_verdict {
        let width = usize::from(width);
        return (
            Line::styled(truncate(&full_path, width), theme.text),
            Line::styled(truncate(&verdict, width), verdict_style),
        );
    }

    let (fitted_path, fitted_verdict) = fit(&full_path, &verdict, width);
    (
        Line::from(vec![
            Span::styled(fitted_path.clone(), theme.text),
            Span::raw(if fitted_path.is_empty() { "" } else { "  " }),
            Span::styled(fitted_verdict, verdict_style),
        ]),
        Line::default(),
    )
}

/// Fits `path` and `verdict` into `width` columns (separated by two spaces when both are shown):
/// the verdict is kept whole as long as it fits by itself, and `path` is truncated with `…` to
/// make room for it. Only when the verdict alone would not fit is it the one truncated instead.
fn fit(path: &str, verdict: &str, width: u16) -> (String, String) {
    const SEP: usize = 2;
    let width = usize::from(width);
    let verdict_len = verdict.chars().count();
    if path.is_empty() || verdict_len + SEP > width {
        return (String::new(), truncate(verdict, width));
    }
    (
        truncate(path, width - verdict_len - SEP),
        verdict.to_string(),
    )
}

/// `text`, or its first `width - 1` characters plus `…` when it is longer than `width`.
fn truncate(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.to_string();
    }
    if width == 0 {
        return String::new();
    }
    let mut truncated: String = text.chars().take(width - 1).collect();
    truncated.push('\u{2026}');
    truncated
}

/// `1:05 ████████░░░░░░░░ 5:43`, as wide as `width`; just the times when there is no room or the
/// length of the track is not known.
pub fn progress_line(position_ms: u64, duration_ms: Option<u64>, width: u16) -> String {
    let position = phonia_ipc::fmt::ms(position_ms);
    let Some(duration_ms) = duration_ms.filter(|ms| *ms > 0) else {
        return position;
    };
    let total = phonia_ipc::fmt::ms(duration_ms);
    // The times, and a space on each side of the bar.
    let taken = position.chars().count() + total.chars().count() + 2;
    let room = usize::from(width).saturating_sub(taken);
    if room < 4 {
        return format!("{position} / {total}");
    }
    let done = (u128::from(position_ms.min(duration_ms)) * room as u128 / u128::from(duration_ms))
        as usize;
    format!(
        "{position} {}{} {total}",
        "█".repeat(done),
        "░".repeat(room - done)
    )
}

/// The volume and the queue's modes, when they are not the plain ones.
fn flags(state: &State) -> String {
    let mut flags = Vec::new();
    if let Some(volume) = state.status.as_ref().and_then(|status| status.volume) {
        flags.push(if volume.muted {
            format!("vol {}% (muted)", volume.percent)
        } else {
            format!("vol {}%", volume.percent)
        });
    }
    if let Some(gain) = state.status.as_ref().and_then(|status| {
        status
            .track
            .as_ref()
            .and_then(|track| phonia_ipc::fmt::replay_gain(track, status.route.as_ref()))
    }) {
        flags.push(gain);
    }
    if let Some(queue) = &state.queue {
        if queue.shuffle {
            flags.push("shuffle".to_string());
        }
        match queue.repeat {
            phonia_ipc::Repeat::Off => {}
            phonia_ipc::Repeat::All => flags.push("repeat all".to_string()),
            phonia_ipc::Repeat::One => flags.push("repeat one".to_string()),
        }
        if queue.autoplay {
            flags.push("autoplay".to_string());
        }
    }
    flags.join("   ")
}

fn state_word(state: phonia_ipc::State) -> &'static str {
    match state {
        phonia_ipc::State::Stopped => "Stopped",
        phonia_ipc::State::Loading => "Loading",
        phonia_ipc::State::Playing => "Playing",
        phonia_ipc::State::Paused => "Paused",
        phonia_ipc::State::Seeking => "Seeking",
    }
}

/// The key hints, widest first. The bar's last row is pinned (`BAR_HEIGHT`), so the hints shrink
/// to share it with the flags rather than being cut off mid-word -- `? help  q quit` survives
/// every tier (#175).
const KEYS: [&str; 4] = [
    "Space pause  n/p skip  </> seek  +/- volume  m mute  s shuffle  r repeat  ? help  q quit",
    "Space pause  n/p skip  </> seek  +/- volume  ? help  q quit",
    "Space  n/p  </>  +/-  ? help  q quit",
    "? help  q quit",
];

/// The widest tier of hints that still leaves `flags_width` columns for the flags beside them.
fn hints(width: u16, flags_width: usize) -> &'static str {
    let room = usize::from(width).saturating_sub(flags_width);
    KEYS.iter()
        .copied()
        .find(|keys| keys.chars().count() <= room)
        .unwrap_or(KEYS[KEYS.len() - 1])
}

/// One tab of a tab row: its name, how many items it holds once that is known, and whether it is
/// the one being shown.
pub(super) struct TabLabel<'a> {
    pub name: &'a str,
    pub count: Option<u64>,
    pub selected: bool,
}

/// The tab row that fits `width`: every name with its count, the names alone when those do not
/// fit, or just the one being shown, between arrows, when even that is too wide. A tab row is
/// never silently clipped, and the selected tab is always legible (#175).
pub(super) fn tabs_line<'a>(tabs: &[TabLabel<'_>], width: u16, theme: &Theme) -> Line<'a> {
    const SEP: &str = "   ";
    let width = usize::from(width);
    let text = |tab: &TabLabel, counts: bool| match tab.count {
        Some(count) if counts => format!("{} ({count})", tab.name),
        _ => tab.name.to_string(),
    };
    let row_width = |counts: bool| {
        let labels: usize = tabs
            .iter()
            .map(|tab| text(tab, counts).chars().count())
            .sum();
        labels + SEP.len() * tabs.len().saturating_sub(1)
    };
    for counts in [true, false] {
        if row_width(counts) <= width {
            let mut spans = Vec::new();
            for tab in tabs {
                if !spans.is_empty() {
                    spans.push(Span::raw(SEP));
                }
                let style = if tab.selected {
                    theme.accent
                } else {
                    theme.dim
                };
                spans.push(Span::styled(text(tab, counts), style));
            }
            return Line::from(spans);
        }
    }
    let Some(tab) = tabs.iter().find(|tab| tab.selected) else {
        return Line::default();
    };
    // The arrows and their spaces take 4 columns.
    let inner = width.saturating_sub(4);
    let with_count = text(tab, true);
    let label = if with_count.chars().count() <= inner {
        with_count
    } else {
        truncate(tab.name, inner)
    };
    Line::from(vec![Span::styled(
        format!("\u{2039} {label} \u{203a}"),
        theme.accent,
    )])
}

fn draw_bar(
    state: &State,
    theme: &Theme,
    playback_covers: &Covers,
    cover: Option<&covers::Wanted>,
    frame: &mut Frame,
    area: Rect,
    occluded: Option<Rect>,
) {
    let border = Block::new().borders(Borders::TOP).border_style(theme.dim);
    let inner = border.inner(area);
    frame.render_widget(border, area);
    let area = match cover {
        Some(cover) => {
            let [image, _, text] = Layout::horizontal([
                Constraint::Length(cover.cells.width),
                Constraint::Length(covers::COVER_GAP_COLS),
                Constraint::Min(0),
            ])
            .areas(inner);
            if let Some(protocol) = playback_covers.ready(&cover.url, cover.cells) {
                draw_background_image(frame, protocol, image, occluded);
            }
            text
        }
        None => inner,
    };
    let lines = match &state.connection {
        Connection::Connecting => vec![
            Line::styled("Connecting to phoniad...", theme.dim),
            Line::raw(""),
            Line::raw(""),
            Line::styled("? help   q quit", theme.dim),
        ],
        Connection::Connected => {
            let status = state.status.as_ref();
            let progress = match status {
                Some(status) if status.track.is_some() => {
                    progress_line(status.position_ms, status.duration_ms, area.width)
                }
                _ => String::new(),
            };
            let flags = flags(state);
            let suffix = if flags.is_empty() {
                String::new()
            } else {
                format!("   | {flags}")
            };
            let keys = hints(area.width, suffix.chars().count());
            // Only the narrowest tier can still overflow; the flags give way, not the hints.
            let suffix = truncate(
                &suffix,
                usize::from(area.width).saturating_sub(keys.chars().count()),
            );
            let (signal, verdict) = signal_lines(state, theme, area.width, cover.is_some());
            let mut lines =
                match status.and_then(|status| Some((status.state, status.track.as_ref()?))) {
                    Some((playback_state, track)) if cover.is_some() => {
                        let album = track.item_id.and_then(|id| {
                            state
                                .queue
                                .as_ref()?
                                .items
                                .iter()
                                .find(|item| item.id == id)?
                                .album
                                .as_deref()
                        });
                        let playback = if state.last_error.is_some() || state.notice.is_some() {
                            connected_line(state, theme)
                        } else {
                            Line::styled(state_word(playback_state), theme.text)
                        };
                        vec![
                            playback,
                            Line::styled(track.artist.as_deref().unwrap_or_default(), theme.text),
                            Line::styled(
                                track
                                    .title
                                    .as_deref()
                                    .or(track.source.as_deref())
                                    .unwrap_or("?"),
                                theme.text,
                            ),
                            Line::styled(album.unwrap_or_default(), theme.text),
                            signal,
                            verdict,
                        ]
                    }
                    _ => vec![connected_line(state, theme), signal],
                };
            lines.extend([
                Line::styled(progress, theme.accent),
                Line::from(vec![
                    Span::styled(keys, theme.dim),
                    Span::styled(suffix, theme.text),
                ]),
            ]);
            lines
        }
        Connection::Disconnected { reason, retry_in } => vec![
            Line::styled(format!("phoniad is not reachable: {reason}"), theme.error),
            Line::styled(
                format!(
                    "Trying again in {} s (R: now). Start the daemon with `phoniad`.",
                    seconds_left(*retry_in)
                ),
                theme.dim,
            ),
            Line::raw(""),
            Line::styled("? help   q quit", theme.dim),
        ],
        Connection::Refused { reason } => vec![
            Line::styled(format!("Cannot use this daemon: {reason}"), theme.error),
            Line::styled("R: try again", theme.dim),
            Line::raw(""),
            Line::styled("? help   q quit", theme.dim),
        ],
    };
    frame.render_widget(Paragraph::new(lines), area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{Msg, update};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn draw(state: &State, theme: &Theme, covers: &Covers, frame: &mut Frame) -> Option<usize> {
        super::draw(state, theme, covers, &Covers::disabled(), frame)
    }

    /// The screen as text, one row per line.
    pub(crate) fn screen(state: &State, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| {
                draw(state, &Theme::new(false), &Covers::disabled(), frame);
            })
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The screen as text, the same as `screen`, but also storing the scroll offset drawn back
    /// onto `state` -- the same thing `lib.rs`'s own `paint` does after every real frame, so a
    /// test can press a key, call this, and see the window stay where the previous call to this
    /// left it instead of recomputing from nothing each time.
    fn screen_live(state: &mut State, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        let mut shown = None;
        terminal
            .draw(|frame| shown = draw(state, &Theme::new(false), &Covers::disabled(), frame))
            .unwrap();
        if let Some(scroll) = shown {
            state.remember_scroll(scroll);
        }
        let buffer = terminal.backend().buffer().clone();
        (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn press(state: &mut State, c: char) {
        update(
            state,
            Msg::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)),
        );
    }

    fn press_key(state: &mut State, code: KeyCode) -> crate::app::Effects {
        update(state, Msg::Key(KeyEvent::new(code, KeyModifiers::NONE)))
    }

    #[test]
    fn the_screen_has_a_sidebar_a_main_panel_and_a_bar() {
        let screen = screen(&State::default(), 60, 12);
        for wanted in [
            "1 Home",
            "2 Queue",
            "3 Search",
            "4 Library",
            "5 Lyrics",
            "Nothing to continue yet",
            "Connecting",
            "? help",
        ] {
            assert!(
                screen.contains(wanted),
                "{wanted:?} missing from:\n{screen}"
            );
        }
    }

    #[test]
    fn the_main_panel_is_titled_with_the_selected_section() {
        let mut state = State::default();
        press(&mut state, '3');
        let screen = screen(&state, 60, 12);
        assert!(screen.contains(" Search "), "{screen}");
    }

    fn connected() -> State {
        let mut state = State::default();
        update(
            &mut state,
            Msg::Connected {
                server: phonia_ipc::ServerInfo {
                    name: "phoniad".into(),
                    version: "0.1.0".into(),
                    pid: 1,
                },
                protocol: phonia_ipc::Version { major: 1, minor: 5 },
                capabilities: vec![],
                status: crate::app::tests_support::status(),
                queue: crate::app::tests_support::queue(),
            },
        );
        state
    }

    #[test]
    fn the_bar_says_how_the_connection_stands() {
        let text = screen(&connected(), 90, 12);
        assert!(text.contains("Stopped"), "{text}");
        assert!(text.contains("Nothing playing"), "{text}");
        assert!(text.contains("Space pause"), "{text}");

        let mut state = connected();
        update(
            &mut state,
            Msg::Disconnected {
                reason: "connection refused".into(),
                retry_in: std::time::Duration::from_millis(2500),
            },
        );
        let text = screen(&state, 120, 12);
        assert!(
            text.contains("phoniad is not reachable: connection refused"),
            "{text}"
        );
        assert!(text.contains("Trying again in 3 s (R: now)"), "{text}");
        assert!(text.contains("`phoniad`"), "{text}");

        update(
            &mut state,
            Msg::Refused {
                reason: "the daemon speaks protocol 2.0".into(),
            },
        );
        let text = screen(&state, 120, 12);
        assert!(
            text.contains("Cannot use this daemon: the daemon speaks protocol 2.0"),
            "{text}"
        );
        assert!(text.contains("R: try again"), "{text}");
    }

    #[test]
    fn a_playing_track_and_position_show_in_the_bar() {
        let mut state = connected();
        update(
            &mut state,
            Msg::Daemon(phonia_ipc::Event::TrackStarted {
                item_id: None,
                source: Some("tidal:1".into()),
                title: Some("Aerodynamic".into()),
                artist: None,
                duration_ms: Some(343_000),
                spec: phonia_ipc::Spec {
                    sample_rate: 44_100,
                    channels: 2,
                    bits_per_sample: 16,
                },
                gapless: false,
                quality: None,
                cover: None,
                replay_gain: None,
            }),
        );
        update(
            &mut state,
            Msg::Daemon(phonia_ipc::Event::StateChanged {
                state: phonia_ipc::State::Playing,
            }),
        );
        update(
            &mut state,
            Msg::Daemon(phonia_ipc::Event::Position {
                position_ms: 65_000,
                duration_ms: Some(343_000),
            }),
        );
        let text = screen(&state, 90, 12);
        assert!(text.contains("Playing"), "{text}");
        assert!(text.contains("Aerodynamic"), "{text}");
        assert!(text.contains("1:05 "), "{text}");
        assert!(text.contains(" 5:43"), "{text}");
        assert!(
            text.contains('█') && text.contains('░'),
            "the progress bar: {text}"
        );
        assert!(text.contains("TIDAL 16-bit / 44.1 kHz"), "{text}");
    }

    #[test]
    fn a_request_error_replaces_the_playback_line_until_the_next_key() {
        let mut state = connected();
        update(
            &mut state,
            Msg::RequestFailed {
                reason: "the connection to the daemon was closed".into(),
            },
        );
        let text = screen(&state, 90, 12);
        assert!(text.contains("Could not do that"), "{text}");
    }

    #[test]
    fn the_queue_is_listed_in_queue_order_even_when_shuffled_with_the_current_one_marked() {
        use phonia_ipc::{ItemId, Queue, QueueItem, Repeat};
        let mut state = connected();
        press(&mut state, '2');
        update(
            &mut state,
            Msg::Daemon(phonia_ipc::Event::QueueChanged {
                queue: Queue {
                    version: 2,
                    items: vec![
                        QueueItem {
                            id: ItemId(1),
                            source: "file:/a.flac".into(),
                            title: Some("A".into()),
                            artist: None,
                            duration_ms: Some(65_000),
                            cover: None,
                            album_id: None,
                            artist_id: None,
                            album: None,
                        },
                        QueueItem {
                            id: ItemId(2),
                            source: "tidal:9".into(),
                            title: None,
                            artist: None,
                            duration_ms: None,
                            cover: None,
                            album_id: None,
                            artist_id: None,
                            album: None,
                        },
                    ],
                    order: vec![ItemId(2), ItemId(1)],
                    current: Some(ItemId(2)),
                    shuffle: false,
                    repeat: Repeat::Off,
                    autoplay: false,
                },
            }),
        );
        let text = screen(&state, 90, 12);
        // `order` is reversed, as if shuffled; the list is in queue order, which is what
        // `QueueMove` and `ctl queue list` use.
        let first = text.find("A  [1:05]").unwrap();
        let second = text.find("tidal:9").unwrap();
        assert!(first < second, "A is entry 1: {text}");
        assert!(text.contains(">  2. tidal:9"), "{text}");
        assert!(
            text.contains("Queue (2)"),
            "the title counts the entries: {text}"
        );
    }

    #[test]
    fn a_queue_row_with_an_album_shows_it_before_the_bracketed_duration() {
        use phonia_ipc::{ItemId, Queue, QueueItem, Repeat};
        let mut state = connected();
        press(&mut state, '2');
        update(
            &mut state,
            Msg::Daemon(phonia_ipc::Event::QueueChanged {
                queue: Queue {
                    version: 2,
                    items: vec![QueueItem {
                        id: ItemId(1),
                        source: "tidal:33903008".into(),
                        title: Some("Here to Stay".into()),
                        artist: Some("Korn".into()),
                        duration_ms: Some(271_000),
                        cover: None,
                        album_id: Some("33903007".into()),
                        artist_id: Some("780".into()),
                        album: Some("Untouchables".into()),
                    }],
                    order: vec![ItemId(1)],
                    current: None,
                    shuffle: false,
                    repeat: Repeat::Off,
                    autoplay: false,
                },
            }),
        );
        let text = screen(&state, 90, 12);
        assert!(
            text.contains("Korn - Here to Stay - Untouchables  [4:31]"),
            "{text}"
        );
    }

    #[test]
    fn the_progress_bar_fills_in_proportion_and_fits_the_width() {
        // Halfway through, in a bar 20 wide: the times take 4 + 4 + 2, so 10 cells are left.
        let line = progress_line(30_000, Some(60_000), 20);
        assert_eq!(line, "0:30 █████░░░░░ 1:00");
        assert_eq!(line.chars().count(), 20);
        assert_eq!(progress_line(0, Some(60_000), 20), "0:00 ░░░░░░░░░░ 1:00");
        assert_eq!(
            progress_line(60_000, Some(60_000), 20),
            "1:00 ██████████ 1:00"
        );
    }

    #[test]
    fn a_position_past_the_end_does_not_overflow_the_bar() {
        let line = progress_line(90_000, Some(60_000), 20);
        assert_eq!(line.chars().count(), 20);
        assert!(line.contains("██████████"), "{line}");
    }

    #[test]
    fn without_a_length_or_room_it_is_just_the_times() {
        assert_eq!(progress_line(65_000, None, 80), "1:05");
        assert_eq!(progress_line(65_000, Some(0), 80), "1:05");
        assert_eq!(progress_line(65_000, Some(343_000), 12), "1:05 / 5:43");
        assert_eq!(progress_line(0, Some(60_000), 0), "0:00 / 1:00");
    }

    #[test]
    fn fit_keeps_the_verdict_whole_and_truncates_the_path_to_make_room() {
        let (path, verdict) = fit("a path that is much too long to fit anywhere", "OK", 20);
        assert_eq!(verdict, "OK");
        assert_eq!(path.chars().count() + verdict.chars().count() + 2, 20);
        assert!(path.ends_with('\u{2026}'), "{path}");
    }

    #[test]
    fn fit_leaves_a_short_path_untouched() {
        assert_eq!(
            fit("short", "OK", 80),
            ("short".to_string(), "OK".to_string())
        );
    }

    #[test]
    fn fit_truncates_the_verdict_only_once_it_alone_does_not_fit() {
        let (path, verdict) = fit("path", "a verdict too long for a narrow bar", 10);
        assert_eq!(path, "", "the path gives way entirely first");
        assert_eq!(verdict.chars().count(), 10);
        assert!(verdict.ends_with('\u{2026}'), "{verdict}");
    }

    #[test]
    fn fit_with_no_path_gives_the_verdict_the_whole_width() {
        assert_eq!(fit("", "OK", 10), (String::new(), "OK".to_string()));
    }

    #[test]
    fn the_volume_and_the_queue_modes_show_when_they_are_not_the_plain_ones() {
        use phonia_ipc::{Queue, Repeat, Volume};
        let mut state = connected();
        assert_eq!(
            flags(&state),
            "",
            "an exclusive card and a plain queue: nothing to say"
        );

        state.status.as_mut().unwrap().volume = Some(Volume {
            percent: 72,
            muted: false,
        });
        assert_eq!(flags(&state), "vol 72%");
        state.status.as_mut().unwrap().volume = Some(Volume {
            percent: 72,
            muted: true,
        });
        state.queue = Some(Queue {
            shuffle: true,
            repeat: Repeat::All,
            ..state.queue.clone().unwrap()
        });
        assert_eq!(flags(&state), "vol 72% (muted)   shuffle   repeat all");
        let text = screen(&state, 140, 12);
        assert!(
            text.contains("| vol 72% (muted)   shuffle   repeat all"),
            "{text}"
        );

        state.queue = Some(Queue {
            autoplay: true,
            ..state.queue.clone().unwrap()
        });
        assert_eq!(
            flags(&state),
            "vol 72% (muted)   shuffle   repeat all   autoplay"
        );
    }

    #[test]
    fn a_gain_actually_applied_in_shared_mode_is_shown_next_to_the_volume() {
        use phonia_ipc::{GainKind, OutputMode, ReplayGain, Route, Track};
        let mut state = connected();
        let gained_track = Track {
            item_id: None,
            source: Some("tidal:1".into()),
            title: Some("Song".into()),
            artist: None,
            duration_ms: None,
            quality: None,
            cover: None,
            replay_gain: Some(ReplayGain {
                kind: GainKind::Track,
                millibels: -600,
            }),
        };
        state.status.as_mut().unwrap().track = Some(gained_track.clone());
        assert_eq!(
            flags(&state),
            "",
            "no route yet: never shown without knowing the output is shared"
        );

        state.status.as_mut().unwrap().route = Some(Route {
            id: "exclusive:hw:1,0".into(),
            mode: OutputMode::Exclusive,
            description: "DS2".into(),
        });
        assert_eq!(
            flags(&state),
            "",
            "decided but never applied in exclusive mode: not shown"
        );

        state.status.as_mut().unwrap().route = Some(Route {
            id: "shared:default".into(),
            mode: OutputMode::Shared,
            description: "Speakers".into(),
        });
        assert_eq!(flags(&state), "RG -6.0 dB (track)");
    }

    #[test]
    fn the_controls_are_listed_in_the_bar() {
        let text = screen(&connected(), 140, 12);
        for wanted in [
            "Space pause",
            "n/p skip",
            "</> seek",
            "+/- volume",
            "m mute",
            "s shuffle",
            "r repeat",
        ] {
            assert!(text.contains(wanted), "{wanted:?} missing from:\n{text}");
        }
    }

    #[test]
    fn a_fallback_shows_only_the_delivered_tier_on_the_signal_line() {
        let mut state = connected();
        update(
            &mut state,
            Msg::Daemon(phonia_ipc::Event::TrackStarted {
                item_id: None,
                source: None,
                title: Some("Song".into()),
                artist: None,
                duration_ms: Some(60_000),
                spec: phonia_ipc::Spec {
                    sample_rate: 96_000,
                    channels: 2,
                    bits_per_sample: 24,
                },
                gapless: false,
                quality: Some(phonia_ipc::StreamQuality {
                    requested: phonia_ipc::Quality::Hires,
                    delivered: phonia_ipc::Quality::Lossless,
                }),
                cover: None,
                replay_gain: None,
            }),
        );
        let text = screen(&state, 120, 12);
        assert!(text.contains("TIDAL lossless 24-bit / 96 kHz"), "{text}");
        assert!(!text.contains("TIDAL lossless (asked for"), "{text}");
    }

    /// A connected state with `track` already started at `spec`, so a `SinkReport` sent next has
    /// something to apply to.
    fn playing(spec: phonia_ipc::Spec) -> State {
        let mut state = connected();
        update(
            &mut state,
            Msg::Daemon(phonia_ipc::Event::TrackStarted {
                item_id: None,
                source: Some("tidal:1".into()),
                title: Some("Aerodynamic".into()),
                artist: None,
                duration_ms: Some(343_000),
                spec,
                gapless: false,
                quality: None,
                cover: None,
                replay_gain: None,
            }),
        );
        state
    }

    const SPEC_96K: phonia_ipc::Spec = phonia_ipc::Spec {
        sample_rate: 96_000,
        channels: 2,
        bits_per_sample: 24,
    };

    fn a_sink_report(bit_perfect: bool, mode: phonia_ipc::OutputMode) -> phonia_ipc::SinkReport {
        phonia_ipc::SinkReport {
            device: "hw:1,0".into(),
            source: SPEC_96K,
            negotiated_format: "S24_3LE".into(),
            bit_perfect,
            problem: if bit_perfect {
                None
            } else {
                Some("the card reports 48000 Hz instead of 96000 Hz".into())
            },
            hw_params: None,
            mode: Some(mode),
            resampled_to: None,
            codec: None,
            lossy: false,
            output: None,
        }
    }

    #[test]
    fn a_bit_perfect_verdict_shows_on_its_own_line() {
        let mut state = playing(SPEC_96K);
        update(
            &mut state,
            Msg::Daemon(phonia_ipc::Event::SinkReport(a_sink_report(
                true,
                phonia_ipc::OutputMode::Exclusive,
            ))),
        );
        let text = screen(&state, 120, 12);
        assert!(text.contains("TIDAL 24-bit / 96 kHz"), "{text}");
        assert!(text.contains("S24_3LE"), "{text}");
        assert!(text.contains("hw:1,0"), "{text}");
        assert!(text.contains("BIT-PERFECT"), "{text}");
        assert!(!text.contains("\u{2714}"), "{text}");
    }

    #[test]
    fn a_converted_verdict_names_the_reason() {
        let mut state = playing(SPEC_96K);
        update(
            &mut state,
            Msg::Daemon(phonia_ipc::Event::SinkReport(a_sink_report(
                false,
                phonia_ipc::OutputMode::Exclusive,
            ))),
        );
        let text = screen(&state, 120, 12);
        assert!(
            text.contains("CONVERTED (the card reports 48000 Hz instead of 96000 Hz)"),
            "{text}"
        );
    }

    #[test]
    fn a_shared_mode_verdict_is_not_treated_as_an_error() {
        let mut state = playing(SPEC_96K);
        update(
            &mut state,
            Msg::Daemon(phonia_ipc::Event::SinkReport(a_sink_report(
                false,
                phonia_ipc::OutputMode::Shared,
            ))),
        );
        let text = screen(&state, 120, 12);
        assert!(text.contains("SHARED"), "{text}");
    }

    #[test]
    fn the_default_output_shows_just_the_device_name() {
        use phonia_ipc::{OutputMode, Route};
        let mut state = playing(SPEC_96K);
        state.status.as_mut().unwrap().route = Some(Route {
            id: "shared:default".into(),
            mode: OutputMode::Shared,
            description: "The desktop's default output (MOMENTUM TW 4)".into(),
        });
        update(
            &mut state,
            Msg::Daemon(phonia_ipc::Event::SinkReport(phonia_ipc::SinkReport {
                device: "MOMENTUM TW 4".into(),
                ..a_sink_report(false, phonia_ipc::OutputMode::Shared)
            })),
        );
        let text = screen(&state, 120, 12);
        assert!(text.contains("\u{2192} MOMENTUM TW 4  SHARED"), "{text}");
        assert!(!text.contains("The desktop's default output"), "{text}");
        assert!(!text.contains("(MOMENTUM TW 4) (MOMENTUM TW 4)"), "{text}");
    }

    #[test]
    fn the_idle_line_still_says_it_follows_the_default() {
        use phonia_ipc::{OutputMode, Route};
        let mut state = connected();
        state.status.as_mut().unwrap().route = Some(Route {
            id: "shared:default".into(),
            mode: OutputMode::Shared,
            description: "The desktop's default output (MOMENTUM TW 4)".into(),
        });
        let text = screen(&state, 120, 12);
        assert!(
            text.contains(
                "Output: The desktop's default output (MOMENTUM TW 4) (shared, not bit-perfect)"
            ),
            "{text}"
        );
    }

    #[test]
    fn a_released_output_says_so_and_a_track_with_no_report_yet_ends_in_an_arrow() {
        let mut state = playing(SPEC_96K);
        let text = screen(&state, 120, 12);
        assert!(
            text.contains("TIDAL 24-bit / 96 kHz \u{2192}"),
            "no report has arrived yet: {text}"
        );

        update(
            &mut state,
            Msg::Daemon(phonia_ipc::Event::OutputReleased {
                by: Some("jackd".into()),
                reason: phonia_ipc::ReleaseReason::Requested,
            }),
        );
        let text = screen(&state, 120, 12);
        assert!(
            text.contains("Output released to jackd: resume to take it back"),
            "{text}"
        );
    }

    #[test]
    fn a_playback_error_shows_on_the_signal_path_line_and_a_fresh_track_clears_it() {
        let mut state = playing(SPEC_96K);
        update(
            &mut state,
            Msg::Daemon(phonia_ipc::Event::TrackEnded {
                item_id: None,
                reason: phonia_ipc::EndReason::Failed,
            }),
        );
        update(
            &mut state,
            Msg::Daemon(phonia_ipc::Event::Error {
                message: "hw:1,0 cannot play 352800 Hz natively".into(),
            }),
        );
        let text = screen(&state, 120, 12);
        assert!(
            text.contains("hw:1,0 cannot play 352800 Hz natively"),
            "{text}"
        );

        update(
            &mut state,
            Msg::Daemon(phonia_ipc::Event::TrackStarted {
                item_id: None,
                source: Some("tidal:2".into()),
                title: Some("Another Song".into()),
                artist: None,
                duration_ms: None,
                spec: SPEC_96K,
                gapless: false,
                quality: None,
                cover: None,
                replay_gain: None,
            }),
        );
        let text = screen(&state, 120, 12);
        assert!(
            !text.contains("cannot play 352800 Hz"),
            "a track starting replaces the stale error: {text}"
        );
    }

    #[test]
    fn a_long_playback_error_is_truncated_not_wrapped_or_cut_off_silently() {
        let mut state = playing(SPEC_96K);
        let long = "hw:1,0 cannot play 352800 Hz natively; for 24-bit audio it can do 44100, \
            48000, 88200, 96000, 176400, 192000 Hz. phonia does not resample in exclusive mode; \
            to hear it resampled, play through the sound server (`phonia ctl output set \
            shared:default`).";
        update(
            &mut state,
            Msg::Daemon(phonia_ipc::Event::Error {
                message: long.into(),
            }),
        );
        let text = screen(&state, 60, 12);
        let line = text
            .lines()
            .find(|line| line.contains("cannot play"))
            .expect("the error is on some line");
        assert!(line.chars().count() <= 60, "{line:?}");
        assert!(line.ends_with('\u{2026}'), "{line:?}");
    }

    #[test]
    fn a_sink_report_for_a_different_output_than_the_one_switched_to_is_not_shown() {
        // The race #28's own daemon-side fix exists for: a report can arrive stamped with the
        // output that is going away, right as `OutputChanged` names the new one. Whichever order
        // they come in, the old device's verdict must never be shown as the new one's.
        let mut state = playing(SPEC_96K);
        let mut report = a_sink_report(true, phonia_ipc::OutputMode::Exclusive);
        report.output = Some("exclusive:hw:1,0".into());
        update(
            &mut state,
            Msg::Daemon(phonia_ipc::Event::SinkReport(report)),
        );
        update(
            &mut state,
            Msg::Daemon(phonia_ipc::Event::OutputChanged {
                route: phonia_ipc::Route {
                    id: "exclusive:hw:2,0".into(),
                    mode: phonia_ipc::OutputMode::Exclusive,
                    description: "Other DAC".into(),
                },
            }),
        );
        let text = screen(&state, 120, 12);
        assert!(!text.contains("BIT-PERFECT"), "{text}");

        // The other order: the route changes first, the stale report for the old output arrives
        // after -- still not shown, since the ids still disagree.
        let mut state = playing(SPEC_96K);
        update(
            &mut state,
            Msg::Daemon(phonia_ipc::Event::OutputChanged {
                route: phonia_ipc::Route {
                    id: "exclusive:hw:2,0".into(),
                    mode: phonia_ipc::OutputMode::Exclusive,
                    description: "Other DAC".into(),
                },
            }),
        );
        let mut report = a_sink_report(true, phonia_ipc::OutputMode::Exclusive);
        report.output = Some("exclusive:hw:1,0".into());
        update(
            &mut state,
            Msg::Daemon(phonia_ipc::Event::SinkReport(report)),
        );
        let text = screen(&state, 120, 12);
        assert!(!text.contains("BIT-PERFECT"), "{text}");
    }

    #[test]
    fn the_help_and_quit_keys_are_visible_at_eighty_columns() {
        let screen = screen(&connected(), 80, 24);
        assert!(screen.contains("? help  q quit"), "{screen}");
    }

    #[test]
    fn every_tier_of_hints_keeps_the_quit_key() {
        for width in 0..=160 {
            for flags_width in 0..=80 {
                let keys = hints(width, flags_width);
                assert!(keys.contains("q quit"), "{width} {flags_width}: {keys}");
            }
        }
    }

    #[test]
    fn the_hints_shrink_before_the_flags_do() {
        use phonia_ipc::{Queue, Repeat, Volume};
        let mut state = connected();
        state.status.as_mut().unwrap().volume = Some(Volume {
            percent: 100,
            muted: true,
        });
        state.queue = Some(Queue {
            shuffle: true,
            repeat: Repeat::All,
            autoplay: true,
            ..state.queue.clone().unwrap()
        });
        let flags = flags(&state);
        let screen = screen(&state, 100, 12);
        assert!(screen.contains(&flags), "{screen}");
        assert!(!screen.contains("m mute"), "{screen}");
        assert!(screen.contains("? help  q quit"), "{screen}");
    }

    fn row_text(line: &Line) -> String {
        line.spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect()
    }

    fn some_tabs(selected: usize) -> Vec<TabLabel<'static>> {
        ["Favorite tracks", "Favorite albums", "Your playlists"]
            .into_iter()
            .enumerate()
            .map(|(i, name)| TabLabel {
                name,
                count: Some(12),
                selected: i == selected,
            })
            .collect()
    }

    #[test]
    fn the_tab_row_drops_its_counts_before_it_drops_a_tab() {
        let theme = Theme::new(false);
        let full = row_text(&tabs_line(&some_tabs(0), 100, &theme));
        assert_eq!(
            full,
            "Favorite tracks (12)   Favorite albums (12)   Your playlists (12)"
        );
        let names = row_text(&tabs_line(&some_tabs(0), 60, &theme));
        assert_eq!(names, "Favorite tracks   Favorite albums   Your playlists");
    }

    #[test]
    fn a_tab_row_too_narrow_for_every_name_shows_the_one_being_shown() {
        let theme = Theme::new(false);
        let row = row_text(&tabs_line(&some_tabs(1), 40, &theme));
        assert_eq!(row, "\u{2039} Favorite albums (12) \u{203a}");
        let tight = row_text(&tabs_line(&some_tabs(1), 20, &theme));
        assert!(
            tight.chars().count() <= 20 && tight.contains("Favorite"),
            "{tight}"
        );
    }

    #[test]
    fn the_quit_key_is_on_the_same_row_in_every_connection_state_and_with_or_without_a_report() {
        // The bar reserves a fixed 4 content rows in every state (connecting, connected,
        // disconnected, refused) so the row the last line of the bar lands on -- "? help q quit"
        // or its equivalent -- never moves, the same discipline #24's covers work established for
        // the main panel.
        let (width, height) = (100, 24);
        let row_of = |text: &str, needle: &str| {
            text.lines()
                .position(|line| line.contains(needle))
                .unwrap_or_else(|| panic!("{needle:?} not found in:\n{text}"))
        };

        let connecting_row = row_of(&screen(&State::default(), width, height), "q quit");

        let mut disconnected = connected();
        update(
            &mut disconnected,
            Msg::Disconnected {
                reason: "x".into(),
                retry_in: std::time::Duration::from_secs(1),
            },
        );
        let disconnected_row = row_of(&screen(&disconnected, width, height), "q quit");

        let not_playing_row = row_of(&screen(&connected(), width, height), "q quit");

        let mut playing_no_report = playing(SPEC_96K);
        let playing_no_report_row = row_of(&screen(&playing_no_report, width, height), "q quit");

        update(
            &mut playing_no_report,
            Msg::Daemon(phonia_ipc::Event::SinkReport(a_sink_report(
                true,
                phonia_ipc::OutputMode::Exclusive,
            ))),
        );
        let with_report_row = row_of(&screen(&playing_no_report, width, height), "q quit");

        assert_eq!(
            [
                connecting_row,
                disconnected_row,
                not_playing_row,
                playing_no_report_row,
                with_report_row
            ],
            [connecting_row; 5]
        );
    }

    #[test]
    fn on_a_short_terminal_the_help_scrolls_to_show_every_key() {
        let mut state = State::default();
        update(&mut state, Msg::Resize(100, 24));
        press(&mut state, '?');
        let top = screen(&state, 100, 24);
        assert!(top.contains("j/k scroll"), "{top}");
        assert!(top.contains("General"), "{top}");
        assert!(
            !top.contains("delete everything before the cursor"),
            "the last line is cut off at the bottom:\n{top}"
        );

        state.help_scroll = crate::app::help_max_scroll(&state);
        let bottom = screen(&state, 100, 24);
        assert!(
            bottom.contains("delete everything before the cursor"),
            "{bottom}"
        );
        assert!(bottom.contains("While typing a search"), "{bottom}");
        // What was on top has scrolled out of view.
        assert!(!bottom.contains("General"), "{bottom}");
    }

    #[test]
    fn on_a_tall_terminal_the_whole_help_shows_without_scrolling() {
        let mut state = State::default();
        let height = help::content_rows() as u16 + 2;
        update(&mut state, Msg::Resize(100, height));
        press(&mut state, '?');
        let text = screen(&state, 100, height);
        assert!(!text.contains("j/k scroll"), "{text}");
        for wanted in [
            "General",
            "Movement",
            "Panels",
            "Playback",
            "repeat: off, all, one",
            "show the current album cover",
            "While typing a search",
            "delete everything before the cursor",
        ] {
            assert!(text.contains(wanted), "{wanted:?} missing:\n{text}");
        }
    }

    fn long_queue(count: u64) -> State {
        use phonia_ipc::{ItemId, Queue, QueueItem, Repeat};
        let mut state = connected();
        let items: Vec<QueueItem> = (1..=count)
            .map(|n| QueueItem {
                id: ItemId(n),
                source: format!("file:/t{n}.flac"),
                title: Some(format!("Track {n}")),
                artist: None,
                duration_ms: None,
                cover: None,
                album_id: None,
                artist_id: None,
                album: None,
            })
            .collect();
        update(
            &mut state,
            Msg::Daemon(phonia_ipc::Event::QueueChanged {
                queue: Queue {
                    version: 2,
                    order: items.iter().map(|item| item.id).collect(),
                    items,
                    current: None,
                    shuffle: false,
                    repeat: Repeat::Off,
                    autoplay: false,
                },
            }),
        );
        press(&mut state, '2');
        state
    }

    #[test]
    fn keep_in_view_holds_the_window_while_the_cursor_stays_inside_it() {
        // The issue's own example (#198): scrolled to 90 already, the cursor moving to 98 (still
        // inside the window of 10) must not move it.
        assert_eq!(keep_in_view(90, 98, 100, 10), 90);
    }

    #[test]
    fn keep_in_view_moves_by_exactly_one_at_each_edge() {
        assert_eq!(keep_in_view(0, 10, 100, 10), 1, "crossing the bottom edge");
        assert_eq!(keep_in_view(90, 89, 100, 10), 89, "crossing the top edge");
    }

    #[test]
    fn keep_in_view_follows_a_jump_to_either_end() {
        assert_eq!(keep_in_view(0, 99, 100, 10), 90, "G");
        assert_eq!(keep_in_view(90, 0, 100, 10), 0, "gg");
    }

    #[test]
    fn keep_in_view_never_scrolls_a_list_shorter_than_the_window() {
        assert_eq!(keep_in_view(5, 3, 4, 10), 0);
    }

    #[test]
    fn keep_in_view_pulls_a_shrunk_list_back_so_nothing_shows_past_its_end() {
        assert_eq!(keep_in_view(90, 49, 50, 10), 40);
    }

    #[test]
    fn keep_in_view_leaves_no_dead_space_when_the_window_grows() {
        assert_eq!(keep_in_view(90, 95, 100, 20), 80);
    }

    #[test]
    fn keep_in_view_treats_zero_rows_as_one() {
        assert_eq!(keep_in_view(0, 5, 10, 0), 5);
    }

    #[test]
    fn a_long_queue_scrolls_to_the_cursor() {
        let mut state = long_queue(40);
        press(&mut state, 'l');
        // 12 rows of terminal leave 6 for the list (borders and the bar take the rest).
        let top = screen(&state, 80, 12);
        assert!(top.contains(" 1. Track 1 "), "{top}");
        assert!(!top.contains("Track 30"), "{top}");

        for _ in 0..30 {
            press(&mut state, 'j');
        }
        let scrolled = screen(&state, 80, 12);
        assert!(
            scrolled.contains("Track 31"),
            "the cursor row is on screen:\n{scrolled}"
        );
        assert!(!scrolled.contains("Track 1 "), "{scrolled}");
    }

    #[test]
    fn queue_paging_and_rendering_use_the_taller_bar() {
        let mut state = long_queue(40);
        state.image_cell_size = Some((10, 20));
        start_aerodynamic(&mut state, Some(PLAYING_COVER));
        update(&mut state, Msg::Resize(80, 15));
        press(&mut state, 'l');
        assert_eq!(state.queue_cursor.selected(), 0);
        update(
            &mut state,
            Msg::Key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL)),
        );
        // Fifteen rows, less the nine-row playback bar and two borders, leave four rows.
        assert_eq!(state.queue_cursor.selected(), 2);
        for _ in 0..4 {
            press(&mut state, 'j');
        }
        let buffer = playback_screen(&state, &Covers::disabled(), &Covers::disabled(), 80, 15);
        assert!(buffer_row_text(&buffer, 1).contains("Track 4 "));
        assert!(buffer_row_text(&buffer, 4).contains("Track 7 "));
        assert!(buffer_row_text(&buffer, 9).contains("Aerodynamic"));
    }

    #[test]
    fn the_queue_window_holds_while_the_cursor_moves_inside_it() {
        let mut state = long_queue(40);
        press(&mut state, 'l');
        press(&mut state, 'G');
        let bottom = screen_live(&mut state, 80, 12);
        assert!(bottom.contains("Track 40"), "{bottom}");
        press(&mut state, 'k');
        let after = screen_live(&mut state, 80, 12);
        assert!(
            after.contains("Track 40"),
            "the window must not move while the cursor is still inside it:\n{after}"
        );
    }

    #[test]
    fn the_queue_window_scrolls_by_one_at_each_edge() {
        let mut state = long_queue(40);
        press(&mut state, 'l');
        let top = screen_live(&mut state, 80, 12); // establishes the window at the top, scroll 0
        assert!(
            top.contains("Track 1 ") && top.contains("Track 5 "),
            "{top}"
        );
        assert!(
            !top.contains("Track 6 "),
            "5 rows fit at this height:\n{top}"
        );

        for _ in 0..5 {
            press(&mut state, 'j');
        }
        // The cursor (now on row 5, Track 6) has just crossed the bottom edge of the 5-row
        // window that showed rows 0-4: the window must move by exactly one, not jump to keep the
        // cursor pinned to the bottom row the way the old `first_visible` did.
        let scrolled = screen_live(&mut state, 80, 12);
        assert!(scrolled.contains("Track 2 "), "{scrolled}");
        assert!(scrolled.contains("Track 6 "), "{scrolled}");
        assert!(!scrolled.contains("Track 1 "), "{scrolled}");

        press(&mut state, 'k'); // row 4 (Track 5): still inside the window, must not move it
        let held = screen_live(&mut state, 80, 12);
        assert!(held.contains("Track 2 "), "{held}");

        for _ in 0..4 {
            press(&mut state, 'k');
        }
        // The cursor (now on row 0, Track 1) has crossed the window's top edge: moves by one.
        let back = screen_live(&mut state, 80, 12);
        assert!(back.contains("Track 1 "), "{back}");
    }

    #[test]
    fn a_taller_terminal_shows_more_above_not_dead_space_below() {
        let mut state = long_queue(40);
        press(&mut state, 'l');
        press(&mut state, 'G');
        screen_live(&mut state, 80, 12); // window at the end: Track 36-40 (5 rows fit)
        // At the same scroll, a much taller panel (23 rows) would run 18 rows past the end of
        // the 40-track queue -- `keep_in_view`'s own clamp must pull the window back up so the
        // last track still lands on the last row, instead of leaving that much dead space below
        // it the way a window that only ever grows downward would.
        let taller = screen_live(&mut state, 80, 30);
        assert!(taller.contains("Track 40"), "{taller}");
        assert!(
            taller.contains("Track 18"),
            "the window grew upward to fill the taller panel:\n{taller}"
        );
    }

    #[test]
    fn removing_entries_pulls_the_window_back() {
        use phonia_ipc::{Queue, Repeat};
        let mut state = long_queue(40);
        press(&mut state, 'l');
        press(&mut state, 'G');
        screen_live(&mut state, 80, 12);
        let shorter: Vec<_> = state.queue.as_ref().unwrap().items[..10].to_vec();
        update(
            &mut state,
            Msg::Daemon(phonia_ipc::Event::QueueChanged {
                queue: Queue {
                    version: 3,
                    order: shorter.iter().map(|item| item.id).collect(),
                    items: shorter,
                    current: None,
                    shuffle: false,
                    repeat: Repeat::Off,
                    autoplay: false,
                },
            }),
        );
        let after = screen_live(&mut state, 80, 12);
        assert!(
            after.contains("Track 10"),
            "the last remaining track is on screen, no gap below it:\n{after}"
        );
    }

    #[test]
    fn the_queue_keeps_its_window_when_focus_leaves() {
        let mut state = long_queue(40);
        press(&mut state, 'l');
        press(&mut state, 'G');
        let focused = screen_live(&mut state, 80, 12);
        assert!(focused.contains("Track 40"), "{focused}");
        press(&mut state, 'h'); // focus back to the sidebar
        let unfocused = screen_live(&mut state, 80, 12);
        assert!(
            unfocused.contains("Track 40"),
            "losing focus must not snap the window back to the top:\n{unfocused}"
        );
    }

    #[test]
    fn the_cursor_row_is_highlighted_only_while_the_list_has_the_focus() {
        let mut state = long_queue(3);
        let theme = Theme::new(false);
        let has_reverse_row = |state: &State| {
            let mut terminal = Terminal::new(TestBackend::new(60, 14)).unwrap();
            terminal
                .draw(|frame| {
                    draw(state, &theme, &Covers::disabled(), frame);
                })
                .unwrap();
            let buffer = terminal.backend().buffer().clone();
            (0..14).any(|y| {
                (14..40).any(|x| {
                    buffer[(x, y)]
                        .modifier
                        .contains(ratatui::style::Modifier::REVERSED)
                })
            })
        };
        assert!(
            !has_reverse_row(&state),
            "focus is on the sidebar: no cursor row"
        );
        press(&mut state, 'l');
        assert!(
            has_reverse_row(&state),
            "focus is on the list: the cursor row shows"
        );
    }

    #[test]
    fn a_marked_block_is_highlighted_whole_and_keeps_the_playing_marker() {
        let mut state = long_queue(5);
        let mut queue = state.queue.clone().unwrap();
        queue.current = Some(phonia_ipc::ItemId(2));
        update(
            &mut state,
            Msg::Daemon(phonia_ipc::Event::QueueChanged { queue }),
        );
        press(&mut state, 'l');
        press(&mut state, 'j');
        press(&mut state, 'V');
        press(&mut state, 'j');
        press(&mut state, 'j');

        let theme = Theme::new(false);
        let mut terminal = Terminal::new(TestBackend::new(60, 14)).unwrap();
        terminal
            .draw(|frame| {
                draw(&state, &theme, &Covers::disabled(), frame);
            })
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        let reversed_rows = (0..14)
            .filter(|&y| {
                (14..40).any(|x| {
                    buffer[(x, y)]
                        .modifier
                        .contains(ratatui::style::Modifier::REVERSED)
                })
            })
            .count();
        assert_eq!(reversed_rows, 3, "the whole block is highlighted");

        let text = screen(&state, 60, 14);
        assert!(
            text.contains(">  2."),
            "the playing marker survives:\n{text}"
        );
    }

    #[test]
    fn the_areas_do_not_overlap_and_fill_the_screen() {
        let area = Rect::new(0, 0, 80, 24);
        let a = areas(area, None);
        assert_eq!(a.sidebar.width, SIDEBAR_WIDTH);
        assert_eq!(a.sidebar.width + a.main.width, area.width);
        assert_eq!(a.sidebar.height + a.bar.height, area.height);
        assert_eq!(a.bar.y, a.sidebar.height);
        assert_eq!(a.main.x, a.sidebar.right());
        // Narrow: the sections list gives all its width to the panel.
        let a = areas(Rect::new(0, 0, NARROW_COLUMNS - 1, 24), None);
        assert_eq!(a.sidebar.width, 0);
        assert_eq!(a.main.width, NARROW_COLUMNS - 1);
    }

    fn with_size(columns: u16, rows: u16) -> State {
        let mut state = State::default();
        update(&mut state, Msg::Resize(columns, rows));
        state
    }

    #[test]
    fn below_sixty_columns_the_sections_list_gives_its_width_to_the_panel() {
        let screen = screen(&with_size(59, 24), 59, 24);
        assert!(!screen.contains(" 1 Home"), "{screen}");
        assert!(!screen.contains("phonia "), "{screen}");
        assert_eq!(areas(Rect::new(0, 0, 59, 24), None).main.width, 59);
    }

    #[test]
    fn the_sections_list_is_still_there_at_sixty_columns() {
        let screen = screen(&with_size(60, 24), 60, 24);
        assert!(screen.contains(" 1 Home"), "{screen}");
        assert_eq!(
            areas(Rect::new(0, 0, 60, 24), None).sidebar.width,
            SIDEBAR_WIDTH
        );
    }

    #[test]
    fn the_panel_keeps_the_focus_when_a_resize_takes_the_sections_list_away() {
        let mut state = State {
            focus: Focus::Sidebar,
            ..State::default()
        };
        update(&mut state, Msg::Resize(50, 24));
        assert_eq!(state.focus, Focus::Main);
    }

    #[test]
    fn the_focus_does_not_move_onto_a_sections_list_that_is_not_there() {
        let tab = KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE);
        // Control: with the list on screen, both keys do reach it.
        let mut wide = with_size(80, 24);
        wide.focus = Focus::Main;
        update(&mut wide, Msg::Key(tab));
        assert_eq!(wide.focus, Focus::Sidebar);
        let mut narrow = with_size(50, 24);
        narrow.focus = Focus::Main;
        update(&mut narrow, Msg::Key(tab));
        assert_eq!(narrow.focus, Focus::Main);
        press(&mut narrow, 'h');
        assert_eq!(narrow.focus, Focus::Main);
    }

    #[test]
    fn with_no_sections_list_the_digits_still_switch_section() {
        let mut state = with_size(50, 24);
        press(&mut state, '3');
        assert_eq!(state.section(), Section::Search);
    }

    #[test]
    fn a_terminal_below_the_floor_says_so_and_still_says_how_to_quit() {
        let mut state = with_size(30, 8);
        state.help = true;
        let screen = screen(&state, 30, 8);
        assert!(screen.contains("Terminal too small."), "{screen}");
        // It wraps at 30 columns, so the two halves are on different lines.
        assert!(screen.contains("phonia needs 40x10;"), "{screen}");
        assert!(screen.contains("30x8."), "{screen}");
        assert!(screen.contains("q quit"), "{screen}");
        assert!(!screen.contains("? help"), "{screen}");
    }

    #[test]
    fn at_eighty_by_twenty_four_every_panel_border_and_the_quit_key_are_on_screen() {
        let screen = screen(&with_size(80, 24), 80, 24);
        assert_eq!(screen.matches('\u{250c}').count(), 2, "{screen}");
        assert_eq!(screen.matches('\u{2518}').count(), 2, "{screen}");
        assert!(screen.contains("q quit"), "{screen}");
    }

    #[test]
    fn terminals_too_small_for_the_layout_do_not_panic() {
        let mut state = State::default();
        for (w, h) in [
            (0, 0),
            (1, 1),
            (5, 2),
            (13, 3),
            (14, 3),
            (20, 4),
            (39, 24),
            (40, 24),
            (59, 24),
            (60, 24),
            (80, 9),
            (80, 10),
        ] {
            let _ = screen(&state, w, h);
            state.help = true;
            let _ = screen(&state, w, h);
            state.help = false;
        }
    }

    #[test]
    fn a_marked_block_of_search_tracks_is_highlighted() {
        let mut state = with_results();
        state.focus = Focus::Main;
        press(&mut state, 'V');
        press(&mut state, 'j');

        let theme = Theme::new(false);
        let mut terminal = Terminal::new(TestBackend::new(70, 14)).unwrap();
        terminal
            .draw(|frame| {
                draw(&state, &theme, &Covers::disabled(), frame);
            })
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        let reversed_rows = (0..14)
            .filter(|&y| {
                (0..70).any(|x| {
                    buffer[(x, y)]
                        .modifier
                        .contains(ratatui::style::Modifier::REVERSED)
                })
            })
            .count();
        assert_eq!(reversed_rows, 2, "both marked tracks are highlighted");
    }

    #[test]
    fn the_help_is_painted_over_the_screen_when_it_is_open() {
        let mut state = State::default();
        press(&mut state, '?');
        let screen = screen(&state, 70, 30);
        assert!(screen.contains("Movement"), "{screen}");
    }

    // --- The search section ------------------------------------------------------------------

    fn in_the_search() -> State {
        let mut state = State::default();
        update(
            &mut state,
            Msg::Connected {
                server: phonia_ipc::ServerInfo {
                    name: "phoniad".into(),
                    version: "0.1.0".into(),
                    pid: 1,
                },
                protocol: phonia_ipc::Version { major: 1, minor: 6 },
                capabilities: vec!["catalog".into()],
                status: crate::app::tests_support::status(),
                queue: crate::app::tests_support::queue(),
            },
        );
        press(&mut state, '3');
        state
    }

    /// The search of "korn" done, with two tracks and one album found.
    fn with_results() -> State {
        use crate::app::{Tag, submit_search};
        let mut state = in_the_search();
        submit_search(&mut state, "korn");
        let generation = state.search.generation;
        let track = |id: &str, title: &str| phonia_ipc::TrackSummary {
            id: id.into(),
            title: title.into(),
            version: None,
            artists: vec![phonia_ipc::ArtistRef {
                id: "780".into(),
                name: "Korn".into(),
            }],
            album: Some(phonia_ipc::AlbumRef {
                id: "9".into(),
                title: "Issues".into(),
                cover: None,
            }),
            duration_ms: Some(271_000),
            explicit: false,
            track_number: None,
            volume_number: None,
            quality: Some(phonia_ipc::Quality::Hires),
            streamable: true,
        };
        update(
            &mut state,
            Msg::Response {
                tag: Tag::Search { generation },
                result: Ok(phonia_ipc::Payload::SearchResults {
                    query: "korn".into(),
                    tracks: Some(phonia_ipc::Page {
                        items: vec![track("1", "Falling Away from Me"), track("2", "Dead")],
                        total: 123,
                        offset: 0,
                    }),
                    albums: Some(phonia_ipc::Page {
                        items: vec![phonia_ipc::AlbumSummary {
                            id: "9".into(),
                            title: "Issues".into(),
                            version: None,
                            artists: vec![phonia_ipc::ArtistRef {
                                id: "780".into(),
                                name: "Korn".into(),
                            }],
                            release_date: Some("1999-11-16".into()),
                            track_count: Some(16),
                            duration_ms: None,
                            explicit: true,
                            quality: Some(phonia_ipc::Quality::Hires),
                            kind: None,
                            copyright: None,
                            cover: None,
                        }],
                        total: 20,
                        offset: 0,
                    }),
                    artists: Some(phonia_ipc::Page {
                        items: vec![],
                        total: 0,
                        offset: 0,
                    }),
                    playlists: None,
                }),
            },
        );
        state
    }

    #[test]
    fn before_a_search_the_section_invites_to_start_one() {
        let text = screen(&in_the_search(), 80, 14);
        assert!(text.contains("Press / to search TIDAL."), "{text}");
        assert!(
            text.contains("Tracks") && text.contains("Playlists"),
            "{text}"
        );
    }

    #[test]
    fn what_is_typed_shows_after_the_prompt_with_the_cursor_at_its_end() {
        let mut state = in_the_search();
        press(&mut state, '/');
        for c in "korn".chars() {
            press(&mut state, c);
        }
        let mut terminal = Terminal::new(TestBackend::new(80, 14)).unwrap();
        terminal
            .draw(|frame| {
                draw(&state, &Theme::new(false), &Covers::disabled(), frame);
            })
            .unwrap();
        let cursor = terminal.get_cursor_position().unwrap();
        // The sidebar (14) and the panel's border (1), then "/ " and four letters, on the first
        // row inside the border.
        assert_eq!((cursor.x, cursor.y), (14 + 1 + 2 + 4, 1));
        let text = screen(&state, 80, 14);
        assert!(text.contains("/ korn"), "{text}");
    }

    #[test]
    fn a_search_under_way_says_so() {
        let mut state = in_the_search();
        crate::app::submit_search(&mut state, "korn");
        let text = screen(&state, 80, 14);
        assert!(text.contains("Searching..."), "{text}");
        assert!(text.contains("/ "), "{text}");
    }

    #[test]
    fn a_failure_is_shown_where_the_results_would_be() {
        let mut state = in_the_search();
        crate::app::submit_search(&mut state, "korn");
        let generation = state.search.generation;
        update(
            &mut state,
            Msg::Response {
                tag: crate::app::Tag::Search { generation },
                result: Err("not logged in to TIDAL (no session): run `phonia login`".into()),
            },
        );
        let text = screen(&state, 100, 14);
        assert!(text.contains("run `phonia login`"), "{text}");
    }

    #[test]
    fn the_highlight_still_shows_after_the_cursor_moves_off_the_playing_track() {
        use phonia_ipc::Track;
        let mut state = with_results();
        state.status = Some(crate::app::tests_support::status());
        state.status.as_mut().unwrap().track = Some(Track {
            item_id: None,
            source: Some("tidal:1".into()),
            title: Some("Falling Away from Me".into()),
            artist: Some("Korn".into()),
            duration_ms: None,
            quality: None,
            cover: None,
            replay_gain: None,
        });

        let theme = Theme::new(true);
        let mut terminal = Terminal::new(TestBackend::new(120, 14)).unwrap();
        terminal
            .draw(|frame| {
                draw(&state, &theme, &Covers::disabled(), frame);
            })
            .unwrap();
        press(&mut state, 'l');
        press(&mut state, 'j');
        terminal
            .draw(|frame| {
                draw(&state, &theme, &Covers::disabled(), frame);
            })
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        let (x, y) = (0..14)
            .find_map(|y| {
                let row: String = (0..120).map(|x| buffer[(x, y)].symbol()).collect();
                row.find("1. Korn - Falling").map(|x| (x as u16, y))
            })
            .unwrap();
        assert_eq!(
            buffer[(x, y)].style().fg,
            theme.accent.fg,
            "still highlighted once the cursor has moved off it"
        );
    }

    #[test]
    fn the_track_playing_is_highlighted_among_the_search_results() {
        use phonia_ipc::Track;
        let mut state = with_results();
        state.status = Some(crate::app::tests_support::status());
        state.status.as_mut().unwrap().track = Some(Track {
            item_id: None,
            source: Some("tidal:2".into()),
            title: Some("Dead".into()),
            artist: Some("Korn".into()),
            duration_ms: None,
            quality: None,
            cover: None,
            replay_gain: None,
        });

        let theme = Theme::new(true);
        let mut terminal = Terminal::new(TestBackend::new(120, 14)).unwrap();
        terminal
            .draw(|frame| {
                draw(&state, &theme, &Covers::disabled(), frame);
            })
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        let row_fg = |needle: &str| {
            let (x, y) = (0..14)
                .find_map(|y| {
                    let row: String = (0..120).map(|x| buffer[(x, y)].symbol()).collect();
                    row.find(needle).map(|x| (x as u16, y))
                })
                .unwrap_or_else(|| panic!("{needle:?} not found on screen"));
            buffer[(x, y)].style().fg
        };
        assert_eq!(
            row_fg("2. Korn - Dead"),
            theme.accent.fg,
            "the track playing"
        );
        assert_ne!(
            row_fg("1. Korn - Falling"),
            theme.accent.fg,
            "a different track, not highlighted"
        );
        let text = (0..14)
            .map(|y| {
                (0..120)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            text.contains(">   2. Korn - Dead"),
            "the same marker the queue uses for its current entry: {text}"
        );
        assert!(
            text.contains("    1. Korn - Falling"),
            "no marker on a track that is not playing: {text}"
        );
    }

    #[test]
    fn the_album_playing_is_marked_in_the_search_results() {
        use phonia_ipc::Track;
        let mut state = with_results();
        state.search.albums.items[0].cover = Some("cover-9".into());
        state.status = Some(crate::app::tests_support::status());
        state.status.as_mut().unwrap().track = Some(Track {
            item_id: None,
            source: Some("tidal:1".into()),
            title: Some("Falling Away from Me".into()),
            artist: Some("Korn".into()),
            duration_ms: None,
            quality: None,
            cover: Some("cover-9".into()),
            replay_gain: None,
        });
        press(&mut state, ']'); // Albums
        let text = screen(&state, 120, 14);
        assert!(text.contains(">   1. Korn - Issues"), "{text}");
    }

    #[test]
    fn the_results_are_listed_with_the_counts_in_the_tabs() {
        let state = with_results();
        let text = screen(&state, 120, 14);
        assert!(text.contains("Tracks (123)"), "{text}");
        assert!(text.contains("Albums (20)"), "{text}");
        assert!(text.contains("Artists (0)"), "{text}");
        assert!(
            text.contains("1. Korn - Falling Away from Me - Issues - 4:31 - hires"),
            "{text}"
        );
        assert!(text.contains("2. Korn - Dead"), "{text}");
    }

    #[test]
    fn another_tab_shows_its_own_list_and_an_empty_one_says_nothing_was_found() {
        let mut state = with_results();
        press(&mut state, ']');
        let text = screen(&state, 120, 14);
        assert!(
            text.contains("1. Korn - Issues - 1999 - 16 tracks - hires - explicit"),
            "{text}"
        );
        assert!(!text.contains("Falling Away from Me"), "{text}");

        press(&mut state, ']');
        let text = screen(&state, 120, 14);
        assert!(text.contains("No artists for \"korn\"."), "{text}");
    }

    fn in_the_library() -> State {
        let mut state = State::default();
        update(
            &mut state,
            Msg::Connected {
                server: phonia_ipc::ServerInfo {
                    name: "phoniad".into(),
                    version: "0.1.0".into(),
                    pid: 1,
                },
                protocol: phonia_ipc::Version { major: 1, minor: 6 },
                capabilities: vec!["catalog".into()],
                status: crate::app::tests_support::status(),
                queue: crate::app::tests_support::queue(),
            },
        );
        press(&mut state, '4');
        state
    }

    /// The library loaded: one favorite track, one favorite album, one playlist.
    fn with_library() -> State {
        use crate::app::Tag;
        let mut state = in_the_library();
        update(
            &mut state,
            Msg::Response {
                tag: Tag::Library { generation: 0 },
                result: Ok(phonia_ipc::Payload::Library {
                    favorite_tracks: phonia_ipc::Page {
                        items: vec![phonia_ipc::TrackSummary {
                            id: "1".into(),
                            title: "Freak On a Leash".into(),
                            version: None,
                            artists: vec![phonia_ipc::ArtistRef {
                                id: "780".into(),
                                name: "Korn".into(),
                            }],
                            album: None,
                            duration_ms: Some(212_000),
                            explicit: false,
                            track_number: None,
                            volume_number: None,
                            quality: Some(phonia_ipc::Quality::Hires),
                            streamable: true,
                        }],
                        total: 42,
                        offset: 0,
                    },
                    favorite_albums: phonia_ipc::Page {
                        items: vec![phonia_ipc::AlbumSummary {
                            id: "9".into(),
                            title: "Issues".into(),
                            version: None,
                            artists: vec![],
                            release_date: Some("1999-11-16".into()),
                            track_count: Some(16),
                            duration_ms: None,
                            explicit: false,
                            quality: None,
                            kind: None,
                            copyright: None,
                            cover: None,
                        }],
                        total: 1,
                        offset: 0,
                    },
                    my_playlists: phonia_ipc::Page {
                        items: vec![],
                        total: 0,
                        offset: 0,
                    },
                }),
            },
        );
        update(
            &mut state,
            Msg::Response {
                tag: Tag::LibraryPlaylists { generation: 0 },
                result: Ok(phonia_ipc::Payload::PlaylistFolder {
                    folder: None,
                    page: phonia_ipc::Page {
                        items: vec![phonia_ipc::FolderEntry::Playlist(
                            phonia_ipc::PlaylistSummary {
                                id: "p-1".into(),
                                title: "Road trip".into(),
                                creator: None,
                                description: None,
                                track_count: Some(10),
                                duration_ms: None,
                                cover: None,
                            },
                        )],
                        total: 1,
                        offset: 0,
                    },
                }),
            },
        );
        update(
            &mut state,
            Msg::Response {
                tag: Tag::LibraryArtists { generation: 0 },
                result: Ok(phonia_ipc::Payload::Artists {
                    from: phonia_ipc::ArtistListRef::FavoriteArtists,
                    page: phonia_ipc::Page {
                        items: vec![phonia_ipc::ArtistSummary {
                            id: "780".into(),
                            name: "Korn".into(),
                            picture: None,
                        }],
                        total: 1,
                        offset: 0,
                    },
                }),
            },
        );
        state
    }

    #[test]
    fn before_the_library_loads_it_says_so() {
        let text = screen(&in_the_library(), 100, 14);
        assert!(text.contains("Loading..."), "{text}");
        assert!(
            text.contains("Favorite tracks") && text.contains("Your playlists"),
            "{text}"
        );
    }

    #[test]
    fn a_library_without_a_catalog_says_why_instead_of_loading_forever() {
        let mut state = State::default();
        update(
            &mut state,
            Msg::Connected {
                server: phonia_ipc::ServerInfo {
                    name: "phoniad".into(),
                    version: "0.1.0".into(),
                    pid: 1,
                },
                protocol: phonia_ipc::Version { major: 1, minor: 6 },
                capabilities: vec![],
                status: crate::app::tests_support::status(),
                queue: crate::app::tests_support::queue(),
            },
        );
        press(&mut state, '4');
        let text = screen(&state, 80, 14);
        assert!(text.contains("no TIDAL login"), "{text}");
    }

    #[test]
    fn the_librarys_lists_are_shown_with_counts_in_the_tabs() {
        let state = with_library();
        let text = screen(&state, 120, 14);
        assert!(text.contains("Favorite tracks (42)"), "{text}");
        assert!(text.contains("Favorite albums (1)"), "{text}");
        assert!(text.contains("Favorite artists (1)"), "{text}");
        assert!(text.contains("Your playlists (1)"), "{text}");
        assert!(text.contains("1. Korn - Freak On a Leash"), "{text}");
    }

    #[test]
    fn a_narrow_panel_collapses_the_librarys_tabs_to_the_one_being_shown() {
        // `tabs_line` has its own unit tests; this one pins that `draw_tabs` hands it the panel's
        // own width rather than the terminal's -- the mistake #175 part 1 was about.
        let state = with_library();
        let narrow = screen(&state, 60, 14);
        assert!(narrow.contains('\u{2039}'), "{narrow}");
        assert!(!narrow.contains("Favorite albums"), "{narrow}");
        // Still one row: the list underneath did not move.
        assert!(narrow.contains("Freak On a Leash"), "{narrow}");
    }

    #[test]
    fn the_favorite_artists_tab_lists_them_and_opens_one() {
        use crate::app::Tag;
        let mut state = with_library();
        press(&mut state, 'l');
        press(&mut state, ']'); // favorite albums
        press(&mut state, ']'); // favorite artists
        let text = screen(&state, 120, 14);
        assert!(text.contains("1. Korn"), "{text}");
        let (tag, _) = tagged_request(press_key(&mut state, KeyCode::Enter));
        assert!(matches!(tag, Tag::View { .. }));
        let text = screen(&state, 100, 14);
        assert!(text.contains("Library \u{203a} Korn"), "{text}");
    }

    #[test]
    fn opening_an_album_from_the_library_shows_its_tracks() {
        use crate::app::Tag;
        let mut state = with_library();
        press(&mut state, 'l');
        press(&mut state, ']'); // favorite albums
        let (tag, _) = tagged_request(press_key(&mut state, KeyCode::Enter));
        assert!(matches!(tag, Tag::View { .. }));
        let text = screen(&state, 100, 14);
        assert!(text.contains("Library \u{203a} Issues"), "{text}");
        assert!(text.contains("Loading..."), "{text}");
    }

    #[test]
    fn a_sub_folder_shows_its_own_breadcrumb_and_tells_a_folder_row_from_a_playlist_row() {
        use crate::app::Tag;
        let mut state = in_the_library();
        update(
            &mut state,
            Msg::Response {
                tag: Tag::Library { generation: 0 },
                result: Ok(phonia_ipc::Payload::Library {
                    favorite_tracks: phonia_ipc::Page {
                        items: vec![],
                        total: 0,
                        offset: 0,
                    },
                    favorite_albums: phonia_ipc::Page {
                        items: vec![],
                        total: 0,
                        offset: 0,
                    },
                    my_playlists: phonia_ipc::Page {
                        items: vec![],
                        total: 0,
                        offset: 0,
                    },
                }),
            },
        );
        update(
            &mut state,
            Msg::Response {
                tag: Tag::LibraryPlaylists { generation: 0 },
                result: Ok(phonia_ipc::Payload::PlaylistFolder {
                    folder: None,
                    page: phonia_ipc::Page {
                        items: vec![phonia_ipc::FolderEntry::Folder {
                            id: "f1".into(),
                            name: "Moods".into(),
                            item_count: 1,
                        }],
                        total: 1,
                        offset: 0,
                    },
                }),
            },
        );
        press(&mut state, 'l');
        press(&mut state, ']'); // favorite albums
        press(&mut state, ']'); // favorite artists
        press(&mut state, ']'); // playlists (the root of "My Collection")
        let text = screen(&state, 100, 14);
        assert!(text.contains("Moods/ (1 item)"), "root row: {text}");

        let (tag, request) = tagged_request(press_key(&mut state, KeyCode::Enter));
        assert_eq!(
            request,
            phonia_ipc::Request::PlaylistFolder {
                folder: Some("f1".into()),
                offset: 0,
                limit: Some(crate::library::PAGE_SIZE),
            }
        );
        let text = screen(&state, 100, 14);
        assert!(text.contains("Library \u{203a} Moods"), "{text}");
        assert!(text.contains("Loading..."), "{text}");

        update(
            &mut state,
            Msg::Response {
                tag,
                result: Ok(phonia_ipc::Payload::PlaylistFolder {
                    folder: Some("f1".into()),
                    page: phonia_ipc::Page {
                        items: vec![phonia_ipc::FolderEntry::Playlist(
                            phonia_ipc::PlaylistSummary {
                                id: "p-inside".into(),
                                title: "Dark Jazz".into(),
                                creator: None,
                                description: None,
                                track_count: Some(75),
                                duration_ms: None,
                                cover: None,
                            },
                        )],
                        total: 1,
                        offset: 0,
                    },
                }),
            },
        );
        let text = screen(&state, 100, 14);
        assert!(text.contains("Dark Jazz"), "{text}");
        assert!(
            !text.contains("item)"),
            "no folder row left to show: {text}"
        );
    }

    #[test]
    fn the_row_under_the_cursor_is_highlighted_only_when_the_list_has_the_focus_and_no_typing() {
        let theme = Theme::new(false);
        let reversed_rows = |state: &State| {
            let mut terminal = Terminal::new(TestBackend::new(100, 14)).unwrap();
            terminal
                .draw(|frame| {
                    draw(state, &theme, &Covers::disabled(), frame);
                })
                .unwrap();
            let buffer = terminal.backend().buffer().clone();
            (0..14)
                .filter(|y| {
                    (16..60).any(|x| {
                        buffer[(x, *y)]
                            .modifier
                            .contains(ratatui::style::Modifier::REVERSED)
                    })
                })
                .count()
        };
        let mut state = with_results();
        press(&mut state, 'l');
        assert_eq!(reversed_rows(&state), 1, "the list has the focus");
        press(&mut state, '/');
        assert_eq!(reversed_rows(&state), 0, "typing: no row is selected");
        update(
            &mut state,
            Msg::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
        );
        press(&mut state, 'h');
        assert_eq!(reversed_rows(&state), 0, "the focus is on the sidebar");
    }

    #[test]
    fn a_narrow_terminal_does_not_break_the_search_screen() {
        let mut state = with_results();
        press(&mut state, '/');
        for (w, h) in [(0, 0), (1, 1), (16, 4), (20, 5), (40, 8)] {
            let _ = screen(&state, w, h);
        }
    }

    #[test]
    fn a_notice_shows_in_the_bar_and_an_error_takes_its_place() {
        let mut state = connected();
        state.notice = Some("Added 12 tracks".into());
        let text = screen(&state, 100, 12);
        assert!(text.contains("Added 12 tracks"), "{text}");
        assert!(
            !text.contains("Nothing playing"),
            "the notice replaces the status line:\n{text}"
        );

        state.last_error = Some("TIDAL has no such item".into());
        let text = screen(&state, 100, 12);
        assert!(
            text.contains("Could not do that: TIDAL has no such item"),
            "{text}"
        );
        assert!(!text.contains("Added 12 tracks"), "{text}");
    }

    fn tagged_request(effects: crate::app::Effects) -> (crate::app::Tag, phonia_ipc::Request) {
        match effects.commands.as_slice() {
            [crate::app::Cmd::Request { tag, request }] => (*tag, request.clone()),
            other => panic!("expected one tagged request, got {other:?}"),
        }
    }

    /// The album from `with_results` opened and loaded with three tracks, the second not
    /// streamable, and the cursor on the first.
    fn open_album_view() -> State {
        use crate::app::Tag;
        let mut state = with_results();
        press(&mut state, 'l'); // give the results the focus, so Enter can open one
        press(&mut state, ']'); // Albums
        let (tag, _) = tagged_request(press_key(&mut state, KeyCode::Enter));
        let Tag::View { serial } = tag else {
            panic!("not a view tag")
        };
        let track =
            |id: &str, title: &str, number: u32, streamable: bool| phonia_ipc::TrackSummary {
                id: id.into(),
                title: title.into(),
                version: None,
                artists: vec![],
                album: None,
                duration_ms: Some(75_000),
                explicit: false,
                track_number: Some(number),
                volume_number: Some(1),
                quality: Some(phonia_ipc::Quality::Hires),
                streamable,
            };
        update(
            &mut state,
            Msg::Response {
                tag: Tag::View { serial },
                result: Ok(phonia_ipc::Payload::Tracks {
                    from: phonia_ipc::CatalogRef::Album { id: "9".into() },
                    page: phonia_ipc::Page {
                        items: vec![
                            phonia_ipc::TrackSummary {
                                album: Some(phonia_ipc::AlbumRef {
                                    id: "9".into(),
                                    title: "Life Is Peachy".into(),
                                    cover: None,
                                }),
                                ..track("1", "Dead", 1, true)
                            },
                            track("2", "Trash", 2, false),
                            track("3", "4U", 3, true),
                        ],
                        total: 3,
                        offset: 0,
                    },
                }),
            },
        );
        state
    }

    #[test]
    fn opening_an_album_shows_its_header_before_the_tracks_have_loaded() {
        let mut state = with_results();
        press(&mut state, 'l');
        press(&mut state, ']');
        let _ = tagged_request(press_key(&mut state, KeyCode::Enter));
        let text = screen(&state, 100, 14);
        assert!(text.contains("Search \u{203a} Issues"), "{text}");
        assert!(
            text.contains("Korn - Issues"),
            "the header, known at once: {text}"
        );
        assert!(text.contains("Loading..."), "{text}");
    }

    #[test]
    fn an_albums_cover_reserves_room_beside_the_header_and_draws_once_its_ready() {
        use crate::browse::{Header, TrackListView, View};
        use crate::covers::{self, Outcome};
        use ratatui_image::Resize;
        use ratatui_image::picker::Picker;

        let album = phonia_ipc::AlbumSummary {
            id: "9".into(),
            title: "Issues".into(),
            version: None,
            artists: vec![phonia_ipc::ArtistRef {
                id: "780".into(),
                name: "Korn".into(),
            }],
            release_date: None,
            track_count: None,
            duration_ms: None,
            explicit: false,
            quality: None,
            kind: None,
            copyright: None,
            cover: Some("3c6247c7-d0d7-4978-91b1-0bddc13f45b5".into()),
        };
        let mut state = State::default();
        press(&mut state, '3'); // Search
        state.search_views.push(
            0,
            View::TrackList(TrackListView::new(
                phonia_ipc::CatalogRef::Album { id: "9".into() },
                Header::Album(album.clone()),
            )),
        );

        let (width, height) = (100, 30);
        let theme = Theme::new(false);
        let main = areas(Rect::new(0, 0, width, height), None).main;
        let inner = panel("x", false, &theme).inner(main);
        let picker = Picker::halfblocks();
        let cells = covers::cover_size(inner, picker.font_size()).unwrap();
        let url = covers::cover_url(&Header::Album(album), cells, picker.font_size()).unwrap();

        let mut covers = Covers::new(Some(picker.clone()));
        covers.start(&url, cells);
        let image = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            u32::from(cells.width) * 10,
            u32::from(cells.height) * 20,
            image::Rgb([220, 20, 20]),
        ));
        let protocol = picker
            .new_protocol(image, cells, Resize::default())
            .unwrap();
        covers.finish(
            url,
            cells,
            Outcome::Ready {
                protocol,
                bytes: std::sync::Arc::new(vec![]),
            },
        );

        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| {
                draw(&state, &theme, &covers, frame);
            })
            .unwrap();
        let buffer = terminal.backend().buffer().clone();

        // Somewhere in the reserved area a cell carries a real color. Not `style().fg.is_some()`,
        // which `Cell::style` makes true for every cell, drawn or blank (#175).
        let drawn = (inner.y..inner.y + cells.height).any(|y| {
            (inner.x..inner.x + cells.width).any(|x| {
                let cell = &buffer[(x, y)];
                cell.fg != ratatui::style::Color::Reset || cell.bg != ratatui::style::Color::Reset
            })
        });
        assert!(drawn, "no cover pixels found in the reserved area");

        // The header's own text is still shown, to the right of the cover, not under it.
        let text = (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("Korn - Issues"), "{text}");
    }

    /// An album with a cover id open on the Search section, for the cover tests below.
    fn state_with_an_open_album() -> State {
        use crate::browse::{Header, TrackListView, View};
        let mut state = State::default();
        press(&mut state, '3'); // Search
        state.search_views.push(
            0,
            View::TrackList(TrackListView::new(
                phonia_ipc::CatalogRef::Album { id: "9".into() },
                Header::Album(phonia_ipc::AlbumSummary {
                    id: "9".into(),
                    title: "Issues".into(),
                    version: None,
                    artists: vec![],
                    release_date: None,
                    track_count: None,
                    duration_ms: None,
                    explicit: false,
                    quality: None,
                    kind: None,
                    copyright: None,
                    cover: Some("3c6247c7-d0d7-4978-91b1-0bddc13f45b5".into()),
                }),
            )),
        );
        state
    }

    /// What the run loop does for a screen of `width` x `height`, minus the network: asks for the
    /// cover the way `maybe_fetch_cover` does, encodes a synthetic image for it, then draws, and
    /// reports whether any cell of the cover's rectangle was touched. The screen is returned too,
    /// for the failure message.
    fn cover_shows_at(
        state: &State,
        covers: &mut Covers,
        width: u16,
        height: u16,
    ) -> (bool, String) {
        let full = Rect::new(0, 0, width, height);
        // What the draw computes, spelled out rather than shared: the fetch must match it.
        let cover = playback_cover(state, full);
        let inner = panel("x", false, &Theme::new(false)).inner(areas(full, cover.as_ref()).main);
        let wanted =
            covers::wanted(state, covers, content_area(state, full)).expect("a cover is wanted");
        if covers.start(&wanted.url, wanted.cells) {
            let picker = covers.picker().unwrap().clone();
            let image = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
                u32::from(wanted.cells.width) * 10,
                u32::from(wanted.cells.height) * 20,
                image::Rgb([220, 20, 20]),
            ));
            let protocol = picker
                .new_protocol(image, wanted.cells, ratatui_image::Resize::default())
                .unwrap();
            covers.finish(
                wanted.url,
                wanted.cells,
                covers::Outcome::Ready {
                    protocol,
                    bytes: std::sync::Arc::new(vec![]),
                },
            );
        }
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| {
                draw(state, &Theme::new(false), covers, frame);
            })
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        // The rectangle the draw reserved for the cover (from its own measure, not the fetch's),
        // and a drawn cover colours its cells; a blank one keeps the terminal's own `Reset`.
        let reserved = covers::cover_size(inner, covers.picker().unwrap().font_size()).unwrap();
        let drawn = (inner.y..inner.y + reserved.height).any(|y| {
            (inner.x..inner.x + reserved.width).any(|x| {
                let cell = &buffer[(x, y)];
                cell.fg != ratatui::style::Color::Reset || cell.bg != ratatui::style::Color::Reset
            })
        });
        (drawn, screen_with(state, covers, width, height))
    }

    #[test]
    fn the_cover_is_sized_against_the_very_area_the_header_draws_in() {
        let theme = Theme::new(false);
        for section in Section::ALL {
            let mut state = State::default();
            state
                .sidebar
                .select(Section::ALL.iter().position(|s| *s == section).unwrap(), 5);
            assert_eq!(state.section(), section);
            for width in 20..=200 {
                for height in 10..=80 {
                    let full = Rect::new(0, 0, width, height);
                    assert_eq!(
                        content_area(&State::default(), full),
                        panel("x", false, &theme).inner(areas(full, None).main),
                        "{section:?} at {width}x{height}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_cover_shows_at_every_height_the_old_approximation_broke() {
        let state = state_with_an_open_album();
        for height in [26, 27, 29, 30, 32, 33, 35, 36, 38, 39, 41, 42] {
            let mut covers = Covers::new(Some(ratatui_image::picker::Picker::halfblocks()));
            let (drawn, screen) = cover_shows_at(&state, &mut covers, 100, height);
            assert!(drawn, "no cover at height {height}:\n{screen}");
        }
    }

    #[test]
    fn a_tall_terminal_draws_a_bigger_cover_than_a_short_one() {
        let state = state_with_an_open_album();
        let font = ratatui_image::picker::Picker::halfblocks().font_size();
        let mut rows = Vec::new();
        for (width, height) in [(100, 30), (200, 60)] {
            let mut covers = Covers::new(Some(ratatui_image::picker::Picker::halfblocks()));
            let (drawn, screen) = cover_shows_at(&state, &mut covers, width, height);
            assert!(drawn, "no cover at {width}x{height}:\n{screen}");
            rows.push(
                covers::cover_size(
                    content_area(&State::default(), Rect::new(0, 0, width, height)),
                    font,
                )
                .unwrap()
                .height,
            );
        }
        assert!(rows[1] > rows[0], "{rows:?}");
    }

    #[test]
    fn a_cover_still_shows_after_the_terminal_changes_height() {
        let state = state_with_an_open_album();
        let mut covers = Covers::new(Some(ratatui_image::picker::Picker::halfblocks()));
        let (drawn, screen) = cover_shows_at(&state, &mut covers, 100, 30);
        assert!(drawn, "{screen}");
        let (drawn, screen) = cover_shows_at(&state, &mut covers, 100, 40);
        assert!(drawn, "{screen}");
        let (drawn, screen) = cover_shows_at(&state, &mut covers, 100, 30);
        assert!(drawn, "{screen}");
    }

    #[test]
    fn the_cover_keeps_two_columns_from_its_text_and_a_row_from_the_list() {
        let state = state_with_an_open_album();
        let covers = Covers::new(Some(ratatui_image::picker::Picker::halfblocks()));
        let (width, height) = (100, 30);
        let theme = Theme::new(false);
        let inner =
            panel("x", false, &theme).inner(areas(Rect::new(0, 0, width, height), None).main);
        let cells = covers::cover_size(inner, covers.picker().unwrap().font_size()).unwrap();

        let screen = screen_with(&state, &covers, width, height);
        let lines: Vec<&str> = screen.lines().collect();
        // The first column holding anything inside the pane, counted in cells rather than bytes:
        // the panel borders on either side are multi-byte, and are not the pane's to read.
        let first_text_in = |row: u16| {
            lines[usize::from(row)]
                .chars()
                .enumerate()
                .skip(usize::from(inner.x))
                .take(usize::from(inner.width))
                .find(|(_, c)| !c.is_whitespace())
                .map(|(x, _)| x as u16)
        };

        // No image has arrived, so the cover's own cells are blank: the first text on its top row
        // is the header's, and it starts past the gap.
        // Two columns and one row, spelled out rather than read back from the constants, because
        // those are what #188 asks for: a test quoting them passes whatever they become.
        assert_eq!(
            first_text_in(inner.y),
            Some(inner.x + cells.width + 2),
            "{screen}"
        );
        assert_eq!(
            first_text_in(inner.y + cells.height),
            None,
            "the row under the cover is not blank:\n{screen}"
        );
        // And the list does start right after it, so the gap is a gap, not a short pane.
        assert!(
            first_text_in(inner.y + cells.height + 1).is_some(),
            "{screen}"
        );
    }

    #[test]
    fn with_covers_off_or_no_cover_id_the_layout_is_exactly_as_before() {
        use crate::browse::{Header, TrackListView, View};

        let with_cover = |cover: Option<&str>| {
            let mut state = State::default();
            press(&mut state, '3');
            state.search_views.push(
                0,
                View::TrackList(TrackListView::new(
                    phonia_ipc::CatalogRef::Album { id: "9".into() },
                    Header::Album(phonia_ipc::AlbumSummary {
                        id: "9".into(),
                        title: "Issues".into(),
                        version: None,
                        artists: vec![],
                        release_date: None,
                        track_count: None,
                        duration_ms: None,
                        explicit: false,
                        quality: None,
                        kind: None,
                        copyright: None,
                        cover: cover.map(str::to_string),
                    }),
                )),
            );
            state
        };

        // Covers enabled, but this item has no cover id.
        let no_cover_id = screen_with(
            &with_cover(None),
            &Covers::new(Some(ratatui_image::picker::Picker::halfblocks())),
            100,
            30,
        );
        // This item has a cover id, but covers are off.
        let covers_off = screen_with(
            &with_cover(Some("3c6247c7-d0d7-4978-91b1-0bddc13f45b5")),
            &Covers::disabled(),
            100,
            30,
        );
        // Both lay out identically to a plain `Covers::disabled()` screen: the header's own text
        // starts at the same column either way, so nothing reserved room for a cover in either.
        assert_eq!(no_cover_id, screen(&with_cover(None), 100, 30));
        assert_eq!(covers_off, screen(&with_cover(Some("x")), 100, 30));
    }

    /// Like [`screen`], but with the given [`Covers`] instead of a disabled one.
    fn screen_with(state: &State, covers: &Covers, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| {
                draw(state, &Theme::new(false), covers, frame);
            })
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn an_open_album_lists_its_tracks_numbered_with_the_unstreamable_one_dimmed() {
        let state = open_album_view();
        let text = screen(&state, 100, 14);
        assert!(text.contains("1. Dead"), "{text}");
        assert!(text.contains("2. Trash"), "{text}");
        assert!(text.contains("3. 4U"), "{text}");
        assert!(
            !text.contains("Korn, Jonathan"),
            "the row leaves out the artists it already knows: {text}"
        );
    }

    #[test]
    fn the_selected_track_in_an_open_album_is_highlighted() {
        let theme = Theme::new(false);
        let reversed_rows = |state: &State| {
            let mut terminal = Terminal::new(TestBackend::new(100, 14)).unwrap();
            terminal
                .draw(|frame| {
                    draw(state, &theme, &Covers::disabled(), frame);
                })
                .unwrap();
            let buffer = terminal.backend().buffer().clone();
            (0..14)
                .filter(|y| {
                    (16..60).any(|x| {
                        buffer[(x, *y)]
                            .modifier
                            .contains(ratatui::style::Modifier::REVERSED)
                    })
                })
                .count()
        };
        let state = open_album_view();
        assert_eq!(reversed_rows(&state), 1);
    }

    #[test]
    fn the_track_playing_is_marked_in_an_opened_album() {
        use phonia_ipc::Track;
        let mut state = open_album_view();
        state.status = Some(crate::app::tests_support::status());
        state.status.as_mut().unwrap().track = Some(Track {
            item_id: None,
            source: Some("tidal:2".into()),
            title: Some("Trash".into()),
            artist: None,
            duration_ms: None,
            quality: None,
            cover: None,
            replay_gain: None,
        });
        let text = screen(&state, 100, 14);
        assert!(text.contains(">  2. Trash"), "{text}");
        assert!(text.contains("   1. Dead"), "{text}");
    }

    #[test]
    fn an_albums_own_tracks_do_not_repeat_its_title_or_the_one_artist() {
        let state = open_album_view();
        let text = screen(&state, 100, 14);
        let dead_line = text
            .lines()
            .find(|line| line.contains("1. Dead"))
            .expect("the first track's line");
        assert!(
            !dead_line.contains("Life Is Peachy"),
            "the album is already the header: {dead_line}"
        );
    }

    #[test]
    fn a_narrow_terminal_does_not_break_the_album_view() {
        let state = open_album_view();
        for (w, h) in [(0, 0), (1, 1), (16, 4), (20, 5), (40, 8)] {
            let _ = screen(&state, w, h);
        }
    }

    /// A search of "korn" that found one artist, opened, and loaded: two top tracks, one album.
    fn open_artist_view() -> State {
        use crate::app::{Tag, submit_search};
        let mut state = in_the_search();
        submit_search(&mut state, "korn");
        let generation = state.search.generation;
        update(
            &mut state,
            Msg::Response {
                tag: Tag::Search { generation },
                result: Ok(phonia_ipc::Payload::SearchResults {
                    query: "korn".into(),
                    tracks: None,
                    albums: None,
                    artists: Some(phonia_ipc::Page {
                        items: vec![phonia_ipc::ArtistSummary {
                            id: "780".into(),
                            name: "Korn".into(),
                            picture: None,
                        }],
                        total: 1,
                        offset: 0,
                    }),
                    playlists: None,
                }),
            },
        );
        press(&mut state, 'l');
        press(&mut state, ']');
        press(&mut state, ']'); // Artists
        let (tag, _) = tagged_request(press_key(&mut state, KeyCode::Enter));
        let Tag::View { serial } = tag else {
            panic!("not a view tag")
        };
        let track = |id: &str, title: &str| phonia_ipc::TrackSummary {
            id: id.into(),
            title: title.into(),
            version: None,
            artists: vec![],
            album: None,
            duration_ms: Some(75_000),
            explicit: false,
            track_number: None,
            volume_number: None,
            quality: Some(phonia_ipc::Quality::Hires),
            streamable: true,
        };
        update(
            &mut state,
            Msg::Response {
                tag: Tag::View { serial },
                result: Ok(phonia_ipc::Payload::Artist {
                    artist: phonia_ipc::ArtistSummary {
                        id: "780".into(),
                        name: "Korn".into(),
                        picture: None,
                    },
                    bio: Some("A nu metal band.\nMore about it.".into()),
                    top_tracks: phonia_ipc::Page {
                        items: vec![
                            phonia_ipc::TrackSummary {
                                album: Some(phonia_ipc::AlbumRef {
                                    id: "9".into(),
                                    title: "Issues".into(),
                                    cover: None,
                                }),
                                ..track("1", "Freak On a Leash")
                            },
                            track("2", "Blind"),
                        ],
                        total: 300,
                        offset: 0,
                    },
                    albums: phonia_ipc::Page {
                        items: vec![phonia_ipc::AlbumSummary {
                            id: "9".into(),
                            title: "Issues".into(),
                            version: None,
                            artists: vec![],
                            release_date: Some("1999-11-16".into()),
                            track_count: Some(16),
                            duration_ms: None,
                            explicit: true,
                            quality: Some(phonia_ipc::Quality::Hires),
                            kind: None,
                            copyright: None,
                            cover: None,
                        }],
                        total: 35,
                        offset: 0,
                    },
                    singles: phonia_ipc::Page {
                        items: vec![],
                        total: 0,
                        offset: 0,
                    },
                    similar: Some(phonia_ipc::Page {
                        items: vec![phonia_ipc::ArtistSummary {
                            id: "3642161".into(),
                            name: "Caifanes".into(),
                            picture: None,
                        }],
                        total: 1,
                        offset: 0,
                    }),
                }),
            },
        );
        state
    }

    #[test]
    fn an_artist_page_shows_its_name_bio_and_tabs_with_counts() {
        let state = open_artist_view();
        let text = screen(&state, 100, 14);
        assert!(text.contains("Korn"), "{text}");
        assert!(text.contains("A nu metal band."), "{text}");
        assert!(
            !text.contains("More about it."),
            "only the first line of the bio: {text}"
        );
        assert!(text.contains("Top tracks (300)"), "{text}");
        assert!(text.contains("Albums (35)"), "{text}");
        assert!(text.contains("EPs & singles (0)"), "{text}");
        assert!(text.contains("Fans also like (1)"), "{text}");
        assert!(text.contains("Freak On a Leash"), "{text}");
    }

    #[test]
    fn top_tracks_show_their_album_since_they_span_more_than_one() {
        let state = open_artist_view();
        let text = screen(&state, 100, 14);
        assert!(
            text.contains("Freak On a Leash - Issues - 1:15 - hires"),
            "{text}"
        );
    }

    #[test]
    fn an_artists_picture_reserves_room_beside_the_header_and_draws_once_its_ready() {
        use crate::browse::{ArtistView, View};
        use crate::covers::{self, Outcome};
        use ratatui_image::Resize;
        use ratatui_image::picker::Picker;

        let mut state = State::default();
        press(&mut state, '3'); // Search
        state.search_views.push(
            0,
            View::Artist(ArtistView::new(
                "780".into(),
                "Korn".into(),
                Some("ca8a29d3-efcd-4cd2-8dea-a376e1c64b1e".into()),
            )),
        );

        let (width, height) = (100, 30);
        let theme = Theme::new(false);
        let main = areas(Rect::new(0, 0, width, height), None).main;
        let inner = panel("x", false, &theme).inner(main);
        let picker = Picker::halfblocks();
        let cells = covers::cover_size(inner, picker.font_size()).unwrap();
        let url = covers::picture_url(
            Some("ca8a29d3-efcd-4cd2-8dea-a376e1c64b1e"),
            cells,
            picker.font_size(),
        )
        .unwrap();

        let mut covers = Covers::new(Some(picker.clone()));
        covers.start(&url, cells);
        let image = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            u32::from(cells.width) * 10,
            u32::from(cells.height) * 20,
            image::Rgb([20, 20, 220]),
        ));
        let protocol = picker
            .new_protocol(image, cells, Resize::default())
            .unwrap();
        covers.finish(
            url,
            cells,
            Outcome::Ready {
                protocol,
                bytes: std::sync::Arc::new(vec![]),
            },
        );

        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| {
                draw(&state, &theme, &covers, frame);
            })
            .unwrap();
        let buffer = terminal.backend().buffer().clone();

        let drawn = (inner.y..inner.y + cells.height).any(|y| {
            (inner.x..inner.x + cells.width).any(|x| {
                let cell = &buffer[(x, y)];
                cell.fg != ratatui::style::Color::Reset || cell.bg != ratatui::style::Color::Reset
            })
        });
        assert!(drawn, "no picture pixels found in the reserved area");

        let text = (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("Korn"), "{text}");
    }

    #[test]
    fn an_artist_with_no_picture_or_with_covers_off_lays_out_as_before() {
        use crate::browse::{ArtistView, View};

        let with_picture = |picture: Option<&str>| {
            let mut state = State::default();
            press(&mut state, '3');
            state.search_views.push(
                0,
                View::Artist(ArtistView::new(
                    "780".into(),
                    "Korn".into(),
                    picture.map(str::to_string),
                )),
            );
            state
        };
        let no_picture = screen_with(
            &with_picture(None),
            &Covers::new(Some(ratatui_image::picker::Picker::halfblocks())),
            100,
            30,
        );
        let covers_off = screen_with(
            &with_picture(Some("ca8a29d3-efcd-4cd2-8dea-a376e1c64b1e")),
            &Covers::disabled(),
            100,
            30,
        );
        assert_eq!(no_picture, screen(&with_picture(None), 100, 30));
        assert_eq!(covers_off, screen(&with_picture(Some("x")), 100, 30));
    }

    const PLAYING_COVER: &str = "3c6247c7-d0d7-4978-91b1-0bddc13f45b5";

    fn start_aerodynamic(state: &mut State, cover: Option<&str>) {
        update(
            state,
            Msg::Daemon(phonia_ipc::Event::TrackStarted {
                item_id: None,
                source: Some("tidal:1".into()),
                title: Some("Aerodynamic".into()),
                artist: Some("Daft Punk".into()),
                duration_ms: Some(343_000),
                spec: phonia_ipc::Spec {
                    sample_rate: 44_100,
                    channels: 2,
                    bits_per_sample: 16,
                },
                gapless: false,
                quality: None,
                cover: cover.map(str::to_owned),
                replay_gain: None,
            }),
        );
        state.status.as_mut().unwrap().state = phonia_ipc::State::Playing;
    }

    fn ready_cover(covers: &mut Covers, wanted: covers::Wanted) {
        let picker = covers.picker().unwrap();
        let font = picker.font_size();
        let cells = wanted.cells;
        let image = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            u32::from(cells.width) * u32::from(font.width),
            u32::from(cells.height) * u32::from(font.height),
            image::Rgb([20, 220, 20]),
        ));
        let protocol = picker
            .new_protocol(image, cells, ratatui_image::Resize::default())
            .unwrap();
        covers.finish(
            wanted.url,
            cells,
            covers::Outcome::Ready {
                protocol,
                bytes: std::sync::Arc::new(vec![]),
            },
        );
    }

    fn playback_screen(
        state: &State,
        main: &Covers,
        playback: &Covers,
        width: u16,
        height: u16,
    ) -> ratatui::buffer::Buffer {
        screen_with_overlay(state, main, playback, &Covers::disabled(), width, height)
    }

    fn screen_with_overlay(
        state: &State,
        main: &Covers,
        playback: &Covers,
        overlay: &Covers,
        width: u16,
        height: u16,
    ) -> ratatui::buffer::Buffer {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| {
                draw_with_overlay(state, &Theme::new(false), main, playback, overlay, frame);
            })
            .unwrap();
        terminal.backend().buffer().clone()
    }

    fn buffer_row_text(buffer: &ratatui::buffer::Buffer, y: u16) -> String {
        (0..buffer.area.width)
            .map(|x| buffer[(x, y)].symbol())
            .collect()
    }

    fn cover_pixel(buffer: &ratatui::buffer::Buffer, x: u16, y: u16) -> bool {
        use ratatui::style::Color;
        let cell = &buffer[(x, y)];
        cell.fg == Color::Rgb(20, 220, 20) || cell.bg == Color::Rgb(20, 220, 20)
    }

    #[test]
    fn the_cover_window_follows_playback_and_renders_each_loading_outcome() {
        use phonia_ipc::{Event, State as Playback};
        use ratatui_image::picker::Picker;

        let full = Rect::new(0, 0, 80, 24);
        let mut state = long_queue(1);
        let mut overlay = Covers::new(Some(Picker::halfblocks()));
        let disabled = Covers::disabled();
        let draw = |state: &State, overlay: &Covers| {
            screen_with_overlay(
                state,
                &disabled,
                &disabled,
                overlay,
                full.width,
                full.height,
            )
        };
        let has = |buffer: &ratatui::buffer::Buffer, text| {
            (0..full.height).any(|y| buffer_row_text(buffer, y).contains(text))
        };
        assert!(now_playing_cover(&state, &overlay, full).is_none());
        press(&mut state, 'c');
        press(&mut state, 's');
        assert!(has(&draw(&state, &overlay), "No current track."));
        start_aerodynamic(&mut state, None);
        assert!(has(&draw(&state, &overlay), "No cover art for this track."));

        start_aerodynamic(&mut state, Some(PLAYING_COVER));
        update(
            &mut state,
            Msg::Daemon(Event::StateChanged {
                state: Playback::Paused,
            }),
        );
        assert!(has(
            &draw(&state, &disabled),
            "Cover art is disabled or unsupported."
        ));
        assert!(now_playing_cover(&state, &disabled, full).is_none());
        let wanted = now_playing_cover(&state, &overlay, full).unwrap();
        assert_eq!(wanted.cells, Size::new(38, 19));
        let narrow = now_playing_cover(&state, &overlay, Rect::new(0, 0, 40, 35)).unwrap();
        assert_eq!(narrow.cells, Size::new(36, 18));
        assert!(has(&draw(&state, &overlay), "Loading cover art..."));
        assert!(overlay.start(&wanted.url, wanted.cells));
        ready_cover(&mut overlay, wanted);
        let ready = draw(&state, &overlay);
        assert!(buffer_row_text(&ready, 1).contains("Now Playing Cover"));
        assert!(buffer_row_text(&ready, 21).contains("Esc close"));
        assert!(cover_pixel(&ready, 21, 2));
        assert!(cover_pixel(&ready, 58, 20));
        assert!(!cover_pixel(&ready, 20, 2));

        start_aerodynamic(&mut state, Some("deadbeef"));
        let new = now_playing_cover(&state, &overlay, full).unwrap();
        assert!(new.url.contains("/deadbeef/"));
        let loading = draw(&state, &overlay);
        assert!(has(&loading, "Loading cover art..."));
        assert!(!cover_pixel(&loading, 21, 2));
        assert!(overlay.start(&new.url, new.cells));
        overlay.finish(
            new.url,
            new.cells,
            covers::Outcome::Failed("unavailable".into()),
        );
        assert!(has(&draw(&state, &overlay), "Could not load cover art."));

        update(
            &mut state,
            Msg::Daemon(Event::StateChanged {
                state: Playback::Stopped,
            }),
        );
        assert!(has(&draw(&state, &overlay), "No current track."));
        assert!(now_playing_cover(&state, &overlay, full).is_none());
    }

    #[test]
    fn the_cover_window_hides_intersecting_background_art_until_closed() {
        use crate::browse::{ArtistView, View};
        use ratatui_image::picker::Picker;

        let full = Rect::new(0, 0, 40, 24);
        let mut state = long_queue(1);
        state.image_cell_size = Some((10, 20));
        start_aerodynamic(&mut state, Some(PLAYING_COVER));
        press(&mut state, '3');
        state.search_views.push(
            0,
            View::Artist(ArtistView::new(
                "780".into(),
                "Korn".into(),
                Some(PLAYING_COVER.into()),
            )),
        );
        let mut main = Covers::new(Some(Picker::halfblocks()));
        let mut playback = Covers::new(Some(Picker::halfblocks()));
        let overlay = Covers::new(Some(Picker::halfblocks()));
        let header_area = content_area(&state, full);
        let wanted = covers::wanted(&state, &main, header_area).unwrap();
        assert!(main.start(&wanted.url, wanted.cells));
        ready_cover(&mut main, wanted);
        let wanted = playback_cover(&state, full).unwrap();
        assert!(playback.start(&wanted.url, wanted.cells));
        ready_cover(&mut playback, wanted);
        let draw = |state: &State| {
            screen_with_overlay(state, &main, &playback, &overlay, full.width, full.height)
        };
        let before = draw(&state);
        // Their leading cells are outside the window. A graphics protocol can paint
        // the whole image from that one cell.
        assert!(cover_pixel(&before, 1, 1));
        assert!(cover_pixel(&before, 0, 16));
        press(&mut state, 'c');
        press(&mut state, 's');
        let opened = draw(&state);
        assert!(!cover_pixel(&opened, 1, 1));
        assert!(!cover_pixel(&opened, 0, 16));
        press_key(&mut state, KeyCode::Esc);
        assert_eq!(draw(&state), before);
    }

    #[test]
    fn the_bar_keeps_its_cover_space_while_queue_uses_its_full_panel() {
        let mut state = long_queue(1);
        state.image_cell_size = Some((10, 20));
        start_aerodynamic(&mut state, Some(PLAYING_COVER));

        state.status.as_mut().unwrap().duration_ms = Some(343_000);
        let item = &mut state.queue.as_mut().unwrap().items[0];
        item.album = Some("Discovery".into());
        state
            .status
            .as_mut()
            .unwrap()
            .track
            .as_mut()
            .unwrap()
            .item_id = Some(item.id);
        let mut report = a_sink_report(false, phonia_ipc::OutputMode::Shared);
        report.source = state.status.as_ref().unwrap().spec.unwrap();
        report.codec = Some("aptX".into());
        report.lossy = true;
        update(
            &mut state,
            Msg::Daemon(phonia_ipc::Event::SinkReport(report)),
        );

        let main = Covers::disabled();
        let mut playback = Covers::new(Some(ratatui_image::picker::Picker::halfblocks()));
        let full = Rect::new(0, 0, 100, 30);
        let wanted = playback_cover(&state, full).unwrap();
        assert_eq!(wanted.cells, Size::new(16, 8));
        assert_eq!(state.open_cover(), None);
        assert!(playback.start(&wanted.url, wanted.cells));

        let loading = playback_screen(&state, &main, &playback, 100, 30);
        assert!(buffer_row_text(&loading, 1).contains("Track 1"));
        for (row, text) in [
            (22, "Playing"),
            (23, "Daft Punk"),
            (24, "Aerodynamic"),
            (25, "Discovery"),
        ] {
            assert_eq!(buffer_row_text(&loading, row).trim(), text);
            if row > 22 {
                assert_eq!(loading[(18, row)].fg, loading[(18, 23)].fg);
            }
        }
        assert!(buffer_row_text(&loading, 26).contains("→ S24_3LE → hw:1,0"));
        assert!(buffer_row_text(&loading, 27).contains("SHARED, LOSSY CODEC"));
        assert!(buffer_row_text(&loading, 28).contains("5:43"));
        assert!(buffer_row_text(&loading, 29).contains("? help"));
        assert!(!cover_pixel(&loading, 0, 22));

        let mut failed = Covers::new(playback.picker().cloned());
        assert!(failed.start(&wanted.url, wanted.cells));
        failed.finish(
            wanted.url.clone(),
            wanted.cells,
            covers::Outcome::Failed("image unavailable".into()),
        );
        assert_eq!(loading, playback_screen(&state, &main, &failed, 100, 30));

        ready_cover(&mut playback, wanted);
        let ready = playback_screen(&state, &main, &playback, 100, 30);
        assert!(cover_pixel(&ready, 0, 22));
        assert!(cover_pixel(&ready, 15, 29));
        assert_eq!(buffer_row_text(&loading, 1), buffer_row_text(&ready, 1));
        for x in 18..100 {
            assert_eq!(loading[(x, 23)], ready[(x, 23)]);
        }

        press(&mut state, '1');
        assert_eq!(state.open_cover(), None);
        let home = playback_screen(&state, &main, &playback, 100, 30);
        assert!(cover_pixel(&home, 0, 22));
        assert!((0..21).all(|y| (0..100).all(|x| !cover_pixel(&home, x, y))));
    }

    #[test]
    fn the_bar_compacts_when_a_cover_cannot_be_shown() {
        let mut state = connected();
        start_aerodynamic(&mut state, Some(PLAYING_COVER));
        let full = Rect::new(0, 0, 100, 30);
        assert!(playback_cover(&state, full).is_none(), "covers disabled");

        state.image_cell_size = Some((10, 20));
        assert!(playback_cover(&state, Rect::new(0, 0, 100, 13)).is_none());
        assert!(playback_cover(&state, Rect::new(0, 0, 40, 14)).is_some());
        state.image_cell_size = Some((6, 20));
        assert!(playback_cover(&state, Rect::new(0, 0, 40, 14)).is_none());

        start_aerodynamic(&mut state, None);
        press(&mut state, '2');
        assert!(playback_cover(&state, full).is_none());
        let text = screen(&state, 100, 30);
        assert!(text.lines().nth(1).unwrap().contains("The queue is empty."));
        assert!(
            text.lines()
                .nth(26)
                .unwrap()
                .starts_with("Playing  Daft Punk - Aerodynamic")
        );
    }

    #[test]
    fn the_detail_and_the_bar_can_show_the_same_image_at_different_sizes() {
        let mut state = state_with_an_open_album();
        state.connection = Connection::Connected;
        state.status = Some(crate::app::tests_support::status());
        state.image_cell_size = Some((10, 20));
        start_aerodynamic(&mut state, Some(PLAYING_COVER));

        let picker = ratatui_image::picker::Picker::halfblocks();
        let mut main = Covers::new(Some(picker.clone()));
        let mut playback = Covers::new(Some(picker));
        let before = Rect::new(0, 0, 100, 29);
        let detail_before = covers::wanted(&state, &main, content_area(&state, before)).unwrap();
        let bar = playback_cover(&state, before).unwrap();
        assert_eq!(detail_before.url, bar.url);
        assert_ne!(detail_before.cells, bar.cells);
        assert!(main.start(&detail_before.url, detail_before.cells));
        assert!(playback.start(&bar.url, bar.cells));

        let after = Rect::new(0, 0, 100, 32);
        let detail_after = covers::wanted(&state, &main, content_area(&state, after)).unwrap();
        assert_eq!(detail_after.url, detail_before.url);
        assert_ne!(detail_after.cells, detail_before.cells);
        assert_eq!(playback_cover(&state, after).as_ref(), Some(&bar));
        assert!(main.start(&detail_after.url, detail_after.cells));
        ready_cover(&mut main, detail_before);
        assert!(main.ready(&detail_after.url, detail_after.cells).is_none());
        ready_cover(&mut playback, bar);
        ready_cover(&mut main, detail_after);
        let buffer = playback_screen(&state, &main, &playback, 100, 32);
        assert!(cover_pixel(&buffer, 15, 1));
        assert!(cover_pixel(&buffer, 0, 24));

        start_aerodynamic(&mut state, Some("ab"));
        let buffer = playback_screen(&state, &main, &playback, 100, 32);
        assert!(cover_pixel(&buffer, 15, 1));
        assert!(
            !cover_pixel(&buffer, 0, 24),
            "the previous track's cover is stale"
        );
    }

    #[test]
    fn switching_the_artists_tab_shows_its_albums() {
        let mut state = open_artist_view();
        press(&mut state, ']');
        let text = screen(&state, 100, 14);
        assert!(text.contains("Issues"), "{text}");
        assert!(!text.contains("Freak On a Leash"), "{text}");
    }

    #[test]
    fn an_empty_list_says_so() {
        let mut state = open_artist_view();
        press(&mut state, ']');
        press(&mut state, ']'); // EPs & singles, empty
        let text = screen(&state, 100, 14);
        assert!(text.contains("No albums."), "{text}");
    }

    #[test]
    fn the_similar_tab_shows_fans_also_like() {
        let mut state = open_artist_view();
        press(&mut state, ']');
        press(&mut state, ']');
        press(&mut state, ']'); // Fans also like
        let text = screen(&state, 100, 14);
        assert!(text.contains("Caifanes"), "{text}");
    }

    #[test]
    fn a_narrow_terminal_does_not_break_the_artist_view() {
        let state = open_artist_view();
        for (w, h) in [(0, 0), (1, 1), (16, 4), (20, 5), (40, 8)] {
            let _ = screen(&state, w, h);
        }
    }

    // --- The Lyrics section --------------------------------------------------------------

    fn in_the_lyrics(source: &str) -> State {
        let mut playing = crate::app::tests_support::status();
        playing.track = Some(phonia_ipc::Track {
            item_id: None,
            source: Some(source.to_string()),
            title: Some("Song".into()),
            artist: None,
            duration_ms: Some(300_000),
            quality: None,
            cover: None,
            replay_gain: None,
        });
        let mut state = State::default();
        update(
            &mut state,
            Msg::Connected {
                server: phonia_ipc::ServerInfo {
                    name: "phoniad".into(),
                    version: "0.1.0".into(),
                    pid: 1,
                },
                protocol: phonia_ipc::Version {
                    major: 1,
                    minor: 10,
                },
                capabilities: vec!["catalog".into(), "lyrics".into()],
                status: playing,
                queue: crate::app::tests_support::queue(),
            },
        );
        press(&mut state, '5');
        state
    }

    fn answer_lyrics(state: &mut State, id: &str, lyrics: Option<phonia_ipc::Lyrics>) {
        update(
            state,
            Msg::Response {
                tag: crate::app::Tag::Lyrics { generation: 1 },
                result: Ok(phonia_ipc::Payload::Lyrics {
                    id: id.to_string(),
                    lyrics,
                }),
            },
        );
    }

    #[test]
    fn before_an_answer_the_lyrics_panel_says_loading() {
        let state = in_the_lyrics("tidal:9");
        let text = screen(&state, 80, 14);
        assert!(text.contains("Loading..."), "{text}");
    }

    #[test]
    fn a_local_file_has_no_lyrics_to_ask_for() {
        let state = in_the_lyrics("file:/a.flac");
        let text = screen(&state, 80, 14);
        assert!(text.contains("this track is a local file"), "{text}");
    }

    #[test]
    fn no_lyrics_at_all_says_so_plainly() {
        let mut state = in_the_lyrics("tidal:518338");
        answer_lyrics(&mut state, "518338", None);
        let text = screen(&state, 80, 14);
        assert!(
            text.contains("TIDAL has no lyrics for this track."),
            "{text}"
        );
    }

    #[test]
    fn synced_lyrics_mark_the_current_line_and_show_the_provider() {
        let mut state = in_the_lyrics("tidal:9");
        answer_lyrics(
            &mut state,
            "9",
            Some(phonia_ipc::Lyrics {
                lines: vec![
                    phonia_ipc::LyricLine {
                        at_ms: 0,
                        text: "intro".into(),
                    },
                    phonia_ipc::LyricLine {
                        at_ms: 1_000,
                        text: "verse one".into(),
                    },
                    phonia_ipc::LyricLine {
                        at_ms: 2_000,
                        text: "verse two".into(),
                    },
                ],
                plain: None,
                right_to_left: false,
                provider: Some("MUSIXMATCH".into()),
            }),
        );
        update(
            &mut state,
            Msg::Daemon(phonia_ipc::Event::Position {
                position_ms: 1_500,
                duration_ms: Some(300_000),
            }),
        );
        let text = screen(&state, 80, 14);
        assert!(text.contains("> verse one"), "{text}");
        assert!(text.contains("  verse two"), "{text}");
        assert!(text.contains("Lyrics via MUSIXMATCH"), "{text}");
    }

    #[test]
    fn plain_lyrics_show_a_not_synced_notice() {
        let mut state = in_the_lyrics("tidal:9");
        answer_lyrics(
            &mut state,
            "9",
            Some(phonia_ipc::Lyrics {
                lines: vec![],
                plain: Some("some words".into()),
                right_to_left: false,
                provider: None,
            }),
        );
        let text = screen(&state, 80, 14);
        assert!(text.contains("Not synced to the music"), "{text}");
        assert!(text.contains("some words"), "{text}");
    }

    #[test]
    fn a_long_synced_list_scrolls_to_keep_the_current_line_on_screen() {
        let mut state = in_the_lyrics("tidal:9");
        let lines: Vec<phonia_ipc::LyricLine> = (0..40)
            .map(|n| phonia_ipc::LyricLine {
                at_ms: n * 1_000,
                text: format!("line {n}"),
            })
            .collect();
        answer_lyrics(
            &mut state,
            "9",
            Some(phonia_ipc::Lyrics {
                lines,
                plain: None,
                right_to_left: false,
                provider: None,
            }),
        );
        update(
            &mut state,
            Msg::Daemon(phonia_ipc::Event::Position {
                position_ms: 30_000,
                duration_ms: Some(60_000),
            }),
        );
        let text = screen(&state, 80, 14);
        assert!(text.contains("> line 30"), "{text}");
        assert!(
            !text.contains("line 0 "),
            "the early lines have scrolled off: {text}"
        );
    }

    #[test]
    fn right_to_left_lyrics_are_right_aligned() {
        let mut state = in_the_lyrics("tidal:9");
        answer_lyrics(
            &mut state,
            "9",
            Some(phonia_ipc::Lyrics {
                lines: vec![phonia_ipc::LyricLine {
                    at_ms: 0,
                    text: "שלום".into(),
                }],
                plain: None,
                right_to_left: true,
                provider: None,
            }),
        );
        let text = screen(&state, 40, 14);
        let line = text
            .lines()
            .find(|l| l.contains('ש'))
            .expect("the line is on screen");
        // Right-aligned: the marker sits in the right half of the row, not flush against the
        // sidebar the way a left-aligned line's would.
        let marker = line.chars().position(|c| c == '>').expect("the marker");
        let total = line.chars().count();
        assert!(
            marker * 2 > total,
            "expected the text pushed toward the right: {line:?} (marker at {marker} of {total})"
        );
    }

    fn connected_with_catalog() -> State {
        let mut state = State::default();
        update(
            &mut state,
            Msg::Connected {
                server: phonia_ipc::ServerInfo {
                    name: "phoniad".into(),
                    version: "0.1.0".into(),
                    pid: 1,
                },
                protocol: phonia_ipc::Version { major: 1, minor: 6 },
                capabilities: vec!["catalog".into()],
                status: crate::app::tests_support::status(),
                queue: crate::app::tests_support::queue(),
            },
        );
        state
    }

    /// Connecting asks for the library at once since Home (the default section) reads it too --
    /// left on Home, not moved to Library, so these answers land on its own blocks.
    fn with_library_from_home() -> State {
        use crate::app::Tag;
        let mut state = connected_with_catalog();
        update(
            &mut state,
            Msg::Response {
                tag: Tag::Library { generation: 0 },
                result: Ok(phonia_ipc::Payload::Library {
                    favorite_tracks: phonia_ipc::Page {
                        items: vec![phonia_ipc::TrackSummary {
                            id: "1".into(),
                            title: "Freak On a Leash".into(),
                            version: None,
                            artists: vec![phonia_ipc::ArtistRef {
                                id: "780".into(),
                                name: "Korn".into(),
                            }],
                            album: None,
                            duration_ms: Some(212_000),
                            explicit: false,
                            track_number: None,
                            volume_number: None,
                            quality: None,
                            streamable: true,
                        }],
                        total: 42,
                        offset: 0,
                    },
                    favorite_albums: phonia_ipc::Page {
                        items: vec![phonia_ipc::AlbumSummary {
                            id: "9".into(),
                            title: "Issues".into(),
                            version: None,
                            artists: vec![],
                            release_date: None,
                            track_count: None,
                            duration_ms: None,
                            explicit: false,
                            quality: None,
                            kind: None,
                            copyright: None,
                            cover: None,
                        }],
                        total: 7,
                        offset: 0,
                    },
                    my_playlists: phonia_ipc::Page {
                        items: vec![],
                        total: 0,
                        offset: 0,
                    },
                }),
            },
        );
        update(
            &mut state,
            Msg::Response {
                tag: Tag::LibraryPlaylists { generation: 0 },
                result: Ok(phonia_ipc::Payload::PlaylistFolder {
                    folder: None,
                    page: phonia_ipc::Page {
                        items: vec![phonia_ipc::FolderEntry::Folder {
                            id: "f".into(),
                            name: "Moods".into(),
                            item_count: 3,
                        }],
                        total: 1,
                        offset: 0,
                    },
                }),
            },
        );
        update(
            &mut state,
            Msg::Response {
                tag: Tag::LibraryArtists { generation: 0 },
                result: Ok(phonia_ipc::Payload::Artists {
                    from: phonia_ipc::ArtistListRef::FavoriteArtists,
                    page: phonia_ipc::Page {
                        items: vec![phonia_ipc::ArtistSummary {
                            id: "780".into(),
                            name: "Korn".into(),
                            picture: None,
                        }],
                        total: 3,
                        offset: 0,
                    },
                }),
            },
        );
        state
    }

    #[test]
    fn home_shows_only_the_continue_row_before_the_library_has_loaded() {
        let text = screen(&connected_with_catalog(), 100, 14);
        assert!(text.contains("Nothing to continue yet"), "{text}");
        assert!(!text.contains("Favorite albums"), "{text}");
        assert!(!text.contains("See all"), "{text}");
    }

    #[test]
    fn home_shows_the_continue_row_and_each_blocks_see_all_row_once_the_library_is_in() {
        let text = screen(&with_library_from_home(), 100, 30);
        assert!(text.contains("Nothing to continue yet"), "{text}");
        assert!(text.contains("Favorite albums"), "{text}");
        assert!(text.contains("Issues"), "{text}");
        assert!(text.contains("See all (7)"), "{text}");
        assert!(text.contains("Favorite artists"), "{text}");
        assert!(text.contains("Korn"), "{text}");
        assert!(text.contains("See all (3)"), "{text}");
        assert!(text.contains("Your playlists"), "{text}");
        assert!(text.contains("Moods"), "{text}");
        assert!(text.contains("See all (1)"), "{text}");
        assert!(text.contains("Favorite tracks"), "{text}");
        assert!(text.contains("Freak On a Leash"), "{text}");
        assert!(text.contains("See all (42)"), "{text}");
    }

    /// Connecting with the `recently_played` capability asks for it at once, same timing as the
    /// library; left on Home with the log already loaded.
    fn with_recently_played_on_home() -> State {
        use crate::app::Tag;
        let mut state = State::default();
        update(
            &mut state,
            Msg::Connected {
                server: phonia_ipc::ServerInfo {
                    name: "phoniad".into(),
                    version: "0.1.0".into(),
                    pid: 1,
                },
                protocol: phonia_ipc::Version {
                    major: 1,
                    minor: 15,
                },
                capabilities: vec!["recently_played".into()],
                status: crate::app::tests_support::status(),
                queue: crate::app::tests_support::queue(),
            },
        );
        update(
            &mut state,
            Msg::Response {
                tag: Tag::RecentlyPlayed,
                result: Ok(phonia_ipc::Payload::RecentlyPlayed {
                    items: vec![phonia_ipc::PlayedTrack {
                        source: "tidal:1".into(),
                        title: Some("Here to Stay".into()),
                        artist: Some("Korn".into()),
                        duration_ms: Some(271_000),
                        cover: None,
                        played_at_ms: 1_000,
                        artist_id: None,
                        album_id: None,
                        album: Some("Untouchables".into()),
                    }],
                }),
            },
        );
        state
    }

    #[test]
    fn home_shows_the_recently_played_block_right_after_continue_with_no_see_all() {
        let text = screen(&with_recently_played_on_home(), 100, 14);
        assert!(text.contains("Nothing to continue yet"), "{text}");
        assert!(text.contains("Recently played"), "{text}");
        assert!(
            text.contains("Korn - Here to Stay - Untouchables - 4:31"),
            "{text}"
        );
        let lines: Vec<&str> = text.lines().collect();
        let header = lines
            .iter()
            .position(|line| line.contains("Recently played"))
            .expect("the header is on screen");
        assert!(
            !lines[header + 1].contains("See all"),
            "no See all row for recently played: {:?}",
            lines[header + 1]
        );
    }

    #[test]
    fn moving_down_on_home_reaches_the_first_album_row_and_highlights_only_it() {
        let theme = Theme::new(false);
        let reversed_row = |state: &State| {
            let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
            terminal
                .draw(|frame| {
                    draw(state, &theme, &Covers::disabled(), frame);
                })
                .unwrap();
            let buffer = terminal.backend().buffer().clone();
            (0..30).find(|y| {
                (16..90).any(|x| {
                    buffer[(x, *y)]
                        .modifier
                        .contains(ratatui::style::Modifier::REVERSED)
                })
            })
        };
        let mut state = with_library_from_home();
        press(&mut state, 'l');
        assert_eq!(state.home_cursor.selected(), 0, "the Continue row first");
        press(&mut state, 'j');
        assert_eq!(state.home_cursor.selected(), 1, "the first album next");
        let row = reversed_row(&state).expect("one row highlighted");
        let text = screen(&state, 100, 30);
        let line = text.lines().nth(row as usize).unwrap_or("");
        assert!(line.contains("Issues"), "{line}");
    }
}
