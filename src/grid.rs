//! Posters you can move through with the keyboard: the tile every grid draws, the ring that marks the chosen one, and
//! the scroll that keeps it in view by gliding there rather than jumping.

use std::time::{Duration, Instant};

use gpui::{
    Animation, AnimationExt as _, AnyElement, Div, ElementId, FontWeight, ImageSource, ListState, ObjectFit, Stateful, Window,
    div, img, prelude::*, px, relative,
};

use crate::{imdb::Rating, theme::*, ui};

/// A move asked of a grid by an arrow key.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Move {
    Left,
    Right,
    Up,
    Down,
}

impl Move {
    pub fn from_key(key: &str) -> Option<Move> {
        Some(match key {
            "left" => Move::Left,
            "right" => Move::Right,
            "up" => Move::Up,
            "down" => Move::Down,
            _ => return None,
        })
    }
}

/// Where a move lands in a grid of `count` items, `columns` wide: None when it leaves the grid (up from the top row,
/// down from the last).
pub fn step(index: usize, count: usize, columns: usize, movement: Move) -> Option<usize> {
    let columns = columns.max(1);
    match movement {
        Move::Left => index.checked_sub(1),
        Move::Right => (index + 1 < count).then_some(index + 1),
        Move::Up => index.checked_sub(columns),
        Move::Down => {
            if index + columns < count {
                Some(index + columns)
            } else if index / columns < (count.saturating_sub(1)) / columns {
                // The last row is short: land on its last item.
                Some(count - 1)
            } else {
                None
            }
        }
    }
}

/// Scrolling that eases toward where it was asked to go, a little each frame.
#[derive(Default)]
pub struct Glide {
    remaining: f32,
    last: Option<Instant>,
}

impl Glide {
    /// Scrolls so that the list's item `item` is in view with `margin` around it; gliding when the item is drawn
    /// now, at once when it is not (far away).
    pub fn reveal(&mut self, list: &ListState, item: usize, margin: f32) {
        let view = list.viewport_bounds();
        match list.bounds_for_item(item) {
            Some(bounds) if view.size.height > px(0.) => {
                let (top, bottom) = (f32::from(bounds.top()), f32::from(bounds.bottom()));
                let (view_top, view_bottom) = (f32::from(view.top()) + margin, f32::from(view.bottom()) - margin);
                let delta = if bottom > view_bottom {
                    (bottom - view_bottom).min(top - view_top)
                } else if top < view_top {
                    top - view_top
                } else {
                    0.
                };
                if delta.abs() > 0.5 {
                    self.remaining = delta;
                    self.last = None;
                }
            }
            _ => {
                self.remaining = 0.;
                list.scroll_to_reveal_item(item);
            }
        }
    }

    /// Back to the top of the list: gliding from nearby, at once from far down.
    pub fn to_top(&mut self, list: &ListState) {
        let view = list.viewport_bounds();
        match list.bounds_for_item(0) {
            Some(bounds) => {
                let delta = f32::from(bounds.top()) - f32::from(view.top());
                if delta.abs() > 0.5 {
                    self.remaining = delta;
                    self.last = None;
                }
            }
            None => {
                self.remaining = 0.;
                list.scroll_to(gpui::ListOffset { item_ix: 0, offset_in_item: px(0.) });
            }
        }
    }

    pub fn gliding(&self) -> bool {
        self.remaining.abs() > 0.5
    }

    /// One frame of the glide. Call while drawing; asks for the next frame itself.
    pub fn frame(&mut self, list: &ListState, window: &mut Window) {
        if !self.gliding() {
            return;
        }
        let now = Instant::now();
        let dt = self.last.map(|t| now.duration_since(t)).unwrap_or(Duration::from_millis(8)).as_secs_f32().min(0.05);
        self.last = Some(now);
        // Exponential ease: about 90% of the way in 130 ms, whatever the display's frame rate.
        let part = 1. - (-dt * 18.).exp();
        let step = if self.remaining.abs() < 1. { self.remaining } else { self.remaining * part };
        list.scroll_by(px(step));
        self.remaining -= step;
        if self.gliding() {
            window.request_animation_frame();
        }
    }
}

/// What a poster tile shows.
pub struct Tile {
    pub width: f32,
    pub image: Option<std::sync::Arc<gpui::RenderImage>>,
    pub title: String,
    pub subtitle: Option<String>,
    pub watched: bool,
    pub progress: Option<f32>,
    pub rating: Option<Rating>,
    pub chosen: bool,
    /// The moon in the corner that picks the title for tonight: shown while the pointer is on the poster, and for
    /// good once it is picked.
    pub tonight: Option<TonightMark>,
}

pub struct TonightMark {
    pub picked: bool,
    pub toggle: std::rc::Rc<dyn Fn(&mut Window, &mut gpui::App)>,
}

/// A poster with its title and year, the IMDb badge, the watched mark and the progress bar, and the ring when it is
/// the chosen one. The caller adds what a click and a hover do.
pub fn poster(id: impl Into<ElementId>, tile: Tile) -> Stateful<Div> {
    let height = tile.width * 1.5;
    div()
        .id(id)
        .group("poster")
        .relative()
        .w(px(tile.width))
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(6.))
        .cursor_pointer()
        .child(
            div()
                .relative()
                .w_full()
                .h(px(height))
                .rounded(px(14.))
                .overflow_hidden()
                .bg(PLACEHOLDER_TILE)
                .when(tile.chosen, |d| d.shadow(glow()))
                .when_some(tile.image, |d, image| {
                    d.child(img(ImageSource::Render(image)).size_full().rounded(px(14.)).object_fit(ObjectFit::Cover))
                })
                .when_some(tile.rating, |d, r| {
                    let lift = if tile.progress.is_some() { 20. } else { 10. };
                    d.child(div().absolute().bottom(px(lift)).left(px(10.)).child(ui::imdb_badge(&r, 1.)))
                })
                .when(tile.watched, |d| {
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
                .when_some(tile.progress, |d, fraction| {
                    d.child(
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
                })
                .when_some(tile.tonight, |d, mark| {
                    let picked = mark.picked;
                    d.child(
                        div()
                            .id("tonight-mark")
                            .absolute()
                            .top(px(10.))
                            .left(px(10.))
                            .size(px(30.))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(picked, |d| d.bg(ACCENT).hover(|s| s.opacity(0.85)))
                            .when(!picked, |d| {
                                d.bg(gpui::Rgba { r: 0., g: 0., b: 0., a: 0.66 })
                                    .opacity(0.)
                                    .group_hover("poster", |s| s.opacity(1.))
                                    .hover(|s| s.bg(gpui::Rgba { r: 0.2, g: 0.2, b: 0.22, a: 0.9 }))
                            })
                            .tooltip(ui::tooltip(if picked { "Picked for tonight · T to remove" } else { "Pick for tonight · T" }))
                            .on_mouse_down(gpui::MouseButton::Left, ui::stop)
                            .on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                (mark.toggle)(window, cx);
                            })
                            .child(ui::icon("moon", 15., if picked { ON_ACCENT } else { TEXT })),
                    )
                })
                .when(tile.chosen, |d| d.child(ring(14.))),
        )
        .child(
            div()
                .pt(px(4.))
                .text_size(px(16.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if tile.chosen { TEXT } else { gpui::Rgba { r: 0.92, g: 0.92, b: 0.94, a: 1. } })
                .truncate()
                .child(tile.title),
        )
        .child(div().text_size(px(14.)).text_color(TEXT2).child(tile.subtitle.unwrap_or_default()))
}

/// The chosen picture's edge: a thin light line on the picture's own edge (same corners, no gap), fading in as the
/// choice arrives. Put it last inside the picture.
pub fn ring(radius: f32) -> AnyElement {
    div()
        .absolute()
        .inset_0()
        .rounded(px(radius))
        .border_2()
        .border_color(gpui::Rgba { r: 1., g: 1., b: 1., a: 0.92 })
        .with_animation("ring", Animation::new(Duration::from_millis(160)).with_easing(gpui::ease_out_quint()), |ring, delta| {
            ring.opacity(delta)
        })
        .into_any_element()
}

/// The soft light around a chosen picture, so it lifts off the page.
pub fn glow() -> Vec<gpui::BoxShadow> {
    vec![gpui::BoxShadow {
        color: gpui::Hsla { h: 0., s: 0., l: 1., a: 0.16 },
        offset: gpui::point(px(0.), px(0.)),
        blur_radius: px(26.),
        spread_radius: px(0.),
        inset: false,
    }]
}

#[cfg(test)]
mod tests {
    use super::{Move, step};

    #[test]
    fn moves_in_a_grid() {
        // 10 items, 4 wide: rows 0-3, 4-7, 8-9.
        assert_eq!(step(0, 10, 4, Move::Left), None);
        assert_eq!(step(3, 10, 4, Move::Right), Some(4));
        assert_eq!(step(5, 10, 4, Move::Up), Some(1));
        assert_eq!(step(1, 10, 4, Move::Up), None);
        assert_eq!(step(2, 10, 4, Move::Down), Some(6));
        assert_eq!(step(7, 10, 4, Move::Down), Some(9));
        assert_eq!(step(9, 10, 4, Move::Down), None);
        assert_eq!(step(9, 10, 4, Move::Right), None);
    }
}
