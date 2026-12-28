//! The Stremio addon protocol, which is what Nuvio speaks to every source: a manifest, then
//! `/{resource}/{type}/{id}[/{extra}].json` for catalogs, metadata, streams and subtitles.

use std::collections::HashMap;

use anyhow::Result;
use serde::{Deserialize, Deserializer};
use serde_json::Value;

use crate::net;

#[derive(Clone, Debug, Deserialize)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub logo: Option<String>,
    #[serde(default)]
    pub types: Vec<String>,
    #[serde(default)]
    pub catalogs: Vec<CatalogDef>,
    #[serde(default)]
    pub resources: Vec<ResourceDef>,
    #[serde(default, rename = "idPrefixes")]
    pub id_prefixes: Option<Vec<String>>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub enum ResourceDef {
    Name(String),
    Full {
        name: String,
        #[serde(default)]
        types: Option<Vec<String>>,
        #[serde(default, rename = "idPrefixes")]
        id_prefixes: Option<Vec<String>>,
    },
}

#[derive(Clone, Debug, Deserialize)]
pub struct CatalogDef {
    #[serde(rename = "type")]
    pub kind: String,
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub extra: Vec<ExtraDef>,
    /// The old way of saying it, before `extra`.
    #[serde(default, rename = "extraRequired")]
    pub extra_required: Vec<String>,
    #[serde(default, rename = "extraSupported")]
    pub extra_supported: Vec<String>,
    #[serde(default, deserialize_with = "strings")]
    pub genres: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ExtraDef {
    pub name: String,
    #[serde(default, rename = "isRequired")]
    pub is_required: bool,
    #[serde(default, deserialize_with = "strings")]
    pub options: Vec<String>,
}

impl CatalogDef {
    pub fn supports(&self, extra: &str) -> bool {
        self.extra.iter().any(|e| e.name == extra) || self.extra_supported.iter().any(|e| e == extra)
    }

    pub fn requires(&self, extra: &str) -> bool {
        self.extra.iter().any(|e| e.name == extra && e.is_required) || self.extra_required.iter().any(|e| e == extra)
    }

    pub fn genre_options(&self) -> Vec<String> {
        let from_extra = self.extra.iter().find(|e| e.name == "genre").map(|e| e.options.clone()).unwrap_or_default();
        if from_extra.is_empty() { self.genres.clone() } else { from_extra }
    }

    /// A catalog that can be browsed: it asks for nothing but a genre (which we can pick) and paging.
    pub fn is_browsable(&self) -> bool {
        let required: Vec<&str> = self
            .extra
            .iter()
            .filter(|e| e.is_required)
            .map(|e| e.name.as_str())
            .chain(self.extra_required.iter().map(String::as_str))
            .collect();
        required.iter().all(|name| *name == "genre" || *name == "skip")
    }

    pub fn is_searchable(&self) -> bool {
        self.supports("search")
    }

    pub fn title(&self) -> String {
        self.name.clone().unwrap_or_else(|| self.id.clone())
    }
}

/// An installed addon: where its manifest lives, and the manifest once read.
#[derive(Clone, Debug)]
pub struct Addon {
    pub manifest_url: String,
    pub manifest: Manifest,
}

impl Addon {
    pub fn fetch(manifest_url: &str) -> Result<Addon> {
        let manifest: Manifest = net::get_json(manifest_url)?;
        Ok(Addon { manifest_url: manifest_url.to_string(), manifest })
    }

    /// The transport URL without `/manifest.json`, which every request is built on.
    pub fn base(&self) -> &str {
        let url = self.manifest_url.split('?').next().unwrap_or(&self.manifest_url);
        url.strip_suffix("/manifest.json").unwrap_or(url.trim_end_matches('/'))
    }

    pub fn url(&self, resource: &str, kind: &str, id: &str, extra: &[(&str, String)]) -> String {
        let mut url = format!("{}/{}/{}/{}", self.base(), resource, net::encode(kind), net::encode(id));
        if !extra.is_empty() {
            let pairs: Vec<String> = extra.iter().map(|(k, v)| format!("{}={}", k, net::encode(v))).collect();
            url.push('/');
            url.push_str(&pairs.join("&"));
        }
        url.push_str(".json");
        url
    }

    pub fn serves(&self, resource: &str, kind: &str, id: &str) -> bool {
        let manifest = &self.manifest;
        manifest.resources.iter().any(|def| {
            let (name, types, prefixes) = match def {
                ResourceDef::Name(name) => (name.as_str(), None, None),
                ResourceDef::Full { name, types, id_prefixes } => (name.as_str(), types.as_ref(), id_prefixes.as_ref()),
            };
            let types = types.unwrap_or(&manifest.types);
            let prefixes = prefixes.or(manifest.id_prefixes.as_ref());
            name == resource
                && types.iter().any(|t| t == kind)
                && prefixes.map_or(true, |list| list.is_empty() || list.iter().any(|p| id.starts_with(p.as_str())))
        })
    }

    pub fn catalog(&self, catalog: &CatalogDef, extra: &[(&str, String)]) -> Result<Vec<MetaPreview>> {
        let url = self.url("catalog", &catalog.kind, &catalog.id, extra);
        let page: CatalogPage = net::get_json(&url)?;
        Ok(page.metas)
    }

    pub fn meta(&self, kind: &str, id: &str) -> Result<Option<MetaDetail>> {
        let page: MetaPage = net::get_json(&self.url("meta", kind, id, &[]))?;
        Ok(page.meta)
    }

    pub fn streams(&self, kind: &str, id: &str) -> Result<Vec<Stream>> {
        let page: StreamPage = net::get_json(&self.url("stream", kind, id, &[]))?;
        Ok(page.streams)
    }

    pub fn subtitles(&self, kind: &str, id: &str) -> Result<Vec<Subtitle>> {
        let page: SubtitlePage = net::get_json(&self.url("subtitles", kind, id, &[]))?;
        Ok(page.subtitles)
    }
}

#[derive(Deserialize)]
struct CatalogPage {
    #[serde(default)]
    metas: Vec<MetaPreview>,
}

#[derive(Deserialize)]
struct MetaPage {
    #[serde(default)]
    meta: Option<MetaDetail>,
}

#[derive(Deserialize)]
struct StreamPage {
    #[serde(default)]
    streams: Vec<Stream>,
}

#[derive(Deserialize)]
struct SubtitlePage {
    #[serde(default)]
    subtitles: Vec<Subtitle>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct MetaPreview {
    pub id: String,
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub poster: Option<String>,
    #[serde(default)]
    pub background: Option<String>,
    #[serde(default, rename = "releaseInfo", deserialize_with = "text")]
    pub release_info: Option<String>,
    #[serde(default, deserialize_with = "text")]
    pub year: Option<String>,
    #[serde(default, rename = "imdbRating", deserialize_with = "text")]
    pub imdb_rating: Option<String>,
}

impl MetaPreview {
    pub fn year(&self) -> Option<String> {
        let source = self.release_info.as_ref().or(self.year.as_ref())?;
        Some(source.chars().take_while(|c| c.is_ascii_digit()).collect::<String>()).filter(|y| y.len() == 4)
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct MetaDetail {
    pub id: String,
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub poster: Option<String>,
    #[serde(default)]
    pub background: Option<String>,
    #[serde(default)]
    pub logo: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default, rename = "releaseInfo", deserialize_with = "text")]
    pub release_info: Option<String>,
    #[serde(default, deserialize_with = "text")]
    pub runtime: Option<String>,
    #[serde(default, rename = "imdbRating", deserialize_with = "text")]
    pub imdb_rating: Option<String>,
    #[serde(default, deserialize_with = "strings")]
    pub genres: Vec<String>,
    #[serde(default, deserialize_with = "strings")]
    pub director: Vec<String>,
    #[serde(default, deserialize_with = "strings")]
    pub cast: Vec<String>,
    #[serde(default, rename = "trailerStreams")]
    pub trailer_streams: Vec<Trailer>,
    /// When it came out or comes out: a date, or a moment in time ("2026-12-25T00:00:00.000Z").
    #[serde(default, deserialize_with = "text")]
    pub released: Option<String>,
    /// A series' episodes.
    #[serde(default, deserialize_with = "videos")]
    pub videos: Vec<Video>,
}

/// One of a series' episodes, as a meta lists it.
#[derive(Clone, Debug)]
pub struct Video {
    pub id: String,
    pub season: i64,
    pub episode: i64,
    pub title: Option<String>,
    pub released: Option<String>,
    pub thumbnail: Option<String>,
}

/// A trailer on YouTube, as addons list them.
#[derive(Clone, Debug, Deserialize)]
pub struct Trailer {
    #[serde(default)]
    pub title: String,
    #[serde(rename = "ytId")]
    pub yt_id: String,
}

impl Trailer {
    pub fn url(&self) -> String {
        format!("https://www.youtube.com/watch?v={}", self.yt_id)
    }

    pub fn thumbnail(&self) -> String {
        format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", self.yt_id)
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Stream {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default, rename = "infoHash")]
    pub info_hash: Option<String>,
    /// Which of the torrent's files it is, and where to find who shares it.
    #[serde(default, rename = "fileIdx", deserialize_with = "index")]
    pub file_idx: Option<usize>,
    #[serde(default, deserialize_with = "strings")]
    pub sources: Vec<String>,
    #[serde(default, rename = "externalUrl")]
    pub external_url: Option<String>,
    #[serde(default, rename = "behaviorHints")]
    pub hints: StreamHints,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct StreamHints {
    #[serde(default, rename = "bingeGroup")]
    pub binge_group: Option<String>,
    #[serde(default)]
    pub filename: Option<String>,
    #[serde(default, rename = "videoSize")]
    pub video_size: Option<u64>,
    #[serde(default, rename = "proxyHeaders")]
    pub proxy_headers: Option<ProxyHeaders>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct ProxyHeaders {
    #[serde(default)]
    pub request: HashMap<String, String>,
}

impl Stream {
    /// What the addon wrote about it: the description, or the title older addons use.
    pub fn details(&self) -> String {
        self.description.clone().or_else(|| self.title.clone()).unwrap_or_default()
    }

    pub fn is_playable(&self) -> bool {
        self.has_link() || self.torrent_hash().is_some()
    }

    /// Played from the people sharing it (src/torrent.rs), for want of a link.
    pub fn is_torrent(&self) -> bool {
        !self.has_link() && self.torrent_hash().is_some()
    }

    fn has_link(&self) -> bool {
        self.url.as_deref().is_some_and(|u| u.starts_with("http"))
    }

    pub fn torrent_hash(&self) -> Option<String> {
        self.info_hash.as_deref().map(str::trim).filter(|h| h.len() == 40 && h.bytes().all(|b| b.is_ascii_hexdigit())).map(str::to_lowercase)
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct Subtitle {
    #[serde(default)]
    pub id: Option<String>,
    pub url: String,
    #[serde(default)]
    pub lang: String,
}

/// A value an addon may send as a string or a number, kept as text.
fn text<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::String(s) if !s.trim().is_empty() => Some(s),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    })
}

/// A series' episodes, read one by one: addons write them in several ways (`title` or `name`, `episode` or
/// `number`, `released` or `firstAired`), and one written oddly must not take the whole meta down with it.
fn videos<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Video>, D::Error> {
    let Value::Array(items) = Value::deserialize(d)? else { return Ok(Vec::new()) };
    let text = |v: &Value, k: &str| v[k].as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let number = |v: &Value, k: &str| v[k].as_i64().or_else(|| v[k].as_str().and_then(|s| s.trim().parse().ok()));
    Ok(items
        .iter()
        .filter_map(|v| {
            Some(Video {
                id: text(v, "id")?,
                season: number(v, "season")?,
                episode: number(v, "episode").or_else(|| number(v, "number"))?,
                title: text(v, "title").or_else(|| text(v, "name")),
                released: text(v, "released").or_else(|| text(v, "firstAired")),
                thumbnail: text(v, "thumbnail"),
            })
        })
        .collect())
}

/// A number an addon may send as a number, as text, or as nothing.
fn index<'de, D: Deserializer<'de>>(d: D) -> Result<Option<usize>, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Number(n) => n.as_u64().map(|n| n as usize),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    })
}

/// A list an addon may send as a list of strings, a single string, or with stray values in it.
fn strings<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Array(items) => items
            .into_iter()
            .filter_map(|v| match v {
                Value::String(s) => Some(s),
                Value::Number(n) => Some(n.to_string()),
                _ => None,
            })
            .collect(),
        Value::String(s) => vec![s],
        _ => Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What catalog previews carry about ratings, and where their posters come from.
    #[test]
    #[ignore]
    fn live_ratings() {
        let path = dirs::data_dir().unwrap().join("Nuvio/nuvio_addons.properties");
        let text = std::fs::read_to_string(path).unwrap();
        let line = text.lines().find(|l| l.starts_with("installed_addon_urls_1=")).unwrap();
        let value = line.split_once('=').unwrap().1.replace("\\:", ":").replace("\\=", "=");
        let urls: Vec<String> = serde_json::from_str(&value).unwrap();
        for url in urls {
            let Ok(addon) = Addon::fetch(&url) else { continue };
            for c in addon.manifest.catalogs.iter().filter(|c| c.kind == "movie" && c.is_browsable() && !c.requires("search")).take(3) {
                let extra: Vec<(&str, String)> = if c.requires("genre") { vec![("genre", c.genre_options()[0].clone())] } else { vec![] };
                let raw: serde_json::Value = crate::net::get_json(&addon.url("catalog", &c.kind, &c.id, &extra)).unwrap_or_default();
                let metas = raw["metas"].as_array().cloned().unwrap_or_default();
                let rated = metas.iter().filter(|m| !m["imdbRating"].is_null() && m["imdbRating"] != "").count();
                let hosts: std::collections::BTreeSet<String> = metas.iter().filter_map(|m| m["poster"].as_str()).map(|p| {
                    let h = crate::net::host(p).to_string();
                    let path_hint = if p.contains("rating") || p.contains("rpdb") || p.contains("badge") { " (rating poster)" } else { "" };
                    format!("{h}{path_hint}")
                }).collect();
                println!("{} / {}: {} items, {} with imdbRating, poster hosts {:?}", addon.manifest.name, c.title(), metas.len(), rated, hosts);
            }
        }
    }

    /// Where each meta addon puts a movie's trailers: `cargo test live_trailers -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live_trailers() {
        let path = dirs::data_dir().unwrap().join("Nuvio/nuvio_addons.properties");
        let text = std::fs::read_to_string(path).unwrap();
        let line = text.lines().find(|l| l.starts_with("installed_addon_urls_1=")).unwrap();
        let value = line.split_once('=').unwrap().1.replace("\\:", ":").replace("\\=", "=");
        let urls: Vec<String> = serde_json::from_str(&value).unwrap();
        for url in urls {
            let Ok(addon) = Addon::fetch(&url) else { continue };
            for id in ["tt0137523", "tt32299316"] {
                if !addon.serves("meta", "movie", id) {
                    continue;
                }
                let raw: serde_json::Value = crate::net::get_json(&addon.url("meta", "movie", id, &[])).unwrap_or_default();
                let meta = &raw["meta"];
                let keys: Vec<&String> = meta.as_object().map(|o| o.keys().collect()).unwrap_or_default();
                println!("{} {id}: keys {keys:?}", addon.manifest.name);
                for k in ["trailerStreams", "trailers"] {
                    println!("  {k}: {}", meta[k].to_string().chars().take(300).collect::<String>());
                }
                let trailer_links: Vec<String> = meta["links"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|l| l["category"].as_str().is_some_and(|c| c.to_lowercase().contains("trailer")))
                    .map(|l| l.to_string().chars().take(200).collect())
                    .collect();
                println!("  trailer links: {trailer_links:?}");
            }
        }
    }

    /// Reads the addons the official desktop app has installed and browses each one's first catalog:
    /// `cargo test live_addons -- --ignored --nocapture`. Prints names and counts only (addon URLs carry keys).
    #[test]
    #[ignore]
    fn live_addons() {
        let path = dirs::data_dir().unwrap().join("Nuvio/nuvio_addons.properties");
        let text = std::fs::read_to_string(path).unwrap();
        let line = text.lines().find(|l| l.starts_with("installed_addon_urls_1=")).unwrap();
        let value = line.split_once('=').unwrap().1.replace("\\:", ":").replace("\\=", "=");
        let urls: Vec<String> = serde_json::from_str(&value).unwrap();
        for url in urls {
            match Addon::fetch(&url) {
                Ok(addon) => {
                    let browsable: Vec<&CatalogDef> =
                        addon.manifest.catalogs.iter().filter(|c| c.is_browsable() && !c.requires("search")).collect();
                    let searchable = addon.manifest.catalogs.iter().filter(|c| c.is_searchable()).count();
                    print!("{}: {} browsable, {} searchable", addon.manifest.name, browsable.len(), searchable);
                    if let Some(c) = browsable.iter().find(|c| c.kind == "movie") {
                        let genres = c.genre_options();
                        let extra: Vec<(&str, String)> =
                            if c.requires("genre") { vec![("genre", genres[0].clone())] } else { vec![] };
                        match addon.catalog(c, &extra) {
                            Ok(items) => print!(" | '{}' ({} genres): {} items, first {:?}", c.title(), genres.len(), items.len(), items.first().map(|i| (&i.name, i.year()))),
                            Err(e) => print!(" | '{}' failed: {e:#}", c.title()),
                        }
                    }
                    if addon.serves("stream", "movie", "tt0137523") {
                        match addon.streams("movie", "tt0137523") {
                            Ok(s) => print!(" | streams: {} ({} playable)", s.len(), s.iter().filter(|s| s.is_playable()).count()),
                            Err(e) => print!(" | streams failed: {e:#}"),
                        }
                    }
                    println!();
                }
                Err(e) => println!("{}: {e:#}", crate::net::host(&url)),
            }
        }
    }
}
