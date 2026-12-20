//! The window: a sidebar (Search, Library, Settings) and the screen chosen there, a movie's details over
//! it, and the player over everything. Signed out, the sign-in screen is all there is.

use gpui::{
    AnyElement, Context, Entity, FontWeight, ImageSource, ObjectFit, Subscription, Window, div, img, prelude::*, px,
};

use crate::{
    FocusSearch, GoBack, GoForward,
    addon::MetaPreview,
    details::{Details, DetailsEvent},
    discover::{Discover, DiscoverEvent},
    images,
    player::{Player, PlayerEvent},
    signin::SignIn,
    store::{Phase, Store},
    theme::*,
    ui,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Search,
    Library,
    Settings,
}

pub struct Shell {
    store: Entity<Store>,
    page: Page,
    signin: Option<Entity<SignIn>>,
    discover: Entity<Discover>,
    details: Option<Entity<Details>>,
    player: Option<Entity<Player>>,
    player_error: Option<String>,
    /// Where the window has been, for Command-[ and Command-]: a screen, and the movie open over it if any
    /// (kept, so going back to it finds its streams where they were).
    history: Vec<(Page, Option<Entity<Details>>)>,
    at: usize,
    /// Held when nothing else has the keyboard: GPUI gives a key only to what has focus and what holds it, so
    /// without this the window's own keys (Command-[ and the rest) would reach no one.
    focus: gpui::FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl Shell {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let discover = cx.new(|cx| Discover::new(store.clone(), window, cx));
        let subscriptions = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.subscribe_in(&discover, window, |this, _, event, window, cx| match event {
                DiscoverEvent::Open(preview) => this.open(preview.clone(), window, cx),
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.store.update(cx, |store, cx| store.activated(cx));
                }
            }),
        ];
        Shell {
            store,
            page: Page::Search,
            signin: None,
            discover,
            details: None,
            player: None,
            player_error: None,
            history: vec![(Page::Search, None)],
            at: 0,
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        }
    }

    fn open(&mut self, preview: MetaPreview, window: &mut Window, cx: &mut Context<Self>) {
        let store = self.store.clone();
        let details = cx.new(|cx| Details::new(store, preview, cx));
        cx.subscribe_in(&details, window, |this, _, event, window, cx| match event {
            DetailsEvent::Back => this.go_back(&GoBack, window, cx),
            DetailsEvent::Play(request) => match crate::player::start(request, &this.store.read(cx).player.clone()) {
                Ok(mpv) => {
                    let store = this.store.clone();
                    let request = request.clone();
                    let player = cx.new(|cx| Player::new(store, request, mpv, window, cx));
                    this.player_error = None;
                    this.play_entity(player, cx);
                }
                Err(error) => {
                    this.player_error = Some(format!("{error:#}"));
                    cx.notify();
                }
            },
        })
        .detach();
        self.go_to(self.page, Some(details), cx);
        window.focus(&self.focus, cx);
    }

    /// Shows a screen (and a movie over it) and remembers it, dropping whatever was ahead.
    fn go_to(&mut self, page: Page, details: Option<Entity<Details>>, cx: &mut Context<Self>) {
        self.history.truncate(self.at + 1);
        self.history.push((page, details));
        if self.history.len() > 30 {
            self.history.remove(0);
        }
        self.at = self.history.len() - 1;
        self.show_current(cx);
    }

    fn show_current_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_current(cx);
        window.focus(&self.focus, cx);
    }

    fn show_current(&mut self, cx: &mut Context<Self>) {
        if let Some((page, details)) = self.history.get(self.at).cloned() {
            self.page = page;
            self.details = details;
        }
        cx.notify();
    }

    fn go_back(&mut self, _: &GoBack, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(player) = self.player.clone() {
            player.update(cx, |player, cx| player.leave(cx));
            return;
        }
        if self.at > 0 {
            self.at -= 1;
            self.show_current_in(window, cx);
        }
    }

    fn go_forward(&mut self, _: &GoForward, window: &mut Window, cx: &mut Context<Self>) {
        if self.player.is_none() && self.at + 1 < self.history.len() {
            self.at += 1;
            self.show_current_in(window, cx);
        }
    }

    fn play_entity(&mut self, player: Entity<Player>, cx: &mut Context<Self>) {
        cx.subscribe(&player, |this, _, event, cx| match event {
            PlayerEvent::Closed => {
                this.player = None;
                cx.notify();
            }
        })
        .detach();
        self.player = Some(player);
        cx.notify();
    }

    fn focus_search(&mut self, _: &FocusSearch, window: &mut Window, cx: &mut Context<Self>) {
        if self.player.is_some() {
            return;
        }
        if self.page != Page::Search || self.details.is_some() {
            self.go_to(Page::Search, None, cx);
        }
        let handle = self.discover.read(cx).search_focus(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> AnyElement {
        let item = |page: Page, icon: &'static str, current: Page, cx: &mut Context<Self>| {
            let chosen = page == current;
            div()
                .id(icon)
                .size(px(48.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(14.))
                .cursor_pointer()
                .when(chosen, |d| d.bg(ACCENT))
                .when(!chosen, |d| d.hover(|s| s.bg(CHIP)))
                .child(ui::icon(icon, 22., if chosen { ON_ACCENT } else { TEXT2 }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.page != page || this.details.is_some() {
                        this.go_to(page, None, cx);
                    }
                }))
        };
        div()
            .w(px(SIDEBAR_WIDTH))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(14.))
            .bg(SIDEBAR)
            .child(item(Page::Search, "search", self.page, cx))
            .child(item(Page::Library, "library", self.page, cx))
            .child(item(Page::Settings, "settings", self.page, cx))
            .into_any_element()
    }

    fn library(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let store = self.store.read(cx);
        let mut items: Vec<_> = store.library.values().filter(|i| i.content_type == "movie").cloned().collect();
        items.sort_by(|a, b| b.added_at.cmp(&a.added_at));
        let watched: Vec<bool> = items.iter().map(|i| store.is_watched(&i.content_id)).collect();
        let width = f32::from(window.viewport_size().width) - SIDEBAR_WIDTH - 88.;
        let columns = ((width + 20.) / 190.).floor().max(2.);
        let tile = (width - 20. * (columns - 1.)) / columns;
        let pixels = (tile * window.scale_factor()) as u32;
        let tiles: Vec<AnyElement> = items
            .into_iter()
            .zip(watched)
            .enumerate()
            .map(|(i, (item, watched))| {
                let image = item.poster.as_ref().and_then(|u| images::get(u, pixels, cx));
                let preview = MetaPreview {
                    id: item.content_id.clone(),
                    kind: item.content_type.clone(),
                    name: item.name.clone().unwrap_or_default(),
                    poster: item.poster.clone(),
                    background: item.background.clone(),
                    release_info: item.release_info.clone(),
                    year: None,
                    imdb_rating: None,
                };
                div()
                    .id(("library", i))
                    .w(px(tile))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| this.open(preview.clone(), window, cx)))
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .h(px(tile * 1.5))
                            .rounded(px(14.))
                            .overflow_hidden()
                            .bg(PLACEHOLDER_TILE)
                            .when_some(image, |d, image| d.child(img(ImageSource::Render(image)).size_full().rounded(px(14.)).object_fit(ObjectFit::Cover)))
                            .when(watched, |d| {
                                d.child(div().absolute().top(px(10.)).right(px(10.)).size(px(26.)).rounded_full().bg(ACCENT).flex().items_center().justify_center().child(ui::icon("check", 15., ON_ACCENT)))
                            }),
                    )
                    .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).text_color(TEXT).truncate().child(item.name.unwrap_or_default()))
                    .into_any_element()
            })
            .collect();
        let empty = tiles.is_empty();
        div()
            .id("library-page")
            .size_full()
            .overflow_y_scroll()
            .px(px(44.))
            .pt(px(36.))
            .pb(px(40.))
            .flex()
            .flex_col()
            .gap(px(24.))
            .child(div().text_size(px(40.)).font_weight(FontWeight::BOLD).text_color(TEXT).child("Library"))
            .when(empty, |d| d.child(div().text_size(px(15.)).text_color(TEXT3).child("Movies you add or start watching show up here.")))
            .child(div().flex().flex_wrap().gap(px(20.)).children(tiles))
            .into_any_element()
    }

    fn settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let store = self.store.read(cx);
        let email = store.account.session().and_then(|s| s.email).unwrap_or_else(|| "Signed in".into());
        let profiles: Vec<(i64, String)> = store.profiles.iter().map(|p| (p.profile_index, p.name.clone())).collect();
        let current = store.profile;
        let addons: Vec<(String, bool)> = store
            .addon_rows
            .iter()
            .map(|r| {
                let name = store
                    .addons
                    .iter()
                    .find(|a| a.manifest_url == r.url)
                    .map(|a| a.manifest.name.clone())
                    .or(r.name.clone().filter(|n| !n.is_empty()))
                    .unwrap_or_else(|| crate::net::host(&r.url).to_string());
                (name, r.enabled)
            })
            .collect();
        let status = if store.syncing {
            "Syncing…".to_string()
        } else if let Some(e) = &store.error {
            format!("Last sync failed: {e}")
        } else {
            "Up to date".into()
        };
        let section = |title: &'static str| div().pt(px(12.)).text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(TEXT3).child(title);
        div()
            .id("settings-page")
            .size_full()
            .overflow_y_scroll()
            .px(px(44.))
            .pt(px(36.))
            .pb(px(40.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .max_w(px(760.))
            .child(div().text_size(px(40.)).font_weight(FontWeight::BOLD).text_color(TEXT).child("Settings"))
            .child(section("ACCOUNT"))
            .child(div().text_size(px(16.)).text_color(TEXT).child(email))
            .child(div().text_size(px(13.)).text_color(TEXT3).child(status))
            .child(
                div()
                    .flex()
                    .gap(px(10.))
                    .child(ui::button("sync-now", "Sync now", false).on_click(cx.listener(|this, _, _, cx| this.store.update(cx, |s, cx| s.pull(false, cx)))))
                    .child(ui::button("sign-out", "Sign out", false).on_click(cx.listener(|this, _, _, cx| {
                        this.details = None;
                        this.store.update(cx, |s, cx| s.sign_out(cx));
                    }))),
            )
            .when(profiles.len() > 1, |d| {
                d.child(section("PROFILE")).child(div().flex().flex_wrap().gap(px(10.)).children(profiles.into_iter().map(|(index, name)| {
                    ui::button(("profile", index as usize), name, index == current)
                        .on_click(cx.listener(move |this, _, _, cx| this.store.update(cx, |s, cx| s.choose_profile(index, cx))))
                })))
            })
            .child(section("ADDONS"))
            .child(div().text_size(px(13.)).text_color(TEXT3).child("Installed in your Nuvio account. Add or remove them in Nuvio; they sync here."))
            .children(addons.into_iter().map(|(name, enabled)| {
                div()
                    .h(px(44.))
                    .px(px(16.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .rounded(px(12.))
                    .bg(CHIP)
                    .text_size(px(15.))
                    .text_color(if enabled { TEXT } else { TEXT3 })
                    .child(name)
                    .child(div().text_size(px(13.)).text_color(TEXT3).child(if enabled { "On" } else { "Off" }))
            }))
            .into_any_element()
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let phase = self.store.read(cx).phase;
        let root = div().size_full().bg(BG).font_family(FONT).text_color(TEXT).on_action(cx.listener(Self::focus_search))
            .on_action(cx.listener(Self::go_back))
            .on_action(cx.listener(Self::go_forward))
            .track_focus(&self.focus)
            .on_mouse_down(
                gpui::MouseButton::Navigate(gpui::NavigationDirection::Back),
                cx.listener(|this, _, window, cx| this.go_back(&GoBack, window, cx)),
            )
            .on_mouse_down(
                gpui::MouseButton::Navigate(gpui::NavigationDirection::Forward),
                cx.listener(|this, _, window, cx| this.go_forward(&GoForward, window, cx)),
            );
        if window.focused(cx).is_none() {
            window.focus(&self.focus, cx);
        }

        if phase == Phase::SignedOut {
            self.player = None;
            self.details = None;
            let store = self.store.clone();
            let signin = self.signin.get_or_insert_with(|| cx.new(|cx| SignIn::new(store, window, cx))).clone();
            return root.child(signin).into_any_element();
        }
        self.signin = None;

        if let Some(player) = self.player.clone() {
            return root.child(player).into_any_element();
        }

        let content: AnyElement = if let Some(details) = &self.details {
            details.clone().into_any_element()
        } else {
            match self.page {
                Page::Search => self.discover.clone().into_any_element(),
                Page::Library => self.library(window, cx),
                Page::Settings => self.settings(cx),
            }
        };
        let loading = phase == Phase::Loading && self.store.read(cx).addons.is_empty();
        root.relative().child(
            div()
                .size_full()
                .flex()
                .child(self.sidebar(cx))
                .child(div().flex_1().h_full().min_w_0().relative().child(content).when(loading, |d| {
                    d.child(div().absolute().inset_0().flex().items_center().justify_center().bg(BG).text_size(px(15.)).text_color(TEXT3).child("Syncing your Nuvio account…"))
                }).when_some(self.player_error.clone(), |d, e| {
                    d.child(div().absolute().bottom(px(24.)).left(px(24.)).right(px(24.)).p(px(16.)).rounded(px(12.)).bg(MENU).text_color(DANGER).text_size(px(14.)).child(format!("The player did not start: {e}")))
                })),
        )
        .child(ui::title_bar("title-bar"))
        .into_any_element()
    }
}
