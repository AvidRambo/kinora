//! The library: what you added or started, as a grid you can filter (all, movies, series) and move through with the
//! keyboard, like Home's.

use gpui::{
    AnyElement, Context, Entity, EventEmitter, FontWeight, ListAlignment, ListState, Window, div, list, prelude::*, px,
};

use crate::{
    account::LibraryItem,
    addon::MetaPreview,
    grid::{self, Glide, Move},
    images,
    store::{Store, StoreEvent},
    theme::*,
    ui,
};

pub enum LibraryEvent {
    Open(MetaPreview),
    /// A right click: the title's actions.
    Actions(MetaPreview),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    All,
    Movies,
    Series,
}

const GAP: f32 = 20.;
const PAD: f32 = 44.;
const MIN_TILE: f32 = 170.;

pub struct Library {
    store: Entity<Store>,
    list: ListState,
    filter: Filter,
    items: Vec<LibraryItem>,
    chosen: Option<usize>,
    glide: Glide,
    shown: (usize, usize),
    _dwell: Option<gpui::Task<()>>,
    _subscription: gpui::Subscription,
}

impl EventEmitter<LibraryEvent> for Library {}

impl Library {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.subscribe(&store, |this, _, event, cx| {
            if let StoreEvent::Changed = event {
                this.refresh(cx);
            }
        });
        let mut this = Library {
            store,
            list: ListState::new(1, ListAlignment::Top, px(800.)),
            filter: Filter::All,
            items: Vec::new(),
            chosen: None,
            glide: Glide::default(),
            shown: (0, 0),
            _dwell: None,
            _subscription: subscription,
        };
        this.refresh(cx);
        this
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let filter = self.filter;
        let mut items: Vec<LibraryItem> = self
            .store
            .read(cx)
            .library
            .values()
            .filter(|i| match filter {
                Filter::All => true,
                Filter::Movies => i.content_type == "movie",
                Filter::Series => i.content_type == "series",
            })
            .cloned()
            .collect();
        items.sort_by(|a, b| b.added_at.cmp(&a.added_at).then_with(|| a.name.cmp(&b.name)));
        self.items = items;
        if self.chosen.is_some_and(|c| c >= self.items.len()) {
            self.chosen = self.items.len().checked_sub(1);
        }
        cx.notify();
    }

    fn set_filter(&mut self, filter: Filter, cx: &mut Context<Self>) {
        self.filter = filter;
        self.chosen = None;
        self.refresh(cx);
        self.list.scroll_to(gpui::ListOffset { item_ix: 0, offset_in_item: px(0.) });
    }

    fn preview(item: &LibraryItem) -> MetaPreview {
        MetaPreview {
            id: item.content_id.clone(),
            kind: item.content_type.clone(),
            name: item.name.clone().unwrap_or_default(),
            poster: item.poster.clone(),
            background: item.background.clone(),
            release_info: item.release_info.clone(),
            year: None,
            imdb_rating: None,
        }
    }

    /// The poster the keyboard or the pointer has chosen.
    pub fn chosen_preview(&self) -> Option<MetaPreview> {
        self.chosen.and_then(|i| self.items.get(i)).map(Self::preview)
    }

    /// An arrow, Enter or Escape here. True when used.
    pub fn navigate(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let count = self.items.len();
        let columns = self.shown.1.max(1);
        match key {
            "escape" => return self.chosen.take().map(|_| cx.notify()).is_some(),
            "enter" => {
                let Some(item) = self.chosen.and_then(|i| self.items.get(i)) else { return false };
                cx.emit(LibraryEvent::Open(Self::preview(item)));
                return true;
            }
            _ => {}
        }
        let Some(movement) = Move::from_key(key) else { return false };
        if count == 0 {
            return true;
        }
        let next = match self.chosen {
            None => 0,
            Some(i) => grid::step(i, count, columns, movement).unwrap_or(i),
        };
        if self.chosen != Some(next) {
            self.chosen = Some(next);
            self.dwell(cx);
            self.glide.reveal(&self.list, 1 + next / columns, 28.);
            cx.notify();
        }
        true
    }

    /// As on Home: the poster rested on is fetched ahead.
    fn dwell(&mut self, cx: &mut Context<Self>) {
        let Some(item) = self.chosen.and_then(|i| self.items.get(i)) else { return };
        let (id, kind) = (item.content_id.clone(), item.content_type.clone());
        let store = self.store.clone();
        self._dwell = Some(cx.spawn(async move |_, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(120)).await;
            store.update(cx, |s, cx| s.prefetch_meta(&id, &kind, cx));
            cx.background_executor().timer(std::time::Duration::from_millis(380)).await;
            store.update(cx, |s, cx| s.prefetch_streams(&id, &kind, cx));
        }));
    }

    fn geometry(window: &Window) -> (usize, f32) {
        let width = f32::from(window.viewport_size().width) - PAD * 2.;
        let columns = (((width + GAP) / (MIN_TILE + GAP)).floor() as usize).max(2);
        let tile = (width - GAP * (columns as f32 - 1.)) / columns as f32;
        (columns, tile)
    }

    fn header(&self, cx: &mut Context<Self>) -> AnyElement {
        let store = self.store.read(cx);
        let counts = (
            store.library.len(),
            store.library.values().filter(|i| i.content_type == "movie").count(),
            store.library.values().filter(|i| i.content_type == "series").count(),
        );
        let filter = self.filter;
        div()
            .px(px(PAD))
            .pt(px(24.))
            .pb(px(20.))
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(18.))
                    .child(div().text_size(px(34.)).font_weight(FontWeight::BOLD).text_color(TEXT).child("Library"))
                    .child(div().flex().gap(px(8.)).children(
                        [(Filter::All, "All", counts.0), (Filter::Movies, "Movies", counts.1), (Filter::Series, "Series", counts.2)]
                            .into_iter()
                            .enumerate()
                            .map(|(i, (f, label, n))| {
                                ui::button(("library-filter", i), format!("{label}  {n}"), filter == f)
                                    .h(px(34.))
                                    .px(px(14.))
                                    .text_size(px(14.))
                                    .on_click(cx.listener(move |this, _, _, cx| this.set_filter(f, cx)))
                            }),
                    )),
            )
            .when(self.items.is_empty(), |d| {
                d.child(div().text_size(px(15.)).text_color(TEXT3).child("What you add or start watching shows up here."))
            })
            .into_any_element()
    }

    fn row(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (columns, tile) = Self::geometry(window);
        let pixels = (tile * window.scale_factor()).ceil() as u32;
        let start = row * columns;
        let end = (start + columns).min(self.items.len());
        let mut tiles: Vec<AnyElement> = Vec::new();
        for index in start..end {
            let item = self.items[index].clone();
            let (watched, progress, rating) = {
                let store = self.store.read(cx);
                let baked = item.poster.as_deref().is_some_and(ui::poster_has_ratings);
                (
                    store.is_watched(&item.content_id),
                    store.progress_of(&item.content_id).map(|p| p.fraction()),
                    (!baked).then(|| store.rating(&item.content_id)).flatten(),
                )
            };
            let image = item.poster.as_ref().and_then(|u| images::get(u, pixels, cx));
            let year = item.release_info.as_ref().map(|r| r.chars().take(4).collect::<String>());
            let preview = Self::preview(&item);
            tiles.push(
                grid::poster(
                    ("library", index),
                    grid::Tile {
                        width: tile,
                        image,
                        title: item.name.clone().unwrap_or_default(),
                        subtitle: year,
                        watched,
                        progress,
                        rating,
                        chosen: self.chosen == Some(index),
                        tonight: Some(grid::TonightMark {
                            picked: self.store.read(cx).in_tonight(&item.content_id),
                            toggle: {
                                let (store, preview) = (self.store.clone(), preview.clone());
                                std::rc::Rc::new(move |_, cx| store.update(cx, |s, cx| s.toggle_tonight(&preview, cx)))
                            },
                        }),
                    },
                )
                .on_mouse_move(cx.listener(move |this, _, _, cx| {
                    if this.chosen != Some(index) {
                        this.chosen = Some(index);
                        this.dwell(cx);
                        cx.notify();
                    }
                }))
                .on_mouse_down(gpui::MouseButton::Right, {
                    let preview = preview.clone();
                    cx.listener(move |this, _, _, cx| {
                        this.chosen = Some(index);
                        cx.emit(LibraryEvent::Actions(preview.clone()));
                    })
                })
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(LibraryEvent::Open(preview.clone()))))
                .into_any_element(),
            );
        }
        div().px(px(PAD)).pt(px(4.)).pb(px(GAP)).flex().gap(px(GAP)).children(tiles).into_any_element()
    }
}

impl Render for Library {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.glide.frame(&self.list, window);
        let (columns, _) = Self::geometry(window);
        let rows = self.items.len().div_ceil(columns);
        if (rows, columns) != self.shown {
            let top = self.list.logical_scroll_top();
            self.list.reset(rows + 2);
            self.list.scroll_to(top);
            self.shown = (rows, columns);
        }
        div().size_full().bg(BG).child(
            list(
                self.list.clone(),
                cx.processor(move |this, index: usize, window, cx| {
                    if index == 0 {
                        this.header(cx)
                    } else if index <= this.shown.0 {
                        this.row(index - 1, window, cx)
                    } else {
                        // Room under the last row for For tonight's shelf, which floats over the bottom of the window.
                        div().h(px(if this.store.read(cx).tonight.is_empty() { 40. } else { 120. })).into_any_element()
                    }
                }),
            )
            .size_full(),
        )
    }
}
