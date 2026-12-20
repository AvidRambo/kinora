//! Signing in to the Nuvio account: a code to approve on nuvio.tv/link from a phone that is already signed
//! in (the way the TV apps do it), or the account's email and password.

use std::time::Duration;

use gpui::{AnimationExt as _, AnyElement, Context, Entity, FontWeight, Subscription, Task, Window, div, prelude::*, px};

use crate::{
    account::{DeviceLink, LinkState},
    input::{InputEvent, TextInput},
    store::Store,
    theme::*,
    ui,
};

/// Cinemeta's popular movies: public, and what every Nuvio app starts with.
const POPULAR: &str = "https://v3-cinemeta.strem.io/catalog/movie/top.json";

pub struct SignIn {
    store: Entity<Store>,
    email: Entity<TextInput>,
    password: Entity<TextInput>,
    link: Option<DeviceLink>,
    link_note: Option<String>,
    busy: bool,
    error: Option<String>,
    /// Posters for the wall behind the screen.
    posters: Vec<String>,
    _link_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl SignIn {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let email = cx.new(|cx| TextInput::new("Email", cx));
        let password = cx.new(|cx| TextInput::new("Password", cx).masked());
        let subscriptions = vec![
            cx.subscribe_in(&email, window, |this, _, event, window, cx| {
                if let InputEvent::Submit = event {
                    let handle = gpui::Focusable::focus_handle(this.password.read(cx), cx);
                    window.focus(&handle, cx);
                }
            }),
            cx.subscribe(&password, |this, _, event, cx| {
                if let InputEvent::Submit = event {
                    this.sign_in(cx);
                }
            }),
        ];
        let mut this = SignIn {
            store,
            email,
            password,
            link: None,
            link_note: None,
            busy: false,
            error: None,
            posters: Vec::new(),
            _link_task: None,
            _subscriptions: subscriptions,
        };
        this.start_link(cx);
        this.fetch_posters(cx);
        this
    }

    fn fetch_posters(&mut self, cx: &mut Context<Self>) {
        let task = cx.background_spawn(async move {
            let page: serde_json::Value = crate::net::get_json(POPULAR).ok()?;
            let posters: Vec<String> = page["metas"]
                .as_array()?
                .iter()
                .filter_map(|m| m["poster"].as_str().map(str::to_string))
                .take(40)
                .collect();
            Some(posters)
        });
        cx.spawn(async move |this, cx| {
            if let Some(posters) = task.await.filter(|p| !p.is_empty()) {
                let _ = this.update(cx, |this, cx| {
                    this.posters = posters;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn start_link(&mut self, cx: &mut Context<Self>) {
        self.link = None;
        self.link_note = None;
        let account = self.store.read(cx).account.clone();
        self._link_task = Some(cx.spawn(async move |this, cx| {
            let started = {
                let account = account.clone();
                cx.background_spawn(async move { account.start_link() }).await
            };
            let link = match started {
                Ok(link) => link,
                Err(error) => {
                    let _ = this.update(cx, |this, cx| {
                        this.link_note = Some(format!("{error:#}"));
                        cx.notify();
                    });
                    return;
                }
            };
            log::info!("sign-in code ready");
            let every = link.every;
            if this.update(cx, |this, cx| {
                this.link = Some(link.clone());
                cx.notify();
            })
            .is_err()
            {
                return;
            }
            let mut failures = 0;
            for _ in 0..120 {
                cx.background_executor().timer(every).await;
                let polled = {
                    let account = account.clone();
                    let link = link.clone();
                    cx.background_spawn(async move { account.poll_link(&link) }).await
                };
                match polled {
                    Ok(LinkState::Pending) => failures = 0,
                    Ok(LinkState::Approved) => {
                        let finished = {
                            let account = account.clone();
                            let link = link.clone();
                            cx.background_spawn(async move { account.finish_link(&link) }).await
                        };
                        let _ = this.update(cx, |this, cx| match finished {
                            Ok(_) => this.store.update(cx, |store, cx| store.signed_in(cx)),
                            Err(error) => {
                                this.link_note = Some(format!("{error:#}"));
                                cx.notify();
                            }
                        });
                        return;
                    }
                    Ok(LinkState::Expired) => break,
                    Err(_) => {
                        failures += 1;
                        if failures >= 3 {
                            break;
                        }
                    }
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.link = None;
                this.link_note = Some("The code expired.".into());
                cx.notify();
            });
        }));
    }

    fn sign_in(&mut self, cx: &mut Context<Self>) {
        let email = self.email.read(cx).text().trim().to_string();
        let password = self.password.read(cx).text().to_string();
        if email.is_empty() || password.is_empty() || self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let account = self.store.read(cx).account.clone();
        let task = cx.background_spawn(async move { account.sign_in(&email, &password) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(_) => this.store.update(cx, |store, cx| store.signed_in(cx)),
                    Err(error) => this.error = Some(format!("{error:#}")),
                }
                cx.notify();
            });
        })
        .detach();
        let _ = Duration::ZERO;
    }
}

fn field(input: Entity<TextInput>, icon: &'static str) -> impl IntoElement {
    div()
        .h(px(50.))
        .px(px(16.))
        .flex()
        .items_center()
        .gap(px(12.))
        .rounded(px(12.))
        .bg(gpui::Rgba { r: 1., g: 1., b: 1., a: 0.07 })
        .border_1()
        .border_color(gpui::Rgba { r: 1., g: 1., b: 1., a: 0.06 })
        .text_size(px(16.))
        .text_color(TEXT)
        .child(ui::icon(icon, 17., TEXT3))
        .child(div().flex_1().min_w_0().overflow_hidden().child(input))
}

/// What went wrong signing in, said for a person: the server's own words only when there is nothing better.
fn friendly(error: &str) -> String {
    let lower = error.to_lowercase();
    if lower.contains("invalid login credentials") {
        "That email and password don't match a Nuvio account.".into()
    } else if lower.contains("email not confirmed") {
        "Confirm your email first: Nuvio sent you a link.".into()
    } else if lower.contains("rate limited") {
        "Too many tries. Wait a minute and try again.".into()
    } else if lower.starts_with("reaching") {
        "Couldn't reach Nuvio. Check your connection and try again.".into()
    } else {
        error.split_once(": ").map(|(_, m)| m).unwrap_or(error).to_string()
    }
}

const POSTER_W: f32 = 132.;
const POSTER_GAP: f32 = 14.;

impl SignIn {
    /// Behind it all, the week's popular movies from Cinemeta (the catalog every Nuvio and Stremio app starts with),
    /// dimmed: a wall of posters in columns that sit at different heights.
    fn wall(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.posters.is_empty() {
            return None;
        }
        let viewport = window.viewport_size();
        let pixels = (POSTER_W * window.scale_factor()) as u32;
        let height = POSTER_W * 1.5;
        let columns = (f32::from(viewport.width) / (POSTER_W + POSTER_GAP)).ceil() as usize + 1;
        let rows = (f32::from(viewport.height) / (height + POSTER_GAP)).ceil() as usize + 2;
        let n = self.posters.len();
        let columns: Vec<AnyElement> = (0..columns)
            .map(|c| {
                let lift = [40., 120., 0., 80., 160.][c % 5];
                let posters: Vec<AnyElement> = (0..rows)
                    .map(|r| {
                        let url = &self.posters[(c * 7 + r * 3) % n];
                        let image = crate::images::get(url, pixels, cx);
                        div()
                            .w(px(POSTER_W))
                            .h(px(height))
                            .flex_none()
                            .rounded(px(12.))
                            .bg(PLACEHOLDER_TILE)
                            .when_some(image, |d, image| {
                                d.child(gpui::img(gpui::ImageSource::Render(image)).size_full().rounded(px(12.)).object_fit(gpui::ObjectFit::Cover))
                            })
                            .into_any_element()
                    })
                    .collect();
                div().flex_none().flex().flex_col().gap(px(POSTER_GAP)).mt(px(-lift)).children(posters).into_any_element()
            })
            .collect();
        Some(
            div()
                .absolute()
                .inset_0()
                .overflow_hidden()
                .child(div().absolute().top(px(-60.)).left(px(-40.)).flex().gap(px(POSTER_GAP)).children(columns))
                .child(div().absolute().inset_0().bg(gpui::Rgba { r: 0., g: 0., b: 0., a: 0.62 }))
                // Darker down the middle, where the words are: the posters show at the sides.
                .child(
                    div().absolute().inset_0().flex().justify_center().child(
                        div()
                            .w(px(1000.))
                            .h_full()
                            .flex()
                            .child(div().flex_1().h_full().bg(gpui::linear_gradient(
                                90.,
                                gpui::linear_color_stop(gpui::Rgba { r: 0., g: 0., b: 0., a: 0. }, 0.),
                                gpui::linear_color_stop(gpui::Rgba { r: 0., g: 0., b: 0., a: 0.88 }, 1.),
                            )))
                            .child(div().flex_1().h_full().bg(gpui::linear_gradient(
                                90.,
                                gpui::linear_color_stop(gpui::Rgba { r: 0., g: 0., b: 0., a: 0.88 }, 0.),
                                gpui::linear_color_stop(gpui::Rgba { r: 0., g: 0., b: 0., a: 0. }, 1.),
                            ))),
                    ),
                )
                .with_animation(
                    "wall-in",
                    gpui::Animation::new(Duration::from_millis(700)).with_easing(gpui::ease_out_quint()),
                    |wall, delta| wall.opacity(delta),
                )
                .into_any_element(),
        )
    }

    /// The code to approve, one character to a box.
    fn code_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(link) = &self.link else {
            let note = self.link_note.clone();
            return div()
                .h(px(64.))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(12.))
                .text_size(px(14.))
                .text_color(TEXT3)
                .child(note.clone().unwrap_or_else(|| "Getting a code…".into()))
                .when(note.is_some(), |d| {
                    d.child(
                        ui::button("new-code", "New code", false)
                            .h(px(34.))
                            .px(px(14.))
                            .text_size(px(14.))
                            .on_click(cx.listener(|this, _, _, cx| this.start_link(cx))),
                    )
                })
                .into_any_element();
        };
        let boxes = link.user_code.chars().enumerate().map(|(i, c)| {
            if c == '-' {
                return div().w(px(10.)).h(px(3.)).rounded_full().bg(TEXT3).into_any_element();
            }
            div()
                .id(("code", i))
                .w(px(46.))
                .h(px(60.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(12.))
                .bg(gpui::Rgba { r: 1., g: 1., b: 1., a: 0.08 })
                .border_1()
                .border_color(gpui::Rgba { r: 1., g: 1., b: 1., a: 0.1 })
                .text_size(px(30.))
                .font_weight(FontWeight::BOLD)
                .text_color(TEXT)
                .child(c.to_string())
                .into_any_element()
        });
        div().flex().items_center().justify_center().gap(px(8.)).children(boxes.collect::<Vec<_>>()).into_any_element()
    }
}

impl Render for SignIn {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let wall = self.wall(window, cx);
        let url = self.link.as_ref().map(|l| l.link.clone());
        let rule = || div().flex_1().h(px(1.)).bg(gpui::Rgba { r: 1., g: 1., b: 1., a: 0.1 });
        let card = div()
            .w(px(420.))
            .p(px(28.))
            .flex()
            .flex_col()
            .gap(px(14.))
            .rounded(px(24.))
            .bg(gpui::Rgba { r: 0.085, g: 0.085, b: 0.095, a: 1. })
            .border_1()
            .border_color(gpui::Rgba { r: 1., g: 1., b: 1., a: 0.08 })
            .shadow_lg()
            .child(
                div()
                    .text_size(px(14.))
                    .text_color(TEXT2)
                    .text_center()
                    .child("On your phone or computer, where Nuvio is signed in, approve this code:"),
            )
            .child(self.code_view(cx))
            .when_some(url, |d, url| {
                d.child(
                    div().flex().justify_center().child(
                        div()
                            .id("open-link")
                            .h(px(32.))
                            .px(px(12.))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .rounded(px(8.))
                            .cursor_pointer()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(TEXT)
                            .hover(|s| s.bg(gpui::Rgba { r: 1., g: 1., b: 1., a: 0.08 }))
                            .on_click(move |_, _, cx| cx.open_url(&url))
                            .child("Open nuvio.tv/link")
                            .child(ui::icon("next", 14., TEXT2)),
                    ),
                )
            })
            .child(
                div()
                    .py(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(rule())
                    .child(div().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(TEXT3).child("OR WITH YOUR EMAIL"))
                    .child(rule()),
            )
            .child(field(self.email.clone(), "user"))
            .child(field(self.password.clone(), "lock"))
            .when_some(self.error.clone(), |d, e| d.child(div().text_size(px(13.)).text_color(DANGER).child(friendly(&e))))
            .child(
                ui::button("sign-in", if self.busy { "Signing in…" } else { "Sign in" }, true)
                    .h(px(50.))
                    .when(self.busy, |b| b.opacity(0.6))
                    .on_click(cx.listener(|this, _, _, cx| this.sign_in(cx))),
            );
        div()
            .id("sign-in-screen")
            .size_full()
            .relative()
            .bg(BG)
            .children(wall)
            .child(ui::title_bar("sign-in-title-bar"))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(22.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(8.))
                            .child(gpui::img("kinora-icon.png").size(px(64.)))
                            .child(div().pt(px(6.)).text_size(px(32.)).font_weight(FontWeight::BOLD).text_color(TEXT).child("Welcome to Kinora"))
                            .child(
                                div()
                                    .max_w(px(420.))
                                    .text_center()
                                    .text_size(px(15.))
                                    .text_color(TEXT2)
                                    .child("Sign in with your Nuvio account: your library, Continue Watching and addons come with you."),
                            ),
                    )
                    .child(card)
                    .child(div().text_size(px(12.)).text_color(TEXT3).child("Unofficial. Not made by or affiliated with the Nuvio team.")),
            )
    }
}
