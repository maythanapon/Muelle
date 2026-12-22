//! What the card shows: the month's days, each day's calendars, the agenda
//! and each feed's health.

use crate::expand::{Event, Span};
use chrono::{DateTime, Datelike, Duration, NaiveDate, NaiveDateTime, NaiveTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// How many events "Upcoming" lists, and how far ahead it looks.
pub const UPCOMING_COUNT: usize = 5;
pub const LOOK_AHEAD_DAYS: i64 = 60;
/// Minutes between syncs.
pub const REFRESH_MINUTES: u32 = 15;

/// A feed's last sync, as kept in its cache. Errors name a stage only.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedStatus {
    pub ok: bool,
    pub error: Option<String>,
    pub last_attempt: Option<DateTime<Utc>>,
    pub last_success: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeedHealth {
    Synced(DateTime<Utc>),
    /// No success in two refresh intervals.
    Stale(Option<DateTime<Utc>>),
    Failed(Option<DateTime<Utc>>),
}

/// Six Monday-first weeks covering the month.
#[must_use]
pub fn cells(year: i32, month: u32) -> [NaiveDate; 42] {
    let first = NaiveDate::from_ymd_opt(year, month, 1).unwrap_or_default();
    let monday = first - Duration::days(i64::from(first.weekday().num_days_from_monday()));
    std::array::from_fn(|i| monday + Duration::days(i as i64))
}

/// Whether the event overlaps the local day. A zero-length event belongs
/// to the day it starts on.
#[must_use]
pub fn on_day(
    event: &Event,
    day: NaiveDate,
    local: &dyn Fn(NaiveDateTime) -> DateTime<Utc>,
) -> bool {
    match event.span {
        Span::AllDay { start, end } => {
            start <= day && (day < end || (start == end && start == day))
        }
        Span::Timed { start, end } => {
            let (from, to) = day_bounds(day, local);
            start < to && (end > from || (end == start && start >= from))
        }
    }
}

/// The selected day's events, or the next [`UPCOMING_COUNT`] still running
/// or starting within [`LOOK_AHEAD_DAYS`] of `now`; by start, then title.
#[must_use]
pub fn agenda<'a>(
    events: &'a [Event],
    hidden: &HashSet<String>,
    day: Option<NaiveDate>,
    now: DateTime<Utc>,
    local: &dyn Fn(NaiveDateTime) -> DateTime<Utc>,
) -> Vec<&'a Event> {
    let shown = events.iter().filter(|e| !hidden.contains(&e.feed));
    let mut list: Vec<&Event> = match day {
        Some(day) => shown.filter(|e| on_day(e, day, local)).collect(),
        None => {
            let limit = now + Duration::days(LOOK_AHEAD_DAYS);
            shown
                .filter(|e| {
                    let (start, end) = instants(e, local);
                    end >= now && start < limit
                })
                .collect()
        }
    };
    list.sort_by(|a, b| {
        instants(a, local)
            .0
            .cmp(&instants(b, local).0)
            .then_with(|| a.title.cmp(&b.title))
    });
    if day.is_none() {
        list.truncate(UPCOMING_COUNT);
    }
    list
}

/// The first event that has not started yet, however far off.
#[must_use]
pub fn next_event<'a>(
    events: &'a [Event],
    hidden: &HashSet<String>,
    now: DateTime<Utc>,
    local: &dyn Fn(NaiveDateTime) -> DateTime<Utc>,
) -> Option<&'a Event> {
    events
        .iter()
        .filter(|event| !hidden.contains(&event.feed))
        .map(|event| (instants(event, local).0, event))
        .filter(|(start, _)| *start > now)
        .min_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.title.cmp(&b.1.title)))
        .map(|(_, event)| event)
}

/// The timed events that start within `lead` of `now` and have not started,
/// by start, then title.
#[must_use]
pub fn starting_soon<'a>(
    events: &'a [Event],
    hidden: &HashSet<String>,
    now: DateTime<Utc>,
    lead: Duration,
) -> Vec<(DateTime<Utc>, &'a Event)> {
    let mut soon: Vec<_> = events
        .iter()
        .filter(|event| !hidden.contains(&event.feed))
        .filter_map(|event| match event.span {
            Span::Timed { start, .. } => Some((start, event)),
            Span::AllDay { .. } => None,
        })
        .filter(|(start, _)| *start > now && *start - lead <= now)
        .collect();
    soon.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.title.cmp(&b.1.title)));
    soon
}

/// What a reminder is remembered by: a moved event is a new one.
#[must_use]
pub fn reminder_key(event: &Event, start: DateTime<Utc>) -> String {
    format!("{}@{}", event.id, start.timestamp())
}

/// The feeds with an event on the day, in `order`.
#[must_use]
pub fn day_feeds<'a>(
    events: &[Event],
    hidden: &HashSet<String>,
    order: &'a [String],
    day: NaiveDate,
    local: &dyn Fn(NaiveDateTime) -> DateTime<Utc>,
) -> Vec<&'a str> {
    order
        .iter()
        .filter(|feed| !hidden.contains(*feed))
        .filter(|feed| {
            events
                .iter()
                .any(|e| e.feed == **feed && on_day(e, day, local))
        })
        .map(String::as_str)
        .collect()
}

/// The instants a local day starts and ends.
fn day_bounds(
    day: NaiveDate,
    local: &dyn Fn(NaiveDateTime) -> DateTime<Utc>,
) -> (DateTime<Utc>, DateTime<Utc>) {
    (
        local(day.and_time(NaiveTime::MIN)),
        local((day + Duration::days(1)).and_time(NaiveTime::MIN)),
    )
}

/// Start and end as instants; all-day dates at local midnight.
#[must_use]
pub fn instants(
    event: &Event,
    local: &dyn Fn(NaiveDateTime) -> DateTime<Utc>,
) -> (DateTime<Utc>, DateTime<Utc>) {
    match event.span {
        Span::AllDay { start, end } => (
            local(start.and_time(NaiveTime::MIN)),
            local(end.and_time(NaiveTime::MIN)),
        ),
        Span::Timed { start, end } => (start, end),
    }
}

/// A wall time in Windows' own zone as an instant: what `expand` and the
/// model take as `local`. A time skipped by a change to summer time is
/// read an hour later; a repeated one as the earlier instant.
#[must_use]
pub fn windows_local(wall: NaiveDateTime) -> DateTime<Utc> {
    use chrono::{Local, TimeZone};
    Local
        .from_local_datetime(&wall)
        .earliest()
        .or_else(|| {
            Local
                .from_local_datetime(&(wall + Duration::hours(1)))
                .earliest()
        })
        .map_or_else(|| wall.and_utc(), |at| at.with_timezone(&Utc))
}

#[must_use]
pub fn health(status: &FeedStatus, now: DateTime<Utc>, interval_minutes: u32) -> FeedHealth {
    let last = status.last_success;
    match last {
        Some(at) if status.ok => {
            if now - at > Duration::minutes(2 * i64::from(interval_minutes)) {
                FeedHealth::Stale(last)
            } else {
                FeedHealth::Synced(at)
            }
        }
        _ => FeedHealth::Failed(last),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn bangkok(wall: NaiveDateTime) -> DateTime<Utc> {
        (wall - Duration::hours(7)).and_utc()
    }

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    fn utc(y: i32, m: u32, d: u32, h: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(y, m, d, h, 0, 0).unwrap()
    }

    fn timed(title: &str, feed: &str, start: DateTime<Utc>, hours: i64) -> Event {
        Event {
            id: title.into(),
            feed: feed.into(),
            title: title.into(),
            span: Span::Timed {
                start,
                end: start + Duration::hours(hours),
            },
        }
    }

    fn all_day(title: &str, start: NaiveDate, days: i64) -> Event {
        Event {
            id: title.into(),
            feed: "g".into(),
            title: title.into(),
            span: Span::AllDay {
                start,
                end: start + Duration::days(days),
            },
        }
    }

    #[test]
    fn cells_cover_six_monday_weeks_across_year_end() {
        let january = cells(2027, 1);
        assert_eq!(january[0], date(2026, 12, 28));
        assert_eq!(january[41], date(2027, 2, 7));
        // February 2027 starts on a Monday: no days of January shown.
        assert_eq!(cells(2027, 2)[0], date(2027, 2, 1));
        assert_eq!(cells(2026, 12)[0], date(2026, 11, 30));
    }

    #[test]
    fn next_event_is_shown_days_and_months_ahead() {
        // Sunday morning; the only event is on Saturday.
        let sunday = utc(2026, 12, 20, 3);
        let saturday = [timed("trip", "g", utc(2026, 12, 26, 3), 1)];
        let none = HashSet::new();
        let next = |events: &[Event], hidden: &HashSet<String>| {
            next_event(events, hidden, sunday, &bangkok).map(|e| e.title.clone())
        };
        assert_eq!(next(&saturday, &none).as_deref(), Some("trip"));
        assert_eq!(next(&saturday, &HashSet::from(["g".to_owned()])), None);
        let later = [timed("far", "g", utc(2027, 9, 1, 3), 1)];
        assert_eq!(next(&later, &none).as_deref(), Some("far"));
    }

    #[test]
    fn next_event_skips_what_started_and_counts_all_day_ones() {
        let now = utc(2026, 12, 20, 3);
        let events = [
            timed("later", "g", utc(2026, 12, 22, 3), 1),
            timed("running", "g", utc(2026, 12, 20, 2), 4),
            timed("starting now", "g", now, 1),
            all_day("today", date(2026, 12, 20), 1),
            all_day("holiday", date(2026, 12, 21), 1),
        ];
        let next = next_event(&events, &HashSet::new(), now, &bangkok);
        assert_eq!(next.map(|e| e.title.as_str()), Some("holiday"));
    }

    #[test]
    fn starting_soon_covers_the_lead_time_until_the_start() {
        let start = utc(2026, 12, 20, 7);
        let events = [
            timed("b", "g", start, 1),
            timed("a", "g", start, 1),
            timed("hidden", "h", start, 1),
            all_day("holiday", date(2026, 12, 21), 1),
        ];
        let hidden = HashSet::from(["h".to_owned()]);
        let titles = |now: DateTime<Utc>| -> Vec<&str> {
            starting_soon(&events, &hidden, now, Duration::minutes(10))
                .into_iter()
                .map(|(_, e)| e.title.as_str())
                .collect()
        };
        assert!(titles(start - Duration::minutes(11)).is_empty());
        assert_eq!(titles(start - Duration::minutes(10)), ["a", "b"]);
        assert_eq!(titles(start - Duration::seconds(1)), ["a", "b"]);
        assert!(titles(start).is_empty());
    }

    #[test]
    fn a_moved_event_has_a_new_reminder_key() {
        let start = utc(2026, 12, 20, 7);
        let event = timed("a", "g", start, 1);
        assert_eq!(reminder_key(&event, start), reminder_key(&event, start));
        assert_ne!(
            reminder_key(&event, start),
            reminder_key(&event, start + Duration::hours(1))
        );
    }

    #[test]
    fn zero_length_event_on_start_day() {
        // 23:00 Bangkok on 9 March.
        let instant = timed("x", "g", utc(2026, 3, 9, 16), 0);
        assert!(on_day(&instant, date(2026, 3, 9), &bangkok));
        assert!(!on_day(&instant, date(2026, 3, 10), &bangkok));
    }

    #[test]
    fn timed_event_over_midnight_is_on_both_days() {
        let late = timed("x", "g", utc(2026, 3, 9, 16), 2);
        assert!(on_day(&late, date(2026, 3, 9), &bangkok));
        assert!(on_day(&late, date(2026, 3, 10), &bangkok));
        assert!(!on_day(&late, date(2026, 3, 11), &bangkok));
    }

    #[test]
    fn all_day_end_is_exclusive() {
        let two = all_day("x", date(2026, 3, 10), 2);
        assert!(on_day(&two, date(2026, 3, 11), &bangkok));
        assert!(!on_day(&two, date(2026, 3, 12), &bangkok));
    }

    #[test]
    fn agenda_upcoming_limits_and_orders() {
        let now = utc(2026, 3, 10, 3);
        let events = vec![
            timed("past", "g", utc(2026, 3, 9, 0), 1),
            timed("running", "g", utc(2026, 3, 10, 2), 2),
            timed("b", "g", utc(2026, 3, 11, 0), 1),
            timed("a", "g", utc(2026, 3, 11, 0), 1),
            timed("c", "g", utc(2026, 3, 12, 0), 1),
            timed("d", "g", utc(2026, 3, 13, 0), 1),
            timed("e", "g", utc(2026, 3, 14, 0), 1),
            timed("too far", "g", utc(2026, 6, 1, 0), 1),
        ];
        let titles: Vec<_> = agenda(&events, &HashSet::new(), None, now, &bangkok)
            .iter()
            .map(|e| e.title.as_str())
            .collect();
        assert_eq!(titles, ["running", "a", "b", "c", "d"]);
        let few = &events[6..];
        let titles: Vec<_> = agenda(few, &HashSet::new(), None, now, &bangkok)
            .iter()
            .map(|e| e.title.as_str())
            .collect();
        assert_eq!(titles, ["e"]);
    }

    #[test]
    fn agenda_selected_day_ignores_limit() {
        let events: Vec<_> = (0..7)
            .map(|i| timed(&format!("{i}"), "g", utc(2026, 3, 11, i), 1))
            .collect();
        let day = agenda(
            &events,
            &HashSet::new(),
            Some(date(2026, 3, 11)),
            utc(2026, 1, 1, 0),
            &bangkok,
        );
        assert_eq!(day.len(), 7);
    }

    #[test]
    fn hidden_feeds_removed() {
        let events = vec![
            timed("a", "g", utc(2026, 3, 11, 0), 1),
            timed("b", "h", utc(2026, 3, 11, 1), 1),
        ];
        let hidden = HashSet::from(["h".to_owned()]);
        let shown = agenda(&events, &hidden, None, utc(2026, 3, 10, 0), &bangkok);
        assert_eq!(shown.len(), 1);
        let order = vec!["h".to_owned(), "g".to_owned()];
        assert_eq!(
            day_feeds(
                &events,
                &HashSet::new(),
                &order,
                date(2026, 3, 11),
                &bangkok
            ),
            ["h", "g"]
        );
        assert_eq!(
            day_feeds(&events, &hidden, &order, date(2026, 3, 11), &bangkok),
            ["g"]
        );
    }

    #[test]
    fn windows_local_matches_the_clock() {
        let now = Utc::now();
        let wall = now.with_timezone(&chrono::Local).naive_local();
        assert!((windows_local(wall) - now).num_seconds().abs() <= 1);
    }

    #[test]
    fn health_stale_after_two_intervals() {
        let now = utc(2026, 3, 10, 12);
        let synced = FeedStatus {
            ok: true,
            error: None,
            last_attempt: Some(now),
            last_success: Some(now - Duration::minutes(30)),
        };
        assert_eq!(
            health(&synced, now, 15),
            FeedHealth::Synced(now - Duration::minutes(30))
        );
        let old = FeedStatus {
            last_success: Some(now - Duration::minutes(31)),
            ..synced.clone()
        };
        assert_eq!(
            health(&old, now, 15),
            FeedHealth::Stale(Some(now - Duration::minutes(31)))
        );
        let failed = FeedStatus {
            ok: false,
            error: Some("HTTP 404".into()),
            ..synced
        };
        assert_eq!(
            health(&failed, now, 15),
            FeedHealth::Failed(Some(now - Duration::minutes(30)))
        );
        assert_eq!(
            health(&FeedStatus::default(), now, 15),
            FeedHealth::Failed(None)
        );
    }
}
