//! What the app knows: the account, the profile, its addons, and its library, progress and watched items.
//! Kept on disk per profile so the app opens with what it had, then brought up to date from Nuvio's backend:
//! a full pull on sign-in, deltas since a cursor after that (on start, on coming back to the app, every 15
//! minutes), as the official app does.

use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::Result;
use gpui::{App, AppContext as _, Context, Entity, EventEmitter, Task};
use serde::{Deserialize, Serialize};

use crate::{
    account::{self, Account, AddonRow, LibraryItem, Profile, Progress, Watched},
    addon::Addon,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Phase {
    SignedOut,
    Loading,
    Ready,
}

/// How the player plays, from the profile's Nuvio player settings: which audio first, the picture's fit, and
/// how subtitles look.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PlayerPrefs {
    /// Most wanted first, as Nuvio writes them ("es-419", "en").
    pub audio_languages: Vec<String>,
    pub resize: String,
    pub subtitle_size: i64,
    pub subtitle_bottom: i64,
    pub subtitle_outline: i64,
    pub subtitle_color: String,
}

impl Default for PlayerPrefs {
    fn default() -> Self {
        PlayerPrefs {
            audio_languages: Vec::new(),
            resize: "Fit".into(),
            subtitle_size: 18,
            subtitle_bottom: 20,
            subtitle_outline: 2,
            subtitle_color: "#FFFFFFFF".into(),
        }
    }
}

impl PlayerPrefs {
    fn from_settings(v: &serde_json::Value) -> PlayerPrefs {
        let text = |k: &str| v[k]["value"].as_str().map(str::to_string).filter(|s| !s.is_empty());
        let number = |k: &str| v[k]["value"].as_i64();
        let d = PlayerPrefs::default();
        PlayerPrefs {
            audio_languages: [text("preferred_audio_language"), text("secondary_preferred_audio_language")].into_iter().flatten().collect(),
            resize: text("resize_mode").unwrap_or(d.resize),
            subtitle_size: number("subtitle_font_size_sp").unwrap_or(d.subtitle_size),
            subtitle_bottom: number("subtitle_bottom_offset").unwrap_or(d.subtitle_bottom),
            subtitle_outline: if v["subtitle_outline_enabled"]["value"].as_bool() == Some(false) { 0 } else { number("subtitle_outline_width").unwrap_or(d.subtitle_outline) },
            subtitle_color: text("subtitle_text_color").unwrap_or(d.subtitle_color),
        }
    }
}

/// One addon's answer for a title's streams.
#[derive(Clone)]
pub struct StreamGroup {
    pub addon: String,
    pub streams: Vec<crate::addon::Stream>,
    pub error: Option<String>,
}

/// Backdrops and logos are asked for at these widths (pixels) wherever they are shown, so a fetch ahead is the one
/// the screen uses.
pub const BACKDROP_WIDTH: u32 = 1920;
pub const LOGO_WIDTH: u32 = 840;
const STREAMS_KEPT: Duration = Duration::from_secs(10 * 60);

pub enum StoreEvent {
    AddonsChanged,
    Changed,
}

/// The stream a movie or an episode was played from last, so Resume plays the same one. Kept by what the addon says
/// of it, since its link can change from one ask to the next.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PlayedStream {
    pub addon: String,
    #[serde(default)]
    pub binge_group: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub info_hash: Option<String>,
    #[serde(default)]
    pub filename: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub details: String,
    #[serde(default)]
    pub at: i64,
}

impl PlayedStream {
    pub fn of(stream: &crate::addon::Stream, addon: &str) -> Self {
        PlayedStream {
            addon: addon.to_string(),
            binge_group: stream.hints.binge_group.clone(),
            url: stream.url.clone(),
            info_hash: stream.info_hash.clone(),
            filename: stream.hints.filename.clone(),
            name: stream.name.clone(),
            details: stream.details(),
            at: account::now_ms(),
        }
    }

    /// Whether `stream`, from `addon`, is the one played.
    pub fn is(&self, stream: &crate::addon::Stream, addon: &str) -> bool {
        if addon != self.addon {
            return false;
        }
        if self.url.is_some() && stream.url == self.url {
            return true;
        }
        if let (Some(a), Some(b)) = (&self.info_hash, &stream.info_hash) {
            return a.eq_ignore_ascii_case(b) && self.filename == stream.hints.filename;
        }
        if let (Some(a), Some(b)) = (&self.filename, &stream.hints.filename) {
            return a == b;
        }
        self.name == stream.name && self.details == stream.details()
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Saved {
    addons: Vec<AddonRow>,
    library: Vec<LibraryItem>,
    progress: Vec<Progress>,
    watched: Vec<Watched>,
    library_cursor: Option<i64>,
    progress_cursor: Option<i64>,
    watched_cursor: Option<i64>,
    #[serde(default)]
    titles: HashMap<String, (String, Option<String>)>,
    #[serde(default)]
    player: PlayerPrefs,
    #[serde(default)]
    ratings: HashMap<String, String>,
    #[serde(default)]
    profiles: Vec<Profile>,
    #[serde(default)]
    episodes_watched: Vec<Watched>,
    #[serde(default)]
    played: HashMap<String, PlayedStream>,
}

pub struct Store {
    pub account: Arc<Account>,
    pub phase: Phase,
    pub profiles: Vec<Profile>,
    pub profile: i64,
    pub addon_rows: Vec<AddonRow>,
    pub addons: Vec<Addon>,
    pub library: HashMap<String, LibraryItem>,
    pub progress: HashMap<String, Progress>,
    pub watched: HashMap<String, Watched>,
    /// Episodes marked watched, by their progress key ("tt0903747_s2e6").
    pub episodes_watched: HashMap<String, Watched>,
    /// Names and artwork of what is in progress but not in the library, from the addons.
    pub titles: HashMap<String, (String, Option<String>)>,
    pub player: PlayerPrefs,
    /// The stream each movie and episode was played from last, by the id its streams are asked by (a series' own id: its
    /// latest episode's).
    pub played: HashMap<String, PlayedStream>,
    /// For tonight: the titles picked for the night (src/tonight.rs), and the night they are for.
    pub tonight: Vec<crate::tonight::Pick>,
    pub tonight_night: String,
    /// The pick let go last and where it was, for a few seconds, so it can come back (Undo, or Command-Z).
    pub removed: Option<(crate::tonight::Pick, usize)>,
    _forget_removed: Option<Task<()>>,
    /// IMDb ratings by id, from catalogs, the library and lookups; "" for a title that has none.
    ratings: HashMap<String, String>,
    /// IMDb's ratings file, searched on disk, and what was looked up in it (a screen asks every frame).
    imdb: Option<crate::imdb::Ratings>,
    imdb_seen: std::cell::RefCell<HashMap<String, Option<crate::imdb::Rating>>>,
    looking_up: bool,
    /// Asked to look up while a lookup ran: once it ends, it looks again for what is still missing.
    look_again: bool,
    /// Titles' details and streams, fetched ahead (a poster the pointer or the keyboard rests on) or when opened, so
    /// opening one shows what it has at once. Details are kept; streams for ten minutes.
    metas: HashMap<String, crate::addon::MetaDetail>,
    metas_asked: std::collections::HashSet<String>,
    pub streams: HashMap<String, (Instant, Vec<StreamGroup>)>,
    streams_asked: std::collections::HashSet<String>,
    cursors: (Option<i64>, Option<i64>, Option<i64>),
    pub syncing: bool,
    pub error: Option<String>,
    last_pull: Option<Instant>,
    _timer: Task<()>,
}

impl EventEmitter<StoreEvent> for Store {}

struct Pulled {
    profiles: Vec<Profile>,
    profile: i64,
    addon_rows: Option<Vec<AddonRow>>,
    addons: Option<Vec<Addon>>,
    library: Option<Vec<LibraryItem>>,
    library_deltas: Vec<account::Delta<LibraryItem>>,
    progress: Option<Vec<Progress>>,
    progress_deltas: Vec<account::Delta<Progress>>,
    watched: Option<Vec<Watched>>,
    watched_deltas: Vec<account::Delta<Watched>>,
    cursors: (Option<i64>, Option<i64>, Option<i64>),
    player: Option<PlayerPrefs>,
}

impl Store {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let account = Arc::new(Account::load());
        let signed_in = account.session().is_some();
        let profile = prefs_profile().unwrap_or(1);
        let timer = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(15 * 60)).await;
                if this
                    .update(cx, |store, cx| {
                        store.roll_tonight(cx);
                        store.pull(false, cx);
                    })
                    .is_err()
                {
                    return;
                }
            }
        });
        let mut store = Store {
            account,
            phase: if signed_in { Phase::Loading } else { Phase::SignedOut },
            profiles: Vec::new(),
            profile,
            addon_rows: Vec::new(),
            addons: Vec::new(),
            library: HashMap::new(),
            progress: HashMap::new(),
            watched: HashMap::new(),
            episodes_watched: HashMap::new(),
            titles: HashMap::new(),
            played: HashMap::new(),
            player: PlayerPrefs::default(),
            tonight_night: crate::tonight::night(),
            tonight: crate::tonight::load(profile, &crate::tonight::night()),
            removed: None,
            _forget_removed: None,
            ratings: HashMap::new(),
            imdb: crate::imdb::Ratings::open(),
            imdb_seen: std::cell::RefCell::new(HashMap::new()),
            looking_up: false,
            look_again: false,
            metas: HashMap::new(),
            metas_asked: std::collections::HashSet::new(),
            streams: HashMap::new(),
            streams_asked: std::collections::HashSet::new(),
            cursors: (None, None, None),
            syncing: false,
            error: None,
            last_pull: None,
            _timer: timer,
        };
        store.refresh_imdb(cx);
        if signed_in {
            store.load_saved();
            if !store.addon_rows.is_empty() {
                store.phase = Phase::Ready;
                store.fetch_manifests(cx);
            }
            store.pull(true, cx);
        }
        store
    }

    pub fn signed_in(&mut self, cx: &mut Context<Self>) {
        self.phase = Phase::Loading;
        self.cursors = (None, None, None);
        let account = self.account.clone();
        cx.background_spawn(async move { account.register_device() }).detach();
        self.pull(true, cx);
        cx.notify();
    }

    pub fn sign_out(&mut self, cx: &mut Context<Self>) {
        let account = self.account.clone();
        cx.background_spawn(async move { account.sign_out() }).detach();
        let _ = std::fs::remove_file(saved_path(self.profile));
        self.tonight.clear();
        self.save_tonight();
        self.phase = Phase::SignedOut;
        self.addons.clear();
        self.addon_rows.clear();
        self.library.clear();
        self.progress.clear();
        self.watched.clear();
        self.episodes_watched.clear();
        cx.emit(StoreEvent::AddonsChanged);
        cx.notify();
    }

    pub fn choose_profile(&mut self, profile: i64, cx: &mut Context<Self>) {
        if profile == self.profile {
            return;
        }
        self.profile = profile;
        let _ = std::fs::write(account::data_dir().join("profile"), profile.to_string());
        self.addons.clear();
        self.addon_rows.clear();
        self.library.clear();
        self.progress.clear();
        self.watched.clear();
        self.episodes_watched.clear();
        self.played.clear();
        self.cursors = (None, None, None);
        self.load_saved();
        self.tonight_night = crate::tonight::night();
        self.tonight = crate::tonight::load(profile, &self.tonight_night);
        self.fetch_manifests(cx);
        self.pull(true, cx);
        cx.emit(StoreEvent::AddonsChanged);
        cx.notify();
    }

    /// Coming back to the app: the deltas, at most every two minutes.
    pub fn activated(&mut self, cx: &mut Context<Self>) {
        self.roll_tonight(cx);
        if self.phase == Phase::Ready && self.last_pull.is_none_or(|t| t.elapsed() > Duration::from_secs(120)) {
            self.pull(false, cx);
        }
    }

    pub fn pull(&mut self, full: bool, cx: &mut Context<Self>) {
        if self.syncing || self.account.session().is_none() {
            return;
        }
        self.syncing = true;
        self.last_pull = Some(Instant::now());
        let account = self.account.clone();
        let profile = self.profile;
        let cursors = if full { (None, None, None) } else { self.cursors };
        let known_addons: Vec<String> = self.addon_rows.iter().map(|r| r.url.clone()).collect();
        let task = cx.background_spawn(async move { pull(&account, profile, cursors, &known_addons) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |store, cx| {
                store.syncing = false;
                match result {
                    Ok(pulled) => {
                        store.error = None;
                        store.apply(pulled, cx);
                    }
                    Err(error) => {
                        log::warn!("sync: {error:#}");
                        if store.account.session().is_none() {
                            store.phase = Phase::SignedOut;
                        } else if store.phase == Phase::Loading && !store.addon_rows.is_empty() {
                            store.phase = Phase::Ready;
                        }
                        store.error = Some(format!("{error:#}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn apply(&mut self, pulled: Pulled, cx: &mut Context<Self>) {
        self.profiles = pulled.profiles;
        self.profile = pulled.profile;
        if let Some(rows) = pulled.addon_rows {
            self.addon_rows = rows;
        }
        if let Some(addons) = pulled.addons {
            self.addons = addons;
            cx.emit(StoreEvent::AddonsChanged);
        }
        if let Some(items) = pulled.library {
            self.library = items.into_iter().map(|i| (i.content_id.clone(), i)).collect();
        }
        let library_ratings: Vec<(String, String)> = self
            .library
            .values()
            .filter_map(|i| i.imdb_rating.filter(|r| *r > 0.).map(|r| (i.content_id.clone(), format!("{r:.1}"))))
            .collect();
        self.ratings.extend(library_ratings);
        for d in pulled.library_deltas {
            if d.is_delete() {
                self.library.remove(&d.row.content_id);
            } else {
                self.library.insert(d.row.content_id.clone(), d.row);
            }
        }
        if let Some(entries) = pulled.progress {
            self.progress = entries.into_iter().map(|p| (p.key(), p)).collect();
        }
        for d in pulled.progress_deltas {
            if d.is_delete() {
                self.progress.remove(&d.row.key());
            } else {
                self.progress.insert(d.row.key(), d.row);
            }
        }
        if let Some(items) = pulled.watched {
            let (episodes, titles): (Vec<Watched>, Vec<Watched>) = items.into_iter().partition(|w| w.season.is_some());
            self.watched = titles.into_iter().map(|w| (w.content_id.clone(), w)).collect();
            self.episodes_watched = episodes.into_iter().filter_map(|w| Some((episode_key(&w.content_id, w.season?, w.episode?), w))).collect();
        }
        for d in pulled.watched_deltas {
            match (d.row.season, d.row.episode) {
                (Some(season), Some(episode)) => {
                    let key = episode_key(&d.row.content_id, season, episode);
                    if d.is_delete() {
                        self.episodes_watched.remove(&key);
                    } else {
                        self.episodes_watched.insert(key, d.row);
                    }
                }
                _ if d.is_delete() => {
                    self.watched.remove(&d.row.content_id);
                }
                _ => {
                    self.watched.insert(d.row.content_id.clone(), d.row);
                }
            }
        }
        self.cursors = pulled.cursors;
        if let Some(player) = pulled.player {
            self.player = player;
        }
        self.phase = Phase::Ready;
        self.prune_played();
        self.save();
        self.look_up_titles(cx);
        cx.emit(StoreEvent::Changed);
    }

    /// Continue Watching shows names and pictures; an entry whose movie is not in the library has neither, so
    /// they are asked of the addons that describe movies.
    pub fn look_up_titles(&mut self, cx: &mut Context<Self>) {
        if self.looking_up {
            self.look_again = true;
            return;
        }
        if self.addons.is_empty() {
            return;
        }
        let missing: Vec<(String, String)> = self
            .continue_watching()
            .into_iter()
            .filter(|p| !self.library.contains_key(&p.content_id) && !self.titles.contains_key(&p.content_id))
            .map(|p| (p.content_id, p.content_type))
            .collect();
        if missing.is_empty() {
            return;
        }
        self.looking_up = true;
        let addons = self.addons.clone();
        let task = cx.background_spawn(async move {
            std::thread::scope(|s| {
                let handles: Vec<_> = missing
                    .iter()
                    .map(|(id, kind)| {
                        let addons = &addons;
                        s.spawn(move || {
                            addons
                                .iter()
                                .filter(|a| a.serves("meta", kind, id))
                                .find_map(|a| a.meta(kind, id).ok().flatten())
                                .map(|m| (id.clone(), (m.name, m.background.or(m.poster)), m.imdb_rating))
                        })
                    })
                    .collect();
                handles.into_iter().filter_map(|h| h.join().ok().flatten()).collect::<Vec<_>>()
            })
        });
        cx.spawn(async move |this, cx| {
            let found = task.await;
            let _ = this.update(cx, |store, cx| {
                store.looking_up = false;
                for (id, title, rating) in found {
                    store.note_rating(&id, rating.as_deref());
                    store.titles.insert(id, title);
                }
                store.save();
                if std::mem::take(&mut store.look_again) {
                    store.look_up_titles(cx);
                }
                cx.emit(StoreEvent::Changed);
                cx.notify();
            });
        })
        .detach();
    }

    fn fetch_manifests(&mut self, cx: &mut Context<Self>) {
        let rows = self.addon_rows.clone();
        let task = cx.background_spawn(async move { manifests(&rows) });
        cx.spawn(async move |this, cx| {
            let addons = task.await;
            let _ = this.update(cx, |store, cx| {
                store.addons = addons;
                store.look_up_titles(cx);
                store.complete_tonight(cx);
                cx.emit(StoreEvent::AddonsChanged);
                cx.notify();
            });
        })
        .detach();
    }

    // ---- What the screens ask -------------------------------------------------------------------------

    pub fn is_watched(&self, id: &str) -> bool {
        self.watched.contains_key(id)
    }

    pub fn progress_of(&self, id: &str) -> Option<&Progress> {
        self.progress.get(id).filter(|p| p.fraction() < 0.9)
    }

    /// Movies started and not finished, and series whose latest episode is started and not finished, newest first.
    pub fn continue_watching(&self) -> Vec<Progress> {
        let mut list: Vec<Progress> = self
            .progress
            .values()
            .filter(|p| p.content_type == "movie" && p.position > 0 && p.fraction() < 0.9 && !self.watched.contains_key(&p.content_id))
            .cloned()
            .collect();
        let mut series: HashMap<&str, &Progress> = HashMap::new();
        for p in self.progress.values().filter(|p| p.content_type == "series" && p.season.is_some()) {
            if series.get(p.content_id.as_str()).is_none_or(|q| p.last_watched > q.last_watched) {
                series.insert(&p.content_id, p);
            }
        }
        list.extend(
            series
                .into_values()
                .filter(|p| p.position > 0 && p.fraction() < 0.9 && !self.is_episode_watched(&p.content_id, p.season.unwrap_or(0), p.episode.unwrap_or(0)))
                .cloned(),
        );
        list.sort_by(|a, b| b.last_watched.cmp(&a.last_watched));
        list.truncate(20);
        list
    }

    pub fn episode_progress(&self, id: &str, season: i64, episode: i64) -> Option<&Progress> {
        self.progress.get(&episode_key(id, season, episode))
    }

    /// Marked watched, or played to the end.
    pub fn is_episode_watched(&self, id: &str, season: i64, episode: i64) -> bool {
        let key = episode_key(id, season, episode);
        self.episodes_watched.contains_key(&key) || self.progress.get(&key).is_some_and(|p| p.fraction() >= 0.9)
    }

    /// The series' episode touched last (played or marked watched), and whether it was finished.
    pub fn last_episode(&self, id: &str) -> Option<(i64, i64, bool)> {
        let played = self
            .progress
            .values()
            .filter(|p| p.content_id == id && p.season.is_some())
            .map(|p| (p.last_watched, p.season.unwrap_or(0), p.episode.unwrap_or(0)));
        let marked = self
            .episodes_watched
            .values()
            .filter(|w| w.content_id == id)
            .map(|w| (w.watched_at.unwrap_or(0), w.season.unwrap_or(0), w.episode.unwrap_or(0)));
        let (_, season, episode) = played.chain(marked).max_by_key(|(at, s, e)| (*at, *s, *e))?;
        Some((season, episode, self.is_episode_watched(id, season, episode)))
    }

    pub fn toggle_episode_watched(&mut self, id: &str, season: i64, episode: i64, title: &str, cx: &mut Context<Self>) {
        let account = self.account.clone();
        let profile = self.profile;
        let key = episode_key(id, season, episode);
        if self.is_episode_watched(id, season, episode) {
            self.episodes_watched.remove(&key);
            // Played to the end counts as watched: unmarking it forgets that the end was reached.
            if let Some(p) = self.progress.get_mut(&key).filter(|p| p.fraction() >= 0.9) {
                p.position = 0;
            }
            let id = id.to_string();
            cx.background_spawn(async move { account.delete_watched_episode(profile, &id, season, episode) }).detach();
        } else {
            let item = Watched {
                content_id: id.to_string(),
                content_type: "series".into(),
                title: Some(title.to_string()),
                season: Some(season),
                episode: Some(episode),
                watched_at: Some(account::now_ms()),
            };
            self.episodes_watched.insert(key, item.clone());
            cx.background_spawn(async move { account.push_watched(profile, &item) }).detach();
        }
        self.save();
        cx.emit(StoreEvent::Changed);
        cx.notify();
    }

    /// A title's IMDb rating and votes, from IMDb's own file; failing that, the rating its catalog or the library
    /// gave (without votes).
    pub fn rating(&self, id: &str) -> Option<crate::imdb::Rating> {
        if let Some(imdb) = &self.imdb {
            let found = *self.imdb_seen.borrow_mut().entry(id.to_string()).or_insert_with(|| imdb.get(id));
            if found.is_some() {
                return found;
            }
        }
        self.ratings.get(id).and_then(|r| crate::imdb::Rating::from_text(r))
    }

    /// IMDb's ratings, fetched again when a day old, in the background.
    fn refresh_imdb(&mut self, cx: &mut Context<Self>) {
        if !crate::imdb::stale() {
            return;
        }
        let task = cx.background_spawn(async move { crate::imdb::refresh() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |store, cx| match result {
                Ok(_) => {
                    store.imdb = crate::imdb::Ratings::open();
                    store.imdb_seen.borrow_mut().clear();
                    cx.emit(StoreEvent::Changed);
                    cx.notify();
                }
                Err(error) => log::warn!("IMDb ratings: {error:#}"),
            });
        })
        .detach();
    }

    /// A rating a catalog or a meta came with, kept so every screen can show it.
    pub fn note_rating(&mut self, id: &str, rating: Option<&str>) {
        if let Some(r) = rating.map(str::trim).filter(|r| !r.is_empty() && *r != "0" && *r != "0.0") {
            self.ratings.insert(id.to_string(), r.to_string());
        }
    }

    pub fn meta(&self, id: &str) -> Option<&crate::addon::MetaDetail> {
        self.metas.get(id)
    }

    /// A title's details, and its backdrop and logo, fetched ahead of being opened.
    pub fn prefetch_meta(&mut self, id: &str, kind: &str, cx: &mut Context<Self>) {
        // No addons yet (the app just opened, or another profile's are loading): nothing to ask, and nothing to mark as
        // asked, so it is asked once they are here.
        if self.addons.is_empty() || self.metas.contains_key(id) || !self.metas_asked.insert(id.to_string()) {
            return;
        }
        let addons: Vec<Addon> = self.addons.iter().filter(|a| a.serves("meta", kind, id)).cloned().collect();
        let (id, kind) = (id.to_string(), kind.to_string());
        let key = id.clone();
        let task = cx.background_spawn(async move { addons.iter().find_map(|a| a.meta(&kind, &id).ok().flatten()) });
        cx.spawn(async move |this, cx| {
            let meta = task.await;
            let _ = this.update(cx, |store, cx| {
                if let Some(meta) = meta {
                    if let Some(url) = meta.background.as_deref() {
                        crate::images::get(url, BACKDROP_WIDTH, cx);
                    }
                    if let Some(url) = meta.logo.as_deref() {
                        crate::images::get(url, LOGO_WIDTH, cx);
                    }
                    store.note_rating(&meta.id.clone(), meta.imdb_rating.clone().as_deref());
                    store.fill_tonight(&meta);
                    store.metas.insert(meta.id.clone(), meta);
                    cx.emit(StoreEvent::Changed);
                } else {
                    // No addon answered: asked again the next time it is wanted.
                    store.metas_asked.remove(&key);
                }
            });
        })
        .detach();
    }

    /// Streams kept from a fetch less than ten minutes old.
    pub fn fresh_streams(&self, id: &str) -> Option<&Vec<StreamGroup>> {
        self.streams.get(id).filter(|(at, _)| at.elapsed() < STREAMS_KEPT).map(|(_, groups)| groups)
    }

    /// Every addon's streams for a title, fetched ahead of it being opened (once per ten minutes).
    pub fn prefetch_streams(&mut self, id: &str, kind: &str, cx: &mut Context<Self>) {
        // A series has no streams of its own: its episodes do, and one is chosen on its page.
        if kind == "series" || self.addons.is_empty() || self.fresh_streams(id).is_some() || !self.streams_asked.insert(id.to_string()) {
            return;
        }
        let addons: Vec<Addon> = self.addons.iter().filter(|a| a.serves("stream", kind, id)).cloned().collect();
        let (id, kind) = (id.to_string(), kind.to_string());
        let key = id.clone();
        let task = cx.background_spawn(async move {
            std::thread::scope(|s| {
                let handles: Vec<_> = addons
                    .iter()
                    .map(|addon| {
                        let (id, kind) = (id.clone(), kind.clone());
                        s.spawn(move || {
                            let result = addon.streams(&kind, &id);
                            StreamGroup {
                                addon: addon.manifest.name.clone(),
                                streams: result.as_ref().map(|s| s.iter().filter(|s| s.is_playable()).cloned().collect()).unwrap_or_default(),
                                error: result.err().map(|e| format!("{e:#}")),
                            }
                        })
                    })
                    .collect();
                handles.into_iter().filter_map(|h| h.join().ok()).collect::<Vec<_>>()
            })
        });
        cx.spawn(async move |this, cx| {
            let groups = task.await;
            let _ = this.update(cx, |store, cx| {
                store.streams_asked.remove(&key);
                // Nothing asked (no addon serves it): nothing to keep as an answer.
                if !groups.is_empty() {
                    store.streams.insert(key, (Instant::now(), groups));
                }
                cx.emit(StoreEvent::Changed);
            });
        })
        .detach();
    }

    pub fn prefetching_streams(&self, id: &str) -> bool {
        self.streams_asked.contains(id)
    }

    /// Streams fetched while a title was open, kept for going back to it.
    pub fn keep_streams(&mut self, id: &str, groups: Vec<StreamGroup>) {
        if groups.is_empty() {
            return;
        }
        self.streams.insert(id.to_string(), (Instant::now(), groups));
    }

    // ---- For tonight ----------------------------------------------------------------------------------------

    pub fn in_tonight(&self, id: &str) -> bool {
        self.tonight.iter().any(|p| p.id == id)
    }

    /// Picks a title for tonight, or lets it go if it was picked. Its genres, length and story come from its details,
    /// fetched now if they are not here yet.
    pub fn toggle_tonight(&mut self, preview: &crate::addon::MetaPreview, cx: &mut Context<Self>) {
        self.roll_tonight(cx);
        if let Some(at) = self.tonight.iter().position(|p| p.id == preview.id) {
            let pick = self.tonight.remove(at);
            self.keep_removed(pick, at, cx);
        } else {
            let mut pick = crate::tonight::Pick::new(preview);
            match self.metas.get(&pick.id) {
                Some(meta) => {
                    pick.fill(meta);
                }
                None => self.prefetch_meta(&pick.id, &pick.kind, cx),
            }
            self.note_rating(&pick.id, preview.imdb_rating.as_deref());
            self.tonight.push(pick);
        }
        self.save_tonight();
        cx.emit(StoreEvent::Changed);
        cx.notify();
    }

    /// A heart or a pass from the review (None takes it back).
    pub fn set_verdict(&mut self, id: &str, verdict: Option<crate::tonight::Verdict>, cx: &mut Context<Self>) {
        let mut changed = false;
        for pick in self.tonight.iter_mut().filter(|p| p.id == id && p.verdict != verdict) {
            pick.verdict = verdict;
            changed = true;
        }
        if changed {
            self.save_tonight();
            cx.emit(StoreEvent::Changed);
            cx.notify();
        }
    }

    pub fn remove_tonight(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(at) = self.tonight.iter().position(|p| p.id == id) else { return };
        let pick = self.tonight.remove(at);
        self.keep_removed(pick, at, cx);
        self.save_tonight();
        cx.emit(StoreEvent::Changed);
        cx.notify();
    }

    /// A pick let go is kept six seconds, for Undo.
    fn keep_removed(&mut self, pick: crate::tonight::Pick, at: usize, cx: &mut Context<Self>) {
        self.removed = Some((pick, at));
        self._forget_removed = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(6)).await;
            let _ = this.update(cx, |store, cx| {
                store.removed = None;
                cx.notify();
            });
        }));
    }

    /// The pick let go last comes back where it was.
    pub fn undo_remove(&mut self, cx: &mut Context<Self>) {
        let Some((pick, at)) = self.removed.take() else { return };
        self._forget_removed = None;
        if !self.in_tonight(&pick.id) {
            self.tonight.insert(at.min(self.tonight.len()), pick);
            self.save_tonight();
        }
        cx.emit(StoreEvent::Changed);
        cx.notify();
    }

    /// A new night (it is past 5 in the morning): last night's picks are let go.
    pub fn roll_tonight(&mut self, cx: &mut Context<Self>) {
        let night = crate::tonight::night();
        if night == self.tonight_night {
            return;
        }
        self.tonight_night = night;
        if !self.tonight.is_empty() {
            self.tonight.clear();
            self.save_tonight();
            cx.emit(StoreEvent::Changed);
            cx.notify();
        }
    }

    /// Asks for the picks' details where they are not here (they are not kept across starts): their genres and story,
    /// and for the review, their trailers and cast.
    pub fn complete_tonight(&mut self, cx: &mut Context<Self>) {
        if self.addons.is_empty() {
            return;
        }
        let missing: Vec<(String, String)> = self.tonight.iter().map(|p| (p.id.clone(), p.kind.clone())).collect();
        for (id, kind) in missing {
            match self.metas.get(&id).cloned() {
                Some(meta) => self.fill_tonight(&meta),
                None => self.prefetch_meta(&id, &kind, cx),
            }
        }
    }

    fn fill_tonight(&mut self, meta: &crate::addon::MetaDetail) {
        let mut changed = false;
        for pick in self.tonight.iter_mut().filter(|p| p.id == meta.id) {
            changed |= pick.fill(meta);
        }
        if changed {
            self.save_tonight();
        }
    }

    fn save_tonight(&self) {
        crate::tonight::save(self.profile, &self.tonight_night, &self.tonight);
    }

    /// Remembers the stream a movie or an episode is played from (under each of `ids`), for Resume.
    pub fn note_played(&mut self, ids: &[String], played: PlayedStream) {
        for id in ids {
            self.played.insert(id.clone(), played.clone());
        }
        self.save();
    }

    /// Lets go of the streams no longer needed for Resume: a movie's once it is watched or out of Continue Watching,
    /// an episode's once it is finished, a series' once it has no progress left. One played in the last ten minutes
    /// stays, as its progress may not be recorded yet.
    fn prune_played(&mut self) {
        let recent = account::now_ms() - 10 * 60 * 1000;
        let (progress, watched) = (&self.progress, &self.watched);
        self.played.retain(|key, played| {
            played.at > recent
                || progress.values().any(|p| {
                    let unfinished = p.position > 0 && p.fraction() < 0.9;
                    if p.content_type == "series" {
                        &p.content_id == key || (unfinished && p.video_id.as_deref() == Some(key.as_str()))
                    } else {
                        &p.content_id == key && unfinished && !watched.contains_key(key)
                    }
                })
        });
    }

    pub fn in_library(&self, id: &str) -> bool {
        self.library.contains_key(id)
    }

    // ---- What the player and the details screen change ----------------------------------------------

    /// Where playback is, kept here at once and sent to the account (the player calls this every so often,
    /// and on pause and stop).
    pub fn record_progress(&mut self, id: &str, kind: &str, episode: Option<&EpisodeRef>, position_ms: i64, duration_ms: i64, cx: &mut Context<Self>) {
        if position_ms < 1000 || duration_ms < 121_000 {
            return;
        }
        let finished = position_ms as f64 >= duration_ms as f64 * 0.9;
        // An episode is kept under Nuvio's own key for it ("tt0903747_s2e6"), with its video's id.
        let key = match episode {
            Some(e) => episode_key(id, e.season, e.episode),
            None => id.to_string(),
        };
        let entry = Progress {
            content_id: id.to_string(),
            content_type: kind.to_string(),
            video_id: Some(episode.map(|e| e.video_id.clone()).unwrap_or_else(|| id.to_string())),
            season: episode.map(|e| e.season),
            episode: episode.map(|e| e.episode),
            position: if finished { duration_ms } else { position_ms },
            duration: duration_ms,
            last_watched: account::now_ms(),
            progress_key: Some(key.clone()),
        };
        self.progress.insert(key.clone(), entry.clone());
        if finished {
            self.prune_played();
        }
        let account = self.account.clone();
        let profile = self.profile;
        let mut watched = None;
        let already = match episode {
            Some(_) => self.episodes_watched.contains_key(&key),
            None => self.watched.contains_key(id),
        };
        if finished && !already {
            let item = Watched {
                content_id: id.to_string(),
                content_type: kind.to_string(),
                title: self.library.get(id).and_then(|i| i.name.clone()),
                season: episode.map(|e| e.season),
                episode: episode.map(|e| e.episode),
                watched_at: Some(account::now_ms()),
            };
            match episode {
                Some(_) => self.episodes_watched.insert(key.clone(), item.clone()),
                None => self.watched.insert(id.to_string(), item.clone()),
            };
            watched = Some(item);
        }
        cx.background_spawn(async move {
            if let Err(e) = account.push_progress(profile, &entry) {
                log::warn!("progress: {e:#}");
            }
            if let Some(item) = watched
                && let Err(e) = account.push_watched(profile, &item)
            {
                log::warn!("watched: {e:#}");
            }
        })
        .detach();
        self.save();
        cx.emit(StoreEvent::Changed);
        cx.notify();
    }

    /// Takes a title out of Continue Watching here and on the account's other devices.
    pub fn remove_progress(&mut self, id: &str, cx: &mut Context<Self>) {
        let keys: Vec<String> = self.progress.iter().filter(|(_, p)| p.content_id == id).map(|(k, _)| k.clone()).collect();
        for key in &keys {
            self.progress.remove(key);
        }
        let account = self.account.clone();
        let profile = self.profile;
        cx.background_spawn(async move {
            for key in keys {
                if let Err(e) = account.delete_progress(profile, &key) {
                    log::warn!("removing progress: {e:#}");
                }
            }
        })
        .detach();
        self.prune_played();
        // An older title moves up into the row in its place, and needs its name and picture.
        self.look_up_titles(cx);
        self.save();
        cx.emit(StoreEvent::Changed);
        cx.notify();
    }

    pub fn toggle_watched(&mut self, id: &str, kind: &str, title: &str, cx: &mut Context<Self>) {
        let account = self.account.clone();
        let profile = self.profile;
        if self.watched.remove(id).is_some() {
            let id = id.to_string();
            cx.background_spawn(async move { account.delete_watched(profile, &id) }).detach();
        } else {
            let item = Watched {
                content_id: id.to_string(),
                content_type: kind.to_string(),
                title: Some(title.to_string()),
                season: None,
                episode: None,
                watched_at: Some(account::now_ms()),
            };
            self.watched.insert(id.to_string(), item.clone());
            cx.background_spawn(async move { account.push_watched(profile, &item) }).detach();
        }
        self.prune_played();
        // Watched leaves Continue Watching, and an older title moves up into its place.
        self.look_up_titles(cx);
        self.save();
        cx.emit(StoreEvent::Changed);
        cx.notify();
    }

    pub fn toggle_library(&mut self, item: LibraryItem, cx: &mut Context<Self>) {
        let account = self.account.clone();
        let profile = self.profile;
        if let Some(removed) = self.library.remove(&item.content_id) {
            // Continue Watching names and pictures it from the library: it keeps what the library had of it.
            if let Some(name) = removed.name.clone() {
                self.titles.insert(removed.content_id.clone(), (name, removed.background.clone().or_else(|| removed.poster.clone())));
            }
            self.look_up_titles(cx);
            cx.background_spawn(async move { account.delete_library(profile, &item.content_id, &item.content_type) }).detach();
        } else {
            self.library.insert(item.content_id.clone(), item.clone());
            cx.background_spawn(async move { account.push_library(profile, &[item]) }).detach();
        }
        self.save();
        cx.emit(StoreEvent::Changed);
        cx.notify();
    }

    // ---- Disk -------------------------------------------------------------------------------------------

    fn load_saved(&mut self) {
        let Some(saved) = std::fs::read(saved_path(self.profile)).ok().and_then(|b| serde_json::from_slice::<Saved>(&b).ok())
        else {
            return;
        };
        self.addon_rows = saved.addons;
        self.library = saved.library.into_iter().map(|i| (i.content_id.clone(), i)).collect();
        self.progress = saved.progress.into_iter().map(|p| (p.key(), p)).collect();
        self.watched = saved.watched.into_iter().map(|w| (w.content_id.clone(), w)).collect();
        self.cursors = (saved.library_cursor, saved.progress_cursor, saved.watched_cursor);
        self.titles = saved.titles;
        self.played = saved.played;
        self.player = saved.player;
        self.ratings = saved.ratings;
        self.profiles = saved.profiles;
        self.episodes_watched = saved
            .episodes_watched
            .into_iter()
            .filter_map(|w| Some((episode_key(&w.content_id, w.season?, w.episode?), w)))
            .collect();
    }

    fn save(&self) {
        let saved = Saved {
            addons: self.addon_rows.clone(),
            library: self.library.values().cloned().collect(),
            progress: self.progress.values().cloned().collect(),
            watched: self.watched.values().cloned().collect(),
            library_cursor: self.cursors.0,
            progress_cursor: self.cursors.1,
            watched_cursor: self.cursors.2,
            titles: self.titles.clone(),
            player: self.player.clone(),
            ratings: self.ratings.clone(),
            profiles: self.profiles.clone(),
            episodes_watched: self.episodes_watched.values().cloned().collect(),
            played: self.played.clone(),
        };
        let path = saved_path(self.profile);
        let temp = path.with_extension("tmp");
        if let Ok(bytes) = serde_json::to_vec(&saved)
            && std::fs::write(&temp, bytes).is_ok()
        {
            let _ = std::fs::rename(&temp, &path);
        }
    }
}

/// Nuvio's key for an episode's progress and watched mark.
pub fn episode_key(id: &str, season: i64, episode: i64) -> String {
    format!("{id}_s{season}e{episode}")
}

/// An episode being played: its place in the series and the video id addons know it by ("tt0903747:2:6").
#[derive(Clone, Debug, PartialEq)]
pub struct EpisodeRef {
    pub season: i64,
    pub episode: i64,
    pub video_id: String,
    pub title: Option<String>,
}

fn saved_path(profile: i64) -> std::path::PathBuf {
    account::data_dir().join(format!("profile-{profile}.json"))
}

fn prefs_profile() -> Option<i64> {
    std::fs::read_to_string(account::data_dir().join("profile")).ok()?.trim().parse().ok()
}

/// One pull, off the main thread. With no cursors it is the whole snapshot (each cursor read before its
/// snapshot, so nothing written in between is lost); with cursors, only what changed since.
fn pull(account: &Account, wanted: i64, cursors: (Option<i64>, Option<i64>, Option<i64>), known_addons: &[String]) -> Result<Pulled> {
    let profiles = account.profiles()?;
    let profile = if profiles.iter().any(|p| p.profile_index == wanted) {
        wanted
    } else {
        profiles.iter().map(|p| p.profile_index).min().unwrap_or(1)
    };
    let addon_profile = match profiles.iter().find(|p| p.profile_index == profile) {
        Some(p) if p.profile_index != 1 && p.uses_primary_addons => 1,
        _ => profile,
    };
    let rows = account.addons(addon_profile)?;
    let mut seen = std::collections::HashSet::new();
    let rows: Vec<AddonRow> = rows
        .into_iter()
        .map(|mut r| {
            r.url = with_manifest_suffix(&r.url);
            r
        })
        .filter(|r| seen.insert(r.url.clone()))
        .collect();
    let urls: Vec<String> = rows.iter().map(|r| r.url.clone()).collect();
    let addons = if urls != known_addons { Some(manifests(&rows)) } else { None };

    let mut pulled = Pulled {
        profiles,
        profile,
        addon_rows: Some(rows),
        addons,
        library: None,
        library_deltas: Vec::new(),
        progress: None,
        progress_deltas: Vec::new(),
        watched: None,
        watched_deltas: Vec::new(),
        cursors,
        player: None,
    };
    std::thread::scope(|s| -> Result<()> {
        let library = s.spawn(|| -> Result<_> {
            Ok(match cursors.0 {
                Some(c) => (None, account.library_since(profile, c)?, Some(c)),
                None => {
                    let c = account.library_cursor(profile)?;
                    (Some(account.library(profile)?), Vec::new(), Some(c))
                }
            })
        });
        let progress = s.spawn(|| -> Result<_> {
            Ok(match cursors.1 {
                Some(c) => (None, account.progress_since(profile, c)?, Some(c)),
                None => {
                    let c = account.progress_cursor(profile).ok();
                    (Some(account.progress(profile)?), Vec::new(), c)
                }
            })
        });
        let watched = s.spawn(|| -> Result<_> {
            Ok(match cursors.2 {
                Some(c) => (None, account.watched_since(profile, c)?, Some(c)),
                None => {
                    let c = account.watched_cursor(profile).ok();
                    (Some(account.watched(profile)?), Vec::new(), c)
                }
            })
        });
        let player = s.spawn(|| account.player_settings(profile).ok().filter(|v| !v.is_null()).map(|v| PlayerPrefs::from_settings(&v)));
        let (l, ld, lc) = library.join().map_err(|_| anyhow::anyhow!("library pull panicked"))??;
        let (p, pd, pc) = progress.join().map_err(|_| anyhow::anyhow!("progress pull panicked"))??;
        let (w, wd, wc) = watched.join().map_err(|_| anyhow::anyhow!("watched pull panicked"))??;
        let lc = ld.iter().map(|d| d.event_id).max().or(lc);
        let pc = pd.iter().map(|d| d.event_id).max().or(pc);
        let wc = wd.iter().map(|d| d.event_id).max().or(wc);
        pulled.library = l;
        pulled.library_deltas = ld;
        pulled.progress = p;
        pulled.progress_deltas = pd;
        pulled.watched = w;
        pulled.watched_deltas = wd;
        pulled.cursors = (lc, pc, wc);
        pulled.player = player.join().ok().flatten();
        Ok(())
    })?;
    Ok(pulled)
}

/// Every enabled addon's manifest, read at once, in the account's order. One that does not answer is left out.
fn manifests(rows: &[AddonRow]) -> Vec<Addon> {
    std::thread::scope(|s| {
        let handles: Vec<_> = rows.iter().filter(|r| r.enabled).map(|r| s.spawn(move || Addon::fetch(&r.url))).collect();
        handles
            .into_iter()
            .filter_map(|h| match h.join() {
                Ok(Ok(addon)) => Some(addon),
                Ok(Err(e)) => {
                    log::warn!("addon: {e:#}");
                    None
                }
                Err(_) => None,
            })
            .collect()
    })
}

fn with_manifest_suffix(url: &str) -> String {
    let (path, query) = match url.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (url, None),
    };
    let path = path.trim_end_matches('/');
    let path = if path.ends_with("/manifest.json") { path.to_string() } else { format!("{path}/manifest.json") };
    match query {
        Some(q) => format!("{path}?{q}"),
        None => path,
    }
}

pub fn store(cx: &mut App) -> Entity<Store> {
    cx.new(Store::new)
}
