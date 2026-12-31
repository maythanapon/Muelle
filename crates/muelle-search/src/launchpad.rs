//! The full-screen launcher: what it lists and where everything goes. The
//! sections are those of the Start menu (Pinned, Recommended, All apps, the
//! user and the power button) in the shape of macOS's Launchpad.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::search::{Entry, Kind};
use crate::uninstall::Removal;

/// The key under which the large icon of `target` is asked for and kept.
pub fn large(target: &str) -> String {
    format!("{LARGE}{target}")
}

pub const LARGE: &str = "large|";

pub const ICON: f32 = 72.0;
const CELL_WIDTH: f32 = 140.0;
const CELL_HEIGHT: f32 = 122.0;
const MAX_COLUMNS: usize = 8;
const SIDE: f32 = 80.0;
pub const SEARCH_TOP: f32 = 52.0;
const SEARCH_WIDTH: f32 = 360.0;
const SEARCH_HEIGHT: f32 = 40.0;
const CONTENT_TOP: f32 = 116.0;
const HEADER: f32 = 30.0;
/// A category, with its name below: Start's four icons to a card.
pub const CARD: f32 = 128.0;
const CARD_HEIGHT: f32 = 156.0;
pub const CARD_PADDING: f32 = 14.0;
pub const PREVIEW: f32 = 44.0;
/// The apps a card opens directly when it holds more than fit.
pub const PREVIEWS: usize = 3;
const RECOMMENDED_HEIGHT: f32 = 52.0;
const RECOMMENDED_COLUMNS: usize = 3;
/// Left free at the bottom for the page dots and the dock.
const BOTTOM: f32 = 150.0;
const FOOTER: f32 = 44.0;
/// The most the user's name takes, its picture included.
const USER_WIDTH: f32 = 320.0;
const POPUP_WIDTH: f32 = 300.0;
/// The menus of the footer, whose texts are short.
pub const POWER_WIDTH: f32 = 200.0;
pub const USER_MENU_WIDTH: f32 = 260.0;
const POPUP_ROW: f32 = 36.0;
/// Between two sections of a menu, with a line in its middle.
pub const POPUP_BREAK: f32 = 9.0;
pub const POPUP_PADDING: f32 = 6.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Search,
    Pinned(usize),
    Recommended(usize),
    App(usize),
    /// One of the apps in a category's card: the card's place, then its own.
    Preview(usize, usize),
    /// The rest of a card's apps, which opens the category.
    More(usize),
    /// Anywhere else on a card.
    Card(usize),
    /// Out of a category.
    Back,
    Page(usize),
    User,
    Power,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
}

impl Area {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.left && x < self.left + self.width && y >= self.top && y < self.top + self.height
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Heading {
    Pinned,
    Recommended,
    AllApps,
}

/// One page of the launcher.
#[derive(Default)]
pub struct Screen {
    pub cells: Vec<(Slot, Area)>,
    pub headings: Vec<(Heading, Area)>,
    pub pages: usize,
}

impl Screen {
    pub fn at(&self, x: f32, y: f32) -> Option<Slot> {
        self.cells
            .iter()
            .find(|(_, area)| area.contains(x, y))
            .map(|&(slot, _)| slot)
    }

    pub fn area(&self, slot: Slot) -> Option<Area> {
        self.cells
            .iter()
            .find(|&&(s, _)| s == slot)
            .map(|&(_, area)| area)
    }

    /// Where the arrow keys go from `from`: the nearest thing that can be
    /// opened in the direction `(dx, dy)`.
    pub fn neighbour(&self, from: Option<Slot>, dx: i32, dy: i32) -> Option<Slot> {
        let openable = |slot: &Slot| {
            matches!(
                slot,
                Slot::Pinned(_)
                    | Slot::Recommended(_)
                    | Slot::App(_)
                    | Slot::Preview(..)
                    | Slot::More(_)
            )
        };
        let Some(mut area) = from.and_then(|slot| self.area(slot)) else {
            return self.cells.iter().map(|&(s, _)| s).find(openable);
        };
        let middle = |a: Area| (a.left + a.width / 2.0, a.top + a.height / 2.0);
        if let Some(Slot::Card(group)) = from
            && dx != 0
        {
            // Nothing is level with a card's middle: leave from the end of
            // its first row of icons.
            let row = (self.cells.iter())
                .filter(|(slot, _)| matches!(slot, Slot::Preview(g, _) if *g == group))
                .map(|&(_, icon)| icon);
            let top = row.clone().map(|icon| icon.top).fold(f32::MAX, f32::min);
            area = row
                .filter(|icon| icon.top == top)
                .max_by(|a, b| (a.left * dx as f32).total_cmp(&(b.left * dx as f32)))
                .unwrap_or(area);
        }
        let (x, y) = middle(area);
        self.cells
            .iter()
            .filter(|(slot, _)| openable(slot))
            .filter_map(|&(slot, other)| {
                let (ox, oy) = middle(other);
                let along = (ox - x) * dx as f32 + (oy - y) * dy as f32;
                let across = ((ox - x) * dy as f32).abs() + ((oy - y) * dx as f32).abs();
                // Left and right stay in their row.
                let allowed = along > 1.0 && (dx == 0 || across < 1.0);
                allowed.then_some((slot, along + across / 4.0))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(slot, _)| slot)
            .or(from)
    }
}

/// What goes under "All apps".
#[derive(Clone, Copy)]
pub enum Apps<'a> {
    /// This many, one by one.
    List(usize),
    /// A card for each category, which holds this many.
    Cards(&'a [usize]),
}

/// Lays out page `page` on a screen `width` by `height`.
pub fn screen(
    width: f32,
    height: f32,
    pinned: usize,
    recommended: usize,
    apps: Apps,
    page: usize,
) -> Screen {
    let columns = (((width - 2.0 * SIDE) / CELL_WIDTH) as usize).clamp(1, MAX_COLUMNS);
    let grid = columns as f32 * CELL_WIDTH;
    let left = (width - grid) / 2.0;
    let area = |left, top, width, height| Area {
        left,
        top,
        width,
        height,
    };
    let (count, row) = match apps {
        Apps::List(count) => (count, CELL_HEIGHT),
        Apps::Cards(sizes) => (sizes.len(), CARD_HEIGHT),
    };
    let cell = |index: usize, top: f32, height: f32| {
        area(
            left + (index % columns) as f32 * CELL_WIDTH,
            top + (index / columns) as f32 * height,
            CELL_WIDTH,
            height,
        )
    };
    let bottom = height - BOTTOM;

    let mut screen = Screen::default();
    screen.cells.push((
        Slot::Search,
        area(
            (width - SEARCH_WIDTH) / 2.0,
            SEARCH_TOP,
            SEARCH_WIDTH,
            SEARCH_HEIGHT,
        ),
    ));

    // The first page opens with the pinned and recommended sections, two
    // rows of each where the screen is tall enough, as Start shows them.
    let rows = if height < 860.0 { 1 } else { 2 };
    let pinned = pinned.min(rows * columns);
    let pinned_height = pinned.div_ceil(columns) as f32 * CELL_HEIGHT;
    let recommended = recommended.min(rows * RECOMMENDED_COLUMNS);
    let mut y = CONTENT_TOP;
    if pinned > 0 {
        y += HEADER + pinned_height;
    }
    if recommended > 0 {
        y += HEADER + recommended.div_ceil(RECOMMENDED_COLUMNS) as f32 * RECOMMENDED_HEIGHT;
    }
    let first_top = y + HEADER;
    let fitting = |top: f32| (((bottom - top) / row).max(0.0) as usize) * columns;
    // On a small screen the first page may hold no more than its sections.
    let first = fitting(first_top);
    let later = fitting(CONTENT_TOP + HEADER).max(columns);
    screen.pages = 1 + count.saturating_sub(first).div_ceil(later);
    let page = page.min(screen.pages - 1);

    let heading = |top| area(left + 16.0, top, grid - 32.0, HEADER);
    let mut y = CONTENT_TOP;
    if page == 0 {
        if pinned > 0 {
            screen.headings.push((Heading::Pinned, heading(y)));
            y += HEADER;
            screen
                .cells
                .extend((0..pinned).map(|i| (Slot::Pinned(i), cell(i, y, CELL_HEIGHT))));
            y += pinned_height;
        }
        if recommended > 0 {
            screen.headings.push((Heading::Recommended, heading(y)));
            y += HEADER;
            let wide = grid / RECOMMENDED_COLUMNS as f32;
            screen.cells.extend((0..recommended).map(|i| {
                let place = area(
                    left + (i % RECOMMENDED_COLUMNS) as f32 * wide,
                    y + (i / RECOMMENDED_COLUMNS) as f32 * RECOMMENDED_HEIGHT,
                    wide,
                    RECOMMENDED_HEIGHT,
                );
                (Slot::Recommended(i), place)
            }));
            y += recommended.div_ceil(RECOMMENDED_COLUMNS) as f32 * RECOMMENDED_HEIGHT;
        }
    }
    let (start, room) = match page {
        0 => (0, first),
        _ => (first + (page - 1) * later, later),
    };
    let shown = count.saturating_sub(start).min(room);
    if shown > 0 || page > 0 {
        screen.headings.push((Heading::AllApps, heading(y)));
    }
    y += HEADER;
    for i in 0..shown {
        let place = cell(i, y, row);
        match apps {
            Apps::List(_) => screen.cells.push((Slot::App(start + i), place)),
            Apps::Cards(sizes) => card(&mut screen, start + i, sizes[start + i], place),
        }
    }

    let dot = 22.0;
    let dots = if screen.pages > 1 { screen.pages } else { 0 };
    let from = (width - dots as f32 * dot) / 2.0;
    screen.cells.extend((0..dots).map(|i| {
        let place = area(from + i as f32 * dot, bottom + 10.0, dot, dot);
        (Slot::Page(i), place)
    }));
    // The user and the power button share the dots' row, above the dock,
    // which stays in front of the launcher along the bottom.
    let footer = bottom + 10.0 + (dot - FOOTER) / 2.0;
    let user = (from - 32.0 - 16.0).clamp(FOOTER, USER_WIDTH);
    screen
        .cells
        .push((Slot::User, area(32.0, footer, user, FOOTER)));
    screen.cells.push((
        Slot::Power,
        area(width - 32.0 - FOOTER, footer, FOOTER, FOOTER),
    ));
    screen
}

/// The parts of a category's card, those in front first.
fn card(screen: &mut Screen, index: usize, apps: usize, place: Area) {
    let left = place.left + (place.width - CARD) / 2.0;
    let step = PREVIEW + CARD - 2.0 * (CARD_PADDING + PREVIEW);
    let part = |i: usize| Area {
        left: left + CARD_PADDING + (i % 2) as f32 * step,
        top: place.top + CARD_PADDING + (i / 2) as f32 * step,
        width: PREVIEW,
        height: PREVIEW,
    };
    let more = apps > PREVIEWS + 1;
    let shown = if more { PREVIEWS } else { apps };
    screen
        .cells
        .extend((0..shown).map(|i| (Slot::Preview(index, i), part(i))));
    if more {
        screen.cells.push((Slot::More(index), part(PREVIEWS)));
    }
    let whole = Area {
        left,
        width: CARD,
        ..place
    };
    screen.cells.push((Slot::Card(index), whole));
}

/// A small menu: the power choices, or what can be done with an item.
#[derive(Clone, Debug, PartialEq)]
pub struct Popup {
    pub items: Vec<Choice>,
    /// Where it was asked for; the menu opens above or below, inside the
    /// screen.
    pub at: (f32, f32),
    pub width: f32,
    pub hovered: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    Lock,
    Sleep,
    Hibernate,
    SignOut,
    Restart,
    ShutDown,
    /// A pinned app, to this place among the pinned ones.
    Move(String, Shift),
    Pin(String),
    Unpin(String),
    /// Holds the app's id in the dock.
    PinToDock(String),
    UnpinFromDock(String),
    Open(String),
    /// Holds the program's own path.
    RunAsAdmin(String),
    /// Holds the path to show in its folder.
    Reveal(String),
    CopyPath(String),
    Uninstall(Removal),
    Hide(String),
    Unhide(String),
    /// Whether hidden apps are listed for the time being.
    ShowHidden(bool),
    AccountSettings,
}

/// Where a pinned app goes, with its new place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shift {
    First,
    Left(usize),
    Right(usize),
}

impl Shift {
    /// Those possible for the app at `place` of `count`, as Start offers them.
    pub fn from(place: usize, count: usize) -> Vec<Self> {
        let mut shifts = Vec::new();
        if place > 0 {
            shifts.extend([Self::First, Self::Left(place - 1)]);
        }
        if place + 1 < count {
            shifts.push(Self::Right(place + 1));
        }
        shifts
    }

    fn place(self) -> usize {
        match self {
            Self::First => 0,
            Self::Left(place) | Self::Right(place) => place,
        }
    }
}

/// Whether `path` is something Windows can run with more rights.
pub fn is_runnable(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| {
            ["exe", "bat", "cmd", "msi", "lnk"]
                .iter()
                .any(|known| e.eq_ignore_ascii_case(known))
        })
}

impl Choice {
    /// The part of the menu it goes in, in the order of Start's own menu:
    /// its place there, the file behind it, and the app itself.
    fn section(&self) -> u8 {
        match self {
            Self::Move(..) | Self::Pin(_) | Self::Unpin(_) => 1,
            Self::Open(_) | Self::RunAsAdmin(_) | Self::Reveal(_) | Self::CopyPath(_) => 2,
            Self::PinToDock(_)
            | Self::UnpinFromDock(_)
            | Self::Hide(_)
            | Self::Unhide(_)
            | Self::Uninstall(_) => 3,
            _ => 0,
        }
    }

    /// Whether unsaved work could be lost, so it takes a second click.
    pub fn confirms(&self) -> bool {
        matches!(
            self,
            Self::SignOut
                | Self::Restart
                | Self::ShutDown
                | Self::Uninstall(Removal::Package { .. } | Removal::Program { .. })
        )
    }
}

/// The height of `items`, one below the other, with a break between sections.
fn stacked(items: &[Choice]) -> f32 {
    let breaks = items
        .windows(2)
        .filter(|pair| pair[0].section() != pair[1].section())
        .count();
    items.len() as f32 * POPUP_ROW + breaks as f32 * POPUP_BREAK
}

fn popup_height(items: &[Choice]) -> f32 {
    stacked(items) + 2.0 * POPUP_PADDING
}

impl Popup {
    /// The options of an item, where they were asked for.
    pub fn new(items: Vec<Choice>, at: (f32, f32)) -> Self {
        Self {
            items,
            at,
            width: POPUP_WIDTH,
            hovered: None,
        }
    }

    /// A menu that stands on `button`, level with the side of the screen the
    /// button is at.
    pub fn above(items: Vec<Choice>, button: Area, width: f32, on_right: bool) -> Self {
        let left = if on_right {
            button.left + button.width - width
        } else {
            button.left
        };
        let top = button.top - 8.0 - popup_height(&items);
        Self {
            items,
            at: (left, top),
            width,
            hovered: None,
        }
    }

    pub fn area(&self, width: f32, height: f32) -> Area {
        let tall = popup_height(&self.items);
        let (x, y) = self.at;
        // Not under the dock, which stays in front.
        let top = if y + tall > height - BOTTOM {
            y - tall
        } else {
            y
        };
        Area {
            left: x.min(width - self.width - 24.0).max(8.0),
            top: top.max(8.0),
            width: self.width,
            height: tall,
        }
    }

    pub fn row(&self, index: usize, width: f32, height: f32) -> Area {
        let area = self.area(width, height);
        Area {
            left: area.left + POPUP_PADDING,
            top: area.top + POPUP_PADDING + stacked(&self.items[..=index]) - POPUP_ROW,
            width: area.width - 2.0 * POPUP_PADDING,
            height: POPUP_ROW,
        }
    }

    /// Whether a line sets the item apart from the one above.
    pub fn starts_section(&self, index: usize) -> bool {
        index > 0 && self.items[index].section() != self.items[index - 1].section()
    }

    pub fn item_at(&self, x: f32, y: f32, width: f32, height: f32) -> Option<usize> {
        (0..self.items.len()).find(|&i| self.row(i, width, height).contains(x, y))
    }
}

/// Every app, by name, without the uninstallers that clutter the list.
pub fn all_apps<'a>(entries: impl IntoIterator<Item = &'a Entry>) -> Vec<Entry> {
    let mut apps: Vec<Entry> = entries
        .into_iter()
        .filter(|e| e.kind == Kind::App && !e.name.to_lowercase().contains("uninstall"))
        .cloned()
        .collect();
    apps.sort_by_key(|e| e.name.to_lowercase());
    apps.dedup_by(|a, b| a.target.eq_ignore_ascii_case(&b.target));
    apps
}

/// The pinned apps, kept as one target per line.
pub struct Pins {
    path: PathBuf,
    /// `None` until the user pins or unpins something.
    chosen: Option<Vec<String>>,
}

impl Pins {
    pub fn load(path: PathBuf) -> Self {
        let chosen = std::fs::read_to_string(&path)
            .ok()
            .map(|text| text.lines().map(str::to_string).collect());
        Self { path, chosen }
    }

    /// The pinned apps among `apps`. Before the user has chosen any, they are
    /// those named by `suggested`, which holds app ids or paths, or the names
    /// Start shows for shortcuts without an id.
    pub fn entries(&self, apps: &[Entry], suggested: &[String]) -> Vec<Entry> {
        let wanted = self.chosen.as_deref().unwrap_or(suggested);
        let mut found: Vec<Entry> = wanted
            .iter()
            .filter_map(|pin| {
                let by = |same: &dyn Fn(&Entry) -> bool| apps.iter().find(|app| same(app));
                by(&|app| {
                    let id = app.target.strip_prefix("shell:AppsFolder\\");
                    app.target.eq_ignore_ascii_case(pin)
                        || id.is_some_and(|id| id.eq_ignore_ascii_case(pin))
                })
                .or_else(|| by(&|app| app.name.to_lowercase() == pin.to_lowercase()))
            })
            .cloned()
            .collect();
        let mut seen = std::collections::HashSet::new();
        found.retain(|app| seen.insert(app.target.to_lowercase()));
        found
    }

    /// Pins or unpins `target`, starting from what is on screen.
    pub fn set(&mut self, shown: &[Entry], target: &str, pinned: bool) {
        let mut chosen = self
            .chosen
            .take()
            .unwrap_or_else(|| shown.iter().map(|e| e.target.clone()).collect());
        chosen.retain(|t| !t.eq_ignore_ascii_case(target));
        if pinned {
            // First, so that a newly pinned app is always in view.
            chosen.insert(0, target.to_string());
        }
        self.save(chosen);
    }

    /// Moves `target` among the pinned apps on screen.
    pub fn shift(&mut self, shown: &[Entry], target: &str, to: Shift) {
        let mut chosen: Vec<String> = shown.iter().map(|e| e.target.clone()).collect();
        let Some(from) = chosen.iter().position(|t| t == target) else {
            return;
        };
        let moved = chosen.remove(from);
        chosen.insert(to.place().min(chosen.len()), moved);
        // Those not on screen, such as hidden apps, stay pinned.
        for pin in self.chosen.take().unwrap_or_default() {
            if !chosen.iter().any(|t| t.eq_ignore_ascii_case(&pin)) {
                chosen.push(pin);
            }
        }
        self.save(chosen);
    }

    fn save(&mut self, chosen: Vec<String>) {
        // Losing the pins is harmless, so a failed write is ignored.
        let _ = std::fs::write(&self.path, chosen.join("\n"));
        self.chosen = Some(chosen);
    }
}

/// The apps left out of the launcher, kept as one target per line.
pub struct Hidden {
    path: PathBuf,
    targets: Vec<String>,
}

impl Hidden {
    pub fn load(path: PathBuf) -> Self {
        let targets = std::fs::read_to_string(&path)
            .map(|text| text.lines().map(str::to_string).collect())
            .unwrap_or_default();
        Self { path, targets }
    }

    pub fn is_empty(&self) -> bool {
        self.targets.is_empty()
    }

    pub fn contains(&self, target: &str) -> bool {
        self.targets.iter().any(|t| t.eq_ignore_ascii_case(target))
    }

    pub fn set(&mut self, target: &str, hidden: bool) {
        self.targets.retain(|t| !t.eq_ignore_ascii_case(target));
        if hidden {
            self.targets.push(target.to_string());
        }
        // Losing this only brings the app back.
        let _ = std::fs::write(&self.path, self.targets.join("\n"));
    }
}

/// The files opened lately, newest first, from Windows' own Recent folder.
/// Resolves shortcuts, so it runs on a thread with COM initialized.
pub fn recent_files(limit: usize) -> Vec<Entry> {
    let Some(folder) = std::env::var_os("APPDATA") else {
        return Vec::new();
    };
    let folder = Path::new(&folder).join(r"Microsoft\Windows\Recent");
    let Ok(listing) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut links: Vec<_> = listing
        .filter_map(|item| {
            let item = item.ok()?;
            let path = item.path();
            let name = path.file_name()?.to_str()?.strip_suffix(".lnk")?;
            // Shortcuts to folders and pages have no file extension.
            Path::new(name).extension()?;
            let changed = item.metadata().ok()?.modified().ok()?;
            Some((
                changed,
                name.to_string(),
                path.to_string_lossy().into_owned(),
            ))
        })
        .collect();
    links.sort_by_key(|link| std::cmp::Reverse(link.0));
    links
        .into_iter()
        // As Start, only files still there: programs also leave shortcuts
        // to pages and to their own links here.
        .filter(|(_, _, path)| crate::shell::file_behind(path).is_some())
        .take(limit)
        .map(|(opened, name, path)| Entry::new(Kind::File, name, path).with_modified(Some(opened)))
        .collect()
}

/// Muelle's own entry in the Start menu, which is no news to its user.
pub const OURSELVES: &str = "shell:AppsFolder\\app.muelle.settings";
/// How long a new app is recommended for.
const NEW_FOR: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// The names of the programs added to the Start menu lately, newest first.
pub fn added_lately() -> Vec<String> {
    let mut folders: Vec<PathBuf> = ["ProgramData", "APPDATA"]
        .iter()
        .filter_map(std::env::var_os)
        .map(|root| Path::new(&root).join(r"Microsoft\Windows\Start Menu\Programs"))
        .collect();
    let now = SystemTime::now();
    let mut found = Vec::new();
    while let Some(folder) = folders.pop() {
        let Ok(items) = std::fs::read_dir(folder) else {
            continue;
        };
        for item in items.flatten() {
            let (path, Ok(about)) = (item.path(), item.metadata()) else {
                continue;
            };
            if about.is_dir() {
                folders.push(path);
                continue;
            }
            let link = path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("lnk"));
            let (Some(name), Ok(created)) = (path.file_stem(), about.created()) else {
                continue;
            };
            // A clock set back leaves dates to come, which are not old.
            if link && now.duration_since(created).unwrap_or_default() < NEW_FOR {
                found.push((created, name.to_string_lossy().into_owned()));
            }
        }
    }
    newest_first(found)
}

/// Each name once: an app may have a shortcut for everyone and one of the user.
fn newest_first(mut found: Vec<(SystemTime, String)>) -> Vec<String> {
    found.sort_by_key(|(created, _)| std::cmp::Reverse(*created));
    let mut names: Vec<String> = Vec::with_capacity(found.len());
    for (_, name) in found {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn twelve_pins_take_two_rows_and_the_footer_stays_above_the_dock() {
        let overlap = |a: &Area, b: &Area| {
            a.left < b.left + b.width
                && b.left < a.left + a.width
                && a.top < b.top + b.height
                && b.top < a.top + a.height
        };
        for (width, height) in [(1920.0, 1080.0), (1280.0, 720.0), (800.0, 600.0)] {
            let laid = screen(width, height, 12, 6, Apps::List(137), 0);
            let pins: Vec<&Area> = laid
                .cells
                .iter()
                .filter(|(slot, _)| matches!(slot, Slot::Pinned(_)))
                .map(|(_, area)| area)
                .collect();
            if height >= 860.0 {
                assert_eq!(pins.len(), 12);
                assert!(pins[11].top > pins[0].top, "a second row");
            } else {
                assert!(pins.iter().all(|pin| pin.top == pins[0].top), "one row");
            }
            let place = |wanted: Slot| {
                laid.cells
                    .iter()
                    .find(|(slot, _)| *slot == wanted)
                    .map(|(_, area)| *area)
            };
            let (Some(user), Some(power)) = (place(Slot::User), place(Slot::Power)) else {
                panic!("no footer");
            };
            for footer in [user, power] {
                // The dock takes the bottom of the screen, below the dots.
                assert!(
                    footer.top + footer.height <= height - BOTTOM + 44.0,
                    "{width}x{height}"
                );
                for (slot, area) in &laid.cells {
                    if !matches!(slot, Slot::User | Slot::Power) {
                        assert!(!overlap(&footer, area), "{slot:?} at {width}x{height}");
                    }
                }
            }
        }
    }

    #[test]
    fn every_app_gets_a_place_on_exactly_one_page() {
        for (width, height) in [(1920.0, 1080.0), (1280.0, 720.0), (800.0, 600.0)] {
            let pages = screen(width, height, 8, 6, Apps::List(137), 0).pages;
            let mut seen = Vec::new();
            for page in 0..pages {
                let laid = screen(width, height, 8, 6, Apps::List(137), page);
                for (slot, area) in laid.cells {
                    assert!(area.left >= 0.0 && area.left + area.width <= width);
                    if let Slot::App(i) = slot {
                        seen.push(i);
                    }
                }
            }
            assert_eq!(seen, (0..137).collect::<Vec<_>>(), "{width}x{height}");
        }
    }

    #[test]
    fn every_category_gets_one_card_and_opens_from_it() {
        let sizes = [12, 7, 4, 3, 40, 5, 9, 3, 60, 30];
        for (width, height) in [(1920.0, 1080.0), (1536.0, 863.0), (800.0, 600.0)] {
            let pages = screen(width, height, 11, 6, Apps::Cards(&sizes), 0).pages;
            let mut seen = Vec::new();
            for page in 0..pages {
                let laid = screen(width, height, 11, 6, Apps::Cards(&sizes), page);
                for &(slot, area) in &laid.cells {
                    let middle = (area.left + area.width / 2.0, area.top + area.height / 2.0);
                    match slot {
                        Slot::Card(i) => {
                            seen.push(i);
                            assert!(area.top + area.height <= height - BOTTOM + 1.0 || page > 0);
                            assert_eq!(laid.at(area.left + 2.0, area.top + 2.0), Some(slot));
                        }
                        // The icons are in front of their card.
                        Slot::Preview(..) | Slot::More(_) => {
                            assert_eq!(laid.at(middle.0, middle.1), Some(slot));
                        }
                        _ => {}
                    }
                }
            }
            assert_eq!(
                seen,
                (0..sizes.len()).collect::<Vec<_>>(),
                "{width}x{height}"
            );
        }
        let laid = screen(1920.0, 1080.0, 8, 0, Apps::Cards(&sizes), 0);
        // Four apps fit in a card; with more, the last place opens the rest.
        assert!(laid.area(Slot::Preview(2, 3)).is_some() && laid.area(Slot::More(2)).is_none());
        assert!(laid.area(Slot::Preview(0, 3)).is_none() && laid.area(Slot::More(0)).is_some());
    }

    #[test]
    fn the_power_menu_stands_on_its_button() {
        for (width, height) in [(1920.0, 1080.0), (800.0, 600.0)] {
            let laid = screen(width, height, 8, 6, Apps::List(40), 0);
            let Some(button) = laid.area(Slot::Power) else {
                panic!("no power button");
            };
            let items = vec![
                Choice::Lock,
                Choice::Sleep,
                Choice::Hibernate,
                Choice::ShutDown,
                Choice::Restart,
            ];
            let menu = Popup::above(items, button, POWER_WIDTH, true).area(width, height);
            assert!(menu.top >= 0.0 && menu.top + menu.height < button.top);
            assert_eq!(menu.left + menu.width, button.left + button.width);
        }
    }

    #[test]
    fn an_apps_menu_has_sections_and_stays_above_the_dock() {
        let app = || "app".to_string();
        let mut items: Vec<Choice> = (Shift::from(1, 3).into_iter())
            .map(|to| Choice::Move(app(), to))
            .collect();
        assert_eq!(items.len(), 3);
        items.extend([
            Choice::Unpin(app()),
            Choice::RunAsAdmin(app()),
            Choice::Reveal(app()),
            Choice::PinToDock(app()),
            Choice::Hide(app()),
            Choice::Uninstall(Removal::Settings),
        ]);
        let (width, height) = (1536.0, 863.0);
        let menu = Popup::new(items, (400.0, 600.0));
        let whole = menu.area(width, height);
        assert!(whole.top >= 0.0 && whole.top + whole.height <= height - BOTTOM);
        let breaks: Vec<usize> = (0..9).filter(|&i| menu.starts_section(i)).collect();
        assert_eq!(breaks, [4, 6]);
        for i in 0..9 {
            let row = menu.row(i, width, height);
            let middle = (row.left + 5.0, row.top + row.height / 2.0);
            assert_eq!(menu.item_at(middle.0, middle.1, width, height), Some(i));
        }
        let last = menu.row(8, width, height);
        assert_eq!(
            last.top + last.height + POPUP_PADDING,
            whole.top + whole.height
        );
    }

    #[test]
    fn pins_move_and_keep_those_not_on_screen() {
        let apps = ["a", "b", "c"].map(|id| Entry::new(Kind::App, id, id));
        let path = std::env::temp_dir().join(format!("muelle-shift-{}", std::process::id()));
        let _ = std::fs::write(&path, "a\nhidden\nb\nc");
        let mut pins = Pins::load(path.clone());
        let mut order = |target: &str, to: Shift| {
            let shown = pins.entries(&apps, &[]);
            pins.shift(&shown, target, to);
            std::fs::read_to_string(&path).unwrap_or_default()
        };
        assert_eq!(order("c", Shift::First), "c\na\nb\nhidden");
        assert_eq!(order("c", Shift::Right(1)), "a\nc\nb\nhidden");
        assert_eq!(order("b", Shift::Left(1)), "a\nb\nc\nhidden");
        let _ = std::fs::remove_file(&path);
        assert_eq!(Shift::from(0, 1), []);
    }

    #[test]
    fn arrows_move_between_neighbours() {
        let laid = screen(1920.0, 1080.0, 8, 6, Apps::List(40), 0);
        let first = laid.neighbour(None, 1, 0);
        assert_eq!(first, Some(Slot::Pinned(0)));
        assert_eq!(laid.neighbour(first, 1, 0), Some(Slot::Pinned(1)));
        assert_eq!(laid.neighbour(first, -1, 0), first);
        assert_eq!(laid.neighbour(first, 0, 1), Some(Slot::Recommended(0)));
    }

    #[test]
    fn arrows_leave_a_category_card_for_the_one_beside_it() {
        for (width, height) in [(1920.0, 1080.0), (1280.0, 720.0)] {
            let laid = screen(width, height, 8, 0, Apps::Cards(&[9, 1, 9]), 0);
            let card = |group| Some(Slot::Card(group));
            assert_eq!(laid.neighbour(card(0), 1, 0), Some(Slot::Preview(1, 0)));
            assert_eq!(laid.neighbour(card(1), 1, 0), Some(Slot::Preview(2, 0)));
            assert_eq!(laid.neighbour(card(1), -1, 0), Some(Slot::Preview(0, 1)));
            assert_eq!(laid.neighbour(card(0), -1, 0), card(0));
        }
    }

    #[test]
    fn an_app_with_two_new_shortcuts_is_recommended_once() {
        let at = |days| SystemTime::UNIX_EPOCH + Duration::from_secs(days * 86_400);
        let found = [(1, "Paint"), (3, "Editor"), (2, "Player"), (2, "Editor")]
            .map(|(day, name): (u64, &str)| (at(day), name.to_string()));
        assert_eq!(newest_first(found.into()), ["Editor", "Player", "Paint"]);
    }

    #[test]
    fn pins_follow_the_suggestions_until_chosen() {
        let apps = [
            Entry::new(Kind::App, "A", "shell:AppsFolder\\a"),
            Entry::new(Kind::App, "B", "shell:AppsFolder\\b"),
        ];
        let path = std::env::temp_dir().join(format!("muelle-pins-{}", std::process::id()));
        let mut pins = Pins::load(path.clone());
        let shown = pins.entries(&apps, &["B".into(), "missing".into()]);
        assert_eq!(shown.len(), 1);
        pins.set(&shown, &apps[0].target, true);
        let names: Vec<String> = Pins::load(path.clone())
            .entries(&apps, &[])
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(names, ["A", "B"]);
        let _ = std::fs::remove_file(path);
    }
}
