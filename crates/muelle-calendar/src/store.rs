//! The private files, all under `%LOCALAPPDATA%\Muelle`:
//! - `calendar.json`: the feeds and their links. Only Settings writes it
//!   (and the one-time import from the gadget).
//! - `calendar-view.json`: the calendars hidden in the card. Only the dock
//!   writes it.
//! - `calendar-reminded.json`: the events already reminded of. Only the
//!   dock writes it.
//! - `calendar\<id>.json`: each feed's last good events and status, with a
//!   fingerprint of the link they came from, never the link.

use crate::expand::Event;
use crate::model::FeedStatus;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use std::{fs, io};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Feed {
    pub id: String,
    pub name: String,
    /// `#RRGGBB`.
    pub color: String,
    pub enabled: bool,
    /// A secret: never logged, shown or cached.
    pub url: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Feeds {
    pub feeds: Vec<Feed>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedCache {
    /// SHA-256 of the link these events came from.
    pub fingerprint: String,
    pub status: FeedStatus,
    pub events: Vec<Event>,
}

const FEEDS: &str = "calendar.json";
const VIEW: &str = "calendar-view.json";
const REMINDED: &str = "calendar-reminded.json";
const CACHE: &str = "calendar";

/// `%LOCALAPPDATA%\Muelle`.
#[must_use]
pub fn default_dir() -> PathBuf {
    local_app_data().join("Muelle")
}

fn local_app_data() -> PathBuf {
    std::env::var_os("LOCALAPPDATA").map_or_else(std::env::temp_dir, PathBuf::from)
}

/// The gadget's private settings, the source of the one-time import.
#[must_use]
pub fn gadget_settings() -> PathBuf {
    local_app_data()
        .join("CalendarSidebarGadget")
        .join("settings.json")
}

/// # Errors
/// A file that exists but cannot be read or parsed.
pub fn load_feeds(dir: &Path) -> io::Result<Option<Feeds>> {
    read_json(&dir.join(FEEDS))
}

/// # Errors
/// When the file cannot be written.
pub fn save_feeds(dir: &Path, feeds: &Feeds) -> io::Result<()> {
    write_json(&dir.join(FEEDS), feeds)
}

/// Copies the gadget's calendars once, when `calendar.json` does not exist
/// yet. Returns whether it wrote.
///
/// # Errors
/// When the gadget's file exists but is unreadable, or ours cannot be written.
pub fn import_gadget(dir: &Path, gadget: &Path) -> io::Result<bool> {
    #[derive(Deserialize)]
    struct Gadget {
        #[serde(default)]
        calendars: Vec<Feed>,
    }
    if dir.join(FEEDS).exists() {
        return Ok(false);
    }
    let Some(gadget) = read_json::<Gadget>(gadget)? else {
        return Ok(false);
    };
    save_feeds(
        dir,
        &Feeds {
            feeds: gadget.calendars,
        },
    )?;
    Ok(true)
}

#[must_use]
pub fn load_hidden(dir: &Path) -> HashSet<String> {
    #[derive(Deserialize)]
    struct View {
        #[serde(default)]
        hidden: HashSet<String>,
    }
    read_json::<View>(&dir.join(VIEW))
        .ok()
        .flatten()
        .map(|view| view.hidden)
        .unwrap_or_default()
}

/// # Errors
/// When the file cannot be written.
pub fn save_hidden(dir: &Path, hidden: &HashSet<String>) -> io::Result<()> {
    let mut hidden: Vec<&String> = hidden.iter().collect();
    hidden.sort();
    write_json(&dir.join(VIEW), &serde_json::json!({ "hidden": hidden }))
}

/// The reminders already shown, by `model::reminder_key`, with their start.
#[must_use]
pub fn load_reminded(dir: &Path) -> BTreeMap<String, DateTime<Utc>> {
    read_json(&dir.join(REMINDED))
        .ok()
        .flatten()
        .unwrap_or_default()
}

/// # Errors
/// When the file cannot be written.
pub fn save_reminded(dir: &Path, reminded: &BTreeMap<String, DateTime<Utc>>) -> io::Result<()> {
    write_json(&dir.join(REMINDED), reminded)
}

/// Hex SHA-256 of a link.
#[must_use]
pub fn fingerprint(url: &str) -> String {
    use sha2::{Digest, Sha256};
    crate::expand::hex(&Sha256::digest(url.as_bytes()))
}

/// The feed's cache, if it came from the feed's current link. A cache
/// from another link is deleted.
#[must_use]
pub fn load_cache(dir: &Path, feed: &Feed) -> Option<FeedCache> {
    let path = cache_path(dir, &feed.id);
    let cache: FeedCache = read_json(&path).ok().flatten()?;
    if cache.fingerprint != fingerprint(&feed.url) {
        let _ = fs::remove_file(&path);
        return None;
    }
    Some(cache)
}

/// # Errors
/// When the file cannot be written.
pub fn save_cache(dir: &Path, feed_id: &str, cache: &FeedCache) -> io::Result<()> {
    write_json(&cache_path(dir, feed_id), cache)
}

/// Deletes the caches of feeds no longer listed.
pub fn prune_caches(dir: &Path, keep: &[&str]) {
    let keep: HashSet<PathBuf> = keep.iter().map(|id| cache_path(dir, id)).collect();
    let Ok(entries) = fs::read_dir(dir.join(CACHE)) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|e| e == "json") && !keep.contains(&path) {
            let _ = fs::remove_file(path);
        }
    }
}

/// When `calendar.json` last changed.
#[must_use]
pub fn modified(dir: &Path) -> Option<SystemTime> {
    fs::metadata(dir.join(FEEDS))
        .and_then(|m| m.modified())
        .ok()
}

/// A file name for any id: plain ids as they are, others hashed.
fn cache_path(dir: &Path, feed_id: &str) -> PathBuf {
    let plain = !feed_id.is_empty()
        && feed_id.len() <= 64
        && feed_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    let name = if plain {
        feed_id.to_owned()
    } else {
        format!("x{}", &fingerprint(feed_id)[..16])
    };
    dir.join(CACHE).join(format!("{name}.json"))
}

/// `None` when the file does not exist.
fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    match fs::read(path) {
        Ok(bytes) => {
            let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
            serde_json::from_slice(bytes)
                .map(Some)
                .map_err(io::Error::other)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Writes beside the file, then renames over it: a reader never sees half.
fn write_json<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let text = serde_json::to_vec_pretty(value).map_err(io::Error::other)?;
    let temp = path.with_extension(format!("tmp{}", std::process::id()));
    fs::write(&temp, text)?;
    fs::rename(&temp, path).inspect_err(|_| {
        let _ = fs::remove_file(&temp);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("muelle-calendar-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn feed(id: &str, url: &str) -> Feed {
        Feed {
            id: id.into(),
            name: id.into(),
            color: "#4285F4".into(),
            enabled: true,
            url: url.into(),
        }
    }

    #[test]
    fn reminders_shown_survive_a_restart() {
        let dir = temp("reminded");
        assert!(load_reminded(&dir).is_empty());
        let shown = BTreeMap::from([("a@1".to_owned(), DateTime::<Utc>::UNIX_EPOCH)]);
        save_reminded(&dir, &shown).unwrap();
        assert_eq!(load_reminded(&dir), shown);
        fs::write(dir.join(REMINDED), "broken").unwrap();
        assert!(load_reminded(&dir).is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn default_dir_is_muelle_in_local_app_data() {
        assert!(default_dir().ends_with("Muelle"));
        assert!(gadget_settings().ends_with("CalendarSidebarGadget\\settings.json"));
    }

    #[test]
    fn round_trip_feeds() {
        let dir = temp("round-trip");
        assert_eq!(load_feeds(&dir).unwrap(), None);
        let feeds = Feeds {
            feeds: vec![feed("a", "https://example.invalid/a.ics")],
        };
        save_feeds(&dir, &feeds).unwrap();
        assert_eq!(load_feeds(&dir).unwrap(), Some(feeds));
    }

    #[test]
    fn import_reads_gadget_shape_once_only() {
        let dir = temp("import");
        let gadget = dir.join("gadget.json");
        fs::write(
            &gadget,
            r##"{ "refreshIntervalMinutes": 15, "display": { "firstDayOfWeek": "monday" },
                 "calendars": [ { "id": "google-personal", "name": "Google", "provider": "google",
                   "url": "https://example.invalid/PRIVATE.ics", "color": "#4285F4", "enabled": true },
                   { "id": "hotmail", "name": "Hotmail", "provider": "outlook",
                   "url": "https://example.invalid/H.ics", "color": "#F4A261", "enabled": false } ] }"##,
        )
        .unwrap();
        assert!(import_gadget(&dir, &gadget).unwrap());
        let feeds = load_feeds(&dir).unwrap().unwrap().feeds;
        assert_eq!(feeds.len(), 2);
        assert_eq!(
            feeds[0],
            Feed {
                name: "Google".into(),
                ..feed("google-personal", "https://example.invalid/PRIVATE.ics")
            }
        );
        assert!(!feeds[1].enabled);
        // Not again, even if the gadget's file changes.
        fs::write(&gadget, r#"{ "calendars": [] }"#).unwrap();
        assert!(!import_gadget(&dir, &gadget).unwrap());
        assert_eq!(load_feeds(&dir).unwrap().unwrap().feeds.len(), 2);
    }

    #[test]
    fn import_without_gadget_writes_nothing() {
        let dir = temp("no-gadget");
        assert!(!import_gadget(&dir, &dir.join("missing.json")).unwrap());
        assert_eq!(load_feeds(&dir).unwrap(), None);
    }

    #[test]
    fn changed_link_drops_cache() {
        let dir = temp("fingerprint");
        let old = feed("a", "https://example.invalid/old.ics");
        let cache = FeedCache {
            fingerprint: fingerprint(&old.url),
            ..FeedCache::default()
        };
        save_cache(&dir, "a", &cache).unwrap();
        assert_eq!(load_cache(&dir, &old), Some(cache));
        let new = feed("a", "https://example.invalid/new.ics");
        assert_eq!(load_cache(&dir, &new), None);
        // Deleted: going back to the old link finds nothing either.
        assert_eq!(load_cache(&dir, &old), None);
    }

    #[test]
    fn cache_never_contains_url() {
        let dir = temp("no-url");
        let a = feed("a", "https://example.invalid/secret.ics");
        save_cache(
            &dir,
            "a",
            &FeedCache {
                fingerprint: fingerprint(&a.url),
                ..FeedCache::default()
            },
        )
        .unwrap();
        let text = fs::read_to_string(dir.join("calendar").join("a.json")).unwrap();
        assert!(!text.contains("example.invalid"));
        assert_eq!(fingerprint(&a.url).len(), 64);
    }

    #[test]
    fn odd_ids_stay_inside_the_cache_folder() {
        let dir = temp("odd-id");
        let odd = feed("..\\..\\evil", "https://example.invalid/x.ics");
        save_cache(
            &dir,
            &odd.id,
            &FeedCache {
                fingerprint: fingerprint(&odd.url),
                ..FeedCache::default()
            },
        )
        .unwrap();
        assert!(load_cache(&dir, &odd).is_some());
        assert_eq!(fs::read_dir(dir.join("calendar")).unwrap().count(), 1);
    }

    #[test]
    fn prune_keeps_listed_feeds() {
        let dir = temp("prune");
        for id in ["a", "b"] {
            save_cache(&dir, id, &FeedCache::default()).unwrap();
        }
        prune_caches(&dir, &["a"]);
        assert!(dir.join("calendar").join("a.json").exists());
        assert!(!dir.join("calendar").join("b.json").exists());
    }

    #[test]
    fn hidden_round_trip() {
        let dir = temp("hidden");
        assert!(load_hidden(&dir).is_empty());
        let hidden = HashSet::from(["a".to_owned()]);
        save_hidden(&dir, &hidden).unwrap();
        assert_eq!(load_hidden(&dir), hidden);
    }

    #[test]
    fn reload_when_modified_time_changes() {
        let dir = temp("modified");
        assert_eq!(modified(&dir), None);
        save_feeds(&dir, &Feeds::default()).unwrap();
        let first = modified(&dir).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        save_feeds(
            &dir,
            &Feeds {
                feeds: vec![feed("a", "https://example.invalid/a.ics")],
            },
        )
        .unwrap();
        assert_ne!(modified(&dir), Some(first));
    }
}
