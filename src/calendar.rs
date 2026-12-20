//! The calendar: what is coming out of what is in the library, by month, with the chosen day's titles beside it.
//!
//! Series: Nuvio's own calendar, which its apps keep in the account (each followed series' episodes from two months
//! back to what is announced, and when to look again), so it shows at once, filled in by the phone and the TV. A
//! library series that has no row there yet, or whose row says it is time to look again, is asked of the addons, and
//! what they answered goes back to the account in the same shape, as the official apps do
//! (NuvioMedia/NuvioDesktop, features/calendar). Movies: the release date their meta gives, looked up once and
//! kept on disk, again weekly while it is still to come.

use std::collections::{BTreeMap, HashMap, HashSet};

use gpui::{
    AnimationExt as _, AnyElement, Context, Entity, EventEmitter, FontWeight, ImageSource, ObjectFit, Window, div, img, linear_color_stop,
    linear_gradient, prelude::*, px,
};
use serde::{Deserialize, Deserializer, Serialize};

use crate::{
    account::{self, Account, LibraryItem},
    addon::{Addon, MetaDetail, MetaPreview},
    grid, images,
    store::{Phase, Store, StoreEvent},
    theme::*,
    ui,
};

const HOUR_MS: i64 = 3_600_000;
const DAY_MS: i64 = 24 * HOUR_MS;
/// Episodes kept per series: up to two months back, and what is announced (Nuvio's CalendarPolicy).
const MAX_EPISODES: usize = 60;
const PAST_WINDOW_MS: i64 = 62 * DAY_MS;
const AFTER_AIR_MS: i64 = 3 * HOUR_MS;
const MAX_WAIT_MS: i64 = 7 * DAY_MS;
const AIRING_RECHECK_MS: i64 = 2 * DAY_MS;
const RECENT_AIR_MS: i64 = 14 * DAY_MS;
const IDLE_RECHECK_MS: i64 = 14 * DAY_MS;
const ENDED_RECHECK_MS: i64 = 30 * DAY_MS;
const STALE_MS: i64 = 60 * DAY_MS;
/// The account's rows are asked for again from a little before the newest one seen, so none written meanwhile is missed.
const PULL_OVERLAP_MS: i64 = 120_000;
/// Opening the calendar brings it up to date when it was last done longer ago than this.
const REFRESH_EVERY: std::time::Duration = std::time::Duration::from_secs(10 * 60);
/// Addons asked at once.
const FETCH_AT_ONCE: usize = 6;

const PAD: f32 = 44.;
const GAP: f32 = 6.;
const PANEL: f32 = 360.;
/// The year's months, four to a row.
const YEAR_COLUMNS: i64 = 4;
const YEAR_GAP: f32 = 14.;

// ---- Days -------------------------------------------------------------------------------------------------

/// A calendar day, counted from 1970-01-01.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct Day(i64);

impl Day {
    pub fn from_ymd(year: i64, month: i64, day: i64) -> Day {
        let y = if month <= 2 { year - 1 } else { year };
        let era = if y >= 0 { y } else { y - 399 } / 400;
        let yoe = y - era * 400;
        let doy = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        Day(era * 146_097 + doe - 719_468)
    }

    pub fn ymd(self) -> (i64, i64, i64) {
        let z = self.0 + 719_468;
        let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = doy - (153 * mp + 2) / 5 + 1;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        (yoe + era * 400 + i64::from(month <= 2), month, day)
    }

    /// "2026-12-25", checked (no February 30th).
    pub fn parse(text: &str) -> Option<Day> {
        let b = text.as_bytes();
        if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
            return None;
        }
        let year: i64 = text[0..4].parse().ok()?;
        let month: i64 = text[5..7].parse().ok()?;
        let day: i64 = text[8..10].parse().ok()?;
        if !(1..=12).contains(&month) || day < 1 || day > Month::new(year, month).days() {
            return None;
        }
        Some(Day::from_ymd(year, month, day))
    }

    pub fn plus(self, days: i64) -> Day {
        Day(self.0 + days)
    }

    /// 0 is Sunday.
    pub fn weekday(self) -> i64 {
        (self.0 + 4).rem_euclid(7)
    }

    fn utc_ms(self) -> i64 {
        self.0 * DAY_MS
    }
}

/// A month, counted from year 0.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct Month(i64);

impl Month {
    pub fn new(year: i64, month: i64) -> Month {
        Month(year * 12 + month - 1)
    }

    pub fn of(day: Day) -> Month {
        let (y, m, _) = day.ymd();
        Month::new(y, m)
    }

    pub fn year(self) -> i64 {
        self.0.div_euclid(12)
    }

    /// 1 to 12.
    pub fn number(self) -> i64 {
        self.0.rem_euclid(12) + 1
    }

    pub fn plus(self, months: i64) -> Month {
        Month(self.0 + months)
    }

    pub fn first_day(self) -> Day {
        Day::from_ymd(self.year(), self.number(), 1)
    }

    pub fn days(self) -> i64 {
        self.plus(1).first_day().0 - self.first_day().0
    }

    /// The 42 days a month's page shows (six weeks), starting on the week's first day.
    pub fn page(self, first_weekday: i64) -> Vec<Day> {
        let first = self.first_day();
        let start = first.plus(-(first.weekday() - first_weekday).rem_euclid(7));
        (0..42).map(|i| start.plus(i)).collect()
    }
}

/// When something comes out: its day here, the minute of that day when the source gave a time, and the moment (for
/// ordering, and for what has come out already).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct When {
    pub day: Day,
    pub minute: Option<i64>,
    pub ms: i64,
}

/// Reads a release as addons write it. A plain date is that date. A moment in time is shown on the day and at the
/// hour it is here, except midnight UTC, which is how the addons write a date with no time (a movie's release,
/// most episodes): that stays the date it names, which turning it into local time would move to the day before
/// anywhere west of Greenwich.
pub fn when(raw: &str, zone: &jiff::tz::TimeZone) -> Option<When> {
    let text = raw.trim();
    if let Some(day) = Day::parse(text) {
        return Some(When { day, minute: None, ms: day.utc_ms() });
    }
    if let Ok(moment) = text.parse::<jiff::Timestamp>() {
        let ms = moment.as_millisecond();
        if ms.rem_euclid(DAY_MS) == 0 {
            return Some(When { day: Day(ms.div_euclid(DAY_MS)), minute: None, ms });
        }
        let here = moment.to_zoned_datetime(zone.clone());
        let date = here.date();
        let day = Day::from_ymd(date.year().into(), date.month().into(), date.day().into());
        return Some(When { day, minute: Some(i64::from(here.hour()) * 60 + i64::from(here.minute())), ms });
    }
    if let Ok(local) = text.parse::<jiff::civil::DateTime>() {
        let date = local.date();
        let day = Day::from_ymd(date.year().into(), date.month().into(), date.day().into());
        let ms = local.to_zoned_datetime(zone.clone()).map(|z| z.timestamp().as_millisecond()).unwrap_or(day.utc_ms());
        return Some(When { day, minute: Some(i64::from(local.hour()) * 60 + i64::from(local.minute())), ms });
    }
    // A date somewhere in the text.
    (0..text.len().saturating_sub(9)).find_map(|i| text.get(i..i + 10).and_then(Day::parse)).map(|day| When {
        day,
        minute: None,
        ms: day.utc_ms(),
    })
}

/// A movie's release: the date it names. Meta addons write one moment for it ("2026-12-16T01:00:00.000Z"), whose hour
/// comes from wherever the date was taken and means nothing here; moved to local time it would land a day early.
pub fn release_day(raw: &str, zone: &jiff::tz::TimeZone) -> Option<When> {
    let found = when(raw, zone)?;
    let day = raw.trim().get(0..10).and_then(Day::parse).unwrap_or(found.day);
    Some(When { day, minute: None, ms: found.ms })
}

fn today(zone: &jiff::tz::TimeZone) -> Day {
    let date = jiff::Timestamp::now().to_zoned_datetime(zone.clone()).date();
    Day::from_ymd(date.year().into(), date.month().into(), date.day().into())
}

/// The first day of the week where the system's region puts it: 0 Sunday, 1 Monday.
fn first_weekday() -> i64 {
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn nl_first_weekday() -> std::ffi::c_int;
        }
        // SAFETY: no arguments; it asks Foundation for the current calendar.
        (i64::from(unsafe { nl_first_weekday() }) - 1).clamp(0, 6)
    }
    #[cfg(not(target_os = "macos"))]
    {
        0
    }
}

// ---- What is kept -----------------------------------------------------------------------------------------

/// One episode, in the account's shape.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Episode {
    pub video_id: String,
    pub season: i64,
    pub episode: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub released: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<String>,
}

/// A series' episodes around today, and when to look again: a row of the account's calendar.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Schedule {
    pub content_id: String,
    #[serde(default = "series", deserialize_with = "or_default")]
    pub content_type: String,
    #[serde(default, deserialize_with = "or_default")]
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poster: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logo: Option<String>,
    #[serde(default, deserialize_with = "or_default")]
    pub episodes: Vec<Episode>,
    pub fetched_at: i64,
    pub next_refresh_at: i64,
}

/// A row as the account sends it: the schedule, and when it was written there.
#[derive(Clone, Debug, Deserialize)]
pub struct RemoteSchedule {
    #[serde(flatten)]
    pub schedule: Schedule,
    #[serde(default)]
    pub updated_at: Option<String>,
}

fn series() -> String {
    "series".into()
}

/// A null where a value was expected reads as the default.
fn or_default<'de, D: Deserializer<'de>, T: Default + Deserialize<'de>>(d: D) -> Result<T, D::Error> {
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

/// A movie's release date, as its meta gave it.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct MovieDate {
    released: Option<String>,
    fetched_at: i64,
    next_refresh_at: i64,
}

/// A lookup that failed, and when to try again (half an hour, doubling, at most a day).
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
struct Retry {
    failures: u32,
    at: i64,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Data {
    #[serde(default)]
    series: HashMap<String, Schedule>,
    #[serde(default)]
    movies: HashMap<String, MovieDate>,
    /// The newest row seen in the account's calendar (Unix ms).
    #[serde(default)]
    cursor: Option<i64>,
    #[serde(default)]
    retries: HashMap<String, Retry>,
}

#[derive(Clone)]
struct Target {
    id: String,
    kind: String,
    name: String,
}

impl Data {
    fn path(profile: i64) -> std::path::PathBuf {
        account::data_dir().join(format!("calendar-{profile}.json"))
    }

    fn load(profile: i64) -> Data {
        std::fs::read(Data::path(profile)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    fn save(&self, profile: i64) {
        let path = Data::path(profile);
        let temp = path.with_extension("tmp");
        if let Ok(bytes) = serde_json::to_vec(self)
            && std::fs::write(&temp, bytes).is_ok()
        {
            let _ = std::fs::rename(&temp, &path);
        }
    }

    /// The account's rows: each replaces ours when it was fetched later.
    fn merge(&mut self, rows: Vec<RemoteSchedule>) {
        for row in rows {
            if let Some(at) = row.updated_at.as_deref().and_then(|t| t.parse::<jiff::Timestamp>().ok()) {
                self.cursor = Some(self.cursor.unwrap_or(0).max(at.as_millisecond()));
            }
            let newer = self.series.get(&row.schedule.content_id).is_none_or(|ours| row.schedule.fetched_at > ours.fetched_at);
            if newer {
                self.retries.remove(&row.schedule.content_id);
                self.series.insert(row.schedule.content_id.clone(), row.schedule);
            }
        }
    }

    fn is_due(&self, target: &Target, now: i64) -> bool {
        if self.retries.get(&target.id).is_some_and(|r| r.at > now) {
            return false;
        }
        let next = if target.kind == "series" {
            self.series.get(&target.id).map(|s| s.next_refresh_at)
        } else {
            self.movies.get(&target.id).map(|m| m.next_refresh_at)
        };
        next.is_none_or(|at| at <= now)
    }

    fn failed(&mut self, id: &str, now: i64) {
        let failures = self.retries.get(id).map_or(0, |r| r.failures) + 1;
        let wait = (30 * 60_000_i64 << (failures - 1).min(6)).min(DAY_MS);
        self.retries.insert(id.to_string(), Retry { failures, at: now + wait });
    }

    /// What a meta says, kept. A series' row is returned, for the account.
    fn found(&mut self, target: &Target, meta: &MetaDetail, now: i64, zone: &jiff::tz::TimeZone) -> Option<Schedule> {
        self.retries.remove(&target.id);
        if target.kind != "series" {
            let released = meta.released.clone().filter(|r| release_day(r, zone).is_some());
            let at = released.as_deref().and_then(|r| release_day(r, zone)).map(|w| w.ms);
            let next = match at {
                Some(at) if at > now => (at + AFTER_AIR_MS).min(now + MAX_WAIT_MS),
                Some(_) => now + STALE_MS,
                None => now + IDLE_RECHECK_MS,
            };
            self.movies.insert(target.id.clone(), MovieDate { released, fetched_at: now, next_refresh_at: next });
            return None;
        }
        let all: Vec<Episode> = meta
            .videos
            .iter()
            .filter(|v| v.season > 0 && v.episode > 0)
            .filter_map(|v| {
                Some(Episode {
                    video_id: v.id.clone(),
                    season: v.season,
                    episode: v.episode,
                    title: v.title.clone(),
                    released: v.released.clone()?,
                    thumbnail: v.thumbnail.clone(),
                })
            })
            .collect();
        let had_dates = all.iter().any(|e| when(&e.released, zone).is_some());
        let episodes = trim(all, now, zone);
        let next_refresh_at = next_refresh(&episodes, now, episodes.is_empty() && had_dates, zone);
        let clean = |v: &Option<String>| v.clone().filter(|s| !s.trim().is_empty());
        let schedule = Schedule {
            content_id: target.id.clone(),
            content_type: target.kind.clone(),
            name: Some(meta.name.clone()).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| target.name.clone()),
            poster: clean(&meta.poster),
            background: clean(&meta.background),
            logo: clean(&meta.logo),
            episodes,
            fetched_at: now,
            next_refresh_at,
        };
        self.series.insert(target.id.clone(), schedule.clone());
        Some(schedule)
    }

    /// Rows of titles no longer in the library go once they are old; retries go with their titles.
    fn prune(&mut self, targets: &[Target], now: i64) {
        let ids: HashSet<&str> = targets.iter().map(|t| t.id.as_str()).collect();
        self.series.retain(|id, s| ids.contains(id.as_str()) || s.fetched_at >= now - STALE_MS);
        self.movies.retain(|id, _| ids.contains(id.as_str()));
        self.retries.retain(|id, _| ids.contains(id.as_str()));
    }
}

/// A series' episodes kept: from two months back, oldest first, one per episode, at most 60 with at least half of
/// them still to come when there are that many (Nuvio's trimCalendarEpisodes).
fn trim(episodes: Vec<Episode>, now: i64, zone: &jiff::tz::TimeZone) -> Vec<Episode> {
    let cutoff = now - PAST_WINDOW_MS;
    let mut dated: Vec<(i64, Episode)> =
        episodes.into_iter().filter_map(|e| when(&e.released, zone).map(|w| (w.ms, e))).filter(|(at, _)| *at >= cutoff).collect();
    dated.sort_by_key(|(at, _)| *at);
    let mut seen = HashSet::new();
    dated.retain(|(_, e)| seen.insert((e.season, e.episode)));
    let split = dated.iter().position(|(at, _)| *at > now).unwrap_or(dated.len());
    let upcoming = (dated.len() - split).min((MAX_EPISODES / 2).max(MAX_EPISODES.saturating_sub(split)));
    let aired = split.min(MAX_EPISODES - upcoming);
    dated.drain(split - aired..split + upcoming).map(|(_, e)| e).collect()
}

/// When to look at a series again: after its next episode airs (within a week), every two days while it is airing,
/// weekly after a recent season, monthly once it has ended (Nuvio's nextCalendarRefreshAt).
fn next_refresh(episodes: &[Episode], now: i64, has_older: bool, zone: &jiff::tz::TimeZone) -> i64 {
    let times: Vec<i64> = episodes.iter().filter_map(|e| when(&e.released, zone)).map(|w| w.ms).collect();
    let upcoming = times.iter().copied().filter(|at| *at > now).min();
    let latest = times.iter().copied().filter(|at| *at <= now).max();
    match (upcoming, latest) {
        (Some(next), _) => (next + AFTER_AIR_MS).min(now + MAX_WAIT_MS),
        (None, Some(last)) if last >= now - RECENT_AIR_MS => now + AIRING_RECHECK_MS,
        (None, Some(_)) => now + MAX_WAIT_MS,
        (None, None) if has_older => now + ENDED_RECHECK_MS,
        (None, None) => now + IDLE_RECHECK_MS,
    }
}

/// The series and the movies of the library that the calendar follows. Movies only from last year on, or with no
/// year: an older one has come out.
fn targets(library: &HashMap<String, LibraryItem>, this_year: i64) -> Vec<Target> {
    library
        .values()
        .filter(|i| match i.content_type.as_str() {
            "series" => true,
            "movie" => year_of(i).is_none_or(|y| y >= this_year - 1),
            _ => false,
        })
        .map(|i| Target { id: i.content_id.clone(), kind: i.content_type.clone(), name: i.name.clone().unwrap_or_default() })
        .collect()
}

fn year_of(item: &LibraryItem) -> Option<i64> {
    let text = item.release_info.as_deref()?;
    text.get(0..4).and_then(|y| y.parse().ok())
}

/// One refresh, off the main thread: the account's rows, then the addons for what is due, then what they said back
/// to the account. Returns the data to keep.
fn run(account: &Account, profile: i64, mut data: Data, targets: Vec<Target>, addons: Vec<Addon>, known: HashMap<String, MetaDetail>) -> Data {
    let zone = jiff::tz::TimeZone::system();
    let signed_in = account.session().is_some();
    if signed_in {
        let since = data.cursor.and_then(|c| jiff::Timestamp::from_millisecond(c - PULL_OVERLAP_MS).ok()).map(|t| t.to_string());
        match account.calendar_series(profile, since.as_deref()) {
            Ok(rows) => data.merge(rows),
            Err(error) => log::warn!("calendar pull: {error:#}"),
        }
    }
    let now = account::now_ms();
    let due: Vec<Target> = targets.iter().filter(|t| data.is_due(t, now)).cloned().collect();
    let mut fetched = Vec::new();
    for batch in due.chunks(FETCH_AT_ONCE) {
        let metas: Vec<Option<MetaDetail>> = std::thread::scope(|s| {
            let handles: Vec<_> = batch
                .iter()
                .map(|t| {
                    let (addons, known) = (&addons, &known);
                    s.spawn(move || {
                        known.get(&t.id).cloned().or_else(|| {
                            addons.iter().filter(|a| a.serves("meta", &t.kind, &t.id)).find_map(|a| a.meta(&t.kind, &t.id).ok().flatten())
                        })
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().ok().flatten()).collect()
        });
        let now = account::now_ms();
        for (target, meta) in batch.iter().zip(metas) {
            match meta {
                Some(meta) => fetched.extend(data.found(target, &meta, now, &zone)),
                None => data.failed(&target.id, now),
            }
        }
    }
    if signed_in && !fetched.is_empty() {
        if let Err(error) = account.push_calendar_series(profile, &fetched) {
            log::warn!("calendar push: {error:#}");
        }
    }
    data.prune(&targets, account::now_ms());
    data.save(profile);
    data
}

// ---- The screen ---------------------------------------------------------------------------------------------

pub enum CalendarEvent {
    Open(MetaPreview),
    /// A right click: the title's actions.
    Actions(MetaPreview),
}

/// One title on one day.
#[derive(Clone)]
struct Entry {
    preview: MetaPreview,
    /// Season, episode and its title, for a series.
    episode: Option<(i64, i64, Option<String>)>,
    thumbnail: Option<String>,
    minute: Option<i64>,
    ms: i64,
}

/// The month with the chosen day's titles, or the whole year at a glance.
#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Month,
    Year,
}

impl View {
    fn path() -> std::path::PathBuf {
        account::data_dir().join("calendar-view")
    }

    fn load() -> View {
        if std::fs::read_to_string(View::path()).is_ok_and(|v| v.trim() == "year") { View::Year } else { View::Month }
    }

    fn save(self) {
        let _ = std::fs::write(View::path(), if self == View::Year { "year" } else { "month" });
    }
}

pub struct Calendar {
    store: Entity<Store>,
    profile: i64,
    data: Data,
    days: BTreeMap<Day, Vec<Entry>>,
    today: Day,
    first_weekday: i64,
    month: Month,
    selected: Day,
    view: View,
    refreshing: bool,
    last_refresh: Option<std::time::Instant>,
    /// Whether the calendar has been opened: until then nothing is fetched for it.
    opened: bool,
    _subscription: gpui::Subscription,
}

impl EventEmitter<CalendarEvent> for Calendar {}

impl Calendar {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.subscribe(&store, |this, store, _: &StoreEvent, cx| {
            let (phase, profile) = (store.read(cx).phase, store.read(cx).profile);
            if phase == Phase::SignedOut {
                if this.profile != 0 || !this.data.series.is_empty() || !this.data.movies.is_empty() {
                    let _ = std::fs::remove_file(Data::path(this.profile));
                    this.data = Data::default();
                    this.last_refresh = None;
                    this.rebuild(cx);
                }
                return;
            }
            if profile != this.profile {
                this.profile = profile;
                this.data = Data::load(profile);
                this.last_refresh = None;
            }
            this.rebuild(cx);
            // Something new in the library (or the addons just arrived): look it up, if the calendar is in use.
            if this.opened && this.has_unknown(cx) {
                this.refresh(cx);
            }
        });
        let profile = store.read(cx).profile;
        let zone = jiff::tz::TimeZone::system();
        let today = today(&zone);
        let mut this = Calendar {
            store,
            profile,
            data: Data::load(profile),
            days: BTreeMap::new(),
            today,
            first_weekday: first_weekday(),
            month: Month::of(today),
            selected: today,
            view: View::load(),
            refreshing: false,
            last_refresh: None,
            opened: false,
            _subscription: subscription,
        };
        this.rebuild(cx);
        this
    }

    /// The calendar came on screen: brought up to date when it has not been lately.
    pub fn shown(&mut self, cx: &mut Context<Self>) {
        self.opened = true;
        let today = today(&jiff::tz::TimeZone::system());
        if today != self.today {
            if self.selected == self.today {
                self.select(today, cx);
            }
            self.rebuild(cx);
        }
        if self.last_refresh.is_none_or(|t| t.elapsed() > REFRESH_EVERY) {
            self.refresh(cx);
        }
    }

    fn has_unknown(&self, cx: &gpui::App) -> bool {
        let store = self.store.read(cx);
        let now = account::now_ms();
        targets(&store.library, Month::of(self.today).year()).iter().any(|t| {
            let known = if t.kind == "series" { self.data.series.contains_key(&t.id) } else { self.data.movies.contains_key(&t.id) };
            !known && self.data.is_due(t, now)
        })
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        if self.refreshing || store.phase != Phase::Ready || store.addons.is_empty() {
            return;
        }
        let profile = store.profile;
        let targets = targets(&store.library, Month::of(self.today).year());
        let known: HashMap<String, MetaDetail> = targets
            .iter()
            .filter_map(|t| store.meta(&t.id).filter(|m| if t.kind == "series" { !m.videos.is_empty() } else { m.released.is_some() }))
            .map(|m| (m.id.clone(), m.clone()))
            .collect();
        let (account, addons, data) = (store.account.clone(), store.addons.clone(), self.data.clone());
        self.refreshing = true;
        self.last_refresh = Some(std::time::Instant::now());
        let task = cx.background_spawn(async move { run(&account, profile, data, targets, addons, known) });
        cx.spawn(async move |this, cx| {
            let data = task.await;
            let _ = this.update(cx, |this, cx| {
                this.refreshing = false;
                if this.profile == profile && this.store.read(cx).phase != Phase::SignedOut {
                    this.data = data;
                }
                this.rebuild(cx);
            });
        })
        .detach();
        cx.notify();
    }

    /// Puts each library title's releases on their days.
    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let zone = jiff::tz::TimeZone::system();
        self.today = today(&zone);
        // From the start of last year: as far back as movies are looked up (series keep two months).
        let from = Day::from_ymd(Month::of(self.today).year() - 1, 1, 1);
        let to = self.today.plus(400);
        let store = self.store.read(cx);
        let mut days: BTreeMap<Day, Vec<Entry>> = BTreeMap::new();
        let mut seen = HashSet::new();
        for item in store.library.values() {
            let preview = MetaPreview {
                id: item.content_id.clone(),
                kind: item.content_type.clone(),
                name: item.name.clone().unwrap_or_default(),
                poster: item.poster.clone(),
                background: item.background.clone(),
                release_info: item.release_info.clone(),
                year: None,
                imdb_rating: None,
            };
            let mut put = |when: When, entry: Entry| {
                if when.day >= from && when.day <= to {
                    days.entry(when.day).or_default().push(entry);
                }
            };
            match item.content_type.as_str() {
                "series" => {
                    let Some(schedule) = self.data.series.get(&item.content_id) else { continue };
                    let mut preview = preview;
                    if preview.name.is_empty() {
                        preview.name = schedule.name.clone();
                    }
                    preview.poster = preview.poster.or(schedule.poster.clone());
                    preview.background = preview.background.or(schedule.background.clone());
                    for episode in &schedule.episodes {
                        let Some(at) = when(&episode.released, &zone) else { continue };
                        if !seen.insert((preview.name.to_lowercase(), episode.season, episode.episode, at.day)) {
                            continue;
                        }
                        let entry = Entry {
                            preview: preview.clone(),
                            episode: Some((episode.season, episode.episode, episode.title.clone())),
                            thumbnail: episode.thumbnail.clone(),
                            minute: at.minute,
                            ms: at.ms,
                        };
                        put(at, entry);
                    }
                }
                "movie" => {
                    let Some(at) = self.data.movies.get(&item.content_id).and_then(|m| m.released.as_deref()).and_then(|r| release_day(r, &zone)) else {
                        continue;
                    };
                    put(at, Entry { preview, episode: None, thumbnail: None, minute: at.minute, ms: at.ms });
                }
                _ => {}
            }
        }
        for entries in days.values_mut() {
            entries.sort_by(|a, b| {
                a.ms.cmp(&b.ms)
                    .then_with(|| a.preview.name.to_lowercase().cmp(&b.preview.name.to_lowercase()))
                    .then_with(|| a.episode.as_ref().map(|e| (e.0, e.1)).cmp(&b.episode.as_ref().map(|e| (e.0, e.1))))
            });
        }
        self.days = days;
        self.month = self.month.clamp(self.first_month(), self.last_month());
        cx.notify();
    }

    /// Last month, or further back when something came out earlier.
    fn first_month(&self) -> Month {
        let first = self.days.keys().next().map(|d| Month::of(*d));
        Month::of(self.today).plus(-1).min(first.unwrap_or(Month(i64::MAX)))
    }

    fn last_month(&self) -> Month {
        let last = self.days.keys().next_back().map(|d| Month::of(*d));
        Month::of(self.today).plus(1).max(last.unwrap_or(Month(i64::MIN)))
    }

    fn select(&mut self, day: Day, cx: &mut Context<Self>) {
        let day = day.clamp(self.first_month().first_day(), self.last_month().plus(1).first_day().plus(-1));
        self.selected = day;
        self.month = Month::of(day);
        cx.notify();
    }

    /// Another month: today when it is this one, else its first day with something on it, else its first day.
    fn change_month(&mut self, months: i64, cx: &mut Context<Self>) {
        let month = self.month.plus(months).clamp(self.first_month(), self.last_month());
        let day = if month == Month::of(self.today) {
            self.today
        } else {
            self.days.range(month.first_day()..month.plus(1).first_day()).next().map(|(d, _)| *d).unwrap_or(month.first_day())
        };
        self.select(day, cx);
    }

    fn set_view(&mut self, view: View, cx: &mut Context<Self>) {
        self.view = view;
        view.save();
        cx.notify();
    }

    /// Y switches between the month and the year. In the month: an arrow (a day, a week), Enter (the day's first
    /// title), Escape (back to today). In the year: an arrow (a month, a row of months), Enter or Escape (that month).
    /// True when used.
    pub fn navigate(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        if key == "y" {
            self.set_view(if self.view == View::Year { View::Month } else { View::Year }, cx);
            return true;
        }
        if self.view == View::Year {
            match key {
                "left" => self.change_month(-1, cx),
                "right" => self.change_month(1, cx),
                "up" => self.change_month(-YEAR_COLUMNS, cx),
                "down" => self.change_month(YEAR_COLUMNS, cx),
                "enter" | "escape" => self.set_view(View::Month, cx),
                _ => return false,
            }
            return true;
        }
        match key {
            "left" => self.select(self.selected.plus(-1), cx),
            "right" => self.select(self.selected.plus(1), cx),
            "up" => self.select(self.selected.plus(-7), cx),
            "down" => self.select(self.selected.plus(7), cx),
            "enter" => {
                let Some(entry) = self.days.get(&self.selected).and_then(|e| e.first()) else { return false };
                cx.emit(CalendarEvent::Open(entry.preview.clone()));
            }
            "escape" if self.selected != self.today || self.month != Month::of(self.today) => self.select(self.today, cx),
            _ => return false,
        }
        true
    }

    fn header(&self, cx: &mut Context<Self>) -> AnyElement {
        let year = self.view == View::Year;
        let step = if year { 12 } else { 1 };
        let (can_back, can_forward) = if year {
            (self.month.year() > self.first_month().year(), self.month.year() < self.last_month().year())
        } else {
            (self.month > self.first_month(), self.month < self.last_month())
        };
        let title = if year {
            self.month.year().to_string()
        } else {
            format!("{} {}", MONTHS[(self.month.number() - 1) as usize], self.month.year())
        };
        let views = [(View::Month, "Month"), (View::Year, "Year")].into_iter().map(|(view, label)| {
            let on = self.view == view;
            div()
                .id(label)
                .h(px(28.))
                .px(px(14.))
                .flex()
                .items_center()
                .rounded(px(7.))
                .text_size(px(14.))
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .when(on, |d| d.bg(ACCENT).text_color(ON_ACCENT))
                .when(!on, |d| d.text_color(TEXT2).hover(|s| s.text_color(TEXT)))
                .on_click(cx.listener(move |this, _, _, cx| this.set_view(view, cx)))
                .child(label)
        });
        let arrow = |id: &'static str, icon: &'static str, enabled: bool| {
            div()
                .id(id)
                .size(px(34.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(9.))
                .when(enabled, |d| d.cursor_pointer().hover(|s| s.bg(CHIP_HOVER)))
                .child(ui::icon(icon, 18., if enabled { TEXT } else { TEXT3 }))
        };
        div()
            .flex_none()
            .px(px(PAD))
            .pt(px(24.))
            .pb(px(18.))
            .flex()
            .items_center()
            .gap(px(18.))
            .child(div().text_size(px(34.)).font_weight(FontWeight::BOLD).text_color(TEXT).child("Calendar"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(arrow("calendar-back", "back", can_back).on_click(cx.listener(move |this, _, _, cx| this.change_month(-step, cx))))
                    .child(
                        div()
                            .min_w(px(170.))
                            .flex()
                            .justify_center()
                            .text_size(px(18.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(TEXT)
                            .child(title),
                    )
                    .child(arrow("calendar-next", "next", can_forward).on_click(cx.listener(move |this, _, _, cx| this.change_month(step, cx)))),
            )
            .child(div().flex().p(px(3.)).gap(px(2.)).rounded(px(10.)).bg(CHIP).children(views))
            .child(
                ui::button("calendar-today", "Today", false)
                    .h(px(34.))
                    .px(px(14.))
                    .text_size(px(14.))
                    .on_click(cx.listener(|this, _, _, cx| {
                        let today = this.today;
                        this.select(today, cx);
                    })),
            )
            .when(self.refreshing, |d| d.child(div().text_size(px(13.)).text_color(TEXT3).child("Checking your library…")))
            .into_any_element()
    }

    fn month_page(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let width = f32::from(window.viewport_size().width) - PAD * 2. - PANEL - 20.;
        let pixels = ((width - GAP * 6.) / 7. * window.scale_factor()).max(64.) as u32;
        let names = (0..7).map(|i| {
            let weekday = (self.first_weekday + i) % 7;
            div().flex_1().min_w_0().px(px(10.)).text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(TEXT3).child(WEEKDAYS[weekday as usize])
        });
        let page = self.month.page(self.first_weekday);
        let weeks = page.chunks(7).map(|week| {
            div().flex_1().min_h_0().flex().gap(px(GAP)).children(week.iter().map(|day| self.cell(*day, pixels, cx)))
        });
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .gap(px(GAP))
            .child(div().flex_none().h(px(18.)).flex().gap(px(GAP)).children(names))
            .children(weeks.collect::<Vec<_>>())
            .into_any_element()
    }

    fn cell(&self, day: Day, pixels: u32, cx: &mut Context<Self>) -> AnyElement {
        let in_month = Month::of(day) == self.month;
        let entries = self.days.get(&day);
        let mut titles: Vec<&Entry> = Vec::new();
        for entry in entries.into_iter().flatten() {
            if !titles.iter().any(|t| t.preview.id == entry.preview.id) {
                titles.push(entry);
            }
        }
        let lead = titles.first().copied();
        let image = lead
            .and_then(|e| e.preview.background.clone().or(e.thumbnail.clone()).or(e.preview.poster.clone()))
            .and_then(|url| images::get(&url, pixels, cx));
        let label = lead.map(|e| e.preview.name.clone());
        let more = titles.len().saturating_sub(1);
        let is_today = day == self.today;
        let chosen = day == self.selected;
        let (_, _, number) = day.ymd();
        let in_range = day >= self.first_month().first_day() && day < self.last_month().plus(1).first_day();
        div()
            .id(("calendar-day", day.0 as u64))
            .flex_1()
            .min_w_0()
            .h_full()
            .relative()
            .rounded(px(12.))
            .bg(if in_month { PLACEHOLDER_TILE } else { gpui::Rgba { r: 1., g: 1., b: 1., a: 0.02 } })
            .when(chosen, |d| d.shadow(grid::glow()))
            .when(in_range, |d| d.cursor_pointer())
            .on_click(cx.listener(move |this, _, _, cx| this.select(day, cx)))
            .when_some(image, |d, image| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(px(12.))
                        .overflow_hidden()
                        .opacity(if in_month { 1. } else { 0.35 })
                        .child(img(ImageSource::Render(image)).size_full().rounded(px(12.)).object_fit(ObjectFit::Cover))
                        .child(div().absolute().inset_0().rounded(px(12.)).bg(linear_gradient(
                            0.,
                            linear_color_stop(gpui::Rgba { r: 0., g: 0., b: 0., a: 0.85 }, 0.),
                            linear_color_stop(gpui::Rgba { r: 0., g: 0., b: 0., a: 0.15 }, 1.),
                        ))),
                )
            })
            .child(
                div()
                    .absolute()
                    .top(px(7.))
                    .left(px(8.))
                    .min_w(px(26.))
                    .h(px(26.))
                    .px(px(6.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .text_size(px(14.))
                    .font_weight(if is_today || lead.is_some() { FontWeight::BOLD } else { FontWeight::MEDIUM })
                    .when(is_today, |d| d.bg(ACCENT).text_color(ON_ACCENT))
                    .when(!is_today, |d| d.text_color(if in_month { TEXT } else { TEXT3 }))
                    .child(number.to_string()),
            )
            .when_some(label, |d, label| {
                d.child(
                    div()
                        .absolute()
                        .bottom(px(7.))
                        .left(px(10.))
                        .right(px(10.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(div().flex_1().min_w_0().truncate().text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD).text_color(TEXT).child(label))
                        .when(more > 0, |d| {
                            d.child(
                                div()
                                    .flex_none()
                                    .px(px(6.))
                                    .py(px(1.))
                                    .rounded(px(6.))
                                    .bg(gpui::Rgba { r: 1., g: 1., b: 1., a: 0.18 })
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(TEXT)
                                    .child(format!("+{more}")),
                            )
                        }),
                )
            })
            .when(chosen, |d| d.child(grid::ring(12.)))
            .into_any_element()
    }

    /// The chosen day: its date, how far it is, and its titles; on an empty day, the next one with something.
    fn day_panel(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let day = self.selected;
        let (year, month, number) = day.ymd();
        let distance = day.0 - self.today.0;
        let relative = match distance {
            0 => "Today".to_string(),
            1 => "Tomorrow".to_string(),
            -1 => "Yesterday".to_string(),
            n if n > 1 => format!("In {n} days"),
            n => format!("{} days ago", -n),
        };
        let this_year = Month::of(self.today).year();
        let title = format!(
            "{}, {} {}{}",
            WEEKDAY_NAMES[day.weekday() as usize],
            MONTHS[(month - 1) as usize],
            number,
            if year != this_year { format!(", {year}") } else { String::new() }
        );
        let entries = self.days.get(&day).cloned().unwrap_or_default();
        let scale = window.scale_factor();
        let rows: Vec<AnyElement> = entries.iter().enumerate().map(|(i, entry)| self.entry_row(i, entry, None, scale, cx)).collect();
        let next = entries.is_empty().then(|| self.days.range(day.plus(1)..).next().map(|(d, _)| *d)).flatten();
        let library_empty = !self.store.read(cx).library.values().any(|i| i.content_type == "series" || i.content_type == "movie");
        let empty_text = if library_empty {
            "Series and movies you add to your library show up here when something of theirs comes out."
        } else if self.refreshing && self.days.is_empty() {
            "Checking your library…"
        } else {
            "Nothing from your library comes out this day."
        };
        div()
            .id("calendar-panel")
            .w(px(PANEL))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .rounded(px(16.))
            .bg(PLACEHOLDER_TILE)
            .p(px(16.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(div().text_size(px(18.)).font_weight(FontWeight::BOLD).text_color(TEXT).child(title))
            .child(div().pb(px(8.)).text_size(px(13.)).text_color(TEXT3).child(relative))
            .children(rows)
            .when(entries.is_empty(), |d| {
                d.child(div().text_size(px(14.)).text_color(TEXT2).child(empty_text)).when_some(next, |d, next| {
                    let (_, m, n) = next.ymd();
                    let label = format!("Next: {} {} {}", &WEEKDAY_NAMES[next.weekday() as usize][..3], &MONTHS[(m - 1) as usize][..3], n);
                    d.child(
                        div().pt(px(10.)).child(
                            ui::button("calendar-next-day", label, false)
                                .h(px(36.))
                                .px(px(14.))
                                .text_size(px(14.))
                                .on_click(cx.listener(move |this, _, _, cx| this.select(next, cx))),
                        ),
                    )
                })
            })
            .into_any_element()
    }

    fn entry_row(&self, index: usize, entry: &Entry, date: Option<String>, scale: f32, cx: &mut Context<Self>) -> AnyElement {
        let image = entry.preview.poster.as_ref().and_then(|u| images::get(u, (56. * scale) as u32, cx));
        let (detail, kind) = match &entry.episode {
            Some((season, episode, title)) => {
                let title = title.as_deref().filter(|t| !t.eq_ignore_ascii_case(&format!("episode {episode}")));
                let detail = match title {
                    Some(t) => format!("S{season} · E{episode} · {t}"),
                    None => format!("S{season} · E{episode}"),
                };
                let kind = if *season == 1 && *episode == 1 {
                    "Series premiere".to_string()
                } else if *episode == 1 {
                    format!("Season {season} premiere")
                } else {
                    "New episode".to_string()
                };
                (detail, kind)
            }
            None => ("Movie".to_string(), "Release".to_string()),
        };
        let kind = match entry.minute {
            Some(minute) => format!("{kind} · {}", clock(minute)),
            None => kind,
        };
        let kind = match date {
            Some(date) => format!("{date} · {kind}"),
            None => kind,
        };
        let open = entry.preview.clone();
        let actions = entry.preview.clone();
        div()
            .id(("calendar-entry", index))
            .p(px(8.))
            .flex()
            .gap(px(14.))
            .items_center()
            .rounded(px(12.))
            .cursor_pointer()
            .hover(|s| s.bg(CHIP_HOVER))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(CalendarEvent::Open(open.clone()))))
            .on_mouse_down(gpui::MouseButton::Right, cx.listener(move |_, _, _, cx| cx.emit(CalendarEvent::Actions(actions.clone()))))
            .child(
                div()
                    .flex_none()
                    .w(px(56.))
                    .h(px(84.))
                    .rounded(px(8.))
                    .overflow_hidden()
                    .bg(CHIP)
                    .when_some(image, |d, image| d.child(img(ImageSource::Render(image)).size_full().rounded(px(8.)).object_fit(ObjectFit::Cover))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(div().truncate().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).text_color(TEXT).child(entry.preview.name.clone()))
                    .child(div().truncate().text_size(px(13.)).text_color(TEXT2).child(detail))
                    .child(div().truncate().text_size(px(13.)).text_color(TEXT3).child(kind)),
            )
            .into_any_element()
    }
}

impl Calendar {
    /// The year at a glance: its twelve months, every day with something on it a small round picture of it.
    fn year_page(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let viewport = window.viewport_size();
        let width = f32::from(viewport.width) - PAD * 2. - PANEL - 20.;
        // The top bar (52), this screen's header (about 96) and its bottom margin (24).
        let height = f32::from(viewport.height) - 52. - 96. - 24.;
        let rows = (12 / YEAR_COLUMNS) as f32;
        let card_w = (width - YEAR_GAP * (YEAR_COLUMNS as f32 - 1.)) / YEAR_COLUMNS as f32;
        let card_h = (height - YEAR_GAP * (rows - 1.)) / rows;
        // Inside a card: 12 of padding around, the month's name (22 + 8) and the weekdays (14 + 4), then six weeks.
        let cell = ((card_w - 24.) / 7.).min((card_h - 24. - 30. - 18.) / 6.).floor().max(12.);
        let pixels = ((cell - 4.) * window.scale_factor() * 1.5) as u32;
        let year = self.month.year();
        let months: Vec<AnyElement> = (1..=12).map(|m| self.mini_month(Month::new(year, m), cell, pixels, cx)).collect();
        let mut rows_of: Vec<AnyElement> = Vec::new();
        let mut months = months.into_iter();
        for _ in 0..(12 / YEAR_COLUMNS) {
            rows_of.push(
                div().flex_1().min_h_0().flex().gap(px(YEAR_GAP)).children(months.by_ref().take(YEAR_COLUMNS as usize)).into_any_element(),
            );
        }
        div().flex_1().min_w_0().h_full().flex().flex_col().gap(px(YEAR_GAP)).children(rows_of).into_any_element()
    }

    fn mini_month(&self, month: Month, cell: f32, pixels: u32, cx: &mut Context<Self>) -> AnyElement {
        let chosen = month == self.month;
        let this_month = month == Month::of(self.today);
        let past = month < Month::of(self.today);
        let in_range = month >= self.first_month() && month <= self.last_month();
        let count: usize = self.days.range(month.first_day()..month.plus(1).first_day()).map(|(_, e)| e.len()).sum();
        let weekdays = (0..7).map(|i| {
            div()
                .w(px(cell))
                .flex()
                .justify_center()
                .text_size(px(9.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(TEXT3)
                .child(&WEEKDAYS[((self.first_weekday + i) % 7) as usize][..1])
        });
        let page = month.page(self.first_weekday);
        let weeks: Vec<AnyElement> = page
            .chunks(7)
            .map(|week| {
                let days: Vec<AnyElement> = week.iter().map(|day| self.mini_day(*day, month, cell, pixels, cx)).collect();
                div().flex().children(days).into_any_element()
            })
            .collect();
        let index = month.number();
        div()
            .id(("year-month", month.0 as u64))
            .flex_1()
            .min_w_0()
            .h_full()
            .p(px(12.))
            .relative()
            .rounded(px(14.))
            .bg(if chosen { CHIP } else { PLACEHOLDER_TILE })
            .when(chosen, |d| d.shadow(grid::glow()))
            .when(in_range, |d| d.cursor_pointer())
            .on_click(cx.listener(move |this, _, _, cx| {
                let months = month.0 - this.month.0;
                this.change_month(months, cx);
            }))
            .child(
                div()
                    .h(px(22.))
                    .mb(px(8.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(if past && !this_month { TEXT2 } else { TEXT })
                            .child(MONTHS[(index - 1) as usize]),
                    )
                    .when(count > 0, |d| d.child(div().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(TEXT3).child(count.to_string()))),
            )
            .child(div().h(px(14.)).mb(px(4.)).flex().children(weekdays))
            .children(weeks)
            .when(chosen, |d| d.child(grid::ring(14.)))
            // The months arrive one after another.
            .with_animation(
                ("year-in", (month.0 * 2 + i64::from(self.view == View::Year)) as u64),
                gpui::Animation::new(std::time::Duration::from_millis(180 + index as u64 * 35)).with_easing(gpui::ease_out_quint()),
                move |card, delta| card.opacity((delta * (12. + index as f32) / 12.).min(1.)),
            )
            .into_any_element()
    }

    /// A day in a year's month: its number, or the picture of what comes out on it (a dot when there is more).
    fn mini_day(&self, day: Day, month: Month, cell: f32, pixels: u32, cx: &mut Context<Self>) -> AnyElement {
        let slot = div().w(px(cell)).h(px(cell)).flex().items_center().justify_center();
        if Month::of(day) != month {
            return slot.into_any_element();
        }
        let is_today = day == self.today;
        let past = day < self.today;
        let (_, _, number) = day.ymd();
        let mut titles: Vec<&Entry> = Vec::new();
        for entry in self.days.get(&day).into_iter().flatten() {
            if !titles.iter().any(|t| t.preview.id == entry.preview.id) {
                titles.push(entry);
            }
        }
        let Some(lead) = titles.first() else {
            return slot
                .child(
                    div()
                        .size(px(cell - 4.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .text_size(px((cell * 0.4).clamp(9., 13.)))
                        .when(is_today, |d| d.bg(ACCENT).text_color(ON_ACCENT).font_weight(FontWeight::BOLD))
                        .when(!is_today, |d| d.text_color(if past { gpui::Rgba { r: 1., g: 1., b: 1., a: 0.22 } } else { TEXT3 }))
                        .child(number.to_string()),
                )
                .into_any_element();
        };
        let image = lead.preview.poster.clone().or(lead.preview.background.clone()).and_then(|url| images::get(&url, pixels, cx));
        let names: Vec<String> = titles.iter().map(|t| t.preview.name.clone()).collect();
        let tip = format!("{} {} · {}", &MONTHS[(month.number() - 1) as usize][..3], number, names.join(", "));
        let size = cell - 4.;
        slot.child(
            div()
                .id(("year-day", day.0 as u64))
                .relative()
                .size(px(size))
                .rounded_full()
                .bg(CHIP_HOVER)
                .cursor_pointer()
                .when(past, |d| d.opacity(0.7))
                .when_some(image, |d, image| {
                    d.child(img(ImageSource::Render(image)).absolute().top_0().left_0().size(px(size)).rounded_full().object_fit(ObjectFit::Cover))
                })
                .when(is_today, |d| {
                    d.child(div().absolute().inset_0().rounded_full().border_2().border_color(gpui::Rgba { r: 1., g: 1., b: 1., a: 0.95 }))
                })
                .when(titles.len() > 1, |d| {
                    d.child(div().absolute().top(px(-1.)).right(px(-1.)).size(px(7.)).rounded_full().bg(ACCENT).border_1().border_color(BG))
                })
                .tooltip(ui::tooltip(tip))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.select(day, cx);
                    this.set_view(View::Month, cx);
                })),
        )
        .into_any_element()
    }

    /// Beside the year: the chosen month's releases, each with its day.
    fn month_panel(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let month = self.month;
        let scale = window.scale_factor();
        let mut rows: Vec<AnyElement> = Vec::new();
        for (day, entries) in self.days.range(month.first_day()..month.plus(1).first_day()) {
            let (_, _, n) = day.ymd();
            let date = format!("{} {}", &WEEKDAY_NAMES[day.weekday() as usize][..3], n);
            for entry in entries {
                let index = rows.len();
                rows.push(self.entry_row(index, entry, Some(date.clone()), scale, cx));
            }
        }
        let count = rows.len();
        let summary = match count {
            0 => "Nothing from your library comes out this month.".to_string(),
            1 => "1 release".to_string(),
            n => format!("{n} releases"),
        };
        div()
            .id("calendar-month-panel")
            .w(px(PANEL))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .rounded(px(16.))
            .bg(PLACEHOLDER_TILE)
            .p(px(16.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(div().text_size(px(18.)).font_weight(FontWeight::BOLD).text_color(TEXT).child(format!("{} {}", MONTHS[(month.number() - 1) as usize], month.year())))
            .child(div().pb(px(8.)).text_size(px(13.)).text_color(TEXT3).child(summary))
            .children(rows)
            .into_any_element()
    }
}

impl Render for Calendar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(BG)
            .flex()
            .flex_col()
            .child(self.header(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .px(px(PAD))
                    .pb(px(24.))
                    .flex()
                    .gap(px(20.))
                    .map(|d| match self.view {
                        View::Month => d.child(self.month_page(window, cx)).child(self.day_panel(window, cx)),
                        View::Year => d.child(self.year_page(window, cx)).child(self.month_panel(window, cx)),
                    }),
            )
    }
}

/// "Mar 4, 2024", or "Fri, Jan 9" within the year around today.
pub fn date_label(day: Day, today: Day) -> String {
    let (year, month, number) = day.ymd();
    let month = &MONTHS[(month - 1) as usize][..3];
    if (day.0 - today.0).abs() < 300 && day >= today {
        format!("{}, {month} {number}", &WEEKDAY_NAMES[day.weekday() as usize][..3])
    } else {
        format!("{month} {number}, {year}")
    }
}

/// Today where the viewer is.
pub fn today_here() -> Day {
    today(&jiff::tz::TimeZone::system())
}

/// "9:00 PM".
fn clock(minute: i64) -> String {
    let (hour, minute) = (minute / 60, minute % 60);
    let shown = if hour % 12 == 0 { 12 } else { hour % 12 };
    format!("{shown}:{minute:02} {}", if hour < 12 { "AM" } else { "PM" })
}

const MONTHS: [&str; 12] =
    ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
const WEEKDAYS: [&str; 7] = ["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT"];
const WEEKDAY_NAMES: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

#[cfg(test)]
mod tests {
    use super::*;

    fn zone(name: &str) -> jiff::tz::TimeZone {
        jiff::tz::TimeZone::get(name).unwrap()
    }

    fn episode(season: i64, number: i64, released: &str) -> Episode {
        Episode { video_id: format!("tt1:{season}:{number}"), season, episode: number, title: None, released: released.into(), thumbnail: None }
    }

    #[test]
    fn days_and_months() {
        let day = Day::parse("2026-12-20").unwrap();
        assert_eq!(day.ymd(), (2026, 12, 20));
        assert_eq!(day.weekday(), 0, "a Sunday");
        assert_eq!(Day::parse("1970-01-01"), Some(Day(0)));
        assert_eq!(Day::parse("2026-02-29"), None);
        assert_eq!(Day::parse("2028-02-29").map(|d| d.ymd()), Some((2028, 2, 29)));
        let month = Month::of(day);
        assert_eq!((month.year(), month.number(), month.days()), (2026, 12, 31));
        assert_eq!(month.plus(1), Month::new(2027, 1));
        assert_eq!(Month::new(2027, 1).plus(-1), month);
        // December 2026 starts on a Tuesday: a Sunday-first page starts on November 29, a Monday-first one on the 30th.
        assert_eq!(month.page(0)[0].ymd(), (2026, 11, 29));
        assert_eq!(month.page(1)[0].ymd(), (2026, 11, 30));
        assert_eq!(month.page(0).len(), 42);
    }

    #[test]
    fn releases_land_on_their_day() {
        let santo_domingo = zone("America/Santo_Domingo");
        // Midnight UTC is a date with no time: it stays that date, not the evening before.
        let movie = when("2026-12-25T00:00:00.000Z", &santo_domingo).unwrap();
        assert_eq!((movie.day.ymd(), movie.minute), ((2026, 12, 25), None));
        assert_eq!(when("2026-12-25", &santo_domingo).unwrap().day.ymd(), (2026, 12, 25));
        // A real time is shown where the viewer is: 15:00 UTC is 11 AM in Santo Domingo.
        let episode = when("2027-01-09T15:00:00.000Z", &santo_domingo).unwrap();
        assert_eq!((episode.day.ymd(), episode.minute), ((2027, 1, 9), Some(11 * 60)));
        // 02:00 UTC on the 10th is still the 9th, at 10 PM.
        let late = when("2027-01-10T02:00:00Z", &santo_domingo).unwrap();
        assert_eq!((late.day.ymd(), late.minute), ((2027, 1, 9), Some(22 * 60)));
        assert_eq!(when("2027-01-10T02:00:00+09:00", &zone("Asia/Tokyo")).unwrap().day.ymd(), (2027, 1, 10));
        assert_eq!(when("Airs 2027-03-01 on HBO", &santo_domingo).unwrap().day.ymd(), (2027, 3, 1));
        assert_eq!(when("soon", &santo_domingo), None);
        // A movie is out on the date its meta names, whatever hour came with it.
        let dune = release_day("2026-12-16T01:00:00.000Z", &santo_domingo).unwrap();
        assert_eq!((dune.day.ymd(), dune.minute), ((2026, 12, 16), None));
        assert_eq!(clock(0), "12:00 AM");
        assert_eq!(clock(13 * 60 + 5), "1:05 PM");
    }

    #[test]
    fn keeps_two_months_back_and_what_is_coming() {
        let utc = zone("UTC");
        let now = Day::parse("2026-12-20").unwrap().utc_ms();
        let episodes = vec![
            episode(1, 1, "2026-01-01T00:00:00.000Z"),
            episode(2, 1, "2026-11-01T00:00:00.000Z"),
            episode(2, 2, "2026-12-27T00:00:00.000Z"),
            episode(2, 2, "2026-12-28T00:00:00.000Z"),
            episode(2, 3, "not a date"),
        ];
        let kept = trim(episodes, now, &utc);
        assert_eq!(kept.iter().map(|e| (e.season, e.episode)).collect::<Vec<_>>(), vec![(2, 1), (2, 2)]);
        assert_eq!(kept[1].released, "2026-12-27T00:00:00.000Z", "the first of two dates for one episode");
        // The next one airs in a week: look again three hours after it, within a week.
        let next = next_refresh(&kept, now, false, &utc);
        assert_eq!(next, now + MAX_WAIT_MS);
        assert_eq!(next_refresh(&[], now, true, &utc), now + ENDED_RECHECK_MS);
        assert_eq!(next_refresh(&[episode(1, 1, "2026-12-18")], now, false, &utc), now + AIRING_RECHECK_MS);
    }

    #[test]
    fn reads_the_accounts_rows() {
        let rows: Vec<RemoteSchedule> = serde_json::from_value(serde_json::json!([{
            "content_id": "tt0206512", "content_type": "series", "name": null, "poster": null,
            "episodes": [{ "video_id": "tt0206512:16:1", "season": 16, "episode": 1, "released": "2027-01-09T15:00:00.000Z" }],
            "fetched_at": 10, "next_refresh_at": 20, "updated_at": "2026-12-20T15:40:10.094+00:00"
        }]))
        .unwrap();
        let mut data = Data::default();
        data.merge(rows.clone());
        assert_eq!(data.series["tt0206512"].episodes.len(), 1);
        assert_eq!(data.cursor, Some("2026-12-20T15:40:10.094Z".parse::<jiff::Timestamp>().unwrap().as_millisecond()));
        // What goes back to the account leaves out what it has not got, as Nuvio's apps do.
        let sent = serde_json::to_value(&data.series["tt0206512"]).unwrap();
        assert!(sent.get("poster").is_none() && sent["episodes"][0].get("title").is_none());
        // An older row does not replace a newer one.
        let mut old = rows[0].clone();
        old.schedule.fetched_at = 5;
        old.schedule.episodes.clear();
        data.merge(vec![old]);
        assert_eq!(data.series["tt0206512"].episodes.len(), 1);
    }
}
