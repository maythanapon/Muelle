//! When rain is next expected, from the hourly forecast: the menu bar's rain
//! badge, as the my-gadget weather gadget showed it.

use crate::{Condition, Hour};

/// How far ahead the badge looks.
const AHEAD_HOURS: i64 = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RainSoon {
    /// It is raining now.
    Now,
    /// The first rainy forecast hour starts within this many hours, 1 to 6,
    /// rounded up.
    InHours(u8),
}

fn rainy(condition: Condition) -> bool {
    matches!(
        condition,
        Condition::Drizzle
            | Condition::Rain
            | Condition::FreezingRain
            | Condition::Showers
            | Condition::Thunderstorm
    )
}

/// Rain now, or the first hour within six that forecasts it; `None` when
/// none does. `now` and each hour's time are Unix seconds. An hourly
/// forecast, not radar: it can be an hour out either way.
pub fn rain_soon(current: Condition, hours: &[Hour], now: i64) -> Option<RainSoon> {
    if rainy(current) {
        return Some(RainSoon::Now);
    }
    hours
        .iter()
        .filter(|hour| hour.time > now && hour.time - now <= AHEAD_HOURS * 3_600)
        .find(|hour| rainy(hour.condition))
        .map(|hour| {
            let ahead = (hour.time - now + 3_599) / 3_600;
            RainSoon::InHours(ahead.clamp(1, AHEAD_HOURS) as u8)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: i64 = 3_600;

    fn hour(time: i64, condition: Condition) -> Hour {
        Hour {
            time,
            temperature_c: 30.0,
            feels_like_c: None,
            wind_kmh: None,
            condition,
            precipitation_percent: None,
            is_day: None,
        }
    }

    #[test]
    fn rain_now_wins_over_the_forecast() {
        let hours = [hour(HOUR, Condition::Clear)];
        assert_eq!(
            rain_soon(Condition::Thunderstorm, &hours, 0),
            Some(RainSoon::Now)
        );
        assert_eq!(rain_soon(Condition::Drizzle, &[], 0), Some(RainSoon::Now));
    }

    #[test]
    fn the_first_rainy_hour_within_six_is_rounded_up() {
        let now = 10 * HOUR + 20 * 60; // 10:20
        let hours = [
            hour(10 * HOUR, Condition::Rain), // already begun: not "ahead"
            hour(11 * HOUR, Condition::Overcast),
            hour(12 * HOUR, Condition::Showers), // 1h40 away
            hour(13 * HOUR, Condition::Rain),
        ];
        assert_eq!(
            rain_soon(Condition::Overcast, &hours, now),
            Some(RainSoon::InHours(2))
        );
    }

    #[test]
    fn every_kind_of_rain_counts_and_snow_and_fog_do_not() {
        for rainy in [
            Condition::Drizzle,
            Condition::Rain,
            Condition::FreezingRain,
            Condition::Showers,
            Condition::Thunderstorm,
        ] {
            assert_eq!(
                rain_soon(Condition::Clear, &[hour(HOUR, rainy)], 0),
                Some(RainSoon::InHours(1)),
                "{rainy:?}"
            );
        }
        for dry in [Condition::Snow, Condition::Fog, Condition::Unknown] {
            assert_eq!(rain_soon(Condition::Clear, &[hour(HOUR, dry)], 0), None);
        }
    }

    #[test]
    fn rain_beyond_six_hours_is_not_shown() {
        let hours = [
            hour(6 * HOUR, Condition::Rain),
            hour(7 * HOUR, Condition::Rain),
        ];
        assert_eq!(
            rain_soon(Condition::Clear, &hours, 0),
            Some(RainSoon::InHours(6))
        );
        assert_eq!(rain_soon(Condition::Clear, &hours[1..], 0), None);
    }
}
