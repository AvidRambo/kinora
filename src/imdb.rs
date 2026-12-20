//! IMDb ratings and vote counts for every title, from IMDb's own daily file (datasets.imdbws.com,
//! title.ratings.tsv.gz: about 9 MB, 1.75 million titles). Fetched at most once a day in the background, then kept as a
//! sorted file of fixed-size records (id, rating, votes) that lookups search on disk: no network while scrolling,
//! and next to nothing in memory. IMDb offers these files for personal, non-commercial use; each copy of Kinora
//! fetches them for its own user.

use std::{
    fs::File,
    io::Read as _,
    path::PathBuf,
    time::Duration,
};

use anyhow::{Context as _, Result};

const SOURCE: &str = "https://datasets.imdbws.com/title.ratings.tsv.gz";
const RECORD: usize = 9;
const STALE: Duration = Duration::from_secs(24 * 3600);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rating {
    /// Tenths: 75 is 7.5.
    pub tenths: u8,
    pub votes: u32,
}

impl Rating {
    /// A rating as an addon writes it ("7.5"), with its votes unknown.
    pub fn from_text(text: &str) -> Option<Rating> {
        let value: f32 = text.trim().parse().ok()?;
        (value > 0.).then(|| Rating { tenths: (value * 10.).round().clamp(0., 100.) as u8, votes: 0 })
    }

    pub fn score(&self) -> String {
        format!("{}.{}", self.tenths / 10, self.tenths % 10)
    }

    /// 842, 12k, 1.2M.
    pub fn votes_short(&self) -> String {
        let v = self.votes;
        if v < 1000 {
            v.to_string()
        } else if v < 10_000 {
            let k = v as f32 / 1000.;
            let s = format!("{k:.1}");
            format!("{}k", s.trim_end_matches(".0"))
        } else if v < 1_000_000 {
            format!("{}k", v / 1000)
        } else {
            let m = v as f32 / 1_000_000.;
            let s = format!("{m:.1}");
            format!("{}M", s.trim_end_matches(".0"))
        }
    }
}

fn path() -> PathBuf {
    crate::account::data_dir().join("imdb-ratings.bin")
}

/// The ratings file, open for lookups.
pub struct Ratings {
    file: File,
    count: u64,
}

impl Ratings {
    pub fn open() -> Option<Ratings> {
        let file = File::open(path()).ok()?;
        let count = file.metadata().ok()?.len() / RECORD as u64;
        (count > 0).then_some(Ratings { file, count })
    }

    /// A title's rating, by IMDb id ("tt0137523"), searched in the sorted file.
    pub fn get(&self, id: &str) -> Option<Rating> {
        let wanted: u32 = id.strip_prefix("tt")?.parse().ok()?;
        let (mut low, mut high) = (0u64, self.count);
        let mut record = [0u8; RECORD];
        while low < high {
            let middle = (low + high) / 2;
            read_at(&self.file, &mut record, middle * RECORD as u64)?;
            let found = u32::from_le_bytes([record[0], record[1], record[2], record[3]]);
            match found.cmp(&wanted) {
                std::cmp::Ordering::Equal => {
                    return Some(Rating { tenths: record[4], votes: u32::from_le_bytes([record[5], record[6], record[7], record[8]]) });
                }
                std::cmp::Ordering::Less => low = middle + 1,
                std::cmp::Ordering::Greater => high = middle,
            }
        }
        None
    }
}

#[cfg(unix)]
fn read_at(file: &File, buffer: &mut [u8], offset: u64) -> Option<()> {
    use std::os::unix::fs::FileExt as _;
    file.read_exact_at(buffer, offset).ok()
}

#[cfg(windows)]
fn read_at(file: &File, buffer: &mut [u8], offset: u64) -> Option<()> {
    use std::os::windows::fs::FileExt as _;
    let mut done = 0;
    while done < buffer.len() {
        let n = file.seek_read(&mut buffer[done..], offset + done as u64).ok()?;
        if n == 0 {
            return None;
        }
        done += n;
    }
    Some(())
}

/// Whether the kept file is missing or a day old.
pub fn stale() -> bool {
    std::fs::metadata(path()).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_none_or(|age| age > STALE)
}

/// Fetches IMDb's file and rewrites the kept one. Blocks: call it off the main thread.
pub fn refresh() -> Result<usize> {
    let compressed = crate::net::get_bytes(SOURCE).context("downloading IMDb's ratings")?;
    let mut text = String::new();
    flate2::read::GzDecoder::new(compressed.as_slice()).read_to_string(&mut text).context("unpacking IMDb's ratings")?;
    let mut records: Vec<(u32, u8, u32)> = text
        .lines()
        .skip(1)
        .filter_map(|line| {
            let mut fields = line.split('\t');
            let id: u32 = fields.next()?.strip_prefix("tt")?.parse().ok()?;
            let rating: f32 = fields.next()?.parse().ok()?;
            let votes: u32 = fields.next()?.parse().ok()?;
            Some((id, (rating * 10.).round().clamp(0., 100.) as u8, votes))
        })
        .collect();
    records.sort_unstable_by_key(|r| r.0);
    let mut bytes = Vec::with_capacity(records.len() * RECORD);
    for (id, tenths, votes) in &records {
        bytes.extend_from_slice(&id.to_le_bytes());
        bytes.push(*tenths);
        bytes.extend_from_slice(&votes.to_le_bytes());
    }
    let temp = path().with_extension("tmp");
    std::fs::write(&temp, bytes)?;
    std::fs::rename(&temp, path())?;
    Ok(records.len())
}

#[cfg(test)]
mod tests {
    use super::Rating;

    #[test]
    fn votes_read_short() {
        let r = |votes| Rating { tenths: 75, votes };
        assert_eq!(r(842).votes_short(), "842");
        assert_eq!(r(1000).votes_short(), "1k");
        assert_eq!(r(1250).votes_short(), "1.2k");
        assert_eq!(r(12_400).votes_short(), "12k");
        assert_eq!(r(2_300_000).votes_short(), "2.3M");
        assert_eq!(r(1).score(), "7.5");
    }

    /// Fetches IMDb's file and looks a few titles up: `cargo test live_imdb -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live_imdb() {
        let started = std::time::Instant::now();
        let count = super::refresh().unwrap();
        println!("{count} titles in {:?}", started.elapsed());
        let ratings = super::Ratings::open().unwrap();
        let started = std::time::Instant::now();
        for id in ["tt0137523", "tt0111161", "tt32299316", "tt0000001", "tt9999999999"] {
            println!("{id}: {:?}", ratings.get(id).map(|r| (r.score(), r.votes_short())));
        }
        println!("5 lookups in {:?}", started.elapsed());
    }
}
