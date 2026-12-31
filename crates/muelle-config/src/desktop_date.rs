//! The day, the date and the time written on the desktop.

use serde::{Deserialize, Serialize};

pub const DATE_SIZE_RANGE: (u32, u32) = (50, 250);
pub const DATE_SPACING_RANGE: (u32, u32) = (0, 60);
pub const DATE_OPACITY_RANGE: (u32, u32) = (30, 100);
/// `DesktopDatePlace` measures the display in this many steps.
pub const DATE_PLACE_STEPS: u32 = 10_000;

const DEFAULT_COLOR: &str = "#ffd27a";

/// How its color is chosen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DateColor {
    /// The wallpaper's own main color, as light or dark as it must be.
    Wallpaper,
    Light,
    Dark,
    /// `DesktopDate::custom_color`.
    Custom,
    /// White or nearly black, whichever reads best on the wallpaper there.
    #[default]
    #[serde(other)]
    Auto,
}

/// The letters of the day.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DateFont {
    Modern,
    /// The user's own: `DesktopDate::font_file`.
    File,
    #[default]
    #[serde(other)]
    Futuristic,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DateAlign {
    Left,
    Right,
    #[default]
    #[serde(other)]
    Center,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DateFormat {
    /// As the Windows region writes it.
    Regional,
    /// "14 November, 2026."
    #[default]
    #[serde(other)]
    Styled,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DesktopDate {
    /// Off by default: the desktop is the user's.
    pub enabled: bool,
    /// Percent of its normal size.
    pub size: u32,
    pub color: DateColor,
    /// "#rrggbb".
    pub custom_color: String,
    pub opacity: u32,
    pub shadow: bool,
    pub font: DateFont,
    /// Muelle's copy of the font the user picked.
    pub font_file: Option<String>,
    /// Space between the day's letters, in percent of their height.
    pub spacing: u32,
    pub align: DateAlign,
    pub uppercase: bool,
    pub show_date: bool,
    pub format: DateFormat,
    pub show_time: bool,
    /// Clicks go through it to the desktop, and it cannot be dragged.
    pub locked: bool,
}

impl Default for DesktopDate {
    fn default() -> Self {
        Self {
            enabled: false,
            size: 100,
            color: DateColor::Auto,
            custom_color: DEFAULT_COLOR.into(),
            opacity: 100,
            shadow: true,
            font: DateFont::Futuristic,
            font_file: None,
            spacing: 24,
            align: DateAlign::Center,
            uppercase: true,
            show_date: true,
            format: DateFormat::Styled,
            show_time: true,
            locked: false,
        }
    }
}

impl DesktopDate {
    #[must_use]
    pub fn sanitized(mut self) -> Self {
        let within = |value: u32, (low, high): (u32, u32)| value.clamp(low, high);
        self.size = within(self.size, DATE_SIZE_RANGE);
        self.opacity = within(self.opacity, DATE_OPACITY_RANGE);
        self.spacing = within(self.spacing, DATE_SPACING_RANGE);
        if self.custom_rgb().is_none() {
            self.custom_color = DEFAULT_COLOR.into();
        }
        self.font_file = self
            .font_file
            .map(|file| file.trim().to_owned())
            .filter(|file| !file.is_empty());
        self
    }

    #[must_use]
    pub fn custom_rgb(&self) -> Option<[u8; 3]> {
        let digits = self.custom_color.strip_prefix('#')?;
        if digits.len() != 6 || !digits.is_ascii() {
            return None;
        }
        let value = u32::from_str_radix(digits, 16).ok()?;
        Some([(value >> 16) as u8, (value >> 8) as u8, value as u8])
    }
}

/// Where it stands. Apart from `DesktopDate`, because dragging it changes this
/// from the desktop while Settings may be open with the rest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DesktopDatePlace {
    /// The edge it is aligned to, or its middle, across the display.
    pub x: u32,
    /// Its top, down the display.
    pub y: u32,
    /// The display's identity; the primary one without it.
    pub monitor: Option<String>,
}

impl Default for DesktopDatePlace {
    fn default() -> Self {
        Self {
            x: DATE_PLACE_STEPS / 2,
            y: 2_400,
            monitor: None,
        }
    }
}

impl DesktopDatePlace {
    #[must_use]
    pub fn sanitized(mut self) -> Self {
        self.x = self.x.min(DATE_PLACE_STEPS);
        self.y = self.y.min(DATE_PLACE_STEPS);
        self.monitor = self.monitor.filter(|id| {
            !id.trim().is_empty() && id.len() <= 512 && !id.chars().any(char::is_control)
        });
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Config;

    #[test]
    fn it_is_off_until_chosen_and_keeps_what_is_saved() -> Result<(), serde_json::Error> {
        let older: Config = serde_json::from_str("{}")?;
        assert!(!older.desktop_date.enabled);
        assert_eq!(older.desktop_date_place, DesktopDatePlace::default());
        let chosen: Config = serde_json::from_str(
            r#"{"desktopDate":{"enabled":true,"color":"wallpaper","font":"file"},"desktopDatePlace":{"x":120}}"#,
        )?;
        assert!(chosen.desktop_date.enabled && chosen.desktop_date.show_time);
        assert_eq!(chosen.desktop_date.color, DateColor::Wallpaper);
        assert_eq!(chosen.desktop_date.font, DateFont::File);
        assert_eq!(
            (chosen.desktop_date_place.x, chosen.desktop_date_place.y),
            (120, 2_400)
        );
        Ok(())
    }

    #[test]
    fn a_hand_edited_file_is_brought_back_into_range() {
        let date = DesktopDate {
            size: 9_000,
            opacity: 0,
            spacing: 500,
            custom_color: "#12345é".into(),
            font_file: Some("  ".into()),
            ..DesktopDate::default()
        }
        .sanitized();
        assert_eq!((date.size, date.opacity, date.spacing), (250, 30, 60));
        assert_eq!(
            (date.custom_rgb(), date.font_file),
            (Some([255, 210, 122]), None)
        );
        let place = DesktopDatePlace {
            x: 99_999,
            y: 99_999,
            monitor: Some("\u{7}".into()),
        }
        .sanitized();
        assert_eq!((place.x, place.y, place.monitor), (10_000, 10_000, None));
    }
}
