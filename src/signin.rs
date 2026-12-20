//! Signing in to the Nuvio account: a code to approve on nuvio.tv/link from a phone that is already signed
//! in (the way the TV apps do it), or the account's email and password.

use std::time::Duration;

use gpui::{Context, Entity, FontWeight, Subscription, Task, Window, div, prelude::*, px};

use crate::{
    account::{DeviceLink, LinkState},
    input::{InputEvent, TextInput},
    store::Store,
    theme::*,
    ui,
};

pub struct SignIn {
    store: Entity<Store>,
    email: Entity<TextInput>,
    password: Entity<TextInput>,
    link: Option<DeviceLink>,
    link_note: Option<String>,
    busy: bool,
    error: Option<String>,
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
            _link_task: None,
            _subscriptions: subscriptions,
        };
        this.start_link(cx);
        this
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

fn field(input: Entity<TextInput>) -> impl IntoElement {
    div().h(px(48.)).px(px(16.)).flex().items_center().rounded(px(12.)).bg(FIELD).text_size(px(16.)).text_color(TEXT).child(input)
}

impl Render for SignIn {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let code = div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .w(px(340.))
            .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(TEXT2).child("WITH YOUR PHONE"))
            .child(div().text_size(px(15.)).text_color(TEXT2).child("Open nuvio.tv/link where you are signed in, and enter:"))
            .child(match &self.link {
                Some(link) => div()
                    .text_size(px(44.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(TEXT)
                    .child(link.user_code.clone())
                    .into_any_element(),
                None => div()
                    .text_size(px(15.))
                    .text_color(TEXT3)
                    .child(self.link_note.clone().unwrap_or_else(|| "Getting a code…".into()))
                    .into_any_element(),
            })
            .when(self.link.is_none() && self.link_note.is_some(), |d| {
                d.child(ui::button("new-code", "New code", false).on_click(cx.listener(|this, _, _, cx| this.start_link(cx))))
            });
        let form = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .w(px(340.))
            .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(TEXT2).child("OR WITH YOUR EMAIL"))
            .child(field(self.email.clone()))
            .child(field(self.password.clone()))
            .when_some(self.error.clone(), |d, e| d.child(div().text_size(px(13.)).text_color(DANGER).child(e)))
            .child(
                ui::button("sign-in", if self.busy { "Signing in…" } else { "Sign in" }, true)
                    .on_click(cx.listener(|this, _, _, cx| this.sign_in(cx))),
            );
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(40.))
            .bg(BG)
            .child(div().text_size(px(34.)).font_weight(FontWeight::BOLD).text_color(TEXT).child("Sign in to Nuvio"))
            .child(div().flex().gap(px(56.)).child(code).child(div().w(px(1.)).h(px(220.)).bg(LINE)).child(form))
    }
}
