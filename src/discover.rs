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
    /// A right click: the title's actions. True when it is in Continue Watching.
    Actions(MetaPreview, bool),
}

/// What the keyboard has chosen on this screen.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Chosen {
    Continue(usize),
    Grid(usize),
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
    chosen: Option<Chosen>,
    /// The catalog or genre picker, while open.
    picker: Option<(Entity<crate::picker::Picker>, Menu, Subscription)>,
    /// Fetching ahead for the poster the pointer or keyboard rests on.
    _dwell: Option<Task<()>>,
    last_tile: f32,
    glide: crate::grid::Glide,
    continue_scroll: gpui::ScrollHandle,
    _search_delay: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<DiscoverEvent> for Discover {}

const GAP: f32 = 20.;
const PAD: f32 = 44.;
const MIN_TILE: f32 = 170.;

impl Discover {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextInput::new("Search movies and shows", cx));
        let saved = std::fs::read_to_string(crate::account::data_dir().join("discover")).unwrap_or_default();
        let mut saved = saved.lines().map(str::to_string);
        let kind = saved.next().filter(|s| !s.is_empty()).unwrap_or_else(|| "movie".into());
        let catalog = saved.next().filter(|s| !s.is_empty());
        let genre = saved.next().filter(|s| !s.is_empty());
        let subscriptions = vec![
            cx.subscribe_in(&search, window, |this, input, event, window, cx| match event {
                InputEvent::Dismiss => window.blur(cx),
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
            chosen: None,
            picker: None,
            _dwell: None,
            last_tile: 180.,
            glide: crate::grid::Glide::default(),
            continue_scroll: gpui::ScrollHandle::new(),
            _search_delay: None,
            _subscriptions: subscriptions,
        };
        this.reload(cx);
        this
    }

    /// An arrow, Enter or Escape on this screen: moves the chosen poster, opens it, or lets it go. True when used.
    pub fn navigate(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        use crate::grid::{Move, step};
        let continuing = if self.query.is_empty() { self.store.read(cx).continue_watching().len() } else { 0 };
        let count = self.items.len();
        let columns = self.columns.max(1);
        if key == "escape" {
            return self.chosen.take().map(|_| cx.notify()).is_some();
        }
        if key == "enter" {
            match self.chosen {
                Some(Chosen::Grid(i)) if i < count => cx.emit(DiscoverEvent::Open(self.items[i].clone())),
                Some(Chosen::Continue(i)) => {
                    if let Some(preview) = self.continue_preview(i, cx) {
                        cx.emit(DiscoverEvent::Open(preview));
                    }
                }
                _ => return false,
            }
            return true;
        }
        let Some(movement) = Move::from_key(key) else { return false };
        let next = match self.chosen {
            None => {
                if continuing > 0 {
                    Some(Chosen::Continue(0))
                } else if count > 0 {
                    Some(Chosen::Grid(0))
                } else {
                    None
                }
            }
            Some(Chosen::Continue(i)) => match movement {
                Move::Left => Some(Chosen::Continue(i.saturating_sub(1))),
                Move::Right => Some(Chosen::Continue((i + 1).min(continuing.saturating_sub(1)))),
                Move::Down if count > 0 => Some(Chosen::Grid(((i as f32 * 296. / self.tile_width().max(1.)) as usize).min(columns - 1).min(count - 1))),
                Move::Down => Some(Chosen::Continue(i)),
                Move::Up => {
                    self.focus_search(window, cx);
                    return true;
                }
            },
            Some(Chosen::Grid(i)) => match step(i, count, columns, movement) {
                Some(j) => Some(Chosen::Grid(j)),
                None if movement == Move::Up => {
                    if continuing > 0 {
                        let k = ((i % columns) as f32 * self.tile_width() / 296.) as usize;
                        Some(Chosen::Continue(k.min(continuing - 1)))
                    } else {
                        self.focus_search(window, cx);
                        return true;
                    }
                }
                None if movement == Move::Down => {
                    self.more(cx);
                    Some(Chosen::Grid(i))
                }
                None => Some(Chosen::Grid(i)),
            },
        };
        self.choose_poster(next, cx);
        true
    }

    /// The poster the keyboard or the pointer has chosen.
    pub fn chosen_preview(&self, cx: &App) -> Option<MetaPreview> {
        match self.chosen? {
            Chosen::Grid(i) => self.items.get(i).cloned(),
            Chosen::Continue(i) => self.continue_preview(i, cx),
        }
    }

    /// Down from the search box: the keyboard goes to the posters.
    pub fn enter_from_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.blur(cx);
        self.chosen = None;
        self.navigate("down", window, cx);
    }

    fn choose_poster(&mut self, chosen: Option<Chosen>, cx: &mut Context<Self>) {
        if self.chosen == chosen {
            return;
        }
        self.chosen = chosen;
        self.dwell(cx);
        match chosen {
            Some(Chosen::Grid(i)) => self.glide.reveal(&self.list, 1 + i / self.columns.max(1), 28.),
            Some(Chosen::Continue(i)) => {
                self.glide.reveal(&self.list, 0, 0.);
                self.continue_scroll.scroll_to_item(i);
            }
            None => {}
        }
        cx.notify();
    }

    /// A poster under a moving mouse becomes the chosen one, so the keyboard goes on from where the mouse was.
    fn point_at(&mut self, chosen: Chosen, cx: &mut Context<Self>) {
        if self.chosen != Some(chosen) {
            self.chosen = Some(chosen);
            self.dwell(cx);
            cx.notify();
        }
    }

    /// The chosen poster, rested on: its details (and backdrop and logo) after a moment, its streams a little later,
    /// so opening it shows them at once. Moving on before then asks for nothing.
    fn dwell(&mut self, cx: &mut Context<Self>) {
        let target = match self.chosen {
            Some(Chosen::Grid(i)) => self.items.get(i).map(|m| (m.id.clone(), m.kind.clone())),
            Some(Chosen::Continue(i)) => self.continue_preview(i, cx).map(|m| (m.id, m.kind)),
            None => None,
        };
        let Some((id, kind)) = target else {
            self._dwell = None;
            return;
        };
        let kind = if kind.is_empty() { "movie".to_string() } else { kind };
        let store = self.store.clone();
        self._dwell = Some(cx.spawn(async move |_, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(120)).await;
            store.update(cx, |s, cx| s.prefetch_meta(&id, &kind, cx));
            cx.background_executor().timer(std::time::Duration::from_millis(380)).await;
            store.update(cx, |s, cx| s.prefetch_streams(&id, &kind, cx));
        }));
    }

    fn tile_width(&self) -> f32 {
        self.last_tile
    }

    fn continue_preview(&self, index: usize, cx: &App) -> Option<MetaPreview> {
        let store = self.store.read(cx);
        let entry = store.continue_watching().into_iter().nth(index)?;
        let item = store.library.get(&entry.content_id);
        let looked_up = store.titles.get(&entry.content_id);
        Some(MetaPreview {
            id: entry.content_id.clone(),
            kind: entry.content_type.clone(),
            name: item.and_then(|i| i.name.clone()).or_else(|| looked_up.map(|t| t.0.clone())).unwrap_or_default(),
            poster: item.and_then(|i| i.poster.clone()),
            background: item.and_then(|i| i.background.clone()).or_else(|| looked_up.and_then(|t| t.1.clone())),
            release_info: None,
            year: None,
            imdb_rating: None,
        })
    }

    /// Empties the search box and goes back to Discover.
    pub fn clear_search(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.query.is_empty() && self.search.read(cx).text().is_empty() {
            return false;
        }
        self.search.update(cx, |input, cx| input.clear(window, cx));
        self._search_delay = None;
        self.set_query(String::new(), cx);
        true
    }

    /// The keyboard to the search box, scrolled into view first: from far down the page it would be off screen.
    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.chosen = None;
        self.glide.to_top(&self.list);
        let handle = self.search_focus(cx);
        window.focus(&handle, cx);
        cx.notify();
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
        self.chosen = None;
        self.items.clear();
        self.seen.clear();
        self.error = None;
        self.loading = false;
        self.empty_pages = 0;
        self.next_skip = Some(0);
        self.rows_shown = 0;
        self.list.reset(2);
        // Another profile (or other addons) may have no catalog of the type chosen before: Movies then, or the first
        // type there is, rather than an empty screen until a menu is touched.
        let kinds = self.kinds(cx);
        if !kinds.is_empty() && !kinds.contains(&self.kind) {
            self.kind = if kinds.iter().any(|k| k == "movie") { "movie".into() } else { kinds[0].clone() };
            self.catalog = None;
            self.genre = None;
            self.remember();
        }
        if let Some(source) = self.current(cx) {
            let options = source.catalog.genre_options();
            if source.catalog.requires("genre") && self.genre.as_ref().is_none_or(|g| !options.contains(g)) {
                self.genre = options.into_iter().next();
            } else if self.genre.as_ref().is_some_and(|g| !options.is_empty() && !options.contains(g)) {
                self.genre = None;
            }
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
                        this.store.update(cx, |store, _| {
                            for item in &items {
                                store.note_rating(&item.id, item.imdb_rating.as_deref());
                            }
                        });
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

    /// Catalog and genre lists are long: they open the picker, which filters as you type.
    fn open_picker(&mut self, menu: Menu, window: &mut Window, cx: &mut Context<Self>) {
        use crate::picker::{Picker, PickerEvent, PickerItem};
        self.menu = None;
        let items: Vec<PickerItem> = match menu {
            Menu::Catalog => {
                let current = self.current(cx).map(|s| self.source_key(&s, cx));
                self.sources(cx)
                    .into_iter()
                    .filter(|s| s.catalog.kind == self.kind)
                    .map(|s| PickerItem {
                        label: s.catalog.title().into(),
                        group: Some(s.addon_name.clone().into()),
                        chosen: Some(self.source_key(&s, cx)) == current,
                    })
                    .collect()
            }
            Menu::Genre => {
                let source = self.current(cx);
                let required = source.as_ref().is_some_and(|s| s.catalog.requires("genre"));
                let genres = source.map(|s| s.catalog.genre_options()).unwrap_or_default();
                let mut items = Vec::new();
                if !required {
                    items.push(PickerItem { label: "All genres".into(), group: None, chosen: self.genre.is_none() });
                }
                items.extend(genres.into_iter().map(|g| PickerItem { chosen: self.genre.as_deref() == Some(g.as_str()), label: g.into(), group: None }));
                items
            }
            Menu::Kind => return,
        };
        let (title, placeholder) = if menu == Menu::Catalog { ("Catalog", "Filter catalogs") } else { ("Genre", "Filter genres") };
        let picker = cx.new(|cx| Picker::new(title, placeholder, items, window, cx));
        let subscription = cx.subscribe_in(&picker, window, move |this, _, event, window, cx| {
            this.picker = None;
            window.blur(cx);
            if let PickerEvent::Picked(index) = event {
                this.choose(menu, *index, cx);
            }
            cx.notify();
        });
        self.picker = Some((picker, menu, subscription));
        cx.notify();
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
        let search_focused = self.search_focus(cx).is_focused(window);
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
                    .on_click(cx.listener(|this, _, window, cx| this.open_picker(Menu::Catalog, window, cx))),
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
                        .on_click(cx.listener(|this, _, window, cx| this.open_picker(Menu::Genre, window, cx))),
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
            .pt(px(20.))
            .pb(px(20.))
            .flex()
            .flex_col()
            .gap(px(18.))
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
                    .child(self.search.clone())
                    .child(ui::key_hint(if search_focused { "esc" } else { "S" })),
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
        let tiles: Vec<(String, Option<String>, Option<String>, f32, Option<crate::imdb::Rating>, String, Option<String>)> = entries
            .iter()
            .map(|p| {
                let item = store.library.get(&p.content_id);
                let looked_up = store.titles.get(&p.content_id);
                let episode = match (p.season, p.episode) {
                    (Some(s), Some(e)) => Some(format!("S{s} · E{e}")),
                    _ => None,
                };
                (
                    p.content_id.clone(),
                    item.and_then(|i| i.name.clone()).or_else(|| looked_up.map(|t| t.0.clone())),
                    item.and_then(|i| i.background.clone().or_else(|| i.poster.clone())).or_else(|| looked_up.and_then(|t| t.1.clone())),
                    p.fraction(),
                    store.rating(&p.content_id),
                    p.content_type.clone(),
                    episode,
                )
            })
            .collect();
        let children: Vec<AnyElement> = tiles
            .into_iter()
            .enumerate()
            .map(|(i, (id, name, art, fraction, rating, kind, episode))| {
                let art = art.unwrap_or_else(|| format!("https://images.metahub.space/background/medium/{id}/img"));
                let image = images::get(&art, 560, cx);
                let preview = MetaPreview {
                    id: id.clone(),
                    kind,
                    name: name.clone().unwrap_or_default(),
                    poster: None,
                    background: Some(art.clone()),
                    release_info: None,
                    year: None,
                    imdb_rating: None,
                };
                let chosen = self.chosen == Some(Chosen::Continue(i));
                div()
                    .id(("continue", i))
                    .relative()
                    .flex_none()
                    .w(px(280.))
                    .on_mouse_move(cx.listener(move |this, _, _, cx| this.point_at(Chosen::Continue(i), cx)))
                    .on_mouse_down(gpui::MouseButton::Right, cx.listener(move |this, _, _, cx| {
                        this.point_at(Chosen::Continue(i), cx);
                        if let Some(preview) = this.continue_preview(i, cx) {
                            cx.emit(DiscoverEvent::Actions(preview, true));
                        }
                    }))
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
                                d.child(img(ImageSource::Render(image)).size_full().rounded(px(12.)).object_fit(ObjectFit::Cover))
                            })
                            .when_some(rating, |d, r| d.child(div().absolute().top(px(10.)).left(px(10.)).child(ui::imdb_badge(&r, 0.9))))
                            .when(chosen, |d| d.shadow(crate::grid::glow()))
                            .child(
                                div()
                                    .absolute()
                                    .bottom(px(8.))
                                    .left(px(10.))
                                    .right(px(10.))
                                    .h(px(4.))
                                    .rounded_full()
                                    .bg(gpui::Rgba { r: 1., g: 1., b: 1., a: 0.28 })
                                    .child(div().h_full().w(relative(fraction)).rounded_full().bg(ACCENT)),
                            )
                            .when(chosen, |d| d.child(crate::grid::ring(12.))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(div().min_w_0().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).text_color(TEXT).truncate().child(name.unwrap_or(id)))
                            .when_some(episode, |d, e| d.child(div().flex_none().text_size(px(13.)).text_color(TEXT2).child(e))),
                    )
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
                .child(div().id("continue-row").w_full().min_w_0().flex().gap(px(16.)).py(px(6.)).px(px(6.)).mx(px(-6.)).overflow_x_scroll().track_scroll(&self.continue_scroll).children(children))
                .into_any_element(),
        )
    }

    fn row(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (columns, tile) = self.geometry(window);
        self.last_tile = tile;
        let start = row * columns;
        let end = (start + columns).min(self.items.len());
        let pixel_width = (tile * window.scale_factor()).ceil() as u32;
        let mut tiles: Vec<AnyElement> = Vec::new();
        for index in start..end {
            let item = self.items[index].clone();
            let (watched, progress, rating) = {
                let store = self.store.read(cx);
                let baked = item.poster.as_deref().is_some_and(ui::poster_has_ratings);
                let rating = (!baked)
                    .then(|| store.rating(&item.id).or_else(|| item.imdb_rating.as_deref().and_then(crate::imdb::Rating::from_text)))
                    .flatten();
                (store.is_watched(&item.id), store.progress_of(&item.id).map(|p| p.fraction()), rating)
            };
            let image = item.poster.as_ref().and_then(|url| images::get(url, pixel_width, cx));
            let open = item.clone();
            tiles.push(
                crate::grid::poster(
                    ("poster", index),
                    crate::grid::Tile {
                        width: tile,
                        image,
                        title: item.name.clone(),
                        subtitle: item.year(),
                        watched,
                        progress,
                        rating,
                        chosen: self.chosen == Some(Chosen::Grid(index)),
                        tonight: Some(crate::grid::TonightMark {
                            picked: self.store.read(cx).in_tonight(&item.id),
                            toggle: {
                                let (store, item) = (self.store.clone(), item.clone());
                                std::rc::Rc::new(move |_, cx| store.update(cx, |s, cx| s.toggle_tonight(&item, cx)))
                            },
                        }),
                    },
                )
                .on_mouse_move(cx.listener(move |this, _, _, cx| this.point_at(Chosen::Grid(index), cx)))
                .on_mouse_down(gpui::MouseButton::Right, {
                    let item = open.clone();
                    cx.listener(move |this, _, _, cx| {
                        this.point_at(Chosen::Grid(index), cx);
                        cx.emit(DiscoverEvent::Actions(item.clone(), false));
                    })
                })
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(DiscoverEvent::Open(open.clone()))))
                .into_any_element(),
            );
        }
        let _ = columns;
        div().px(px(PAD)).pt(px(4.)).pb(px(GAP)).flex().gap(px(GAP)).children(tiles).into_any_element()
    }

    fn footer(&self, cx: &App) -> AnyElement {
        // Room under the last row for For tonight's shelf, which floats over the bottom of the window.
        let shelf = !self.store.read(cx).tonight.is_empty();
        let note: Option<String> = if let Some(e) = &self.error {
            Some(e.clone())
        } else if self.loading || (self.next_skip.is_some() && self.items.is_empty()) {
            Some("Loading…".into())
        } else if self.items.is_empty() {
            Some(if self.query.is_empty() { "Nothing here.".into() } else { "Nothing found.".into() })
        } else if self.next_skip.is_none() {
            // The end of the list, said, so it doesn't look like something broke.
            let count = self.items.len();
            Some(if !self.query.is_empty() {
                format!("That's everything found for “{}”.", self.query)
            } else {
                let name = self.current(cx).map(|s| s.catalog.title()).unwrap_or_default();
                let genre = self.genre.clone().filter(|g| g != "None").map(|g| format!(" · {g}")).unwrap_or_default();
                if count == 1 { format!("That's the only title in {name}{genre}.") } else { format!("That's all {count} in {name}{genre}.") }
            })
        } else {
            None
        };
        div()
            .h(px(if shelf { 150. } else { 80. }))
            .pb(px(if shelf { 70. } else { 0. }))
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
        self.glide.frame(&self.list, window);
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
        let picker = self.picker.as_ref().map(|p| p.0.clone());
        div().size_full().bg(BG).children(picker).child(
            list(
                self.list.clone(),
                cx.processor(move |this, index: usize, window, cx| {
                    if index == 0 {
                        this.header(window, cx)
                    } else if index <= this.rows_shown {
                        this.row(index - 1, window, cx)
                    } else {
                        this.footer(cx)
                    }
                }),
            )
            .size_full(),
        )
    }
}
