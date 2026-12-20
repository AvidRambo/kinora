//! Search and Discover, the screen the app opens on. Discover browses one addon catalog at a time with three
//! choices (type, catalog, genre), as Nuvio's Search screen does, and pages on as the grid scrolls. Typing a
//! title searches every addon catalog that can search, and merges what they find.

use std::collections::HashSet;

use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FontWeight, ImageSource, ListAlignment, ListState, ObjectFit,
    SharedString, Subscription, Task, Window, div, img, list, prelude::*, px, relative,
};

use crate::{
    addon::{Addon, CatalogDef, MetaPreview},
    images,
    input::{InputEvent, TextInput},
    store::{Store, StoreEvent},
    theme::*,
    ui,
};

pub enum DiscoverEvent {
    Open(MetaPreview),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Menu {
    Kind,
    Catalog,
    Genre,
}

#[derive(Clone)]
struct Source {
    addon: usize,
    catalog: CatalogDef,
    addon_name: String,
}

pub struct Discover {
    store: Entity<Store>,
    search: Entity<TextInput>,
    kind: String,
    catalog: Option<String>,
    genre: Option<String>,
    menu: Option<Menu>,
    items: Vec<MetaPreview>,
    seen: HashSet<String>,
    next_skip: Option<usize>,
    empty_pages: usize,
    loading: bool,
    error: Option<String>,
    query: String,
    generation: u64,
    list: ListState,
    columns: usize,
    rows_shown: usize,
    _search_delay: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<DiscoverEvent> for Discover {}

const GAP: f32 = 20.;
const PAD: f32 = 44.;
const MIN_TILE: f32 = 170.;

impl Discover {
    pub fn new(store: Entity<Store>, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextInput::new("Search movies, shows…", cx));
        let saved = std::fs::read_to_string(crate::account::data_dir().join("discover")).unwrap_or_default();
        let mut saved = saved.lines().map(str::to_string);
        let kind = saved.next().filter(|s| !s.is_empty()).unwrap_or_else(|| "movie".into());
        let catalog = saved.next().filter(|s| !s.is_empty());
        let genre = saved.next().filter(|s| !s.is_empty());
        let subscriptions = vec![
            cx.subscribe(&search, |this, input, event, cx| match event {
                InputEvent::Changed => {
                    let text = input.read(cx).text().trim().to_string();
                    this.search_soon(text, cx);
                }
                InputEvent::Submit => {
                    let text = input.read(cx).text().trim().to_string();
                    this._search_delay = None;
                    this.set_query(text, cx);
                }
            }),
            cx.subscribe(&store, |this, _, event, cx| match event {
                StoreEvent::AddonsChanged => this.reload(cx),
                StoreEvent::Changed => cx.notify(),
            }),
        ];
        let list = ListState::new(2, ListAlignment::Top, px(800.));
        let entity = cx.entity().downgrade();
        // The list is borrowed while it tells of a scroll: what it holds is asked of this screen, not of it.
        list.set_scroll_handler(move |event, _, cx| {
            let end = event.visible_range.end;
            if let Some(entity) = entity.upgrade() {
                entity.update(cx, |this, cx| {
                    if end + 3 >= this.rows_shown + 2 {
                        this.more(cx);
                    }
                });
            }
        });
        let mut this = Discover {
            store,
            search,
            kind,
            catalog,
            genre,
            menu: None,
            items: Vec::new(),
            seen: HashSet::new(),
            next_skip: None,
            empty_pages: 0,
            loading: false,
            error: None,
            query: String::new(),
            generation: 0,
            list,
            columns: 0,
            rows_shown: 0,
            _search_delay: None,
            _subscriptions: subscriptions,
        };
        this.reload(cx);
        this
    }

    pub fn search_focus(&self, cx: &App) -> gpui::FocusHandle {
        gpui::Focusable::focus_handle(self.search.read(cx), cx)
    }

    fn addons<'a>(&self, cx: &'a App) -> &'a [Addon] {
        &self.store.read(cx).addons
    }

    /// Every catalog that can be browsed, of every type, in the addons' order.
    fn sources(&self, cx: &App) -> Vec<Source> {
        self.addons(cx)
            .iter()
            .enumerate()
            .flat_map(|(i, addon)| {
                addon.manifest.catalogs.iter().filter(|c| c.is_browsable() && !c.requires("search")).map(move |c| Source {
                    addon: i,
                    catalog: c.clone(),
                    addon_name: addon.manifest.name.clone(),
                })
            })
            .collect()
    }

    fn kinds(&self, cx: &App) -> Vec<String> {
        let mut kinds: Vec<String> = Vec::new();
        for s in self.sources(cx) {
            if !kinds.contains(&s.catalog.kind) {
                kinds.push(s.catalog.kind.clone());
            }
        }
        kinds
    }

    fn source_key(&self, s: &Source, cx: &App) -> String {
        format!("{}:{}:{}", self.addons(cx)[s.addon].manifest.id, s.catalog.kind, s.catalog.id)
    }

    fn current(&self, cx: &App) -> Option<Source> {
        let of_kind: Vec<Source> = self.sources(cx).into_iter().filter(|s| s.catalog.kind == self.kind).collect();
        self.catalog
            .as_ref()
            .and_then(|key| of_kind.iter().find(|s| &self.source_key(s, cx) == key).cloned())
            .or_else(|| of_kind.into_iter().next())
    }

    fn remember(&self) {
        let text = format!("{}\n{}\n{}", self.kind, self.catalog.clone().unwrap_or_default(), self.genre.clone().unwrap_or_default());
        let _ = std::fs::write(crate::account::data_dir().join("discover"), text);
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        self.items.clear();
        self.seen.clear();
        self.error = None;
        self.loading = false;
        self.empty_pages = 0;
        self.next_skip = Some(0);
        self.rows_shown = 0;
        self.list.reset(2);
        if let Some(source) = self.current(cx)
            && source.catalog.requires("genre")
            && self.genre.as_ref().is_none_or(|g| !source.catalog.genre_options().contains(g))
        {
            self.genre = source.catalog.genre_options().into_iter().next();
        }
        self.more(cx);
        cx.notify();
    }

    fn more(&mut self, cx: &mut Context<Self>) {
        if self.loading || self.next_skip.is_none() || self.addons(cx).is_empty() {
            return;
        }
        let skip = self.next_skip.unwrap_or(0);
        let generation = self.generation;
        self.loading = true;
        let task = if self.query.is_empty() {
            let Some(source) = self.current(cx) else {
                self.loading = false;
                self.next_skip = None;
                return;
            };
            let addon = self.addons(cx)[source.addon].clone();
            let mut extra: Vec<(&str, String)> = Vec::new();
            if let Some(genre) = self.genre.clone() {
                extra.push(("genre", genre));
            }
            if skip > 0 {
                extra.push(("skip", skip.to_string()));
            }
            let catalog = source.catalog.clone();
            let pages = catalog.supports("skip");
            cx.background_spawn(async move {
                let items = addon.catalog(&catalog, &extra)?;
                Ok::<_, anyhow::Error>((items, pages))
            })
        } else {
            let query = self.query.clone();
            let kind = self.kind.clone();
            let searches: Vec<(Addon, CatalogDef)> = self
                .addons(cx)
                .iter()
                .flat_map(|a| {
                    a.manifest
                        .catalogs
                        .iter()
                        .filter(|c| c.is_searchable() && c.kind == kind)
                        .map(move |c| (a.clone(), c.clone()))
                })
                .collect();
            cx.background_spawn(async move {
                let found: Vec<Vec<MetaPreview>> = std::thread::scope(|s| {
                    let handles: Vec<_> = searches
                        .iter()
                        .map(|(addon, catalog)| {
                            let query = query.clone();
                            s.spawn(move || addon.catalog(catalog, &[("search", query)]).unwrap_or_default())
                        })
                        .collect();
                    handles.into_iter().map(|h| h.join().unwrap_or_default()).collect()
                });
                // Take the first of each source, then the second of each, so every source's best is near the top.
                let longest = found.iter().map(Vec::len).max().unwrap_or(0);
                let mut merged = Vec::new();
                for rank in 0..longest {
                    for list in &found {
                        if let Some(item) = list.get(rank) {
                            merged.push(item.clone());
                        }
                    }
                }
                Ok((merged, false))
            })
        };
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.loading = false;
                match result {
                    Ok((items, pages)) => {
                        let count = items.len();
                        let mut added = 0;
                        for item in items {
                            if item.id.is_empty() || item.poster.is_none() {
                                continue;
                            }
                            if this.seen.insert(format!("{}:{}", item.kind, item.id)) {
                                this.items.push(item);
                                added += 1;
                            }
                        }
                        this.empty_pages = if added == 0 { this.empty_pages + 1 } else { 0 };
                        this.next_skip = if count > 0 && (pages || count >= 100) && this.empty_pages < 3 {
                            Some(skip + count)
                        } else {
                            None
                        };
                    }
                    Err(error) => {
                        this.error = Some(format!("{error:#}"));
                        this.next_skip = None;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn search_soon(&mut self, text: String, cx: &mut Context<Self>) {
        self._search_delay = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(350)).await;
            let _ = this.update(cx, |this, cx| this.set_query(text, cx));
        }));
    }

    fn set_query(&mut self, text: String, cx: &mut Context<Self>) {
        if text == self.query {
            return;
        }
        self.query = text;
        self.reload(cx);
    }

    fn choose(&mut self, menu: Menu, index: usize, cx: &mut Context<Self>) {
        self.menu = None;
        match menu {
            Menu::Kind => {
                if let Some(kind) = self.kinds(cx).get(index) {
                    self.kind = kind.clone();
                    self.catalog = None;
                    self.genre = None;
                }
            }
            Menu::Catalog => {
                let of_kind: Vec<Source> = self.sources(cx).into_iter().filter(|s| s.catalog.kind == self.kind).collect();
                if let Some(source) = of_kind.get(index) {
                    self.catalog = Some(self.source_key(source, cx));
                    self.genre = None;
                }
            }
            Menu::Genre => {
                let options = self.current(cx).map(|s| s.catalog.genre_options()).unwrap_or_default();
                let required = self.current(cx).is_some_and(|s| s.catalog.requires("genre"));
                self.genre = if required { options.get(index).cloned() } else if index == 0 { None } else { options.get(index - 1).cloned() };
            }
        }
        self.remember();
        self.reload(cx);
    }

    fn toggle(&mut self, menu: Menu, cx: &mut Context<Self>) {
        self.menu = if self.menu == Some(menu) { None } else { Some(menu) };
        cx.notify();
    }

    // ---- Drawing ----------------------------------------------------------------------------------------

    fn geometry(&self, window: &Window) -> (usize, f32) {
        let width = f32::from(window.viewport_size().width) - SIDEBAR_WIDTH - PAD * 2.;
        let columns = (((width + GAP) / (MIN_TILE + GAP)).floor() as usize).max(2);
        let tile = (width - GAP * (columns as f32 - 1.)) / columns as f32;
        (columns, tile)
    }

    fn header(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let source = self.current(cx);
        let kinds = self.kinds(cx);
        let kind_label = label_for_kind(&self.kind);
        let of_kind: Vec<Source> = self.sources(cx).into_iter().filter(|s| s.catalog.kind == self.kind).collect();
        let genres = source.as_ref().map(|s| s.catalog.genre_options()).unwrap_or_default();
        let genre_required = source.as_ref().is_some_and(|s| s.catalog.requires("genre"));
        let searching = !self.query.is_empty();
        let entity = cx.entity().downgrade();

        let menu_for = |menu: Menu, choices: Vec<SharedString>, chosen: Option<usize>, id: &'static str| {
            let pick_entity = entity.clone();
            let close_entity = entity.clone();
            ui::menu(
                id,
                choices,
                chosen,
                move |i, _, cx| {
                    if let Some(e) = pick_entity.upgrade() {
                        e.update(cx, |this, cx| this.choose(menu, i, cx));
                    }
                },
                move |_, cx| {
                    if let Some(e) = close_entity.upgrade() {
                        e.update(cx, |this, cx| {
                            if this.menu == Some(menu) {
                                this.menu = None;
                                cx.notify();
                            }
                        });
                    }
                },
            )
        };

        let kind_chip = div()
            .relative()
            .child(ui::chip("kind", kind_label, self.menu == Some(Menu::Kind)).on_click(cx.listener(|this, _, _, cx| this.toggle(Menu::Kind, cx))))
            .when(self.menu == Some(Menu::Kind), |d| {
                let chosen = kinds.iter().position(|k| *k == self.kind);
                d.child(menu_for(Menu::Kind, kinds.iter().map(|k| label_for_kind(k).into()).collect(), chosen, "kind-menu"))
            });
        let catalog_chip = div()
            .relative()
            .child(
                ui::chip("catalog", source.as_ref().map(|s| s.catalog.title()).unwrap_or_else(|| "No catalogs".into()), self.menu == Some(Menu::Catalog))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle(Menu::Catalog, cx))),
            )
            .when(self.menu == Some(Menu::Catalog), |d| {
                let current_key = source.as_ref().map(|s| self.source_key(s, cx));
                let chosen = of_kind.iter().position(|s| Some(self.source_key(s, cx)) == current_key);
                d.child(menu_for(Menu::Catalog, of_kind.iter().map(|s| s.catalog.title().into()).collect(), chosen, "catalog-menu"))
            });
        let genre_chip = (!genres.is_empty()).then(|| {
            div()
                .relative()
                .child(
                    ui::chip("genre", self.genre.clone().unwrap_or_else(|| "All genres".into()), self.menu == Some(Menu::Genre))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle(Menu::Genre, cx))),
                )
                .when(self.menu == Some(Menu::Genre), |d| {
                    let mut choices: Vec<SharedString> = Vec::new();
                    if !genre_required {
                        choices.push("All genres".into());
                    }
                    choices.extend(genres.iter().map(|g| SharedString::from(g.clone())));
                    let chosen = match &self.genre {
                        None => (!genre_required).then_some(0),
                        Some(g) => genres.iter().position(|x| x == g).map(|i| if genre_required { i } else { i + 1 }),
                    };
                    d.child(menu_for(Menu::Genre, choices, chosen, "genre-menu"))
                })
        });

        let continue_row = self.continue_row(window, cx);

        div()
            .w_full()
            .min_w_0()
            .px(px(PAD))
            .pt(px(36.))
            .pb(px(20.))
            .flex()
            .flex_col()
            .gap(px(18.))
            .child(div().text_size(px(40.)).font_weight(FontWeight::BOLD).text_color(TEXT).child("Search"))
            .child(
                div()
                    .h(px(56.))
                    .px(px(20.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .rounded(px(16.))
                    .bg(FIELD)
                    .text_size(px(17.))
                    .text_color(TEXT)
                    .child(ui::icon("search", 18., TEXT3))
                    .child(self.search.clone()),
            )
            .children(continue_row)
            .child(
                div()
                    .pt(px(10.))
                    .text_size(px(30.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(TEXT)
                    .child(if searching { format!("Results for “{}”", self.query) } else { "Discover".into() }),
            )
            .child(
                div()
                    .flex()
                    .gap(px(10.))
                    .child(kind_chip)
                    .when(!searching, |d| d.child(catalog_chip).children(genre_chip)),
            )
            .when_some(source.filter(|_| !searching), |d, s| {
                d.child(div().text_size(px(14.)).text_color(TEXT2).child(format!("{} • {}", s.addon_name, label_for_kind(&s.catalog.kind))))
            })
            .into_any_element()
    }

    fn continue_row(&self, _window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let store = self.store.read(cx);
        let entries = store.continue_watching();
        if entries.is_empty() || !self.query.is_empty() {
            return None;
        }
        let tiles: Vec<(String, Option<String>, Option<String>, f32)> = entries
            .iter()
            .map(|p| {
                let item = store.library.get(&p.content_id);
                let looked_up = store.titles.get(&p.content_id);
                (
                    p.content_id.clone(),
                    item.and_then(|i| i.name.clone()).or_else(|| looked_up.map(|t| t.0.clone())),
                    item.and_then(|i| i.background.clone().or_else(|| i.poster.clone())).or_else(|| looked_up.and_then(|t| t.1.clone())),
                    p.fraction(),
                )
            })
            .collect();
        let children: Vec<AnyElement> = tiles
            .into_iter()
            .enumerate()
            .map(|(i, (id, name, art, fraction))| {
                let art = art.unwrap_or_else(|| format!("https://images.metahub.space/background/medium/{id}/img"));
                let image = images::get(&art, 560, cx);
                let preview = MetaPreview {
                    id: id.clone(),
                    kind: "movie".into(),
                    name: name.clone().unwrap_or_default(),
                    poster: None,
                    background: Some(art.clone()),
                    release_info: None,
                    year: None,
                    imdb_rating: None,
                };
                div()
                    .id(("continue", i))
                    .flex_none()
                    .w(px(280.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .cursor_pointer()
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(DiscoverEvent::Open(preview.clone()))))
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .h(px(158.))
                            .rounded(px(12.))
                            .overflow_hidden()
                            .bg(PLACEHOLDER_TILE)
                            .when_some(image, |d, image| {
                                d.child(img(ImageSource::Render(image)).size_full().object_fit(ObjectFit::Cover))
                            })
                            .child(
                                div()
                                    .absolute()
                                    .bottom_0()
                                    .left_0()
                                    .right_0()
                                    .h(px(4.))
                                    .bg(gpui::Rgba { r: 1., g: 1., b: 1., a: 0.25 })
                                    .child(div().h_full().w(relative(fraction)).bg(ACCENT)),
                            ),
                    )
                    .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).text_color(TEXT).truncate().child(name.unwrap_or(id)))
                    .into_any_element()
            })
            .collect();
        Some(
            div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(12.))
                .pt(px(10.))
                .child(div().text_size(px(22.)).font_weight(FontWeight::SEMIBOLD).text_color(TEXT).child("Continue Watching"))
                .child(div().id("continue-row").w_full().min_w_0().flex().gap(px(16.)).overflow_x_scroll().children(children))
                .into_any_element(),
        )
    }

    fn row(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (columns, tile) = self.geometry(window);
        let start = row * columns;
        let end = (start + columns).min(self.items.len());
        let poster_height = tile * 1.5;
        let pixel_width = (tile * window.scale_factor()).ceil() as u32;
        let mut tiles: Vec<AnyElement> = Vec::new();
        for index in start..end {
            let item = self.items[index].clone();
            let (watched, progress) = {
                let store = self.store.read(cx);
                (store.is_watched(&item.id), store.progress_of(&item.id).map(|p| p.fraction()))
            };
            let image = item.poster.as_ref().and_then(|url| images::get(url, pixel_width, cx));
            let year = item.year();
            let open = item.clone();
            tiles.push(
                div()
                    .id(("poster", index))
                    .w(px(tile))
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .cursor_pointer()
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(DiscoverEvent::Open(open.clone()))))
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .h(px(poster_height))
                            .rounded(px(14.))
                            .overflow_hidden()
                            .bg(PLACEHOLDER_TILE)
                            .border_2()
                            .border_color(gpui::transparent_black())
                            .hover(|s| s.border_color(ACCENT))
                            .when_some(image, |d, image| {
                                d.child(img(ImageSource::Render(image)).size_full().rounded(px(12.)).object_fit(ObjectFit::Cover))
                            })
                            .when(watched, |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .top(px(10.))
                                        .right(px(10.))
                                        .size(px(26.))
                                        .rounded_full()
                                        .bg(ACCENT)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(ui::icon("check", 15., ON_ACCENT)),
                                )
                            })
                            .when_some(progress, |d, fraction| {
                                d.child(
                                    div()
                                        .absolute()
                                        .bottom_0()
                                        .left_0()
                                        .right_0()
                                        .h(px(4.))
                                        .bg(gpui::Rgba { r: 1., g: 1., b: 1., a: 0.25 })
                                        .child(div().h_full().w(relative(fraction)).bg(ACCENT)),
                                )
                            }),
                    )
                    .child(div().pt(px(4.)).text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).text_color(TEXT).truncate().child(item.name.clone()))
                    .child(div().text_size(px(14.)).text_color(TEXT2).child(year.unwrap_or_default()))
                    .into_any_element(),
            );
        }
        let _ = columns;
        div().px(px(PAD)).pb(px(GAP)).flex().gap(px(GAP)).children(tiles).into_any_element()
    }

    fn footer(&self) -> AnyElement {
        let note: Option<String> = if let Some(e) = &self.error {
            Some(e.clone())
        } else if self.loading || (self.next_skip.is_some() && self.items.is_empty()) {
            Some("Loading…".into())
        } else if self.items.is_empty() {
            Some(if self.query.is_empty() { "Nothing here.".into() } else { "Nothing found.".into() })
        } else {
            None
        };
        div()
            .h(px(80.))
            .px(px(PAD))
            .flex()
            .items_center()
            .text_size(px(14.))
            .text_color(if self.error.is_some() { DANGER } else { TEXT3 })
            .children(note)
            .into_any_element()
    }
}

fn label_for_kind(kind: &str) -> String {
    match kind {
        "movie" => "Movies".into(),
        "series" => "Series".into(),
        "anime" => "Anime".into(),
        "tv" => "TV".into(),
        "channel" => "Channels".into(),
        other => {
            let mut c = other.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        }
    }
}

impl Render for Discover {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (columns, _) = self.geometry(window);
        let rows = self.items.len().div_ceil(columns);
        let wanted = rows + 2;
        if columns != self.columns {
            self.columns = columns;
            self.rows_shown = rows;
            let top = self.list.logical_scroll_top();
            self.list.reset(wanted);
            self.list.scroll_to(top);
        } else if rows != self.rows_shown {
            let old = self.rows_shown;
            // The last row may have grown; it is drawn again either way.
            let from = old.saturating_sub(1);
            self.list.splice(1 + from..1 + old, rows - from);
            self.rows_shown = rows;
        }
        // A short first page leaves no scrolling to ask for the next one.
        if !self.loading && self.next_skip.is_some() && rows < 4 && !self.items.is_empty() {
            self.more(cx);
        }
        div().size_full().bg(BG).child(
            list(
                self.list.clone(),
                cx.processor(move |this, index: usize, window, cx| {
                    if index == 0 {
                        this.header(window, cx)
                    } else if index <= this.rows_shown {
                        this.row(index - 1, window, cx)
                    } else {
                        this.footer()
                    }
                }),
            )
            .size_full(),
        )
    }
}
