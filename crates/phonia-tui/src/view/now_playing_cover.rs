//! The current album cover, shown over the active section.

use super::help::centered;
use crate::app::{Connection, State};
use crate::covers::{self, Covers, Wanted};
use crate::theme::Theme;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect, Size};
use ratatui::text::Span;
use ratatui::widgets::{Block, Clear, Paragraph, Wrap};
use ratatui_image::{FontSize, Image};

pub(super) struct Overlay {
    pub area: Rect,
    art: Result<Wanted, &'static str>,
}

impl Overlay {
    pub(super) fn new(state: &State, covers: &Covers, screen: Rect) -> Option<Self> {
        if !state.now_playing_cover {
            return None;
        }
        // Leave a cell around the window where possible. The image gets the rest, less
        // the window border and a row for the close key.
        let room = Size::new(
            screen.width.saturating_sub(2),
            screen.height.saturating_sub(2),
        );
        let art = artwork(state, covers, room);
        let (width, height) = match &art {
            Ok(wanted) => ((wanted.cells.width + 2).max(22), wanted.cells.height + 3),
            Err(_) => (39, 6),
        };
        let area = centered(
            screen,
            width.min(room.width.max(1)),
            height.min(room.height.max(1)),
        );
        Some(Self { area, art })
    }

    pub(super) fn wanted(self) -> Option<Wanted> {
        self.art.ok()
    }

    pub(super) fn draw(&self, theme: &Theme, covers: &Covers, frame: &mut Frame) {
        let block = Block::bordered()
            .border_style(theme.accent)
            .title(Span::styled(" Now Playing Cover ", theme.title));
        let [body, footer] = Layout::vertical([Constraint::Min(0), Constraint::Length(1)])
            .areas(block.inner(self.area));
        frame.render_widget(Clear, self.area);
        frame.render_widget(block, self.area);
        frame.render_widget(
            Paragraph::new("Esc close").centered().style(theme.dim),
            footer,
        );
        let message = match &self.art {
            Err(message) => *message,
            Ok(wanted) => {
                if let Some(protocol) = covers.ready(&wanted.url, wanted.cells) {
                    let size = protocol.size();
                    let area = centered(body, size.width, size.height);
                    frame.render_widget(Image::new(protocol), area);
                    return;
                }
                if covers.failed(&wanted.url) {
                    "Could not load cover art."
                } else {
                    "Loading cover art..."
                }
            }
        };
        let message_area = centered(body, body.width, body.height.min(2));
        frame.render_widget(
            Paragraph::new(message)
                .centered()
                .style(theme.text)
                .wrap(Wrap { trim: true }),
            message_area,
        );
    }
}

fn artwork(state: &State, covers: &Covers, room: Size) -> Result<Wanted, &'static str> {
    let track = state
        .status
        .as_ref()
        .filter(|status| {
            state.connection == Connection::Connected && status.state != phonia_ipc::State::Stopped
        })
        .and_then(|status| status.track.as_ref())
        .ok_or("No current track.")?;
    let picker = covers
        .picker()
        .ok_or("Cover art is disabled or unsupported.")?;
    let cells =
        square_image(room, picker.font_size()).ok_or("Terminal too small for cover art.")?;
    let url = covers::track_cover_url(track.cover.as_deref(), cells, picker.font_size())
        .ok_or("No cover art for this track.")?;
    Ok(Wanted { url, cells })
}

fn square_image(room: Size, font: FontSize) -> Option<Size> {
    let pixel_width = u32::from(room.width.saturating_sub(2)) * u32::from(font.width);
    let rows_by_width = pixel_width.checked_div(u32::from(font.height))?;
    let rows = u32::from(room.height.saturating_sub(3)).min(rows_by_width) as u16;
    (rows >= 4).then_some(())?;
    Some(Size::new(covers::square_columns(rows, font)?, rows))
}
