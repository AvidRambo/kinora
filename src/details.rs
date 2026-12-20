//! A movie: its backdrop and facts, what to do with it (play or resume, watched, library), and every stream
//! the addons offer for it, arriving addon by addon.

use gpui::{
    AnimationExt as _,
    AnyElement, Context, Entity, EventEmitter, FontWeight, ImageSource, ObjectFit, ScrollHandle, Window, div, img,
    linear_color_stop, linear_gradient, prelude::*, px,
};

use crate::{
    account::LibraryItem,
    addon::{Addon, MetaDetail, MetaPreview, Stream, Subtitle, Trailer},
    images,
    store::{Store, StoreEvent},
    theme::*,
    ui,
};

pub enum DetailsEvent {
    Back,
    Play(PlayRequest),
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
    /// Opened with "Start from beginning": Play starts at 0 whatever the saved progress.
    pub start_over: bool,
    /// The streams are being fetched ahead already: they are taken from the store when they arrive.
    waiting_for_prefetch: bool,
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
        cx.subscribe(&store, |_, _, event, cx| {
            if let StoreEvent::Changed = event {
                cx.notify();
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
                start_over: false,
                waiting_for_prefetch: false,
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

        let subtitle_addons: Vec<Addon> = addons.iter().filter(|a| a.serves("subtitles", &kind, &id)).cloned().collect();
        let task = cx.background_spawn(async move {
            subtitle_addons.iter().flat_map(|a| a.subtitles(&kind, &id).unwrap_or_default()).collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let subtitles = task.await;
            let _ = this.update(cx, |this, _| this.subtitles = subtitles);
        })
        .detach();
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
        let id = self.preview.id.clone();
        if !again {
            if let Some(groups) = self.store.read(cx).fresh_streams(&id).cloned() {
                self.adopt(groups);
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
                        let id = this.preview.id.clone();
                        this.store.update(cx, |s, _| s.keep_streams(&id, kept));
                    }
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

    fn play(&mut self, stream: Stream, cx: &mut Context<Self>) {
        let start_ms = if self.start_over { 0 } else { self.store.read(cx).progress_of(&self.preview.id).map(|p| p.position).unwrap_or(0) };
        // Starting playback keeps it in the library, as Nuvio does, so Continue Watching has its artwork.
        if !self.store.read(cx).in_library(&self.preview.id) {
            let item = self.library_item();
            self.store.update(cx, |store, cx| store.toggle_library(item, cx));
        }
        cx.emit(DetailsEvent::Play(PlayRequest {
            id: self.preview.id.clone(),
            kind: self.kind(),
            title: self.title(),
            stream,
            subtitles: self.subtitles.clone(),
            start_ms,
            art: self.meta.as_ref().and_then(|m| m.background.clone()),
            trailer: false,
        }));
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

    fn first_stream(&self) -> Option<Stream> {
        self.groups.iter().flat_map(|g| g.streams.first()).next().cloned()
    }

    /// A stream as the addon describes it: its name lines in bold (addon, quality), then its details.
    fn stream_row(&self, group: usize, index: usize, stream: &Stream, cx: &mut Context<Self>) -> AnyElement {
        let name = stream.name.clone().unwrap_or_default();
        let details = stream.details();
        let stream = stream.clone();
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
            .on_click(cx.listener(move |this, _, _, cx| this.play(stream.clone(), cx)))
            .children(name.lines().filter(|l| !l.trim().is_empty()).map(|line| {
                div().text_size(px(14.)).line_height(px(19.)).font_weight(FontWeight::BOLD).text_color(TEXT).child(line.trim().to_string())
            }))
            .children(details.lines().filter(|l| !l.trim().is_empty()).map(|line| {
                div().text_size(px(12.5)).line_height(px(18.)).text_color(TEXT2).child(line.trim().to_string())
            }))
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
            && let Some(groups) = self.store.read(cx).fresh_streams(&self.preview.id).cloned()
        {
            self.adopt(groups);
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
        let (watched, progress, in_library, rating) = {
            let s = self.store.read(cx);
            (s.is_watched(&id), s.progress_of(&id).cloned(), s.in_library(&id), s.rating(&id))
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

        let play_label = match &progress {
            _ if self.start_over => "Play from the beginning".to_string(),
            Some(p) if p.position > 0 => format!("Resume from {}", clock(p.position / 1000)),
            _ => "Play".into(),
        };
        let first = self.first_stream();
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
        let no_streams = !self.waiting_for_prefetch && self.groups.iter().all(|g| !g.loading && g.streams.is_empty());
        // Nothing to show yet: placeholder cards, breathing, where the streams will be.
        let loading_streams = self.waiting_for_prefetch || (!self.groups.is_empty() && self.groups.iter().all(|g| g.streams.is_empty()) && self.groups.iter().any(|g| g.loading));
        let hero_top = (f32::from(window.viewport_size().height) * 0.24).max(48.);
        let errors: Vec<String> = self.groups.iter().filter_map(|g| g.error.as_ref().map(|e| format!("{}: {e}", g.addon))).collect();
        let series = kind == "series";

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
                    .child(ui::round_button("back", "back", 44.).bg(SCRIM).on_click(cx.listener(|_, _, _, cx| cx.emit(DetailsEvent::Back))))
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
                                            ui::button("play", play_label, true).when(first.is_none(), |b| b.opacity(0.5)).on_click(cx.listener(
                                                move |this, _, _, cx| {
                                                    if let Some(stream) = this.first_stream() {
                                                        this.play(stream, cx);
                                                    }
                                                },
                                            )),
                                        )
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
                                        ui::icon_button("library", "library", in_library, if in_library { "In your library · click to remove" } else { "Add to library" })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                let item = this.library_item();
                                                this.store.update(cx, |s, cx| s.toggle_library(item, cx));
                                            })),
                                    ),
                            )
                            .when_some(meta.as_ref().and_then(|m| m.description.clone()), |d, text| {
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
                    .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).text_color(TEXT).child("Streams"))
                    .when(!series, |d| d.child(filters)),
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
                    .when(series, |d| {
                        d.child(div().text_size(px(14.)).text_color(TEXT3).child("Episodes aren't in Kinora yet: series show their details only."))
                    })
                    .when(no_streams && !series, |d| {
                        d.child(div().text_size(px(14.)).text_color(TEXT3).child(if errors.is_empty() {
                            "No addon has a stream for this.".to_string()
                        } else {
                            errors.join("\n")
                        }))
                    })
                    .when(!series && loading_streams, |d| d.children((0..5).map(skeleton_card)))
                    .when(!series, |d| d.children(streams)),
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
