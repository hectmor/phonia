//! What the interface knows, what can happen to it, and how one becomes the other.

use crate::browse::{self as browse, Header, Stack};
use crate::cursor::Cursor;
use crate::home;
use crate::keymap::{self, Action, Key, Resolution};
use crate::library::{self, LibraryState, LibraryTab};
use crate::lyrics::{self, LyricsState};
use crate::search::{Phase, SearchState, Selected, Tab};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use phonia_ipc::{
    CAP_VOLUME, Event, Payload, Queue, Repeat, Request, SeekTarget, ServerInfo, Status, Track,
    Version,
};
use std::time::Duration;

/// How often the interface wakes up on its own (see [`Msg::Tick`]).
pub const TICK: Duration = Duration::from_millis(250);

/// How far `<` and `>` move within the track.
const SEEK_STEP_MS: u64 = 10_000;
/// How much `+` and `-` change the volume, in percent.
const VOLUME_STEP: i16 = 5;

/// The panels the user can be in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Focus {
    #[default]
    Sidebar,
    Main,
}

/// The things the sidebar lists; the main panel shows the selected one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Home,
    Queue,
    Search,
    Library,
    Lyrics,
}

impl Section {
    pub const ALL: [Section; 5] = [
        Section::Home,
        Section::Queue,
        Section::Search,
        Section::Library,
        Section::Lyrics,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Section::Home => "Home",
            Section::Queue => "Queue",
            Section::Search => "Search",
            Section::Library => "Library",
            Section::Lyrics => "Lyrics",
        }
    }
}

/// How the interface stands with the daemon.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Connection {
    /// Before the first answer, and after asking to try again.
    #[default]
    Connecting,
    Connected,
    /// The daemon is not there, or went away; it will be tried again in `retry_in`.
    Disconnected {
        reason: String,
        retry_in: Duration,
    },
    /// What answered is not a phonia daemon this interface can talk to. Not tried again by itself.
    Refused {
        reason: String,
    },
}

/// What the daemon said about itself when the connection opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    pub info: ServerInfo,
    pub protocol: Version,
    /// The optional features it has (see `phonia_ipc::CAP_*`). Older daemons have fewer.
    pub capabilities: Vec<String>,
}

/// Everything the interface remembers.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct State {
    /// Set when the user asked to leave.
    pub quit: bool,
    pub focus: Focus,
    /// The selected row of the sidebar, which is also the section shown.
    pub sidebar: Cursor,
    /// The selected entry of the queue, in queue order.
    pub queue_cursor: Cursor,
    /// The selected row of Home, among its own selectable rows (headers and spacers are skipped).
    pub home_cursor: Cursor,
    pub help: bool,
    /// How many lines the help is scrolled down, when it is longer than the screen.
    pub help_scroll: usize,
    pub now_playing_cover: bool,
    /// Keys pressed that begin a longer binding (the first `g` of `gg`).
    pub pending: Vec<Key>,
    /// The size of the terminal, columns and rows.
    pub size: (u16, u16),
    /// Pixel dimensions of a terminal cell when image support is enabled.
    pub image_cell_size: Option<(u16, u16)>,
    pub connection: Connection,
    /// The daemon, once connected; kept after it goes away, so the screen still says what it was.
    pub server: Option<Server>,
    /// What the daemon last said: kept while it is away, and stale until it is back.
    pub status: Option<Status>,
    pub queue: Option<Queue>,
    /// The recently played log (#144): fetched once a connection with the capability exists (see
    /// `maybe_load_recently_played`), then kept current by `Event::RecentlyPlayedChanged`. Lives
    /// outside `LibraryState`: it needs no catalog, and is pushed by an event rather than loaded
    /// page by page.
    pub recently_played: Option<Vec<phonia_ipc::PlayedTrack>>,
    /// TIDAL's "Albums you'll enjoy" (#214): fetched once a connection with the catalog exists
    /// (see `maybe_load_recommended_albums`), never refetched this session -- it does not
    /// change within one (verified live), unlike `library`'s favorite albums.
    pub recommended_albums: Option<Vec<phonia_ipc::AlbumSummary>>,
    /// Why the last request sent (a playback key) did not work, until the next one is tried.
    pub last_error: Option<String>,
    /// Why playback itself just failed (the daemon's own `Event::Error`, e.g. a track the DAC
    /// refuses): shown on the signal-path line, not cleared by a key the way `last_error` is,
    /// since this was not caused by one. Cleared once something newer replaces it: a track
    /// starting, or a fresh `SinkReport`.
    pub playback_error: Option<String>,
    /// A line of good news ("Added 12 tracks"), shown in the bar until the next key.
    pub notice: Option<String>,
    pub search: SearchState,
    /// The album and playlist views opened from a search result.
    pub search_views: Stack,
    /// The library: favorite tracks, favorite albums, the user's own playlists. `None` until its
    /// section has been shown once and the daemon has been asked for it.
    pub library: Option<LibraryState>,
    /// The album and playlist views opened from the library.
    pub library_views: Stack,
    /// The album, playlist and folder views opened from Home's own content blocks.
    pub home_views: Stack,
    /// The track whose lyrics are loaded, loading, or failed; `None` until the Lyrics section has
    /// been opened once with a TIDAL track playing (pull, not pushed for every track -- see
    /// `maybe_load_lyrics`).
    pub lyrics: Option<LyricsState>,
    /// The generation the next `Request::Lyrics` is tagged with; see `LyricsState::generation`.
    pub lyrics_generation: u64,
    /// The number the next view opened is pushed with.
    pub next_serial: u64,
}

impl State {
    /// Whether the sections list is on screen at the size last known. A size of zero means nothing
    /// has told us yet (a fresh `State`, before the first `Msg::Resize`): assume it is there.
    fn sidebar_shown(&self) -> bool {
        self.size.0 == 0 || self.size.0 >= crate::view::NARROW_COLUMNS
    }

    pub fn section(&self) -> Section {
        Section::ALL[self.sidebar.selected().min(Section::ALL.len() - 1)]
    }

    /// Whether the daemon has an optional feature. A daemon that is not connected has none, and an
    /// older one lacks the newer features: the keys and panels that need one are only offered
    /// when this says yes.
    pub fn has(&self, capability: &str) -> bool {
        self.connection == Connection::Connected
            && self
                .server
                .as_ref()
                .is_some_and(|server| server.capabilities.iter().any(|c| c == capability))
    }

    /// How many rows half a page is: half the main panel's content height (not the terminal's,
    /// which also holds the bar and the borders), and at least one.
    fn half_page(&self) -> usize {
        let area = ratatui::layout::Rect::new(0, 0, self.size.0, self.size.1);
        usize::from(crate::view::content_area(self, area).height / 2).max(1)
    }

    /// The cover of an opened album or playlist, or the picture of an opened artist.
    pub fn open_cover(&self) -> Option<(phonia_ipc::image::Kind, &str)> {
        let stack = match self.section() {
            Section::Home => &self.home_views,
            Section::Search => &self.search_views,
            Section::Library => &self.library_views,
            Section::Queue | Section::Lyrics => return None,
        };
        match stack.top()? {
            browse::View::TrackList(view) => {
                let header = view.header();
                let kind = match header {
                    browse::Header::Album(_) => phonia_ipc::image::Kind::AlbumCover,
                    browse::Header::Playlist(_) => phonia_ipc::image::Kind::PlaylistCover,
                    // Never reached: a radio's own `cover()` is always `None`, so the `?` below
                    // already returns before this would matter.
                    browse::Header::Radio { .. } => phonia_ipc::image::Kind::AlbumCover,
                };
                Some((kind, header.cover()?))
            }
            browse::View::Artist(artist) => Some((
                phonia_ipc::image::Kind::ArtistPicture,
                artist.picture.as_deref()?,
            )),
            // A folder has no cover of its own on TIDAL.
            browse::View::Folder(_) => None,
        }
    }

    /// Stores where `view::draw` just drew the main panel's one visible list, onto the `Cursor`
    /// it drew it from -- the same list `draw_main` picks, by the same section/stack rules, so
    /// the next render starts from here instead of recomputing the window from nothing (#198).
    /// Called right after a draw, with no `update` in between, so it can never land on the wrong
    /// list. Lyrics has no list to remember one for.
    pub fn remember_scroll(&mut self, scroll: usize) {
        if let Some(view) = active_stack_mut(self).and_then(Stack::top_mut) {
            view_list_mut(view).1.set_scroll(scroll);
            return;
        }
        match self.section() {
            Section::Lyrics => {}
            Section::Queue => self.queue_cursor.set_scroll(scroll),
            Section::Home => self.home_cursor.set_scroll(scroll),
            Section::Search => {
                let tab = self.search.tab;
                self.search.list_of(tab).0.set_scroll(scroll);
            }
            Section::Library => {
                if let Some(library) = &mut self.library {
                    let tab = library.tab;
                    library.list_of(tab).0.set_scroll(scroll);
                }
            }
        }
    }
}

/// Something that happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Msg {
    Key(KeyEvent),
    /// The terminal has this size now (columns, rows). Also sent once when the interface starts.
    Resize(u16, u16),
    /// The interface woke up by itself, [`TICK`] after the last time.
    Tick,
    /// Connected to the daemon, with the state it is in.
    Connected {
        server: ServerInfo,
        protocol: Version,
        capabilities: Vec<String>,
        status: Status,
        queue: Queue,
    },
    /// The daemon is not there or went away; the next attempt is in `retry_in`.
    Disconnected {
        reason: String,
        retry_in: Duration,
    },
    /// The peer is not a phonia daemon this interface can talk to.
    Refused {
        reason: String,
    },
    /// The daemon announced something.
    Daemon(Event),
    /// A [`Cmd::Send`] did not work.
    RequestFailed {
        reason: String,
    },
    /// The answer to a [`Cmd::Request`]: what came back, or the daemon's reason it did not.
    Response {
        tag: Tag,
        result: Result<Payload, String>,
    },
}

/// Something the interface asks the outside to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cmd {
    Quit,
    /// Try to connect now, without waiting for the next attempt.
    RetryNow,
    /// Send this request to the daemon; failure comes back as [`Msg::RequestFailed`].
    Send(Request),
    /// Send this request and bring its answer back as a [`Msg::Response`] carrying `tag`, which
    /// says what the answer is for.
    Request {
        tag: Tag,
        request: Request,
    },
}

/// What a request that wants its answer is for, carried out and back so the answer can be put
/// where it belongs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tag {
    /// A search; the answer counts only if it is for the current generation of the search.
    Search { generation: u64 },
    /// The next page of one list of the results of the current search.
    SearchMore { tab: Tab, generation: u64 },
    /// Tracks added to the queue from a result; if `play`, the first of them starts playing.
    Add { play: bool },
    /// An album, a playlist, or an artist's top tracks, whole, added from within its own view;
    /// `play_at`, when given, is which of the tracks added (by position among the ones that were,
    /// skipping the ones TIDAL would not stream) to start playing.
    AddFrom { play_at: Option<usize> },
    /// The view pushed with this number: its tracks, or the next page of them.
    View { serial: u64 },
    /// The request that loads the library's favorite tracks and favorite albums.
    Library { generation: u64 },
    /// The request that loads the root of "My Collection" (the Playlists tab), fired at the same
    /// moment as `Library`'s own request: a separate request since it is folder-shaped data, not
    /// part of `Payload::Library`'s own answer.
    LibraryPlaylists { generation: u64 },
    /// The request that loads favorite artists, fired at the same moment as `Library`'s own
    /// request: a separate `Request::Artists`/`Payload::Artists` pair (since 1.14), not part of
    /// `Payload::Library`'s own answer.
    LibraryArtists { generation: u64 },
    /// The next page of one of the library's three lists.
    LibraryMore { tab: LibraryTab, generation: u64 },
    /// A track's lyrics; counts only for the generation asked last, so an answer that arrives
    /// after a newer one was asked for (a different track, or a reconnect that retried) is
    /// dropped rather than shown under the wrong id.
    Lyrics { generation: u64 },
    /// The request that loads the recently played log, fired once a connection with the
    /// capability exists; see `maybe_load_recently_played`.
    RecentlyPlayed,
    /// The request that loads "Albums you'll enjoy", fired once a connection with the catalog
    /// exists; see `maybe_load_recommended_albums`.
    RecommendedAlbums,
    /// A `SetFavorite` request; `favorite` says which direction it asked for, to pick the right
    /// notice (and because the id isn't needed again on the way back).
    Favorite { favorite: bool },
}

/// What [`update`] decided.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Effects {
    /// Whether the screen shows something different now.
    pub redraw: bool,
    pub commands: Vec<Cmd>,
}

impl Effects {
    fn redraw() -> Self {
        Self {
            redraw: true,
            commands: Vec::new(),
        }
    }

    fn command(command: Cmd) -> Self {
        Self {
            redraw: false,
            commands: vec![command],
        }
    }
}

/// Applies one message to the state, then, unlike a search, the library and the lyrics have no
/// key that starts loading them: each is asked for the moment its section is first shown,
/// whatever brought the state there (a key, or the connection completing while it was already the
/// section shown).
pub fn update(state: &mut State, msg: Msg) -> Effects {
    let section_before = state.section();
    let connected_before = state.connection == Connection::Connected;
    let mut effects = update_now(state, msg);
    if let Some(request) = maybe_load_library(state) {
        effects.redraw = true;
        effects.commands.extend(library_commands(0, request));
    }
    if maybe_load_recently_played(state) {
        effects.redraw = true;
        effects.commands.push(Cmd::Request {
            tag: Tag::RecentlyPlayed,
            request: Request::RecentlyPlayed,
        });
    }
    if maybe_load_recommended_albums(state) {
        effects.redraw = true;
        effects.commands.push(Cmd::Request {
            tag: Tag::RecommendedAlbums,
            request: Request::Albums {
                from: phonia_ipc::AlbumListRef::RecommendedAlbums,
                offset: 0,
                limit: None,
            },
        });
    }
    // Entering the panel, or reconnecting while already in it, is also the retry for a fetch that
    // failed: pulling, not pushing, means there is otherwise no moment that asks again on its own.
    let retry = section_before != Section::Lyrics && state.section() == Section::Lyrics
        || !connected_before && state.connection == Connection::Connected;
    if let Some((generation, request)) = maybe_load_lyrics(state, retry) {
        effects.redraw = true;
        effects.commands.push(Cmd::Request {
            tag: Tag::Lyrics { generation },
            request,
        });
    }
    effects
}

fn update_now(state: &mut State, msg: Msg) -> Effects {
    match msg {
        Msg::Key(event) => on_key(state, event),
        Msg::Resize(columns, rows) => {
            state.size = (columns, rows);
            if !state.sidebar_shown() {
                state.focus = Focus::Main;
            }
            Effects::redraw()
        }
        Msg::Tick => tick(state),
        Msg::Connected {
            server,
            protocol,
            capabilities,
            status,
            queue,
        } => {
            state.connection = Connection::Connected;
            state.server = Some(Server {
                info: server,
                protocol,
                capabilities,
            });
            state.status = Some(status);
            state.queue = Some(queue);
            clamp_queue_cursor(state);
            Effects::redraw()
        }
        Msg::Disconnected { reason, retry_in } => {
            state.connection = Connection::Disconnected { reason, retry_in };
            state.search.connection_lost();
            state.search_views.connection_lost();
            if let Some(library) = &mut state.library {
                library.connection_lost();
            }
            state.library_views.connection_lost();
            state.home_views.connection_lost();
            if let Some(lyrics) = &mut state.lyrics {
                lyrics.connection_lost();
            }
            Effects::redraw()
        }
        Msg::Refused { reason } => {
            state.connection = Connection::Refused { reason };
            Effects::redraw()
        }
        Msg::Daemon(event) => on_daemon_event(state, event),
        Msg::RequestFailed { reason } => {
            state.last_error = Some(reason);
            Effects::redraw()
        }
        Msg::Response { tag, result } => on_response(state, tag, result),
    }
}

/// The request that loads the library, the moment its section is first shown: refused, silently,
/// until there is a connection with the catalog to ask (so it is tried again the moment there is
/// one). Once asked, a failure is left as is, the same as a search that is not retried by itself.
/// Home shows the same library's own favorites and folders (see `home::rows`), so visiting it
/// first asks for the library exactly as visiting Library first would, rather than only once
/// Library itself is opened.
fn maybe_load_library(state: &mut State) -> Option<Request> {
    if !matches!(state.section(), Section::Library | Section::Home)
        || state.library.is_some()
        || state.connection != Connection::Connected
        || !state.has(phonia_ipc::CAP_CATALOG)
    {
        return None;
    }
    let (library, request) = LibraryState::new();
    state.library = Some(library);
    Some(request)
}

/// The three requests that load (or reload) the library's favorite tracks/albums, the root of
/// "My Collection" and favorite artists, tagged for `generation` so a stale answer from a
/// previous load is told apart from the current one.
fn library_commands(generation: u64, request: Request) -> Vec<Cmd> {
    vec![
        Cmd::Request {
            tag: Tag::Library { generation },
            request,
        },
        Cmd::Request {
            tag: Tag::LibraryPlaylists { generation },
            request: LibraryState::playlist_request(),
        },
        Cmd::Request {
            tag: Tag::LibraryArtists { generation },
            request: LibraryState::artists_request(),
        },
    ]
}

/// Fetched once a connection with the capability exists, whatever section is showing (unlike the
/// library, which waits for its own section to be shown first): Home wants it from the moment it
/// opens, which is also the moment the TUI itself opens. Never refetched afterward in this
/// session -- the same "once, then kept current by its own event" rule the library's own data
/// already follows, just without a section gate.
fn maybe_load_recently_played(state: &mut State) -> bool {
    if state.recently_played.is_some()
        || state.connection != Connection::Connected
        || !state.has(phonia_ipc::CAP_RECENTLY_PLAYED)
    {
        return false;
    }
    state.recently_played = Some(Vec::new());
    true
}

/// Fetched once a connection with the catalog exists, the same "once, then never again this
/// session" rule `maybe_load_recently_played` follows -- gated on `CAP_CATALOG` rather than its
/// own capability, since this rides the existing `Request::Albums`, not a dedicated one.
fn maybe_load_recommended_albums(state: &mut State) -> bool {
    if state.recommended_albums.is_some()
        || state.connection != Connection::Connected
        || !state.has(phonia_ipc::CAP_CATALOG)
    {
        return false;
    }
    state.recommended_albums = Some(Vec::new());
    true
}

/// The request that loads the current track's lyrics, when the Lyrics panel is open and there is
/// a reason to ask: nothing has been asked for this track yet, it is a different track than what
/// is held, or `retry` (entering the panel, or reconnecting while already in it) and the last
/// answer was a failure. Silently refused, the same as the library, until there is a connection
/// with the catalog to ask, and besides that needs `CAP_LYRICS` and a TIDAL track actually
/// playing: a local file has no id to ask with, and nothing playing has no track at all.
fn maybe_load_lyrics(state: &mut State, retry: bool) -> Option<(u64, Request)> {
    if state.section() != Section::Lyrics
        || state.connection != Connection::Connected
        || !state.has(phonia_ipc::CAP_CATALOG)
        || !state.has(phonia_ipc::CAP_LYRICS)
    {
        return None;
    }
    let id = lyrics::tidal_id(state.status.as_ref()?.track.as_ref()?)?;
    let should_fetch = match &state.lyrics {
        None => true,
        Some(current) if current.id != id => true,
        Some(current) => retry && matches!(current.phase, browse::Phase::Failed(_)),
    };
    if !should_fetch {
        return None;
    }
    state.lyrics_generation += 1;
    let generation = state.lyrics_generation;
    let (lyrics, request) = LyricsState::begin(id.to_string(), generation);
    state.lyrics = Some(lyrics);
    Some((generation, request))
}

/// Starts a search for `query`, if there is a daemon that can do it; if there is not, says why
/// where the results would be. An empty query does nothing.
pub fn submit_search(state: &mut State, query: &str) -> Effects {
    let query = query.trim();
    if query.is_empty() {
        return Effects::default();
    }
    if state.connection != Connection::Connected {
        state.search.fail("not connected to phoniad".to_string());
        return Effects::redraw();
    }
    if !state.has(phonia_ipc::CAP_CATALOG) {
        state.search.fail(
            "this phoniad cannot search TIDAL: it needs protocol 1.6 and a TIDAL login (run \
             `phonia login`, then restart it)"
                .to_string(),
        );
        return Effects::redraw();
    }
    let request = state.search.begin(query.to_string());
    Effects {
        redraw: true,
        commands: vec![Cmd::Request {
            tag: Tag::Search {
                generation: state.search.generation,
            },
            request,
        }],
    }
}

/// Puts an answer where its tag says. One for a search that is no longer the current one (a newer
/// search was started, or the connection was lost meanwhile) is dropped.
fn on_response(state: &mut State, tag: Tag, result: Result<Payload, String>) -> Effects {
    match tag {
        Tag::Search { generation } => {
            if generation != state.search.generation {
                return Effects::default();
            }
            match result {
                Ok(payload) => {
                    state.search.finish(payload);
                }
                Err(reason) => state.search.fail(reason),
            }
            Effects::redraw()
        }
        Tag::SearchMore { tab, generation } => {
            if generation != state.search.generation {
                return Effects::default();
            }
            match result {
                Ok(payload) => state.search.add_page(tab, payload),
                Err(reason) => {
                    state.search.page_failed(tab);
                    state.last_error = Some(format!("could not load more results: {reason}"));
                }
            }
            Effects::redraw()
        }
        Tag::Add { play } => on_added(state, result, play.then_some(0)),
        Tag::AddFrom { play_at } => on_added(state, result, play_at),
        Tag::View { serial } => on_view_response(state, serial, result),
        Tag::Library { generation } => {
            let Some(library) = &mut state.library else {
                return Effects::default();
            };
            if generation != library.generation {
                return Effects::default();
            }
            match result {
                Ok(payload) => {
                    library.finish(payload);
                }
                Err(reason) => library.fail(reason),
            }
            Effects::redraw()
        }
        Tag::LibraryPlaylists { generation } => {
            let Some(library) = &mut state.library else {
                return Effects::default();
            };
            if generation != library.generation {
                return Effects::default();
            }
            match result {
                Ok(payload) => {
                    library.finish_playlists(payload);
                }
                Err(reason) => library.fail_playlists(reason),
            }
            Effects::redraw()
        }
        Tag::LibraryArtists { generation } => {
            let Some(library) = &mut state.library else {
                return Effects::default();
            };
            if generation != library.generation {
                return Effects::default();
            }
            match result {
                Ok(payload) => {
                    library.finish_artists(payload);
                }
                Err(reason) => library.fail_artists(reason),
            }
            Effects::redraw()
        }
        Tag::RecentlyPlayed => {
            if let Ok(Payload::RecentlyPlayed { items }) = result {
                state.recently_played = Some(items);
            }
            // A failure leaves the empty placeholder `maybe_load_recently_played` already set:
            // there is nothing to show, and no retry until the next reconnect.
            Effects::redraw()
        }
        Tag::RecommendedAlbums => {
            if let Ok(Payload::Albums { page, .. }) = result {
                state.recommended_albums = Some(page.items);
            }
            // Same as `Tag::RecentlyPlayed`: a failure leaves the empty placeholder in place,
            // no retry until the next reconnect.
            Effects::redraw()
        }
        Tag::Favorite { favorite } => on_favorited(state, favorite, result),
        Tag::LibraryMore { tab, generation } => {
            let Some(library) = &mut state.library else {
                return Effects::default();
            };
            if generation != library.generation {
                return Effects::default();
            }
            match result {
                Ok(payload) => library.add_page(tab, payload),
                Err(reason) => {
                    library.page_failed(tab);
                    state.last_error =
                        Some(format!("could not load more of the library: {reason}"));
                }
            }
            Effects::redraw()
        }
        Tag::Lyrics { generation } => {
            let Some(lyrics) = &mut state.lyrics else {
                return Effects::default();
            };
            if generation != lyrics.generation {
                return Effects::default();
            }
            match result {
                Ok(payload) => {
                    lyrics.finish(payload);
                }
                Err(reason) => lyrics.fail(reason),
            }
            Effects::redraw()
        }
    }
}

/// What an add answers with, wherever it came from: how many tracks went in, and which one (if
/// any) to start playing, by its position among the ones that were added.
fn on_added(state: &mut State, result: Result<Payload, String>, play_at: Option<usize>) -> Effects {
    match result {
        Ok(Payload::Added { ids, rejected, .. }) => {
            state.notice = Some(added_notice(ids.len(), rejected.first()));
            match play_at.and_then(|index| ids.get(index)).copied() {
                Some(id) => Effects {
                    redraw: true,
                    commands: vec![Cmd::Send(Request::Play { item: Some(id) })],
                },
                None => Effects::redraw(),
            }
        }
        Ok(_) => {
            state.last_error = Some("the daemon answered something unexpected".to_string());
            Effects::redraw()
        }
        Err(reason) => {
            state.last_error = Some(reason);
            Effects::redraw()
        }
    }
}

/// The answer to `fas`/`far`/`faa`/`fal`/`fds`/`fdr`/`fda`/`fdl` (#196): no optimistic update, so
/// nothing changes until this lands. On success, reloads the library so Library's tabs and
/// Home's blocks (both read
/// `state.library`) pick up the change -- there is otherwise no moment that asks again on its
/// own, since the library loads once per session. Left alone if the library was never loaded at
/// all (favorited from search, before ever visiting Library or Home): nothing to refresh yet.
fn on_favorited(state: &mut State, favorite: bool, result: Result<Payload, String>) -> Effects {
    match result {
        Ok(_) => {}
        Err(reason) => {
            state.last_error = Some(reason);
            return Effects::redraw();
        }
    }
    state.notice = Some(
        if favorite {
            "Added to favorites"
        } else {
            "Removed from favorites"
        }
        .to_string(),
    );
    let mut effects = Effects::redraw();
    if let Some(library) = &mut state.library {
        library.generation += 1;
        library.phase = browse::Phase::Loading;
        library.playlists_phase = browse::Phase::Loading;
        library.artists_phase = browse::Phase::Loading;
        // shortcut: the cursor resets to the top of each list once the reload lands, rather than
        // following the row that was favorited; upgrade to a local retain-by-id if pruning lists
        // turns out to be common.
        effects.commands.extend(library_commands(
            library.generation,
            Request::Library {
                limit: Some(library::PAGE_SIZE),
            },
        ));
    }
    effects
}

/// The answer to opening a view, or to asking it for more tracks: the same request either way, so
/// what tells them apart is whether the view was still loading.
/// A page for one of the artist's three lists failed: only one can be waiting at a time (the
/// interface asks for the next page of the list being looked at), so whichever is marked as
/// loading is the one this failure was for.
fn clear_pending(artist: &mut browse::ArtistView) {
    artist.top_tracks.loading = false;
    artist.albums.loading = false;
    artist.singles.loading = false;
}

/// The view pushed with `serial`, wherever it is: the one opened from a search result, from the
/// library, or from Home — whichever stack actually has it, regardless of which section the user
/// has since moved to.
fn find_view(state: &mut State, serial: u64) -> Option<&mut browse::View> {
    if let Some(view) = state.search_views.find_mut(serial) {
        Some(view)
    } else if let Some(view) = state.library_views.find_mut(serial) {
        Some(view)
    } else {
        state.home_views.find_mut(serial)
    }
}

fn on_view_response(state: &mut State, serial: u64, result: Result<Payload, String>) -> Effects {
    match find_view(state, serial) {
        Some(browse::View::TrackList(view)) => {
            let opening = view.phase == browse::Phase::Loading;
            match result {
                // Only `gr` opens an album with just its id and title known (`open_album_view`): the
                // answer carries the album's own details, so the header ends up as complete as
                // everywhere else.
                Ok(Payload::Album { album, tracks }) if opening => {
                    view.header = Header::Album(album);
                    view.tracks = crate::list::Found::from_page(tracks);
                    view.phase = browse::Phase::Done;
                }
                Ok(Payload::Tracks { page, .. }) => {
                    if opening {
                        view.tracks = crate::list::Found::from_page(page);
                        view.phase = browse::Phase::Done;
                    } else {
                        view.tracks.append(Some(page));
                    }
                }
                Ok(_) => {
                    let reason = "the daemon answered something unexpected".to_string();
                    if opening {
                        view.phase = browse::Phase::Failed(reason);
                    } else {
                        view.tracks.loading = false;
                        state.last_error = Some(reason);
                    }
                }
                Err(reason) => {
                    if opening {
                        view.phase = browse::Phase::Failed(reason);
                    } else {
                        view.tracks.loading = false;
                        state.last_error = Some(format!("could not load more results: {reason}"));
                    }
                }
            }
        }
        Some(browse::View::Artist(artist)) => {
            let opening = artist.phase == browse::Phase::Loading;
            match result {
                // The one request that opens the page: everything it shows, at once.
                Ok(Payload::Artist {
                    artist: summary,
                    bio,
                    top_tracks,
                    albums,
                    singles,
                    similar,
                }) if opening => {
                    artist.name = summary.name;
                    artist.picture = summary.picture;
                    artist.bio = bio;
                    artist.top_tracks = crate::list::Found::from_page(top_tracks);
                    artist.albums = crate::list::Found::from_page(albums);
                    artist.singles = crate::list::Found::from_page(singles);
                    match similar {
                        Some(page) => {
                            artist.similar = crate::list::Found::from_page(page);
                            artist.similar_failed = false;
                        }
                        None => {
                            artist.similar = crate::list::Found::default();
                            artist.similar_failed = true;
                        }
                    }
                    artist.phase = browse::Phase::Done;
                }
                // A later page of one of its three lists.
                Ok(Payload::Tracks { page, .. }) => artist.top_tracks.append(Some(page)),
                Ok(Payload::Albums {
                    from: phonia_ipc::AlbumListRef::ArtistAlbums { .. },
                    page,
                }) => artist.albums.append(Some(page)),
                Ok(Payload::Albums {
                    from: phonia_ipc::AlbumListRef::ArtistSingles { .. },
                    page,
                }) => artist.singles.append(Some(page)),
                Ok(_) => {
                    let reason = "the daemon answered something unexpected".to_string();
                    if opening {
                        artist.phase = browse::Phase::Failed(reason);
                    } else {
                        clear_pending(artist);
                        state.last_error = Some(reason);
                    }
                }
                Err(reason) => {
                    if opening {
                        artist.phase = browse::Phase::Failed(reason);
                    } else {
                        clear_pending(artist);
                        state.last_error = Some(format!("could not load more results: {reason}"));
                    }
                }
            }
        }
        Some(browse::View::Folder(folder)) => {
            let opening = folder.phase == browse::Phase::Loading;
            match result {
                Ok(Payload::PlaylistFolder { page, .. }) => {
                    if opening {
                        folder.entries = crate::list::Found::from_page(page);
                        folder.phase = browse::Phase::Done;
                    } else {
                        folder.entries.append(Some(page));
                    }
                }
                Ok(_) => {
                    let reason = "the daemon answered something unexpected".to_string();
                    if opening {
                        folder.phase = browse::Phase::Failed(reason);
                    } else {
                        folder.entries.loading = false;
                        state.last_error = Some(reason);
                    }
                }
                Err(reason) => {
                    if opening {
                        folder.phase = browse::Phase::Failed(reason);
                    } else {
                        folder.entries.loading = false;
                        state.last_error = Some(format!("could not load more results: {reason}"));
                    }
                }
            }
        }
        // Closed, or the answer to a view that is no longer open: nothing to show it in.
        None => return Effects::default(),
    }
    Effects::redraw()
}

/// What to tell about tracks added to the queue: how many, and why one was not, if one was not.
fn added_notice(added: usize, first_refused: Option<&phonia_ipc::Rejected>) -> String {
    let tracks = |n: usize| {
        if n == 1 {
            "1 track".to_string()
        } else {
            format!("{n} tracks")
        }
    };
    match (added, first_refused) {
        (0, None) => "There was nothing to add".to_string(),
        (0, Some(refused)) => format!("Not added: {}", refused.reason),
        (n, None) => format!("Added {}", tracks(n)),
        (n, Some(refused)) => format!("Added {} (not added: {})", tracks(n), refused.reason),
    }
}

/// Counts down to the next attempt to connect, repainting when the seconds shown change.
fn tick(state: &mut State) -> Effects {
    let Connection::Disconnected { retry_in, .. } = &mut state.connection else {
        return Effects::default();
    };
    let shown = seconds_left(*retry_in);
    *retry_in = retry_in.saturating_sub(TICK);
    if seconds_left(*retry_in) == shown {
        Effects::default()
    } else {
        Effects::redraw()
    }
}

/// The wait as shown to a person: whole seconds, rounded up, so "0" is never shown while waiting.
pub fn seconds_left(retry_in: Duration) -> u64 {
    retry_in.as_millis().div_ceil(1000) as u64
}

fn on_daemon_event(state: &mut State, event: Event) -> Effects {
    match event {
        // A client that fell behind is given the whole state again: it replaces what is held.
        Event::Resync { status, queue, .. } => {
            state.status = Some(status);
            state.queue = Some(queue);
            clamp_queue_cursor(state);
            Effects::redraw()
        }
        Event::QueueChanged { queue } => {
            state.queue = Some(queue);
            clamp_queue_cursor(state);
            Effects::redraw()
        }
        Event::RecentlyPlayedChanged { items } => {
            state.recently_played = Some(items);
            Effects::redraw()
        }
        Event::StateChanged { state: new_state } => {
            set_status(state, |status| {
                status.state = new_state;
                // The sink is gone for certain once the engine stops: nothing else says so, and
                // a stopped engine has nothing playing for a stale verdict to be mistaken for.
                if new_state == phonia_ipc::State::Stopped {
                    status.output = phonia_ipc::Output::Closed;
                    status.sink_report = None;
                }
            });
            Effects::redraw()
        }
        Event::Position {
            position_ms,
            duration_ms,
        } => {
            set_status(state, |status| {
                status.position_ms = position_ms;
                status.duration_ms = duration_ms;
            });
            Effects::redraw()
        }
        Event::TrackStarted {
            item_id,
            source,
            title,
            artist,
            duration_ms,
            spec,
            quality,
            cover,
            replay_gain,
            ..
        } => {
            set_status(state, |status| {
                status.track = Some(Track {
                    item_id,
                    source,
                    title,
                    artist,
                    duration_ms,
                    quality,
                    cover,
                    replay_gain,
                });
                status.spec = Some(spec);
                // Only reached once a track has actually started, which `start_track` only
                // reports once its sink opened successfully.
                status.output = phonia_ipc::Output::Open;
            });
            // A track starting means whatever failed before it is no longer the latest word on
            // the signal path.
            state.playback_error = None;
            Effects::redraw()
        }
        Event::VolumeChanged { percent, muted } => {
            set_status(state, |status| {
                status.volume = Some(phonia_ipc::Volume { percent, muted });
            });
            Effects::redraw()
        }
        Event::OutputChanged { route } => {
            set_status(state, |status| {
                // Cleared pre-emptively: most exclusive cards have no hardware volume of their
                // own, and the daemon's own VolumeChanged (published right after, when the new
                // output does have one) fills it back in immediately.
                if route.mode == phonia_ipc::OutputMode::Exclusive {
                    status.volume = None;
                }
                status.route = Some(route);
            });
            Effects::redraw()
        }
        Event::Seeked { position_ms } => {
            set_status(state, |status| status.position_ms = position_ms);
            Effects::redraw()
        }
        Event::SeekRejected { reason } => {
            state.last_error = Some(format!("seek rejected: {reason}"));
            Effects::redraw()
        }
        Event::TrackEnded { .. } => {
            set_status(state, |status| {
                status.track = None;
                status.spec = None;
                // Deliberately NOT cleared here: a `SinkReport` is sent once per sink *open*, not
                // once per track, so gapless tracks of the same format share one and it must
                // survive the one that produced it ending.
            });
            Effects::redraw()
        }
        Event::SinkReport(report) => {
            set_status(state, |status| status.sink_report = Some(report));
            // A sink actually opening (reports only ever come from one that did) means any
            // earlier refusal is stale.
            state.playback_error = None;
            Effects::redraw()
        }
        Event::Error { message } => {
            state.playback_error = Some(message);
            Effects::redraw()
        }
        Event::OutputReleased { by, .. } => {
            set_status(state, |status| {
                status.output = phonia_ipc::Output::Released { by };
                status.sink_report = None;
            });
            Effects::redraw()
        }
        Event::OutputAcquired => {
            set_status(state, |status| status.output = phonia_ipc::Output::Open);
            Effects::redraw()
        }
        // The connection closes right after; that is what is shown. Events this version does not
        // know are ignored.
        _ => Effects::default(),
    }
}

/// Keeps the cursor on the queue when the queue got shorter under it.
fn clamp_queue_cursor(state: &mut State) {
    let len = queue_len(state);
    state.queue_cursor.clamp(len);
}

fn queue_len(state: &State) -> usize {
    state.queue.as_ref().map_or(0, |queue| queue.items.len())
}

/// Whether the keys that act on a queue entry mean something now: the queue is on screen and has
/// the focus.
fn in_queue(state: &State) -> bool {
    state.focus == Focus::Main && state.section() == Section::Queue
}

/// The cursor `V` marks a block on: the queue's, the search's track list with no view open over
/// it, or an open view's own track list (an album's, a playlist's, a radio's, or an artist's top
/// tracks, opened from Search, Library or Home alike). `None` anywhere else (the sidebar, an
/// artist's other tabs, a folder), where a block selection means nothing.
fn visual_cursor(state: &mut State) -> Option<&mut Cursor> {
    if in_queue(state) && queue_len(state) > 0 {
        return Some(&mut state.queue_cursor);
    }
    if state.focus == Focus::Main
        && state.section() == Section::Search
        && state.search_views.is_empty()
        && state.search.tab == Tab::Tracks
        && state.search.phase == Phase::Done
        && !state.search.tracks.items.is_empty()
    {
        return Some(&mut state.search.tracks.cursor);
    }
    if state.focus == Focus::Main
        && let Some(found) = open_tracks_mut(state)
        && !found.items.is_empty()
    {
        return Some(&mut found.cursor);
    }
    None
}

/// The track list an open view is showing right now, if it is showing one: an album's, a
/// playlist's, or a radio's own tracks, or an artist's top tracks while that tab is selected.
/// `None` for an artist's other tabs, a folder, or when nothing is open.
fn open_tracks_mut(state: &mut State) -> Option<&mut crate::list::Found<phonia_ipc::TrackSummary>> {
    match active_stack_mut(state)?.top_mut()? {
        browse::View::TrackList(view) if view.phase == browse::Phase::Done => {
            Some(&mut view.tracks)
        }
        browse::View::Artist(artist)
            if artist.phase == browse::Phase::Done
                && artist.tab == browse::ArtistTab::TopTracks =>
        {
            Some(&mut artist.top_tracks)
        }
        _ => None,
    }
}

/// Takes the marked block out of `found` (dropping any track TIDAL will not stream here) and
/// leaves visual mode, for one `QueueAdd` instead of the single row's.
fn take_marked_tracks(
    found: &mut crate::list::Found<phonia_ipc::TrackSummary>,
) -> Vec<phonia_ipc::NewTrack> {
    let marked = found.cursor.marked();
    let (start, end) = (*marked.start(), *marked.end());
    found.cursor.end_visual();
    found.items[start..=end]
        .iter()
        .filter(|track| track.streamable)
        .filter_map(|track| phonia_ipc::source::tidal(&track.id).ok())
        .map(|source| phonia_ipc::NewTrack { source })
        .collect()
}

/// Applies a change to the held status, if there is one (there always should be, once connected).
fn set_status(state: &mut State, change: impl FnOnce(&mut Status)) {
    if let Some(status) = &mut state.status {
        change(status);
    }
}

fn on_key(state: &mut State, event: KeyEvent) -> Effects {
    if state.now_playing_cover {
        let key = Key::from_event(event);
        return match keymap::resolve(&[], key) {
            Resolution::Action(Action::Quit) if key == Key::ctrl('c') => {
                Effects::command(Cmd::Quit)
            }
            Resolution::Action(Action::Escape) => {
                state.now_playing_cover = false;
                Effects::redraw()
            }
            _ => Effects::default(),
        };
    }
    // A notice is read once: the next key takes it away.
    let had_notice = state.notice.take().is_some();
    let mut effects = on_key_now(state, event);
    effects.redraw |= had_notice;
    effects
}

fn on_key_now(state: &mut State, event: KeyEvent) -> Effects {
    let key = Key::from_event(event);
    if state.help {
        return on_key_in_help(state, key);
    }
    // While a search is being typed every key is text or editing, not a command.
    if state.search.editing {
        return on_key_typing(state, event);
    }
    match keymap::resolve(&state.pending, key) {
        Resolution::Pending => {
            state.pending.push(key);
            Effects::default()
        }
        Resolution::None => {
            state.pending.clear();
            Effects::default()
        }
        Resolution::Action(action) => {
            state.pending.clear();
            apply(state, action)
        }
    }
}

/// Keys while the line of the search is being typed. A printable key is a character (so `q` and
/// `j` are letters here), and what edits the line is listed in [`keymap::TYPING`].
fn on_key_typing(state: &mut State, event: KeyEvent) -> Effects {
    let control = event.modifiers.contains(KeyModifiers::CONTROL);
    let alt = event.modifiers.contains(KeyModifiers::ALT);
    let input = &mut state.search.input;
    match event.code {
        KeyCode::Char('c') if control => return Effects::command(Cmd::Quit),
        KeyCode::Esc => state.search.editing = false,
        KeyCode::Enter => {
            state.search.editing = false;
            let query = state.search.input.text().to_string();
            // Empty, it only stops the typing; otherwise the results are what comes next.
            state.focus = Focus::Main;
            let mut effects = submit_search(state, &query);
            effects.redraw = true;
            return effects;
        }
        KeyCode::Left => input.left(),
        KeyCode::Right => input.right(),
        KeyCode::Home => input.home(),
        KeyCode::End => input.end(),
        KeyCode::Char('a') if control => input.home(),
        KeyCode::Char('e') if control => input.end(),
        KeyCode::Char('w') if control => input.delete_word_back(),
        KeyCode::Char('u') if control => input.delete_to_start(),
        KeyCode::Backspace => input.backspace(),
        KeyCode::Delete => input.delete(),
        // A character, unless it is a chord with Control or Alt that this line has no use for.
        KeyCode::Char(c) if !control && !alt => input.insert(c),
        _ => return Effects::default(),
    }
    Effects::redraw()
}

/// The help covers the screen and answers only to what closes it, to the movement keys, which
/// scroll it when it is longer than the screen, and to `Ctrl-c`, which always quits.
fn on_key_in_help(state: &mut State, key: Key) -> Effects {
    match keymap::resolve(&[], key) {
        Resolution::Action(Action::Quit) if key == Key::ctrl('c') => Effects::command(Cmd::Quit),
        Resolution::Action(Action::Quit | Action::ToggleHelp | Action::Escape) => {
            state.help = false;
            Effects::redraw()
        }
        Resolution::Action(
            action @ (Action::Down
            | Action::Up
            | Action::First
            | Action::Last
            | Action::HalfPageDown
            | Action::HalfPageUp),
        ) => scroll_help(state, action),
        _ => Effects::default(),
    }
}

/// How far the help can scroll: the lines it has beyond those that fit on the screen.
pub fn help_max_scroll(state: &State) -> usize {
    crate::view::help_overflow(state.size.1)
}

fn scroll_help(state: &mut State, action: Action) -> Effects {
    let max = help_max_scroll(state);
    let page = state.half_page();
    let before = state.help_scroll;
    state.help_scroll = match action {
        Action::Down => before + 1,
        Action::Up => before.saturating_sub(1),
        Action::First => 0,
        Action::Last => max,
        Action::HalfPageDown => before + page,
        Action::HalfPageUp => before.saturating_sub(page),
        _ => before,
    }
    .min(max);
    if state.help_scroll == before {
        Effects::default()
    } else {
        Effects::redraw()
    }
}

/// Scrolls the Lyrics panel: synced or plain alike, since both share one offset (see the doc
/// comment on `lyrics.rs`). With nothing loaded yet, or nothing to show once it has, there is
/// nothing to scroll.
fn scroll_lyrics(state: &mut State, action: Action) -> Effects {
    let panel_rows = crate::view::lyrics_panel_rows(state);
    let page = state.half_page();
    let position_ms = state.status.as_ref().map_or(0, |status| status.position_ms);
    let Some(current) = &mut state.lyrics else {
        return Effects::default();
    };
    let Some(lyrics) = &current.lyrics else {
        return Effects::default();
    };
    let rows = lyrics::body_rows(lyrics, panel_rows);
    let max = lyrics::max_scroll(lyrics, rows);
    let auto = lyrics::auto_offset(lyrics, position_ms, rows);
    let before = current.scroll.unwrap_or(auto);
    let new = match action {
        Action::Down => before + 1,
        Action::Up => before.saturating_sub(1),
        Action::First => 0,
        Action::Last => max,
        Action::HalfPageDown => before + page,
        Action::HalfPageUp => before.saturating_sub(page),
        _ => before,
    }
    .min(max);
    // Nothing actually moved: stay in auto-follow rather than locking onto a value that only
    // coincidentally matches it right now (there is nowhere to scroll to yet, or the key is
    // already at an end auto-follow sits at too) -- it would otherwise stop following the
    // current line later for no visible reason once there is somewhere to scroll to.
    if current.scroll.is_none() && new == auto {
        return Effects::default();
    }
    let changed = current.scroll != Some(new);
    current.scroll = Some(new);
    if changed {
        Effects::redraw()
    } else {
        Effects::default()
    }
}

/// What might have changed visibly, taken before and after handling an action that does not
/// already know on its own whether to redraw: cursor positions (the sidebar, the queue, a search's
/// or the library's own lists, and whatever is open on top of either one's stack), which tab and
/// which view is showing, and the two toggles (the focus, the help).
#[derive(PartialEq)]
struct Snapshot {
    focus: Focus,
    help: bool,
    sidebar: Cursor,
    queue_cursor: Cursor,
    search_tab: Tab,
    search_cursors: [Cursor; 4],
    search_view: Option<u64>,
    library_tab: Option<LibraryTab>,
    library_cursors: Option<[Cursor; 4]>,
    library_view: Option<u64>,
    home_cursor: Cursor,
    home_view: Option<u64>,
    /// The cursor of whatever is open on top of the current section's stack, since moving within
    /// an opened album, playlist or artist page does not otherwise touch anything above.
    browsing_cursor: Option<Cursor>,
}

fn snapshot(state: &mut State) -> Snapshot {
    Snapshot {
        focus: state.focus,
        help: state.help,
        sidebar: state.sidebar,
        queue_cursor: state.queue_cursor,
        home_cursor: state.home_cursor,
        home_view: state.home_views.top_serial(),
        search_tab: state.search.tab,
        search_cursors: state.search.list_cursors(),
        search_view: state.search_views.top_serial(),
        library_tab: state.library.as_ref().map(|library| library.tab),
        library_cursors: state.library.as_ref().map(LibraryState::list_cursors),
        library_view: state.library_views.top_serial(),
        browsing_cursor: browsing_cursor(state),
    }
}

/// The stack of views the section that has one (search, the library, or Home) is showing now, if
/// the current section is one of those.
fn active_stack_mut(state: &mut State) -> Option<&mut Stack> {
    match state.section() {
        Section::Search => Some(&mut state.search_views),
        Section::Library => Some(&mut state.library_views),
        Section::Home => Some(&mut state.home_views),
        _ => None,
    }
}

/// The cursor of whatever is open on top of the current section's stack: an album's or a
/// playlist's tracks, or one of an artist's three lists.
fn browsing_cursor(state: &mut State) -> Option<Cursor> {
    let (_, cursor) = view_list_mut(active_stack_mut(state)?.top_mut()?);
    Some(*cursor)
}

/// The list a view holds, whichever of its three shapes it is: its length, and a mutable
/// reference to its own cursor (which also carries where it was last scrolled to, see
/// `view::keep_in_view`).
fn view_list_mut(view: &mut browse::View) -> (usize, &mut Cursor) {
    match view {
        browse::View::TrackList(view) => (view.tracks.items.len(), &mut view.tracks.cursor),
        browse::View::Artist(artist) => match artist.current_list() {
            browse::ListRef::Tracks(found) => (found.items.len(), &mut found.cursor),
            browse::ListRef::Albums(found) => (found.items.len(), &mut found.cursor),
            browse::ListRef::Artists(found) => (found.items.len(), &mut found.cursor),
        },
        browse::View::Folder(folder) => (folder.entries.items.len(), &mut folder.entries.cursor),
    }
}

fn apply(state: &mut State, action: Action) -> Effects {
    let before = snapshot(state);
    match action {
        Action::Quit => return Effects::command(Cmd::Quit),
        Action::Reconnect => return reconnect(state),
        Action::ToggleHelp => {
            state.help = !state.help;
            state.help_scroll = 0;
        }
        Action::ShowNowPlayingCover => {
            state.now_playing_cover = true;
            return Effects::redraw();
        }
        Action::Escape => {
            state.queue_cursor.end_visual();
            state.search.tracks.cursor.end_visual();
            if let Some(found) = open_tracks_mut(state) {
                found.cursor.end_visual();
            }
        }
        Action::Visual => {
            if let Some(cursor) = visual_cursor(state) {
                cursor.toggle_visual();
            }
        }
        Action::FocusNext => {
            state.focus = match state.focus {
                Focus::Sidebar => Focus::Main,
                Focus::Main if state.sidebar_shown() => Focus::Sidebar,
                Focus::Main => Focus::Main,
            }
        }
        Action::FocusSidebar => {
            if !pop_view_if_browsing(state) && state.sidebar_shown() {
                state.focus = Focus::Sidebar;
            }
        }
        Action::Back => {
            pop_view_if_browsing(state);
        }
        Action::FocusMain => state.focus = Focus::Main,
        Action::Section(index) => state.sidebar.select(index, Section::ALL.len()),
        Action::Down
        | Action::Up
        | Action::First
        | Action::Last
        | Action::HalfPageDown
        | Action::HalfPageUp => {
            // The lyrics have no cursor to move (see the module doc comment on `lyrics.rs`):
            // these keys scroll the panel instead, synced or plain alike.
            if state.focus == Focus::Main && state.section() == Section::Lyrics {
                return scroll_lyrics(state, action);
            }
            move_cursor(state, action);
            let commands = load_more_results(state);
            if !commands.is_empty() {
                return Effects {
                    redraw: true,
                    commands,
                };
            }
        }
        Action::TogglePause
        | Action::Next
        | Action::Previous
        | Action::SeekBack
        | Action::SeekForward
        | Action::VolumeUp
        | Action::VolumeDown
        | Action::ToggleMute
        | Action::ToggleShuffle
        | Action::CycleRepeat
        | Action::ToggleAutoplay => return send_playback(state, action),
        Action::Activate => {
            // In the sidebar, Enter opens the section; in the queue, it plays the entry.
            if state.focus == Focus::Sidebar {
                state.focus = Focus::Main;
            } else if state.section() == Section::Search {
                if !state.search_views.is_empty() {
                    return act_in_view(state, action);
                }
                // Enter plays the result under the cursor; with none, it opens the line.
                if state.search.selected().is_some() {
                    return act_on_result(state, action);
                }
                state.search.editing = true;
                return Effects::redraw();
            } else if state.section() == Section::Library {
                return if state.library_views.is_empty() {
                    act_on_library_result(state, action)
                } else {
                    act_in_view(state, action)
                };
            } else if state.section() == Section::Lyrics {
                // Nothing to open or play from here.
                return Effects::default();
            } else if state.section() == Section::Home {
                return if state.home_views.is_empty() {
                    act_on_home_result(state, action)
                } else {
                    act_in_view(state, action)
                };
            } else {
                return edit_queue(state, action);
            }
        }
        Action::RemoveEntry | Action::MoveEntryDown | Action::MoveEntryUp | Action::ClearQueue => {
            return edit_queue(state, action);
        }
        Action::GoCurrent => {
            let playing = state.queue.as_ref().and_then(|queue| {
                let current = queue.current?;
                queue.items.iter().position(|item| item.id == current)
            });
            match playing {
                Some(index) if in_queue(state) => {
                    let len = queue_len(state);
                    state.queue_cursor.select(index, len);
                }
                _ => return Effects::default(),
            }
        }
        Action::OpenArtist | Action::OpenAlbum | Action::Favorite(..) => {
            return match state.section() {
                Section::Search if state.search_views.is_empty() => act_on_result(state, action),
                Section::Search => act_in_view(state, action),
                Section::Library if state.library_views.is_empty() => {
                    act_on_library_result(state, action)
                }
                Section::Library => act_in_view(state, action),
                Section::Home if state.home_views.is_empty() => act_on_home_result(state, action),
                Section::Home => act_in_view(state, action),
                Section::Queue => match action {
                    Action::Favorite(kind, favorite) => favorite_queue_entry(state, kind, favorite),
                    Action::OpenArtist => open_queue_artist(state),
                    _ => open_queue_album(state),
                },
                Section::Lyrics => Effects::default(),
            };
        }
        Action::AddToQueue | Action::AddNext => {
            return match state.section() {
                Section::Search if state.search_views.is_empty() => act_on_result(state, action),
                Section::Search => act_in_view(state, action),
                Section::Library if state.library_views.is_empty() => {
                    act_on_library_result(state, action)
                }
                Section::Library => act_in_view(state, action),
                Section::Home if state.home_views.is_empty() => act_on_home_result(state, action),
                Section::Home => act_in_view(state, action),
                Section::Queue | Section::Lyrics => Effects::default(),
            };
        }
        Action::OpenRadio => {
            return match state.section() {
                Section::Search if state.search_views.is_empty() => act_on_result(state, action),
                Section::Search => act_in_view(state, action),
                Section::Library if state.library_views.is_empty() => {
                    act_on_library_result(state, action)
                }
                Section::Library => act_in_view(state, action),
                Section::Home if state.home_views.is_empty() => act_on_home_result(state, action),
                Section::Home => act_in_view(state, action),
                // A queue entry (and "now playing" generally) is a deliberate follow-up: it
                // needs its own place to show an opened radio in, which neither section has
                // today (see docs/DECISIONS.md).
                Section::Queue | Section::Lyrics => Effects::default(),
            };
        }
        Action::StartSearch => {
            // From anywhere: any album or playlist open is left, and typing starts.
            state.search_views = Stack::default();
            let index = Section::ALL
                .iter()
                .position(|section| *section == Section::Search)
                .unwrap_or(0);
            state.sidebar.select(index, Section::ALL.len());
            state.focus = Focus::Main;
            state.search.editing = true;
            return Effects::redraw();
        }
        Action::TabNext | Action::TabPrevious => {
            // An artist page (only ever opened from a search result, never from the library) has
            // three lists to switch between; anything else open (an album, a playlist) has one.
            if let Some(browse::View::Artist(artist)) =
                active_stack_mut(state).and_then(Stack::top_mut)
            {
                let tab = artist.tab;
                artist.tab = if action == Action::TabNext {
                    tab.next()
                } else {
                    tab.previous()
                };
                return if artist.tab == tab {
                    Effects::default()
                } else {
                    Effects::redraw()
                };
            }
            match state.section() {
                Section::Search if state.search_views.is_empty() => {
                    let tab = state.search.tab;
                    state.search.tab = if action == Action::TabNext {
                        tab.next()
                    } else {
                        tab.previous()
                    };
                    return if state.search.tab == tab {
                        Effects::default()
                    } else {
                        Effects::redraw()
                    };
                }
                Section::Library if state.library_views.is_empty() => {
                    let Some(library) = &mut state.library else {
                        return Effects::default();
                    };
                    let tab = library.tab;
                    library.tab = if action == Action::TabNext {
                        tab.next()
                    } else {
                        tab.previous()
                    };
                    return if library.tab == tab {
                        Effects::default()
                    } else {
                        Effects::redraw()
                    };
                }
                // A track list (an album or a playlist) has one list: nothing to switch.
                _ => return Effects::default(),
            }
        }
    }
    if snapshot(state) == before {
        Effects::default()
    } else {
        Effects::redraw()
    }
}

/// Sends a playback request, if there is a connection to send it to; refused, silently, while
/// there is none, rather than queued for later. One that cannot be made (a volume on an exclusive
/// card) is explained instead.
fn send_playback(state: &mut State, action: Action) -> Effects {
    if state.connection != Connection::Connected {
        return Effects::default();
    }
    let had_error = state.last_error.take().is_some();
    match request_for(state, action) {
        Ok(request) => Effects {
            // Nothing visible changes from sending it, except clearing a previous error.
            redraw: had_error,
            commands: vec![Cmd::Send(request)],
        },
        Err(reason) => {
            state.last_error = Some(reason);
            Effects::redraw()
        }
    }
}

/// The request a playback key stands for, given what is known of the daemon now.
fn request_for(state: &State, action: Action) -> Result<Request, String> {
    let volume = || -> Result<phonia_ipc::Volume, String> {
        if !state.has(CAP_VOLUME) {
            return Err(
                "this phoniad is too old to set the volume: restart it after updating".to_string(),
            );
        }
        state
            .status
            .as_ref()
            .and_then(|status| status.volume)
            .ok_or_else(|| {
                "this output has no volume to set: it's an exclusive card with no hardware mixer \
                 control of its own. Use the DAC's own knob, or switch to a shared output"
                    .to_string()
            })
    };
    let step = |volume: phonia_ipc::Volume, change: i16| Request::SetVolume {
        percent: (i16::from(volume.percent) + change).clamp(0, 100) as u8,
    };
    Ok(match action {
        Action::TogglePause => Request::TogglePause,
        Action::Next => Request::Next,
        Action::Previous => Request::Previous,
        Action::SeekBack => Request::Seek {
            target: SeekTarget::Backward { ms: SEEK_STEP_MS },
        },
        Action::SeekForward => Request::Seek {
            target: SeekTarget::Forward { ms: SEEK_STEP_MS },
        },
        Action::VolumeUp => step(volume()?, VOLUME_STEP),
        Action::VolumeDown => step(volume()?, -VOLUME_STEP),
        Action::ToggleMute => Request::SetMute {
            mute: !volume()?.muted,
        },
        Action::ToggleShuffle => Request::SetShuffle {
            shuffle: !state.queue.as_ref().is_some_and(|queue| queue.shuffle),
        },
        Action::CycleRepeat => Request::SetRepeat {
            repeat: match state.queue.as_ref().map(|queue| queue.repeat) {
                Some(Repeat::Off) | None => Repeat::All,
                Some(Repeat::All) => Repeat::One,
                Some(Repeat::One) => Repeat::Off,
            },
        },
        Action::ToggleAutoplay => {
            if !state.has(phonia_ipc::CAP_AUTOPLAY) {
                return Err(
                    "this phoniad cannot autoplay: it needs protocol 1.13 and a TIDAL login"
                        .to_string(),
                );
            }
            Request::SetAutoplay {
                autoplay: !state.queue.as_ref().is_some_and(|queue| queue.autoplay),
            }
        }
        _ => unreachable!("not a request: {action:?}"),
    })
}

/// Asks to connect now, if the daemon is not connected.
fn reconnect(state: &mut State) -> Effects {
    match state.connection {
        Connection::Disconnected { .. } | Connection::Refused { .. } => {
            state.connection = Connection::Connecting;
            Effects {
                redraw: true,
                commands: vec![Cmd::RetryNow],
            }
        }
        Connection::Connecting | Connection::Connected => Effects::default(),
    }
}

/// Asks for the next page of the list being looked at (a search's or the library's own, or
/// whatever is open on top of either one's stack), when the cursor has come near the end of what
/// is loaded and there is more.
fn load_more_results(state: &mut State) -> Vec<Cmd> {
    if state.focus != Focus::Main || state.search.editing {
        return Vec::new();
    }
    if !matches!(state.section(), Section::Search | Section::Library) {
        return Vec::new();
    }
    if let Some(serial) = active_stack_mut(state).and_then(|stack| stack.top_serial()) {
        let Some(view) = active_stack_mut(state).and_then(Stack::top_mut) else {
            return Vec::new();
        };
        let request = match view {
            browse::View::TrackList(view) if view.phase == browse::Phase::Done => {
                view.tracks.next_offset().map(|offset| Request::Tracks {
                    from: view.of.clone(),
                    offset,
                    limit: Some(crate::search::PAGE_SIZE),
                })
            }
            browse::View::Artist(artist) if artist.phase == browse::Phase::Done => {
                let id = artist.id.clone();
                let tab = artist.tab;
                match artist.current_list() {
                    browse::ListRef::Tracks(found) => {
                        found.next_offset().map(|offset| Request::Tracks {
                            from: phonia_ipc::CatalogRef::ArtistTopTracks { id },
                            offset,
                            limit: Some(crate::search::PAGE_SIZE),
                        })
                    }
                    browse::ListRef::Albums(found) => {
                        found.next_offset().map(|offset| Request::Albums {
                            from: if tab == browse::ArtistTab::Albums {
                                phonia_ipc::AlbumListRef::ArtistAlbums { id }
                            } else {
                                phonia_ipc::AlbumListRef::ArtistSingles { id }
                            },
                            offset,
                            limit: Some(crate::search::PAGE_SIZE),
                        })
                    }
                    // TIDAL caps "Fans also like" at one page; it is never paged further.
                    browse::ListRef::Artists(_found) => None,
                }
            }
            browse::View::Folder(folder) if folder.phase == browse::Phase::Done => {
                let at = folder.folder.clone();
                folder
                    .entries
                    .next_offset()
                    .map(|offset| Request::PlaylistFolder {
                        folder: at,
                        offset,
                        limit: Some(crate::search::PAGE_SIZE),
                    })
            }
            _ => None,
        };
        return match request {
            Some(request) => vec![Cmd::Request {
                tag: Tag::View { serial },
                request,
            }],
            None => Vec::new(),
        };
    }
    match state.section() {
        Section::Search => {
            let tab = state.search.tab;
            match state.search.next_page(tab) {
                Some(request) => vec![Cmd::Request {
                    tag: Tag::SearchMore {
                        tab,
                        generation: state.search.generation,
                    },
                    request,
                }],
                None => Vec::new(),
            }
        }
        Section::Library => {
            let Some(library) = &mut state.library else {
                return Vec::new();
            };
            let tab = library.tab;
            let generation = library.generation;
            match library.next_page(tab) {
                Some(request) => vec![Cmd::Request {
                    tag: Tag::LibraryMore { tab, generation },
                    request,
                }],
                None => Vec::new(),
            }
        }
        Section::Home | Section::Queue | Section::Lyrics => Vec::new(),
    }
}

/// Enter, `a` and `A` on the result under the cursor: play it now, add it to the end of the
/// queue, or add it after the track playing. A track, an album or a playlist can be added; an
/// artist has no tracks to add until the artist view exists.
fn act_on_result(state: &mut State, action: Action) -> Effects {
    if state.section() != Section::Search
        || state.focus != Focus::Main
        || state.search.editing
        || state.search.phase != Phase::Done
    {
        return Effects::default();
    }
    let Some(selected) = state.search.selected() else {
        return Effects::default();
    };
    if matches!(action, Action::OpenArtist | Action::OpenAlbum) {
        return match selected {
            Selected::Track(track) => open_artist_or_album(
                state,
                action,
                track.artists.first().cloned(),
                track.album.clone(),
            ),
            _ => Effects::default(),
        };
    }
    // The direction is the key's (#196): `fa.` adds, `fd.` removes.
    if let Action::Favorite(kind, favorite) = action {
        let id = match selected {
            Selected::Track(track) => track_target(kind, track),
            Selected::Album(album) => album_target(kind, album),
            Selected::Artist(artist) if kind == phonia_ipc::CatalogKind::Artists => {
                Some(artist.id.clone())
            }
            Selected::Artist(_) => None,
            // Following/unfollowing a playlist is not implemented yet (#196 part 2): this reaches
            // the daemon and comes back as an error, from a search result only.
            Selected::Playlist(playlist) if kind == phonia_ipc::CatalogKind::Playlists => {
                Some(playlist.id.clone())
            }
            Selected::Playlist(_) => None,
        };
        return send_favorite(state, kind, id, favorite);
    }
    if action == Action::OpenRadio {
        return match selected {
            Selected::Track(track) => {
                open_track_radio(state, track.id.clone(), track.title.clone())
            }
            _ => Effects::default(),
        };
    }
    // Enter opens an album or a playlist, to see its tracks, instead of playing it whole.
    if action == Action::Activate {
        match selected {
            Selected::Album(album) => {
                let album = album.clone();
                return open_track_list(
                    state,
                    phonia_ipc::CatalogRef::Album {
                        id: album.id.clone(),
                    },
                    Header::Album(album),
                );
            }
            Selected::Playlist(playlist) => {
                let playlist = playlist.clone();
                return open_track_list(
                    state,
                    phonia_ipc::CatalogRef::Playlist {
                        id: playlist.id.clone(),
                    },
                    Header::Playlist(playlist),
                );
            }
            Selected::Artist(artist) => {
                return open_artist_view(
                    state,
                    artist.id.clone(),
                    artist.name.clone(),
                    artist.picture.clone(),
                );
            }
            Selected::Track(_) => {}
        }
    }
    // With a block marked over the track results, `a`/`A` add every marked, streamable track at
    // once, in list order, instead of just the one under the cursor.
    if matches!(action, Action::AddToQueue | Action::AddNext)
        && state.search.tab == Tab::Tracks
        && state.search.tracks.cursor.visual()
    {
        let marked = state.search.tracks.cursor.marked();
        let (start, end) = (*marked.start(), *marked.end());
        let tracks: Vec<_> = state.search.tracks.items[start..=end]
            .iter()
            .filter(|track| track.streamable)
            .filter_map(|track| phonia_ipc::source::tidal(&track.id).ok())
            .map(|source| phonia_ipc::NewTrack { source })
            .collect();
        state.search.tracks.cursor.end_visual();
        if tracks.is_empty() {
            state.last_error =
                Some("none of the marked tracks are available where you are".to_string());
            return Effects::redraw();
        }
        let at = if action == Action::AddNext {
            phonia_ipc::AddAt::Next
        } else {
            phonia_ipc::AddAt::End
        };
        return send_add(state, Request::QueueAdd { tracks, at }, false);
    }
    let play = action == Action::Activate;
    // Enter and `a` both go to the end of the queue; only `A` goes right after the track playing.
    // Activate only ever reaches here for a track (Album/Playlist/Artist return above), so this
    // is the same end-of-queue placement #160 gave an opened album's or playlist's own tracks.
    let at = if action == Action::AddNext {
        phonia_ipc::AddAt::Next
    } else {
        phonia_ipc::AddAt::End
    };
    let request = match selected {
        Selected::Track(track) => {
            if !track.streamable {
                state.last_error = Some(format!("{} is not available where you are", track.title));
                return Effects::redraw();
            }
            match phonia_ipc::source::tidal(&track.id) {
                Ok(source) => Request::QueueAdd {
                    tracks: vec![phonia_ipc::NewTrack { source }],
                    at,
                },
                Err(reason) => {
                    state.last_error = Some(reason);
                    return Effects::redraw();
                }
            }
        }
        Selected::Album(album) => Request::QueueAddFrom {
            from: phonia_ipc::CatalogRef::Album {
                id: album.id.clone(),
            },
            at,
        },
        Selected::Playlist(playlist) => Request::QueueAddFrom {
            from: phonia_ipc::CatalogRef::Playlist {
                id: playlist.id.clone(),
            },
            at,
        },
        // Enter opened the page above; a/A here add its most listened to tracks, whole.
        Selected::Artist(artist) => Request::QueueAddFrom {
            from: phonia_ipc::CatalogRef::ArtistTopTracks {
                id: artist.id.clone(),
            },
            at,
        },
    };
    send_add(state, request, play)
}

/// Enter, `a` and `A` on the row under the cursor of the library's own lists (not one already
/// opened from it): a favorite album or a playlist opens with Enter, the same as from a search
/// result. A favorite track is different from a track in an opened album: Enter plays just that
/// one track, not the whole list from there on — a favorites list has no natural queue order and
/// can run into the thousands, so queuing it whole from here would be an easy way to end up with
/// an enormous, unwanted queue. `a`/`A` always act on the one row: add it (a track), or add it
/// whole (an album or a playlist).
fn act_on_library_result(state: &mut State, action: Action) -> Effects {
    if state.section() != Section::Library || state.focus != Focus::Main {
        return Effects::default();
    }
    let Some(library) = &state.library else {
        return Effects::default();
    };
    let ready = match library.tab {
        LibraryTab::Playlists => library.playlists_phase == browse::Phase::Done,
        LibraryTab::FavoriteArtists => library.artists_phase == browse::Phase::Done,
        LibraryTab::FavoriteTracks | LibraryTab::FavoriteAlbums => {
            library.phase == browse::Phase::Done
        }
    };
    if !ready {
        return Effects::default();
    }
    let Some(selected) = library.selected() else {
        return Effects::default();
    };
    if matches!(action, Action::OpenArtist | Action::OpenAlbum) {
        return match selected {
            library::Selected::Track(track) => open_artist_or_album(
                state,
                action,
                track.artists.first().cloned(),
                track.album.clone(),
            ),
            // `gr` here would be a no-op anyway (it's already the album); only `ga` does
            // anything, and only if TIDAL credited an artist.
            library::Selected::Album(album) => {
                open_artist_or_album(state, action, album.artists.first().cloned(), None)
            }
            _ => Effects::default(),
        };
    }
    if action == Action::OpenRadio {
        return match selected {
            library::Selected::Track(track) => {
                open_track_radio(state, track.id.clone(), track.title.clone())
            }
            _ => Effects::default(),
        };
    }
    // The direction is the key's (#196): `fa.` adds, `fd.` removes. A Playlists-tab row is left
    // to the Entry-delegation branch below, which already no-ops for anything but Enter/`a`/`A`
    // -- following/unfollowing a playlist needs #196 part 2.
    if let Action::Favorite(kind, favorite) = action {
        let id = match selected {
            library::Selected::Track(track) => track_target(kind, track),
            library::Selected::Album(album) => album_target(kind, album),
            library::Selected::Artist(artist) if kind == phonia_ipc::CatalogKind::Artists => {
                Some(artist.id.clone())
            }
            library::Selected::Artist(_) | library::Selected::Entry(_) => None,
        };
        return send_favorite(state, kind, id, favorite);
    }
    // A row of the Playlists tab (now the root of TIDAL's own folder tree) is handled on its
    // own: a sub-folder opens into the stack, a playlist opens or adds exactly like elsewhere.
    if let library::Selected::Entry(entry) = selected {
        return act_on_folder_entry(state, action, entry.clone());
    }
    if action == Action::Activate {
        match selected {
            library::Selected::Album(album) => {
                let album = album.clone();
                return open_track_list(
                    state,
                    phonia_ipc::CatalogRef::Album {
                        id: album.id.clone(),
                    },
                    Header::Album(album),
                );
            }
            library::Selected::Artist(artist) => {
                return open_artist_view(
                    state,
                    artist.id.clone(),
                    artist.name.clone(),
                    artist.picture.clone(),
                );
            }
            library::Selected::Track(_) | library::Selected::Entry(_) => {}
        }
    }
    let play = action == Action::Activate;
    let at = if action == Action::AddToQueue {
        phonia_ipc::AddAt::End
    } else {
        phonia_ipc::AddAt::Next
    };
    let request = match selected {
        // Enter here plays just this one track: see the doc comment above for why.
        library::Selected::Track(track) => {
            if !track.streamable {
                state.last_error = Some(format!("{} is not available where you are", track.title));
                return Effects::redraw();
            }
            match phonia_ipc::source::tidal(&track.id) {
                Ok(source) => Request::QueueAdd {
                    tracks: vec![phonia_ipc::NewTrack { source }],
                    at,
                },
                Err(reason) => {
                    state.last_error = Some(reason);
                    return Effects::redraw();
                }
            }
        }
        library::Selected::Album(album) => Request::QueueAddFrom {
            from: phonia_ipc::CatalogRef::Album {
                id: album.id.clone(),
            },
            at,
        },
        // Enter opened the page above; a/A here add its most listened to tracks, whole.
        library::Selected::Artist(artist) => Request::QueueAddFrom {
            from: phonia_ipc::CatalogRef::ArtistTopTracks {
                id: artist.id.clone(),
            },
            at,
        },
        // Handled above, before this match.
        library::Selected::Entry(_) => return Effects::default(),
    };
    send_add(state, request, play)
}

/// What Enter, `a` or `A` do on one entry of a playlist folder (the library's Playlists tab at
/// its root, or an opened `browse::View::Folder`): a sub-folder opens with Enter and is left
/// alone by `a`/`A` (nothing sensible to add from one directly, the same "read-only" scope as
/// the rest of #39); a playlist behaves exactly as it does everywhere else.
fn act_on_folder_entry(
    state: &mut State,
    action: Action,
    entry: phonia_ipc::FolderEntry,
) -> Effects {
    match entry {
        phonia_ipc::FolderEntry::Folder { id, name, .. } => {
            if action == Action::Activate {
                open_folder_view(state, Some(id), name)
            } else {
                Effects::default()
            }
        }
        phonia_ipc::FolderEntry::Playlist(playlist) => {
            if action == Action::Activate {
                open_track_list(
                    state,
                    phonia_ipc::CatalogRef::Playlist {
                        id: playlist.id.clone(),
                    },
                    Header::Playlist(playlist),
                )
            } else if action == Action::AddToQueue || action == Action::AddNext {
                let at = if action == Action::AddToQueue {
                    phonia_ipc::AddAt::End
                } else {
                    phonia_ipc::AddAt::Next
                };
                send_add(
                    state,
                    Request::QueueAddFrom {
                        from: phonia_ipc::CatalogRef::Playlist { id: playlist.id },
                        at,
                    },
                    false,
                )
            } else {
                // Nothing sensible for OpenRadio: a playlist has no single track to seed one
                // with.
                Effects::default()
            }
        }
        phonia_ipc::FolderEntry::Unknown => Effects::default(),
    }
}

/// Opens a sub-folder from within a playlist folder (or from the library's root level): pushes
/// it in a loading state and asks for its first page, the same way an album or a playlist opens.
fn open_folder_view(state: &mut State, folder: Option<String>, name: String) -> Effects {
    if !require_browsable(state, "a playlist folder") {
        return Effects::redraw();
    }
    let serial = next_serial(state);
    let Some(stack) = active_stack_mut(state) else {
        return Effects::default();
    };
    stack.push(
        serial,
        browse::View::Folder(browse::FolderView::new(folder.clone(), name)),
    );
    Effects {
        redraw: true,
        commands: vec![Cmd::Request {
            tag: Tag::View { serial },
            request: Request::PlaylistFolder {
                folder,
                offset: 0,
                limit: Some(crate::library::PAGE_SIZE),
            },
        }],
    }
}

/// Sends a track, an album, a playlist or an artist's tracks to the queue: connected, and with the
/// catalog if the request needs it (adding a whole album, playlist or artist does).
fn send_add(state: &mut State, request: Request, play: bool) -> Effects {
    if state.connection != Connection::Connected {
        state.last_error = Some("not connected to phoniad".to_string());
        return Effects::redraw();
    }
    let needs_the_catalog = matches!(request, Request::QueueAddFrom { .. });
    if needs_the_catalog && !state.has(phonia_ipc::CAP_CATALOG) {
        state.last_error =
            Some("this phoniad cannot add albums or playlists: it needs protocol 1.6".to_string());
        return Effects::redraw();
    }
    state.last_error = None;
    Effects {
        redraw: true,
        commands: vec![Cmd::Request {
            tag: Tag::Add { play },
            request,
        }],
    }
}

/// Moves the cursor of the panel that has the focus. The main panel lists nothing yet.
fn move_cursor(state: &mut State, action: Action) {
    let page = state.half_page();
    let queue_len = queue_len(state);
    let search_tab = state.search.tab;
    let library_tab = state.library.as_ref().map(|library| library.tab);
    let browsing = state.focus == Focus::Main
        && matches!(
            state.section(),
            Section::Search | Section::Library | Section::Home
        )
        && active_stack_mut(state).is_some_and(|stack| !stack.is_empty());
    let (len, cursor) = if browsing {
        let Some(view) = active_stack_mut(state).and_then(Stack::top_mut) else {
            return;
        };
        view_list_mut(view)
    } else {
        match (state.focus, state.section()) {
            (Focus::Sidebar, _) => (Section::ALL.len(), &mut state.sidebar),
            (Focus::Main, Section::Queue) => (queue_len, &mut state.queue_cursor),
            (Focus::Main, Section::Search) => {
                let (cursor, len) = state.search.list_of(search_tab);
                (len, cursor)
            }
            (Focus::Main, Section::Library) => {
                let Some(library) = &mut state.library else {
                    return;
                };
                let (cursor, len) = library.list_of(library_tab.unwrap_or_default());
                (len, cursor)
            }
            // `apply` returns through `scroll_lyrics` before this is ever reached for Lyrics;
            // only here for exhaustiveness.
            (Focus::Main, Section::Lyrics) => return,
            (Focus::Main, Section::Home) => {
                let len = home::selectable_count(&home::rows(state));
                (len, &mut state.home_cursor)
            }
        }
    };
    match action {
        Action::Down => cursor.down(len),
        Action::Up => cursor.up(),
        Action::First => cursor.first(),
        Action::Last => cursor.last(len),
        Action::HalfPageDown => cursor.page_down(len, page),
        Action::HalfPageUp => cursor.page_up(page),
        _ => {}
    }
}

/// Closes the view on top, if the section with the focus is one with a stack and has one open.
fn pop_view_if_browsing(state: &mut State) -> bool {
    state.focus == Focus::Main && active_stack_mut(state).is_some_and(Stack::pop)
}

/// Opens an album or a playlist: pushes it in a loading state (its header is already known from
/// the result it came from) and asks for its first page of tracks.
/// Fails, saying why, unless there is a connection and it can browse the catalog. Shared by
/// whatever wants to open or add from a track list, an album, an artist...
fn require_browsable(state: &mut State, what: &str) -> bool {
    if state.connection != Connection::Connected {
        state.last_error = Some("not connected to phoniad".to_string());
        return false;
    }
    if !state.has(phonia_ipc::CAP_CATALOG) {
        state.last_error = Some(format!(
            "this phoniad cannot show {what}: it needs protocol 1.6"
        ));
        return false;
    }
    true
}

/// The next number to push a view with.
fn next_serial(state: &mut State) -> u64 {
    let serial = state.next_serial;
    state.next_serial += 1;
    serial
}

/// `ga` on the queue: the selected entry's artist page. The queue has no view stack of its own,
/// so it opens on the Library's, and the Library section comes to the front to show it.
fn open_queue_artist(state: &mut State) -> Effects {
    if !in_queue(state) {
        return Effects::default();
    }
    let Some(item) = state
        .queue
        .as_ref()
        .and_then(|queue| queue.items.get(state.queue_cursor.selected()))
    else {
        return Effects::default();
    };
    let Some(id) = item.artist_id.clone() else {
        state.last_error = Some("this track has no artist page to open".to_string());
        return Effects::redraw();
    };
    let name = item.artist.clone().unwrap_or_default();
    if !require_browsable(state, "artists") {
        return Effects::redraw();
    }
    let index = Section::ALL
        .iter()
        .position(|section| *section == Section::Library)
        .unwrap_or(0);
    state.sidebar.select(index, Section::ALL.len());
    open_artist_view(state, id, name, None)
}

/// `gr` in the queue: the album of the entry under the cursor. The queue carries the album's
/// id (since 1.17) and its cover, but not its title, so the header is named "Album" until the
/// answer brings the real one.
fn open_queue_album(state: &mut State) -> Effects {
    if !in_queue(state) {
        return Effects::default();
    }
    let Some(item) = state
        .queue
        .as_ref()
        .and_then(|queue| queue.items.get(state.queue_cursor.selected()))
    else {
        return Effects::default();
    };
    let Some(id) = item.album_id.clone() else {
        state.last_error = Some("this track has no album page to open".to_string());
        return Effects::redraw();
    };
    let cover = item.cover.clone();
    if !require_browsable(state, "albums") {
        return Effects::redraw();
    }
    let index = Section::ALL
        .iter()
        .position(|section| *section == Section::Library)
        .unwrap_or(0);
    state.sidebar.select(index, Section::ALL.len());
    open_album_view(state, id, "Album".to_string(), cover)
}

/// `faa`/`fas`/`far`/`fda`/`fds`/`fdr` in the queue: the direction is the key's. `fal`/`fdl` have
/// no playlist id to act on there and are left to the caller's own
/// `_ => open_queue_album(state)` fallback, which itself is a no-op without one -- same shape as
/// `far`/`faa`/`fdr`/`fda` on a row with nothing credited.
fn favorite_queue_entry(
    state: &mut State,
    kind: phonia_ipc::CatalogKind,
    favorite: bool,
) -> Effects {
    if !in_queue(state) {
        return Effects::default();
    }
    let Some(item) = state
        .queue
        .as_ref()
        .and_then(|queue| queue.items.get(state.queue_cursor.selected()))
    else {
        return Effects::default();
    };
    let id = match kind {
        phonia_ipc::CatalogKind::Tracks => item.source.strip_prefix("tidal:").map(str::to_string),
        phonia_ipc::CatalogKind::Albums => item.album_id.clone(),
        phonia_ipc::CatalogKind::Artists => item.artist_id.clone(),
        phonia_ipc::CatalogKind::Playlists | phonia_ipc::CatalogKind::Unknown => None,
    };
    send_favorite(state, kind, id, favorite)
}

/// The id `fas`/`far`/`faa`/`fds`/`fdr`/`fda` would act on for a track row, for the kind pressed;
/// `None` when the track carries nothing of that kind (no album, no artist credited, or
/// `fal`/`fdl`/`Unknown`, which never apply to a track row).
fn track_target(kind: phonia_ipc::CatalogKind, track: &phonia_ipc::TrackSummary) -> Option<String> {
    match kind {
        phonia_ipc::CatalogKind::Tracks => Some(track.id.clone()),
        phonia_ipc::CatalogKind::Albums => track.album.as_ref().map(|album| album.id.clone()),
        phonia_ipc::CatalogKind::Artists => track.artists.first().map(|artist| artist.id.clone()),
        phonia_ipc::CatalogKind::Playlists | phonia_ipc::CatalogKind::Unknown => None,
    }
}

/// The same, for an album row: only the album itself (`far`/`fdr`) and its first credited artist
/// (`faa`/`fda`) ever apply.
fn album_target(kind: phonia_ipc::CatalogKind, album: &phonia_ipc::AlbumSummary) -> Option<String> {
    match kind {
        phonia_ipc::CatalogKind::Albums => Some(album.id.clone()),
        phonia_ipc::CatalogKind::Artists => album.artists.first().map(|artist| artist.id.clone()),
        phonia_ipc::CatalogKind::Tracks
        | phonia_ipc::CatalogKind::Playlists
        | phonia_ipc::CatalogKind::Unknown => None,
    }
}

/// `fas`/`far`/`faa`/`fal`/`fds`/`fdr`/`fda`/`fdl` wherever a row of the matching kind is shown
/// (#196): `id` is `None` when the row has nothing of that kind to act on (same silent no-op as
/// `ga`/`gr`). No optimistic update -- nothing changes until `on_favorited` sees the answer.
fn send_favorite(
    state: &mut State,
    kind: phonia_ipc::CatalogKind,
    id: Option<String>,
    favorite: bool,
) -> Effects {
    let Some(id) = id else {
        return Effects::default();
    };
    if !require_browsable(state, "favorites") {
        return Effects::redraw();
    }
    state.last_error = None;
    Effects {
        redraw: true,
        commands: vec![Cmd::Request {
            tag: Tag::Favorite { favorite },
            request: Request::SetFavorite { kind, id, favorite },
        }],
    }
}

/// `ga` and `gr` on a track row, wherever the row is: the page of the track's first credited
/// artist, or of the album it is on. A track without the one asked for does nothing.
fn open_artist_or_album(
    state: &mut State,
    action: Action,
    artist: Option<phonia_ipc::ArtistRef>,
    album: Option<phonia_ipc::AlbumRef>,
) -> Effects {
    if action == Action::OpenAlbum {
        match album {
            Some(album) => open_album_view(state, album.id, album.title, album.cover),
            None => Effects::default(),
        }
    } else {
        match artist {
            Some(artist) => open_artist_view(state, artist.id, artist.name, None),
            None => Effects::default(),
        }
    }
}

fn open_artist_view(
    state: &mut State,
    id: String,
    name: String,
    picture: Option<String>,
) -> Effects {
    if !require_browsable(state, "artists") {
        return Effects::redraw();
    }
    let serial = next_serial(state);
    // Whichever of the sections is asking: opened onto its own stack (search, the library, or
    // Home). See #140 and #144's `find_view` fix for the same shape of bug elsewhere.
    let Some(stack) = active_stack_mut(state) else {
        return Effects::default();
    };
    stack.push(
        serial,
        browse::View::Artist(browse::ArtistView::new(id.clone(), name, picture)),
    );
    Effects {
        redraw: true,
        commands: vec![Cmd::Request {
            tag: Tag::View { serial },
            request: Request::Artist { id, limit: None },
        }],
    }
}

/// Opens the album `id` onto the active stack, `title` and `cover` only naming it while it
/// loads: unlike `open_track_list`, which is handed the whole `AlbumSummary` of the row that
/// was activated, `gr` starts from a track, which carries just its album's id, title and
/// cover -- so this asks for the album itself, whose answer carries both its details (for the
/// header) and its first page of tracks.
fn open_album_view(state: &mut State, id: String, title: String, cover: Option<String>) -> Effects {
    if !require_browsable(state, "albums") {
        return Effects::redraw();
    }
    let serial = next_serial(state);
    let Some(stack) = active_stack_mut(state) else {
        return Effects::default();
    };
    // Nothing but what the track knows: guessing the artists from it would credit the wrong one
    // on a compilation.
    let summary = phonia_ipc::AlbumSummary {
        id: id.clone(),
        title,
        version: None,
        artists: vec![],
        release_date: None,
        track_count: None,
        duration_ms: None,
        explicit: false,
        quality: None,
        kind: None,
        copyright: None,
        cover,
    };
    stack.push(
        serial,
        browse::View::TrackList(browse::TrackListView::new(
            phonia_ipc::CatalogRef::Album { id: id.clone() },
            Header::Album(summary),
        )),
    );
    Effects {
        redraw: true,
        commands: vec![Cmd::Request {
            tag: Tag::View { serial },
            request: Request::Album {
                id,
                limit: Some(crate::search::PAGE_SIZE),
            },
        }],
    }
}

fn open_track_list(state: &mut State, of: phonia_ipc::CatalogRef, header: Header) -> Effects {
    if !require_browsable(state, "albums, playlists or a track's radio") {
        return Effects::redraw();
    }
    let serial = next_serial(state);
    // Whichever of the two sections is asking: opened onto its own stack.
    let Some(stack) = active_stack_mut(state) else {
        return Effects::default();
    };
    stack.push(
        serial,
        browse::View::TrackList(browse::TrackListView::new(of.clone(), header)),
    );
    Effects {
        redraw: true,
        commands: vec![Cmd::Request {
            tag: Tag::View { serial },
            request: Request::Tracks {
                from: of,
                offset: 0,
                limit: Some(crate::search::PAGE_SIZE),
            },
        }],
    }
}

/// Opens `id`'s own radio (`seed_title` only names it in the header): pushed onto the same stack
/// an album or a playlist already opens onto.
fn open_track_radio(state: &mut State, id: String, seed_title: String) -> Effects {
    open_track_list(
        state,
        phonia_ipc::CatalogRef::TrackRadio { id },
        Header::Radio {
            title: format!("Radio: {seed_title}"),
        },
    )
}

/// The row under the cursor of whatever is open: a track from a track list or from an artist's
/// top tracks, or an album from an artist's albums or singles.
enum Row {
    Track {
        of: phonia_ipc::CatalogRef,
        track: phonia_ipc::TrackSummary,
        index: usize,
    },
    Album(phonia_ipc::AlbumSummary),
    Artist(phonia_ipc::ArtistSummary),
}

/// The row under the cursor of the view on top, if it has finished loading and has one.
fn browsed_row(state: &mut State) -> Option<Row> {
    match active_stack_mut(state)?.top_mut()? {
        browse::View::TrackList(view) if view.phase == browse::Phase::Done => {
            let index = view.tracks.cursor.selected();
            view.tracks
                .items
                .get(index)
                .cloned()
                .map(|track| Row::Track {
                    of: view.of.clone(),
                    track,
                    index,
                })
        }
        browse::View::Artist(artist) if artist.phase == browse::Phase::Done => {
            let id = artist.id.clone();
            match artist.current_list() {
                browse::ListRef::Tracks(found) => {
                    let index = found.cursor.selected();
                    found.items.get(index).cloned().map(|track| Row::Track {
                        of: phonia_ipc::CatalogRef::ArtistTopTracks { id },
                        track,
                        index,
                    })
                }
                browse::ListRef::Albums(found) => {
                    let index = found.cursor.selected();
                    found.items.get(index).cloned().map(Row::Album)
                }
                browse::ListRef::Artists(found) => {
                    let index = found.cursor.selected();
                    found.items.get(index).cloned().map(Row::Artist)
                }
            }
        }
        _ => None,
    }
}

/// Enter, `a` and `A` on the row under the cursor of an open view: a track behaves as it does
/// inside an album (Enter adds the whole album, playlist or artist's top tracks to the end of the
/// queue and plays the one under the cursor; `a`/`A` add just it, without playing); an album (from
/// an artist's page) opens with Enter, or is added whole with `a`/`A`.
fn act_in_view(state: &mut State, action: Action) -> Effects {
    if let Some(browse::View::Folder(folder)) = active_stack_mut(state).and_then(Stack::top_mut)
        && folder.phase == browse::Phase::Done
    {
        let Some(entry) = folder
            .entries
            .items
            .get(folder.entries.cursor.selected())
            .cloned()
        else {
            return Effects::default();
        };
        return act_on_folder_entry(state, action, entry);
    }
    // With a block marked over the open view's own track list, `a`/`A` add every marked,
    // streamable track at once, in list order, instead of just the one under the cursor (the
    // same block-add `act_on_result` already does for search's own Tracks tab).
    if matches!(action, Action::AddToQueue | Action::AddNext)
        && open_tracks_mut(state).is_some_and(|found| found.cursor.visual())
    {
        let tracks = take_marked_tracks(open_tracks_mut(state).expect("just checked above"));
        if tracks.is_empty() {
            state.last_error =
                Some("none of the marked tracks are available where you are".to_string());
            return Effects::redraw();
        }
        let at = if action == Action::AddNext {
            phonia_ipc::AddAt::Next
        } else {
            phonia_ipc::AddAt::End
        };
        return send_add(state, Request::QueueAdd { tracks, at }, false);
    }
    match browsed_row(state) {
        Some(Row::Track { of, track, index }) => act_on_track_row(state, action, of, track, index),
        Some(Row::Album(album)) => match action {
            Action::Activate => open_track_list(
                state,
                phonia_ipc::CatalogRef::Album {
                    id: album.id.clone(),
                },
                Header::Album(album),
            ),
            Action::AddToQueue | Action::AddNext => send_add(
                state,
                Request::QueueAddFrom {
                    from: phonia_ipc::CatalogRef::Album { id: album.id },
                    at: if action == Action::AddToQueue {
                        phonia_ipc::AddAt::End
                    } else {
                        phonia_ipc::AddAt::Next
                    },
                },
                false,
            ),
            // `far`/`faa`/`fdr`/`fda` on an album row of an artist's page (#196); the playlist and
            // track chords make no sense here (an album is neither), so they fall through to the
            // default no-op.
            Action::Favorite(kind, favorite) => {
                send_favorite(state, kind, album_target(kind, &album), favorite)
            }
            _ => Effects::default(),
        },
        // A row of "Fans also like" (#217): Enter opens the artist, `faa`/`fda` favorites it;
        // everything else (it is neither a track, album nor playlist) is a no-op.
        Some(Row::Artist(artist)) => match action {
            Action::Activate => open_artist_view(
                state,
                artist.id.clone(),
                artist.name.clone(),
                artist.picture,
            ),
            Action::Favorite(kind, favorite) if kind == phonia_ipc::CatalogKind::Artists => {
                send_favorite(state, kind, Some(artist.id.clone()), favorite)
            }
            _ => Effects::default(),
        },
        None => Effects::default(),
    }
}

/// Enter on a track being browsed (an album, a playlist, or an artist's top tracks) adds the whole
/// of it to the end of the queue -- the same as `a` on the album row itself -- and plays the one
/// under the cursor (skipping, in the count, any track before it that TIDAL will not stream, since
/// those never reach the queue). `a`/`A` add just this one track, without playing.
fn act_on_track_row(
    state: &mut State,
    action: Action,
    of: phonia_ipc::CatalogRef,
    track: phonia_ipc::TrackSummary,
    index: usize,
) -> Effects {
    // Only playing or queueing needs the track to be streamable: browsing away from it (its
    // artist with `ga`, its radio with `o`) is fine for a track TIDAL won't stream here.
    if !track.streamable
        && matches!(
            action,
            Action::Activate | Action::AddToQueue | Action::AddNext
        )
    {
        state.last_error = Some(format!("{} is not available where you are", track.title));
        return Effects::redraw();
    }
    match action {
        Action::Activate => {
            // Reads the stack of whichever section actually opened this view (Search or Library
            // each have their own), not a fixed one -- a track inside a view opened from Library
            // must not be measured against Search's own stack, which may be empty, or hold
            // something unrelated.
            let play_at = match active_stack_mut(state).and_then(|stack| stack.top()) {
                Some(browse::View::TrackList(view)) => {
                    count_streamable_before(&view.tracks.items, index)
                }
                Some(browse::View::Artist(artist)) => {
                    count_streamable_before(&artist.top_tracks.items, index)
                }
                _ => return Effects::default(),
            };
            send_add_from(state, of, Some(play_at))
        }
        Action::AddToQueue | Action::AddNext => {
            let source = match phonia_ipc::source::tidal(&track.id) {
                Ok(source) => source,
                Err(reason) => {
                    state.last_error = Some(reason);
                    return Effects::redraw();
                }
            };
            let request = Request::QueueAdd {
                tracks: vec![phonia_ipc::NewTrack { source }],
                at: if action == Action::AddToQueue {
                    phonia_ipc::AddAt::End
                } else {
                    phonia_ipc::AddAt::Next
                },
            };
            send_add(state, request, false)
        }
        Action::OpenRadio => open_track_radio(state, track.id.clone(), track.title.clone()),
        Action::OpenArtist | Action::OpenAlbum => {
            // Inside an open album, `gr` would only open the album the cursor is already in.
            let album = track.album.filter(
                |album| !matches!(&of, phonia_ipc::CatalogRef::Album { id } if *id == album.id),
            );
            open_artist_or_album(state, action, track.artists.first().cloned(), album)
        }
        // Unlike `gr` just above, no same-album filter: favoriting the album a track inside it
        // belongs to is a real, distinct action, not a no-op (#196).
        Action::Favorite(kind, favorite) => {
            send_favorite(state, kind, track_target(kind, &track), favorite)
        }
        _ => Effects::default(),
    }
}

/// How many of the tracks before `index` in a loaded list TIDAL will stream: where the track at
/// `index` lands among the ids the daemon answers with, since the rest are left out.
fn count_streamable_before(tracks: &[phonia_ipc::TrackSummary], index: usize) -> usize {
    tracks[..index]
        .iter()
        .filter(|track| track.streamable)
        .count()
}

/// Queues `of` (an album, a playlist, or an artist's top tracks), whole, at the end of the queue,
/// and asks to play the one at `play_at` among the tracks that made it in, if any.
fn send_add_from(state: &mut State, of: phonia_ipc::CatalogRef, play_at: Option<usize>) -> Effects {
    if !require_browsable(state, "albums, playlists or artists") {
        return Effects::redraw();
    }
    state.last_error = None;
    Effects {
        redraw: true,
        commands: vec![Cmd::Request {
            tag: Tag::AddFrom { play_at },
            request: Request::QueueAddFrom {
                from: of,
                at: phonia_ipc::AddAt::End,
            },
        }],
    }
}

/// Acts on the row under Home's own cursor, while nothing is open on its stack (`home_views`):
/// Enter on the Continue row sends whatever it currently offers; Enter on a favorite track plays
/// just that one, the same as Library's own Favorite Tracks tab; `a`/`A` there add it without
/// playing; `o` opens its radio. Enter on an album opens it (nested in Home's own stack, like
/// Library already does with its own); `a`/`A` there add the whole album without opening it. An
/// entry (a sub-folder or a playlist) is handled exactly like the library's own Playlists tab, by
/// the same shared function. Enter on a "See all" row jumps into Library on the matching tab.
fn act_on_home_result(state: &mut State, action: Action) -> Effects {
    if state.section() != Section::Home || state.focus != Focus::Main {
        return Effects::default();
    }
    let Some(selected) = home::selected(state, state.home_cursor.selected()) else {
        return Effects::default();
    };
    if matches!(action, Action::OpenArtist | Action::OpenAlbum) {
        return match selected {
            home::Selected::Track(track) => open_artist_or_album(
                state,
                action,
                track.artists.first().cloned(),
                track.album.clone(),
            ),
            // A played row only has ids from a daemon new enough to have sent them (#194); an
            // older one, or a track with nothing credited, makes this a no-op either way.
            home::Selected::Played(played) => open_artist_or_album(
                state,
                action,
                played.artist_id.clone().map(|id| phonia_ipc::ArtistRef {
                    id,
                    name: played.artist.clone().unwrap_or_default(),
                }),
                played.album_id.clone().map(|id| phonia_ipc::AlbumRef {
                    id,
                    title: "Album".to_string(),
                    cover: played.cover.clone(),
                }),
            ),
            // Covers both "Albums you'll enjoy" and "Favorite albums" (#246): both blocks
            // render as this same variant. `gr` here is always a no-op, same as in Library
            // (`act_on_library_result`) -- it's already the album.
            home::Selected::Album(album) => {
                open_artist_or_album(state, action, album.artists.first().cloned(), None)
            }
            _ => Effects::default(),
        };
    }
    // The direction is the key's (#196), everywhere, including a Played row (recently played):
    // it resolves to whichever id a new enough daemon sent (#194) -- an older one or a `file:`
    // source makes this a no-op.
    if let Action::Favorite(kind, favorite) = action {
        let id = match selected {
            home::Selected::Track(track) => track_target(kind, &track),
            home::Selected::Album(album) => album_target(kind, &album),
            home::Selected::Artist(artist) if kind == phonia_ipc::CatalogKind::Artists => {
                Some(artist.id.clone())
            }
            home::Selected::Played(played) => match kind {
                phonia_ipc::CatalogKind::Tracks => {
                    played.source.strip_prefix("tidal:").map(str::to_string)
                }
                phonia_ipc::CatalogKind::Albums => played.album_id.clone(),
                phonia_ipc::CatalogKind::Artists => played.artist_id.clone(),
                phonia_ipc::CatalogKind::Playlists | phonia_ipc::CatalogKind::Unknown => None,
            },
            home::Selected::Artist(_)
            | home::Selected::Continue(_)
            | home::Selected::Entry(_)
            | home::Selected::SeeAll(_) => None,
        };
        return send_favorite(state, kind, id, favorite);
    }
    if action == Action::OpenRadio {
        return match selected {
            home::Selected::Track(track) => {
                open_track_radio(state, track.id.clone(), track.title.clone())
            }
            // Only a TIDAL track has a radio to open; a local file's source has no id for one.
            home::Selected::Played(played) => match played.source.strip_prefix("tidal:") {
                Some(id) => open_track_radio(
                    state,
                    id.to_string(),
                    played
                        .title
                        .clone()
                        .unwrap_or_else(|| played.source.clone()),
                ),
                None => Effects::default(),
            },
            _ => Effects::default(),
        };
    }
    if let home::Selected::Entry(entry) = selected {
        return act_on_folder_entry(state, action, entry);
    }
    match selected {
        home::Selected::Continue(continue_) => {
            if action != Action::Activate {
                return Effects::default();
            }
            let Some(request) = continue_.request() else {
                return Effects::default();
            };
            state.last_error = None;
            Effects {
                redraw: false,
                commands: vec![Cmd::Send(request)],
            }
        }
        home::Selected::SeeAll(tab) => {
            if action != Action::Activate {
                return Effects::default();
            }
            jump_to_library(state, tab)
        }
        home::Selected::Track(track) => {
            if !track.streamable {
                state.last_error = Some(format!("{} is not available where you are", track.title));
                return Effects::redraw();
            }
            let at = if action == Action::AddToQueue {
                phonia_ipc::AddAt::End
            } else {
                phonia_ipc::AddAt::Next
            };
            match phonia_ipc::source::tidal(&track.id) {
                Ok(source) => send_add(
                    state,
                    Request::QueueAdd {
                        tracks: vec![phonia_ipc::NewTrack { source }],
                        at,
                    },
                    action == Action::Activate,
                ),
                Err(reason) => {
                    state.last_error = Some(reason);
                    Effects::redraw()
                }
            }
        }
        home::Selected::Album(album) => {
            if action == Action::Activate {
                return open_track_list(
                    state,
                    phonia_ipc::CatalogRef::Album {
                        id: album.id.clone(),
                    },
                    Header::Album(album),
                );
            }
            let at = if action == Action::AddToQueue {
                phonia_ipc::AddAt::End
            } else {
                phonia_ipc::AddAt::Next
            };
            send_add(
                state,
                Request::QueueAddFrom {
                    from: phonia_ipc::CatalogRef::Album { id: album.id },
                    at,
                },
                false,
            )
        }
        home::Selected::Artist(artist) => {
            if action == Action::Activate {
                return open_artist_view(
                    state,
                    artist.id.clone(),
                    artist.name.clone(),
                    artist.picture.clone(),
                );
            }
            // Enter opened the page above; a/A here add its most listened to tracks, whole.
            let at = if action == Action::AddToQueue {
                phonia_ipc::AddAt::End
            } else {
                phonia_ipc::AddAt::Next
            };
            send_add(
                state,
                Request::QueueAddFrom {
                    from: phonia_ipc::CatalogRef::ArtistTopTracks { id: artist.id },
                    at,
                },
                false,
            )
        }
        home::Selected::Played(played) => {
            let at = if action == Action::AddToQueue {
                phonia_ipc::AddAt::End
            } else {
                phonia_ipc::AddAt::Next
            };
            send_add(
                state,
                Request::QueueAdd {
                    tracks: vec![phonia_ipc::NewTrack {
                        source: played.source,
                    }],
                    at,
                },
                action == Action::Activate,
            )
        }
        // Handled above, before this match.
        home::Selected::Entry(_) => Effects::default(),
    }
}

/// Enter on one of Home's "See all" rows: switches to the Library section, on the tab that
/// block's own list matches, exactly as pressing `4` then `[`/`]` to it would.
fn jump_to_library(state: &mut State, tab: LibraryTab) -> Effects {
    if let Some(library) = &mut state.library {
        library.tab = tab;
    }
    let index = Section::ALL
        .iter()
        .position(|section| *section == Section::Library)
        .unwrap_or(0);
    state.sidebar.select(index, Section::ALL.len());
    state.focus = Focus::Main;
    Effects::redraw()
}

/// The queue's edits and Enter, on the selected entry (or, with a block marked, every marked
/// entry): sent while connected and looking at the queue, and refused silently otherwise, like
/// the playback keys.
fn edit_queue(state: &mut State, action: Action) -> Effects {
    if state.connection != Connection::Connected || !in_queue(state) {
        return Effects::default();
    }
    let Some(queue) = &state.queue else {
        return Effects::default();
    };
    let index = state.queue_cursor.selected();
    let len = queue.items.len();
    let marked = state.queue_cursor.marked();
    let (start, end) = (*marked.start(), *marked.end());
    let selected = queue.items.get(index).map(|item| item.id);
    let request = match action {
        Action::Activate => selected.map(|item| Request::Play { item: Some(item) }),
        Action::RemoveEntry => queue
            .items
            .get(start..=end)
            .map(|block| Request::QueueRemove {
                ids: block.iter().map(|item| item.id).collect(),
            }),
        Action::ClearQueue => (len > 0).then_some(Request::QueueClear),
        // A block moves one place as a unit by moving its neighbour to the other side instead:
        // `move_to` (phonia-core's queue/inner.rs) removes the entry and inserts it at the given
        // index measured after the removal, so moving the entry just past the block to the
        // block's own start has the same effect as shifting every marked entry down by one (and
        // the mirror for up) -- in one request, so there is no in-between state to render. This
        // also covers a single-row selection, replacing the old "move the selected entry" code.
        Action::MoveEntryDown => queue.items.get(end + 1).map(|next| Request::QueueMove {
            id: next.id,
            to: start,
        }),
        Action::MoveEntryUp => start
            .checked_sub(1)
            .and_then(|i| queue.items.get(i))
            .map(|prev| Request::QueueMove {
                id: prev.id,
                to: end,
            }),
        _ => None,
    };
    let Some(request) = request else {
        return Effects::default();
    };
    let had_error = state.last_error.take().is_some();
    let before = state.queue_cursor;
    match action {
        Action::MoveEntryDown => state.queue_cursor.slide(true),
        Action::MoveEntryUp => state.queue_cursor.slide(false),
        Action::ClearQueue => state.queue_cursor.first(),
        Action::RemoveEntry => {
            state.queue_cursor.select(start, len);
            state.queue_cursor.end_visual();
        }
        _ => {}
    }
    Effects {
        redraw: had_error || state.queue_cursor != before,
        commands: vec![Cmd::Send(request)],
    }
}

/// Values for tests, here and in the views.
#[cfg(test)]
pub(crate) mod tests_support {
    use phonia_ipc::{Output, Queue, Repeat, State, Status};

    pub fn status() -> Status {
        Status {
            state: State::Stopped,
            track: None,
            spec: None,
            position_ms: 0,
            duration_ms: None,
            output: Output::Closed,
            route: None,
            volume: None,
            quality_range: None,
            sink_report: None,
        }
    }

    pub fn queue() -> Queue {
        Queue {
            version: 1,
            items: Vec::new(),
            order: Vec::new(),
            current: None,
            shuffle: false,
            repeat: Repeat::Off,
            autoplay: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyModifiers};
    use std::time::Duration;
    use tests_support::{queue, status};

    fn connected_msg(capabilities: &[&str]) -> Msg {
        Msg::Connected {
            server: ServerInfo {
                name: "phoniad".into(),
                version: "0.1.0".into(),
                pid: 7,
            },
            protocol: Version { major: 1, minor: 5 },
            capabilities: capabilities.iter().map(|c| c.to_string()).collect(),
            status: status(),
            queue: queue(),
        }
    }

    fn disconnected(state: &mut State, retry_in: Duration) {
        update(
            state,
            Msg::Disconnected {
                reason: "connection refused".into(),
                retry_in,
            },
        );
    }

    fn press(state: &mut State, code: KeyCode) -> Effects {
        update(state, Msg::Key(KeyEvent::new(code, KeyModifiers::NONE)))
    }

    fn ch(state: &mut State, c: char) -> Effects {
        press(state, KeyCode::Char(c))
    }

    fn ctrl(state: &mut State, c: char) -> Effects {
        update(
            state,
            Msg::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)),
        )
    }

    #[test]
    fn q_and_control_c_quit() {
        let mut state = State::default();
        assert_eq!(ch(&mut state, 'q').commands, vec![Cmd::Quit]);
        assert_eq!(ctrl(&mut state, 'c').commands, vec![Cmd::Quit]);
    }

    #[test]
    fn j_and_k_move_through_the_sections_and_stop_at_the_ends() {
        let mut state = State::default();
        assert_eq!(state.section(), Section::Home);
        assert!(!ch(&mut state, 'k').redraw, "already at the top");
        assert!(ch(&mut state, 'j').redraw);
        assert_eq!(state.section(), Section::Queue);
        ch(&mut state, 'j');
        ch(&mut state, 'j');
        ch(&mut state, 'j');
        assert_eq!(state.section(), Section::Lyrics);
        assert!(!ch(&mut state, 'j').redraw, "already at the bottom");
    }

    #[test]
    fn the_arrows_do_what_j_and_k_do() {
        let mut state = State::default();
        press(&mut state, KeyCode::Down);
        assert_eq!(state.section(), Section::Queue);
        press(&mut state, KeyCode::Up);
        assert_eq!(state.section(), Section::Home);
    }

    #[test]
    fn gg_goes_to_the_top_and_capital_g_to_the_bottom() {
        let mut state = State::default();
        ch(&mut state, 'G');
        assert_eq!(state.section(), Section::Lyrics);
        assert!(
            !ch(&mut state, 'g').redraw,
            "half a binding changes nothing"
        );
        assert_eq!(state.pending.len(), 1);
        assert!(ch(&mut state, 'g').redraw);
        assert_eq!(state.section(), Section::Home);
        assert!(state.pending.is_empty());
    }

    #[test]
    fn a_g_followed_by_something_else_is_dropped() {
        let mut state = State::default();
        ch(&mut state, 'G');
        ch(&mut state, 'g');
        ch(&mut state, 'x');
        assert!(state.pending.is_empty());
        assert_eq!(state.section(), Section::Lyrics, "nothing moved");
    }

    #[test]
    fn half_pages_move_by_half_the_height_and_at_least_one_row() {
        let mut state = State::default();
        update(&mut state, Msg::Resize(80, 40));
        ctrl(&mut state, 'd');
        assert_eq!(state.section(), Section::Lyrics, "20 rows is past the end");
        ctrl(&mut state, 'u');
        assert_eq!(state.section(), Section::Home);

        update(&mut state, Msg::Resize(80, 1));
        ctrl(&mut state, 'd');
        assert_eq!(state.section(), Section::Queue, "one row at least");
    }

    #[test]
    fn half_a_page_is_half_the_panel_not_half_the_terminal() {
        let mut state = State::default();
        assert_eq!(state.half_page(), 1, "no size yet: still one row");
        // 40 rows, less the bar (5) and the panel's two borders: 33 rows of content.
        update(&mut state, Msg::Resize(80, 40));
        assert_eq!(state.half_page(), 16);
    }

    #[test]
    fn the_numbers_jump_to_a_section() {
        let mut state = State::default();
        ch(&mut state, '4');
        assert_eq!(state.section(), Section::Library);
        ch(&mut state, '5');
        assert_eq!(state.section(), Section::Lyrics);
        ch(&mut state, '3');
        assert_eq!(state.section(), Section::Search);
        ch(&mut state, '2');
        assert_eq!(state.section(), Section::Queue);
        ch(&mut state, '1');
        assert_eq!(state.section(), Section::Home);
    }

    #[test]
    fn tab_h_and_l_move_the_focus() {
        let mut state = State::default();
        assert_eq!(state.focus, Focus::Sidebar);
        press(&mut state, KeyCode::Tab);
        assert_eq!(state.focus, Focus::Main);
        press(&mut state, KeyCode::Tab);
        assert_eq!(state.focus, Focus::Sidebar);
        ch(&mut state, 'l');
        assert_eq!(state.focus, Focus::Main);
        ch(&mut state, 'h');
        assert_eq!(state.focus, Focus::Sidebar);
        press(&mut state, KeyCode::Enter);
        assert_eq!(state.focus, Focus::Main);
    }

    #[test]
    fn movement_keys_act_on_the_panel_with_the_focus() {
        let mut state = State::default();
        ch(&mut state, 'l');
        assert!(
            !ch(&mut state, 'j').redraw,
            "the list is empty: nothing to move"
        );
        assert_eq!(state.section(), Section::Home, "the sidebar did not move");
    }

    #[test]
    fn the_help_opens_covers_everything_and_closes_again() {
        let mut state = State::default();
        assert!(ch(&mut state, '?').redraw);
        assert!(state.help);
        // Inside the help `j` scrolls it, it does not move the sidebar behind it.
        ch(&mut state, 'j');
        assert_eq!(
            state.section(),
            Section::Home,
            "the keys behind the help are off"
        );
        assert!(
            ch(&mut state, 's').commands.is_empty(),
            "so are the playback keys"
        );
        assert!(ch(&mut state, '?').redraw);
        assert!(!state.help);

        ch(&mut state, '?');
        assert!(press(&mut state, KeyCode::Esc).redraw);
        assert!(!state.help);
        ch(&mut state, '?');
        assert!(
            ch(&mut state, 'q').commands.is_empty(),
            "q closes the help, it does not quit"
        );
        assert!(!state.help);
    }

    #[test]
    fn control_c_quits_even_from_the_help() {
        let mut state = State::default();
        ch(&mut state, '?');
        assert_eq!(ctrl(&mut state, 'c').commands, vec![Cmd::Quit]);
    }

    #[test]
    fn the_cover_window_captures_keys_and_escape_restores_the_queue() {
        let mut state = in_the_queue(30);
        state.queue_cursor.select(20, 30);
        state.remember_scroll(12);
        ch(&mut state, 'V');
        ch(&mut state, 'j');
        let before = state.clone();

        assert_eq!(ch(&mut state, 'c'), Effects::default());
        assert!(ch(&mut state, 's').redraw);
        assert!(state.now_playing_cover);
        for key in ['j', '1', 'q', '/', '?', ' ', 'c', 'c', 's'] {
            assert_eq!(ch(&mut state, key), Effects::default());
        }
        assert_eq!(ctrl(&mut state, 'c').commands, vec![Cmd::Quit]);
        assert!(press(&mut state, KeyCode::Esc).redraw);
        assert_eq!(state, before);
        assert!(matches!(
            sent(ch(&mut state, 's')),
            Request::SetShuffle { .. }
        ));
    }

    #[test]
    fn the_cover_keys_are_characters_while_typing_a_search() {
        let mut state = State::default();
        ch(&mut state, '/');
        ch(&mut state, 'c');
        ch(&mut state, 's');
        assert_eq!(state.search.input.text(), "cs");
        assert!(state.search.editing);
        assert!(!state.now_playing_cover);
        assert!(state.pending.is_empty());
    }

    #[test]
    fn a_resize_repaints_and_remembers_the_size() {
        let mut state = State::default();
        assert!(update(&mut state, Msg::Resize(100, 30)).redraw);
        assert_eq!(state.size, (100, 30));
    }

    #[test]
    fn a_tick_changes_nothing() {
        let mut state = State::default();
        assert_eq!(update(&mut state, Msg::Tick), Effects::default());
        assert_eq!(state, State::default());
    }

    #[test]
    fn unbound_keys_change_nothing() {
        let mut state = State::default();
        for effects in [ch(&mut state, 'x'), press(&mut state, KeyCode::F(5))] {
            assert_eq!(effects, Effects::default());
        }
        assert_eq!(state, State::default());
    }

    #[test]
    fn connecting_stores_the_daemon_and_what_it_said() {
        let mut state = State::default();
        assert_eq!(state.connection, Connection::Connecting);
        assert!(update(&mut state, connected_msg(&["volume"])).redraw);
        assert_eq!(state.connection, Connection::Connected);
        let server = state.server.as_ref().unwrap();
        assert_eq!(server.info.version, "0.1.0");
        assert_eq!(server.protocol, Version { major: 1, minor: 5 });
        assert_eq!(state.status, Some(status()));
        assert_eq!(state.queue, Some(queue()));
    }

    #[test]
    fn features_are_offered_only_by_a_connected_daemon_that_has_them() {
        let mut state = State::default();
        assert!(!state.has("volume"), "not connected: nothing");
        update(&mut state, connected_msg(&["volume"]));
        assert!(state.has("volume"));
        assert!(
            !state.has("quality"),
            "an older daemon lacks newer features"
        );
        disconnected(&mut state, Duration::from_secs(1));
        assert!(!state.has("volume"), "gone: nothing again");
    }

    #[test]
    fn losing_the_daemon_keeps_what_was_known_but_says_it_is_gone() {
        let mut state = State::default();
        update(&mut state, connected_msg(&[]));
        assert!(
            update(
                &mut state,
                Msg::Disconnected {
                    reason: "the connection to the daemon was closed".into(),
                    retry_in: Duration::from_millis(250),
                }
            )
            .redraw
        );
        assert!(matches!(state.connection, Connection::Disconnected { .. }));
        assert_eq!(state.status, Some(status()), "the last state stays, stale");
        assert!(state.server.is_some());
    }

    #[test]
    fn the_countdown_repaints_only_when_the_seconds_shown_change() {
        let mut state = State::default();
        disconnected(&mut state, Duration::from_millis(2100));
        // 2100 ms shows "3"; 1850 shows "2": repaint. Then 1600, 1350 and 1100 still show "2".
        let repaints: Vec<bool> = (0..5)
            .map(|_| update(&mut state, Msg::Tick).redraw)
            .collect();
        assert_eq!(repaints, [true, false, false, false, true]);
        for _ in 0..20 {
            update(&mut state, Msg::Tick);
        }
        assert!(matches!(
            state.connection,
            Connection::Disconnected { retry_in, .. } if retry_in == Duration::ZERO
        ));
        assert!(
            !update(&mut state, Msg::Tick).redraw,
            "at zero it stays there"
        );
    }

    #[test]
    fn a_wait_is_shown_in_whole_seconds_rounded_up() {
        assert_eq!(seconds_left(Duration::from_millis(250)), 1);
        assert_eq!(seconds_left(Duration::from_millis(1000)), 1);
        assert_eq!(seconds_left(Duration::from_millis(1001)), 2);
        assert_eq!(seconds_left(Duration::ZERO), 0);
    }

    #[test]
    fn r_asks_to_connect_now_only_when_there_is_no_connection() {
        let mut state = State::default();
        assert_eq!(
            ch(&mut state, 'R'),
            Effects::default(),
            "already connecting"
        );

        disconnected(&mut state, Duration::from_secs(4));
        let effects = ch(&mut state, 'R');
        assert_eq!(effects.commands, vec![Cmd::RetryNow]);
        assert!(effects.redraw);
        assert_eq!(state.connection, Connection::Connecting);

        update(
            &mut state,
            Msg::Refused {
                reason: "no".into(),
            },
        );
        assert_eq!(ch(&mut state, 'R').commands, vec![Cmd::RetryNow]);

        update(&mut state, connected_msg(&[]));
        assert_eq!(
            ch(&mut state, 'R'),
            Effects::default(),
            "connected: nothing to do"
        );
    }

    #[test]
    fn a_resync_replaces_what_was_held() {
        let mut state = State::default();
        update(&mut state, connected_msg(&[]));
        let mut newer = status();
        newer.position_ms = 42_000;
        let effects = update(
            &mut state,
            Msg::Daemon(Event::Resync {
                skipped: 300,
                seq: 99,
                status: newer.clone(),
                queue: queue(),
            }),
        );
        assert!(effects.redraw);
        assert_eq!(state.status, Some(newer));
    }

    #[test]
    fn a_queue_change_replaces_the_queue_and_unknown_events_change_nothing() {
        let mut state = State::default();
        update(&mut state, connected_msg(&[]));
        let mut changed = queue();
        changed.version = 2;
        assert!(
            update(
                &mut state,
                Msg::Daemon(Event::QueueChanged {
                    queue: changed.clone()
                })
            )
            .redraw
        );
        assert_eq!(state.queue, Some(changed));

        let before = state.clone();
        for event in [Event::Unknown, Event::ShuttingDown, Event::OutputsChanged] {
            assert_eq!(update(&mut state, Msg::Daemon(event)), Effects::default());
        }
        assert_eq!(state, before);
    }

    fn playing_with_volume(volume: Option<phonia_ipc::Volume>, capabilities: &[&str]) -> State {
        let mut state = State::default();
        update(&mut state, connected_msg(capabilities));
        state.status.as_mut().unwrap().volume = volume;
        state
    }

    fn sent(effects: Effects) -> Request {
        match effects.commands.as_slice() {
            [Cmd::Send(request)] => request.clone(),
            other => panic!("expected one request, got {other:?}"),
        }
    }

    #[test]
    fn the_seek_keys_move_ten_seconds_either_way() {
        let mut state = playing_with_volume(None, &[]);
        assert_eq!(
            sent(ch(&mut state, '>')),
            Request::Seek {
                target: SeekTarget::Forward { ms: 10_000 }
            }
        );
        assert_eq!(
            sent(ch(&mut state, '<')),
            Request::Seek {
                target: SeekTarget::Backward { ms: 10_000 }
            }
        );
    }

    #[test]
    fn the_volume_keys_step_five_percent_within_zero_and_a_hundred() {
        let volume = |percent| {
            Some(phonia_ipc::Volume {
                percent,
                muted: false,
            })
        };
        let mut state = playing_with_volume(volume(50), &["volume"]);
        assert_eq!(
            sent(ch(&mut state, '+')),
            Request::SetVolume { percent: 55 }
        );
        assert_eq!(
            sent(ch(&mut state, '=')),
            Request::SetVolume { percent: 55 }
        );
        assert_eq!(
            sent(ch(&mut state, '-')),
            Request::SetVolume { percent: 45 }
        );

        let mut state = playing_with_volume(volume(98), &["volume"]);
        assert_eq!(
            sent(ch(&mut state, '+')),
            Request::SetVolume { percent: 100 }
        );
        let mut state = playing_with_volume(volume(3), &["volume"]);
        assert_eq!(sent(ch(&mut state, '-')), Request::SetVolume { percent: 0 });
    }

    #[test]
    fn mute_flips_what_the_output_has_now() {
        let mut state = playing_with_volume(
            Some(phonia_ipc::Volume {
                percent: 40,
                muted: false,
            }),
            &["volume"],
        );
        assert_eq!(sent(ch(&mut state, 'm')), Request::SetMute { mute: true });
        state.status.as_mut().unwrap().volume = Some(phonia_ipc::Volume {
            percent: 40,
            muted: true,
        });
        assert_eq!(sent(ch(&mut state, 'm')), Request::SetMute { mute: false });
    }

    #[test]
    fn an_output_without_a_volume_says_why_instead_of_sending() {
        let mut state = playing_with_volume(None, &["volume"]);
        for key in ['+', '-', 'm'] {
            let effects = ch(&mut state, key);
            assert!(effects.commands.is_empty(), "{key}");
            assert!(effects.redraw, "{key}");
            assert!(
                state
                    .last_error
                    .as_deref()
                    .unwrap()
                    .contains("no volume to set"),
                "{key}: {:?}",
                state.last_error
            );
        }
    }

    #[test]
    fn a_daemon_without_the_volume_capability_says_it_is_too_old() {
        let mut state = playing_with_volume(
            Some(phonia_ipc::Volume {
                percent: 40,
                muted: false,
            }),
            &[],
        );
        let effects = ch(&mut state, '+');
        assert!(effects.commands.is_empty());
        assert!(state.last_error.as_deref().unwrap().contains("too old"));
    }

    #[test]
    fn shuffle_flips_and_repeat_goes_around() {
        let mut state = playing_with_volume(None, &[]);
        assert_eq!(
            sent(ch(&mut state, 's')),
            Request::SetShuffle { shuffle: true }
        );
        state.queue.as_mut().unwrap().shuffle = true;
        assert_eq!(
            sent(ch(&mut state, 's')),
            Request::SetShuffle { shuffle: false }
        );

        let mut seen = Vec::new();
        for _ in 0..3 {
            let Request::SetRepeat { repeat } = sent(ch(&mut state, 'r')) else {
                panic!("not a repeat request");
            };
            state.queue.as_mut().unwrap().repeat = repeat;
            seen.push(repeat);
        }
        assert_eq!(seen, [Repeat::All, Repeat::One, Repeat::Off]);
    }

    #[test]
    fn capital_o_flips_autoplay_but_only_with_the_capability() {
        let mut state = playing_with_volume(None, &[]);
        let effects = ch(&mut state, 'O');
        assert!(effects.commands.is_empty());
        assert!(
            state
                .last_error
                .as_deref()
                .unwrap()
                .contains("cannot autoplay"),
            "{:?}",
            state.last_error
        );

        let mut state = playing_with_volume(None, &["catalog", "autoplay"]);
        assert_eq!(
            sent(ch(&mut state, 'O')),
            Request::SetAutoplay { autoplay: true }
        );
        state.queue.as_mut().unwrap().autoplay = true;
        assert_eq!(
            sent(ch(&mut state, 'O')),
            Request::SetAutoplay { autoplay: false }
        );
    }

    #[test]
    fn none_of_the_control_keys_do_anything_without_a_connection() {
        let mut state = State::default();
        for key in ['<', '>', '+', '-', 'm', 's', 'r'] {
            assert_eq!(ch(&mut state, key), Effects::default(), "{key}");
        }
        assert_eq!(state.last_error, None);
    }

    #[test]
    fn the_volume_the_output_and_the_position_follow_the_daemon() {
        let mut state = playing_with_volume(None, &["volume"]);
        update(
            &mut state,
            Msg::Daemon(Event::VolumeChanged {
                percent: 30,
                muted: true,
            }),
        );
        assert_eq!(
            state.status.as_ref().unwrap().volume,
            Some(phonia_ipc::Volume {
                percent: 30,
                muted: true
            })
        );

        // Switching to an exclusive card takes the volume away; a shared output keeps it.
        let route = |mode| phonia_ipc::Route {
            id: "x".into(),
            mode,
            description: "x".into(),
        };
        update(
            &mut state,
            Msg::Daemon(Event::OutputChanged {
                route: route(phonia_ipc::OutputMode::Shared),
            }),
        );
        assert!(state.status.as_ref().unwrap().volume.is_some());
        update(
            &mut state,
            Msg::Daemon(Event::OutputChanged {
                route: route(phonia_ipc::OutputMode::Exclusive),
            }),
        );
        assert_eq!(state.status.as_ref().unwrap().volume, None);

        update(
            &mut state,
            Msg::Daemon(Event::Seeked {
                position_ms: 90_000,
            }),
        );
        assert_eq!(state.status.as_ref().unwrap().position_ms, 90_000);
    }

    fn a_sink_report(device: &str) -> phonia_ipc::SinkReport {
        phonia_ipc::SinkReport {
            device: device.to_string(),
            source: phonia_ipc::Spec {
                sample_rate: 96_000,
                channels: 2,
                bits_per_sample: 24,
            },
            negotiated_format: "S24_3LE".into(),
            bit_perfect: true,
            problem: None,
            hw_params: None,
            mode: Some(phonia_ipc::OutputMode::Exclusive),
            resampled_to: None,
            codec: None,
            lossy: false,
            output: Some("exclusive:hw:1,0".into()),
        }
    }

    #[test]
    fn a_sink_report_shows_up_in_the_status() {
        let mut state = playing_with_volume(None, &[]);
        update(
            &mut state,
            Msg::Daemon(Event::SinkReport(a_sink_report("hw:1,0"))),
        );
        assert_eq!(
            state.status.as_ref().unwrap().sink_report,
            Some(a_sink_report("hw:1,0"))
        );
    }

    #[test]
    fn the_verdict_survives_a_track_ending_but_not_the_engine_stopping() {
        // A SinkReport is sent once per sink open, not once per track: a gapless album of the
        // same format shares one, so TrackEnded must not blank it out from under the next track.
        let mut state = playing_with_volume(None, &[]);
        update(
            &mut state,
            Msg::Daemon(Event::SinkReport(a_sink_report("hw:1,0"))),
        );
        update(
            &mut state,
            Msg::Daemon(Event::TrackEnded {
                item_id: None,
                reason: phonia_ipc::EndReason::Completed,
            }),
        );
        assert!(
            state.status.as_ref().unwrap().sink_report.is_some(),
            "a track ending does not mean the sink closed"
        );

        // The engine actually stopping is the one event that means the sink is gone for certain.
        update(
            &mut state,
            Msg::Daemon(Event::StateChanged {
                state: phonia_ipc::State::Stopped,
            }),
        );
        let status = state.status.as_ref().unwrap();
        assert_eq!(status.sink_report, None);
        assert_eq!(status.output, phonia_ipc::Output::Closed);
    }

    #[test]
    fn releasing_the_output_clears_the_verdict_and_acquiring_it_reopens_it() {
        let mut state = playing_with_volume(None, &[]);
        update(
            &mut state,
            Msg::Daemon(Event::SinkReport(a_sink_report("hw:1,0"))),
        );

        update(
            &mut state,
            Msg::Daemon(Event::OutputReleased {
                by: Some("jackd".into()),
                reason: phonia_ipc::ReleaseReason::Requested,
            }),
        );
        let status = state.status.as_ref().unwrap();
        assert_eq!(
            status.output,
            phonia_ipc::Output::Released {
                by: Some("jackd".into())
            }
        );
        assert_eq!(
            status.sink_report, None,
            "the released sink's verdict is gone with it"
        );

        update(&mut state, Msg::Daemon(Event::OutputAcquired));
        assert_eq!(
            state.status.as_ref().unwrap().output,
            phonia_ipc::Output::Open
        );
    }

    #[test]
    fn a_track_starting_means_the_output_is_open() {
        let mut state = State::default();
        update(&mut state, connected_msg(&[]));
        state.status.as_mut().unwrap().output = phonia_ipc::Output::Released { by: None };
        update(
            &mut state,
            Msg::Daemon(Event::TrackStarted {
                item_id: None,
                source: Some("tidal:1".into()),
                title: Some("Song".into()),
                artist: None,
                duration_ms: None,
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
        assert_eq!(
            state.status.as_ref().unwrap().output,
            phonia_ipc::Output::Open
        );
    }

    #[test]
    fn a_playback_error_is_kept_until_a_track_actually_starts() {
        // The shape of a real refusal: the track ends (TrackEnded already clears status.track),
        // then the engine's own Error follows.
        let mut state = playing_with_volume(None, &[]);
        update(
            &mut state,
            Msg::Daemon(Event::TrackEnded {
                item_id: None,
                reason: phonia_ipc::EndReason::Failed,
            }),
        );
        update(
            &mut state,
            Msg::Daemon(Event::Error {
                message: "hw:1,0 cannot play 352800 Hz natively".into(),
            }),
        );
        assert_eq!(
            state.playback_error.as_deref(),
            Some("hw:1,0 cannot play 352800 Hz natively")
        );

        // Still there after an unrelated event...
        update(
            &mut state,
            Msg::Daemon(Event::VolumeChanged {
                percent: 50,
                muted: false,
            }),
        );
        assert!(state.playback_error.is_some());

        // ...gone the moment a track actually starts.
        update(
            &mut state,
            Msg::Daemon(Event::TrackStarted {
                item_id: None,
                source: Some("tidal:2".into()),
                title: Some("Another Song".into()),
                artist: None,
                duration_ms: None,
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
        assert_eq!(state.playback_error, None);
    }

    #[test]
    fn a_playback_error_is_also_cleared_by_a_fresh_sink_report() {
        let mut state = playing_with_volume(None, &[]);
        update(
            &mut state,
            Msg::Daemon(Event::Error {
                message: "the output is gone".into(),
            }),
        );
        assert!(state.playback_error.is_some());
        update(
            &mut state,
            Msg::Daemon(Event::SinkReport(a_sink_report("hw:1,0"))),
        );
        assert_eq!(state.playback_error, None);
    }

    #[test]
    fn a_rejected_seek_is_explained_until_the_next_key() {
        let mut state = playing_with_volume(None, &[]);
        assert!(
            update(
                &mut state,
                Msg::Daemon(Event::SeekRejected {
                    reason: "this track can't seek".into()
                })
            )
            .redraw
        );
        assert_eq!(
            state.last_error.as_deref(),
            Some("seek rejected: this track can't seek")
        );
        ch(&mut state, '>');
        assert_eq!(state.last_error, None, "the next command clears it");
    }

    #[test]
    fn a_help_longer_than_the_screen_scrolls_and_stops_at_its_ends() {
        let mut state = State::default();
        update(&mut state, Msg::Resize(80, 24));
        ch(&mut state, '?');
        let max = help_max_scroll(&state);
        assert!(max > 0, "the help does not fit in 24 rows");

        assert!(!ch(&mut state, 'k').redraw, "already at the top");
        assert!(ch(&mut state, 'j').redraw);
        assert_eq!(state.help_scroll, 1);
        ch(&mut state, 'G');
        assert_eq!(state.help_scroll, max);
        assert!(!ch(&mut state, 'j').redraw, "already at the bottom");
        ch(&mut state, 'g');
        ch(&mut state, 'g');
        assert_eq!(
            state.help_scroll, max,
            "gg is not a key inside the help, only its first g"
        );
        ctrl(&mut state, 'u');
        assert!(state.help_scroll < max);
    }

    #[test]
    fn a_help_that_fits_has_nothing_to_scroll_and_starts_at_the_top_each_time() {
        let mut state = State::default();
        update(&mut state, Msg::Resize(80, 80));
        ch(&mut state, '?');
        assert_eq!(help_max_scroll(&state), 0);
        assert!(!ch(&mut state, 'j').redraw);

        update(&mut state, Msg::Resize(80, 24));
        ch(&mut state, 'j');
        ch(&mut state, 'j');
        ch(&mut state, '?');
        ch(&mut state, '?');
        assert_eq!(state.help_scroll, 0, "opened again, it starts at the top");
    }

    /// Connected, with a queue of `count` entries (ids 1..=count) and the focus on the queue.
    fn in_the_queue(count: u64) -> State {
        use phonia_ipc::{ItemId, QueueItem};
        let mut state = State::default();
        update(&mut state, connected_msg(&[]));
        let items: Vec<QueueItem> = (1..=count)
            .map(|n| QueueItem {
                id: ItemId(n),
                source: format!("file:/t{n}.flac"),
                title: None,
                artist: None,
                duration_ms: None,
                cover: None,
                album_id: None,
                artist_id: None,
                album: None,
            })
            .collect();
        let mut queue = queue();
        queue.order = items.iter().map(|item| item.id).collect();
        queue.items = items;
        update(&mut state, Msg::Daemon(Event::QueueChanged { queue }));
        ch(&mut state, '2');
        ch(&mut state, 'l');
        state
    }

    #[test]
    fn ga_in_the_queue_opens_the_selected_tracks_artist() {
        let mut state = in_the_queue(2);
        state
            .server
            .as_mut()
            .unwrap()
            .capabilities
            .push("catalog".into());
        state.queue.as_mut().unwrap().items[1].artist_id = Some("77".to_string());
        ch(&mut state, 'j');
        let effects = ch(&mut state, 'g');
        assert!(effects.commands.is_empty());
        let effects = ch(&mut state, 'a');
        assert_eq!(state.section(), Section::Library);
        assert!(!state.library_views.is_empty());
        assert!(effects.commands.iter().any(|cmd| matches!(
            cmd,
            Cmd::Request { request: Request::Artist { id, .. }, .. } if id == "77"
        )));
    }

    #[test]
    fn ga_on_a_queue_entry_without_an_artist_opens_nothing() {
        let mut state = in_the_queue(2);
        ch(&mut state, 'g');
        let effects = ch(&mut state, 'a');
        assert_eq!(state.section(), Section::Queue);
        assert!(state.library_views.is_empty());
        assert!(effects.commands.is_empty());
    }

    #[test]
    fn faa_in_the_queue_favorites_the_entrys_artist() {
        let mut state = in_the_queue(2);
        state
            .server
            .as_mut()
            .unwrap()
            .capabilities
            .push("catalog".into());
        state.queue.as_mut().unwrap().items[1].artist_id = Some("77".to_string());
        ch(&mut state, 'j');
        ch(&mut state, 'f');
        ch(&mut state, 'a');
        let (tag, request) = tagged(ch(&mut state, 'a'));
        assert_eq!(tag, Tag::Favorite { favorite: true });
        assert_eq!(
            request,
            Request::SetFavorite {
                kind: phonia_ipc::CatalogKind::Artists,
                id: "77".into(),
                favorite: true,
            }
        );
    }

    fn id(n: u64) -> phonia_ipc::ItemId {
        phonia_ipc::ItemId(n)
    }

    #[test]
    fn the_movement_keys_move_the_queue_cursor_when_the_queue_has_the_focus() {
        let mut state = in_the_queue(5);
        ch(&mut state, 'j');
        ch(&mut state, 'j');
        assert_eq!(state.queue_cursor.selected(), 2);
        assert_eq!(state.section(), Section::Queue, "the sidebar did not move");
        ch(&mut state, 'G');
        assert_eq!(state.queue_cursor.selected(), 4);
        ch(&mut state, 'g');
        ch(&mut state, 'g');
        assert_eq!(state.queue_cursor.selected(), 0);
        ch(&mut state, 'k');
        assert_eq!(state.queue_cursor.selected(), 0, "stops at the top");
    }

    #[test]
    fn enter_opens_the_section_from_the_sidebar_and_plays_the_entry_in_the_queue() {
        let mut state = in_the_queue(3);
        ch(&mut state, 'h');
        assert_eq!(state.focus, Focus::Sidebar);
        let effects = press(&mut state, KeyCode::Enter);
        assert_eq!(state.focus, Focus::Main);
        assert!(
            effects.commands.is_empty(),
            "opening the section plays nothing"
        );

        ch(&mut state, 'j');
        assert_eq!(
            sent(press(&mut state, KeyCode::Enter)),
            Request::Play { item: Some(id(2)) }
        );
    }

    #[test]
    fn o_does_nothing_on_a_queue_entry_a_deliberate_follow_up_not_this_part() {
        let mut state = in_the_queue(2);
        let effects = ch(&mut state, 'o');
        assert!(effects.commands.is_empty());
        assert!(!effects.redraw);
    }

    #[test]
    fn d_removes_the_selected_entry_and_the_cursor_stays_on_the_list() {
        let mut state = in_the_queue(3);
        ch(&mut state, 'G');
        assert_eq!(
            sent(ch(&mut state, 'd')),
            Request::QueueRemove { ids: vec![id(3)] }
        );
        // The daemon answers with the shorter queue; the cursor is brought back inside it.
        let mut shorter = state.queue.clone().unwrap();
        shorter.items.pop();
        shorter.order.pop();
        update(
            &mut state,
            Msg::Daemon(Event::QueueChanged { queue: shorter }),
        );
        assert_eq!(state.queue_cursor.selected(), 1);
    }

    #[test]
    fn capital_j_and_k_move_the_entry_and_the_cursor_goes_with_it() {
        // A single row moves by moving its neighbour to the other side instead (see
        // `edit_queue`): the entry at 1 (id 2) ends up after the entry at 2 (id 3), same as
        // before, but the request sent is `QueueMove` on the neighbour, not the entry itself.
        let mut state = in_the_queue(4);
        ch(&mut state, 'j');
        assert_eq!(
            sent(ch(&mut state, 'J')),
            Request::QueueMove { id: id(3), to: 1 }
        );
        assert_eq!(state.queue_cursor.selected(), 2);

        // The daemon answers with the order the move produced: [1, 3, 2, 4].
        let mut moved = state.queue.clone().unwrap();
        moved.items.swap(1, 2);
        moved.order = moved.items.iter().map(|item| item.id).collect();
        update(
            &mut state,
            Msg::Daemon(Event::QueueChanged { queue: moved }),
        );

        assert_eq!(
            sent(ch(&mut state, 'K')),
            Request::QueueMove { id: id(3), to: 2 }
        );
        assert_eq!(state.queue_cursor.selected(), 1);
    }

    #[test]
    fn an_entry_cannot_be_moved_past_the_ends() {
        let mut state = in_the_queue(3);
        assert_eq!(ch(&mut state, 'K'), Effects::default(), "already first");
        ch(&mut state, 'G');
        assert_eq!(ch(&mut state, 'J'), Effects::default(), "already last");
        assert_eq!(state.queue_cursor.selected(), 2);
    }

    #[test]
    fn clearing_the_queue_takes_two_presses_of_c() {
        let mut state = in_the_queue(3);
        ch(&mut state, 'j');
        assert_eq!(ch(&mut state, 'c'), Effects::default(), "half a binding");
        assert_eq!(sent(ch(&mut state, 'c')), Request::QueueClear);
        assert_eq!(state.queue_cursor.selected(), 0);

        // Anything in between cancels it: a stray c is never enough.
        let mut state = in_the_queue(3);
        ch(&mut state, 'c');
        ch(&mut state, 'x');
        assert_eq!(ch(&mut state, 'c'), Effects::default());
    }

    #[test]
    fn gc_moves_the_queue_cursor_to_the_entry_playing() {
        let mut state = in_the_queue(5);
        ch(&mut state, 'g');
        assert_eq!(
            ch(&mut state, 'c'),
            Effects::default(),
            "nothing is playing"
        );

        state.queue.as_mut().unwrap().current = Some(phonia_ipc::ItemId(4));
        ch(&mut state, 'g');
        assert!(ch(&mut state, 'c').redraw);
        assert_eq!(state.queue_cursor.selected(), 3);

        ch(&mut state, 'h');
        state.queue_cursor.first();
        ch(&mut state, 'g');
        ch(&mut state, 'c');
        assert_eq!(
            state.queue_cursor.selected(),
            0,
            "only with the queue focused"
        );
    }

    #[test]
    fn the_queue_keys_do_nothing_elsewhere() {
        // In the sidebar.
        let mut state = in_the_queue(3);
        ch(&mut state, 'h');
        for key in ['d', 'J', 'K', 'V'] {
            assert_eq!(ch(&mut state, key), Effects::default(), "sidebar, {key}");
        }
        ch(&mut state, 'c');
        assert_eq!(ch(&mut state, 'c'), Effects::default(), "sidebar, cc");

        // In another section.
        let mut state = in_the_queue(3);
        ch(&mut state, '3');
        for key in ['d', 'J', 'K'] {
            assert_eq!(ch(&mut state, key), Effects::default(), "search, {key}");
        }

        // On an empty queue.
        let mut state = in_the_queue(0);
        for key in ['d', 'J', 'K', 'V'] {
            assert_eq!(ch(&mut state, key), Effects::default(), "empty, {key}");
        }
        assert_eq!(press(&mut state, KeyCode::Enter), Effects::default());
        ch(&mut state, 'c');
        assert_eq!(ch(&mut state, 'c'), Effects::default(), "nothing to clear");
    }

    #[test]
    fn v_then_d_removes_every_marked_entry_and_leaves_visual() {
        let mut state = in_the_queue(5);
        ch(&mut state, 'j');
        ch(&mut state, 'V');
        ch(&mut state, 'j');
        ch(&mut state, 'j');
        assert_eq!(
            sent(ch(&mut state, 'd')),
            Request::QueueRemove {
                ids: vec![id(2), id(3), id(4)]
            }
        );
        assert_eq!(state.queue_cursor.selected(), 1);
        assert_eq!(state.queue_cursor.marked(), 1..=1);
        assert!(!state.queue_cursor.visual());
    }

    #[test]
    fn escape_leaves_visual_without_sending_anything() {
        let mut state = in_the_queue(5);
        ch(&mut state, 'V');
        ch(&mut state, 'j');
        let effects = press(&mut state, KeyCode::Esc);
        assert!(effects.commands.is_empty());
        assert!(effects.redraw);
        assert!(!state.queue_cursor.visual());

        assert_eq!(
            sent(ch(&mut state, 'd')),
            Request::QueueRemove { ids: vec![id(2)] }
        );
    }

    #[test]
    fn capital_j_and_k_move_a_block_as_a_unit() {
        let mut state = in_the_queue(5);
        ch(&mut state, 'j');
        ch(&mut state, 'V');
        ch(&mut state, 'j');
        assert_eq!(state.queue_cursor.marked(), 1..=2);
        assert_eq!(
            sent(ch(&mut state, 'J')),
            Request::QueueMove { id: id(4), to: 1 }
        );
        assert_eq!(state.queue_cursor.marked(), 2..=3);

        // The daemon answers with the order the move produced: [1, 4, 2, 3, 5].
        let mut moved = state.queue.clone().unwrap();
        moved.items = [1u64, 4, 2, 3, 5]
            .into_iter()
            .map(|n| phonia_ipc::QueueItem {
                id: id(n),
                ..moved.items[0].clone()
            })
            .collect();
        moved.order = moved.items.iter().map(|item| item.id).collect();
        update(
            &mut state,
            Msg::Daemon(Event::QueueChanged { queue: moved }),
        );

        assert_eq!(
            sent(ch(&mut state, 'K')),
            Request::QueueMove { id: id(4), to: 3 }
        );
        assert_eq!(state.queue_cursor.marked(), 1..=2);
    }

    #[test]
    fn a_block_cannot_move_past_the_ends() {
        let mut state = in_the_queue(5);
        ch(&mut state, 'V');
        ch(&mut state, 'j');
        assert_eq!(state.queue_cursor.marked(), 0..=1);
        assert_eq!(
            ch(&mut state, 'K'),
            Effects::default(),
            "already at the top"
        );

        let mut state = in_the_queue(5);
        ch(&mut state, 'G');
        ch(&mut state, 'V');
        ch(&mut state, 'k');
        assert_eq!(state.queue_cursor.marked(), 3..=4);
        assert_eq!(
            ch(&mut state, 'J'),
            Effects::default(),
            "already at the bottom"
        );
    }

    #[test]
    fn a_queue_that_shrinks_under_a_block_pulls_it_back() {
        let mut state = in_the_queue(5);
        ch(&mut state, 'G');
        ch(&mut state, 'V');
        ch(&mut state, 'k');
        assert_eq!(state.queue_cursor.marked(), 3..=4);

        let mut shorter = state.queue.clone().unwrap();
        shorter.items.truncate(3);
        shorter.order.truncate(3);
        update(
            &mut state,
            Msg::Daemon(Event::QueueChanged { queue: shorter }),
        );
        assert_eq!(state.queue_cursor.marked(), 2..=2);

        assert_eq!(
            sent(ch(&mut state, 'd')),
            Request::QueueRemove { ids: vec![id(3)] }
        );
    }

    #[test]
    fn without_a_connection_the_queue_keys_do_nothing() {
        let mut state = in_the_queue(3);
        update(
            &mut state,
            Msg::Disconnected {
                reason: "gone".into(),
                retry_in: Duration::from_secs(1),
            },
        );
        for key in ['d', 'J', 'K'] {
            assert_eq!(ch(&mut state, key), Effects::default(), "{key}");
        }
        assert_eq!(press(&mut state, KeyCode::Enter), Effects::default());
    }

    // --- Searching: what leaves, and where the answer goes -----------------------------------

    fn results_payload(total: u64) -> Payload {
        Payload::SearchResults {
            query: "korn".into(),
            tracks: Some(phonia_ipc::Page {
                items: vec![phonia_ipc::TrackSummary {
                    id: "1".into(),
                    title: "Song".into(),
                    version: None,
                    artists: vec![],
                    album: None,
                    duration_ms: None,
                    explicit: false,
                    track_number: None,
                    volume_number: None,
                    quality: None,
                    streamable: true,
                }],
                total,
                offset: 0,
            }),
            albums: None,
            artists: None,
            playlists: None,
        }
    }

    fn search_request(effects: Effects) -> (Tag, Request) {
        match effects.commands.as_slice() {
            [Cmd::Request { tag, request }] => (*tag, request.clone()),
            other => panic!("expected one tagged request, got {other:?}"),
        }
    }

    #[test]
    fn a_search_leaves_as_a_tagged_request_and_marks_the_search_as_waiting() {
        use crate::search::Phase;
        let mut state = State::default();
        update(&mut state, connected_msg(&["catalog"]));
        let effects = submit_search(&mut state, "  korn  ");
        assert!(effects.redraw);
        let (tag, request) = search_request(effects);
        assert_eq!(tag, Tag::Search { generation: 1 });
        assert_eq!(
            request,
            Request::Search {
                query: "korn".into(),
                kinds: vec![],
                offset: 0,
                limit: Some(50)
            }
        );
        assert_eq!(state.search.phase, Phase::Searching);
        assert_eq!(state.search.query, "korn");
    }

    #[test]
    fn an_empty_search_does_nothing() {
        let mut state = State::default();
        update(&mut state, connected_msg(&["catalog"]));
        assert_eq!(submit_search(&mut state, "   "), Effects::default());
        assert_eq!(state.search.generation, 0);
    }

    #[test]
    fn a_search_without_a_connection_or_a_catalog_says_why_and_sends_nothing() {
        use crate::search::Phase;
        // Not connected.
        let mut state = State::default();
        let effects = submit_search(&mut state, "korn");
        assert!(effects.commands.is_empty() && effects.redraw);
        assert!(matches!(&state.search.phase, Phase::Failed(why) if why.contains("not connected")));

        // Connected to a daemon that cannot search.
        let mut state = State::default();
        update(&mut state, connected_msg(&["volume"]));
        let effects = submit_search(&mut state, "korn");
        assert!(effects.commands.is_empty() && effects.redraw);
        assert!(matches!(&state.search.phase, Phase::Failed(why) if why.contains("cannot search")));
    }

    #[test]
    fn the_answer_to_the_current_search_fills_the_results() {
        use crate::search::Phase;
        let mut state = State::default();
        update(&mut state, connected_msg(&["catalog"]));
        let (tag, _) = search_request(submit_search(&mut state, "korn"));
        let effects = update(
            &mut state,
            Msg::Response {
                tag,
                result: Ok(results_payload(123)),
            },
        );
        assert!(effects.redraw);
        assert_eq!(state.search.phase, Phase::Done);
        assert_eq!(state.search.tracks.items.len(), 1);
        assert_eq!(state.search.tracks.total, 123);
    }

    #[test]
    fn a_refusal_becomes_the_failure_shown_where_the_results_would_be() {
        use crate::search::Phase;
        let mut state = State::default();
        update(&mut state, connected_msg(&["catalog"]));
        let (tag, _) = search_request(submit_search(&mut state, "korn"));
        update(
            &mut state,
            Msg::Response {
                tag,
                result: Err("not logged in to TIDAL: run `phonia login`".into()),
            },
        );
        assert_eq!(
            state.search.phase,
            Phase::Failed("not logged in to TIDAL: run `phonia login`".into())
        );
    }

    #[test]
    fn the_answer_to_an_old_search_is_dropped() {
        use crate::search::Phase;
        let mut state = State::default();
        update(&mut state, connected_msg(&["catalog"]));
        let (old, _) = search_request(submit_search(&mut state, "korn"));
        let (new, _) = search_request(submit_search(&mut state, "nu metal"));
        assert_ne!(old, new);

        let effects = update(
            &mut state,
            Msg::Response {
                tag: old,
                result: Ok(results_payload(5)),
            },
        );
        assert_eq!(
            effects,
            Effects::default(),
            "nothing to show: it is not the search asked for"
        );
        assert_eq!(state.search.phase, Phase::Searching);
        assert!(state.search.tracks.items.is_empty());
        assert_eq!(state.search.query, "nu metal");
    }

    #[test]
    fn a_search_waiting_when_the_connection_is_lost_fails_and_its_late_answer_is_dropped() {
        use crate::search::Phase;
        let mut state = State::default();
        update(&mut state, connected_msg(&["catalog"]));
        let (tag, _) = search_request(submit_search(&mut state, "korn"));
        disconnected(&mut state, Duration::from_secs(1));
        assert!(matches!(state.search.phase, Phase::Failed(_)));

        // The answer turns up after all (the request was still on its way): it is not taken.
        update(
            &mut state,
            Msg::Response {
                tag,
                result: Ok(results_payload(9)),
            },
        );
        assert!(matches!(state.search.phase, Phase::Failed(_)));
        assert!(state.search.tracks.items.is_empty());
    }

    // --- Typing a search ---------------------------------------------------------------------

    fn typed(state: &mut State, text: &str) {
        for c in text.chars() {
            ch(state, c);
        }
    }

    fn connected_to_a_catalog() -> State {
        let mut state = State::default();
        update(&mut state, connected_msg(&["catalog"]));
        state
    }

    #[test]
    fn slash_opens_the_search_and_starts_typing_from_anywhere() {
        let mut state = connected_to_a_catalog();
        assert_eq!(state.section(), Section::Home);
        assert_eq!(state.focus, Focus::Sidebar);
        assert!(ch(&mut state, '/').redraw);
        assert_eq!(state.section(), Section::Search);
        assert_eq!(state.focus, Focus::Main);
        assert!(state.search.editing);
    }

    #[test]
    fn while_typing_every_key_is_text_not_a_command() {
        let mut state = connected_to_a_catalog();
        ch(&mut state, '/');
        // `q` would quit and `j` would move: here they are letters.
        let effects = ch(&mut state, 'q');
        assert!(effects.commands.is_empty());
        typed(&mut state, "j nu?/");
        assert_eq!(state.search.input.text(), "qj nu?/");
        assert!(state.search.editing);
        assert_eq!(state.section(), Section::Search, "nothing moved");
        assert!(!state.quit);
    }

    #[test]
    fn escape_stops_typing_and_keeps_the_text_to_edit_again() {
        let mut state = connected_to_a_catalog();
        ch(&mut state, '/');
        typed(&mut state, "korn");
        assert!(press(&mut state, KeyCode::Esc).redraw);
        assert!(!state.search.editing);
        assert_eq!(state.search.input.text(), "korn");

        // The commands work again, and `/` resumes where it was.
        ch(&mut state, '/');
        typed(&mut state, "!");
        assert_eq!(state.search.input.text(), "korn!");
    }

    #[test]
    fn enter_searches_and_leaves_typing_for_the_results() {
        use crate::search::Phase;
        let mut state = connected_to_a_catalog();
        ch(&mut state, '/');
        typed(&mut state, "  nu metal ");
        let effects = press(&mut state, KeyCode::Enter);
        assert!(effects.redraw);
        assert!(!state.search.editing);
        assert_eq!(state.focus, Focus::Main);
        let (tag, request) = search_request(effects);
        assert_eq!(tag, Tag::Search { generation: 1 });
        assert!(matches!(request, Request::Search { ref query, .. } if query == "nu metal"));
        assert_eq!(state.search.phase, Phase::Searching);
    }

    #[test]
    fn enter_on_an_empty_line_only_stops_typing() {
        use crate::search::Phase;
        let mut state = connected_to_a_catalog();
        ch(&mut state, '/');
        let effects = press(&mut state, KeyCode::Enter);
        assert!(effects.commands.is_empty());
        assert!(!state.search.editing);
        assert_eq!(state.search.phase, Phase::Idle);
    }

    #[test]
    fn enter_without_a_connection_says_so_on_the_results() {
        use crate::search::Phase;
        let mut state = State::default();
        ch(&mut state, '/');
        typed(&mut state, "korn");
        let effects = press(&mut state, KeyCode::Enter);
        assert!(effects.commands.is_empty());
        assert!(matches!(state.search.phase, Phase::Failed(_)));
    }

    #[test]
    fn control_c_still_quits_while_typing_and_other_chords_are_not_text() {
        let mut state = connected_to_a_catalog();
        ch(&mut state, '/');
        typed(&mut state, "ab");
        // A chord this line has no use for is not typed.
        ctrl(&mut state, 'x');
        update(
            &mut state,
            Msg::Key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::ALT)),
        );
        assert_eq!(state.search.input.text(), "ab");
        assert_eq!(ctrl(&mut state, 'c').commands, vec![Cmd::Quit]);
    }

    #[test]
    fn the_line_can_be_edited_with_the_usual_keys() {
        let mut state = connected_to_a_catalog();
        ch(&mut state, '/');
        typed(&mut state, "korn untouchables");

        ctrl(&mut state, 'w');
        assert_eq!(state.search.input.text(), "korn ");
        press(&mut state, KeyCode::Backspace);
        assert_eq!(state.search.input.text(), "korn");
        press(&mut state, KeyCode::Home);
        typed(&mut state, "K");
        press(&mut state, KeyCode::Delete);
        assert_eq!(state.search.input.text(), "Korn");
        press(&mut state, KeyCode::Right);
        typed(&mut state, "_");
        assert_eq!(state.search.input.text(), "Ko_rn");
        press(&mut state, KeyCode::End);
        press(&mut state, KeyCode::Left);
        typed(&mut state, "-");
        assert_eq!(state.search.input.text(), "Ko_r-n");
        ctrl(&mut state, 'a');
        ctrl(&mut state, 'u');
        assert_eq!(
            state.search.input.text(),
            "Ko_r-n",
            "nothing before the start"
        );
        ctrl(&mut state, 'e');
        ctrl(&mut state, 'u');
        assert_eq!(state.search.input.text(), "");
    }

    #[test]
    fn the_result_lists_are_switched_with_the_brackets_only_in_the_search() {
        use crate::search::Tab;
        let mut state = connected_to_a_catalog();
        assert_eq!(ch(&mut state, ']'), Effects::default(), "not in the search");
        assert_eq!(state.search.tab, Tab::Tracks);

        ch(&mut state, '/');
        press(&mut state, KeyCode::Esc);
        assert!(ch(&mut state, ']').redraw);
        assert_eq!(state.search.tab, Tab::Albums);
        ch(&mut state, ']');
        ch(&mut state, ']');
        assert_eq!(state.search.tab, Tab::Playlists);
        assert!(!ch(&mut state, ']').redraw, "stops at the last");
        ch(&mut state, '[');
        assert_eq!(state.search.tab, Tab::Artists);
    }

    #[test]
    fn the_movement_keys_walk_the_list_of_the_current_tab() {
        use crate::search::Tab;
        let mut state = connected_to_a_catalog();
        let (tag, _) = search_request({
            ch(&mut state, '/');
            typed(&mut state, "korn");
            press(&mut state, KeyCode::Enter)
        });
        let track = |id: &str| phonia_ipc::TrackSummary {
            id: id.into(),
            title: format!("Song {id}"),
            version: None,
            artists: vec![],
            album: None,
            duration_ms: None,
            explicit: false,
            track_number: None,
            volume_number: None,
            quality: None,
            streamable: true,
        };
        update(
            &mut state,
            Msg::Response {
                tag,
                result: Ok(Payload::SearchResults {
                    query: "korn".into(),
                    tracks: Some(phonia_ipc::Page {
                        items: vec![track("1"), track("2"), track("3")],
                        total: 3,
                        offset: 0,
                    }),
                    albums: Some(phonia_ipc::Page {
                        items: vec![],
                        total: 0,
                        offset: 0,
                    }),
                    artists: None,
                    playlists: None,
                }),
            },
        );
        ch(&mut state, 'j');
        ch(&mut state, 'j');
        assert_eq!(state.search.tracks.cursor.selected(), 2);
        ch(&mut state, 'j');
        assert_eq!(
            state.search.tracks.cursor.selected(),
            2,
            "stops at the last row"
        );
        ch(&mut state, 'g');
        ch(&mut state, 'g');
        assert_eq!(state.search.tracks.cursor.selected(), 0);
        ch(&mut state, 'G');
        assert_eq!(state.search.tracks.cursor.selected(), 2);

        // Another tab has its own cursor, and an empty one has nowhere to go.
        ch(&mut state, ']');
        assert_eq!(state.search.tab, Tab::Albums);
        assert_eq!(ch(&mut state, 'j'), Effects::default());
        ch(&mut state, '[');
        assert_eq!(
            state.search.tracks.cursor.selected(),
            2,
            "the first tab kept its place"
        );
    }

    #[test]
    fn enter_in_the_search_list_opens_the_line_for_typing() {
        let mut state = connected_to_a_catalog();
        ch(&mut state, '3');
        ch(&mut state, 'l');
        assert_eq!(state.section(), Section::Search);
        assert!(!state.search.editing);
        assert!(press(&mut state, KeyCode::Enter).redraw);
        assert!(state.search.editing);
    }

    // --- What to do with a result, and more pages ---------------------------------------------

    fn track_row(id: u64) -> phonia_ipc::TrackSummary {
        phonia_ipc::TrackSummary {
            id: id.to_string(),
            title: format!("Song {id}"),
            version: None,
            artists: vec![phonia_ipc::ArtistRef {
                id: "77".into(),
                name: "Korn".into(),
            }],
            album: None,
            duration_ms: None,
            explicit: false,
            track_number: None,
            volume_number: None,
            quality: None,
            streamable: true,
        }
    }

    fn page_of<T>(items: Vec<T>, total: u64, offset: u64) -> Option<phonia_ipc::Page<T>> {
        Some(phonia_ipc::Page {
            items,
            total,
            offset,
        })
    }

    /// The results of a search for "korn": `tracks` (of `total` in all), one album, one
    /// playlist and one artist. The focus is on the list, with the daemon able to browse.
    fn with_results(tracks: Vec<phonia_ipc::TrackSummary>, total: u64) -> State {
        let mut state = State::default();
        update(&mut state, connected_msg(&["catalog"]));
        ch(&mut state, '/');
        typed(&mut state, "korn");
        let (tag, _) = search_request(press(&mut state, KeyCode::Enter));
        update(
            &mut state,
            Msg::Response {
                tag,
                result: Ok(Payload::SearchResults {
                    query: "korn".into(),
                    tracks: page_of(tracks, total, 0),
                    albums: page_of(
                        vec![phonia_ipc::AlbumSummary {
                            id: "33723912".into(),
                            title: "Issues".into(),
                            version: None,
                            artists: vec![],
                            release_date: None,
                            track_count: Some(16),
                            duration_ms: None,
                            explicit: false,
                            quality: None,
                            kind: None,
                            copyright: None,
                            cover: None,
                        }],
                        1,
                        0,
                    ),
                    artists: page_of(
                        vec![phonia_ipc::ArtistSummary {
                            id: "780".into(),
                            name: "Korn".into(),
                            picture: None,
                        }],
                        1,
                        0,
                    ),
                    playlists: page_of(
                        vec![phonia_ipc::PlaylistSummary {
                            id: "5545fb2d-fd50".into(),
                            title: "Korn Essentials".into(),
                            creator: None,
                            description: None,
                            track_count: Some(25),
                            duration_ms: None,
                            cover: None,
                        }],
                        1,
                        0,
                    ),
                }),
            },
        );
        state
    }

    fn tagged(effects: Effects) -> (Tag, Request) {
        search_request(effects)
    }

    #[test]
    fn enter_on_a_track_adds_it_to_the_end_and_asks_to_play_it() {
        let mut state = with_results(vec![track_row(11), track_row(12)], 2);
        ch(&mut state, 'j');
        let (tag, request) = tagged(press(&mut state, KeyCode::Enter));
        assert_eq!(tag, Tag::Add { play: true });
        assert_eq!(
            request,
            Request::QueueAdd {
                tracks: vec![phonia_ipc::NewTrack {
                    source: "tidal:12".into()
                }],
                at: phonia_ipc::AddAt::End
            }
        );
    }

    #[test]
    fn v_then_a_adds_every_marked_track_in_list_order() {
        let mut state = with_results(vec![track_row(11), track_row(12), track_row(13)], 3);
        ch(&mut state, 'j');
        ch(&mut state, 'V');
        ch(&mut state, 'j');
        let (tag, request) = tagged(ch(&mut state, 'a'));
        assert_eq!(tag, Tag::Add { play: false });
        assert_eq!(
            request,
            Request::QueueAdd {
                tracks: vec![
                    phonia_ipc::NewTrack {
                        source: "tidal:12".into()
                    },
                    phonia_ipc::NewTrack {
                        source: "tidal:13".into()
                    },
                ],
                at: phonia_ipc::AddAt::End,
            }
        );
        assert!(!state.search.tracks.cursor.visual());

        // Marking the same two rows from the other end sends them in the same, list order.
        let mut state = with_results(vec![track_row(11), track_row(12), track_row(13)], 3);
        ch(&mut state, 'G');
        ch(&mut state, 'V');
        ch(&mut state, 'k');
        let (_, request) = tagged(ch(&mut state, 'a'));
        assert_eq!(
            request,
            Request::QueueAdd {
                tracks: vec![
                    phonia_ipc::NewTrack {
                        source: "tidal:12".into()
                    },
                    phonia_ipc::NewTrack {
                        source: "tidal:13".into()
                    },
                ],
                at: phonia_ipc::AddAt::End,
            }
        );
    }

    #[test]
    fn a_block_skips_tracks_that_are_not_available() {
        let mut tracks = vec![track_row(11), track_row(12), track_row(13)];
        tracks[1].streamable = false;
        let mut state = with_results(tracks, 3);
        ch(&mut state, 'V');
        ch(&mut state, 'G');
        let (_, request) = tagged(ch(&mut state, 'a'));
        assert_eq!(
            request,
            Request::QueueAdd {
                tracks: vec![
                    phonia_ipc::NewTrack {
                        source: "tidal:11".into()
                    },
                    phonia_ipc::NewTrack {
                        source: "tidal:13".into()
                    },
                ],
                at: phonia_ipc::AddAt::End,
            }
        );
    }

    #[test]
    fn v_does_nothing_outside_the_track_results() {
        let mut state = with_results(vec![track_row(11)], 1);
        ch(&mut state, ']');
        assert_eq!(state.search.tab, Tab::Albums);
        assert_eq!(ch(&mut state, 'V'), Effects::default());
    }

    #[test]
    fn a_adds_to_the_end_and_capital_a_right_after_the_playing_track_without_playing() {
        let mut state = with_results(vec![track_row(11)], 1);
        let (tag, request) = tagged(ch(&mut state, 'a'));
        assert_eq!(tag, Tag::Add { play: false });
        assert!(matches!(
            request,
            Request::QueueAdd {
                at: phonia_ipc::AddAt::End,
                ..
            }
        ));
        let (tag, request) = tagged(ch(&mut state, 'A'));
        assert_eq!(tag, Tag::Add { play: false });
        assert!(matches!(
            request,
            Request::QueueAdd {
                at: phonia_ipc::AddAt::Next,
                ..
            }
        ));
    }

    #[test]
    fn ga_opens_a_search_tracks_artist_and_does_nothing_on_an_album() {
        let mut state = with_results(vec![track_row(11)], 1);
        ch(&mut state, 'g');
        let (tag, request) = tagged(ch(&mut state, 'a'));
        assert!(matches!(tag, Tag::View { .. }));
        assert!(matches!(request, Request::Artist { ref id, .. } if id == "77"));
        assert!(!state.search_views.is_empty());

        let mut state = with_results(vec![track_row(11)], 1);
        ch(&mut state, ']'); // albums
        ch(&mut state, 'g');
        assert!(ch(&mut state, 'a').commands.is_empty());
        assert!(state.search_views.is_empty(), "nothing was opened either");
    }

    #[test]
    fn fas_on_a_search_track_adds_it_to_favorites() {
        // The direction is the key's: `fas` always adds (#196).
        let mut state = with_results(vec![track_row(11)], 1);
        ch(&mut state, 'f');
        ch(&mut state, 'a');
        let (tag, request) = tagged(ch(&mut state, 's'));
        assert_eq!(tag, Tag::Favorite { favorite: true });
        assert_eq!(
            request,
            Request::SetFavorite {
                kind: phonia_ipc::CatalogKind::Tracks,
                id: "11".into(),
                favorite: true,
            }
        );
    }

    fn on_album(mut track: phonia_ipc::TrackSummary, id: &str) -> phonia_ipc::TrackSummary {
        track.album = Some(phonia_ipc::AlbumRef {
            id: id.into(),
            title: "Issues".into(),
            cover: Some("cov".into()),
        });
        track
    }

    fn assert_album_view_opened(top: Option<&browse::View>, effects: Effects, id: &str) -> u64 {
        let Some(browse::View::TrackList(view)) = top else {
            panic!("no track list pushed")
        };
        assert_eq!(view.of, phonia_ipc::CatalogRef::Album { id: id.into() });
        let browse::Header::Album(summary) = view.header() else {
            panic!("not an album header")
        };
        assert_eq!(summary.title, "Issues");
        assert!(summary.artists.is_empty());
        let (tag, request) = tagged(effects);
        let Tag::View { serial } = tag else {
            panic!("not a view tag")
        };
        assert_eq!(
            request,
            Request::Album {
                id: id.into(),
                limit: Some(crate::search::PAGE_SIZE)
            }
        );
        serial
    }

    #[test]
    fn gr_opens_a_search_tracks_album_and_its_answer_fills_the_header() {
        let mut state = with_results(vec![on_album(track_row(11), "55")], 1);
        ch(&mut state, 'g');
        let effects = ch(&mut state, 'r');
        let serial = assert_album_view_opened(state.search_views.top(), effects, "55");
        let mut full = library_album("55", "Issues");
        full.artists = vec![phonia_ipc::ArtistRef {
            id: "77".into(),
            name: "Korn".into(),
        }];
        update(
            &mut state,
            Msg::Response {
                tag: Tag::View { serial },
                result: Ok(Payload::Album {
                    album: full,
                    tracks: page_of(vec![track_row(1), track_row(2)], 2, 0).unwrap(),
                }),
            },
        );
        let Some(browse::View::TrackList(view)) = state.search_views.top() else {
            panic!("no view")
        };
        let browse::Header::Album(summary) = view.header() else {
            panic!("not an album header")
        };
        assert_eq!(summary.artists.len(), 1);
        assert_eq!(view.tracks.items.len(), 2);
        assert_eq!(view.phase, browse::Phase::Done);
    }

    #[test]
    fn gr_on_a_track_without_an_album_does_nothing() {
        let mut state = with_results(vec![track_row(11)], 1);
        ch(&mut state, 'g');
        assert!(ch(&mut state, 'r').commands.is_empty());
        assert!(state.search_views.is_empty());
    }

    #[test]
    fn gr_on_a_favorite_track_opens_its_album() {
        let mut state = with_library();
        let track = &mut state.library.as_mut().unwrap().favorite_tracks.items[0];
        *track = on_album(track.clone(), "55");
        ch(&mut state, 'g');
        let effects = ch(&mut state, 'r');
        assert_album_view_opened(state.library_views.top(), effects, "55");
    }

    #[test]
    fn gr_inside_a_radio_opens_the_album_and_inside_that_album_does_nothing() {
        let mut state = with_results(vec![track_row(11)], 1);
        let (tag, _) = tagged(ch(&mut state, 'o'));
        let Tag::View { serial } = tag else {
            panic!("not a view tag")
        };
        update(
            &mut state,
            Msg::Response {
                tag: Tag::View { serial },
                result: Ok(Payload::Tracks {
                    from: phonia_ipc::CatalogRef::TrackRadio { id: "11".into() },
                    page: page_of(vec![on_album(track_row(1), "55")], 1, 0).unwrap(),
                }),
            },
        );
        ch(&mut state, 'g');
        let effects = ch(&mut state, 'r');
        let serial = assert_album_view_opened(state.search_views.top(), effects, "55");
        update(
            &mut state,
            Msg::Response {
                tag: Tag::View { serial },
                result: Ok(Payload::Album {
                    album: library_album("55", "Issues"),
                    tracks: page_of(vec![on_album(track_row(1), "55")], 1, 0).unwrap(),
                }),
            },
        );
        let depth = state.search_views.titles().len();
        ch(&mut state, 'g');
        assert!(ch(&mut state, 'r').commands.is_empty());
        assert_eq!(state.search_views.titles().len(), depth);
    }

    #[test]
    fn gr_ga_and_o_on_an_album_row_of_an_artist_page_do_nothing() {
        for key in ['r', 'a'] {
            let (mut state, _) = in_an_open_artist();
            ch(&mut state, ']'); // Albums
            let depth = state.search_views.titles().len();
            ch(&mut state, 'g');
            assert!(ch(&mut state, key).commands.is_empty());
            assert_eq!(state.search_views.titles().len(), depth);
        }
        let (mut state, _) = in_an_open_artist();
        ch(&mut state, ']');
        let depth = state.search_views.titles().len();
        assert!(ch(&mut state, 'o').commands.is_empty());
        assert_eq!(state.search_views.titles().len(), depth);
    }

    #[test]
    fn gr_in_the_queue_opens_the_selected_entrys_album() {
        let mut state = in_the_queue(2);
        state
            .server
            .as_mut()
            .unwrap()
            .capabilities
            .push("catalog".into());
        state.queue.as_mut().unwrap().items[1].album_id = Some("55".to_string());
        ch(&mut state, 'j');
        ch(&mut state, 'g');
        let effects = ch(&mut state, 'r');
        assert_eq!(state.section(), Section::Library);
        assert!(!state.library_views.is_empty());
        assert!(effects.commands.iter().any(|cmd| matches!(
            cmd,
            Cmd::Request { request: Request::Album { id, .. }, .. } if id == "55"
        )));
    }

    #[test]
    fn gr_on_a_queue_entry_without_an_album_opens_nothing() {
        let mut state = in_the_queue(2);
        ch(&mut state, 'g');
        let effects = ch(&mut state, 'r');
        assert_eq!(state.section(), Section::Queue);
        assert!(state.library_views.is_empty());
        assert!(effects.commands.is_empty());
        assert!(state.last_error.is_some());
    }

    #[test]
    fn o_opens_a_search_tracks_radio_and_does_nothing_on_an_album_or_a_playlist() {
        let mut state = with_results(vec![track_row(11)], 1);
        let (tag, request) = tagged(ch(&mut state, 'o'));
        assert!(matches!(tag, Tag::View { .. }));
        assert_eq!(
            request,
            Request::Tracks {
                from: phonia_ipc::CatalogRef::TrackRadio { id: "11".into() },
                offset: 0,
                limit: Some(crate::search::PAGE_SIZE),
            }
        );
        let Some(browse::View::TrackList(view)) = state.search_views.top() else {
            panic!("no view")
        };
        assert_eq!(view.header().title(), "Radio: Song 11");

        let mut state = with_results(vec![track_row(11)], 1);
        ch(&mut state, ']'); // albums
        assert!(ch(&mut state, 'o').commands.is_empty());
        assert!(state.search_views.is_empty(), "nothing was opened either");
    }

    #[test]
    fn a_adds_an_album_or_a_playlist_whole_and_enter_opens_it_instead() {
        let mut state = with_results(vec![track_row(11)], 1);
        ch(&mut state, ']');
        let (tag, request) = tagged(ch(&mut state, 'a'));
        assert_eq!(tag, Tag::Add { play: false });
        assert_eq!(
            request,
            Request::QueueAddFrom {
                from: phonia_ipc::CatalogRef::Album {
                    id: "33723912".into()
                },
                at: phonia_ipc::AddAt::End
            }
        );
        ch(&mut state, ']');
        ch(&mut state, ']');
        let (_, request) = tagged(ch(&mut state, 'A'));
        assert_eq!(
            request,
            Request::QueueAddFrom {
                from: phonia_ipc::CatalogRef::Playlist {
                    id: "5545fb2d-fd50".into()
                },
                at: phonia_ipc::AddAt::Next
            }
        );

        // Enter, on the album, opens it instead of adding it.
        ch(&mut state, '[');
        ch(&mut state, '[');
        let (tag, request) = tagged(press(&mut state, KeyCode::Enter));
        assert_eq!(tag, Tag::View { serial: 0 });
        assert_eq!(
            request,
            Request::Tracks {
                from: phonia_ipc::CatalogRef::Album {
                    id: "33723912".into()
                },
                offset: 0,
                limit: Some(crate::search::PAGE_SIZE)
            }
        );
        assert_eq!(state.search_views.top_serial(), Some(0));
    }

    #[test]
    fn a_and_capital_a_on_an_artist_add_its_top_tracks_and_enter_opens_its_page() {
        let mut state = with_results(vec![track_row(11)], 1);
        ch(&mut state, ']');
        ch(&mut state, ']');
        let (tag, request) = tagged(ch(&mut state, 'a'));
        assert_eq!(tag, Tag::Add { play: false });
        assert_eq!(
            request,
            Request::QueueAddFrom {
                from: phonia_ipc::CatalogRef::ArtistTopTracks { id: "780".into() },
                at: phonia_ipc::AddAt::End
            }
        );

        let (tag, request) = tagged(press(&mut state, KeyCode::Enter));
        assert_eq!(tag, Tag::View { serial: 0 });
        assert_eq!(
            request,
            Request::Artist {
                id: "780".into(),
                limit: None
            }
        );
        let Some(browse::View::Artist(view)) = state.search_views.top() else {
            panic!("no artist view")
        };
        assert_eq!(view.title(), "Korn");
    }

    #[test]
    fn a_track_that_cannot_be_streamed_is_not_added_and_says_why() {
        let mut blocked = track_row(11);
        blocked.streamable = false;
        let mut state = with_results(vec![blocked], 1);
        let effects = press(&mut state, KeyCode::Enter);
        assert!(effects.commands.is_empty());
        assert!(state.last_error.as_deref().unwrap().contains("Song 11"));
    }

    #[test]
    fn acting_on_a_result_without_a_connection_or_the_capability_explains_it() {
        // Not connected.
        let mut state = with_results(vec![track_row(11)], 1);
        disconnected(&mut state, Duration::from_secs(1));
        let effects = ch(&mut state, 'a');
        assert!(effects.commands.is_empty());
        assert!(
            state
                .last_error
                .as_deref()
                .unwrap()
                .contains("not connected")
        );

        // A daemon that can add tracks but not albums.
        let mut state = with_results(vec![track_row(11)], 1);
        update(&mut state, connected_msg(&["volume"]));
        assert!(
            !ch(&mut state, 'a').commands.is_empty(),
            "a track needs no catalog"
        );
        ch(&mut state, ']');
        let effects = ch(&mut state, 'a');
        assert!(effects.commands.is_empty());
        assert!(
            state
                .last_error
                .as_deref()
                .unwrap()
                .contains("albums or playlists")
        );
    }

    #[test]
    fn the_result_keys_do_nothing_unless_the_results_are_in_front_of_you() {
        // Typing: `a` is a letter.
        let mut state = with_results(vec![track_row(11)], 1);
        ch(&mut state, '/');
        assert!(ch(&mut state, 'a').commands.is_empty());
        assert!(state.search.input.text().ends_with('a'));
        press(&mut state, KeyCode::Esc);
        // On the sidebar or in another section.
        ch(&mut state, 'h');
        assert_eq!(ch(&mut state, 'a'), Effects::default());
        ch(&mut state, '1');
        ch(&mut state, 'l');
        assert_eq!(ch(&mut state, 'A'), Effects::default());
        // No results at all.
        let mut idle = State::default();
        update(&mut idle, connected_msg(&["catalog"]));
        ch(&mut idle, '3');
        ch(&mut idle, 'l');
        assert_eq!(ch(&mut idle, 'a'), Effects::default());
    }

    #[test]
    fn the_answer_to_an_add_tells_how_many_and_plays_the_first_when_asked() {
        let added = |n: u64, rejected: Vec<phonia_ipc::Rejected>| {
            Ok(Payload::Added {
                ids: (1..=n).map(phonia_ipc::ItemId).collect(),
                rejected,
                unresolved: vec![],
            })
        };
        let mut state = State::default();
        update(&mut state, connected_msg(&[]));

        let effects = update(
            &mut state,
            Msg::Response {
                tag: Tag::Add { play: true },
                result: added(12, vec![]),
            },
        );
        assert_eq!(state.notice.as_deref(), Some("Added 12 tracks"));
        assert_eq!(
            effects.commands,
            vec![Cmd::Send(Request::Play {
                item: Some(phonia_ipc::ItemId(1))
            })]
        );

        let effects = update(
            &mut state,
            Msg::Response {
                tag: Tag::Add { play: false },
                result: added(1, vec![]),
            },
        );
        assert_eq!(state.notice.as_deref(), Some("Added 1 track"));
        assert!(effects.commands.is_empty(), "not asked to play");

        update(
            &mut state,
            Msg::Response {
                tag: Tag::Add { play: false },
                result: added(
                    3,
                    vec![phonia_ipc::Rejected {
                        source: "tidal:9".into(),
                        reason: "Song 9 is listed by TIDAL but cannot be streamed here".into(),
                    }],
                ),
            },
        );
        assert!(
            state
                .notice
                .as_deref()
                .unwrap()
                .starts_with("Added 3 tracks (not added: Song 9")
        );

        let effects = update(
            &mut state,
            Msg::Response {
                tag: Tag::Add { play: true },
                result: added(0, vec![]),
            },
        );
        assert_eq!(state.notice.as_deref(), Some("There was nothing to add"));
        assert!(effects.commands.is_empty(), "nothing to play");
    }

    #[test]
    fn a_refused_add_becomes_an_error_and_a_notice_is_read_once() {
        let mut state = State::default();
        update(&mut state, connected_msg(&[]));
        update(
            &mut state,
            Msg::Response {
                tag: Tag::Add { play: false },
                result: Err("TIDAL has no such item".into()),
            },
        );
        assert_eq!(state.last_error.as_deref(), Some("TIDAL has no such item"));

        state.notice = Some("Added 2 tracks".into());
        let effects = ch(&mut state, 'x');
        assert!(state.notice.is_none(), "the next key takes it away");
        assert!(effects.redraw, "and the screen shows that");
    }

    fn tracks_payload(from: u64, count: u64, total: u64) -> Payload {
        Payload::SearchResults {
            query: "korn".into(),
            tracks: page_of((from..from + count).map(track_row).collect(), total, from),
            albums: None,
            artists: None,
            playlists: None,
        }
    }

    fn more_request(effects: Effects) -> (Tag, Request) {
        search_request(effects)
    }

    #[test]
    fn coming_near_the_end_of_a_list_that_has_more_asks_for_the_next_page_once() {
        let mut state = with_results((0..50).map(track_row).collect(), 123);
        // Far from the end: nothing to ask.
        for _ in 0..30 {
            assert!(ch(&mut state, 'j').commands.is_empty());
        }
        // Within ten of the end of the fifty loaded.
        let mut asked = None;
        for _ in 0..12 {
            let effects = ch(&mut state, 'j');
            if !effects.commands.is_empty() {
                assert!(asked.is_none(), "asked twice");
                asked = Some(more_request(effects));
            }
        }
        let (tag, request) = asked.expect("the next page was asked for");
        assert!(matches!(
            tag,
            Tag::SearchMore {
                tab: Tab::Tracks,
                ..
            }
        ));
        assert_eq!(
            request,
            Request::Search {
                query: "korn".into(),
                kinds: vec![phonia_ipc::CatalogKind::Tracks],
                offset: 50,
                limit: Some(50)
            }
        );
        assert!(state.search.tracks.loading);
    }

    #[test]
    fn a_page_that_comes_is_added_to_the_list_and_the_next_is_asked_for_in_its_turn() {
        let mut state = with_results((0..50).map(track_row).collect(), 123);
        let (tag, _) = more_request(ch(&mut state, 'G'));
        update(
            &mut state,
            Msg::Response {
                tag,
                result: Ok(tracks_payload(50, 50, 123)),
            },
        );
        assert_eq!(state.search.tracks.items.len(), 100);
        assert!(!state.search.tracks.loading);
        assert_eq!(state.search.tracks.items[50].id, "50");
        assert_eq!(state.search.tracks.total, 123);

        let (_, request) = more_request(ch(&mut state, 'G'));
        assert!(matches!(request, Request::Search { offset: 100, .. }));
    }

    #[test]
    fn nothing_more_is_asked_once_everything_is_loaded() {
        let mut state = with_results((0..5).map(track_row).collect(), 5);
        ch(&mut state, 'G');
        assert!(ch(&mut state, 'k').commands.is_empty());
        assert!(!state.search.tracks.loading);
    }

    #[test]
    fn a_late_page_of_an_old_search_is_dropped() {
        let mut state = with_results((0..50).map(track_row).collect(), 123);
        let (old, _) = more_request(ch(&mut state, 'G'));
        // A new search starts before the page comes.
        ch(&mut state, '/');
        typed(&mut state, "!");
        press(&mut state, KeyCode::Enter);
        let effects = update(
            &mut state,
            Msg::Response {
                tag: old,
                result: Ok(tracks_payload(50, 50, 123)),
            },
        );
        assert_eq!(effects, Effects::default());
        assert!(state.search.tracks.items.is_empty());
    }

    #[test]
    fn a_page_that_fails_can_be_asked_for_again_and_says_why() {
        let mut state = with_results((0..50).map(track_row).collect(), 123);
        let (tag, _) = more_request(ch(&mut state, 'G'));
        update(
            &mut state,
            Msg::Response {
                tag,
                result: Err("TIDAL says there were too many requests".into()),
            },
        );
        assert!(!state.search.tracks.loading);
        assert!(
            state
                .last_error
                .as_deref()
                .unwrap()
                .contains("could not load more")
        );
        assert!(
            !ch(&mut state, 'j').commands.is_empty(),
            "it can be asked for again"
        );
    }

    #[test]
    fn an_empty_page_ends_the_list_even_if_the_total_said_more() {
        let mut state = with_results((0..50).map(track_row).collect(), 123);
        let (tag, _) = more_request(ch(&mut state, 'G'));
        update(
            &mut state,
            Msg::Response {
                tag,
                result: Ok(tracks_payload(50, 0, 123)),
            },
        );
        assert_eq!(state.search.tracks.total, 50);
        assert!(
            ch(&mut state, 'j').commands.is_empty(),
            "no asking for ever"
        );
    }

    // --- Opening an album or a playlist, and acting inside it -------------------------------

    fn open_album(state: &mut State) -> u64 {
        // From the search results, "Issues" is the only album: open it.
        let (tag, _) = tagged(press(state, KeyCode::Enter));
        let Tag::View { serial } = tag else {
            panic!("not a view tag")
        };
        serial
    }

    /// Three tracks of "Issues", the second not streamable, opened and loaded.
    fn in_an_open_album(streamable_second: bool) -> (State, u64) {
        let mut state = with_results(vec![track_row(11)], 1);
        ch(&mut state, ']'); // Albums
        let serial = open_album(&mut state);
        let mut second = track_row(2);
        second.streamable = streamable_second;
        second.title = "Trash".into();
        let mut tracks = vec![track_row(1), second, track_row(3)];
        tracks[0].title = "Dead".into();
        tracks[2].title = "4U".into();
        for (index, track) in tracks.iter_mut().enumerate() {
            track.track_number = Some(index as u32 + 1);
        }
        update(
            &mut state,
            Msg::Response {
                tag: Tag::View { serial },
                result: Ok(Payload::Tracks {
                    from: phonia_ipc::CatalogRef::Album {
                        id: "33723912".into(),
                    },
                    page: page_of(tracks, 3, 0).unwrap(),
                }),
            },
        );
        (state, serial)
    }

    #[test]
    fn enter_on_an_album_opens_it_with_its_header_known_at_once() {
        use crate::browse::{Header, View};
        let mut state = with_results(vec![track_row(11)], 1);
        ch(&mut state, ']');
        let serial = open_album(&mut state);
        assert_eq!(serial, 0);
        let Some(View::TrackList(view)) = state.search_views.top() else {
            panic!("no view open")
        };
        assert_eq!(view.title(), "Issues");
        assert!(matches!(view.header(), Header::Album(_)));
        assert_eq!(view.phase, crate::browse::Phase::Loading);
    }

    #[test]
    fn the_tracks_of_the_album_fill_the_view_once_they_come() {
        let (state, _) = in_an_open_album(true);
        let Some(crate::browse::View::TrackList(view)) = state.search_views.top() else {
            panic!("no view")
        };
        assert_eq!(view.phase, crate::browse::Phase::Done);
        assert_eq!(view.tracks.items.len(), 3);
        assert_eq!(view.tracks.items[0].title, "Dead");
    }

    #[test]
    fn enter_on_a_track_in_the_album_queues_the_whole_album_at_the_end_and_plays_the_right_one() {
        let (mut state, _) = in_an_open_album(false); // the 2nd track ("Trash") cannot be streamed
        ch(&mut state, 'j');
        ch(&mut state, 'j'); // the cursor is on the 3rd loaded track ("4U")
        let (tag, request) = tagged(press(&mut state, KeyCode::Enter));
        assert_eq!(
            request,
            Request::QueueAddFrom {
                from: phonia_ipc::CatalogRef::Album {
                    id: "33723912".into()
                },
                at: phonia_ipc::AddAt::End
            }
        );
        // Of the two tracks before this one, only the 1st ("Dead") could stream: play_at is 1,
        // not 2, since the unstreamable one never reaches the queue.
        assert_eq!(tag, Tag::AddFrom { play_at: Some(1) });

        let added = Payload::Added {
            ids: vec![phonia_ipc::ItemId(10), phonia_ipc::ItemId(11)],
            rejected: vec![],
            unresolved: vec![],
        };
        let effects = update(
            &mut state,
            Msg::Response {
                tag,
                result: Ok(added),
            },
        );
        assert_eq!(
            effects.commands,
            vec![Cmd::Send(Request::Play {
                item: Some(phonia_ipc::ItemId(11))
            })],
            "the id at position 1 (0-based), not position 2"
        );
    }

    #[test]
    fn enter_on_a_track_that_cannot_be_streamed_is_refused() {
        let (mut state, _) = in_an_open_album(false);
        ch(&mut state, 'j'); // the unstreamable "Trash"
        let effects = press(&mut state, KeyCode::Enter);
        assert!(effects.commands.is_empty());
        assert!(state.last_error.as_deref().unwrap().contains("Trash"));
    }

    #[test]
    fn ga_opens_the_artist_of_a_track_inside_an_open_album() {
        let (mut state, _) = in_an_open_album(true);
        ch(&mut state, 'j');
        ch(&mut state, 'g');
        let (tag, request) = tagged(ch(&mut state, 'a'));
        assert!(matches!(tag, Tag::View { .. }));
        assert!(matches!(request, Request::Artist { ref id, .. } if id == "77"));
        assert!(matches!(
            state.search_views.top(),
            Some(browse::View::Artist(_))
        ));
    }

    #[test]
    fn far_on_a_track_inside_its_own_open_album_still_favorites_that_album() {
        // Unlike `gr`, there is no same-album filter: favoriting the album you're browsing is a
        // real, distinct action, not a no-op (#196).
        let mut state = with_results(vec![track_row(11)], 1);
        ch(&mut state, ']'); // Albums
        let serial = open_album(&mut state);
        let track = on_album(track_row(1), "33723912");
        update(
            &mut state,
            Msg::Response {
                tag: Tag::View { serial },
                result: Ok(Payload::Tracks {
                    from: phonia_ipc::CatalogRef::Album {
                        id: "33723912".into(),
                    },
                    page: page_of(vec![track], 1, 0).unwrap(),
                }),
            },
        );
        ch(&mut state, 'f');
        ch(&mut state, 'a');
        let (tag, request) = tagged(ch(&mut state, 'r'));
        assert_eq!(tag, Tag::Favorite { favorite: true });
        assert_eq!(
            request,
            Request::SetFavorite {
                kind: phonia_ipc::CatalogKind::Albums,
                id: "33723912".into(),
                favorite: true,
            }
        );
    }

    #[test]
    fn ga_opens_the_artist_of_a_track_tidal_will_not_stream_here() {
        // Browsing away from a track is not playing it: an unavailable track still has an artist.
        let (mut state, _) = in_an_open_album(false);
        ch(&mut state, 'j'); // "Trash", the unstreamable one
        ch(&mut state, 'g');
        let (tag, request) = tagged(ch(&mut state, 'a'));
        assert!(matches!(tag, Tag::View { .. }));
        assert!(matches!(request, Request::Artist { ref id, .. } if id == "77"));
        assert_eq!(state.last_error, None);
    }

    #[test]
    fn o_opens_the_radio_of_a_track_inside_an_open_album() {
        let (mut state, _) = in_an_open_album(true);
        ch(&mut state, 'j');
        ch(&mut state, 'j'); // "4U", the 3rd track
        let (tag, request) = tagged(ch(&mut state, 'o'));
        assert!(matches!(tag, Tag::View { .. }));
        assert_eq!(
            request,
            Request::Tracks {
                from: phonia_ipc::CatalogRef::TrackRadio { id: "3".into() },
                offset: 0,
                limit: Some(crate::search::PAGE_SIZE),
            }
        );
        // Pushed onto the SAME stack, on top of the album that is still open underneath.
        let Some(browse::View::TrackList(view)) = state.search_views.top() else {
            panic!("no view")
        };
        assert_eq!(view.header().title(), "Radio: 4U");
    }

    #[test]
    fn a_and_capital_a_add_just_the_track_under_the_cursor() {
        let (mut state, _) = in_an_open_album(true);
        ch(&mut state, 'j');
        let (tag, request) = tagged(ch(&mut state, 'a'));
        assert_eq!(tag, Tag::Add { play: false });
        assert_eq!(
            request,
            Request::QueueAdd {
                tracks: vec![phonia_ipc::NewTrack {
                    source: "tidal:2".into()
                }],
                at: phonia_ipc::AddAt::End
            }
        );
        let (_, request) = tagged(ch(&mut state, 'A'));
        assert!(matches!(
            request,
            Request::QueueAdd {
                at: phonia_ipc::AddAt::Next,
                ..
            }
        ));
    }

    #[test]
    fn v_then_a_adds_every_marked_track_of_an_open_album() {
        let (mut state, _) = in_an_open_album(true);
        ch(&mut state, 'j'); // "Trash"
        ch(&mut state, 'V');
        ch(&mut state, 'j'); // marks "Trash" and "4U"
        let (tag, request) = tagged(ch(&mut state, 'a'));
        assert_eq!(tag, Tag::Add { play: false });
        assert_eq!(
            request,
            Request::QueueAdd {
                tracks: vec![
                    phonia_ipc::NewTrack {
                        source: "tidal:2".into()
                    },
                    phonia_ipc::NewTrack {
                        source: "tidal:3".into()
                    },
                ],
                at: phonia_ipc::AddAt::End
            }
        );
        let Some(crate::browse::View::TrackList(view)) = state.search_views.top() else {
            panic!("no view")
        };
        assert!(
            !view.tracks.cursor.visual(),
            "visual mode ends once the block is added"
        );
    }

    #[test]
    fn escape_leaves_the_albums_block_without_adding_anything() {
        let (mut state, _) = in_an_open_album(true);
        ch(&mut state, 'V');
        ch(&mut state, 'j');
        press(&mut state, KeyCode::Esc);
        let (_, request) = tagged(ch(&mut state, 'a'));
        assert_eq!(
            request,
            Request::QueueAdd {
                tracks: vec![phonia_ipc::NewTrack {
                    source: "tidal:2".into()
                }],
                at: phonia_ipc::AddAt::End
            },
            "only the row under the cursor (where it was left), not the block that was cancelled"
        );
    }

    #[test]
    fn h_backspace_and_starting_a_new_search_all_close_the_album() {
        let (mut state, _) = in_an_open_album(true);
        assert!(!state.search_views.is_empty());
        ch(&mut state, 'h');
        assert!(state.search_views.is_empty(), "h closes it");
        assert_eq!(
            state.focus,
            Focus::Main,
            "and stays on the results, not the sidebar"
        );

        let (mut state, _) = in_an_open_album(true);
        press(&mut state, KeyCode::Backspace);
        assert!(state.search_views.is_empty());

        let (mut state, _) = in_an_open_album(true);
        ch(&mut state, '/');
        assert!(
            state.search_views.is_empty(),
            "starting a new search leaves the album open no more"
        );
    }

    #[test]
    fn h_on_the_results_themselves_still_moves_to_the_sidebar() {
        let mut state = with_results(vec![track_row(11)], 1);
        ch(&mut state, 'h');
        assert_eq!(state.focus, Focus::Sidebar);
    }

    #[test]
    fn moving_and_the_brackets_act_on_the_album_not_on_the_search_tabs() {
        let (mut state, _) = in_an_open_album(true);
        let tab_before = state.search.tab;
        assert_eq!(
            ch(&mut state, ']'),
            Effects::default(),
            "no tab switch while browsing"
        );
        assert_eq!(state.search.tab, tab_before);
        let effects = ch(&mut state, 'G');
        let Some(crate::browse::View::TrackList(view)) = state.search_views.top() else {
            panic!("no view")
        };
        assert_eq!(view.tracks.cursor.selected(), 2);
        assert!(
            effects.redraw,
            "moving within an opened view must repaint it, not just move its cursor unseen"
        );
    }

    #[test]
    fn a_long_album_loads_more_tracks_as_the_cursor_nears_the_end() {
        let mut state = with_results(vec![track_row(11)], 1);
        ch(&mut state, ']');
        let serial = open_album(&mut state);
        let tracks: Vec<_> = (0..50).map(track_row).collect();
        update(
            &mut state,
            Msg::Response {
                tag: Tag::View { serial },
                result: Ok(Payload::Tracks {
                    from: phonia_ipc::CatalogRef::Album {
                        id: "33723912".into(),
                    },
                    page: page_of(tracks, 120, 0).unwrap(),
                }),
            },
        );
        let (more_tag, request) = tagged(ch(&mut state, 'G'));
        assert_eq!(more_tag, Tag::View { serial });
        assert_eq!(
            request,
            Request::Tracks {
                from: phonia_ipc::CatalogRef::Album {
                    id: "33723912".into()
                },
                offset: 50,
                limit: Some(crate::search::PAGE_SIZE)
            }
        );
        let more: Vec<_> = (50..100).map(track_row).collect();
        update(
            &mut state,
            Msg::Response {
                tag: more_tag,
                result: Ok(Payload::Tracks {
                    from: phonia_ipc::CatalogRef::Album {
                        id: "33723912".into(),
                    },
                    page: page_of(more, 120, 50).unwrap(),
                }),
            },
        );
        let Some(crate::browse::View::TrackList(view)) = state.search_views.top() else {
            panic!("no view")
        };
        assert_eq!(view.tracks.items.len(), 100);
    }

    #[test]
    fn losing_the_connection_fails_an_album_still_loading() {
        let mut state = with_results(vec![track_row(11)], 1);
        ch(&mut state, ']');
        open_album(&mut state);
        disconnected(&mut state, Duration::from_secs(1));
        let Some(crate::browse::View::TrackList(view)) = state.search_views.top() else {
            panic!("no view")
        };
        assert!(matches!(view.phase, crate::browse::Phase::Failed(_)));
    }

    #[test]
    fn a_response_to_a_view_that_was_already_closed_is_dropped() {
        let (mut state, serial) = in_an_open_album(true);
        ch(&mut state, 'h');
        let effects = update(
            &mut state,
            Msg::Response {
                tag: Tag::View { serial },
                result: Ok(Payload::Tracks {
                    from: phonia_ipc::CatalogRef::Album {
                        id: "33723912".into(),
                    },
                    page: page_of(vec![track_row(9)], 1, 0).unwrap(),
                }),
            },
        );
        assert_eq!(effects, Effects::default());
        assert!(state.search_views.is_empty());
    }

    // --- Opening an artist, and acting inside it ---------------------------------------------

    fn open_artist(state: &mut State) -> u64 {
        ch(state, ']');
        ch(state, ']'); // the Artists tab: "Korn" is the only result
        let (tag, request) = tagged(press(state, KeyCode::Enter));
        let Tag::View { serial } = tag else {
            panic!("not a view tag")
        };
        assert_eq!(
            request,
            Request::Artist {
                id: "780".into(),
                limit: None
            }
        );
        serial
    }

    /// Korn's page, loaded: three top tracks (the second not streamable), two albums, one single.
    fn in_an_open_artist() -> (State, u64) {
        let mut state = with_results(vec![track_row(11)], 1);
        let serial = open_artist(&mut state);
        let mut top = vec![track_row(1), track_row(2), track_row(3)];
        top[0].title = "Freak On a Leash".into();
        top[1].title = "Blind".into();
        top[1].streamable = false;
        top[2].title = "Coming Undone".into();
        let album = |id: &str, title: &str| phonia_ipc::AlbumSummary {
            id: id.into(),
            title: title.into(),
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
        };
        update(
            &mut state,
            Msg::Response {
                tag: Tag::View { serial },
                result: Ok(Payload::Artist {
                    artist: phonia_ipc::ArtistSummary {
                        id: "780".into(),
                        name: "Korn".into(),
                        picture: None,
                    },
                    bio: Some("A nu metal band.".into()),
                    top_tracks: page_of(top, 300, 0).unwrap(),
                    albums: page_of(
                        vec![album("9", "Issues"), album("10", "Untouchables")],
                        35,
                        0,
                    )
                    .unwrap(),
                    singles: page_of(vec![album("11", "Freak")], 30, 0).unwrap(),
                    similar: page_of(
                        vec![phonia_ipc::ArtistSummary {
                            id: "3642161".into(),
                            name: "Caifanes".into(),
                            picture: None,
                        }],
                        1,
                        0,
                    ),
                }),
            },
        );
        (state, serial)
    }

    #[test]
    fn enter_on_an_artist_opens_its_page_with_the_name_known_at_once() {
        let mut state = with_results(vec![track_row(11)], 1);
        let serial = open_artist(&mut state);
        assert_eq!(serial, 0);
        let Some(browse::View::Artist(view)) = state.search_views.top() else {
            panic!("no artist view")
        };
        assert_eq!(view.title(), "Korn");
        assert_eq!(view.phase, browse::Phase::Loading);
    }

    #[test]
    fn the_answer_fills_the_bio_and_the_four_lists() {
        let (state, _) = in_an_open_artist();
        let Some(browse::View::Artist(view)) = state.search_views.top() else {
            panic!("no artist view")
        };
        assert_eq!(view.phase, browse::Phase::Done);
        assert_eq!(view.bio.as_deref(), Some("A nu metal band."));
        assert_eq!(view.top_tracks.items.len(), 3);
        assert_eq!(view.albums.items.len(), 2);
        assert_eq!(view.singles.items[0].title, "Freak");
        assert_eq!(view.similar.items[0].name, "Caifanes");
        assert!(!view.similar_failed);
    }

    #[test]
    fn an_artist_with_no_bio_still_loads() {
        let mut state = with_results(vec![track_row(11)], 1);
        let serial = open_artist(&mut state);
        update(
            &mut state,
            Msg::Response {
                tag: Tag::View { serial },
                result: Ok(Payload::Artist {
                    artist: phonia_ipc::ArtistSummary {
                        id: "780".into(),
                        name: "Korn".into(),
                        picture: None,
                    },
                    bio: None,
                    top_tracks: page_of(vec![], 0, 0).unwrap(),
                    albums: page_of(vec![], 0, 0).unwrap(),
                    singles: page_of(vec![], 0, 0).unwrap(),
                    similar: None,
                }),
            },
        );
        let Some(browse::View::Artist(view)) = state.search_views.top() else {
            panic!("no artist view")
        };
        assert_eq!(view.phase, browse::Phase::Done);
        assert_eq!(view.bio, None);
        assert!(view.similar_failed);
    }

    #[test]
    fn the_brackets_switch_the_artists_own_tabs_while_its_page_is_open() {
        let (mut state, _) = in_an_open_artist();
        let Some(browse::View::Artist(view)) = state.search_views.top() else {
            panic!("no artist view")
        };
        assert_eq!(view.tab, browse::ArtistTab::TopTracks);
        assert!(ch(&mut state, ']').redraw);
        let Some(browse::View::Artist(view)) = state.search_views.top() else {
            panic!("no artist view")
        };
        assert_eq!(view.tab, browse::ArtistTab::Albums);
        ch(&mut state, ']');
        let Some(browse::View::Artist(view)) = state.search_views.top() else {
            panic!("no artist view")
        };
        assert_eq!(view.tab, browse::ArtistTab::Singles);
        assert!(ch(&mut state, ']').redraw);
        let Some(browse::View::Artist(view)) = state.search_views.top() else {
            panic!("no artist view")
        };
        assert_eq!(view.tab, browse::ArtistTab::Similar);
        assert!(!ch(&mut state, ']').redraw, "stops at the last");
        ch(&mut state, '[');
        let Some(browse::View::Artist(view)) = state.search_views.top() else {
            panic!("no artist view")
        };
        assert_eq!(view.tab, browse::ArtistTab::Singles);
        ch(&mut state, '[');
        let Some(browse::View::Artist(view)) = state.search_views.top() else {
            panic!("no artist view")
        };
        assert_eq!(view.tab, browse::ArtistTab::Albums);
        // The search's own tabs, underneath, do not move while the artist's page is open:
        // `open_artist` itself pressed `]` twice to reach the Artists tab before opening one, so
        // that is where the search is left, and stepping back here only moves it one more.
        assert_eq!(state.search.tab, crate::search::Tab::Artists);
        ch(&mut state, 'h');
        ch(&mut state, '[');
        assert_eq!(state.search.tab, crate::search::Tab::Albums);
    }

    #[test]
    fn enter_on_a_top_track_queues_the_whole_top_tracks_list_at_the_end_and_plays_the_right_one() {
        let (mut state, _) = in_an_open_artist();
        ch(&mut state, 'j'); // "Blind", not streamable
        ch(&mut state, 'j'); // "Coming Undone"
        let (tag, request) = tagged(press(&mut state, KeyCode::Enter));
        assert_eq!(
            request,
            Request::QueueAddFrom {
                from: phonia_ipc::CatalogRef::ArtistTopTracks { id: "780".into() },
                at: phonia_ipc::AddAt::End
            }
        );
        // "Blind" (not streamable) never reaches the queue, so "Coming Undone" is at position 1.
        assert_eq!(tag, Tag::AddFrom { play_at: Some(1) });
    }

    #[test]
    fn a_and_capital_a_add_just_the_top_track_under_the_cursor() {
        let (mut state, _) = in_an_open_artist();
        let (tag, request) = tagged(ch(&mut state, 'a'));
        assert_eq!(tag, Tag::Add { play: false });
        assert_eq!(
            request,
            Request::QueueAdd {
                tracks: vec![phonia_ipc::NewTrack {
                    source: "tidal:1".into()
                }],
                at: phonia_ipc::AddAt::End
            }
        );
    }

    #[test]
    fn v_then_a_adds_every_marked_top_track_skipping_the_one_that_cannot_stream() {
        let (mut state, _) = in_an_open_artist();
        ch(&mut state, 'V');
        ch(&mut state, 'j');
        ch(&mut state, 'j'); // marks all three top tracks; "Blind" cannot be streamed
        let (tag, request) = tagged(ch(&mut state, 'a'));
        assert_eq!(tag, Tag::Add { play: false });
        assert_eq!(
            request,
            Request::QueueAdd {
                tracks: vec![
                    phonia_ipc::NewTrack {
                        source: "tidal:1".into()
                    },
                    phonia_ipc::NewTrack {
                        source: "tidal:3".into()
                    },
                ],
                at: phonia_ipc::AddAt::End
            }
        );
    }

    #[test]
    fn v_does_nothing_on_the_artists_albums_tab() {
        let (mut state, _) = in_an_open_artist();
        ch(&mut state, ']'); // Albums: not a track list
        assert_eq!(ch(&mut state, 'V'), Effects::default());
    }

    #[test]
    fn enter_on_an_album_from_the_artists_page_opens_it_and_a_adds_it_whole() {
        let (mut state, _) = in_an_open_artist();
        ch(&mut state, ']'); // Albums
        let (tag, request) = tagged(press(&mut state, KeyCode::Enter));
        let Tag::View { serial: opened } = tag else {
            panic!("not a view tag")
        };
        assert_eq!(
            request,
            Request::Tracks {
                from: phonia_ipc::CatalogRef::Album { id: "9".into() },
                offset: 0,
                limit: Some(crate::search::PAGE_SIZE)
            }
        );
        let Some(browse::View::TrackList(view)) = state.search_views.top() else {
            panic!("not a track list")
        };
        assert_eq!(view.title(), "Issues");
        // The breadcrumb has both: the artist stayed on the stack underneath.
        assert_eq!(state.search_views.titles(), ["Korn", "Issues"]);
        assert_ne!(opened, 0, "a new view, not the artist's own");
        // Back to the artist's page.
        ch(&mut state, 'h');
        assert_eq!(state.search_views.titles(), ["Korn"]);

        ch(&mut state, ']'); // Albums -> Singles
        let (_, request) = tagged(ch(&mut state, 'a'));
        assert_eq!(
            request,
            Request::QueueAddFrom {
                from: phonia_ipc::CatalogRef::Album { id: "11".into() },
                at: phonia_ipc::AddAt::End
            }
        );
    }

    #[test]
    fn each_of_the_three_tabs_loads_more_of_its_own_list() {
        // `G` itself lands the cursor within ten rows of a three-item list's end, so it is `G`,
        // not a `j` after it, that asks for the next page.
        let (mut state, serial) = in_an_open_artist();
        let (tag, request) = tagged(ch(&mut state, 'G'));
        assert_eq!(tag, Tag::View { serial });
        assert_eq!(
            request,
            Request::Tracks {
                from: phonia_ipc::CatalogRef::ArtistTopTracks { id: "780".into() },
                offset: 3,
                limit: Some(crate::search::PAGE_SIZE)
            }
        );

        ch(&mut state, ']'); // Albums
        let (_, request) = tagged(ch(&mut state, 'G'));
        assert_eq!(
            request,
            Request::Albums {
                from: phonia_ipc::AlbumListRef::ArtistAlbums { id: "780".into() },
                offset: 2,
                limit: Some(crate::search::PAGE_SIZE)
            }
        );

        ch(&mut state, ']'); // Singles
        let (_, request) = tagged(ch(&mut state, 'G'));
        assert_eq!(
            request,
            Request::Albums {
                from: phonia_ipc::AlbumListRef::ArtistSingles { id: "780".into() },
                offset: 1,
                limit: Some(crate::search::PAGE_SIZE)
            }
        );
    }

    #[test]
    fn a_page_that_comes_is_added_to_the_right_list() {
        let (mut state, serial) = in_an_open_artist();
        ch(&mut state, ']'); // Albums
        let (tag, _) = tagged(ch(&mut state, 'G'));
        update(
            &mut state,
            Msg::Response {
                tag,
                result: Ok(Payload::Albums {
                    from: phonia_ipc::AlbumListRef::ArtistAlbums { id: "780".into() },
                    page: page_of(
                        vec![phonia_ipc::AlbumSummary {
                            id: "12".into(),
                            title: "Follow the Leader".into(),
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
                        35,
                        2,
                    )
                    .unwrap(),
                }),
            },
        );
        let Some(browse::View::Artist(view)) = state.search_views.top() else {
            panic!("no artist view")
        };
        assert_eq!(view.albums.items.len(), 3);
        assert_eq!(
            tag,
            Tag::View { serial },
            "the same tag opened and paged the page"
        );
    }

    #[test]
    fn losing_the_connection_fails_an_artist_page_still_loading() {
        let mut state = with_results(vec![track_row(11)], 1);
        open_artist(&mut state);
        disconnected(&mut state, Duration::from_secs(1));
        let Some(browse::View::Artist(view)) = state.search_views.top() else {
            panic!("no artist view")
        };
        assert!(matches!(view.phase, browse::Phase::Failed(_)));
    }

    // --- The library ---------------------------------------------------------------------------

    fn library_track(id: &str, title: &str) -> phonia_ipc::TrackSummary {
        let mut track = track_row(0);
        track.id = id.into();
        track.title = title.into();
        track
    }

    fn library_album(id: &str, title: &str) -> phonia_ipc::AlbumSummary {
        phonia_ipc::AlbumSummary {
            id: id.into(),
            title: title.into(),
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
        }
    }

    fn library_playlist(id: &str, title: &str) -> phonia_ipc::PlaylistSummary {
        phonia_ipc::PlaylistSummary {
            id: id.into(),
            title: title.into(),
            creator: None,
            description: None,
            track_count: None,
            duration_ms: None,
            cover: None,
        }
    }

    fn library_folder(id: &str, name: &str, item_count: u32) -> phonia_ipc::FolderEntry {
        phonia_ipc::FolderEntry::Folder {
            id: id.into(),
            name: name.into(),
            item_count,
        }
    }

    fn library_artist(id: &str, name: &str) -> phonia_ipc::ArtistSummary {
        phonia_ipc::ArtistSummary {
            id: id.into(),
            name: name.into(),
            picture: None,
        }
    }

    fn played_track(source: &str, title: &str) -> phonia_ipc::PlayedTrack {
        phonia_ipc::PlayedTrack {
            source: source.into(),
            title: Some(title.into()),
            artist: None,
            duration_ms: None,
            cover: None,
            played_at_ms: 1_000,
            artist_id: None,
            album_id: None,
            album: None,
        }
    }

    /// Connected with the `recently_played` and `catalog` capabilities, left on Home with the
    /// log already loaded: a TIDAL track ("tidal:1", "First") then a local file
    /// ("file:/home/x/b.flac", "Second"), most recent first. Selectable rows: Continue (0), the
    /// two played rows (1, 2) -- no "See all". The focus is on the main panel. `catalog` is only
    /// there for `o`'s own test (opening a track's radio needs it); recently played itself does
    /// not.
    fn with_recently_played() -> State {
        let mut state = State::default();
        update(&mut state, connected_msg(&["recently_played", "catalog"]));
        update(
            &mut state,
            Msg::Response {
                tag: Tag::RecentlyPlayed,
                result: Ok(Payload::RecentlyPlayed {
                    items: vec![
                        played_track("tidal:1", "First"),
                        phonia_ipc::PlayedTrack {
                            source: "file:/home/x/b.flac".into(),
                            title: Some("Second".into()),
                            artist: None,
                            duration_ms: None,
                            cover: None,
                            played_at_ms: 500,
                            artist_id: None,
                            album_id: None,
                            album: None,
                        },
                    ],
                }),
            },
        );
        ch(&mut state, 'l');
        state
    }

    #[test]
    fn enter_on_a_recently_played_row_plays_it() {
        let mut state = with_recently_played();
        ch(&mut state, 'j'); // the first played row
        let (tag, request) = tagged(press(&mut state, KeyCode::Enter));
        assert_eq!(tag, Tag::Add { play: true });
        assert_eq!(
            request,
            Request::QueueAdd {
                tracks: vec![phonia_ipc::NewTrack {
                    source: "tidal:1".into()
                }],
                at: phonia_ipc::AddAt::Next,
            }
        );
    }

    #[test]
    fn a_on_a_recently_played_row_adds_it_without_playing() {
        let mut state = with_recently_played();
        ch(&mut state, 'j');
        let (tag, request) = tagged(ch(&mut state, 'a'));
        assert_eq!(tag, Tag::Add { play: false });
        assert_eq!(
            request,
            Request::QueueAdd {
                tracks: vec![phonia_ipc::NewTrack {
                    source: "tidal:1".into()
                }],
                at: phonia_ipc::AddAt::End,
            }
        );
    }

    #[test]
    fn o_opens_a_tidal_played_rows_radio_but_not_a_local_files() {
        let mut state = with_recently_played();
        ch(&mut state, 'j'); // "tidal:1"
        let (tag, request) = tagged(ch(&mut state, 'o'));
        assert!(matches!(tag, Tag::View { .. }));
        assert_eq!(
            request,
            Request::Tracks {
                from: phonia_ipc::CatalogRef::TrackRadio { id: "1".into() },
                offset: 0,
                limit: Some(crate::search::PAGE_SIZE),
            }
        );

        ch(&mut state, 'j'); // "file:/home/x/b.flac"
        assert!(
            ch(&mut state, 'o').commands.is_empty(),
            "a local file has no radio"
        );
    }

    #[test]
    fn fas_on_a_recently_played_row_adds_it_but_not_a_local_files() {
        let mut state = with_recently_played();
        ch(&mut state, 'j'); // "tidal:1"
        ch(&mut state, 'f');
        ch(&mut state, 'a');
        let (tag, request) = tagged(ch(&mut state, 's'));
        assert_eq!(tag, Tag::Favorite { favorite: true });
        assert_eq!(
            request,
            Request::SetFavorite {
                kind: phonia_ipc::CatalogKind::Tracks,
                id: "1".into(),
                favorite: true,
            }
        );

        ch(&mut state, 'j'); // "file:/home/x/b.flac"
        ch(&mut state, 'f');
        ch(&mut state, 'a');
        assert!(
            ch(&mut state, 's').commands.is_empty(),
            "a local file has no track id to favorite"
        );
    }

    fn played_row_with_ids() -> State {
        let mut state = State::default();
        // `catalog` is needed too: opening the artist/album page is gated on it, same as `ga`/`gr`
        // anywhere else (`require_browsable`).
        update(&mut state, connected_msg(&["recently_played", "catalog"]));
        update(
            &mut state,
            Msg::Response {
                tag: Tag::RecentlyPlayed,
                result: Ok(Payload::RecentlyPlayed {
                    items: vec![phonia_ipc::PlayedTrack {
                        source: "tidal:1".into(),
                        title: Some("Here to Stay".into()),
                        artist: Some("Korn".into()),
                        duration_ms: None,
                        cover: None,
                        played_at_ms: 1_000,
                        artist_id: Some("780".into()),
                        album_id: Some("223382003".into()),
                        album: None,
                    }],
                }),
            },
        );
        ch(&mut state, 'l'); // Home
        ch(&mut state, 'j'); // the played row
        state
    }

    #[test]
    fn ga_on_a_recently_played_row_opens_its_artist_when_a_new_enough_daemon_sent_the_id() {
        let mut state = played_row_with_ids();
        ch(&mut state, 'g');
        let (tag, request) = tagged(ch(&mut state, 'a'));
        assert!(matches!(tag, Tag::View { .. }));
        assert!(matches!(request, Request::Artist { ref id, .. } if id == "780"));
    }

    #[test]
    fn gr_on_a_recently_played_row_opens_its_album_when_a_new_enough_daemon_sent_the_id() {
        let mut state = played_row_with_ids();
        ch(&mut state, 'g');
        let (tag, request) = tagged(ch(&mut state, 'r'));
        assert!(matches!(tag, Tag::View { .. }));
        assert!(matches!(request, Request::Album { ref id, .. } if id == "223382003"));
    }

    #[test]
    fn ga_and_gr_on_a_recently_played_row_do_nothing_without_an_older_daemons_ids() {
        let mut state = with_recently_played();
        ch(&mut state, 'j'); // "tidal:1", played by a daemon that sent no ids
        ch(&mut state, 'g');
        assert!(ch(&mut state, 'a').commands.is_empty());
        ch(&mut state, 'g');
        assert!(ch(&mut state, 'r').commands.is_empty());
    }

    #[test]
    fn far_and_faa_on_a_recently_played_row_use_its_album_and_artist_ids() {
        let mut state = played_row_with_ids();
        ch(&mut state, 'f');
        ch(&mut state, 'a');
        let (tag, request) = tagged(ch(&mut state, 'r'));
        assert_eq!(tag, Tag::Favorite { favorite: true });
        assert_eq!(
            request,
            Request::SetFavorite {
                kind: phonia_ipc::CatalogKind::Albums,
                id: "223382003".into(),
                favorite: true,
            }
        );

        ch(&mut state, 'f');
        ch(&mut state, 'a');
        let (tag, request) = tagged(ch(&mut state, 'a'));
        assert_eq!(tag, Tag::Favorite { favorite: true });
        assert_eq!(
            request,
            Request::SetFavorite {
                kind: phonia_ipc::CatalogKind::Artists,
                id: "780".into(),
                favorite: true,
            }
        );
    }

    #[test]
    fn fdr_and_fda_on_a_recently_played_row_remove_its_album_and_artist() {
        let mut state = played_row_with_ids();
        ch(&mut state, 'f');
        ch(&mut state, 'd');
        let (tag, request) = tagged(ch(&mut state, 'r'));
        assert_eq!(tag, Tag::Favorite { favorite: false });
        assert_eq!(
            request,
            Request::SetFavorite {
                kind: phonia_ipc::CatalogKind::Albums,
                id: "223382003".into(),
                favorite: false,
            }
        );

        ch(&mut state, 'f');
        ch(&mut state, 'd');
        let (tag, request) = tagged(ch(&mut state, 'a'));
        assert_eq!(tag, Tag::Favorite { favorite: false });
        assert_eq!(
            request,
            Request::SetFavorite {
                kind: phonia_ipc::CatalogKind::Artists,
                id: "780".into(),
                favorite: false,
            }
        );
    }

    /// Connected, with the catalog, left on Home (the default section) with its library already
    /// loaded: one favorite album ("9", "Issues"), one favorite artist ("780", "Korn"), one
    /// sub-folder at the root of "My Collection" ("f1", "Moods"), two favorite tracks ("1" "Freak
    /// On a Leash", "2" "Blind" -- not streamable). Selectable rows, in order: Continue (0), the
    /// album (1), its "See all" (2), the artist (3), its "See all" (4), the folder (5), its "See
    /// all" (6), the two tracks (7, 8), their "See all" (9). The focus is on the main panel.
    fn with_home_library() -> State {
        let mut state = State::default();
        update(&mut state, connected_msg(&["catalog"]));
        let mut tracks = vec![
            library_track("1", "Freak On a Leash"),
            library_track("2", "Blind"),
        ];
        tracks[1].streamable = false;
        update(
            &mut state,
            Msg::Response {
                tag: Tag::Library { generation: 0 },
                result: Ok(Payload::Library {
                    favorite_tracks: phonia_ipc::Page {
                        items: tracks,
                        total: 2,
                        offset: 0,
                    },
                    favorite_albums: phonia_ipc::Page {
                        items: vec![library_album("9", "Issues")],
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
                result: Ok(Payload::PlaylistFolder {
                    folder: None,
                    page: phonia_ipc::Page {
                        items: vec![library_folder("f1", "Moods", 1)],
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
                result: Ok(Payload::Artists {
                    from: phonia_ipc::ArtistListRef::FavoriteArtists,
                    page: phonia_ipc::Page {
                        items: vec![library_artist("780", "Korn")],
                        total: 1,
                        offset: 0,
                    },
                }),
            },
        );
        ch(&mut state, 'l');
        state
    }

    #[test]
    fn enter_on_a_favorite_album_from_home_opens_it_nested_in_homes_own_stack() {
        let mut state = with_home_library();
        ch(&mut state, 'j'); // the album
        let (tag, request) = tagged(press(&mut state, KeyCode::Enter));
        let Tag::View { serial } = tag else {
            panic!("not a view tag")
        };
        assert_eq!(
            request,
            Request::Tracks {
                from: phonia_ipc::CatalogRef::Album { id: "9".into() },
                offset: 0,
                limit: Some(crate::search::PAGE_SIZE),
            }
        );
        assert_eq!(state.home_views.top_serial(), Some(serial));
        let Some(browse::View::TrackList(view)) = state.home_views.top() else {
            panic!("no view opened onto Home's own stack")
        };
        assert_eq!(view.header().title(), "Issues");
        assert!(
            state.library_views.is_empty() && state.search_views.is_empty(),
            "opened onto Home, not Library or Search"
        );
    }

    /// A favorite album with a credited artist, on Home (not Library): "Albums you'll enjoy"
    /// and "Favorite albums" both render these rows the same way (#246), so this covers either.
    fn home_with_favorite_album_artist() -> State {
        let mut state = State::default();
        let effects = update(&mut state, connected_msg(&["catalog"]));
        let [
            Cmd::Request {
                tag: library_tag, ..
            },
            ..,
        ] = effects.commands.as_slice()
        else {
            panic!(
                "expected the library request first, got {:?}",
                effects.commands
            );
        };
        let mut album = library_album("9", "Issues");
        album.artists = vec![phonia_ipc::ArtistRef {
            id: "780".into(),
            name: "Korn".into(),
        }];
        update(
            &mut state,
            Msg::Response {
                tag: *library_tag,
                result: Ok(Payload::Library {
                    favorite_tracks: phonia_ipc::Page {
                        items: vec![],
                        total: 0,
                        offset: 0,
                    },
                    favorite_albums: phonia_ipc::Page {
                        items: vec![album],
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
        ch(&mut state, 'l'); // the list, not the sidebar
        ch(&mut state, 'j'); // the album
        state
    }

    #[test]
    fn ga_on_a_home_favorite_album_opens_its_artist() {
        let mut state = home_with_favorite_album_artist();
        ch(&mut state, 'g');
        let (tag, request) = tagged(ch(&mut state, 'a'));
        assert!(matches!(tag, Tag::View { .. }));
        assert!(matches!(request, Request::Artist { ref id, .. } if id == "780"));
    }

    #[test]
    fn gr_on_a_home_favorite_album_does_nothing() {
        // Already on that album; nothing sensible to open.
        let mut state = home_with_favorite_album_artist();
        ch(&mut state, 'g');
        assert!(ch(&mut state, 'r').commands.is_empty());
    }

    /// Same regression #140 fixed for the library, now covered for Home too: a track inside a
    /// view opened from Home must read Home's own stack for the album it belongs to, not
    /// Search's or Library's.
    #[test]
    fn enter_on_a_track_inside_an_album_opened_from_home_plays_from_it() {
        let mut state = with_home_library();
        ch(&mut state, 'j'); // the album
        let (tag, _) = tagged(press(&mut state, KeyCode::Enter));
        let Tag::View { serial } = tag else {
            panic!("not a view tag")
        };
        update(
            &mut state,
            Msg::Response {
                tag: Tag::View { serial },
                result: Ok(Payload::Tracks {
                    from: phonia_ipc::CatalogRef::Album { id: "9".into() },
                    page: page_of(
                        vec![library_track("1", "First"), library_track("2", "Second")],
                        2,
                        0,
                    )
                    .unwrap(),
                }),
            },
        );
        ch(&mut state, 'j'); // the 2nd track
        let (tag, request) = tagged(press(&mut state, KeyCode::Enter));
        assert_eq!(
            request,
            Request::QueueAddFrom {
                from: phonia_ipc::CatalogRef::Album { id: "9".into() },
                at: phonia_ipc::AddAt::End,
            }
        );
        assert_eq!(tag, Tag::AddFrom { play_at: Some(1) });
    }

    #[test]
    fn a_on_a_favorite_album_from_home_adds_it_whole_without_opening_it() {
        let mut state = with_home_library();
        ch(&mut state, 'j'); // the album
        let (_, request) = tagged(ch(&mut state, 'a'));
        assert_eq!(
            request,
            Request::QueueAddFrom {
                from: phonia_ipc::CatalogRef::Album { id: "9".into() },
                at: phonia_ipc::AddAt::End,
            }
        );
        assert!(state.home_views.is_empty(), "added, not opened");
    }

    #[test]
    fn fds_on_homes_favorite_track_block_removes_it_and_fas_still_adds_it() {
        let mut state = with_home_library();
        // Rows, in order, each block's items followed by its own "See all": the album (1), its
        // See all (2), the artist (3), its See all (4), the "Moods" folder entry (5), its See
        // all (6), then the two favorite tracks start at (7).
        for _ in 0..6 {
            ch(&mut state, 'j');
        }
        ch(&mut state, 'j'); // "Freak On a Leash"
        ch(&mut state, 'f');
        ch(&mut state, 'd');
        let (tag, request) = tagged(ch(&mut state, 's'));
        assert_eq!(tag, Tag::Favorite { favorite: false });
        assert_eq!(
            request,
            Request::SetFavorite {
                kind: phonia_ipc::CatalogKind::Tracks,
                id: "1".into(),
                favorite: false,
            }
        );

        // The direction is the key's, not the screen's: `fas` on that same row still adds.
        ch(&mut state, 'f');
        ch(&mut state, 'a');
        let (tag, request) = tagged(ch(&mut state, 's'));
        assert_eq!(tag, Tag::Favorite { favorite: true });
        assert_eq!(
            request,
            Request::SetFavorite {
                kind: phonia_ipc::CatalogKind::Tracks,
                id: "1".into(),
                favorite: true,
            }
        );
    }

    #[test]
    fn enter_on_a_favorite_artist_from_home_opens_its_page_nested_in_homes_own_stack() {
        let mut state = with_home_library();
        ch(&mut state, 'j'); // the album
        ch(&mut state, 'j'); // its "See all"
        ch(&mut state, 'j'); // the artist
        let (tag, request) = tagged(press(&mut state, KeyCode::Enter));
        let Tag::View { serial } = tag else {
            panic!("not a view tag")
        };
        assert_eq!(
            request,
            Request::Artist {
                id: "780".into(),
                limit: None,
            }
        );
        assert_eq!(state.home_views.top_serial(), Some(serial));
        let Some(browse::View::Artist(view)) = state.home_views.top() else {
            panic!("no artist view opened onto Home's own stack")
        };
        assert_eq!(view.name, "Korn");
        assert!(
            state.library_views.is_empty() && state.search_views.is_empty(),
            "opened onto Home, not Library or Search"
        );
    }

    #[test]
    fn a_on_a_favorite_artist_from_home_adds_its_top_tracks_whole_without_opening_it() {
        let mut state = with_home_library();
        ch(&mut state, 'j'); // the album
        ch(&mut state, 'j'); // its "See all"
        ch(&mut state, 'j'); // the artist
        assert!(ch(&mut state, 'o').commands.is_empty(), "no radio to open");
        let (_, request) = tagged(ch(&mut state, 'a'));
        assert_eq!(
            request,
            Request::QueueAddFrom {
                from: phonia_ipc::CatalogRef::ArtistTopTracks { id: "780".into() },
                at: phonia_ipc::AddAt::End,
            }
        );
        assert!(state.home_views.is_empty(), "added, not opened");
    }

    #[test]
    fn entering_a_sub_folder_from_home_pushes_a_folder_view_nested_in_its_own_stack() {
        let mut state = with_home_library();
        for _ in 0..5 {
            ch(&mut state, 'j'); // album, its see-all, artist, its see-all, the folder
        }
        let (tag, request) = tagged(press(&mut state, KeyCode::Enter));
        let Tag::View { serial } = tag else {
            panic!("not a view tag")
        };
        assert_eq!(
            request,
            Request::PlaylistFolder {
                folder: Some("f1".into()),
                offset: 0,
                limit: Some(crate::library::PAGE_SIZE),
            }
        );
        assert_eq!(state.home_views.top_serial(), Some(serial));
        assert!(matches!(
            state.home_views.top(),
            Some(browse::View::Folder(_))
        ));
    }

    #[test]
    fn enter_on_see_all_from_home_jumps_into_the_matching_library_tab() {
        let mut state = with_home_library();
        ch(&mut state, 'j'); // the album
        ch(&mut state, 'j'); // its "See all"
        let effects = press(&mut state, KeyCode::Enter);
        assert!(effects.commands.is_empty(), "no request, just a jump");
        assert_eq!(state.section(), Section::Library);
        assert_eq!(
            state.library.as_ref().unwrap().tab,
            LibraryTab::FavoriteAlbums
        );
        assert!(state.home_views.is_empty(), "nothing opened on Home");
    }

    #[test]
    fn o_on_a_favorite_track_row_from_home_opens_its_radio() {
        let mut state = with_home_library();
        for _ in 0..7 {
            ch(&mut state, 'j'); // album, see-all, artist, see-all, folder, see-all, track "1"
        }
        let (tag, request) = tagged(ch(&mut state, 'o'));
        assert!(matches!(tag, Tag::View { .. }));
        assert_eq!(
            request,
            Request::Tracks {
                from: phonia_ipc::CatalogRef::TrackRadio { id: "1".into() },
                offset: 0,
                limit: Some(crate::search::PAGE_SIZE),
            }
        );
        assert!(!state.home_views.is_empty());
    }

    #[test]
    fn enter_on_a_favorite_track_row_from_home_plays_just_that_track() {
        let mut state = with_home_library();
        for _ in 0..7 {
            ch(&mut state, 'j');
        }
        let (tag, request) = tagged(press(&mut state, KeyCode::Enter));
        assert_eq!(tag, Tag::Add { play: true });
        assert_eq!(
            request,
            Request::QueueAdd {
                tracks: vec![phonia_ipc::NewTrack {
                    source: phonia_ipc::source::tidal("1").unwrap(),
                }],
                at: phonia_ipc::AddAt::Next,
            }
        );
        assert!(state.home_views.is_empty(), "played, not opened");
    }

    #[test]
    fn closing_an_opened_home_view_returns_to_homes_own_rows() {
        let mut state = with_home_library();
        ch(&mut state, 'j'); // the album
        press(&mut state, KeyCode::Enter);
        assert!(!state.home_views.is_empty());
        ch(&mut state, 'h');
        assert!(state.home_views.is_empty());
        assert_eq!(state.section(), Section::Home);
    }

    #[test]
    fn losing_the_connection_fails_an_open_home_view_still_loading() {
        let mut state = with_home_library();
        ch(&mut state, 'j'); // the album
        press(&mut state, KeyCode::Enter);
        disconnected(&mut state, Duration::from_secs(1));
        let Some(browse::View::TrackList(view)) = state.home_views.top() else {
            panic!("no view opened")
        };
        assert!(matches!(view.phase, browse::Phase::Failed(_)));
    }

    /// Connected, with the catalog, having just moved to the Library section: the request that
    /// loads it, already sent (nothing has to be typed, unlike a search).
    /// All three requests the library fires the moment its section is first shown: the favorite
    /// tracks/albums request, the root folder's own (the Playlists tab is now folder-shaped
    /// data, fetched separately -- see `Tag::LibraryPlaylists`'s own doc), and favorite artists'
    /// own (same reason -- a separate `Request::Artists`/`Payload::Artists` pair).
    /// Connects with Home already showing (the default section), which asks for the library at
    /// once -- Home reads the same favorites and folders Library does (see `home::rows`) -- then
    /// moves the sidebar onto Library itself, same screen either way.
    fn opening_library() -> (State, Tag, Tag, Tag) {
        let mut state = State::default();
        let effects = update(&mut state, connected_msg(&["catalog"]));
        let [
            Cmd::Request {
                tag: library_tag,
                request: library_request,
            },
            Cmd::Request {
                tag: playlists_tag,
                request: playlists_request,
            },
            Cmd::Request {
                tag: artists_tag,
                request: artists_request,
            },
            Cmd::Request {
                tag: recommended_tag,
                request: recommended_request,
            },
        ] = effects.commands.as_slice()
        else {
            panic!("expected four tagged requests, got {:?}", effects.commands);
        };
        assert_eq!(
            *library_request,
            Request::Library {
                limit: Some(crate::library::PAGE_SIZE)
            }
        );
        assert_eq!(*playlists_request, LibraryState::playlist_request());
        assert_eq!(*artists_request, LibraryState::artists_request());
        // Fired by the same "catalog" capability, but belongs to Home, not Library; see
        // `connecting_with_the_catalog_asks_for_recommended_albums_once` for its own assertions.
        assert_eq!(*recommended_tag, Tag::RecommendedAlbums);
        assert_eq!(
            *recommended_request,
            Request::Albums {
                from: phonia_ipc::AlbumListRef::RecommendedAlbums,
                offset: 0,
                limit: None,
            }
        );
        ch(&mut state, '4');
        (state, *library_tag, *playlists_tag, *artists_tag)
    }

    /// The library loaded: two favorite tracks (the second not streamable), one favorite album,
    /// one favorite artist, two playlists (the root of "My Collection"). The focus is on the
    /// list, with the daemon able to browse.
    fn with_library() -> State {
        let (mut state, tag, playlists_tag, artists_tag) = opening_library();
        let mut tracks = vec![
            library_track("1", "Freak On a Leash"),
            library_track("2", "Blind"),
        ];
        tracks[1].streamable = false;
        update(
            &mut state,
            Msg::Response {
                tag,
                result: Ok(Payload::Library {
                    favorite_tracks: phonia_ipc::Page {
                        items: tracks,
                        total: 2,
                        offset: 0,
                    },
                    favorite_albums: phonia_ipc::Page {
                        items: vec![library_album("9", "Issues")],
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
                tag: playlists_tag,
                result: Ok(Payload::PlaylistFolder {
                    folder: None,
                    page: phonia_ipc::Page {
                        items: vec![
                            phonia_ipc::FolderEntry::Playlist(library_playlist("p-1", "Road trip")),
                            phonia_ipc::FolderEntry::Playlist(library_playlist("p-2", "Focus")),
                        ],
                        total: 2,
                        offset: 0,
                    },
                }),
            },
        );
        update(
            &mut state,
            Msg::Response {
                tag: artists_tag,
                result: Ok(Payload::Artists {
                    from: phonia_ipc::ArtistListRef::FavoriteArtists,
                    page: phonia_ipc::Page {
                        items: vec![library_artist("780", "Korn")],
                        total: 1,
                        offset: 0,
                    },
                }),
            },
        );
        ch(&mut state, 'l');
        state
    }

    #[test]
    fn moving_to_the_library_asks_for_it_once_and_the_answer_fills_its_four_lists() {
        let (mut state, tag, _, _) = opening_library();
        assert_eq!(tag, Tag::Library { generation: 0 });
        assert_eq!(
            state.library.as_ref().unwrap().phase,
            browse::Phase::Loading
        );
        // Selecting it again (it is already the section shown) does not ask a second time.
        assert!(ch(&mut state, '4').commands.is_empty());

        let state = with_library();
        let library = state.library.as_ref().unwrap();
        assert_eq!(library.phase, browse::Phase::Done);
        assert_eq!(library.favorite_tracks.items.len(), 2);
        assert_eq!(library.favorite_albums.items[0].title, "Issues");
        assert_eq!(library.favorite_artists.items[0].name, "Korn");
        assert_eq!(library.playlists.items.len(), 2);
    }

    #[test]
    fn without_a_connection_or_the_catalog_the_library_is_not_asked_for() {
        let mut state = State::default();
        assert!(ch(&mut state, '4').commands.is_empty());
        assert!(state.library.is_none(), "no connection yet");

        let mut state = State::default();
        update(&mut state, connected_msg(&[]));
        assert!(ch(&mut state, '4').commands.is_empty());
        assert!(state.library.is_none(), "no catalog on this daemon");

        // The moment a connection with the catalog exists, it is asked for.
        update(&mut state, connected_msg(&["catalog"]));
        assert!(state.library.is_some());
    }

    #[test]
    fn connecting_with_the_capability_asks_for_recently_played_once() {
        let mut state = State::default();
        let (tag, request) = tagged(update(&mut state, connected_msg(&["recently_played"])));
        assert_eq!(tag, Tag::RecentlyPlayed);
        assert_eq!(request, Request::RecentlyPlayed);
        assert_eq!(state.recently_played, Some(Vec::new()));

        // Never asked again: a key or another message does not repeat it.
        assert!(ch(&mut state, 'j').commands.is_empty());
    }

    #[test]
    fn without_the_capability_recently_played_is_not_asked_for() {
        let mut state = State::default();
        let effects = update(&mut state, connected_msg(&[]));
        assert!(effects.commands.is_empty());
        assert_eq!(state.recently_played, None);
    }

    #[test]
    fn the_answer_fills_recently_played_and_the_event_keeps_it_current() {
        let mut state = State::default();
        update(&mut state, connected_msg(&["recently_played"]));
        update(
            &mut state,
            Msg::Response {
                tag: Tag::RecentlyPlayed,
                result: Ok(Payload::RecentlyPlayed {
                    items: vec![played_track("tidal:1", "First")],
                }),
            },
        );
        assert_eq!(
            state.recently_played,
            Some(vec![played_track("tidal:1", "First")])
        );

        update(
            &mut state,
            Msg::Daemon(Event::RecentlyPlayedChanged {
                items: vec![
                    played_track("tidal:2", "Second"),
                    played_track("tidal:1", "First"),
                ],
            }),
        );
        assert_eq!(
            state.recently_played,
            Some(vec![
                played_track("tidal:2", "Second"),
                played_track("tidal:1", "First")
            ])
        );
    }

    #[test]
    fn connecting_with_the_catalog_asks_for_recommended_albums_once() {
        // The same "catalog" capability also fires the library's own three requests (see
        // `opening_library`); this one is the fourth and last.
        let mut state = State::default();
        let effects = update(&mut state, connected_msg(&["catalog"]));
        let Cmd::Request { tag, request } = effects.commands.last().unwrap() else {
            panic!("expected a request, got {:?}", effects.commands.last());
        };
        assert_eq!(*tag, Tag::RecommendedAlbums);
        assert_eq!(
            *request,
            Request::Albums {
                from: phonia_ipc::AlbumListRef::RecommendedAlbums,
                offset: 0,
                limit: None,
            }
        );
        assert_eq!(state.recommended_albums, Some(Vec::new()));

        // Never asked again: a key or another message does not repeat it.
        assert!(ch(&mut state, 'j').commands.is_empty());
    }

    #[test]
    fn without_the_catalog_recommended_albums_is_not_asked_for() {
        let mut state = State::default();
        let effects = update(&mut state, connected_msg(&[]));
        assert!(effects.commands.is_empty());
        assert_eq!(state.recommended_albums, None);
    }

    #[test]
    fn the_answer_fills_recommended_albums() {
        let mut state = State::default();
        update(&mut state, connected_msg(&["catalog"]));
        update(
            &mut state,
            Msg::Response {
                tag: Tag::RecommendedAlbums,
                result: Ok(Payload::Albums {
                    from: phonia_ipc::AlbumListRef::RecommendedAlbums,
                    page: phonia_ipc::Page {
                        items: vec![library_album("1", "Versus")],
                        total: 1,
                        offset: 0,
                    },
                }),
            },
        );
        assert_eq!(
            state.recommended_albums,
            Some(vec![library_album("1", "Versus")])
        );
    }

    #[test]
    fn an_ack_on_favorite_reloads_the_library_keeping_the_current_tab() {
        let mut state = with_library();
        ch(&mut state, ']'); // favorite albums
        let generation_before = state.library.as_ref().unwrap().generation;
        let effects = update(
            &mut state,
            Msg::Response {
                tag: Tag::Favorite { favorite: false },
                result: Ok(Payload::Ack),
            },
        );
        assert_eq!(state.notice.as_deref(), Some("Removed from favorites"));
        let library = state.library.as_ref().unwrap();
        assert_eq!(library.tab, LibraryTab::FavoriteAlbums);
        assert_eq!(library.generation, generation_before + 1);
        assert_eq!(effects.commands.len(), 3, "the three library requests");
        assert!(effects.commands.iter().any(|cmd| matches!(
            cmd,
            Cmd::Request {
                request: Request::Library { .. },
                ..
            }
        )));
    }

    #[test]
    fn an_err_on_favorite_sets_last_error_and_reloads_nothing() {
        let mut state = with_library();
        let effects = update(
            &mut state,
            Msg::Response {
                tag: Tag::Favorite { favorite: true },
                result: Err("TIDAL said no".to_string()),
            },
        );
        assert_eq!(state.last_error.as_deref(), Some("TIDAL said no"));
        assert!(effects.commands.is_empty());
    }

    #[test]
    fn an_ack_on_favorite_before_the_library_ever_loaded_is_a_quiet_no_op() {
        // The library hasn't loaded at all yet (no connection): nothing to refresh.
        let mut state = State::default();
        let effects = update(
            &mut state,
            Msg::Response {
                tag: Tag::Favorite { favorite: true },
                result: Ok(Payload::Ack),
            },
        );
        assert_eq!(state.notice.as_deref(), Some("Added to favorites"));
        assert!(state.library.is_none());
        assert!(effects.commands.is_empty());
    }

    #[test]
    fn losing_the_connection_fails_the_library_if_it_was_still_loading() {
        let (mut state, _, _, _) = opening_library();
        disconnected(&mut state, Duration::from_secs(1));
        assert!(matches!(
            state.library.as_ref().unwrap().phase,
            browse::Phase::Failed(_)
        ));

        // One already loaded is untouched.
        let mut state = with_library();
        disconnected(&mut state, Duration::from_secs(1));
        assert_eq!(state.library.as_ref().unwrap().phase, browse::Phase::Done);
    }

    #[test]
    fn the_brackets_switch_the_librarys_own_four_tabs() {
        let mut state = with_library();
        assert_eq!(
            state.library.as_ref().unwrap().tab,
            LibraryTab::FavoriteTracks
        );
        ch(&mut state, ']');
        assert_eq!(
            state.library.as_ref().unwrap().tab,
            LibraryTab::FavoriteAlbums
        );
        ch(&mut state, ']');
        assert_eq!(
            state.library.as_ref().unwrap().tab,
            LibraryTab::FavoriteArtists
        );
        ch(&mut state, ']');
        assert_eq!(state.library.as_ref().unwrap().tab, LibraryTab::Playlists);
        assert!(!ch(&mut state, ']').redraw, "already at the last tab");
        ch(&mut state, '[');
        assert_eq!(
            state.library.as_ref().unwrap().tab,
            LibraryTab::FavoriteArtists
        );
    }

    #[test]
    fn moving_in_the_library_walks_the_current_tabs_list() {
        let mut state = with_library();
        ch(&mut state, 'j');
        assert_eq!(
            state
                .library
                .as_ref()
                .unwrap()
                .favorite_tracks
                .cursor
                .selected(),
            1
        );
        ch(&mut state, ']'); // favorite albums: one row, already there
        assert_eq!(
            state
                .library
                .as_ref()
                .unwrap()
                .favorite_albums
                .cursor
                .selected(),
            0
        );
    }

    #[test]
    fn enter_on_a_favorite_track_plays_just_that_track_not_the_whole_list() {
        // The first row, "Freak On a Leash", is streamable ("Blind" is not).
        let mut state = with_library();
        let (tag, request) = tagged(press(&mut state, KeyCode::Enter));
        assert_eq!(tag, Tag::Add { play: true });
        assert_eq!(
            request,
            Request::QueueAdd {
                tracks: vec![phonia_ipc::NewTrack {
                    source: "tidal:1".into()
                }],
                at: phonia_ipc::AddAt::Next,
            }
        );
    }

    #[test]
    fn a_and_shift_a_on_a_favorite_track_add_just_it_to_the_end_or_after_what_plays() {
        let mut state = with_library();
        let (_, request) = tagged(ch(&mut state, 'a'));
        assert_eq!(
            request,
            Request::QueueAdd {
                tracks: vec![phonia_ipc::NewTrack {
                    source: "tidal:1".into()
                }],
                at: phonia_ipc::AddAt::End,
            }
        );
        let (_, request) = tagged(ch(&mut state, 'A'));
        assert!(matches!(
            request,
            Request::QueueAdd {
                at: phonia_ipc::AddAt::Next,
                ..
            }
        ));
    }

    #[test]
    fn ga_on_a_favorite_track_opens_its_artist() {
        let mut state = with_library();
        ch(&mut state, 'g');
        let (tag, request) = tagged(ch(&mut state, 'a'));
        assert!(matches!(tag, Tag::View { .. }));
        assert!(matches!(request, Request::Artist { ref id, .. } if id == "77"));
        assert!(!state.library_views.is_empty());
    }

    #[test]
    fn ga_on_a_favorite_album_opens_its_artist() {
        let (mut state, tag, _, _) = opening_library();
        let mut album = library_album("9", "Issues");
        album.artists = vec![phonia_ipc::ArtistRef {
            id: "780".into(),
            name: "Korn".into(),
        }];
        update(
            &mut state,
            Msg::Response {
                tag,
                result: Ok(Payload::Library {
                    favorite_tracks: phonia_ipc::Page {
                        items: vec![],
                        total: 0,
                        offset: 0,
                    },
                    favorite_albums: phonia_ipc::Page {
                        items: vec![album],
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
        ch(&mut state, 'l'); // the list, not the sidebar
        ch(&mut state, ']'); // favorite albums
        ch(&mut state, 'g');
        let (tag, request) = tagged(ch(&mut state, 'a'));
        assert!(matches!(tag, Tag::View { .. }));
        assert!(matches!(request, Request::Artist { ref id, .. } if id == "780"));
    }

    #[test]
    fn fds_removes_a_favorite_track_and_far_still_adds_its_album() {
        let (mut state, tag, _, _) = opening_library();
        let track = on_album(library_track("1", "Freak On a Leash"), "9");
        update(
            &mut state,
            Msg::Response {
                tag,
                result: Ok(Payload::Library {
                    favorite_tracks: phonia_ipc::Page {
                        items: vec![track],
                        total: 1,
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
        ch(&mut state, 'l');

        ch(&mut state, 'f');
        ch(&mut state, 'd');
        let (tag, request) = tagged(ch(&mut state, 's'));
        assert_eq!(tag, Tag::Favorite { favorite: false });
        assert_eq!(
            request,
            Request::SetFavorite {
                kind: phonia_ipc::CatalogKind::Tracks,
                id: "1".into(),
                favorite: false,
            }
        );

        ch(&mut state, 'f');
        ch(&mut state, 'a');
        let (tag, request) = tagged(ch(&mut state, 'r'));
        assert_eq!(tag, Tag::Favorite { favorite: true });
        assert_eq!(
            request,
            Request::SetFavorite {
                kind: phonia_ipc::CatalogKind::Albums,
                id: "9".into(),
                favorite: true,
            }
        );
    }

    #[test]
    fn fdr_removes_a_favorite_album_and_faa_still_adds_its_artist() {
        let (mut state, tag, _, _) = opening_library();
        let mut album = library_album("9", "Issues");
        album.artists = vec![phonia_ipc::ArtistRef {
            id: "780".into(),
            name: "Korn".into(),
        }];
        update(
            &mut state,
            Msg::Response {
                tag,
                result: Ok(Payload::Library {
                    favorite_tracks: phonia_ipc::Page {
                        items: vec![],
                        total: 0,
                        offset: 0,
                    },
                    favorite_albums: phonia_ipc::Page {
                        items: vec![album],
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
        ch(&mut state, 'l');
        ch(&mut state, ']'); // favorite albums

        ch(&mut state, 'f');
        ch(&mut state, 'd');
        let (tag, request) = tagged(ch(&mut state, 'r'));
        assert_eq!(tag, Tag::Favorite { favorite: false });
        assert_eq!(
            request,
            Request::SetFavorite {
                kind: phonia_ipc::CatalogKind::Albums,
                id: "9".into(),
                favorite: false,
            }
        );

        ch(&mut state, 'f');
        ch(&mut state, 'a');
        let (tag, request) = tagged(ch(&mut state, 'a'));
        assert_eq!(tag, Tag::Favorite { favorite: true });
        assert_eq!(
            request,
            Request::SetFavorite {
                kind: phonia_ipc::CatalogKind::Artists,
                id: "780".into(),
                favorite: true,
            }
        );
    }

    #[test]
    fn fda_removes_a_favorite_artist() {
        let mut state = with_library();
        ch(&mut state, ']'); // favorite albums
        ch(&mut state, ']'); // favorite artists
        ch(&mut state, 'f');
        ch(&mut state, 'd');
        let (tag, request) = tagged(ch(&mut state, 'a'));
        assert_eq!(tag, Tag::Favorite { favorite: false });
        assert_eq!(
            request,
            Request::SetFavorite {
                kind: phonia_ipc::CatalogKind::Artists,
                id: "780".into(),
                favorite: false,
            }
        );
    }

    #[test]
    fn fas_on_a_library_playlists_entry_does_nothing() {
        let mut state = with_library();
        ch(&mut state, ']'); // favorite albums
        ch(&mut state, ']'); // favorite artists
        ch(&mut state, ']'); // playlists
        ch(&mut state, 'f');
        ch(&mut state, 'a');
        assert!(ch(&mut state, 's').commands.is_empty());
    }

    #[test]
    fn fal_and_fdl_on_a_library_playlists_entry_do_nothing() {
        let mut state = with_library();
        ch(&mut state, ']'); // favorite albums
        ch(&mut state, ']'); // favorite artists
        ch(&mut state, ']'); // playlists
        ch(&mut state, 'f');
        ch(&mut state, 'a');
        assert!(ch(&mut state, 'l').commands.is_empty());
        ch(&mut state, 'f');
        ch(&mut state, 'd');
        assert!(ch(&mut state, 'l').commands.is_empty());
    }

    #[test]
    fn ga_on_a_favorite_album_with_no_credited_artist_does_nothing() {
        let mut state = with_library();
        ch(&mut state, ']'); // favorite albums; `library_album` credits nobody
        ch(&mut state, 'g');
        assert!(ch(&mut state, 'a').commands.is_empty());
    }

    #[test]
    fn gr_on_a_favorite_album_does_nothing() {
        // Already on that album; nothing sensible to open.
        let mut state = with_library();
        ch(&mut state, ']');
        ch(&mut state, 'g');
        assert!(ch(&mut state, 'r').commands.is_empty());
    }

    #[test]
    fn o_opens_a_favorite_tracks_radio_and_does_nothing_on_a_favorite_album() {
        let mut state = with_library();
        let (tag, request) = tagged(ch(&mut state, 'o'));
        assert!(matches!(tag, Tag::View { .. }));
        assert_eq!(
            request,
            Request::Tracks {
                from: phonia_ipc::CatalogRef::TrackRadio { id: "1".into() },
                offset: 0,
                limit: Some(crate::search::PAGE_SIZE),
            }
        );
        assert!(!state.library_views.is_empty());

        let mut state = with_library();
        ch(&mut state, ']'); // favorite albums
        assert!(ch(&mut state, 'o').commands.is_empty());
        assert!(state.library_views.is_empty(), "nothing was opened either");
    }

    #[test]
    fn a_favorite_track_that_cannot_stream_is_refused_before_it_reaches_the_daemon() {
        let mut state = with_library();
        ch(&mut state, 'j'); // "Blind", not streamable
        let effects = press(&mut state, KeyCode::Enter);
        assert!(effects.commands.is_empty());
        assert_eq!(
            state.last_error.as_deref(),
            Some("Blind is not available where you are")
        );
    }

    #[test]
    fn enter_on_a_favorite_album_opens_it_like_from_a_search_result() {
        let mut state = with_library();
        ch(&mut state, ']'); // favorite albums
        let (tag, request) = tagged(press(&mut state, KeyCode::Enter));
        let Tag::View { serial } = tag else {
            panic!("not a view tag")
        };
        assert_eq!(
            request,
            Request::Tracks {
                from: phonia_ipc::CatalogRef::Album { id: "9".into() },
                offset: 0,
                limit: Some(crate::search::PAGE_SIZE),
            }
        );
        assert_eq!(state.library_views.top_serial(), Some(serial));
        let Some(browse::View::TrackList(view)) = state.library_views.top() else {
            panic!("no view opened onto the library's own stack")
        };
        assert_eq!(view.header().title(), "Issues");
        assert!(
            state.search_views.is_empty(),
            "opened onto the library, not the search"
        );
    }

    /// Regression: Enter on a track inside an album, a playlist, a folder or a radio opened from
    /// the *library* used to read `search_views` unconditionally (a leftover from before the
    /// library got its own stack), so it silently did nothing whenever no search view happened
    /// to be open. The fix reads whichever stack actually holds the opened view.
    #[test]
    fn enter_on_a_track_inside_an_album_opened_from_the_library_plays_from_it() {
        let mut state = with_library();
        ch(&mut state, ']'); // favorite albums
        let (tag, _) = tagged(press(&mut state, KeyCode::Enter));
        let Tag::View { serial } = tag else {
            panic!("not a view tag")
        };
        assert!(
            state.search_views.is_empty(),
            "nothing opened on the search's own stack"
        );
        update(
            &mut state,
            Msg::Response {
                tag: Tag::View { serial },
                result: Ok(Payload::Tracks {
                    from: phonia_ipc::CatalogRef::Album { id: "9".into() },
                    page: page_of(
                        vec![library_track("1", "First"), library_track("2", "Second")],
                        2,
                        0,
                    )
                    .unwrap(),
                }),
            },
        );
        ch(&mut state, 'j'); // the 2nd track
        let (tag, request) = tagged(press(&mut state, KeyCode::Enter));
        assert_eq!(
            request,
            Request::QueueAddFrom {
                from: phonia_ipc::CatalogRef::Album { id: "9".into() },
                at: phonia_ipc::AddAt::End,
            }
        );
        assert_eq!(
            tag,
            Tag::AddFrom { play_at: Some(1) },
            "both tracks stream: the 2nd is at position 1"
        );
    }

    /// Same regression, through a radio opened from the library (a different entry point:
    /// `open_track_radio`, not `act_on_library_result`'s album branch) onto the same stack.
    #[test]
    fn enter_on_a_track_inside_a_radio_opened_from_the_library_plays_from_it() {
        let mut state = with_library();
        // Still on Favorite tracks (the default tab): "o" opens track 1's own radio.
        let (tag, _) = tagged(ch(&mut state, 'o'));
        let Tag::View { serial } = tag else {
            panic!("not a view tag")
        };
        update(
            &mut state,
            Msg::Response {
                tag: Tag::View { serial },
                result: Ok(Payload::Tracks {
                    from: phonia_ipc::CatalogRef::TrackRadio { id: "1".into() },
                    page: page_of(
                        vec![library_track("2", "First"), library_track("3", "Second")],
                        2,
                        0,
                    )
                    .unwrap(),
                }),
            },
        );
        ch(&mut state, 'j'); // the 2nd track
        let (tag, request) = tagged(press(&mut state, KeyCode::Enter));
        assert_eq!(
            request,
            Request::QueueAddFrom {
                from: phonia_ipc::CatalogRef::TrackRadio { id: "1".into() },
                at: phonia_ipc::AddAt::End,
            }
        );
        assert_eq!(tag, Tag::AddFrom { play_at: Some(1) });
    }

    #[test]
    fn a_on_a_favorite_album_adds_it_whole() {
        let mut state = with_library();
        ch(&mut state, ']');
        let (_, request) = tagged(ch(&mut state, 'a'));
        assert_eq!(
            request,
            Request::QueueAddFrom {
                from: phonia_ipc::CatalogRef::Album { id: "9".into() },
                at: phonia_ipc::AddAt::End,
            }
        );
    }

    /// Enter on a favorite artist opens its page nested onto the library's own stack, not
    /// search's -- the same regression shape #140 fixed for a track inside an opened view,
    /// now for `open_artist_view` itself (it used to push onto `search_views` unconditionally).
    #[test]
    fn enter_on_a_favorite_artist_opens_its_page_onto_the_librarys_own_stack() {
        let mut state = with_library();
        ch(&mut state, ']');
        ch(&mut state, ']'); // favorite artists
        let (tag, request) = tagged(press(&mut state, KeyCode::Enter));
        let Tag::View { serial } = tag else {
            panic!("not a view tag")
        };
        assert_eq!(
            request,
            Request::Artist {
                id: "780".into(),
                limit: None,
            }
        );
        assert_eq!(state.library_views.top_serial(), Some(serial));
        let Some(browse::View::Artist(view)) = state.library_views.top() else {
            panic!("no artist view opened onto the library's own stack")
        };
        assert_eq!(view.name, "Korn");
        assert!(
            state.search_views.is_empty(),
            "opened onto the library, not the search"
        );
    }

    #[test]
    fn a_on_a_favorite_artist_adds_its_top_tracks_whole_and_o_does_nothing() {
        let mut state = with_library();
        ch(&mut state, ']');
        ch(&mut state, ']'); // favorite artists
        assert!(ch(&mut state, 'o').commands.is_empty(), "no radio to open");
        let (_, request) = tagged(ch(&mut state, 'a'));
        assert_eq!(
            request,
            Request::QueueAddFrom {
                from: phonia_ipc::CatalogRef::ArtistTopTracks { id: "780".into() },
                at: phonia_ipc::AddAt::End,
            }
        );
    }

    #[test]
    fn enter_on_one_of_the_users_playlists_opens_it() {
        let mut state = with_library();
        ch(&mut state, ']');
        ch(&mut state, ']');
        ch(&mut state, ']'); // playlists
        ch(&mut state, 'j'); // "Focus", the second one
        let (_, request) = tagged(press(&mut state, KeyCode::Enter));
        assert_eq!(
            request,
            Request::Tracks {
                from: phonia_ipc::CatalogRef::Playlist { id: "p-2".into() },
                offset: 0,
                limit: Some(crate::search::PAGE_SIZE),
            }
        );
        let Some(browse::View::TrackList(view)) = state.library_views.top() else {
            panic!("no view")
        };
        assert_eq!(view.header().title(), "Focus");
    }

    /// The root of "My Collection" has one sub-folder ("Moods", one item inside) then one
    /// playlist ("Road trip"), sorted the way TIDAL's own API already does.
    fn with_library_folder_at_root() -> State {
        let (mut state, tag, playlists_tag, _) = opening_library();
        update(
            &mut state,
            Msg::Response {
                tag,
                result: Ok(Payload::Library {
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
                tag: playlists_tag,
                result: Ok(Payload::PlaylistFolder {
                    folder: None,
                    page: phonia_ipc::Page {
                        items: vec![
                            library_folder("f1", "Moods", 1),
                            phonia_ipc::FolderEntry::Playlist(library_playlist("p-1", "Road trip")),
                        ],
                        total: 2,
                        offset: 0,
                    },
                }),
            },
        );
        ch(&mut state, 'l');
        state
    }

    #[test]
    fn entering_a_sub_folder_pushes_a_folder_view_and_asks_for_its_contents() {
        let mut state = with_library_folder_at_root();
        ch(&mut state, ']');
        ch(&mut state, ']');
        ch(&mut state, ']'); // Playlists tab
        let (tag, request) = tagged(press(&mut state, KeyCode::Enter));
        assert!(matches!(tag, Tag::View { .. }));
        assert_eq!(
            request,
            Request::PlaylistFolder {
                folder: Some("f1".into()),
                offset: 0,
                limit: Some(crate::library::PAGE_SIZE),
            }
        );
        let Some(browse::View::Folder(view)) = state.library_views.top() else {
            panic!("no folder view")
        };
        assert_eq!(view.title(), "Moods");
        assert_eq!(view.phase, browse::Phase::Loading);
    }

    #[test]
    fn a_sub_folders_own_answer_lists_its_contents_and_can_be_paged() {
        let mut state = with_library_folder_at_root();
        ch(&mut state, ']');
        ch(&mut state, ']');
        ch(&mut state, ']'); // Playlists tab
        let (tag, _) = tagged(press(&mut state, KeyCode::Enter));
        update(
            &mut state,
            Msg::Response {
                tag,
                result: Ok(Payload::PlaylistFolder {
                    folder: Some("f1".into()),
                    page: phonia_ipc::Page {
                        items: (0..50)
                            .map(|n| {
                                phonia_ipc::FolderEntry::Playlist(library_playlist(
                                    &n.to_string(),
                                    "x",
                                ))
                            })
                            .collect(),
                        total: 60,
                        offset: 0,
                    },
                }),
            },
        );
        let Some(browse::View::Folder(view)) = state.library_views.top_mut() else {
            panic!("no folder view")
        };
        assert_eq!(view.phase, browse::Phase::Done);
        assert_eq!(view.entries.items.len(), 50);
        view.entries.cursor.last(50);
        let cmds = load_more_results(&mut state);
        let [Cmd::Request { tag, request }] = cmds.as_slice() else {
            panic!("expected one request, got {cmds:?}")
        };
        assert!(matches!(tag, Tag::View { .. }));
        assert_eq!(
            *request,
            Request::PlaylistFolder {
                folder: Some("f1".into()),
                offset: 50,
                limit: Some(crate::search::PAGE_SIZE),
            }
        );
    }

    #[test]
    fn a_playlist_inside_an_opened_folder_opens_exactly_like_one_at_the_root() {
        let mut state = with_library_folder_at_root();
        ch(&mut state, ']');
        ch(&mut state, ']');
        ch(&mut state, ']'); // Playlists tab
        let (tag, _) = tagged(press(&mut state, KeyCode::Enter));
        update(
            &mut state,
            Msg::Response {
                tag,
                result: Ok(Payload::PlaylistFolder {
                    folder: Some("f1".into()),
                    page: phonia_ipc::Page {
                        items: vec![phonia_ipc::FolderEntry::Playlist(library_playlist(
                            "p-inside",
                            "Dark Jazz",
                        ))],
                        total: 1,
                        offset: 0,
                    },
                }),
            },
        );
        let (_, request) = tagged(press(&mut state, KeyCode::Enter));
        assert_eq!(
            request,
            Request::Tracks {
                from: phonia_ipc::CatalogRef::Playlist {
                    id: "p-inside".into()
                },
                offset: 0,
                limit: Some(crate::search::PAGE_SIZE),
            }
        );
        let Some(browse::View::TrackList(view)) = state.library_views.top() else {
            panic!("expected a track list, not the folder, on top")
        };
        assert_eq!(view.header().title(), "Dark Jazz");
    }

    #[test]
    fn closing_a_sub_folder_returns_to_the_root_of_my_collection() {
        let mut state = with_library_folder_at_root();
        ch(&mut state, ']');
        ch(&mut state, ']');
        ch(&mut state, ']'); // Playlists tab
        tagged(press(&mut state, KeyCode::Enter));
        assert!(!state.library_views.is_empty());
        ch(&mut state, 'h');
        assert!(state.library_views.is_empty());
        assert_eq!(
            state.library.as_ref().unwrap().tab,
            LibraryTab::Playlists,
            "still on the Playlists tab, showing its root again"
        );
    }

    #[test]
    fn add_to_queue_on_a_sub_folder_does_nothing_there_is_no_whole_folder_to_add() {
        let mut state = with_library_folder_at_root();
        ch(&mut state, ']');
        ch(&mut state, ']');
        ch(&mut state, ']'); // Playlists tab
        let effects = apply(&mut state, Action::AddToQueue);
        assert!(effects.commands.is_empty());
        assert!(state.library_views.is_empty(), "nothing was opened either");
    }

    #[test]
    fn closing_an_opened_library_view_returns_to_the_librarys_own_lists() {
        let mut state = with_library();
        ch(&mut state, ']');
        press(&mut state, KeyCode::Enter);
        assert!(!state.library_views.is_empty());
        ch(&mut state, 'h');
        assert!(state.library_views.is_empty());
        assert_eq!(
            state.focus,
            Focus::Main,
            "stays on the library, not the sidebar"
        );
    }

    #[test]
    fn a_long_list_of_favorites_loads_more_as_the_cursor_nears_the_end() {
        let (mut state, tag, _, _) = opening_library();
        update(
            &mut state,
            Msg::Response {
                tag,
                result: Ok(Payload::Library {
                    favorite_tracks: phonia_ipc::Page {
                        items: (0..50)
                            .map(|n| library_track(&n.to_string(), "x"))
                            .collect(),
                        total: 120,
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
        ch(&mut state, 'l');
        // `G` puts the cursor at the last loaded row, within ten of the end of what is loaded:
        // close enough for that same move to ask for more.
        let effects = ch(&mut state, 'G');
        let (tag, request) = tagged(effects);
        assert_eq!(
            tag,
            Tag::LibraryMore {
                tab: LibraryTab::FavoriteTracks,
                generation: 0
            }
        );
        assert_eq!(
            request,
            Request::Tracks {
                from: phonia_ipc::CatalogRef::FavoriteTracks,
                offset: 50,
                limit: Some(crate::library::PAGE_SIZE),
            }
        );
    }

    #[test]
    fn the_library_and_the_search_keep_their_own_open_views_apart() {
        let mut library_state = with_library();
        ch(&mut library_state, ']');
        press(&mut library_state, KeyCode::Enter);
        assert!(!library_state.library_views.is_empty());
        assert!(library_state.search_views.is_empty());

        let mut search_state = with_results(vec![track_row(11)], 1);
        ch(&mut search_state, ']'); // Albums
        press(&mut search_state, KeyCode::Enter);
        assert!(!search_state.search_views.is_empty());
        assert!(search_state.library_views.is_empty());
    }

    // --- The Lyrics section -----------------------------------------------------------------

    fn connected_with_track(source: &str, capabilities: &[&str]) -> State {
        let mut playing = status();
        playing.track = Some(Track {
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
                server: ServerInfo {
                    name: "phoniad".into(),
                    version: "0.1.0".into(),
                    pid: 7,
                },
                protocol: Version {
                    major: 1,
                    minor: 10,
                },
                capabilities: capabilities.iter().map(|c| c.to_string()).collect(),
                status: playing,
                queue: queue(),
            },
        );
        state
    }

    fn connected_on_tidal_track(id: &str) -> State {
        connected_with_track(&format!("tidal:{id}"), &["catalog", "lyrics"])
    }

    fn track_started(source: &str) -> Msg {
        Msg::Daemon(Event::TrackStarted {
            item_id: None,
            source: Some(source.to_string()),
            title: Some("Another Song".into()),
            artist: None,
            duration_ms: None,
            spec: phonia_ipc::Spec {
                sample_rate: 44_100,
                channels: 2,
                bits_per_sample: 16,
            },
            gapless: false,
            quality: None,
            cover: None,
            replay_gain: None,
        })
    }

    fn synced_lyrics_payload(id: &str, lines: Vec<(u64, &str)>) -> Payload {
        Payload::Lyrics {
            id: id.to_string(),
            lyrics: Some(phonia_ipc::Lyrics {
                lines: lines
                    .into_iter()
                    .map(|(at_ms, text)| phonia_ipc::LyricLine {
                        at_ms,
                        text: text.to_string(),
                    })
                    .collect(),
                plain: None,
                right_to_left: false,
                provider: Some("MUSIXMATCH".into()),
            }),
        }
    }

    fn plain_lyrics_payload(id: &str, text: &str) -> Payload {
        Payload::Lyrics {
            id: id.to_string(),
            lyrics: Some(phonia_ipc::Lyrics {
                lines: vec![],
                plain: Some(text.to_string()),
                right_to_left: false,
                provider: None,
            }),
        }
    }

    #[test]
    fn opening_the_lyrics_panel_asks_once_for_the_current_tidal_track() {
        let mut state = connected_on_tidal_track("9");
        let effects = ch(&mut state, '5');
        let (tag, request) = search_request(effects);
        assert_eq!(tag, Tag::Lyrics { generation: 1 });
        assert_eq!(request, Request::Lyrics { id: "9".into() });
        assert_eq!(state.lyrics.as_ref().unwrap().phase, browse::Phase::Loading);
        assert_eq!(state.lyrics.as_ref().unwrap().id, "9");

        update(
            &mut state,
            Msg::Response {
                tag,
                result: Ok(synced_lyrics_payload("9", vec![(0, "a")])),
            },
        );
        assert_eq!(state.lyrics.as_ref().unwrap().phase, browse::Phase::Done);

        // Leaving and coming back to the same, already-loaded track does not ask again.
        ch(&mut state, '1');
        assert!(ch(&mut state, '5').commands.is_empty());
    }

    #[test]
    fn without_a_connection_a_tidal_track_or_the_right_capabilities_nothing_is_asked_for() {
        // Not connected at all.
        let mut state = State::default();
        assert!(ch(&mut state, '5').commands.is_empty());
        assert!(state.lyrics.is_none());

        // Connected, but the track is a local file.
        let mut state = connected_with_track("file:/a.flac", &["catalog", "lyrics"]);
        assert!(ch(&mut state, '5').commands.is_empty());
        assert!(state.lyrics.is_none());

        // Connected to a TIDAL track, but this daemon has no lyrics support.
        let mut state = connected_with_track("tidal:9", &["catalog"]);
        assert!(ch(&mut state, '5').commands.is_empty());
        assert!(state.lyrics.is_none());
    }

    #[test]
    fn a_track_change_while_the_panel_is_open_asks_again_and_drops_the_old_track_at_once() {
        let mut state = connected_on_tidal_track("9");
        let effects = ch(&mut state, '5');
        let (tag, _) = search_request(effects);
        update(
            &mut state,
            Msg::Response {
                tag,
                result: Ok(synced_lyrics_payload("9", vec![(0, "a")])),
            },
        );

        let effects = update(&mut state, track_started("tidal:10"));
        let (tag, request) = search_request(effects);
        assert_eq!(tag, Tag::Lyrics { generation: 2 });
        assert_eq!(request, Request::Lyrics { id: "10".into() });
        let lyrics = state.lyrics.as_ref().unwrap();
        assert_eq!(lyrics.id, "10");
        assert_eq!(
            lyrics.phase,
            browse::Phase::Loading,
            "the old track's lyrics are not shown under the new one's title"
        );
    }

    #[test]
    fn a_track_change_while_the_panel_is_closed_asks_for_nothing() {
        let mut state = connected_on_tidal_track("9");
        let effects = ch(&mut state, '5');
        let (tag, _) = search_request(effects);
        update(
            &mut state,
            Msg::Response {
                tag,
                result: Ok(synced_lyrics_payload("9", vec![(0, "a")])),
            },
        );
        ch(&mut state, '1'); // back to Home: the panel is closed

        let effects = update(&mut state, track_started("tidal:10"));
        assert!(
            effects.commands.is_empty(),
            "pull: nothing is asked while the panel is not open"
        );
        assert_eq!(
            state.lyrics.as_ref().unwrap().id,
            "9",
            "left exactly as it was"
        );
    }

    #[test]
    fn a_stale_answer_for_a_track_no_longer_current_is_dropped() {
        let mut state = connected_on_tidal_track("9");
        let effects = ch(&mut state, '5');
        let (old_tag, _) = search_request(effects);
        update(&mut state, track_started("tidal:10"));

        update(
            &mut state,
            Msg::Response {
                tag: old_tag,
                result: Ok(synced_lyrics_payload("9", vec![(0, "a")])),
            },
        );
        let lyrics = state.lyrics.as_ref().unwrap();
        assert_eq!(lyrics.id, "10", "still about the new track");
        assert_eq!(
            lyrics.phase,
            browse::Phase::Loading,
            "the stale answer for the old one changed nothing"
        );
    }

    #[test]
    fn a_stale_error_for_a_superseded_request_is_also_dropped() {
        let mut state = connected_on_tidal_track("9");
        let effects = ch(&mut state, '5');
        let (old_tag, _) = search_request(effects);
        update(&mut state, track_started("tidal:10"));

        update(
            &mut state,
            Msg::Response {
                tag: old_tag,
                result: Err("not logged in to TIDAL".into()),
            },
        );
        assert_eq!(
            state.lyrics.as_ref().unwrap().phase,
            browse::Phase::Loading,
            "the stale error did not fail the current track's fetch"
        );
    }

    #[test]
    fn leaving_and_returning_after_a_failure_retries() {
        let mut state = connected_on_tidal_track("9");
        let effects = ch(&mut state, '5');
        let (tag, _) = search_request(effects);
        update(
            &mut state,
            Msg::Response {
                tag,
                result: Err("not logged in to TIDAL".into()),
            },
        );
        assert!(matches!(
            state.lyrics.as_ref().unwrap().phase,
            browse::Phase::Failed(_)
        ));

        ch(&mut state, '1');
        let effects = ch(&mut state, '5');
        let (tag, request) = search_request(effects);
        assert_eq!(tag, Tag::Lyrics { generation: 2 });
        assert_eq!(request, Request::Lyrics { id: "9".into() });
    }

    #[test]
    fn reconnecting_while_the_panel_is_still_open_retries_a_fetch_the_disconnect_failed() {
        let mut state = connected_on_tidal_track("9");
        ch(&mut state, '5');
        disconnected(&mut state, Duration::from_secs(1));
        assert!(matches!(
            state.lyrics.as_ref().unwrap().phase,
            browse::Phase::Failed(_)
        ));

        let mut playing = status();
        playing.track = Some(Track {
            item_id: None,
            source: Some("tidal:9".into()),
            title: Some("Song".into()),
            artist: None,
            duration_ms: Some(300_000),
            quality: None,
            cover: None,
            replay_gain: None,
        });
        let effects = update(
            &mut state,
            Msg::Connected {
                server: ServerInfo {
                    name: "phoniad".into(),
                    version: "0.1.0".into(),
                    pid: 7,
                },
                protocol: Version {
                    major: 1,
                    minor: 10,
                },
                capabilities: vec!["catalog".into(), "lyrics".into()],
                status: playing,
                queue: queue(),
            },
        );
        let (_, request) = search_request(effects);
        assert_eq!(request, Request::Lyrics { id: "9".into() });
        assert_eq!(state.lyrics.as_ref().unwrap().phase, browse::Phase::Loading);
    }

    #[test]
    fn disconnecting_with_lyrics_already_loaded_keeps_them_shown() {
        let mut state = connected_on_tidal_track("9");
        let effects = ch(&mut state, '5');
        let (tag, _) = search_request(effects);
        update(
            &mut state,
            Msg::Response {
                tag,
                result: Ok(synced_lyrics_payload("9", vec![(0, "a")])),
            },
        );
        disconnected(&mut state, Duration::from_secs(1));
        assert_eq!(state.lyrics.as_ref().unwrap().phase, browse::Phase::Done);
    }

    #[test]
    fn scrolling_overrides_auto_follow_until_the_track_changes() {
        // More lines than any reasonable terminal shows at once, so there is always room to
        // scroll regardless of how tall the test's own terminal is.
        let many_lines: Vec<(u64, &str)> = vec![
            (0, "a"),
            (1_000, "b"),
            (2_000, "c"),
            (3_000, "d"),
            (4_000, "e"),
            (5_000, "f"),
            (6_000, "g"),
            (7_000, "h"),
            (8_000, "i"),
            (9_000, "j"),
            (10_000, "k"),
            (11_000, "l"),
            (12_000, "m"),
            (13_000, "n"),
            (14_000, "o"),
            (15_000, "p"),
        ];
        let mut state = connected_on_tidal_track("9");
        update(&mut state, Msg::Resize(80, 14));
        let effects = ch(&mut state, '5');
        let (tag, _) = search_request(effects);
        update(
            &mut state,
            Msg::Response {
                tag,
                result: Ok(synced_lyrics_payload("9", many_lines.clone())),
            },
        );
        ch(&mut state, 'l'); // focus the panel: movement keys reach it only from Focus::Main

        assert_eq!(
            state.lyrics.as_ref().unwrap().scroll,
            None,
            "auto-follow until something scrolls it"
        );
        assert!(ch(&mut state, 'j').redraw);
        assert_eq!(state.lyrics.as_ref().unwrap().scroll, Some(1));

        ch(&mut state, 'G');
        let Payload::Lyrics {
            lyrics: Some(lyrics),
            ..
        } = synced_lyrics_payload("9", many_lines)
        else {
            unreachable!()
        };
        let rows = crate::view::lyrics_panel_rows(&state);
        let max = lyrics::max_scroll(&lyrics, lyrics::body_rows(&lyrics, rows));
        assert!(max > 1, "the test needs more lines than fit on screen");
        assert_eq!(state.lyrics.as_ref().unwrap().scroll, Some(max));

        // A new track resets to auto-follow.
        update(&mut state, track_started("tidal:10"));
        assert_eq!(state.lyrics.as_ref().unwrap().scroll, None);
    }

    #[test]
    fn scrolling_plain_lyrics_is_clamped_to_how_many_lines_there_are() {
        let mut state = connected_on_tidal_track("9");
        state.image_cell_size = Some((10, 20));
        state.status.as_mut().unwrap().track.as_mut().unwrap().cover = Some("ab".into());
        update(&mut state, Msg::Resize(80, 16));
        let effects = ch(&mut state, '5');
        let (tag, _) = search_request(effects);
        // More lines than any reasonable terminal shows at once, so there is always room to
        // scroll regardless of how tall the test's own terminal is.
        let text = (0..30)
            .map(|n| format!("line {n}"))
            .collect::<Vec<_>>()
            .join("\n");
        update(
            &mut state,
            Msg::Response {
                tag,
                result: Ok(plain_lyrics_payload("9", &text)),
            },
        );
        ch(&mut state, 'l');
        for _ in 0..40 {
            ch(&mut state, 'j');
        }
        let Payload::Lyrics {
            lyrics: Some(lyrics),
            ..
        } = plain_lyrics_payload("9", &text)
        else {
            unreachable!()
        };
        let rows = crate::view::lyrics_panel_rows(&state);
        assert_eq!(
            rows, 5,
            "fourteen rows less seven for the bar and two borders"
        );
        let max = lyrics::max_scroll(&lyrics, lyrics::body_rows(&lyrics, rows));
        assert!(max > 0, "the test needs more lines than fit on screen");
        assert_eq!(state.lyrics.as_ref().unwrap().scroll, Some(max));
    }

    #[test]
    fn the_lyrics_panel_has_no_cover_and_adds_nothing_to_the_queue() {
        let mut state = connected_on_tidal_track("9");
        ch(&mut state, '5');
        assert_eq!(state.open_cover(), None);
        ch(&mut state, 'l');
        assert!(ch(&mut state, 'a').commands.is_empty());
        assert!(press(&mut state, KeyCode::Enter).commands.is_empty());
    }

    // --- Remembering where the main panel's list was scrolled to (#198) --------------------

    #[test]
    fn remember_scroll_writes_the_scroll_onto_whichever_list_is_on_screen() {
        let mut state = in_the_queue(5);
        state.remember_scroll(3);
        assert_eq!(state.queue_cursor.scroll(), 3);

        let mut state = with_home_library();
        state.remember_scroll(2);
        assert_eq!(state.home_cursor.scroll(), 2);

        // No view open on top: the current tab's own cursor.
        let mut state = with_results(vec![track_row(11)], 1);
        state.remember_scroll(4);
        assert_eq!(state.search.tracks.cursor.scroll(), 4);

        let mut state = with_library();
        state.remember_scroll(1);
        assert_eq!(state.library.unwrap().favorite_tracks.cursor.scroll(), 1);

        // A view open on top of the stack: its own cursor, not the search tab underneath it.
        let (mut state, _) = in_an_open_album(true);
        state.remember_scroll(5);
        let Some(browse::View::TrackList(view)) = state.search_views.top() else {
            panic!("no album open")
        };
        assert_eq!(view.tracks.cursor.scroll(), 5);
        assert_eq!(
            state.search.tracks.cursor.scroll(),
            0,
            "the tab underneath is untouched"
        );
    }

    #[test]
    fn remember_scroll_does_nothing_on_lyrics() {
        let mut state = connected_on_tidal_track("9");
        ch(&mut state, '5');
        state.remember_scroll(7); // must not panic, and there is nothing to check it against
    }
}
