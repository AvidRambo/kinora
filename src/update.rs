//! Kinora keeps itself up to date. Every few hours it reads the newest release's update.json, which must carry
//! Kinora's signature; when that names a newer version, the download for this computer comes in the background and is
//! checked against the size and SHA-256 the signed file gives for it. It goes in place on Restart to update, or when
//! Kinora quits. A development copy, or one that cannot replace itself (opened from the disk image, say), says so.

use std::{
    fs,
    io::{Read as _, Write as _},
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use anyhow::{Context as _, Result, ensure};
use ed25519_dalek::{Signature, VerifyingKey};
use gpui::{App, AppContext as _, Context, Entity, Global, Task};
use serde::Deserialize;
use sha2::{Digest, Sha256};

/// The newest release's update.json (script/release writes it, and its signature beside it).
const FEED: &str = "https://github.com/AvidRambo/kinora/releases/latest/download/update.json";
/// The public half of the key releases are signed with (src/bin/kinora-sign.rs).
const PUBLIC_KEY: &str = "93d631ec95419f40cae6d3db328a98c58e67cc459b9cd1cf7e966c2863864959";
const FIRST_CHECK: Duration = Duration::from_secs(15);
const EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// How long "Updated to …" shows after an update.
const UPDATED_NOTICE: Duration = Duration::from_secs(45);

#[derive(Deserialize)]
struct Feed {
    version: String,
    #[serde(default)]
    mac: Option<Asset>,
    #[serde(default)]
    windows: Option<Asset>,
}

#[derive(Clone, Deserialize)]
struct Asset {
    url: String,
    sha256: String,
    size: u64,
}

#[derive(Clone, PartialEq)]
pub enum State {
    Idle,
    Checking,
    UpToDate,
    Downloading { version: String },
    Ready { version: String },
    Failed(String),
    /// This copy does not replace itself, and why.
    Unsupported(String),
}

pub struct Updater {
    pub state: State,
    /// Downloaded and unpacked: the new Kinora.app (Mac) or Kinora folder (Windows), waiting to go in place.
    staged: Option<PathBuf>,
    installed: bool,
    received: Arc<AtomicU64>,
    total: u64,
    /// The version this copy was updated from, while "Updated to …" shows.
    pub updated_from: Option<String>,
    _checks: Task<()>,
    _quit: gpui::Subscription,
}

struct GlobalUpdater(Entity<Updater>);

impl Global for GlobalUpdater {}

pub fn init(cx: &mut App) {
    let updater = cx.new(Updater::new);
    cx.set_global(GlobalUpdater(updater));
}

pub fn updater(cx: &App) -> Entity<Updater> {
    cx.global::<GlobalUpdater>().0.clone()
}

pub fn current() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// The page that says what a version brought.
pub fn notes_url(version: &str) -> String {
    format!("https://github.com/AvidRambo/kinora/releases/tag/v{version}")
}

impl Updater {
    fn new(cx: &mut Context<Self>) -> Self {
        clean_up();
        let updated_from = note_version();
        let checks = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FIRST_CHECK).await;
            loop {
                if this.update(cx, |this, cx| this.check(cx)).is_err() {
                    return;
                }
                cx.background_executor().timer(EVERY).await;
            }
        });
        if updated_from.is_some() {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(UPDATED_NOTICE).await;
                let _ = this.update(cx, |this, cx| this.dismiss_updated(cx));
            })
            .detach();
        }
        // Quitting with an update downloaded puts it in place, for the next time Kinora opens.
        let quit = cx.on_app_quit(|this, _| {
            if let Err(error) = this.install() {
                log::warn!("update on quit: {error:#}");
            }
            async {}
        });
        Updater {
            state: State::Idle,
            staged: None,
            installed: false,
            received: Arc::new(AtomicU64::new(0)),
            total: 0,
            updated_from,
            _checks: checks,
            _quit: quit,
        }
    }

    /// How much of the download is here, 0 to 1.
    pub fn progress(&self) -> f32 {
        if self.total == 0 { 0. } else { (self.received.load(Ordering::Relaxed) as f64 / self.total as f64).min(1.) as f32 }
    }

    pub fn dismiss_updated(&mut self, cx: &mut Context<Self>) {
        if self.updated_from.take().is_some() {
            cx.notify();
        }
    }

    /// Asks for the newest release, and downloads it when it is newer than this copy.
    pub fn check(&mut self, cx: &mut Context<Self>) {
        if matches!(self.state, State::Checking | State::Downloading { .. } | State::Ready { .. }) {
            return;
        }
        if let Err(why) = location() {
            self.state = State::Unsupported(why);
            cx.notify();
            return;
        }
        self.state = State::Checking;
        cx.notify();
        let received = self.received.clone();
        cx.spawn(async move |this, cx| {
            let (version, asset) = match cx.background_spawn(async move { newer() }).await {
                Ok(Some(found)) => found,
                Ok(None) => {
                    let _ = this.update(cx, |this, cx| {
                        this.state = State::UpToDate;
                        cx.notify();
                    });
                    return;
                }
                Err(error) => {
                    log::warn!("checking for updates: {error:#}");
                    let _ = this.update(cx, |this, cx| {
                        this.state = State::Failed(format!("{error:#}"));
                        cx.notify();
                    });
                    return;
                }
            };
            received.store(0, Ordering::Relaxed);
            let _ = this.update(cx, |this, cx| {
                this.state = State::Downloading { version: version.clone() };
                this.total = asset.size;
                cx.notify();
            });
            // The progress, redrawn while the download runs.
            let ticker = cx.spawn({
                let this = this.clone();
                async move |cx| {
                    loop {
                        cx.background_executor().timer(Duration::from_millis(300)).await;
                        if this.update(cx, |_, cx| cx.notify()).is_err() {
                            return;
                        }
                    }
                }
            });
            let result = cx
                .background_spawn({
                    let version = version.clone();
                    async move { fetch_and_unpack(&version, &asset, &received) }
                })
                .await;
            drop(ticker);
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(staged) => {
                        this.staged = Some(staged);
                        this.state = State::Ready { version };
                    }
                    Err(error) => {
                        log::warn!("downloading the update: {error:#}");
                        this.state = State::Failed(format!("{error:#}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Puts the update in place and opens the new version.
    pub fn restart(&mut self, cx: &mut Context<Self>) {
        match self.install() {
            Ok(()) => cx.restart(),
            Err(error) => {
                log::warn!("installing the update: {error:#}");
                self.state = State::Failed(format!("{error:#}"));
                cx.notify();
            }
        }
    }

    fn install(&mut self) -> Result<()> {
        if self.installed {
            return Ok(());
        }
        let Some(staged) = self.staged.clone() else { return Ok(()) };
        let place = location().map_err(anyhow::Error::msg)?;
        put_in_place(&staged, &place)?;
        self.installed = true;
        let _ = fs::remove_dir_all(updates_dir());
        Ok(())
    }
}

/// The newest release, when it is newer than this copy and has a download for this computer.
fn newer() -> Result<Option<(String, Asset)>> {
    let feed_url = std::env::var("KINORA_UPDATE_FEED").unwrap_or_else(|_| FEED.to_string());
    let body = crate::net::get_bytes(&feed_url)?;
    let signature = crate::net::get_bytes(&format!("{feed_url}.sig"))?;
    verify(&body, &signature).map_err(|_| anyhow::anyhow!("the update isn't signed by Kinora"))?;
    let feed: Feed = serde_json::from_slice(&body).context("reading the update")?;
    if !is_newer(&feed.version, current()) {
        return Ok(None);
    }
    let asset = if cfg!(target_os = "macos") {
        feed.mac
    } else if cfg!(windows) {
        feed.windows
    } else {
        None
    };
    Ok(asset.map(|asset| (feed.version, asset)))
}

fn verify(body: &[u8], signature: &[u8]) -> Result<()> {
    let key: [u8; 32] = unhex(PUBLIC_KEY)?.try_into().map_err(|_| anyhow::anyhow!("the key is not 32 bytes"))?;
    let key = VerifyingKey::from_bytes(&key)?;
    let signature: [u8; 64] =
        unhex(std::str::from_utf8(signature)?.trim())?.try_into().map_err(|_| anyhow::anyhow!("the signature is not 64 bytes"))?;
    key.verify_strict(body, &Signature::from_bytes(&signature))?;
    Ok(())
}

/// Whether version `a` comes after `b` ("0.5.10" after "0.5.9").
fn is_newer(a: &str, b: &str) -> bool {
    let parts = |v: &str| -> Vec<u64> { v.split('-').next().unwrap_or(v).split('.').map(|p| p.parse().unwrap_or(0)).collect() };
    parts(a) > parts(b)
}

fn updates_dir() -> PathBuf {
    crate::account::data_dir().join("updates")
}

fn fetch_and_unpack(version: &str, asset: &Asset, received: &AtomicU64) -> Result<PathBuf> {
    let dir = updates_dir();
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir)?;
    let archive = dir.join(format!("Kinora-{version}.zip"));
    download(asset, &archive, received)?;
    let unpacked = dir.join("unpacked");
    fs::create_dir_all(&unpacked)?;
    unpack(&archive, &unpacked)?;
    let _ = fs::remove_file(&archive);
    staged(&unpacked, version)
}

/// The download, written to `to` as it comes; it must be the size and SHA-256 the signed update gives.
fn download(asset: &Asset, to: &Path, received: &AtomicU64) -> Result<()> {
    let host = crate::net::host(&asset.url).to_string();
    let mut response = crate::net::agent()
        .get(&asset.url)
        .config()
        .timeout_global(Some(Duration::from_secs(60 * 60)))
        .build()
        .call()
        .with_context(|| format!("reaching {host}"))?;
    let status = response.status();
    ensure!(status.is_success(), "{host} answered {}", status.as_u16());
    let mut reader = response.body_mut().with_config().limit(asset.size + 1).reader();
    let mut file = fs::File::create(to)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 256 * 1024];
    let mut total = 0u64;
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        file.write_all(&buffer[..read])?;
        hasher.update(&buffer[..read]);
        total += read as u64;
        received.store(total, Ordering::Relaxed);
    }
    file.flush()?;
    ensure!(total == asset.size, "the download stopped short ({total} of {} bytes)", asset.size);
    ensure!(hex(&hasher.finalize()).eq_ignore_ascii_case(asset.sha256.trim()), "the download doesn't match the signed update");
    Ok(())
}

#[cfg(target_os = "macos")]
fn unpack(archive: &Path, into: &Path) -> Result<()> {
    // ditto keeps the bundle as it was packed: its links, permissions and signature.
    let status = Command::new("/usr/bin/ditto").arg("-x").arg("-k").arg(archive).arg(into).status()?;
    ensure!(status.success(), "unpacking the update failed");
    Ok(())
}

#[cfg(windows)]
fn unpack(archive: &Path, into: &Path) -> Result<()> {
    use std::os::windows::process::CommandExt as _;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    // Windows' own tar (since Windows 10) reads zips.
    let system = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let status = Command::new(system.join("System32").join("tar.exe"))
        .arg("-xf")
        .arg(archive)
        .arg("-C")
        .arg(into)
        .creation_flags(CREATE_NO_WINDOW)
        .status()?;
    ensure!(status.success(), "unpacking the update failed");
    Ok(())
}

#[cfg(not(any(target_os = "macos", windows)))]
fn unpack(_: &Path, _: &Path) -> Result<()> {
    anyhow::bail!("updates come to the Mac and Windows versions")
}

/// What was unpacked, checked to be the version the update names.
fn staged(unpacked: &Path, version: &str) -> Result<PathBuf> {
    if cfg!(target_os = "macos") {
        let app = unpacked.join("Kinora.app");
        let plist = fs::read_to_string(app.join("Contents/Info.plist")).context("the update has no Kinora.app")?;
        ensure!(
            plist.contains(&format!("<key>CFBundleShortVersionString</key><string>{version}</string>")),
            "the update's app is not Kinora {version}"
        );
        ensure!(app.join("Contents/MacOS/Kinora").is_file(), "the update's app is incomplete");
        Ok(app)
    } else {
        let folder = unpacked.join("Kinora");
        ensure!(folder.join("Kinora.exe").is_file(), "the update has no Kinora.exe");
        Ok(folder)
    }
}

/// Where this copy lives, which an update replaces: the app bundle on the Mac, Kinora.exe's folder on Windows.
fn location() -> Result<PathBuf, String> {
    if cfg!(debug_assertions) && std::env::var_os("KINORA_UPDATE_FEED").is_none() {
        return Err("This development copy doesn't update itself.".into());
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    place_of(&exe)
}

#[cfg(target_os = "macos")]
fn place_of(exe: &Path) -> Result<PathBuf, String> {
    let app = exe
        .ancestors()
        .nth(3)
        .filter(|p| p.extension().is_some_and(|e| e == "app"))
        .ok_or_else(|| "Kinora updates itself when it runs as an app.".to_string())?;
    let path = app.to_string_lossy();
    // Opened from the disk image, or from where macOS runs a downloaded app it hasn't let out yet: both read-only.
    if path.contains("/AppTranslocation/") || path.starts_with("/Volumes/") {
        return Err("Move Kinora to your Applications folder to get updates.".into());
    }
    Ok(app.to_path_buf())
}

#[cfg(windows)]
fn place_of(exe: &Path) -> Result<PathBuf, String> {
    exe.parent().map(Path::to_path_buf).ok_or_else(|| "Kinora.exe has no folder".to_string())
}

#[cfg(not(any(target_os = "macos", windows)))]
fn place_of(_: &Path) -> Result<PathBuf, String> {
    Err("Updates come to the Mac and Windows versions.".into())
}

/// The new Kinora.app takes the old one's place: moved in beside it, then the two names swapped, so a failure
/// half way leaves the old app as it was. The running copy's files can go: macOS keeps what is open until it exits.
#[cfg(target_os = "macos")]
fn put_in_place(staged: &Path, app: &Path) -> Result<()> {
    let parent = app.parent().context("the app has no folder")?;
    let incoming = parent.join(".Kinora-incoming.app");
    let outgoing = parent.join(".Kinora-outgoing.app");
    let _ = fs::remove_dir_all(&incoming);
    let _ = fs::remove_dir_all(&outgoing);
    if fs::rename(staged, &incoming).is_err() {
        let status = Command::new("/usr/bin/ditto").arg(staged).arg(&incoming).status()?;
        if !status.success() {
            let _ = fs::remove_dir_all(&incoming);
            anyhow::bail!("Kinora can't write to {}", parent.display());
        }
    }
    if let Err(error) = fs::rename(app, &outgoing) {
        let _ = fs::remove_dir_all(&incoming);
        return Err(error).with_context(|| format!("Kinora can't replace itself in {}", parent.display()));
    }
    if let Err(error) = fs::rename(&incoming, app) {
        let _ = fs::rename(&outgoing, app);
        return Err(error).with_context(|| format!("Kinora can't replace itself in {}", parent.display()));
    }
    let _ = fs::remove_dir_all(&outgoing);
    // So Finder and Launch Services read the new version.
    let _ = Command::new("/usr/bin/touch").arg(app).status();
    Ok(())
}

/// Each new file takes its place; the one it replaces is renamed aside first (Windows lets a running program's files
/// be renamed, not overwritten) and removed the next time Kinora opens. A failure puts back what was set aside.
#[cfg(windows)]
fn put_in_place(staged: &Path, dir: &Path) -> Result<()> {
    let mut files = Vec::new();
    collect(staged, Path::new(""), &mut files)?;
    let mut set_aside: Vec<(PathBuf, PathBuf)> = Vec::new();
    let result = (|| -> Result<()> {
        for relative in &files {
            let to = dir.join(relative);
            if let Some(parent) = to.parent() {
                fs::create_dir_all(parent)?;
            }
            if to.exists() {
                let aside = aside(&to);
                let _ = fs::remove_file(&aside);
                fs::rename(&to, &aside).with_context(|| format!("Kinora can't replace {}", to.display()))?;
                set_aside.push((to.clone(), aside));
            }
            fs::copy(staged.join(relative), &to).with_context(|| format!("Kinora can't write {}", to.display()))?;
        }
        Ok(())
    })();
    if result.is_err() {
        for (to, aside) in set_aside.iter().rev() {
            let _ = fs::remove_file(to);
            let _ = fs::rename(aside, to);
        }
    }
    result
}

#[cfg(windows)]
fn collect(root: &Path, relative: &Path, files: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(root.join(relative))? {
        let entry = entry?;
        let path = relative.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            collect(root, &path, files)?;
        } else {
            files.push(path);
        }
    }
    Ok(())
}

#[cfg(windows)]
fn aside(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".old");
    PathBuf::from(name)
}

#[cfg(not(any(target_os = "macos", windows)))]
fn put_in_place(_: &Path, _: &Path) -> Result<()> {
    anyhow::bail!("updates come to the Mac and Windows versions")
}

/// What an update left behind: a download never put in place, and the old version's files.
fn clean_up() {
    let _ = fs::remove_dir_all(updates_dir());
    let Ok(place) = location() else { return };
    #[cfg(target_os = "macos")]
    if let Some(parent) = place.parent() {
        let _ = fs::remove_dir_all(parent.join(".Kinora-incoming.app"));
        let _ = fs::remove_dir_all(parent.join(".Kinora-outgoing.app"));
    }
    #[cfg(windows)]
    remove_set_aside(&place, 0);
    let _ = place;
}

#[cfg(windows)]
fn remove_set_aside(dir: &Path, depth: usize) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            if depth < 2 {
                remove_set_aside(&path, depth + 1);
            }
        } else if path.extension().is_some_and(|e| e == "old") {
            let _ = fs::remove_file(path);
        }
    }
}

/// Notes this version as the one that ran last; the one before, when this is newer (an update just happened).
fn note_version() -> Option<String> {
    let path = crate::account::data_dir().join("version");
    let before = fs::read_to_string(&path).ok().map(|s| s.trim().to_string());
    if before.as_deref() != Some(current()) {
        let _ = fs::write(&path, current());
    }
    before.filter(|b| is_newer(current(), b))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Result<Vec<u8>> {
    ensure!(text.len() % 2 == 0, "not hex");
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).context("not hex")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(is_newer("0.5.10", "0.5.9"));
        assert!(is_newer("0.6.0", "0.5.9"));
        assert!(!is_newer("0.5.4", "0.5.4"));
        assert!(!is_newer("0.5.3", "0.5.4"));
    }
}
