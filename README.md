<img src="assets/mac/kinora-icon-256.png" width="128" alt="Kinora icon: a dark cat with play buttons for pupils">

# Kinora

A small, fast, unofficial client for [Nuvio](https://nuvio.tv) on the Mac. Native Rust, drawn on the GPU with [GPUI](https://github.com/zed-industries/gpui)
(the UI framework behind the Zed editor), with an mpv player built in.

It signs in to your **Nuvio account** and uses your **Stremio addons**, so your library, Continue Watching and
watched marks stay in sync with Nuvio on your phone and TV. It does one thing: find something to watch and play it, fast.

> Unofficial. Not made by or affiliated with the Nuvio team. It talks to Nuvio's own backend the way the official
> apps do; see [Backend](#backend).

## Why

[Nuvio](https://nuvio.tv) is a great idea: bring your own sources, get a beautiful library. But the desktop app
is heavy:

- **309 MB installed**, because it ships a Java runtime. Kotlin Multiplatform and Compose share one codebase of
  around 3,100 files across Android, iOS, TV and desktop.
- **Three rendering stacks in one window**: Compose (Skia on the JVM) for the UI, OpenGL for mpv's video, and a
  `WKWebView` laid over the video for the player's controls.
- **A long list of features**: profiles and PINs, Trakt, Simkl, MDBList, a Usenet engine, watch parties,
  a speech-recognition model for subtitle sync, a JavaScript plugin runtime, Discord status, crash reporting, a
  controller focus engine, 30+ languages…

On a fast Mac it still feels slow: scrolling stutters, screens take a beat, the fans notice.

## The goal: speed

Speed is the feature. Every decision here is checked against it:

| What | Target |
| --- | --- |
| Launch to a usable screen | Instant. The last session's data is on disk and shows before the network answers. |
| Scrolling Discover | The display's full refresh rate (120 Hz on ProMotion). The grid is virtualized: only visible rows exist. |
| Posters | Appear as they scroll in. Fetched newest-first, so what you are looking at loads before what you scrolled past. |
| Opening a movie | Details and streams arrive in parallel, each addon as soon as it answers. |
| Playback | Starts as soon as the stream answers, hardware-decoded (VideoToolbox). |
| Memory and CPU | Small and flat. No runtime, no web view. 0% CPU when nothing moves. |

## Philosophy

- **Do one thing well.** Search, discover, pick a stream, play. A feature has to earn its place, and
  "Nuvio has it" is not a reason.
- **Native all the way down.** One Rust binary, drawn by Metal through GPUI. No JVM, no Electron, no web view.
- **The player is the product.** libmpv draws into a native layer that GPUI composites under its own UI, so the
  controls are real UI drawn over full-quality video, not a web page on top of it.
- **Your data, your account.** No new account and no new server: it uses the Nuvio account you already have, and
  your addons stay where you configured them.
- **Few dependencies, each chosen.** GPUI, libmpv, librqbit, ureq, serde, image. Little else.
- **Respect the system.** Native text input (accents, dictation), native fullscreen, the title-bar double-click
  setting, and your mouse's back and forward buttons.

## What it does

- **Made for the keyboard, and quick with the mouse.** A top bar like HEY's; 1–5 go to Home, Library, your
  latest Continue Watching title, Calendar and Settings, and 6 opens For tonight; S searches; ⌘K opens the places menu; arrows move through posters
  (the page glides to keep the chosen one in view) and Enter opens it. A right click on a title opens its actions:
  details, start over, mark watched, remove from Continue Watching, add to or remove from the library.
- **Opens instantly.** The poster you rest on is fetched ahead (its details, backdrop and logo, then its streams), and
  what was fetched is kept, so a movie's page usually opens complete.
- **Search and Discover**: search across every addon that can search. Discover browses one catalog at a time by
  type, catalog and genre, the way Nuvio's Search screen does, with posters that load as you scroll.
- **Continue Watching** and **Library**, synced with your Nuvio account.
- **A movie's page**, edge to edge: backdrop, logo, facts, Play/Resume, trailer, watched, library, and beside them
  every stream from every addon, filtered by addon and quality.
- **Torrents**, for addons that offer them instead of links: they play while they download, and what was downloaded is
  deleted when the player closes. Off until you say yes, the first time you play one: the other people sharing it see
  your IP address, and your computer sends them the parts it already has.
- **Library** with All / Movies / Series.
- **Series**: a series' page lists its seasons and episodes (still, title, air date, watched, how far you got), and
  picks up where you left off ("Resume S2 E6", "Play S2 E7"). Choosing an episode shows its streams. Near the end of an
  episode the player offers the next one, and goes on to it by itself when one ends, from the same release when the
  addon has it. Episodes in progress are in Continue Watching, and progress and watched marks sync with Nuvio.
- **Calendar** of what is coming from your library: new episodes of its series and release dates of its movies, by
  month, with the chosen day's titles beside it. Series come from the calendar Nuvio keeps in your account (so it
  shows at once, and matches your phone and TV); what isn't there yet is asked of your addons and saved back for
  them. Arrows move by day and week, Enter opens the day's first title, Esc goes back to today. Y switches to the
  **year**: twelve months at a glance, each day with a release a small round poster (hover for the titles, click to
  open that day), and beside it the chosen month's releases. It goes back to the start of last year.
- **For tonight**: pick titles while you browse (T on a poster, the moon on it or on a movie's page, or a right click)
  and they gather in a shelf at the bottom of the window, which unfolds into the picks when the pointer rests on it,
  best first, with their ratings and genres. **Review together** (6, or a click on the shelf) floats over the window: a
  deck of the picks to go back and forth through (arrows, the buttons, or a swipe on the trackpad), each with its
  rating, how many rated it, its genres, story and cast, and its trailer playing beside it. A heart (↑) or a pass (↓)
  on each leaves a shortlist at the end. "Best" weighs a rating by how many voted, as IMDb's own top lists do, so an
  8.4 from 300 people doesn't beat an 8.1 from 800,000. Picks last the night: they are let go at 5 in the morning,
  and they stay on this computer.
- **The player**:
  - mpv with hardware decoding
  - audio tracks, picked automatically from your Nuvio language preferences (e.g. Latin American Spanish before
    Castilian)
  - embedded subtitles, plus OpenSubtitles results from your addons, styled the way your Nuvio settings say
  - speed, picture fit (fit / fill / stretch), subtitle size and timing, audio timing
  - a volume slider and fullscreen
  - progress saved to your account as you watch
- **Trailers** from YouTube, played in the same player through yt-dlp. In For tonight's review they play beside the deck
  and start in under a second.
- **IMDb ratings and vote counts everywhere** (posters, Continue Watching, Library, a movie's page), e.g. "7.9 · 46k".
  They come from IMDb's own daily file, which Kinora fetches once a day (about 9 MB, 1.75 million titles) and searches on
  disk: no lookups while you scroll, and next to no memory. Posters that already have ratings drawn on them get no
  second badge.

### Keys

| Key | Action |
| --- | --- |
| S or ⌘F | Search |
| ⌘K | The places menu (↑ ↓ Enter, 1–6) |
| ← → ↑ ↓, Enter | Move through posters, open the chosen one (in the Calendar: days and weeks) |
| Right click | A title's actions |
| ⌘[ / ⌘] (or the mouse's side buttons) | Back / forward (not in the player) |
| Space or K | Play / pause |
| ← → or J L | Back / forward 10 s |
| ↑ ↓ / M | Volume / mute |
| F, or double-click the video | Fullscreen |
| [ ] | Slower / faster |
| Z X | Subtitles 0.1 s earlier / later |
| Y | Calendar: month or year |
| T | Pick the chosen poster (or the open movie) for tonight, or let it go |
| 6 | For tonight's review |
| ← → / ↑ ↓ | In the review: back and forth / a heart or a pass |
| Space / M | In the review: pause the trailer / mute it |
| ⌘Z | Bring back the pick just let go |
| 1 2 3 4 5 | Home, Library, your latest Continue Watching title, Calendar, Settings (not while typing, not in the player) |
| Esc | Leave the search field (again: clear the search), close a menu or the review, leave fullscreen, leave the player |

## Install

Download the latest **Kinora-….dmg** from [Releases](https://github.com/AvidRambo/kinora/releases/latest) and open it.
In the window that opens, drag **Kinora** onto **Applications**. Everything it needs is inside the app: nothing else
to install.

- Apple silicon, and the macOS version given in the release (the bundled mpv sets the minimum).
- **The first time:** Kinora isn't signed with an Apple Developer ID yet, so macOS says it can't verify it. Click
  **Done**, open **System Settings → Privacy & Security**, and click **Open Anyway** next to Kinora. Or, in Terminal:
  `xattr -dr com.apple.quarantine /Applications/Kinora.app`
- Sign in with the code it shows (approve it at nuvio.tv/link from a device that's already signed in), or with your
  Nuvio email and password.

### Windows

Download **Kinora-…-windows-x64.zip** from the same release, right-click it, **Extract All**, and open **Kinora.exe** in
the folder (64-bit Windows 10 or later). Windows SmartScreen may say it protected your PC, since Kinora isn't signed
yet: click **More info**, then **Run anyway**. The video plays inside Kinora's window, under Kinora's own controls, as on
the Mac.

### Updates

From 0.5.4 on, Kinora updates itself. It looks for a new release every few hours, downloads it in the background, and
installs it only after checking it was signed with Kinora's release key. **Restart to update** shows at the top of the
window when it's ready; quitting installs it too, for the next time Kinora opens. **Settings → About** says where it
stands. On the Mac, Kinora has to be in a folder it can write to, such as Applications.

Trailers need yt-dlp: the first trailer you play downloads the official build from yt-dlp's releases, checks it
against the checksum published alongside it, and keeps it up to date.

## Build from source

For developers. Needs Rust 1.100 (pinned in `rust-toolchain.toml`) and Homebrew's mpv:

```sh
brew install mpv
script/backend-from-nuvio     # writes backend.env from an installed Nuvio.app (see Backend)
cargo run                     # a development build, with its own data folder
script/bundle                 # target/Kinora.app, self-contained
script/dmg target/Kinora.app target/Kinora.dmg   # the drag-to-Applications disk image
script/release                # publishes Cargo.toml's version as a GitHub release (a .dmg)
WINDOWS=1 script/release      # the same, with the Windows zip (script/windows builds it on a Windows machine)
```

## Backend

Nuvio's backend is Supabase. The official apps are built with its URL and its public *anon* key, which every copy
of Nuvio ships with. This repository doesn't include them. `script/backend-from-nuvio` reads them from the
Nuvio.app installed on your Mac and writes `backend.env` (ignored by git), which `build.rs` puts into the build.
`backend.env.example` shows the format.

What it sends follows the official desktop app (`NuvioMedia/NuvioDesktop`: `core/auth`, `core/sync`,
`features/*/sync`): GoTrue for the session, PostgREST RPCs for sync, full pulls on sign-in, and changes since a
cursor after that.

## How it's built

| Module | What it does |
| --- | --- |
| `account` | Sign-in, the session and its refresh, and the sync RPCs |
| `store` | Profile, addons, library, progress, watched, player preferences: kept on disk per profile, then brought up to date |
| `addon` | The Stremio addon protocol: manifests, catalogs, meta, streams, subtitles, trailers |
| `discover` | Search, Continue Watching, and Discover's virtualized poster grid |
| `details` | A movie's page and its stream list |
| `calendar` | Upcoming episodes and releases from the library: Nuvio's synced calendar, filled in from the addons |
| `tonight` | For tonight: the picks (kept until 5 in the morning), the shelf, and the review with its trailers |
| `player`, `mpv`, `native/video_view.m` | libmpv renders into a `CAOpenGLLayer` in an `NSView`; GPUI composites it as a native view and draws the controls over it |
| `images` | The poster pipeline: a thread pool, a disk cache, decoding at the size shown, a memory budget that also frees GPU textures |
| `input`, `ui`, `theme`, `signin`, `shell` | The text field, small parts, colours, sign-in, and the window with its navigation |

Live checks against the real services (ignored by default):

```sh
cargo test live_link -- --ignored --nocapture
cargo test live_addons -- --ignored --nocapture
```

## Status

Early, and used daily by its author.

### Numbers

Both apps were release builds on the same Mac (Apple M2, macOS 27.2) on 2026-12-20, signed in to the same account
and sitting idle on their main screen after browsing. Memory is the process's physical footprint (`footprint`),
which is what Activity Monitor's Memory column shows.

| | Nuvio Desktop 1.1.44 | Kinora 0.1 |
| --- | --- | --- |
| App size | 309 MB | 76 MB (13 MB app, 63 MB of mpv and its libraries) |
| Memory, idle | **1,102 MB** | **175 MB** |
| CPU, idle (10 s of samples) | 0.1%, with spikes to 23% | 0.0% |
| Launch to window | not measured | 0.7 s |

**Playing.** The same 4K HEVC stream from the same addon, in a window, on a MacBook Pro (Apple M2 Pro, macOS 27.2,
on battery), release builds, one app at a time, 60 s of `top` samples each. Energy Impact is the figure Activity
Monitor's Energy tab shows; Nuvio's includes the WebKit processes that draw its player's controls.

| | Nuvio Desktop 1.1.44 | Kinora 0.5.0 | Kinora 0.5.2 |
| --- | --- | --- | --- |
| Energy Impact, playing | **50.2** | 24.8 | **21.7** |
| CPU, playing | 50% | 25% | 22% |
| Memory, playing | 1,825 MB | 846 MB | **430 MB** |
| Energy Impact, idle | 1.1, with spikes to 13 | 0.0 | not measured |

The 0.5.2 run began 30 s after launch, so its samples include the start of playback, where the peaks are; the 0.5.0
copy had been open for hours, which is part of the difference in memory.

Not yet measured: Nuvio's launch time.

## Credits

- [GPUI](https://github.com/zed-industries/gpui) (Apache-2.0). The text field started as its `input` example.
- [mpv](https://mpv.io) and [yt-dlp](https://github.com/yt-dlp/yt-dlp).
- [librqbit](https://github.com/ikatson/rqbit) (Apache-2.0), which plays the torrents.
- Icons: [Lucide](https://lucide.dev) (ISC), in `assets/icons`.
- Ratings: [IMDb's datasets](https://developer.imdb.com/non-commercial-datasets/), which IMDb offers for personal
  and non-commercial use. Each copy of Kinora downloads them for its own user.
- [Nuvio](https://github.com/NuvioMedia), whose apps and addon ecosystem this builds on.

## License

GNU General Public License v3.0 or later. See [LICENSE](LICENSE).

The downloads also contain mpv, FFmpeg and other open-source software, each under its own license. Their license texts,
versions and where their source is come inside the app: Settings → About → Open-source notices.
