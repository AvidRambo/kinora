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
            "icons/down.svg" => Some(include_bytes!("../assets/icons/down.svg")),
            "icons/check.svg" => Some(include_bytes!("../assets/icons/check.svg")),
            "icons/plus.svg" => Some(include_bytes!("../assets/icons/plus.svg")),
            "icons/close.svg" => Some(include_bytes!("../assets/icons/close.svg")),
            "icons/volume.svg" => Some(include_bytes!("../assets/icons/volume.svg")),
            "icons/mute.svg" => Some(include_bytes!("../assets/icons/mute.svg")),
            "icons/fullscreen.svg" => Some(include_bytes!("../assets/icons/fullscreen.svg")),
            "icons/subtitles.svg" => Some(include_bytes!("../assets/icons/subtitles.svg")),
            "icons/audio.svg" => Some(include_bytes!("../assets/icons/audio.svg")),
            "icons/rewind.svg" => Some(include_bytes!("../assets/icons/rewind.svg")),
            "icons/forward.svg" => Some(include_bytes!("../assets/icons/forward.svg")),
            "icons/logout.svg" => Some(include_bytes!("../assets/icons/logout.svg")),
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
        div()
            .absolute()
            .top(px(46.))
            .left_0()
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

pub fn stop(_: &gpui::MouseDownEvent, _: &mut Window, cx: &mut App) {
    cx.stop_propagation();
}

pub fn left_click() -> MouseButton {
    MouseButton::Left
}
