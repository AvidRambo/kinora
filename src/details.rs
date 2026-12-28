//! A movie or a series: its backdrop and facts, what to do with it (play or resume, watched, library), and every
//! stream the addons offer, arriving addon by addon. A series lists its seasons and episodes beside it, and an
//! episode chosen there shows its streams.

use gpui::{
    AnimationExt as _,
    AnyElement, Context, Entity, EventEmitter, FontWeight, ImageSource, ObjectFit, ScrollHandle, Window, div, img,
    linear_color_stop, linear_gradient, prelude::*, px,
};

use crate::{
    account::LibraryItem,
    addon::{Addon, MetaDetail, MetaPreview, Stream, Subtitle, Trailer, Video},
    images,
    store::{EpisodeRef, PlayedStream, Store, StoreEvent},
    theme::*,
    ui,
};

pub enum DetailsEvent {
    Back,
    Play(PlayRequest),
    /// The first torrent, and its addon: to be asked about before it plays.
    AskTorrents(Stream, Option<String>),
}

#[derive(Clone)]
pub struct PlayRequest {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub stream: Stream,
    pub subtitles: Vec<Subtitle>,
    pub start_ms: i64,
    pub art: Option<String>,
    /// A trailer: played from YouTube, and not kept as progress or in the library.
    pub trailer: bool,
    /// The episode, for a series; and the one after it, which the player offers at the end.
    pub episode: Option<EpisodeRef>,
    pub next: Option<EpisodeRef>,
    /// The addon the stream came from, so the next episode can come from the same place.
    pub addon: Option<String>,
}

/// Which stream to play by itself once the streams arrive: for the Play button (`any`), the one played last (see
/// `resume_stream`); for the next episode, the one in the same binge group (Stremio's way of saying "the same release,
/// next episode"), else the same addon's first. Either way, of the quality chosen.
#[derive(Clone)]
struct AutoPick {
    binge_group: Option<String>,
    addon: Option<String>,
    any: bool,
}

struct Group {
    addon: String,
    expanded: bool,
    streams: Vec<Stream>,
    loading: bool,
    error: Option<String>,
}

pub struct Details {
    store: Entity<Store>,
    preview: MetaPreview,
    meta: Option<MetaDetail>,
    groups: Vec<Group>,
    subtitles: Vec<Subtitle>,
    scroll: ScrollHandle,
    /// Which addon's streams are shown (None: all of them), and which quality.
    addon_filter: Option<usize>,
    quality: Option<Quality>,
    /// How many streams the list shows before "Show more".
    limit: usize,
    generation: u64,
    trailer_note: Option<String>,
    quality_menu: bool,
    /// The grid of every season, open (a series with many).
    season_menu: bool,
    /// Opened with "Start from beginning": Play starts at 0 whatever the saved progress.
    pub start_over: bool,
    /// The streams are being fetched ahead already: they are taken from the store when they arrive.
    waiting_for_prefetch: bool,
    /// A series: the season shown, and the episode chosen (its streams are shown).
    season: Option<i64>,
    episode: Option<Video>,
    autoplay: Option<AutoPick>,
    /// What was played last from here, for its next episode.
    last_request: Option<PlayRequest>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Quality {
    UHD,
    FullHD,
    HD,
    SD,
}

impl Quality {
    const ALL: [Quality; 4] = [Quality::UHD, Quality::FullHD, Quality::HD, Quality::SD];

    fn label(self) -> &'static str {
        match self {
            Quality::UHD => "4K",
            Quality::FullHD => "1080p",
            Quality::HD => "720p",
            Quality::SD => "SD",
        }
    }

    /// What an addon's own words say about a stream's resolution.
    fn of(stream: &Stream) -> Option<Quality> {
        let text = format!("{} {}", stream.name.as_deref().unwrap_or(""), stream.details()).to_lowercase();
        if text.contains("2160p") || text.contains("4k") || text.contains("uhd") {
            Some(Quality::UHD)
        } else if text.contains("1080p") || text.contains("1080i") {
            Some(Quality::FullHD)
        } else if text.contains("720p") {
            Some(Quality::HD)
        } else if text.contains("480p") || text.contains("576p") || text.contains(" sd") || text.contains("360p") {
            Some(Quality::SD)
        } else {
            None
        }
    }
}

impl EventEmitter<DetailsEvent> for Details {}

impl Details {
    pub fn new(store: Entity<Store>, preview: MetaPreview, cx: &mut Context<Self>) -> Self {
        cx.subscribe(&store, |this, _, event, cx| match event {
            StoreEvent::Changed => cx.notify(),
            // Opened before the addons were here (just after the app opened, or another profile's): what could not be
            // asked then is asked now.
            StoreEvent::AddonsChanged => {
                if this.groups.is_empty() && !this.waiting_for_prefetch {
                    this.load(cx);
                } else if this.meta.is_none() {
                    let (id, kind) = (this.preview.id.clone(), this.kind());
                    this.store.update(cx, |s, cx| s.prefetch_meta(&id, &kind, cx));
                }
            }
        })
        .detach();
        let mut this =
            Details {
                store,
                preview,
                meta: None,
                groups: Vec::new(),
                subtitles: Vec::new(),
                scroll: ScrollHandle::new(),
                addon_filter: None,
                quality: None,
                limit: PAGE,
                generation: 0,
                trailer_note: None,
                quality_menu: false,
                season_menu: false,
                start_over: false,
                waiting_for_prefetch: false,
                season: None,
                episode: None,
                autoplay: None,
                last_request: None,
            };
        this.load(cx);
        this
    }

    fn kind(&self) -> String {
        if self.preview.kind.is_empty() { "movie".into() } else { self.preview.kind.clone() }
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let addons: Vec<Addon> = self.store.read(cx).addons.clone();
        let kind = self.kind();
        let id = self.preview.id.clone();

        // Details fetched ahead (the poster was rested on) are here already; otherwise they are asked for now and
        // arrive through the store.
        self.meta = self.store.read(cx).meta(&id).cloned();
        if self.meta.is_none() {
            let (i, k) = (id.clone(), kind.clone());
            self.store.update(cx, |s, cx| s.prefetch_meta(&i, &k, cx));
        }
        self.load_streams(cx);
        if kind == "series" {
            // Subtitles come per episode, when one is chosen.
            return;
        }
        self.load_subtitles(addons, kind, id, cx);
    }

    fn load_subtitles(&mut self, addons: Vec<Addon>, kind: String, id: String, cx: &mut Context<Self>) {
        self.subtitles.clear();
        let subtitle_addons: Vec<Addon> = addons.iter().filter(|a| a.serves("subtitles", &kind, &id)).cloned().collect();
        let asked = id.clone();
        let task = cx.background_spawn(async move {
            let id = asked;
            subtitle_addons.iter().flat_map(|a| a.subtitles(&kind, &id).unwrap_or_default()).collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let subtitles = task.await;
            let _ = this.update(cx, |this, _| {
                if this.stream_id() == id {
                    this.subtitles = subtitles;
                }
            });
        })
        .detach();
    }

    /// What streams are asked for: the movie, or the chosen episode's video ("tt0903747:2:6").
    fn stream_id(&self) -> String {
        match &self.episode {
            Some(video) => video.id.clone(),
            None => self.preview.id.clone(),
        }
    }

    /// The series' episodes in order, specials (season 0) last.
    fn episodes(&self) -> Vec<Video> {
        let mut videos: Vec<Video> = self.meta.as_ref().map(|m| m.videos.clone()).unwrap_or_default();
        videos.sort_by_key(|v| (v.season == 0, v.season, v.episode));
        videos.dedup_by_key(|v| (v.season, v.episode));
        videos
    }

    fn seasons(&self) -> Vec<i64> {
        let mut seasons: Vec<i64> = self.episodes().iter().map(|v| v.season).collect();
        seasons.dedup();
        seasons
    }

    /// Out already, or with no date (an addon that gives none is trusted to list only what is out).
    fn aired(video: &Video) -> bool {
        let zone = jiff::tz::TimeZone::system();
        video.released.as_deref().and_then(|r| crate::calendar::when(r, &zone)).is_none_or(|w| w.ms <= crate::account::now_ms())
    }

    /// The episode after this one, when it is out.
    fn after(&self, video: &Video) -> Option<Video> {
        let episodes = self.episodes();
        let at = episodes.iter().position(|v| v.season == video.season && v.episode == video.episode)?;
        episodes.get(at + 1).filter(|v| (v.season != 0 || video.season == 0) && Self::aired(v)).cloned()
    }

    /// Where to pick the series up: the episode in progress, else the one after the last watched, else the first.
    fn next_up(&self, cx: &gpui::App) -> Option<(Video, i64)> {
        let episodes = self.episodes();
        let store = self.store.read(cx);
        let id = &self.preview.id;
        if let Some((season, episode, finished)) = store.last_episode(id)
            && let Some(video) = episodes.iter().find(|v| v.season == season && v.episode == episode)
        {
            if !finished {
                let at = store.episode_progress(id, season, episode).map(|p| p.position).unwrap_or(0);
                return Some((video.clone(), at));
            }
            if let Some(next) = self.after(video) {
                return Some((next, 0));
            }
        }
        episodes.iter().find(|v| v.season != 0 && Self::aired(v)).or(episodes.first()).cloned().map(|v| (v, 0))
    }

    fn episode_ref(video: &Video) -> EpisodeRef {
        EpisodeRef { season: video.season, episode: video.episode, video_id: video.id.clone(), title: video.title.clone() }
    }

    /// An episode chosen: its streams and subtitles are asked for.
    fn choose_episode(&mut self, video: Video, cx: &mut Context<Self>) {
        self.season = Some(video.season);
        let changed = self.episode.as_ref().is_none_or(|v| v.id != video.id);
        self.episode = Some(video.clone());
        self.addon_filter = None;
        self.limit = PAGE;
        if changed {
            self.load_streams_now(false, cx);
            let addons = self.store.read(cx).addons.clone();
            self.load_subtitles(addons, "series".into(), video.id.clone(), cx);
        }
        cx.notify();
    }

    fn back_to_episodes(&mut self, cx: &mut Context<Self>) {
        self.episode = None;
        self.autoplay = None;
        self.generation += 1;
        self.groups.clear();
        cx.notify();
    }

    /// From the player: the episode after the one that played, from the same release when its addon has it.
    pub fn play_next(&mut self, cx: &mut Context<Self>) {
        let Some(last) = self.last_request.clone() else { return };
        let Some(next) = last.next.clone() else { return };
        let Some(video) = self.episodes().into_iter().find(|v| v.season == next.season && v.episode == next.episode) else { return };
        self.start_over = false;
        self.autoplay = Some(AutoPick { binge_group: last.stream.hints.binge_group.clone(), addon: last.addon.clone(), any: false });
        self.choose_episode(video, cx);
        self.try_autoplay(cx);
    }

    /// Plays the stream an AutoPick asks for, once it is there.
    fn try_autoplay(&mut self, cx: &mut Context<Self>) {
        let Some(pick) = self.autoplay.clone() else { return };
        let done = !self.waiting_for_prefetch && self.groups.iter().all(|g| !g.loading);
        let found = if pick.any {
            // The stream played last is waited for until its addon answers; without one, whatever comes first.
            let remembered = self.remembered(cx);
            let waiting = remembered.is_some_and(|r| self.waiting_for_prefetch || self.groups.iter().any(|g| g.addon == r.addon && g.loading));
            if waiting { None } else { self.resume_stream(cx) }
        } else {
            let binge = pick.binge_group.as_ref().and_then(|b| self.find_stream(|s, _| s.hints.binge_group.as_ref() == Some(b)));
            match binge {
                Some(found) => Some(found),
                None if done => {
                    let same = pick.addon.as_ref().and_then(|a| self.find_stream(|_, addon| addon == a));
                    same.or_else(|| self.first_stream())
                }
                None => None,
            }
        };
        if let Some((stream, addon)) = found {
            self.autoplay = None;
            self.play(stream, Some(addon), cx);
        } else if done {
            // Nothing to play: the list stays, to choose from.
            self.autoplay = None;
        }
    }

    /// Every addon's streams, asked again (the refresh button asks here too).
    fn load_streams(&mut self, cx: &mut Context<Self>) {
        self.load_streams_now(false, cx);
    }

    /// The streams: kept ones when fresh, a fetch ahead's when one is under way, otherwise every addon at once,
    /// each shown as it answers. `again` (the refresh button) always asks the addons.
    fn load_streams_now(&mut self, again: bool, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        self.groups.clear();
        self.waiting_for_prefetch = false;
        if self.kind() == "series" && self.episode.is_none() {
            cx.notify();
            return;
        }
        let id = self.stream_id();
        if !again {
            if let Some(groups) = self.store.read(cx).fresh_streams(&id).cloned() {
                self.adopt(groups);
                self.try_autoplay(cx);
                cx.notify();
                return;
            }
            if self.store.read(cx).prefetching_streams(&id) {
                self.waiting_for_prefetch = true;
                cx.notify();
                return;
            }
        }
        let addons: Vec<Addon> = self.store.read(cx).addons.clone();
        let kind = self.kind();
        for addon in addons.iter().filter(|a| a.serves("stream", &kind, &id)) {
            let index = self.groups.len();
            self.groups.push(Group { addon: addon.manifest.name.clone(), expanded: false, streams: Vec::new(), loading: true, error: None });
            let (addon, k, i) = (addon.clone(), kind.clone(), id.clone());
            let task = cx.background_spawn(async move { addon.streams(&k, &i) });
            cx.spawn(async move |this, cx| {
                let result = task.await;
                let _ = this.update(cx, |this, cx| {
                    if this.generation != generation {
                        return;
                    }
                    let group = &mut this.groups[index];
                    group.loading = false;
                    match result {
                        Ok(streams) => group.streams = streams.into_iter().filter(Stream::is_playable).collect(),
                        Err(error) => group.error = Some(format!("{error:#}")),
                    }
                    if this.groups.iter().all(|g| !g.loading) {
                        let kept: Vec<crate::store::StreamGroup> = this
                            .groups
                            .iter()
                            .map(|g| crate::store::StreamGroup { addon: g.addon.clone(), streams: g.streams.clone(), error: g.error.clone() })
                            .collect();
                        let id = this.stream_id();
                        this.store.update(cx, |s, _| s.keep_streams(&id, kept));
                    }
                    this.try_autoplay(cx);
                    cx.notify();
                });
            })
            .detach();
        }
        cx.notify();
    }

    fn adopt(&mut self, groups: Vec<crate::store::StreamGroup>) {
        self.groups = groups
            .into_iter()
            .map(|g| Group { addon: g.addon, expanded: false, streams: g.streams, loading: false, error: g.error })
            .collect();
        self.waiting_for_prefetch = false;
    }

    fn filter_addon(&mut self, addon: Option<usize>, cx: &mut Context<Self>) {
        self.addon_filter = addon;
        self.limit = PAGE;
        cx.notify();
    }

    fn filter_quality(&mut self, quality: Option<Quality>, cx: &mut Context<Self>) {
        self.quality = quality;
        self.limit = PAGE;
        cx.notify();
    }

    fn filter_chips(&self, cx: &mut Context<Self>) -> AnyElement {
        let chip = |id: (&'static str, usize), label: String, on: bool| {
            div()
                .id(id)
                .h(px(32.))
                .px(px(12.))
                .flex()
                .items_center()
                .gap(px(6.))
                .rounded(px(10.))
                .cursor_pointer()
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .when(on, |d| d.bg(ACCENT).text_color(ON_ACCENT))
                .when(!on, |d| d.bg(CHIP).text_color(TEXT).hover(|s| s.bg(CHIP_HOVER)))
                .child(label)
        };
        let count = |group: &Group| group.streams.iter().filter(|s| self.quality.is_none_or(|q| Quality::of(s) == Some(q))).count();
        let total: usize = self.groups.iter().map(count).sum();
        let mut addons: Vec<AnyElement> = vec![
            div()
                .id("refresh-streams")
                .size(px(32.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(14.))
                .bg(CHIP)
                .hover(|s| s.bg(CHIP_HOVER))
                .cursor_pointer()
                .child(ui::icon("forward", 17., TEXT))
                .on_click(cx.listener(|this, _, _, cx| this.load_streams_now(true, cx)))
                .into_any_element(),
            chip(("addon-filter", 0), format!("All  {total}"), self.addon_filter.is_none())
                .on_click(cx.listener(|this, _, _, cx| this.filter_addon(None, cx)))
                .into_any_element(),
        ];
        for (i, group) in self.groups.iter().enumerate() {
            if !group.loading && group.streams.is_empty() {
                continue;
            }
            let label = if group.loading { format!("{}  …", group.addon) } else { format!("{}  {}", group.addon, count(group)) };
            addons.push(
                chip(("addon-filter", i + 1), label, self.addon_filter == Some(i))
                    .on_click(cx.listener(move |this, _, _, cx| this.filter_addon(Some(i), cx)))
                    .into_any_element(),
            );
        }
        let present: Vec<Quality> = Quality::ALL
            .into_iter()
            .filter(|q| self.groups.iter().any(|g| g.streams.iter().any(|s| Quality::of(s) == Some(*q))))
            .collect();
        // Quality is a dropdown: rarely changed, so it takes one chip, not a row.
        if present.len() > 1 || self.quality.is_some() {
            let label = self.quality.map(|q| q.label().to_string()).unwrap_or_else(|| "Any quality".into());
            let open = self.quality_menu;
            let mut choices: Vec<gpui::SharedString> = vec!["Any quality".into()];
            choices.extend(present.iter().map(|q| gpui::SharedString::from(q.label())));
            let chosen = match self.quality {
                None => Some(0),
                Some(q) => present.iter().position(|p| *p == q).map(|i| i + 1),
            };
            let entity = cx.entity().downgrade();
            let close_entity = entity.clone();
            let dropdown = div()
                .relative()
                .child(
                    div()
                        .id("quality-filter")
                        .h(px(32.))
                        .pl(px(12.))
                        .pr(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .rounded(px(10.))
                        .cursor_pointer()
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .when(self.quality.is_some(), |d| d.bg(ACCENT).text_color(ON_ACCENT))
                        .when(self.quality.is_none(), |d| d.bg(CHIP).text_color(TEXT).hover(|s| s.bg(CHIP_HOVER)))
                        .child(label)
                        .child(ui::icon("down", 14., if self.quality.is_some() { ON_ACCENT } else { TEXT2 }))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.quality_menu = !this.quality_menu;
                            cx.notify();
                        })),
                )
                .when(open, |d| {
                    d.child(ui::menu(
                        "quality-menu",
                        choices,
                        chosen,
                        move |i, _, cx| {
                            if let Some(e) = entity.upgrade() {
                                let quality = if i == 0 { None } else { present.get(i - 1).copied() };
                                e.update(cx, |this, cx| {
                                    this.quality_menu = false;
                                    this.filter_quality(quality, cx);
                                });
                            }
                        },
                        move |_, cx| {
                            if let Some(e) = close_entity.upgrade() {
                                e.update(cx, |this, cx| {
                                    this.quality_menu = false;
                                    cx.notify();
                                });
                            }
                        },
                    ))
                });
            addons.insert(1, dropdown.into_any_element());
        }
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(div().flex().flex_wrap().gap(px(6.)).children(addons))
            .into_any_element()
    }

    pub fn title(&self) -> String {
        self.meta.as_ref().map(|m| m.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| self.preview.name.clone())
    }

    /// The title as For tonight keeps it: what the page showed of it, with its details' artwork when they are here.
    pub fn pick_preview(&self) -> MetaPreview {
        let meta = self.meta.as_ref();
        MetaPreview {
            id: self.preview.id.clone(),
            kind: self.kind(),
            name: self.title(),
            poster: meta.and_then(|m| m.poster.clone()).or_else(|| self.preview.poster.clone()),
            background: meta.and_then(|m| m.background.clone()).or_else(|| self.preview.background.clone()),
            release_info: meta.and_then(|m| m.release_info.clone()).or_else(|| self.preview.release_info.clone()),
            year: self.preview.year.clone(),
            imdb_rating: meta.and_then(|m| m.imdb_rating.clone()).or_else(|| self.preview.imdb_rating.clone()),
        }
    }

    fn library_item(&self) -> LibraryItem {
        let meta = self.meta.as_ref();
        LibraryItem {
            content_id: self.preview.id.clone(),
            content_type: self.kind(),
            name: Some(self.title()),
            poster: meta.and_then(|m| m.poster.clone()).or_else(|| self.preview.poster.clone()),
            poster_shape: Some("POSTER".into()),
            background: meta.and_then(|m| m.background.clone()).or_else(|| self.preview.background.clone()),
            logo: meta.and_then(|m| m.logo.clone()),
            description: meta.and_then(|m| m.description.clone()),
            release_info: meta.and_then(|m| m.release_info.clone()).or_else(|| self.preview.year()),
            imdb_rating: meta.and_then(|m| m.imdb_rating.as_ref()).and_then(|r| r.parse().ok()),
            genres: meta.map(|m| m.genres.clone()),
            addon_base_url: None,
            added_at: Some(crate::account::now_ms()),
        }
    }

    pub fn play(&mut self, stream: Stream, addon: Option<String>, cx: &mut Context<Self>) {
        if stream.is_torrent() && !crate::torrent::allowed() {
            cx.emit(DetailsEvent::AskTorrents(stream, addon));
            return;
        }
        let episode = self.episode.clone();
        let start_ms = if self.start_over {
            0
        } else {
            let store = self.store.read(cx);
            match &episode {
                Some(v) => store.episode_progress(&self.preview.id, v.season, v.episode).filter(|p| p.fraction() < 0.9).map(|p| p.position).unwrap_or(0),
                None => store.progress_of(&self.preview.id).map(|p| p.position).unwrap_or(0),
            }
        };
        // Starting playback keeps it in the library, as Nuvio does, so Continue Watching has its artwork.
        if !self.store.read(cx).in_library(&self.preview.id) {
            let item = self.library_item();
            self.store.update(cx, |store, cx| store.toggle_library(item, cx));
        }
        // Remembered for Resume: under the episode, and under the series for its episodes not played yet.
        if let Some(addon) = &addon {
            let mut ids = vec![self.stream_id()];
            if episode.is_some() {
                ids.push(self.preview.id.clone());
            }
            let played = PlayedStream::of(&stream, addon);
            self.store.update(cx, |s, _| s.note_played(&ids, played));
        }
        let title = match &episode {
            Some(v) => match &v.title {
                Some(t) => format!("{} · S{} E{} · {}", self.title(), v.season, v.episode, t),
                None => format!("{} · S{} E{}", self.title(), v.season, v.episode),
            },
            None => self.title(),
        };
        let request = PlayRequest {
            id: self.preview.id.clone(),
            kind: self.kind(),
            title,
            stream,
            subtitles: self.subtitles.clone(),
            start_ms,
            art: self.meta.as_ref().and_then(|m| m.background.clone()),
            trailer: false,
            next: episode.as_ref().and_then(|v| self.after(v)).map(|v| Self::episode_ref(&v)),
            episode: episode.as_ref().map(Self::episode_ref),
            addon,
        };
        self.start_over = false;
        self.last_request = Some(request.clone());
        cx.emit(DetailsEvent::Play(request));
    }

    fn play_trailer(&mut self, trailer: Trailer, cx: &mut Context<Self>) {
        if crate::ytdlp::ready().is_none() {
            // The first trailer fetches yt-dlp, then plays.
            self.trailer_note = Some("Getting the trailer player ready…".into());
            cx.notify();
            let task = cx.background_spawn(async move { crate::ytdlp::ensure() });
            cx.spawn(async move |this, cx| {
                let result = task.await;
                let _ = this.update(cx, |this, cx| match result {
                    Ok(_) => {
                        this.trailer_note = None;
                        this.play_trailer(trailer, cx);
                    }
                    Err(error) => {
                        this.trailer_note = Some(format!("Trailers need yt-dlp, which did not download: {error:#}"));
                        cx.notify();
                    }
                });
            })
            .detach();
            return;
        }
        let title = if trailer.title.is_empty() { format!("{} · Trailer", self.title()) } else { format!("{} · {}", self.title(), trailer.title) };
        cx.emit(DetailsEvent::Play(PlayRequest {
            id: self.preview.id.clone(),
            kind: self.kind(),
            title,
            stream: Stream { url: Some(trailer.url()), ..Default::default() },
            subtitles: Vec::new(),
            start_ms: 0,
            art: None,
            trailer: true,
            episode: None,
            next: None,
            addon: None,
        }));
    }

    fn trailers(&self) -> Vec<Trailer> {
        let mut seen = std::collections::HashSet::new();
        self.meta
            .as_ref()
            .map(|m| m.trailer_streams.iter().filter(|t| !t.yt_id.is_empty() && seen.insert(t.yt_id.clone())).cloned().collect())
            .unwrap_or_default()
    }

    fn trailer_row(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let trailers = self.trailers();
        if trailers.is_empty() {
            return None;
        }
        let pixels = (300. * window.scale_factor()) as u32;
        let cards: Vec<AnyElement> = trailers
            .into_iter()
            .enumerate()
            .map(|(i, trailer)| {
                let thumb = images::get(&trailer.thumbnail(), pixels, cx);
                let title = if trailer.title.is_empty() { "Trailer".to_string() } else { trailer.title.clone() };
                div()
                    .id(("trailer", i))
                    .flex_none()
                    .w(px(300.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.play_trailer(trailer.clone(), cx)))
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .h(px(169.))
                            .rounded(px(14.))
                            .overflow_hidden()
                            .bg(PLACEHOLDER_TILE)
                            .border_2()
                            .border_color(gpui::transparent_black())
                            .hover(|s| s.border_color(ACCENT))
                            .when_some(thumb, |d, image| d.child(img(ImageSource::Render(image)).size_full().rounded(px(14.)).object_fit(ObjectFit::Cover)))
                            .child(
                                div().absolute().inset_0().flex().items_center().justify_center().child(
                                    div().size(px(52.)).rounded_full().bg(SCRIM).flex().items_center().justify_center().child(ui::icon("play", 22., TEXT)),
                                ),
                            ),
                    )
                    .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).text_color(TEXT).truncate().child(title))
                    .into_any_element()
            })
            .collect();
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(14.))
                .child(div().pt(px(18.)).text_size(px(24.)).font_weight(FontWeight::SEMIBOLD).text_color(TEXT).child("Trailers"))
                .child(div().id("trailer-row").w_full().min_w_0().flex().gap(px(18.)).overflow_x_scroll().children(cards))
                .into_any_element(),
        )
    }

    /// Whether a stream is of the quality chosen (any, when none is).
    fn wanted(&self, stream: &Stream) -> bool {
        self.quality.is_none_or(|q| Quality::of(stream) == Some(q))
    }

    /// The first stream, in the list's order, of the quality chosen that `matches` (the stream and its addon).
    fn find_stream(&self, matches: impl Fn(&Stream, &str) -> bool) -> Option<(Stream, String)> {
        self.groups
            .iter()
            .find_map(|g| g.streams.iter().find(|s| self.wanted(s) && matches(s, &g.addon)).map(|s| (s.clone(), g.addon.clone())))
    }

    /// The stream this movie or episode was played from last; for an episode not played yet, the series' latest.
    fn remembered(&self, cx: &gpui::App) -> Option<PlayedStream> {
        let played = &self.store.read(cx).played;
        played.get(&self.stream_id()).or_else(|| self.episode.as_ref().and_then(|_| played.get(&self.preview.id))).cloned()
    }

    /// What Play and Resume play: the stream played last, else one of its release (binge group), else its addon's
    /// first, else the first; always of the quality chosen.
    /// `first_stream` is that last one: a link before any torrent, so a torrent waits until every addon has answered.
    fn resume_stream(&self, cx: &gpui::App) -> Option<(Stream, String)> {
        if let Some(r) = self.remembered(cx) {
            let found = self
                .find_stream(|s, a| r.is(s, a))
                .or_else(|| r.binge_group.as_ref().and_then(|b| self.find_stream(|s, _| s.hints.binge_group.as_ref() == Some(b))))
                .or_else(|| self.find_stream(|_, a| a == r.addon));
            if found.is_some() {
                return found;
            }
        }
        self.first_stream()
    }

    fn first_stream(&self) -> Option<(Stream, String)> {
        let answered = !self.waiting_for_prefetch && self.groups.iter().all(|g| !g.loading);
        self.find_stream(|s, _| !s.is_torrent()).or_else(|| answered.then(|| self.find_stream(|_, _| true)).flatten())
    }

    /// A stream as the addon describes it: its name lines in bold (addon, quality), then its details.
    fn stream_row(&self, group: usize, index: usize, stream: &Stream, cx: &mut Context<Self>) -> AnyElement {
        let name = stream.name.clone().unwrap_or_default();
        let details = stream.details();
        let torrent = stream.is_torrent();
        let stream = stream.clone();
        let addon = self.groups.get(group).map(|g| g.addon.clone());
        div()
            .id(("stream", group * 100_000 + index))
            .flex()
            .flex_col()
            .gap(px(2.))
            .px(px(14.))
            .py(px(11.))
            .rounded(px(12.))
            .bg(CHIP)
            .hover(|s| s.bg(CHIP_HOVER))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| this.play(stream.clone(), addon.clone(), cx)))
            .children(name.lines().filter(|l| !l.trim().is_empty()).map(|line| {
                div().text_size(px(14.)).line_height(px(19.)).font_weight(FontWeight::BOLD).text_color(TEXT).child(line.trim().to_string())
            }))
            .children(details.lines().filter(|l| !l.trim().is_empty()).map(|line| {
                div().text_size(px(12.5)).line_height(px(18.)).text_color(TEXT2).child(line.trim().to_string())
            }))
            .when(torrent, |d| d.child(div().text_size(px(12.5)).line_height(px(18.)).text_color(TEXT3).child("Torrent · from people sharing it")))
            .with_animation(("stream-in", group * 100_000 + index), fade(200), |e, d| e.opacity(d))
            .into_any_element()
    }
}

impl Render for Details {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.meta.is_none() {
            self.meta = self.store.read(cx).meta(&self.preview.id).cloned();
        }
        if self.waiting_for_prefetch
            && let Some(groups) = self.store.read(cx).fresh_streams(&self.stream_id()).cloned()
        {
            self.adopt(groups);
            cx.defer_in(window, |this, _, cx| this.try_autoplay(cx));
        }
        // A series opens on the season to pick up from.
        if self.season.is_none() && self.meta.is_some() {
            self.season = self.next_up(cx).map(|(v, _)| v.season).or_else(|| self.seasons().first().copied());
        }
        let width = f32::from(window.viewport_size().width);
        let scale = window.scale_factor();
        let meta = self.meta.clone();
        let backdrop_url = meta.as_ref().and_then(|m| m.background.clone()).or_else(|| self.preview.background.clone());
        let backdrop_key = backdrop_url.clone().unwrap_or_default();
        let backdrop = backdrop_url.and_then(|u| images::get(&u, crate::store::BACKDROP_WIDTH, cx));
        let logo_url = meta.as_ref().and_then(|m| m.logo.clone());
        let logo = logo_url.clone().and_then(|u| images::get(&u, crate::store::LOGO_WIDTH, cx));
        let _ = scale;
        let id = self.preview.id.clone();
        if let Some(m) = &meta {
            let rating = m.imdb_rating.clone();
            self.store.update(cx, |s, _| s.note_rating(&m.id, rating.as_deref()));
        }
        let (watched, progress, in_library, rating, picked) = {
            let s = self.store.read(cx);
            (s.is_watched(&id), s.progress_of(&id).cloned(), s.in_library(&id), s.rating(&id), s.in_tonight(&id))
        };

        let mut facts: Vec<String> = Vec::new();
        if let Some(year) = meta.as_ref().and_then(|m| m.release_info.clone()).or_else(|| self.preview.year()) {
            facts.push(year);
        }
        if let Some(runtime) = meta.as_ref().and_then(|m| m.runtime.clone()) {
            facts.push(runtime);
        }
        if let Some(m) = &meta
            && !m.genres.is_empty()
        {
            facts.push(m.genres.iter().take(3).cloned().collect::<Vec<_>>().join(", "));
        }

        let next_up = if kind_is_series(&self.preview.kind) { self.next_up(cx) } else { None };
        let play_label = match (&next_up, &progress) {
            (Some((v, _)), _) if self.start_over => format!("Play S{} E{} from the beginning", v.season, v.episode),
            (Some((v, at)), _) if *at > 0 => format!("Resume S{} E{} · {}", v.season, v.episode, clock(at / 1000)),
            (Some((v, _)), _) => format!("Play S{} E{}", v.season, v.episode),
            _ if self.start_over => "Play from the beginning".to_string(),
            (None, Some(p)) if p.position > 0 => format!("Resume from {}", clock(p.position / 1000)),
            _ => "Play".into(),
        };
        let first = self.resume_stream(cx);
        let title = self.title();
        let kind = self.kind();
        let filters = self.filter_chips(cx);
        let trailer_row = self.trailer_row(window, cx);
        let first_trailer = self.trailers().into_iter().next();
        let quality = self.quality;
        let wanted = |s: &Stream| quality.is_none_or(|q| Quality::of(s) == Some(q));

        let mut streams: Vec<AnyElement> = Vec::new();
        match self.addon_filter {
            Some(gi) if gi < self.groups.len() => {
                let group = &self.groups[gi];
                let matching: Vec<(usize, &Stream)> = group.streams.iter().enumerate().filter(|(_, s)| wanted(s)).collect();
                let more = matching.len().saturating_sub(self.limit);
                for (si, s) in matching.into_iter().take(self.limit) {
                    streams.push(self.stream_row(gi, si, s, cx));
                }
                if more > 0 {
                    streams.push(
                        ui::button("more-streams", format!("Show {} more", more.min(PAGE)), false)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.limit += PAGE;
                                cx.notify();
                            }))
                            .into_any_element(),
                    );
                }
            }
            _ => {
                for (gi, group) in self.groups.iter().enumerate() {
                    let matching: Vec<(usize, &Stream)> = group.streams.iter().enumerate().filter(|(_, s)| wanted(s)).collect();
                    if matching.is_empty() {
                        continue;
                    }
                    streams.push(
                        div().pt(px(10.)).text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(TEXT3).child(group.addon.to_uppercase()).into_any_element(),
                    );
                    let count = matching.len();
                    for (si, s) in matching.into_iter().take(SHOWN) {
                        streams.push(self.stream_row(gi, si, s, cx));
                    }
                    if count > SHOWN {
                        streams.push(
                            ui::button(("all-of", gi), format!("All {count} from {}", group.addon), false)
                                .on_click(cx.listener(move |this, _, _, cx| this.filter_addon(Some(gi), cx)))
                                .into_any_element(),
                        );
                    }
                }
            }
        }
        // The addons themselves still on their way (just after the app opened, or another profile's): the streams are
        // asked for when they come, so this is loading, not "nothing".
        let addons_loading = self.store.read(cx).addons.is_empty();
        let no_streams = !addons_loading && !self.waiting_for_prefetch && self.groups.iter().all(|g| !g.loading && g.streams.is_empty());
        // Nothing to show yet: placeholder cards, breathing, where the streams will be.
        let loading_streams = addons_loading
            || self.waiting_for_prefetch
            || (!self.groups.is_empty() && self.groups.iter().all(|g| g.streams.is_empty()) && self.groups.iter().any(|g| g.loading));
        let hero_top = (f32::from(window.viewport_size().height) * 0.24).max(48.);
        let errors: Vec<String> = self.groups.iter().filter_map(|g| g.error.as_ref().map(|e| format!("{}: {e}", g.addon))).collect();
        let series = kind == "series";
        let streams_shown = !series || self.episode.is_some();

        // The movie, over its backdrop.
        let info = div()
            .id("details-info")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(
                div()
                    .min_h(px(f32::from(window.viewport_size().height)))
                    .px(px(44.))
                    // Below the window's buttons, which sit over this corner now that the page goes to the top.
                    .pt(px(52.))
                    .pb(px(40.))
                    .flex()
                    .flex_col()
                    // Back is in the window's top strip (src/shell.rs), where it stays while the page scrolls; its
                    // height is kept here so the title block starts where it did.
                    .child(div().h(px(44.)))
                    // The title block starts at the same place whatever arrives later, so nothing jumps: what comes
                    // late (the description, the trailers) appears below it.
                    .child(div().h(px(hero_top)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(14.))
                            .child(
                                // The logo's place is kept from the start: the title stands in it until the logo comes,
                                // which then fades in.
                                div().h(px(150.)).flex().items_end().child(match logo {
                                    Some(logo) => img(ImageSource::Render(logo))
                                        .max_w(px(420.))
                                        .max_h(px(150.))
                                        .object_fit(ObjectFit::Contain)
                                        .with_animation(("logo", key_of(logo_url.as_deref().unwrap_or(""))), fade(260), |e, d| e.opacity(d))
                                        .into_any_element(),
                                    None => div().text_size(px(46.)).line_height(px(52.)).font_weight(FontWeight::BOLD).text_color(TEXT).child(title.clone()).into_any_element(),
                                }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(12.))
                                    .when_some(rating.clone(), |d, r| d.child(ui::imdb_badge(&r, 1.15)))
                                    .child(div().text_size(px(15.)).text_color(TEXT2).child(facts.join("  ·  "))),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap(px(10.))
                                    .when(!series, |d| {
                                        d.child(
                                            ui::button("play", play_label.clone(), true).when(first.is_none(), |b| b.opacity(0.5)).on_click(cx.listener(
                                                move |this, _, _, cx| {
                                                    this.autoplay = Some(AutoPick { binge_group: None, addon: None, any: true });
                                                    this.try_autoplay(cx);
                                                },
                                            )),
                                        )
                                    })
                                    .when_some(next_up.clone().filter(|_| series), |d, (video, _)| {
                                        d.child(ui::button("play", play_label.clone(), true).on_click(cx.listener(move |this, _, _, cx| {
                                            this.autoplay = Some(AutoPick { binge_group: None, addon: None, any: true });
                                            this.choose_episode(video.clone(), cx);
                                            this.try_autoplay(cx);
                                        })))
                                    })
                                    .when_some(first_trailer, |d, trailer| {
                                        d.child(
                                            ui::icon_button("trailer", "trailer", false, "Play the trailer")
                                                .on_click(cx.listener(move |this, _, _, cx| this.play_trailer(trailer.clone(), cx))),
                                        )
                                    })
                                    .child(
                                        ui::icon_button("watched", "watched", watched, if watched { "Watched · click to unmark" } else { "Mark as watched" })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let (id, kind, title) = (this.preview.id.clone(), kind.clone(), title.clone());
                                                this.store.update(cx, |s, cx| s.toggle_watched(&id, &kind, &title, cx));
                                            })),
                                    )
                                    .child(
                                        ui::icon_button("tonight", "moon", picked, if picked { "Picked for tonight · click to remove" } else { "Pick for tonight · T" })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                let preview = this.pick_preview();
                                                this.store.update(cx, |s, cx| s.toggle_tonight(&preview, cx));
                                            })),
                                    )
                                    .child(
                                        ui::icon_button("library", "library", in_library, if in_library { "In your library · click to remove" } else { "Add to library" })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                let item = this.library_item();
                                                this.store.update(cx, |s, cx| s.toggle_library(item, cx));
                                            })),
                                    ),
                            )
                            .when_some(meta.as_ref().and_then(|m| m.description.as_deref()).and_then(crate::tonight::story), |d, text| {
                                d.child(div().max_w(px(680.)).text_size(px(16.)).line_height(px(25.)).text_color(TEXT2).child(text))
                            })
                            .when_some(meta.as_ref().filter(|m| !m.cast.is_empty() || !m.director.is_empty()), |d, m| {
                                let mut credit = Vec::new();
                                if !m.director.is_empty() {
                                    credit.push(format!("Director: {}", m.director.join(", ")));
                                }
                                if !m.cast.is_empty() {
                                    credit.push(format!("Cast: {}", m.cast.iter().take(6).cloned().collect::<Vec<_>>().join(", ")));
                                }
                                d.child(div().max_w(px(680.)).text_size(px(14.)).text_color(TEXT3).child(credit.join("   ")))
                            })
                            .when_some(self.trailer_note.clone(), |d, note| d.child(div().text_size(px(14.)).text_color(TEXT2).child(note)))
                            .children(trailer_row),
                    ),
            );

        // The streams, beside it: they scroll on their own.
        let panel = div()
            .w(px(if width > 1500. { 460. } else { 400. }))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(gpui::Rgba { r: 0.06, g: 0.06, b: 0.07, a: 0.92 })
            .border_l_1()
            .border_color(LINE)
            .child(
                div()
                    .px(px(20.))
                    .pt(px(58.))
                    .pb(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .map(|d| match (series, self.episode.clone()) {
                        (true, None) => d.child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).text_color(TEXT).child("Episodes")).child(self.season_chips(cx)),
                        (true, Some(video)) => d.child(self.episode_header(&video, cx)).child(filters),
                        _ => d.child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).text_color(TEXT).child("Streams")).child(filters),
                    }),
            )
            .child(
                div()
                    .id("streams-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(20.))
                    .pb(px(24.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .when(series && self.episode.is_none(), |d| d.children(self.episode_rows(window, cx)))
                    .when(no_streams && streams_shown, |d| {
                        d.child(div().text_size(px(14.)).text_color(TEXT3).child(if errors.is_empty() {
                            "No addon has a stream for this.".to_string()
                        } else {
                            errors.join("\n")
                        }))
                    })
                    .when(streams_shown && loading_streams, |d| d.children((0..5).map(skeleton_card)))
                    .when(streams_shown, |d| d.children(streams)),
            );

        div()
            .size_full()
            .relative()
            .bg(BG)
            .when_some(backdrop, |d, image| {
                d.child(
                    img(ImageSource::Render(image))
                        .absolute()
                        .size_full()
                        .object_fit(ObjectFit::Cover)
                        .with_animation(("backdrop", key_of(&backdrop_key)), fade(320), |e, d| e.opacity(d)),
                )
            })
            .child(div().absolute().size_full().bg(linear_gradient(
                90.,
                linear_color_stop(gpui::Rgba { r: 0., g: 0., b: 0., a: 0.92 }, 0.),
                linear_color_stop(gpui::Rgba { r: 0., g: 0., b: 0., a: 0.25 }, 1.),
            )))
            .child(div().absolute().size_full().bg(linear_gradient(
                0.,
                linear_color_stop(gpui::Rgba { r: 0., g: 0., b: 0., a: 0.85 }, 0.),
                linear_color_stop(gpui::Rgba { r: 0., g: 0., b: 0., a: 0. }, 0.55),
            )))
            .child(div().relative().size_full().flex().child(info).child(panel))
    }
}

/// Up to this many seasons show as a row of chips; more get one chip and a grid.
const SEASON_CHIPS_MAX: usize = 8;

fn season_label(season: i64) -> String {
    if season == 0 { "Specials".to_string() } else { format!("Season {season}") }
}

fn kind_is_series(kind: &str) -> bool {
    kind == "series"
}

impl Details {
    fn season_chips(&self, cx: &mut Context<Self>) -> AnyElement {
        let seasons = self.seasons();
        if seasons.len() > SEASON_CHIPS_MAX {
            return self.season_picker(seasons, cx);
        }
        let chosen = self.season;
        let chips = seasons.into_iter().map(|season| {
            let on = chosen == Some(season);
            div()
                .id(("season", season as u64))
                .h(px(32.))
                .px(px(12.))
                .flex()
                .items_center()
                .rounded(px(10.))
                .cursor_pointer()
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .when(on, |d| d.bg(ACCENT).text_color(ON_ACCENT))
                .when(!on, |d| d.bg(CHIP).text_color(TEXT).hover(|s| s.bg(CHIP_HOVER)))
                .on_click(cx.listener(move |this, _, _, cx| this.choose_season(season, cx)))
                .child(season_label(season))
        });
        div().flex().flex_wrap().gap(px(6.)).children(chips.collect::<Vec<_>>()).into_any_element()
    }

    fn choose_season(&mut self, season: i64, cx: &mut Context<Self>) {
        self.season = Some(season);
        self.season_menu = false;
        cx.notify();
    }

    /// Closes the grid of seasons when it is open (Escape). True when it was.
    pub fn close_menu(&mut self, cx: &mut Context<Self>) -> bool {
        let open = std::mem::take(&mut self.season_menu);
        if open {
            cx.notify();
        }
        open
    }

    /// A series with many seasons: the season shown in one chip, the ones before and after a click away on either
    /// side, and every season in a grid under the chip (seasons watched to the end dimmed, with a check).
    fn season_picker(&self, seasons: Vec<i64>, cx: &mut Context<Self>) -> AnyElement {
        let chosen = self.season.or_else(|| seasons.first().copied());
        let at = chosen.and_then(|c| seasons.iter().position(|s| *s == c)).unwrap_or(0);
        let before = at.checked_sub(1).and_then(|i| seasons.get(i).copied());
        let after = seasons.get(at + 1).copied();
        let open = self.season_menu;

        let watched: std::collections::HashSet<i64> = {
            let store = self.store.read(cx);
            let mut by_season: std::collections::HashMap<i64, bool> = std::collections::HashMap::new();
            for v in self.episodes() {
                let done = store.is_episode_watched(&self.preview.id, v.season, v.episode);
                let all = by_season.entry(v.season).or_insert(true);
                *all = *all && done;
            }
            by_season.into_iter().filter(|(_, all)| *all).map(|(s, _)| s).collect()
        };

        let menu = open.then(|| {
            let tile = |season: i64, wide: bool, cx: &mut Context<Self>| {
                let on = chosen == Some(season);
                let done = watched.contains(&season);
                div()
                    .id(("season-tile", season as u64))
                    .relative()
                    .h(px(40.))
                    .when(wide, |d| d.w_full())
                    .when(!wide, |d| d.w(px(44.)))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(10.))
                    .cursor_pointer()
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(on, |d| d.bg(ACCENT).text_color(ON_ACCENT))
                    .when(!on, |d| d.bg(CHIP).text_color(if done { TEXT3 } else { TEXT }).hover(|s| s.bg(MENU_HOVER)))
                    .on_click(cx.listener(move |this, _, _, cx| this.choose_season(season, cx)))
                    .child(if season == 0 { "Specials".to_string() } else { season.to_string() })
                    .when(done && !on, |d| d.child(div().absolute().top(px(3.)).right(px(3.)).child(ui::icon("check", 10., TEXT3))))
            };
            let tiles: Vec<AnyElement> = seasons.iter().filter(|s| **s != 0).map(|&s| tile(s, false, cx).into_any_element()).collect();
            let specials = seasons.contains(&0).then(|| tile(0, true, cx).mt(px(6.)).into_any_element());
            gpui::deferred(
                gpui::anchored().snap_to_window_with_margin(px(12.)).child(
                    div().mt(px(6.)).child(
                        div()
                            .id("season-menu")
                            .occlude()
                            // Eight seasons to a row.
                            .w(px(8. * 44. + 7. * 6. + 2. * 10.))
                            .max_h(px(520.))
                            .overflow_y_scroll()
                            .p(px(10.))
                            .rounded(px(16.))
                            .bg(MENU)
                            .shadow_lg()
                            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                                this.season_menu = false;
                                cx.notify();
                            }))
                            .child(div().px(px(2.)).pb(px(8.)).text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(TEXT3).child(format!("{} SEASONS", seasons.iter().filter(|s| **s != 0).count())))
                            .child(div().flex().flex_wrap().gap(px(6.)).children(tiles))
                            .children(specials),
                    ),
                ),
            )
            .with_priority(2)
        });

        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(self.season_step("season-before", "back", before, cx))
            .child(
                div()
                    .relative()
                    .child(
                        div()
                            .id("season-chosen")
                            .h(px(32.))
                            .pl(px(12.))
                            .pr(px(8.))
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .rounded(px(10.))
                            .cursor_pointer()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .bg(ACCENT)
                            .text_color(ON_ACCENT)
                            .child(chosen.map(season_label).unwrap_or_default())
                            .child(ui::icon("down", 14., ON_ACCENT))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.season_menu = !this.season_menu;
                                cx.notify();
                            })),
                    )
                    .children(menu),
            )
            .child(self.season_step("season-after", "chevron-right", after, cx))
            .into_any_element()
    }

    /// The arrow to the season before or after, faded when there is none.
    fn season_step(&self, id: &'static str, icon: &'static str, to: Option<i64>, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .size(px(32.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(10.))
            .bg(CHIP)
            .when_some(to, |d, season| {
                d.cursor_pointer()
                    .hover(|s| s.bg(CHIP_HOVER))
                    .tooltip(ui::tooltip(season_label(season)))
                    .on_click(cx.listener(move |this, _, _, cx| this.choose_season(season, cx)))
            })
            .when(to.is_none(), |d| d.opacity(0.35))
            .child(ui::icon(icon, 16., TEXT))
    }

    /// The chosen episode, above its streams, with the way back to the list.
    fn episode_header(&self, video: &Video, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .id("back-to-episodes")
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .cursor_pointer()
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(TEXT2)
                    .hover(|s| s.text_color(TEXT))
                    .on_click(cx.listener(|this, _, _, cx| this.back_to_episodes(cx)))
                    .child(ui::icon("back", 14., TEXT2))
                    .child(if video.season == 0 { "Specials".to_string() } else { format!("Season {}", video.season) }),
            )
            .child(
                div()
                    .text_size(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(TEXT)
                    .child(match &video.title {
                        Some(t) => format!("E{} · {}", video.episode, t),
                        None => format!("Episode {}", video.episode),
                    }),
            )
            .into_any_element()
    }

    /// The chosen season's episodes: a still, the title, when it aired (or airs), watched and how far.
    fn episode_rows(&self, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let season = self.season;
        let episodes: Vec<Video> = self.episodes().into_iter().filter(|v| Some(v.season) == season).collect();
        if self.meta.is_none() {
            return (0..5).map(skeleton_card).collect();
        }
        if episodes.is_empty() {
            return vec![div().text_size(px(14.)).text_color(TEXT3).child("This series lists no episodes.").into_any_element()];
        }
        let pixels = (128. * window.scale_factor()) as u32;
        let fallback = self.meta.as_ref().and_then(|m| m.background.clone());
        let zone = jiff::tz::TimeZone::system();
        let today = crate::calendar::today_here();
        let id = self.preview.id.clone();
        let show = self.title();
        episodes
            .into_iter()
            .enumerate()
            .map(|(i, video)| {
                let (watched, fraction) = {
                    let store = self.store.read(cx);
                    (
                        store.is_episode_watched(&id, video.season, video.episode),
                        store.episode_progress(&id, video.season, video.episode).map(|p| p.fraction()).filter(|f| *f > 0.01 && *f < 0.9),
                    )
                };
                let aired = Self::aired(&video);
                let still = video.thumbnail.clone().or(fallback.clone()).and_then(|u| images::get(&u, pixels, cx));
                let when = video.released.as_deref().and_then(|r| crate::calendar::when(r, &zone)).map(|w| crate::calendar::date_label(w.day, today));
                let date = match (aired, when) {
                    (true, Some(d)) => d,
                    (false, Some(d)) => format!("Comes out {d}"),
                    (true, None) => String::new(),
                    (false, None) => "Not out yet".into(),
                };
                let title = match &video.title {
                    Some(t) => format!("{}. {}", video.episode, t),
                    None => format!("Episode {}", video.episode),
                };
                let (season_n, episode_n) = (video.season, video.episode);
                let (toggle_id, toggle_show) = (id.clone(), show.clone());
                let choose = video.clone();
                div()
                    .id(("episode", i))
                    .p(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .rounded(px(12.))
                    .when(aired, |d| {
                        d.cursor_pointer()
                            .hover(|s| s.bg(CHIP))
                            .on_click(cx.listener(move |this, _, _, cx| this.choose_episode(choose.clone(), cx)))
                    })
                    .when(!aired, |d| d.opacity(0.55))
                    .child(
                        div()
                            .relative()
                            .flex_none()
                            .w(px(128.))
                            .h(px(72.))
                            .rounded(px(8.))
                            .bg(PLACEHOLDER_TILE)
                            .when_some(still, |d, image| d.child(img(ImageSource::Render(image)).size_full().rounded(px(8.)).object_fit(ObjectFit::Cover)))
                            .when(watched, |d| d.child(div().absolute().inset_0().rounded(px(8.)).bg(gpui::Rgba { r: 0., g: 0., b: 0., a: 0.45 })))
                            .when_some(fraction, |d, f| {
                                d.child(
                                    div()
                                        .absolute()
                                        .bottom(px(6.))
                                        .left(px(8.))
                                        .right(px(8.))
                                        .h(px(3.))
                                        .rounded_full()
                                        .bg(gpui::Rgba { r: 1., g: 1., b: 1., a: 0.3 })
                                        .child(div().h_full().w(gpui::relative(f)).rounded_full().bg(ACCENT)),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .child(div().text_size(px(14.)).line_height(px(19.)).font_weight(FontWeight::SEMIBOLD).text_color(if watched { TEXT2 } else { TEXT }).child(title))
                            .when(!date.is_empty(), |d| d.child(div().text_size(px(12.5)).text_color(TEXT3).child(date))),
                    )
                    .when(aired, |d| {
                        d.child(
                            div()
                                .id(("episode-watched", i))
                                .flex_none()
                                .size(px(30.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_full()
                                .cursor_pointer()
                                .when(watched, |d| d.bg(ACCENT))
                                .when(!watched, |d| d.border_1().border_color(gpui::Rgba { r: 1., g: 1., b: 1., a: 0.18 }).hover(|s| s.bg(CHIP_HOVER)))
                                .tooltip(ui::tooltip(if watched { "Watched · click to unmark" } else { "Mark as watched" }))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    let (id, show) = (toggle_id.clone(), toggle_show.clone());
                                    this.store.update(cx, |s, cx| s.toggle_episode_watched(&id, season_n, episode_n, &show, cx));
                                }))
                                .child(ui::icon("check", 15., if watched { ON_ACCENT } else { TEXT3 })),
                        )
                    })
                    .into_any_element()
            })
            .collect()
    }
}

fn fade(ms: u64) -> gpui::Animation {
    gpui::Animation::new(std::time::Duration::from_millis(ms)).with_easing(gpui::ease_out_quint())
}

fn key_of(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// A stream card's shape, breathing, while the addons answer.
fn skeleton_card(index: usize) -> AnyElement {
    div()
        .h(px(84.))
        .rounded(px(12.))
        .bg(CHIP)
        .px(px(14.))
        .py(px(14.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(div().w(px(120.)).h(px(12.)).rounded(px(4.)).bg(CHIP_HOVER))
        .child(div().w(px(220.)).h(px(10.)).rounded(px(4.)).bg(CHIP_HOVER))
        .child(div().w(px(160.)).h(px(10.)).rounded(px(4.)).bg(CHIP_HOVER))
        .with_animation(
            ("skeleton", index),
            gpui::Animation::new(std::time::Duration::from_millis(1100)).repeat().with_easing(gpui::ease_in_out),
            move |card, delta| {
                // 0.45 → 0.9 → 0.45, each card a little after the one above it.
                let phase = (delta + index as f32 * 0.12).fract();
                let wave = 1. - (phase * 2. - 1.).abs();
                card.opacity(0.45 + 0.45 * wave)
            },
        )
        .into_any_element()
}

/// Streams shown per addon before "Show all": some addons send a thousand.
const SHOWN: usize = 6;
/// Streams shown at once when one addon is chosen, before "Show more".
const PAGE: usize = 40;

pub fn clock(seconds: i64) -> String {
    let seconds = seconds.max(0);
    let (h, m, s) = (seconds / 3600, (seconds % 3600) / 60, seconds % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}
