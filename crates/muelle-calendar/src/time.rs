//! DATE, DATE-TIME and DURATION values.

use crate::ics::{Error, Property};
use chrono::{Duration, NaiveDate, NaiveDateTime};

/// A start, end or recurrence date as the feed wrote it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum When {
    /// An all-day date.
    Date(NaiveDate),
    /// No zone at all: read in Windows' local zone.
    Floating(NaiveDateTime),
    /// Ends in `Z`.
    Utc(NaiveDateTime),
    /// Wall time in a `TZID`.
    Zoned(NaiveDateTime, String),
}

impl When {
    /// The wall-clock time as written (midnight for a date).
    #[must_use]
    pub fn wall(&self) -> NaiveDateTime {
        match self {
            Self::Date(date) => date.and_time(chrono::NaiveTime::MIN),
            Self::Floating(wall) | Self::Utc(wall) | Self::Zoned(wall, _) => *wall,
        }
    }

    #[must_use]
    pub fn is_date(&self) -> bool {
        matches!(self, Self::Date(_))
    }
}

/// The property's single value. A list (`RDATE:a,b`) is read by [`whens`].
///
/// # Errors
/// `Syntax` when the value is no date.
pub fn when(prop: &Property) -> Result<When, Error> {
    value(&prop.value, prop.param("TZID"), prop.param("VALUE"))
}

/// Every value of a list property such as `EXDATE:a,b`. `VALUE=PERIOD`
/// entries keep only their start.
///
/// # Errors
/// `Syntax` when any value is no date.
pub fn whens(prop: &Property) -> Result<Vec<When>, Error> {
    prop.value
        .split(',')
        .filter(|part| !part.trim().is_empty())
        .map(|part| {
            let start = part.split('/').next().unwrap_or(part);
            value(start, prop.param("TZID"), prop.param("VALUE"))
        })
        .collect()
}

fn value(text: &str, tzid: Option<&str>, kind: Option<&str>) -> Result<When, Error> {
    const BAD: Error = Error::Syntax("date");
    let text = text.trim();
    let date = |digits: &str| NaiveDate::parse_from_str(digits, "%Y%m%d").map_err(|_| BAD);
    if kind.is_some_and(|kind| kind.eq_ignore_ascii_case("DATE")) || text.len() == 8 {
        return text.get(..8).ok_or(BAD).and_then(date).map(When::Date);
    }
    let (body, utc) = match text.strip_suffix(['Z', 'z']) {
        Some(body) => (body, true),
        None => (text, false),
    };
    let wall = NaiveDateTime::parse_from_str(body, "%Y%m%dT%H%M%S").map_err(|_| BAD)?;
    Ok(match (utc, tzid) {
        (true, _) => When::Utc(wall),
        (false, Some(zone)) => When::Zoned(wall, zone.to_owned()),
        (false, None) => When::Floating(wall),
    })
}

/// An RFC 5545 duration such as `P1W`, `P1DT2H` or `-PT15M`.
///
/// # Errors
/// `Syntax` for anything else.
pub fn duration(text: &str) -> Result<Duration, Error> {
    const BAD: Error = Error::Syntax("duration");
    let text = text.trim();
    let (negative, rest) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    let rest = rest.strip_prefix(['P', 'p']).ok_or(BAD)?;
    let mut total = Duration::zero();
    let mut number = String::new();
    let mut in_time = false;
    let mut parts = 0;
    for c in rest.chars() {
        match c.to_ascii_uppercase() {
            'T' if number.is_empty() => in_time = true,
            digit if digit.is_ascii_digit() => number.push(digit),
            unit => {
                let n: i64 = number.parse().map_err(|_| BAD)?;
                number.clear();
                total += match (unit, in_time) {
                    ('W', false) => Duration::weeks(n),
                    ('D', false) => Duration::days(n),
                    ('H', true) => Duration::hours(n),
                    ('M', true) => Duration::minutes(n),
                    ('S', true) => Duration::seconds(n),
                    _ => return Err(BAD),
                };
                parts += 1;
            }
        }
    }
    if parts == 0 || !number.is_empty() {
        return Err(BAD);
    }
    Ok(if negative { -total } else { total })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prop(line: &str) -> Property {
        let cal = crate::ics::parse(
            format!("BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\n{line}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n")
                .as_bytes(),
        )
        .unwrap();
        cal.children[0].props[0].clone()
    }

    fn at(y: i32, m: u32, d: u32, h: u32, min: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(y, m, d)
            .unwrap()
            .and_hms_opt(h, min, 0)
            .unwrap()
    }

    #[test]
    fn reads_each_kind_of_date() {
        let date = NaiveDate::from_ymd_opt(2026, 3, 10).unwrap();
        assert_eq!(
            when(&prop("DTSTART;VALUE=DATE:20260310")).unwrap(),
            When::Date(date)
        );
        assert_eq!(when(&prop("DTSTART:20260310")).unwrap(), When::Date(date));
        assert_eq!(
            when(&prop("DTSTART:20260310T150000Z")).unwrap(),
            When::Utc(at(2026, 3, 10, 15, 0))
        );
        assert_eq!(
            when(&prop("DTSTART:20260312T233000")).unwrap(),
            When::Floating(at(2026, 3, 12, 23, 30))
        );
        assert_eq!(
            when(&prop("DTSTART;TZID=America/New_York:20260308T090000")).unwrap(),
            When::Zoned(at(2026, 3, 8, 9, 0), "America/New_York".into())
        );
    }

    #[test]
    fn a_bad_date_is_a_syntax_error() {
        assert!(matches!(
            when(&prop("DTSTART:NOT-A-DATE")),
            Err(Error::Syntax(_))
        ));
    }

    #[test]
    fn lists_split_on_commas() {
        let list = whens(&prop("EXDATE:20260301T100000Z,20260302T100000Z")).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[1], When::Utc(at(2026, 3, 2, 10, 0)));
    }

    #[test]
    fn durations() {
        assert_eq!(duration("PT1H").unwrap(), Duration::hours(1));
        assert_eq!(duration("P1W").unwrap(), Duration::weeks(1));
        assert_eq!(
            duration("P1DT2H30M15S").unwrap(),
            Duration::days(1) + Duration::hours(2) + Duration::minutes(30) + Duration::seconds(15)
        );
        assert_eq!(duration("-PT15M").unwrap(), -Duration::minutes(15));
        assert_eq!(duration("+P2D").unwrap(), Duration::days(2));
        assert!(duration("1H").is_err());
        assert!(duration("P").is_err());
    }
}
