//! Kinora: a small, fast Nuvio for the Mac, drawn with GPUI. The same account and addons as Nuvio (its
//! sync, its Stremio addons), for watching movies: search and discover, a movie's streams, and a player.

// The protocol structs keep every field the addons send, used or not yet.
#![allow(dead_code)]

mod account;
mod addon;
mod details;
mod discover;
mod imdb;
mod grid;
mod images;
mod library;
mod input;
mod mpv;
mod net;
mod picker;
mod player;
mod shell;
mod signin;
mod store;
mod theme;
mod ui;
mod ytdlp;

use gpui::{App, Bounds, KeyBinding, QuitMode, TitlebarOptions, WindowBounds, WindowOptions, actions, point, prelude::*, px, size};
use gpui_platform::application;

actions!(app, [Quit, FocusSearch, GoBack, GoForward, ToggleMenu]);

/// What goes wrong, to the terminal the app was started from.
struct Stderr;

impl log::Log for Stderr {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::Level::Warn || metadata.target().starts_with("kinora")
    }
    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) && record.level() <= log::Level::Info {
            eprintln!("[{}] {}: {}", record.level(), record.target(), record.args());
        }
    }
    fn flush(&self) {}
}

fn main() {
    let _ = log::set_logger(&Stderr).map(|_| log::set_max_level(log::LevelFilter::Info));
    application().with_assets(ui::Assets).with_quit_mode(QuitMode::LastWindowClosed).run(|cx: &mut App| {
        images::init(cx);
        cx.bind_keys(input::bindings());
        cx.bind_keys(player::bindings());
        cx.bind_keys([KeyBinding::new("cmd-q", Quit, None), KeyBinding::new("cmd-f", FocusSearch, None),
            KeyBinding::new("cmd-[", GoBack, None),
            KeyBinding::new("cmd-]", GoForward, None),
            KeyBinding::new("cmd-k", ToggleMenu, None),
        ]);
        cx.on_action(|_: &Quit, cx| cx.quit());

        let bounds = Bounds::centered(None, size(px(1360.), px(860.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Kinora".into()),
                    appears_transparent: true,
                    traffic_light_position: Some(point(px(18.), px(18.))),
                }),
                window_min_size: Some(size(px(760.), px(520.))),
                ..Default::default()
            },
            |window, cx| {
                let store = store::store(cx);
                cx.new(|cx| shell::Shell::new(store, window, cx))
            },
        )
        .detach();
        // Started for a look from a terminal, it opens behind what is in front.
        if std::env::var_os("NUVIO_BACKGROUND").is_none() {
            cx.activate(true);
        }
    });
}
