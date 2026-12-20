//! yt-dlp, which mpv uses to play trailers from YouTube. Not shipped in the app: the first trailer fetches the
//! official standalone build from yt-dlp's GitHub releases, checks it against the checksums published with it, and
//! keeps it in the app's folder. YouTube changes often and yt-dlp follows; a copy older than two weeks is fetched again.
//! A yt-dlp from Homebrew is used when there is one.

use std::{path::PathBuf, time::Duration};

use anyhow::{Context as _, Result, bail};

#[cfg(windows)]
const BINARY: &str = "yt-dlp.exe";
#[cfg(not(windows))]
const BINARY: &str = "yt-dlp_macos";
const RELEASE: &str = "https://github.com/yt-dlp/yt-dlp/releases/latest/download";
const STALE: Duration = Duration::from_secs(14 * 24 * 3600);

fn kept() -> PathBuf {
    crate::account::data_dir().join(if cfg!(windows) { "yt-dlp.exe" } else { "yt-dlp" })
}

/// A yt-dlp that can run now, if there is one, without fetching anything.
pub fn ready() -> Option<PathBuf> {
    let own = kept();
    let fresh = std::fs::metadata(&own).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age < STALE);
    if own.exists() && fresh {
        return Some(own);
    }
    ["/opt/homebrew/bin/yt-dlp", "/usr/local/bin/yt-dlp"].into_iter().map(PathBuf::from).find(|p| p.exists()).or(own.exists().then_some(own))
}

/// A yt-dlp, fetched first if needed. Blocks: call it off the main thread.
pub fn ensure() -> Result<PathBuf> {
    if let Some(path) = ready() {
        return Ok(path);
    }
    let bytes = crate::net::get_bytes(&format!("{RELEASE}/{BINARY}")).context("downloading yt-dlp")?;
    let sums = String::from_utf8(crate::net::get_bytes(&format!("{RELEASE}/SHA2-256SUMS"))?)?;
    let expected = sums
        .lines()
        .find_map(|line| line.split_once(char::is_whitespace).filter(|(_, name)| name.trim() == BINARY).map(|(sum, _)| sum.to_lowercase()))
        .context("yt-dlp's checksums do not list the macOS build")?;
    let temp = kept().with_extension("download");
    std::fs::write(&temp, &bytes)?;
    let actual: String = {
        use sha2::Digest as _;
        sha2::Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect()
    };
    if actual != expected {
        let _ = std::fs::remove_file(&temp);
        bail!("the downloaded yt-dlp does not match its published checksum");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(0o755))?;
    }
    std::fs::rename(&temp, kept())?;
    Ok(kept())
}
