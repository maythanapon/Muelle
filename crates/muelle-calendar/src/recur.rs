//! RRULE expansion in wall-clock time. Rules count days and hours on the
//! clock of the event's zone, so they run here on naive times (dressed as
//! UTC for the `rrule` crate) and the caller turns the results into instants.

use crate::ics::Error;
use crate::time::{self, When};
use chrono::{NaiveDateTime, NaiveTime, TimeZone};
use rrule::{RRule, Tz, Unvalidated};

/// The rule's wall times from `start`, those in `after..=before`, at most
/// `limit` of them. `until_wall` turns the rule's UNTIL into wall time in
/// the event's zone.
///
/// # Errors
/// `Syntax` for a rule the crate rejects, `Limit` when more than `limit`
/// times fall in the range or the rule spins without matching.
pub(crate) fn expand(
    rule: &str,
    start: NaiveDateTime,
    after: NaiveDateTime,
    before: NaiveDateTime,
    limit: u16,
    until_wall: &dyn Fn(&When) -> Result<NaiveDateTime, Error>,
) -> Result<Vec<NaiveDateTime>, Error> {
    let rule = rewrite_until(rule, until_wall)?;
    let parsed: RRule<Unvalidated> = rule.parse().map_err(|_| Error::Syntax("RRULE"))?;
    let dress = |wall: NaiveDateTime| Tz::UTC.from_utc_datetime(&wall);
    let set = parsed
        .build(dress(start))
        .map_err(|_| Error::Syntax("RRULE"))?
        .after(dress(after))
        .before(dress(before));
    let result = set.all(limit);
    if result.limited {
        return Err(Error::Limit("occurrences"));
    }
    Ok(result.dates.iter().map(|d| d.naive_utc()).collect())
}

/// UNTIL as wall time written with a `Z`, which is how the crate wants it
/// when the start is in "UTC".
fn rewrite_until(
    rule: &str,
    until_wall: &dyn Fn(&When) -> Result<NaiveDateTime, Error>,
) -> Result<String, Error> {
    let parts = rule
        .trim()
        .split(';')
        .filter(|part| !part.is_empty())
        .map(|part| {
            let Some((key, value)) = part.split_once('=') else {
                return Err(Error::Syntax("RRULE"));
            };
            if !key.trim().eq_ignore_ascii_case("UNTIL") {
                return Ok(part.to_owned());
            }
            let until = time::when(&crate::ics::Property {
                name: "UNTIL".into(),
                params: Vec::new(),
                value: value.to_owned(),
            })?;
            let wall = match until {
                // A date includes its whole day.
                When::Date(date) => {
                    date.and_time(NaiveTime::from_hms_opt(23, 59, 59).unwrap_or_default())
                }
                other => until_wall(&other)?,
            };
            Ok(format!("UNTIL={}", wall.format("%Y%m%dT%H%M%SZ")))
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(parts.join(";"))
}
