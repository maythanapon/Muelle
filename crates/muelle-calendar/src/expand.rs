//! A feed's events, recurring ones expanded, within the cached window.

use crate::ics::{Component, Error};
use crate::recur;
use crate::time::{self, When};
use crate::zone::Zones;
use chrono::{DateTime, Datelike, Duration, Months, NaiveDate, NaiveDateTime, NaiveTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

/// When an occurrence happens; `end` is exclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Span {
    AllDay {
        start: NaiveDate,
        end: NaiveDate,
    },
    Timed {
        start: DateTime<Utc>,
        end: DateTime<Utc>,
    },
}

/// One occurrence of one event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    /// Stable across syncs: feed, UID and original start, hashed.
    pub id: String,
    /// The feed's id.
    pub feed: String,
    pub title: String,
    pub span: Span,
}

/// The local dates the cache covers, `[start, end)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    pub start: NaiveDate,
    pub end: NaiveDate,
}

impl Window {
    /// From the first of the month 12 months back to the first of the
    /// month 18 months ahead.
    #[must_use]
    pub fn around(today: NaiveDate) -> Self {
        let first = today.with_day(1).unwrap_or(today);
        Self {
            start: first.checked_sub_months(Months::new(12)).unwrap_or(first),
            end: first.checked_add_months(Months::new(18)).unwrap_or(first),
        }
    }
}

/// Every occurrence of the feed's events that overlaps `window`, sorted by
/// start, then title. `local` turns a floating wall time into an instant.
///
/// # Errors
/// `Syntax` for an event without UID or DTSTART, `Zone` for an unknown
/// zone, `Limit` past 10,000 occurrences.
pub fn expand(
    calendar: &Component,
    feed_id: &str,
    window: Window,
    local: &dyn Fn(NaiveDateTime) -> DateTime<Utc>,
) -> Result<Vec<Event>, Error> {
    let zones = Zones::from_calendar(calendar, window.end)?;
    let reader = Reader {
        zones: &zones,
        local,
    };
    let latest = latest_revisions(calendar)?;
    let mut events = Vec::new();
    let mut by_uid: BTreeMap<&str, (Option<&Component>, Vec<&Component>)> = BTreeMap::new();
    for component in &latest {
        let uid = uid(component)?;
        let entry = by_uid.entry(uid).or_default();
        if component.get("RECURRENCE-ID").is_some() {
            entry.1.push(component);
        } else {
            entry.0 = Some(component);
        }
    }
    for (uid, (master, overrides)) in by_uid {
        match master {
            Some(master) => reader.series(master, uid, &overrides, feed_id, window, &mut events)?,
            // Moved occurrences whose series the feed left out stand alone.
            None => {
                for single in overrides {
                    let original = reader.when_of(single, "RECURRENCE-ID")?;
                    let occurrence = reader.occurrence(single, None)?;
                    push(
                        &mut events,
                        feed_id,
                        uid,
                        &original,
                        occurrence,
                        window,
                        &reader,
                    );
                }
            }
        }
        if events.len() > MAX_OCCURRENCES {
            return Err(Error::Limit("occurrences"));
        }
    }
    events.sort_by(|a, b| {
        reader
            .sort_key(&a.span)
            .cmp(&reader.sort_key(&b.span))
            .then_with(|| a.title.cmp(&b.title))
    });
    Ok(events)
}

const MAX_OCCURRENCES: usize = 10_000;
const UNTITLED: &str = "Untitled event";

fn uid(component: &Component) -> Result<&str, Error> {
    component
        .get("UID")
        .map(|p| p.value.trim())
        .filter(|uid| !uid.is_empty())
        .ok_or(Error::Syntax("UID"))
}

/// One VEVENT per UID and RECURRENCE-ID: the highest SEQUENCE, then the
/// latest DTSTAMP. Publishers keep old revisions around.
fn latest_revisions(calendar: &Component) -> Result<Vec<&Component>, Error> {
    let mut latest: BTreeMap<(String, String), &Component> = BTreeMap::new();
    for event in calendar.children_named("VEVENT") {
        // An event with no UID or start cannot be placed: it goes alone,
        // as the gadget dropped it, and the feed's other events stay.
        let Ok(uid) = uid(event) else { continue };
        let uid = uid.to_owned();
        if event.get("DTSTART").is_none() {
            continue;
        }
        let rid = event
            .get("RECURRENCE-ID")
            .map_or_else(|| "master".to_owned(), |p| p.value.trim().to_owned());
        let rank = |e: &Component| {
            let sequence = e
                .get("SEQUENCE")
                .and_then(|p| p.value.trim().parse::<i64>().ok())
                .unwrap_or(0);
            let stamp = e
                .get("DTSTAMP")
                .map(|p| p.value.trim().to_owned())
                .unwrap_or_default();
            (sequence, stamp)
        };
        latest
            .entry((uid, rid))
            .and_modify(|kept| {
                if rank(event) > rank(kept) {
                    *kept = event;
                }
            })
            .or_insert(event);
    }
    Ok(latest.into_values().collect())
}

fn cancelled(component: &Component) -> bool {
    component
        .get("STATUS")
        .is_some_and(|p| p.value.trim().eq_ignore_ascii_case("CANCELLED"))
}

fn title(component: &Component) -> String {
    component
        .get("SUMMARY")
        .map(|p| p.text().trim().to_owned())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| UNTITLED.to_owned())
}

/// An occurrence before the window filter: its span and title, or none
/// when cancelled.
type Occurrence = Option<(Span, String)>;

struct Reader<'a> {
    zones: &'a Zones,
    local: &'a dyn Fn(NaiveDateTime) -> DateTime<Utc>,
}

impl Reader<'_> {
    fn instant(&self, when: &When) -> Result<DateTime<Utc>, Error> {
        match when {
            When::Date(date) => Ok((self.local)(date.and_time(NaiveTime::MIN))),
            When::Floating(wall) => Ok((self.local)(*wall)),
            When::Utc(wall) => Ok(wall.and_utc()),
            When::Zoned(wall, tzid) => self.zones.to_utc(*wall, tzid),
        }
    }

    fn when_of(&self, component: &Component, name: &str) -> Result<When, Error> {
        time::when(component.get(name).ok_or(Error::Syntax("date"))?)
    }

    /// How long one occurrence lasts: DTEND, else DURATION, else a day
    /// (all-day) or nothing (timed).
    fn length(&self, component: &Component, start: &When) -> Result<Duration, Error> {
        if let Some(end) = component.get("DTEND") {
            let end = time::when(end)?;
            return Ok(match (start, &end) {
                (When::Date(a), When::Date(b)) => *b - *a,
                _ => self.instant(&end)? - self.instant(start)?,
            });
        }
        if let Some(duration) = component.get("DURATION") {
            return time::duration(&duration.value);
        }
        Ok(if start.is_date() {
            Duration::days(1)
        } else {
            Duration::zero()
        })
    }

    /// A single occurrence as the component itself says, starting at its
    /// own DTSTART or at `start` (wall time in its zone) when given.
    fn occurrence(
        &self,
        component: &Component,
        start: Option<NaiveDateTime>,
    ) -> Result<Occurrence, Error> {
        if cancelled(component) {
            return Ok(None);
        }
        let written = self.when_of(component, "DTSTART")?;
        let length = self.length(component, &written)?;
        let at = start.map_or_else(|| written.clone(), |wall| with_wall(&written, wall));
        let span = match at {
            When::Date(date) => Span::AllDay {
                start: date,
                end: date + Duration::days(length.num_days().max(1)),
            },
            other => {
                let start = self.instant(&other)?;
                Span::Timed {
                    start,
                    end: start + length.max(Duration::zero()),
                }
            }
        };
        Ok(Some((span, title(component))))
    }

    /// The wall time `when` names in the series' zone.
    fn wall_in(&self, series: &When, when: &When) -> Result<NaiveDateTime, Error> {
        match (series, when) {
            (When::Zoned(_, tzid), other) if !other.is_date() => {
                self.zones.to_wall(self.instant(other)?, tzid)
            }
            (When::Utc(_), other) if !other.is_date() => Ok(self.instant(other)?.naive_utc()),
            _ => Ok(when.wall()),
        }
    }

    fn series(
        &self,
        master: &Component,
        uid: &str,
        overrides: &[&Component],
        feed_id: &str,
        window: Window,
        events: &mut Vec<Event>,
    ) -> Result<(), Error> {
        let start = self.when_of(master, "DTSTART")?;
        let length = self.length(master, &start)?;
        let first = start.wall();
        // Generous wall-time bounds; the exact window test is on instants.
        let slack = Duration::days(2) + length.abs();
        let after = window.start.and_time(NaiveTime::MIN) - slack;
        let before = window.end.and_time(NaiveTime::MIN) + Duration::days(2);
        let mut walls = BTreeSet::new();
        walls.insert(first);
        for rule in master.all("RRULE") {
            let until = |when: &When| self.wall_in(&start, when);
            let limit = u16::try_from(MAX_OCCURRENCES + 1).unwrap_or(u16::MAX);
            match recur::expand(&rule.value, first, after, before, limit, &until) {
                Ok(found) if found.len() > MAX_OCCURRENCES => {
                    return Err(Error::Limit("occurrences"));
                }
                Ok(found) => walls.extend(found),
                // A rule this reader cannot follow leaves its first date.
                Err(Error::Syntax(_)) => {}
                Err(other) => return Err(other),
            }
        }
        for rdate in master.all("RDATE") {
            for when in time::whens(rdate)? {
                walls.insert(self.wall_in(&start, &when)?);
            }
        }
        for exdate in master.all("EXDATE") {
            for when in time::whens(exdate)? {
                walls.remove(&self.wall_in(&start, &when)?);
            }
        }
        // Moved or cancelled occurrences, by the original start they replace.
        let mut moved = BTreeMap::new();
        let mut future: Vec<(NaiveDateTime, &Component)> = Vec::new();
        for single in overrides {
            let rid_prop = single
                .get("RECURRENCE-ID")
                .ok_or(Error::Syntax("RECURRENCE-ID"))?;
            let rid = self.wall_in(&start, &time::when(rid_prop)?)?;
            if rid_prop
                .param("RANGE")
                .is_some_and(|r| r.eq_ignore_ascii_case("THISANDFUTURE"))
            {
                future.push((rid, single));
            }
            walls.insert(rid);
            moved.insert(rid, *single);
        }
        future.sort_by_key(|(rid, _)| *rid);
        if cancelled(master) {
            return Ok(());
        }
        for wall in walls {
            let original = with_wall(&start, wall);
            let occurrence = if let Some(single) = moved.get(&wall) {
                self.occurrence(single, None)?
            } else if let Some((rid, single)) = future.iter().rev().find(|(rid, _)| *rid < wall) {
                // THISANDFUTURE: later occurrences move by the same amount
                // and take the change's title and length.
                let shift = self.when_of(single, "DTSTART")?.wall() - *rid;
                self.occurrence(single, Some(wall + shift))?
            } else {
                Some(
                    self.span_at(&original, length)
                        .map(|span| (span, title(master)))?,
                )
            };
            push(events, feed_id, uid, &original, occurrence, window, self);
            if events.len() > MAX_OCCURRENCES {
                return Err(Error::Limit("occurrences"));
            }
        }
        Ok(())
    }

    fn span_at(&self, at: &When, length: Duration) -> Result<Span, Error> {
        Ok(match at {
            When::Date(date) => Span::AllDay {
                start: *date,
                end: *date + Duration::days(length.num_days().max(1)),
            },
            other => {
                let start = self.instant(other)?;
                Span::Timed {
                    start,
                    end: start + length.max(Duration::zero()),
                }
            }
        })
    }

    /// Orders all-day dates by their local midnight among timed instants.
    fn sort_key(&self, span: &Span) -> DateTime<Utc> {
        match span {
            Span::AllDay { start, .. } => (self.local)(start.and_time(NaiveTime::MIN)),
            Span::Timed { start, .. } => *start,
        }
    }

    fn overlaps(&self, span: &Span, window: Window) -> bool {
        match *span {
            Span::AllDay { start, end } => end > window.start && start < window.end,
            Span::Timed { start, end } => {
                end > (self.local)(window.start.and_time(NaiveTime::MIN))
                    && start < (self.local)(window.end.and_time(NaiveTime::MIN))
            }
        }
    }
}

/// The same kind of value as `like`, at another wall time.
fn with_wall(like: &When, wall: NaiveDateTime) -> When {
    match like {
        When::Date(_) => When::Date(wall.date()),
        When::Floating(_) => When::Floating(wall),
        When::Utc(_) => When::Utc(wall),
        When::Zoned(_, tzid) => When::Zoned(wall, tzid.clone()),
    }
}

fn push(
    events: &mut Vec<Event>,
    feed_id: &str,
    uid: &str,
    original: &When,
    occurrence: Occurrence,
    window: Window,
    reader: &Reader<'_>,
) {
    let Some((span, title)) = occurrence else {
        return;
    };
    if !reader.overlaps(&span, window) {
        return;
    }
    let identity = match original {
        When::Date(date) => date.format("%Y-%m-%d").to_string(),
        other => reader
            .instant(other)
            .map_or_else(|_| other.wall().to_string(), |at| at.to_rfc3339()),
    };
    events.push(Event {
        id: hex(&Sha256::digest(format!("{feed_id}\n{uid}\n{identity}"))),
        feed: feed_id.to_owned(),
        title,
        span,
    });
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut out, b| {
            let _ = write!(out, "{b:02x}");
            out
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, TimeZone, Timelike};

    /// Windows' zone in these tests: Bangkok, +07:00 all year.
    fn bangkok(wall: NaiveDateTime) -> DateTime<Utc> {
        (wall - Duration::hours(7)).and_utc()
    }

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    fn window() -> Window {
        Window {
            start: date(2025, 3, 1),
            end: date(2027, 9, 1),
        }
    }

    fn feed(bytes: &[u8], id: &str, window: Window) -> Result<Vec<Event>, Error> {
        expand(&crate::ics::parse(bytes)?, id, window, &bangkok)
    }

    fn sample() -> Vec<Event> {
        let mut all = feed(
            include_bytes!("../tests/fixtures/sample-calendar.ics"),
            "google",
            window(),
        )
        .unwrap();
        all.extend(
            feed(
                include_bytes!("../tests/fixtures/second-calendar.ics"),
                "hotmail",
                window(),
            )
            .unwrap(),
        );
        all
    }

    fn edges(window: Window) -> Vec<Event> {
        feed(
            include_bytes!("../tests/fixtures/edge-cases.ics"),
            "google",
            window,
        )
        .unwrap()
    }

    fn titled<'a>(events: &'a [Event], title: &str) -> Vec<&'a Event> {
        events.iter().filter(|e| e.title == title).collect()
    }

    fn timed(event: &Event) -> (DateTime<Utc>, DateTime<Utc>) {
        match event.span {
            Span::Timed { start, end } => (start, end),
            Span::AllDay { .. } => panic!("all day"),
        }
    }

    fn one(body: &str) -> Result<Vec<Event>, Error> {
        let text = format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nDTSTAMP:20260101T000000Z\r\n{body}END:VEVENT\r\nEND:VCALENDAR\r\n"
        );
        feed(text.as_bytes(), "f", window())
    }

    #[test]
    fn window_runs_twelve_months_back_and_eighteen_ahead() {
        assert_eq!(
            Window::around(date(2026, 3, 15)),
            Window {
                start: date(2025, 3, 1),
                end: date(2027, 9, 1)
            }
        );
    }

    #[test]
    fn sample_baseline_count_is_13() {
        assert_eq!(sample().len(), 13);
    }

    #[test]
    fn weekly_count_exdate_rdate_gives_3() {
        assert_eq!(titled(&sample(), "Weekly standup").len(), 3);
    }

    #[test]
    fn moved_instance_once() {
        let events = sample();
        let moved = titled(&events, "Weekly standup moved");
        assert_eq!(moved.len(), 1);
        // 11:00 New York on 16 March 2026 (EDT) is 15:00Z.
        assert_eq!(timed(moved[0]).0.hour(), 15);
    }

    #[test]
    fn monthly_review_3() {
        assert_eq!(titled(&sample(), "Monthly review").len(), 3);
    }

    #[test]
    fn all_day_exclusive_end_2026_03_10_to_12() {
        let events = sample();
        let all_day = titled(&events, "Two-day all-day event");
        assert_eq!(
            all_day[0].span,
            Span::AllDay {
                start: date(2026, 3, 10),
                end: date(2026, 3, 12)
            }
        );
    }

    #[test]
    fn thai_title_kept() {
        assert_eq!(titled(&sample(), "ประชุมทีม").len(), 1);
    }

    #[test]
    fn dst_event_lasts_one_hour() {
        let events = sample();
        let (start, end) = timed(titled(&events, "Daylight saving transition")[0]);
        assert_eq!(end - start, Duration::hours(1));
    }

    #[test]
    fn floating_times_are_local() {
        let events = sample();
        let (start, _) = timed(titled(&events, "Floating midnight event")[0]);
        assert_eq!(start, Utc.with_ymd_and_hms(2026, 3, 12, 16, 30, 0).unwrap());
    }

    #[test]
    fn spanning_window_included() {
        assert_eq!(titled(&edges(window()), "Spanning window").len(), 1);
    }

    #[test]
    fn cancelled_occurrence_omitted() {
        let events = edges(window());
        assert_eq!(titled(&events, "Daily").len(), 2);
        assert!(titled(&events, "Cancelled instance").is_empty());
    }

    #[test]
    fn escaped_folded_title() {
        let events = edges(window());
        assert!(events.iter().any(|e| {
            e.title
                .starts_with("Escaped, comma; semicolon and folded text")
        }));
    }

    #[test]
    fn leap_birthday_absent_then_present() {
        assert!(titled(&edges(window()), "Leap birthday").is_empty());
        let leap = Window {
            start: date(2027, 9, 1),
            end: date(2029, 3, 1),
        };
        assert_eq!(titled(&edges(leap), "Leap birthday").len(), 1);
    }

    #[test]
    fn latest_sequence_wins() {
        let events = feed(
            include_bytes!("../tests/fixtures/zones-revisions.ics"),
            "f",
            window(),
        )
        .unwrap();
        assert_eq!(titled(&events, "New revision").len(), 1);
        assert!(titled(&events, "Old revision").is_empty());
    }

    #[test]
    fn ten_thousand_ok_ten_thousand_one_limit() {
        let many = |count: u32| {
            one(&format!(
                "UID:many\r\nDTSTART:20260301T000000Z\r\nDTEND:20260301T000001Z\r\nRRULE:FREQ=MINUTELY;COUNT={count}\r\nSUMMARY:x\r\n"
            ))
        };
        assert_eq!(many(10_000).unwrap().len(), 10_000);
        assert_eq!(many(10_001), Err(Error::Limit("occurrences")));
    }

    #[test]
    fn ends_at_window_start_excluded() {
        // Local midnight on 1 March 2025 in Bangkok is 17:00Z the day before.
        let timed =
            one("UID:a\r\nDTSTART:20250228T160000Z\r\nDTEND:20250228T170000Z\r\nSUMMARY:x\r\n");
        assert!(timed.unwrap().is_empty());
        let all_day = one(
            "UID:b\r\nDTSTART;VALUE=DATE:20250228\r\nDTEND;VALUE=DATE:20250301\r\nSUMMARY:x\r\n",
        );
        assert!(all_day.unwrap().is_empty());
    }

    #[test]
    fn blank_uid_or_missing_start_skips_only_that_event() {
        // As the gadget: the bad event goes, the feed and its other events stay.
        for bad in [
            "UID: \r\nDTSTART:20260310T100000Z\r\n",
            "UID:a\r\nSUMMARY:x\r\n",
            "DTSTART:20260310T100000Z\r\n",
        ] {
            let events = one(&format!(
                "{bad}END:VEVENT\r\nBEGIN:VEVENT\r\nUID:good\r\nDTSTART:20260311T100000Z\r\nSUMMARY:Good\r\n"
            ))
            .unwrap();
            assert_eq!(events.len(), 1, "{bad:?}");
            assert_eq!(events[0].title, "Good");
        }
    }

    #[test]
    fn untitled_event_named() {
        let events = one("UID:a\r\nDTSTART:20260310T100000Z\r\n").unwrap();
        assert_eq!(events[0].title, "Untitled event");
    }

    #[test]
    fn ids_distinct_across_feeds_and_stable() {
        let events = sample();
        let mut ids: Vec<_> = events.iter().map(|e| &e.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), events.len());
        assert_eq!(sample()[0].id, events[0].id);
        let a = feed(
            include_bytes!("../tests/fixtures/second-calendar.ics"),
            "a",
            window(),
        )
        .unwrap();
        let b = feed(
            include_bytes!("../tests/fixtures/second-calendar.ics"),
            "b",
            window(),
        )
        .unwrap();
        assert_ne!(a[0].id, b[0].id);
    }

    #[test]
    fn weekly_keeps_wall_time_across_dst() {
        let events = one(
            "UID:w\r\nDTSTART;TZID=Europe/Madrid:20260322T090000\r\nDURATION:PT1H\r\nRRULE:FREQ=WEEKLY;COUNT=2\r\nSUMMARY:w\r\n",
        )
        .unwrap();
        let hours: Vec<_> = events.iter().map(|e| timed(e).0.hour()).collect();
        assert_eq!(hours, [8, 7]);
    }

    #[test]
    fn until_in_utc_is_inclusive_in_the_events_zone() {
        // 09:00 Madrid (CET) is 08:00Z: an UNTIL of exactly that keeps the third.
        let events = one(
            "UID:u\r\nDTSTART;TZID=Europe/Madrid:20260105T090000\r\nDURATION:PT1H\r\nRRULE:FREQ=WEEKLY;UNTIL=20260119T080000Z\r\nSUMMARY:u\r\n",
        )
        .unwrap();
        assert_eq!(events.len(), 3);
    }

    #[test]
    fn this_and_future_moves_the_rest() {
        let text = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:t\r\nDTSTART:20260302T100000Z\r\nDURATION:PT1H\r\nRRULE:FREQ=DAILY;COUNT=4\r\nSUMMARY:t\r\nEND:VEVENT\r\n\
            BEGIN:VEVENT\r\nUID:t\r\nRECURRENCE-ID;RANGE=THISANDFUTURE:20260303T100000Z\r\nDTSTART:20260303T120000Z\r\nDURATION:PT1H\r\nSUMMARY:t later\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let events = feed(text.as_bytes(), "f", window()).unwrap();
        let hours: Vec<_> = events
            .iter()
            .map(|e| (timed(e).0.hour(), e.title.as_str()))
            .collect();
        assert_eq!(
            hours,
            [(10, "t"), (12, "t later"), (12, "t later"), (12, "t later")]
        );
    }
}
