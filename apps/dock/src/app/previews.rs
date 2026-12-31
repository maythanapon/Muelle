//! Window preview dwell, presentation and stable ordering tests.

use anyhow::Result;
use muelle_config::{DockApps, WindowPreviews};
use muelle_core::magnify::magnify;
use windows::Win32::{
    Foundation::{HWND, POINT, RECT},
    UI::WindowsAndMessaging::{GetCursorPos, KillTimer, SetTimer},
};

use crate::{
    multi_window_view::{self, MultiWindowView},
    scene::Theme,
};

use super::{
    App, HIDE_DELAY_MS, HIDE_TIMER, PREVIEW_DWELL_MS, PREVIEW_TIMER, Role, Surface, window_of,
};

impl App {
    /// The Dock the open previews belong to, if there are any.
    pub(super) fn preview_dock(&self) -> Option<Surface> {
        self.preview.as_ref().map(|_| self.preview_on)
    }

    /// The input window of a Dock. `None` once a mirror's display is gone.
    fn input_of(&self, on: Surface) -> Option<HWND> {
        match on {
            Surface::Main => Some(self.input),
            Surface::Mirror(hwnd) => self
                .dock_mirrors
                .iter()
                .any(|m| m.input == hwnd)
                .then_some(hwnd),
        }
    }

    /// Whether the pointer is on a Dock.
    fn hovering_on(&self, on: Surface) -> bool {
        match on {
            Surface::Main => self.hovering,
            Surface::Mirror(hwnd) => self
                .dock_mirrors
                .iter()
                .any(|m| m.input == hwnd && m.hovering),
        }
    }

    /// The display whose windows a Dock shows: `None` for those of all.
    pub(super) fn app_display_on(&self, on: Surface) -> Option<RECT> {
        match on {
            Surface::Main => self.app_display(),
            Surface::Mirror(hwnd) => (self.config.dock_apps == DockApps::Display)
                .then(|| self.dock_mirrors.iter().find(|m| m.input == hwnd))
                .flatten()
                .map(|m| m.screen),
        }
    }

    pub(super) fn preview_target(&self, on: Surface) -> Option<(&str, usize)> {
        let (hovering, hovered, entries, fullscreen) = match on {
            Surface::Main => (
                self.hovering,
                self.hovered,
                &self.entries,
                self.fullscreen || self.switching,
            ),
            Surface::Mirror(hwnd) => {
                let mirror = self.dock_mirrors.iter().find(|m| m.input == hwnd)?;
                (
                    mirror.hovering,
                    mirror.hovered,
                    &mirror.stage.as_ref()?.key.entries,
                    mirror.fullscreen,
                )
            }
        };
        if !hovering
            || fullscreen
            || self.menu_open
            || self.card_popup_open()
            || self.press.is_some()
            || self.drag.is_some()
            || self.drag_over
            || self.group_view.is_some()
            || self.folder_stack.is_some()
        {
            return None;
        }
        let index = hovered?;
        let entry = entries.get(index)?;
        let id = entry.id.as_deref()?;
        let has_windows = match entry.role {
            Role::App if entry.running => self
                .windows
                .iter()
                .filter(|window| window.app_id == id)
                .nth(0)
                .is_some(),
            Role::Window => {
                window_of(id).is_some_and(|hwnd| self.windows.iter().any(|w| w.hwnd == hwnd))
            }
            _ => false,
        };
        has_windows.then_some((id, index))
    }

    /// What opens its previews after the pointer rests on it: the preview
    /// target, as far as the settings let hovering open one (issue #156).
    fn hover_target(&self, on: Surface) -> Option<(&str, usize)> {
        let (id, index) = self.preview_target(on)?;
        let shown = match self.config.window_previews {
            WindowPreviews::Always => true,
            // A minimized window's own tile has just the one.
            WindowPreviews::Multiple => self.windows_of_on(id, self.app_display_on(on)).len() > 1,
            WindowPreviews::Never => false,
        };
        shown.then_some((id, index))
    }

    /// Whether the pointer is still on the icon whose previews are open.
    pub(super) fn pointer_on_preview_icon(&self) -> bool {
        self.preview.as_ref().is_some_and(|view| {
            self.preview_target(self.preview_on)
                .is_some_and(|(id, _)| id == view.app_id)
        })
    }

    /// The pointer moved on the Dock `on`: starts, keeps or drops the wait
    /// before the previews of the icon under it open.
    pub(super) fn aim_preview(&mut self, on: Surface) {
        let target = self.hover_target(on).map(|(id, _)| id);
        if self.preview.as_ref().is_some_and(|picker| {
            target.is_none_or(|id| on == self.preview_on && id == picker.app_id)
        }) {
            self.cancel_preview_dwell();
            return;
        }
        let candidate = target.map(|id| (on, id.to_owned()));
        if candidate == self.preview_candidate {
            return;
        }
        // Crossing a neighbor on the way to a card must not destroy the
        // current picker. A replacement has the same dwell as first opening.
        self.cancel_preview_dwell();
        if candidate.is_some() {
            // SAFETY: The timer belongs to our UI window.
            unsafe { SetTimer(Some(self.input), PREVIEW_TIMER, PREVIEW_DWELL_MS, None) };
            self.preview_candidate = candidate;
        }
    }

    pub(super) fn cancel_preview_dwell(&mut self) {
        if self.preview_candidate.take().is_some() {
            // SAFETY: The one-shot dwell belongs to our UI window.
            unsafe {
                let _ = KillTimer(Some(self.input), PREVIEW_TIMER);
            }
        }
    }

    /// The pointer left the Dock `on`. A wait already started on another
    /// Dock goes on: Windows may report the leave after the pointer gets there.
    pub(super) fn cancel_preview_dwell_on(&mut self, on: Surface) {
        if self
            .preview_candidate
            .as_ref()
            .is_some_and(|(dock, _)| *dock == on)
        {
            self.cancel_preview_dwell();
        }
    }

    /// Closes the previews opened from the Dock `on`, or about to be.
    pub(super) fn close_preview_on(&mut self, on: Surface) {
        self.cancel_preview_dwell_on(on);
        if self.preview_dock() == Some(on) {
            self.close_preview();
        }
    }

    pub(super) fn close_preview(&mut self) {
        if self.preview_candidate.take().is_none() && self.preview.is_none() {
            return;
        }
        // SAFETY: The timer belongs to our UI window.
        unsafe {
            let _ = KillTimer(Some(self.input), PREVIEW_TIMER);
        }
        if self.preview.take().is_some()
            && self.config.hides_automatically()
            && !self.hovering_on(self.preview_on)
        {
            unsafe { SetTimer(Some(self.input), HIDE_TIMER, HIDE_DELAY_MS, None) };
        }
    }

    pub(super) fn preview_tick(&mut self) -> Result<()> {
        let mut point = POINT::default();
        // SAFETY: Read-only pointer and window queries on the UI thread.
        if unsafe { GetCursorPos(&mut point) }.is_err() {
            self.close_preview();
            return Ok(());
        }
        // SAFETY: End the one-shot dwell before creating the preview.
        unsafe {
            let _ = KillTimer(Some(self.input), PREVIEW_TIMER);
        }
        let Some((on, candidate)) = self.preview_candidate.take() else {
            return Ok(());
        };
        let Some((id, index)) = self.hover_target(on) else {
            return Ok(());
        };
        if id != candidate
            || Some(unsafe { windows::Win32::UI::WindowsAndMessaging::WindowFromPoint(point) })
                != self.input_of(on)
        {
            return Ok(());
        }
        self.show_preview(on, candidate, index)
    }

    /// As on the Windows taskbar, a click on an app with several windows
    /// shows them to pick from, instead of bringing them all to the front.
    /// Whether the picker is now open for `id`: false where it cannot open
    /// here (another icon under the pointer, a menu open, an unfolded group),
    /// and the click then does what it did.
    pub(super) fn show_windows_on_click(&mut self, on: Surface, id: &str) -> bool {
        if self.preview_on == on && self.preview.as_ref().is_some_and(|view| view.app_id == id) {
            return true;
        }
        let Some(index) = self
            .preview_target(on)
            .and_then(|(target, index)| (target == id).then_some(index))
        else {
            return false;
        };
        self.cancel_preview_dwell();
        if let Err(error) = self.show_preview(on, id.to_owned(), index) {
            muelle_shell::log::line(&format!("selector de ventanas al hacer clic: {error:#}"));
        }
        self.preview.is_some()
    }

    /// Whether a press on the hovered icon leaves its open picker up: the
    /// click that follows only keeps it, so it must not close and open again.
    /// Not when clicks bring the latest window forward instead: the press
    /// then closes a hover picker before the window comes to the front.
    pub(super) fn press_keeps_preview(&self, on: Surface) -> bool {
        let Some(view) = &self.preview else {
            return false;
        };
        if self.preview_on != on || !self.config.click_shows_windows {
            return false;
        }
        let hovered = match on {
            Surface::Main => self.hovered.and_then(|index| self.entries.get(index)),
            Surface::Mirror(hwnd) => self
                .dock_mirrors
                .iter()
                .find(|m| m.input == hwnd)
                .and_then(|m| m.stage.as_ref()?.key.entries.get(m.hovered?)),
        };
        hovered.is_some_and(|entry| {
            entry.role == Role::App
                && entry.id.as_deref() == Some(view.app_id.as_str())
                && self
                    .windows_of_on(&view.app_id, self.app_display_on(on))
                    .len()
                    > 1
        })
    }

    fn show_preview(&mut self, on: Surface, candidate: String, index: usize) -> Result<()> {
        let Some((stage, cursor, amount)) = self.dock_on(on) else {
            return Ok(());
        };
        let state = magnify(&stage.layout, cursor, amount, &stage.magnifier);
        let Some(rect) = state.rects.get(index) else {
            return Ok(());
        };
        let anchor = stage.screen_rect(*rect);
        let windows = self.preview_windows(on, &candidate);
        if windows.is_empty() {
            return Ok(());
        }
        let view = MultiWindowView::show(
            &self.gfx,
            candidate,
            windows,
            &multi_window_view::Anchor {
                icon: anchor,
                screen: stage.key.screen,
                edge: stage.frame.edge,
            },
            stage.scale,
            Theme::new(stage.key.look),
        )?;
        self.preview = Some(view);
        self.preview_on = on;
        // The view owns its animation and dismissal timer while it is open.
        self.render()?;
        Ok(())
    }

    fn preview_windows(&self, on: Surface, id: &str) -> Vec<isize> {
        let screen = self.app_display_on(on);
        if let Some(hwnd) = window_of(id) {
            self.windows
                .iter()
                .find(|w| w.hwnd == hwnd && self.window_on_display(hwnd, screen))
                .map(|w| w.hwnd)
                .into_iter()
                .collect()
        } else {
            let mut windows = self.preview_order.windows_of(&self.windows, id);
            windows.retain(|&hwnd| self.window_on_display(hwnd, screen));
            windows
        }
    }

    pub(super) fn sync_preview(&mut self) -> Result<()> {
        let Some(view) = &self.preview else {
            return Ok(());
        };
        let windows = self.preview_windows(self.preview_on, &view.app_id);
        if windows.is_empty() {
            self.close_preview();
        } else if !view.matches(&windows)
            && let Some(view) = &mut self.preview
        {
            view.sync_windows(&self.gfx, windows)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod preview_order_tests {
    use super::super::{PreviewOrder, Surface};
    use muelle_shell::tracker::TrackedWindow;

    fn window(hwnd: isize, app: &str, minimized: bool) -> TrackedWindow {
        TrackedWindow {
            hwnd,
            app_id: app.into(),
            minimized,
        }
    }

    #[test]
    fn activation_and_minimizing_do_not_move_preview_cards() {
        let mut order = PreviewOrder::default();
        order.update(&[
            window(3, "browser", false),
            window(2, "browser", false),
            window(1, "browser", false),
        ]);
        let current = [
            window(1, "browser", false),
            window(3, "browser", true),
            window(2, "browser", false),
        ];
        order.update(&current);
        assert_eq!(order.windows_of(&current, "browser"), vec![1, 2, 3]);
        assert_eq!(
            current[0].hwnd, 1,
            "activation order must remain independent"
        );
    }

    #[test]
    fn newly_opened_windows_append_and_closed_windows_leave_no_stale_positions() {
        let mut order = PreviewOrder::default();
        order.update(&[window(2, "browser", false), window(1, "browser", false)]);
        let current = [window(3, "browser", false), window(1, "browser", false)];
        order.update(&current);
        assert_eq!(order.windows_of(&current, "browser"), vec![1, 3]);
        let current = [
            window(2, "browser", false),
            window(3, "browser", false),
            window(1, "browser", false),
        ];
        order.update(&current);
        assert_eq!(order.windows_of(&current, "browser"), vec![1, 3, 2]);
    }

    #[test]
    fn app_groups_keep_their_order_when_other_apps_change() {
        let mut order = PreviewOrder::default();
        order.update(&[
            window(3, "editor", false),
            window(2, "browser", false),
            window(1, "browser", false),
        ]);
        let current = [
            window(4, "editor", false),
            window(2, "browser", false),
            window(1, "browser", false),
        ];
        order.update(&current);
        assert_eq!(order.windows_of(&current, "browser"), vec![1, 2]);
        assert_eq!(order.windows_of(&current, "editor"), vec![4]);
        order.update(&[]);
        assert!(order.0.is_empty());
    }

    #[test]
    #[ignore = "Offscreen owned HWNDs only; no user input, focus or settings changes"]
    fn hovering_opens_previews_as_the_setting_says() -> anyhow::Result<()> {
        use crate::app::{
            Entry, Role,
            visibility::tests::{Fixture, queue},
        };
        use muelle_config::WindowPreviews::{Always, Multiple, Never};
        use muelle_core::layout::ItemKind;
        let _queue = queue()?;
        let mut fixture = Fixture::new()?;
        let app = &mut fixture.app;
        app.windows = vec![
            window(1, "editor", false),
            window(2, "browser", false),
            window(3, "browser", false),
        ];
        app.entries = ["editor", "browser"]
            .map(|id| Entry {
                kind: ItemKind::Icon,
                id: Some(id.into()),
                role: Role::App,
                running: true,
                members: Vec::new(),
            })
            .to_vec();
        app.hovering = true;
        let mut opens = |previews, index| {
            app.config.window_previews = previews;
            app.hovered = Some(index);
            app.hover_target(Surface::Main).is_some()
        };
        assert!(opens(Always, 0) && opens(Always, 1));
        assert!(!opens(Multiple, 0), "one window: nothing to choose");
        assert!(opens(Multiple, 1));
        assert!(!opens(Never, 0) && !opens(Never, 1));
        // A click on an app with several windows still offers them.
        assert!(
            app.preview_target(Surface::Main)
                .is_some_and(|(id, _)| id == "browser")
        );
        Ok(())
    }

    #[test]
    #[ignore = "Offscreen owned HWNDs and DWM only; no user input, focus or settings changes"]
    fn only_the_icon_under_the_pointer_holds_its_previews_open() -> anyhow::Result<()> {
        use crate::{
            app::{
                Entry, Role,
                visibility::tests::{Fixture, queue},
            },
            multi_window_view::{Anchor, MultiWindowView},
            scene::Theme,
        };
        use muelle_core::{frame::DockEdge, layout::ItemKind};
        use windows::Win32::Foundation::RECT;
        let _queue = queue()?;
        let mut fixture = Fixture::new()?;
        let app = &mut fixture.app;
        let source = app.visual.0 as isize;
        app.windows = vec![
            window(source, "putty", false),
            window(app.input.0 as isize, "editor", false),
        ];
        app.entries = ["putty", "editor"]
            .map(|id| Entry {
                kind: ItemKind::Icon,
                id: Some(id.into()),
                role: Role::App,
                running: true,
                members: Vec::new(),
            })
            .to_vec();
        app.hovering = true;
        app.hovered = Some(0);
        assert!(!app.pointer_on_preview_icon(), "nothing is open");
        app.preview = Some(MultiWindowView::show(
            &app.gfx,
            "putty".into(),
            vec![source],
            &Anchor {
                icon: RECT {
                    left: -32000,
                    top: -31000,
                    right: -31940,
                    bottom: -30940,
                },
                screen: RECT {
                    left: -33000,
                    top: -33000,
                    right: -30000,
                    bottom: -30000,
                },
                edge: DockEdge::Bottom,
            },
            1.0,
            Theme::new(crate::appearance::current()),
        )?);
        assert!(app.pointer_on_preview_icon());
        app.hovered = Some(1);
        assert!(!app.pointer_on_preview_icon(), "on another icon");
        app.hovered = Some(0);
        app.hovering = false;
        assert!(!app.pointer_on_preview_icon(), "off the dock");
        Ok(())
    }

    #[test]
    #[ignore = "Offscreen owned HWNDs and DWM only; no user input, focus or settings changes"]
    fn crossing_a_neighbor_icon_does_not_destroy_the_open_window_picker() -> anyhow::Result<()> {
        use crate::{
            app::{
                Entry, Role,
                visibility::tests::{Fixture, queue},
            },
            multi_window_view::{Anchor, MultiWindowView},
            scene::Theme,
        };
        use muelle_core::{frame::DockEdge, layout::ItemKind};
        use windows::Win32::Foundation::RECT;
        let _queue = queue()?;
        let mut fixture = Fixture::new()?;
        let app = &mut fixture.app;
        app.config.window_previews = muelle_config::WindowPreviews::Always;
        app.windows = vec![
            window(app.visual.0 as isize, "putty", false),
            window(app.input.0 as isize, "editor", false),
        ];
        app.entries = ["putty", "editor"]
            .map(|id| Entry {
                kind: ItemKind::Icon,
                id: Some(id.into()),
                role: Role::App,
                running: true,
                members: Vec::new(),
            })
            .to_vec();
        app.preview = Some(MultiWindowView::show(
            &app.gfx,
            "putty".into(),
            vec![app.visual.0 as isize],
            &Anchor {
                icon: RECT {
                    left: -32000,
                    top: -31000,
                    right: -31940,
                    bottom: -30940,
                },
                screen: RECT {
                    left: -33000,
                    top: -33000,
                    right: -30000,
                    bottom: -30000,
                },
                edge: DockEdge::Bottom,
            },
            1.0,
            Theme::new(crate::appearance::current()),
        )?);
        app.hovering = true;
        app.hovered = Some(1);
        app.aim_preview(Surface::Main);
        assert_eq!(
            app.preview.as_ref().map(|view| view.app_id.as_str()),
            Some("putty"),
            "a neighboring icon must dwell before replacing the picker"
        );
        assert_eq!(
            app.preview_candidate,
            Some((Surface::Main, "editor".to_owned()))
        );
        app.hovered = Some(0);
        app.aim_preview(Surface::Main);
        assert!(
            app.preview_candidate.is_none(),
            "returning to the source cancels replacement"
        );
        app.hovered = Some(1);
        app.aim_preview(Surface::Main);
        app.on_mouse_leave()?;
        assert!(
            app.preview.is_some(),
            "leaving the dock hands the picker to its own dismissal logic"
        );
        assert!(
            app.preview_candidate.is_none(),
            "leaving cancels the neighboring icon's dwell"
        );
        // Reuse the same open picker as sessions appear/disappear. The old
        // implementation closed it even though the app's icon did not move.
        app.preview_order.update(&app.windows);
        app.sync_preview()?;
        assert!(app.preview.is_some());
        app.windows[1].app_id = "putty".into();
        app.sync_preview()?;
        assert!(
            app.preview
                .as_ref()
                .is_some_and(|view| view.matches(&[app.visual.0 as isize, app.input.0 as isize]))
        );
        app.windows.remove(0);
        app.preview_order.update(&app.windows);
        app.sync_preview()?;
        assert!(
            app.preview
                .as_ref()
                .is_some_and(|view| view.matches(&[app.input.0 as isize]))
        );
        // A minimized-window tile addresses an HWND, not an app identifier.
        app.preview
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("picker unexpectedly closed"))?
            .app_id = crate::app::window_id(app.input.0 as isize);
        app.sync_preview()?;
        assert!(app.preview.is_some());
        app.windows.clear();
        app.sync_preview()?;
        assert!(
            app.preview.is_none(),
            "the last closed session dismisses the picker"
        );
        app.close_preview();
        Ok(())
    }

    #[test]
    #[ignore = "Offscreen owned HWNDs and DWM only; no user input, focus or settings changes"]
    fn docks_on_other_displays_open_previews_from_their_own_icons() -> anyhow::Result<()> {
        use crate::app::{
            Entry, Role,
            mirrors::DockMirror,
            visibility::tests::{Fixture, queue},
        };
        use muelle_config::{DockApps, WindowPreviews};
        use muelle_core::{layout::ItemKind, magnify::magnify};
        use muelle_shell::system::Monitor;
        use windows::Win32::Foundation::{POINT, RECT};
        let _queue = queue()?;
        let mut fixture = Fixture::new()?;
        let app = &mut fixture.app;
        app.config.window_previews = WindowPreviews::Always;
        app.windows = vec![
            window(app.visual.0 as isize, "browser", false),
            window(app.input.0 as isize, "browser", false),
        ];
        app.preview_order.update(&app.windows);
        let screen = RECT {
            left: -33000,
            top: -33000,
            right: -31000,
            bottom: -32000,
        };
        let mirror = DockMirror::for_test(&app.gfx, screen)?;
        let on = Surface::Mirror(mirror.input);
        let input = mirror.input;
        app.dock_mirrors.push(mirror);
        app.refresh_dock_mirror(
            0,
            Monitor {
                screen,
                work_left: screen.left,
                work_top: screen.top,
                work_right: screen.right,
                work_bottom: screen.bottom,
                scale: 1.0,
            },
        )?;
        let stage = app.dock_mirrors[0]
            .stage
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("the mirror has no stage"))?;
        // Its first icon is the app; the main Dock has none at all.
        stage.key.entries[0] = Entry {
            kind: ItemKind::Icon,
            id: Some("browser".into()),
            role: Role::App,
            running: true,
            members: Vec::new(),
        };
        let rest = magnify(&stage.layout, 0.0, 0.0, &stage.magnifier);
        let icon = stage.screen_rect(rest.rects[0]);
        let over = POINT {
            x: (icon.left + icon.right) / 2,
            y: (icon.top + icon.bottom) / 2,
        };

        app.mirror_move_pointer(input, over)?;
        assert_eq!(
            app.preview_candidate,
            Some((on, "browser".to_owned())),
            "resting on another display's icon waits to open its previews"
        );
        app.cancel_preview_dwell_on(Surface::Main);
        assert!(
            app.preview_candidate.is_some(),
            "a late leave from the main Dock must not end that wait"
        );
        app.mirror_mouse_leave(input)?;
        assert!(app.preview_candidate.is_none());

        // A click there has windows to offer too; the main Dock has none.
        app.mirror_move_pointer(input, over)?;
        assert_eq!(app.preview_target(on), Some(("browser", 0)));
        assert_eq!(app.preview_target(Surface::Main), None);
        assert_eq!(app.preview_windows(on, "browser").len(), 2);
        // Set to show each display's apps, one window here is no choice.
        app.config.window_previews = WindowPreviews::Multiple;
        assert!(app.hover_target(on).is_some());
        app.config.dock_apps = DockApps::Display;
        let elsewhere = app.windows[1].hwnd;
        app.display_apps
            .screens
            .insert(elsewhere, RECT { left: 0, ..screen });
        assert!(app.hover_target(on).is_none());
        app.config.dock_apps = DockApps::All;

        // That display's Dock goes away, and what it was about to open with it.
        assert!(app.preview_candidate.is_some());
        app.config.dock_all_displays = false;
        app.sync_dock_mirrors(screen)?;
        assert!(app.preview_candidate.is_none());
        Ok(())
    }
}
