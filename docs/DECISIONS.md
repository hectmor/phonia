# Decisions

Why phonia is built the way it is, in the order the decisions were made. Each
entry is short on purpose: enough for an auditor — human or model — to see
what was chosen, what the alternative was, and why, without reading the pull
request that implemented it. This file is only *why*. Its companions are
[`../ROADMAP.md`](../ROADMAP.md) for *what* is done,
[`../CONTRIBUTING.md`](../CONTRIBUTING.md) for *how* the project is worked on,
and the [README](../README.md) for what phonia is at all.

New entries go at the bottom, dated, as decisions are made — not batched up
afterwards. A decision that gets revisited gets a new entry saying so; old
entries are never edited to hide that something changed.

## 2026-09-19 — One dedicated audio thread, driven by messages

The playback engine runs on its own OS thread, not inside the async runtime:
ALSA's blocking writes and exact timing needs do not mix well with an
executor that is also doing network I/O. The engine is a small state machine
fed by a channel, and position is reported as *heard* position (frames
written minus the device's own reported delay), not frames handed to it,
so a paused or about-to-underrun stream is not misreported as further along
than it is. (#10)

## 2026-09-21 — The queue lives in memory, not on disk

Shuffle and repeat are computed over an in-memory list built from what was
added; nothing is persisted across a restart of the daemon. Persistence is
real work (what to do with a TIDAL track whose availability changed, a local
file that moved) and is its own later issue (#37), not bundled into getting
a queue working at all. (#11)

## 2026-09-23 — IPC: newline-delimited JSON over a Unix socket, `major.minor` versioned

Simple enough to speak by hand with `socat` for debugging, and to give every
client (the CLI, the TUI, anything else) the same protocol crate
(`phonia-ipc`) without any of them depending on ALSA or the TIDAL session.
Versioning is `major.minor`; a minor version only ever *adds* fields,
requests, events or enum variants (never removes or renames), and unknown
ones deserialize to an explicit "unknown" rather than failing, so an older
client survives talking to a newer daemon and vice versa. As of this writing
the protocol has reached 1.6 without a single tagged release of phonia
existing yet — see the note under 2026-09-27 below. (#12)

## 2026-09-23 — The DAC is reserved, and given back, not held hostage

Exclusive (bit-perfect) mode asks for the card with the desktop's own
`org.freedesktop.ReserveDevice1` D-Bus convention, the same one PipeWire and
PulseAudio already use to hand cards to each other — so phonia is a well-behaved
citizen of the same negotiation, not a special case. It gives the device back
on pause (after a configurable delay), on an explicit release, and when
something else asks for it; it takes it again on resume. (#13)

## 2026-09-23 — The TIDAL session lives in the desktop keyring by default

Refresh tokens are secrets; the desktop's own Secret Service (through `zbus`)
is where a Linux desktop already expects them to live, with a file-based
store as an explicit, documented fallback for a headless daemon with no
keyring. Migration from an older plain-file store is automatic and one-way.
(#15)

## 2026-09-24 — Shared mode is explicitly *not* bit-perfect, and says so

Exclusive mode (a card phonia owns outright) is bit-perfect by construction;
shared mode (through PipeWire's PulseAudio-compatible protocol, via the
`pulseaudio` crate rather than linking `libpipewire` or `libpulse`) mixes and
can resample, and reaches anything the desktop can reach, Bluetooth included.
The interface never blurs this: a route is always labelled with which one it
is, and the README documents the trade-off plainly rather than only in code
comments. (#14)

## 2026-09-23 — A device is named by its card *id*, not its number

ALSA numbers cards in discovery order, which is not stable across a reboot or
a USB replug. The config file and `--device` take `hw:DS2,0`-style names
(`phonia devices` prints them), resolved to the current number each time a
card is opened, so a long-running daemon keeps working after the DAC is
unplugged and plugged back in under a different number. (#16)

## 2026-09-26 — Gapless: prefetch and an exact-sample join, not a reopen

The next track is opened ahead of time (a configurable lead) while the
current one is still playing, and the join at end-of-track writes the next
track's first sample immediately after the last one, with no drain, no flush
and no reopen in the common case (same format, no output change). This was
verified bit-exact against a real TIDAL album over an ALSA loopback
(`snd-aloop`), not only with synthetic fixtures. A format change, an output
that changed, or a track that failed to prefetch each fall back to the
ordinary drain-and-reopen path; none of that is gapless, and it is not meant
to be. (#27)

## 2026-09-26 — Quality is tiered, floored, and falls back on its own

Tiers are `hires > lossless > high > low`; `tidal.min_quality` (default
`lossless`) is a floor the daemon will not play below without being told to.
TIDAL's own silent downgrade (answering a lower tier than asked) is accepted
above the floor and reported; an HTTP 4xx or an unreadable manifest is
retried one tier down (never on a network error, a timeout, or a 5xx, so an
outage is never mistaken for a quality problem). The best tier can be changed
while the daemon runs, over IPC, without a restart. AAC (`high`/`low`) is not
decoded yet — that is an explicit, optional, not-yet-started part of the same
issue, since nothing so far has needed it. (#29)

## 2026-09-26 — The TUI depends only on `phonia-ipc`, never on `phonia-core`

The terminal interface is a client like any other: it never touches ALSA,
`zbus`, or the TIDAL session directly, only the wire protocol. This is
enforced by the crate graph, not just convention (`cargo tree -p phonia-tui`
has no ALSA in it), so the TUI builds and its logic is tested without any
audio hardware, a D-Bus daemon, or a network connection. (#17, #18)

## 2026-09-26 — The TUI is a small Elm: pure `update`, pure `view`, one loop at the edge

`app::update(state, msg) -> Effects` and `view::draw(state, frame)` are both
pure functions, tested with plain values and ratatui's `TestBackend`; only
the outermost run loop touches the real terminal or a real socket. Requests
that need their answer carry a `Tag`; a `generation` (search) or a per-view
`serial` (an opened album, playlist or artist page) tells a late answer to
something no longer current apart from one that still matters, so a slow
network reply can never clobber a newer screen. (#18, #19, #20)

## 2026-09-26 — Colors: the terminal's own 16, true color deferred on purpose

Every color the TUI uses lives in one `theme.rs` module and is one of the
terminal's own 16 ANSI colors, so the interface follows whatever palette the
person already has (solarized, gruvbox, the default) instead of imposing one,
and `NO_COLOR` is honored. True color (and pulling colors from an album's
cover) is an explicit, deferred option for the *end* of the TUI work, once
covers (#24) make it worth having — a decision the project owner made
explicitly, not an oversight.

## 2026-09-27 — TIDAL browsing (search, an album, an artist, the library) is served by the daemon

The alternative was letting the TUI process talk to TIDAL directly, since
`tidlers` (the TIDAL client library) already exists as a dependency. That was
rejected: it would have pulled `phonia-core` (and so ALSA, `zbus`, the
keyring) into the TUI, given the interface a second, independent holder of
the TIDAL session and its token refresh, and meant any *other* future client
(an MPRIS bridge, an agent) would have to reimplement browsing on its own.
Instead the daemon owns the catalog behind new IPC requests, and the wire
types are the protocol's own (`TrackSummary`, `AlbumSummary`, ...), not
`tidlers`' types serialized directly — so `tidlers` (or its bugs) can change
without changing what a client sees. A related, narrower decision: those
requests bypass `tidlers`' own search, favorites and listing calls entirely
and speak TIDAL's v1 API with plain HTTP through the same authenticated
session, because `tidlers`' types make fields required that TIDAL sometimes
omits (failing a whole search over one missing field), and its favorites
calls carry a parameter-name typo (`ofset`) that breaks paging past the first
page. Only an item's id is ever required on this side; an item that cannot be
read is left out of its page instead of failing it. (#19, #20, #21)

## 2026-09-27 — Protocol versioning has not needed a major bump, or even much minor discipline, yet

Every addition since 1.3 (gapless, quality, the whole catalog) has been
additive under whatever minor version was current, on the reasoning that no
version of phonia has ever been tagged or released, so there is no real
consumer yet to break. This is a conscious deferral, not an oversight: real
release discipline (a changelog, a policy for when 1.x becomes 2.0) is
expected to be worked out before Phase 5 packaging (#43, #44), not before
then.

## 2026-09-28 — Adding or removing TIDAL favorites is out of scope for #21

Issue #21 asks to *show* the library (favorite tracks and albums, the
person's own playlists); changing what is favorited is left for a later,
separate issue, once showing the library has landed and the shape of that
interaction can be judged against how it is actually used.

## 2026-09-30 — The library's remaining shape: protocol, ownership, and ordering

The rest of Opus's #21 plan, approved together with the item above:

- **Protocol.** No new capability: the library lives under the existing
  `catalog` one. `CatalogRef::FavoriteTracks` and `AlbumListRef::FavoriteAlbums`
  extend the existing paged `tracks`/`albums` requests (and `queue_add_from`)
  rather than inventing new ones, since an artist's top tracks and albums
  already page the exact same way. A playlist listing had no request to
  extend, so it gets its own: a new `PlaylistListRef` (currently just `Mine`)
  behind `Request::Playlists`/`Payload::Playlists`. `Request::Library` answers
  the first page of all three at once, the same shape `Request::Artist`
  already uses for its bio, top tracks, albums and singles together.
- **"Your playlists" means only the ones you created**, not ones you follow.
  `/users/{id}/playlists` is asked for the same as before, but every entry's
  creator id is compared to the logged-in user's own; a playlist with a
  different creator (or none) is left out. (#95)
- **Favorites are asked for newest first** (`order=DATE&orderDirection=DESC`),
  since that is what someone paging their own library actually wants to see
  first, and TIDAL's API supports the parameter for this endpoint.
- **Enter on a favorite track plays just that track**, not the whole list
  queued at once — unlike an album or a playlist, a favorites list has no
  natural queue order and can run into the thousands, so queuing it whole by
  accident would be a much easier way to end up with an unwanted, huge queue.
  (TUI-side; lands with #21's fourth pull request.)

Verified against the real TIDAL API with this account's login: favorite
albums came back correctly (2 of 2); this account has no favorite tracks or
own playlists right now, and `/users/{id}/playlists` was confirmed to answer
a genuine paged `{"totalNumberOfItems":0,...}` — a real field `tidlers`'s
own `UserPlaylistsResponse` model doesn't capture at all, so this would have
gone unnoticed without checking the raw response directly. (#95, #96)

## 2026-09-30 — The library's TUI section gets its own stack, not a shared one

Opening a favorite album or a playlist needed the exact same "push a view,
ask for its tracks" machinery the album and artist views from #20 already
have (`browse::Stack`, `browse::View`), and it was already written as a
reusable, section-agnostic type — nothing about it named search. So rather
than have the library reuse `search_views` (which would tangle two unrelated
things: closing an album opened from a search result would have also had to
know not to disturb one opened from the library, and vice versa), the TUI
state gets a second, independent `library_views: Stack`, and every place
that used to hardcode `state.search_views` now asks a small helper for
"whichever stack the current section owns," `search_views` or
`library_views`. A response to a request still finds its view by checking
both stacks by serial, regardless of which section the person has since
moved to, the same principle the serial/generation staleness scheme
elsewhere already follows.

Building this also surfaced a real, pre-existing bug, unrelated to the
library itself: moving the cursor inside an already-opened album, playlist
or artist page (with `j`/`k`/`gg`/`G`, away from the point where the next
page gets fetched) never told the render loop to repaint, because the
before/after check `apply()` uses to decide whether to redraw did not look
at the cursor of whatever was open on top of the stack — only at which view
was open, not where in it. The same check now also compares that cursor
(wrapped in a small `Snapshot` struct in place of the ad hoc tuple it grew
out of), fixed for the library and for search alike; a regression test
against the search-side case (opening an album, moving within it) is what
caught it, since it is the code path both sections now share. (#98)

## 2026-10-01 — Covers: the TUI fetches and decodes them itself, from TIDAL's public CDN

Issue #24 (the last of Phase 2) needed a real architectural call before any
code: does the daemon hand the TUI an image's bytes, or just enough to get
them itself? Opus's plan, approved as written:

- **TIDAL's image CDN needs no login**, confirmed directly: a plain,
  unauthenticated GET to `https://resources.tidal.com/images/<id with
  dashes turned into slashes>/<size>x<size>.jpg` serves a real cover or
  picture. Only a handful of fixed sizes exist per kind of artwork (not an
  arbitrary one); asking for any other is a 404/403.
- **The daemon's only job is the id**, not a URL and not bytes: `Album.cover`,
  `Artist.picture`, `Playlist.cover` (from TIDAL's `squareImage`, the
  rectangular `image` is not used) ride along on the wire types that already
  exist, as plain `Option<String>` ids, additive under protocol 1.6 like
  everything since #19.
- **`phonia_ipc::image::url(kind, id, min_px)`** turns an id into the actual
  URL, picking the smallest of that kind's fixed sizes that is at least
  `min_px` (or the largest there is, if none is big enough) — a pure
  function any client can call once it knows what size it needs.
- **The TUI fetches and decodes the JPEG itself**, rather than the daemon
  proxying the bytes over the socket. This refines, not reverses, the #19
  decision that the catalog is served by the daemon: that decision was
  about owning the *TIDAL session*, so a client never needs one of its own;
  the image CDN needs no session at all. Meanwhile encoding a cover for a
  terminal's specific graphics protocol depends on that terminal's cell
  pixel size, which only the TUI knows — so the `image`/`ratatui-image`
  dependency has to live there regardless of who fetches the bytes, and a
  daemon proxy would only add cost (base64 JPEG inside a protocol that has
  never carried binary payloads, a second network hop, a cache in the
  daemon) for no real gain. A future MPRIS bridge wants a URL
  (`mpris:artUrl`) anyway, not bytes, which the id-on-the-wire shape gives
  for free.
- **True color stays a separate follow-up, not part of #24.** An image
  rendered through a real graphics protocol brings its own pixels
  regardless of the interface's own palette; only the "halfblocks" fallback
  (no Kitty/Sixel/iTerm2, used only when `COLORTERM` says true color is
  available) touches that question at all, and only inside the image's own
  cells. Taking the TUI's *own* accent colors from a cover (TIDAL's
  `vibrantColor`) changes how the whole interface looks for every album —
  a product decision of its own, not a dependency of showing a picture.

Verified against the real CDN with this account's own real ids (an album
cover and an artist picture, both confirmed via the earlier catalog work):
every size `phonia_ipc::image::Kind` claims for `AlbumCover` and
`ArtistPicture` is genuinely served, and one size past the largest claimed
genuinely is not — the size lists are not guesses. `PlaylistCover`'s sizes
(TIDAL's other clients' own choices) are not yet confirmed the same way,
for lack of a playlist on this account. (#99, #100)

## 2026-10-01 — Covers: the two new dependencies, pared down, and a PR split adjustment

`ratatui-image` and `image`, added to `phonia-tui` with their defaults
turned off:

- `ratatui-image`'s own default features (`chafa-dyn`, on by default) link
  the C library `libchafa` through `pkg-config` — a system dependency this
  project otherwise has none of on the terminal side, and not needed for
  any of the four protocols actually drawn with (Kitty, Sixel, iTerm2,
  halfblocks). Enabled instead: only `crossterm`, the backend this project
  already uses.
- `image`'s own defaults bring in several decoders this project has no use
  for (AVIF's `ravif`/`rav1e` by far the heaviest), since TIDAL serves
  covers as JPEG only. Enabled instead: only `jpeg`. (`ratatui-image`'s own
  dependency on `image` separately asks for `png`, unconditionally, for its
  iTerm2 encoder; Cargo's feature unification means `png` and `flate2` are
  pulled in by that regardless of what `phonia-tui` itself asks for.)

A clean build of `phonia-tui` with both new dependencies, from nothing:
about 24 s wall clock on this machine. No ALSA, zbus or keyring dependency
was pulled in — `cargo tree -p phonia-tui` confirms the TUI's own dependency
boundary (#19, 2026-09-27) still holds; the one new thing it reaches on its
own is the network, for the CDN, nothing else.

One deliberate split adjustment from the approved plan: part 3 (this one)
ships the two dependencies and the fetch/decode/encode pipeline
(`graphics.rs`, `covers.rs`), fully unit-tested on their own, but does
**not** wire them into the run loop (the `--covers` flag, querying the
terminal at startup, the channel a fetch answers on) the way the plan's own
PR 3 described. There is nothing yet to ask either one for a cover — that
is part 4 — so wiring them to nothing to exercise live would have been
speculative, churn to redo once part 4 actually needed something different.
Folding that wiring into part 4, its first real caller, keeps every PR
compiling and testing green with no unused plumbing, the same discipline
already applied throughout #19–#21.

## 2026-10-01 — The first cover: an opened album's or playlist's header, and how it is laid out

The first visible part of #24: an opened album's or playlist's header shows
its cover beside the title, copyright and track count that were already
there. A few decisions this needed:

- **The layout never jumps.** Whether a cover's space is reserved depends
  only on things known the instant the header is about to draw — a picker
  exists (covers are not off, and one was detected), the item actually has
  a cover id, and the header's own area is big enough — never on whether
  the image has actually finished fetching. A cover still loading, or one
  that failed, leaves that same reserved rectangle blank; it is filled in,
  without reflowing anything else, the moment it is ready. Getting this
  gate exactly right mattered: an early version reserved the space whenever
  a picker existed, regardless of whether the item had a cover id at all,
  which would have shown a blank gap forever next to anything TIDAL has no
  artwork for. A regression test (`with_covers_off_or_no_cover_id_the_layout_is_exactly_as_before`)
  pins the fix: that case must lay out byte-for-byte like covers never
  existed.
- **The size:** a third of the header's own height, clamped to 6–12 rows,
  with the width computed from the terminal's reported font size so the
  image comes out square in pixels, not just in character cells (usually
  about twice as tall as wide). Below a minimum, or with no room left for
  the header's text beside it, no cover shows at all rather than a
  cramped one.
- **`Covers` owns the `Picker`,** not a separate parameter threaded
  alongside it: both are one resource for drawing, so `view::draw` only
  grows the one new parameter it needs. A `None` picker (covers off, or
  none detected) and "nothing to show a cover of" are kept as two different
  reasons for the same visible outcome (no cover), so a future case that
  can tell them apart (a settings line explaining why, say) is free to.
- **The run loop's own cover-fetching** (`--covers`, querying the terminal
  once via `graphics::setup` right after entering the alternate screen,
  and a fetch's result arriving on its own channel) is not modeled as an
  `app::Msg`: a fetch finishing redraws directly, the same reasoning that
  keeps `Covers` itself out of `app::State` (2026-10-01, the part 3 entry
  above). The main panel's own area, needed to decide how big a cover to
  ask for, is approximated from the terminal's raw size rather than
  threading the exact bordered, inner area out of the view layer into the
  run loop: close enough to pick a sane request size, not required to be
  exact, and avoids a second, parallel way to compute layout.

## 2026-10-01 — The second cover: an artist's picture, and generalizing "what has a cover"

An opened artist's page shows its picture the same way an opened album's or
playlist's header shows its cover — same reservation rule, same fallback —
but an artist is not a `Header` (only an album or a playlist is), so
deciding "what cover does the thing on top of the stack have" had to stop
being header-specific: `State::open_header() -> Option<&Header>` became
`State::open_cover() -> Option<(image::Kind, &str)>`, which an `ArtistView`
answers from its own new `picture` field (known from the search result that
opened it, the same way its name already was, and refreshed once the full
artist loads) and a `TrackListView` still answers from its `Header`. The
drawing side (`view/browse.rs`) is unaffected, since it already had the
specific view in hand either way; only `covers::wanted`, which has to work
from `app::State` alone before anything is drawn, needed the more general
shape.

The artist page's tabs row stays full width, under the picture and the
header text alike, rather than squeezed beside the picture the way the
header text is: a navigation row split in two beside an image would read
oddly, where an album's copyright and track count reading next to its own
cover does not.

The album cover's own first draft reserved space whenever a picker existed,
regardless of whether the item had a cover id at all (see the entry just
above) — this one was written to require an actual picture id from the
start, and `an_artist_with_no_picture_or_with_covers_off_lays_out_as_before`
pins that it does.

## 2026-10-01 — The now-playing track's cover reaches the wire, ahead of drawing it

Part 6 of 7 carries a cover id for the *track that is actually playing*,
not just for an opened album, playlist or artist page, all the way from
TIDAL to the wire — with nothing drawn from it yet (that is part 7). Doing
this as its own PR, ahead of any TUI rendering code that uses it, follows
the same "every PR compiles, nothing speculative" rule as folding the run
loop's wiring into part 4 rather than part 3: the data plumbing and the
drawing are two independently reviewable, independently testable changes,
and the plumbing does not need the drawing to exist first to be correct.

The id travels the same path the title and the duration already do:
`SourceInfo` (what describing a source learns before it plays),
`TrackMeta` (what the engine reports once it is loaded or playing), and
`QueueTrack`/`QueueItem` (what the queue remembers about an entry) each
grew a `cover: Option<String>` field, additive under IPC 1.6 like every
other field #24 has added. `TidalOpener::describe` and `TidalOpener::open`
populate it from `tidlers`'s own `Track.album.cover` and
`phonia_core::catalog::AlbumRef.cover` respectively — the same field
`phonia-core`'s own catalog types gained in part 1 (2026-10-01, "Covers:
the TUI fetches and decodes them itself") for album/playlist headers; a
local file always has `None`.
`phoniad`'s `queue_add_from` (adding a whole album or playlist at once,
where the listing already carries each track's album cover) and
`queue_add` (adding tracks one at a time, resolved through `describe`)
both fill it the same way title and duration already were — the
`Accepted` tuple internal to `daemon.rs` grew a matching field rather than
inventing a second shape for "a track on its way into the queue."

One extra wrinkle this part surfaced: `Queue::open_entry` fills in a
loaded track's title and duration from what the queue already knew,
*only if the opener itself did not report one* (`loaded.meta.title =
loaded.meta.title.or(item.track.title)`, and the same for duration) — a
track opened fresh always knows its own cover from TIDAL already, so the
same `.or()` pattern was the natural fit for `cover` too, rather than a
special case.

## 2026-10-01 — The last cover: the now-playing track, above the Queue section's list

Part 7 of 7, the last of #24's plan: the Queue section's own panel shows
the currently playing track's album cover the same way an opened album's
or playlist's header, or an opened artist's page, shows theirs — the same
reservation rule (space is reserved only when a picker exists, the
daemon's last-reported track has a cover id, and the panel is big enough;
never on whether the fetch has actually finished), the same `cover_size`
formula, the same fallback to no cover at all rather than a layout that
could jump.

Fitting this into the existing shape took two small generalizations,
both in favor of reusing what #24 already built rather than parallel
code paths:

- **`app::State::open_cover`**, which already answered "what does the main
  panel's current section want to show a cover of" for the search and
  library sections' stacks, grew a third arm for `Section::Queue`: the
  daemon's last-reported `status.track.cover`, as a `Kind::AlbumCover`
  (it *is* one — a track's own album cover — regardless of whether the
  track came from a search result, the library, or a bare `queue add
  tidal:<id>`). This one function already drives the run loop's own
  proactive fetching (`covers::wanted`, called from `lib.rs` after every
  state update), so the Queue section's cover is fetched the same way,
  with no separate wiring needed there.
- **`covers::track_cover_url`**, a third URL-builder alongside `cover_url`
  (for a `Header`) and `picture_url` (for an artist), taking a raw
  `Option<&str>` cover id the same way `picture_url` does, since "the
  now-playing track" has no header or view type of its own to read a
  `cover()` method from — it is just whatever `phonia_ipc::Status::track`
  says right now.

The drawing itself (`view::draw_queue`, replacing the Queue section's old
inline `(title, lines)` match in `draw_main`) follows `browse.rs`'s own
layout exactly: a reserved rectangle at the top-left for the cover, the
track's name (and its quality tier, when it is streamed from TIDAL) beside
it, and the queue's list filling the rest — restructured, like the search
and library sections already were, so the panel's block is rendered once
in `draw_main` and the inner area is handed down, rather than building the
whole bordered `Paragraph` in one call the way the old Queue-only code
did.

`#24` is now code-complete: all 7 parts merged (#99–#105). True color
stays deliberately out of scope, same as every entry above has said.

## 2026-10-02 — #25/#26: live `HwParams` probing, no cache, refuse-not-resample

Phase 2 closed (tagged `v0.2.0`). Opus planned #25 (DAC capability
detection) and #26 (per-track sample rate switching) together, since a
read-only investigation first found they are two sides of one mechanism,
not two independent features — both issues' GitHub bodies were one-liners,
scoped properly here the same way every Phase 3+ issue is meant to be.

**What already existed, found before any design work started:** the
engine already reopens the sink whenever a track's `SourceSpec` differs
from the one currently open (`start_track`/`open_sink`/`join_next` in
`engine/audio_thread.rs`), tested against `FakeSinkFactory`. So #26's
literal ask ("reopen the PCM when rate/format changes") was mostly already
true. Two real gaps were found instead: `AlsaSink::open` picks a format by
trying a hardcoded priority list against the device and asks for the
track's exact rate on faith, with no idea beforehand whether either will
work, so a mismatch surfaces as a raw ALSA `EINVAL` rather than a clear
refusal (the existing post-hoc "does not support N Hz" read-back check
almost never fires — `HwParams::set_rate(_, ValueOr::Nearest)` actually
requests an exact rate under the hood, so the real failure happens
earlier); and a track whose open failed was never reported to clients as
`TrackEnded { Failed }`, only as a bare `Event::Error`, which is a bug
unrelated to either issue's literal ask, found along the way and fixed in
part 3.

**The design, approved as follows:**

- **Live `HwParams` probing, on the PCM already being opened, decides
  everything** — not parsing `/proc/asound/cardN/stream0` as #25's own
  wording suggests. `stream0` is USB-only (HDA and HDMI cards have none),
  describes the device before kernel quirks are applied, and knows nothing
  about live state (another substream holding the rate, a DAC replugged as
  a different model); live probing is exactly what ALSA will enforce on
  this open, costs on the order of microseconds, and needs no extra
  reservation since the PCM is already open for the real attempt. `stream0`
  is kept as a passive, read-without-opening-the-device extra (part 4,
  `phonia devices`), since it is the only way to show *something* about a
  USB DAC's capabilities without taking it from PipeWire first — it never
  drives a decision.
- **No persisted or cross-open capability cache.** A cache would only help
  an engine pre-check or a closed-device display, and it would go stale in
  exactly the cases live probing handles for free (a replug, a different
  DAC with the same configured id, a rate another substream has locked).
  Probing at daemon startup was also rejected: it would mean reserving the
  DAC from the desktop before anything needs to play, which contradicts
  the 2026-09-23 "given back, not held hostage" reservation decision.
- **No engine-level pre-check either** (a `SinkFactory::check(spec)` a
  prefetched track's readiness could consult before committing to it was
  considered and rejected): the outcome would be identical to refusing
  inside `AlsaSink::open` itself (the current track still plays to its end,
  the next one is still refused), it would need the cache just rejected,
  and it adds a second path that could disagree with the real open. The
  only real gain, an earlier warning, belongs with #28 if anyone wants it.
- **The policy stays bit-perfect-or-refuse in exclusive mode.** Padding a
  source into a wider lossless container (16-bit into `S24_3LE`/`S32LE`,
  which already happened for 24-into-32) is not resampling and is fine;
  generalized here to "any container with at least as many significant
  bits as the source," which also makes a 20-bit FLAC playable on more
  DACs. Changing the *rate*, or truncating *depth*, is not attempted —
  shared mode remains the one deliberate, clearly-labelled exception, and
  is out of scope for both issues entirely (`SharedSinkFactory` already
  lets PipeWire resample to whatever the real sink runs at, and always
  reports itself as not bit-perfect). What improves is the refusal
  *message*: precise, informed by what the device was just found to
  accept, naming the shared-mode escape hatch, instead of a raw ALSA
  errno or a silent wrong-rate guess.
- **A refused track stops playback**, like every other failure today,
  rather than skipping to the next queue entry — skipping would need loop
  guards against `repeat: one` and against a queue where every remaining
  track is unplayable on this DAC, which stopping avoids needing at all.
- **`catalog.rs`'s `bit_perfect: true` for every exclusive card stays as
  it is.** Under refuse-not-resample, an exclusive card genuinely either
  plays bit-perfect or does not play at all, so the flag already describes
  that route honestly; there is no way to measure it passively without
  taking the card from PipeWire, so a doc comment is the only change.
  Separately, the person noted a future product wish for phonia to play on
  any output device, bit-perfect only once a real DAC is actually in use —
  which this project's shared/exclusive split already is; worth revisiting
  if an "automatic output selection" issue is ever filed, but it changes
  nothing here.
- **No IPC changes in #25/#26.** Device capabilities and a structured
  "unsupported format" error code are left for #28 (signal path indicator
  in the TUI), the natural seam: `AlsaSink` will hold its probed
  `Capabilities`, so `report()` can attach them to `SinkReport` once #28
  wants to show them.

**PR split (4 parts, all approved up front, folded into the plan rather
than discovered part by part the way #24's was — the investigation this
time was thorough enough that no mid-plan deviation was expected):** part
1, `output/caps.rs` (pure types: `SampleFormat`, `Capabilities`,
`probe_with`) plus a real `probe` in `output/alsa.rs` and `probe-device`
rewritten on top of it (also fixing it to disable resampling before
probing, which it never did before — on a `plughw:`/`default` device it
was reporting "yes" to everything, since the plug layer was silently
converting under it); no playback behavior change. Part 2: `caps::choose`
and a typed `Unsupported` error, `AlsaSink::open` rewritten to probe
before committing hw_params and refuse precisely when nothing fits (the
old hardcoded `pick_format` retired). Part 3: the engine emits
`TrackEnded { Failed }` for a track whose open failed (the bug above).
Part 4: `phonia devices` gains a passive per-USB-card line parsed from
`stream0`.

**Verification:** the development machine's Fosi Audio DS2 accepts every
rate TIDAL serves in `S16_LE`, `S24_3LE` and `S32_LE` (not `S24_LE`) —
confirmed two ways, both while the DAC was freed from PipeWire by hand
(`pactl set-card-profile ... off`, restored after): the rewritten
`phonia probe-device` CLI, and a new `#[ignore]`d test
(`hardware_capabilities`, following the existing `hardware_pause_resume_*`
test's own pattern exactly — `PHONIA_TEST_DEVICE`, run by hand, never in
CI). Because this DAC accepts everything TIDAL can send it, the *refusal*
path cannot be exercised against real hardware and is covered by unit
tests (`caps.rs`'s own suite, joint rate/format constraints modelled with
fake closures) and, in part 3, engine tests against a refusing fake sink.

## 2026-10-02 — #25 part 2: `AlsaSink::open` probes before it commits, and refuses precisely

`caps::choose(source, &capabilities) -> Result<SampleFormat, Missing>`
picks the tightest lossless container a device actually offers at a
track's exact rate, replacing the old `pick_format`, which just tried a
hardcoded priority list against the device with no idea beforehand
whether any of it would work. `Missing` is one of `Depth` (the source's
own bit depth is not 1–32 bits: not a device limitation at all),
`Channels`, `Rate`, or `DepthAtRate { offered }` (the rate is accepted,
but every format offered there is narrower than the source needs) —
checked in that order, since an invalid depth is wrong regardless of any
device, and a depth that doesn't fit at an otherwise-accepted rate is the
most specific thing to say. A typed `Unsupported` error (device, source,
`Missing`, and the `Capabilities` that produced the verdict) carries
enough to format a precise message naming exactly what the device offers
instead of a bare refusal, e.g. "hw:0,0 (DS2) cannot play 352800 Hz
natively; for 24-bit audio it can do 44100, ..., 192000 Hz. phonia does
not resample in exclusive mode; to hear it resampled, play through the
sound server (`phonia ctl output set shared:default`)."

`AlsaSink::open`'s new order: set access and disable resampling, probe
the device's real capabilities (the track's own rate is added to the
probe's standard list, in case it is an unusual one), `choose` a format
or fail with the precise `Unsupported` right there — *before* touching
`set_channels`/`set_rate`/`set_format`/`hw_params` at all. Only once
`choose` has succeeded are those actually committed. The old post-hoc
"does not support N Hz" read-back check (which, it turns out, almost
never fired — `HwParams::set_rate(_, ValueOr::Nearest)` requests an exact
rate under the hood despite the name) stays as a defensive check: `choose`
already knows the rate is accepted, so by the time `hw_params` runs this
should be unreachable, but a stale answer must never silently play at the
wrong rate regardless.

This also generalizes which depths a device can play at all: padding a
narrower source into a wider lossless container (16-bit into `S24_3LE`,
which already happened for 24-into-`S32LE`) is not resampling, so
`SampleFormat::ALL`'s significant-bits check accepts any format wide
enough, not just a hardcoded per-depth list — a 20-bit FLAC now plays
correctly on a 24-bit-capable device, and a 16-bit track is no longer
refused by a device that only offers 24-bit containers.

One simplification from the plan as written: `AlsaSink::open` does not
do a separate upfront `test_channels` step before probing (as the plan's
own step-by-step sketch suggested) — `choose`'s own `Missing::Channels`
check, against the channel range `probe` already reads via
`get_channels_min`/`get_channels_max`, covers exactly the same case with
one less step, so there is no second, parallel channel check to keep in
sync. `caps` is also not stored on the sink yet (the plan's step 7): #28
is the first thing that will actually read it, so it is added then rather
than carried as an unread field in the meantime.

Not done here, on purpose: the engine does not yet report a refused
track's `TrackEnded` event (part 3), and the device label in `Unsupported`
messages is the raw device string `AlsaSink::open` already had (e.g.
`hw:1,0`), not the nicer `hw:1,0 (DS2)` form `probe_device` prints —
threading that label in would mean the `open_pcm`/resolve deduplication
the plan sketched for part 1, deliberately deferred (see that entry):
still not needed, since this PR touches none of that resolve/reserve
boilerplate.

## 2026-10-02 — #25/#26 part 3: a refused track is reported as `TrackEnded`, always

A second real bug the planning investigation found, independent of #25's
own capability work: `start_track` destructures its `Prepared` into
`meta`/`source`/etc. and only builds `self.current` (or, on the gapless
join path, `self.outgoing`) *after* `open_sink` succeeds. When it fails
instead, `fail()` is the only thing that runs next, and `fail()` only
knows how to report a track that is `self.current` or `self.outgoing` --
for a track that never got that far, especially the very first one the
engine is ever asked to play, neither is set, so the refusal reached
clients as a bare `Event::Error` with no matching `TrackEnded` at all: the
track simply vanished, leaving no record that it had ever been attempted.

The fix is narrow and keeps `fail()` itself untouched: `start_track` now
emits `Event::TrackEnded { meta, reason: Failed }` for its own track right
where `open_sink` fails, before the error is returned to whichever of its
two callers (the ordinary `Msg::Loaded` handler, or `start_opened_ahead`
on the gapless-prefetch path) goes on to call `fail(error)` as before.
Since this track was never installed as `self.current`/`self.outgoing`,
`fail()`'s own cleanup can't double-report it -- the two simply don't
overlap. The event order for this one case becomes `TrackEnded` then
`Error` (the reverse of `fail()`'s own Error-then-TrackEnded order for a
track that really was playing), which is harmless: nothing in this
codebase branches on the relative order of those two events.

Two tests pin this, both against `FakeSinkFactory`'s existing
`fail_next_open` (no new test hook was needed -- it already fails
whatever `SinkFactory::open` call comes next, exactly what a device
refusal looks like from the engine's point of view): a previous track
playing in full before the next one is refused (confirming the first
track's own audio and the release count are untouched), and the sharper
case the bug report singled out, the very first track ever played being
refused, with no previous track at all. A third scenario the plan asked
for -- the same refusal, but with the next track already prefetched ahead
of the first one finishing -- turned out to be unreliable to force
deterministically through `FakeSinkFactory::autoplay()` (an instantly-played
fake sink never gives `maybe_prefetch`'s periodic check a chance to run
before the track ends, so prefetching only ever starts reactively, inside
`end_of_source` itself, once the current track is already done -- there is
no way to race it ahead of that from a test): since the fix lives in
`start_track`, which both the ordinary and the opened-ahead callers already
share and call identically on failure, the two tests written cover the
same code without needing to pin that particular timing.

## 2026-10-02 — #25/#26 part 4 (last): `phonia devices` shows what a USB DAC claims, passively

The issue's own literal suggestion -- read `/proc/asound/cardN/stream0`
-- was rejected as the thing that *decides* anything back in part 1 (live
`HwParams` probing is authoritative and already open for the real
attempt; `stream0` is USB-only, pre-quirks, and blind to live state), but
it is still worth showing *somewhere*, for exactly one reason none of the
probing can match: it is the only way to say anything about a USB DAC's
capabilities **without opening the device**, so without taking it from
PipeWire first. `phonia devices` is read-only and already does not touch
PipeWire for anything else it prints, so it is the natural home.

`output/device.rs` gained a small parser (`parse_advertised`): it reads
the `Format:`/`Channels:`/`Rates:` lines of each altset under `stream0`'s
`Playback:` section, stopping at a `Capture:` section if there is one,
and skipping a `SPECIAL` (DSD) altset -- not a PCM format phonia or TIDAL
ever asks for. The `Rates:` value is kept as the kernel printed it, not
parsed into numbers: a continuous range (`8000 - 192000 (continuous)`,
seen on some devices) needs no special case this way, and `phonia
devices` never computes anything from this text, only displays it.
Altsets that report the same channel count and rates (the common USB
Audio Class shape: one altset per format, otherwise identical) are
grouped into one line, since that is normally every PCM altset a simple
DAC exposes -- the real Fosi Audio DS2 fixture this is tested against
(its actual `stream0`, captured by hand and checked into the test module
verbatim) collapses to exactly one line, `S16_LE, S24_3LE, S32_LE at
44100, 48000, 88200, 96000, 176400, 192000, 352800, 384000 (2ch)`,
confirmed against the real CLI output too.

This closes #25 and #26: all 4 parts of the approved plan are merged.
Both issues are code-complete; closing them on GitHub is, as always, left
for the project owner to do by hand once they've seen this.

## 2026-10-02 — #28 part 1: the verdict persists in `Status`, stamped by output, protocol 1.7

Opus planned #28 (signal path indicator in the TUI) after a read-only
investigation found the wire path already existed in full: `AlsaSink`'s
`SinkReport` already reached `phoniad`, which already turned it into
`Event::SinkReport` for every subscriber, and `phonia ctl`'s event log
already showed it with its own `BIT-PERFECT`/`CONVERTED (reason)`/`SHARED
...` wording. The TUI was the only thing dropping it, through its
catch-all `_ => Effects::default()`. So #28 is almost entirely a TUI-side
job (parts 2-3) — except for one real gap this part closes.

**The gap:** a `SinkReport` fires once per sink *open*, not once per
track — gapless tracks of the same format, an ordinary skip, and a resume
all reuse the same open sink and get no fresh report. A client that
connects, reconnects (the TUI does this on its own, see #18) or resyncs
after falling behind therefore saw nothing until the *next format
change*, which on a same-format album could be never. `Status` needed a
persistent slot.

**The design:**

- **`Status.sink_report: Option<SinkReport>`** (additive, protocol 1.7 —
  the first wire change since the `v0.2.0` tag, so the "nothing released
  yet, keep adding under 1.6" reasoning from 2026-09-27 no longer applies;
  bumping the minor was the natural next step rather than a special case).
  Filled in by `Daemon::state()` from a new `last_report: Mutex<Option<ipc::SinkReport>>`
  field, which `fan_in` updates whenever a report arrives and clears on
  the two events that mean the sink is gone for certain
  (`OutputReleased`, `StateChanged(Stopped)`) — nothing else announces a
  sink closing or changing on its own.
- **`SinkReport::applies_to(status)`**, the gate `state()` runs the stored
  report through before showing it: true when the format matches
  (`status.spec == Some(report.source)`) and, when both sides know it,
  the output does too. This is how a stale report is recognized instead
  of being told about directly — a reopen for a new format, or an output
  switch, has no dedicated "the old sink is gone" event the way a release
  or a stop does.
- **`SinkReport.output: Option<String>`**, the route id (`exclusive:hw:DS2,0`,
  `shared:default`) of the output whose sink produced the report, is what
  `applies_to` compares. It is stamped in the **per-output factory
  closure in `phoniad/main.rs`** (`spec.id()`, captured once, before the
  closure is handed to `output::factory_for`) — the one place that knows
  it for certain. Stamping it later, say in `fan_in` from
  `self.outputs.route()`, was rejected: `Daemon::set_output` reopens and
  resumes the new sink *before* it awaits `outputs.list()` and publishes
  `Event::OutputChanged`, so a fresh `SinkReport` can arrive — and would
  need to be shown — before the daemon's own route has caught up. Reading
  `route()` at report time would either show the *old* route next to the
  *new* verdict, or (worse) silently miss the id mismatch and show a
  switch's verdict on top of whichever device used to be live a moment
  earlier.
- **No pre-check, no cache, no `Capabilities`.** Consistent with #25's own
  reasoning: a `SinkReport` is cheap to produce (the kernel already ran
  the real negotiation) and the report itself is the single source of
  truth, so nothing here duplicates or pre-computes it.

**Deliberately not done, both flagged in #25's own entries as open seams
for #28 to decide on, and both declined:**

- **#25's probed `Capabilities` are not attached to `SinkReport`.** The
  issue asks for source → format → device plus a verdict, which
  `SinkReport` already carries in full; the capability matrix answers a
  different question (what else the device *could* play), already has a
  home (`phonia probe-device`, and `phonia devices`'s passive `stream0`
  line from #25 part 4), and under "bit-perfect or refuse" adds nothing to
  a verdict for a sink that is already open and playing. The seam stays
  open for a possible future "what can my DAC do" view, separate from
  this indicator.
- **No structured "unsupported format" error code.** `caps::Unsupported`'s
  human text is already precise; a code would only matter to a client
  that acts on a refusal by itself (falling back to shared mode, say),
  which belongs with the "automatic output selection" wish already on
  record (2026-10-02, the #25/#26 wrap-up entry), not with an indicator
  whose job is to show the person what happened.

**Shared code, not a third reimplementation:** the verdict's own text
(`BIT-PERFECT`, `CONVERTED (reason)`, `SHARED (not bit-perfect[, resampled
to N Hz])`, `SHARED, LOSSY[ CODEC (codec)]`) moved from `phonia ctl`'s
`format_event` into `phonia_ipc::fmt::verdict`, the same boundary
`fmt::stream_quality`/`fmt::sample_rate` already establish for things both
`phonia-tui` and `phonia` need to show identically. `ctl`'s own test pins
that the move changed nothing observable. `phonia ctl status` gains a
`Verdict:` line from the new field as a side effect — a visible result of
part 1 on its own, with no TUI change needed to see it.

One cosmetic fix folded in, also from #25's own notes: shared mode's
hardcoded negotiated-format string was `"S32LE"`, while ALSA's own
`Display` (and exclusive mode) spell it `"S32_LE"` — `output/shared/pulse.rs`
now matches.

**Parts 2 and 3 remain**: the indicator itself in the TUI's bottom bar
(a new, always-reserved line, so the bar's height never depends on
whether a report has arrived — the same "layout never jumps" discipline
#24's covers work established), and showing a refused or failed track's
reason on that same line instead of the bare "Stopped" the TUI shows
today.

## 2026-10-03 — #28 part 2: the signal-path line, a fixed fourth row in the bar

`state.status.sink_report` needed no new field on `app::State`: since
`Status` already carries it after part 1, `Connected` and `Resync`
(which replace `status` whole) bring it in for free, the same as every
other status field. `on_daemon_event` gained the arms part 1's own design
implied it would need: `Event::SinkReport` sets it, `Event::OutputReleased`
clears it (the output is gone, so whatever it reported no longer applies),
`Event::OutputAcquired` and `Event::TrackStarted` mark the output open
again (`TrackStarted` only ever fires once `start_track` has actually
opened a sink), and `Event::StateChanged { Stopped }` closes the output
and clears the verdict -- the same two "the sink is definitely gone"
events the daemon itself keys off in part 1, kept in step on purpose.
`Event::TrackEnded` stays exactly as it was: it still does *not* clear
`sink_report`, since a report is per sink-open, not per track, and a
gapless album of one format must not go blank between tracks.

**Layout: a fourth bar line, present and blank in every connection state,
not only `Connected`.** `BAR_HEIGHT` went from 4 to 5 (the border plus
four lines, up from three) everywhere, including `Connecting`,
`Disconnected` and `Refused`, each of which gained one `Line::raw("")` to
match -- the same "never let the main panel's height depend on what
happened to load" discipline #24's cover work established, now applied to
the bar itself. A dedicated regression test
(`the_quit_key_is_on_the_same_row_in_every_connection_state_and_with_or_without_a_report`)
pins that the bar's last line lands on the identical screen row whether
connecting, disconnected, playing with no verdict yet, or playing with
one. The first line's own `(24-bit / 96 kHz, hires)` parenthetical was
removed: showing format and rate twice, once generically and once next
to the device that actually negotiated them, would read as noise once
the new line exists.

**The line's own shape**, by what `status` says:
- `Output::Released { by }`: "Output released[ to X]: resume to take it
  back" -- the same verb `ctl`'s own released wording uses.
- No track, but a known route: "Output: {description} ({exclusive |
  shared, not bit-perfect})".
- A track, but no `SinkReport` that `applies_to` the current status yet
  (the window between `TrackStarted` and the first write, or a track
  loaded paused): the source and format, ending in a bare arrow, styled
  dim -- nothing is claimed about the device until the kernel has
  actually confirmed something.
- A track with an applicable report: `{TIDAL <tier> | TIDAL | file}
  {bits}-bit / {rate}[ {n}ch if not stereo] → {format}[ {resampled rate}
  if shared] → {device} → ✔/✖ {verdict}`. Bit-perfect is `theme.accent`;
  a shared-mode "not bit-perfect" (not wrong, just not exclusive) is the
  new `theme.warn`; an actual `CONVERTED` or non-shared failure stays
  `theme.error`.

**`fit(path, verdict, width)`**, a new pure helper in the style of
`progress_line`: the verdict is kept whole as long as it fits by itself;
`path` is truncated with `…` to make room for it; only once the verdict
alone would not fit at all is *it* the one truncated. The verdict is the
whole point of the line, so it is the last thing to give way, not the
first.

**One new theme colour, `warn` (`Color::Yellow`)**, added to the existing
16-ANSI-colours palette rather than introducing anything outside it (see
the 2026-09-26 colours decision) -- with `NO_COLOR` it carries no
modifier at all, since the `SHARED (not bit-perfect...)` wording already
says plainly that this is not an error, unlike `error`'s bold+underline.

**Verified live** against the real Fosi Audio DS2 (shared mode, via a
PipeWire null sink, a real TIDAL track) by driving the real TUI over a
forked pty: the captured terminal bytes show the new line rendering
correctly end to end --
`92 kHz → S32_LE 48 kHz → phonia_test Audio/Sin…  ✖ SHARED (not
bit-perfect, r[esampled to 48000 Hz])` -- confirming the whole path from a
real `SinkReport` through `Status` to the rendered line. The harness could
not confirm a clean exit on `q` this time: a `q` keypress sent through
this particular forked-pty setup is never observed to end the process
within the harness's own wait window. Checked against `develop` itself
with the exact same harness and exact same non-result, to rule out a
regression before accepting it as a pre-existing limitation of the pty
setup, not of the change -- `q`'s own handling is separately pinned by a
plain unit test (`q_and_control_c_quit`) that needs no terminal at all.

## 2026-10-03 — #28 part 3 (last): a refusal reaches the signal-path line, not just "Stopped"

Today, a track the DAC refuses (#25) already fails with a precise reason
(`caps::Unsupported`'s own text) -- but the TUI never showed it. `Event
::Error` fell into `on_daemon_event`'s own catch-all, so the person just
saw the state go to `Stopped` with no explanation, the exact gap #25/#26's
own planning investigation first flagged and this part closes.

**A new, TUI-only `State.playback_error: Option<String>`**, not part of
the wire protocol at all (nothing here is a daemon concept, it is purely
"the last thing the signal-path line should say"). Set by `Event::Error`;
cleared once something strictly newer replaces it: a track actually
starting (`TrackStarted`), or a fresh `SinkReport` (a sink that just
opened is itself proof the refusal is over). It deliberately does **not**
reuse `last_error`: that field answers "did the request *I* just sent
work", is cleared by the next key the person presses, and its own
"Could not do that: ..." wording is written for a rejected command, not
an asynchronous failure from the engine that had nothing to do with a key
at all. Conflating the two would mean an unrelated keypress silently
wiping a signal-path error the person has not even read yet, or the
"Could not do that" phrasing appearing next to a problem nobody asked for.

`signal_line` checks `playback_error` **first**, before `status` at all:
by the time `Event::Error` arrives, `TrackEnded` (which fires first, per
#25/#26's own part 3 fix) has typically already cleared `status.track`,
so without this ordering the line would simply go blank, or worse, fall
through to whatever output-without-a-track text was already there,
losing the one thing worth saying. The text is run through the existing
`truncate` helper (not `fit`, which is for the path-plus-verdict pair;
here there is only one string) so a long `caps::Unsupported` message
(these can run well past a typical terminal's width, since they name
every rate the device actually offers) is cut with `…` instead of being
silently clipped by ratatui's own right-edge behavior or wrapping onto a
line that does not exist.

No live verification against real hardware for this part: the
development machine's own Fosi Audio DS2 accepts every rate and format
TIDAL can send it (confirmed repeatedly since #25), so a genuine refusal
cannot be produced against it -- exactly the same limitation #25/#26
recorded for testing the refusal path itself, now inherited here. Covered
instead by unit tests (`app.rs`: the error persists across unrelated
events and is cleared by the next track or report) and `TestBackend`
screen tests (`view/mod.rs`: the message renders, a track starting
replaces it, and a long message is truncated with `…` rather than wrapped
or silently cut).

This closes #28: all 3 parts of the approved plan are merged.

## 2026-10-03 — #30: ReplayGain is scaled in the shared sink only, never server-side

Picked after #28 shipped. A read-only investigation found TIDAL already
sends everything needed: `playbackinfopostpaywall` (fetched on every
track open already) carries `trackReplayGain`/`trackPeakAmplitude`/
`albumReplayGain`/`albumPeakAmplitude`; phonia's own `RawPlaybackInfo` in
`tidal.rs` simply didn't declare those four fields, so they were silently
dropped from JSON already being parsed.

**Central question: where does the gain actually get applied?** The
investigation's own leaning — fold it into shared mode's existing
PipeWire cvolume call, the same path volume/mute already use — was
rejected by the plan in favor of **scaling samples in process, confined
entirely to `SharedSink`**, for a concrete reason the investigation had
not considered: shared mode's buffer is roughly 0.65s deep (the ring
holds a quarter-second, the server itself targets another 2/5s), so a
volume command issued at a track boundary would land on audio from
*around* that boundary, not at it — misapplying the outgoing track's gain
to a few hundred milliseconds of the incoming track during a gapless
join, and vice versa. Server volume would also move the desktop mixer's
displayed percentage (polluting a control the person didn't touch),
fight with phonia's own echo-suppression for its own volume readback, and
needs new math regardless, since PipeWire's "raw" volume is cubic in
amplitude, not linear.

Exclusive mode gets **no new code at all**: a new `AudioSink::set_gain(&mut
self, linear: f64)` trait method defaults to a no-op body, and `AlsaSink`
never overrides it. Bit-perfect-or-refuse stays true by construction —
there is no runtime flag that could be left in the wrong state — rather
than by every call site remembering not to apply gain in exclusive mode.

**Track gain vs. album gain** follows play order, not queue order: album
gain applies when shuffle is off and the adjacent entry in play order
shares the same `album_id`; track gain otherwise, since shuffle breaks
album sequencing and an album-wide gain would be meaningless applied to
songs from different albums back to back. This needs a new
`album_id: Option<String>` threaded from `SourceInfo` to `QueueTrack`,
mirroring the `cover` field's own precedent exactly (#21/#24) — nothing
existing carries album identity this far; gapless (#27) is purely
format-based and has no concept of an album at all.

**Clip protection is always on, with no setting to disable it**: the
final applied gain is capped at `-20·log10(peak)` so a positive (boost)
gain can never clip a track whose true peak TIDAL reported; negative
gains are never touched by the cap, and a missing peak caps a boost at
0 dB (never silently trusted to be safe).

**Config defaults to `off`.** This is the first feature where phonia
alters a sample's value at all — on by default would contradict every
prior "never degrade without being told" choice in this project (DAC
reservation, bit-perfect-or-refuse, shared mode's own explicit
not-bit-perfect labelling). `[playback] replaygain = off|track|album|auto`
is file-only, like `gapless`, with no CLI flag.

**Displayed only when actually applied** (shared mode, gain != 0): the
TUI's flags area and `phonia ctl status`'s new `Gain:` line show it;
nothing is added to exclusive mode or to #28's own signal-path line — the
`BIT-PERFECT` verdict there already says everything worth saying, and a
redundant "not applied" note would just be noise.

**Wire protocol 1.8** (additive): a new `phonia_ipc::ReplayGain { kind:
GainKind, millibels: i32 }`, carried on both `dto::Track` and
`Event::TrackStarted` (so a gapless album's per-track gain updates
through the existing `TrackStarted` handler, no new plumbing). Millibels,
not a float, because every IPC type derives `Eq` and floats don't. No new
`Status` field: the value is fully derivable from `track.replay_gain` +
`status.route.mode`.

**PR split (4 parts, approved up front):** part 1 (this entry) — TIDAL's
loudness data reaches `TrackMeta`, no behavior change at all. Part 2 —
album identity, the `choose()` decision logic (track vs. album, peak
capping), and the config key; decided but not yet audibly applied. Part
3 — the first audible change: `AudioSink::set_gain`, `SharedSink`
applying it per write with the lead-in/outgoing-tail crossing rule for
gapless joins. Part 4 — protocol 1.8, `ctl`'s `Gain:` line, the TUI's
flags display.

**This part:** `RawPlaybackInfo`/`PlaybackInfo` in `tidal.rs` gained the
four optional fields (default-missing, for older responses); a new
`replaygain.rs` module holds just `Loudness` (a pure data type) and
`Loudness::from_playback_info`, which returns `None` when TIDAL sends no
track gain at all (the one field that's never absent when there's
anything to report). `TrackMeta` gained `loudness: Option<Loudness>`,
filled by `TidalOpener::open` from the playback info already being
fetched; `FileOpener` leaves it `None` (the seam is ready for reading
local-file ReplayGain tags later, out of scope for #30). Verified against
a real TIDAL track at both LOSSLESS and HI_RES_LOSSLESS (`-10.78 dB`
track / `-11.24 dB` album, `0.988553` peak both ways, same track measured
once per tier) via a new `#[ignore]`d test, run by hand.

Out of scope for #30: ReplayGain tags in local files, a runtime IPC
setter for the replaygain mode, and applying gain through a DAC's
hardware mixer in exclusive mode (left for a future issue if ever
wanted).

## 2026-10-03 — #30 part 2: the decision logic, still wired to nothing audible

Adds `Mode` (the `[playback] replaygain` config key: `off` default,
`track`, `album`, `auto`), `Kind` (which of the two gains ended up used)
and `choose(loudness, mode, same_album_neighbor) -> Option<AppliedGain>`
to `replaygain.rs` — a pure function, so the whole decision matrix is
unit-tested without a queue or an engine in sight.

**Peak capping follows the approved rule literally, not just
approximately**: a cut (`db <= 0.0`) is returned completely untouched,
whatever the peak says; only a boost (`db > 0.0`) is ever capped, at
`-20·log10(peak)` when a peak is known, or at `0.0` when it is not. An
earlier draft used a plain `db.min(cap)` for every gain, which happens to
agree with the literal rule for a normal peak (≤ 1.0, where the cap is
non-negative) but quietly over-cuts a negative gain whenever `peak > 1.0`
(a track TIDAL itself measured as already clipping, where `-20·log10(peak)`
goes negative) — caught by a dedicated test
(`a_cut_is_never_touched_by_the_cap_however_small_the_peak`) before it
could become a real discrepancy between the written rule and the code.

**`Mode::Album` falls back to the track's own gain when TIDAL has no
album measurement, and says so honestly**: `AppliedGain.kind` becomes
`Kind::Track` in that case, not `Kind::Album` — the point of `kind` is to
tell a later display (#30 part 4) what was *actually* used, and reporting
"(album)" next to a number that is really the track's gain would be a
small but real lie.

**Album context is a queue concept, not a `TrackMeta` one.** `album_id`
was added to `SourceInfo` and `QueueTrack`, mirroring `cover`'s own
precedent from #21/#24 exactly (same two structs, same "`None` for a
local file or an albumless track" rule) — nothing already threads album
identity this far, and #27's gapless join is purely format-based with no
concept of an album at all. `Inner::album_context(id)` (private to the
queue's own sequencing state machine, alongside `advance`/`peek`) looks
at `self.order` — the same play order `Advance`/`Previous`/shuffle
already maintain — for a neighbor (either side) sharing `album_id`, and
returns `false` unconditionally while shuffled, regardless of what the
shuffled order happens to put next to what: shuffle breaks album
sequencing by definition, so there is no "lucky" shuffled adjacency worth
treating as an album.

**`Queue::set_replay_gain(mode)` is called once, at daemon construction,
from `config.toml` alone** (`DaemonParts.replaygain`, mirroring how
`engine::Options.gapless` already arrives from `settings.gapless.value`)
— there is deliberately no IPC request to change it at runtime, per the
plan's own stated scope. `Queue::applied_gain(id, loudness)` combines the
stored mode with `album_context(id)` and `replaygain::choose`, so the
engine (part 3) only has to call one method with the `Loudness` it
already has from `TrackMeta`, never touching `Inner` directly.

Still nothing audible: no sink reads `AppliedGain`, no sample is scaled.
That is part 3. Verified with `phonia config show` and a real
`config.toml` carrying `replaygain = "auto"` (`(config file)` shown, not
`(default)`) in addition to the unit test suite.

## 2026-10-03 — #30 part 3 (first audible change): gain is scaled inside `SharedSink` only

Adds `AudioSink::set_gain(&mut self, linear: f32)` with a **default body that does nothing**, not
a flag `AlsaSink` has to remember to check. `alsa::AlsaSink` does not override it at all — zero new
lines in that file — so exclusive mode stays bit-perfect-or-refuse by construction: there is no
runtime state anywhere that could be left wrong and silently degrade a bit-perfect stream. Only
`shared::SharedSink` overrides it, scaling samples in `write` with a new `scale_samples(samples,
gain)` helper (`output/mod.rs`, `pub(crate)`, shared with `fake.rs`): rounds to the nearest integer
and clamps to `i32::MIN..=i32::MAX`, so a boost near full scale saturates instead of wrapping to a
huge negative value.

**Where `TrackMeta.gain` gets its value**: not computed by the engine at all. `Queue::open_entry`
(the same place `cover` is already filled in from the queue item, and `record_meta` is already
called) now also does `loaded.meta.gain = loaded.meta.loudness.as_ref().and_then(|loudness|
queue.applied_gain(id, loudness))` — reusing #30 part 2's `Queue::applied_gain` directly. This
means the engine's own code never has to know about `Mode`, album context, or even that a `Queue`
exists: by the time a `TrackMeta` reaches `audio_thread.rs`, its `gain` is already the final,
settled answer, exactly the same layering already used for `cover`/`loudness`.

**The subtle part: which track's gain applies to a given `write` call.** Normally the answer is
trivial — `playing.pending` is always `self.current`'s own decoded audio, so `playing.meta`'s gain
applies to every write, full stop. The one real exception is `set_aside_unheard` (called when the
device is reopened mid-track: an output switch, a release): during a gapless crossing, it rebuilds
`pending` from `recent` (the rolling buffer of what was already written to the old sink but not
yet heard) plus whatever hadn't been sent yet. If the reopen happens while the listener is still
inside the *previous* track's tail — `playing.lead_in` tracks exactly where, in the frame-counter
space, the previous track's audio ends and the current one's begins — that rebuilt buffer can
genuinely mix both tracks' samples in one `Vec`. `play_step` handles this by comparing
`playing.frames_written` against `playing.lead_in` before every write: while still short of it, the
write is capped at the boundary (so a single `write()` call is never split across two gains) and
uses `outgoing.meta`'s gain; once past it, `playing.meta`'s gain applies as normal. Caught early by
writing the regression test first (`switching_output_mid_crossing_still_gives_each_track_its_own_gain`,
modeled directly on the pre-existing `switching_the_output_while_the_next_track_is_joined_...`
test) rather than discovering the mixed-buffer case by inspection alone — the test reuses that
existing scenario's exact timing (switching while "b is written behind a") specifically because
that is what forces `set_aside_unheard` to run with `self.outgoing` still `Some`.

**`FakeSink` gained the same scaling `SharedSink` has** (recording which gain was in effect for
each write, the way a real `SharedSink` would convert it to louder or quieter samples), purely so
the engine's own gain-selection and lead-in-splitting logic has a test double to run against — it
does **not** mean `AlsaSink`-backed (exclusive) playback scales anything for real; `FakeSink` here
is standing in for "whatever the write ends up doing," the same way it already stands in for ALSA's
blocking/period behavior in every other engine test. No change needed to the non-gapless case or to
`recent`'s own bookkeeping: `recent` already stored pre-gain (raw, as-decoded) samples before this
part, which turns out to be exactly right — re-scaling them on replay, per the rule above, is
correct precisely because they were never scaled going in.

**Verified for real against PipeWire** (a null sink loaded and torn down by the test itself, `parec`
recording its monitor): `set_gain_scales_every_sample_written_after_it` writes a known ramp with
`set_gain(0.5)` and confirms the exact halved sequence appears in what was recorded;
`a_gain_change_lands_on_the_exact_frame_boundary` writes unscaled audio, then calls `set_gain(0.5)`
mid-stream and writes more, confirming the unscaled-then-exactly-halved sequence appears joined
with no sample caught at the wrong gain. Both ignored by default (`needs a sound server, pactl and
parec`), run by hand like every other test in this file's "against the real sound server" section.
No real ALSA/DAC hardware test is needed: exclusive mode has no new code to verify.

## 2026-10-03 — #30 part 4 (last): a gain is shown only where it was actually applied

Wire protocol 1.8: `dto::Track` and `Event::TrackStarted` both gain `replay_gain:
Option<ReplayGain>`, where `ReplayGain { kind: GainKind, millibels: i32 }` — millibels, not a
float, for the same reason `SinkReport`'s own numeric fields are integers: every IPC type derives
`Eq`, and `f32`/`f64` don't. `GainKind` mirrors `replaygain::Kind` (`Track`/`Album`). No new
`Status` field: the value is fully derivable from `track.replay_gain` and `status.route`, so there
is nothing to keep in sync between two places. `convert::replay_gain` is the one conversion point
(`AppliedGain { kind, db }` → `ReplayGain { kind, millibels }`, `db * 100.0` rounded), called from
both `status_dto` and `event` wherever `meta.gain` already is.

**The one real design decision here**: a new `phonia_ipc::fmt::replay_gain(track, route) ->
Option<String>` decides whether to show anything at all, and it checks *two* things, not one —
`track.replay_gain.is_some()` **and** `route.mode == Shared`. A gain is decided by
`Queue::applied_gain` the same way regardless of which sink ends up playing the track (the
decision doesn't know about exclusive vs. shared at all), but it is only ever actually scaled into
the audio inside `SharedSink` (part 3). Showing `RG -2.9 dB` next to an exclusive-mode track would
therefore claim an effect that never happened — the number would be real, but misleading about
what the listener is actually hearing. This is exactly the same reasoning #25/#26 already applied
to `catalog.rs`'s `bit_perfect` flag (describe what the route actually does, not what was merely
computed), reused here rather than re-derived.

Display text: `RG {millibels/100:+.1} dB ({kind})`, e.g. `RG -2.9 dB (album)` or `RG +1.2 dB
(track)` — always signed, since a boost is the rarer and more surprising case and deserves to be
unambiguous at a glance. `phonia ctl status` gained a `Gain:` line, placed right after `Quality:`
(both describe the track, not the output). The TUI's bar shows the same text next to the volume in
`flags()`, so it appears exactly when there is something to say and nothing otherwise — no empty
line, no placeholder. Nothing was added to #28's own signal-path line: that line already answers
"what format, through what device, bit-perfect or not," and a loudness adjustment is a different
question from format fidelity: conflating them would make that line's one job less clear, not more
complete.

Tested the way `ctl.rs` and the TUI already test everything else: `format_status` gets a
shared-with-gain case (shows the line) and an exclusive-with-the-same-gain case (does not),
confirming the route check actually gates the display and not just the data's presence. The TUI's
`flags()` gets the same three-state progression (no route yet → exclusive → shared) as a single
test, matching the existing `TestBackend`-based verification style used for every other display
decision in this codebase.

This closes #30: all 4 parts of the approved plan are merged.

## 2026-10-03 — #31: a hardware volume belongs to the card, not to phonia

Picked after #30 shipped. The issue is one line: "ALSA control if it exists; lock at 100% if not."
A read-only investigation found #30 had already named this exact feature and explicitly deferred
it ("applying gain through a DAC's hardware mixer in exclusive mode, left for a future issue if
ever wanted") — #31 is that issue. Exclusive mode has had no volume at all until now:
`SinkFactory::volume()` defaults to `None`, and the CLI's own refusal message tells the person to
go use the DAC's own knob by hand. #31 does that programmatically, through ALSA's Selem (simple
mixer) API — already safely wrapped by the `alsa` crate phonia depends on, no new dependency.

**This is a different mechanism from #30's `AudioSink::set_gain` entirely.** ReplayGain scales
samples in process, inside `SharedSink` only; a hardware volume attenuates inside the DAC itself,
after the stream leaves phonia untouched. `AlsaSink` never overrides `set_gain`, and nothing here
changes that: exclusive mode stays bit-perfect by construction, the same way it always has.

**Central principle, settled during planning rather than left implicit: a hardware volume belongs
to the card, not to phonia.** phonia reads it and sets it only when the person explicitly asks —
it never seeds a value, never restores one, and never carries a level *into* a hardware control on
startup or an output switch. This one rule is what the rest of the plan falls out of, and it fixes
two real bugs the plan's own research found in `phoniad/src/outputs.rs` before any code was
written: `Outputs.level` seeded a fresh output at `Volume::default()` (100%) instead of reading the
hardware's actual level, so the first relative change (`+5`) would be computed from the wrong base
and could jump the DAC hard; and `switched_to` wrote the carried level into *any* newly attached
output, which on a DAC already driven by PipeWire (shared mode uses the same hardware control)
would double-attenuate, and on a fresh exclusive attach could push it straight to 0 dB. Fixed by
simply never writing a hardware control except on an explicit `set`, not by a special case for
either bug — both follow from the one rule.

**Real checks run during planning, not left to implementation time**: the development machine's own
Fosi Audio DS2 does have a usable control — a `PCM` Selem (a UAC Feature Unit, so the attenuation
happens inside the DAC after the USB stream), raw range 0..63 mapping to an exact -63..0 dB in 1 dB
steps — currently driven by WirePlumber for its own shared-mode volume (found already set to a
non-default value, confirming something else actively uses it). The internal `sof-hda-dsp` card
exposes a `Master` Selem, a second real "has a control" subject; an NVidia HDMI output has only
switch-only `IEC958` controls, a real "locked" subject. Also found: the `alsa` crate's `Mixer` is
`Send` but explicitly not `Sync` — ruling out holding one open inside an `Arc<dyn VolumeControl>`,
which independently supports re-opening the mixer fresh per call rather than caching anything.

**Decisions (user confirmed all four as recommended):**

- **Re-probe the control on every `get`/`set`, with no cached state.** Resilient to a replug (a
  different physical card, possibly with a different control entirely, under the same configured
  `hw:DS2,0`), the same by-id precedent `AlsaSink` itself follows for the PCM device (2026-09-23).
  Also sidesteps the `Mixer: !Sync` constraint above. The cost (opening the control device, a few
  syscalls) is well under a millisecond and not a hot path.
- **Map percent to hardware through the control's own dB range, on the same cubic-in-amplitude
  curve already implied by shared mode's own percent semantics** (`Volume`'s doc: "50% is about
  -18 dB"): `dB = 60·log10(p/100)`, rounded always toward quieter. This is also the curve alsamixer
  and pavucontrol themselves use, so phonia's percentage agrees with the rest of the desktop — the
  alternative (ALSA's raw linear range) does not: 50% raw on the DS2 is actually -31 dB. 100% is
  capped at the lower of the control's maximum or unity (0 dB): phonia never selects a gain above
  unity even on a control that offers headroom. 0% always means the control's *exact* reported
  minimum, never a computed figure (the curve's own value there, -∞, is meaningless, and a control
  shallower than 60 dB would otherwise be asked for something unreachable). A control with no
  usable dB data falls back to its raw linear range, the same fallback alsamixer itself uses.
- **Mute uses the control's own playback switch when it has one** (the DS2 does). A control with
  volume but no switch **refuses** a mute request outright, rather than faking it by dropping to
  the minimum: the minimum is often not silence (the DS2's is -63 dB, not -∞), and faking it would
  need phonia to remember a level to restore on unmute — exactly the cached, card-could-have-moved
  state the "belongs to the card" principle rules out.
- **The live outside-change watcher (`alsamixer` run concurrently, or WirePlumber rewriting the
  control after reclaiming the card) ships as part 3 of #31 itself, not deferred to a separate
  issue** — justified as a real, not hypothetical, case: the DS2's control was found already at a
  value something else had set. Until part 3 lands, `on_change` only stores the handler and never
  calls it, which is an accepted, temporary gap (the symptom is a stale TUI display until the next
  full status, nothing worse) rather than a reason to block part 1 on it.
- **"No control, locked at 100%" stays communicated by rewording the existing refusal message, with
  no protocol change.** `Status.volume` stays `None` exactly as today; the message explains why
  rather than the wire format gaining a `fixed: bool` for what would be a purely cosmetic gain.

**Other decisions, adopted as recommended without a separate question:** control preference order
when a card exposes several volume-capable Selems — `"Master"`, then `"PCM"`, then the single
remaining one *only if there is exactly one*, else none (no config override in v1; the DS2 resolves
to `"PCM"`, `sof-hda-dsp` to `"Master"`, confirmed against both real cards); carry the digital
volume across an output switch only shared→shared, never into or out of a hardware control, which
is really the same "belongs to the card" rule stated once more, not a separate case; include a
passive `phonia devices` hint (the control's name and range) as part of part 3, alongside the
watcher, the same spirit as #25/#26 part 4's passive `stream0` display.

**3-part split:** Part 1 (this entry) — `output/mixer.rs`: pure, unit-tested percent↔dB and
control-selection functions, plus `HardwareVolume` (the `VolumeControl` impl), not wired into
`AlsaSinkFactory` yet. Part 2 (first audible change) — wire `AlsaSinkFactory::volume()` to return
`Some` conditionally; fix both `Outputs` hazards above; publish `VolumeChanged` after `OutputChanged`
when the new output has one; reword every stale "exclusive has no volume" message across
`mod.rs`/`proto.rs`/`daemon.rs`/`ctl.rs`/the TUI. Part 3 — the live watcher thread and the `phonia
devices` hint.

**Verified for real against three physical cards, no fakes needed for either branch**: the DS2's
`PCM` control (read at its actual live value, -10 dB/68% — not a throwaway default — round-tripped
down to silence and back in several steps never louder than that starting point, muted and
unmuted, restored to the exact original raw value and switch state afterward, confirmed with
`amixer` before and after); the `sof-hda-dsp` card's `Master` control (confirming `choose_control`
picks the right name on a second, differently-shaped real control); and an NVidia HDMI output
(confirmed to correctly report no usable control, read-only, nothing audible — the reservation
system is irrelevant here, since the mixer control device has nothing to do with the PCM's
reservation and can be read/set whether or not phonia currently holds the card).

Out of scope for #31: a config override for control-name selection, a `fixed: bool` protocol field,
showing the hardware dB value on #28's own signal-path line, and hardware volume for shared outputs
(PipeWire already owns that). Software volume in exclusive mode of any kind remains out of the
question — it would break bit-perfectness, which is the one thing this project never trades away.

## 2026-10-03 — #31 part 2: `Outputs` reads the control, it never caches it

Wires `AlsaSinkFactory::volume()` to `self.hw_volume.probe().is_some().then(|| self.hw_volume.clone()
as Arc<dyn VolumeControl>)` — re-probed on every call, per part 1's own decision, so a replugged card
is never trusted to still have whatever it had a moment ago.

**Both hazards part 1 found are fixed by the same change, not two separate patches.** The actual bug
in both cases was that `phoniad::Outputs` kept its own `Mutex<Volume>` (`level`) as the thing it
reported and computed relative changes from, seeded once at `Volume::default()` and never
synchronized against reality. The fix removes that role from `level` entirely: `Outputs::volume()`
now calls `control.get()` directly every time, and `set_volume`'s relative base is `control.get()`,
not `level`. `level` still exists, but only for one narrow job — remembering the last *shared*
level, so a future shared output can start where the previous one left off — and nothing else reads
it. This is a strictly more correct design than literally patching `attach()` to "read the value when
not carrying," which was the plan's own original framing: it closes the staleness window entirely
(there is no gap between an attach and the first read where a cached value could be wrong), it costs
nothing extra (a hardware read is already sub-millisecond, confirmed in part 1), and it means a
hardware control changed by anything else — even before part 3's watcher exists — is reflected the
very next time anyone asks, not just after a reattach.

`switched_to` now computes `both_shared = old spec is Shared && new spec is Shared` *before*
overwriting `self.current`, and passes that as `carry_volume` to `attach` instead of always `true`.
Carrying was never the only thing standing between "shared" and "hazard": even with the fix above,
writing an old level into a *hardware* control on attach would have been a real, audible jump by
itself, so both the write-side (`attach`'s `carry_volume`) and the read-side (`volume`/`set_volume`
above) needed fixing, not just one.

**Every "exclusive has no volume" message became "no hardware mixer control"**, reworded, not
restructured: `SinkFactory::volume`'s and `Volume`'s own doc comments (`output/mod.rs`),
`VolumeError::Unsupported`'s doc, `SetVolume`'s doc and `ErrorCode::Unsupported`'s doc (`proto.rs`),
the daemon's own wire error text and the TUI's local copy of the same refusal, and `ctl.rs`'s
`volume`/`mute` help text. No wire or behavior change from this alone — `Status.volume` is still
`None` exactly when there is nothing to set, `ErrorCode::Unsupported` is still what a refusal reports
as. The TUI's `OutputChanged` handler, which clears `status.volume` pre-emptively for any exclusive
route, was *not* restructured: the daemon already publishes `VolumeChanged` right after
`OutputChanged` whenever the new output has one (this already existed, in `set_output`, for whatever
reason the investigation's own research had missed it), so the clear is corrected by the very next
event in the same sequence; only the comment explaining *why* it clears needed to stop asserting
"exclusive never has volume" as if it were still universally true.

**Verified for real, end to end, against the DS2** (a scratch `phoniad` on a throwaway socket,
`--output exclusive:hw:DS2,0`, no track ever played): `phonia ctl status` showed the control's actual
live value (68%, matching the -10 dB `amixer` independently confirmed) the moment the daemon started,
never a seeded 100%; `volume -5` landed at exactly 63%, confirmed both by phonia's own report and a
separate `amixer` read; mute, then unmute, each left the level exactly where it was; switching to a
wholly unrelated shared output (the laptop's own speaker, not the DS2 under PipeWire) started that
stream at a fresh 100%, not the DS2's 63%; switching back to the DS2 showed 63% again, proving the
hardware was never written during the detour through shared mode; the card was returned to its exact
starting state (84%/-10 dB/on) before the scratch daemon was stopped. This exercises the full stack —
engine-independent, since the mixer control has nothing to do with the PCM or its reservation — with
nothing synthetic standing in for any part of it.

## 2026-10-03 — #31 part 3 (last): the watcher fires on a change, not on attaching

Adds the live watcher `on_change` was always meant to start, and a passive `phonia devices` hint.

**The watcher is a background thread, started once per `HardwareVolume` the first time anything
calls `on_change`** (guarded by a `watching: Mutex<bool>`, since every `Outputs::attach` calls it
again on the same, still-live control). It keeps its own `Mixer` open for as long as it runs — the
one place in this module that does, everywhere else in `HardwareVolume` opens a fresh one per call
on purpose (part 1) — because that is the only way to use `Mixer::wait`, which blocks on the
control's own poll descriptors for a real kernel event instead of guessing a polling interval. The
thread holds only a `Weak<HardwareVolume>` (via `Arc::new_cyclic` at construction), so it exits on
its own, with no explicit stop needed, once whatever `AlsaSinkFactory` owned it switches away and
drops the last strong reference. While the card is gone it re-resolves and reopens every five
seconds, the same re-probe-on-every-operation principle as everywhere else here.

**A real bug, caught by writing the hardware test for this before trusting the first version at
all**: the first implementation compared every reading against a `last: Option<Volume>` that
started as `None`, so the very first reading after opening the control — the level the card
already happened to be at, not a change at all — always looked different from `None` and fired
immediately. The test (`hardware_watcher_reports_a_change_made_outside_itself`) caught this
directly: it failed by reporting the *original* value instead of the *target* one, because the
spurious "attach" announcement raced ahead of the real change and satisfied the test's "wait for
any report" loop first. Fixed by reading the starting value silently right after opening, with no
comparison and no callback, and only beginning to compare — and only then ever calling the
handler — from the next tick on.

**The "outside change" in the test is a second, independent write to the same control**, not
literally `alsamixer` or WirePlumber: from the watcher's own persistently-open `Mixer`, there is no
way to tell a write issued by another real program from one issued by a second call to the same
`HardwareVolume`'s own `set` (which always opens its *own*, separate `Mixer` per part 1's design) —
both arrive at the watcher as nothing more than "the control's value changed," which is exactly the
mechanism being tested. Running two of these hardware tests at once (plain parallel `cargo test`,
no `--test-threads=1`) makes this same ambiguity work against the tests themselves — confirmed
directly: `hardware_mixer_round_trip` and the watcher test running concurrently each looked to the
other like an unrelated outside change, and both failed until serialized. Documented at the top of
the real-hardware test section rather than treated as flaky: it is the expected behavior of
hardware two tests happen to share, the same reason none of this module's other real-hardware tests
are safe to run concurrently with each other either.

**The `phonia devices` hint is deliberately not on `catalog::Entry`, or anywhere the daemon's own
output list or the wire protocol reaches.** It is a standalone-CLI, read-only probe — the same
boundary the USB `advertises` line (#25/#26 part 4) already drew between "what a device claims,
read without opening it, shown by the CLI" and "what the daemon's own clients see over IPC." Giving
`device::list` a `probe: impl Fn(u32) -> Option<ControlInfo>` parameter (real callers get
`mixer::probe_card`) rather than calling real ALSA mixer access unconditionally was necessary, not
just tidy: `list`'s existing tests build a *fake* `/proc/asound`-shaped directory tree and reuse
card numbers freely, and this machine's real card 1 (NVidia) and the fake tree's card 1 (also named
differently) are different cards entirely — a hardcoded real probe would have silently reached past
the fake tree into this machine's actual hardware, passing or failing depending on what happened to
be plugged in on whoever ran the test, not on the code. `mixer::probe_card(index)` itself is new
too: unlike `probe(device)`, it never calls `device::resolve` at all, so a caller that already has
the right numeric index from its own tree (fake or real) is never at risk of that same mismatch.

**Verified for real.** The watcher: a dedicated test opens the real DS2's control, installs a
handler, waits for the watcher thread to establish its baseline, writes a new level through a
second call to the same control, and confirms the handler fires with that exact value — the bug
above was caught this way, by this same test, before any version of the fix shipped. `phonia
devices`, run live: `hardware volume: PCM (-63.0..0.0 dB)` under the DS2, `hardware volume: Master
(-65.2..0.0 dB)` under the internal `sof-hda-dsp` card, and correctly no such line at all under the
NVidia HDMI card.

**Also verified through the full real daemon, end to end, not just the isolated module**: a scratch
`phoniad` on the real DS2, with `phonia ctl watch` running against it. A plain `amixer -c 0 sset PCM
20%` — a completely independent process, the closest real stand-in for `alsamixer` short of
scripting the TUI itself — landed the control at -50 dB, and `phonia ctl watch` printed `volume 15%`
(matching `100·10^(-50/60) ≈ 15`) within the same second, with `phonia ctl status` agreeing
afterward. This exercises every link the isolated hardware test above does not: the watcher's
handler reaching `Outputs::volume_changed_outside`, the daemon publishing `VolumeChanged`, and a
client actually receiving it. Restored to the exact original raw value afterward.

This closes #31: all 3 parts of the approved plan are merged.

## 2026-10-06 — #120 part 1: plays go to TIDAL as its own `playback_session` event, Android-shaped

The first issue of Phase 4. Its one-line body: "Reports finished plays to TIDAL so Recently Played
reflects what you listen to in SONE" — SONE is a different, open-source Linux TIDAL client
(`lullabyX/sone`), not phonia's own name; the issue's wording was lifted from its README, which is
also what led to finding it as a reference during planning (see below).

There is no documented "mark this as played" endpoint. TIDAL's official apps send a generic
analytics event — a `playback_session`, under the `play_log` event group — through the "TIDAL
Event Platform," an ingest pipeline behind AWS SQS's `SendMessageBatch`, reached at
`https://ec.tidal.com/api/event-batch`. None of this is in TIDAL's public developer docs; it comes
from TIDAL's own open-source SDKs (`tidal-music/tidal-sdk-web`'s `event-producer` and `player`
packages, and `tidal-music/tidal-sdk-android`), which define the event's name, transport and the
"web" shape of its body. That web shape — a bare `{group, name, payload, version, ts, uuid}` — is
what a literal reading of those SDKs gives, but it is **not** what makes a play show up in Recently
Played for phonia: SONE's own implementation (GPL-3; read for the protocol facts it had already
live-verified against a real account, no code copied, same category of information as the SDK
source itself) found and documented that only the **mobile/Android shape** — the same body plus
top-level `user: {id, clientId, sessionId}` and `client: {token, deviceType: "mobile", version,
platform: "android"}` objects, both filled from the access token's own JWT claims — actually
produces a row. That difference matters specifically for phonia, not just because SONE happened to
need it: phonia's own PKCE client id (what `tidlers` authenticates with by default,
`6BDSRdpK9hqEBTgU`, decoded from its `auth::credentials` module) is a native, Android-type client,
not a browser one — an event rides on the identity of the client whose token it carries, so it has
to describe that kind of client, not phonia, whatever client happens to be sending it.

**`sourceType`/`sourceId` are not optional**, even though TIDAL's backend accepts an event without
them: SONE's own live-verified finding is that a sourceless play is accepted but never produces a
Recently Played row at all. The real enum is `ALBUM | PLAYLIST | ARTIST | MIX | ITEM | MY_ITEMS`,
not the `"TRACK"` a literal reading of "productType" would suggest. phonia has no plumbing today to
know whether a play came from an album, a playlist or a mix it was queued from, so every play is
reported as `ITEM` + the track's own id — the same fallback the official apps themselves use for a
track started outside any container (search, a deep link, a context menu). Richer attribution is a
seam for a later issue, not something #120 needs to get the feature working at all.

**The threshold is a flat 30 seconds actually heard** (wall-clock time in `Playing`, excluding any
paused span), regardless of `EndReason` or the track's own length — TIDAL's own rule, confirmed
live by SONE's tests, not a guess or a Last.fm-style "half the track" heuristic. A track completed,
skipped or failed after 30 real seconds of listening counts the same way; a 25-second track played
in full never can.

**Decided with the user** (recommended options in parens, chosen unless noted): (1) implement
against TIDAL's real Recently Played via this event, accepting that it is an undocumented contract
TIDAL could change without notice — a failure here is always silent and never touches playback
(recommended, chosen); (2) `[tidal] report_plays`, file-only like `replaygain` (sending your own
listening activity to your account is a deliberate, written-down choice), but **on by default**
like the official apps — the one place the user went against the recommendation, which had argued
for off-by-default on privacy-adjacent-decision grounds; (3) fire-and-forget with one in-memory
retry, no disk-persisted outbox — anything still pending when the daemon exits is lost (recommended,
chosen; the official SDKs' own persistent queue is solving a problem — surviving a mobile app being
killed by the OS — that doesn't really apply to a desktop daemon); (4) ship with `ITEM` + track id
now, leave real container attribution for a later issue (recommended, chosen).

Everything about the exact identity phonia's events claim to be — the pinned app
version/OS/device-model/vendor strings, whether `sid` is reliably present in the JWTs `tidlers`'
PKCE flow produces, and whether a bare `playback_session` is sufficient on its own (versus needing
a correlated `x-tidal-streamingsessionid` header on the playbackinfo request, or the separate
`streaming_metrics` events TIDAL's SDKs also send) — is marked `PROVISIONAL (#120)` in
`play_log.rs` and stays open until a live test against a real account confirms or corrects it in
part 2.

Part 1 (this part) adds `phonia-core`'s new `play_log.rs`: the event's body/headers/SQS-batch
encoding as pure, unit-tested functions; `PlayLog::send`, which sends through the one TIDAL session
the process already owns (`TidalOpener::play_log()`, the same pattern as `catalog()`); and
`SessionTracker`, a pure state machine (every method takes an injected timestamp, not the real
clock, so it needs no real time to test) that turns `Position`/pause/resume/seek/`TrackEnded`-shaped
events into a finished `PlaybackSession` once 30s have actually been heard. Nothing is wired to the
engine or the daemon yet — `[tidal] report_plays` exists and defaults to `true`, but nothing reads
it outside a test. No change to the wire protocol: this is entirely a `phoniad`-side, best-effort
side effect, not something any client needs to see or control.

## 2026-10-06 — #120 part 2 (last): wired into `phoniad`, verified live

`Daemon::note_play_log` feeds every relevant engine event
(`TrackStarted`/`Position`/`Seeked`/`StateChanged(Paused|Playing)`/`TrackEnded`) to part 1's
`SessionTracker`, called from inside `fan_in` on the exact queue snapshot `fan_in` already fetches
for `convert::event` — not a separate, later lookup. That has to happen there specifically: a
gapless join can advance the queue to the next entry before the outgoing track's own `TrackEnded`
is even converted, so resolving the TIDAL id and delivered quality any later would risk resolving
the *wrong* track's source. The resolution itself (`resolve_tidal_track`, new, pure) parses
`QueueTrack.source`'s wire form through `openers::Source::parse`; a local file (`Source::File`)
always resolves to no id, since there is nothing to report TIDAL about.

Sending is fire-and-forget from `fan_in`'s own perspective: a finished session is handed to a
spawned task (`spawn_report`) with one in-memory retry after 30 seconds, then given up — never a
disk-persisted outbox, as decided when the plan was approved. Any failure is logged only through
`phonia_core::warn!`, so it is silent unless `[daemon] verbose` is on, and never anything the
caller of `note_play_log` waits on.

`main.rs` only builds a `PlayLog` at all — via `TidalOpener::play_log()` — when `settings.
report_plays.value` is true; `Daemon::start` only starts a `SessionTracker` alongside it in that
case. No wire protocol change, exactly as planned: no client needs to see this or control it.

**Not tested against a crossing of the real 30-second threshold**, deliberately: `SessionTracker`
accounts "heard" time against real wall-clock timestamps (`now_ms`, actual `SystemTime`), which is
correct for the real daemon but would make an automated test either take 30 real seconds or need a
fake clock threaded all the way into `Daemon` for no real benefit — that math is already
thoroughly covered, with an injected clock, by part 1's own `SessionTracker` tests. What part 2
adds that part 1's tests could not cover is the wiring itself: a new `daemon::play_log_tests`
module tests `resolve_tidal_track` directly against constructed `QueueSnapshot` fixtures (a TIDAL
track resolves its id and delivered quality; a local file resolves to no id; a reference the queue
no longer has resolves to nothing) — the one genuinely new, fragile piece of logic in this part,
isolated from the engine and the network entirely.

**Verified live, exactly as the plan required before merging**: a scratch daemon on a PipeWire
null sink, real account, `report_plays` at its default (on). Two different real TIDAL tracks each
played past 30 seconds and then skipped (`Interrupted`) were accepted by
`https://ec.tidal.com/api/event-batch` (no `BatchResultErrorEntry`) and confirmed, by hand, to
show up in that account's actual Recently Played shortly after; a third track skipped after only
about 10 seconds correctly produced no event at all, matching `SessionTracker`'s unit tests now
confirmed against real wall-clock time, not an injected one. The heard position reported in each
event (e.g. 59.85s on a track skipped roughly a minute after it started) matched real elapsed time.

This settles the one question part 1 had left open: **a bare `playback_session` event is enough
on its own** — no correlated `x-tidal-streamingsessionid` header on the playbackinfo request, and
no separate `streaming_metrics` events, were needed for Recently Played to update. The
PR3-conditional fallback the plan had set aside for that case was never needed and is dropped. The
pinned client identity in `play_log.rs` (app version, OS/device strings) stays marked
`PROVISIONAL (#120)` on principle — it worked today, against this account, but it is still an
undocumented contract TIDAL could tighten or change without notice, which is exactly why a failure
here stays silent and never touches playback.

This closes #120: both parts of the approved plan are merged and verified against a real account.

## 2026-10-06 — #124: a bigger title, bold not big-text; artist split out as its own prerequisite

A brand new milestone, "Fase 6 — Layout and appearance modifying," created for one issue (#124),
whose one-line body is the title itself. The owner's concrete ask came from a screenshot of
TIDAL's own web player's now-playing view: a visually bigger, bolder track title, with the artist
on its own quieter line underneath next to a small circular marker — a clear two-tier hierarchy,
not today's single `Artist - Title` string.

**Four open design questions, decided with the user (recommended options throughout, via
`AskUserQuestion`):**

1. **How to make the title visually bigger.** Investigated concretely, not assumed: the only
   literal (multi-row-glyph) option is the `tui-big-text` crate (`font8x8` bitmap glyphs,
   `ratatui`-compatible). Its charset covers Basic Latin, Latin-1 and — usefully — Hiragana, so
   "Beyoncé"/"Mötley Crüe"/"Björk" render fine, but **not** Latin Extended-A ("Dvořák," Turkish
   ı/ğ), Cyrillic, Katakana/Kanji, Hangul, or the typographic punctuation TIDAL's own metadata
   actually uses (curly quotes, em/en dashes, ellipses) unless normalized first. A missing glyph
   silently renders as a blank cell — worse than a visible failure, since nothing looks wrong at a
   glance. The bigger problem is width, not characters: every size tier costs at least 4 terminal
   columns per character (`Quadrant`, the only tier using glyphs common to ordinary terminal
   fonts, costs exactly 4; `Full`/`*Height` cost 8), against a guaranteed ~20 columns next to the
   cover (`MIN_TEXT_WIDTH`, `covers.rs:243`) — most real TIDAL titles simply would not fit even at
   the cheapest tier. **Decided: bold-weight hierarchy only for #124** (`Modifier::BOLD` on its
   own line, no new dependency) — `tui-big-text` stays a possible, explicitly optional follow-up
   PR, not blocking this issue, with a normalize-then-fits-or-fall-back-to-bold rule already
   designed if it's ever picked up (never truncate a big-text title, never leave blank cells).
2. **Whether to lift the 16-ANSI-color deferral.** That deferral (see the 2026-09-xx entries
   above) was explicitly left open-ended — "once covers make it worth having" — and covers have
   shipped. **Decided: no, not now.** #124 is solved entirely with weight (bold vs. dim) inside
   the existing 16-color system; true color (or a cover-derived accent) is real scope for a
   separate issue, not something to fold in here just because the deferral's own condition
   technically became true.
3. **Where the bigger title lives.** The bottom bar's height (`BAR_HEIGHT = 5`) is a deliberate,
   tested invariant from #28 — "the bar's height never depends on what is playing," with a
   regression test pinning the quit-key row to the same screen row in every connection state.
   Growing the bar to fit a taller title would reopen that invariant. **Decided: the title lives
   in the header beside the cover instead** (`now_playing_header`, untouched by #28's own
   invariant), and that header is now reserved by screen size even with no cover/no image-capable
   terminal, so the bigger title is not conditional on `ratatui-image`'s own capability detection.
   The bar's own `connected_line()` keeps showing one compact line (state + `Artist - Title`, via
   the new `fmt::track_name` below) exactly as before.
4. **Whether splitting the artist out of `title` belongs in #124 at all.** It is really a
   prerequisite data-model change (a protocol version bump), not itself a layout change.
   **Decided: yes, but as its own PR, landed before any visual work**, so the two concerns (wire
   shape vs. presentation) stay cleanly separated and neither PR is stuck waiting on the other's
   review.

**Part 1 (this part, merged): protocol 1.8 → 1.9, no visible change.** The artist name was always
available from TIDAL at track-open time — `tidlers`' `Track.artist`/`Track.artists` — but
`TidalOpener::describe()` (`openers.rs`) joined it into `title` immediately
(`format!("{} - {}", artist.name, title)`), before the daemon, the protocol or the TUI ever saw
them apart. Catalog views (search/album/artist/library) already carried a real, structured
`artists: Vec<ArtistRef>` the whole time — this was never a TIDAL limitation, only something
thrown away specifically on the now-playing path.

Kept them separate instead: `SourceInfo.artist`/`QueueTrack.artist`/`engine::TrackMeta.artist`,
all `Option<String>`, threaded through `Queue::open_entry`'s existing title/cover/duration
fill-in (`.or(item.track.artist)`, same pattern as the rest) and `phoniad`'s `queue_add_from`
(joining multiple credited artists with `", "`, matching the catalog's own `fmt::artists`
convention, rather than only ever using the first). On the wire, `artist: Option<String>` is new
on `dto::Track`, `dto::QueueItem` and `proto::Event::TrackStarted`, each `#[serde(default)]` so an
older 1.8 client deserializing a 1.9 server's message just gets `None` and keeps working — `title`
itself changes meaning (no longer includes the artist), which is a real, if harmless, behavior
change for any 1.8 client: documented here rather than silently shipped.

**"No visible change" was a deliberate constraint on this part, not just a description**: a new
`phonia_ipc::fmt::track_name(title, artist, source)` (the shared formatting module every client
already uses for `ms`/`verdict`/etc.) recombines `title`+`artist` back into the same `Artist -
Title` shown before, with the same source/`"?"` fallbacks `title.as_deref().or(source)` used to
have — applied everywhere that string used to be built ad hoc: `phonia ctl status`/`queue
list`/`watch`, the no-daemon `phonia play`'s own status line and queue listing, and the TUI's
`now_playing_header`/`connected_line`/queue list. One regression test
(`an_album_is_added_with_the_titles_and_lengths_that_came_with_its_listing`) caught the one
genuine behavior change needed fixing before merge — it had asserted the old joined string, which
is now the correct place to assert `title`/`artist` as two separate fields instead.

Part 2 (merged, last) is the actual visual work, per decisions 1-3 above. `now_playing_header`
(`view/mod.rs`) splits what used to be one `fmt::track_name` line into the title alone, styled
`theme.accent` -- already bold (plus green, with color) since that style already existed for this
exact line; no new theme style was needed, only reusing it for less text. The artist, when known,
gets its own line beneath it in `theme.dim`, prefixed `◉ ` (a plain Unicode glyph, not a Nerd Font
icon or a downloaded image -- portable, and the only one of the three icon options that didn't
need a second image fetch or risk being illegible at 1-2 cells, per the investigation).

**The header is now reserved whenever a track is playing, not only when a cover could show.** A
new `HEADER_TEXT_ROWS = 4` fixed-height path in `draw_queue` sits alongside the existing
image-sized one: when `covers.picker()` is `None`, there's no cover id, or the image genuinely
doesn't fit, but a track is still playing, the header reserves exactly 4 rows (title, artist,
quality, the same trailing blank line it always had) at full width instead of reserving nothing.
This is deliberately *not* scaled to screen height the way the cover's own reservation is (`(area.
height / 3).clamp(6, 12)`): that scaling exists so a *picture* looks reasonably sized on a tall
terminal, which has no equivalent for plain text -- four lines of text never benefit from more
room, so the height is simply fixed at exactly what the content can ever be, content is never
taller than its own reservation. This follows the same "reserved on content existing, never on
content having arrived" discipline #24's own cover reservation established (`draw_queue`'s
existing comment on the image path), now applied to the no-cover path it never covered before.
`BAR_HEIGHT` and #28's own fixed-height-bar invariant are completely untouched: `connected_line()`
still shows one compact `Artist - Title` line via part 1's `fmt::track_name`, exactly as before.

A new test, `the_title_and_artist_show_above_the_queue_even_with_no_cover_at_all`, pins this down
directly (a track playing, no cover, `Covers::disabled()`, asserting both the title and `◉ Artist`
render, with the queue list still visible beneath). The existing
`with_covers_off_or_nothing_playing_the_queue_layout_is_exactly_as_before` test still passes
unmodified -- not because nothing changed (the header's presence genuinely did), but because that
test only ever compares two covers-disabled renders against *each other*, both of which gained the
new header identically, so the comparison it actually makes (whether a cover id with no picker
differs from no cover id at all) still holds.

**Verified live, not only with `TestBackend` unit tests**: a scratch daemon on a PipeWire null
sink, a real TIDAL track ("Sultans Of Swing," Dire Straits) played through a real pty, confirming
`Sultans Of Swing` rendered as its own bold line immediately followed by `◉ Dire Straits` on the
next line, with the queue list and the bar's own compact line both still showing correctly beneath
and below it.

This closes #124: both parts of the approved plan are merged.

## 2026-10-07 — #32 part 1: lyrics read raw, like search already does, not through `tidlers`

The next issue of Phase 4, body: "Mostrar letras sincronizadas con la reproducción en la TUI,
obtenidas a partir de la pista actual" (show lyrics synced to playback in the TUI, for the current
track).

TIDAL's endpoint is `GET /tracks/{id}/lyrics` on the same host `playbackinfopostpaywall` already
uses (`tidlers::urls::API_V1_LOCATION`), confirmed externally (the `minim` Python library's
documented `PrivateTracksAPI.get_track_lyrics`, and community LRC-export tools) before being
confirmed again directly against a real account in this part. The answer has `lyrics` (plain,
unsynced text) and `subtitles` (the time-synced version, LRC format: lines like
`[01:02.34]Some words`).

**`tidlers` 0.5.0 (already a dependency) wraps this exact endpoint, `TidalClient::get_track_lyrics`
(`~/.cargo/registry/.../tidlers-0.5.0/src/client/api/track.rs:276-294`) — but its `LyricsResponse`
type (`.../tidlers-0.5.0/src/client/models/track/mod.rs:64-72`) has no field for `subtitles` at
all**, confirmed by reading the struct directly, not inferred: only `track_id`, `lyrics_provider`,
`provider_commontrack_id`, `provider_lyrics_id`, `lyrics: String`, `right_to_left: bool`. No
`#[serde(deny_unknown_fields)]` either, so calling `tidlers`' own wrapper parses successfully and
silently drops exactly the field #32 is about. This is the same situation `catalog/remote.rs`'s own
module doc already describes for why it makes its own HTTP calls instead of using `tidlers`'
search/listing calls (required fields TIDAL sometimes omits, breaking the whole answer) — lyrics is
the second, independent case of it, not a new problem to solve differently. `TidalCatalog::
artist_bio`/`bio_from` (a 404 means "no bio," not an error) is the closest existing precedent and
is what `track_lyrics`/`lyrics_from` mirror directly, down to folding a 200-with-everything-blank
response into the same `None` a 404 gives (confirmed as a real, not hypothetical, case in part 2 of
#25/#26's own investigation style: never assumed, always checked against a real response before
shipping).

**Decided with the user** (recommended options throughout, via `AskUserQuestion`): (1) **pull, not
push** — a client asks for lyrics (a new `Request::Lyrics` protocol addition, part 2) only when it
actually opens the Lyrics panel or the track changes while that panel is open, rather than the
daemon fetching lyrics for every track regardless of whether anyone looks — avoids an unwanted
network call per track and keeps the protocol simpler (no new `Event`, no staleness-gating logic
like `SinkReport::applies_to` had to grow); the cost is a short loading state the first time a
track's panel opens, gone on reopening thanks to the daemon's own cache; (2) when there's plain
text but no synced version, show it unsynced with a "not synced" notice, rather than hiding lyrics
that do exist just because they aren't timed; a track with nothing at all says so plainly; a local
file says lyrics are TIDAL-only, since it has no TIDAL id to look up and guessing by title/artist
risks the wrong song's lyrics entirely; (3) caching is in-memory only, bounded, on the daemon
(matching `TidalOpener`'s own `delivered_tiers` precedent) — nothing persisted to disk, no
precedent for that anywhere in this project; (4) a fourth TUI section, `Section::Lyrics`, not an
overlay or a single-line hint under the title — synced lyrics follow playback on their own (current
line centered and bold, sung lines dimmed, no manual scroll needed), plain lyrics scroll manually
like the help panel already does; (5) right-to-left text (Arabic, Hebrew) is right-aligned and left
to the terminal to order correctly — `ratatui` does no bidi shaping of its own, and attempting it
by hand would be a lot of work for a corner case. A `CAP_LYRICS` capability bit is new (so an older
daemon or a client talking to one can tell lyrics support apart from catalog support generally),
settled without needing to ask, the same reasoning `CAP_QUALITY` already established when
`SetMaxQuality` shipped.

**Part 1 (this part, merged): `phonia-core` only, no protocol change.** `Catalog` (the trait both
`TidalCatalog` and `fake::FakeCatalog` implement) gains `track_lyrics(id) -> Result<Option<Lyrics>,
CatalogError>`; `Lyrics { lines: Vec<LyricLine>, plain: Option<String>, right_to_left: bool,
provider: Option<String> }`, `LyricLine { at: Duration, text: String }`. `catalog/remote.rs` adds
`RawLyrics`/`lyrics_from`/`parse_lyrics`, calling the endpoint through the catalog's own existing
`get()` helper (the same one `search`/`album`/`artist_bio`/etc. already use) — no new session or
credentials plumbing needed, it was already there. A new, pure `catalog/lrc.rs` module parses the
LRC text: one or more leading `[mm:ss]`/`[mm:ss.xx]`/`[mm:ss.xxx]` tags per line (a repeated chorus
line gets one `LyricLine` per tag), metadata tags (`[ar:]`, `[ti:]`, `[length:]`...) ignored,
`[offset:±ms]` shifting every timestamp from that point on, a timestamp with nothing after it kept
as an empty line (TIDAL's way of marking an instrumental gap — dropping it would make the display
look stuck on the previous line during that gap instead), a malformed line skipped without losing
the rest of the parse, output always sorted by time regardless of source order. `fake::FakeCatalog`
gains `with_lyrics(id, Lyrics)` and records the call like every other method does, for tests
upstream of this that need a track with (or without) lyrics.

**Verified live against a real account, not assumed from documentation alone**: Dire Straits'
"Sultans of Swing" (id `233059491`, the same track used throughout #30/#120's own real
verifications) parsed into 39 correctly time-ordered lines, provider `MUSIXMATCH`, first line
`12.44s "You get a shiver in the dark"` — matching the real song, confirming the LRC parser against
a genuine response rather than a hand-built fixture. A genuinely instrumental track (id `518338`)
correctly answered `None`, settling (for this account, this track) that a lyrics-less track folds
cleanly into the same `bio_from`-style handling rather than needing a separate code path — though
whether that specific track 404s or 200s-with-blank-fields on TIDAL's side was deliberately left
unlogged in the test output in favor of the already-correct `None` outcome either way, since
`lyrics_from`/`parse_lyrics` handle both identically by design.

Part 2 (not started) is the wire protocol: `Request::Lyrics`, `CAP_LYRICS`, protocol 1.9 → 1.10,
the daemon-side in-memory cache. Part 3 (not started) is the TUI panel itself.

## 2026-10-07 — #32 part 2: `Request::Lyrics`, the daemon's own cache, `ctl lyrics`

Protocol 1.9 → 1.10. `Request::Lyrics { id }`, answered with `Payload::Lyrics { id, lyrics:
Option<Lyrics> }` — `id` is repeated in the answer, the same reason `Payload::Tracks`/`Albums`
repeat the `from` they were asked about: a client that moved on to another track by the time a slow
answer arrives needs to tell "stale" from "current" without guessing from arrival order alone. New
wire DTOs `Lyrics { lines: Vec<LyricLine>, plain: Option<String>, right_to_left: bool, provider:
Option<String> }` and `LyricLine { at_ms: u64, text: String }`, mirroring `phonia-core`'s own types
from part 1 field for field except `at_ms` in place of a `Duration` (the wire is plain JSON
everywhere else too: `TrackSummary::duration_ms`, `Status::position_ms`, etc. — nothing here is a
new convention). A new `CAP_LYRICS` capability, announced only alongside `CAP_CATALOG` (no catalog,
no lyrics either): `phoniad::Daemon::hello()` pushes it right after `CAP_CATALOG`, matching how
`CAP_QUALITY` and the others were each added when their request shipped.

`Daemon::lyrics()` is read-only like `search`/`album`/`artist` (no `control_lock`), refused with
`ErrorCode::Unsupported` through the same `catalog_or_refuse` helper, and `server.rs` runs it
through `run_beside` alongside them: TIDAL may take a moment, and a slow lyrics fetch must not hold
up the rest of a connection's requests (covered by
`asking_for_lyrics_does_not_hold_up_the_requests_behind_it`, copying the existing
`asking_for_an_artist_does_not_hold_up_the_requests_behind_it`/`listing_an_album_does_not_hold_up_
the_requests_behind_it` pattern with a `.delayed()` fake catalog).

**The in-memory cache decided in part 1** is a new `LyricsCache` private to `daemon.rs`: a
`HashMap<String, Option<ipc::Lyrics>>` plus a `VecDeque<String>` for FIFO insertion order, capped
at 64 tracks (`LYRICS_CACHE_CAPACITY`) — hand-rolled rather than pulling in an `lru` crate, since
nothing else in the workspace depends on one and a 64-line structure needs no library for
eviction this simple. Critically, **only `Some`/`None` answers are cached, never a `CatalogError`**
— a transient TIDAL failure (rate limited, briefly unavailable) must stay retryable the next time
the panel is reopened, not stick as a cached failure until the daemon restarts; covered by
`a_lyrics_failure_is_not_cached_and_can_be_retried` (two failing asks, two calls reaching the fake
catalog) against `lyrics_answer_the_id_asked_for_and_are_cached_after_the_first_ask` (two successful
asks, one call). Lost on restart, same as every other daemon-side cache in this project — nothing
here is persisted to disk.

A new `phonia ctl lyrics [<id>]` prints synced lines as `[m:ss] text` (via the existing
`phonia_ipc::fmt::ms`) or the plain text with a "not synced" note, falls back to the track playing
now (its `tidal:` source, stripped of the prefix) when no id is given, and refuses plainly for a
local file playing (no TIDAL id to look up) or nothing playing at all — the same shape
`require_catalog` already gives `album`/`artist`/`library`, extended with the extra `CAP_LYRICS`
check since an older daemon could have `CAP_CATALOG` without it.

**Verified live against the real daemon and the real account** (this part's end-to-end check,
standing in for a client exercising `Request::Lyrics` before the TUI exists to do it): `phonia ctl
lyrics 233059491` printed all 39 lines of "Sultans of Swing" timestamped `[m:ss]`, ending with
"Lyrics via MUSIXMATCH"; `phonia ctl lyrics 518338` (the instrumental) answered "TIDAL has no
lyrics for this track"; with Sultans of Swing queued and playing, `phonia ctl lyrics` with no id
resolved to the same 39 lines automatically.

Part 3 (not started, last) is the TUI panel itself: `Section::Lyrics`, current-line tracking for
synced lyrics, manual scrolling for plain ones.

## 2026-10-07 — #32 part 3 (last): one scroll offset, auto or manual, for both kinds of lyrics

A fourth sidebar section, `Section::Lyrics` (key `4`, `Group::Panels`), closing #32. Planned with
Opus from a read-only Explore investigation of `phonia-tui`'s existing precedents (`view/mod.rs`'s
`draw_main` dispatch, `queue_lines`' current-row styling, `view/library.rs`'s loading/failed/done
pattern, `cursor.rs`'s lack of a stored viewport offset, `Found<T>`'s TIDAL-pagination shape, and
the project's several existing "is this answer stale" mechanisms); the user then chose, against the
plan's own recommendation, to allow overriding the auto-follow of synced lyrics by scrolling
manually (not just of unsynced plain text) — the rest of this entry reflects that choice, not the
original recommendation.

**State** (`crates/phonia-tui/src/lyrics.rs`, new): `LyricsState { id, generation, phase:
browse::Phase, lyrics: Option<phonia_ipc::Lyrics>, scroll: Option<usize> }`, one held in
`app::State.lyrics`, replaced (never mutated in place) whenever a fetch starts for a different id —
a track change while the panel is open drops the old track's lyrics and shows "Loading..." for the
new one at once, not the old lyrics under the new title, since lyrics are pulled per track, not
merged. `browse::Phase` (already shared by the library and every browse view) is reused rather than
inventing a fourth loading-state enum.

**One scroll model for both kinds of answer.** `LyricsState.scroll: Option<usize>` is `None`
(auto) until the user scrolls, then an explicit row offset kept until the track changes. With no
override, synced lyrics center on the line being sung (`lyrics::current_line` -- the last line
whose timestamp has passed, by `partition_point`; `lyrics::centered_first` -- `current -
rows/2`, clamped) and plain text starts at the top (`lyrics::auto_offset`, 0 for plain, computed
for synced). `app::scroll_lyrics` (mirroring `scroll_help`'s shape) computes the same baseline,
applies the pressed key's delta, clamps to `lyrics::max_scroll` (the line count, or the plain
text's line count, less however many rows the panel has), and stores the result as the new
override. This was deliberately **not** two separate mechanisms (an auto-follow cursor for synced,
a stored offset like `help_scroll` for plain) since one model that can be either computed or
overridden covers both without a "normally computed, but sometimes not" special case in the view
itself, and it is what let scrolling-with-override fall out of the help-scroll precedent almost for
free once the user asked for it.

**A bug the live check against a real daemon caught, not a review**: the first version set
`scroll` to `Some(new)` on every keypress, including one that happened to change nothing (nowhere
yet to scroll, every line already fit on screen). That quietly locked the panel out of auto-follow
from then on, invisibly, until the terminal was later resized smaller and it stopped centering on
the current line for no apparent reason. Fixed by only committing to manual mode when the computed
offset actually differs from what auto-follow is showing right now
(`current.scroll.is_none() && new == auto` stays in auto mode) -- caught by testing the TUI live
against the user's own already-running daemon (a second, read-only client, careful not to send any
request that would disturb its paused track), not by the unit tests, none of which happened to
resize the terminal mid-session the way a real one can.

**Fetch trigger**: one hook, `app::maybe_load_lyrics`, called from `update()` right after
`maybe_load_library`'s own (same "ask the moment the section is shown, not on a dedicated key"
shape). It fetches when the Lyrics section is open, the connection has `CAP_CATALOG` and the new
`CAP_LYRICS`, the current track has a TIDAL id (`lyrics::tidal_id`, stripping `tidal:` the same way
`phonia ctl lyrics` already does), and either nothing is held for this id yet, it is a different
id, or `retry` is set and the last fetch failed. `retry` is true on entering the section and on
reconnecting while already in it (the daemon caches `Some`/`None` but never a failure, so a failed
fetch is worth trying again without a dedicated retry key) -- leaving the panel and returning is
the other retry path. Pull, never pushed: a `TrackStarted` while the panel is closed changes
nothing, since the hook only acts when the section is actually shown.

**Staleness**: `Tag::Lyrics { generation }` (not the id itself -- `Tag` derives `Copy`, which a
`String` field would break). `on_response` drops an answer whose generation no longer matches
`state.lyrics`'s, the same pattern `Tag::Search`/`Tag::Library` already use, rather than a new one.

**Rendering** (`crates/phonia-tui/src/view/lyrics.rs`, new): the current line is marked `>` (not
`▶`, so it reads identically on a terminal with poor Unicode support, and matches the exact glyph
`queue_lines` already uses for "the entry playing") in `theme.accent`; lines already sung are
`theme.dim`; upcoming ones are plain `theme.text` -- the same three-tier styling `queue_lines`
established for "selected / current / plain", just without a `theme.selected` tier, since there is
no cursor to select a row with here. Right-to-left text is right-aligned per line
(`Line::alignment(Alignment::Right)`), no bidi shaping attempted. The provider credit
("Lyrics via {provider}") is a dim footer row outside the scrollable body when there is one; an
unsynced plain answer gets a dim notice row above it. No lyrics at all, a local file, a missing
capability, and a failed fetch each say so in place of the body, the same message styles
`view/library.rs` already established for its own no-data cases.

**Verified live against the real daemon, the real account, and a track actually playing** (not a
synthetic fixture): with the user's own `phoniad` already running a paused track (Watain, "De
Profundis"), `phonia tui` connected as a second, read-only client (no playback-affecting key
pressed, so as to not disturb the session already in progress) showed its real synced lyrics,
correctly auto-centered on the line being sung, "Lyrics via MUSIXMATCH" credited at the bottom --
and, as above, is what caught the auto-follow-lockout bug before it shipped.

## 2026-10-08 — #39 part 1: TIDAL's real playlist-folder API, read into `phonia-core`

Planned with Opus (Phase 4, next after #32). Nothing in the codebase or in `tidlers` wraps this
endpoint usefully, so the plan itself had to investigate TIDAL's real v2 "My Collection" API
first. `tidlers-0.5.0` (already vendored) has unused calls against
`https://api.tidal.com/v2/my-collection/playlists/folders/*` (create-folder, remove,
flattened-folders-only) but no call to list a folder's actual contents, and its own models
require every field — the same fragility that already justified bypassing `tidlers` for every
other catalog call (see this file's 2026-09-27 entry). The real listing call, confirmed live
against this account below, is `GET /my-collection/playlists/folders` with
`folderId=root|<uuid>`, `order`, `orderDirection`, `offset`, `limit`.

**User's 4 decisions, all = recommended:** (1) read-only for now — show the folder tree already
built in TIDAL's own app; creating/renaming/moving a folder from the TUI is a separate future
issue, same reasoning as #21 leaving favorite-editing out of scope; (2) a folder's contents show
a playlist the user only *follows* exactly like TIDAL's own app does, not filtered down to only
the ones they created — a deliberate, scoped exception to `my_playlists`'/#21's "owned only"
rule, which stays as-is for the flat list; (3) the "Your playlists" library tab becomes the root
of the folder tree (sub-folders first, then loose playlists) rather than a separate tab; (4)
sorted by name, folders before playlists, for a tree that reads top-to-bottom rather than a feed.

**Real investigation against this account** (a test folder named "test" with one followed
playlist inside, made for this check): the v2 answer's envelope is
`{"items":[...],"totalNumberOfItems":N,"lastModifiedAt":"..."}` — unlike every v1 listing already
used here, it never echoes back an `offset` (and has no cursor either, despite `tidlers`' own
`FolderListResponse.cursor` field suggesting one), so `parse_folder_page` keeps the caller's own
requested offset rather than trusting a field that isn't there. Each item is
`{"trn","itemType":"FOLDER"|"PLAYLIST","name","parent","data":{...}}`; a `FOLDER`'s `data` has
its own `id`/`name`/`totalNumberOfItems`; a `PLAYLIST`'s `data` is shaped exactly like the
existing `RawPlaylist` (`uuid`, `title`, `creator`, `numberOfTracks`, `duration`, `squareImage`),
reused as-is rather than duplicated. Confirmed live: the one playlist inside "test" has
`creator: {"id":0,"name":null,"type":"TIDAL"}` — a followed, not owned, playlist — which is what
decision (2) above is about, and is why `playlist_folder` does not apply `my_playlists`'
creator-id filter.

**`catalog::FolderEntry`** (`Folder { id, name, item_count }` or `Playlist(Playlist)`) and
`Catalog::playlist_folder(folder: Option<String>, offset, limit)` (root when `folder` is `None`)
added to the trait, `TidalCatalog` (new `get_v2`, parallel to the existing v1 `get`, since this is
the first v2 call the project makes) and `FakeCatalog` (`with_folder(folder, entries)`, keyed by
`Option<String>`). Unknown item types (TIDAL may add kinds beyond folder/playlist later) are
skipped, not a hard failure, matching every other listing's own "one bad item doesn't fail the
page" rule.

**3-part plan, this is part 1**: part 2 is the wire protocol (1.11, additive:
`Request`/`Payload::PlaylistFolder`) and the daemon handler; part 3 is the TUI — the "Your
playlists" tab becomes the folder root, opened and nested through the existing `browse::Stack`
exactly like an album or artist already is (a sub-folder is just another pushable view), closing
#39. A follow-up issue, not scoped here, would cover creating/renaming/moving folders through the
v2 API's own `create-folder`/`remove` calls `tidlers` already wraps.

Verified live end-to-end in `a_real_playlist_folder` against the real account (root, then the
real "test" folder's one followed playlist) — see that test's own doc comment for the exact
confirmed shape. Full workspace green, fmt+clippy clean.

## 2026-10-08 — #39 part 2: wire protocol 1.11 and the daemon handler

`Request`/`Payload::PlaylistFolder { folder, offset, limit }` (additive, protocol 1.10 → 1.11),
under the existing `catalog` capability — no new capability, same as `Playlists`/`Library`,
since `playlist_folder` costs exactly as much as those already do and nothing about it needs its
own feature flag. `dto::FolderEntry` is tagged (`{"type":"folder"|"playlist",...}`); its
`Playlist` variant wraps the existing `PlaylistSummary` as an internally-tagged newtype rather
than duplicating its fields — confirmed by the golden test that serde merges the tag with the
wrapped struct's own fields exactly as hoped, with no special-casing needed. An `Unknown` variant
covers an item type a future daemon/TIDAL adds and this client doesn't know, same as every other
tagged wire enum here.

The daemon's `playlist_folder` handler is a direct mirror of `playlists`/`library`: refused with
`Unsupported` when there is no catalog, paged the same way, `convert::folder_entry` mapping the
core `FolderEntry` to the wire one. It is dispatched the same way `Playlists`/`Library` already
are (the default `Daemon::handle` path), not through `run_beside` — matching its two closest
siblings by request shape and cost, rather than `Lyrics`/`Search`, which do use `run_beside` for
reasons specific to them.

`phonia ctl folder [<id>]` was added alongside (not originally scoped as its own PR step, but
every previous protocol addition here has shipped with matching `ctl` support in the same
breath, so this followed that precedent): prints a folder's contents, sub-folders first, each
row ending with the id to open it (`folder <id>`) or queue it (`playlist <id>`). No id means the
root of "My Collection".

Verified live end-to-end against the real account: a scratch daemon on a throwaway PipeWire null
sink, `phonia ctl folder` showed the real "test" folder, `phonia ctl folder <its id>` showed the
real followed "Dark Jazz" playlist inside it, `--json` printed the matching wire shape — then shut
down cleanly, sink unloaded, nothing left running. Full workspace green (fmt+clippy clean); new
tests in `phonia-ipc`'s golden suite (the request/response pair, the version bump), `phoniad`'s
protocol suite (folder contents told apart from a sub-folder, opening a sub-folder by id, the
no-catalog refusal, added to the existing "none of these work without a catalog" list), and
`phonia`'s own `ctl` formatting tests.

Part 3 (next, last): the TUI — the existing "Your playlists" library tab becomes the root of the
folder tree, nested through the same `browse::Stack` an album or artist already nests through.
Closes #39 once merged.

## 2026-10-08 — #39 part 3 (last): the Playlists tab becomes the folder tree, closing #39

A new `browse::FolderView` (`folder: Option<String>`, `name`, `phase`, `entries: Found<FolderEntry>`)
and `View::Folder`, pushed onto the exact same `library_views: Stack` an opened album or artist
already nests through — a sub-folder opens, and nests further, for free from `Stack` alone, no
new nesting mechanism. A playlist inside a folder opens exactly like one anywhere else
(`open_track_list`); a sub-folder opens into another `FolderView` (`open_folder_view`); both are
reached through one shared `act_on_folder_entry`, called from the library's own root level and
from an already-opened `FolderView` alike, so the two levels (root vs. nested) share identical
Enter/`a`/`A` behavior rather than two parallel implementations. Read-only, as decided in part 1:
`a`/`A` on a sub-folder do nothing (there is no sensible "add a whole folder" without recursing).

**The library's root level needed its own request, not a reuse of `Payload::Library`.** The
"Your playlists" list used to come free with `Request::Library`'s own `my_playlists` field; that
field is flat and owned-only, the wrong shape for a folder root, and changing its *type* on the
wire would silently break an older client's parsing instead of being additive — so it stays on
the wire untouched (an older client, or `phonia ctl library`, still sees the old flat list) and
is simply no longer read here. The root folder is fetched by its own, already-existing
`Request::PlaylistFolder { folder: None, .. }` (from part 2), fired at the exact same moment as
`Request::Library` (`Tag::LibraryPlaylists`, a new tag paired with `Tag::Library`, both sharing
`LibraryState.generation` so a reconnect invalidates both together). This is also why
`LibraryState` grew a second, independent `playlists_phase: Phase`: the Playlists tab's own
"loading / failed / done" no longer has to agree with the other two tabs' `phase`, since it is
genuinely a separate request that can succeed or fail on its own schedule. Pagination needed no
new mechanism at all: `next_page`/`add_page`/`page_failed` were already generic over which tab,
so the Playlists tab's "more" page just asks `Request::PlaylistFolder` instead of
`Request::Playlists` through the exact same `Tag::LibraryMore` path everything else already used.

**`library::Selected` collapsed `Playlist(&PlaylistSummary)` into `Entry(&FolderEntry)`.** The old
variant only ever came from the flat list, which no longer exists as something to select from;
every folder-tree row (a sub-folder or a playlist, owned or followed) is now one `FolderEntry`,
read the same way regardless of position (library root or a nested `FolderView`).

**Real investigation done, one real limitation hit and accepted, not solved.** The code itself
was verified thoroughly: 308 `phonia-tui` unit/`TestBackend` tests (up from 280), including the
exact nested flow (open a sub-folder, see its real contents, page past 50, open a playlist found
inside it, close back down to the root) and a screen-rendering test asserting a folder row
("`Moods/ (1 item)`") reads differently from a playlist row on the same list. A live, real-account
end-to-end attempt was also made for this part (beyond part 1/2's own real-API/real-protocol
checks): a scratch `phoniad` on a throwaway PipeWire null sink, `phonia tui` driven through a
forked pty sending the real key sequence (library → Playlists tab → the real "test" folder →
the real "Dark Jazz" playlist inside it → back out → quit). The daemon side answered correctly
throughout (confirmed separately via `ctl folder` in part 2) and the TUI process never panicked
or died across the whole sequence — but the pty harness could not be made to show the *rendered*
screen text at all this time: the TUI's own startup handshake (terminal capability queries for
truecolor/graphics support, e.g. a Kitty graphics protocol probe and a cursor-position report)
blocks waiting for responses a bare `pty.fork()` harness never sends, so nothing past that
handshake was ever captured. This is the same class of pre-existing, already-documented pty
limitation noted in earlier sessions (a `q` keypress not reliably observed exiting the process
through this same kind of harness) — not a regression from this change, and not chased further
here either, for the same reason: the process-survives-every-keypress check it CAN do still
passed, and the actual logic is already the most heavily unit-tested part of this whole issue.

Full workspace green, fmt+clippy clean. README/ROADMAP/DECISIONS.md all updated — **this closes
#39**, all 3 parts (PRs to follow this entry).

## 2026-10-08 — #33 part 1: `Catalog::track_radio`, using `/tracks/{id}/radio` over the two-step mix

Planned with Opus (Phase 4, next after #39). The planning investigation couldn't run live (read
only), so the plan's own first step — confirming the real shape — became part 1's own first
action, the same escalation #39's own PR1 used.

**User's 4 decisions, all = recommended:** (1) scope is on-demand track radio (browse/queue) plus
autoplay; personal "My Mixes" (a different, uninvestigated set of endpoints) is a future issue;
(2) autoplay defaults to `off`, with a runtime toggle that is not persisted — same shape as
`SetMaxQuality`; (3) the autoplay seed is the last track that played, refilling with ~10 tracks
once the last queued entry starts (not a fixed original seed, not a whole 100-track page at once);
(4) autoplayed tracks are plain queue entries, no new `QueueItem` field.

**Real investigation, live against this account** (seed `33723914`, Korn - "Falling Away from
Me", a track id already known real/streamable from this file's own earlier album-listing
checks): `GET /tracks/{id}/mix` returns just `{"id":"<mixId>"}`; that mix's own
`/mixes/{mixId}/items` and `GET /tracks/{id}/radio` directly were, as far as checked, the same
100-track list — `radio` gets there in one request instead of two, which matters because autoplay
will call this repeatedly, so `track_radio` uses `/tracks/{id}/radio` and the mix endpoints are
not wired up at all. **Confirmed, and the reason for `parse_radio`'s one real behavior**: the seed
track itself always comes back as the FIRST item of its own radio — `Catalog::track_radio` filters
it out (`item.id != seed`) before returning, since nothing that asks for a track's radio wants
that same track handed back; `total` stays TIDAL's own count regardless (same "a page shorter than
the total says is fine, that's TIDAL's count" precedent `parse_track_items` already set for
videos left out of an album/playlist listing). Also confirmed: `radio`'s `items` are bare tracks
(no `{"item":...}` envelope, unlike a playlist's or an album's own listing) — already handled by
the existing `parse_track_items`, which tolerates either shape, so no new parsing had to be built,
only a thin `parse_radio` wrapper that filters the seed.

**6-part plan**, this is part 1: `Catalog::track_radio(id, offset, limit) -> Page<Track>` added to
the trait, `TidalCatalog` (`/tracks/{id}/radio`, `parse_radio`) and `FakeCatalog`
(`with_radio(seed, tracks)`, filtering the seed the same way so a test against the fake behaves
like one against the real catalog). Part 2 is the wire/daemon addition — a new
`CatalogRef::TrackRadio { id }` reusing the EXISTING `Request::Tracks`/`Payload::Tracks` and
`Request::QueueAddFrom` machinery (which already pages/queues any `CatalogRef`), so this is
expected to need no new protocol request type, only a new tagged variant plus one daemon dispatch
arm, cheaper than #39's own protocol bump. Part 3 is `ctl`/the TUI's on-demand "open this track's
radio" action. Parts 4-5 are the autoplay setting and its real behavior: the architectural
decision (found by reading the actual code, not assumed) is that autoplay belongs entirely in
`phoniad`, hooked into the EXISTING prefetch mechanism (`maybe_prefetch`, which already looks ~30s
ahead and opens the next track for gapless joins) rather than reacting to `Event::QueueExhausted`
-- by the time the queue is reported exhausted the engine has already released the DAC, so
reacting there would cost a gap and a re-acquire; appending tracks while the last queued entry is
still playing keeps gapless intact. `Repeat::One`/`Repeat::All` never trigger it, by construction
(the queue's own `peek` cannot reach "nothing more" in those modes unless the queue is genuinely
empty). Part 6 is the TUI's autoplay toggle, closing #33.

Verified live end to end against the real account (`a_real_track_radio`, `--ignored`). Full
workspace green, fmt+clippy clean.

## 2026-10-08 — #33 part 2: a track's radio needed no new wire request, only a new `CatalogRef`

A new `CatalogRef::TrackRadio { id }` (protocol 1.11 → 1.12), dispatched in the one place
(`track_page` in `daemon.rs`) both `Request::Tracks` (paging) and `Request::QueueAddFrom`
(queuing a whole list) already go through for every other kind of list — unlike #39's own
`PlaylistFolder`, which needed a genuinely new request/payload shape because `FolderEntry` isn't a
`Track`, this one slots into the existing `Track`-shaped machinery with a single match arm, no new
`Request`/`Payload` variant at all. `phonia ctl radio <id>` (new, lists it) and `queue add
radio:<id>` (new prefix in `catalog_source`, alongside the existing `album:`/`playlist:`) are the
only other additions.

Verified live end to end against the real account: a scratch `phoniad` on a throwaway PipeWire
null sink, `phonia ctl radio 33723914` printed a real nu-metal radio list (Slipknot, Limp Bizkit,
Pantera, System of a Down...) with the seed itself correctly absent; `--json` confirmed the wire
shape; `queue add radio:33723914` added all 100 real tracks to a real queue. Full workspace green
(2 new daemon protocol tests, 1 new golden test, 2 new `ctl` unit tests), fmt+clippy clean.

Next: the TUI's on-demand "open this track's radio" action (part 3), then the autoplay setting
and its real behavior (parts 4-5), then the TUI's autoplay toggle (part 6, closing #33).

## 2026-10-08 — #33 part 3: `o` opens a track's radio in the TUI; queue/now-playing deferred

A new `Action::OpenRadio` (key `o`, `Group::Search` like `a`/`A`, which also already work beyond
the Search section) and `browse::Header::Radio { title }` (title precomputed as `"Radio: <seed
track>"`, so `Header::title()` keeps returning a plain `&str` like its other two variants; `cover()`
is always `None`, a radio is not itself a TIDAL object with its own artwork). `open_track_radio`
is a two-line wrapper around the EXISTING `open_track_list` — a track's radio reuses the exact
same `browse::TrackListView`/`Stack` machinery an album or a playlist already opens into, so
nesting (a radio opened from inside an already-open album, or even from inside another radio)
falls out for free, same precedent as #39's folders nesting through the same stack.

`OpenRadio` is handled at the same three places that already resolve "the row under the cursor"
for `Activate`/`AddToQueue`/`AddNext` -- `act_on_result` (search), `act_on_library_result`
(library), `act_on_track_row` (a track already inside an open view) -- each gaining one early
branch: a `Track` row opens its radio, anything else (an album, a playlist, an artist, a
sub-folder) does nothing. Found and fixed one real latent bug while wiring this:
`act_on_folder_entry`'s own non-`Activate` branch for a `FolderEntry::Playlist` row unconditionally
built an "add to queue" request for ANY action that wasn't `Activate` -- harmless while the only
two non-`Activate` actions that could reach it were `AddToQueue`/`AddNext` (both correctly meaning
"add"), but `OpenRadio` reaching the same branch would have silently queued the whole playlist
instead of doing nothing. Fixed by checking for `AddToQueue`/`AddNext` explicitly rather than
"anything that isn't Activate".

**Deliberately out of scope for this part, and said so rather than silently skipped**: opening a
queue entry's or the now-playing track's own radio. Both need somewhere to SHOW the opened radio
that neither the Queue section nor a global "now playing" view currently has (`active_stack_mut`
only knows a stack for `Section::Search`/`Section::Library` today) -- building that is its own
small design decision (a new Queue-section stack? jump over to Search/Library and open it there?),
not something to improvise silently inside an unrelated implementation PR. Confirmed with a
regression test (`o_does_nothing_on_a_queue_entry_a_deliberate_follow_up_not_this_part`) that this
is the current, intended behavior, not an oversight to be caught by a future bug report.

4 new tests (12 total for this part across the 3 entry points plus the folder-bug regression and
the queue no-op), 312 `phonia-tui` tests passing (up from 308). Full workspace green, fmt+clippy
clean. No live pty-driven TUI check attempted this time -- #39's own part 3 already hit and
documented the same startup-handshake limitation in this exact harness; nothing new to learn from
repeating it, so the (thorough) unit/TestBackend coverage carries this part's verification weight,
same reasoning already recorded there.

Next: the autoplay setting (part 4, no behavior yet), then its real behavior in `phoniad` (part
5), then the TUI's autoplay toggle (part 6, closing #33).

## 2026-10-08 — #33 part 4: the autoplay setting, no behavior yet

Modeled like `shuffle`/`repeat`, not like `replaygain`: `Inner`/`Queue` grew an `autoplay: bool`
field, changeable at runtime (`Queue::set_autoplay`, a new `Request::SetAutoplay`), not a
config-file-only, set-once-at-startup value — the approved decision was a runtime toggle (like
`SetMaxQuality`), unlike `replaygain`, which genuinely has no runtime setter. `[playback]
autoplay` (default `false`, same "deliberate opt-in" reasoning as `replaygain`'s own default)
supplies the startup value, applied once via `queue.set_autoplay(...)` right after construction,
exactly where `replaygain`'s own startup value already is.

The flag travels on the existing queue snapshot (`ipc::Queue.autoplay`, `#[serde(default)]`,
protocol 1.12 → 1.13) rather than needing a new event: it is broadcast on `QueueChanged` for free,
the same way `shuffle`/`repeat` already are. A new `autoplay` capability is advertised only
alongside `catalog` (confirmed by a dedicated test: present when there's a catalog, absent
without one), since the behavior this setting will eventually enable needs TIDAL to fetch more
tracks from — there would be nothing for the flag to actually do on a daemon with no login.

`phonia ctl autoplay [on|off]` (no argument flips it, reading the current value from
`client.queue()` first) reuses the existing `MuteMode` (`On`/`Off`/`Toggle`) clap enum rather than
a near-duplicate — it is already exactly the shape this needs.

Verified live end to end against the real account: a scratch `phoniad` on a throwaway PipeWire
null sink, `ctl autoplay on` then a plain `ctl autoplay` (toggle) correctly flipped
`true` → `false`, visible in `ctl queue list --json`'s `autoplay` field each time, with the
queue's `version` incrementing only on a real change (confirmed by a dedicated unit test:
setting it to what it already was does not bump the version, same invariant `shuffle`/`repeat`
already hold).

This part is deliberately inert otherwise: nothing reads the flag to actually do anything yet.
Full workspace green (new tests in `phonia-core`'s queue, `phonia-ipc`'s golden suite including a
1.12-compat check that an older `Queue` answer still parses with `autoplay: false`, `phoniad`'s
protocol suite, `phoniad`'s own `convert`/`daemon` unit tests), fmt+clippy clean.

Next: the real behavior in `phoniad` (part 5) — hooked into the engine's existing prefetch
mechanism, not `Event::QueueExhausted`, so the DAC is never released and re-acquired for it, per
the architecture already settled in part 1's plan. Then the TUI's autoplay toggle (part 6,
closing #33).

## 2026-10-08 — #33 part 5: autoplay's real behavior, no engine change

Planned with Opus a second time for this part specifically, with full code access this time
(part 1's own plan was written without it). **Correction to part 1's own note**: that entry said
autoplay would be "hooked into `maybe_prefetch`". Reading the real code found this unnecessary —
`maybe_prefetch` already re-peeks the queue on every position tick, and does nothing (no cached
"nothing more" state) when it finds `Peeked::End`. So appending tracks while the queue's last
entry is already playing is picked up by the engine entirely on its own, gapless, the next time
it ticks — confirmed directly by a new `phonia-core` engine test
(`a_track_added_while_the_last_one_plays_is_picked_up_without_stopping`) that adds a second track
only after the first is already mid-write, blocked, and asserts one drain, two `TrackStarted` with
`gapless: [false, true]`, and the exact continuous sample stream. **The engine needed zero
changes for #33.** All the real work is in `phoniad`.

**The actual trap, confirmed by reading `audio_thread.rs`**: `Event::QueueExhausted` only fires at
the very end of `advance()` returning `None`, by which point `stop()` has already run and released
the DAC. Reacting there would be too late — autoplay has to notice *before* that, while the
engine is still playing the last entry, so the fetch has time to land before `QueueExhausted` ever
happens.

**Design**: `Inner::autoplay_due(&self) -> Option<ItemId>` (new, pure): the current entry, if
autoplay is on, repeat is off, and `peek(Advance::Auto)` already says `End` (which only Repeat::Off
can ever do — One always has something, All wraps — so checking repeat explicitly here is belt
and suspenders, not load-bearing). Exposed as `Queue::autoplay_due()`, read by `phoniad` from two
places: every `Event::TrackStarted` (the normal case) and every `Event::QueueChanged` (catches the
condition becoming true *without* a fresh start — autoplay turned on mid-track, repeat switched to
off, or the tracks that followed removed; confirmed with the user as wanted, not just a
side-effect).

A new, pure `phoniad::autoplay::Autoplay` state machine (unit-tested on its own, no network, no
locks) owns: which entry a fetch is running for, a generation number that makes a stale fetch
(superseded by a newer entry's fetch, or an explicit Stop/`QueueClear`) tell itself apart from the
one that matters, whether the queue ran dry *while* that fetch was in flight (so it should resume
playback once it lands), and the last TIDAL track that actually started (the seed when the newly
last entry is a local file, which has no radio of its own). `Daemon::consider_autoplay` (sync,
cheap) decides whether to start a fetch at all; `Daemon::run_autoplay` (spawned, async) does the
real `catalog.track_radio` call *without* holding `control_lock` (so it never holds up another
client's request), then takes `control_lock` only to re-check and act, the same ordering
`queue_add_from` already uses for every other async-resolved addition. The re-check after the
fetch resolves is real, not a formality: it re-reads `autoplay_due()` and the engine's state, so a
user who skipped, queued their own tracks, flipped repeat or autoplay off, or cleared the queue
while the fetch was in flight is respected — the fetch's answer is simply dropped. `autoplay::pick`
skips anything already in the queue, and anything TIDAL's own radio repeats within the same page,
capped at 10 (`BATCH`) per refill.

**The one deliberately accepted gap, per the user's own confirmed choice**: if the last queued
entry is short enough (or the network slow enough) that `QueueExhausted` fires — DAC released —
before the fetch lands, the daemon resumes playback on the first added track once it does
(`Controller::play_item`), costing one real gap and one hardware re-acquire, rather than silently
failing to autoplay in that case. A narrower, accepted-but-not-built-around window remains: if the
fetch lands in the handful of milliseconds between the engine's `advance()` returning `None` and
`fan_in` actually handling `QueueExhausted`, the tracks are still added, just without the resume —
playback waits for the user to press Play. Not chased further; it is a race measured in
milliseconds against a real network call.

**Refactored, no behavior change**: `accepted_from_catalog`/`queue_track` extracted from
`queue_add_from`/`add_to_queue`'s own inline logic (same exact rules — unstreamable tracks
refused with the same message — just now shared with `run_autoplay`, which needs the identical
"a TIDAL `catalog::Track` becomes a queue entry" conversion).

**Test coverage, and one gap acknowledged rather than hidden**: the state machine
(`phoniad::autoplay`) and the engine premise are both unit-tested directly. The actual `fan_in`
wiring (`consider_autoplay`/`run_autoplay` reacting to a real `TrackStarted` for a TIDAL-sourced
entry) is **not** covered by an automated daemon-level test: `tests/protocol.rs`'s own fixture
builds every daemon with `DispatchOpener::new(None)`, which makes a `tidal:` source fail to open
by construction (confirmed by reading `DispatchOpener::open`), so no external test in that file
can ever make a real `TrackStarted` fire for one — and `Daemon::autoplay`'s private field means an
in-crate harness would be needed instead, which was judged, after the fact, not worth building
for this PR (it would re-implement a large slice of `tests/protocol.rs`'s own fixture machinery to
exercise wiring that is otherwise thin glue over already-tested pure functions). **Verified live
instead, against the real account**, which exercises the real wiring end to end more convincingly
than a mock would: a scratch `phoniad` on a throwaway PipeWire null sink —
- `autoplay on`, `repeat off`, one real track queued and played: within ~2 seconds, 10 real tracks
  from its actual TIDAL radio appeared in the queue, none of them the seed.
- `repeat all`: no fetch.
- `autoplay off`: no fetch.
- `Play` immediately followed by `Stop`: the in-flight fetch was cancelled, nothing was added, and
  the engine stayed stopped (no spurious resume).

Full workspace green (phonia-core gained 6 new tests: 5 for `autoplay_due`, 1 pinning the engine
premise; `phoniad` gained 9 for the `autoplay` module), fmt+clippy clean. No protocol bump — the
wire was already finished in part 4.

Next, and last: the TUI's own autoplay toggle (part 6), closing #33.

## 2026-10-08 — #33 part 6 (last): the TUI's autoplay toggle, closing #33

A new `Action::ToggleAutoplay` (key `O`, `Group::Playback`, alongside `s`/shuffle and
`r`/repeat), reusing the exact same `request_for`/`send_playback` plumbing shuffle and repeat
already go through -- a thin, mechanical addition, same shape as `ToggleShuffle`/`CycleRepeat`.
Refused (same wording as the TUI's other `CAP_*`-gated actions) without the `autoplay`
capability, which only a daemon with a catalog ever advertises. Shown in the bar next to
`shuffle`/`repeat N` whenever it is on, reading `Queue.autoplay` the same way those two already
do -- no new state to track in the TUI, it already had everything it needed once part 4 put the
flag on the wire.

Deliberately paired with part 3's own `o` (lowercase, opens a track's radio): `o` for one radio,
`O` for continuous autoplay, the same letter at two cases for two related but distinct actions.

New tests: `app.rs` (the capability gate, and the flag flipping true then false), `view/mod.rs`
(the bar shows `autoplay` alongside the other flags). Full workspace green, fmt+clippy clean. No
live pty-driven TUI check -- the same startup-handshake limitation already hit and documented in
#39's and #33's own earlier TUI parts; nothing new to learn from repeating it against a toggle
this thin, verified instead by the unit tests above plus part 5's own live, real-account
verification of the behavior this toggle controls.

**This closes #33**, all 6 parts merged: on-demand track radio (browse, queue, and the TUI's `o`)
plus autoplay (the setting, its real behavior, and the TUI's `O`). Personal "My Mixes" remain a
deliberately separate future issue, as scoped back in part 1.

## 2026-10-08 — #139 part 1: a real pre-existing bug found while planning the Home screen

New issue, new milestone (Fase 7 — Home screen and discovery, #8), scoped explicitly to option (a)
of a choice the user made outside any existing issue: a lightweight home screen using only data
phonia already fetches locally (resuming, favorites, playlist folders), with a real
TIDAL-style editorial/personalized home (mixes, new releases) left as a deliberately separate,
not-yet-investigated future issue — the same "My Mixes" territory #33 already left alone.

Planned with Opus (read-only investigation of the TUI's own section architecture, not code it had
touched before this issue). **Headline finding, not about Home at all**: `act_on_track_row`'s
`Activate` branch (the function that computes, for a track inside an *already open* album,
playlist, folder or radio, how many tracks before it could stream, to land `play_at` on the right
one) read `state.search_views.top()` unconditionally — a leftover from before the library grew its
own stack (`library_views`, #21). The effect: pressing Enter on a track inside a view opened from
the *library* did nothing at all whenever no search view happened to be open (the common case), or
silently used whichever unrelated view *was* open in search instead. No existing test caught this
because the library's own tests only ever open a view, never press Enter on a track inside one.

Fixed to read `active_stack_mut(state)` — the stack belonging to whichever section actually
opened the view — the same helper every other view-aware action already uses. Two regression
tests: Enter on a track inside an album opened from Library's Favorite Albums tab, and inside a
radio opened from Library's Favorite Tracks tab (two different entry points —
`act_on_library_result`'s album branch and `open_track_radio` — both pushing onto the same
`library_views` stack, both now correctly read back by the one shared fix).

This matters for Home specifically because Home's own planned navigation (opening an album,
playlist or folder nested *inside Home's own stack*, decision 3 of the plan) would otherwise have
inherited the exact same silent failure on day one — fixing it first, as its own PR, means Home's
later parts build on a stack-reading path already proven correct, rather than re-discovering the
same bug a third time.

Full workspace green (phonia-tui +2 tests), fmt+clippy clean. No README/user-facing-feature note
(a bug fix restoring intended behavior, not new surface) beyond this entry and the ROADMAP note.

**Approved design for the rest of #139** (recorded now, implemented across the next 3 parts): a
new `Section::Home`, first in the sidebar at key `1` (everything else shifts to `2`-`5`, matching
tidal.com's own "the key is the position" convention already in use). `HomeState` holds no data of
its own — a pure `home::rows(&State)` builds rows from `state.status`/`state.queue`
(already-connected data, no new request) and `state.library` (the same `Request::Library`/
`Request::PlaylistFolder` the Library section already makes — `maybe_load_library`'s guard widens
to fire on Home too, so visiting Home first just means those two requests go out at startup
instead of on first visiting Library). Rows: one "Continue" row (resumes a paused track at its
exact position via `Request::Resume`; replays a stopped one from 0:00 via `Request::Play{Some}`,
since the position is gone after a real stop; starts the queue via `Request::Play{None}` if
nothing has played yet this session), then three 6-row blocks (favorite albums, playlist folders,
favorite tracks) each ending in a "See all (N) →" row that jumps into Library on the matching tab.
Opening an album, playlist or folder from Home pushes onto Home's own new stack (`home_views`),
the same way Library's own works — "Home › Album", Back returns to Home. Resuming/continuing is
scoped to "while this `phoniad` stays up" only: nothing in the daemon persists the queue or
position across a restart today, and adding that is explicitly a separate future issue, not part
of #139.

Parts 2-4 (next): the `Section::Home` shell with only the Continue row (part 2); the three
favorites/folders blocks plus "See all" (part 3); opening albums/playlists/folders nested inside
Home, closing #139 (part 4).

## 2026-10-08 — #139 part 2: the Home section shell, Continue row only

Added `Section::Home` as the plan called for: first in `Section::ALL`, so it is key `1` and (via
`Cursor::default()`) the section the TUI now opens on, with Queue/Search/Library/Lyrics shifting to
`2`-`5`. No `HomeState`/`home_views` yet — with a single row, part 2 has nothing to hold a cursor
or a stack over, so those are deferred to part 3 (rows) and part 4 (nested navigation) rather than
added early and left unused. `home::continuation(&State)` is a pure function straight off
`state.status`/`state.queue`, exactly as planned: `status.track` present means resume at its exact
position; absent but `queue.current` still set means a real Stop happened (which clears
`status.track` but never the queue's own `current`) — replay that entry from 0:00 since the
position is gone; a queue with items but no `current` yet starts it from the top; otherwise there
is nothing to continue. `view::home::draw` renders just that row's text, highlighted when Home has
the focus.

Five exhaustive `Section` match sites needed a `Home` arm (the compiler found them all): the
sidebar's cover lookup (reuses Queue's — Home's Continue row is about the same now-playing track),
the `Activate` dispatch (new `act_on_home`, sending whatever `continuation().request()` returns),
`AddToQueue`/`AddNext` and `OpenRadio` (both no-ops on Home, like Queue and Lyrics already are),
`load_more_results` (nothing paginated), and `move_cursor` (no-op, like Lyrics — one row, nothing
to move between yet).

Renumbering the keys broke no production logic, only ~80 tests that either pressed a now-shifted
number or relied on `State::default()` starting on Queue — each fixed by using the new key or
adding the one navigation step now needed to reach the section the test actually exercises; no
assertion about a section's own behavior changed. Full workspace green, fmt+clippy clean.

## 2026-10-08 (later): #139 part 3: the three content blocks, favorites and folders

Added the rest of decision 4's content: `home::rows(&State)` now builds, after the Continue row,
one block per non-empty list the library already holds — favorite albums, playlist folders,
favorite tracks, in that order — each capped at 6 items (`BLOCK_SIZE`) and closed with a
`Row::SeeAll { tab, total }` row. `maybe_load_library`'s guard widened from `Section::Library` to
`Section::Library | Section::Home`: Home reads the exact same `LibraryState` Library does (no
second request type, no duplicated data), so visiting Home first — which is now unavoidable, since
it is also the startup section — asks for the library immediately instead of waiting for Library
to be opened once. This is a real, deliberate behavior change (not just the part 2 renumbering):
the two library requests now go out the moment a connection with the catalog exists, whichever
section happens to be showing.

**A block that has not loaded yet and a block that loaded empty are treated identically: both
contribute nothing** (no header, no "Loading…" row, no "No favorites" row). Chosen over a more
expressive per-block status for two reasons: the library typically answers within the same tick
on a decent connection, so a visible "Loading" blip would mostly flash once; and reusing one
"empty signal" (skip the block) for both would-be-empty states avoids a second variant of `Row`
that exists only to say the same thing ("there is nothing to show you right now") a different way.
If this turns out to feel too bare on a slow connection, it is a one-line change to `rows()`, not a
redesign.

**`Row<'a>` borrows from `state.library`/`state.queue` rather than cloning** (`Row::Album(&'a
AlbumSummary)`, `Row::Entry(&'a FolderEntry)`, `Row::Track(&'a TrackSummary)`), matching
`library::Selected<'a>`'s own precedent — `home::rows(state)` is cheap and rebuilt fresh on every
draw/move/Enter (at most ~25 rows), so there is nothing here worth caching. Acting on a row
(`act_on_home`), though, needs to mutate `state` (set `last_error`, switch section) while a `Row`
borrowed from it is still alive — resolved with a small `Intent` enum (`Nothing` / `Request` /
`PlayTrack(TrackSummary)` / `JumpTo(LibraryTab)`) computed once, owned, with no live borrow of
`state` by the time anything mutates it. `home::intent(state, selected)` is the one place that
turns "which selectable row is this" into "what should happen", kept separate from `rows()` itself
so the pure "what is on screen" question and the "what does Enter do" question do not tangle.

**Scope line for part 3 vs. part 4, decided while implementing (not re-asked, since it follows
directly from the plan's own wording)**: part 4's own name is "opening albums, playlists and
folders nested inside Home" — a *track* is never "opened" anywhere in this codebase, only played
or queued, so giving a favorite-track row's Enter the exact one-track behavior Library's own
Favorite Tracks tab already has (`send_add`, `AddAt::Next`, played at once) is squarely part 3's
own "show the content and let the obvious interaction work" scope, not a part 4 concession. An
album or a folder row's Enter is a deliberate no-op until part 4 wires nested opening — showing
the row now, inert, is judged better than hiding it until it is fully interactive, since the "See
all" row already gives a working path to open any of them today via Library.

**`Row::selectable()`** (false only for `Header`/`Spacer`) and **`display_index_of(rows,
selected)`** (maps the cursor's own index, which only counts selectable rows, back to its real
position in the full display list) are what let `move_cursor`'s `Section::Home` arm and
`view::home::draw`'s scrolling (`first_visible`, the same helper every other list already uses)
work without a second, denser representation: one `Vec<Row>` serves both the cursor's count and
the screen's rendering.

12 new unit tests in `home.rs` (block construction, capping, ordering, display-index mapping,
`intent` for each row kind) plus 3 in `view/mod.rs` (blocks render with their "See all" rows and
real totals, nothing shows before the library loads, moving down highlights the first album row
specifically — reusing the existing `REVERSED`-modifier-count pattern already used for search/
library row highlighting). Full workspace green (335 phonia-tui tests, up from 320), fmt+clippy
clean.

## 2026-10-08 (latest): #139 part 4 (last): opening albums, playlists and folders nested in Home — CLOSES #139

New `home_views: Stack` field on `State`, added to `active_stack_mut`'s match alongside Search's
and Library's own (`Section::Home => Some(&mut state.home_views)`). **The headline finding of this
part: almost none of the "browsing an opened view" machinery needed Home-specific code at all.**
`act_in_view`, `act_on_track_row`, `browsed_row`, `pop_view_if_browsing`, `move_cursor`'s browsing
branch, and the artist-tab-switch check under `TabNext`/`TabPrevious` are all already written
generically against whatever `active_stack_mut(state)` returns for the *current* section — they
were never Search-or-Library-specific to begin with, just never exercised by a third section
before. Adding Home to that one function's match was enough to make opening, paging, adding from,
playing from, and closing a nested view all work for Home exactly as they already do for Library,
with no duplicated logic.

**The `Selected`-from-part-3 refactor paid for itself here.** Because `home::Selected` already
separated "which row, as owned data" from "what action does with it", extending
`act_on_home_result` (renamed from part 2/3's `act_on_home`, to match `act_on_library_result`'s
own naming) to handle `AddToQueue`/`AddNext`/`OpenRadio` — not just `Activate` — was a matter of
mirroring `act_on_library_result`'s own shape arm by arm, not a redesign: `Selected::Track` gets
the exact streamable-check-then-`send_add` logic Library's Favorite Tracks tab already has (now
for all four actions, not just Activate); `Selected::Album`'s `Activate` opens via
`open_track_list` nested onto `home_views`, otherwise `send_add`s the whole album; `Selected::
Entry` is handed whole to the existing `act_on_folder_entry`, unchanged, since it already handles
a folder/playlist/`Unknown` entry for all four actions on its own.

**Scope decided while implementing, not re-asked**: `a`/`A`/`o` were only specified for Enter in
the original plan, but extending them to Home's own unopened rows (not just once something is
opened) was judged the right call for parity with Library, which already supports both on its
equivalent rows — otherwise Home's rows would have been inconsistently *less* capable than
Library's for the exact same data, which the plan's own "nests the same way Library's own already
works" framing argues against, not for.

**A real bug found via the new integration tests, the same shape as #140's**: `find_view` (which
routes a `Tag::View` answer — `Request::Tracks` or `Request::PlaylistFolder` — back to the view
that asked for it, by serial) checked only `search_views` and `library_views`, a hardcoded
two-stack list from before Home's own stack existed. A view opened from Home therefore never
received its answer and sat on "Loading" forever — caught immediately by
`enter_on_a_track_inside_an_album_opened_from_home_plays_from_it` (modeled directly on #140's own
regression test). Fixed the same way #140 was: read whichever stack actually holds the serial,
trying all three instead of two. **Lesson repeated for the second time this issue**: a function
enumerating "the stacks that can have an open view" by name, rather than deriving the list from
`Section::ALL`, silently drops a case the moment a new stack is added — `active_stack_mut` already
matches on `state.section()` and is therefore exhaustive-checked by the compiler on every new
`Section` variant, while `find_view` has no such safety net since it searches by serial across
*all* stacks regardless of section and the compiler cannot tell it is missing one. Worth watching
for a third time if a future section ever grows its own stack again.

Snapshot's own change-detection grew `home_cursor`/`home_view` fields (mirroring `library_tab`/
`library_cursors`/`library_view`), `Msg::Disconnected` now also calls `home_views.connection_lost()`,
and `open_cover`/`draw_main` each grew the same "nothing open: show the Continue-row-equivalent
state; something open: show the stack's own cover/breadcrumb" branch Library already had. 9 new
integration tests in `app.rs` (opening an album/folder/playlist from Home, the #140-shaped
regression, adding without opening, jumping via "See all", opening a track's radio, playing a
favorite track, closing an opened view, losing the connection while one is still loading) plus the
`Intent` → `Selected` rename carried through `home.rs`'s own unit tests. Full workspace green (344
phonia-tui tests, up from 335), fmt+clippy clean.

**#139 (Home screen in the TUI) is now FULLY DONE, all 4 PRs merged.** A lightweight home reading
only data phonia already fetches locally (resume/replay/start, favorite albums, playlist folders,
favorite tracks, each opening nested in Home's own stack exactly like Library's own). A real
TIDAL-style editorial/personalized home (mixes, new releases) remains the deliberately separate,
not-yet-investigated future issue #33 already left "My Mixes" in.

## 2026-10-09 — #144 approved plan: favorite artists and recently played on Home

New issue, same milestone (Fase 7). The user asked for three new Home blocks: favorite artists,
recently played, and "albums you'll enjoy". The third is explicitly TIDAL's own editorial/
recommendation feed (`/home/feed/static` via `tidlers`, never called anywhere in phonia, an
unexplored heterogeneous module-based payload) — the exact same territory #139 and #33 already
deferred as "My Mixes". The user chose to scope #144 to the first two only; "albums you'll enjoy"
stays a separate, not-yet-investigated future issue.

Planned with Opus after a read-only investigation. **Favorite artists is a straight copy of the
existing `favorite_tracks`/`favorite_albums` pattern**: TIDAL's `/users/{id}/favorites/artists`,
the same `favorites_query`/`parse_favorited_items` helpers in `catalog/remote.rs`, `RawArtist`
already exists there. **Recently played has nothing to reuse**: `play_log.rs` is write-only
telemetry to TIDAL (so a play shows up in TIDAL's own official apps), nothing is stored locally or
queryable — a real new mechanism, hooked into `daemon.rs`'s `fan_in` (which already resolves each
engine event against the queue snapshot at that moment, the same place `note_play_log` lives, for
the same gapless-timing reason).

**A latent bug found while investigating** (not part of #144's own ask, fixed in passing as part
1): `open_artist_view` (app.rs) pushes onto `state.search_views` directly instead of through
`active_stack_mut(state)` — harmless today only because Search is its one caller, but opening an
artist from Library or Home (which #144 adds) would put the view on the wrong stack. Third time
this "a stack named directly instead of derived from the section" shape has surfaced (#140,
`find_view` in #139 part 4, now this) — worth recognizing as a pattern: anything that opens or
looks up a view must go through `active_stack_mut`, never reference a specific stack field by name.

**4 decisions, all = Opus's recommendation, approved via `AskUserQuestion`:**
1. **What counts as "played"**: 30s heard (`play_log::MIN_HEARD`, already phonia's own TIDAL-
   reporting threshold) or `Completed` if the track is shorter — not "counts at start", which
   would let a fast skim through a radio or autoplay session push every real play out of the list.
2. **Persistence across a `phoniad` restart**: yes, saved to `$XDG_STATE_HOME/phonia/
   recently_played.json`, atomic temp-file-then-rename like `auth/store.rs`, loaded at
   `Daemon::start`, a missing or corrupt file is an empty list plus a warning, never a startup
   failure. This is the first runtime state (not auth, not config) the daemon writes to disk —
   deliberately, since a daemon run as a login service would otherwise show an empty list every
   morning, defeating the feature's own point. Chosen over #139's "Continue lasts only while the
   daemon is up" precedent specifically because recently-played's value is mostly *across*
   sessions, unlike resuming playback.
3. **Granularity**: one row per track, deduplicated by source (replaying moves it to the top with
   a fresh timestamp), the daemon keeps the 50 most recent, Home shows 6, local files included.
   Album-level grouping (Spotify-style) is not honestly buildable today: the queue does not
   remember which album or playlist a track was added from (`QueueAddFrom`'s `CatalogRef` is not
   kept) — a separate issue if ever wanted.
4. **Where the two blocks live**: favorite artists becomes a real fourth `LibraryTab` with a
   working "See all" (it is exactly a TIDAL-paginated list, like the other three); recently played
   is Home-only, with no Library tab and no "See all" — it needs no catalog, isn't paged by TIDAL,
   lives outside `LibraryState`, and is pushed by an event rather than loaded page by page. Forcing
   it into `LibraryTab` would add a branch to every one of that enum's per-tab functions
   (`list_of`, `next_page`, `add_page`, `page_failed`, `tab_ready`, `list_cursors`, the Library
   view) that would only ever say "no paging here" — all cost, no behavior. The accepted tradeoff:
   entries past the 6 shown in Home are not reachable in the TUI yet, only on the wire.

**Wire shape (adopted as recommended, not separately asked — an implementation detail, not a
product tradeoff)**: favorite artists gets its own `Request::Artists`/`Payload::Artists` (new
`ArtistListRef::FavoriteArtists`), sent alongside `Request::Library` rather than extending
`Payload::Library` itself, so an artists-endpoint failure can't take the album/track blocks down
with it (`Payload::Library`'s three pieces already fail all-or-nothing via one `tokio::join!`).
Protocol 1.14, under the existing `CAP_CATALOG` (a list request, same precedent as #39 part 2).
Recently played gets a new `CAP_RECENTLY_PLAYED` (a capability of its own, not gated on the
catalog, since it needs no TIDAL call and covers local files too) plus `Request::RecentlyPlayed`/
`Payload::RecentlyPlayed`/`Event::RecentlyPlayedChanged` (the full list each time, the same shape
`QueueChanged` already uses for the whole queue), protocol 1.15.

**6-PR split, artists first (independent, lower risk)**: PR1 core/wire/daemon for favorite
artists (no TUI change). PR2 the Library "Favorite artists" tab (plus the `open_artist_view`
fix, with a regression test). PR3 the Home "Favorite artists" block (`Row::Header(LibraryTab)`
generalizes to `Row::Header(Block)` first, no behavior change, then `Row::Artist`/`Selected::
Artist`). PR4 core/daemon recently played, in memory only (the bounded/deduplicated list, the
`fan_in` hook, protocol 1.15). PR5 persisting it to disk. PR6 the Home "Recently played" block,
closing #144. PR5 may move after PR6 so the visible feature lands before the persistence layer.

**PR1 (favorite artists: core, wire, daemon), code complete**: `Catalog::favorite_artists` added
to the trait, `TidalCatalog` (a copy of `favorite_albums`'s own shape: `/users/{id}/favorites/
artists`, the same `favorites_query`/`parse_favorited_items::<RawArtist, Artist>`) and
`FakeCatalog` (`with_favorite_artists`, a new `Call::FavoriteArtists`). New
`dto::ArtistListRef{FavoriteArtists, Unknown}`, `Request::Artists`/`Payload::Artists` (mirrors
`Albums`/`Playlists` exactly), protocol 1.14, under the existing `CAP_CATALOG` as planned (a list
request, same precedent as every other one since 1.6). Daemon's `artists()` handler mirrors
`albums()`. No TUI change yet (part 2 next: the Library tab). Tests: `remote.rs` (parse +
query), `fake.rs` (paged + remembered), `phonia-ipc/tests/golden.rs` (round-trip request/response,
protocol bumped in two hardcoded strings the fmt/version tests already pinned), `phoniad/tests/
protocol.rs` (a real page back, `Unknown` is `BadRequest`, no catalog is `Unsupported` — added to
the existing lists of each rather than new standalone tests, matching how every other list ref is
already tested there). No `ctl` subcommand added: `Request::Albums`/`Request::Playlists` have
none either today (only reachable through `library`/`artist`'s own browsing), so artists stays
consistent with that, not with `album`/`artist`'s own standalone commands.

**PR2 (favorite artists: the Library tab), code complete**: `LibraryTab` grows to four
(`FavoriteTracks`, `FavoriteAlbums`, `FavoriteArtists`, `Playlists`), `LibraryState` gains
`favorite_artists: Found<ArtistSummary>` + `artists_phase: Phase`, loaded by its own
`artists_request()` fired at the same moment as `Request::Library` and `playlist_request()` (a
new `Tag::LibraryArtists`) -- the same "its own separate request" shape the Playlists tab already
has, for the same reason: `Request::Artists`/`Payload::Artists` is its own pair, not part of
`Payload::Library`. Enter on a favorite artist opens its page nested on the library's own stack
(`open_artist_view`, shared with Search); `a`/`A` add its top tracks whole, mirroring exactly how
Search's own artist row already works.

**A real bug found and fixed while wiring this, the same shape as #140 and #139 part 4's
`find_view`**: `open_artist_view` pushed onto `state.search_views` directly instead of through
`active_stack_mut(state)` -- harmless until now only because Search was its one caller (an artist
view never existed anywhere else). Opening an artist from Library (this PR's own feature) would
have put the view on the wrong stack, the exact failure mode #140 fixed for reading a stack, now
hit for writing one. Fixed to use `active_stack_mut`, consistent with every other view-opening
function in `app.rs`. **Pattern worth naming explicitly after the third occurrence**: anything
that opens or looks up a view must go through `active_stack_mut`/derive the stack from
`state.section()`, never reference a specific stack field (`search_views`, `library_views`,
`home_views`) by name -- each of the three real bugs so far (#140, `find_view`, this one) was
exactly that shortcut, taken while only one stack could possibly be the caller, breaking silently
the moment a second or third one could be.

Tests: `library.rs` unit tests (tab stepping now four-wide, the disconnect test seeds
`finish_artists` too so an already-loaded list is not touched), `app.rs` integration tests (a
regression test opening a favorite artist's page to confirm it lands on `library_views` not
`search_views`, `a`/`A` adding its top tracks, `o` a no-op), `view/mod.rs` (the tab's count shows,
its one row renders, opening it shows the right breadcrumb). The four-tab shift broke the usual
crop of existing tests expecting three tabs or specific `[`/`]` counts to reach Playlists -- fixed
the same mechanical way every previous section-shape change was (one more keypress, one more tab
in the expected sequence), no behavior assertions changed. Full workspace green (347 phonia-tui
tests, up from 344), fmt+clippy clean.

**PR3 (favorite artists: the Home block), code complete**: `home::Row::Artist(&'a
ArtistSummary)` / `Selected::Artist(ArtistSummary)`, a new block pushed right after favorite
albums (gated on `library.artists_phase == Phase::Done`, same shape as every other block),
`view::home`'s rendering reusing `fmt::artist`. `act_on_home_result` grew an `Artist` arm mirroring
`Selected::Album`'s own: Enter opens the artist's page nested on **Home's** own stack
(`home_views`, via `open_artist_view`, which already goes through `active_stack_mut` after PR2's
fix), `a`/`A` add its top tracks whole, `o` is a no-op (handled generically by the existing
`OpenRadio` early-return, which already treats anything but a `Track` row as nothing to open).

**Deliberately did NOT do the `Row::Header(LibraryTab)` → `Row::Header(Block)` generalization
the original plan bundled into this PR.** That refactor exists only to let a future block (recently
played, part 6) have a header with no matching `LibraryTab` to point at — favorite artists has a
real tab (PR2), so introducing the more general `Block` type now would be pure scaffolding for a
need part 6 hasn't arrived at yet, with no behavior change to show for it in the meantime. Moved to
part 6, where it becomes load-bearing instead of speculative.

Tests: `home.rs` unit tests (an artists-only block, all four blocks in order, `selected()` on an
artist row), `app.rs` integration tests (opening a favorite artist from Home lands on `home_views`
not `library_views`/`search_views`, adding its top tracks without opening it, `o` refused), updated
selectable-row indices in the existing Home fixtures/tests now that an artist block sits between
favorite albums and the playlist folder (every "press `j` N times to reach row X" test shifted by
however many new rows came before it — the usual mechanical fallout of adding a block, not a
behavior change), `view/mod.rs` (the block's own count and "See all" show). Full workspace green
(351 phonia-tui tests, up from 347), fmt+clippy clean.

**PR4 (recently played: core and daemon, in memory only), code complete**: new
`phonia-core/src/recent.rs`. `PlayedTrack` (source/title/artist/duration_ms/cover/played_at_ms),
`RecentlyPlayed` (a `Vec`, most recent first, `record()` dedupes by source — removes any existing
entry with the same source before inserting at the front, then truncates to `MAX_RECENT` = 50),
and `Tracker` (a pure state machine over `started`/`position`/`ended`, mirroring the shape of
`play_log::SessionTracker` but deliberately much simpler — it only has to decide "has this been
heard long enough", not build a session TIDAL would accept). **Simplification decided while
implementing, consistent with decision 1's own tradeoff note**: `Tracker` does NOT replicate
`SessionTracker`'s pause/resume/seek accounting. It just compares `engine::Event::Position`'s raw
value against `MIN_HEARD_MS` (30s) directly — this is correct, not merely convenient, because
`Position` itself already stalls while paused (its own doc comment: "sent about four times a
second while playing, and also when a track starts, pauses or ends" — nothing fires again until
it resumes), so a plain position check already excludes paused time by construction. A seek
forward past the threshold counts; accepted, per the plan's own tradeoff, as fine for a list that
is a local convenience, not anything reported anywhere. A track that ends `Interrupted`/`Failed`
before crossing the threshold is simply dropped, the same "below the threshold, never happened"
rule TIDAL's own reporting already follows; starting a new track silently drops whatever was
pending and unrecorded for the old one (no displaced-session bookkeeping, unlike
`SessionTracker`'s own `close_open` — recently-played has no obligation to account for every
session, only to remember the ones that counted).

Daemon side: a new `recent: Mutex<Tracker>` field, a plain lock (the same reasoning `play_log`'s
own tracker already uses: only ever touched from `fan_in`, no async access). `note_recently_played`
sits beside `note_play_log` in `fan_in`, for the identical reason given there: resolving the
source has to happen against the exact queue snapshot at that moment, since a gapless join can
move the queue on before a `TrackEnded` for the track it followed is even converted. Publishes
`Event::RecentlyPlayedChanged` (the whole list, same shape `QueueChanged` already uses for the
whole queue) only when `Tracker::position`/`::ended` actually recorded something, not on every
position tick. New `CAP_RECENTLY_PLAYED` (protocol 1.15), deliberately NOT gated on `catalog`
(it needs no TIDAL call, and local files are tracked too) — the daemon always advertises it,
confirmed by a dedicated test with no catalog at all. `Request::RecentlyPlayed`/
`Payload::RecentlyPlayed` added to `Daemon::handle` directly (not left to the `mutating` catch-all,
which would have misrouted it to `change()`'s own defensive "reached the wrong handler" branch —
the same category of mistake #140/`find_view`/`open_artist_view` already taught to check for,
just caught before it shipped this time instead of after).

Also added `phonia ctl recent`, printing the log (or "none yet"), with no standalone paging
command needed (there is none — the daemon always returns the whole capped list). Decided to add
this now, ahead of the TUI's own block (part 6), specifically so the feature is observable and
testable end-to-end before the TUI catches up, the same reasoning that gave early CLI commands to
several previous daemon-side features.

Tests: 7 pure unit tests in `recent.rs` (recorded once not on every later position, a short track
only via `Completed`, ending something already recorded by position is a no-op, starting a new
track drops an unrecorded pending one, replaying moves an entry to the front with a fresh time
instead of duplicating it, nothing resolved is never tracked, the log caps at `MAX_RECENT`); 4
new `phoniad` integration tests (the capability is always advertised even with no catalog, a
fresh daemon's log is empty, a REAL short synthetic track played to completion through the actual
engine ends up recently played with `RecentlyPlayedChanged` observed on the wire, a track cut
short immediately is not); a `ctl.rs` unit test for `format_recent`; golden wire tests for the
new request/response/event, protocol bumped to 1.15 in the two hardcoded strings already pinning
it. Full workspace green (phonia-core 569 tests up from 562, phoniad 80 up from 76), fmt+clippy
clean. No TUI change yet — `State`/`home.rs` are untouched; parts 5 (persistence) and 6 (the Home
block, closing #144) are next.

**PR5 (recently played: saving it to disk), code complete**: `recent::state_dir()`
(`dirs::state_dir().join("phonia")` — state, deliberately apart from `config::dir()`'s config
directory and `auth::store`'s own credential one, since it is neither a setting nor a secret);
`recent::STATE_FILE` = `recently_played.json`; `recent::load`/`save`, mirroring `auth::store`'s
own atomic write exactly (temp file, `fsync`, rename) and its own "missing or corrupt is never a
hard failure" rule (a missing file loads as an empty log silently; a corrupt one too, but after a
warning on stderr — this is a convenience log, not a credential, so losing it is never worth
failing `phoniad`'s own startup over). `PlayedTrack`/`RecentlyPlayed` both gained
`Serialize`/`Deserialize` (already available in `phonia-core`, no new dependency).

**Real design correction made while wiring this in, caught before it caused a problem rather
than after**: the first draft resolved `recent_path` directly inside `Daemon::start` itself
(calling `recent::state_dir()` there). That differs from how every other filesystem or network
dependency — `catalog`, `play_log`, the session store — already arrives at `Daemon::start`
*pre-resolved* through `DaemonParts`, built once in `main.rs`. Two reasons this had to change,
not just a style preference: (1) it would have made `Daemon::start` impossible to test with a
temp path, since nothing outside it could override where persistence writes; (2) left as
written, it would have gone unnoticed until the *test suite itself* started silently writing to
the real `$XDG_STATE_HOME/phonia/recently_played.json` on whatever machine ran `cargo test` the
moment a test played a track to completion — caught by reasoning through the consequence before
writing a single test, not by observing it happen. Fixed by moving `recent_path: Option<PathBuf>`
into `DaemonParts`, resolved in `main.rs` exactly like the others; every existing test fixture in
`protocol.rs` now passes `None` explicitly (`fixture_full`'s own default), so the full suite never
touches a real disk location outside its own temp directories. A new `fixture_with_recent_path`
helper exists only for the one test that needs to inject a real temp path on purpose.

The background save itself (`tokio::task::spawn_blocking`, fire-and-forget, not awaited by
`fan_in`) only fires when `Tracker::position`/`::ended` actually recorded something, the same
gate `Event::RecentlyPlayedChanged` already uses — publishing the event and saving the file share
one `changed` check, not two independent ones that could drift apart.

Tests: 4 new `recent.rs` unit tests (a missing file loads empty, a corrupt one too after a
warning, save-then-load round-trips exactly, saving creates a parent directory that does not
exist yet and cleanly replaces an older save) using the same temp-directory convention every
other `phonia-core` module's own tests already follow. One real end-to-end `phoniad` integration
test: a first daemon (pointed at a temp file via `fixture_with_recent_path`) plays a short track
to completion and shuts down; after polling briefly for the fire-and-forget save to land, a
*second*, entirely separate daemon instance is started pointed at the *same* file and its very
first `Request::RecentlyPlayed` already has the first daemon's entry — a genuine restart
simulation, not a mock of one. Full workspace green (phonia-core 573 tests up from 569, phoniad 81
up from 80), fmt+clippy clean.

**#144's recently played is now fully wired end to end except the TUI.** Part 6 (last) adds the
Home block (`State.recently_played`, `Row::Played`/`Selected::Played`, fetched on connect and
kept current by `RecentlyPlayedChanged`) and, as planned from the start, is also where `home::
Row::Header(LibraryTab)` finally generalizes to `Row::Header(Block)` — recently played has no
matching `LibraryTab` to point at, the exact situation that generalization exists for. Closes
#144.

## 2026-10-09 — #144 part 6 (last): the Home block — CLOSES #144

`Row::Header(LibraryTab)` generalized to a new `Block` enum (`RecentlyPlayed`, `FavoriteAlbums`,
`FavoriteArtists`, `Playlists`, `FavoriteTracks`), exactly where part 3 deferred it to: recently
played has no matching `LibraryTab` to point a header at, and no "See all" row either (it is not
paginated by TIDAL, so there is no "rest of it" in Library to jump to) — `Block::tab()` is only
defined for the four library-backed variants, each still producing the existing `Row::SeeAll {
tab: LibraryTab, .. }`, unchanged in shape. `push_block` now derives the header's `Block` from the
`LibraryTab` it already took, so none of its callers (parts 2/3's own blocks) needed to change.

New `Row::Played(&'a PlayedTrack)` / `Selected::Played(PlayedTrack)`, a new block pushed right
after Continue and before the library's own blocks (Home's final row order: Continue, Recently
played, Favorite albums, Favorite artists, Playlist folders, Favorite tracks). `State.
recently_played: Option<Vec<PlayedTrack>>` lives outside `LibraryState`, fetched by its own
`maybe_load_recently_played` — deliberately **not** gated on a section the way the library's own
fetch is: Home wants it from the moment the TUI opens (the startup section), so it fires the
moment a connection with `CAP_RECENTLY_PLAYED` exists, whatever section happens to be showing.
Fetched once per session (same "fetch once, then kept current by its own event" rule the library
itself follows, just without the section gate) — `Event::RecentlyPlayedChanged` keeps it current
afterward with no further request ever needed.

**Enter/`a`/`A`/`o` on a `Played` row**: Enter plays it now (`Request::QueueAdd` + `play: true`,
the exact shape a favorite track's own Enter already uses); `a`/`A` add it without playing. `o`
opens its radio only when the source is a TIDAL one (`source.strip_prefix("tidal:")`) — a local
file's source has no track id to seed a radio with, so it is a no-op, the same reasoning a local
file's lyrics or radio already use elsewhere. Unlike `TrackSummary`, `PlayedTrack` already carries
its full wire-shaped `source` string (no `phonia_ipc::source::tidal()` construction needed, and
no `streamable` field to check either — if TIDAL has since pulled a track, the daemon's own
`QueueAdd` rejection reports that the normal way, same as adding anything else that turns out to
be gone).

Tests: 5 new `home.rs` unit tests (no block at all for an empty log, no "See all" row — unlike
every library block — recently played sits right after Continue and before the library's own
blocks, `selected()` on a played row); 5 new `app.rs` integration tests (the fetch fires once on
connect with the capability and never again, it is skipped entirely without the capability, the
answer fills it and the event keeps it current, Enter/`a` on a played row, `o` opens a TIDAL
entry's radio but not a local file's); one `view/mod.rs` render test (the block's own header shows
with no "See all" row right after it). Full workspace green (phonia-tui 362 tests, up from 351),
fmt+clippy clean.

**#144 (favorite artists and recently played on Home) is now FULLY DONE, all 6 PRs
(#145-#150) merged to develop.** Favorite artists mirrors the existing favorites pattern exactly,
down to its own Library tab and Home block. Recently played is a genuinely new mechanism end to
end: a 30s-heard threshold off the engine's own `Position` events (not a heuristic — `Position`
itself already stalls while paused, so a plain comparison is correct, not just convenient),
published live over the wire, saved across a `phoniad` restart, and now shown on Home with the
same interactions (play, add, radio) its own rows already had everywhere else in the TUI.
"Albums you'll enjoy" (TIDAL's own editorial/recommendation feed) remains the deliberately
separate, not-yet-investigated future issue it always was, the same territory #33's "My Mixes"
and #139 already left alone.

## 2026-10-09 — #34 approved plan: MPRIS integration (media keys and desktop widgets)

Planned with Opus, after a read-only investigation (then a second pass once the plan itself
needed verifying against the real code, not just a prior summary). **Headline finding: phonia
already implements the exact mechanism MPRIS needs, just for a different interface.**
`crates/phonia-core/src/output/dbus.rs` (#13, DAC reservation) already acts as a D-Bus *service
provider* — `Reserve` exposes `org.freedesktop.ReserveDevice1` via zbus's `#[interface]` macro,
with a method and `#[zbus(property)]` getters, served via `connection::Builder::session().
serve_at(...).build()`. MPRIS needs the identical shape (own object, own interface, properties,
methods, on the session bus) — a direct template, not something to invent. The genuinely new
piece is emitting `PropertiesChanged`/`Seeked` signals at runtime, which nothing in the codebase
does today (every existing D-Bus property is set once and never changes).

**This supersedes an idea two earlier DECISIONS.md entries (2026-09-27's TIDAL-browsing entry,
and #24's cover-id-on-the-wire entry) had pictured without committing to**: a separate "MPRIS
bridge" process, talking to `phoniad` over `phonia-ipc` like any other client, keeping the daemon
itself free of desktop-specific concerns. That idea is explicitly **not** what #34 does. Decision
6 below picks living inside `phoniad` instead, for a concrete reason the bridge idea didn't have
to reckon with until now: a bridge needs its own service unit, its own reconnect/handshake logic,
and critically, **media keys stop working the moment that separate process isn't running** —
exactly the kind of fragile extra moving part this project has otherwise avoided (one binary,
one daemon, one source of truth for what's playing). The cover-id-on-the-wire shape (#24) already
anticipated `mpris:artUrl` wanting a URL, not bytes, and `phonia_ipc::image::url()` already builds
exactly that — so nothing about the wire protocol needs to change for this.

**Where it hooks in, deliberately not inside `fan_in`**: `Daemon::fan_in` (`daemon.rs`), which
turns engine events into published `ipc::Event`s, stays untouched. The MPRIS task is just another
subscriber — `Daemon::subscribe()` for live updates (the identical broadcast stream IPC clients
already get) plus `Daemon::snapshot()` to seed its own state at startup — the same pattern
`server.rs` itself already uses for a client connecting mid-stream, including the `Lagged`
re-seed-from-snapshot handling. This keeps MPRIS purely additive: a new consumer of an existing
stream, not a change to how the daemon publishes anything.

**4 decisions, all = Opus's recommendation, approved via `AskUserQuestion`:**
1. **PlaybackStatus while Loading or Seeking is "sticky"**: keeps showing the last stable state
   (Playing/Paused/Stopped), except Stopped→Loading, which shows Playing immediately since
   pressing Play is itself the user's own signal. Mapping Loading/Seeking straight to Playing
   (the simpler alternative) is wrong in two real cases already in the engine: seeking while
   paused, and a pause requested mid-load, which lands in `Paused` once the load finishes
   (`pause_when_ready` in `audio_thread.rs`) — either would make MPRIS briefly lie about the
   state. The accepted cost: a track that fails to load from Stopped shows a brief false
   "Playing" before falling back to Stopped once the engine's own `StateChanged` settles it.
2. **Read-write scope**: all transport (Play/Pause/PlayPause/Stop/Next/Previous/Seek/
   SetPosition) plus writable `Volume`/`LoopStatus`/`Shuffle`, routed straight through the
   existing `Daemon::handle`/`Request` path exactly like `phonia ctl` already does — no new
   control-plane code, just a new caller of the same one. `OpenUri`, `Raise` and `Quit` are
   explicitly out: phonia's queue model doesn't take arbitrary URIs and there is no window to
   raise; `CanQuit=false` specifically because a widget's "close" must never kill the daemon the
   TUI itself depends on, even though `Request::Shutdown` technically exists and could be wired.
   The accepted tradeoff: every same-user D-Bus caller can now drive playback — a second door
   next to the socket, but the same per-user trust boundary the socket already has, not a new
   one.
3. **On by default** (`[daemon] mpris = true`, file-only, no CLI flag — the same shape
   `gapless`/`report_plays` already use): it is inert until something calls it and never touches
   a sample, the project's own stated line for defaulting a feature on (reserved for
   `autoplay`/`replaygain`'s opt-in, since those alter behavior or samples respectively). Media
   keys "just working" is the ordinary desktop expectation. The accepted tradeoff: every user
   gets a new D-Bus service and a lock-screen now-playing widget by default, which can matter on
   a shared screen — noted, not dismissed, but outweighed by the "inert until used" reasoning.
4. **Lives inside `phoniad`** (a new `mpris` module), not a separate bridge process (see above) —
   zbus becomes a direct `phoniad` dependency for the first time (already pulled in transitively
   via `phonia-core`, so no new crate in the workspace). Tested by splitting the pure policy
   (`mpris::model`: status collapsing, metadata building, the `Can*` flags, volume/mute mapping,
   call→`Request` mapping, event→changed-property diffing) into plain unit tests with no zbus at
   all, mirroring `autoplay.rs`'s own pure/adapter split, plus `#[ignore = "needs dbus-daemon"]`
   integration tests against a private bus for the thin zbus adapter, reusing `phonia-core`'s
   existing `testutil::Bus` (exposed behind a new `test-support` feature so it stays test-only in
   release builds) the same way #13's own `dbus.rs` tests already do.

**Adopted as recommended, not separately asked** (implementation judgment calls within the
approved plan, not product tradeoffs): `CanGoNext`/`CanGoPrevious` are computed from the queue's
own play order/current/repeat alone, deliberately ignoring autoplay — autoplay appends within one
fetch of the last track starting (`consider_autoplay`), so `CanGoNext` catches up via the very
next `QueueChanged` rather than ever claiming a Next that would actually do nothing; `CanPlay`
needs a non-empty queue, `CanPause` needs a loaded, non-Stopped track, `CanSeek` needs a known
duration, `CanControl` is always true (the spec's own invariant). Muted volume reads as 0.0;
writing any value above 0 sets the percent *and* unmutes (so a slider never silently snaps back
to 0); writing exactly 0.0 sets percent 0 without touching mute; an output with no hardware
volume control (`status.volume == None`, the same case #31 already names) reads 1.0 and refuses
writes, mirroring #31's own "locked at 100%" wording. The MPRIS bus name is
`org.mpris.MediaPlayer2.phonia`, falling back to the spec's own `...phonia.instance<pid>` form if
a second daemon instance can't acquire the plain name (the same spirit as the socket path already
allowing multiple instances via distinct paths); if even that fails, MPRIS is skipped with one
logged line, never a startup failure — the same "fails soft, never blocks or crashes" rule #31's
own hardware-mixer check already established, since the daemon must stay usable headless or on a
minimal install with no session bus at all.

**5-part plan**: part 1 the config setting alone, no behavior (`[daemon] mpris`, `Sourced::pick`,
a parse test, README/DECISIONS updated to also record *why* the bridge idea is superseded — this
entry is that record). Part 2 the pure `mpris::model` (status/metadata/Can-flags/volume/loop/
shuffle mapping, call→Request mapping, event→changed-property diffing), unit-tested only, nothing
wired up yet. Part 3 the read-only service wired in (zbus added to `phoniad`, Root + Player
interfaces with getters, the subscribe/snapshot task, batched `PropertiesChanged`, the name with
its instance-pid fallback, fail-soft startup behind a timeout, clean shutdown) — widgets and
`playerctl metadata` work, but every method is a no-op and every `Can*` flag is false. Part 4
transport control (Play/Pause/PlayPause/Stop/Next/Previous go through `Daemon::handle`, the
`Can*` flags turn on) — media keys work. Part 5 (last, closes #34) seeking and the writable
properties (`Seek`/`SetPosition`/`Seeked` signal, writable Volume/LoopStatus/Shuffle), plus the
README feature section. Parts 4 and 5 may merge into one PR if four PRs are preferred over five.

## 2026-10-09 — #34 part 2: the pure `mpris::model` policy module

Added `crates/phoniad/src/mpris/model.rs`, the pure half of the split the approved plan called
for: no zbus, no D-Bus, no async, nothing wired to a real bus — a plain `Model` built from
`(&Status, &Queue)` via `from_snapshot` and kept current by `apply(&Event) -> Changed`, the same
pure/synchronous shape `autoplay.rs` already uses so it can be unit-tested directly with plain
`phonia_ipc` values. 21 new tests, no new workspace dependency (zbus is not pulled into `phoniad`
yet — that is part 3).

What it actually computes, settled by the already-approved decisions, not new ones:

- `PlaybackStatus::collapse` implements the "sticky" rule exactly as decided — verified in tests
  against both the originally-cited edge cases (a seek while paused does not jump to Playing; a
  pause requested mid-load lands back in Paused once the load settles) and a third one found
  while writing the model: a `TrackStarted` always forces `Playing` outright, since a gapless
  join sends no `StateChanged` at all and the track playing *is* the only evidence.
- `Metadata` building: the object-path track id falls back to `Queue::current` when an event's
  own `item_id` is absent (snapshot construction has no event to read it from); `art_url` goes
  through `phonia_ipc::image::url(AlbumCover, ..., 640)`, `None` on an empty or malformed cover
  id exactly as that function already defines; `xesam:url` is only ever built for a `file:`
  source, reformatted into a real three-slash `file://` URI; `xesam:artist` wraps the wire's
  already-joined string as a one-element `Vec` and is never split on `", "`, since that would
  wrongly break a name like "Earth, Wind & Fire" into two artists.
- `Raw::can_go_next`/`can_go_previous` match the "ignore autoplay, computed from the order alone"
  decision: false only when the order is non-empty, repeat is off, and the current entry is
  already last; true the instant nothing is current yet (there is necessarily more ahead).
  `can_go_previous` is true as soon as anything is current, since Previous always does something
  (restart vs. real history) that the queue alone can't predict ahead of time.
- Volume mapping matches the decision exactly: no hardware control reads 1.0 and is not
  controllable; muted reads 0.0 but stays controllable; `set_volume_requests` sends a plain
  `SetVolume{0}` for exactly 0.0, or `SetVolume{percent}` **and** `SetMute{false}` for anything
  above it, so a slider never silently snaps back while a stale mute flag lingers underneath.
- Every MPRIS call maps onto the existing `Request` enum with no new daemon-side request: `Play`/
  `PlayPause` pick `Request::Play{None}` from Stopped (nothing to resume) vs. `Resume`/
  `TogglePause` otherwise; `SetPosition` is refused (returns `None`, not an error) for the wrong
  `track_id`, a negative position, or one past the known track length, exactly as the MPRIS spec
  requires; `Seek`'s signed microsecond offset becomes `SeekTarget::Forward`/`Backward`.

Nothing from this module is called anywhere yet — `mpris::mod` only declares `pub mod model;`
and `phoniad::lib` adds `pub mod mpris;`, both otherwise inert. Part 3 is the zbus adapter that
actually holds a `Model`, subscribes to `Daemon::subscribe()`, and puts any of this on the
session bus.

## 2026-10-09 — #34 part 3: the zbus adapter, read-only

Added `crates/phoniad/src/mpris/service.rs`, wiring the pure `mpris::model` from part 2 to a real
`org.mpris.MediaPlayer2.phonia` service on the session bus — zbus becomes a direct `phoniad`
dependency for the first time (already pulled in transitively via `phonia-core`, so no new crate
in the workspace). `main.rs` starts it right after the outputs-watch task, only when `[daemon]
mpris` is on, and keeps the returned `Handle` alive for the rest of `run()` so dropping it at
shutdown closes the connection and frees the name.

**Shape, copied from #13's `output/dbus.rs` almost directly**: a unit `Root` struct and a
`Player` struct holding the one `Model` the whole service shares, each a plain
`#[interface] impl` block (zbus's own object-server macro, not a hand-rolled dispatcher). A
background `tokio::spawn`'d task holds the `InterfaceRef<Player>` the object server itself
handed back after registering it, and mutates the model through `InterfaceRef::get_mut()` —
the exact same lock the object server takes to serve a property read, so a client reading
`Metadata` mid-update can never see a half-applied event. Subscribing to `Daemon::subscribe()`
and reading `Daemon::snapshot()` for the initial state, exactly as planned, keeps `Daemon::fan_in`
itself untouched: MPRIS is purely an additive new consumer of the same event stream IPC clients
already get.

**Deliberately not wired up (this is what makes it "part 3, not part 4/5")**: every `Player`
transport method (`Play`, `Pause`, `PlayPause`, `Stop`, `Next`, `Previous`, `Seek`,
`SetPosition`, `OpenUri`) and both `Root` methods (`Raise`, `Quit`) are literal no-op bodies, and
every `Can*` property getter (`CanGoNext`/`Previous`/`Play`/`Pause`/`Seek`, `CanQuit`,
`CanRaise`) is a hardcoded `false` — regardless of what `model::Model` itself would say, since a
client must never be invited to press a transport button that currently does nothing. The one
exception is `CanControl`, hardcoded `true` for the whole lifetime of the process (the spec's own
invariant: this player does implement MPRIS, independent of which individual capability is on).
Part 4 flips the `Can*` getters to read the model and fills the transport methods in with
`self.model.*_request()` (already written in part 2) routed through `Daemon::handle`; part 5
does the same for `Seek`/`SetPosition` and adds the writable `Volume`/`LoopStatus`/`Shuffle`
properties. Metadata, `PlaybackStatus`, `Volume`, `LoopStatus`, `Shuffle` and `Position` are
genuinely live from here on — a lock-screen widget or `playerctl metadata` already works after
this PR, just with the corresponding buttons silently doing nothing.

**Batching, resync, and the one signal that is never batched**: an incoming `ipc::Event` is
applied to the model and diffed (`Changed`, from part 2); only the properties that model
actually reports changed — and only the five this service tracks (`PlaybackStatus`, `Metadata`,
`Volume`, `LoopStatus`, `Shuffle`; deliberately not the still-hardcoded `Can*` ones) — go into one
manually-built `HashMap<&str, Value>` and one `zbus::fdo::Properties::properties_changed` call, so
a track change that also starts playback announces both in the same signal a real client sees as
one atomic update. A subscriber that falls behind the broadcast channel (`RecvError::Lagged`)
resyncs from a fresh `Daemon::snapshot()` and reports every tracked property as changed, the same
"full resync beats a partial, possibly-wrong diff" rule the IPC side already uses for its own
lagged clients. `Seeked` is its own signal, never folded into the batch, fired whenever `Changed`
carries a `seeked_us` (today only from `ipc::Event::Seeked`, which nothing yet triggers — that is
part 5 — but the signal plumbing itself is already correct and tested via `model.rs`'s own unit
test for the field).

**The bus name and startup**: `org.mpris.MediaPlayer2.phonia` first, `...phonia.instance<pid>` if
that is taken, skipping MPRIS entirely (one logged line, `main.rs` carries on) if even that
fails — exactly the approved decision. The whole connection attempt, including the bus lookup, is
wrapped in a two-second timeout so a stuck session-bus activation cannot hold up `phoniad`'s own
startup; the same "fails soft, never blocks or crashes" rule #31's hardware-mixer check already
established, since the daemon must stay usable headless or on a minimal install with no session
bus at all.

**Testing**: `crates/phoniad/tests/mpris.rs`, five `#[ignore = "needs dbus-daemon"]` tests against
a private bus (never the user's real session bus), mirroring `output/dbus.rs`'s own tests almost
exactly — metadata and `PlaybackStatus` are served once a track is genuinely playing; every
`Can*` flag reads `false` and every transport method leaves the daemon's `Status` byte-for-byte
unchanged; a real `Request::Pause` produces one batched `PropertiesChanged` signal; `Root` never
quits or raises the daemon even when asked directly; the bus name falls back to the instance-pid
form when another connection already holds the plain one. Reaching `testutil::Bus` from a
different crate's integration tests needed one new piece of plumbing: `phonia-core` gained a
`test-support` Cargo feature (`[features] test-support = []`) gating `pub mod testutil` (it was
`#[cfg(test)]`-private before), and `phoniad/Cargo.toml` depends on `phonia-core` a second time,
under `[dev-dependencies]`, with that feature on — a dev-dependency's features apply only to test
and bench builds, never to a normal lib or bin build, so nothing test-only reaches a release
binary. `service::start` (production: the session bus, swallows its own error into one logged
line) stays separate from the new `service::start_on_bus` (any bus address, reports the error) —
the same `on_bus`-builder split `DbusReserver` already uses — so the tests can assert on failure
without needing a feature gate of their own on `phoniad` itself.

## 2026-10-09 — #34 part 4: transport control, closing in on #34

Flipped `Player`'s six transport methods from the no-op bodies part 3 deliberately left behind to
real calls: `Next`/`Previous`/`PlayPause`/`Stop` call `self.model.*_request()` (written in part
2) unconditionally and route the `Request` through `self.daemon.handle(...)`, discarding the
reply exactly like the fire-and-forget MPRIS method signature implies; `Play`/`Pause` do the same
but only when `self.model.play_request()`/`pause_request()` return `Some` (idempotent at the
wrong playback state, matching the spec's own "calling Play while already playing does nothing"
wording). This needed a `daemon: Arc<Daemon>` field back on `Player` — deliberately absent in
part 3, where it would have been genuine dead code and failed `-D warnings`.

`CanGoNext`/`CanGoPrevious`/`CanPlay`/`CanPause` now read `self.model.can_*()` instead of a
hardcoded `false`, and joined `service.rs`'s `TRACKED_PROPERTIES` so a change to any of them (a
queue edit, autoplay appending, a track starting) is folded into the same batched
`PropertiesChanged` signal as `PlaybackStatus`/`Metadata`/`Volume`/`LoopStatus`/`Shuffle`. `Seek`,
`SetPosition` and `OpenUri` stay exactly as part 3 left them — no-op bodies — and `CanSeek` stays
a hardcoded `false`, since nothing calls `Daemon::handle` for a seek yet; that is part 5, the
last one, which closes #34.

Media keys and a lock-screen widget's play/pause/previous/next buttons genuinely work after this
PR — the first point in #34 where pressing something on a desktop actually moves phonia's own
queue, not just reports its state.

**Testing**: `crates/phoniad/tests/mpris.rs` split part 3's single "every method is a no-op"
test into `seek_and_set_position_stay_no_ops_and_can_seek_stays_false` (unchanged in spirit, just
narrowed to the two methods and the one `Can*` flag still out of scope) and a new
`transport_methods_route_through_daemon_handle_and_can_flags_follow_the_queue`: queues two
tracks, confirms `CanGoNext`/`CanGoPrevious`/`CanPlay`/`CanPause` read true from a real two-track
queue (not just a hardcoded value happening to be true), then drives `Pause`, `Next` and `Stop`
through the D-Bus `Player` object and confirms each one's *real* effect — the engine's own
`StateChanged`/`TrackStarted` events and `Daemon::snapshot()`, not just that the call returned —
exactly the same "assert on what the engine actually did, not that the call didn't error" bar the
rest of `phoniad`'s own test suite holds its daemon-level tests to.

## 2026-10-09 — #34 part 5 (last): seeking, writable properties — CLOSES #34

Finished the transport surface: `Seek`/`SetPosition` now call `Model::seek_request`/
`self.model.set_position_request(...)` (both written in part 2, already unit-tested there) and
route the result through `self.daemon.handle(...)`, exactly like every other transport method.
`CanSeek` reads `self.model.can_seek()` instead of the hardcoded `false` parts 3 and 4
deliberately left it at, and joined `service.rs`'s `TRACKED_PROPERTIES`. `OpenUri` stays a
permanent no-op (#34 decision 2: phonia's queue has no notion of opening an arbitrary URI).

The `Seeked` signal needed **no new trigger at all** — the headline simplification of this part.
The engine already publishes `ipc::Event::Seeked` for any seek, regardless of who asked for it,
and `mpris::model::Model::apply` (part 2) already turns that into `Changed::seeked_us`, which
`service.rs`'s `emit` function (part 3) already fires as the `Seeked` D-Bus signal. Wiring `Seek`/
`SetPosition` up to produce a *real* seek was the only missing piece.

`Volume`, `LoopStatus` and `Shuffle` gained `#[zbus(property)]` setters (`set_volume`,
`set_loop_status`, `set_shuffle`), each mapping to the matching `Model::set_*_request` static
function (also already written and unit-tested in part 2) and routing through `Daemon::handle` —
`set_volume` dispatches every `Request` `Model::set_volume_requests` returns in order (one or two:
a `SetVolume`, plus a `SetMute{false}` when the new value is above zero, so a slider never
silently snaps back to 0 while a stale mute flag lingers underneath, per #34's own volume
decision). `set_loop_status` parses the incoming string against MPRIS's own three `LoopStatus`
values and refuses anything else with `zbus::fdo::Error::InvalidArgs`, rather than silently
mapping an unrecognized value to `None` — a client sending garbage should see an error, not have
it swallowed. None of the three setters mutate `self.model` directly: like every other write,
the authoritative update still arrives through the normal event flow (the daemon's own
`VolumeChanged`/`QueueChanged`) a short moment later, picked up by the background task from part
3. zbus's own property-set machinery emits one unbatched `PropertiesChanged` immediately after a
successful external `Set` call (reading whatever the getter reports at that instant, which may
still be the pre-write value for a moment); the real, correct value arrives moments later in the
next batched signal once the daemon's own event reaches the model. This small, momentary
staleness was accepted rather than engineered away: the final state is always correct, and
blocking the `Set` call on the full round trip would add complexity disproportionate to the
actual harm of a widget's slider very briefly out of sync with itself.

**Testing**: `crates/phoniad/tests/mpris.rs` replaced the old "Seek/SetPosition are no-ops" test
with `seek_moves_real_playback_and_fires_the_seeked_signal` (drives a real `Seek` through the
D-Bus `Player` object, and asserts on the actual `Seeked` signal's payload via
`Proxy::receive_signal`, not just that the engine's own position moved) and added
`writing_volume_loop_status_and_shuffle_reaches_the_daemon` (writes all three properties through
`Proxy::set_property` and confirms each one's real effect via `Daemon::snapshot()`, plus that an
invalid `LoopStatus` string is refused rather than ignored). The volume test needed a `Shared`
output with `FakeSinkFactory::blocking().with_volume()` instead of the other tests' `Exclusive`
one, since an exclusive card has no mixer to write to at all (#31) — `fixture_with` replaces the
old fixed-output `fixture` as the base, which now just calls it with the exclusive default.

**README** gained an "MPRIS" section (after "Play reporting") describing the feature for users:
the bus name and its instance-pid fallback, that transport and the three writable properties
route through the exact same request path `phonia ctl` itself uses, and that `Raise`/`Quit`/
`OpenUri` are deliberately not implemented. The "Tech stack" section's `phonia-ipc` paragraph,
which had speculatively named "an MPRIS bridge" as a future consumer of the wire protocol before
this issue existed, now points at the "MPRIS" section instead and notes MPRIS lives inside
`phoniad` itself, not as a separate bridge — the stale reference the 2026-10-09 "#34 approved
plan" entry's bridge-vs-in-daemon decision had left behind in README is now fixed too.

#34 is closed: all 5 parts (PRs #151-#155) are merged.

## 2026-10-14 — #159: mark the track playing among search results, and the album it belongs to

Search's Tracks tab showed no sign of which track, if any, was the one already playing — a user
complaint pointed out that nothing distinguished it from the rest of the list. The fix reuses the
queue's own convention rather than inventing a new one: a `>` prefix and the accent colour on the
row, exactly as `queue_lines` already marks the current entry. The comparison is by TIDAL id,
decoded from `status.track.source` (`tidal:<id>`) with the existing `lyrics::tidal_id` helper.

Along the way, two more gaps surfaced from the same complaint, worked in the same PR (#161) rather
than split further, since each is a few lines reusing the same marker:

- **A track inside an opened album, playlist or artist's top tracks** (`browse::track_rows`) had
  the same gap — fixed the same way.
- **The album itself, in the search Albums tab**, now also marks the one the track playing belongs
  to. A `Track` carries no album id of its own, only its album's cover id (`Track.cover`), which an
  `AlbumSummary` also exposes — matching on that avoids a protocol change entirely. This stays
  purely additive: an album with no cover, or a local file with no cover id, simply never matches,
  which is the correct, honest answer (bit-perfectness and bitrate reporting are untouched by this
  change, since nothing here affects what is heard, only what the list highlights).

Rendering surfaced an unrelated finding worth recording: a terminal **colour-only** highlight
(accent fg + bold, no marker character) was found to sometimes not redraw correctly through
crossterm's own diffing after a cursor moved off the row, confirmed live against a real `phoniad`
and TIDAL session, independent of phonia's own logic (the computed `Style` was verified correct
both via an `eprintln!` trace and a `TestBackend` round-trip). The `>` marker character was added
for exactly this reason, not only as a nicety: being text rather than only colour, it survives
whatever that rendering quirk turns out to be, and matches the queue's own existing convention
besides.

PR #161, 3 commits (the track, the opened-list track, the album), closes #159.

## 2026-10-14 — #160: Enter inside an opened album queues it at the end, still playing the track clicked

Before this issue, `Enter` on a track inside an opened album, playlist or artist's top-tracks view
queued the whole of it right after the track playing (`AddAt::Next`) and started playback at the
track under the cursor. The user asked for the *position* to change, not the *playing*: queue the
whole thing at the **end** of the queue instead — the same place `a` on the album row itself
already adds it — while still starting playback at the track clicked, exactly as before. (An
earlier pass read this as "stop playing too, like `a` does," and was corrected by the user once
they saw it live: queuing without playing made the row freshly marked current by #159 never
actually light up, since nothing had changed from what was already playing.)

One related default was confirmed to stay exactly as it is, rather than assumed, since this issue
could easily have been read as asking for it too: `Enter` on an *album or playlist* (not yet
opened) still opens it to browse, rather than queuing it (the #20 decision stands).

The implementation is unchanged from before this issue except for one field: `send_add_from`'s
`Request::QueueAddFrom` now asks for `AddAt::End` instead of `AddAt::Next`. `play_at` (the
position, among the tracks TIDAL will actually stream, of the one under the cursor — computed by
`count_streamable_before`) still rides along on the `Tag::AddFrom` wire tag, and `on_added` still
turns it into a `Request::Play` once the daemon answers with the ids that made it in.

**Follow-up, same session:** `Enter` on a track in the search results' own *Tracks* tab
(`act_on_result`, a separate function from the opened-view one above) got the same end-of-queue
treatment, still playing the track — the user asked for this explicitly once they'd seen the
opened-album behaviour land, to keep the two consistent. `act_on_result`'s shared `at` computation
only ever reaches `Action::Activate` for a track (Album/Playlist/Artist all return earlier, from
the "Enter opens it" block), so widening `at`'s `Activate` branch from `Next` to `End` could not
affect anything else: `a`/`A` on an album, playlist or artist row keep exactly the `End`/`Next`
they already had. A playlist opened and browsed (not a search *result* row, but the tracks inside
it once open) already shared `act_on_track_row` with an opened album, so it needed no separate
change — "tracks and playlist" in the user's own words was this pair: the results list, and an
opened playlist, both now ending up in the same place.

README's search/browse paragraph is updated to describe the end-of-queue placement throughout,
including the one remaining exception restated for clarity: a favorite track inside Library still
plays just that one track, without queuing the rest of its (unordered, possibly huge) list.

PR #162, 1 part, closes #160.

## 2026-10-14 — #156: `ga` on a queue entry opens its artist, in the Library section

The queue only kept the artist's *name*: `QueueTrack` (like `QueueItem` on the wire) flattened
`catalog::Track::artists` to a display string, so the interface had no id to open a page with.
It already kept `album_id` for ReplayGain's album context, so the artist's id now rides along the
same way — `QueueTrack::artist_id`, filled from `track.artists.first()` where `album_id` is filled,
and `QueueItem::artist_id` (`#[serde(default)]`, protocol 1.16). No new request and no per-track
lookup: a 1.15 daemon simply sends no field and `ga` then does nothing. Searching TIDAL for the
artist's *name* instead was rejected — shared names would open the wrong artist.

This also answers the question #33 part 3 left open ("a new Queue-section stack? jump over to
Search/Library and open it there?") for the artist case: **jump to Library.** `active_stack_mut`
still knows no stack for `Section::Library`'s sibling, the Queue, so `open_queue_artist` switches
the sidebar to Library and pushes the artist view onto `library_views` — reusing `open_artist_view`
whole, with the row's artist string as the header name while the `Request::Artist` answer (which
carries the picture) is in flight. A row with no artist id (a local file, or an older daemon) sets
`last_error` and switches nothing; `require_browsable` still gates the catalog capability.

`o` (OpenRadio) on a queue entry is still deliberately a no-op: it has the same gap, but nothing
asked for it here.

PR #163, 1 part, closes #156.

## 2026-10-14 — #164: `ga` on any track row, not only a queue entry

#156 gave the queue the artist's id because a queue entry had nothing else to open a page with.
A *row* needs no such thing: search results, favorite tracks, Home's blocks and the tracks inside
an open album, playlist, radio or artist page are all `TrackSummary`, which has carried `artists`
with their ids since 1.6. So `ga` there is a interface-only change — no request, no DTO, no
daemon.

The routing is `Action::OpenRadio`'s own section match, copied: that is *less* code than listing
the sections to exclude, so the library and Home came along rather than being argued about. The
queue keeps `open_queue_artist` (it has no view stack of its own; see #156). A row with no artist
credited does nothing; `ga` on an album, playlist or artist row does nothing either — Enter
already opens those.

**Bug this uncovered, fixed in the same PR:** `act_on_track_row` tested `!track.streamable` before
looking at the action at all, so *any* key on a track TIDAL will not stream here answered "is not
available where you are" — `ga` would not open the artist, and `o` had not opened a radio since
#133 either. Only `Activate`, `AddToQueue` and `AddNext` need a streamable track: browsing away
from one is always fine.

PR #165, 1 part, closes #164.

## 2026-10-14 — #166: `gr` opens the album of the track under the cursor

`ga`'s sibling for albums, in exactly the places #164 gave `ga`, plus the queue. A track row
already carries `album` (an `AlbumRef`: id, title and cover), so those rows cost nothing new. The
queue did not: `QueueItem` kept the album's *cover* but not its id, so it gets `album_id`
(`#[serde(default)]`, protocol 1.17) the way #156 added `artist_id` — `QueueTrack::album_id`
already existed for ReplayGain's album context, and the daemon fills it where it fills `artist_id`,
when the entry is accepted, so an entry that has not played yet has it too. An older daemon sends
no field and `gr` says so in `last_error`, like #156's missing artist.

Opened from a track, only the album's id, title and cover are known, where `open_track_list` is
handed the whole `AlbumSummary` of the row that was activated. Rather than live with a header
missing the year, the track count and the quality tier, `open_album_view` asks `Request::Album`
(1.6, until now unused by the interface): one answer carries the album's details *and* its first
page of tracks, so `on_view_response` replaces the placeholder header with the real summary and
the view ends up identical to the same album opened with Enter. `view.of` stays
`CatalogRef::Album`, so paging further pages keeps going through `Request::Tracks` as before. The
placeholder deliberately leaves `artists` empty instead of copying the track's own: on a
compilation that would credit the wrong artist. From the queue, where not even the title is known,
"Album" names the view for the moment the answer takes.

Inside the album already open, `gr` does nothing: it would only open the album the cursor is
already in. `gr` on an album row does nothing either, for #164's reason — Enter opens it.

**Bug fixed on the way**, the root cause shared by `o`, `ga` and `gr`: `act_in_view`'s
`Row::Album` arm matched every action that was not Enter and fell into `send_add`, so `o` or `ga`
on an album row of an artist page silently queued the whole album right after the track playing.
Only `a`/`A` reach it now.

Still out, for want of an album id: Home's recently played rows (`PlayedTrack` has none) and the
track playing, from the Lyrics section.

PR #167, 1 part, closes #166.

## 2026-10-19 — #169: one subject per document, and a README that is an entry point

The three documents had grown into each other. `README.md` was still titled
"phonia -- phase 0" and still opened with "There's no TUI or daemon yet" — two
phases out of date — and underneath that it had become an 889-line reference
manual: every CLI flag, the TUI key by key, the whole config file, the IPC
protocol, the ALSA and gapless and ReplayGain internals, plus 151 lines
arguing for each dependency and 77 lines of working process. Nothing on the
page told a stranger what phonia is. `ROADMAP.md`'s "Right now" section had
grown to 816 of its 952 lines, narrating what each merged issue decided, part
by part — the same material `DECISIONS.md` already holds, dated — and it was
stale (it claimed #160 was in progress, three issues and a release later).

The split: the README keeps only what an entry point needs (what phonia is,
why it exists, what it does, how to install and start it, and a table pointing
at everything else), and is forbidden from restating a flag, a config key or a
protocol field — it links instead, which is the rule that stops it growing
back. The manual moved out whole, not rewritten, into `docs/USAGE.md`
(commands, the daemon, the protocol), `docs/CONFIGURATION.md` (the config file
and where the TIDAL session lives), `docs/AUDIO.md` (bit-perfect verification,
PipeWire, gapless, ReplayGain, play reporting, MPRIS, shared mode) and
`CONTRIBUTING.md` (build, tests, process). Moving text verbatim rather than
rewriting it was deliberate: a rewrite of 650 lines of hard-won detail is
where facts get quietly lost.

The dependency rationale got its own `docs/TECH_STACK.md` rather than being
folded into this file or into `CONTRIBUTING.md`. It is genuinely *why*
material, but it is a reference organized by dependency and revised when a
dependency changes, whereas this file is append-only and organized by date;
mixing the two would have forced one of them to break its own rule.

The roadmap's historical narrative was **deleted**, not archived. Each of the
sixteen issues it covered (#25/#26, #27, #28, #29, #30, #31, #120, #124, #32,
#39, #33, #139, #144, #34, #159, #160) was checked against this file's own
entries first; all sixteen were already here. Archiving it to a third file
would have created a document duplicating this one that nobody would ever
update — the failure the split is meant to end, not repeat.

[SONE](https://github.com/lullabyX/sone) is credited in the README as the
project's inspiration, at the owner's request and accurately: using it is what
made clear that a bit-perfect Linux TIDAL client was both possible and worth
having, and that the terminal one the owner wanted did not exist. Its README
shape (hero, tagline, badges, media, grouped features, install, usage, tech
stack, contributing, disclaimer, license) is the model for phonia's new one.

Four screenshots and the architecture diagram, made earlier for a write-up
about the project, were committed to `docs/media/` — a TUI that nobody can see
running is a TUI nobody tries. The diagram's labels were translated; from this
date on every issue, pull request, commit, tag and file is written in English,
though the milestone titles and the issues opened before today keep their
Spanish names on GitHub (translated only where this repository quotes them).
(#169)

## 2026-10-19 — #173: dual `MIT OR Apache-2.0`, and third-party notices are generated

A licence audit of the dependency tree prompted both halves of this. Of the
302 third-party crates linked into the Linux binaries, none is GPL and nothing
conflicts with MIT, but three things came out of it.

**The licence is now `MIT OR Apache-2.0`**, not Apache-2.0 alone. Switching
outright would have cost compatibility with GPL-2.0-only projects — Apache's
patent clause is precisely what GPL-2 refuses — and imposed its `NOTICE`
paperwork on everyone for no gain. Dual is the Rust ecosystem's own convention
and gives each user the one they want: MIT for brevity, Apache-2.0 for the
explicit patent grant MIT leaves out. `Copyright (c) 2026 phonia` stays the
holder in the MIT file, as decided when the licence was first chosen.

It was done now because re-licensing needs every copyright holder to agree,
and phonia has exactly one. Today it is editing four files; after a few
contributors it is a correspondence. The argument that it matters at all,
for an application nobody links against, is `phonia-ipc`: that crate is built
to be reusable, depending only on `serde` and `tokio` so any client can speak
the protocol without ALSA or a TIDAL session. If it is ever published, dual is
what its users will expect.

**Third-party notices will be generated, never hand-written.** MIT, Apache-2.0,
BSD and ISC all require their copyright notices to be reproduced when binaries
are distributed, and the repository ships none. Source distribution is fine —
the notices travel in the builder's own registry — but the packages of #43 and
#44 are not. `cargo-about` reads the real licence texts rather than trusting
the `license` field each crate declares, which also catches embedded data
(fonts, Unicode tables, root certificates) carrying terms of its own.
`cargo-deny check licenses` in CI, with an explicit allow-list, is what stops a
GPL dependency arriving unnoticed.

**Three findings worth keeping.** symphonia (12 crates) and `option-ext` are
MPL-2.0, the only copyleft here, and it is per-file: §3.3 allows the Larger
Work under other terms so long as the MPL files stay MPL, so using symphonia
unmodified owes nothing. Vendoring and patching it would — not far-fetched,
since `tidal.rs` and `dash.rs` exist because `tidlers` fell short. `self_cell`
is `Apache-2.0 OR GPL-2.0-only`, the one crate where choosing wrong would pull
GPL-2 in; Apache-2.0 is the choice. `libasound` is LGPL-2.1-or-later and is
linked dynamically, which satisfies the LGPL by itself — a static binary or an
AppImage bundling it would not, and that is a packaging decision #43 and #44
have to state rather than discover. (#173)

## 2026-10-22 — #175 part 1/4: the cover is sized against the very area it is drawn in

The first half of making the TUI responsive turned out to be a bug fix. The
cover was invisible at twelve terminal heights — 26, 27, 29, 30, 32, 33, 35,
36, 38, 39, 41 and 42 — and nobody had noticed, because the heights outside
that band are exactly the ones where the old `clamp(6, 12)` absorbed the
mistake.

**The fetch and the draw were measuring different rectangles.** The run loop
sized the request against `areas(full).main`, the main panel's outer area,
while every draw path sized it against `block.inner(area)`, two rows and two
columns smaller. `cover_size` divides by three, so the two landed in different
buckets for most heights in that band, and `ratatui_image::Image::render`
returns **without drawing anything at all** when the encoded protocol is bigger
than the area it is given — it does not clip, and `allow_clipping` is not set
here. The reserved space stayed, blank.

**This reverses the deliberate approximation recorded on 2026-10-01**, which
said the panel's border was "a row and a column `cover_size` does not need to
the pixel". That is true for choosing which TIDAL size to download, and false
for the rectangle an all-or-nothing widget renders into. The two uses were
conflated. There is now one `view::content_area`, which `lyrics_panel_rows`
also uses in place of its own hand-rolled `-2`, so the change removes a
parallel way to compute the layout rather than adding one — the worry the
original decision was protecting against.

**A resize now re-encodes, and does not re-download.** The ready cache was
keyed by URL alone, so a resize that stayed inside the same TIDAL pixel bucket
never re-encoded and the cached protocol, now too big for its area, stopped
being drawn. One entry per URL carries the size it was encoded for and the
bytes it came from, so `READY_CAPACITY` still means eight covers rather than
eight (url, size) pairs, and a re-encode costs no second request.

The two predicates are deliberately different, and the reason is worth keeping:
**drawing asks whether what we have fits** (`protocol.size()` no bigger than
the area), **fetching asks whether it is the size we asked for**
(`ready.cells`). They cannot be the same test, because `Resize::Fit` never
upscales: a protocol asked for at 40x20 cells can legitimately come back
smaller, and comparing the encoded size against the requested one would
re-fetch forever. The "does it fit" rule also buys something: while a resize's
own re-encode is still running, an older, slightly small cover is drawn instead
of leaving the space blank.

A late result whose size the screen has already grown out of is now dropped, so
a slow fetch cannot evict the one that is wanted.

**Why the tests did not catch any of this.** The three cover tests asked
whether a cell had been drawn with `style.fg.is_some() || style.bg.is_some()`,
and `Cell::style` builds `fg: Some(self.fg)`, `bg: Some(self.bg)`
unconditionally — so the predicate was true for every cell on a blank screen.
All three were vacuous, with a comment asserting the opposite ("the plain
background everywhere else never is"). They now compare against
`Color::Reset`. Checking for a non-space glyph would not work either: a
halfblock image of a uniform colour writes spaces with colours set.

Parts 2 to 4 are the responsive work proper: the cover grows past its 12-row
cap, each panel fits its hints and tab rows to the room it actually has, and a
narrow terminal gives the sections list's columns to the panel.

## 2026-10-22 — #175 part 2/4: the cover grows with the terminal, in steps

The 12-row cap decided on 2026-10-01 ("a third of the header's own height,
clamped to 6-12 rows") is gone. It meant a 60-row terminal showed the same
cover as a 40-row one, which is the first bullet of #175. A third of the pane
is still the rule — the list under the cover always keeps the larger share —
but the ceiling is now the room available rather than a constant.

**The size comes from a ladder, not from the exact third.** Every row up to 12,
then 16, 20, 24 and 30. Two reasons for the shape:

- *Below 12, every row*, so that no terminal which showed a cover before this
  change gets a smaller one. This was nearly got wrong: a sparser ladder
  (6, 7, 9, 11, 12, ...) reads better and is one line shorter, and it quietly
  shrank the cover by a row at terminal heights 31, 32, 33, 37, 38 and 39 —
  the heights whose third is 8 or 10. The whole range of thirds from 4 to 29
  was checked against the old formula before this shipped, not a sample of
  convenient sizes.
- *Above 12, steps*, because the size is what the encoded protocol is cached
  against: a continuous third would re-encode every three rows while a window
  is being dragged, and on a cover that big two rows either way are invisible.

**The smallest step shows whenever it fits at all**, even when it is more than
a third of the pane. phonia is designed for 80x24, where the panel is 17 rows
and a third is five — a strict third-of-the-pane rule would have removed the
cover at exactly the size the project targets. Keeping it there is the owner's
explicit decision, and the `or_else` in `cover_size` is that decision, not a
redundant branch.

**The top step is the download cap.** The requested pixel size is derived from
the cover's width in cells, so at a typical 10x20 cell the largest request is
600 px, which resolves to TIDAL's 640 px image (about 150 KB). The 1280 px one
stays unreachable in practice. On a HiDPI cell it is reachable, which is
correct: that terminal really has the pixels to fill.

The cover is unchanged at 80x24, 100x30, 120x40, 140x45 and 160x50; at 200x60
it goes from 12 to 16 rows, and at 300x80 to 24.

## 2026-10-22 — #175 part 3/4: panels measure the room they have, instead of assuming it

Three things assumed more room than they had and were silently clipped. All
three now measure the area they are actually handed. **No width breakpoints in
this part, deliberately:** these are content problems, and measuring also works
for a narrow panel on a wide screen, which a breakpoint on the terminal's own
width could not. The one real breakpoint belongs to part 4, in `areas()`.

**The bar's key hints were cut at 80 columns** — the size phonia is designed
for. `KEYS` was a single 88-column string rendered without wrapping or
truncation, so the last ten characters went over the edge: `q quit`, `? help`,
and the flags appended after them. Four tiers now, of 88, 59, 36 and 14
columns, chosen by the room left once the flags have theirs.

**The flags win over the hints**, because the flags are state (what the volume
is, whether shuffle is on) and the hints are a reminder of what `?` lists in
full. Four tiers rather than three because three left a cliff from 59 straight
to 14. Checked against the real `flags()` output at 80 columns: nothing or
`vol 60%` keeps tier 2, `vol 60%   RG -3.2 dB` drops to tier 3, and everything
at once — muted volume, replay gain, shuffle, repeat all, autoplay, 63 columns
of it — leaves twelve, so the hints go to tier 4 and the flags themselves are
truncated. At that point truncating the flags is unavoidable: they are 63 of
the 80 columns.

**The hints shrink inside the bar's last row, never beyond it.**
`BAR_HEIGHT = 5` is the invariant from 2026-10-03 and stays untouched, with its
own regression test still green and unedited.

**The three tab rows (library, search, artist) built the same row three times**
and all three clipped. One `tabs_line` helper now, with three tiers: names with
counts, names alone, then `‹ selected name ›` when even that does not fit, and
the name truncated with an ellipsis if the arrows tier is still too wide. The
arrows tier is honest rather than lossy — `h`/`l` already move between tabs,
which the help lists. Library's labels are the reason it is needed: about 69
columns with their counts, against a 44-column panel at 60 terminal columns.

A render test was added beyond the helper's own unit tests, because the helper
being correct is not the thing most likely to be wrong — part 1's bug was a
correct function handed the wrong area. `draw_tabs` is now pinned to hand it the
panel's own width, not the terminal's.

**Half a page is half the panel, not half the terminal.** `half_page` halved
`state.size.1`, which includes the five-row bar and the panel's borders, so
`ctrl+d` and `ctrl+u` overshot by about three rows. It uses `content_area` now,
the function part 1 introduced. The existing test could not tell 16 rows from
20 — it only checked where the cursor landed — so the new test pins the number
itself.

## 2026-10-22 — #175 part 4/4 (last): one width breakpoint, and a floor — CLOSES #175

**One breakpoint, at 60 columns, and it lives in `areas()`.** Below it the
sections list gives its 14 columns to the panel. One rather than a ladder
because the sidebar is the only *pane* worth hiding — there are two — and every
other narrow-width problem was a content problem, solved in part 3 by measuring
the area each piece is handed, which also works for a narrow panel on a wide
screen. Putting the rule in `areas()` keeps a single layout authority:
`content_area`, `lyrics_panel_rows` and `half_page` all derive from it and
followed automatically, no second place to keep in step.

Nothing becomes unreachable when the list goes: the panel's own title still
names the section and the digits 1-5 still switch it, which the help lists.

**The focus cannot land on a list that is not drawn.** `State::sidebar_shown`
guards three places: `Msg::Resize` forces the focus to the panel when the list
goes away, and `FocusNext` and `FocusSidebar` refuse to move onto it. Without
this the focus ring would point at nothing and `j`/`k` would quietly stop
meaning "next row".

A width of zero counts as "shown", and that is load-bearing rather than
defensive: `State` derives `Default`, so the size is `(0, 0)` until the first
`Msg::Resize`, and treating that as narrow would have moved the focus in a
dozen tests that have nothing to do with this change.

**A floor at 40x10.** Under it the panels would be borders around nothing, so
`draw` returns a centred message — `Terminal too small.`, the size needed and
the size there is, and `q quit`, because leaving is the only thing possible.
The check runs before `areas()` and before the help overlay, so nothing paints
over it. `help::centered` was reused rather than a second centring helper
written. 40x10 sits under every size the suite renders at and above the point
where a bordered panel stops being possible: the bar alone is five rows.

**No existing test had to be changed, and that was checked rather than
assumed.** The claim is suspicious on its face for the one part that moves the
panel's origin, so the breakpoint was raised to 200 columns on purpose, to make
the sidebar vanish at every size the suite renders at: nine tests failed,
including `the_areas_do_not_overlap_and_fill_the_screen` and
`the_sections_list_is_still_there_at_sixty_columns`. The suite does see this
change; it passes at 60 because 60 is genuinely above the line, not because
nothing is looking. (A first count of two failures was wrong — truncated
output, not a weak suite.)

This closes #175. What the four parts came to: a cover that was invisible at
twelve terminal heights now appears and survives a resize; it grows past the
12-row cap on a tall terminal; the bar's key hints and the three tab rows fit
the room they are given instead of being clipped at 80 columns; and a narrow
terminal reflows rather than cramming.

## 2026-10-23 — Named palettes in `theme.toml` may use true RGB; the default still uses only the terminal's 16

The 2026-09-26 decision above stands for the *default* theme: with no
`~/.config/phonia/theme.toml`, or one that doesn't set `palette`, colors are
still exactly the terminal's own 16 ANSI colors, `NO_COLOR`-aware, unchanged.
A small, curated set of built-in named palettes (`gruvbox`, `dracula`,
`nord`) is added as an explicit, scoped exception: selecting one by name
uses that scheme's real RGB colors, because the point of naming a known
scheme is to look like it regardless of what the terminal's own 16 slots are
mapped to. Only foregrounds are set — `text` and `selected` are untouched,
so no palette paints the frame's background; these are dark-background
schemes laid over whatever background the terminal already has.

A chosen palette takes priority over `NO_COLOR`: no-color.org says a user's
own configuration should override the environment variable, so a palette
is sent as 24-bit escapes regardless, with no fallback yet for a terminal
without true-color support.

Read once at startup (`Theme::load`, `crates/phonia-tui/src/theme.rs`); no
hot-reload, no per-role override — restart `phonia tui` to apply a change,
the same convention `phonia-core`'s `config.toml` already uses. This closes
#38.

## 2026-10-24 — `phonia tui` starts and stops its own `phoniad`

No new flag chooses between "start my own daemon" and "use the one already
there": `phonia tui` just probes whether anything answers on the socket at
startup, and that single fact decides everything. This is what lets a
by-hand `phoniad`, and later a systemd user service managing it for the AUR
package (#44), coexist with this feature without the user picking a mode:
either way, something already answers, so the TUI never spawns and never
owns a daemon it didn't start. Ownership is tracked only for a child this
process itself spawned (`daemon::Owned`, `crates/phonia-tui/src/daemon.rs`);
an inherited daemon is never touched, on quit or otherwise.

The owned child is stopped with `SIGTERM` to its own pid, not by reusing the
IPC `Request::Shutdown` that `phonia ctl shutdown` sends. `phoniad` makes a
network call (`auth::load_client`) before it binds its socket
(`crates/phoniad/src/main.rs`), so for a moment after it's spawned there is
a live process but no socket yet to send an IPC request to safely — and if
two daemons were ever racing to bind, an IPC stop could in principle land on
the wrong one once it does bind. A signal to a pid this process holds and
hasn't reaped has no such ambiguity, at any point in startup, and once
`phoniad` has bound its socket this is the exact signal its own
`terminate.recv()` branch already handles with its usual graceful
`request_shutdown` → `stop_engine` → socket-cleanup sequence. A 3-second
timeout falls back to `SIGKILL`, which skips that graceful device release —
accepted as a rare, logged shortcut rather than something to engineer around
up front.

The child is spawned with `process_group(0)`, so the terminal's own SIGHUP
reaches only the TUI, not an unprotected `phoniad` racing to handle it on
its own; the TUI decides when to stop its child instead. The TUI now catches
SIGTERM on itself too, not only SIGHUP, so being killed directly doesn't
orphan its daemon either — flagged as worth doing once the SIGHUP handling
existed at all, since without it a direct SIGTERM to the TUI would leave the
daemon running with nothing left to stop it. The child's stderr (it still
`eprintln!`s a few status lines) goes to `~/.local/state/phonia/phoniad.log`
instead of the alternate screen.

**A real tty loss during cleanup surfaced a latent fragility in ratatui
itself, left as a known, invisible caveat rather than fixed further.**
Testing the SIGHUP path against a pty that is fully closed (not just
signalled) showed the process ending in `SIGABRT` instead of a clean exit:
`ratatui::restore()`'s own `eprintln!` on a failed restore can itself fail
to write to a tty that's already gone, which panics; that panic reaches the
panic hook `ratatui::init()` installs, which calls the library's internal
`restore()` again — on the same dead tty, triggering the same failing
`eprintln!` a second time, this time *while already panicking*, which Rust
turns into a process abort. `phonia`'s own explicit restore call in
`crates/phonia-tui/src/lib.rs` was changed to `try_restore()` (whose error is
just ignored) to remove one occurrence of this, but `ratatui::init()`'s own
panic hook still calls the panic-prone `restore()` internally, as does a
`Drop for Terminal` cursor-restore attempt in `ratatui-core` — neither is
something this crate can change short of overriding ratatui's panic hook
outright. Left as-is because the daemon is always stopped *before* any of
this runs (confirmed by testing), so the one guarantee this feature makes
is unaffected either way, and because nobody is left to see the abort: by
the time it could happen, the terminal that would have shown it is gone.

Confirmed by hand: quit (`q`), SIGTERM to the TUI's own pid, and a closed
terminal (SIGHUP, including a pty closed outright) each stop only a
self-started daemon, every time, before the process itself exits; a
hand-started `phoniad` survives a TUI connecting to it and quitting
normally, unchanged. This closes #192.

## 2026-10-25 — #194: `ga`/`gr` reach Home's recently played rows and Library's favorite albums

`ga` (open artist) and `gr` (open album) already worked on any row carrying
a `TrackSummary` (#156, #164, #166): search, Home's other blocks, Library's
Favorite Tracks, inside an opened album/playlist/artist/radio, and the
queue. Two rows were left out, for different reasons.

**Library's Favorite Albums rows** needed no new data: `AlbumSummary`
already carries `artists: Vec<ArtistRef>` (it just wasn't wired up). `ga`
there now opens the first credited artist via the same `open_artist_or_album`
helper everything else uses; `gr` stays a no-op, since you're already on
that album.

**Home's recently played rows** needed a new id, since `PlayedTrack` (both
the wire DTO in `phonia-ipc::dto` and the daemon-local one in
`phonia-core::recent`) carried only the artist's *name*, no id, and no
album at all. Added `artist_id: Option<String>` and `album_id:
Option<String>` to both, `#[serde(default)]` on each (the core one for an
on-disk `recently_played.json` saved by an older daemon; the wire one for
an older client or daemon, same as every optional field before it), and
bumped the protocol to 1.18. The daemon fills them in
`Daemon::note_recently_played` (`crates/phoniad/src/daemon.rs`) from the
matching queue entry's own `artist_id`/`album_id` (already resolved there
for `QueueItem`, via a new `convert::artist_and_album_id` reading the same
queue snapshot `convert::entry_of` already searches for the entry's
source) — not from `engine::TrackMeta`, which carries neither. `gr` on such
a row opens the album with a placeholder "Album" title and the row's own
cover, the same way `gr` on a queue entry already does (`open_queue_album`),
since the id is all that's known until the real answer arrives.

Both gaps, and the fix for each, were already spelled out precisely when
#194 was filed — this just carries out that plan. A played row from an
older daemon (no ids sent) or an untagged local file makes `ga`/`gr` a
no-op, exactly like a favorite album nobody credited an artist to; neither
is an error, just nothing to open. This closes #194.

## 2026-10-25 — #196 part 1: `fas`/`far`/`faa`/`fal` add, `fds`/`fdr`/`fda`/`fdl` remove TIDAL favorites

`phonia` could only read favorites (`favorite_tracks`/`favorite_albums`/
`favorite_artists`, all GET); there was no way to add or remove one without
leaving the app. New wire request `Request::SetFavorite { kind: CatalogKind,
id: String, favorite: bool }` (protocol → 1.19), answered with `Ack`;
`Catalog::set_favorite` resolves to the real endpoint shape confirmed
against the vendored `tidlers` crate (not called into, same as every other
catalog call — see `remote.rs`'s own module doc): add is `POST
/users/{user_id}/favorites/{tracks|albums|artists}` with form
`trackIds`/`albumIds`/`artistIds` = one id; remove is `DELETE
/users/{user_id}/favorites/{tracks|albums|artists}/{id}`.

No row anywhere carries an "is this already a favorite" flag, and a first
pass of this issue (planned with Opus) built a *context-based* toggle: the
same `fs`/`fr`/`fa` keys removed when the row was already on a favorites
list of that kind, added otherwise, mirroring how `Enter` already behaves
differently by screen. The project owner rejected that shape after trying it
live and asked for explicit, direction-carrying keys instead: `fas`/`far`/
`faa`/`fal` always add (track/album/artist/playlist), `fds`/`fdr`/`fda`/
`fdl` always remove — the direction is the key's, never the screen's. This
is simpler, not just different: every dispatch site now resolves a row to a
target id exactly once (the same `track_target`/`album_target` helpers
`ga`/`gr` already used), with no per-screen branching on whether the row
happens to already be a favorite. `Action::Favorite(CatalogKind, bool)`
carries the direction from the key table itself.

Both the chords and the leader key moved during review. The owner first
asked for `fa`→`aa`, `fr`→`ad`, `fl`→`al`, `fs`→`as` (an `a`/`d` *leader*
for add/delete), but `a` and `d` are already single-key bindings
(`AddToQueue`, `RemoveEntry`) — `keymap::resolve` matches an exact key
sequence before it looks for a longer one, so with `[a]` bound, `as` could
never be typed. Moving those two to `aq`/`dd` was the fix an Opus-planned
pass proposed, but it changes two keys used constantly for an unrelated
reason, so the owner chose instead to keep the favorites keys three deep,
under the otherwise-unused `f` leader (freed up now that the context-based
`fs`/`fr`/`fa` are gone): `f` then `a`/`d` for the direction, then
`s`/`r`/`a`/`l` for the kind. `a` and `d` alone are untouched.

`fal`/`fdl` are bound now, but only resolve a target id from a search
result's own `Selected::Playlist` row — following/unfollowing a playlist has
no implemented endpoint yet (`Kind::Playlists` answers
`CatalogError::Invalid`), so pressing them there reaches the daemon and
surfaces that as `last_error`, honestly, rather than being a silent no-op.
Every other playlist row (Library's Playlists tab, Home's folder block, an
opened folder) stays a no-op for both chords, same as before: those rows are
already in "My Collection", owned or followed indistinguishably, so adding
again would do nothing and removing needs a distinction (`owned: bool`) that
does not exist yet. No `Event::FavoriteChanged` either — nothing would
consume it, since no DTO field shows favorite status anywhere; the client
that made the change already gets the `Ack`. On a successful `Ack`, the TUI
bumps the library's generation and refetches it (keeping the current tab),
the same send-then-react-to-the-answer shape every other mutating action in
this codebase already uses — no optimistic update.

This is part 1 of 2. Part 2 needs a live-verified follow/unfollow playlist
endpoint (none of `tidlers`, this repo, or TIDAL's documented API has one
confirmed yet) before `fal`/`fdl` do anything on a real playlist; #196
stays open until then.

## 2026-10-26 — #198: scrolling lists remember their own window instead of recomputing it from nothing

`view::first_visible(cursor, rows)` decided which row a list's window started at purely from the
cursor's current position and the rows available -- it had no memory of where the window was a
moment ago. Once the cursor was at `rows - 1` or past it, this pinned the cursor to the window's
*last* row and recomputed the window from scratch on every move: a queue of 100 tracks with a
10-row window, sitting on the last track, lost that track from view on the very first "up" press,
because the window moved by one row for every single cursor step instead of staying put until the
cursor actually reached its edge. The same function backed every scrollable list in the TUI
(Queue, Home, Search, Library, and an opened album/playlist/artist page), so it was one bug, not
five.

The fix gives each list a persisted scroll offset, instead of a stateless recomputation, so the
window only moves the minimum needed when the cursor would actually leave it:
```
scroll = if cursor < scroll { cursor }
         else if cursor >= scroll + rows { cursor + 1 - rows }
         else { scroll };
scroll.min(len.saturating_sub(rows))   // never shows past the end of a shorter/shrunk list
```
(`view::keep_in_view`, replacing `first_visible`).

The offset lives on `Cursor` itself (a new private `scroll` field, alongside `selected`), since
every scrollable list already owns exactly one `Cursor` -- the queue's, Home's, each search tab's,
each library tab's, and every browse view's (`TrackListView`/`ArtistView`/`FolderView`) -- so one
field covers every list at every depth of every stack for free, and a freshly built `Cursor`
(a new search, a newly pushed view) starts at scroll 0 with no extra code.

The harder question was *where* the offset gets written back, given `view::draw(state: &State, ...)`
is a pure read of `State` (by design -- it is what lets it be tested with plain values and
ratatui's `TestBackend`) and the exact row count a given list renders at is a layout detail (cover
sizes, wrapped bios, variable headers) that only `draw` itself actually knows. Making `draw` take
`&mut State` was tried and rejected: `browse::draw` borrows a view stack out of the very `State` it
also holds, so threading a mutable borrow through breaks down the first level in. Interior
mutability (`Cell`) does not fit either: `Cursor` is `Copy` and copied by value in several places
(`search.rs`'s `rows`, for one), and `Cell` is not `Copy`.

What `draw` does instead: it stays a pure read, but now returns the scroll offset it drew the main
panel's one visible list at (`Option<usize>`, `None` on Lyrics, which has no list, or when the
terminal is too small to draw anything). The run loop (`lib.rs`'s new `paint` helper, wrapping the
three places that used to call `terminal.draw(|frame| view::draw(...))` directly) takes that value
and calls a new `State::remember_scroll(scroll)`, which writes it onto whichever `Cursor` `draw`
just rendered -- found by the same section/stack rule `draw_main` itself uses, so it can never land
on the wrong list. This is the one place besides `app::update` allowed to mutate `State`, and it
only ever writes back what the frame just drawn already shows, so it needed no `Msg`, no redraw,
and does not interact with `update`'s own before/after `Snapshot` comparison that decides whether
to redraw at all (that snapshot is taken entirely within one `update` call, which never touches
`scroll`).

One visible side effect, deliberately kept, approved before implementing: the queue's window used
to snap back to the top whenever the queue lost the focus (`draw_queue` passed `cursor: None` when
unfocused, and the old stateless `first_visible` treated that as cursor 0). Now the window always
tracks `queue_cursor`'s own position and stored scroll regardless of focus -- only the highlight
still depends on it -- so switching focus away from the queue and back leaves it exactly where it
was. This closes #198.

## 2026-10-26 — #157 part 1: `mode = "auto"` is the new default, picking the DAC if one is plugged in

Choosing the output used to be all-manual: with nothing in `[output]`, `mode` defaulted to
`exclusive` with no device, so a fresh install (or this repo's own default config) refused to
start until someone wrote a `device =` line by hand. Part 1 of #157 makes a third `OutputMode`
value, `Auto`, the new `#[default]`: with a device named (on the command line or in the file) it
plays there exclusively, exactly as before; with none named it looks for a USB sound card with a
playback device (today's `first_usb_card`, the same heuristic `device = "auto"` already used, now
shared through a new `first_usb` helper) and plays on it exclusively if found, bit-perfect with no
config at all; with no device and no USB card it falls back to shared mode on the configured sink.
This only changes behaviour for the one setup that failed outright before: everyone who already
wrote `device = ...`, or who pinned `mode = "exclusive"` or `mode = "shared"` explicitly, keeps
doing exactly what they did -- `Auto` only ever runs when both `mode` and `device` are left unset,
and a pinned mode is never overridden by what hardware happens to be plugged in.

The "is this the DAC" check stays deliberately crude: any USB card with a playback device counts,
same as it always has for `device = "auto"`. A USB headset or webcam with an output would
false-positive, but there is exactly one real USB audio device on the machine this was verified
against (the Fosi Audio DS2), and a USB-Audio-Class check to rule out other device classes was not
worth building for a problem nobody has hit.

Detection reads `/proc/asound` once, synchronously, before `phoniad` opens anything
(`Settings::output`, now backed by a testable `Settings::output_in(asound: &Path)` so the unit
tests hand in a made-up tree instead of depending on whatever happens to be plugged into the CI
machine or the developer's laptop). It is a one-shot decision made at startup: if the DAC is
plugged in later, or unplugged mid-session, nothing currently reacts to that -- that is #157 part
2 (falling back automatically when the DAC disconnects mid-track), see its own entry below.

## 2026-10-27 — #157 part 2 (last): an unplugged DAC falls back to shared instead of failing the track — CLOSES #157

Losing a shared output (a Bluetooth speaker switching off, PipeWire's stream closing) was already
handled since #14: any sink's `write()` can fail with the typed `OutputGone` error, which
`audio_thread.rs`'s `failed()` catches and turns into a pause with the position kept
(`Event::OutputReleased{reason: Lost}`), instead of failing the track. ALSA (exclusive mode) never
raised it: `AlsaSink::write_all` only special-cased `EPIPE` (an underrun), so a USB DAC physically
unplugged mid-write surfaced as a generic ALSA error and failed the track outright -- exactly the
complaint in the issue. The fix is one more arm in that same match: a write that fails with errno
`ENODEV`, or whose PCM is left in the `Disconnected` state, is wrapped in `OutputGone` too, and the
existing pause-and-keep-position machinery handles it for free, with no engine change.

Found along the way, not asked for by the issue but required to land it safely: `AlsaSink::write`
and `delay_frames` were calling `alsa::pcm::PCM::state()`, which **panics** if the raw ALSA state
is negative or otherwise unrecognized -- exactly what a removed USB device can leave it at. Both
now compare `PCM::state_raw()` (the non-panicking raw accessor) against the state constants
directly, instead of going through the panicking wrapper. This was a latent crash waiting for
real hardware, not a hypothetical: unplugging a DAC while `delay_frames` happened to be polled
would have taken the whole audio thread down. Fixed as part of this PR since the whole point was
making a DAC unplug survivable.

The fallback itself: `Outputs` gained an optional `fallback: Option<OutputSpec>`, set only when
the daemon was started in `mode = "auto"` (`#157` part 1) -- a `mode = "exclusive"` pinned by hand
asked for bit-perfect on purpose, so losing the DAC there still just pauses, unchanged from before
this PR; so does losing an output that was already shared (there is nothing further to fall back
*to*). The daemon's event loop reacts to `OutputReleased{reason: Lost}` for an exclusive output by
calling the exact same `Outputs::prepare` + `Controller::set_output` path a manual
`phonia ctl output set` already used, moving the route to `Settings::shared()` (`shared:default`
unless `sink` is pinned) right away -- nothing about "the output before the DAC" is remembered,
since there is no such thing once the DAC was itself chosen automatically.

It deliberately does **not** also send `Command::Resume`. The first version of this PR did, so
losing the DAC in auto mode kept playing through the speakers with no action from the listener.
Tried against the real hardware, that turned out to be the wrong default: the user asked for it
to stay paused on the new output instead, the same way every other output loss already does, and
resume it themselves (`phonia ctl resume`, Space in the TUI) -- the automatic part is only moving
to an output that is actually ready to play on, not starting to play through the speakers by
itself. This matches the one exception already on record: a `mode = "exclusive"` pin, or a lost
output that was already shared, still neither switches nor resumes.

Reacquiring the DAC automatically when it is replugged stays out of scope, exactly as part 1's
entry said it would: there is still no hotplug watch for ALSA cards (only PipeWire's shared
outputs have one via `watch_outputs`), and building one -- a poller or a udev/netlink watch, plus
a state machine to avoid fighting a manual `output set` the user made meanwhile -- was judged not
worth it for a one-DAC household. Today, getting back onto the DAC after a replug means a manual
`phonia ctl output set exclusive:hw:DS2,0` or a daemon restart (which re-runs part 1's detection).
This closes #157.

## 2026-10-27 — #204: `shared:default` also notices when its device is gone, not only a named output

Found while the user was trying #157's fallback by hand: the DAC was lost, phonia switched to
`shared:default`, paused, resumed by hand onto the USB headphones that were the desktop's default
at the time -- then the headphones themselves were unplugged, and nothing happened. Playback kept
going, unnoticed, through whatever the sound server moved the stream to next (the laptop
speakers). That turned out to be issue #14's own decision, working as designed: the `Watcher` in
`output/shared/pulse.rs` only ever tracked a *named* output's sink index
(`sink = named.then(|| (stream.sink(), ...))`); for `Target::Default` it passed `None`, so the
`(Sink, Removed)` match guard could never be true, and `OutputGone` never fired for that case.

The fix removes the `named.then(...)` gate: `sink` is now unconditionally `(stream.sink(),
output.description.clone())`, for every target, and `Watcher::start`'s parameter changed from
`Option<(u32, String)>` to a plain `(u32, String)` to match (it is always known at this point).
`no_move` is untouched -- the stream still leaves PipeWire free to migrate it to the next default
sink on its own -- but losing the *specific physical device* the stream was opened on now pauses
phonia either way, exactly like a named output going away always has. Confirmed against a real
PipeWire session with a null sink set as the default: `pactl set-default-sink <null>`, open a
`Target::Default` stream, remove the sink, see `OutputGone` -- a new `#[ignore]`d test,
`a_default_output_that_goes_away_is_reported_as_gone_too`, mirrors the existing named-output one.
One timing note from writing that test: `pactl set-default-sink` returns as soon as the request is
sent, not once the session manager has actually applied it, so the test polls `get-default-sink`
rather than trusting a fixed sleep -- real desktop use has no such race, since the device was
already the default for a while before it disappeared.

This reopens #14's "`default` never gets lost" framing rather than replacing it: losing the
*device* now pauses, but changing the default yourself (in the desktop's own settings, with
nothing unplugged) still does not -- the stream simply follows, as `Target::Default`'s own doc
comment always said it would, since no `Sink Removed` event fires for that.

**Follow-up, same day, found testing the fix against real hardware:** the first version above
watched a fixed sink index, captured once when the stream was opened. That is exactly wrong for
`Target::Default`, whose whole point is that the device behind it can change over the stream's
life -- the user's own test hit this immediately: DAC lost -> falls back to `shared:default` on
whatever was default then (say, the laptop speakers) -> DAC plugged back in -> the desktop makes
it the new default -> the stream silently follows there (`no_move` is still false) -> but the
`Watcher` was still listening for the *speakers* to disappear, not the DAC, so unplugging the DAC
a second time did nothing at all. `Watcher::start` now also takes the `Client` (only for
`Target::Default`, as `follow_default: Option<Client>`; a named output still never moves, so it
never needs this) and subscribes to `SubscriptionMask::SERVER` too; on `(Server, Changed)` it
re-resolves `server_info().default_sink_name` and the matching `sink_info_by_name`, and updates the
locally tracked `(index, name)` the removal check compares against -- all on the one watcher
thread, no cross-thread state needed. Confirmed with a second real-server test,
`a_default_output_is_watched_again_after_the_default_moves_to_a_new_device`: default starts on
sink A, moves to sink B, dropping A does nothing, dropping B is noticed.

## 2026-10-27 — #207 part 1: a playlist's, a radio's and an artist's top tracks show their artist and album

User complaint: "en las listas solo se muestra el nombre de la canción y la duración" (the lists
only show the song name and duration). A survey of every track list first (read-only, no code
changed yet) found the complaint didn't apply everywhere: Search's Tracks tab, Library's Favorite
Tracks tab and Home's favorites already rendered `"Artist - Title - Album - duration - quality"`
via `fmt::track()` (`crates/phonia-ipc/src/fmt.rs`), since `TrackSummary` already carries
`artists`/`album`. The real gaps were an opened album/playlist/radio and an artist's Top Tracks
tab (`crates/phonia-tui/src/view/browse.rs`'s `track_rows`, used by all three), which used
`fmt::track_short()` -- title, duration, quality, nothing else -- on the very same `TrackSummary`,
the data just never shown; and the queue and Home's recently played, whose own DTOs don't carry an
album title at all (only an id), which is part 2, not touched here.

`track_rows` gained a `full: bool`: `true` picks `fmt::track()` (adds artist and album), `false`
keeps `fmt::track_short()`. Decided per caller, not uniformly:
- **An opened album**: stays short (`full = !matches!(view.header(), Header::Album(_))`). Its one
  artist and this very album are already the header; repeating them on every row is noise. Known,
  accepted limitation: a various-artists compilation loses each track's own artist this way --
  not worth a fourth case for.
- **An opened playlist or radio**: full. Their tracks come from anywhere, so both matter.
- **An artist's Top Tracks tab**: full, always. The artist is implied by the page (and repeating
  it is harmless -- it also surfaces features, e.g. "Korn, Skrillex" on a feature), but the album
  is not, since top tracks span many albums.

Part 2 (the queue and Home's recently played) needs a new field the daemon sends (an album title,
alongside the album id each already carries) rather than a client-side lookup -- a local file has
no catalog entry to look up at all, and looking up every queued TIDAL item individually doesn't
scale -- following the exact precedent of how `QueueItem`/`PlayedTrack` already carry denormalized
`title`/`artist` strings instead of ids alone. That is its own, still-open PR.

## 2026-10-27 — #207 part 2, PR 1: the album title reaches the queue and the recently played log (protocol 1.20)

Confirmed by reading the code (not assumed): the album title was already available, unused, at
every point that fills a `QueueTrack`/`SourceInfo` -- TIDAL's catalog listing (`AlbumRef.title`,
used by `queue_add_from`'s `accepted_from_catalog`), `TidalOpener::describe` (tidlers'
`Track.album.title`, used by `queue_add`'s by-id path), and the recently played log, which already
reads its `artist_id`/`album_id` off the matching queue entry rather than `TrackMeta` (#194
precedent) -- so this needed no new TIDAL request anywhere, confirming the client-side-lookup
option considered in part 1's entry would have been pure waste.

New `album: Option<String>` field, added the same way everywhere its sibling `album_id` already
exists: `QueueTrack`/`SourceInfo` (phonia-core), the `Accepted` tuple and `queue_track`/
`accepted_from_catalog` (phoniad), `QueueItem`/`PlayedTrack` on the wire (phonia-ipc, protocol
1.19 -> 1.20, additive). `convert::artist_and_album_id` (used by `note_recently_played`) grew from
a 2-tuple to a 3-tuple returning the album title alongside the two ids, rather than adding a
fourth ad hoc id-shaped value next to it -- same one place already reads the matching queue entry,
so a third value is free.

No UI change in this PR (Queue and Home's recently played row still render exactly as before) --
that is PR 2, which also fixes the recently played row's separately-noticed missing duration in
the same pass (approved alongside the album change, since both are one-line additions to the same
row). Row format approved for both (see part 1's entry for why an opened album/playlist stays
short): Queue keeps its own `"n. Artist - Title - Album  [duration]"` (bracketed duration, its own
long-standing style); Home's recently played switches to `"Artist - Title - Album - duration"`,
matching the favorites rows right next to it on the same screen.

Verified against this real account, end to end through a scratch `phoniad` on a throwaway
PipeWire null sink: adding a real track by id (`queue_add`'s `TidalOpener::describe` path) put
`"album":"Untouchables"` on the wire exactly as expected (`tidal:33903008`, Korn - Here to Stay).
The `queue_add_from`-listing path was covered by extending an existing integration test
(`an_album_is_added_with_the_titles_and_lengths_that_came_with_its_listing`) rather than a separate
live check, since it needs no network at all (`FakeCatalog`). A log saved before this field existed
still loads, `album: None` (new `recent.rs` test), and a client on an older protocol decoding a
wire message that already has `album` -- or a daemon stuck on this version answering a client built
after it -- both just see `None`/the field is additive, pinned by a new golden compatibility test
alongside the existing 1.x ones.

## 2026-10-27 — #207 part 2, PR 2 (last): the queue and recently played actually show the album

New `phonia_ipc::fmt::track_name_and_album` sits next to `track_name`: the same artist/title/
source fallback chain, with the album appended only when both the title and the album are known
(appending an album to a bare source id like `tidal:12345`, before a title ever arrives, would
read as if the album were the title) and the album is not an empty string.

Row formats approved earlier (part 1's entry) now actually land:
- **Queue** (`view/mod.rs::queue_lines`, and `phonia ctl queue`'s own `format_queue`, decided
  along with it for the same reason part 1 gave the TUI and the CLI the same rule) keeps its own
  numbered, bracketed-duration style: `12. Korn - Here to Stay - Untouchables  [4:31]`.
- **Home's recently played** (`view/home.rs`'s `Row::Played` arm) switches to
  `Korn - Here to Stay - Untouchables - 4:31`, matching the favorites rows right next to it on the
  same screen -- and, since it was a one-line addition right there, also shows the row's duration
  for the first time (noticed missing while investigating part 1, approved as in-scope then).

`phonia ctl recently_played`'s own `format_recent` was deliberately left untouched: unlike the
queue, it already shows the raw source id on every line instead of an album, a different and
older design choice this issue never asked to revisit.

**#207 is now fully done, both parts, all 2+2 PRs merged.** Issue still open on GitHub as usual --
close by hand.

## 2026-10-31 — #214 part 1: "Albums you'll enjoy" reaches the wire

The "editorial/personalized home" territory #33, #139 and #144 all deliberately deferred,
finally investigated. Planned with Opus after a live call against the real account (not a code
read alone -- the payload shape was genuinely unknown).

**Live findings (account 208396301, country MX):** `GET /home/feed/static` sends 16 modules;
"Albums you'll enjoy" is `moduleId: "ALBUM_RECOMMENDATIONS"` (never match on `title` -- it's
translated by locale, e.g. "Álbumes que te encantará" for `es_MX`), a `HORIZONTAL_LIST` of 10
items, all plain `ALBUM`, no `Mix` wrapper, no reason/subtitle text anywhere. A real paginated
`view-all` exists (`GET /v2/home/pages/ALBUM_RECOMMENDATIONS/view-all`, 94 albums, `offset`/
`limit` work), whose first 10 items are identical and in the same order as the feed module's.
Neither endpoint echoes a total or a cursor. Every `/home/*` call needs `locale`, `deviceType`,
`platform` and an `x-tidal-client-version` header or it answers `400 {"subStatus":1002}`; the
header is harmless on every other endpoint this project calls (verified against v1 favorites/
search and the v2 folders endpoint too). One of 94 albums had `cover: null`.

**4 decisions, all = Opus's recommendation, approved via `AskUserQuestion`:**
1. **Call `view-all` directly with phonia's own raw HTTP (not `tidlers::get_home_feed`).** The
   full feed is ~241 KB of 16 heterogeneous modules for one we want; `tidlers`'s `HomeItem` is a
   tagged enum with no fallback, so one unrecognized module type fails the whole feed, and its
   `HomeAlbumData` has `cover: String` (required) -- the real null-cover album would silently
   vanish into `HomeListItem::Unknown`. `view-all`'s own items are `{data: <v1 album>}`, which
   `RawAlbum`/`parse_favorited_items`'s existing "unwrap one field, skip what can't be read"
   pattern already handles, null cover included, with no new dependency.
2. **Cache: none.** The TUI fetches once per session (same as `recently_played`), not on every
   Home open (unlike `favorite_albums`) -- confirmed live that the list doesn't change minutes
   apart, so there is nothing to invalidate.
3. **No "See all" in this issue.** A real pageable list exists, but Home's `SeeAll` only jumps to
   a `LibraryTab`, and there is no album-grid view to open one into. The wire already carries
   `offset`/`limit`, so a future "See all" would be TUI-only work, a separate issue.
4. **2 PRs**, core/wire/daemon then the TUI block, same split #207 used.

**This PR (1 of 2):** `Catalog::recommended_albums` (`catalog/mod.rs`), its `TidalCatalog` impl
calling `/home/pages/ALBUM_RECOMMENDATIONS/view-all` through a new `home_query` helper
(`catalog/remote.rs`), and `parse_home_page` -- the `{data: ...}` unwrap, with
`total = offset + items.len()` since TIDAL sends none (a noted shortcut, fine for a fixed-size
block, wrong for a real "See all"). `FakeCatalog` grew `with_recommended_albums`/
`Call::RecommendedAlbums`. On the wire, `AlbumListRef::RecommendedAlbums` (protocol 1.20 → 1.21,
additive, pinned by a new golden compatibility test); no new `Request`/`Payload` needed, it rides
the existing `Request::Albums`/`Payload::Albums`, one new match arm in `phoniad::daemon::albums`.
Verified live end to end through a scratch `phoniad`: the real 6-album page (Illya Kuryaki,
Caifanes, Soda Stereo, Black Sabbath, Korn's "Issues", among them) came back over the wire exactly
as `parse_home_page`'s unit test (built from the trimmed live JSON above) predicted.

Part 2 (the Home block in the TUI, closing #214) is next.

## 2026-10-31 — #214 part 2 (last): "Albums you'll enjoy" shows up on Home

Mirrors #144's recently-played block almost exactly: `State.recommended_albums:
Option<Vec<AlbumSummary>>`, fetched once per session the moment a connection with the catalog
exists (`maybe_load_recommended_albums`, gated on `CAP_CATALOG` rather than a dedicated
capability -- this rides the existing `Request::Albums`, nothing new on the wire beyond PR 1's
own `AlbumListRef::RecommendedAlbums`), never refetched afterward. `Block::RecommendedAlbums`
sits in `home::rows` right after recently played, capped at `BLOCK_SIZE`, with no "See all" row
(decided in part 1: TIDAL's own list is pageable, but Home has no album-grid view to open a "See
all" into yet -- a future, TUI-only issue if ever built). `Row::Album`/`Selected::Album` needed no
changes at all: they already work the same regardless of which block an album came from, so
opening one nested in Home's stack, adding it, or acting on it with `ga`/`gr`/favorite keys all
work unchanged.

Verified: full workspace green (473 `phonia-tui` tests, up from 468), fmt+clippy clean. Not
re-verified against a live interactive TUI this time -- the wire layer was already verified live
end to end in part 1, and the rendering path here is the same generic `Row::Album`/`fmt::album`
code every other album block already exercises live; re-driving a real `phonia tui` process with
a scripted pty is the exact thing that left a stray `phoniad` holding the real DAC earlier this
project (#207's own part-2 entry), so it was skipped this time in favor of the unit coverage
above.

**#214 is now fully done, both parts, both PRs merged.** Issue still open on GitHub as usual --
close by hand.

## 2026-10-31 — #217: "Similar artists" on the artist page, from TIDAL's "Fans also like"

Planned with Opus after a live call against the real account, since the "obvious" endpoint turned
out to be the wrong one.

**Live findings:** `tidlers::get_similar_artists` (`GET /artists/{id}/similar`) is NOT what
TIDAL's own app shows as "Fans also like" -- it's a different, TiVo-sourced editorial list, with
broken paging and missing the most obvious match for a test artist (Soda Stereo's own list from
this endpoint never included Gustavo Cerati's solo project). Traced TIDAL's real artist page
(`GET /v1/pages/artist?artistId=X`) to find the actual module backing "Fans also like": it's
served from an opaque, undocumented per-module endpoint, `GET /pages/data/{module-uuid}
?artistId={id}`, where the module uuid (`5c8d0b08-b48d-4a97-bcbd-989c81f0c96e`) is the same for
every artist (verified live on 4 different ones). A third option, TIDAL's openapi v2
`relationships` endpoint, was considered and rejected: different host, JSON:API shape, cursor
paging incompatible with the existing offset-based `Page`/`Found` model -- too much new plumbing
for a list capped at 50 items. This list's own `totalNumberOfItems` just echoes back the `limit`
asked for, not a real count (confirmed live) -- parsing overrides it with the real `items.len()`.
Unlike every other listing in `catalog/remote.rs` (capped at `MAX_ITEMS_LIMIT`, 100), TIDAL caps
this one specific list at 50 (400 "Too big page" above that) -- clamped before delegating to
`home_query`. TIDAL does not page this list at all: its own `offset` only slices inside whatever
`limit` was asked for, never reaching past it, so there is no "load more" for this tab, ever.

**4 decisions, all = Opus's recommendation, approved via `AskUserQuestion`:**
1. **The real undocumented `/pages/data/{uuid}` module**, not `/artists/{id}/similar` -- it's what
   TIDAL's own app actually shows, confirmed live; the wrong endpoint's own editorial list was
   demonstrably incomplete.
2. **Eager, bundled with the artist's other three lists** in the same `tokio::join!` the daemon
   already does for `Payload::Artist` -- the simplest option, no new TUI loading-state machinery,
   and this list is capped at 50 so the extra round trip is cheap.
3. **Always show the tab**, with `ArtistView::similar_failed: bool` telling "TIDAL genuinely has
   none for this artist" apart from "could not be fetched" (an empty `Found<T>` alone can't draw
   that distinction) -- the same split `bio`'s own doc already draws for the same reason.
4. **1 PR**, not split like #214/#207 -- small enough (one new catalog method, one wire field, one
   new TUI tab) not to need it.

**Implementation:** `Catalog::similar_artists` (`catalog/mod.rs`); `TidalCatalog`'s impl calling
`/pages/data/{FANS_ALSO_LIKE}` through a new `similar_artists_query` helper built on top of the
existing `home_query`, and `parse_similar_artists` overriding TIDAL's bogus total. `FakeCatalog`
grew `with_similar_artists`/`failing_similar_artists` (a separate failure switch from `error`, so
a test can exercise "this one list fails, the rest of the artist page still answers"). On the
wire, `Payload::Artist.similar: Option<Page<ArtistSummary>>` (protocol 1.21 -> 1.22, additive,
`None` both for "could not be fetched" and for an old daemon that predates the field -- the TUI
can't and doesn't need to tell those apart, only `similar_failed` on the TUI's own side does, set
locally from whether the daemon's answer carried the field). `phoniad::daemon::artist()` added
`catalog.similar_artists(...)` as a 6th parallel call, tolerating its own failure (not part of the
tuple the other 4 calls must all succeed for). TUI: a 4th `ArtistTab::Similar` ("Fans also like"),
`ArtistView::current_list()` (renamed from `tracks_or_albums()`, since it now returns a 3rd kind
of list) gained a `ListRef::Artists` arm; `Row::Artist(ArtistSummary)` added alongside the
existing `Row::Track`/`Row::Album`, Enter opens the artist (reusing `open_artist_view`), `faa`/
`fda` favorite it when `kind == Artists`. "Load more" on this tab always answers `None` -- TIDAL
doesn't support it, and `total == items.len()` already made `Found::next_offset()` return `None`
anyway, but the dedicated arm says so directly rather than relying on that incidentally.

Verified live end to end through a scratch `phoniad` on an isolated socket (never the real
interactive TUI, per the standing caution from #207's part 2): asked for artist `3633734` (Soda
Stereo), got back 50 similar artists including Caifanes, Gustavo Cerati and Los Enanitos Verdes --
matching what TIDAL's own app shows for the same artist. Full workspace green (`cargo test
--workspace`, fmt, clippy -D warnings).

**#217 is now fully done, one PR.** Issue still open on GitHub as usual -- close by hand.

## 2026-11-05 — #228: fall back to shared per track, not just when the DAC disappears

Found live: a TIDAL Low-quality track is 22050 Hz, which the user's DAC doesn't support
natively; exclusive mode correctly refused to play it (`caps::Unsupported`'s own error text), but
the user then had to run `phonia ctl output set shared:default` by hand, and switch back by hand
afterward. Planned with Opus, who traced the actual mechanism before proposing anything: a format
mismatch is discovered at `AlsaSink::open` (`output/caps.rs`'s `choose`, called from
`output/alsa.rs`), as one unified `Missing` enum (`Depth`, `Channels`, `Rate`, `DepthAtRate`) --
and, critically, it is known the moment the engine opens a sink for the next track, before any
device is touched, unlike #157's DAC-disappearing case (only detectable after the fact, from a
write failure). A failed exclusive open also never releases its own reservation on its own
(`reserve.rs`'s `open_reserved_with`) -- a fallback has to release it explicitly, or the sound
server can't drive the same card for the resampled stream.

**4 decisions, all = Opus's recommendation, approved via `AskUserQuestion`:**
1. **Only in `mode = "auto"`** -- a pinned `exclusive` asked for bit-perfect or nothing, the same
   line #157's own fallback already draws (`main.rs`'s `fallback = (mode == Auto).then(...)`).
2. **Climbs back to the DAC the moment the next track that fits opens**, never held on shared
   "just in case" -- every sink open tries exclusive first, unconditionally.
3. **No extra TUI announcement** -- the signal line already shows the change honestly (the route
   moves, the verdict flips from BIT-PERFECT to SHARED); this isn't an error like #157's loss, so a
   `playback_error`-style banner would be misleading.
4. **Every `caps::Unsupported` except `Missing::Depth`** (so: Rate, Channels, DepthAtRate) -- they
   share the same reasoning (resampled/narrowed beats silence in auto mode); `Depth` can't be
   played by *any* device, so it stays a real error.

**Implementation:** a new `output::fallback::FallbackSinkFactory` wraps the exclusive and shared
factories. `open()` always tries exclusive first; on a fallback-worthy `Unsupported`, it releases
the exclusive reservation and opens shared instead; either direction calls `on_switch(from, to)`
only when the side actually changed. `phoniad::main` builds it only when `mode = auto` and the
startup output is exclusive, feeding `on_switch` into a new `DaemonParts.switches` channel;
`Daemon::note_fallback_switch` catches the daemon's own bookkeeping up (route, signal line, volume
control) with what the engine already did on its own -- guarded against a stale message that
arrives after a manual `ctl output set` already moved elsewhere. No protocol change (reuses the
existing `OutputChanged`/`VolumeChanged` events), no engine change, no TUI change.

Verified live end to end on real hardware and a real TIDAL stream (never the real interactive TUI,
per the standing caution): a scratch `phoniad` in auto mode on `hw:sofhdadsp,0` (a real device that
only accepts 48000 Hz) played a real lossless 44.1 kHz track -- the exclusive open correctly failed
with `caps::Unsupported`, the factory released it and opened `shared:default` instead, and the
track played start to finish (`State::Playing`, never `Failed`), with `OutputChanged` correctly
announcing the move. Full workspace green (`cargo test --workspace`, fmt, clippy -D warnings),
plus a new `output::fallback` unit test module and a `phoniad` protocol test wiring the real
`FallbackSinkFactory` the way `main.rs` does, not just a mock of the switch logic.

**Also found, out of scope for this issue:** in *pinned* exclusive mode (no fallback), if the very
first track played after daemon startup fails to open the device, the daemon silently ends up
`State::Stopped`/`QueueExhausted` with no `TrackEnded{Failed}` or error event at all -- reproduced
both before and independent of this change (plain pinned exclusive on `hw:sofhdadsp,0`, no
wrapper). Worth its own issue; not filed yet.

**#228 is now fully done, one PR.** Issue still open on GitHub as usual -- close by hand.

## 2026-11-12 — #37: the queue survives a restart

Planned with Opus; implemented by a Sonnet subagent and reviewed by Opus.

**4 decisions, all = Opus's recommendation except #4 (the user chose the opt-out setting), approved
via `AskUserQuestion`:**
1. **Restore stopped, Play resumes**: the queue comes back with the saved track as current; the
   daemon stays `Stopped` and never opens the DAC on its own. The first Play (also Resume /
   TogglePause while stopped) resumes that track at the exact saved position.
2. **Only the queue is persisted**: tracks, play order, current entry, shuffle, repeat, position.
   Not autoplay, output or volume (`config.toml` and the mixer stay the source of truth).
3. **Saved on change + pause/stop/seek/track start + clean shutdown.** No periodic save while
   playing: a hard kill loses only the in-track position (`shortcut:` comment in `Daemon::persist`).
4. **Opt-out `[daemon] restore_queue`** (default `true`); `false` neither loads nor saves.

**Implementation:** `recent::load/save` became thin wrappers over generic `load_json`/`save_json`.
New `queue::saved` (`SavedQueue`, `STATE_FILE = "queue.json"`, `serde(default)` throughout) and
`Queue::restore`, which gives fresh `ItemId`s, falls back to queue order when the saved order is not
a permutation, and turns an out-of-range current into `None`. The engine got
`Command::PlayFrom(TrackRef, Duration)`: `start_track` skips `at - start` frames like `finish_seek`
does and starts with position `at`; the requested position is a field cleared by `cancel_load`, so a
later or gapless start never inherits it. `Daemon` keeps `resume: Option<(ItemId, Duration)>`; Play,
Resume and TogglePause while stopped send `PlayFrom` through `Daemon::resuming` (MPRIS goes through
the same `handle`), and Play of an entry, Next, Previous, Stop and QueueClear clear it. Saves go
through one `watch` channel and one writer task (ordered, coalesced); the shutdown save in `main.rs`
is synchronous and shares a lock with the writer so an older value cannot land after it. No protocol
change.

**Verification:** new unit tests (`queue::saved`, config,
`engine::tests::play_from_starts_at_the_requested_frame_and_position`) and a `phoniad` protocol test
on a temp queue file (stopped with the queue intact, Play resumes at the saved position, Next before
Play goes to the following entry); no test touches the real state directory. Opus's review caught
one race: `stop_engine` runs after the shutdown save and its `StateChanged(Stopped)` could still
reach `fan_in` and save position zero over it, so `persist` now does nothing once shutdown is asked
and only `save_queue_now` writes. Verified live through a scratch `phoniad` on an isolated socket
and a scratch `XDG_STATE_HOME` (never the real TUI or state file), on `shared:default` with three
silent WAVs: queued them, repeat all, played the second, seeked to 1:30, paused, SIGTERM --
`queue.json` held `current: 1`, `position_ms: 90701`, `repeat: all`; restarted, `status` was stopped
with the queue, the current entry and repeat intact; `play` resumed the second track at 1:31. With
`restore_queue = false` nothing was written and `config show` reports it. fmt, clippy `-D warnings`
and `cargo test --workspace` green.

**#37 is now fully done, one PR.** Issue still open on GitHub as usual -- close by hand.

## 2026-11-13 — #237: prefer `S32_LE` when the device offers it

**Problem:** on an iFi USB Audio SE (XMOS, `2fc6:f082`), exclusive playback intermittently hissed
and turned voices metallic while the verdict still read BIT-PERFECT, in `S24_3LE` at 192 kHz and
in `S16_LE` at 44.1 kHz. With `[daemon] verbose = true` the log showed no underruns and the ALSA
buffer stayed full, and `AlsaSink` applies no gain, so the bits left phonia intact. With phonia
closed, `aplay -D hw:SE,0` on 1 kHz tones reproduced it: `S24_3LE` at 192 kHz came out distorted,
while `S32_LE` at 44.1 and 192 kHz was always clean, as is PipeWire, which drives the DAC in
`S32_LE`. The device mishandles its packed alternate settings, not the audio.

**Decision:** `caps::choose` returns `S32_LE` whenever the device offers it at the track's rate,
and the tightest container that fits otherwise. This replaces "the tightest lossless container"
from #25 part 2. It stays bit-perfect: a narrower sample is zero-padded into the 32-bit
container, never rounded. It applies to every device, not just the iFi, which is the smallest
change and matches PipeWire's own default. The Fosi DS2 also offers `S32_LE`, so it moves from
`S24_3LE` to `S32_LE`, which changes the format on the verdict line but not the audio. A device
without `S32_LE` keeps the choice it had.

**Verification:** a new `caps` test (`S32_LE` is chosen for 16- and 24-bit sources when offered);
the existing tests that check the tightest-fit choice on a device without `S32_LE` still pass.
`cargo test --workspace`, clippy `-D warnings` and fmt are green. A listening test on the iFi with
the new build is still to be done.

## 2026-12-08 — #249: Move the current track’s cover to the playback bar

The global playback bar places the current track’s cover to the left of its
playback information. Queue uses its full panel for the list and Home keeps
its Continue row. Album, artist and playlist details keep their own artwork.

The bar uses seven rows when the cover fits and five rows otherwise. The
cover’s space is reserved before the image loads and stays allocated if the
request fails, so an asynchronous result cannot move the list. Drawing,
cover requests and scrolling use the same screen geometry.

The playback bar and the detail panel cache their encoded images separately.
The same album can be visible in both places at different sizes, including
while the terminal is being resized.

## 2026-12-08 — #249: Enlarge the playback cover

The playback cover now occupies ten rows. The expanded bar puts two blank
rows above the playback text and displays the output verdict immediately
below the signal path. With insufficient space for the cover, the bar uses
the five-row layout with the verdict alongside the signal path.

## 2026-12-08 — #249: Reduce the playback cover to seven rows

The cover uses seven rows, with one blank row above the playback text.
The signal path and its verdict still occupy separate lines in the expanded bar.

## 2026-12-08 — #249: Set the playback cover to eight rows

The cover uses eight rows. The playback text starts after one blank row.

## 2026-12-08 — #249: Give playback metadata separate rows

The expanded bar gives the playback state, artist, track title, and album
title one row each. The playback state starts at the top of the cover. The album comes from the queue item matching the
playing track's ID. An unavailable album leaves its row blank.

## 2026-12-10 — #251: Give the current album cover its own window

The `cs` chord opens a modal with room for a larger cover while preserving the
current view and scroll position. The chord shares the existing `c` prefix
with `cc` and keeps the single-key shuffle shortcut `s` immediate.

The window follows the daemon's current track, including while paused. It
uses the existing terminal graphics and cover settings with its own encoded
image cache, so resizing the window can keep the playback-bar and detail
images at their own sizes.

## 2026-12-11 — #255: Refresh the README TUI recordings

The seven existing demos now show the global playback bar with the current
album cover. The playback-bar demo shows Queue's full track list and jumps to
the current track with `gc`. The new cover demo opens the larger now-playing
artwork with `cs` and closes it with `Esc`, returning to the same Queue selection.

The demos were captured from the v1.5.0 release build in Ghostty on Xvfb at
1400×760 and 10 frames per second. Ghostty's graphics protocol renders the
album art and artist photographs. The GIFs use a full-statistics palette and
Floyd–Steinberg dithering. Every take plays the 24-bit/192 kHz TIDAL version
of Dire Straits' “Sultans of Swing.” Six show `S32_LE` and `BIT-PERFECT` on the
Fosi Audio DS2. The album and artist demos show the `SHARED` signal path through
a temporary silent output because the DAC was in use.

## 2026-12-15 — #255: Update the recording notes for the final GIFs

The replacement takes use several TIDAL tracks. The playback bar and lyrics
demos show “Sultans of Swing” at 24-bit/192 kHz. The cover window shows
Deathspell Omega's *Paracletus*, and the album and artist demos show
bit-perfect output through the Fosi Audio DS2.

## 2026-12-15 — License phonia under Apache-2.0

The project is licensed under Apache-2.0 alone, replacing the previous dual
MIT OR Apache-2.0 choice. Third-party crates retain their own licenses and notices.
