//! For tonight: what you pick while browsing, to choose from later with someone else. A shelf at the bottom of the
//! window gathers the picks as you go, and unfolds into them when the pointer rests on it. Reviewing them is a deck
//! of posters to go back and forth through (arrows, buttons, or a swipe on the trackpad), best first, each with its
//! rating, how many rated it, its genres and story, and its trailer playing beside it; a heart or a pass on each
//! leaves a shortlist at the end. Picks last the night: they are let go at 5 in the morning, so a pick made after
//! midnight still counts for the night you were in.

use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use gpui::{
    Animation, AnimationExt as _, AnyElement, Context, Entity, EventEmitter, FontWeight, ImageSource, MouseButton,
    ObjectFit, ScrollDelta, ScrollEvent, SharedString, Task, TouchPhase, Window, div, img, prelude::*, px,
};
use serde::{Deserialize, Serialize};

use crate::{
    addon::{MetaDetail, MetaPreview},
    images,
    imdb::Rating,
    store::{Store, StoreEvent},
    theme::*,
    ui,
};

/// The hour the night ends.
const MORNING_HOUR: i64 = 5;

/// A title picked for tonight, with what its details said (kept, so the page has them after a restart).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Pick {
    pub id: String,
    pub kind: String,
    pub name: String,
    #[serde(default)]
    pub poster: Option<String>,
    #[serde(default)]
    pub background: Option<String>,
    #[serde(default)]
    pub year: Option<String>,
    #[serde(default)]
    pub genres: Vec<String>,
    #[serde(default)]
    pub runtime: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub added_ms: i64,
    /// What was said of it while reviewing.
    #[serde(default)]
    pub verdict: Option<Verdict>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    Like,
    Pass,
}

impl Pick {
    pub fn new(preview: &MetaPreview) -> Pick {
        Pick {
            id: preview.id.clone(),
            kind: if preview.kind.is_empty() { "movie".into() } else { preview.kind.clone() },
            name: preview.name.clone(),
            poster: preview.poster.clone(),
            background: preview.background.clone(),
            year: preview.year(),
            added_ms: crate::account::now_ms(),
            ..Default::default()
        }
    }

    /// What the title's details add: its genres, length and story. True when something changed.
    pub fn fill(&mut self, meta: &MetaDetail) -> bool {
        let before = self.clone();
        if !meta.genres.is_empty() {
            self.genres = meta.genres.clone();
        }
        if meta.runtime.is_some() {
            self.runtime = meta.runtime.clone();
        }
        if meta.description.is_some() {
            self.description = meta.description.clone();
        }
        if self.name.is_empty() {
            self.name = meta.name.clone();
        }
        if self.poster.is_none() {
            self.poster = meta.poster.clone();
        }
        if self.background.is_none() {
            self.background = meta.background.clone();
        }
        if self.year.is_none() {
            let year: String = meta.release_info.as_deref().unwrap_or("").chars().take_while(|c| c.is_ascii_digit()).collect();
            self.year = (year.len() == 4).then_some(year);
        }
        *self != before
    }

    /// Whether its details have been read into it.
    pub fn known(&self) -> bool {
        !self.genres.is_empty() || self.description.is_some()
    }

    pub fn preview(&self) -> MetaPreview {
        MetaPreview {
            id: self.id.clone(),
            kind: self.kind.clone(),
            name: self.name.clone(),
            poster: self.poster.clone(),
            background: self.background.clone(),
            release_info: self.year.clone(),
            year: self.year.clone(),
            imdb_rating: None,
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Saved {
    night: String,
    picks: Vec<Pick>,
}

/// The night it is now, named by the day it began on ("2026-12-20", until 5 in the morning of the 21st).
pub fn night() -> String {
    night_of(&jiff::ZonedDateTime::now())
}

fn night_of(now: &jiff::ZonedDateTime) -> String {
    now.checked_sub(jiff::Span::new().hours(MORNING_HOUR)).map(|z| z.date().to_string()).unwrap_or_default()
}

fn path(profile: i64) -> PathBuf {
    crate::account::data_dir().join(format!("tonight-{profile}.json"))
}

/// The profile's picks, if they are this night's.
pub fn load(profile: i64, night: &str) -> Vec<Pick> {
    std::fs::read(path(profile))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Saved>(&bytes).ok())
        .filter(|saved| saved.night == night)
        .map(|saved| saved.picks)
        .unwrap_or_default()
}

pub fn save(profile: i64, night: &str, picks: &[Pick]) {
    let path = path(profile);
    if picks.is_empty() {
        let _ = std::fs::remove_file(path);
        return;
    }
    let temp = path.with_extension("tmp");
    if let Ok(bytes) = serde_json::to_vec(&Saved { night: night.to_string(), picks: picks.to_vec() })
        && std::fs::write(&temp, bytes).is_ok()
    {
        let _ = std::fs::rename(&temp, &path);
    }
}

/// How a pick ranks: its IMDb rating weighed by how many rated it, as IMDb's own top lists do, so a 8.4 from 300
/// people does not beat a 8.1 from 800,000. A rating whose votes are unknown counts as it is.
fn standing(rating: Option<Rating>) -> f32 {
    const PRIOR_VOTES: f32 = 10_000.;
    const PRIOR_MEAN: f32 = 6.9;
    match rating {
        None => -1.,
        Some(r) if r.votes == 0 => r.tenths as f32 / 10.,
        Some(r) => {
            let (score, votes) = (r.tenths as f32 / 10., r.votes as f32);
            (votes * score + PRIOR_VOTES * PRIOR_MEAN) / (votes + PRIOR_VOTES)
        }
    }
}

/// Tonight's picks, best first; the unrated last, in the order picked.
pub fn ranked(store: &Store) -> Vec<(Pick, Option<Rating>)> {
    let mut picks: Vec<(Pick, Option<Rating>)> = store.tonight.iter().map(|p| (p.clone(), store.rating(&p.id))).collect();
    picks.sort_by(|a, b| standing(b.1).total_cmp(&standing(a.1)).then(a.0.added_ms.cmp(&b.0.added_ms)));
    picks
}

/// The genres among the picks, the most common first: what kind of night it is shaping up to be.
pub fn genre_counts(picks: &[Pick]) -> Vec<(String, usize)> {
    let mut counts: Vec<(String, usize)> = Vec::new();
    for genre in picks.iter().flat_map(|p| p.genres.iter()) {
        match counts.iter_mut().find(|(g, _)| g == genre) {
            Some((_, n)) => *n += 1,
            None => counts.push((genre.clone(), 1)),
        }
    }
    // Stable: equal counts keep the order they first appeared in.
    counts.sort_by(|a, b| b.1.cmp(&a.1));
    counts
}

/// 812431 as "812,431".
fn thousands(n: u32) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// "2h 4m" from what addons write ("124 min", "2h13min", "45min"); as written when it says something else.
fn runtime(text: &str) -> String {
    let lower = text.trim().to_lowercase();
    let (mut minutes, mut number, mut found) = (0u32, String::new(), false);
    let mut chars = lower.chars().peekable();
    while let Some(c) = chars.next() {
        if c.is_ascii_digit() {
            number.push(c);
            continue;
        }
        if c == ' ' && !number.is_empty() && chars.peek().is_some_and(|n| n.is_alphabetic()) {
            continue;
        }
        if let Ok(n) = number.parse::<u32>() {
            match c {
                'h' => minutes += n * 60,
                'm' => minutes += n,
                _ => return text.trim().to_string(),
            }
            found = true;
        }
        number.clear();
    }
    if !found || !number.is_empty() || minutes == 0 {
        return text.trim().to_string();
    }
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m}m"),
        (h, 0) => format!("{h}h"),
        (h, m) => format!("{h}h {m}m"),
    }
}

/// A story as Kinora shows it: without the addon's credit line ("[Meta provided by TMDB]").
pub fn story(text: &str) -> Option<String> {
    let paragraphs: Vec<&str> = text.split("\n\n").map(str::trim).filter(|p| !p.is_empty() && !(p.starts_with('[') && p.ends_with(']'))).collect();
    (!paragraphs.is_empty()).then(|| paragraphs.join("\n\n"))
}

fn label_for_kind(kind: &str) -> &'static str {
    if kind == "series" { "Series" } else { "Movie" }
}

pub enum TonightEvent {
    Open(MetaPreview),
    /// A right click: the title's actions.
    Actions(MetaPreview),
    /// The shelf asks for the review.
    Review,
    /// A trailer, for the full player.
    Play(crate::details::PlayRequest),
}

/// A value that eases toward where it is asked to be, a little each frame; asks for the next frame while it moves.
#[derive(Default)]
struct Ease {
    value: f32,
    last: Option<Instant>,
}

impl Ease {
    /// One frame toward `target`: `rate` 14 goes about 90% of the way in 160 ms.
    fn step(&mut self, target: f32, rate: f32, window: &mut Window) -> f32 {
        let delta = target - self.value;
        if delta.abs() < 0.002 {
            self.value = target;
            self.last = None;
            return self.value;
        }
        let now = Instant::now();
        let dt = self.last.map(|t| now.duration_since(t).as_secs_f32()).unwrap_or(1. / 120.).min(0.05);
        self.last = Some(now);
        self.value += delta * (1. - (-dt * rate).exp());
        window.request_animation_frame();
        self.value
    }
}

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    t * t * (3. - 2. * t)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

const LIKE: gpui::Rgba = gpui::Rgba { r: 0.27, g: 0.84, b: 0.52, a: 1. };
const PASS: gpui::Rgba = gpui::Rgba { r: 1., g: 0.36, b: 0.42, a: 1. };

fn picks_label(count: usize) -> String {
    if count == 1 { "1 pick".into() } else { format!("{count} picks") }
}

// ---- The shelf ----------------------------------------------------------------------------------------------

const SHELF_WIDTH: f32 = 380.;
const SHELF_CARD: f32 = 64.;
const SHELF_GAP: f32 = 8.;

/// The picks gathered at the bottom of the window, as in HEY: a small pile that unfolds upward, card by card, when the
/// pointer rests on it, and folds back when it leaves.
pub struct Shelf {
    store: Entity<Store>,
    open: bool,
    hovered: bool,
    unfold: Ease,
    _close: Option<Task<()>>,
    _subscription: gpui::Subscription,
}

impl EventEmitter<TonightEvent> for Shelf {}

impl Shelf {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.subscribe(&store, |_, _, _: &StoreEvent, cx| cx.notify());
        Shelf { store, open: false, hovered: false, unfold: Ease::default(), _close: None, _subscription: subscription }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Folds it now (Escape). The pointer, if still on it, unfolds it again only once it leaves and comes back.
    pub fn close(&mut self, cx: &mut Context<Self>) {
        self._close = None;
        if self.open {
            self.open = false;
            cx.notify();
        }
    }

    /// Opens at once; folds a moment after the pointer leaves, so a slip past its edge does not fold it away.
    fn hover(&mut self, hovered: bool, cx: &mut Context<Self>) {
        self.hovered = hovered;
        if hovered {
            self._close = None;
            if !self.open {
                self.open = true;
                self.store.update(cx, |s, cx| s.complete_tonight(cx));
                cx.notify();
            }
            return;
        }
        self._close = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(280)).await;
            let _ = this.update(cx, |this, cx| {
                if !this.hovered && this.open {
                    this.open = false;
                    cx.notify();
                }
            });
        }));
    }

    fn pick_card(&self, index: usize, pick: Pick, rating: Option<Rating>, scale: f32, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let image = pick.poster.as_deref().or(pick.background.as_deref()).and_then(|u| images::get(u, (36. * scale) as u32, cx));
        let genres = pick.genres.iter().take(2).cloned().collect::<Vec<_>>().join(" · ");
        let preview = pick.preview();
        let id = pick.id.clone();
        shelf_card(("shelf-pick", index))
            .group("shelf-card")
            .px(px(12.))
            .gap(px(12.))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(TonightEvent::Open(preview.clone()))))
            .child(
                div()
                    .flex_none()
                    .w(px(34.))
                    .h(px(50.))
                    .rounded(px(6.))
                    .overflow_hidden()
                    .bg(PLACEHOLDER_TILE)
                    .when_some(image, |d, image| d.child(img(ImageSource::Render(image)).size_full().object_fit(ObjectFit::Cover))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(div().min_w_0().truncate().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).text_color(TEXT).child(pick.name.clone()))
                            .children(pick.year.clone().map(|y| div().flex_none().text_size(px(13.)).text_color(TEXT3).child(y)))
                            .when(pick.verdict == Some(Verdict::Like), |d| d.child(ui::icon("heart", 13., LIKE))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .children(rating.map(|r| ui::imdb_badge(&r, 0.8).flex_none()))
                            .child(div().min_w_0().truncate().text_size(px(12.5)).text_color(TEXT2).child(genres)),
                    ),
            )
            .child(
                div()
                    .id(("shelf-remove", index))
                    .flex_none()
                    .size(px(28.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .opacity(0.)
                    .group_hover("shelf-card", |s| s.opacity(1.))
                    .hover(|s| s.bg(CHIP_HOVER))
                    .tooltip(ui::tooltip("Remove from tonight"))
                    .on_mouse_down(MouseButton::Left, ui::stop)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        let id = id.clone();
                        this.store.update(cx, |s, cx| s.remove_tonight(&id, cx));
                    }))
                    .child(ui::icon("close", 14., TEXT2)),
            )
    }
}

/// A card of the shelf: the size, the corners, the edge and the shadow every card in the pile shares.
fn shelf_card(id: impl Into<gpui::ElementId>) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .h(px(SHELF_CARD))
        .flex()
        .items_center()
        .rounded(px(16.))
        .bg(MENU)
        .border_1()
        .border_color(gpui::Rgba { r: 1., g: 1., b: 1., a: 0.09 })
        .shadow_lg()
        .cursor_pointer()
}

impl Render for Shelf {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ranked = ranked(self.store.read(cx));
        if ranked.is_empty() {
            self.open = false;
            self.unfold = Ease::default();
            return div().into_any_element();
        }
        let scale = window.scale_factor();
        let count = ranked.len();
        let removed = self.store.read(cx).removed.as_ref().map(|(p, _)| p.name.clone());
        let picks: Vec<Pick> = ranked.iter().map(|(p, _)| p.clone()).collect();
        let genres = genre_counts(&picks).into_iter().take(2).map(|(g, _)| g).collect::<Vec<_>>();
        let liked = picks.iter().filter(|p| p.verdict == Some(Verdict::Like)).count();
        let mut summary = picks_label(count);
        if liked > 0 {
            summary.push_str(&format!(" · {liked} liked"));
        } else if !genres.is_empty() {
            summary.push_str(&format!(" · {}", genres.join(", ")));
        }

        // How far the pile is unfolded, and which cards it holds: the best picks that fit the window, best on top,
        // under a card to review them all.
        let progress = self.unfold.step(if self.open { 1. } else { 0. }, 13., window);
        let room = f32::from(window.viewport_size().height) - 52. - 22. - SHELF_CARD - 48.;
        let fits = ((room / (SHELF_CARD + SHELF_GAP)).floor() as usize).max(2);
        let shown = if count < fits { count } else { fits - 1 };
        let more = count - shown;
        let cards = shown + 1;
        let stagger = (0.5 / cards as f32).min(0.07);
        let span = 1. - stagger * (cards - 1) as f32;
        // Card j sits j + 1 places above the summary card when unfolded; folded, the first two peek out behind it.
        let place = |j: usize| {
            let t = smooth((progress - stagger * j as f32) / span);
            let depth = (j + 1).min(2) as f32;
            let bottom = lerp(7. * depth, (j + 1) as f32 * (SHELF_CARD + SHELF_GAP), t);
            let width = lerp(SHELF_WIDTH - 18. * depth, SHELF_WIDTH, t);
            let opacity = if j < 2 { 1. } else { t };
            (bottom, width, opacity, t)
        };

        let mut layers: Vec<AnyElement> = Vec::new();
        // The review card on top, then the picks from the top down: painted farthest first, so nearer cards cover them.
        {
            let (bottom, width, opacity, t) = place(cards - 1);
            let label = if more > 0 { format!("+{more} more · Review together") } else { "Review together".to_string() };
            layers.push(
                shelf_card("shelf-review")
                    .absolute()
                    .bottom(px(bottom))
                    .left(px((SHELF_WIDTH - width) / 2.))
                    .w(px(width))
                    .justify_center()
                    .gap(px(8.))
                    .opacity(opacity)
                    .hover(|s| s.bg(MENU_HOVER))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(TonightEvent::Review)))
                    .when(t > 0.4, |d| {
                        d.child(ui::icon("heart", 15., TEXT))
                            .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).text_color(TEXT).child(label))
                            .child(ui::key_hint("6"))
                    })
                    .into_any_element(),
            );
        }
        for (rank, (pick, rating)) in ranked.into_iter().take(shown).enumerate() {
            // Best on top: the first in rank is the highest card under the review card.
            let j = shown - 1 - rank;
            let (bottom, width, opacity, t) = place(j);
            layers.push(
                self.pick_card(rank, pick, rating, scale, cx)
                    .absolute()
                    .bottom(px(bottom))
                    .left(px((SHELF_WIDTH - width) / 2.))
                    .w(px(width))
                    // Folded, a card's content would show at its peeking edge: it comes in as the card rises.
                    .when(t < 0.3, |d| d.text_color(gpui::transparent_black()))
                    .opacity(opacity)
                    .into_any_element(),
            );
        }
        // Paint the higher cards first.
        layers.reverse();
        let mut ordered: Vec<AnyElement> = Vec::new();
        ordered.append(&mut layers);

        // The newest three, overlapping, the newest on top.
        let mut newest = picks.clone();
        newest.sort_by(|a, b| b.added_ms.cmp(&a.added_ms));
        let thumbs: Vec<AnyElement> = newest
            .iter()
            .take(3)
            .rev()
            .enumerate()
            .map(|(i, pick)| {
                let image = pick.poster.as_deref().or(pick.background.as_deref()).and_then(|u| images::get(u, (30. * scale) as u32, cx));
                div()
                    .flex_none()
                    .w(px(30.))
                    .h(px(44.))
                    .when(i > 0, |d| d.ml(px(-13.)))
                    .rounded(px(6.))
                    .overflow_hidden()
                    .border_2()
                    .border_color(MENU)
                    .bg(PLACEHOLDER_TILE)
                    .when_some(image, |d, image| d.child(img(ImageSource::Render(image)).size_full().object_fit(ObjectFit::Cover)))
                    .with_animation(
                        SharedString::from(format!("shelf-thumb-{}", pick.id)),
                        Animation::new(Duration::from_millis(260)).with_easing(gpui::ease_out_quint()),
                        |d, t| d.opacity(t).mt(px(-10. * (1. - t))),
                    )
                    .into_any_element()
            })
            .collect();
        let summary_card = shelf_card("shelf-summary")
            .absolute()
            .bottom_0()
            .left_0()
            .w(px(SHELF_WIDTH))
            .pl(px(12.))
            .pr(px(14.))
            .gap(px(12.))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(TonightEvent::Review)))
            .child(div().flex().items_center().children(thumbs))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(ui::icon("moon", 14., TEXT))
                            .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).text_color(TEXT).child("For tonight")),
                    )
                    // A pick just let go: said here, in the shelf itself, so nothing covers the cards above.
                    .child(match &removed {
                        Some(name) => div().truncate().text_size(px(13.)).text_color(TEXT2).child(format!("Removed “{name}”")),
                        None => div().truncate().text_size(px(13.)).text_color(TEXT2).child(summary),
                    }),
            )
            .when(removed.is_some(), |d| {
                d.child(
                    div()
                        .id("shelf-undo")
                        .flex_none()
                        .h(px(32.))
                        .px(px(10.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .rounded(px(10.))
                        .cursor_pointer()
                        .bg(gpui::Rgba { r: 1., g: 1., b: 1., a: 0.08 })
                        .hover(|s| s.bg(gpui::Rgba { r: 1., g: 1., b: 1., a: 0.16 }))
                        .text_size(px(14.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(TEXT)
                        .on_mouse_down(MouseButton::Left, ui::stop)
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.store.update(cx, |s, cx| s.undo_remove(cx));
                        }))
                        .child("Undo")
                        .child(ui::key_hint(if cfg!(target_os = "macos") { "⌘Z" } else { "Ctrl+Z" })),
                )
            })
            .when(removed.is_none(), |d| {
                d.child(div().flex_none().h(px(24.)).min_w(px(24.)).px(px(7.)).rounded_full().bg(ACCENT).flex().items_center().justify_center().text_size(px(13.)).font_weight(FontWeight::BOLD).text_color(ON_ACCENT).child(count.to_string()))
            });

        let height = SHELF_CARD + progress * cards as f32 * (SHELF_CARD + SHELF_GAP);
        div()
            .id("tonight-shelf")
            .occlude()
            .relative()
            .w(px(SHELF_WIDTH))
            .h(px(height))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| this.hover(*hovered, cx)))
            .children(ordered)
            .child(summary_card)
            .into_any_element()
    }
}

// ---- Trailers' streams -------------------------------------------------------------------------------------------

/// The formats the player asks yt-dlp for (as src/player.rs does): up to 1080p, no AV1 (no hardware decoding on most
/// Macs), the best audio.
const TRAILER_FORMAT: &str = "bestvideo[height<=?1080][vcodec!*=av01]+bestaudio/best[height<=?1080]/best";

/// A trailer's streams on YouTube's servers, and until when they can be fetched.
#[derive(Clone, Debug, PartialEq)]
pub struct Resolved {
    pub video: String,
    pub audio: Option<String>,
    /// Unix seconds.
    pub until: u64,
}

impl Resolved {
    fn fresh(&self) -> bool {
        self.until > unix_now()
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// What `yt-dlp -g` printed: the video's address, then the audio's when they are apart. Kept ten minutes short of the
/// expiry YouTube writes in the address (four hours when it writes none).
fn parse_resolved(printed: &str, now: u64) -> Option<Resolved> {
    let mut urls = printed.lines().map(str::trim).filter(|l| l.starts_with("http"));
    let video = urls.next()?.to_string();
    let audio = urls.next().map(str::to_string);
    let expire = ["expire=", "/expire/"].iter().find_map(|key| {
        let rest = &video[video.find(key)? + key.len()..];
        rest.split(|c: char| !c.is_ascii_digit()).next()?.parse::<u64>().ok()
    });
    let until = expire.map(|e| e.saturating_sub(600)).unwrap_or(now + 4 * 3600);
    Some(Resolved { video, audio, until })
}

/// A trailer's streams, from yt-dlp (fetched first if there is none yet). Blocks: call it off the main thread.
fn resolve(page_url: &str) -> anyhow::Result<Resolved> {
    let ytdlp = crate::ytdlp::ensure()?;
    let output = std::process::Command::new(ytdlp)
        .args(["-g", "--no-warnings", "--no-playlist", "-f", TRAILER_FORMAT, page_url])
        .output()?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        anyhow::bail!("{}", error.lines().last().unwrap_or("yt-dlp failed").trim());
    }
    parse_resolved(&String::from_utf8_lossy(&output.stdout), unix_now()).ok_or_else(|| anyhow::anyhow!("yt-dlp printed no stream"))
}

// ---- The review ------------------------------------------------------------------------------------------------

const PAD: f32 = 44.;
/// How far a card travels when it leaves the deck, in card widths.
const THROW: f32 = 1.3;

/// The trailer playing beside the deck: one player for the whole review, loading each card's trailer when the deck
/// rests on it. Only the Mac shows video inside the window; elsewhere a click plays it in the player.
#[derive(Default)]
struct Trailer {
    /// The pick whose trailer is loaded or asked for.
    for_id: Option<String>,
    /// Frames are showing (until then the trailer's picture covers the video).
    playing: bool,
    loading: bool,
    muted: bool,
    failed: bool,
    paused: bool,
    /// Where it is and how long it is, in seconds.
    position: f64,
    duration: f64,
    /// The trailer waiting for yt-dlp to find its streams (its YouTube id).
    awaiting: Option<String>,
    /// Playing from the streams found ahead (YouTube id), so a failure can go back to the YouTube page.
    direct: Option<String>,
    page_url: Option<String>,
    /// The YouTube id of the trailer asked for.
    key: Option<String>,
    /// When the card came to the front, to tell how long its trailer took.
    asked: Option<Instant>,
    #[cfg(target_os = "macos")]
    player: Option<(crate::mpv::Mpv, gpui::NativeView, Task<()>)>,
}

/// For tonight's review: a deck of the picks, best first, gone through back and forth, with the one in front told
/// about on the right (and its trailer playing). A heart or a pass on each; past the last card, the shortlist.
pub struct TonightPage {
    store: Entity<Store>,
    genre: Option<String>,
    /// The card in front; one past the last is the shortlist.
    index: usize,
    /// Where the deck is, easing toward `index`.
    deck: Ease,
    /// How far the trackpad has pulled the front card, in pixels; and whether this swipe already moved the deck.
    drag: f32,
    swiping: bool,
    swiped: bool,
    card_width: f32,
    trailer: Trailer,
    /// Trailers' streams, found ahead by yt-dlp for the cards around the one in front, by YouTube id; YouTube's links
    /// last about six hours. Finding them is most of a trailer's wait (about 2.3 seconds); playing found streams
    /// starts in under one.
    streams: std::collections::HashMap<String, Resolved>,
    resolving: std::collections::HashSet<String>,
    /// Trailers that do not play here (YouTube blocks some by country, or removed them): the next of the title's
    /// trailers is played instead.
    unplayable: std::collections::HashSet<String>,
    /// Where each pick's trailer was left, to go on from there when its card comes back.
    positions: std::collections::HashMap<String, f64>,
    /// The trailer's bar on screen (left edge and width), for clicks on it.
    track: std::rc::Rc<std::cell::Cell<Option<(f32, f32)>>>,
    visible: bool,
    _dwell: Option<Task<()>>,
    _subscription: gpui::Subscription,
}

impl EventEmitter<TonightEvent> for TonightPage {}

impl TonightPage {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.subscribe(&store, |this, _, _: &StoreEvent, cx| {
            let count = this.shown(cx).len();
            if this.index > count {
                this.index = count;
            }
            // Details that arrived may name trailers whose streams can be found now.
            this.prefetch_trailers(cx);
            cx.notify();
        });
        TonightPage {
            store,
            genre: None,
            index: 0,
            deck: Ease::default(),
            drag: 0.,
            swiping: false,
            swiped: false,
            card_width: 340.,
            trailer: Trailer::default(),
            streams: Default::default(),
            resolving: Default::default(),
            unplayable: Default::default(),
            positions: Default::default(),
            track: Default::default(),
            visible: false,
            _dwell: None,
            _subscription: subscription,
        }
    }

    /// The page comes into view: details missing for the picks (their trailers too) are asked for, and the trailer of
    /// the card in front starts.
    pub fn opened(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.visible = true;
        self.ensure_player(window, cx);
        self.store.update(cx, |s, cx| s.complete_tonight(cx));
        self.trailer_soon(cx);
    }

    /// The page goes out of view: the trailer stops, and its player goes (the streams found and where each trailer was
    /// stay, for the next time).
    pub fn hidden(&mut self) {
        self.visible = false;
        self._dwell = None;
        self.keep_position();
        self.trailer = Trailer { muted: self.trailer.muted, ..Default::default() };
    }

    /// The picks the deck holds, best first, of the chosen genre.
    fn shown(&self, cx: &gpui::App) -> Vec<(Pick, Option<Rating>)> {
        let mut picks = ranked(self.store.read(cx));
        if let Some(genre) = &self.genre {
            picks.retain(|(p, _)| p.genres.contains(genre));
        }
        picks
    }

    fn current(&self, cx: &gpui::App) -> Option<Pick> {
        self.shown(cx).into_iter().nth(self.index).map(|(p, _)| p)
    }

    fn set_genre(&mut self, genre: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.genre = genre;
        self.index = 0;
        self.deck = Ease::default();
        let _ = window;
        self.trailer_soon(cx);
        cx.notify();
    }

    /// Brings card `index` to the front (the shortlist after the last).
    fn go(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let index = index.min(self.shown(cx).len());
        let _ = window;
        if index != self.index {
            self.index = index;
            self.trailer_soon(cx);
            cx.notify();
        }
    }

    /// A heart or a pass on the card in front (the same again takes it back), and on to the next card.
    fn judge(&mut self, verdict: Verdict, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pick) = self.current(cx) else { return };
        let next = if pick.verdict == Some(verdict) { None } else { Some(verdict) };
        self.store.update(cx, |s, cx| s.set_verdict(&pick.id, next, cx));
        if next.is_some() {
            self.go(self.index + 1, window, cx);
        }
    }

    fn remove_current(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(pick) = self.current(cx) else { return false };
        self.store.update(cx, |s, cx| s.remove_tonight(&pick.id, cx));
        let _ = window;
        self.trailer_soon(cx);
        true
    }

    /// The keyboard here: ← → back and forth, ↑ a heart, ↓ a pass, Enter to open it, T or Delete to let it go, M to
    /// mute the trailer. True when used.
    pub fn navigate(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match key {
            "left" => self.go(self.index.saturating_sub(1), window, cx),
            "right" => self.go(self.index + 1, window, cx),
            "up" => self.judge(Verdict::Like, window, cx),
            "down" => self.judge(Verdict::Pass, window, cx),
            "enter" => match self.current(cx) {
                Some(pick) => cx.emit(TonightEvent::Open(pick.preview())),
                None => return false,
            },
            "t" | "backspace" | "delete" => return self.remove_current(window, cx),
            "m" => self.toggle_mute(cx),
            "space" => self.toggle_pause(cx),
            "escape" if self.genre.is_some() => self.set_genre(None, window, cx),
            _ => return false,
        }
        true
    }

    /// Two fingers sideways on the trackpad: the front card follows them, and goes (or comes back) past a third of
    /// its width. One move per swipe.
    fn swipe(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (dx, dy) = match event.delta {
            ScrollDelta::Pixels(p) => (f32::from(p.x), f32::from(p.y)),
            ScrollDelta::Lines(p) => (p.x * 20., p.y * 20.),
        };
        match event.touch_phase {
            TouchPhase::Started => {
                self.swiping = true;
                self.swiped = false;
                self.drag = 0.;
            }
            TouchPhase::Moved if self.swiping && !self.swiped => {
                if self.drag == 0. && dy.abs() > dx.abs() {
                    return;
                }
                self.drag += dx;
                let limit = self.card_width * 0.3;
                if self.drag.abs() > limit {
                    // Where the card is now becomes where the deck eases from: no jump.
                    self.deck.value -= self.drag / (self.card_width * THROW);
                    let next = if self.drag < 0. { self.index + 1 } else { self.index.saturating_sub(1) };
                    self.drag = 0.;
                    self.swiped = true;
                    self.go(next, window, cx);
                }
                cx.notify();
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                self.swiping = false;
                if self.drag != 0. {
                    self.deck.value -= self.drag / (self.card_width * THROW);
                    self.drag = 0.;
                    cx.notify();
                }
            }
            _ => {}
        }
    }

    // ---- The trailer ----

    /// The player the review's trailers play in, made when the review opens (it needs the window).
    #[cfg(target_os = "macos")]
    fn ensure_player(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.trailer.player.is_some() {
            return;
        }
        let request = crate::details::PlayRequest {
            id: String::new(),
            kind: "movie".into(),
            title: "Trailer".into(),
            stream: crate::addon::Stream::default(),
            subtitles: Vec::new(),
            start_ms: 0,
            art: None,
            trailer: true,
            episode: None,
            next: None,
            addon: None,
        };
        let prefs = self.store.read(cx).player.clone();
        let mut mpv = match crate::player::start(&request, &prefs, None) {
            Ok(mpv) => mpv,
            Err(error) => {
                log::warn!("trailer player: {error:#}");
                return;
            }
        };
        let view = mpv.create_view();
        // SAFETY: a live NSView, retained for us by create_view and in no other hierarchy.
        let Ok(video) = (unsafe { gpui::NativeView::new(view.cast(), window, cx) }) else { return };
        video.set_background(gpui::black(), cx);
        let (wake, mut woken) = futures::channel::mpsc::unbounded::<()>();
        mpv.on_wakeup(Box::new(move || {
            let _ = wake.unbounded_send(());
        }));
        let events = cx.spawn(async move |this, cx| {
            use futures::StreamExt as _;
            while woken.next().await.is_some() {
                while woken.try_recv().is_ok() {}
                if this.update(cx, |this, cx| this.drain_trailer(cx)).is_err() {
                    return;
                }
            }
        });
        self.trailer.player = Some((mpv, video, events));
    }

    #[cfg(not(target_os = "macos"))]
    fn ensure_player(&mut self, _: &mut Window, _: &mut Context<Self>) {}

    /// Where the trailer leaving was, for when its card comes back (from the start again once it has ended).
    fn keep_position(&mut self) {
        let Some(id) = self.trailer.for_id.clone() else { return };
        let (position, duration) = (self.trailer.position, self.trailer.duration);
        if self.trailer.playing && position > 1. && (duration <= 0. || position < duration - 3.) {
            self.positions.insert(id, position);
        } else if self.trailer.playing {
            self.positions.remove(&id);
        }
    }

    /// The card in front changed: the trailer playing stops, the streams of the cards around it are looked for, and
    /// its trailer starts once the deck rests a moment (no loading while cards fly past).
    fn trailer_soon(&mut self, cx: &mut Context<Self>) {
        let wanted = self.current(cx).map(|p| p.id);
        if self.trailer.for_id == wanted && wanted.is_some() {
            return;
        }
        self.keep_position();
        let muted = self.trailer.muted;
        #[cfg(target_os = "macos")]
        let player = self.trailer.player.take();
        self.trailer = Trailer { muted, asked: Some(Instant::now()), ..Default::default() };
        #[cfg(target_os = "macos")]
        {
            self.trailer.player = player;
            if let Some((mpv, ..)) = &self.trailer.player {
                mpv.command_async(&["stop"]);
            }
        }
        if !self.visible || wanted.is_none() || !cfg!(target_os = "macos") {
            self._dwell = None;
            return;
        }
        self.prefetch_trailers(cx);
        self._dwell = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(350)).await;
            let _ = this.update(cx, |this, cx| this.start_trailer(cx));
        }));
    }

    /// The streams of the trailers around the card in front (the one before, it, the two after), found ahead.
    fn prefetch_trailers(&mut self, cx: &mut Context<Self>) {
        if !self.visible || !cfg!(target_os = "macos") {
            return;
        }
        let shown = self.shown(cx);
        let (from, to) = (self.index.saturating_sub(1), (self.index + 3).min(shown.len()));
        let trailers: Vec<crate::addon::Trailer> = shown
            .get(from..to)
            .unwrap_or_default()
            .iter()
            .filter_map(|(pick, _)| self.playable_trailer(&pick.id, cx))
            .collect();
        for trailer in trailers {
            self.resolve_trailer(trailer, cx);
        }
    }

    fn resolve_trailer(&mut self, trailer: crate::addon::Trailer, cx: &mut Context<Self>) {
        let key = trailer.yt_id.clone();
        if self.streams.get(&key).is_some_and(Resolved::fresh) || self.unplayable.contains(&key) || !self.resolving.insert(key.clone()) {
            return;
        }
        let page_url = trailer.url();
        let task = cx.background_spawn(async move { resolve(&page_url) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.resolving.remove(&key);
                match result {
                    Ok(resolved) => {
                        this.streams.insert(key.clone(), resolved);
                    }
                    Err(error) => {
                        // Blocked here, most often: the title's next trailer, if it has one, is tried instead.
                        log::warn!("trailer streams ({key}): {error:#}");
                        this.unplayable.insert(key.clone());
                    }
                }
                if this.trailer.awaiting.as_deref() == Some(key.as_str()) {
                    this.trailer.awaiting = None;
                    this.start_trailer(cx);
                }
                this.prefetch_trailers(cx);
            });
        })
        .detach();
    }

    /// A title's first trailer that plays here, from its details.
    fn playable_trailer(&self, id: &str, cx: &gpui::App) -> Option<crate::addon::Trailer> {
        self.store.read(cx).meta(id)?.trailer_streams.iter().find(|t| !self.unplayable.contains(&t.yt_id)).cloned()
    }

    /// The trailer of the card in front, from its details (fetched first if they are not here yet).
    fn trailer_of(&self, cx: &gpui::App) -> Option<(Pick, crate::addon::Trailer)> {
        let pick = self.current(cx)?;
        let trailer = self.playable_trailer(&pick.id, cx)?;
        Some((pick, trailer))
    }

    fn trailer_request(pick: &Pick, trailer: &crate::addon::Trailer) -> crate::details::PlayRequest {
        crate::details::PlayRequest {
            id: pick.id.clone(),
            kind: pick.kind.clone(),
            title: format!("{} · Trailer", pick.name),
            stream: crate::addon::Stream { url: Some(trailer.url()), ..Default::default() },
            subtitles: Vec::new(),
            start_ms: 0,
            art: None,
            trailer: true,
            episode: None,
            next: None,
            addon: None,
        }
    }

    /// Plays the trailer of the card in front: from its streams when they were found ahead, after them when they are
    /// being found, from its YouTube page when they cannot be.
    fn start_trailer(&mut self, cx: &mut Context<Self>) {
        if !self.visible || !cfg!(target_os = "macos") {
            return;
        }
        let Some((pick, trailer)) = self.trailer_of(cx) else {
            let Some(pick) = self.current(cx) else { return };
            if self.store.read(cx).meta(&pick.id).is_some() {
                // Its details are here and none of its trailers plays.
                self.trailer.for_id = Some(pick.id);
                self.trailer.loading = false;
                self.trailer.failed = true;
                cx.notify();
                return;
            }
            // No details yet: they are on their way, and this is asked again when they come.
            {
                self.store.update(cx, |s, cx| s.prefetch_meta(&pick.id, &pick.kind, cx));
                self._dwell = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(Duration::from_millis(700)).await;
                    let _ = this.update(cx, |this, cx| {
                        this.prefetch_trailers(cx);
                        this.start_trailer(cx);
                    });
                }));
            }
            return;
        };
        let key = trailer.yt_id.clone();
        self.trailer.key = Some(key.clone());
        self.trailer.for_id = Some(pick.id.clone());
        self.trailer.page_url = Some(trailer.url());
        self.trailer.loading = true;
        self.trailer.failed = false;
        match self.streams.get(&key).filter(|r| r.fresh()).cloned() {
            Some(resolved) => self.load_trailer(&pick, Some((key, resolved))),
            None => {
                self.trailer.awaiting = Some(key);
                self.resolve_trailer(trailer, cx);
            }
        }
        cx.notify();
    }

    /// Into the player: the streams found (video, and audio beside it) or the YouTube page; from where it was left.
    fn load_trailer(&mut self, pick: &Pick, resolved: Option<(String, Resolved)>) {
        #[cfg(target_os = "macos")]
        if let Some((mpv, ..)) = &self.trailer.player {
            let start = self.positions.get(&pick.id).map(|s| format!("{s:.1}")).unwrap_or_else(|| "none".into());
            mpv.set("start", &start);
            mpv.set("mute", if self.trailer.muted { "yes" } else { "no" });
            mpv.set("pause", "no");
            mpv.set("force-media-title", &format!("{} · Trailer", pick.name));
            // One by one: the addresses hold commas, which a list given whole would split at.
            mpv.command(&["change-list", "audio-files", "clr", ""]);
            match &resolved {
                Some((_, streams)) => {
                    if let Some(audio) = &streams.audio {
                        mpv.command(&["change-list", "audio-files", "append", audio]);
                    }
                    mpv.command_async(&["loadfile", &streams.video]);
                }
                None => {
                    if let Some(url) = &self.trailer.page_url {
                        mpv.command_async(&["loadfile", url]);
                    }
                }
            }
        }
        let _ = pick;
        self.trailer.direct = resolved.map(|(key, _)| key);
    }

    #[cfg(target_os = "macos")]
    fn drain_trailer(&mut self, cx: &mut Context<Self>) {
        use crate::mpv::{Event, Value};
        let Some((mpv, ..)) = &self.trailer.player else { return };
        let mut changed = false;
        let mut fallback = false;
        let mut next = false;
        while let Some(event) = mpv.next_event() {
            match event {
                Event::Property(name, Value::Double(t)) if name == "time-pos" => {
                    if t > 0.05 && self.trailer.loading {
                        self.trailer.playing = true;
                        self.trailer.loading = false;
                        if let Some(asked) = self.trailer.asked.take() {
                            let way = if self.trailer.direct.is_some() { "streams found ahead" } else { "its YouTube page" };
                            log::info!("trailer: first frame {} ms after its card came, from {way}", asked.elapsed().as_millis());
                        }
                    }
                    // A tenth of a second is enough for the bar; fewer redraws.
                    changed |= (t - self.trailer.position).abs() > 0.1;
                    self.trailer.position = t;
                }
                Event::Property(name, Value::Double(d)) if name == "duration" => {
                    self.trailer.duration = d;
                    changed = true;
                }
                Event::Property(name, Value::Flag(p)) if name == "pause" => {
                    self.trailer.paused = p;
                    changed = true;
                }
                Event::EndFile { error: Some(error), .. } if self.trailer.loading => {
                    if let Some(key) = self.trailer.direct.take() {
                        // The streams found would not play (gone stale, say): from the YouTube page this time.
                        log::warn!("trailer streams ({key}) did not play: {error}");
                        self.streams.remove(&key);
                        fallback = true;
                    } else if let Some(key) = self.trailer.key.take() {
                        // Not from its page either: the title's next trailer.
                        log::warn!("trailer {key} did not play: {error}");
                        self.unplayable.insert(key);
                        next = true;
                    } else {
                        self.trailer.loading = false;
                        self.trailer.failed = true;
                    }
                    changed = true;
                }
                _ => {}
            }
        }
        if fallback && let Some(pick) = self.current(cx) {
            self.load_trailer(&pick, None);
        }
        if next {
            self.start_trailer(cx);
        }
        if changed {
            cx.notify();
        }
    }

    fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        self.trailer.muted = !self.trailer.muted;
        #[cfg(target_os = "macos")]
        if let Some((mpv, ..)) = &self.trailer.player {
            mpv.set("mute", if self.trailer.muted { "yes" } else { "no" });
        }
        cx.notify();
    }

    fn toggle_pause(&mut self, cx: &mut Context<Self>) {
        #[cfg(target_os = "macos")]
        if let Some((mpv, ..)) = &self.trailer.player
            && self.trailer.playing
        {
            self.trailer.paused = !self.trailer.paused;
            mpv.set("pause", if self.trailer.paused { "yes" } else { "no" });
            // Played to its end: from the start again.
            if !self.trailer.paused && self.trailer.duration > 0. && self.trailer.position >= self.trailer.duration - 0.5 {
                mpv.command_async(&["seek", "0", "absolute"]);
            }
        }
        cx.notify();
    }

    /// A click on the trailer's bar: there, in the trailer.
    fn seek_to(&mut self, fraction: f32, cx: &mut Context<Self>) {
        #[cfg(target_os = "macos")]
        if let Some((mpv, ..)) = &self.trailer.player
            && self.trailer.duration > 0.
        {
            let to = (fraction.clamp(0., 1.) as f64 * self.trailer.duration).max(0.);
            mpv.command_async(&["seek", &format!("{to:.2}"), "absolute"]);
            self.trailer.position = to;
        }
        let _ = fraction;
        cx.notify();
    }

    /// The trailer in the full player.
    fn play_full(&mut self, cx: &mut Context<Self>) {
        let Some((pick, trailer)) = self.trailer_of(cx) else { return };
        let request = Self::trailer_request(&pick, &trailer);
        self.hidden();
        cx.emit(TonightEvent::Play(request));
    }

    // ---- Drawing ----

    /// Above the deck: what this is (a pill: the night, the picks, the hearts), and the genres to narrow it to.
    fn header(&self, all: &[Pick], cx: &mut Context<Self>) -> AnyElement {
        let night = self.store.read(cx).tonight_night.parse::<jiff::civil::Date>().ok();
        let weekday = night.map(|d| d.strftime("%A").to_string()).unwrap_or_else(|| "Tonight".into());
        let count = all.len();
        let liked = all.iter().filter(|p| p.verdict == Some(Verdict::Like)).count();
        let mut line = format!("{weekday} night");
        if count > 0 {
            line.push_str(&format!(" · {}", picks_label(count)));
        }
        if liked > 0 {
            line.push_str(&format!(" · {liked} liked"));
        }
        let genres = genre_counts(all);
        let chosen_genre = self.genre.clone();
        let chip = |id: gpui::ElementId, label: String, on: bool| {
            div()
                .id(id)
                .h(px(28.))
                .px(px(12.))
                .flex()
                .items_center()
                .rounded_full()
                .cursor_pointer()
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .when(on, |d| d.bg(ACCENT).text_color(ON_ACCENT))
                .when(!on, |d| d.bg(gpui::Rgba { r: 1., g: 1., b: 1., a: 0.08 }).text_color(TEXT2).hover(|s| s.bg(gpui::Rgba { r: 1., g: 1., b: 1., a: 0.14 }).text_color(TEXT)))
                .child(label)
        };
        let chips = (genres.len() > 1).then(|| {
            div()
                .flex()
                .flex_wrap()
                .justify_center()
                .gap(px(6.))
                .child(chip("tonight-genre-all".into(), format!("All {count}"), chosen_genre.is_none()).on_click(cx.listener(|this, _, window, cx| this.set_genre(None, window, cx))))
                .children(genres.into_iter().take(8).enumerate().map(|(i, (genre, n))| {
                    let on = chosen_genre.as_deref() == Some(genre.as_str());
                    let pick = genre.clone();
                    chip(("tonight-genre", i).into(), format!("{genre} {n}"), on).on_click(cx.listener(move |this, _, window, cx| {
                        let next = if this.genre.as_deref() == Some(pick.as_str()) { None } else { Some(pick.clone()) };
                        this.set_genre(next, window, cx);
                    }))
                }))
        });
        div()
            .flex_none()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(12.))
            .child(
                div()
                    .h(px(34.))
                    .px(px(14.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .rounded_full()
                    .bg(MENU)
                    .border_1()
                    .border_color(gpui::Rgba { r: 1., g: 1., b: 1., a: 0.08 })
                    .child(ui::icon("moon", 14., TEXT))
                    .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).text_color(TEXT).child("For tonight"))
                    .child(div().text_size(px(14.)).text_color(TEXT2).child(line)),
            )
            .children(chips)
            .into_any_element()
    }

    fn empty(&self) -> AnyElement {
        div()
            .w(px(460.))
            .p(px(32.))
            .rounded(px(20.))
            .bg(MENU)
            .shadow_lg()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(12.))
            .child(ui::icon("moon", 40., TEXT3))
            .child(div().text_size(px(18.)).font_weight(FontWeight::SEMIBOLD).text_color(TEXT).child("Nothing picked yet"))
            .child(
                div()
                    .max_w(px(460.))
                    .text_center()
                    .text_size(px(15.))
                    .line_height(px(22.))
                    .text_color(TEXT3)
                    .child("While you browse, press T on a poster, or click the moon on it, to keep it for tonight. Your picks wait here until 5 in the morning."),
            )
            .into_any_element()
    }

    /// The deck: the card in front, the next ones stacked behind it, and the ones gone thrown off to the side they went
    /// (a heart to the right, the rest to the left).
    fn deck(&mut self, shown: &[(Pick, Option<Rating>)], card_w: f32, card_h: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let count = shown.len();
        let position = self.deck.step(self.index as f32, 14., window) - self.drag / (card_w * THROW);
        let scale = window.scale_factor();
        let liked = shown.iter().filter(|(p, _)| p.verdict == Some(Verdict::Like)).count();
        let mut behind: Vec<(f32, AnyElement)> = Vec::new();
        let mut gone: Vec<AnyElement> = Vec::new();
        for i in 0..=count {
            let s = i as f32 - position;
            if !(-1.2..3.).contains(&s) {
                continue;
            }
            let verdict = shown.get(i).and_then(|(p, _)| p.verdict);
            let (x, size, opacity) = if s >= 0. {
                (s * 30., 1. - 0.07 * s, (1. - 0.3 * s).clamp(0., 1.))
            } else {
                let side = if verdict == Some(Verdict::Like) { -1. } else { 1. };
                (s * card_w * THROW * side, 1., (1. + s * 0.85).clamp(0., 1.))
            };
            let (w, h) = (card_w * size, card_h * size);
            let card = div()
                .absolute()
                .left(px(x))
                .top(px((card_h - h) / 2.))
                .w(px(w))
                .h(px(h))
                .rounded(px(22.))
                .overflow_hidden()
                .bg(PLACEHOLDER_TILE)
                .shadow_lg()
                .opacity(opacity);
            let card = match shown.get(i) {
                Some((pick, _)) => {
                    let art = pick.poster.as_deref().or(pick.background.as_deref());
                    let image = art.and_then(|u| images::get(u, (card_w * scale) as u32, cx));
                    card.child(div().absolute().inset_0().when_some(image, |d, image| {
                        d.child(img(ImageSource::Render(image)).size_full().object_fit(ObjectFit::Cover))
                    }))
                    .when(verdict == Some(Verdict::Pass), |d| d.child(div().absolute().inset_0().bg(gpui::Rgba { r: 0., g: 0., b: 0., a: 0.5 })))
                    .when_some(verdict, |d, v| {
                        let (color, label, icon) = match v {
                            Verdict::Like => (LIKE, "LIKED", "heart"),
                            Verdict::Pass => (PASS, "PASS", "close"),
                        };
                        d.child(
                            div()
                                .absolute()
                                .top(px(16.))
                                .left(px(16.))
                                .h(px(34.))
                                .px(px(12.))
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .rounded(px(10.))
                                .border_2()
                                .border_color(color)
                                .bg(gpui::Rgba { r: 0., g: 0., b: 0., a: 0.55 })
                                .text_size(px(15.))
                                .font_weight(FontWeight::BLACK)
                                .text_color(color)
                                .child(ui::icon(icon, 16., color))
                                .child(label),
                        )
                    })
                }
                // One past the last: what the review came to.
                None => card.bg(CHIP).flex().flex_col().items_center().justify_center().gap(px(10.)).p(px(24.))
                    .child(ui::icon("heart", 46., if liked > 0 { LIKE } else { TEXT3 }))
                    .child(div().text_size(px(26.)).font_weight(FontWeight::BOLD).text_color(TEXT).child(if liked == 0 { "No hearts yet".to_string() } else if liked == 1 { "1 liked".to_string() } else { format!("{liked} liked") }))
                    .child(div().text_center().text_size(px(14.)).line_height(px(20.)).text_color(TEXT2).child("That's every pick. Your shortlist is on the right.")),
            };
            if s >= 0. {
                behind.push((s, card.into_any_element()));
            } else {
                gone.push(card.into_any_element());
            }
        }
        // The farthest back first; the ones leaving over everything.
        behind.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut layers: Vec<AnyElement> = behind.into_iter().map(|(_, e)| e).collect();
        layers.extend(gone);
        div()
            .id("tonight-deck")
            .relative()
            .flex_none()
            .w(px(card_w + 60.))
            .h(px(card_h))
            .cursor_pointer()
            .on_scroll(cx.listener(|this, event: &ScrollEvent, window, cx| this.swipe(event, window, cx)))
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(pick) = this.current(cx) {
                    cx.emit(TonightEvent::Open(pick.preview()));
                }
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(|this, _, _, cx| {
                if let Some(pick) = this.current(cx) {
                    cx.emit(TonightEvent::Actions(pick.preview()));
                }
            }))
            .children(layers)
            .into_any_element()
    }

    /// Under the deck: pass, back, forward, heart; and a dot for every card, coloured by what was said of it.
    fn controls(&self, shown: &[(Pick, Option<Rating>)], cx: &mut Context<Self>) -> AnyElement {
        let current = shown.get(self.index).and_then(|(p, _)| p.verdict);
        let at_end = self.index >= shown.len();
        let round = |id: &'static str, icon: &'static str, size: f32, color: gpui::Rgba, filled: bool, hint: &'static str| {
            div()
                .id(id)
                .size(px(size))
                .flex_none()
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .border_2()
                .border_color(gpui::Rgba { a: 0.5, ..color })
                .when(filled, |d| d.bg(color))
                .when(!filled, |d| d.bg(CHIP).hover(|s| s.bg(CHIP_HOVER)))
                .tooltip(ui::tooltip(hint))
                .child(ui::icon(icon, size * 0.42, if filled { ON_ACCENT } else { color }))
        };
        let white = gpui::Rgba { r: 1., g: 1., b: 1., a: 1. };
        let dots = shown.iter().enumerate().map(|(i, (p, _))| {
            let on = i == self.index;
            let color = match p.verdict {
                Some(Verdict::Like) => LIKE,
                Some(Verdict::Pass) => gpui::Rgba { a: 0.55, ..PASS },
                None => gpui::Rgba { r: 1., g: 1., b: 1., a: if on { 0.95 } else { 0.25 } },
            };
            div()
                .id(("tonight-dot", i))
                .h(px(8.))
                .w(px(if on { 22. } else { 8. }))
                .rounded_full()
                .bg(color)
                .when(on && p.verdict.is_some(), |d| d.border_1().border_color(white))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, window, cx| this.go(i, window, cx)))
        });
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(16.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(18.))
                    .child(
                        round("tonight-pass", "close", 58., PASS, current == Some(Verdict::Pass), "Pass · ↓")
                            .when(at_end, |d| d.opacity(0.3))
                            .on_click(cx.listener(|this, _, window, cx| this.judge(Verdict::Pass, window, cx))),
                    )
                    .child(round("tonight-back", "back", 44., white, false, "Back · ←").on_click(cx.listener(|this, _, window, cx| this.go(this.index.saturating_sub(1), window, cx))))
                    .child(round("tonight-next", "next", 44., white, false, "Next · →").on_click(cx.listener(|this, _, window, cx| this.go(this.index + 1, window, cx))))
                    .child(
                        round("tonight-like", "heart", 58., LIKE, current == Some(Verdict::Like), "Heart · ↑")
                            .when(at_end, |d| d.opacity(0.3))
                            .on_click(cx.listener(|this, _, window, cx| this.judge(Verdict::Like, window, cx))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .children(dots)
                    .child(
                        div()
                            .id("tonight-dot-end")
                            .ml(px(4.))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, window, cx| this.go(usize::MAX, window, cx)))
                            .child(ui::icon("heart", 12., if at_end { TEXT } else { TEXT3 })),
                    ),
            )
            .into_any_element()
    }

    /// The trailer's box: the video (on the Mac) under its picture until frames come, with its state and buttons.
    fn trailer_box(&self, pick: &Pick, width: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let height = width * 9. / 16.;
        let meta = self.store.read(cx).meta(&pick.id).cloned();
        let trailer = self.playable_trailer(&pick.id, cx);
        let had_trailers = meta.as_ref().is_some_and(|m| !m.trailer_streams.is_empty());
        let here = self.trailer.for_id.as_deref() == Some(pick.id.as_str());
        let playing = here && self.trailer.playing;
        let cover_url = trailer.as_ref().map(|t| t.thumbnail()).or_else(|| pick.background.clone()).or_else(|| pick.poster.clone());
        let cover = cover_url.and_then(|u| images::get(&u, (width * window.scale_factor()) as u32, cx));
        #[cfg(target_os = "macos")]
        let video = self.trailer.player.as_ref().filter(|_| here).map(|(_, video, _)| video.clone());
        #[cfg(not(target_os = "macos"))]
        let video: Option<gpui::NativeView> = None;
        let status: Option<&str> = if trailer.is_none() {
            Some(if meta.is_none() {
                "Looking for the trailer…"
            } else if had_trailers {
                "Its trailers don't play here"
            } else {
                "No trailer"
            })
        } else if here && self.trailer.failed {
            Some("The trailer did not play")
        } else if !playing && cfg!(target_os = "macos") {
            Some("Trailer starting…")
        } else {
            None
        };
        let has_trailer = trailer.is_some();
        div()
            .relative()
            .w_full()
            .h(px(height))
            .flex_none()
            .rounded(px(12.))
            .overflow_hidden()
            .bg(gpui::black())
            .children(video.map(|v| div().absolute().inset_0().child(v)))
            .when(!playing, |d| {
                d.child(div().absolute().inset_0().bg(PLACEHOLDER_TILE).when_some(cover, |d, image| {
                    d.child(img(ImageSource::Render(image)).size_full().object_fit(ObjectFit::Cover))
                }))
            })
            // Over the video, so a click is Kinora's (the video never takes the keyboard): pause or play.
            .child(
                div()
                    .id("trailer-surface")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .when(has_trailer, |d| d.cursor_pointer())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if cfg!(target_os = "macos") {
                            this.toggle_pause(cx);
                        } else {
                            this.play_full(cx);
                        }
                    })),
            )
            .when_some(status, |d, status| {
                d.child(
                    div()
                        .absolute()
                        .top(px(12.))
                        .left(px(12.))
                        .h(px(28.))
                        .px(px(10.))
                        .flex()
                        .items_center()
                        .rounded(px(8.))
                        .bg(gpui::Rgba { r: 0., g: 0., b: 0., a: 0.7 })
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(TEXT2)
                        .child(status),
                )
            })
            .when(has_trailer, |d| d.child(self.trailer_bar(playing, width, cx)))
            .into_any_element()
    }

    /// The trailer's controls along its bottom: play or pause, where it is (click to go there), its time, sound, and
    /// the full player.
    fn trailer_bar(&self, playing: bool, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let muted = self.trailer.muted;
        let paused = self.trailer.paused;
        let (position, duration) = (self.trailer.position, self.trailer.duration);
        let fraction = if playing && duration > 0. { (position / duration).clamp(0., 1.) as f32 } else { 0. };
        let clock = |s: f64| {
            let s = s.max(0.) as i64;
            format!("{}:{:02}", s / 60, s % 60)
        };
        let button = |id: &'static str, icon: &'static str, tip: &'static str| {
            div()
                .id(id)
                .flex_none()
                .size(px(32.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|s| s.bg(gpui::Rgba { r: 1., g: 1., b: 1., a: 0.14 }))
                .tooltip(ui::tooltip(tip))
                .child(ui::icon(icon, 16., TEXT))
        };
        let mac = cfg!(target_os = "macos");
        // The bar's track spans the box less the buttons and the time on each side.
        let track_width = (width - 24. - 32. * 3. - 8. * 4. - 84.).max(60.);
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .h(px(52.))
            .px(px(12.))
            .flex()
            .items_center()
            .gap(px(8.))
            .bg(gpui::linear_gradient(
                0.,
                gpui::linear_color_stop(gpui::Rgba { r: 0., g: 0., b: 0., a: 0.75 }, 0.),
                gpui::linear_color_stop(gpui::Rgba { r: 0., g: 0., b: 0., a: 0. }, 1.),
            ))
            .when(mac, |d| {
                d.child(
                    button("trailer-pause", if paused || !playing { "play" } else { "pause" }, if paused { "Play · Space" } else { "Pause · Space" })
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_pause(cx))),
                )
                .child(
                    div()
                        .id("trailer-track")
                        .flex_none()
                        .w(px(track_width))
                        .h(px(20.))
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .relative()
                        .on_mouse_down(MouseButton::Left, cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            if let Some((left, width)) = this.track.get()
                                && width > 0.
                            {
                                this.seek_to((f32::from(event.position.x) - left) / width, cx);
                            }
                        }))
                        // Where the track is on screen, for a click on it.
                        .child({
                            let track = self.track.clone();
                            gpui::canvas(
                                move |bounds, _, _| track.set(Some((f32::from(bounds.left()), f32::from(bounds.size.width)))),
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .size_full()
                        })
                        .child(
                            div()
                                .w_full()
                                .h(px(4.))
                                .rounded_full()
                                .bg(gpui::Rgba { r: 1., g: 1., b: 1., a: 0.3 })
                                .child(div().h_full().w(gpui::relative(fraction)).rounded_full().bg(ACCENT)),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .w(px(84.))
                        .text_size(px(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(TEXT2)
                        .child(if duration > 0. { format!("{} / {}", clock(position), clock(duration)) } else { String::new() }),
                )
                .child(
                    button("trailer-mute", if muted { "mute" } else { "volume" }, if muted { "Sound on · M" } else { "Mute · M" })
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_mute(cx))),
                )
            })
            .when(!mac, |d| d.child(div().flex_1()))
            .child(
                button("trailer-full", if mac { "fullscreen" } else { "play" }, "Watch the trailer in the player")
                    .on_click(cx.listener(|this, _, _, cx| this.play_full(cx))),
            )
            .into_any_element()
    }

    /// The right side: everything about the card in front.
    fn about(&self, pick: &Pick, rating: Option<Rating>, top: bool, width: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let meta = self.store.read(cx).meta(&pick.id).cloned();
        let facts: Vec<String> =
            [pick.year.clone(), pick.runtime.as_deref().map(runtime), Some(label_for_kind(&pick.kind).to_string())].into_iter().flatten().collect();
        let directors = meta.as_ref().map(|m| m.director.iter().take(2).cloned().collect::<Vec<_>>().join(", ")).filter(|s| !s.is_empty());
        let cast = meta.as_ref().map(|m| m.cast.iter().take(4).cloned().collect::<Vec<_>>().join(", ")).filter(|s| !s.is_empty());
        let credit = |label: &'static str, names: String| {
            div().flex().gap(px(10.)).text_size(px(14.)).child(div().flex_none().w(px(72.)).text_color(TEXT3).child(label)).child(div().text_color(TEXT2).child(names))
        };
        let liked = pick.verdict == Some(Verdict::Like);
        let preview = pick.preview();
        // The trailer stays put at the top; what is said of the title scrolls under it when it is long.
        let trailer = self.trailer_box(pick, width, window, cx);
        let body = div()
            .id("tonight-about")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(14.))
            .pb(px(24.))
            .child(
                div()
                    .pt(px(4.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(div().min_w_0().truncate().text_size(px(28.)).font_weight(FontWeight::BOLD).text_color(TEXT).child(pick.name.clone()))
                    .when(top, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .px(px(8.))
                                .py(px(3.))
                                .rounded(px(6.))
                                .bg(ACCENT)
                                .text_size(px(11.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(ON_ACCENT)
                                .child("TOP PICK"),
                        )
                    }),
            )
            .child(match rating {
                Some(r) => div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .px(px(6.))
                            .py(px(2.))
                            .rounded(px(5.))
                            .bg(gpui::Rgba { r: 0.96, g: 0.77, b: 0.09, a: 1. })
                            .text_size(px(13.))
                            .font_weight(FontWeight::BLACK)
                            .text_color(gpui::black())
                            .child("IMDb"),
                    )
                    .child(div().text_size(px(30.)).font_weight(FontWeight::BOLD).text_color(TEXT).child(r.score()))
                    .when(r.votes > 0, |d| d.child(div().pt(px(6.)).text_size(px(14.)).text_color(TEXT2).child(format!("{} ratings", thousands(r.votes))))),
                None => div().text_size(px(14.)).text_color(TEXT3).child("Not rated on IMDb yet"),
            })
            .child(div().text_size(px(14.5)).text_color(TEXT2).child(facts.join(" · ")))
            .when(!pick.genres.is_empty(), |d| {
                d.child(div().flex().flex_wrap().gap(px(6.)).children(pick.genres.iter().map(|g| {
                    div()
                        .h(px(26.))
                        .px(px(11.))
                        .flex()
                        .items_center()
                        .rounded_full()
                        .border_1()
                        .border_color(gpui::Rgba { r: 1., g: 1., b: 1., a: 0.16 })
                        .text_size(px(13.))
                        .text_color(TEXT2)
                        .child(g.clone())
                })))
            })
            .when_some(pick.description.as_deref().and_then(story), |d, text| {
                d.child(div().text_size(px(15.)).line_height(px(23.)).text_color(TEXT2).child(text))
            })
            .when(directors.is_some() || cast.is_some(), |d| {
                d.child(div().flex().flex_col().gap(px(6.)).children(directors.map(|n| credit("Director", n))).children(cast.map(|n| credit("Starring", n))))
            })
            .child(
                div()
                    .pt(px(6.))
                    .flex()
                    .gap(px(10.))
                    .child(
                        ui::button("tonight-watch", "Watch", true)
                            .child(ui::key_hint("⏎"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.hidden();
                                cx.emit(TonightEvent::Open(preview.clone()));
                            })),
                    )
                    .child(
                        ui::button("tonight-heart", if liked { "Liked" } else { "Heart" }, false)
                            .child(ui::icon("heart", 16., if liked { LIKE } else { TEXT }))
                            .on_click(cx.listener(|this, _, window, cx| this.judge(Verdict::Like, window, cx))),
                    )
                    .child(
                        ui::button("tonight-remove", "Remove", false)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.remove_current(window, cx);
                            })),
                    ),
            );
        div().w(px(width)).h_full().flex().flex_col().gap(px(18.)).child(trailer).child(body).into_any_element()
    }

    /// Past the last card: the ones with a heart, best first, to choose the night's from.
    fn shortlist(&self, shown: &[(Pick, Option<Rating>)], width: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let liked: Vec<(usize, Pick, Option<Rating>)> =
            shown.iter().enumerate().filter(|(_, (p, _))| p.verdict == Some(Verdict::Like)).map(|(i, (p, r))| (i, p.clone(), *r)).collect();
        let scale = window.scale_factor();
        let rows: Vec<AnyElement> = liked
            .into_iter()
            .enumerate()
            .map(|(n, (_, pick, rating))| {
                let image = pick.background.as_deref().or(pick.poster.as_deref()).and_then(|u| images::get(u, (150. * scale) as u32, cx));
                let preview = pick.preview();
                let facts: Vec<String> = [pick.year.clone(), pick.runtime.as_deref().map(runtime)].into_iter().flatten().collect();
                div()
                    .id(("shortlist", n))
                    .flex()
                    .items_center()
                    .gap(px(16.))
                    .p(px(10.))
                    .rounded(px(16.))
                    .bg(CHIP)
                    .cursor_pointer()
                    .hover(|s| s.bg(CHIP_HOVER))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.hidden();
                        cx.emit(TonightEvent::Open(preview.clone()));
                    }))
                    .child(
                        div()
                            .flex_none()
                            .w(px(150.))
                            .h(px(84.))
                            .rounded(px(10.))
                            .overflow_hidden()
                            .bg(PLACEHOLDER_TILE)
                            .when_some(image, |d, image| d.child(img(ImageSource::Render(image)).size_full().object_fit(ObjectFit::Cover))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .when(n == 0, |d| d.child(ui::icon("heart", 15., LIKE)))
                                    .child(div().min_w_0().truncate().text_size(px(18.)).font_weight(FontWeight::BOLD).text_color(TEXT).child(pick.name.clone())),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(10.))
                                    .children(rating.map(|r| ui::imdb_badge(&r, 0.9).flex_none()))
                                    .child(div().min_w_0().truncate().text_size(px(13.)).text_color(TEXT2).child(
                                        facts.into_iter().chain(pick.genres.iter().take(2).cloned()).collect::<Vec<_>>().join(" · "),
                                    )),
                            ),
                    )
                    .into_any_element()
            })
            .collect();
        let empty = rows.is_empty();
        div()
            .id("tonight-shortlist")
            .w(px(width))
            .h_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(div().text_size(px(28.)).font_weight(FontWeight::BOLD).text_color(TEXT).child("Tonight's shortlist"))
            .child(div().pb(px(6.)).text_size(px(15.)).text_color(TEXT2).child(if empty {
                "Nothing has a heart yet. Go back with ← and press ↑ on the ones you'd watch.".to_string()
            } else {
                "Best first. Click one to watch it.".to_string()
            }))
            .children(rows)
            .child(
                div().pt(px(8.)).flex().child(
                    ui::button("tonight-again", "Review again", false).on_click(cx.listener(|this, _, window, cx| this.go(0, window, cx))),
                ),
            )
            .into_any_element()
    }
}

impl Render for TonightPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let all: Vec<Pick> = ranked(self.store.read(cx)).into_iter().map(|(p, _)| p).collect();
        if self.genre.as_ref().is_some_and(|g| !all.iter().any(|p| p.genres.contains(g))) {
            self.genre = None;
        }
        let shown = self.shown(cx);
        self.index = self.index.min(shown.len());
        let header = self.header(&all, cx);
        // Everything floats in the middle of the dimmed window; a click on what floats stays here, a click around it
        // closes the review (the overlay's own business).
        let stage = div().size_full().flex().flex_col().items_center().justify_center().gap(px(22.)).px(px(PAD));
        if shown.is_empty() {
            return stage.child(div().on_mouse_down(MouseButton::Left, ui::stop).flex().flex_col().items_center().gap(px(22.)).child(header).child(self.empty()));
        }
        // The deck takes the height the window gives it; the card beside it, what is left of the width.
        let viewport = window.viewport_size();
        let (vw, vh) = (f32::from(viewport.width), f32::from(viewport.height));
        let header_height = if genre_counts(&all).len() > 1 { 74. } else { 34. };
        const CONTROLS: f32 = 112.;
        let mut card_h = (vh - 90. - header_height - CONTROLS - 40.).clamp(260., 560.);
        let mut card_w = card_h * 2. / 3.;
        let panel_w = (vw - PAD * 2. - (card_w + 60.) - 48.).min(560.);
        if panel_w < 360. {
            card_w = (card_w - (360. - panel_w)).max(180.);
            card_h = card_w * 1.5;
        }
        let panel_w = panel_w.max(360.);
        let panel_h = card_h + CONTROLS;
        self.card_width = card_w;
        let many = shown.len() > 1 && self.genre.is_none();
        let deck = self.deck(&shown, card_w, card_h, window, cx);
        let controls = self.controls(&shown, cx);
        let inner = panel_w - 32.;
        let side = match shown.get(self.index) {
            Some((pick, rating)) => self.about(pick, *rating, many && self.index == 0 && rating.is_some(), inner, window, cx),
            None => self.shortlist(&shown, inner, window, cx),
        };
        stage.child(div().on_mouse_down(MouseButton::Left, ui::stop).child(header)).child(
            div()
                .on_mouse_down(MouseButton::Left, ui::stop)
                .flex()
                .items_start()
                .gap(px(48.))
                .child(div().flex_none().flex().flex_col().items_center().gap(px(20.)).child(deck).child(controls))
                .child(
                    div()
                        .flex_none()
                        .w(px(panel_w))
                        .h(px(panel_h))
                        .p(px(16.))
                        .rounded(px(22.))
                        .bg(MENU)
                        .border_1()
                        .border_color(gpui::Rgba { r: 1., g: 1., b: 1., a: 0.07 })
                        .shadow_lg()
                        .overflow_hidden()
                        .child(side),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_night_ends_at_five() {
        let at = |s: &str| night_of(&s.parse::<jiff::ZonedDateTime>().unwrap());
        assert_eq!(at("2026-12-20T21:30[America/Santo_Domingo]"), "2026-12-20");
        assert_eq!(at("2026-12-21T01:15[America/Santo_Domingo]"), "2026-12-20");
        assert_eq!(at("2026-12-21T04:59[America/Santo_Domingo]"), "2026-12-20");
        assert_eq!(at("2026-12-21T05:00[America/Santo_Domingo]"), "2026-12-21");
        assert_eq!(at("2026-12-20T09:00[America/Santo_Domingo]"), "2026-12-20");
    }

    #[test]
    fn many_votes_outrank_a_few() {
        let r = |tenths, votes| Some(Rating { tenths, votes });
        assert!(standing(r(81, 800_000)) > standing(r(84, 300)));
        assert!(standing(r(84, 300_000)) > standing(r(81, 800_000)));
        assert!(standing(r(50, 10)) > standing(None));
    }

    #[test]
    fn reads_numbers_and_lengths() {
        assert_eq!(thousands(812_431), "812,431");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1_000), "1,000");
        assert_eq!(runtime("124 min"), "2h 4m");
        assert_eq!(runtime("90 min"), "1h 30m");
        assert_eq!(runtime("45min"), "45m");
        assert_eq!(runtime("2h13min"), "2h 13m");
        assert_eq!(runtime("2h 4min"), "2h 4m");
        assert_eq!(runtime("1h"), "1h");
        assert_eq!(runtime("N/A"), "N/A");
        assert_eq!(story("A father hunts.\n\n[Meta provided by TMDB]").as_deref(), Some("A father hunts."));
        assert_eq!(story("One.\n\nTwo [and more].\n\n[Meta provided by TMDB]").as_deref(), Some("One.\n\nTwo [and more]."));
        assert_eq!(story("[Meta provided by TMDB]"), None);
    }

    #[test]
    fn reads_what_yt_dlp_printed() {
        let printed = "https://rr1.googlevideo.com/videoplayback?expire=1797822476&ei=x&sparams=expire,ei\nhttps://rr1.googlevideo.com/videoplayback?expire=1797822476&itag=251\n";
        let r = parse_resolved(printed, 1_797_800_000).unwrap();
        assert!(r.video.contains("sparams=expire,ei"));
        assert!(r.audio.as_deref().unwrap().contains("itag=251"));
        assert_eq!(r.until, 1_797_822_476 - 600);
        let r = parse_resolved("https://example.com/a/expire/1797822476/b.m3u8", 0).unwrap();
        assert_eq!((r.audio, r.until), (None, 1_797_821_876));
        assert_eq!(parse_resolved("https://example.com/x", 100).unwrap().until, 100 + 4 * 3600);
        assert!(parse_resolved("ERROR: nothing", 0).is_none());
    }

    #[test]
    fn verdicts_read_back() {
        let pick = Pick { verdict: Some(Verdict::Like), ..Default::default() };
        let text = serde_json::to_string(&pick).unwrap();
        assert!(text.contains("\"verdict\":\"like\""));
        let back: Pick = serde_json::from_str(&text).unwrap();
        assert_eq!(back.verdict, Some(Verdict::Like));
        let old: Pick = serde_json::from_str(r#"{"id":"tt1","kind":"movie","name":"A"}"#).unwrap();
        assert_eq!(old.verdict, None);
    }

    #[test]
    fn genres_most_common_first() {
        let pick = |genres: &[&str]| Pick { genres: genres.iter().map(|g| g.to_string()).collect(), ..Default::default() };
        let counts = genre_counts(&[pick(&["Drama", "Thriller"]), pick(&["Thriller", "Crime"]), pick(&["Crime", "Thriller"])]);
        assert_eq!(counts, vec![("Thriller".into(), 3), ("Crime".into(), 2), ("Drama".into(), 1)]);
    }
}
