//! Draws the full-screen launcher.

use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::D2D1_ROUNDED_RECT;
use windows::core::Result;
use windows_numerics::Matrix3x2;

use super::{Layout, Painter, View, color, glyph, rect};
use crate::categories::Category;
use crate::launchpad::{
    self, Area, CARD, Choice, Heading, ICON, POPUP_BREAK, PREVIEW, PREVIEWS, Shift, Slot,
};
use crate::search::{Entry, Kind};
use crate::state::Launch;
use crate::strings::Strings;

/// Radius of the results panel and the menus.
const PANEL_CORNER: f32 = 22.0;
/// Space around a held icon on its own layer.
pub(super) const LIFT_ROOM: f32 = 8.0;

fn of(area: Area) -> D2D_RECT_F {
    rect(
        area.left,
        area.top,
        area.left + area.width,
        area.top + area.height,
    )
}

fn label(choice: &Choice, strings: &Strings) -> &'static str {
    match choice {
        Choice::Lock => strings.lock,
        Choice::Sleep => strings.sleep,
        Choice::Hibernate => strings.hibernate,
        Choice::SignOut => strings.sign_out,
        Choice::Restart => strings.restart,
        Choice::ShutDown => strings.shut_down,
        Choice::Move(_, Shift::First) => strings.move_first,
        Choice::Move(_, Shift::Left(_)) => strings.move_left,
        Choice::Move(_, Shift::Right(_)) => strings.move_right,
        Choice::PinToDock(_) => strings.pin_to_dock,
        Choice::UnpinFromDock(_) => strings.unpin_from_dock,
        Choice::Pin(_) => strings.pin,
        Choice::Unpin(_) => strings.unpin,
        Choice::Open(_) => strings.open,
        Choice::RunAsAdmin(_) => strings.run_as_admin,
        Choice::Reveal(_) => strings.open_location,
        Choice::CopyPath(_) => strings.copy_path,
        Choice::Uninstall(_) => strings.uninstall,
        Choice::Hide(_) => strings.hide_app,
        Choice::Unhide(_) => strings.unhide_app,
        Choice::ShowHidden(true) => strings.show_hidden,
        Choice::ShowHidden(false) => strings.hide_hidden,
        Choice::AccountSettings => strings.account_settings,
    }
}

/// The icon of a choice, in Segoe Fluent Icons: Start's own where it has one.
fn symbol(choice: &Choice) -> &'static str {
    match choice {
        Choice::Lock => "\u{E72E}",
        Choice::Sleep => "\u{E708}",
        Choice::Hibernate => "\u{E823}",
        Choice::ShutDown => "\u{E7E8}",
        Choice::Restart => "\u{E777}",
        Choice::SignOut => "\u{F3B1}",
        Choice::AccountSettings => "\u{E713}",
        Choice::Move(_, Shift::First) => "\u{E742}",
        Choice::Move(_, Shift::Left(_)) => "\u{E72B}",
        Choice::Move(_, Shift::Right(_)) => "\u{E72A}",
        Choice::Pin(_) | Choice::PinToDock(_) => "\u{E718}",
        Choice::Unpin(_) | Choice::UnpinFromDock(_) => "\u{E77A}",
        Choice::Open(_) => "\u{E8A7}",
        Choice::RunAsAdmin(_) => "\u{E7EF}",
        Choice::Reveal(_) => "\u{E838}",
        Choice::CopyPath(_) => "\u{E8C8}",
        Choice::Uninstall(_) => "\u{E74D}",
        Choice::Hide(_) | Choice::ShowHidden(false) => "\u{ED1A}",
        Choice::Unhide(_) | Choice::ShowHidden(true) => "\u{E7B3}",
    }
}

impl Painter<'_> {
    pub(super) fn draw_launchpad(
        &mut self,
        view: &View,
        launch: &Launch,
        chip_areas: &[D2D_RECT_F],
    ) -> Result<()> {
        let alpha = if self.look.glass.is_translucent() {
            0.72
        } else {
            1.0
        };
        // The wallpaper keeps its colours, only darker or paler. Without it,
        // a colour of our own hides what is behind.
        let shade = match (self.look.mirrored, self.look.dark) {
            (true, true) => color(0, 0, 0, self.look.dim),
            (true, false) => color(255, 255, 255, self.look.dim),
            (false, true) => color(24, 20, 86, alpha),
            (false, false) => color(226, 232, 246, alpha),
        };
        // SAFETY: Drawing on the surface of the frame in progress.
        unsafe { self.target.surface.Clear(Some(&shade)) };
        if !view.field.is_empty() {
            self.draw_results(view, launch, chip_areas)?;
            self.draw_popup(view, launch);
            return Ok(());
        }

        // What stays put while the pages slide past.
        for &(slot, area) in &launch.screen().cells {
            match slot {
                Slot::Search if launch.searching => self.draw_results(view, launch, chip_areas)?,
                Slot::Search => self.draw_pill(view, area),
                Slot::Page(i) => {
                    let (x, y) = (area.left + 7.0, area.top + 7.0);
                    let dot = if i == launch.page {
                        self.palette.text
                    } else {
                        self.palette.faint
                    };
                    self.fill(rect(x, y, x + 8.0, y + 8.0), 4.0, dot);
                }
                Slot::User => {
                    let (x, y) = (area.left, area.top + 4.0);
                    self.fill(rect(x, y, x + 36.0, y + 36.0), 18.0, self.palette.chip);
                    let initial: String = launch.user.chars().take(1).collect();
                    self.text(
                        &initial.to_uppercase(),
                        &self.formats.label,
                        rect(x, y, x + 36.0, y + 36.0),
                        self.palette.text,
                    );
                    self.text(
                        &launch.user,
                        &self.formats.name,
                        rect(x + 48.0, y, area.left + area.width, y + 36.0),
                        self.palette.text,
                    );
                }
                Slot::Power => {
                    self.fill(of(area), area.height / 2.0, self.palette.chip);
                    self.text("\u{E7E8}", &self.formats.glyph, of(area), self.palette.text);
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// The apps and files of one page, and any menu open over them, on a layer
    /// of their own.
    pub(super) fn draw_page(&mut self, view: &View, launch: &Launch) -> Result<()> {
        // SAFETY: Drawing on the surface of the frame in progress.
        unsafe { self.target.surface.Clear(Some(&color(0, 0, 0, 0.0))) };
        let screen = launch.screen();
        for &(heading, area) in &screen.headings {
            let title = match heading {
                Heading::Pinned => view.strings.pinned,
                Heading::Recommended => view.strings.recommended,
                Heading::AllApps => match launch.inside {
                    Some((category, _)) => {
                        self.draw_way_back(view, category, area, launch.selected);
                        continue;
                    }
                    None => view.strings.all_apps,
                },
            };
            self.text(title, &self.formats.section, of(area), self.palette.text);
        }
        let lifted = launch.hold.map(|(slot, _)| slot);
        for &(slot, area) in &screen.cells {
            let selected = launch.selected == Some(slot);
            // A held app's icon is drawn on a layer of its own.
            let held = lifted == Some(slot);
            match slot {
                Slot::Pinned(_) | Slot::App(_) => {
                    if let Some(app) = launch.entry(slot) {
                        let faded = launch.show_hidden && view.hidden.contains(&app.target);
                        self.draw_app(app, area, selected, held, faded)?;
                    }
                }
                Slot::Card(group) => self.draw_card(view, launch, group, area)?,
                Slot::Recommended(i) => {
                    if let Some((file, when)) = launch.recommended.get(i) {
                        self.draw_recent(file, when, area, selected)?;
                    }
                }
                _ => {}
            }
        }
        self.draw_popup(view, launch);
        Ok(())
    }

    /// The name of the category being looked into, which leads back out.
    fn draw_way_back(&self, view: &View, category: Category, area: Area, selected: Option<Slot>) {
        let ink = if selected == Some(Slot::Back) {
            self.palette.text
        } else {
            self.palette.muted
        };
        let (left, top, bottom) = (area.left, area.top, area.top + area.height);
        // Back, in Segoe Fluent Icons.
        self.text(
            "\u{E76B}",
            &self.formats.small_glyph,
            rect(left - 6.0, top, left + 14.0, bottom),
            ink,
        );
        self.text(
            view.strings.categories[category as usize],
            &self.formats.section,
            rect(left + 20.0, top, left + area.width, bottom),
            self.palette.text,
        );
    }

    /// A category: its first apps, the rest in small, and its name, which
    /// gives way to that of the app being pointed at.
    fn draw_card(&mut self, view: &View, launch: &Launch, group: usize, area: Area) -> Result<()> {
        let Some((category, apps)) = launch.groups.get(group) else {
            return Ok(());
        };
        let screen = launch.screen();
        let card = rect(area.left, area.top, area.left + CARD, area.top + CARD);
        self.fill(card, 22.0, self.palette.chip);
        if launch.selected == Some(Slot::Card(group)) || launch.selected == Some(Slot::More(group))
        {
            self.outline(card, 22.0);
        }
        let mut name = view.strings.categories[*category as usize];
        let entry = |place: usize| apps.get(place).and_then(|&i| launch.apps.get(i));
        for i in 0..=PREVIEWS {
            let slot = Slot::Preview(group, i);
            let (Some(place), Some(app)) = (screen.area(slot), entry(i)) else {
                continue;
            };
            let icon = of(place);
            if launch.selected == Some(slot) {
                name = &app.name;
                let around = rect(
                    icon.left - 5.0,
                    icon.top - 5.0,
                    icon.right + 5.0,
                    icon.bottom + 5.0,
                );
                self.fill(around, 12.0, self.palette.chip);
                self.outline(around, 12.0);
            }
            let faded = launch.show_hidden && view.hidden.contains(&app.target);
            self.draw_small(app, icon, faded)?;
        }
        if let Some(place) = screen.area(Slot::More(group)) {
            const SMALL: f32 = 19.0;
            for i in 0..4 {
                let Some(app) = entry(PREVIEWS + i) else {
                    break;
                };
                let left = place.left + (i % 2) as f32 * (PREVIEW - SMALL);
                let top = place.top + (i / 2) as f32 * (PREVIEW - SMALL);
                self.draw_small(app, rect(left, top, left + SMALL, top + SMALL), false)?;
            }
        }
        let label = rect(
            area.left - 4.0,
            card.bottom + 3.0,
            card.right + 4.0,
            card.bottom + 25.0,
        );
        self.text(name, &self.formats.label, label, self.palette.text);
        Ok(())
    }

    fn draw_small(&mut self, app: &Entry, icon: D2D_RECT_F, faded: bool) -> Result<()> {
        if !self.draw_tile(&launchpad::large(&app.target), icon)? {
            self.fill(icon, (icon.right - icon.left) / 4.5, self.palette.chip);
        }
        if faded {
            // Marked, as its name is not there to be paler.
            self.outline(icon, 10.0);
        }
        Ok(())
    }

    /// The empty search field.
    fn draw_pill(&self, view: &View, area: Area) {
        self.fill(of(area), area.height / 2.0, self.palette.chip);
        self.outline(of(area), area.height / 2.0);
        let (left, top, bottom) = (area.left, area.top, area.top + area.height);
        self.text(
            "\u{E721}",
            &self.formats.glyph,
            rect(left + 8.0, top, left + 40.0, bottom),
            self.palette.muted,
        );
        self.text(
            view.strings.search_apps,
            &self.formats.name,
            rect(left + 48.0, top, left + area.width - 12.0, bottom),
            self.palette.muted,
        );
        if view.caret_visible {
            self.fill(
                rect(left + 45.0, top + 11.0, left + 46.5, bottom - 11.0),
                0.0,
                self.palette.text,
            );
        }
    }

    /// The icon of an app being held.
    pub(super) fn draw_held(&mut self, app: &Entry, (x, y): (f32, f32)) -> Result<()> {
        // SAFETY: Drawing on the surface of the frame in progress.
        unsafe { self.target.surface.Clear(Some(&color(0, 0, 0, 0.0))) };
        let (left, top) = (LIFT_ROOM + x, LIFT_ROOM + y);
        let icon = rect(left, top, left + ICON, top + ICON);
        self.draw_tile(&launchpad::large(&app.target), icon)?;
        Ok(())
    }

    fn draw_app(
        &mut self,
        app: &Entry,
        area: Area,
        selected: bool,
        held: bool,
        faded: bool,
    ) -> Result<()> {
        let left = area.left + (area.width - ICON) / 2.0;
        let icon = rect(left, area.top + 10.0, left + ICON, area.top + 10.0 + ICON);
        if selected && !held {
            let around = rect(
                icon.left - 8.0,
                icon.top - 8.0,
                icon.right + 8.0,
                icon.bottom + 8.0,
            );
            self.fill(around, 18.0, self.palette.chip);
            self.outline(around, 18.0);
        }
        if !held && !self.draw_tile(&launchpad::large(&app.target), icon)? {
            self.fill(icon, 16.0, self.palette.chip);
            self.text(
                glyph(Kind::App),
                &self.formats.glyph,
                icon,
                self.palette.text,
            );
        }
        let name = rect(
            area.left + 6.0,
            icon.bottom + 6.0,
            area.left + area.width - 6.0,
            icon.bottom + 28.0,
        );
        let ink = if faded {
            self.palette.faint
        } else {
            self.palette.text
        };
        self.text(&app.name, &self.formats.label, name, ink);
        Ok(())
    }

    /// An app's icon as the dock shows it: on the tile the settings choose,
    /// or as it is. `false` until the icon has been read.
    fn draw_tile(&mut self, key: &str, area: D2D_RECT_F) -> Result<bool> {
        let (mut dpi, mut unused) = (96.0, 96.0);
        // SAFETY: Reading our own surface's density.
        unsafe { self.target.surface.GetDpi(&mut dpi, &mut unused) };
        let side = ((area.right - area.left) * dpi / 96.0).round() as u32;
        let tile = self.look.tiles.map(|style| (style, side));
        let Some(bitmap) = self.kept(key, tile)? else {
            return Ok(false);
        };
        self.draw_bitmap(&bitmap, area, None)?;
        Ok(true)
    }

    fn draw_recent(&mut self, file: &Entry, when: &str, area: Area, selected: bool) -> Result<()> {
        let (left, top) = (area.left + 8.0, area.top);
        let right = area.left + area.width - 8.0;
        if selected {
            self.fill(
                rect(left, top, right, top + area.height - 2.0),
                10.0,
                self.palette.chip,
            );
        }
        let icon = rect(left + 10.0, top + 10.0, left + 42.0, top + 42.0);
        if !self.draw_icon(&launchpad::large(&file.target), icon)? {
            self.text(
                glyph(Kind::File),
                &self.formats.glyph,
                icon,
                self.palette.text,
            );
        }
        self.text(
            &file.name,
            &self.formats.name,
            rect(left + 54.0, top + 5.0, right - 8.0, top + 28.0),
            self.palette.text,
        );
        self.text(
            when,
            &self.formats.detail,
            rect(left + 54.0, top + 27.0, right - 8.0, top + 45.0),
            self.palette.muted,
        );
        Ok(())
    }

    fn outline(&self, area: D2D_RECT_F, radius: f32) {
        // SAFETY: As in `draw_launchpad`.
        unsafe {
            self.target.brush.SetColor(&self.palette.line);
            let rounded = D2D1_ROUNDED_RECT {
                rect: area,
                radiusX: radius,
                radiusY: radius,
            };
            self.target
                .surface
                .DrawRoundedRectangle(&rounded, &self.target.brush, 1.0, None);
        }
    }

    /// The results of a search, in the shape of the search window.
    fn draw_results(
        &mut self,
        view: &View,
        launch: &Launch,
        chip_areas: &[D2D_RECT_F],
    ) -> Result<()> {
        let layout = Layout::new(
            view.rows,
            view.panel_height,
            !view.chips.is_empty(),
            &self.look,
        );
        let (x, y) = launch.panel_origin(self.look.width);
        let mut before = Matrix3x2::default();
        // SAFETY: As in `draw_launchpad`; the transform is put back after.
        unsafe {
            self.target.surface.GetTransform(&mut before);
            let mut moved = before;
            moved.M31 += x;
            moved.M32 += y;
            self.target.surface.SetTransform(&moved);
        }
        let panel = rect(0.0, 0.0, self.look.width, layout.height);
        let mut behind = self.palette.background;
        behind.a = behind.a.max(0.9);
        self.fill(panel, PANEL_CORNER, behind);
        self.outline(panel, PANEL_CORNER);
        let drawn = self.draw_contents(view, chip_areas);
        // SAFETY: As above.
        unsafe { self.target.surface.SetTransform(&before) };
        drawn
    }

    fn draw_popup(&self, view: &View, launch: &Launch) {
        let Some(popup) = &launch.popup else {
            return;
        };
        let (width, height) = (launch.width, launch.height);
        let area = of(popup.area(width, height));
        let mut behind = self.palette.background;
        behind.a = 0.97;
        self.fill(area, 14.0, behind);
        self.outline(area, 14.0);
        for (index, choice) in popup.items.iter().enumerate() {
            let row = popup.row(index, width, height);
            if popup.starts_section(index) {
                let y = row.top - POPUP_BREAK / 2.0;
                let line = rect(area.left, y - 0.5, area.right, y + 0.5);
                self.fill(line, 0.0, self.palette.line);
            }
            let hovered = popup.hovered == Some(index);
            if hovered {
                self.fill(of(row), 9.0, self.palette.accent);
            }
            let ink = if hovered {
                self.palette.on_accent
            } else {
                self.palette.text
            };
            let text = match choice {
                // Asked by name, so the wrong thing is not removed.
                Choice::Uninstall(removal) if launch.confirming == Some(index) => {
                    let verb = view.strings.uninstall.trim_end_matches('…');
                    format!("{verb} {}?", removal.name().unwrap_or_default())
                }
                _ if launch.confirming == Some(index) => view.strings.confirm.to_string(),
                _ => label(choice, view.strings).to_string(),
            };
            let left = row.left + 8.0;
            let place = rect(left, row.top, left + 24.0, row.top + row.height);
            self.text(symbol(choice), &self.formats.small_glyph, place, ink);
            let inside = rect(
                row.left + 42.0,
                row.top,
                row.left + row.width,
                row.top + row.height,
            );
            self.text(&text, &self.formats.name, inside, ink);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, MSG, PM_REMOVE,
        PeekMessageW, RegisterClassW, SW_SHOWNOACTIVATE, ShowWindow, WNDCLASSW, WS_EX_NOACTIVATE,
        WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_POPUP,
    };
    use windows::core::w;

    use super::super::Renderer;
    use super::*;
    use crate::launchpad::{Hidden, POWER_WIDTH, Pins, Popup, USER_MENU_WIDTH};
    use crate::textfield::TextField;
    use crate::{categories, dates, icons, index};

    unsafe extern "system" fn proc(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        // SAFETY: Handed on as it came.
        unsafe { DefWindowProcW(window, message, wparam, lparam) }
    }

    /// Paints the launcher with this PC's apps on windows off the screen:
    /// its sections, the search bar, the power menu and a category. They stay
    /// a few seconds with `MUELLE_LAUNCH_SHOT` set, to be captured.
    #[test]
    #[ignore = "reads this PC's apps and opens windows off the screen"]
    fn native_launcher() -> Result<()> {
        const SIZE: (f32, f32) = (1536.0, 863.0);
        // SAFETY: COM for the test's thread.
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let strings = crate::strings::for_language(muelle_config::Language::Es);
        let apps = launchpad::all_apps(&index::apps()?);
        let known = categories::read(&apps).unwrap_or_default();
        let nowhere = std::env::temp_dir().join("muelle-launcher-test-none");
        let start = muelle_shell::start_pins::pinned().unwrap_or_default();
        let pinned = Pins::load(nowhere.clone()).entries(&apps, &start);
        let added = launchpad::added_lately();
        let new = apps
            .iter()
            .filter(|app| added.contains(&app.name) && app.target != launchpad::OURSELVES)
            .take(1)
            .map(|app| (app.clone(), strings.recently_added.to_string()));
        let files = launchpad::recent_files(5).into_iter().map(|file| {
            let when = file.modified.and_then(|time| dates::ago(time, strings));
            (file, when.unwrap_or_default())
        });
        let mut launch = Launch {
            width: SIZE.0,
            height: SIZE.1,
            pinned,
            recommended: new.chain(files).collect(),
            groups: categories::group(&apps, &known, |_| 0),
            apps,
            inside: None,
            searching: false,
            page: 0,
            selected: Some(Slot::Preview(0, 1)),
            popup: None,
            confirming: None,
            user: "Muelle".into(),
            show_hidden: false,
            hold: None,
        };
        assert!(!launch.screen().cells.is_empty());

        // SAFETY: A class and windows of the test's own, destroyed below.
        let instance = unsafe { GetModuleHandleW(None)? };
        unsafe {
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(proc),
                hInstance: instance.into(),
                lpszClassName: w!("MuelleLauncherTest"),
                ..Default::default()
            });
        }
        let hidden = Hidden::load(nowhere);
        let field = TextField::default();
        // SAFETY: As above.
        let window = unsafe {
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                w!("MuelleLauncherTest"),
                None,
                WS_POPUP,
                -20_000,
                0,
                SIZE.0 as i32,
                SIZE.1 as i32,
                None,
                None,
                Some(instance.into()),
                None,
            )?
        };
        let mut renderer = Renderer::new()?;
        let (requests, loaded) = icons::spawn(window, 0);
        let mut wanted: Vec<String> = launch
            .recommended
            .iter()
            .map(|(entry, _)| entry)
            .chain(&launch.apps)
            .map(|entry| launchpad::large(&entry.target))
            .collect();
        wanted.sort();
        wanted.dedup();
        let count = wanted.len();
        for key in wanted {
            let _ = requests.send(key);
        }
        for _ in 0..count {
            let Ok(one) = loaded.recv_timeout(Duration::from_secs(20)) else {
                break;
            };
            if let Some(icon) = one.icon {
                renderer.add_icon(one.target, icon);
            }
        }
        // SAFETY: Our own window.
        unsafe {
            let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
        }
        let stay = if std::env::var_os("MUELLE_LAUNCH_SHOT").is_some() {
            Duration::from_secs(3)
        } else {
            Duration::from_millis(50)
        };
        for (index, dark) in [
            (0, true),
            (1, true),
            (2, true),
            (3, true),
            (4, false),
            (5, true),
            (6, false),
        ] {
            launch.searching = index == 1;
            let (button, items, width) = if index == 2 {
                let items = vec![
                    Choice::Lock,
                    Choice::Sleep,
                    Choice::Hibernate,
                    Choice::ShutDown,
                    Choice::Restart,
                ];
                (Slot::Power, items, POWER_WIDTH)
            } else {
                let items = vec![Choice::AccountSettings, Choice::Lock, Choice::SignOut];
                (Slot::User, items, USER_MENU_WIDTH)
            };
            launch.confirming = (index == 4).then_some(2);
            launch.popup = launch
                .screen()
                .area(button)
                .filter(|_| index == 2 || index == 4)
                .map(|area| Popup::above(items, area, width, index == 2));
            if index > 4 {
                let app = String::new;
                let mut items: Vec<Choice> = (Shift::from(2, 8).into_iter())
                    .map(|to| Choice::Move(app(), to))
                    .collect();
                items.extend([
                    Choice::Unpin(app()),
                    Choice::RunAsAdmin(app()),
                    Choice::Reveal(app()),
                    Choice::PinToDock(app()),
                    Choice::Hide(app()),
                    Choice::Uninstall(crate::uninstall::Removal::Settings),
                ]);
                let at = launch.screen().area(Slot::Pinned(2));
                launch.popup = at.map(|area| Popup {
                    hovered: (index == 6).then_some(4),
                    ..Popup::new(items, (area.left + 70.0, area.top + 40.0))
                });
            }
            if index == 3 {
                launch.look_into(0);
            } else {
                launch.look_out();
            }
            let mut look = super::super::tests::sample_look(muelle_config::Glass::Solid);
            look.dark = dark;
            look.material = muelle_config::Material::Standard;
            let view = View {
                hidden: &hidden,
                strings,
                chips: &[],
                only: None,
                hints: false,
                field: &field,
                rows: &[],
                selected: 0,
                caret_visible: true,
                indexing: false,
                look,
                launch: Some(&launch),
                panel_height: 0.0,
                panel_scroll: 0.0,
            };
            renderer.try_paint(window, 1.0, &view)?;
            println!("ready {index}");
            let until = Instant::now() + stay;
            while Instant::now() < until {
                let mut message = MSG::default();
                // SAFETY: This thread's own messages.
                unsafe {
                    while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                        DispatchMessageW(&message);
                    }
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        drop(renderer);
        // SAFETY: Made above.
        unsafe { DestroyWindow(window) }
    }
}
