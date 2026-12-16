//! The keys, in one table.
//!
//! Every key the interface answers is a row of [`BINDINGS`]. The keys are looked up in it, and the
//! help screen is drawn from it, so the two cannot disagree: a key that works is in the help, and
//! a key in the help works.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// What a key does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Quit,
    ToggleHelp,
    /// Closes the open overlay or leaves a block selection.
    Escape,
    ShowNowPlayingCover,
    /// Starts a block selection anchored at the cursor (vim's visual-line mode), or ends one
    /// already open.
    Visual,
    /// Connects to the daemon now, when it is not connected.
    Reconnect,
    Down,
    Up,
    First,
    Last,
    /// In the queue, moves the cursor to the entry that is playing.
    GoCurrent,
    HalfPageDown,
    HalfPageUp,
    FocusNext,
    FocusSidebar,
    FocusMain,
    /// Goes to the nth section of the sidebar, counting from 0.
    Section(usize),
    TogglePause,
    Next,
    Previous,
    SeekBack,
    SeekForward,
    VolumeUp,
    VolumeDown,
    ToggleMute,
    ToggleShuffle,
    /// Off, then all, then one, then off again.
    CycleRepeat,
    /// On or off: whether a dry queue (repeat off) fetches more tracks from TIDAL on its own.
    ToggleAutoplay,
    /// Enter: open the section from the sidebar; in the queue, play the selected entry.
    Activate,
    RemoveEntry,
    MoveEntryDown,
    MoveEntryUp,
    ClearQueue,
    /// Opens the search and starts typing the query.
    StartSearch,
    /// The next or previous list of search results.
    TabNext,
    TabPrevious,
    /// Adds the result under the cursor to the end of the queue.
    AddToQueue,
    /// Adds the result under the cursor right after the track that is playing.
    AddNext,
    /// Opens the radio of the track under the cursor (a search result, a favorite track, or one
    /// inside an already-open album, playlist, artist page or radio).
    OpenRadio,
    /// Opens the artist page of the track under the cursor (a search result, a favorite track, or
    /// one inside an already-open album, playlist, artist page or radio -- plus a queue entry).
    OpenArtist,
    /// Opens the album page of the track under the cursor.
    OpenAlbum,
    /// Adds (`true`) or removes (`false`) a track/album/artist/playlist from TIDAL's favorites
    /// (#196). The direction is the key's, not the screen's: `fas`/`far`/`faa`/`fal` always add,
    /// `fds`/`fdr`/`fda`/`fdl` always remove. Following/unfollowing a playlist is not implemented
    /// yet (see #196 part 2); `fal`/`fdl` reach the daemon and come back as an error until then.
    Favorite(phonia_ipc::CatalogKind, bool),
    /// Leaves the album or the playlist open, back to what it was opened from.
    Back,
}

/// A key press, with the modifiers that matter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key {
    pub code: KeyCode,
    pub control: bool,
}

impl Key {
    pub const fn plain(code: KeyCode) -> Self {
        Self {
            code,
            control: false,
        }
    }

    pub const fn ctrl(c: char) -> Self {
        Self {
            code: KeyCode::Char(c),
            control: true,
        }
    }

    /// Shift is not a modifier here: it is already in the letter (`G` is `G`, whatever the terminal
    /// reports), and it means nothing on `Tab` or `Esc`.
    pub fn from_event(event: KeyEvent) -> Self {
        Self {
            code: event.code,
            control: event.modifiers.contains(KeyModifiers::CONTROL),
        }
    }
}

/// Which panel of the help a binding is listed under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    General,
    Movement,
    Panels,
    Playback,
    Queue,
    Search,
}

impl Group {
    pub fn title(self) -> &'static str {
        match self {
            Group::General => "General",
            Group::Movement => "Movement",
            Group::Panels => "Panels",
            Group::Playback => "Playback",
            Group::Queue => "Queue",
            Group::Search => "Search",
        }
    }
}

pub struct Binding {
    /// The keys, one press after the other: `gg` is two.
    pub keys: &'static [Key],
    /// How the help writes them.
    pub label: &'static str,
    pub action: Action,
    pub help: &'static str,
    pub group: Group,
}

const fn c(ch: char) -> Key {
    Key::plain(KeyCode::Char(ch))
}

const fn bind(
    keys: &'static [Key],
    label: &'static str,
    action: Action,
    help: &'static str,
    group: Group,
) -> Binding {
    Binding {
        keys,
        label,
        action,
        help,
        group,
    }
}

/// Every key of the interface. Several rows may have the same action (`j` and the arrow).
pub const BINDINGS: &[Binding] = &[
    bind(&[c('q')], "q", Action::Quit, "quit", Group::General),
    bind(
        &[Key::ctrl('c')],
        "Ctrl-c",
        Action::Quit,
        "quit",
        Group::General,
    ),
    bind(
        &[c('?')],
        "?",
        Action::ToggleHelp,
        "show or hide this help",
        Group::General,
    ),
    bind(
        &[Key::plain(KeyCode::Esc)],
        "Esc",
        Action::Escape,
        "close the help or cover, or leave a block selection",
        Group::General,
    ),
    bind(
        &[c('R')],
        "R",
        Action::Reconnect,
        "connect to the daemon now",
        Group::General,
    ),
    bind(&[c('j')], "j", Action::Down, "down", Group::Movement),
    bind(
        &[Key::plain(KeyCode::Down)],
        "Down",
        Action::Down,
        "down",
        Group::Movement,
    ),
    bind(&[c('k')], "k", Action::Up, "up", Group::Movement),
    bind(
        &[Key::plain(KeyCode::Up)],
        "Up",
        Action::Up,
        "up",
        Group::Movement,
    ),
    bind(
        &[c('g'), c('g')],
        "gg",
        Action::First,
        "first row",
        Group::Movement,
    ),
    bind(&[c('G')], "G", Action::Last, "last row", Group::Movement),
    bind(
        &[c('V')],
        "V",
        Action::Visual,
        "mark a block of rows (queue, search tracks); Esc leaves",
        Group::Movement,
    ),
    bind(
        &[Key::ctrl('d')],
        "Ctrl-d",
        Action::HalfPageDown,
        "half a page down",
        Group::Movement,
    ),
    bind(
        &[Key::ctrl('u')],
        "Ctrl-u",
        Action::HalfPageUp,
        "half a page up",
        Group::Movement,
    ),
    bind(
        &[Key::plain(KeyCode::Tab)],
        "Tab",
        Action::FocusNext,
        "next panel",
        Group::Panels,
    ),
    bind(
        &[c('h')],
        "h",
        Action::FocusSidebar,
        "go to the sidebar",
        Group::Panels,
    ),
    bind(
        &[Key::plain(KeyCode::Left)],
        "Left",
        Action::FocusSidebar,
        "go to the sidebar",
        Group::Panels,
    ),
    bind(
        &[c('l')],
        "l",
        Action::FocusMain,
        "go to the list",
        Group::Panels,
    ),
    bind(
        &[Key::plain(KeyCode::Right)],
        "Right",
        Action::FocusMain,
        "go to the list",
        Group::Panels,
    ),
    bind(
        &[Key::plain(KeyCode::Enter)],
        "Enter",
        Action::Activate,
        "open the section, or play the selected track",
        Group::Panels,
    ),
    bind(&[c('1')], "1", Action::Section(0), "Home", Group::Panels),
    bind(&[c('2')], "2", Action::Section(1), "Queue", Group::Panels),
    bind(&[c('3')], "3", Action::Section(2), "Search", Group::Panels),
    bind(&[c('4')], "4", Action::Section(3), "Library", Group::Panels),
    bind(&[c('5')], "5", Action::Section(4), "Lyrics", Group::Panels),
    bind(
        &[Key::plain(KeyCode::Char(' '))],
        "Space",
        Action::TogglePause,
        "play or pause",
        Group::Playback,
    ),
    bind(&[c('n')], "n", Action::Next, "next track", Group::Playback),
    bind(
        &[c('p')],
        "p",
        Action::Previous,
        "previous track",
        Group::Playback,
    ),
    bind(
        &[c('<')],
        "<",
        Action::SeekBack,
        "back 10 s",
        Group::Playback,
    ),
    bind(
        &[c('>')],
        ">",
        Action::SeekForward,
        "forward 10 s",
        Group::Playback,
    ),
    bind(
        &[c('+')],
        "+",
        Action::VolumeUp,
        "volume up",
        Group::Playback,
    ),
    bind(
        &[c('=')],
        "=",
        Action::VolumeUp,
        "volume up",
        Group::Playback,
    ),
    bind(
        &[c('-')],
        "-",
        Action::VolumeDown,
        "volume down",
        Group::Playback,
    ),
    bind(
        &[c('m')],
        "m",
        Action::ToggleMute,
        "mute or unmute",
        Group::Playback,
    ),
    bind(
        &[c('s')],
        "s",
        Action::ToggleShuffle,
        "shuffle on or off",
        Group::Playback,
    ),
    bind(
        &[c('c'), c('s')],
        "cs",
        Action::ShowNowPlayingCover,
        "show the current album cover",
        Group::Playback,
    ),
    bind(
        &[c('/')],
        "/",
        Action::StartSearch,
        "search TIDAL",
        Group::Search,
    ),
    bind(
        &[c(']')],
        "]",
        Action::TabNext,
        "next list of results",
        Group::Search,
    ),
    bind(
        &[c('[')],
        "[",
        Action::TabPrevious,
        "previous list of results",
        Group::Search,
    ),
    bind(
        &[c('a')],
        "a",
        Action::AddToQueue,
        "add the result to the end of the queue",
        Group::Search,
    ),
    bind(
        &[c('A')],
        "A",
        Action::AddNext,
        "add the result after the track playing",
        Group::Search,
    ),
    bind(
        &[c('o')],
        "o",
        Action::OpenRadio,
        "open the track's radio",
        Group::Search,
    ),
    bind(
        &[c('g'), c('a')],
        "ga",
        Action::OpenArtist,
        "open the artist of the track under the cursor",
        Group::Search,
    ),
    bind(
        &[c('g'), c('r')],
        "gr",
        Action::OpenAlbum,
        "open the album of the track under the cursor",
        Group::Search,
    ),
    bind(
        &[c('f'), c('a'), c('s')],
        "fas",
        Action::Favorite(phonia_ipc::CatalogKind::Tracks, true),
        "add the track to favorites",
        Group::Search,
    ),
    bind(
        &[c('f'), c('a'), c('r')],
        "far",
        Action::Favorite(phonia_ipc::CatalogKind::Albums, true),
        "add the album to favorites",
        Group::Search,
    ),
    bind(
        &[c('f'), c('a'), c('a')],
        "faa",
        Action::Favorite(phonia_ipc::CatalogKind::Artists, true),
        "add the artist to favorites",
        Group::Search,
    ),
    bind(
        &[c('f'), c('a'), c('l')],
        "fal",
        Action::Favorite(phonia_ipc::CatalogKind::Playlists, true),
        "add the playlist to favorites",
        Group::Search,
    ),
    bind(
        &[c('f'), c('d'), c('s')],
        "fds",
        Action::Favorite(phonia_ipc::CatalogKind::Tracks, false),
        "remove the track from favorites",
        Group::Search,
    ),
    bind(
        &[c('f'), c('d'), c('r')],
        "fdr",
        Action::Favorite(phonia_ipc::CatalogKind::Albums, false),
        "remove the album from favorites",
        Group::Search,
    ),
    bind(
        &[c('f'), c('d'), c('a')],
        "fda",
        Action::Favorite(phonia_ipc::CatalogKind::Artists, false),
        "remove the artist from favorites",
        Group::Search,
    ),
    bind(
        &[c('f'), c('d'), c('l')],
        "fdl",
        Action::Favorite(phonia_ipc::CatalogKind::Playlists, false),
        "remove the playlist from favorites",
        Group::Search,
    ),
    bind(
        &[Key::plain(KeyCode::Backspace)],
        "Backspace",
        Action::Back,
        "close an album or a playlist that is open (h does the same)",
        Group::Search,
    ),
    bind(
        &[c('d')],
        "d",
        Action::RemoveEntry,
        "remove the selected track",
        Group::Queue,
    ),
    bind(
        &[c('J')],
        "J",
        Action::MoveEntryDown,
        "move the selected track down",
        Group::Queue,
    ),
    bind(
        &[c('K')],
        "K",
        Action::MoveEntryUp,
        "move the selected track up",
        Group::Queue,
    ),
    bind(
        &[c('g'), c('c')],
        "gc",
        Action::GoCurrent,
        "go to the track playing",
        Group::Queue,
    ),
    bind(
        &[c('c'), c('c')],
        "cc",
        Action::ClearQueue,
        "clear the queue",
        Group::Queue,
    ),
    bind(
        &[c('r')],
        "r",
        Action::CycleRepeat,
        "repeat: off, all, one",
        Group::Playback,
    ),
    bind(
        &[c('O')],
        "O",
        Action::ToggleAutoplay,
        "autoplay on or off: fetch more from TIDAL when the queue runs dry",
        Group::Playback,
    ),
];

/// The keys that work while a search is being typed. They are not bindings (a printable key
/// there is just a character), so they are listed here, for the help to show them.
pub const TYPING: &[(&str, &str)] = &[
    ("Enter", "search"),
    ("Esc", "stop typing, keeping the text"),
    ("Left / Right", "move the cursor"),
    ("Home / Ctrl-a", "start of the line"),
    ("End / Ctrl-e", "end of the line"),
    ("Backspace / Delete", "delete a character"),
    ("Ctrl-w", "delete the word before the cursor"),
    ("Ctrl-u", "delete everything before the cursor"),
    ("Ctrl-c", "quit"),
];

/// What a key press turned into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolution {
    /// A binding is complete.
    Action(Action),
    /// The keys so far begin a longer binding (the first `g` of `gg`): wait for the next.
    Pending,
    /// Nothing starts with these keys.
    None,
}

/// Looks up `pending` (the keys already pressed and waiting) followed by `key`.
pub fn resolve(pending: &[Key], key: Key) -> Resolution {
    let mut typed = pending.to_vec();
    typed.push(key);
    let mut longer = false;
    for binding in BINDINGS {
        if binding.keys == typed.as_slice() {
            return Resolution::Action(binding.action);
        }
        longer |= binding.keys.starts_with(&typed);
    }
    if longer {
        Resolution::Pending
    } else {
        Resolution::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_single_key_resolves_at_once() {
        assert_eq!(resolve(&[], c('j')), Resolution::Action(Action::Down));
        assert_eq!(resolve(&[], c('G')), Resolution::Action(Action::Last));
        assert_eq!(
            resolve(&[], Key::ctrl('d')),
            Resolution::Action(Action::HalfPageDown)
        );
    }

    #[test]
    fn gg_waits_for_the_second_g() {
        assert_eq!(resolve(&[], c('g')), Resolution::Pending);
        assert_eq!(
            resolve(&[c('g')], c('g')),
            Resolution::Action(Action::First)
        );
        assert_eq!(resolve(&[c('g')], c('x')), Resolution::None);
    }

    #[test]
    fn gr_opens_the_album() {
        assert_eq!(
            resolve(&[c('g')], c('r')),
            Resolution::Action(Action::OpenAlbum)
        );
    }

    #[test]
    fn ga_opens_the_artist() {
        assert_eq!(
            resolve(&[c('g')], c('a')),
            Resolution::Action(Action::OpenArtist)
        );
    }

    #[test]
    fn f_then_a_or_d_wait_for_a_third_key_and_resolve_all_four_kinds() {
        use phonia_ipc::CatalogKind::{Albums, Artists, Playlists, Tracks};

        assert_eq!(resolve(&[], c('f')), Resolution::Pending);
        assert_eq!(resolve(&[c('f')], c('a')), Resolution::Pending);
        assert_eq!(resolve(&[c('f')], c('d')), Resolution::Pending);

        assert_eq!(
            resolve(&[c('f'), c('a')], c('s')),
            Resolution::Action(Action::Favorite(Tracks, true))
        );
        assert_eq!(
            resolve(&[c('f'), c('a')], c('r')),
            Resolution::Action(Action::Favorite(Albums, true))
        );
        assert_eq!(
            resolve(&[c('f'), c('a')], c('a')),
            Resolution::Action(Action::Favorite(Artists, true))
        );
        assert_eq!(
            resolve(&[c('f'), c('a')], c('l')),
            Resolution::Action(Action::Favorite(Playlists, true))
        );
        assert_eq!(resolve(&[c('f'), c('a')], c('x')), Resolution::None);

        assert_eq!(
            resolve(&[c('f'), c('d')], c('s')),
            Resolution::Action(Action::Favorite(Tracks, false))
        );
        assert_eq!(
            resolve(&[c('f'), c('d')], c('r')),
            Resolution::Action(Action::Favorite(Albums, false))
        );
        assert_eq!(
            resolve(&[c('f'), c('d')], c('a')),
            Resolution::Action(Action::Favorite(Artists, false))
        );
        assert_eq!(
            resolve(&[c('f'), c('d')], c('l')),
            Resolution::Action(Action::Favorite(Playlists, false))
        );
        assert_eq!(resolve(&[c('f'), c('d')], c('x')), Resolution::None);

        assert_eq!(resolve(&[c('f')], c('x')), Resolution::None);
    }

    #[test]
    fn plain_a_and_d_still_control_the_queue() {
        assert_eq!(resolve(&[], c('a')), Resolution::Action(Action::AddToQueue));
        assert_eq!(
            resolve(&[], c('d')),
            Resolution::Action(Action::RemoveEntry)
        );
    }

    #[test]
    fn an_unbound_key_resolves_to_nothing() {
        assert_eq!(resolve(&[], c('x')), Resolution::None);
        assert_eq!(resolve(&[], Key::ctrl('q')), Resolution::None);
        assert_eq!(resolve(&[], Key::plain(KeyCode::F(5))), Resolution::None);
    }

    #[test]
    fn a_key_with_control_is_not_the_same_key_without_it() {
        assert_ne!(resolve(&[], Key::ctrl('c')), resolve(&[], c('c')));
    }

    #[test]
    fn shift_is_ignored_because_the_letter_already_carries_it() {
        let event = KeyEvent::new(KeyCode::Char('G'), KeyModifiers::SHIFT);
        assert_eq!(
            resolve(&[], Key::from_event(event)),
            Resolution::Action(Action::Last)
        );
    }

    #[test]
    fn capital_v_marks_a_block_even_when_the_terminal_reports_shift() {
        let event = KeyEvent::new(KeyCode::Char('V'), KeyModifiers::SHIFT);
        assert_eq!(
            resolve(&[], Key::from_event(event)),
            Resolution::Action(Action::Visual)
        );
    }

    #[test]
    fn no_two_bindings_share_keys_and_none_is_the_start_of_another() {
        for (i, a) in BINDINGS.iter().enumerate() {
            for b in &BINDINGS[i + 1..] {
                assert!(
                    !a.keys.starts_with(b.keys) && !b.keys.starts_with(a.keys),
                    "{} and {} clash",
                    a.label,
                    b.label
                );
            }
        }
    }
}
