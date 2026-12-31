//! A color for the date that reads well on the wallpaper behind it.

use muelle_config::{DateColor, DesktopDate};

use crate::icons::IconImage;

const LIGHT: [u8; 3] = [255, 255, 255];
const DARK: [u8; 3] = [22, 23, 27];

/// What the color depends on, read from the wallpaper.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    /// Brightness behind the text, 0 to 1: a dark, a middle and a bright part.
    behind: [f32; 3],
    /// The hue that stands out in the whole picture, 0 to 6, if any does.
    hue: Option<f32>,
}

/// A part of the display: left, top, right and bottom, 0 to 1.
pub type Area = [f32; 4];

fn linear(channel: u8) -> f32 {
    let c = f32::from(channel) / 255.0;
    if c <= 0.040_45 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// The luminance of WCAG 2.
fn luminance([r, g, b]: [u8; 3]) -> f32 {
    0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
}

fn contrast(one: f32, other: f32) -> f32 {
    (one.max(other) + 0.05) / (one.min(other) + 0.05)
}

/// Hue (0 to 6), saturation and lightness.
fn hsl([r, g, b]: [u8; 3]) -> (f32, f32, f32) {
    let [r, g, b] = [r, g, b].map(|c| f32::from(c) / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let (range, light) = (max - min, (max + min) / 2.0);
    if range < 0.001 {
        return (0.0, 0.0, light);
    }
    let hue = if max == r {
        ((g - b) / range).rem_euclid(6.0)
    } else if max == g {
        (b - r) / range + 2.0
    } else {
        (r - g) / range + 4.0
    };
    (
        hue,
        range / (1.0 - (2.0 * light - 1.0).abs()).max(0.001),
        light,
    )
}

fn from_hsl(hue: f32, saturation: f32, light: f32) -> [u8; 3] {
    let chroma = (1.0 - (2.0 * light - 1.0).abs()) * saturation;
    let second = chroma * (1.0 - (hue.rem_euclid(2.0) - 1.0).abs());
    let (r, g, b) = match hue as u32 {
        0 => (chroma, second, 0.0),
        1 => (second, chroma, 0.0),
        2 => (0.0, chroma, second),
        3 => (0.0, second, chroma),
        4 => (second, 0.0, chroma),
        _ => (chroma, 0.0, second),
    };
    [r, g, b].map(|c| {
        ((c + light - chroma / 2.0) * 255.0)
            .round()
            .clamp(0.0, 255.0) as u8
    })
}

impl Sample {
    /// A desktop of one color.
    #[must_use]
    pub fn plain(color: [u8; 3]) -> Self {
        let (hue, saturation, _) = hsl(color);
        Self {
            behind: [luminance(color); 3],
            hue: (saturation > 0.2).then_some(hue),
        }
    }

    /// Reads `picture`, which fills a display of `aspect` (width / height)
    /// as Windows does by default: whole height or width, cut at the sides.
    #[must_use]
    pub fn read(picture: &IconImage, aspect: f32, area: Area) -> Option<Self> {
        let (width, height) = (picture.width as f32, picture.height as f32);
        if width < 1.0 || height < 1.0 || picture.bgra.len() < (width * height) as usize * 4 {
            return None;
        }
        let (shown_w, shown_h) = if width / height > aspect {
            (height * aspect, height)
        } else {
            (width, width / aspect)
        };
        let (left, top) = ((width - shown_w) / 2.0, (height - shown_h) / 2.0);
        let inside = |x: u32, y: u32| {
            let (x, y) = (
                (x as f32 + 0.5 - left) / shown_w,
                (y as f32 + 0.5 - top) / shown_h,
            );
            x >= area[0] && x <= area[2] && y >= area[1] && y <= area[3]
        };
        let mut behind = Vec::new();
        let mut hues = [0.0_f32; 24];
        for (index, &[b, g, r, _]) in picture.bgra.as_chunks::<4>().0.iter().enumerate() {
            let (x, y) = (index as u32 % picture.width, index as u32 / picture.width);
            if inside(x, y) {
                behind.push(luminance([r, g, b]));
            }
            let (hue, saturation, light) = hsl([r, g, b]);
            // Vivid colors count; almost black or white ones have no hue.
            let vivid = saturation * (1.0 - (2.0 * light - 1.0).abs());
            if vivid > 0.12 {
                hues[(hue * 4.0) as usize % 24] += vivid;
            }
        }
        if behind.is_empty() {
            return None;
        }
        behind.sort_by(f32::total_cmp);
        let at = |part: f32| behind[((behind.len() - 1) as f32 * part) as usize];
        let (best, weight) = hues
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map_or((0, 0.0), |(index, weight)| (index, *weight));
        Some(Self {
            behind: [at(0.1), at(0.5), at(0.9)],
            hue: (weight > 0.01 * width * height).then_some((best as f32 + 0.5) / 4.0),
        })
    }

    /// The least contrast of `color` with what is behind it.
    fn worst(&self, color: [u8; 3]) -> f32 {
        let ink = luminance(color);
        self.behind
            .iter()
            .map(|&part| contrast(ink, part))
            .fold(f32::INFINITY, f32::min)
    }

    fn wants_light(&self) -> bool {
        // On a tie the middle decides, and white with its shadow holds better.
        let (light, dark) = (self.worst(LIGHT), self.worst(DARK));
        if (light - dark).abs() < 0.6 {
            self.behind[1] < 0.4
        } else {
            light > dark
        }
    }

    fn tinted(&self) -> [u8; 3] {
        let light = self.wants_light();
        let plain = if light { LIGHT } else { DARK };
        let Some(hue) = self.hue else {
            return plain;
        };
        // From a clear color towards white or black until it reads well.
        for step in 0..12 {
            let step = step as f32 / 12.0;
            let color = if light {
                from_hsl(hue, 0.9, 0.72 + 0.25 * step)
            } else {
                from_hsl(hue, 0.7, 0.30 - 0.24 * step)
            };
            if contrast(luminance(color), self.behind[1]) >= 4.5 && self.worst(color) >= 2.5 {
                return color;
            }
        }
        if light {
            from_hsl(hue, 0.9, 0.95)
        } else {
            from_hsl(hue, 0.7, 0.08)
        }
    }
}

/// Whether the wallpaper matters for the color chosen.
#[must_use]
pub fn needs_sample(date: &DesktopDate) -> bool {
    matches!(date.color, DateColor::Auto | DateColor::Wallpaper)
}

#[must_use]
pub fn choose(date: &DesktopDate, sample: Option<Sample>) -> [u8; 3] {
    match (date.color, sample) {
        (DateColor::Light, _) => LIGHT,
        (DateColor::Dark, _) => DARK,
        (DateColor::Custom, _) => date.custom_rgb().unwrap_or(LIGHT),
        // White is the usual one until the wallpaper is read.
        (_, None) => LIGHT,
        (DateColor::Wallpaper, Some(sample)) => sample.tinted(),
        (DateColor::Auto, Some(sample)) => {
            if sample.wants_light() {
                LIGHT
            } else {
                DARK
            }
        }
    }
}

/// Whether a shadow under `color` should be dark.
#[must_use]
pub fn is_light(color: [u8; 3]) -> bool {
    luminance(color) > 0.18
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Black on the left half, `right` on the other.
    fn picture(right: [u8; 3]) -> IconImage {
        IconImage {
            width: 160,
            height: 90,
            bgra: (0..160 * 90)
                .flat_map(|index| {
                    let [r, g, b] = if index % 160 < 80 { [0; 3] } else { right };
                    [b, g, r, 255]
                })
                .collect(),
        }
    }

    fn date(color: DateColor) -> DesktopDate {
        DesktopDate {
            color,
            ..DesktopDate::default()
        }
    }

    #[test]
    fn it_reads_only_what_is_behind_the_text() {
        let image = picture([250; 3]);
        let left = Sample::read(&image, 16.0 / 9.0, [0.0, 0.2, 0.4, 0.6]);
        let right = Sample::read(&image, 16.0 / 9.0, [0.6, 0.2, 1.0, 0.6]);
        assert_eq!(choose(&date(DateColor::Auto), left), LIGHT);
        assert_eq!(choose(&date(DateColor::Auto), right), DARK);
        assert_eq!(choose(&date(DateColor::Auto), None), LIGHT);
    }

    #[test]
    fn the_wallpapers_color_keeps_its_hue_and_reads_well() {
        for (color, area) in [
            ([230, 110, 20], [0.0, 0.0, 0.4, 1.0]),
            ([250, 215, 160], [0.6, 0.0, 1.0, 1.0]),
        ] {
            let Some(sample) = Sample::read(&picture(color), 16.0 / 9.0, area) else {
                panic!("no sample");
            };
            let ink = choose(&date(DateColor::Wallpaper), Some(sample));
            assert!(ink[0] > ink[2], "{ink:?} is not warm");
            assert!(sample.worst(ink) >= 2.5, "{ink:?}");
        }
        // Nothing to take a hue from.
        let grey = Sample::plain([120; 3]);
        assert!([LIGHT, DARK].contains(&choose(&date(DateColor::Wallpaper), Some(grey))));
    }

    #[test]
    fn hues_survive_the_round_trip() {
        for color in [[255, 0, 0], [12, 200, 90], [40, 60, 220], [200, 30, 180]] {
            let (h, s, l) = hsl(color);
            let back = from_hsl(h, s, l);
            assert!(
                color.iter().zip(back).all(|(a, b)| a.abs_diff(b) <= 1),
                "{back:?}"
            );
        }
    }
}
