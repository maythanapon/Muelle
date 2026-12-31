//! What the launcher shows while it is open.

use crate::categories::Category;
use crate::launchpad::{self, Apps, Popup, SEARCH_TOP, Screen, Slot};
use crate::search::Entry;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Held {
    /// The button is down on it.
    Pressed,
    /// Its menu is open.
    Open,
    /// Let go, on its way back.
    Dropping,
}

/// How long a let go icon takes to settle back.
pub const DROP_MS: u32 = 220;
/// How long the button is held on an item before its menu opens.
pub const HOLD_MS: u32 = 450;

pub struct Launch {
    /// The screen's size, in device independent pixels.
    pub width: f32,
    pub height: f32,
    pub pinned: Vec<Entry>,
    /// New apps and files opened lately, each with its second line.
    pub recommended: Vec<(Entry, String)>,
    pub apps: Vec<Entry>,
    /// The apps by category, as places in `apps`. Empty where Start does not
    /// show them so, and the apps go one by one.
    pub groups: Vec<(Category, Vec<usize>)>,
    /// The category being looked into, and the page it was opened from.
    pub inside: Option<(Category, usize)>,
    /// The search field has been clicked: the search bar is in its place.
    pub searching: bool,
    pub page: usize,
    pub selected: Option<Slot>,
    pub popup: Option<Popup>,
    /// The menu item waiting for a second click.
    pub confirming: Option<usize>,
    pub user: String,
    /// Hidden apps are listed, to bring them back.
    pub show_hidden: bool,
    /// The app whose icon is off its place on the grid.
    pub hold: Option<(Slot, Held)>,
}

impl Launch {
    pub fn screen(&self) -> Screen {
        let (width, height) = (self.width, self.height);
        if let Some(apps) = self.inside() {
            let apps = Apps::List(apps.len());
            let mut screen = launchpad::screen(width, height, 0, 0, apps, self.page);
            if let Some(&(_, area)) = screen.headings.first() {
                screen.cells.push((Slot::Back, area));
            }
            return screen;
        }
        let sizes: Vec<usize> = self.groups.iter().map(|(_, apps)| apps.len()).collect();
        let apps = if sizes.is_empty() {
            Apps::List(self.apps.len())
        } else {
            Apps::Cards(&sizes)
        };
        let (pinned, recommended) = (self.pinned.len(), self.recommended.len());
        launchpad::screen(width, height, pinned, recommended, apps, self.page)
    }

    /// The apps of the category being looked into, as places in `apps`.
    fn inside(&self) -> Option<&[usize]> {
        let (category, _) = self.inside?;
        self.groups
            .iter()
            .find(|(known, _)| *known == category)
            .map(|(_, apps)| apps.as_slice())
    }

    /// Looks into the category at `index`.
    pub fn look_into(&mut self, index: usize) {
        if let Some(&(category, _)) = self.groups.get(index) {
            self.inside = Some((category, self.page));
            self.page = 0;
            self.selected = None;
            self.hold = None;
        }
    }

    /// Goes back to all the categories. `false` if they are on screen.
    pub fn look_out(&mut self) -> bool {
        let Some((_, page)) = self.inside.take() else {
            return false;
        };
        self.page = page;
        self.turn(0);
        true
    }

    /// Where the results panel of a search goes.
    pub fn panel_origin(&self, panel_width: f32) -> (f32, f32) {
        ((self.width - panel_width) / 2.0, SEARCH_TOP - 8.0)
    }

    pub fn entry(&self, slot: Slot) -> Option<&Entry> {
        match slot {
            Slot::Pinned(i) => self.pinned.get(i),
            Slot::Recommended(i) => self.recommended.get(i).map(|(entry, _)| entry),
            Slot::App(i) => match self.inside() {
                Some(apps) => self.apps.get(*apps.get(i)?),
                None => self.apps.get(i),
            },
            Slot::Preview(group, i) => self.apps.get(*self.groups.get(group)?.1.get(i)?),
            _ => None,
        }
    }

    pub fn turn(&mut self, pages: isize) {
        let last = self.screen().pages.saturating_sub(1);
        self.page = self.page.saturating_add_signed(pages).min(last);
        self.selected = None;
        self.hold = None;
    }

    /// Lets go of the icon whose menu has closed, or which was `released`
    /// before one opened. `true` if it now has to settle back.
    pub fn let_go(&mut self, released: bool) -> bool {
        let Some((slot, held)) = self.hold else {
            return false;
        };
        let closed = held == Held::Open && self.popup.is_none();
        if !closed && !(released && held == Held::Pressed) {
            return false;
        }
        self.hold = Some((slot, Held::Dropping));
        // No highlight appears around it until the pointer moves again.
        self.selected = None;
        true
    }
}
