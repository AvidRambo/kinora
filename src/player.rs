//! The player: libmpv draws the video into a native view (native/video_view.m) that GPUI composites under
//! its own content, and the controls are GPUI, drawn over it. Hardware decoding, any container or codec mpv
//! plays, embedded and addon subtitles, audio tracks. Where playback is goes to the account as it plays.

use std::{
    collections::HashSet,
    time::{Duration, Instant},
};

use futures::StreamExt as _;
use gpui::{
    AnyElement, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, KeyBinding, MouseButton,
    MouseDownEvent, MouseMoveEvent, NativeView, SharedString, Task, Window, actions, div, linear_color_stop,
    linear_gradient, prelude::*, px, relative,
};

use crate::{
    details::{PlayRequest, clock},
    mpv::{self, Event, Mpv, Value},
    store::{PlayerPrefs, Store},
    theme::*,
    ui,
};

actions!(player, [TogglePause, Back10, Forward10, VolumeUp, VolumeDown, Mute, Fullscreen, Close, Slower, Faster, SubtitlesEarlier, SubtitlesLater]);

const CONTEXT: &str = "Player";
const BAR_PAD: f32 = 36.;

pub fn bindings() -> Vec<KeyBinding> {
    let c = Some(CONTEXT);
    vec![
        KeyBinding::new("space", TogglePause, c),
        KeyBinding::new("k", TogglePause, c),
        KeyBinding::new("left", Back10, c),
        KeyBinding::new("j", Back10, c),
        KeyBinding::new("right", Forward10, c),
        KeyBinding::new("l", Forward10, c),
        KeyBinding::new("up", VolumeUp, c),
        KeyBinding::new("down", VolumeDown, c),
        KeyBinding::new("m", Mute, c),
        KeyBinding::new("f", Fullscreen, c),
        KeyBinding::new("escape", Close, c),
        KeyBinding::new("[", Slower, c),
        KeyBinding::new("]", Faster, c),
        KeyBinding::new("z", SubtitlesEarlier, c),
        KeyBinding::new("x", SubtitlesLater, c),
    ]
}

pub enum PlayerEvent {
    Closed,
    /// The next episode, asked for (its button) or reached (this one ended).
    Next,
}

/// Seconds before the end when the next episode is offered: the credits.
const NEXT_OFFER: f64 = 60.;
/// How long the next episode waits after one ends, for a chance to stay.
const NEXT_WAIT: Duration = Duration::from_secs(6);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Menu {
    Audio,
    Subtitles,
    Options,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fit {
    Fit,
    Fill,
    Stretch,
}

const SPEEDS: [f64; 6] = [0.75, 1.0, 1.25, 1.5, 1.75, 2.0];
const VOLUME_BAR: f32 = 96.;

#[derive(Clone)]
struct Track {
    id: String,
    kind: String,
    label: String,
    selected: bool,
    lang: String,
    title: String,
}

pub struct Player {
    store: Entity<Store>,
    request: PlayRequest,
    mpv: Mpv,
    /// The video, inside Kinora's window: a native view on the Mac.
    video: Option<NativeView>,
    focus: FocusHandle,
    position: f64,
    duration: f64,
    paused: bool,
    buffering: bool,
    loaded: bool,
    volume: f64,
    muted: bool,
    tracks: Vec<Track>,
    added_subtitles: HashSet<String>,
    menu: Option<Menu>,
    prefs: PlayerPrefs,
    audio_picked: bool,
    speed: f64,
    sub_delay: f64,
    audio_delay: f64,
    sub_scale: f64,
    fit: Fit,
    setting_volume: bool,
    controls_until: Instant,
    scrubbing: Option<f32>,
    error: Option<String>,
    saved_at: Instant,
    /// The episode ended and the next one starts soon.
    ended: bool,
    _next: Option<Task<()>>,
    _events: Task<()>,
    _hide: Option<Task<()>>,
    /// The video's child window on Windows. After mpv, so mpv lets go of it before it goes.
    host: Option<crate::video_host::VideoHost>,
    /// The torrent being played, when the stream is one; also after mpv, which reads from it. `note` is what to say of
    /// it while there is no picture.
    torrent: Option<crate::torrent::Torrent>,
    note: Option<String>,
    _torrent: Option<Task<()>>,
}

impl EventEmitter<PlayerEvent> for Player {}

impl Focusable for Player {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

/// Starts libmpv for a stream, with the stream's own headers.
/// `wid`: on Windows, the child window the video goes in (src/video_host.rs).
pub fn start(request: &PlayRequest, prefs: &PlayerPrefs, wid: Option<String>) -> anyhow::Result<Mpv> {
    let mut headers: Vec<String> = Vec::new();
    let mut agent: Option<String> = None;
    if let Some(proxy) = &request.stream.hints.proxy_headers {
        for (k, v) in &proxy.request {
            if k.eq_ignore_ascii_case("user-agent") {
                agent = Some(v.clone());
            } else {
                headers.push(format!("{k}: {v}"));
            }
        }
    }
    let header_fields = headers.join(",");
    let own_window = !cfg!(target_os = "macos") && wid.is_none();
    // Trailers come from YouTube through yt-dlp; an app opened from the Finder has no Homebrew in its PATH.
    let ytdl_path = crate::ytdlp::ready().map(|p| format!("ytdl_hook-ytdl_path={}", p.display())).unwrap_or_default();
    // Nuvio's sizes are phone points; mpv's are in a 720-line frame.
    let font_size = format!("{}", prefs.subtitle_size * 5 / 2);
    let outline = format!("{}", (prefs.subtitle_outline as f64 * 1.25).max(0.));
    let margin = format!("{}", 22 + prefs.subtitle_bottom);
    let alang = prefs.audio_languages.iter().flat_map(|l| language_codes(l)).collect::<Vec<_>>().join(",");
    let mut options: Vec<(&str, &str)> = vec![
        // mpv draws inside Kinora's window: through its render API into a native view on the Mac
        // (native/video_view.m), into a child window on Windows (src/video_host.rs). Kinora draws the controls.
        ("vo", if cfg!(target_os = "macos") { "libmpv" } else { "gpu-next" }),
        ("force-window", if cfg!(target_os = "macos") { "no" } else if wid.is_some() { "yes" } else { "immediate" }),
        ("title", &request.title),
        ("hwdec", "auto-safe"),
        ("keep-open", "yes"),
        ("idle", "yes"),
        // mpv's own controls only when it has a window of its own (no child window to draw in).
        ("osc", if own_window { "yes" } else { "no" }),
        ("input-default-bindings", if own_window { "yes" } else { "no" }),
        ("input-vo-keyboard", if own_window { "yes" } else { "no" }),
        ("input-cursor", if own_window { "yes" } else { "no" }),
        ("ytdl", if request.trailer { "yes" } else { "no" }),
        ("ytdl-format", "bestvideo[height<=?1080][vcodec!*=av01]+bestaudio/best[height<=?1080]/best"),
        ("script-opts", &ytdl_path),
        ("terminal", "no"),
        ("cache", "yes"),
        ("demuxer-max-bytes", "150MiB"),
        ("demuxer-max-back-bytes", "40MiB"),
        ("demuxer-readahead-secs", "60"),
        ("network-timeout", "30"),
        ("volume-max", "150"),
        ("sub-font-size", &font_size),
        ("sub-border-size", &outline),
        ("sub-margin-y", &margin),
        ("sub-color", &prefs.subtitle_color),
        ("sub-font", "SF Pro Display"),
        ("sub-bold", "yes"),
        ("alang", &alang),
        ("sub-auto", "fuzzy"),
        ("slang", "en,eng,es,spa"),
    ];
    // On battery, mpv's lighter scaling: the same picture to the eye at a sofa's distance, a fraction of the GPU's work
    // per frame (most of all for 4K made smaller to fit a window).
    if mpv::on_battery() {
        options.push(("profile", "fast"));
    }
    if !header_fields.is_empty() {
        options.push(("http-header-fields", &header_fields));
    }
    if let Some(wid) = &wid {
        options.push(("wid", wid));
    }
    if let Some(agent) = &agent {
        options.push(("user-agent", agent));
    }
    let mpv = Mpv::new(&options)?;
    for (name, format) in [
        ("time-pos", mpv::FORMAT_DOUBLE),
        ("duration", mpv::FORMAT_DOUBLE),
        ("pause", mpv::FORMAT_FLAG),
        ("paused-for-cache", mpv::FORMAT_FLAG),
        ("seeking", mpv::FORMAT_FLAG),
        ("volume", mpv::FORMAT_DOUBLE),
        ("mute", mpv::FORMAT_FLAG),
        ("track-list/count", mpv::FORMAT_DOUBLE),
        ("sid", mpv::FORMAT_STRING),
        ("aid", mpv::FORMAT_STRING),
        ("speed", mpv::FORMAT_DOUBLE),
        ("sub-delay", mpv::FORMAT_DOUBLE),
        ("audio-delay", mpv::FORMAT_DOUBLE),
        ("sub-scale", mpv::FORMAT_DOUBLE),
    ] {
        mpv.observe(name, format);
    }
    Ok(mpv)
}

impl Player {
    pub fn new(
        store: Entity<Store>,
        request: PlayRequest,
        mut mpv: Mpv,
        host: Option<crate::video_host::VideoHost>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let prefs = store.read(cx).player.clone();
        let fit = match prefs.resize.to_lowercase().as_str() {
            "fill" | "zoom" | "crop" => Fit::Fill,
            "stretch" => Fit::Stretch,
            _ => Fit::Fit,
        };
        let (wake, mut woken) = futures::channel::mpsc::unbounded::<()>();
        mpv.on_wakeup(Box::new(move || {
            let _ = wake.unbounded_send(());
        }));
        #[cfg(target_os = "macos")]
        let video = {
            let view = mpv.create_view();
            // SAFETY: a live NSView, retained for us by create_view and in no other hierarchy.
            let video = unsafe { NativeView::new(view.cast(), window, cx) }.expect("macOS windows show native views");
            video.set_background(gpui::black(), cx);
            video.reserve_action::<TogglePause>();
            video.reserve_action::<Close>();
            Some(video)
        };
        #[cfg(not(target_os = "macos"))]
        let video: Option<NativeView> = None;

        if request.start_ms > 5_000 {
            mpv.set("start", &format!("{}", request.start_ms / 1000));
        }
        mpv.set("force-media-title", &request.title);
        if let Some(url) = &request.stream.url {
            mpv.command_async(&["loadfile", url]);
        }

        let events = cx.spawn(async move |this, cx| {
            while woken.next().await.is_some() {
                while woken.try_recv().is_ok() {}
                if this.update(cx, |this, cx| this.drain(cx)).is_err() {
                    return;
                }
            }
        });
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let mut player = Player {
            store,
            request,
            mpv,
            video,
            focus,
            position: 0.,
            duration: 0.,
            paused: false,
            buffering: true,
            loaded: false,
            volume: 100.,
            muted: false,
            tracks: Vec::new(),
            added_subtitles: HashSet::new(),
            menu: None,
            prefs,
            audio_picked: false,
            speed: 1.,
            sub_delay: 0.,
            audio_delay: 0.,
            sub_scale: 1.,
            fit,
            setting_volume: false,
            controls_until: Instant::now(),
            scrubbing: None,
            error: None,
            saved_at: Instant::now(),
            ended: false,
            _next: None,
            host,
            torrent: None,
            note: None,
            _torrent: None,
            _events: events,
            _hide: None,
        };
        player.apply_fit();
        player.show_controls(cx);
        if player.request.stream.is_torrent() {
            player.open_torrent(cx);
        }
        player
    }

    /// A torrent: who shares it is found first, then its file plays while it downloads. Until there is a picture, and
    /// when it waits for more, the player says how it is going.
    fn open_torrent(&mut self, cx: &mut Context<Self>) {
        self.note = Some("Looking for people sharing this…".into());
        let stream = self.request.stream.clone();
        self._torrent = Some(cx.spawn(async move |this, cx| {
            let opened = crate::torrent::open(stream).await;
            let playing = this.update(cx, |this, cx| {
                cx.notify();
                match opened {
                    Ok(torrent) => {
                        this.mpv.serve("torrent", torrent.opener());
                        this.mpv.command_async(&["loadfile", "torrent://file"]);
                        this.torrent = Some(torrent);
                        true
                    }
                    Err(error) => {
                        log::warn!("torrents: {error:#}");
                        this.error = Some(error.to_string());
                        false
                    }
                }
            });
            if !playing.unwrap_or(false) {
                return;
            }
            loop {
                let told = this.update(cx, |this, cx| {
                    if (this.buffering || !this.loaded)
                        && let Some(torrent) = &this.torrent
                    {
                        let (speed, people) = torrent.speed();
                        this.note = Some(format!("Loading… {speed:.1} MB/s from {people} {}", if people == 1 { "person" } else { "people" }));
                        cx.notify();
                    }
                });
                if told.is_err() {
                    return;
                }
                cx.background_executor().timer(Duration::from_secs(1)).await;
            }
        }));
    }

    fn drain(&mut self, cx: &mut Context<Self>) {
        let mut tracks_changed = false;
        // Drawn again only when something shown changed: the position comes with every frame, and redrawing the
        // whole player for it (controls hidden, nothing to see) was work for nothing, beside the video's own.
        let mut redraw = false;
        while let Some(event) = self.mpv.next_event() {
            if let Event::Property(name, Value::Double(v)) = &event
                && name == "time-pos"
            {
                let (old, new) = (self.position, *v);
                let offered = |p: f64| self.duration > 0. && p >= self.duration - NEXT_OFFER;
                // The bar and the clock a few times a second while they show; the next episode's offer when it comes.
                if (self.controls_shown() && (old * 4.).floor() != (new * 4.).floor()) || offered(old) != offered(new) {
                    redraw = true;
                }
                self.position = new;
                continue;
            }
            redraw = true;
            match event {
                Event::Property(name, value) => match (name.as_str(), value) {
                    ("duration", Value::Double(v)) => self.duration = v,
                    ("pause", Value::Flag(v)) => {
                        self.paused = v;
                        if v {
                            self.save(cx);
                        }
                    }
                    ("paused-for-cache", Value::Flag(v)) => self.buffering = v,
                    ("seeking", Value::Flag(v)) => self.buffering = v && self.loaded,
                    ("volume", Value::Double(v)) => self.volume = v,
                    ("mute", Value::Flag(v)) => self.muted = v,
                    ("speed", Value::Double(v)) => self.speed = v,
                    ("sub-delay", Value::Double(v)) => self.sub_delay = v,
                    ("audio-delay", Value::Double(v)) => self.audio_delay = v,
                    ("sub-scale", Value::Double(v)) => self.sub_scale = v,
                    ("track-list/count", _) | ("sid", _) | ("aid", _) => tracks_changed = true,
                    _ => {}
                },
                Event::FileLoaded => {
                    self.loaded = true;
                    self.buffering = false;
                    self.log_stats();
                }
                Event::EndFile { error, eof } => {
                    if let Some(error) = error {
                        self.error = Some(format!("This stream did not play ({error}). Try another one."));
                    }
                    if eof {
                        self.save(cx);
                        if self.request.next.is_some() && !self.ended {
                            self.ended = true;
                            self._next = Some(cx.spawn(async move |this, cx| {
                                cx.background_executor().timer(NEXT_WAIT).await;
                                let _ = this.update(cx, |this, cx| {
                                    if this.ended {
                                        this.next(cx);
                                    }
                                });
                            }));
                        }
                    }
                }
                Event::Shutdown => {}
            }
        }
        if tracks_changed {
            self.read_tracks();
            if self.loaded && !self.audio_picked && !self.tracks.is_empty() {
                self.audio_picked = true;
                self.pick_preferred_audio();
            }
        }
        if !self.paused && self.saved_at.elapsed() > Duration::from_secs(15) {
            self.save(cx);
        }
        if redraw || tracks_changed {
            cx.notify();
        }
    }

    fn read_tracks(&mut self) {
        let count: usize = self.mpv.get("track-list/count").and_then(|c| c.parse().ok()).unwrap_or(0);
        self.tracks = (0..count)
            .filter_map(|i| {
                let get = |field: &str| self.mpv.get(&format!("track-list/{i}/{field}"));
                let kind = get("type")?;
                if kind != "audio" && kind != "sub" {
                    return None;
                }
                let lang = get("lang").map(|l| language(&l));
                let title = get("title");
                let codec = get("codec");
                let mut label = match (lang, title) {
                    (Some(l), Some(t)) if !t.to_lowercase().contains(&l.to_lowercase()) => format!("{l} · {t}"),
                    (Some(l), _) => l,
                    (None, Some(t)) => t,
                    (None, None) => format!("Track {}", get("id").unwrap_or_default()),
                };
                if kind == "audio"
                    && let Some(channels) = get("demux-channel-count")
                {
                    label.push_str(&format!(" · {}ch", channels));
                }
                if let Some(codec) = codec.filter(|_| kind == "audio") {
                    label.push_str(&format!(" · {}", codec.to_uppercase()));
                }
                Some(Track {
                    id: get("id")?,
                    kind,
                    label,
                    selected: get("selected").as_deref() == Some("yes"),
                    lang: get("lang").unwrap_or_default(),
                    title: get("title").unwrap_or_default(),
                })
            })
            .collect();
    }

    /// Where playback is, to the account. Called every 15 seconds while playing, on pause, at the end and on close.
    fn save(&mut self, cx: &mut Context<Self>) {
        self.saved_at = Instant::now();
        if self.duration <= 0. || self.request.trailer || self.request.id.is_empty() {
            return;
        }
        let (id, kind, episode) = (self.request.id.clone(), self.request.kind.clone(), self.request.episode.clone());
        let (position, duration) = ((self.position * 1000.) as i64, (self.duration * 1000.) as i64);
        self.store.update(cx, |store, cx| store.record_progress(&id, &kind, episode.as_ref(), position, duration, cx));
    }

    /// On to the next episode: this one's place is kept, and the series' page finds the next one's stream.
    pub fn next(&mut self, cx: &mut Context<Self>) {
        self.ended = false;
        self.save(cx);
        self.mpv.command(&["stop"]);
        cx.emit(PlayerEvent::Next);
    }

    /// The card that offers the next episode: in the credits, and when the episode has ended.
    fn next_card(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let next = self.request.next.as_ref()?;
        let credits = self.duration > 0. && self.duration - self.position < NEXT_OFFER && self.position > 0.;
        if !(credits || self.ended) {
            return None;
        }
        let label = match &next.title {
            Some(title) => format!("S{} · E{}  {}", next.season, next.episode, title),
            None => format!("S{} · E{}", next.season, next.episode),
        };
        Some(
            div()
                .id("next-episode")
                .occlude()
                .absolute()
                .right(px(BAR_PAD))
                .bottom(px(150.))
                .max_w(px(420.))
                .px(px(18.))
                .py(px(14.))
                .flex()
                .items_center()
                .gap(px(14.))
                .rounded(px(14.))
                .bg(ACCENT)
                .cursor_pointer()
                .shadow_lg()
                .hover(|s| s.opacity(0.9))
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.next(cx);
                }))
                .child(ui::icon("play", 20., ON_ACCENT))
                .child(
                    div()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_size(px(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(gpui::Rgba { r: 0., g: 0., b: 0., a: 0.6 })
                                .child(if self.ended { "Next episode, starting now" } else { "Next episode" }),
                        )
                        .child(div().truncate().text_size(px(16.)).font_weight(FontWeight::BOLD).text_color(ON_ACCENT).child(label)),
                )
                .into_any_element(),
        )
    }

    fn show_controls(&mut self, cx: &mut Context<Self>) {
        self.controls_until = Instant::now() + Duration::from_millis(2600);
        self._hide = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(2700)).await;
            let _ = this.update(cx, |this, cx| {
                if !this.controls_shown() {
                    mpv::hide_cursor_until_mouse_moves();
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn controls_shown(&self) -> bool {
        self.paused || !self.loaded || self.menu.is_some() || self.scrubbing.is_some() || self.error.is_some() || Instant::now() < self.controls_until
    }

    fn toggle_pause(&mut self, _: &TogglePause, _: &mut Window, cx: &mut Context<Self>) {
        self.mpv.command(&["cycle", "pause"]);
        self.show_controls(cx);
    }

    fn back10(&mut self, _: &Back10, _: &mut Window, cx: &mut Context<Self>) {
        self.mpv.command(&["seek", "-10", "relative"]);
        self.show_controls(cx);
    }

    fn forward10(&mut self, _: &Forward10, _: &mut Window, cx: &mut Context<Self>) {
        self.mpv.command(&["seek", "10", "relative"]);
        self.show_controls(cx);
    }

    fn volume_up(&mut self, _: &VolumeUp, _: &mut Window, cx: &mut Context<Self>) {
        self.mpv.command(&["add", "volume", "5"]);
        self.show_controls(cx);
    }

    fn volume_down(&mut self, _: &VolumeDown, _: &mut Window, cx: &mut Context<Self>) {
        self.mpv.command(&["add", "volume", "-5"]);
        self.show_controls(cx);
    }

    fn mute(&mut self, _: &Mute, _: &mut Window, cx: &mut Context<Self>) {
        self.mpv.command(&["cycle", "mute"]);
        self.show_controls(cx);
    }

    fn fullscreen(&mut self, _: &Fullscreen, window: &mut Window, _: &mut Context<Self>) {
        window.toggle_fullscreen();
    }

    fn close(&mut self, _: &Close, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu.take().is_some() {
            cx.notify();
            return;
        }
        if window.is_fullscreen() {
            window.toggle_fullscreen();
            return;
        }
        self.leave(cx);
    }

    pub fn leave(&mut self, cx: &mut Context<Self>) {
        self.save(cx);
        self.mpv.command(&["stop"]);
        cx.emit(PlayerEvent::Closed);
    }

    /// The mouse moving with the seek bar or the volume held: they follow it. A button already let go (outside the
    /// window, say) ends the drag where it was.
    fn drag_move(&mut self, event: &MouseMoveEvent, volume_left: f32, window: &mut Window, cx: &mut Context<Self>) {
        let held = event.pressed_button == Some(MouseButton::Left);
        if self.setting_volume {
            if held {
                let v = self.volume_at(f32::from(event.position.x), volume_left);
                self.mpv.set("volume", &format!("{v:.0}"));
                self.mpv.set("mute", "no");
            } else {
                self.setting_volume = false;
            }
        }
        if let Some(fraction) = self.scrubbing {
            if held {
                self.scrubbing = Some(self.fraction_at(f32::from(event.position.x), window));
            } else {
                self.scrubbing = None;
                self.seek_to(fraction);
            }
            cx.notify();
        }
        self.show_controls(cx);
    }

    /// The button let go: a drag along the seek bar goes there.
    fn drag_end(&mut self, event: &gpui::MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.setting_volume = false;
        if self.scrubbing.take().is_some() {
            let fraction = self.fraction_at(f32::from(event.position.x), window);
            self.seek_to(fraction);
            cx.notify();
        }
    }

    /// What the player is doing, to the log as a stream starts: the codec, whether the hardware decodes it, the
    /// picture's size and how it is scaled.
    fn log_stats(&self) {
        if !self.loaded || self.paused {
            return;
        }
        let get = |name: &str| self.mpv.get(name).unwrap_or_else(|| "-".into());
        log::info!(
            "player: {} {} {}x{} → hwdec {} ({}) · scale {} · fps {} / display {} · dropped {} vo, {} decoder · ahead {}s, {} MB",
            get("video-codec"),
            get("video-params/pixelformat"),
            get("video-params/w"),
            get("video-params/h"),
            get("hwdec-current"),
            get("hwdec"),
            get("scale"),
            get("estimated-vf-fps"),
            get("display-fps"),
            get("frame-drop-count"),
            get("decoder-frame-drop-count"),
            get("demuxer-cache-duration"),
            self.mpv.get("demuxer-cache-state/fw-bytes").and_then(|b| b.parse::<f64>().ok()).map(|b| format!("{:.0}", b / 1e6)).unwrap_or_else(|| "-".into()),
        );
    }

    fn seek_to(&mut self, fraction: f32) {
        if self.duration > 0. {
            let target = (fraction.clamp(0., 1.) as f64 * self.duration).max(0.);
            self.mpv.command(&["seek", &format!("{target:.1}"), "absolute"]);
        }
    }

    fn fraction_at(&self, x: f32, window: &Window) -> f32 {
        let width = f32::from(window.viewport_size().width) - BAR_PAD * 2.;
        ((x - BAR_PAD) / width.max(1.)).clamp(0., 1.)
    }

    fn pick_track(&mut self, kind: &str, id: Option<&str>, cx: &mut Context<Self>) {
        if kind == "audio" {
            self.audio_picked = true;
        }
        let property = if kind == "audio" { "aid" } else { "sid" };
        self.mpv.set(property, id.unwrap_or("no"));
        self.menu = None;
        self.read_tracks();
        cx.notify();
    }

    fn add_subtitle(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(sub) = self.request.subtitles.get(index).cloned() {
            self.added_subtitles.insert(sub.url.clone());
            let title = format!("{} · addon", language(&sub.lang));
            self.mpv.command_async(&["sub-add", &sub.url, "select", &title, &sub.lang]);
        }
        self.menu = None;
        cx.notify();
    }

    /// The audio track the profile wants: its first language, then its second; for a regional Spanish such as
    /// es-419, a track whose title says Latino over one that says Castilian.
    fn pick_preferred_audio(&mut self) {
        let best = self
            .tracks
            .iter()
            .filter(|t| t.kind == "audio")
            .map(|t| (audio_score(&t.lang, &t.title, &self.prefs.audio_languages), t.id.clone(), t.selected))
            .max_by_key(|(score, _, selected)| (*score, *selected));
        if let Some((score, id, selected)) = best
            && score > 0
            && !selected
        {
            self.mpv.set("aid", &id);
            self.read_tracks();
        }
    }

    fn apply_fit(&self) {
        match self.fit {
            Fit::Fit => {
                self.mpv.set("keepaspect", "yes");
                self.mpv.set("panscan", "0");
            }
            Fit::Fill => {
                self.mpv.set("keepaspect", "yes");
                self.mpv.set("panscan", "1");
            }
            Fit::Stretch => {
                self.mpv.set("panscan", "0");
                self.mpv.set("keepaspect", "no");
            }
        }
    }

    fn set_speed(&mut self, speed: f64, cx: &mut Context<Self>) {
        self.mpv.set("speed", &format!("{speed}"));
        self.show_controls(cx);
    }

    fn slower(&mut self, _: &Slower, _: &mut Window, cx: &mut Context<Self>) {
        let next = SPEEDS.iter().rev().find(|s| **s < self.speed - 0.01).copied().unwrap_or(SPEEDS[0]);
        self.set_speed(next, cx);
    }

    fn faster(&mut self, _: &Faster, _: &mut Window, cx: &mut Context<Self>) {
        let next = SPEEDS.iter().find(|s| **s > self.speed + 0.01).copied().unwrap_or(SPEEDS[SPEEDS.len() - 1]);
        self.set_speed(next, cx);
    }

    fn nudge(&mut self, property: &str, by: f64, cx: &mut Context<Self>) {
        self.mpv.command(&["add", property, &format!("{by}")]);
        self.show_controls(cx);
    }

    fn subtitles_earlier(&mut self, _: &SubtitlesEarlier, _: &mut Window, cx: &mut Context<Self>) {
        self.nudge("sub-delay", -0.1, cx);
    }

    fn subtitles_later(&mut self, _: &SubtitlesLater, _: &mut Window, cx: &mut Context<Self>) {
        self.nudge("sub-delay", 0.1, cx);
    }

    fn volume_at(&self, x: f32, bar_left: f32) -> f64 {
        (((x - bar_left) / VOLUME_BAR).clamp(0., 1.) * 100.) as f64
    }

    fn options_panel(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let label = |text: &'static str| div().px(px(10.)).pt(px(10.)).pb(px(6.)).text_size(px(12.)).text_color(TEXT3).child(text);
        let chip = |id: (&'static str, usize), text: String, on: bool| {
            div()
                .id(id)
                .h(px(32.))
                .px(px(12.))
                .flex()
                .items_center()
                .rounded(px(8.))
                .cursor_pointer()
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .when(on, |d| d.bg(ACCENT).text_color(ON_ACCENT))
                .when(!on, |d| d.bg(CHIP).text_color(TEXT).hover(|s| s.bg(MENU_HOVER)))
                .child(text)
        };
        let stepper = |id: &'static str, value: String, minus: Box<dyn Fn(&mut Self, &mut Context<Self>)>, plus: Box<dyn Fn(&mut Self, &mut Context<Self>)>, cx: &mut Context<Self>| {
            div()
                .px(px(10.))
                .flex()
                .items_center()
                .gap(px(8.))
                .child(chip((id, 0), "−".into(), false).on_click(cx.listener(move |this, _, _, cx| minus(this, cx))))
                .child(div().w(px(84.)).flex().justify_center().text_size(px(14.)).text_color(TEXT).child(value))
                .child(chip((id, 1), "+".into(), false).on_click(cx.listener(move |this, _, _, cx| plus(this, cx))))
        };
        let mut rows: Vec<AnyElement> = Vec::new();
        rows.push(label("SPEED").into_any_element());
        rows.push(
            div()
                .px(px(10.))
                .flex()
                .flex_wrap()
                .gap(px(6.))
                .children(SPEEDS.iter().enumerate().map(|(i, s)| {
                    let s = *s;
                    chip(("speed", i), if s == 1. { "Normal".into() } else { format!("{s}×") }, (self.speed - s).abs() < 0.01)
                        .on_click(cx.listener(move |this, _, _, cx| this.set_speed(s, cx)))
                }))
                .into_any_element(),
        );
        rows.push(label("PICTURE").into_any_element());
        rows.push(
            div()
                .px(px(10.))
                .flex()
                .gap(px(6.))
                .children([(Fit::Fit, "Fit"), (Fit::Fill, "Fill"), (Fit::Stretch, "Stretch")].into_iter().enumerate().map(|(i, (fit, name))| {
                    chip(("fit", i), name.into(), self.fit == fit).on_click(cx.listener(move |this, _, _, cx| {
                        this.fit = fit;
                        this.apply_fit();
                        cx.notify();
                    }))
                }))
                .into_any_element(),
        );
        rows.push(label("SUBTITLE SIZE").into_any_element());
        rows.push(
            stepper(
                "sub-size",
                format!("{}%", (self.sub_scale * 100.).round()),
                Box::new(|this, cx| this.nudge("sub-scale", -0.1, cx)),
                Box::new(|this, cx| this.nudge("sub-scale", 0.1, cx)),
                cx,
            )
            .into_any_element(),
        );
        rows.push(label("SUBTITLE TIMING  (Z / X)").into_any_element());
        rows.push(
            stepper(
                "sub-delay",
                format!("{:+.1} s", self.sub_delay),
                Box::new(|this, cx| this.nudge("sub-delay", -0.1, cx)),
                Box::new(|this, cx| this.nudge("sub-delay", 0.1, cx)),
                cx,
            )
            .into_any_element(),
        );
        rows.push(label("AUDIO TIMING").into_any_element());
        rows.push(
            stepper(
                "audio-delay",
                format!("{:+.1} s", self.audio_delay),
                Box::new(|this, cx| this.nudge("audio-delay", -0.1, cx)),
                Box::new(|this, cx| this.nudge("audio-delay", 0.1, cx)),
                cx,
            )
            .into_any_element(),
        );
        rows.push(div().h(px(8.)).into_any_element());
        rows
    }

    fn menu_panel(&self, menu: Menu, cx: &mut Context<Self>) -> AnyElement {
        let mut rows: Vec<AnyElement> = Vec::new();
        let row = |id: (&'static str, usize), label: SharedString, selected: bool| {
            div()
                .id(id)
                .h(px(40.))
                .px(px(14.))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .rounded(px(9.))
                .cursor_pointer()
                .hover(|s| s.bg(MENU_HOVER))
                .text_size(px(14.))
                .text_color(TEXT)
                .child(div().truncate().child(label))
                .when(selected, |r| r.child(ui::icon("check", 15., TEXT)))
        };
        match menu {
            Menu::Options => rows.extend(self.options_panel(cx)),
            Menu::Audio => {
                if !self.tracks.iter().any(|t| t.kind == "audio") {
                    rows.push(div().px(px(14.)).py(px(10.)).text_size(px(14.)).text_color(TEXT3).child("No audio tracks yet").into_any_element());
                }
                for (i, t) in self.tracks.iter().filter(|t| t.kind == "audio").enumerate() {
                    let id = t.id.clone();
                    rows.push(
                        row(("audio", i), t.label.clone().into(), t.selected)
                            .on_click(cx.listener(move |this, _, _, cx| this.pick_track("audio", Some(&id), cx)))
                            .into_any_element(),
                    );
                }
            }
            Menu::Subtitles => {
                let none_selected = !self.tracks.iter().any(|t| t.kind == "sub" && t.selected);
                rows.push(
                    row(("sub-off", 0), "Off".into(), none_selected)
                        .on_click(cx.listener(|this, _, _, cx| this.pick_track("sub", None, cx)))
                        .into_any_element(),
                );
                for (i, t) in self.tracks.iter().filter(|t| t.kind == "sub").enumerate() {
                    let id = t.id.clone();
                    rows.push(
                        row(("sub", i), t.label.clone().into(), t.selected)
                            .on_click(cx.listener(move |this, _, _, cx| this.pick_track("sub", Some(&id), cx)))
                            .into_any_element(),
                    );
                }
                let mut addon_subs: Vec<(usize, String)> = self
                    .request
                    .subtitles
                    .iter()
                    .enumerate()
                    .filter(|(_, s)| !self.added_subtitles.contains(&s.url))
                    .map(|(i, s)| (i, language(&s.lang)))
                    .collect();
                addon_subs.sort_by_key(|(_, l)| (preferred(l), l.clone()));
                if !addon_subs.is_empty() {
                    rows.push(
                        div().px(px(14.)).pt(px(10.)).pb(px(4.)).text_size(px(12.)).text_color(TEXT3).child("FROM ADDONS").into_any_element(),
                    );
                }
                let mut numbering: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
                for (i, lang) in addon_subs.into_iter().take(80) {
                    let n = numbering.entry(lang.clone()).or_insert(0);
                    *n += 1;
                    rows.push(
                        row(("addon-sub", i), format!("{lang} {n}").into(), false)
                            .on_click(cx.listener(move |this, _, _, cx| this.add_subtitle(i, cx)))
                            .into_any_element(),
                    );
                }
            }
        }
        div()
            .id("player-menu")
            .occlude()
            .absolute()
            .bottom(px(96.))
            .right(px(BAR_PAD))
            .w(px(if menu == Menu::Options { 360. } else { 320. }))
            .max_h(px(520.))
            .overflow_y_scroll()
            .p(px(6.))
            .rounded(px(14.))
            .bg(MENU)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.menu = None;
                cx.notify();
            }))
            .children(rows)
            .into_any_element()
    }
}

impl Render for Player {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self.controls_shown();
        let fraction = self.scrubbing.unwrap_or(if self.duration > 0. { (self.position / self.duration) as f32 } else { 0. });
        let shown_position = if let Some(f) = self.scrubbing { f as f64 * self.duration } else { self.position };
        let volume_left = BAR_PAD + 44. + 6. + 52. + 6. + 44. + 6. + 44. + 6.;
        let volume = if self.muted { 0. } else { (self.volume / 100.).clamp(0., 1.) as f32 };
        let _ = window;

        let surface = div()
            .id("player-surface")
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, window, cx| this.drag_move(event, volume_left, window, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, event: &gpui::MouseUpEvent, window, cx| this.drag_end(event, window, cx)))
            .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                if this.menu.take().is_some() {
                    cx.notify();
                    return;
                }
                if event.click_count() >= 2 {
                    window.toggle_fullscreen();
                } else {
                    this.mpv.command(&["cycle", "pause"]);
                    this.show_controls(cx);
                }
            }));

        let fullscreen = window.is_fullscreen();
        // One row, on the line the window's buttons sit on (as the app's own top bar): back and the title just after
        // the buttons, the rest of the row the window's title bar (drag to move, double-click to zoom). Fullscreen has
        // no buttons, so the row starts at the edge.
        let beside_buttons = cfg!(target_os = "macos") && !fullscreen;
        let top = div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(120.))
            .bg(linear_gradient(180., linear_color_stop(gpui::Rgba { r: 0., g: 0., b: 0., a: 0.7 }, 0.), linear_color_stop(gpui::transparent_black(), 1.)))
            .child(
                div()
                    .id("player-title-bar")
                    .h(px(52.))
                    .pl(px(if beside_buttons { 84. } else { BAR_PAD - 8. }))
                    .pr(px(BAR_PAD))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .on_mouse_down(MouseButton::Left, |event: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        if event.click_count == 2 {
                            window.titlebar_double_click();
                        } else {
                            window.start_window_move();
                        }
                    })
                    .child(
                        ui::round_button("player-back", "back", 36.)
                            .on_mouse_down(MouseButton::Left, ui::stop)
                            .on_click(cx.listener(|this, _, _, cx| this.leave(cx))),
                    )
                    .child(div().min_w_0().truncate().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).text_color(TEXT).child(self.request.title.clone())),
            );

        let bar = div()
            .id("seek")
            .h(px(22.))
            .w_full()
            .flex()
            .items_center()
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.scrubbing = Some(this.fraction_at(f32::from(event.position.x), window));
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(5.))
                    .rounded_full()
                    .bg(gpui::Rgba { r: 1., g: 1., b: 1., a: 0.25 })
                    .child(div().absolute().left_0().top_0().h_full().w(relative(fraction)).rounded_full().bg(ACCENT))
                    .child(div().absolute().top(px(-5.5)).left(relative(fraction)).ml(px(-8.)).size(px(16.)).rounded_full().bg(ACCENT)),
            );

        let buttons = div()
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(ui::round_button("rewind", "rewind", 44.).on_click(cx.listener(|this, _, w, cx| this.back10(&Back10, w, cx))))
                    .child(
                        ui::round_button("pause", if self.paused { "play" } else { "pause" }, 52.)
                            .on_click(cx.listener(|this, _, w, cx| this.toggle_pause(&TogglePause, w, cx))),
                    )
                    .child(ui::round_button("forward", "forward", 44.).on_click(cx.listener(|this, _, w, cx| this.forward10(&Forward10, w, cx))))
                    .child(
                        ui::round_button("mute", if self.muted || self.volume <= 0. { "mute" } else { "volume" }, 44.)
                            .on_click(cx.listener(|this, _, w, cx| this.mute(&Mute, w, cx))),
                    )
                    .child(
                        div()
                            .id("volume")
                            .w(px(VOLUME_BAR))
                            .h(px(22.))
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                    this.setting_volume = true;
                                    let v = this.volume_at(f32::from(event.position.x), volume_left);
                                    this.mpv.set("volume", &format!("{v:.0}"));
                                    this.mpv.set("mute", "no");
                                    cx.stop_propagation();
                                }),
                            )
                            .on_click(|_, _, cx| cx.stop_propagation())
                            .child(
                                div()
                                    .relative()
                                    .w_full()
                                    .h(px(4.))
                                    .rounded_full()
                                    .bg(gpui::Rgba { r: 1., g: 1., b: 1., a: 0.25 })
                                    .child(div().absolute().left_0().top_0().h_full().w(relative(volume)).rounded_full().bg(ACCENT)),
                            ),
                    )
                    .child(
                        div()
                            .pl(px(14.))
                            .text_size(px(14.))
                            .text_color(TEXT2)
                            .child(format!("{}  /  {}", clock(shown_position as i64), clock(self.duration as i64))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .when(self.speed != 1., |d| {
                        d.child(div().px(px(8.)).text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).text_color(TEXT).child(format!("{}×", self.speed)))
                    })
                    .child(ui::round_button("audio", "audio", 44.).on_click(cx.listener(|this, _, _, cx| {
                        this.menu = if this.menu == Some(Menu::Audio) { None } else { Some(Menu::Audio) };
                        cx.notify();
                    })))
                    .child(ui::round_button("subtitles", "subtitles", 44.).on_click(cx.listener(|this, _, _, cx| {
                        this.menu = if this.menu == Some(Menu::Subtitles) { None } else { Some(Menu::Subtitles) };
                        cx.notify();
                    })))
                    .child(ui::round_button("options", "settings", 44.).on_click(cx.listener(|this, _, _, cx| {
                        this.menu = if this.menu == Some(Menu::Options) { None } else { Some(Menu::Options) };
                        cx.notify();
                    })))
                    .child(ui::round_button("fullscreen", "fullscreen", 44.).on_click(cx.listener(|_, _, w, _| w.toggle_fullscreen()))),
            );

        let bottom = div()
            .id("player-bottom")
            .occlude()
            .absolute()
            .bottom_0()
            .left_0()
            .right_0()
            .px(px(BAR_PAD))
            .pt(px(60.))
            .pb(px(22.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .bg(linear_gradient(0., linear_color_stop(gpui::Rgba { r: 0., g: 0., b: 0., a: 0.8 }, 0.), linear_color_stop(gpui::transparent_black(), 1.)))
            // The controls are over the video's surface and keep the mouse from it: a drag along the bar or the volume,
            // and the release that ends it, are theirs to follow too. (Released here, a seek used to go nowhere.)
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, window, cx| this.drag_move(event, volume_left, window, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, event: &gpui::MouseUpEvent, window, cx| this.drag_end(event, window, cx)))
            .child(bar)
            .child(buttons);

        let middle = (self.buffering || !self.loaded || self.error.is_some()).then(|| {
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .px(px(22.))
                        .py(px(14.))
                        .rounded(px(14.))
                        .bg(SCRIM)
                        .text_size(px(15.))
                        .text_color(if self.error.is_some() { DANGER } else { TEXT })
                        .child(self.error.clone().or_else(|| self.note.clone()).unwrap_or_else(|| "Loading…".into())),
                )
        });

        let title_bar = (!fullscreen).then(|| crate::ui::title_bar("player-title-bar"));
        if let Some(host) = &self.host {
            host.fit();
        }
        let hosted = self.host.is_some();
        div()
            .size_full()
            .relative()
            // With a child window, the video is under the player: the player paints nothing where it shows.
            .when(!hosted, |d| d.bg(gpui::black()))
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::toggle_pause))
            .on_action(cx.listener(Self::back10))
            .on_action(cx.listener(Self::forward10))
            .on_action(cx.listener(Self::volume_up))
            .on_action(cx.listener(Self::volume_down))
            .on_action(cx.listener(Self::mute))
            .on_action(cx.listener(Self::fullscreen))
            .on_action(cx.listener(Self::close))
            .on_action(cx.listener(Self::slower))
            .on_action(cx.listener(Self::faster))
            .on_action(cx.listener(Self::subtitles_earlier))
            .on_action(cx.listener(Self::subtitles_later))
            .children(self.video.clone())
            .when(self.video.is_none() && !hosted, |d| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(15.))
                        .text_color(TEXT2)
                        .child("Playing in mpv's window. These controls still work."),
                )
            })
            .child(surface)
            .children(title_bar)
            .children(middle)
            .when(shown, |d| d.child(top).child(bottom))
            .children(self.next_card(cx))
            .when_some(self.menu.filter(|_| shown), |d, menu| d.child(self.menu_panel(menu, cx)))
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.mpv.command(&["stop"]);
    }
}

fn language(code: &str) -> String {
    match code.to_lowercase().as_str() {
        "en" | "eng" => "English",
        "es" | "spa" | "esp" => "Spanish",
        "pt" | "por" | "pob" | "pb" => "Portuguese",
        "fr" | "fre" | "fra" => "French",
        "de" | "ger" | "deu" => "German",
        "it" | "ita" => "Italian",
        "ja" | "jpn" => "Japanese",
        "ko" | "kor" => "Korean",
        "zh" | "chi" | "zho" => "Chinese",
        "ru" | "rus" => "Russian",
        "ar" | "ara" => "Arabic",
        "nl" | "dut" | "nld" => "Dutch",
        "pl" | "pol" => "Polish",
        "tr" | "tur" => "Turkish",
        "sv" | "swe" => "Swedish",
        "hi" | "hin" => "Hindi",
        "und" | "" => "Unknown",
        other => return other.to_string(),
    }
    .to_string()
}

/// The codes a track may carry for a profile language: "es-419" is "es" and "spa".
fn language_codes(language: &str) -> Vec<String> {
    let base = language.split(['-', '_']).next().unwrap_or("").to_lowercase();
    let three = match base.as_str() {
        "es" => "spa",
        "en" => "eng",
        "pt" => "por",
        "fr" => "fre",
        "de" => "ger",
        "it" => "ita",
        "ja" => "jpn",
        _ => "",
    };
    [base.clone(), three.to_string()].into_iter().filter(|c| !c.is_empty()).collect()
}

/// How well an audio track fits the profile's languages: 0 for none of them.
fn audio_score(lang: &str, title: &str, wanted: &[String]) -> i32 {
    let lang = lang.to_lowercase();
    let title = title.to_lowercase();
    for (rank, want) in wanted.iter().enumerate() {
        let codes = language_codes(want);
        let named = match codes.first().map(String::as_str) {
            Some("es") => title.contains("spanish") || title.contains("español") || title.contains("espanol") || title.contains("latino"),
            Some("en") => title.contains("english"),
            _ => false,
        };
        if !codes.iter().any(|c| *c == lang || lang.starts_with(&format!("{c}-"))) && !named {
            continue;
        }
        let mut score = 100 - rank as i32 * 20;
        if want.to_lowercase().ends_with("419") {
            if ["latino", "latin", "lat", "419", "méxico", "mexico", "latam"].iter().any(|w| title.contains(w)) {
                score += 10;
            }
            if ["castellano", "castilian", "españa", "spain", "european", "cast"].iter().any(|w| title.contains(w)) {
                score -= 10;
            }
        }
        return score;
    }
    0
}

fn preferred(language: &str) -> u8 {
    match language {
        "English" => 0,
        "Spanish" => 1,
        _ => 2,
    }
}

#[cfg(test)]
mod tests {
    use super::audio_score;

    #[test]
    fn latin_spanish_first_then_english() {
        let wanted = vec!["es-419".to_string(), "en".to_string()];
        let latino = audio_score("spa", "Latino 5.1", &wanted);
        let castilian = audio_score("spa", "Castellano", &wanted);
        let plain_spanish = audio_score("es", "", &wanted);
        let english = audio_score("eng", "English Atmos", &wanted);
        let french = audio_score("fre", "", &wanted);
        assert!(latino > castilian, "{latino} {castilian}");
        assert!(plain_spanish > english);
        assert!(castilian > english);
        assert!(english > 0);
        assert_eq!(french, 0);
        assert!(audio_score("und", "Español Latino", &wanted) > english);
    }
}
