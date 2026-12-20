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

pub enum StoreEvent {
    AddonsChanged,
    Changed,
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
    /// Names and artwork of what is in progress but not in the library, from the addons.
    pub titles: HashMap<String, (String, Option<String>)>,
    pub player: PlayerPrefs,
    looking_up: bool,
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
                if this.update(cx, |store, cx| store.pull(false, cx)).is_err() {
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
            titles: HashMap::new(),
            player: PlayerPrefs::default(),
            looking_up: false,
            cursors: (None, None, None),
            syncing: false,
            error: None,
            last_pull: None,
            _timer: timer,
        };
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
        self.phase = Phase::SignedOut;
        self.addons.clear();
        self.addon_rows.clear();
        self.library.clear();
        self.progress.clear();
        self.watched.clear();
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
        self.cursors = (None, None, None);
        self.load_saved();
        self.fetch_manifests(cx);
        self.pull(true, cx);
        cx.emit(StoreEvent::AddonsChanged);
        cx.notify();
    }

    /// Coming back to the app: the deltas, at most every two minutes.
    pub fn activated(&mut self, cx: &mut Context<Self>) {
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
            self.watched = items.into_iter().filter(|w| w.season.is_none()).map(|w| (w.content_id.clone(), w)).collect();
        }
        for d in pulled.watched_deltas {
            if d.row.season.is_some() {
                continue;
            }
            if d.is_delete() {
                self.watched.remove(&d.row.content_id);
            } else {
                self.watched.insert(d.row.content_id.clone(), d.row);
            }
        }
        self.cursors = pulled.cursors;
        if let Some(player) = pulled.player {
            self.player = player;
        }
        self.phase = Phase::Ready;
        self.save();
        self.look_up_titles(cx);
        cx.emit(StoreEvent::Changed);
    }

    /// Continue Watching shows names and pictures; an entry whose movie is not in the library has neither, so
    /// they are asked of the addons that describe movies.
    pub fn look_up_titles(&mut self, cx: &mut Context<Self>) {
        if self.looking_up || self.addons.is_empty() {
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
                                .map(|m| (id.clone(), (m.name, m.background.or(m.poster))))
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
                store.titles.extend(found);
                store.save();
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

    /// Movies started and not finished, newest first.
    pub fn continue_watching(&self) -> Vec<Progress> {
        let mut list: Vec<Progress> = self
            .progress
            .values()
            .filter(|p| p.content_type == "movie" && p.position > 0 && p.fraction() < 0.9 && !self.watched.contains_key(&p.content_id))
            .cloned()
            .collect();
        list.sort_by(|a, b| b.last_watched.cmp(&a.last_watched));
        list.truncate(20);
        list
    }

    pub fn in_library(&self, id: &str) -> bool {
        self.library.contains_key(id)
    }

    // ---- What the player and the details screen change ----------------------------------------------

    /// Where playback is, kept here at once and sent to the account (the player calls this every so often,
    /// and on pause and stop).
    pub fn record_progress(&mut self, id: &str, kind: &str, position_ms: i64, duration_ms: i64, cx: &mut Context<Self>) {
        if position_ms < 1000 || duration_ms < 121_000 {
            return;
        }
        let finished = position_ms as f64 >= duration_ms as f64 * 0.9;
        let entry = Progress {
            content_id: id.to_string(),
            content_type: kind.to_string(),
            video_id: Some(id.to_string()),
            season: None,
            episode: None,
            position: if finished { duration_ms } else { position_ms },
            duration: duration_ms,
            last_watched: account::now_ms(),
            progress_key: Some(id.to_string()),
        };
        self.progress.insert(id.to_string(), entry.clone());
        let account = self.account.clone();
        let profile = self.profile;
        let mut watched = None;
        if finished && !self.watched.contains_key(id) {
            let item = Watched {
                content_id: id.to_string(),
                content_type: kind.to_string(),
                title: self.library.get(id).and_then(|i| i.name.clone()),
                season: None,
                episode: None,
                watched_at: Some(account::now_ms()),
            };
            self.watched.insert(id.to_string(), item.clone());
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
        self.save();
        cx.emit(StoreEvent::Changed);
        cx.notify();
    }

    pub fn toggle_library(&mut self, item: LibraryItem, cx: &mut Context<Self>) {
        let account = self.account.clone();
        let profile = self.profile;
        if self.library.remove(&item.content_id).is_some() {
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
        self.player = saved.player;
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
