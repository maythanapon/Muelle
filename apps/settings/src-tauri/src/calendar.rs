//! The calendars the menu bar's Calendar card shows, kept in
//! `%LOCALAPPDATA%\Muelle\calendar.json`. Links are secrets: the page gets
//! whether a calendar has one, never the link itself, and a link the page
//! leaves out keeps the saved one.

use muelle_calendar::{
    fetch::feed_url,
    store::{self, Feed, Feeds},
};
use serde::{Deserialize, Serialize};

/// A calendar as the page shows it.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CalendarEntry {
    id: String,
    name: String,
    color: String,
    enabled: bool,
    has_link: bool,
}

/// A calendar as the page saves it. An empty `id` is a new calendar; a
/// missing or empty `link` keeps the saved one.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedEdit {
    #[serde(default)]
    id: String,
    name: String,
    color: String,
    enabled: bool,
    #[serde(default)]
    link: Option<String>,
}

const DEFAULT_COLOR: &str = "#4285F4";

fn entries(feeds: &Feeds) -> Vec<CalendarEntry> {
    feeds
        .feeds
        .iter()
        .map(|feed| CalendarEntry {
            id: feed.id.clone(),
            name: feed.name.clone(),
            color: feed.color.clone(),
            enabled: feed.enabled,
            has_link: !feed.url.trim().is_empty(),
        })
        .collect()
}

fn is_color(color: &str) -> bool {
    color.len() == 7 && color.starts_with('#') && color[1..].chars().all(|c| c.is_ascii_hexdigit())
}

/// The saved calendars after the page's edits, in the page's order.
/// Errors are codes the page words: `name`, `link`.
fn apply(saved: &Feeds, edits: Vec<FeedEdit>) -> Result<Feeds, String> {
    let mut feeds = Vec::with_capacity(edits.len());
    let mut next = 1;
    for edit in edits {
        let name = edit.name.trim().to_owned();
        if name.is_empty() {
            return Err("name".into());
        }
        let link = edit
            .link
            .map(|link| link.trim().to_owned())
            .filter(|link| !link.is_empty());
        if let Some(link) = &link {
            feed_url(link).map_err(|_| "link".to_owned())?;
        }
        let kept = saved
            .feeds
            .iter()
            .find(|feed| !edit.id.is_empty() && feed.id == edit.id);
        let url = match (link, kept) {
            (Some(link), _) => link,
            (None, Some(feed)) => feed.url.clone(),
            (None, None) => return Err("link".into()),
        };
        let id = match kept {
            Some(feed) => feed.id.clone(),
            None => loop {
                let id = format!("calendar-{next}");
                next += 1;
                let taken = |feed: &Feed| feed.id == id;
                if !saved.feeds.iter().any(taken) && !feeds.iter().any(taken) {
                    break id;
                }
            },
        };
        let color = edit.color.trim();
        feeds.push(Feed {
            id,
            name,
            color: if is_color(color) {
                color.to_ascii_uppercase()
            } else {
                DEFAULT_COLOR.into()
            },
            enabled: edit.enabled,
            url,
        });
    }
    Ok(Feeds { feeds })
}

fn saved() -> Result<Feeds, String> {
    let dir = store::default_dir();
    // The gadget's calendars, the first time; the Dock does the same.
    let _ = store::import_gadget(&dir, &store::gadget_settings());
    store::load_feeds(&dir)
        .map(Option::unwrap_or_default)
        .map_err(|_| "read".to_owned())
}

#[tauri::command]
pub fn calendar_feeds() -> Result<Vec<CalendarEntry>, String> {
    saved().map(|feeds| entries(&feeds))
}

#[tauri::command]
pub fn save_calendar_feeds(edits: Vec<FeedEdit>) -> Result<Vec<CalendarEntry>, String> {
    let feeds = apply(&saved()?, edits)?;
    store::save_feeds(&store::default_dir(), &feeds).map_err(|_| "save".to_owned())?;
    Ok(entries(&feeds))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "https://calendar.example/private-abc123/basic.ics";

    fn saved_feeds() -> Feeds {
        Feeds {
            feeds: vec![Feed {
                id: "google".into(),
                name: "Google".into(),
                color: "#4285F4".into(),
                enabled: true,
                url: SECRET.into(),
            }],
        }
    }

    fn edit(id: &str, name: &str, link: Option<&str>) -> FeedEdit {
        FeedEdit {
            id: id.into(),
            name: name.into(),
            color: "#f4a261".into(),
            enabled: true,
            link: link.map(Into::into),
        }
    }

    #[test]
    fn entries_never_carry_links() {
        let shown = entries(&saved_feeds());
        let json = serde_json::to_string(&shown).unwrap_or_default();
        assert!(!json.contains("private-abc123"), "{json}");
        assert!(json.contains("\"hasLink\":true"), "{json}");
    }

    #[test]
    fn none_keeps_existing_link() {
        let saved = saved_feeds();
        for link in [None, Some(""), Some("   ")] {
            let feeds = apply(&saved, vec![edit("google", "Work", link)]);
            let feeds = feeds.unwrap_or_default();
            assert_eq!(feeds.feeds[0].url, SECRET);
            assert_eq!(feeds.feeds[0].name, "Work");
            assert_eq!(feeds.feeds[0].color, "#F4A261");
        }
    }

    #[test]
    fn a_new_link_replaces_and_must_be_https() {
        let saved = saved_feeds();
        let replaced = apply(
            &saved,
            vec![edit("google", "Google", Some("webcal://new.example/a.ics"))],
        )
        .unwrap_or_default();
        assert_eq!(replaced.feeds[0].url, "webcal://new.example/a.ics");
        for bad in [
            "http://plain.example/a.ics",
            "not a link",
            "https://u:p@x.example/a",
        ] {
            assert_eq!(
                apply(&saved, vec![edit("google", "Google", Some(bad))]),
                Err("link".into()),
                "{bad}"
            );
        }
    }

    #[test]
    fn new_calendars_need_a_link_and_get_free_ids() {
        let saved = saved_feeds();
        assert_eq!(
            apply(&saved, vec![edit("", "Holidays", None)]),
            Err("link".into())
        );
        let feeds = apply(
            &saved,
            vec![
                edit("google", "Google", None),
                edit("", "One", Some("https://a.example/1.ics")),
                edit("", "Two", Some("https://a.example/2.ics")),
            ],
        )
        .unwrap_or_default();
        let ids: Vec<&str> = feeds.feeds.iter().map(|feed| feed.id.as_str()).collect();
        assert_eq!(ids, ["google", "calendar-1", "calendar-2"]);
    }

    #[test]
    fn removed_calendars_are_dropped_and_names_are_required() {
        let feeds = apply(&saved_feeds(), Vec::new()).unwrap_or_default();
        assert!(feeds.feeds.is_empty());
        assert_eq!(
            apply(&saved_feeds(), vec![edit("google", "  ", None)]),
            Err("name".into())
        );
    }

    #[test]
    fn a_bad_color_falls_back() {
        let mut bad = edit("google", "Google", None);
        bad.color = "red".into();
        let feeds = apply(&saved_feeds(), vec![bad]).unwrap_or_default();
        assert_eq!(feeds.feeds[0].color, DEFAULT_COLOR);
    }
}
