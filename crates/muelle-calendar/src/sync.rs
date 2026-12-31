//! One sync of every enabled feed, each on its own: a failure keeps that
//! feed's last good events and marks it failed.

use crate::expand::{self, Event, Window};
use crate::fetch::{self, Fetch};
use crate::ics;
use crate::model::{self, FeedStatus};
use crate::store::{self, Feed, FeedCache};
use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use std::path::Path;

/// What the card needs: the enabled feeds (no links) and their events.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub feeds: Vec<FeedView>,
    /// Sorted by start, then title.
    pub events: Vec<Event>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FeedView {
    pub id: String,
    pub name: String,
    pub color: String,
    pub status: FeedStatus,
}

/// Downloads, expands and caches every enabled feed, then returns them.
pub fn sync_all(
    dir: &Path,
    fetch: &dyn Fetch,
    now: DateTime<Utc>,
    today: NaiveDate,
    local: &dyn Fn(NaiveDateTime) -> DateTime<Utc>,
) -> Snapshot {
    // Unreadable is not empty: the caches stay for when it can be read again.
    let Ok(feeds) = store::load_feeds(dir) else {
        return Snapshot::default();
    };
    let feeds = feeds.unwrap_or_default().feeds;
    let window = Window::around(today);
    for feed in feeds.iter().filter(|f| f.enabled) {
        let mut cache = store::load_cache(dir, feed).unwrap_or_else(|| FeedCache {
            fingerprint: store::fingerprint(&feed.url),
            ..FeedCache::default()
        });
        cache.status.last_attempt = Some(now);
        let fresh = fetch::feed_url(&feed.url)
            .and_then(|url| fetch.get(&url))
            .and_then(|bytes| ics::parse(&bytes))
            .and_then(|calendar| expand::expand(&calendar, &feed.id, window, local));
        match fresh {
            Ok(events) => {
                cache.events = events;
                cache.status.ok = true;
                cache.status.error = None;
                cache.status.last_success = Some(now);
            }
            Err(error) => {
                cache.status.ok = false;
                cache.status.error = Some(error.to_string());
            }
        }
        let _ = store::save_cache(dir, &feed.id, &cache);
    }
    let ids: Vec<&str> = feeds.iter().map(|f| f.id.as_str()).collect();
    store::prune_caches(dir, &ids);
    snapshot(dir, &feeds, local)
}

/// The enabled feeds from their caches alone, for the card before the
/// first sync.
#[must_use]
pub fn cached(dir: &Path, local: &dyn Fn(NaiveDateTime) -> DateTime<Utc>) -> Snapshot {
    let feeds = store::load_feeds(dir)
        .ok()
        .flatten()
        .unwrap_or_default()
        .feeds;
    snapshot(dir, &feeds, local)
}

fn snapshot(
    dir: &Path,
    feeds: &[Feed],
    local: &dyn Fn(NaiveDateTime) -> DateTime<Utc>,
) -> Snapshot {
    let mut result = Snapshot::default();
    for feed in feeds.iter().filter(|f| f.enabled) {
        let cache = store::load_cache(dir, feed).unwrap_or_default();
        result.events.extend(cache.events);
        result.feeds.push(FeedView {
            id: feed.id.clone(),
            name: feed.name.clone(),
            color: feed.color.clone(),
            status: cache.status,
        });
    }
    result.events.sort_by(|a, b| {
        model::instants(a, local)
            .0
            .cmp(&model::instants(b, local).0)
            .then_with(|| a.title.cmp(&b.title))
    });
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ics::Error;
    use crate::store::Feeds;
    use chrono::{Duration, TimeZone};
    use reqwest::Url;
    use std::cell::RefCell;
    use std::collections::HashMap;

    struct Fake(RefCell<HashMap<String, Result<Vec<u8>, Error>>>);

    impl Fake {
        fn new() -> Self {
            Self(RefCell::new(HashMap::new()))
        }
        fn serve(&self, url: &str, body: Result<&str, Error>) {
            self.0
                .borrow_mut()
                .insert(url.to_owned(), body.map(|b| b.as_bytes().to_vec()));
        }
    }

    impl Fetch for Fake {
        fn get(&self, url: &Url) -> Result<Vec<u8>, Error> {
            self.0
                .borrow()
                .get(url.as_str())
                .cloned()
                .unwrap_or(Err(Error::Http(404)))
        }
    }

    fn bangkok(wall: NaiveDateTime) -> DateTime<Utc> {
        (wall - Duration::hours(7)).and_utc()
    }

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 3, 10, 5, 0, 0).unwrap()
    }

    fn today() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 3, 10).unwrap()
    }

    fn temp(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("muelle-sync-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn feed(id: &str, enabled: bool) -> Feed {
        Feed {
            id: id.into(),
            name: id.to_uppercase(),
            color: "#123456".into(),
            enabled,
            url: format!("https://example.invalid/{id}.ics"),
        }
    }

    fn setup(name: &str, feeds: Vec<Feed>) -> std::path::PathBuf {
        let dir = temp(name);
        store::save_feeds(&dir, &Feeds { feeds }).unwrap();
        dir
    }

    fn ics(title: &str) -> String {
        format!(
            "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:{title}\r\nDTSTART:20260311T100000Z\r\nDURATION:PT1H\r\nSUMMARY:{title}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
        )
    }

    const EMPTY: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nEND:VCALENDAR\r\n";

    fn titles(snapshot: &Snapshot) -> Vec<&str> {
        snapshot.events.iter().map(|e| e.title.as_str()).collect()
    }

    fn sync(dir: &Path, fake: &Fake) -> Snapshot {
        sync_all(dir, fake, now(), today(), &bangkok)
    }

    #[test]
    fn synced_feeds_are_merged_in_order() {
        let dir = setup("merge", vec![feed("a", true), feed("b", true)]);
        let fake = Fake::new();
        fake.serve("https://example.invalid/a.ics", Ok(&ics("from a")));
        fake.serve("https://example.invalid/b.ics", Ok(&ics("from b")));
        let snapshot = sync(&dir, &fake);
        assert_eq!(titles(&snapshot), ["from a", "from b"]);
        assert_eq!(snapshot.feeds.len(), 2);
        assert!(
            snapshot
                .feeds
                .iter()
                .all(|f| f.status.ok && f.status.last_success == Some(now()))
        );
        assert_eq!(cached(&dir, &bangkok), snapshot);
    }

    #[test]
    fn failure_keeps_last_good() {
        let dir = setup("last-good", vec![feed("a", true)]);
        let fake = Fake::new();
        fake.serve("https://example.invalid/a.ics", Ok(&ics("kept")));
        sync(&dir, &fake);
        fake.serve(
            "https://example.invalid/a.ics",
            Err(Error::Download("network")),
        );
        let snapshot = sync(&dir, &fake);
        assert_eq!(titles(&snapshot), ["kept"]);
        let status = &snapshot.feeds[0].status;
        assert!(!status.ok);
        assert_eq!(status.error.as_deref(), Some("download failed (network)"));
        assert_eq!(status.last_success, Some(now()));
    }

    #[test]
    fn html_body_is_a_failure_and_keeps_last_good() {
        let dir = setup("html", vec![feed("a", true)]);
        let fake = Fake::new();
        fake.serve("https://example.invalid/a.ics", Ok(&ics("kept")));
        sync(&dir, &fake);
        fake.serve(
            "https://example.invalid/a.ics",
            Ok("<html><body>Sign in</body></html>"),
        );
        let snapshot = sync(&dir, &fake);
        assert_eq!(titles(&snapshot), ["kept"]);
        assert_eq!(
            snapshot.feeds[0].status.error.as_deref(),
            Some("not a calendar")
        );
    }

    #[test]
    fn empty_feed_clears() {
        let dir = setup("empty", vec![feed("a", true)]);
        let fake = Fake::new();
        fake.serve("https://example.invalid/a.ics", Ok(&ics("gone")));
        sync(&dir, &fake);
        fake.serve("https://example.invalid/a.ics", Ok(EMPTY));
        assert!(sync(&dir, &fake).events.is_empty());
    }

    #[test]
    fn one_failure_does_not_block_others() {
        let dir = setup("others", vec![feed("a", true), feed("b", true)]);
        let fake = Fake::new();
        fake.serve("https://example.invalid/b.ics", Ok(&ics("from b")));
        let snapshot = sync(&dir, &fake);
        assert_eq!(titles(&snapshot), ["from b"]);
        assert!(!snapshot.feeds[0].status.ok);
        assert!(snapshot.feeds[1].status.ok);
    }

    #[test]
    fn disabled_feed_omitted() {
        let dir = setup("disabled", vec![feed("a", false), feed("b", true)]);
        let fake = Fake::new();
        fake.serve("https://example.invalid/a.ics", Ok(&ics("from a")));
        fake.serve("https://example.invalid/b.ics", Ok(&ics("from b")));
        let snapshot = sync(&dir, &fake);
        assert_eq!(titles(&snapshot), ["from b"]);
        assert_eq!(snapshot.feeds.len(), 1);
    }

    #[test]
    fn removed_feed_cache_pruned() {
        let dir = setup("pruned", vec![feed("a", true)]);
        let fake = Fake::new();
        fake.serve("https://example.invalid/a.ics", Ok(&ics("a")));
        sync(&dir, &fake);
        store::save_feeds(&dir, &Feeds::default()).unwrap();
        sync(&dir, &fake);
        assert!(!dir.join("calendar").join("a.json").exists());
    }

    #[test]
    fn an_unreadable_feed_file_keeps_the_caches() {
        let dir = setup("unreadable", vec![feed("a", true)]);
        let fake = Fake::new();
        fake.serve("https://example.invalid/a.ics", Ok(&ics("kept")));
        sync(&dir, &fake);
        let file = dir.join("calendar.json");
        let good = std::fs::read(&file).unwrap();
        std::fs::write(&file, b"{ half a fi").unwrap();
        sync(&dir, &fake);
        std::fs::write(&file, good).unwrap();
        assert_eq!(titles(&cached(&dir, &bangkok)), ["kept"]);
    }

    #[test]
    fn no_feed_file_is_an_empty_snapshot() {
        let dir = temp("none");
        assert_eq!(sync(&dir, &Fake::new()), Snapshot::default());
    }
}
