//! The Nuvio account: sign-in, the session, and the backend's sync calls. Nuvio's backend is Supabase
//! (GoTrue for auth, PostgREST RPCs for sync); this follows what the official desktop app sends
//! (NuvioMedia/NuvioDesktop, core/auth, core/sync, features/*/sync), so both apps share one account.
//! Everything here blocks: it runs on a background thread.

use std::{
    path::PathBuf,
    sync::Mutex,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context as _, Result, anyhow, bail};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

use crate::net;

const URL: Option<&str> = option_env!("NUVIO_SUPABASE_URL");
const FALLBACK_URL: Option<&str> = option_env!("NUVIO_SUPABASE_FALLBACK_URL");
const ANON_KEY: Option<&str> = option_env!("NUVIO_SUPABASE_ANON_KEY");
const USER_AGENT: &str = "Kinora/0.1";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Session {
    pub access_token: String,
    pub refresh_token: String,
    /// Unix seconds.
    pub expires_at: u64,
    pub user_id: String,
    pub email: Option<String>,
}

pub struct Account {
    session: Mutex<Option<Session>>,
    /// One refresh at a time: the server may hand out a new refresh token with each one, so two at once
    /// would leave one of them holding a token already spent.
    refreshing: Mutex<()>,
    pub client_id: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Profile {
    pub profile_index: i64,
    pub name: String,
    #[serde(default)]
    pub avatar_color_hex: Option<String>,
    #[serde(default)]
    pub uses_primary_addons: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AddonRow {
    pub url: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub sort_order: i64,
}

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LibraryItem {
    pub content_id: String,
    pub content_type: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub poster: Option<String>,
    #[serde(default)]
    pub poster_shape: Option<String>,
    #[serde(default)]
    pub background: Option<String>,
    #[serde(default)]
    pub logo: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub release_info: Option<String>,
    #[serde(default)]
    pub imdb_rating: Option<f64>,
    #[serde(default)]
    pub genres: Option<Vec<String>>,
    #[serde(default)]
    pub addon_base_url: Option<String>,
    #[serde(default)]
    pub added_at: Option<i64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Progress {
    pub content_id: String,
    pub content_type: String,
    #[serde(default)]
    pub video_id: Option<String>,
    #[serde(default)]
    pub season: Option<i64>,
    #[serde(default)]
    pub episode: Option<i64>,
    /// Milliseconds.
    pub position: i64,
    pub duration: i64,
    pub last_watched: i64,
    #[serde(default)]
    pub progress_key: Option<String>,
}

impl Progress {
    pub fn key(&self) -> String {
        if let Some(key) = self.progress_key.as_ref().filter(|k| !k.is_empty()) {
            return key.clone();
        }
        match (self.season, self.episode) {
            (Some(s), Some(e)) => format!("{}_s{}e{}", self.content_id, s, e),
            _ => self.content_id.clone(),
        }
    }

    pub fn fraction(&self) -> f32 {
        if self.duration <= 0 { 0. } else { (self.position as f32 / self.duration as f32).clamp(0., 1.) }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Watched {
    pub content_id: String,
    pub content_type: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub season: Option<i64>,
    #[serde(default)]
    pub episode: Option<i64>,
    #[serde(default, deserialize_with = "epoch_ms")]
    pub watched_at: Option<i64>,
}

/// A change since a cursor: the row, what happened to it, and the event's number.
#[derive(Clone, Debug, Deserialize)]
pub struct Delta<T> {
    pub event_id: i64,
    pub operation: String,
    #[serde(flatten)]
    pub row: T,
}

impl<T> Delta<T> {
    pub fn is_delete(&self) -> bool {
        self.operation.eq_ignore_ascii_case("delete")
    }
}

#[derive(Clone, Debug)]
pub struct DeviceLink {
    pub device_code: String,
    pub user_code: String,
    pub link: String,
    pub nonce: String,
    pub every: Duration,
}

pub enum LinkState {
    Pending,
    Approved,
    Expired,
}

pub fn configured() -> bool {
    URL.is_some() && ANON_KEY.is_some()
}

fn base() -> Result<&'static str> {
    URL.map(|u| u.trim_end_matches('/')).ok_or_else(|| anyhow!("this build has no backend (backend.env)"))
}

fn key() -> Result<&'static str> {
    ANON_KEY.ok_or_else(|| anyhow!("this build has no backend key (backend.env)"))
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

pub fn data_dir() -> PathBuf {
    // KINORA_HOME: another folder for the session and the saved data (measuring a release build with the
    // development copy's sign-in, say). Never two running copies on one folder: they would share one session.
    let dir = std::env::var_os("KINORA_HOME").map(PathBuf::from).unwrap_or_else(|| {
        dirs::data_dir().unwrap_or_else(std::env::temp_dir).join(if cfg!(debug_assertions) { "Kinora Dev" } else { "Kinora" })
    });
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn session_path() -> PathBuf {
    data_dir().join("session.json")
}

fn random_token(len: usize) -> String {
    // No rand crate: the clock and the process's hasher are enough for an id that only has to be unique.
    use std::hash::{BuildHasher, Hasher};
    let alphabet = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let mut out = String::new();
    let mut i = 0u64;
    while out.len() < len {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u64(i ^ SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0));
        let mut v = h.finish();
        for _ in 0..8 {
            if out.len() == len {
                break;
            }
            out.push(alphabet[(v % alphabet.len() as u64) as usize] as char);
            v /= alphabet.len() as u64;
        }
        i += 1;
    }
    out
}

fn uuid_v4() -> String {
    let hex: String = {
        use std::hash::{BuildHasher, Hasher};
        let mut s = String::new();
        for i in 0..4u64 {
            let mut h = std::collections::hash_map::RandomState::new().build_hasher();
            h.write_u64(i ^ now_ms() as u64);
            s.push_str(&format!("{:016x}", h.finish()));
        }
        s
    };
    let mut chars: Vec<char> = hex.chars().take(32).collect();
    chars[12] = '4';
    chars[16] = ['8', '9', 'a', 'b'][(chars[16].to_digit(16).unwrap_or(0) % 4) as usize];
    let s: String = chars.into_iter().collect();
    format!("{}-{}-{}-{}-{}", &s[0..8], &s[8..12], &s[12..16], &s[16..20], &s[20..32])
}

impl Account {
    pub fn load() -> Account {
        let session = std::fs::read(session_path()).ok().and_then(|b| serde_json::from_slice(&b).ok());
        let id_path = data_dir().join("client_id");
        let client_id = std::fs::read_to_string(&id_path).ok().map(|s| s.trim().to_string()).filter(|s| s.len() >= 16);
        let client_id = client_id.unwrap_or_else(|| {
            let id = format!("kinora-{}", random_token(32));
            let _ = std::fs::write(&id_path, &id);
            id
        });
        Account { session: Mutex::new(session), refreshing: Mutex::new(()), client_id }
    }

    pub fn session(&self) -> Option<Session> {
        self.session.lock().unwrap().clone()
    }

    fn keep(&self, session: Option<Session>) {
        match &session {
            Some(s) => {
                let path = session_path();
                let temp = path.with_extension("tmp");
                if std::fs::write(&temp, serde_json::to_vec(s).unwrap_or_default()).is_ok() {
                    let _ = std::fs::rename(&temp, &path);
                }
            }
            None => {
                let _ = std::fs::remove_file(session_path());
            }
        }
        *self.session.lock().unwrap() = session;
    }

    // ---- Auth -------------------------------------------------------------------------------------------

    pub fn sign_in(&self, email: &str, password: &str) -> Result<Session> {
        let url = format!("{}/auth/v1/token?grant_type=password", base()?);
        let answer = self.send("POST", &url, Some(json!({ "email": email, "password": password })), None)?;
        let session = session_from(&answer)?;
        self.keep(Some(session.clone()));
        Ok(session)
    }

    pub fn start_link(&self) -> Result<DeviceLink> {
        let nonce = uuid_v4();
        let device = hostname();
        let answer: Value = self.rpc_anon(
            "start_device_login_session",
            json!({
                "p_device_nonce": nonce,
                "p_redirect_base_url": "https://nuvio.tv/link",
                "p_device_name": device,
                "p_device_type": "mobile",
            }),
        )?;
        let row = first(&answer).ok_or_else(|| anyhow!("the sign-in code did not come"))?;
        let every = row["poll_interval_seconds"].as_u64().unwrap_or(3).clamp(2, 10);
        let code: String = row["user_code"].as_str().unwrap_or("").chars().filter(|c| c.is_ascii_alphanumeric()).take(6).collect::<String>().to_uppercase();
        Ok(DeviceLink {
            device_code: row["device_code"].as_str().unwrap_or("").to_string(),
            user_code: if code.len() == 6 { format!("{}-{}", &code[..3], &code[3..]) } else { code },
            link: row["verification_uri_complete"].as_str().unwrap_or("https://nuvio.tv/link").to_string(),
            nonce,
            every: Duration::from_secs(every),
        })
    }

    pub fn poll_link(&self, link: &DeviceLink) -> Result<LinkState> {
        let answer: Value =
            self.rpc_anon("poll_tv_login_session", json!({ "p_code": link.device_code, "p_device_nonce": link.nonce }))?;
        let status = first(&answer).and_then(|row| row["status"].as_str()).unwrap_or("").to_lowercase();
        Ok(match status.as_str() {
            "pending" => LinkState::Pending,
            "approved" => LinkState::Approved,
            _ => LinkState::Expired,
        })
    }

    pub fn finish_link(&self, link: &DeviceLink) -> Result<Session> {
        let url = format!("{}/functions/v1/tv-logins-exchange", base()?);
        let answer =
            self.send("POST", &url, Some(json!({ "code": link.device_code, "device_nonce": link.nonce })), Some(key()?))?;
        let mut session = session_from(&answer)?;
        if session.user_id.is_empty() {
            let user = self.send("GET", &format!("{}/auth/v1/user", base()?), None, Some(&session.access_token))?;
            session.user_id = user["id"].as_str().unwrap_or("").to_string();
            session.email = user["email"].as_str().map(str::to_string);
        }
        self.keep(Some(session.clone()));
        Ok(session)
    }

    pub fn sign_out(&self) {
        if let (Some(session), Ok(base)) = (self.session(), base()) {
            let _ = self.send("POST", &format!("{base}/auth/v1/logout"), Some(json!({})), Some(&session.access_token));
        }
        self.keep(None);
    }

    /// A token that is good for at least another minute, refreshed if it was not.
    fn token(&self) -> Result<String> {
        let current = self.session().ok_or_else(|| anyhow!("signed out"))?;
        if current.expires_at > now() + 60 {
            return Ok(current.access_token);
        }
        let _one = self.refreshing.lock().unwrap();
        // Another thread may have refreshed while this one waited.
        let current = self.session().ok_or_else(|| anyhow!("signed out"))?;
        if current.expires_at > now() + 60 {
            return Ok(current.access_token);
        }
        let url = format!("{}/auth/v1/token?grant_type=refresh_token", base()?);
        match self.send("POST", &url, Some(json!({ "refresh_token": current.refresh_token })), None) {
            Ok(answer) => {
                let mut session = session_from(&answer)?;
                if session.user_id.is_empty() {
                    session.user_id = current.user_id.clone();
                    session.email = current.email.clone();
                }
                self.keep(Some(session.clone()));
                Ok(session.access_token)
            }
            Err(error) => {
                let text = format!("{error:#}").to_lowercase();
                if ["invalid refresh token", "refresh_token_not_found", "invalid_grant", "session_not_found", "already used"]
                    .iter()
                    .any(|m| text.contains(m))
                {
                    self.keep(None);
                    bail!("the session ended; sign in again");
                }
                Err(error)
            }
        }
    }

    pub fn register_device(&self) -> Result<()> {
        let _: Value = self.rpc(
            "register_current_device",
            json!({
                "p_installation_id": self.client_id,
                "p_client_name": "Kinora",
                "p_client_version": env!("CARGO_PKG_VERSION"),
                "p_platform": "macOS",
                "p_device_name": hostname(),
            }),
        )?;
        Ok(())
    }

    // ---- Sync -------------------------------------------------------------------------------------------

    pub fn profiles(&self) -> Result<Vec<Profile>> {
        self.rpc("sync_pull_profiles", json!({}))
    }

    pub fn addons(&self, profile: i64) -> Result<Vec<AddonRow>> {
        let url = format!("{}/rest/v1/addons?select=*&profile_id=eq.{profile}&order=sort_order.asc", base()?);
        let token = self.token()?;
        let answer = self.send_with_fallback("GET", &url, None, &token)?;
        Ok(serde_json::from_value(answer)?)
    }

    pub fn push_addons(&self, profile: i64, rows: &[AddonRow]) -> Result<()> {
        let rows: Vec<Value> = rows
            .iter()
            .enumerate()
            .map(|(i, r)| json!({ "url": r.url, "name": r.name.clone().unwrap_or_default(), "enabled": r.enabled, "sort_order": i }))
            .collect();
        let _: Value = self.rpc(
            "sync_push_addons",
            json!({ "p_profile_id": profile, "p_addons": rows, "p_origin_client_id": self.client_id }),
        )?;
        Ok(())
    }

    pub fn library_cursor(&self, profile: i64) -> Result<i64> {
        let v: Value = self.rpc("sync_get_library_delta_cursor", json!({ "p_profile_id": profile }))?;
        Ok(as_i64(&v))
    }

    pub fn library(&self, profile: i64) -> Result<Vec<LibraryItem>> {
        let mut all = Vec::new();
        loop {
            let page: Vec<LibraryItem> = self.rpc(
                "sync_pull_library",
                json!({ "p_profile_id": profile, "p_limit": 500, "p_offset": all.len() }),
            )?;
            let full = page.len() >= 500;
            all.extend(page);
            if !full {
                return Ok(all);
            }
        }
    }

    pub fn library_since(&self, profile: i64, cursor: i64) -> Result<Vec<Delta<LibraryItem>>> {
        self.deltas("sync_pull_library_delta", profile, cursor, 500)
    }

    pub fn push_library(&self, profile: i64, items: &[LibraryItem]) -> Result<()> {
        let _: Value = self.rpc(
            "sync_push_library_items",
            json!({ "p_profile_id": profile, "p_items": items, "p_origin_client_id": self.client_id }),
        )?;
        Ok(())
    }

    pub fn delete_library(&self, profile: i64, id: &str, kind: &str) -> Result<()> {
        let _: Value = self.rpc(
            "sync_delete_library_items",
            json!({ "p_profile_id": profile, "p_keys": [{ "content_id": id, "content_type": kind }], "p_origin_client_id": self.client_id }),
        )?;
        Ok(())
    }

    pub fn progress_cursor(&self, profile: i64) -> Result<i64> {
        let v: Value = self.rpc("sync_get_watch_progress_delta_cursor", json!({ "p_profile_id": profile }))?;
        Ok(as_i64(&v))
    }

    pub fn progress(&self, profile: i64) -> Result<Vec<Progress>> {
        self.rpc("sync_pull_watch_progress", json!({ "p_profile_id": profile }))
    }

    pub fn progress_since(&self, profile: i64, cursor: i64) -> Result<Vec<Delta<Progress>>> {
        self.deltas("sync_pull_watch_progress_delta", profile, cursor, 900)
    }

    pub fn push_progress(&self, profile: i64, entry: &Progress) -> Result<()> {
        let mut entry = entry.clone();
        entry.progress_key = Some(entry.key());
        let _: Value = self.rpc(
            "sync_push_watch_progress",
            json!({ "p_profile_id": profile, "p_entries": [entry], "p_origin_client_id": self.client_id }),
        )?;
        Ok(())
    }

    pub fn delete_progress(&self, profile: i64, key: &str) -> Result<()> {
        let _: Value = self.rpc(
            "sync_delete_watch_progress",
            json!({ "p_profile_id": profile, "p_keys": [key], "p_origin_client_id": self.client_id }),
        )?;
        Ok(())
    }

    pub fn watched_cursor(&self, profile: i64) -> Result<i64> {
        let v: Value = self.rpc("sync_get_watched_items_delta_cursor", json!({ "p_profile_id": profile }))?;
        Ok(as_i64(&v))
    }

    pub fn watched(&self, profile: i64) -> Result<Vec<Watched>> {
        let mut all = Vec::new();
        let mut page_number = 1;
        loop {
            let page: Vec<Watched> = self.rpc(
                "sync_pull_watched_items",
                json!({ "p_profile_id": profile, "p_page": page_number, "p_page_size": 900 }),
            )?;
            let full = page.len() >= 900;
            all.extend(page);
            if !full {
                return Ok(all);
            }
            page_number += 1;
        }
    }

    pub fn watched_since(&self, profile: i64, cursor: i64) -> Result<Vec<Delta<Watched>>> {
        self.deltas("sync_pull_watched_items_delta", profile, cursor, 900)
    }

    pub fn push_watched(&self, profile: i64, item: &Watched) -> Result<()> {
        let _: Value = self.rpc(
            "sync_push_watched_items",
            json!({ "p_profile_id": profile, "p_items": [item], "p_origin_client_id": self.client_id }),
        )?;
        Ok(())
    }

    pub fn delete_watched(&self, profile: i64, id: &str) -> Result<()> {
        let _: Value = self.rpc(
            "sync_delete_watched_items",
            json!({ "p_profile_id": profile, "p_keys": [{ "content_id": id, "season": null, "episode": null }], "p_origin_client_id": self.client_id }),
        )?;
        Ok(())
    }

    pub fn delete_watched_episode(&self, profile: i64, id: &str, season: i64, episode: i64) -> Result<()> {
        let _: Value = self.rpc(
            "sync_delete_watched_items",
            json!({ "p_profile_id": profile, "p_keys": [{ "content_id": id, "season": season, "episode": episode }], "p_origin_client_id": self.client_id }),
        )?;
        Ok(())
    }

    /// The profile's player settings from Nuvio's settings blob (the desktop copy), as they are stored.
    pub fn player_settings(&self, profile: i64) -> Result<Value> {
        let blob: Value = self.rpc("sync_pull_profile_settings_blob", json!({ "p_profile_id": profile, "p_platform": "desktop" }))?;
        Ok(first(&blob).map(|row| row["settings_json"]["features"]["player_settings"].clone()).unwrap_or(Value::Null))
    }

    /// Nuvio's calendar: each followed series' episodes around today, as one of the account's devices last fetched
    /// them; with `since` (an ISO time), only rows written after it.
    pub fn calendar_series(&self, profile: i64, since: Option<&str>) -> Result<Vec<crate::calendar::RemoteSchedule>> {
        let mut body = json!({ "p_profile_id": profile });
        if let Some(since) = since {
            body["p_since"] = json!(since);
        }
        self.rpc("sync_pull_calendar_series", body)
    }

    /// Series schedules fetched here, into the account's calendar for its other devices (a hundred at a time).
    pub fn push_calendar_series(&self, profile: i64, series: &[crate::calendar::Schedule]) -> Result<()> {
        for batch in series.chunks(100) {
            let _: Value = self.rpc("sync_push_calendar_series", json!({ "p_series": batch, "p_profile_id": profile }))?;
        }
        Ok(())
    }

    fn deltas<T: DeserializeOwned>(&self, name: &str, profile: i64, cursor: i64, limit: usize) -> Result<Vec<Delta<T>>> {
        let mut all: Vec<Delta<T>> = Vec::new();
        let mut since = cursor;
        loop {
            let page: Vec<Delta<T>> =
                self.rpc(name, json!({ "p_profile_id": profile, "p_since_event_id": since, "p_limit": limit }))?;
            let full = page.len() >= limit;
            since = page.iter().map(|d| d.event_id).max().unwrap_or(since);
            all.extend(page);
            if !full {
                return Ok(all);
            }
        }
    }

    // ---- Transport --------------------------------------------------------------------------------------

    fn rpc<T: DeserializeOwned>(&self, name: &str, body: Value) -> Result<T> {
        let url = format!("{}/rest/v1/rpc/{name}", base()?);
        let token = self.token()?;
        let safe = name.starts_with("sync_pull_") || name.starts_with("sync_get_");
        let answer = if safe {
            self.send_with_fallback("POST", &url, Some(body), &token)?
        } else {
            self.send("POST", &url, Some(body), Some(&token))?
        };
        serde_json::from_value(answer).with_context(|| format!("reading {name}"))
    }

    fn rpc_anon<T: DeserializeOwned>(&self, name: &str, body: Value) -> Result<T> {
        let url = format!("{}/rest/v1/rpc/{name}", base()?);
        let answer = self.send("POST", &url, Some(body), None)?;
        serde_json::from_value(answer).with_context(|| format!("reading {name}"))
    }

    /// A read that may go to the second server when the first is down, and wait out a rate limit once.
    fn send_with_fallback(&self, method: &str, url: &str, body: Option<Value>, token: &str) -> Result<Value> {
        match self.send(method, url, body.clone(), Some(token)) {
            Ok(v) => Ok(v),
            Err(error) => {
                let text = format!("{error:#}");
                if let Some(wait) = text.strip_prefix("rate limited:").and_then(|s| s.trim().parse::<u64>().ok()) {
                    std::thread::sleep(Duration::from_secs(wait.min(30)));
                    return self.send(method, url, body, Some(token));
                }
                let down = text.contains("answered 50") || text.contains("answered 52") || text.contains("reaching");
                match (down, URL, FALLBACK_URL) {
                    (true, Some(primary), Some(fallback)) if !fallback.is_empty() => {
                        let other = url.replacen(primary.trim_end_matches('/'), fallback.trim_end_matches('/'), 1);
                        self.send(method, &other, body, Some(token))
                    }
                    _ => Err(error),
                }
            }
        }
    }

    fn send(&self, method: &str, url: &str, body: Option<Value>, bearer: Option<&str>) -> Result<Value> {
        let anon = key()?;
        let bearer = bearer.unwrap_or(anon);
        let agent = net::agent();
        let mut response = match (method, body) {
            ("GET", _) => agent
                .get(url)
                .header("apikey", anon)
                .header("Authorization", &format!("Bearer {bearer}"))
                .header("User-Agent", USER_AGENT)
                .header("Accept", "application/json")
                .call(),
            (_, body) => agent
                .post(url)
                .header("apikey", anon)
                .header("Authorization", &format!("Bearer {bearer}"))
                .header("User-Agent", USER_AGENT)
                .header("Accept", "application/json")
                .content_type("application/json")
                .send(body.unwrap_or(Value::Null).to_string()),
        }
        .with_context(|| format!("reaching {}", net::host(url)))?;
        let status = response.status().as_u16();
        let retry_after =
            response.headers().get("retry-after").and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<u64>().ok());
        let text = response.body_mut().with_config().limit(32 * 1024 * 1024).read_to_string().unwrap_or_default();
        if status == 429 {
            bail!("rate limited: {}", retry_after.unwrap_or(1));
        }
        if !(200..300).contains(&status) {
            let message = serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|v| {
                    ["msg", "message", "error_description", "error"]
                        .iter()
                        .find_map(|k| v[*k].as_str().map(str::to_string))
                })
                .unwrap_or_else(|| text.chars().take(200).collect());
            bail!("{} answered {status}: {message}", net::host(url));
        }
        if text.trim().is_empty() {
            return Ok(Value::Null);
        }
        Ok(serde_json::from_str(&text).unwrap_or(Value::String(text)))
    }
}

fn session_from(v: &Value) -> Result<Session> {
    let access_token = v["access_token"].as_str().ok_or_else(|| anyhow!("no access token in the answer"))?.to_string();
    let refresh_token = v["refresh_token"].as_str().ok_or_else(|| anyhow!("no refresh token in the answer"))?.to_string();
    let expires_at = v["expires_at"].as_u64().unwrap_or_else(|| now() + v["expires_in"].as_u64().unwrap_or(3600));
    Ok(Session {
        access_token,
        refresh_token,
        expires_at,
        user_id: v["user"]["id"].as_str().unwrap_or("").to_string(),
        email: v["user"]["email"].as_str().map(str::to_string),
    })
}

fn first(v: &Value) -> Option<&Value> {
    match v {
        Value::Array(items) => items.first(),
        Value::Object(_) => Some(v),
        _ => None,
    }
}

fn as_i64(v: &Value) -> i64 {
    match v {
        Value::Number(n) => n.as_i64().unwrap_or(0),
        Value::String(s) => s.parse().unwrap_or(0),
        Value::Array(items) => items.first().map(as_i64).unwrap_or(0),
        Value::Object(map) => map.values().next().map(as_i64).unwrap_or(0),
        _ => 0,
    }
}

fn hostname() -> String {
    if cfg!(windows) {
        return std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Windows PC".into());
    }
    std::process::Command::new("scutil")
        .args(["--get", "ComputerName"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Mac".into())
}

/// Epoch milliseconds, also from the compact `yyyyMMddHHmmss` some rows carry.
fn epoch_ms<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<i64>, D::Error> {
    let v = Value::deserialize(d)?;
    let n = match v {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.parse::<i64>().ok(),
        _ => None,
    };
    Ok(n.map(|n| {
        if (19_000_101_000_000..30_000_101_000_000).contains(&n) {
            let s = n.to_string();
            let p = |a: usize, b: usize| s[a..b].parse::<i64>().unwrap_or(0);
            days_from_civil(p(0, 4), p(4, 6), p(6, 8)) * 86_400_000 + p(8, 10) * 3_600_000 + p(10, 12) * 60_000 + p(12, 14) * 1000
        } else if n < 10_000_000_000 {
            n * 1000
        } else {
            n
        }
    }))
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    /// What the profile's settings blob holds about posters (keys, and values with anything key-like hidden).
    #[test]
    #[ignore]
    fn live_settings() {
        let account = super::Account::load();
        let blob: serde_json::Value = account
            .rpc("sync_pull_profile_settings_blob", serde_json::json!({ "p_profile_id": 1, "p_platform": "desktop" }))
            .unwrap();
        let features = &blob[0]["settings_json"]["features"];
        let keys: Vec<&String> = features.as_object().map(|o| o.keys().collect()).unwrap_or_default();
        println!("features: {keys:?}");
        for (k, v) in features.as_object().into_iter().flatten() {
            if k == "player_settings" {
                println!("player_settings = {}", v.to_string().chars().take(3000).collect::<String>());
            }
            if k.contains("poster") || k.contains("rating") {
                let shown = v.to_string();
                let masked: String = shown
                    .split('/')
                    .map(|part| if part.len() > 20 && !part.contains('.') { "<hidden>".to_string() } else { part.to_string() })
                    .collect::<Vec<_>>()
                    .join("/");
                println!("{k} = {}", masked.chars().take(400).collect::<String>());
            }
        }
    }

    /// Asks the live backend for a sign-in code: `cargo test live_link -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live_link() {
        let account = super::Account::load();
        let started = std::time::Instant::now();
        let link = account.start_link();
        println!("{:?} after {:?}", link.as_ref().map(|l| l.user_code.clone()), started.elapsed());
        assert!(link.is_ok());
    }
}
