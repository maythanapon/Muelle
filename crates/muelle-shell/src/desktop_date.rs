//! What the date on the desktop says and in which color, for the Dock, which
//! draws it, and for Settings, which previews it.

pub mod font;
mod ink;

pub use ink::{Area, Sample, choose, is_light, needs_sample};

use muelle_config::{DateFormat, DesktopDate};
use serde::Serialize;
use windows::{
    Win32::{
        Globalization::{GetLocaleInfoEx, LOCALE_SLONGDATE},
        Graphics::Gdi::{COLOR_DESKTOP, GetSysColor},
    },
    core::{HSTRING, PCWSTR, w},
};

use crate::system;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Words {
    pub day: String,
    /// Empty when not shown, as the time.
    pub date: String,
    pub time: String,
}

/// Today and now, in the language of the user's Windows region.
#[must_use]
pub fn words(settings: &DesktopDate) -> Words {
    let locale = system::user_locale().unwrap_or_default();
    let case = |text: String| {
        if settings.uppercase {
            uppercase(&text, &locale)
        } else {
            text
        }
    };
    let shown = |on: bool, text: fn(DateFormat) -> String| {
        if on {
            text(settings.format)
        } else {
            String::new()
        }
    };
    Words {
        day: case(system::clock_lines(w!("dddd")).date),
        date: case(shown(settings.show_date, date_line)),
        time: case(shown(settings.show_time, |_| {
            format!("- {} -", system::clock_time(false))
        })),
    }
}

fn date_line(format: DateFormat) -> String {
    let month = system::clock_lines(w!("MMMM")).date;
    // A month in other scripts has its own order and signs.
    let ours = month.chars().any(char::is_alphabetic)
        && month.chars().all(|letter| u32::from(letter) < 0x0590);
    if format == DateFormat::Styled && ours {
        return system::clock_lines(w!("d MMMM, yyyy.")).date;
    }
    let mut picture = [0; 128];
    // SAFETY: The buffer lives for the call, which returns the length written
    // including the terminator (0 on failure).
    let length = unsafe { GetLocaleInfoEx(None, LOCALE_SLONGDATE, Some(&mut picture)) };
    let picture = String::from_utf16_lossy(&picture[..(length - 1).max(0) as usize]);
    let picture = HSTRING::from(without_weekday(&picture));
    system::clock_lines(PCWSTR(picture.as_ptr())).date
}

/// A long date's picture without the day of the week, which stands above it.
fn without_weekday(picture: &str) -> String {
    let (mut kept, mut quoted) = (String::new(), false);
    let mut rest = picture;
    while let Some(letter) = rest.chars().next() {
        let run = rest.len() - rest.trim_start_matches(letter).len();
        let same = &rest[..run];
        if letter == '\'' && run % 2 == 1 {
            quoted = !quoted;
        }
        if quoted || letter != 'd' || run < 3 {
            kept.push_str(same);
        }
        rest = &rest[run..];
    }
    kept.trim_matches([' ', ',', '،', '،']).to_owned()
}

/// Turkish and Azeri keep the dot of their i.
fn uppercase(text: &str, locale: &str) -> String {
    if locale.starts_with("tr") || locale.starts_with("az") {
        text.replace('i', "İ").to_uppercase()
    } else {
        text.to_uppercase()
    }
}

/// The desktop's own color, seen without a wallpaper.
#[must_use]
pub fn desktop_color() -> [u8; 3] {
    // SAFETY: Plain query.
    let color = unsafe { GetSysColor(COLOR_DESKTOP) };
    [color as u8, (color >> 8) as u8, (color >> 16) as u8]
}

/// Reads the wallpaper behind `area` of the display that `window` is on, of
/// `aspect` (width / height). Slow: for a worker thread.
#[must_use]
pub fn sample(window: isize, aspect: f32, area: Area) -> Sample {
    crate::imagery::wallpaper_preview(window)
        .and_then(|picture| Sample::read(&picture, aspect, area))
        .unwrap_or_else(|| Sample::plain(desktop_color()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capitals_follow_the_language() {
        assert_eq!(uppercase("salı pazartesi", "tr-TR"), "SALI PAZARTESİ");
        assert_eq!(uppercase("miércoles", "es-PE"), "MIÉRCOLES");
    }

    #[test]
    fn a_regional_date_does_not_repeat_the_day() {
        for (picture, wanted) in [
            ("dddd, MMMM d, yyyy", "MMMM d, yyyy"),
            ("dddd, d 'de' MMMM 'de' yyyy", "d 'de' MMMM 'de' yyyy"),
            ("yyyy'년' M'월' d'일' dddd", "yyyy'년' M'월' d'일'"),
            ("yyyy'年'M'月'd'日'", "yyyy'年'M'月'd'日'"),
            ("d 'dddd' MMMM", "d 'dddd' MMMM"),
        ] {
            assert_eq!(without_weekday(picture), wanted);
        }
    }

    #[test]
    fn it_writes_the_day_the_date_and_the_time() {
        let mut settings = DesktopDate::default();
        let all = words(&settings);
        assert!(!all.day.is_empty() && !all.date.is_empty());
        assert!(all.time.starts_with("- ") && all.time.ends_with(" -"));
        settings.format = DateFormat::Regional;
        assert!(!words(&settings).date.is_empty());
        (settings.show_date, settings.show_time) = (false, false);
        let bare = words(&settings);
        assert_eq!((bare.date.as_str(), bare.time.as_str()), ("", ""));
    }
}
