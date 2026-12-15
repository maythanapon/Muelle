//! "Shut Down Later": the times the system menu offers, and the countdown
//! the menu bar shows while a shutdown is pending.

use chrono::{Duration, NaiveDateTime, Timelike};

/// Delays offered first, in minutes.
const DELAYS: [i64; 5] = [15, 30, 60, 120, 180];
/// Then this many whole hours, the first at least half an hour away.
const CLOCK_TIMES: i64 = 6;

/// One row of the menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    /// When, in Unix seconds.
    pub deadline: i64,
    /// "In …": its delay in minutes; `None` for a clock time.
    pub minutes: Option<i64>,
    /// "At 22:00": the time; `None` for a delay.
    pub clock: Option<String>,
}

/// The delays, then the next whole hours. `now` is local time, `now_unix`
/// the same moment in Unix seconds.
pub fn choices(now: NaiveDateTime, now_unix: i64) -> Vec<Choice> {
    let mut choices: Vec<Choice> = DELAYS
        .iter()
        .map(|&minutes| Choice {
            deadline: now_unix + minutes * 60,
            minutes: Some(minutes),
            clock: None,
        })
        .collect();
    let hour_start = now
        .with_minute(0)
        .and_then(|time| time.with_second(0))
        .and_then(|time| time.with_nanosecond(0))
        .unwrap_or(now);
    let mut first = hour_start + Duration::hours(1);
    if first - now < Duration::minutes(30) {
        first += Duration::hours(1);
    }
    for step in 0..CLOCK_TIMES {
        let time = first + Duration::hours(step);
        choices.push(Choice {
            deadline: now_unix + (time - now).num_seconds(),
            minutes: None,
            clock: Some(time.format("%H:%M").to_string()),
        });
    }
    choices
}

/// The choices from this moment.
pub fn choices_now() -> Vec<Choice> {
    choices(
        chrono::Local::now().naive_local(),
        muelle_shell::scheduled_shutdown::now(),
    )
}

/// A choice as the menu labels it.
pub fn label(choice: &Choice) -> String {
    let text = crate::strings::text();
    match (choice.minutes, &choice.clock) {
        (Some(60), _) => text.shutdown_in_hour.to_owned(),
        (Some(minutes), _) if minutes % 60 == 0 => text
            .shutdown_in_hours
            .replace("{n}", &(minutes / 60).to_string()),
        (Some(minutes), _) => text
            .shutdown_in_minutes
            .replace("{n}", &minutes.to_string()),
        (None, Some(clock)) => text.shutdown_at.replace("{time}", clock),
        (None, None) => String::new(),
    }
}

/// The local time of `deadline`, "22:00".
pub fn clock_of(deadline: i64) -> String {
    chrono::DateTime::from_timestamp(deadline, 0).map_or_else(String::new, |time| {
        time.with_timezone(&chrono::Local)
            .format("%H:%M")
            .to_string()
    })
}

/// Asks Windows for the shutdown, then shows its countdown.
pub fn schedule(deadline: i64) {
    match muelle_shell::scheduled_shutdown::schedule(deadline) {
        Ok(()) => crate::app::with_app("programar el apagado", |app| {
            app.show_shutdown(Some(deadline))
        }),
        Err(error) => {
            // 1190: one is pending already, perhaps set by `shutdown -s`.
            muelle_shell::log::line(&format!("programar el apagado: {error}"));
            crate::shell_work::notify_not_started();
        }
    }
}

/// Cancels it, then takes the countdown away.
pub fn cancel() {
    if let Err(error) = muelle_shell::scheduled_shutdown::cancel() {
        muelle_shell::log::line(&format!("cancelar el apagado: {error}"));
        crate::shell_work::notify_not_started();
        return;
    }
    crate::app::with_app("cancelar el apagado", |app| app.show_shutdown(None));
}

/// "1:23:45" left, or "2d 1:02:03" from a day.
pub fn countdown_text(remaining: i64) -> String {
    let remaining = remaining.max(0);
    let days = remaining / 86_400;
    let hours = remaining % 86_400 / 3_600;
    let minutes = remaining % 3_600 / 60;
    let seconds = remaining % 60;
    let time = format!("{hours}:{minutes:02}:{seconds:02}");
    if days > 0 {
        format!("{days}d {time}")
    } else {
        time
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    fn at(hour: u32, minute: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 12, 15)
            .and_then(|day| day.and_hms_opt(hour, minute, 0))
            .unwrap_or_default()
    }

    #[test]
    fn delays_come_first_then_the_next_whole_hours() {
        let now_unix = 1_000_000;
        let choices = choices(at(20, 10), now_unix);
        let delays: Vec<i64> = choices.iter().map(|c| c.deadline - now_unix).collect();
        assert_eq!(
            &delays[..5],
            &[15 * 60, 30 * 60, 3_600, 2 * 3_600, 3 * 3_600]
        );
        let clock: Vec<_> = choices[5..].iter().map(|c| c.clock.clone()).collect();
        // 20:10 → the first whole hour at least half an hour away is 21:00,
        // and the list runs past midnight.
        assert_eq!(
            clock,
            [
                Some("21:00".into()),
                Some("22:00".into()),
                Some("23:00".into()),
                Some("00:00".into()),
                Some("01:00".into()),
                Some("02:00".into()),
            ]
        );
        assert_eq!(choices[5].deadline - now_unix, 50 * 60);
    }

    #[test]
    fn a_whole_hour_under_half_an_hour_away_is_skipped() {
        let choices = choices(at(20, 40), 0);
        assert_eq!(choices[5].clock.as_deref(), Some("22:00"));
        assert_eq!(choices[5].deadline, 80 * 60);
    }

    #[test]
    fn the_countdown_reads_hours_minutes_seconds() {
        assert_eq!(countdown_text(5_025), "1:23:45");
        assert_eq!(countdown_text(309), "0:05:09");
        assert_eq!(countdown_text(0), "0:00:00");
        assert_eq!(countdown_text(-5), "0:00:00");
        assert_eq!(countdown_text(2 * 86_400 + 3_723), "2d 1:02:03");
    }
}
