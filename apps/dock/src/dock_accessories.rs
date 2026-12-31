//! The accessories' charge in the Dock (issue #339): one card, whose layout
//! follows how many are connected. One takes the whole card, two share it as
//! rows and more become a grid: always the icon and its percentage. The card's
//! length never changes, so the Dock does not jump as they come and go.
//!
//! The readings come from the one reader the menu bar uses too
//! (`App::sync_dock_accessories`).

use anyhow::Result;
use muelle_shell::accessories::{Kind, Snapshot, State};
use windows::{
    UI::{Color, Composition::ContainerVisual},
    core::Interface,
};
use windows_numerics::Vector2;

use crate::{
    gfx::{Gfx, Ink, LabelBrush},
    menubar::{
        glyph,
        paint::{add_visual, rgba},
    },
    strings,
    weather::{Face as Paint, Key, glass_tile, label},
};

/// With more, those with the least charge: the menu lists them all.
const MAX_SHOWN: usize = 4;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    kind: Kind,
    name: String,
    percent: u8,
}

/// Exactly what the card and its menu show, so an equal one needs no redraw.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Model(Vec<Entry>);

impl Model {
    /// `None` when no connected accessory tells its charge: there is no card.
    pub fn new(snapshot: &Snapshot) -> Option<Self> {
        if snapshot.state != State::Ready {
            return None;
        }
        let entries: Vec<Entry> = snapshot
            .devices
            .iter()
            .filter_map(|device| {
                Some(Entry {
                    kind: device.kind,
                    name: device.name.clone(),
                    percent: device.percent?,
                })
            })
            .collect();
        (!entries.is_empty()).then_some(Self(entries))
    }

    /// Every accessory with its charge, for the menu.
    pub fn lines(&self) -> impl Iterator<Item = String> + '_ {
        self.0
            .iter()
            .map(|entry| format!("{}: {}%", entry.name, entry.percent))
    }

    /// Those the card has room for, each where it was as charges change.
    fn shown(&self) -> Vec<&Entry> {
        let mut lowest: Vec<usize> = (0..self.0.len()).collect();
        lowest.sort_by_key(|&index| self.0[index].percent);
        lowest.truncate(MAX_SHOWN);
        lowest.sort_unstable();
        lowest.into_iter().map(|index| &self.0[index]).collect()
    }
}

/// From here down the percentage is red: it needs charging.
const LOW: u8 = 20;

/// Draws `Model` on a `weather::Card`.
pub struct AccessoriesFace<'a>(pub &'a Model);

impl Paint for AccessoriesFace<'_> {
    fn paint(&self, gfx: &Gfx, key: Key, root: &ContainerVisual, size: Vector2) -> Result<()> {
        let ink = glass_tile(gfx, key, root, size)?;
        let compact = key.placement.compact || size.X <= size.Y;
        let pen = Pen {
            gfx,
            root,
            size,
            u: (if compact { size.X } else { size.Y } / 48.0).max(0.5),
            ink,
        };
        match (compact, self.0.shown().as_slice()) {
            (true, [one]) => pen.side_single(one),
            (true, many) => pen.side_list(many),
            (false, [one]) => pen.reading(one, size.X / 2.0, size.Y / 2.0, 30.0, 22.0),
            (false, many) => pen.grid(many),
        }
    }

    fn caption(&self, _key: Key) -> String {
        let readings: Vec<String> = self.0.lines().collect();
        format!(
            "{}: {}",
            strings::text().accessories_title,
            readings.join(", ")
        )
    }
}

/// The card being drawn; positions below are in units of a 48-unit-thick card.
struct Pen<'a> {
    gfx: &'a Gfx,
    root: &'a ContainerVisual,
    size: Vector2,
    u: f32,
    ink: Ink,
}

impl Pen<'_> {
    fn px(&self, units: f32) -> f32 {
        (units * self.u).round()
    }

    /// Draws `brush` centred on `middle`, from `x`, in `tint` if there is one.
    fn put(&self, brush: LabelBrush, x: f32, middle: f32, tint: Option<Color>) -> Result<()> {
        let y = (middle - brush.height / 2.0).round();
        let Some(color) = tint else {
            return label(self.gfx, self.root, brush, x.round(), y, 1.0);
        };
        let c = &self.gfx.compositor;
        let tinted = c.CreateMaskBrush()?;
        tinted.SetMask(&brush.brush)?;
        tinted.SetSource(&c.CreateColorBrushWithColor(color)?)?;
        let (layers, brush, width, height) = (
            self.root.Children()?,
            tinted.cast()?,
            brush.width,
            brush.height,
        );
        add_visual(c, &layers, &brush, x.round(), y, width, height)?;
        Ok(())
    }

    fn icon(&self, kind: Kind, side: f32) -> Result<LabelBrush> {
        let symbol = match kind {
            Kind::Mouse => glyph::MOUSE,
            Kind::Headset => glyph::HEADSET,
            Kind::Keyboard => glyph::KEYBOARD,
        };
        self.gfx
            .glyph_brush(&[(symbol, 1.0)], self.u * side / 18.0, self.ink)
    }

    fn percent(&self, entry: &Entry, font: f32) -> Result<(LabelBrush, Option<Color>)> {
        let low = match self.ink {
            Ink::Dark => rgba(196, 22, 16, 255),
            Ink::Light => rgba(255, 69, 58, 255),
        };
        let text = format!("{}%", entry.percent);
        let brush = self
            .gfx
            .text_brush_sized(&text, self.u, font, true, self.ink)?;
        Ok((brush, (entry.percent <= LOW).then_some(low)))
    }

    /// The icon and its percentage, side by side around `center`. The room is
    /// that of "100%", so the icons of a column line up.
    fn reading(&self, entry: &Entry, center: f32, middle: f32, side: f32, font: f32) -> Result<()> {
        let gap = self.px(side * 0.3);
        let icon = self.icon(entry.kind, side)?;
        let full = self
            .gfx
            .text_brush_sized("100%", self.u, font, true, self.ink)?;
        let left = center - (icon.width + gap + full.width) / 2.0;
        let after = left + icon.width + gap;
        self.put(icon, left, middle, None)?;
        let (percent, tint) = self.percent(entry, font)?;
        self.put(percent, after, middle, tint)
    }

    /// Two accessories, a row each; with more, two columns.
    fn grid(&self, entries: &[&Entry]) -> Result<()> {
        let columns = entries.len().div_ceil(2);
        let inset = self.px(6.0);
        let cell = (self.size.X - 2.0 * inset) / columns as f32;
        for (index, entry) in entries.iter().enumerate() {
            let center = inset + cell * ((index / 2) as f32 + 0.5);
            let middle = self.px([14.0, 34.0][index % 2]);
            self.reading(entry, center, middle, 16.0, 12.0)?;
        }
        Ok(())
    }

    /// One accessory on a side Dock.
    fn side_single(&self, entry: &Entry) -> Result<()> {
        let (center, middle) = (self.size.X / 2.0, self.size.Y / 2.0);
        let icon = self.icon(entry.kind, 28.0)?;
        let x = center - icon.width / 2.0;
        self.put(icon, x, middle - self.px(11.0), None)?;
        let (percent, tint) = self.percent(entry, 14.0)?;
        let x = center - percent.width / 2.0;
        self.put(percent, x, middle + self.px(14.0), tint)
    }

    /// Several accessories on a side Dock, one under another.
    fn side_list(&self, entries: &[&Entry]) -> Result<()> {
        let step = ((self.size.Y - self.px(6.0)) / entries.len() as f32).min(self.px(26.0));
        let first = self.size.Y / 2.0 - step * (entries.len() - 1) as f32 / 2.0;
        for (index, entry) in entries.iter().enumerate() {
            let middle = first + step * index as f32;
            self.reading(entry, self.size.X / 2.0, middle, 13.0, 9.5)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
