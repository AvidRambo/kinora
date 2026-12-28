//! Plays a torrent's file while it downloads, for the streams an addon gives as a torrent and not as a link. Nothing of
//! it runs until such a stream is played: each has its own session, which ends with the player, and what it downloaded
//! is deleted. mpv reads the file straight from here (mpv::Source).
//!
//! Torrents are asked about once before the first one (`allowed`): the others sharing a file see this computer's IP
//! address, and are sent the parts of it already here.

use std::{
    num::NonZeroU32,
    path::{Component, Path, PathBuf},
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, anyhow, bail, ensure};
use librqbit::{
    AddTorrent, AddTorrentOptions, AddTorrentResponse, DhtSessionConfig, ManagedTorrent, Session, SessionOptions, limits::LimitsConfig,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncSeek, AsyncSeekExt},
    runtime::Runtime,
    sync::watch,
    task::JoinHandle,
};

use crate::{account, addon::Stream, mpv, net};

/// How long to look for someone who has the torrent.
const FIND: Duration = Duration::from_secs(60);
/// The most sent to others, in bytes a second: sharing back keeps a torrent alive, and must not fill a home's line.
const UPLOAD: u32 = 512 * 1024;
/// Where looking starts: well-known doors to the directory of who shares what, any one of which is enough.
const DIRECTORY: [&str; 4] =
    ["dht.transmissionbt.com:6881", "dht.libtorrent.org:25401", "router.bittorrent.com:6881", "router.utorrent.com:6881"];
/// Disk space left alone.
const SPARE: u64 = 2 << 30;
const VIDEO: [&str; 12] = ["mkv", "mp4", "avi", "m4v", "mov", "ts", "m2ts", "webm", "wmv", "mpg", "mpeg", "flv"];

/// Whether torrents may be played on this computer: asked once, and changed in Settings.
pub fn allowed() -> bool {
    allowed_path().exists()
}

pub fn allow(on: bool) {
    let result = if on { std::fs::write(allowed_path(), "on") } else { std::fs::remove_file(allowed_path()) };
    if let Err(error) = result {
        log::warn!("torrents: the choice was not saved: {error}");
    }
}

fn allowed_path() -> PathBuf {
    account::data_dir().join("torrents")
}

/// Where a torrent's file is while it plays.
fn folder() -> PathBuf {
    let name = if cfg!(debug_assertions) { "Kinora Dev" } else { "Kinora" };
    dirs::cache_dir().unwrap_or_else(std::env::temp_dir).join(name).join("torrents")
}

/// Deletes what an earlier run left behind (quit or stopped in the middle of a movie).
pub fn clean() {
    let left: Vec<PathBuf> = std::fs::read_dir(folder()).into_iter().flatten().flatten().map(|e| e.path()).collect();
    if !left.is_empty() {
        std::thread::spawn(move || left.iter().for_each(|dir| drop(std::fs::remove_dir_all(dir))));
    }
}

fn runtime() -> &'static Runtime {
    static RUNTIME: OnceLock<Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_name("torrent").enable_all().build().expect("threads for torrents")
    })
}

/// A torrent being played. Dropped, it stops, and its file is deleted.
pub struct Torrent {
    handle: Arc<ManagedTorrent>,
    file: usize,
    _running: Running,
}

/// The session and its folder, taken down together however far it got.
struct Running {
    session: Arc<Session>,
    folder: PathBuf,
}

impl Drop for Running {
    fn drop(&mut self) {
        let (session, folder) = (self.session.clone(), std::mem::take(&mut self.folder));
        runtime().spawn(async move {
            session.stop().await;
            drop(session);
            // Windows keeps a file while anything has it open: tried again until it lets go.
            for _ in 0..10 {
                if std::fs::remove_dir_all(&folder).is_ok() || !folder.exists() {
                    return;
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
            log::warn!("torrents: a download was not deleted; it goes the next time Kinora starts");
        });
    }
}

/// Finds who shares a stream's torrent, chooses its file and starts it. Dropped before it is done, it stops.
pub async fn open(stream: Stream) -> Result<Torrent> {
    struct Stop(JoinHandle<Result<Torrent>>);
    impl Drop for Stop {
        fn drop(&mut self) {
            self.0.abort();
        }
    }
    let mut task = Stop(runtime().spawn(start(stream)));
    (&mut task.0).await.context("This stream did not play. Try another one.")?
}

async fn start(stream: Stream) -> Result<Torrent> {
    const FAILED: &str = "This stream did not play. Try another one.";
    let began = Instant::now();
    let magnet = magnet(&stream).context(FAILED)?;
    let folder = folder().join(account::now_ms().to_string());
    std::fs::create_dir_all(&folder).context(FAILED)?;
    let session = Session::new_with_opts(
        folder.clone(),
        SessionOptions {
            // Nothing kept between movies, nothing announced on the home network, and no port open to the outside.
            dht: Some(DhtSessionConfig { persistence: None, bootstrap_addrs: Some(DIRECTORY.map(String::from).to_vec()), ..Default::default() }),
            disable_local_service_discovery: true,
            ratelimits: LimitsConfig { upload_bps: NonZeroU32::new(UPLOAD), download_bps: None },
            client_name_and_version: Some(concat!("Kinora ", env!("CARGO_PKG_VERSION")).into()),
            ..Default::default()
        },
    )
    .await
    .context("Torrents did not start. Check your connection and try again.")?;
    let running = Running { session: session.clone(), folder: folder.clone() };
    let ready = began.elapsed();

    // First only what is in it, from whoever has it; then the one file.
    let list = AddTorrentOptions { list_only: true, ..Default::default() };
    let listed = tokio::time::timeout(FIND, session.add_torrent(AddTorrent::from_url(magnet), Some(list)))
        .await
        .map_err(|_| anyhow!("Nobody is sharing this stream right now. Try another one."))?
        .context("Nobody is sharing this stream right now. Try another one.")?;
    let AddTorrentResponse::ListOnly(listed) = listed else { bail!(FAILED) };
    log::info!("torrents: started in {ready:.1?}, found at {:.1?} from {} addresses", began.elapsed(), listed.seen_peers.len());
    let mut files: Vec<(String, u64)> = Vec::new();
    for file in listed.info.iter_file_details() {
        let path = file.filename.to_pathbuf();
        // The names come from strangers: none may lead out of the folder ("C:" does, on Windows).
        ensure!(path.components().all(|c| matches!(c, Component::Normal(_))), FAILED);
        files.push((path.file_name().unwrap_or_default().to_string_lossy().into_owned(), file.len));
    }
    let file = pick(&files, stream.file_idx, stream.hints.filename.as_deref()).context("There is no video in this torrent. Try another one.")?;
    let size = files[file].1;
    if let Some(free) = free_space(&folder)
        && size + SPARE > free
    {
        bail!("This one takes {} while it plays, and this computer has {} free. Try a smaller one.", gigabytes(size), gigabytes(free));
    }
    let options = AddTorrentOptions {
        only_files: Some(vec![file]),
        overwrite: true,
        initial_peers: Some(listed.seen_peers),
        output_folder: Some(folder.to_string_lossy().into_owned()),
        ..Default::default()
    };
    let added = session.add_torrent(AddTorrent::from_bytes(listed.torrent_bytes), Some(options)).await.context(FAILED)?;
    let handle = added.into_handle().context(FAILED)?;
    handle.wait_until_initialized().await.context(FAILED)?;
    Ok(Torrent { handle, file, _running: running })
}

impl Torrent {
    /// How fast it comes, in MB a second, and from how many people.
    pub fn speed(&self) -> (f64, usize) {
        self.handle.stats().live.map(|l| (l.download_speed.mbps, l.snapshot.peer_stats.live as usize)).unwrap_or_default()
    }

    /// What mpv opens to read the file.
    pub fn opener(&self) -> mpv::Open {
        let (handle, file) = (self.handle.clone(), self.file);
        Box::new(move || {
            let stream = match runtime().block_on(handle.clone().stream(file)) {
                Ok(stream) => stream,
                Err(error) => {
                    log::warn!("torrents: {error:#}");
                    return None;
                }
            };
            let (cancel, cancelled) = watch::channel(false);
            Some((Box::new(Reading { size: stream.len(), stream, cancelled }), Box::new(move || {
                let _ = cancel.send_replace(true);
            })))
        })
    }
}

/// The file, read in order or from anywhere: a part that is not here yet is fetched next, and waited for.
struct Reading<S> {
    stream: S,
    size: u64,
    cancelled: watch::Receiver<bool>,
}

impl<S: AsyncRead + AsyncSeek + Unpin + Send> mpv::Source for Reading<S> {
    fn read(&mut self, buf: &mut [u8]) -> Option<usize> {
        let Reading { stream, cancelled, .. } = self;
        runtime().block_on(async {
            tokio::select! {
                biased;
                _ = cancelled.wait_for(|c| *c) => None,
                read = stream.read(buf) => read.map_err(|error| log::warn!("torrents: {error:#}")).ok(),
            }
        })
    }

    fn seek(&mut self, to: u64) -> bool {
        runtime().block_on(self.stream.seek(std::io::SeekFrom::Start(to))).is_ok()
    }

    fn size(&self) -> u64 {
        self.size
    }
}

/// The torrent's magnet link: its hash, and the trackers the addon names ("tracker:udp://…" in `sources`).
fn magnet(stream: &Stream) -> Option<String> {
    let mut link = format!("magnet:?xt=urn:btih:{}", stream.torrent_hash()?);
    for tracker in stream.sources.iter().filter_map(|s| s.strip_prefix("tracker:")) {
        link.push_str("&tr=");
        link.push_str(&net::encode(tracker));
    }
    Some(link)
}

/// Which of a torrent's files to play: the one the addon points at, by number or by name, else the biggest video.
fn pick(files: &[(String, u64)], index: Option<usize>, name: Option<&str>) -> Option<usize> {
    let video = |name: &str| Path::new(name).extension().is_some_and(|e| VIDEO.iter().any(|v| e.eq_ignore_ascii_case(v)));
    index
        .filter(|i| files.get(*i).is_some_and(|f| video(&f.0)))
        .or_else(|| name.and_then(|n| files.iter().position(|f| f.0 == n && video(&f.0))))
        .or_else(|| files.iter().enumerate().filter(|(_, f)| video(&f.0)).max_by_key(|(_, f)| f.1).map(|(i, _)| i))
}

fn gigabytes(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / 1e9)
}

#[cfg(unix)]
fn free_space(path: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: the path lives through the call, and the struct is read only when the call filled it.
    let stat = unsafe { (libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) == 0).then(|| stat.assume_init()) }?;
    Some(stat.f_bavail as u64 * stat.f_frsize as u64)
}

#[cfg(windows)]
fn free_space(path: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    let path: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let mut free = 0u64;
    // SAFETY: a null-terminated path and a number that live through the call; the other two results are not asked for.
    let done = unsafe {
        windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(path.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut())
    };
    (done != 0).then_some(free)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(names: &[(&str, u64)]) -> Vec<(String, u64)> {
        names.iter().map(|(n, s)| (n.to_string(), *s)).collect()
    }

    #[test]
    fn picks_the_file_the_addon_means() {
        let pack = files(&[("read me.txt", 1), ("Show E01.mkv", 700), ("Show E02.mkv", 900), ("Show E03.MKV", 800)]);
        assert_eq!(pick(&pack, Some(1), None), Some(1));
        assert_eq!(pick(&pack, None, Some("Show E03.MKV")), Some(3));
        // A number that is no video, or past the end, is not trusted.
        assert_eq!(pick(&pack, Some(0), Some("Show E01.mkv")), Some(1));
        assert_eq!(pick(&pack, Some(9), None), Some(2));
        assert_eq!(pick(&files(&[("setup.exe", 5)]), Some(0), None), None);
    }

    #[test]
    fn reads_a_torrent_stream() {
        let json = r#"{"name":"Addon","infoHash":"08ADA5A7A6183AAE1E09D831DF6748D566095A10","fileIdx":5,
            "sources":["tracker:udp://tracker.example:80/announce","dht:08ada5a7a6183aae1e09d831df6748d566095a10"]}"#;
        let stream: Stream = serde_json::from_str(json).unwrap();
        assert!(stream.is_torrent() && stream.is_playable());
        assert_eq!(stream.file_idx, Some(5));
        assert_eq!(
            magnet(&stream).unwrap(),
            "magnet:?xt=urn:btih:08ada5a7a6183aae1e09d831df6748d566095a10&tr=udp%3A%2F%2Ftracker.example%3A80%2Fannounce"
        );
        // With a link too, the link is played.
        let both: Stream = serde_json::from_str(r#"{"url":"https://a.example/x.mkv","infoHash":"08ada5a7a6183aae1e09d831df6748d566095a10","fileIdx":null}"#).unwrap();
        assert!(both.is_playable() && !both.is_torrent());
        let neither: Stream = serde_json::from_str(r#"{"externalUrl":"https://a.example","infoHash":"no"}"#).unwrap();
        assert!(!neither.is_playable());
    }

    /// Sintel (Blender Foundation, Creative Commons), from the people sharing it: its start, and a part near its end.
    /// `cargo test live_torrent -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_torrent() {
        let stream = Stream { info_hash: Some("08ada5a7a6183aae1e09d831df6748d566095a10".into()), ..Default::default() };
        let began = std::time::Instant::now();
        let torrent = futures::executor::block_on(open(stream)).unwrap();
        println!("found in {:.1?}: file {} of {}", began.elapsed(), torrent.file, torrent.handle.name().unwrap_or_default());
        let (mut source, cancel) = torrent.opener()().unwrap();
        let mut buf = vec![0u8; 64 * 1024];
        let n = source.read(&mut buf).unwrap();
        println!("first {n} bytes at {:.1?}, of {}", began.elapsed(), source.size());
        assert!(n > 0 && &buf[4..8] == b"ftyp");
        assert!(source.seek(source.size() - 100_000));
        assert!(source.read(&mut buf).unwrap() > 0);
        println!("near the end at {:.1?}, {:?}", began.elapsed(), torrent.speed());
        cancel();
        assert!(source.read(&mut buf).is_none());
        let folder = torrent._running.folder.clone();
        assert!(folder.exists());
        drop((source, torrent));
        std::thread::sleep(Duration::from_secs(4));
        assert!(!folder.exists(), "what it downloaded is deleted");
    }
}
