//! A picker for long lists (an addon's hundred catalogs, forty genres): a panel over the window with a field that
//! filters as you type, the choices grouped under their source, the current one checked. ↑ ↓ move, Enter picks, Escape
//! or a click outside closes.

use gpui::{
    AnimationExt as _, App, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, ScrollHandle,
    SharedString, Subscription, Window, anchored, deferred, div, point, prelude::*, px,
};

use crate::{
    input::{InputEvent, TextInput},
    theme::*,
    ui,
};

#[derive(Clone)]
pub struct PickerItem {
    pub label: SharedString,
    pub group: Option<SharedString>,
    pub chosen: bool,
}

pub enum PickerEvent {
    /// The index in the items the picker was given.
    Picked(usize),
    Dismissed,
}

pub struct Picker {
    title: SharedString,
    input: Entity<TextInput>,
    items: Vec<PickerItem>,
    filtered: Vec<usize>,
    highlight: usize,
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PickerEvent> for Picker {}

impl Focusable for Picker {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.read(cx).focus_handle(cx)
    }
}

impl Picker {
    pub fn new(title: impl Into<SharedString>, placeholder: &str, items: Vec<PickerItem>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let placeholder = placeholder.to_string();
        let input = cx.new(|cx| TextInput::new(placeholder, cx));
        let subscriptions = vec![cx.subscribe(&input, |this, _, event, cx| match event {
            InputEvent::Changed => this.refilter(cx),
            InputEvent::Submit => this.pick(this.highlight, cx),
            InputEvent::Dismiss => cx.emit(PickerEvent::Dismissed),
        })];
        let handle = input.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        let mut picker = Picker {
            title: title.into(),
            input,
            filtered: (0..items.len()).collect(),
            items,
            highlight: 0,
            scroll: ScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        picker.highlight = picker.filtered.iter().position(|i| picker.items[*i].chosen).unwrap_or(0);
        picker.reveal();
        picker
    }

    fn refilter(&mut self, cx: &mut Context<Self>) {
        let query = self.input.read(cx).text().trim().to_lowercase();
        self.filtered = (0..self.items.len())
            .filter(|i| {
                let item = &self.items[*i];
                query.is_empty()
                    || item.label.to_lowercase().contains(&query)
                    || item.group.as_ref().is_some_and(|g| g.to_lowercase().contains(&query))
            })
            .collect();
        self.highlight = 0;
        self.reveal();
        cx.notify();
    }

    fn pick(&mut self, position: usize, cx: &mut Context<Self>) {
        if let Some(index) = self.filtered.get(position) {
            cx.emit(PickerEvent::Picked(*index));
        }
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        if self.filtered.is_empty() {
            return;
        }
        let last = self.filtered.len() as isize - 1;
        self.highlight = (self.highlight as isize + by).clamp(0, last) as usize;
        self.reveal();
        cx.notify();
    }

    /// Keeps the highlighted choice in view: the list's children are its rows and the group headers between them.
    fn reveal(&self) {
        let child = self.child_index(self.highlight);
        self.scroll.scroll_to_item(child);
    }

    fn grouped(&self) -> bool {
        let mut groups = self.items.iter().filter_map(|i| i.group.as_ref());
        let first = groups.next();
        groups.any(|g| Some(g) != first)
    }

    fn child_index(&self, position: usize) -> usize {
        if !self.grouped() {
            return position;
        }
        let mut child = 0;
        let mut group: Option<&SharedString> = None;
        for (p, index) in self.filtered.iter().enumerate() {
            let g = self.items[*index].group.as_ref();
            if g != group {
                child += 1;
                group = g;
            }
            if p == position {
                return child;
            }
            child += 1;
        }
        child
    }
}

impl Render for Picker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = window.viewport_size();
        let grouped = self.grouped();
        let mut children: Vec<gpui::AnyElement> = Vec::new();
        let mut group: Option<SharedString> = None;
        for (position, index) in self.filtered.iter().enumerate() {
            let item = &self.items[*index];
            if grouped && item.group != group {
                group = item.group.clone();
                children.push(
                    div()
                        .px(px(14.))
                        .pt(px(12.))
                        .pb(px(4.))
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(TEXT3)
                        .child(group.clone().unwrap_or_default().to_uppercase())
                        .into_any_element(),
                );
            }
            let lit = position == self.highlight;
            children.push(
                div()
                    .id(("pick", position))
                    .h(px(40.))
                    .px(px(14.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .rounded(px(10.))
                    .cursor_pointer()
                    .when(lit, |d| d.bg(MENU_HOVER))
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(TEXT)
                    .on_mouse_move(cx.listener(move |this, _, _, cx| {
                        if this.highlight != position {
                            this.highlight = position;
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| this.pick(position, cx)))
                    .child(item.label.clone())
                    .when(item.chosen, |d| d.child(ui::icon("check", 16., TEXT)))
                    .into_any_element(),
            );
        }
        if children.is_empty() {
            children.push(div().px(px(14.)).py(px(14.)).text_size(px(14.)).text_color(TEXT3).child("Nothing matches.").into_any_element());
        }
        let panel_height = (f32::from(view.height) * 0.72).min(640.);
        deferred(
            anchored().position(point(px(0.), px(0.))).child(
                div()
                    .id("picker-scrim")
                    .w(view.width)
                    .h(view.height)
                    .occlude()
                    .bg(gpui::Rgba { r: 0., g: 0., b: 0., a: 0.55 })
                    .flex()
                    .justify_center()
                    .pt(px((f32::from(view.height) - panel_height) / 2.))
                    .on_mouse_down(gpui::MouseButton::Left, cx.listener(|_, _, _, cx| cx.emit(PickerEvent::Dismissed)))
                    .child(
                        div()
                            .id("picker")
                            .w(px(520.))
                            .h(px(panel_height))
                            .flex()
                            .flex_col()
                            .rounded(px(18.))
                            .bg(MENU)
                            .shadow_lg()
                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                                match event.keystroke.key.as_str() {
                                    "up" => this.step(-1, cx),
                                    "down" => this.step(1, cx),
                                    "pageup" => this.step(-8, cx),
                                    "pagedown" => this.step(8, cx),
                                    _ => return,
                                }
                                cx.stop_propagation();
                            }))
                            .child(
                                div()
                                    .px(px(18.))
                                    .pt(px(16.))
                                    .pb(px(12.))
                                    .flex()
                                    .flex_col()
                                    .gap(px(10.))
                                    .border_b_1()
                                    .border_color(gpui::Rgba { r: 1., g: 1., b: 1., a: 0.07 })
                                    .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(TEXT3).child(self.title.to_uppercase()))
                                    .child(
                                        div()
                                            .h(px(44.))
                                            .px(px(14.))
                                            .flex()
                                            .items_center()
                                            .gap(px(10.))
                                            .rounded(px(12.))
                                            .bg(FIELD)
                                            .text_size(px(16.))
                                            .text_color(TEXT)
                                            .child(ui::icon("search", 16., TEXT3))
                                            .child(self.input.clone())
                                            .child(ui::key_hint("esc")),
                                    ),
                            )
                            .child(
                                div()
                                    .id("picker-list")
                                    .flex_1()
                                    .min_h_0()
                                    .overflow_y_scroll()
                                    .track_scroll(&self.scroll)
                                    .p(px(6.))
                                    .children(children),
                            ),
                    )
                    .with_animation(
                        "picker-in",
                        gpui::Animation::new(std::time::Duration::from_millis(130)).with_easing(gpui::ease_out_quint()),
                        |d, delta| d.opacity(delta),
                    ),
            ),
        )
        .with_priority(3)
    }
}
