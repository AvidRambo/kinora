//! Small pieces every screen uses: icons, chips, buttons, the menu that hangs from a chip.

use std::borrow::Cow;

use gpui::{
    AnyElement, App, AssetSource, ClickEvent, Div, ElementId, Hsla, IntoElement, MouseButton, SharedString, Stateful,
    Window, deferred, div, prelude::*, px, svg,
};

use crate::theme::*;

/// The icons, built into the binary.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        let bytes: Option<&'static [u8]> = match path {
            "icons/search.svg" => Some(include_bytes!("../assets/icons/search.svg")),
            "icons/library.svg" => Some(include_bytes!("../assets/icons/library.svg")),
            "icons/settings.svg" => Some(include_bytes!("../assets/icons/settings.svg")),
            "icons/play.svg" => Some(include_bytes!("../assets/icons/play.svg")),
            "icons/pause.svg" => Some(include_bytes!("../assets/icons/pause.svg")),
            "icons/back.svg" => Some(include_bytes!("../assets/icons/back.svg")),
            "icons/next.svg" => Some(include_bytes!("../assets/icons/next.svg")),
            "icons/user.svg" => Some(include_bytes!("../assets/icons/user.svg")),
            "icons/lock.svg" => Some(include_bytes!("../assets/icons/lock.svg")),
            "icons/down.svg" => Some(include_bytes!("../assets/icons/down.svg")),
            "icons/check.svg" => Some(include_bytes!("../assets/icons/check.svg")),
            "icons/plus.svg" => Some(include_bytes!("../assets/icons/plus.svg")),
            "icons/close.svg" => Some(include_bytes!("../assets/icons/close.svg")),
            "icons/volume.svg" => Some(include_bytes!("../assets/icons/volume.svg")),
            "icons/mute.svg" => Some(include_bytes!("../assets/icons/mute.svg")),
            "icons/fullscreen.svg" => Some(include_bytes!("../assets/icons/fullscreen.svg")),
            "icons/subtitles.svg" => Some(include_bytes!("../assets/icons/subtitles.svg")),
            "kinora-icon.png" => Some(include_bytes!("../assets/mac/kinora-icon-64.png")),
            "icons/trailer.svg" => Some(include_bytes!("../assets/icons/trailer.svg")),
            "icons/watched.svg" => Some(include_bytes!("../assets/icons/watched.svg")),
            "icons/info.svg" => Some(include_bytes!("../assets/icons/info.svg")),
            "icons/trash.svg" => Some(include_bytes!("../assets/icons/trash.svg")),
            "icons/audio.svg" => Some(include_bytes!("../assets/icons/audio.svg")),
            "icons/rewind.svg" => Some(include_bytes!("../assets/icons/rewind.svg")),
            "icons/forward.svg" => Some(include_bytes!("../assets/icons/forward.svg")),
            "icons/logout.svg" => Some(include_bytes!("../assets/icons/logout.svg")),
            "icons/moon.svg" => Some(include_bytes!("../assets/icons/moon.svg")),
            "icons/heart.svg" => Some(include_bytes!("../assets/icons/heart.svg")),
            _ => None,
        };
        Ok(bytes.map(Cow::Borrowed))
    }

    fn list(&self, _path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}

pub fn icon(name: &'static str, size: f32, color: impl Into<Hsla>) -> gpui::Svg {
    svg().path(format!("icons/{name}.svg")).size(px(size)).flex_none().text_color(color.into())
}

/// A rounded chip with a label and a chevron, that opens a menu.
pub fn chip(id: impl Into<ElementId>, label: impl Into<SharedString>, open: bool) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(40.))
        .pl(px(16.))
        .pr(px(12.))
        .flex()
        .items_center()
        .gap(px(8.))
        .rounded(px(12.))
        .bg(if open { CHIP_HOVER } else { CHIP })
        .hover(|s| s.bg(CHIP_HOVER))
        .cursor_pointer()
        .text_size(px(15.))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(TEXT)
        .child(label.into())
        .child(icon("down", 16., TEXT2))
}

pub fn button(id: impl Into<ElementId>, label: impl Into<SharedString>, primary: bool) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(44.))
        .px(px(22.))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .rounded(px(12.))
        .cursor_pointer()
        .text_size(px(15.))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .when(primary, |b| b.bg(ACCENT).text_color(ON_ACCENT).hover(|s| s.opacity(0.88)))
        .when(!primary, |b| b.bg(CHIP).text_color(TEXT).hover(|s| s.bg(CHIP_HOVER)))
        .child(label.into())
}

pub fn round_button(id: impl Into<ElementId>, name: &'static str, size: f32) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(size))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .cursor_pointer()
        .hover(|s| s.bg(gpui::Rgba { r: 1., g: 1., b: 1., a: 0.12 }))
        .child(icon(name, size * 0.5, TEXT))
}

/// A list of choices that hangs under a chip, over everything, and closes on a click outside it. `pick` gets the
/// index of the choice; `close` is called for a click anywhere else.
pub fn menu(
    id: &'static str,
    choices: Vec<SharedString>,
    chosen: Option<usize>,
    pick: impl Fn(usize, &mut Window, &mut App) + 'static,
    close: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let pick = std::rc::Rc::new(pick);
    let rows = choices.into_iter().enumerate().map(|(i, label)| {
        let pick = pick.clone();
        div()
            .id((id, i))
            .h(px(44.))
            .px(px(18.))
            .flex()
            .items_center()
            .justify_between()
            .rounded(px(10.))
            .cursor_pointer()
            .hover(|s| s.bg(MENU_HOVER))
            .text_size(px(15.))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(TEXT)
            .child(label)
            .when(chosen == Some(i), |row| row.child(icon("check", 16., TEXT)))
            .on_click(move |_: &ClickEvent, window, cx| pick(i, window, cx))
    });
    deferred(
        // Anchored where the chip ends (just below it), and kept inside the window.
        gpui::anchored().snap_to_window_with_margin(px(12.)).child(
            div()
                .mt(px(6.))
                .child(
                div()
                    .id(id)
                    .occlude()
                    .w(px(300.))
                    .max_h(px(520.))
                    .overflow_y_scroll()
                    .p(px(6.))
                    .rounded(px(16.))
                    .bg(MENU)
                    .shadow_lg()
                    .on_mouse_down_out(move |_, window, cx| close(window, cx))
                    .children(rows),
                ),
        ),
    )
    .with_priority(2)
    .into_any_element()
}

/// The strip along the window's top, where the title bar would be: drag it to move the window, double-click it
/// to do what the system's setting says (zoom, by default). Put it over the content; it is 36 points tall.
pub fn title_bar(id: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .h(px(36.))
        .occlude()
        .on_mouse_down(MouseButton::Left, |event: &gpui::MouseDownEvent, window, cx| {
            cx.stop_propagation();
            if event.click_count == 2 {
                window.titlebar_double_click();
            } else {
                window.start_window_move();
            }
        })
}

/// Posters drawn by rating-poster services already carry their ratings; a badge on them would say it twice.
pub fn poster_has_ratings(url: &str) -> bool {
    ["top-posters.com", "ratingposterdb.com", "aioratings", "btttr.cc"].iter().any(|h| url.contains(h))
}

/// The IMDb rating as a small badge: the yellow mark, the score, and how many voted ("7.5 · 12k").
pub fn imdb_badge(rating: &crate::imdb::Rating, scale: f32) -> Div {
    let votes = (rating.votes > 0).then(|| rating.votes_short());
    div()
        .flex()
        .items_center()
        .gap(px(5. * scale))
        .pl(px(3. * scale))
        .pr(px(7. * scale))
        .py(px(3. * scale))
        .rounded(px(7. * scale))
        .bg(gpui::Rgba { r: 0., g: 0., b: 0., a: 0.72 })
        .child(
            div()
                .px(px(4. * scale))
                .py(px(1. * scale))
                .rounded(px(4. * scale))
                .bg(gpui::Rgba { r: 0.96, g: 0.77, b: 0.09, a: 1. })
                .text_size(px(10. * scale))
                .font_weight(gpui::FontWeight::BLACK)
                .text_color(gpui::black())
                .child("IMDb"),
        )
        .child(div().text_size(px(12.5 * scale)).font_weight(gpui::FontWeight::BOLD).text_color(TEXT).child(rating.score()))
        .when_some(votes, |d, v| d.child(div().text_size(px(11.5 * scale)).text_color(TEXT2).child(v)))
}

/// A key, drawn as a quiet keycap: how to get into or out of something.
pub fn key_hint(key: &'static str) -> Div {
    div()
        .flex_none()
        .h(px(22.))
        .px(px(7.))
        .flex()
        .items_center()
        .rounded(px(6.))
        .border_1()
        .border_color(gpui::Rgba { r: 1., g: 1., b: 1., a: 0.14 })
        .text_size(px(12.))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(TEXT3)
        .child(key)
}

/// A small label that appears over what the pointer rests on.
pub struct Tooltip(SharedString);

impl gpui::Render for Tooltip {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div()
            .mt(px(6.))
            .px(px(10.))
            .py(px(5.))
            .rounded(px(8.))
            .bg(MENU)
            .border_1()
            .border_color(gpui::Rgba { r: 1., g: 1., b: 1., a: 0.08 })
            .text_size(px(13.))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(TEXT)
            .child(self.0.clone())
    }
}

pub fn tooltip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView + 'static {
    let text: SharedString = text.into();
    move |_, cx| gpui::AppContext::new(cx, |_| Tooltip(text.clone())).into()
}

/// A square button with an icon, solid white when `on` (watched, in the library), with a tooltip naming it.
pub fn icon_button(id: impl Into<ElementId>, name: &'static str, on: bool, label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(44.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(12.))
        .cursor_pointer()
        .when(on, |b| b.bg(ACCENT).hover(|s| s.opacity(0.88)))
        .when(!on, |b| b.bg(CHIP).hover(|s| s.bg(CHIP_HOVER)))
        .child(icon(name, 20., if on { ON_ACCENT } else { TEXT }))
        .tooltip(tooltip(label))
}

/// A key binding written with "cmd": Command on the Mac, Control elsewhere.
pub fn key<A: gpui::Action>(keystrokes: &str, action: A, context: Option<&str>) -> gpui::KeyBinding {
    let keys = if cfg!(target_os = "macos") { keystrokes.to_string() } else { keystrokes.replace("cmd-", "ctrl-") };
    gpui::KeyBinding::new(Box::leak(keys.into_boxed_str()), action, context)
}

pub fn stop(_: &gpui::MouseDownEvent, _: &mut Window, cx: &mut App) {
    cx.stop_propagation();
}

pub fn left_click() -> MouseButton {
    MouseButton::Left
}
