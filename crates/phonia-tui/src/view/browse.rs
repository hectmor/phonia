//! An album, a playlist or an artist, opened to see its music.

use super::{TabLabel, tabs_line};
use super::{draw_background_image, keep_in_view};
use crate::app::{Focus, State};
use crate::browse::{ArtistTab, ArtistView, FolderView, Header, Phase, Stack, TrackListView, View};
use crate::covers::{self, Covers};
use crate::cursor::Cursor;
use crate::lyrics;
use crate::theme::Theme;
use phonia_ipc::{AlbumSummary, ArtistSummary, FolderEntry, TrackSummary, fmt};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::Line;
use ratatui::widgets::Paragraph;

/// The view on top of `stack` (the one opened from a search result, or from the library).
pub fn draw(
    state: &State,
    stack: &Stack,
    theme: &Theme,
    covers: &Covers,
    frame: &mut Frame,
    area: Rect,
    occluded: Option<Rect>,
) -> Option<usize> {
    match stack.top() {
        Some(View::TrackList(view)) => {
            draw_track_list(state, view, theme, covers, frame, area, occluded)
        }
        Some(View::Artist(view)) => draw_artist(state, view, theme, covers, frame, area, occluded),
        Some(View::Folder(view)) => draw_folder(state, view, theme, frame, area),
        None => None,
    }
}

fn draw_track_list(
    state: &State,
    view: &TrackListView,
    theme: &Theme,
    covers: &Covers,
    frame: &mut Frame,
    area: Rect,
    occluded: Option<Rect>,
) -> Option<usize> {
    let header_lines = header_lines(view.header(), theme);
    // The cover's own space is reserved whenever one *could* show here (a picker, a cover id to
    // show, and room enough), whether or not it has actually finished fetching yet: the layout
    // must not jump once it has. An item with no cover id at all reserves nothing, the same as a
    // terminal with no picker.
    let reserved = covers.picker().and_then(|picker| {
        let cells = covers::cover_size(area, picker.font_size())?;
        let url = covers::cover_url(view.header(), cells, picker.font_size())?;
        Some((url, cells))
    });
    let (cover_area, header_area, list_area) = match reserved {
        Some((url, cells)) => {
            let [top, _, list_area] = Layout::vertical([
                Constraint::Length(cells.height),
                Constraint::Length(covers::COVER_GAP_ROWS),
                Constraint::Min(0),
            ])
            .areas(area);
            let [cover_area, _, header_area] = Layout::horizontal([
                Constraint::Length(cells.width),
                Constraint::Length(covers::COVER_GAP_COLS),
                Constraint::Min(0),
            ])
            .areas(top);
            (Some((cover_area, url, cells)), header_area, list_area)
        }
        None => {
            let [header_area, list_area] = Layout::vertical([
                Constraint::Length(header_lines.len() as u16),
                Constraint::Min(0),
            ])
            .areas(area);
            (None, header_area, list_area)
        }
    };
    if let Some((cover_area, url, cells)) = &cover_area
        && let Some(protocol) = covers.ready(url, *cells)
    {
        draw_background_image(frame, protocol, *cover_area, occluded);
    }
    frame.render_widget(Paragraph::new(header_lines), header_area);
    let focused = state.focus == Focus::Main;
    let now_playing = now_playing_tidal_id(state);
    let (lines, shown) = match &view.phase {
        Phase::Loading => (vec![Line::styled("Loading...", theme.dim)], None),
        Phase::Failed(reason) => (vec![Line::styled(reason.clone(), theme.error)], None),
        Phase::Done => track_rows(
            &view.tracks.items,
            view.tracks.cursor,
            focused,
            now_playing,
            usize::from(list_area.height),
            theme,
            // An album's tracks share its one artist and this very album, both already in the
            // header; a playlist's or a radio's span different artists and albums, so show both.
            !matches!(view.header(), Header::Album(_)),
        ),
    };
    frame.render_widget(Paragraph::new(lines), list_area);
    shown
}

/// The TIDAL id of the track playing now, when there is one (see `lyrics::tidal_id`).
fn now_playing_tidal_id(state: &State) -> Option<&str> {
    state
        .status
        .as_ref()
        .and_then(|status| status.track.as_ref())
        .and_then(lyrics::tidal_id)
}

/// The cover id of the album the track playing now belongs to, when there is one: a track carries
/// no album id of its own, only its album's cover id, which still ties it back to the album.
fn now_playing_album_cover(state: &State) -> Option<&str> {
    state
        .status
        .as_ref()
        .and_then(|status| status.track.as_ref())
        .and_then(|track| track.cover.as_deref())
}

/// The album's or the playlist's own line, plus its copyright when there is one, and a blank line
/// to set the tracks apart.
fn header_lines(header: &Header, theme: &Theme) -> Vec<Line<'static>> {
    let mut lines = match header {
        Header::Album(album) => {
            let mut lines = vec![Line::styled(fmt::album(album), theme.accent)];
            if let Some(copyright) = &album.copyright {
                lines.push(Line::styled(copyright.clone(), theme.dim));
            }
            lines
        }
        Header::Playlist(playlist) => vec![Line::styled(fmt::playlist(playlist), theme.accent)],
        Header::Radio { title } => vec![Line::styled(title.clone(), theme.accent)],
    };
    lines.push(Line::raw(""));
    lines
}

/// The tracks, numbered as they are on the album or the playlist, the one under the cursor
/// highlighted when the list has the focus (the whole block, while `V` has one marked), the one
/// playing marked the same way the queue marks its own current entry, and one TIDAL will not
/// stream dimmed. `full` adds the artist and the album to each row (`fmt::track`); without it
/// (`fmt::track_short`) both are left out, for an album's own tracks, where the header already
/// names the one artist and this is the album.
fn track_rows<'a>(
    tracks: &[TrackSummary],
    cursor: Cursor,
    focused: bool,
    now_playing: Option<&str>,
    height: usize,
    theme: &Theme,
    full: bool,
) -> (Vec<Line<'a>>, Option<usize>) {
    if tracks.is_empty() {
        return (vec![Line::styled("No tracks.", theme.dim)], None);
    }
    let selected = cursor.selected();
    let marked = cursor.marked();
    let start = keep_in_view(cursor.scroll(), selected, tracks.len(), height);
    let lines = tracks
        .iter()
        .enumerate()
        .skip(start)
        .take(height.max(1))
        .map(|(index, track)| {
            let number = track.track_number.map_or(index + 1, |n| n as usize);
            let current = now_playing.is_some_and(|id| track.id == id);
            let marker = if current { ">" } else { " " };
            let described = if full {
                fmt::track(track)
            } else {
                fmt::track_short(track)
            };
            let text = format!("{marker}{number:>3}. {described}");
            let style = if focused && marked.contains(&index) {
                theme.selected
            } else if current {
                theme.accent
            } else if !track.streamable {
                theme.dim
            } else {
                theme.text
            };
            Line::styled(text, style)
        })
        .collect();
    (lines, Some(start))
}

/// An artist's albums or its EPs and singles, numbered from where the page starts, the one the
/// track playing belongs to (by its cover id, since a track has no album id of its own) marked the
/// same way the queue marks its current entry.
fn album_rows<'a>(
    albums: &[AlbumSummary],
    cursor: Cursor,
    focused: bool,
    now_playing_cover: Option<&str>,
    height: usize,
    theme: &Theme,
) -> (Vec<Line<'a>>, Option<usize>) {
    if albums.is_empty() {
        return (vec![Line::styled("No albums.", theme.dim)], None);
    }
    let selected = cursor.selected();
    let start = keep_in_view(cursor.scroll(), selected, albums.len(), height);
    let lines = albums
        .iter()
        .enumerate()
        .skip(start)
        .take(height.max(1))
        .map(|(index, album)| {
            let current =
                now_playing_cover.is_some_and(|cover| album.cover.as_deref() == Some(cover));
            let marker = if current { ">" } else { " " };
            let text = format!("{marker}{:>3}. {}", index + 1, fmt::album(album));
            let style = if focused && index == selected {
                theme.selected
            } else if current {
                theme.accent
            } else {
                theme.text
            };
            Line::styled(text, style)
        })
        .collect();
    (lines, Some(start))
}

/// TIDAL's own "Fans also like" (#217): never empty because it failed to load and empty because
/// TIDAL genuinely has none for this artist look the same otherwise, so `failed` picks the message.
fn similar_artist_rows<'a>(
    artists: &[ArtistSummary],
    cursor: Cursor,
    focused: bool,
    height: usize,
    failed: bool,
    theme: &Theme,
) -> (Vec<Line<'a>>, Option<usize>) {
    if artists.is_empty() {
        let text = if failed {
            "TIDAL's similar artists could not be loaded."
        } else {
            "No similar artists."
        };
        return (vec![Line::styled(text, theme.dim)], None);
    }
    let selected = cursor.selected();
    let start = keep_in_view(cursor.scroll(), selected, artists.len(), height);
    let lines = artists
        .iter()
        .enumerate()
        .skip(start)
        .take(height.max(1))
        .map(|(index, artist)| {
            let text = format!(" {:>3}. {}", index + 1, fmt::artist(artist));
            row_line(text, focused && index == selected, focused, false, theme)
        })
        .collect();
    (lines, Some(start))
}

fn row_line<'a>(text: String, selected: bool, focused: bool, dim: bool, theme: &Theme) -> Line<'a> {
    let style = if focused && selected {
        theme.selected
    } else if dim {
        theme.dim
    } else {
        theme.text
    };
    Line::styled(text, style)
}

fn draw_artist(
    state: &State,
    view: &ArtistView,
    theme: &Theme,
    covers: &Covers,
    frame: &mut Frame,
    area: Rect,
    occluded: Option<Rect>,
) -> Option<usize> {
    // Same rule as an album's or a playlist's header (see `draw_track_list`): reserved only when
    // a picture could actually show here, never on whether it has arrived yet. The tabs stay full
    // width, under the picture and the text alike.
    let reserved = covers.picker().and_then(|picker| {
        let cells = covers::cover_size(area, picker.font_size())?;
        let url = covers::picture_url(view.picture.as_deref(), cells, picker.font_size())?;
        Some((url, cells))
    });
    // The bio can run longer than the terminal is wide, so it wraps onto as many lines as it
    // takes, next to the cover when there is one.
    let header_width = area.width.saturating_sub(
        reserved
            .as_ref()
            .map_or(0, |(_, cells)| cells.width + covers::COVER_GAP_COLS),
    );
    let header = artist_header_lines(view, theme, header_width);
    let (cover_area, header_area, tabs_area, list_area) = match reserved {
        Some((url, cells)) => {
            let [top, _, tabs_area, list_area] = Layout::vertical([
                Constraint::Length(cells.height.max(header.len() as u16)),
                Constraint::Length(covers::COVER_GAP_ROWS),
                Constraint::Length(1),
                Constraint::Min(0),
            ])
            .areas(area);
            let [cover_area, _, header_area] = Layout::horizontal([
                Constraint::Length(cells.width),
                Constraint::Length(covers::COVER_GAP_COLS),
                Constraint::Min(0),
            ])
            .areas(top);
            (
                Some((cover_area, url, cells)),
                header_area,
                tabs_area,
                list_area,
            )
        }
        None => {
            let [header_area, tabs_area, list_area] = Layout::vertical([
                Constraint::Length(header.len() as u16),
                Constraint::Length(1),
                Constraint::Min(0),
            ])
            .areas(area);
            (None, header_area, tabs_area, list_area)
        }
    };
    if let Some((cover_area, url, cells)) = &cover_area
        && let Some(protocol) = covers.ready(url, *cells)
    {
        draw_background_image(frame, protocol, *cover_area, occluded);
    }
    frame.render_widget(Paragraph::new(header), header_area);
    if view.phase != Phase::Loading {
        frame.render_widget(
            Paragraph::new(artist_tabs(view, tabs_area.width, theme)),
            tabs_area,
        );
    }
    let focused = state.focus == Focus::Main;
    let (lines, shown) = match &view.phase {
        Phase::Loading => (vec![Line::styled("Loading...", theme.dim)], None),
        Phase::Failed(reason) => (vec![Line::styled(reason.clone(), theme.error)], None),
        Phase::Done => match view.tab {
            ArtistTab::TopTracks => track_rows(
                &view.top_tracks.items,
                view.top_tracks.cursor,
                focused,
                now_playing_tidal_id(state),
                usize::from(list_area.height),
                theme,
                // Top tracks span many albums; repeating the one artist is harmless (and shows
                // features, e.g. "Korn, Skrillex").
                true,
            ),
            ArtistTab::Albums => album_rows(
                &view.albums.items,
                view.albums.cursor,
                focused,
                now_playing_album_cover(state),
                usize::from(list_area.height),
                theme,
            ),
            ArtistTab::Singles => album_rows(
                &view.singles.items,
                view.singles.cursor,
                focused,
                now_playing_album_cover(state),
                usize::from(list_area.height),
                theme,
            ),
            ArtistTab::Similar => similar_artist_rows(
                &view.similar.items,
                view.similar.cursor,
                focused,
                usize::from(list_area.height),
                view.similar_failed,
                theme,
            ),
        },
    };
    frame.render_widget(Paragraph::new(lines), list_area);
    shown
}

/// A playlist folder: its own name, then its contents (sub-folders first, then playlists, the
/// order TIDAL's own API already sorts them in -- nothing to re-sort here).
fn draw_folder(
    state: &State,
    view: &FolderView,
    theme: &Theme,
    frame: &mut Frame,
    area: Rect,
) -> Option<usize> {
    let [header_area, list_area] =
        Layout::vertical([Constraint::Length(2), Constraint::Min(0)]).areas(area);
    frame.render_widget(
        Paragraph::new(vec![
            Line::styled(view.title().to_string(), theme.accent),
            Line::raw(""),
        ]),
        header_area,
    );
    let focused = state.focus == Focus::Main;
    let (lines, shown) = match &view.phase {
        Phase::Loading => (vec![Line::styled("Loading...", theme.dim)], None),
        Phase::Failed(reason) => (vec![Line::styled(reason.clone(), theme.error)], None),
        Phase::Done => folder_rows(
            &view.entries.items,
            view.entries.cursor,
            focused,
            usize::from(list_area.height),
            theme,
        ),
    };
    frame.render_widget(Paragraph::new(lines), list_area);
    shown
}

/// A folder's own entries: a sub-folder ends with `/` and how many entries it has; a playlist
/// prints exactly as it does everywhere else.
fn folder_rows<'a>(
    entries: &[FolderEntry],
    cursor: Cursor,
    focused: bool,
    height: usize,
    theme: &Theme,
) -> (Vec<Line<'a>>, Option<usize>) {
    if entries.is_empty() {
        return (
            vec![Line::styled("Nothing in this folder.", theme.dim)],
            None,
        );
    }
    let selected = cursor.selected();
    let start = keep_in_view(cursor.scroll(), selected, entries.len(), height);
    let lines = entries
        .iter()
        .enumerate()
        .skip(start)
        .take(height.max(1))
        .map(|(index, entry)| {
            let text = format!("{:>3}. {}", index + 1, folder_entry_text(entry));
            row_line(text, index == selected, focused, false, theme)
        })
        .collect();
    (lines, Some(start))
}

/// The one line a folder entry shows: a sub-folder's name with a trailing `/` and its item
/// count, or a playlist the same way search and the library already print one. Shared with the
/// library section's own Playlists tab (its root level), which shows the same entries inline.
pub(crate) fn folder_entry_text(entry: &FolderEntry) -> String {
    match entry {
        FolderEntry::Folder {
            name, item_count, ..
        } => {
            let noun = if *item_count == 1 { "item" } else { "items" };
            format!("{name}/ ({item_count} {noun})")
        }
        FolderEntry::Playlist(playlist) => fmt::playlist(playlist),
        FolderEntry::Unknown => "(an entry this version does not know)".to_string(),
    }
}

/// The artist's name, its bio's first paragraph word-wrapped to `width`, and a blank line to set
/// the tabs apart.
fn artist_header_lines(view: &ArtistView, theme: &Theme, width: u16) -> Vec<Line<'static>> {
    let mut lines = vec![Line::styled(view.name.clone(), theme.accent)];
    if let Some(bio) = &view.bio {
        let first_line = bio.lines().next().unwrap_or(bio);
        for wrapped in wrap(first_line, usize::from(width)) {
            lines.push(Line::styled(wrapped, theme.dim));
        }
    }
    lines.push(Line::raw(""));
    lines
}

/// `text` broken into pieces that each fit within `width` characters, breaking only at spaces (a
/// single word longer than `width` is left whole rather than split mid-word).
fn wrap(text: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return vec![text.to_string()];
    }
    let mut lines = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        let fits =
            current.is_empty() || current.chars().count() + 1 + word.chars().count() <= width;
        if !fits {
            lines.push(std::mem::take(&mut current));
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(word);
    }
    if !current.is_empty() {
        lines.push(current);
    }
    lines
}

/// The artist's four tabs, with a count once they have loaded.
fn artist_tabs<'a>(view: &ArtistView, width: u16, theme: &Theme) -> Line<'a> {
    let tabs = ArtistTab::ALL.map(|tab| TabLabel {
        name: tab.title(),
        count: Some(match tab {
            ArtistTab::TopTracks => view.top_tracks.total,
            ArtistTab::Albums => view.albums.total,
            ArtistTab::Singles => view.singles.total,
            ArtistTab::Similar => view.similar.total,
        }),
        selected: tab == view.tab,
    });
    tabs_line(&tabs, width, theme)
}

#[cfg(test)]
mod tests {
    use super::wrap;

    #[test]
    fn wrap_breaks_at_spaces_to_fit_the_width_and_leaves_a_long_word_whole() {
        assert_eq!(
            wrap("a nu metal band from Bakersfield", 10),
            vec!["a nu metal", "band from", "Bakersfield"]
        );
        assert_eq!(wrap("short", 10), vec!["short"]);
        assert_eq!(wrap("", 10), Vec::<String>::new());
    }
}
