//! Time zones: the feed's own `VTIMEZONE` blocks first, then IANA names,
//! then Windows names (Outlook writes "SE Asia Standard Time").

use crate::ics::{Component, Error};
use crate::recur;
use crate::time::{self, When};
use chrono::{
    DateTime, Duration, Months, NaiveDate, NaiveDateTime, NaiveTime, Offset, TimeZone, Utc,
};
use chrono_tz::Tz;
use std::{collections::HashMap, str::FromStr};

/// The zones one feed can name.
pub struct Zones {
    embedded: HashMap<String, Embedded>,
}

/// A `VTIMEZONE` as its list of changes.
struct Embedded {
    /// The offset before the first change: that observance's TZOFFSETFROM.
    initial: i32,
    /// Instants of change and the offset from then on, in order.
    changes: Vec<(DateTime<Utc>, i32)>,
}

impl Embedded {
    fn offset_at(&self, utc: DateTime<Utc>) -> i32 {
        let after = self.changes.partition_point(|(at, _)| *at <= utc);
        after
            .checked_sub(1)
            .map_or(self.initial, |i| self.changes[i].1)
    }
}

/// Seconds east of UTC at an instant.
type OffsetAt<'a> = Box<dyn Fn(DateTime<Utc>) -> i32 + 'a>;

const MAX_CHANGES: usize = 10_000;

impl Zones {
    /// Reads the feed's `VTIMEZONE` blocks, with transitions up to two
    /// years past `until`.
    ///
    /// # Errors
    /// `Syntax` for a block without its offsets, `Limit` for too many
    /// transitions.
    pub fn from_calendar(calendar: &Component, until: NaiveDate) -> Result<Self, Error> {
        let horizon = until
            .checked_add_months(Months::new(24))
            .unwrap_or(until)
            .and_time(NaiveTime::MIN);
        let mut embedded = HashMap::new();
        for zone in calendar.children_named("VTIMEZONE") {
            let id = zone.get("TZID").ok_or(Error::Syntax("TZID"))?.value.trim();
            embedded.insert(id.to_owned(), embedded_zone(zone, horizon)?);
        }
        Ok(Self { embedded })
    }

    /// The instant a wall-clock time in `tzid` names. A time skipped by a
    /// change to summer time takes the offset from before the change; a
    /// repeated one takes the earlier instant.
    ///
    /// # Errors
    /// `Zone` when `tzid` is unknown.
    pub fn to_utc(&self, local: NaiveDateTime, tzid: &str) -> Result<DateTime<Utc>, Error> {
        let offset_at = self.offsets(tzid)?;
        let naive_utc = local.and_utc();
        let day = Duration::days(1);
        let before = offset_at(naive_utc - day);
        let after = offset_at(naive_utc + day);
        let candidates = [before, after]
            .into_iter()
            .map(|offset| naive_utc - Duration::seconds(i64::from(offset)))
            .filter(|utc| Duration::seconds(i64::from(offset_at(*utc))) == naive_utc - *utc)
            .min();
        Ok(candidates.unwrap_or(naive_utc - Duration::seconds(i64::from(before))))
    }

    /// The wall-clock time in `tzid` at an instant.
    ///
    /// # Errors
    /// `Zone` when `tzid` is unknown.
    pub fn to_wall(&self, utc: DateTime<Utc>, tzid: &str) -> Result<NaiveDateTime, Error> {
        let offset_at = self.offsets(tzid)?;
        Ok(utc.naive_utc() + Duration::seconds(i64::from(offset_at(utc))))
    }

    /// Seconds east of UTC at an instant, for one zone.
    fn offsets<'a>(&'a self, tzid: &str) -> Result<OffsetAt<'a>, Error> {
        let tzid = tzid.trim();
        if let Some(zone) = self.embedded.get(tzid) {
            return Ok(Box::new(move |utc| zone.offset_at(utc)));
        }
        let tz = iana(tzid).ok_or(Error::Zone)?;
        Ok(Box::new(move |utc: DateTime<Utc>| {
            tz.offset_from_utc_datetime(&utc.naive_utc())
                .fix()
                .local_minus_utc()
        }))
    }
}

/// An IANA name, or a Windows name mapped to one by Windows' own ICU.
fn iana(tzid: &str) -> Option<Tz> {
    // Some writers prefix a path: "/mozilla.org/20050126_1/Europe/Madrid".
    let named = |name: &str| {
        Tz::from_str(name).ok().or_else(|| {
            let mut parts: Vec<&str> = name.trim_matches('/').split('/').collect();
            while parts.len() > 2 {
                parts.remove(0);
                if let Ok(tz) = Tz::from_str(&parts.join("/")) {
                    return Some(tz);
                }
            }
            None
        })
    };
    named(tzid).or_else(|| windows_zone(tzid).and_then(|id| Tz::from_str(&id).ok()))
}

fn windows_zone(name: &str) -> Option<String> {
    use windows::Win32::Globalization::{U_ZERO_ERROR, UErrorCode, ucal_getTimeZoneIDForWindowsID};
    let wide: Vec<u16> = name.encode_utf16().collect();
    let mut id = [0u16; 128];
    let mut status: UErrorCode = U_ZERO_ERROR;
    // SAFETY: Both buffers live for the call and their lengths are passed;
    // a null region means the zone's main region.
    let len = unsafe {
        ucal_getTimeZoneIDForWindowsID(
            wide.as_ptr(),
            i32::try_from(wide.len()).ok()?,
            windows::core::PCSTR::null(),
            id.as_mut_ptr(),
            id.len() as i32,
            &mut status,
        )
    };
    let len = usize::try_from(len).ok()?;
    (status.0 <= 0 && len > 0 && len <= id.len()).then(|| String::from_utf16_lossy(&id[..len]))
}

fn embedded_zone(zone: &Component, horizon: NaiveDateTime) -> Result<Embedded, Error> {
    let mut changes = Vec::new();
    let mut first: Option<(DateTime<Utc>, i32)> = None;
    for observance in zone
        .children
        .iter()
        .filter(|c| c.name == "STANDARD" || c.name == "DAYLIGHT")
    {
        let from = offset(observance.get("TZOFFSETFROM"))?;
        let to = offset(observance.get("TZOFFSETTO"))?;
        let start = time::when(observance.get("DTSTART").ok_or(Error::Syntax("DTSTART"))?)?.wall();
        let mut walls = vec![start];
        for rule in observance.all("RRULE") {
            // A zone's UNTIL is in UTC; its wall time is close enough at this
            // scale (an hour either side of a change years away).
            let until = |w: &When| Ok(w.wall() + Duration::seconds(i64::from(from)));
            walls.extend(recur::expand(
                &rule.value,
                start,
                start,
                horizon,
                u16::MAX,
                &until,
            )?);
        }
        for rdate in observance.all("RDATE") {
            walls.extend(time::whens(rdate)?.iter().map(When::wall));
        }
        for wall in walls {
            if wall > horizon {
                continue;
            }
            let at = wall.and_utc() - Duration::seconds(i64::from(from));
            if first.is_none_or(|(earliest, _)| at < earliest) {
                first = Some((at, from));
            }
            changes.push((at, to));
            if changes.len() > MAX_CHANGES {
                return Err(Error::Limit("time zone changes"));
            }
        }
    }
    let (_, initial) = first.ok_or(Error::Syntax("empty time zone"))?;
    changes.sort_by_key(|(at, _)| *at);
    changes.dedup_by_key(|(at, _)| *at);
    Ok(Embedded { initial, changes })
}

/// `+0530`, `-0400` or `+053000` in seconds east of UTC.
fn offset(prop: Option<&crate::ics::Property>) -> Result<i32, Error> {
    const BAD: Error = Error::Syntax("time zone offset");
    let text = prop.ok_or(BAD)?.value.trim();
    let sign = match text.as_bytes().first() {
        Some(b'+') => 1,
        Some(b'-') => -1,
        _ => return Err(BAD),
    };
    let digits = &text[1..];
    if !(digits.len() == 4 || digits.len() == 6) || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(BAD);
    }
    let field = |range: std::ops::Range<usize>| {
        digits
            .get(range)
            .map_or(0, |d| d.parse::<i32>().unwrap_or(0))
    };
    Ok(sign * (field(0..2) * 3600 + field(2..4) * 60 + field(4..6)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Timelike;

    fn fixture() -> Zones {
        let cal =
            crate::ics::parse(include_bytes!("../tests/fixtures/zones-revisions.ics")).unwrap();
        Zones::from_calendar(&cal, NaiveDate::from_ymd_opt(2027, 9, 1).unwrap()).unwrap()
    }

    fn at(y: i32, m: u32, d: u32, h: u32, min: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(y, m, d)
            .unwrap()
            .and_hms_opt(h, min, 0)
            .unwrap()
    }

    fn utc(y: i32, m: u32, d: u32, h: u32, min: u32) -> DateTime<Utc> {
        at(y, m, d, h, min).and_utc()
    }

    #[test]
    fn embedded_fixed_offset() {
        let zones = fixture();
        assert_eq!(
            zones
                .to_utc(at(2026, 3, 5, 12, 0), "Custom/Synthetic")
                .unwrap(),
            utc(2026, 3, 5, 6, 30)
        );
    }

    #[test]
    fn embedded_recurring_dst() {
        let zones = fixture();
        let start = zones
            .to_utc(at(2026, 3, 8, 1, 30), "Custom/Daylight")
            .unwrap();
        let end = zones
            .to_utc(at(2026, 3, 8, 3, 30), "Custom/Daylight")
            .unwrap();
        assert_eq!(end - start, chrono::Duration::hours(1));
        // And back in November.
        let winter = zones
            .to_utc(at(2026, 12, 1, 12, 0), "Custom/Daylight")
            .unwrap();
        assert_eq!(winter.hour(), 17);
    }

    #[test]
    fn before_first_transition_uses_offset_from() {
        let zones = fixture();
        assert_eq!(
            zones
                .to_utc(at(2026, 3, 5, 12, 0), "Custom/Late")
                .unwrap()
                .hour(),
            10
        );
        assert_eq!(
            zones
                .to_utc(at(2026, 7, 1, 12, 0), "Custom/Late")
                .unwrap()
                .hour(),
            9
        );
    }

    #[test]
    fn iana_zone() {
        let zones = fixture();
        assert_eq!(
            zones
                .to_utc(at(2026, 7, 1, 12, 0), "Europe/Madrid")
                .unwrap(),
            utc(2026, 7, 1, 10, 0)
        );
        assert_eq!(
            zones
                .to_wall(utc(2026, 1, 1, 10, 0), "Europe/Madrid")
                .unwrap(),
            at(2026, 1, 1, 11, 0)
        );
    }

    #[test]
    fn iana_gap_takes_offset_before_the_change() {
        let zones = fixture();
        // 02:30 does not exist in Madrid on 29 March 2026: read at +01:00.
        assert_eq!(
            zones
                .to_utc(at(2026, 3, 29, 2, 30), "Europe/Madrid")
                .unwrap(),
            utc(2026, 3, 29, 1, 30)
        );
    }

    #[test]
    fn windows_zone_name() {
        let zones = fixture();
        assert_eq!(
            zones
                .to_utc(at(2026, 1, 1, 12, 0), "SE Asia Standard Time")
                .unwrap(),
            utc(2026, 1, 1, 5, 0)
        );
    }

    #[test]
    fn unknown_zone_errors() {
        let zones = fixture();
        assert_eq!(
            zones.to_utc(at(2026, 1, 1, 12, 0), "Nowhere/Special"),
            Err(Error::Zone)
        );
    }
}
