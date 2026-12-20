//! Posters and backdrops. Fetched by a small pool of threads, newest request first, so what is on screen
//! loads before what was scrolled past; kept on disk as fetched; decoded at the size they are shown; held in
//! memory up to a budget, and what falls out is given back to the GPU as well.

use std::{
    collections::{HashMap, VecDeque},
    hash::{DefaultHasher, Hash, Hasher},
    path::PathBuf,
    sync::{Arc, Condvar, Mutex},
};

use futures::StreamExt as _;
use gpui::{App, Global, RenderImage};
use image::{Frame, imageops::FilterType};
use smallvec::smallvec;

/// Decoded pixels kept in memory. A poster at 2x is about 1 MB.
const BUDGET: usize = 96 * 1024 * 1024;
/// Requests waiting beyond this are forgotten: they were scrolled past.
const MOST_WAITING: usize = 120;
const WORKERS: usize = 6;

#[derive(Clone, PartialEq, Eq, Hash)]
struct Key {
    url: String,
    width: u32,
}

enum Slot {
    Loading,
    Ready { image: Arc<RenderImage>, bytes: usize, used: u64 },
    Failed,
}

type Queue = Arc<(Mutex<VecDeque<Key>>, Condvar)>;

pub struct Images {
    slots: HashMap<Key, Slot>,
    queue: Queue,
    bytes: usize,
    tick: u64,
}

impl Global for Images {}

pub fn init(cx: &mut App) {
    let queue: Queue = Arc::new((Mutex::new(VecDeque::new()), Condvar::new()));
    let (done, mut finished) = futures::channel::mpsc::unbounded::<(Key, Option<RenderImage>)>();
    for _ in 0..WORKERS {
        let queue = queue.clone();
        let done = done.clone();
        std::thread::Builder::new().name("images".into()).spawn(move || work(queue, done)).ok();
    }
    cx.set_global(Images { slots: HashMap::new(), queue, bytes: 0, tick: 0 });
    cx.spawn(async move |cx| {
        while let Some(first) = finished.next().await {
            let mut batch = vec![first];
            while let Ok(more) = finished.try_recv() {
                batch.push(more);
            }
            cx.update(|cx| {
                for (key, image) in batch {
                    finish(key, image, cx);
                }
                cx.refresh_windows();
            });
        }
    })
    .detach();
}

/// The image at `url`, decoded no wider than `width` pixels, if it is ready; otherwise it is asked for and the
/// windows are drawn again when it arrives.
pub fn get(url: &str, width: u32, cx: &mut App) -> Option<Arc<RenderImage>> {
    let width = width.div_ceil(64) * 64;
    let images = cx.global_mut::<Images>();
    images.tick += 1;
    let tick = images.tick;
    let key = Key { url: url.to_string(), width };
    match images.slots.get_mut(&key) {
        Some(Slot::Ready { image, used, .. }) => {
            *used = tick;
            Some(image.clone())
        }
        Some(_) => None,
        None => {
            images.slots.insert(key.clone(), Slot::Loading);
            let (lock, wake) = &*images.queue.clone();
            let mut waiting = lock.lock().unwrap();
            waiting.push_back(key);
            while waiting.len() > MOST_WAITING {
                if let Some(stale) = waiting.pop_front() {
                    images.slots.remove(&stale);
                }
            }
            wake.notify_one();
            None
        }
    }
}

fn finish(key: Key, image: Option<RenderImage>, cx: &mut App) {
    let mut evicted = Vec::new();
    {
        let images = cx.global_mut::<Images>();
        let Some(image) = image else {
            images.slots.insert(key, Slot::Failed);
            return;
        };
        let size = image.size(0);
        let bytes = (size.width.0 * size.height.0 * 4) as usize;
        images.tick += 1;
        let used = images.tick;
        images.slots.insert(key, Slot::Ready { image: Arc::new(image), bytes, used });
        images.bytes += bytes;
        while images.bytes > BUDGET {
            let oldest = images
                .slots
                .iter()
                .filter_map(|(k, s)| match s {
                    Slot::Ready { used, .. } => Some((*used, k.clone())),
                    _ => None,
                })
                .min_by_key(|(used, _)| *used);
            let Some((_, key)) = oldest else { break };
            if let Some(Slot::Ready { image, bytes, .. }) = images.slots.remove(&key) {
                images.bytes -= bytes;
                evicted.push(image);
            }
        }
    }
    for image in evicted {
        cx.drop_image(image, None);
    }
}

fn work(queue: Queue, done: futures::channel::mpsc::UnboundedSender<(Key, Option<RenderImage>)>) {
    loop {
        let key = {
            let (lock, wake) = &*queue;
            let mut waiting = lock.lock().unwrap();
            loop {
                if let Some(key) = waiting.pop_back() {
                    break key;
                }
                waiting = wake.wait(waiting).unwrap();
            }
        };
        let image = match load(&key) {
            Ok(image) => Some(image),
            Err(error) => {
                log::warn!("image {}: {error:#}", key.url);
                None
            }
        };
        if done.unbounded_send((key, image)).is_err() {
            return;
        }
    }
}

fn load(key: &Key) -> anyhow::Result<RenderImage> {
    let path = cache_dir().map(|dir| {
        let mut hasher = DefaultHasher::new();
        key.url.hash(&mut hasher);
        dir.join(format!("{:016x}", hasher.finish()))
    });
    let bytes = match path.as_ref().and_then(|p| std::fs::read(p).ok()) {
        Some(bytes) => bytes,
        None => {
            let bytes = crate::net::get_bytes(&key.url)?;
            if let Some(path) = &path {
                let _ = std::fs::write(path, &bytes);
            }
            bytes
        }
    };
    let decoded = image::load_from_memory(&bytes)?;
    let decoded =
        if decoded.width() > key.width { decoded.resize(key.width, u32::MAX, FilterType::CatmullRom) } else { decoded };
    let mut pixels = decoded.into_rgba8();
    // GPUI draws BGRA.
    for pixel in pixels.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    Ok(RenderImage::new(smallvec![Frame::new(pixels)]))
}

fn cache_dir() -> Option<PathBuf> {
    static DIR: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let dir = dirs::cache_dir()?.join("NuvioLite").join("images");
        std::fs::create_dir_all(&dir).ok()?;
        Some(dir)
    })
    .clone()
}
