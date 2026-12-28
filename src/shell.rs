//! The window: a sidebar (Search, Library, Settings) and the screen chosen there, a movie's details over
//! it, and the player over everything. Signed out, the sign-in screen is all there is.

use gpui::{
    AnimationExt as _, MouseButton, AnyElement, Context, Entity, FontWeight, ImageSource, ObjectFit, Subscription, Window, div, img, prelude::*, px,
};

use crate::{
    FocusSearch, GoBack, GoForward, ToggleMenu,
    addon::MetaPreview,
    details::{Details, DetailsEvent},
    calendar::{Calendar, CalendarEvent},
    discover::{Discover, DiscoverEvent},
    images,
    player::{Player, PlayerEvent},
    library::{Library, LibraryEvent},
    signin::SignIn,
    store::{Phase, Store},
    theme::*,
    tonight::{Shelf, TonightEvent, TonightPage},
    ui,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Home,
    Library,
    Calendar,
    Settings,
}

/// What waits for a yes to torrents: a stream (and its addon), or only the setting.
enum Asking {
    Play(crate::addon::Stream, Option<String>),
    TurnOn,
}

/// The actions sheet a right click opens on a title.
struct Sheet {
    preview: MetaPreview,
    in_continue: bool,
    index: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SheetAction {
    Details,
    StartOver,
    Watched,
    Remove,
    Library,
    Tonight,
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
    menu_open: bool,
    /// The place the keyboard has chosen in the open menu.
    menu_index: usize,
    library: Entity<Library>,
    calendar: Entity<Calendar>,
    /// For tonight: its page, and the shelf of picks at the window's bottom right.
    tonight: Entity<TonightPage>,
    shelf: Entity<Shelf>,
    /// For tonight's review, open over everything (6, or a click on the shelf).
    review_open: bool,
    /// The review is on screen (not under the player): its trailer may play.
    reviewing: bool,
    sheet: Option<Sheet>,
    asking: Option<Asking>,
    /// The window's background is transparent (Windows, while the video plays under it).
    see_through: bool,
    _subscriptions: Vec<Subscription>,
}

impl Shell {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let discover = cx.new(|cx| Discover::new(store.clone(), window, cx));
        let library = cx.new(|cx| Library::new(store.clone(), cx));
        let calendar = cx.new(|cx| Calendar::new(store.clone(), cx));
        let tonight = cx.new(|cx| TonightPage::new(store.clone(), cx));
        let shelf = cx.new(|cx| Shelf::new(store.clone(), cx));
        cx.observe(&crate::update::updater(cx), |_, _, cx| cx.notify()).detach();
        let on_tonight = |this: &mut Shell, event: &TonightEvent, window: &mut Window, cx: &mut Context<Shell>| match event {
            TonightEvent::Open(preview) => this.open(preview.clone(), window, cx),
            TonightEvent::Actions(preview) => this.open_sheet(preview.clone(), false, cx),
            TonightEvent::Review => this.open_review(window, cx),
            TonightEvent::Play(request) => this.play_request(request, window, cx),
        };
        let subscriptions = vec![
            cx.subscribe_in(&tonight, window, move |this, _, event, window, cx| on_tonight(this, event, window, cx)),
            cx.subscribe_in(&shelf, window, move |this, _, event, window, cx| on_tonight(this, event, window, cx)),
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.subscribe_in(&discover, window, |this, _, event, window, cx| match event {
                DiscoverEvent::Open(preview) => this.open(preview.clone(), window, cx),
                DiscoverEvent::Actions(preview, in_continue) => this.open_sheet(preview.clone(), *in_continue, cx),
            }),
            cx.subscribe_in(&library, window, |this, _, event, window, cx| match event {
                LibraryEvent::Open(preview) => this.open(preview.clone(), window, cx),
                LibraryEvent::Actions(preview) => this.open_sheet(preview.clone(), false, cx),
            }),
            cx.subscribe_in(&calendar, window, |this, _, event, window, cx| match event {
                CalendarEvent::Open(preview) => this.open(preview.clone(), window, cx),
                CalendarEvent::Actions(preview) => this.open_sheet(preview.clone(), false, cx),
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.store.update(cx, |store, cx| store.activated(cx));
                }
            }),
        ];
        // KINORA_PLAY=<url>: straight into the player with that stream, for trying the player on its own.
        if let Some(url) = std::env::var("KINORA_PLAY").ok().filter(|u| !u.is_empty()) {
            let request = crate::details::PlayRequest {
                id: String::new(),
                kind: "movie".into(),
                title: "Kinora".into(),
                // A torrent's hash plays too.
                stream: if url.contains("://") {
                    crate::addon::Stream { url: Some(url), ..Default::default() }
                } else {
                    crate::addon::Stream { info_hash: Some(url), ..Default::default() }
                },
                subtitles: Vec::new(),
                start_ms: 0,
                art: None,
                trailer: false,
                episode: None,
                next: None,
                addon: None,
            };
            let store = store.clone();
            window.on_next_frame(move |window, cx| {
                let host = crate::video_host::VideoHost::new(window);
                let wid = host.as_ref().map(|h| h.wid());
                match crate::player::start(&request, &store.read(cx).player.clone(), wid) {
                    Ok(mpv) => {
                        let player = cx.new(|cx| Player::new(store.clone(), request, mpv, host, window, cx));
                        if let Some(shell) = window.root::<Shell>().flatten() {
                            shell.update(cx, |shell, cx| shell.play_entity(player, cx));
                        }
                    }
                    Err(error) => log::warn!("KINORA_PLAY: {error:#}"),
                }
            });
        }
        Shell {
            store,
            page: Page::Home,
            signin: None,
            discover,
            details: None,
            player: None,
            player_error: None,
            history: vec![(Page::Home, None)],
            at: 0,
            focus: cx.focus_handle(),
            menu_open: false,
            menu_index: 0,
            library,
            calendar,
            tonight,
            shelf,
            review_open: false,
            reviewing: false,
            sheet: None,
            asking: None,
            see_through: false,
            _subscriptions: subscriptions,
        }
    }

    fn open(&mut self, preview: MetaPreview, window: &mut Window, cx: &mut Context<Self>) {
        self.review_open = false;
        let store = self.store.clone();
        let details = cx.new(|cx| Details::new(store, preview, cx));
        cx.subscribe_in(&details, window, |this, _, event, window, cx| match event {
            DetailsEvent::Back => this.go_back(&GoBack, window, cx),
            DetailsEvent::Play(request) => this.play_request(request, window, cx),
            DetailsEvent::AskTorrents(stream, addon) => {
                this.asking = Some(Asking::Play(stream.clone(), addon.clone()));
                cx.notify();
            }
        })
        .detach();
        self.go_to(self.page, Some(details), cx);
        window.focus(&self.focus, cx);
    }

    /// Starts the player with a stream (or a trailer).
    fn play_request(&mut self, request: &crate::details::PlayRequest, window: &mut Window, cx: &mut Context<Self>) {
        // Windows: the video's child window first, for mpv to draw in (src/video_host.rs).
        let host = crate::video_host::VideoHost::new(window);
        let wid = host.as_ref().map(|h| h.wid());
        match crate::player::start(request, &self.store.read(cx).player.clone(), wid) {
            Ok(mpv) => {
                let store = self.store.clone();
                let request = request.clone();
                let player = cx.new(|cx| Player::new(store, request, mpv, host, window, cx));
                self.player_error = None;
                self.play_entity(player, cx);
            }
            Err(error) => {
                self.player_error = Some(format!("{error:#}"));
                cx.notify();
            }
        }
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
        if self.page == Page::Calendar && self.details.is_none() {
            self.calendar.update(cx, |c, cx| c.shown(cx));
        }
        cx.notify();
    }

    fn go_back(&mut self, _: &GoBack, window: &mut Window, cx: &mut Context<Self>) {
        // Leaving the player is Escape or its back button: a stray key or mouse button must not stop the movie.
        if self.player.is_some() {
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
            // The series' page, still open under the player, finds the next episode's stream and plays it.
            PlayerEvent::Next => {
                this.player = None;
                if let Some(details) = this.details.clone() {
                    details.update(cx, |d, cx| d.play_next(cx));
                }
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
        if self.page != Page::Home || self.details.is_some() {
            self.go_to(Page::Home, None, cx);
        }
        // After the screen has switched to Home and drawn, so the list it scrolls is the one on screen.
        let discover = self.discover.clone();
        window.on_next_frame(move |window, cx| discover.update(cx, |d, cx| d.focus_search(window, cx)));
        self.discover.update(cx, |d, cx| d.focus_search(window, cx));
        cx.notify();
    }

    /// The keyboard, when no field has it. 1 Home, 2 Library, 3 the newest in Continue Watching, 4 Calendar, 5 Settings, S to
    /// search; arrows, Enter and Escape move through the screen's posters (or the open menu). Never in the player, where
    /// a stray key must not take the movie away.
    fn key_down(&mut self, event: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        // Command-Z brings back the pick just let go (not while a field has the keyboard: there it is the field's).
        if keystroke.key == "z"
            && keystroke.modifiers.secondary(cx)
            && !keystroke.modifiers.shift
            && self.player.is_none()
            && self.store.read(cx).removed.is_some()
            && (self.focus.is_focused(window) || self.review_open)
        {
            self.store.update(cx, |s, cx| s.undo_remove(cx));
            cx.stop_propagation();
            return;
        }
        if keystroke.modifiers.modified() || self.player.is_some() || self.store.read(cx).phase == Phase::SignedOut {
            return;
        }
        let key = keystroke.key.as_str();
        if self.asking.is_some() {
            match key {
                "enter" => self.accept_torrents(cx),
                "escape" => self.asking = None,
                _ => {}
            }
            cx.notify();
            cx.stop_propagation();
            return;
        }
        if self.sheet.is_some() {
            let count = self.sheet_actions(cx).len();
            match key {
                "up" => {
                    if let Some(s) = &mut self.sheet {
                        s.index = s.index.saturating_sub(1);
                    }
                }
                "down" => {
                    if let Some(s) = &mut self.sheet {
                        s.index = (s.index + 1).min(count.saturating_sub(1));
                    }
                }
                "enter" => {
                    let index = self.sheet.as_ref().map(|s| s.index).unwrap_or(0);
                    self.run_sheet_action(index, window, cx);
                }
                "escape" => self.sheet = None,
                _ => {}
            }
            cx.notify();
            cx.stop_propagation();
            return;
        }
        if self.review_open {
            // The review has the keyboard; Escape (when it has nothing of its own to undo) and 6 close it, and the
            // places' keys close it on the way to their place.
            match key {
                "6" => self.close_review(cx),
                "1" | "2" | "3" | "4" | "5" | "s" => {
                    self.close_review(cx);
                    self.shortcut(key, window, cx);
                }
                _ => {
                    let used = self.tonight.update(cx, |t, cx| t.navigate(key, window, cx));
                    if !used && key == "escape" {
                        self.close_review(cx);
                    }
                }
            }
            cx.stop_propagation();
            return;
        }
        if self.menu_open {
            match key {
                "up" => self.menu_index = self.menu_index.saturating_sub(1),
                "down" => self.menu_index = (self.menu_index + 1).min(5),
                "enter" => {
                    let index = self.menu_index;
                    self.activate_place(index, window, cx);
                }
                "escape" => self.menu_open = false,
                "1" | "2" | "3" | "4" | "5" | "6" => {
                    let index = key.parse::<usize>().unwrap_or(1) - 1;
                    self.activate_place(index, window, cx);
                }
                _ => return,
            }
            cx.notify();
            cx.stop_propagation();
            return;
        }
        // Escape folds tonight's shelf first when it is unfolded: it is on top of everything else on the screen.
        if key == "escape" && self.shelf_shown() && self.shelf.read(cx).is_open() {
            self.shelf.update(cx, |s, cx| s.close(cx));
            cx.stop_propagation();
            return;
        }
        if !self.focus.is_focused(window) {
            // A field has the keyboard (the search box, a picker's filter): its keys are its own. Only down from the
            // search box leaves it, for the posters.
            if key == "down" && self.page == Page::Home && self.details.is_none() && self.discover.read(cx).search_focus(cx).is_focused(window) {
                self.discover.update(cx, |d, cx| d.enter_from_search(window, cx));
                cx.stop_propagation();
            }
            return;
        }
        if self.details.is_some() {
            if key == "escape" {
                // An open menu on the page closes first.
                let closed = self.details.clone().is_some_and(|d| d.update(cx, |d, cx| d.close_menu(cx)));
                if !closed {
                    self.go_back(&GoBack, window, cx);
                }
                cx.stop_propagation();
            } else if let "1" | "2" | "3" | "4" | "5" | "6" | "s" = key {
                self.shortcut(key, window, cx);
                cx.stop_propagation();
            } else if key == "t" && self.toggle_tonight(window, cx) {
                cx.stop_propagation();
            }
            return;
        }
        let used = match key {
            "left" | "right" | "up" | "down" | "enter" | "escape" => match self.page {
                Page::Home => {
                    let used = self.discover.update(cx, |d, cx| d.navigate(key, window, cx));
                    // A second Escape, with nothing chosen, clears the search.
                    used || (key == "escape" && self.discover.update(cx, |d, cx| d.clear_search(window, cx)))
                }
                Page::Library => self.library.update(cx, |l, cx| l.navigate(key, cx)),
                Page::Calendar => self.calendar.update(cx, |c, cx| c.navigate(key, cx)),
                Page::Settings => false,
            },
            "t" => self.toggle_tonight(window, cx),
            "1" | "2" | "3" | "4" | "5" | "6" | "s" => {
                self.shortcut(key, window, cx);
                true
            }
            "y" => self.page == Page::Calendar && self.calendar.update(cx, |c, cx| c.navigate(key, cx)),
            _ => false,
        };
        if used {
            cx.stop_propagation();
        }
    }

    /// Whether tonight's shelf is on screen: over the posters it gathers from and over a movie's page.
    fn shelf_shown(&self) -> bool {
        !self.review_open && (self.details.is_some() || matches!(self.page, Page::Home | Page::Library))
    }

    fn shortcut(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        match key {
            "1" => self.show_page(Page::Home, cx),
            "2" => self.show_page(Page::Library, cx),
            "3" => self.open_latest(window, cx),
            "4" => self.show_page(Page::Calendar, cx),
            "5" => self.show_page(Page::Settings, cx),
            "6" => self.open_review(window, cx),
            "s" => self.focus_search(&FocusSearch, window, cx),
            _ => {}
        }
    }

    /// The menu's places, in order: Home, Library, the newest in Continue Watching, Calendar, Settings.
    fn activate_place(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.menu_open = false;
        match index {
            0 => self.show_page(Page::Home, cx),
            1 => self.show_page(Page::Library, cx),
            2 => self.open_latest(window, cx),
            3 => self.show_page(Page::Calendar, cx),
            4 => self.show_page(Page::Settings, cx),
            _ => self.open_review(window, cx),
        }
    }

    /// For tonight's review, over whatever is on screen; closing it comes back to exactly that.
    fn open_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu_open = false;
        self.sheet = None;
        self.review_open = true;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn close_review(&mut self, cx: &mut Context<Self>) {
        if self.review_open {
            self.review_open = false;
            cx.notify();
        }
    }

    /// A pick just let go, for a few seconds, where the shelf is not there to say it: its name, and Undo (Command-Z).
    fn undo_notice(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (pick, _) = self.store.read(cx).removed.clone()?;
        let bottom = 28.;
        Some(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(px(bottom))
                .flex()
                .justify_center()
                .child(
                    div()
                        .id("undo-notice")
                        .occlude()
                        .h(px(44.))
                        .pl(px(16.))
                        .pr(px(6.))
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .rounded(px(14.))
                        .bg(MENU)
                        .border_1()
                        .border_color(gpui::Rgba { r: 1., g: 1., b: 1., a: 0.09 })
                        .shadow_lg()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(ui::icon("moon", 14., TEXT2))
                        .child(div().max_w(px(320.)).truncate().text_size(px(14.)).text_color(TEXT).child(format!("Removed “{}” from tonight", pick.name)))
                        .child(
                            div()
                                .id("undo")
                                .h(px(32.))
                                .px(px(12.))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .rounded(px(10.))
                                .cursor_pointer()
                                .hover(|s| s.bg(MENU_HOVER))
                                .text_size(px(14.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(TEXT)
                                .on_click(cx.listener(|this, _, _, cx| this.store.update(cx, |s, cx| s.undo_remove(cx))))
                                .child("Undo")
                                .child(ui::key_hint(if cfg!(target_os = "macos") { "⌘Z" } else { "Ctrl+Z" })),
                        )
                        .with_animation(
                            "undo-in",
                            gpui::Animation::new(std::time::Duration::from_millis(180)).with_easing(gpui::ease_out_quint()),
                            |d, t| d.opacity(t).mt(px(10. * (1. - t))),
                        ),
                )
                .into_any_element(),
        )
    }

    /// The review, over the window: the app dimmed behind it, a way out at the top right.
    fn review_view(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("review")
            .absolute()
            .inset_0()
            .occlude()
            .bg(gpui::Rgba { r: 0., g: 0., b: 0., a: 0.82 })
            // A click around what floats closes it, as the sheet does.
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close_review(cx)))
            .child(self.tonight.clone())
            // The window still moves by its top edge, and its buttons stay clear.
            .child(ui::title_bar("review-title-bar"))
            .child(
                div()
                    .absolute()
                    .top(px(16.))
                    .right(px(18.))
                    .child(
                        ui::round_button("review-close", "close", 38.)
                            .bg(CHIP)
                            .tooltip(ui::tooltip("Close · Esc"))
                            .on_click(cx.listener(|this, _, _, cx| this.close_review(cx))),
                    ),
            )
            .with_animation(
                "review-in",
                gpui::Animation::new(std::time::Duration::from_millis(180)).with_easing(gpui::ease_out_quint()),
                |d, t| d.opacity(t),
            )
            .into_any_element()
    }

    /// T: picks the title in front (the chosen poster, or the open movie) for tonight, or lets it go. On For tonight's
    /// own page, lets the chosen one go.
    fn toggle_tonight(&mut self, _: &mut Window, cx: &mut Context<Self>) -> bool {
        let preview = if let Some(details) = &self.details {
            Some(details.read(cx).pick_preview())
        } else {
            match self.page {
                Page::Home => self.discover.read(cx).chosen_preview(cx),
                Page::Library => self.library.read(cx).chosen_preview(),
                Page::Calendar | Page::Settings => None,
            }
        };
        let Some(preview) = preview else { return false };
        self.store.update(cx, |s, cx| s.toggle_tonight(&preview, cx));
        true
    }

    fn toggle_menu(&mut self, _: &ToggleMenu, _: &mut Window, cx: &mut Context<Self>) {
        if self.player.is_some() {
            return;
        }
        self.menu_open = !self.menu_open;
        self.menu_index = match (self.details.is_some(), self.page) {
            (true, _) => 2,
            (_, Page::Home) => 0,
            (_, Page::Library) => 1,
            (_, Page::Calendar) => 3,
            (_, Page::Settings) => 4,
        };
        cx.notify();
    }

    fn open_sheet(&mut self, preview: MetaPreview, in_continue: bool, cx: &mut Context<Self>) {
        if self.player.is_some() {
            return;
        }
        self.menu_open = false;
        self.sheet = Some(Sheet { preview, in_continue, index: 0 });
        cx.notify();
    }

    fn sheet_actions(&self, cx: &gpui::App) -> Vec<(SheetAction, String, &'static str, bool)> {
        let Some(sheet) = &self.sheet else { return Vec::new() };
        let store = self.store.read(cx);
        let id = &sheet.preview.id;
        let mut actions = vec![(SheetAction::Details, "Go to details".to_string(), "info", false)];
        let picked = store.in_tonight(id);
        actions.push((SheetAction::Tonight, if picked { "Remove from tonight" } else { "Pick for tonight" }.into(), "moon", false));
        if sheet.in_continue {
            actions.push((SheetAction::StartOver, "Start from beginning".into(), "rewind", false));
            actions.push((SheetAction::Watched, "Mark as watched".into(), "check", false));
            actions.push((SheetAction::Remove, "Remove from Continue Watching".into(), "trash", true));
        } else {
            let watched = store.is_watched(id);
            actions.push((SheetAction::Watched, if watched { "Mark as unwatched" } else { "Mark as watched" }.into(), "check", false));
            let in_library = store.in_library(id);
            actions.push((SheetAction::Library, if in_library { "Remove from library" } else { "Add to library" }.into(), "library", in_library));
        }
        actions
    }

    fn run_sheet_action(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(action) = self.sheet_actions(cx).get(index).map(|a| a.0) else { return };
        let Some(sheet) = self.sheet.take() else { return };
        let preview = sheet.preview;
        let kind = if preview.kind.is_empty() { "movie".to_string() } else { preview.kind.clone() };
        match action {
            SheetAction::Details => self.open(preview, window, cx),
            SheetAction::StartOver => {
                self.open(preview, window, cx);
                if let Some(details) = &self.details {
                    details.update(cx, |d, cx| {
                        d.start_over = true;
                        cx.notify();
                    });
                }
            }
            SheetAction::Watched => {
                let id = preview.id.clone();
                self.store.update(cx, |s, cx| s.toggle_watched(&id, &kind, &preview.name, cx));
            }
            SheetAction::Tonight => {
                self.store.update(cx, |s, cx| s.toggle_tonight(&preview, cx));
            }
            SheetAction::Remove => {
                let id = preview.id.clone();
                self.store.update(cx, |s, cx| s.remove_progress(&id, cx));
            }
            SheetAction::Library => {
                let item = self.store.read(cx).library.get(&preview.id).cloned().unwrap_or(crate::account::LibraryItem {
                    content_id: preview.id.clone(),
                    content_type: kind,
                    name: Some(preview.name.clone()),
                    poster: preview.poster.clone(),
                    poster_shape: Some("POSTER".into()),
                    background: preview.background.clone(),
                    logo: None,
                    description: None,
                    release_info: preview.release_info.clone().or_else(|| preview.year()),
                    imdb_rating: preview.imdb_rating.as_deref().and_then(|r| r.parse().ok()),
                    genres: None,
                    addon_base_url: None,
                    added_at: Some(crate::account::now_ms()),
                });
                self.store.update(cx, |s, cx| s.toggle_library(item, cx));
            }
        }
        cx.notify();
    }

    /// The sheet: the window dims, the title's picture comes forward with its name, and its actions below.
    fn sheet_view(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let sheet = self.sheet.as_ref()?;
        let actions = self.sheet_actions(cx);
        let scale = window.scale_factor();
        let wide = sheet.in_continue;
        let (width, height) = if wide { (560., 315.) } else { (240., 360.) };
        let art = if wide {
            sheet.preview.background.clone().or_else(|| sheet.preview.poster.clone())
        } else {
            sheet.preview.poster.clone().or_else(|| sheet.preview.background.clone())
        };
        let image = art.and_then(|u| crate::images::get(&u, (width * scale) as u32, cx));
        let store = self.store.read(cx);
        let left = store.progress.values().find(|p| p.content_id == sheet.preview.id).filter(|_| wide).map(|p| {
            let minutes = ((p.duration - p.position).max(0) / 60_000) as i64;
            if minutes >= 60 { format!("{}h {}m left", minutes / 60, minutes % 60) } else { format!("{minutes}m left") }
        });
        let kind = if sheet.preview.kind == "series" { "Series" } else { "Movie" };
        let chosen = sheet.index;
        let count = actions.len();
        let rows: Vec<AnyElement> = actions
            .into_iter()
            .enumerate()
            .map(|(i, (_, label, icon, danger))| {
                let color = if danger { gpui::rgb(0xff6b81) } else { gpui::rgb(0xffffff) };
                div()
                    .id(("sheet-action", i))
                    .h(px(52.))
                    .px(px(20.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .cursor_pointer()
                    .when(i > 0, |d| d.border_t_1().border_color(gpui::Rgba { r: 1., g: 1., b: 1., a: 0.07 }))
                    .when(i == chosen, |d| d.bg(MENU_HOVER))
                    // The card does not clip its corners: its first and last rows round their own.
                    .when(i == 0, |d| d.rounded_t(px(16.)))
                    .when(i + 1 == count, |d| d.rounded_b(px(16.)))
                    .on_mouse_move(cx.listener(move |this, _, _, cx| {
                        if let Some(s) = &mut this.sheet
                            && s.index != i
                        {
                            s.index = i;
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| this.run_sheet_action(i, window, cx)))
                    .child(div().text_size(px(16.)).text_color(color).child(label))
                    .child(ui::icon(icon, 19., color))
                    .into_any_element()
            })
            .collect();
        Some(
            div()
                .id("sheet")
                .absolute()
                .inset_0()
                .occlude()
                .bg(gpui::Rgba { r: 0., g: 0., b: 0., a: 0.8 })
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(18.))
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.sheet = None;
                    cx.notify();
                }))
                .child(
                    div()
                        .relative()
                        .w(px(width))
                        .h(px(height))
                        .rounded(px(20.))
                        .bg(PLACEHOLDER_TILE)
                        .shadow_lg()
                        .when_some(image, |d, image| {
                            d.child(gpui::img(gpui::ImageSource::Render(image)).size_full().rounded(px(20.)).object_fit(gpui::ObjectFit::Cover))
                        })
                        .when_some(left, |d, left| {
                            d.child(
                                div()
                                    .absolute()
                                    .top(px(14.))
                                    .right(px(14.))
                                    .px(px(12.))
                                    .py(px(6.))
                                    .rounded(px(10.))
                                    .bg(gpui::Rgba { r: 0., g: 0., b: 0., a: 0.72 })
                                    .text_size(px(15.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(TEXT)
                                    .child(left),
                            )
                        }),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(2.))
                        .child(div().text_size(px(18.)).font_weight(FontWeight::SEMIBOLD).text_color(TEXT).child(sheet.preview.name.clone()))
                        .child(div().text_size(px(14.)).text_color(TEXT2).child(kind)),
                )
                .child(
                    div()
                        .id("sheet-actions")
                        .w(px(380.))
                        .rounded(px(16.))
                        .overflow_hidden()
                        .bg(MENU)
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .children(rows),
                )
                .with_animation(
                    "sheet-in",
                    gpui::Animation::new(std::time::Duration::from_millis(150)).with_easing(gpui::ease_out_quint()),
                    |sheet, delta| sheet.opacity(delta),
                )
                .into_any_element(),
        )
    }

    /// Torrents turned on; the stream that was asked about plays.
    fn accept_torrents(&mut self, cx: &mut Context<Self>) {
        crate::torrent::allow(true);
        if let Some(Asking::Play(stream, addon)) = self.asking.take()
            && let Some(details) = self.details.clone()
        {
            details.update(cx, |d, cx| d.play(stream, addon, cx));
        }
        cx.notify();
    }

    /// Asked once, before the first torrent (or when they are turned on in Settings): what playing one means.
    fn asking_view(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let asking = self.asking.as_ref()?;
        let accept = if matches!(asking, Asking::Play(..)) { "Play" } else { "Turn on" };
        let line = |text: &'static str| div().text_size(px(15.)).line_height(px(22.)).text_color(TEXT2).child(text);
        Some(
            div()
                .id("asking")
                .absolute()
                .inset_0()
                .occlude()
                .bg(gpui::Rgba { r: 0., g: 0., b: 0., a: 0.8 })
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.asking = None;
                    cx.notify();
                }))
                .child(
                    div()
                        .id("asking-card")
                        .w(px(440.))
                        .p(px(26.))
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .rounded(px(20.))
                        .bg(MENU)
                        .shadow_lg()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(div().text_size(px(20.)).font_weight(FontWeight::BOLD).text_color(TEXT).child("Play torrents?"))
                        .child(line("A torrent comes from other people's computers. While it plays, they can see your IP address, and your computer sends them the parts it already has."))
                        .child(line("Play only what you have the right to watch and share. You can turn this off in Settings."))
                        .child(
                            div()
                                .pt(px(8.))
                                .flex()
                                .justify_end()
                                .gap(px(10.))
                                .child(ui::button("asking-cancel", "Cancel", false).on_click(cx.listener(|this, _, _, cx| {
                                    this.asking = None;
                                    cx.notify();
                                })))
                                .child(ui::button("asking-accept", accept, true).on_click(cx.listener(|this, _, _, cx| this.accept_torrents(cx)))),
                        ),
                )
                .with_animation(
                    "asking-in",
                    gpui::Animation::new(std::time::Duration::from_millis(150)).with_easing(gpui::ease_out_quint()),
                    |view, delta| view.opacity(delta),
                )
                .into_any_element(),
        )
    }

    fn show_page(&mut self, page: Page, cx: &mut Context<Self>) {
        self.menu_open = false;
        self.review_open = false;
        if self.page != page || self.details.is_some() {
            self.go_to(page, None, cx);
        } else {
            cx.notify();
        }
    }

    /// The newest movie in Continue Watching, opened.
    fn open_latest(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu_open = false;
        let Some((preview, _)) = self.latest(cx) else { return };
        self.open(preview, window, cx);
    }

    fn latest(&self, cx: &gpui::App) -> Option<(MetaPreview, String)> {
        let store = self.store.read(cx);
        let entry = store.continue_watching().into_iter().next()?;
        let item = store.library.get(&entry.content_id);
        let name = item
            .and_then(|i| i.name.clone())
            .or_else(|| store.titles.get(&entry.content_id).map(|t| t.0.clone()))
            .unwrap_or_else(|| entry.content_id.clone());
        let preview = MetaPreview {
            id: entry.content_id.clone(),
            kind: entry.content_type.clone(),
            name: name.clone(),
            poster: item.and_then(|i| i.poster.clone()),
            background: item.and_then(|i| i.background.clone()),
            release_info: None,
            year: None,
            imdb_rating: None,
        };
        Some((preview, name))
    }

    /// The bar across the top, as in HEY: Search on the left, the app and its places in the middle, the profile on the
    /// right. It is also the window's title bar: drag it to move the window, double-click it to zoom.
    fn nav_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let stop = |_: &gpui::MouseDownEvent, _: &mut Window, cx: &mut gpui::App| cx.stop_propagation();
        let store = self.store.read(cx);
        let profile = store.profiles.iter().find(|p| p.profile_index == store.profile);
        let initial = profile.and_then(|p| p.name.chars().next()).map(|c| c.to_uppercase().to_string()).unwrap_or_else(|| "·".into());
        let avatar_color = profile
            .and_then(|p| p.avatar_color_hex.as_deref())
            .and_then(|hex| u32::from_str_radix(hex.trim_start_matches('#'), 16).ok())
            .map(|v| gpui::rgb(v & 0xffffff))
            .unwrap_or(gpui::rgb(0x3a3a3c));
        let here = if self.details.is_some() { None } else { Some(self.page) };
        let latest = self.latest(cx).map(|(_, name)| name);

        let places: Vec<(&'static str, String, &'static str, Option<Page>)> = vec![
            ("home", "Home".into(), "1", Some(Page::Home)),
            ("library", "Library".into(), "2", Some(Page::Library)),
            ("latest", latest.clone().map(|n| format!("Continue: {n}")).unwrap_or_else(|| "Continue Watching".into()), "3", None),
            ("calendar", "Calendar".into(), "4", Some(Page::Calendar)),
            ("settings", "Settings".into(), "5", Some(Page::Settings)),
            ("tonight", "For tonight".into(), "6", None),
        ];
        let menu = self.menu_open.then(|| {
            let rows = places.into_iter().enumerate().map(|(index, (id, label, key, _page))| {
                let chosen = index == self.menu_index;
                let enabled = id != "latest" || latest.is_some();
                div()
                    .id(id)
                    .h(px(40.))
                    .px(px(14.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(16.))
                    .rounded(px(9.))
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if enabled { TEXT } else { TEXT3 })
                    .when(enabled, |d| d.cursor_pointer().hover(|s| s.bg(MENU_HOVER)))
                    .when(chosen, |d| d.bg(MENU_HOVER))
                    .on_mouse_move(cx.listener(move |this, _, _, cx| {
                        if this.menu_index != index {
                            this.menu_index = index;
                            cx.notify();
                        }
                    }))
                    .child(div().truncate().child(label))
                    .child(div().text_size(px(12.)).text_color(TEXT3).child(key))
                    .on_click(cx.listener(move |this, _, window, cx| this.activate_place(index, window, cx)))
            });
            gpui::deferred(
                div()
                    .absolute()
                    .top(px(44.))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .id("places-menu")
                            .occlude()
                            .w(px(300.))
                            .p(px(6.))
                            .rounded(px(14.))
                            .bg(MENU)
                            .shadow_lg()
                            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                                this.menu_open = false;
                                cx.notify();
                            }))
                            .children(rows),
                    ),
            )
            .with_priority(2)
        });
        let here_label: String = match here {
            Some(Page::Home) => "Home".into(),
            Some(Page::Library) => "Library".into(),
            Some(Page::Calendar) => "Calendar".into(),
            Some(Page::Settings) => "Settings".into(),
            None => self.details.as_ref().map(|d| d.read(cx).title()).unwrap_or_else(|| "Movie".into()),
        };

        div()
            .id("nav-bar")
            .relative()
            .h(px(52.))
            .w_full()
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            // Room for the window's buttons on the Mac; Windows keeps its own title bar above.
            .pl(px(if cfg!(target_os = "macos") { 92. } else { 18. }))
            .pr(px(18.))
            .bg(BG)
            .border_b_1()
            .border_color(gpui::Rgba { r: 1., g: 1., b: 1., a: 0.06 })
            .on_mouse_down(MouseButton::Left, |event: &gpui::MouseDownEvent, window, _| {
                if event.click_count == 2 {
                    window.titlebar_double_click();
                } else {
                    window.start_window_move();
                }
            })
            .child(
                div()
                    .id("nav-search")
                    .h(px(34.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .rounded(px(9.))
                    .cursor_pointer()
                    .hover(|s| s.bg(CHIP))
                    .on_mouse_down(MouseButton::Left, stop)
                    .on_click(cx.listener(|this, _, window, cx| this.focus_search(&FocusSearch, window, cx)))
                    .child(ui::icon("search", 18., TEXT))
                    .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).text_color(TEXT).child("Search")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .children(self.update_pill(cx))
                    .child(
                div()
                    .id("nav-profile")
                    .size(px(32.))
                    .rounded_full()
                    .bg(avatar_color)
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_size(px(14.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(TEXT)
                    .on_mouse_down(MouseButton::Left, stop)
                    .on_click(cx.listener(|this, _, _, cx| this.show_page(Page::Settings, cx)))
                    .child(initial),
                    ),
            )
            // The app's name and its places, centered on the window itself: the sides differ in width (the window's
            // buttons, Search, the profile), so centering between them would lean right.
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .relative()
                            .child(
                                div()
                                    .id("nav-places")
                                    .h(px(34.))
                                    .px(px(12.))
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .rounded(px(9.))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(CHIP))
                                    .when(self.menu_open, |d| d.bg(CHIP))
                                    .on_mouse_down(MouseButton::Left, stop)
                                    .on_click(cx.listener(|this, _, window, cx| this.toggle_menu(&ToggleMenu, window, cx)))
                                    .child(gpui::img("kinora-icon.png").size(px(22.)).flex_none())
                            .child(div().text_size(px(17.)).font_weight(FontWeight::BOLD).text_color(TEXT).child("Kinora"))
                                    .child(div().max_w(px(260.)).truncate().text_size(px(15.)).text_color(TEXT3).child(here_label))
                                    .child(ui::icon("down", 15., TEXT2)),
                            )
                            .children(menu),
                    ),
            )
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
            .child(section("TORRENTS"))
            .child(div().max_w(px(560.)).text_size(px(13.)).line_height(px(19.)).text_color(TEXT3).child(
                "Some addons offer torrents, which come from other people's computers. While one plays, they can see your IP \
                 address, and your computer sends them the parts it already has.",
            ))
            .child(div().flex().child(if crate::torrent::allowed() {
                ui::button("torrents", "Turn off", false).on_click(cx.listener(|_, _, _, cx| {
                    crate::torrent::allow(false);
                    cx.notify();
                }))
            } else {
                ui::button("torrents", "Turn on", false).on_click(cx.listener(|this, _, _, cx| {
                    this.asking = Some(Asking::TurnOn);
                    cx.notify();
                }))
            }))
            // What the GPL asks an app to show: that it is free software, under which license, without warranty, and
            // where to read it; and the open-source parts inside, with theirs.
            .child(section("ABOUT"))
            .child(div().text_size(px(16.)).text_color(TEXT).child(format!("Kinora {}", env!("CARGO_PKG_VERSION"))))
            .child(self.update_row(cx))
            .child(div().max_w(px(560.)).text_size(px(13.)).line_height(px(19.)).text_color(TEXT3).child(
                "Free software under the GNU General Public License v3 or later, with no warranty. It includes mpv, FFmpeg \
                 and other open-source software, each under its own license.",
            ))
            .child(
                div()
                    .flex()
                    .gap(px(10.))
                    .child(ui::button("about-license", "License", false).on_click(cx.listener(|_, _, _, cx| match licenses_dir() {
                        Some(dir) => cx.open_with_system(&dir.join("Kinora-LICENSE.txt")),
                        None => cx.open_url("https://github.com/AvidRambo/kinora/blob/main/LICENSE"),
                    })))
                    .child(ui::button("about-notices", "Open-source notices", false).on_click(cx.listener(|_, _, _, cx| match licenses_dir() {
                        Some(dir) => cx.open_with_system(&dir.join("NOTICE.txt")),
                        None => cx.open_url("https://github.com/AvidRambo/kinora#credits"),
                    }))),
            )
            .into_any_element()
    }
}

impl Shell {
    /// Settings' line about updates: where the update stands, and what can be done about it.
    fn update_row(&self, cx: &mut Context<Self>) -> AnyElement {
        use crate::update::State;
        let updater = crate::update::updater(cx);
        let (state, progress) = {
            let u = updater.read(cx);
            (u.state.clone(), u.progress())
        };
        let note = |text: String, color| div().text_size(px(13.)).text_color(color).child(text);
        let check = |label: &'static str| {
            let updater = updater.clone();
            ui::button("update-check", label, false).on_click(move |_, _, cx| updater.update(cx, |u, cx| u.check(cx)))
        };
        let row = div().flex().flex_wrap().items_center().gap(px(10.));
        match state {
            State::Idle => row.child(check("Check for updates")),
            State::Checking => row.child(note("Checking for updates…".into(), TEXT3)),
            State::UpToDate => row.child(note("Up to date.".into(), TEXT3)).child(check("Check again")),
            State::Downloading { version } => row.child(note(format!("Downloading Kinora {version}… {}%", (progress * 100.).round() as u32), TEXT3)),
            State::Ready { version } => {
                let restart = updater.clone();
                row.child(note(format!("Kinora {version} is ready."), TEXT))
                    .child(ui::button("update-restart", "Restart to update", true).on_click(move |_, _, cx| restart.update(cx, |u, cx| u.restart(cx))))
                    .child(ui::button("update-notes", "What's new", false).on_click(move |_, _, cx| cx.open_url(&crate::update::notes_url(&version))))
            }
            State::Failed(error) => row.child(div().max_w(px(520.)).child(note(format!("Couldn't update: {error}"), DANGER))).child(check("Try again")),
            State::Unsupported(why) => row.child(note(why, TEXT3)),
        }
        .into_any_element()
    }

    /// In the top bar: Restart to update once an update is ready, and for a while after one, what it brought.
    fn update_pill(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        use crate::update::State;
        let updater = crate::update::updater(cx);
        let (state, updated_from) = {
            let u = updater.read(cx);
            (u.state.clone(), u.updated_from.clone())
        };
        let pill = |id: &'static str| {
            div()
                .id(id)
                .h(px(32.))
                .px(px(12.))
                .flex()
                .items_center()
                .gap(px(7.))
                .rounded_full()
                .cursor_pointer()
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        };
        if let State::Ready { version } = state {
            return Some(
                pill("nav-update")
                    .bg(ACCENT)
                    .text_color(ON_ACCENT)
                    .hover(|s| s.opacity(0.9))
                    .tooltip(ui::tooltip(format!("Kinora {version} is ready")))
                    .on_click(move |_, _, cx| updater.update(cx, |u, cx| u.restart(cx)))
                    .child(ui::icon("download", 15., ON_ACCENT))
                    .child("Restart to update")
                    .into_any_element(),
            );
        }
        updated_from.map(|_| {
            pill("nav-updated")
                .bg(CHIP)
                .text_color(TEXT)
                .hover(|s| s.bg(CHIP_HOVER))
                .tooltip(ui::tooltip("See what's new"))
                .on_click(move |_, _, cx| {
                    cx.open_url(&crate::update::notes_url(crate::update::current()));
                    updater.update(cx, |u, cx| u.dismiss_updated(cx));
                })
                .child(ui::icon("check", 15., TEXT))
                .child(format!("Updated to Kinora {}", crate::update::current()))
                .into_any_element()
        })
    }
}

/// The licenses that come with the app: Contents/Resources/Licenses on the Mac (script/bundle), Licenses beside
/// Kinora.exe on Windows (script/windows). None when run from a build folder, where there are none.
fn licenses_dir() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let path = if cfg!(target_os = "macos") { dir.parent()?.join("Resources").join("Licenses") } else { dir.join("Licenses") };
    path.is_dir().then_some(path)
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let phase = self.store.read(cx).phase;
        // Windows plays the video in a child window under GPUI's content: while it plays, the window paints nothing
        // where the player paints nothing, so the video shows through.
        let see_through = cfg!(windows) && self.player.is_some();
        if see_through != self.see_through {
            self.see_through = see_through;
            window.set_background_appearance(if see_through { gpui::WindowBackgroundAppearance::Transparent } else { gpui::WindowBackgroundAppearance::Opaque });
        }
        let root = div().size_full().when(!see_through, |d| d.bg(BG)).font_family(FONT).text_color(TEXT).on_action(cx.listener(Self::focus_search))
            .on_action(cx.listener(Self::go_back))
            .on_action(cx.listener(Self::go_forward))
            .on_action(cx.listener(Self::toggle_menu))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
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

        // Signed out, the sign-in screen is all there is (a player started with KINORA_PLAY plays on).
        if phase == Phase::SignedOut && self.player.is_none() {
            self.details = None;
            self.asking = None;
            let store = self.store.clone();
            let signin = self.signin.get_or_insert_with(|| cx.new(|cx| SignIn::new(store, window, cx))).clone();
            return root.child(signin).into_any_element();
        }
        self.signin = None;

        // The review's trailer plays while the review is on screen: not under the player, not once it is closed.
        let reviewing = self.review_open && self.player.is_none();
        if reviewing != self.reviewing {
            self.reviewing = reviewing;
            if reviewing {
                self.tonight.update(cx, |t, cx| t.opened(window, cx));
            } else {
                self.tonight.update(cx, |t, _| t.hidden());
            }
        }
        if let Some(player) = self.player.clone() {
            return root.child(player).into_any_element();
        }

        let content: AnyElement = if let Some(details) = &self.details {
            details.clone().into_any_element()
        } else {
            match self.page {
                Page::Home => self.discover.clone().into_any_element(),
                Page::Library => self.library.clone().into_any_element(),
                Page::Calendar => self.calendar.clone().into_any_element(),
                Page::Settings => self.settings(cx),
            }
        };
        // The shelf of tonight's picks, at the bottom in the middle: over the posters it gathers from and over a movie's
        // page (where the moon picks it); not over the Calendar (its months fill the window), Settings or the review.
        let shelf = self
            .shelf_shown()
            .then(|| div().absolute().bottom(px(22.)).left_0().right_0().flex().justify_center().child(self.shelf.clone()));
        let review = self.review_open.then(|| self.review_view(cx));
        // The shelf says it itself when it shows; elsewhere (the review, the last pick gone) a notice of its own.
        let shelf_says_it = shelf.is_some() && !self.store.read(cx).tonight.is_empty();
        let undo = (!shelf_says_it).then(|| self.undo_notice(cx)).flatten();
        let loading = phase == Phase::Loading && self.store.read(cx).addons.is_empty();
        // A movie's page goes edge to edge: no bar over it (its keys still work), unless the menu is asked for.
        let immersive = self.details.is_some() && !self.menu_open;
        let nav = (!immersive).then(|| self.nav_bar(cx));
        let sheet = self.sheet_view(window, cx);
        let asking = self.asking_view(cx);
        root.relative().child(
            div()
                .size_full()
                .flex()
                .flex_col()
                .children(nav)
                .child(div().flex_1().min_h_0().w_full().relative().child(content).when(loading, |d| {
                    d.child(div().absolute().inset_0().flex().items_center().justify_center().bg(BG).text_size(px(15.)).text_color(TEXT3).child("Syncing your Nuvio account…"))
                }).when_some(self.player_error.clone(), |d, e| {
                    d.child(div().absolute().bottom(px(24.)).left(px(24.)).right(px(24.)).p(px(16.)).rounded(px(12.)).bg(MENU).text_color(DANGER).text_size(px(14.)).child(format!("The player did not start: {e}")))
                }).children(shelf)),
        )
        .when(immersive, |d| {
            // A movie's page has no top bar: the window's own strip carries back, beside the window's buttons and on
            // their line, so it stays in reach however far the page scrolls.
            d.child(
                ui::title_bar("title-bar")
                    .h(px(52.))
                    .pl(px(if cfg!(target_os = "macos") { 84. } else { 18. }))
                    .flex()
                    .items_center()
                    .child(
                        ui::round_button("details-back", "back", 36.)
                            .bg(SCRIM)
                            .tooltip(ui::tooltip("Back · Esc"))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, _, window, cx| this.go_back(&GoBack, window, cx))),
                    ),
            )
        })
        .children(review)
        .children(undo)
        .children(sheet)
        .children(asking)
        .into_any_element()
    }
}
