//! The next event beside the clock, and the reminder shortly before a timed
//! one starts. Both read the Calendar card's own events.

use super::{Island, MenuBar, calendar_card};
use crate::{gfx::Gfx, strings};
use anyhow::Result;
use chrono::{DateTime, Datelike, Duration, NaiveDate, NaiveDateTime, NaiveTime, Utc};
use muelle_calendar::{
    expand::{Event, Span},
    model,
};
use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration as Wait, Instant},
};

/// How long a reminder stays.
const REMINDER_SHOWN: Wait = Wait::from_secs(10);

/// Set by a copy of the bar whose user is done with the reminder.
static REMINDER_ENDED: AtomicBool = AtomicBool::new(false);

/// The first event that has not started, as the bar tells it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct NextEvent {
    /// "Sat 14:00 · Team meeting".
    pub label: String,
    /// The whole title and time, for the tooltip.
    pub tip: String,
    /// Its calendar's colour.
    pub color: (u8, u8, u8),
    pub day: NaiveDate,
}

/// An event about to start.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Reminder {
    pub title: String,
    /// "in 10 min · 14:00".
    pub when: String,
    pub color: (u8, u8, u8),
    pub day: NaiveDate,
    pub start: DateTime<Utc>,
}

/// "14:00" today, "Sat 14:00" in the next six days, "3 Jan" further off;
/// without the time for an all-day event.
fn when_label(
    start: NaiveDateTime,
    all_day: bool,
    today: NaiveDate,
    date: &dyn Fn(NaiveDate, &str) -> String,
    time: &dyn Fn(NaiveTime) -> String,
) -> String {
    let day = start.date();
    let ahead = (day - today).num_days();
    if ahead > 6 {
        date(day, "d MMM")
    } else if all_day {
        date(day, "ddd")
    } else if ahead <= 0 {
        time(start.time())
    } else {
        format!("{} {}", date(day, "ddd"), time(start.time()))
    }
}

/// Minutes until `start`, a started minute counted whole: never "in 0 min".
fn minutes_left(start: DateTime<Utc>, now: DateTime<Utc>) -> i64 {
    ((start - now).num_seconds() + 59).div_euclid(60).max(1)
}

fn date_text(day: NaiveDate, picture: &str) -> String {
    muelle_shell::system::format_date(day.year(), day.month(), day.day(), picture)
}

fn first_day(event: &Event) -> NaiveDateTime {
    match event.span {
        Span::AllDay { start, .. } => start.and_time(NaiveTime::MIN),
        Span::Timed { start, .. } => calendar_card::local_wall(start),
    }
}

impl MenuBar {
    fn event_color(&self, event: &Event) -> (u8, u8, u8) {
        self.calendar
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.feeds.iter().find(|feed| feed.id == event.feed))
            .map_or(calendar_card::DEFAULT_COLOR, calendar_card::feed_rgb)
    }

    /// Reads the next event again: after a sync, a calendar hidden or shown,
    /// and each minute. Redraws only on a change.
    pub fn update_next_event(&mut self, gfx: &Gfx) -> Result<()> {
        let next = self.read_next_event(Utc::now());
        if self.next_event == next {
            return Ok(());
        }
        self.next_event = next;
        self.refresh(gfx)
    }

    fn read_next_event(&self, now: DateTime<Utc>) -> Option<NextEvent> {
        let snapshot = self.calendar.snapshot.as_ref()?;
        let event = model::next_event(
            &snapshot.events,
            &self.calendar.hidden,
            now,
            &model::windows_local,
        )?;
        let start = first_day(event);
        let when = when_label(
            start,
            matches!(event.span, Span::AllDay { .. }),
            calendar_card::local_wall(now).date(),
            &date_text,
            &calendar_card::time_text,
        );
        // One line, whatever the calendar's own text holds.
        let title = event.title.split_whitespace().collect::<Vec<_>>().join(" ");
        Some(NextEvent {
            label: format!("{when} · {title}"),
            tip: format!("{title} · {}", calendar_card::event_detail(event)),
            color: self.event_color(event),
            day: start.date(),
        })
    }

    /// Reminds of the events starting within `lead` minutes and not in
    /// `reminded`, and adds them to it. Waits while the bar is out of sight
    /// (a full-screen app) or another reminder is up; with a popup open, the
    /// reminder shows once it closes. Returns whether `reminded` changed.
    pub fn remind(
        &mut self,
        gfx: &Gfx,
        lead: u8,
        reminded: &mut BTreeMap<String, DateTime<Utc>>,
    ) -> Result<bool> {
        if lead == 0 || !self.visible || self.mirror.is_some() || self.reminder.is_some() {
            return Ok(false);
        }
        let Some(snapshot) = self.calendar.snapshot.clone() else {
            return Ok(false);
        };
        let now = Utc::now();
        let mut due = model::starting_soon(
            &snapshot.events,
            &self.calendar.hidden,
            now,
            Duration::minutes(i64::from(lead)),
        );
        due.retain(|(start, event)| !reminded.contains_key(&model::reminder_key(event, *start)));
        let Some((start, event)) = due.first().copied() else {
            return Ok(false);
        };
        // What has started needs no remembering.
        reminded.retain(|_, start| *start > now);
        for (start, event) in &due {
            reminded.insert(model::reminder_key(event, *start), *start);
        }
        let text = strings::text();
        let wall = calendar_card::local_wall(start);
        let mut when = format!(
            "{} · {}",
            text.calendar_in_minutes
                .replace("{n}", &minutes_left(start, now).to_string()),
            calendar_card::time_text(wall.time())
        );
        if due.len() > 1 {
            when.push_str(" · ");
            when.push_str(
                &text
                    .calendar_more
                    .replace("{}", &(due.len() - 1).to_string()),
            );
        }
        self.reminder = Some(Reminder {
            title: event.title.split_whitespace().collect::<Vec<_>>().join(" "),
            when,
            color: self.event_color(event),
            day: wall.date(),
            start,
        });
        self.reminder_until = None;
        REMINDER_ENDED.store(false, Ordering::Relaxed);
        self.claude_changed(gfx)?;
        Ok(true)
    }

    /// The reminder to show now, whose ten seconds start with it; it is
    /// dropped when they pass, the bar goes out of sight, or the event starts
    /// before a popup made room for it.
    pub(super) fn live_reminder(&mut self) -> Option<Reminder> {
        let start = self.reminder.as_ref()?.start;
        if self.reminder_until.is_none() && Utc::now() >= start {
            self.drop_reminder();
            return None;
        }
        let until = *self
            .reminder_until
            .get_or_insert_with(|| Instant::now() + REMINDER_SHOWN);
        let ended = REMINDER_ENDED.swap(false, Ordering::Relaxed);
        if ended || !self.visible || Instant::now() >= until {
            self.drop_reminder();
        }
        self.reminder.clone()
    }

    /// The user is done with the reminder on this bar. On a copy, the primary
    /// bar, which holds it, drops it when it next looks at the notices.
    pub(super) fn end_reminder(&mut self) {
        if self.mirror.is_some() {
            REMINDER_ENDED.store(true, Ordering::Relaxed);
        } else {
            self.drop_reminder();
        }
    }

    pub(super) fn drop_reminder(&mut self) {
        self.reminder = None;
        self.reminder_until = None;
    }

    /// The Calendar card on `day`.
    pub(super) fn open_calendar_on(&mut self, gfx: &Gfx, day: NaiveDate) -> Result<()> {
        let today = calendar_card::local_wall(Utc::now()).date();
        let month = calendar_card::first_of_month(day);
        self.calendar.month = (month != calendar_card::first_of_month(today)).then_some(month);
        self.calendar.selected = Some(day);
        self.open_icon_panel(gfx, Island::Calendar)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn label(day: u32, hour: u32, all_day: bool) -> String {
        let date = |d: u32| NaiveDate::from_ymd_opt(2026, 12, d).unwrap_or_default();
        // Sunday 20 December 2026.
        when_label(
            date(day).and_hms_opt(hour, 0, 0).unwrap_or_default(),
            all_day,
            date(20),
            &|day, picture| {
                let format = if picture == "ddd" { "%a" } else { "%-d %b" };
                day.format(format).to_string()
            },
            &|time| time.format("%H:%M").to_string(),
        )
    }

    #[test]
    fn the_label_says_when_in_as_few_words_as_it_can() {
        assert_eq!(label(20, 14, false), "14:00");
        assert_eq!(label(21, 9, false), "Mon 09:00");
        assert_eq!(label(26, 14, false), "Sat 14:00");
        assert_eq!(label(26, 0, true), "Sat");
        // A week on, the weekday alone would read as today.
        assert_eq!(label(27, 14, false), "27 Dec");
        assert_eq!(label(27, 0, true), "27 Dec");
    }

    #[test]
    fn minutes_left_round_up_and_never_reach_zero() {
        let start = DateTime::<Utc>::UNIX_EPOCH + Duration::minutes(10);
        let left = |seconds| minutes_left(start, start - Duration::seconds(seconds));
        assert_eq!(left(600), 10);
        // The minute timer fires just after the whole minute.
        assert_eq!(left(599), 10);
        assert_eq!(left(60), 1);
        assert_eq!(left(1), 1);
    }
}
