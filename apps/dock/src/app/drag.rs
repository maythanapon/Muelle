//! Icon reordering and OLE file drops, including spring-loaded activation.

use std::time::Instant;

use anyhow::Result;
use muelle_core::{
    bounce,
    layout::Rect,
    magnify::magnify,
    roster::{Roster, is_separator_id},
};
use muelle_shell::{
    files, pins,
    tracker::{self, normalize_id},
};
use windows::Win32::{
    Foundation::{HWND, LPARAM, POINT, RECT, WPARAM},
    System::Ole::DROPEFFECT,
    UI::{
        Input::KeyboardAndMouse::{GetAsyncKeyState, GetCapture, ReleaseCapture, VK_ESCAPE},
        WindowsAndMessaging::{
            GetCursorPos, GetSystemMetrics, KillTimer, PostMessageW, SM_CXDRAG, SetTimer,
        },
    },
};

use super::{
    App, DRAG_TIMER, DROP_RUN, Dragging, DropAction, Entry, HIDE_DELAY_MS, HIDE_TIMER, MERGE_SIDE,
    Outside, Press, REMOVE_DISTANCE, Role, SPRING_DELAY_MS, SPRING_TIMER, Stage, Surface,
    input::{group_is_foreground, primary_button_down},
    preferences::{explorer_id, save_settings},
    window_of,
};

/// The mirror whose display holds `point`, given each mirror's screen and
/// input window, or else the main Dock.
pub(super) fn surface_at(mirrors: impl IntoIterator<Item = (RECT, HWND)>, point: POINT) -> Surface {
    mirrors
        .into_iter()
        .find(|(screen, _)| {
            point.x >= screen.left
                && point.x < screen.right
                && point.y >= screen.top
                && point.y < screen.bottom
        })
        .map_or(Surface::Main, |(_, input)| Surface::Mirror(input))
}

pub(super) fn group_drop_contains(rect: &Rect, x: f32, y: f32) -> bool {
    let side = rect.width * MERGE_SIDE;
    x >= rect.x + side && x <= rect.x + rect.width - side && y >= rect.y && y < rect.y + rect.height
}

/// Dragging a single app or shortcut onto the dock pins it at the cursor
/// rather than passing the executable as a document to another app, while
/// keeping Trash and folder targets intact.
fn should_pin_over_role(role: Role, has_incoming_pin: bool) -> bool {
    has_incoming_pin && !matches!(role, Role::Trash | Role::Folder | Role::PinnedFolder)
}

/// Where a dragged icon is, in the coordinates of the Dock it is dragged on.
pub(super) struct DragSpot {
    /// Along the dock, as `App::cursor`.
    pub(super) cursor: f32,
    /// Across the dock: negative away from the screen edge.
    pub(super) across: f32,
    pub(super) icon: f32,
    pub(super) max_scale: f32,
    pub(super) gap: f32,
}

/// What moving the dragged icon to a spot does to the Dock.
#[derive(Debug, PartialEq)]
pub(super) enum DragStep {
    /// Held well off the dock: released there, the pin leaves the dock.
    Remove,
    /// Off the dock, where releasing changes nothing.
    Away,
    /// Over the middle of another pinned app or group, which it would join.
    Merge(String),
    /// The order already matches: only the picture follows the pointer.
    Stay,
    /// An open app moves among the open apps, before this one (or last).
    MoveRunning(Option<String>),
    /// Pinned (or kept pinned) before this one, or last.
    Pin(Option<String>),
}

/// Decides what dragging `id` to `spot` does, given the Dock's `entries` and
/// their magnified `rects`. Shared by the main Dock and its mirrors, which
/// differ only in their stage.
/// Held over the middle of another pinned app or a group, the dragged app
/// would join it in a group instead (see `MERGE_SIDE`).
pub(super) fn plan_drag(
    roster: &Roster,
    explorer: &str,
    id: &str,
    from_group: bool,
    entries: &[Entry],
    rects: &[Rect],
    spot: &DragSpot,
) -> DragStep {
    let pinned = roster.is_pinned(id);
    let group = roster.is_group(id);
    let separator = is_separator_id(id);
    let cursor = spot.cursor;
    let above = spot.across < -spot.icon * (spot.max_scale - 1.0 + REMOVE_DISTANCE);
    // A group never leaves the dock this way (it can be ungrouped from
    // its menu), and an app taken out of a group stays in the dock,
    // where it was last placed, wherever it is released.
    if pinned && above && !group && !from_group {
        return DragStep::Remove;
    }
    if above && from_group {
        return DragStep::Away;
    }

    let rise = spot.icon * (spot.max_scale - 1.0);
    let in_dock = spot.across >= -rise;
    if !group && !separator && in_dock {
        let merge = entries
            .iter()
            .zip(rects)
            .find(|(entry, rect)| {
                matches!(entry.role, Role::App | Role::Group)
                    && entry.id.as_ref().is_some_and(|other| {
                        other != id && other != explorer && roster.is_pinned(other)
                    })
                    && group_drop_contains(rect, cursor, spot.across)
            })
            .and_then(|(entry, _)| entry.id.clone());
        if let Some(merge) = merge {
            return DragStep::Merge(merge);
        }
    }

    let mut before = None;
    let mut pinned_end = f32::MIN;
    let mut running_before = None;
    let mut running_end = f32::MIN;
    for (entry, rect) in entries.iter().zip(rects) {
        let Some(other) = entry.id.as_deref() else {
            continue;
        };
        if !matches!(entry.role, Role::App | Role::Group | Role::Separator) {
            continue;
        }
        let ahead = rect.x + rect.width / 2.0 > cursor;
        if roster.is_pinned(other) {
            if other != id {
                pinned_end = rect.x + rect.width;
                if other != explorer && ahead && before.is_none() {
                    before = Some(other);
                }
            }
        } else if entry.running {
            running_end = rect.x + rect.width;
            if other != id && ahead && running_before.is_none() {
                running_before = Some(other);
            }
        }
    }
    if !pinned {
        if !in_dock {
            return DragStep::Stay;
        }
        // Moving among open apps keeps the icon unpinned. Explorer still
        // marks the end of the pinned section when it is the only pin.
        if before.is_none() && cursor > pinned_end + spot.gap {
            if cursor <= running_end + spot.gap {
                return DragStep::MoveRunning(running_before.map(str::to_owned));
            }
            return DragStep::Stay;
        }
    }

    let list = roster.pinned();
    let current = list
        .iter()
        .position(|pinned| pinned == id)
        .map(|index| list.get(index + 1).map(String::as_str));
    if current == Some(before) {
        return DragStep::Stay;
    }
    DragStep::Pin(before.map(str::to_owned))
}

impl App {
    /// Starts a drag on `on` once the cursor moves past the system drag
    /// threshold from a press there. Returns `true` while a drag is in
    /// progress on that Dock.
    pub(super) fn update_drag(&mut self, on: Surface, point: POINT) -> bool {
        if self.drag.is_none()
            && let Some(press) = self
                .press
                .as_ref()
                .filter(|press| press.draggable && press.on == on)
            && primary_button_down()
        {
            // SAFETY: Read-only query.
            let threshold = unsafe { GetSystemMetrics(SM_CXDRAG) }.max(1);
            if (point.x - press.at.x).abs() > threshold || (point.y - press.at.y).abs() > threshold
            {
                let id = press.id.clone();
                // A picker the press left open goes once the icon is dragged.
                self.close_preview();
                self.drag = Some(Dragging {
                    id,
                    on,
                    point,
                    removing: false,
                    merge: None,
                    from_group: false,
                });
            }
        }
        self.dragging_on(on)
    }

    /// Whether an icon is being dragged on `on`.
    pub(super) fn dragging_on(&self, on: Surface) -> bool {
        self.drag.as_ref().is_some_and(|drag| drag.on == on)
    }

    /// The Dock a press or a drag is on, if there is one.
    pub(super) fn held_surface(&self) -> Option<Surface> {
        self.drag
            .as_ref()
            .map(|drag| drag.on)
            .or_else(|| self.press.as_ref().map(|press| press.on))
    }

    /// The stage, pointer position along it and magnification of a Dock.
    pub(super) fn dock_on(&self, on: Surface) -> Option<(&Stage, f32, f32)> {
        match on {
            Surface::Main => Some((self.stage.as_ref()?, self.cursor, self.amount.value)),
            Surface::Mirror(hwnd) => {
                let mirror = self.dock_mirrors.iter().find(|m| m.input == hwnd)?;
                Some((mirror.stage.as_ref()?, mirror.cursor, mirror.amount.value))
            }
        }
    }

    /// The window that takes a Dock's mouse input.
    pub(super) fn input_on(&self, on: Surface) -> HWND {
        match on {
            Surface::Main => self.input,
            Surface::Mirror(hwnd) => hwnd,
        }
    }

    fn set_cursor_on(&mut self, on: Surface, cursor: f32) {
        match on {
            Surface::Main => self.cursor = cursor,
            Surface::Mirror(hwnd) => {
                if let Some(mirror) = self.dock_mirrors.iter_mut().find(|m| m.input == hwnd) {
                    mirror.cursor = cursor;
                }
            }
        }
    }

    /// Repaints the Dock `on`, with the drag if it is there.
    pub(super) fn render_on(&mut self, on: Surface) -> Result<()> {
        match on {
            Surface::Main => self.render(),
            Surface::Mirror(hwnd) => {
                let preview = self.preview_dock();
                let drag = self.drag.as_ref();
                match self.dock_mirrors.iter_mut().find(|m| m.input == hwnd) {
                    Some(mirror) => mirror.render(drag, preview),
                    None => Ok(()),
                }
            }
        }
    }

    /// Rebuilds every Dock after the order changed, then repaints `on` with
    /// the drag: a mirror whose icons did not change is not redrawn by the
    /// rebuild.
    fn refresh_on(&mut self, on: Surface) -> Result<()> {
        self.refresh()?;
        match on {
            Surface::Main => Ok(()),
            Surface::Mirror(_) => self.render_on(on),
        }
    }

    /// The pointer moved over the Dock `on`, or while it holds the mouse.
    pub(super) fn pointer_moved_on(&mut self, on: Surface) -> Result<()> {
        match on {
            Surface::Main => self.on_mouse_move(),
            Surface::Mirror(hwnd) => self.mirror_mouse_move(hwnd),
        }
    }

    /// Moves the dragged icon and reorders apps live, on whichever Dock it
    /// is dragged.
    pub(super) fn drag_to(&mut self, point: POINT) -> Result<()> {
        let Some(drag) = &self.drag else {
            return Ok(());
        };
        let on = drag.on;
        let Some((stage, _, amount)) = self.dock_on(on) else {
            return Ok(());
        };
        let (cursor, across) = stage.to_dock(point);
        let state = magnify(&stage.layout, cursor, amount, &stage.magnifier);
        let spot = DragSpot {
            cursor,
            across,
            icon: stage.icon,
            max_scale: stage.magnifier.max_scale,
            gap: stage.gap,
        };
        let step = plan_drag(
            &self.roster,
            &explorer_id(),
            &drag.id,
            drag.from_group,
            &stage.key.entries,
            &state.rects,
            &spot,
        );
        let id = drag.id.clone();
        self.set_cursor_on(on, cursor);
        if let Some(drag) = &mut self.drag {
            drag.point = point;
            drag.removing = step == DragStep::Remove;
            drag.merge = match &step {
                DragStep::Merge(target) => Some(target.clone()),
                _ => None,
            };
        }
        if let Some(ghost) = &self.ghost {
            ghost.move_to(point);
        }
        match step {
            DragStep::Remove | DragStep::Away | DragStep::Merge(_) | DragStep::Stay => {
                self.render_on(on)
            }
            DragStep::MoveRunning(before) => {
                if self.roster.move_running_before(&id, before.as_deref()) {
                    self.refresh_on(on)
                } else {
                    self.render_on(on)
                }
            }
            DragStep::Pin(before) => {
                self.roster.pin_before(&id, before.as_deref());
                self.refresh_on(on)
            }
        }
    }

    /// Hover driven by a drag from another app: OLE takes the mouse, so the
    /// dock gets no WM_MOUSEMOVE meanwhile.
    pub(super) fn hover_at(&mut self, point: POINT) -> Result<()> {
        let Some(stage) = &self.stage else {
            return Ok(());
        };
        self.cursor = stage.to_dock(point).0;
        if !self.hovering {
            self.hovering = true;
            self.amount.target = 1.0;
            self.slide.target = 0.0;
            self.last_frame = Instant::now();
            self.place_windows()?;
        }
        self.render()
    }

    /// `hover_at` on whichever Dock `on` is.
    pub(super) fn hover_on(&mut self, on: Surface, point: POINT) -> Result<()> {
        match on {
            Surface::Main => self.hover_at(point),
            Surface::Mirror(hwnd) => self.mirror_hover_at(hwnd, point),
        }
    }

    /// The pointer left the Dock `on`.
    fn leave_on(&mut self, on: Surface) -> Result<()> {
        match on {
            Surface::Main => self.on_mouse_leave(),
            Surface::Mirror(hwnd) => self.mirror_mouse_leave(hwnd),
        }
    }

    /// The Dock a point from another app's drag is over: the mirror on its
    /// display, or else the main Dock (and the popups it opens).
    pub(super) fn surface_at(&self, point: POINT) -> Surface {
        surface_at(
            self.dock_mirrors
                .iter()
                .map(|mirror| (mirror.screen, mirror.input)),
            point,
        )
    }

    /// The entry under the pointer on the Dock `on`, and that Dock's display
    /// for a mirror: its windows are the ones a drop there wakes.
    fn hovered_on(&self, on: Surface) -> Option<(&Entry, Option<RECT>)> {
        match on {
            Surface::Main => Some((self.hovered.and_then(|i| self.entries.get(i))?, None)),
            Surface::Mirror(hwnd) => {
                let mirror = self.dock_mirrors.iter().find(|m| m.input == hwnd)?;
                let entry = mirror
                    .hovered
                    .and_then(|i| mirror.stage.as_ref()?.key.entries.get(i))?;
                Some((entry, Some(mirror.screen)))
            }
        }
    }

    /// The windows of `id` that a drop resting on it brings forward.
    fn spring_windows(&self, id: &str, screen: Option<RECT>) -> Vec<isize> {
        match screen {
            Some(screen) => self.windows_of_on(id, Some(screen)),
            None => self.windows_of(id),
        }
    }

    pub(super) fn drop_action(&self) -> DropAction {
        if let Some(view) = &self.group_view
            && let Ok(Some((id, _))) = view.item_at_cursor()
            && (tracker::is_program(&id)
                || muelle_shell::browser_profiles::is_profile(&id)
                || tracker::is_shortcut(&id)
                || pins::launch_target(&id).is_some())
        {
            return DropAction::OpenWith(id);
        }
        let Some((stage, cursor, amount)) = self.dock_on(self.drop_on) else {
            return DropAction::Nothing;
        };
        let entries = &stage.key.entries;
        let state = magnify(&stage.layout, cursor, amount, &stage.magnifier);
        let target = state
            .icon_at(&stage.layout, cursor, stage.gap)
            .and_then(|index| entries.get(index));
        let Some(entry) = target else {
            return self.pin_action(entries, &state, cursor);
        };
        let Some(id) = entry.id.clone() else {
            return self.pin_action(entries, &state, cursor);
        };
        match entry.role {
            role if should_pin_over_role(role, self.incoming_pin.is_some()) => {
                self.pin_action(entries, &state, cursor)
            }
            Role::App
                if tracker::is_program(&id)
                    || muelle_shell::browser_profiles::is_profile(&id)
                    || tracker::is_shortcut(&id)
                    || pins::launch_target(&id).is_some() =>
            {
                DropAction::OpenWith(id)
            }
            Role::Trash => DropAction::Recycle,
            Role::Folder | Role::PinnedFolder
                if !self
                    .incoming
                    .iter()
                    .any(|file| file.eq_ignore_ascii_case(&id)) =>
            {
                DropAction::Transfer {
                    copy: !self
                        .incoming
                        .iter()
                        .all(|file| files::same_volume(file, &id)),
                    folder: id,
                }
            }
            // The user arranges the shortcuts folder in Explorer.
            Role::App
            | Role::Folder
            | Role::PinnedFolder
            | Role::Group
            | Role::Start
            | Role::Window
            | Role::Shortcuts
            | Role::Separator => DropAction::Nothing,
        }
    }

    /// A single app or shortcut dropped between icons is pinned there.
    pub(super) fn pin_action(
        &self,
        entries: &[Entry],
        state: &muelle_core::magnify::Magnified,
        cursor: f32,
    ) -> DropAction {
        if let Some(folder) = self.incoming_folder.clone()
            && self.pinned_folder(&folder).is_none()
        {
            return DropAction::PinFolder(folder);
        }
        let Some(id) = self.incoming_pin.clone() else {
            return DropAction::Nothing;
        };
        let explorer = explorer_id();
        let before = entries
            .iter()
            .zip(&state.rects)
            .find(|(entry, rect)| {
                matches!(entry.role, Role::App | Role::Group | Role::Separator)
                    && entry.id.as_ref().is_some_and(|other| {
                        *other != explorer && *other != id && self.roster.is_pinned(other)
                    })
                    && rect.x + rect.width / 2.0 > cursor
            })
            .and_then(|(entry, _)| entry.id.clone());
        DropAction::Pin { id, before }
    }

    pub(super) fn on_drag_enter(
        &mut self,
        incoming: Vec<String>,
        point: POINT,
    ) -> Result<DROPEFFECT> {
        self.close_preview();
        self.drop_on = self.surface_at(point);
        // What a single dropped app or shortcut would pin, worked out once:
        // drag-over runs on every mouse move, and reading a shortcut is a
        // COM call and a disk read.
        self.incoming_pin = match incoming.as_slice() {
            [file] if tracker::is_shortcut(file) => {
                pins::dropped_shortcut_id(std::path::Path::new(file))
            }
            [file] => Some(normalize_id(file)).filter(|id| id.ends_with(".exe")),
            _ => None,
        };
        self.incoming_folder = match incoming.as_slice() {
            [file] if std::path::Path::new(file).is_dir() => {
                super::folders::normalize_folder_path(file)
            }
            _ => None,
        };
        self.incoming = incoming;
        self.drag_over = true;
        self.on_drag_over(point)
    }

    pub(super) fn on_drag_over(&mut self, point: POINT) -> Result<DROPEFFECT> {
        self.hover_on(self.drop_on, point)?;
        if self.spring_opened_group {
            let over_group = self.group_view.as_ref().is_some_and(|v| v.contains(point));
            let over_dock = self.stage.as_ref().is_some_and(|stage| {
                let dock_point = stage.to_dock(point);
                dock_point.0 >= 0.0
                    && dock_point.0 < stage.layout.width
                    && dock_point.1 >= -stage.icon
                    && dock_point.1 < stage.layout.height
            });
            if !over_group && !over_dock {
                self.spring_opened_group = false;
                self.close_group_view();
            }
        }
        self.aim_spring();
        Ok(self.drop_action().effect())
    }

    pub(super) fn on_drag_leave(&mut self) -> Result<()> {
        self.incoming.clear();
        self.incoming_pin = None;
        self.incoming_folder = None;
        self.end_drag_over();
        self.leave_on(self.drop_on)
    }

    pub(super) fn end_drag_over(&mut self) {
        self.drag_over = false;
        if self.spring.take().is_some() {
            // SAFETY: Our own timer on our own window.
            unsafe {
                let _ = KillTimer(Some(self.input), SPRING_TIMER);
            }
        }
        if self.spring_opened_group {
            self.spring_opened_group = false;
            self.close_group_view();
        }
    }

    /// The entry under a drag that can spring open: an app with windows,
    /// a minimized window's thumbnail, or a group of pinned apps.
    pub(super) fn spring_target(&self) -> Option<String> {
        if self.incoming_pin.is_some() {
            return None;
        }
        if let Some(view) = &self.group_view
            && let Ok(Some((id, _))) = view.item_at_cursor()
            && !self.windows_of(&id).is_empty()
        {
            return Some(id);
        }
        let (entry, screen) = self.hovered_on(self.drop_on)?;
        let id = entry.id.clone()?;
        match entry.role {
            Role::App if !self.spring_windows(&id, screen).is_empty() => Some(id),
            Role::Window => Some(id),
            // Its apps unfold over the main Dock only.
            Role::Group if screen.is_none() => Some(id),
            _ => None,
        }
    }

    /// Starts the spring delay when the drag moves onto another entry; the
    /// delay restarts on each new entry, so sweeping across the dock opens
    /// nothing.
    pub(super) fn aim_spring(&mut self) {
        let target = self.spring_target();
        if target == self.spring {
            return;
        }
        // SAFETY: Our own timer on our own window; setting it again restarts it.
        unsafe {
            if target.is_some() {
                SetTimer(Some(self.input), SPRING_TIMER, SPRING_DELAY_MS, None);
            } else {
                let _ = KillTimer(Some(self.input), SPRING_TIMER);
            }
        }
        self.spring = target;
    }

    /// The drag rested on an app, a minimized window, or a group:
    /// - For a group: unfolds its member apps.
    /// - For a window: restores it to the front.
    /// - For an app: brings its windows to the front under the pointer so the drop
    ///   lands in the app; or cycles to the next window if already foreground.
    pub(super) fn spring_open(&mut self) -> Result<Option<Outside>> {
        // SAFETY: Our own timer on our own window.
        unsafe {
            let _ = KillTimer(Some(self.input), SPRING_TIMER);
        }
        if !self.drag_over || self.spring_target() != self.spring {
            return Ok(None);
        }
        let Some(id) = self.spring.clone() else {
            return Ok(None);
        };
        if let Some(view) = &self.group_view
            && let Ok(Some((item_id, _))) = view.item_at_cursor()
            && item_id == id
        {
            let windows = self.windows_of(&id);
            if windows.is_empty() {
                return Ok(None);
            }
            self.start_bounce(id.clone(), Some(bounce::HOP_SECONDS));
            return Ok(self.activating(windows));
        }
        let Some((entry, screen)) = self.hovered_on(self.drop_on) else {
            return Ok(None);
        };
        match entry.role {
            Role::Group => {
                self.start_bounce(id.clone(), Some(bounce::HOP_SECONDS));
                self.spring_opened_group = true;
                self.open_group_view(&id)?;
                Ok(None)
            }
            Role::Window => {
                let Some(hwnd) = window_of(&id) else {
                    return Ok(None);
                };
                self.start_bounce(id.clone(), Some(bounce::HOP_SECONDS));
                Ok(self.activating(vec![hwnd]))
            }
            Role::App => {
                let windows = self.spring_windows(&id, screen);
                if windows.is_empty() {
                    return Ok(None);
                }
                let foreground = tracker::foreground_window();
                let target_windows = if group_is_foreground(&windows, foreground) {
                    if windows.len() <= 1 {
                        return Ok(None);
                    }
                    let pos = windows.iter().position(|&w| w == foreground).unwrap_or(0);
                    let next = windows[(pos + 1) % windows.len()];
                    unsafe {
                        SetTimer(Some(self.input), SPRING_TIMER, SPRING_DELAY_MS, None);
                    }
                    vec![next]
                } else {
                    windows
                };
                self.start_bounce(id.clone(), Some(bounce::HOP_SECONDS));
                Ok(self.activating(target_windows))
            }
            _ => Ok(None),
        }
    }

    pub(super) fn on_drop(&mut self, point: POINT) -> Result<DROPEFFECT> {
        let on = self.drop_on;
        self.hover_on(on, point)?;
        let action = self.drop_action();
        let effect = action.effect();
        let files = std::mem::take(&mut self.incoming);
        self.incoming_pin = None;
        self.incoming_folder = None;
        self.end_drag_over();
        self.pending_drop = match action {
            DropAction::Nothing => None,
            DropAction::OpenWith(app) => {
                self.start_bounce(app.clone(), None);
                Some(Outside::OpenWith(app, files))
            }
            DropAction::Recycle => Some(Outside::Recycle(files)),
            DropAction::Transfer { folder, copy } => Some(Outside::Transfer {
                folder,
                files,
                copy,
            }),
            DropAction::Pin { id, before } => {
                // A dropped shortcut that is needed to open the app (it has
                // arguments, or opens a script) is kept as Muelle's own copy,
                // so the pin keeps working if the original is deleted.
                let id = match files.first() {
                    Some(file) if tracker::is_shortcut(file) => {
                        pins::keep_shortcut(std::path::Path::new(file))
                    }
                    _ => Some(id),
                };
                if let Some(id) = id {
                    self.icons.invalidate(&id);
                    self.roster.pin_before(&id, before.as_deref());
                    save_settings(&self.roster, &self.config);
                    self.refresh()?;
                }
                None
            }
            DropAction::PinFolder(folder) => {
                self.pin_folder(folder)?;
                None
            }
        };
        if self.pending_drop.is_some() {
            // SAFETY: Posting a message to our own window.
            unsafe {
                let _ = PostMessageW(Some(self.input), DROP_RUN, WPARAM(0), LPARAM(0));
            }
        }
        // The mouse is still over the dock; the next WM_MOUSEMOVE starts a
        // tracked hover again.
        self.leave_on(on)?;
        Ok(effect)
    }

    pub(super) fn on_release(&mut self) -> Result<Option<Outside>> {
        let on = self.held_surface().unwrap_or_default();
        let press = self.press.take();
        // Sample the release position too: the final WM_MOUSEMOVE can be
        // coalesced or delivered to another window outside this dock.
        let positioned = if self.drag.is_some() {
            self.pointer_moved_on(on)
        } else {
            Ok(())
        };
        let drag = self.drag.take();
        self.ghost = None;
        self.stop_drag_input();
        positioned?;
        let Some(drag) = drag else {
            // A late button-up after polling/cancellation must never launch
            // an app, nor should releasing over a different icon.
            return match press {
                Some(Press {
                    id,
                    on: Surface::Main,
                    ..
                }) => self.on_click(&id),
                Some(Press {
                    id,
                    on: Surface::Mirror(hwnd),
                    ..
                }) => self.mirror_release(hwnd, &id),
                None => Ok(None),
            };
        };
        if let Some(target) = &drag.merge {
            self.roster.group_with(&drag.id, target);
        } else if drag.removing {
            self.roster.unpin(&drag.id);
            pins::forget_shortcut(&drag.id);
        }
        // The drag may have left two separators side by side.
        self.roster.tidy_separators();
        save_settings(&self.roster, &self.config);
        self.refresh()?;
        self.leave_if_outside(on, drag.point)?;
        self.after_group_drag(&drag)?;
        // The order may already match the live drag. Repaint anyway so the
        // icon settles into its slot even if the pointer stops moving.
        self.render_on(on)?;
        Ok(None)
    }

    /// Capture can be lost mid-drag (Alt+Tab, a system dialog): keep the order
    /// reached so far.
    pub(super) fn cancel_drag(&mut self) -> Result<()> {
        let on = self.held_surface().unwrap_or_default();
        self.press = None;
        self.group_was_open = None;
        self.folder_stack_was_open = None;
        self.ghost = None;
        self.stop_drag_input();
        let Some(drag) = self.drag.take() else {
            return Ok(());
        };
        self.roster.tidy_separators();
        save_settings(&self.roster, &self.config);
        self.leave_if_outside(on, drag.point)?;
        self.after_group_drag(&drag)?;
        self.render_on(on)
    }

    /// `on`'s input window lost the mouse: cancels a press or a drag there,
    /// but not one that moved to another Dock's window meanwhile.
    pub(super) fn cancel_drag_on(&mut self, on: Surface) -> Result<()> {
        if self.held_surface().is_some_and(|held| held != on) {
            return Ok(());
        }
        self.cancel_drag()
    }

    pub(super) fn stop_drag_input(&self) {
        // Never release capture now held by a menu or a different popup.
        // SAFETY: Our timer and the current thread's capture window.
        unsafe {
            let _ = KillTimer(Some(self.input), DRAG_TIMER);
            // The hide delay may have expired while a press held the dock
            // open. Resume it once capture/polling ends, including cancellation.
            if self.config.hides_automatically() && !self.hovering {
                SetTimer(Some(self.input), HIDE_TIMER, HIDE_DELAY_MS, None);
            }
            let capture = GetCapture();
            if capture == self.input || self.dock_mirrors.iter().any(|m| m.input == capture) {
                let _ = ReleaseCapture();
            }
        }
    }

    pub(super) fn poll_drag(&mut self) -> Result<Option<Outside>> {
        if self.press.is_none() && self.drag.is_none() {
            self.stop_drag_input();
            return Ok(None);
        }
        // SAFETY: Read-only physical button state, independent of capture.
        let (down, escape) = unsafe {
            (
                primary_button_down(),
                GetAsyncKeyState(i32::from(VK_ESCAPE.0)) < 0,
            )
        };
        if escape {
            self.cancel_drag()?;
        } else if !down {
            // Button-up may still be queued. Resolve the release once here;
            // on_release consumes the press, so a late message is harmless.
            return self.on_release();
        } else {
            let mut point = POINT::default();
            // SAFETY: Valid output for this query.
            unsafe { GetCursorPos(&mut point)? };
            let previous = self
                .drag
                .as_ref()
                .map(|drag| drag.point)
                .or_else(|| self.press.as_ref().map(|press| press.at));
            if previous != Some(point) {
                let on = self.held_surface().unwrap_or_default();
                self.pointer_moved_on(on)?;
            }
        }
        Ok(None)
    }

    /// A drag out of a group starts away from the dock, so no hover ends
    /// with it: the input area shrinks back now, and an auto-hidden dock
    /// goes down.
    pub(super) fn after_group_drag(&mut self, drag: &Dragging) -> Result<()> {
        if !drag.from_group || self.hovering {
            return Ok(());
        }
        if self.config.hides_automatically() {
            // SAFETY: Timer on our own window.
            unsafe { SetTimer(Some(self.input), HIDE_TIMER, HIDE_DELAY_MS, None) };
        }
        self.place_windows()
    }
}

#[cfg(test)]
mod group_drop_tests {
    use super::{Rect, group_drop_contains};

    #[test]
    fn grouping_requires_the_pointer_over_the_icon_not_another_monitor_below_it() {
        let icon = Rect {
            x: 80.0,
            y: -24.0,
            width: 72.0,
            height: 72.0,
        };
        assert!(group_drop_contains(&icon, 116.0, 12.0));
        for y in [-25.0, 48.0, 200.0] {
            assert!(
                !group_drop_contains(&icon, 116.0, y),
                "outside the icon at y={y}"
            );
        }
    }

    #[test]
    fn the_sides_of_an_icon_remain_available_for_reordering() {
        let icon = Rect {
            x: 80.0,
            y: -24.0,
            width: 72.0,
            height: 72.0,
        };
        for x in [79.0, 81.0, 151.0, 153.0] {
            assert!(!group_drop_contains(&icon, x, 12.0));
        }
    }
}

#[cfg(test)]
mod surface_at_tests {
    use windows::Win32::Foundation::{HWND, POINT, RECT};

    use super::{Surface, surface_at};

    const LEFT: RECT = RECT {
        left: -1920,
        top: 0,
        right: 0,
        bottom: 1080,
    };
    const ABOVE: RECT = RECT {
        left: 0,
        top: -1440,
        right: 2560,
        bottom: 0,
    };

    fn mirrors() -> [(RECT, HWND); 2] {
        [(LEFT, HWND(0x10 as *mut _)), (ABOVE, HWND(0x20 as *mut _))]
    }

    #[test]
    fn a_drop_on_a_secondary_display_goes_to_its_mirror() {
        assert_eq!(
            surface_at(mirrors(), POINT { x: -10, y: 1070 }),
            Surface::Mirror(HWND(0x10 as *mut _))
        );
        assert_eq!(
            surface_at(mirrors(), POINT { x: 1280, y: -5 }),
            Surface::Mirror(HWND(0x20 as *mut _))
        );
    }

    #[test]
    fn a_drop_anywhere_else_goes_to_the_main_dock() {
        // The main display, right of the left mirror's screen edge.
        assert_eq!(
            surface_at(mirrors(), POINT { x: 0, y: 1070 }),
            Surface::Main
        );
        assert_eq!(surface_at([], POINT { x: -10, y: 1070 }), Surface::Main);
    }
}

#[cfg(test)]
mod plan_drag_tests {
    use muelle_core::{layout::ItemKind, roster::Roster};

    use super::{DragSpot, DragStep, Entry, Rect, Role, plan_drag};

    const ICON: f32 = 48.0;
    const EXPLORER: &str = "explorer.exe";

    /// `a` and `b` pinned, `c` and `d` open but not pinned, one icon each
    /// in a row at rest.
    fn dock() -> (Roster, Vec<Entry>, Vec<Rect>) {
        let mut roster = Roster::new(vec!["a".into(), "b".into()], Vec::new());
        roster.sync(["c", "d"]);
        let entries: Vec<Entry> = ["a", "b", "c", "d"]
            .iter()
            .map(|id| Entry {
                kind: ItemKind::Icon,
                id: Some((*id).to_owned()),
                role: Role::App,
                running: matches!(*id, "c" | "d"),
                members: Vec::new(),
            })
            .collect();
        let rects = (0..entries.len())
            .map(|index| Rect {
                x: index as f32 * ICON,
                y: -ICON,
                width: ICON,
                height: ICON,
            })
            .collect();
        (roster, entries, rects)
    }

    fn spot(cursor: f32, across: f32) -> DragSpot {
        DragSpot {
            cursor,
            across,
            icon: ICON,
            max_scale: 2.0,
            gap: 4.0,
        }
    }

    fn plan(
        roster: &Roster,
        entries: &[Entry],
        rects: &[Rect],
        id: &str,
        at: DragSpot,
    ) -> DragStep {
        plan_drag(roster, EXPLORER, id, false, entries, rects, &at)
    }

    #[test]
    fn a_pin_dragged_well_off_the_dock_is_removed() {
        let (roster, entries, rects) = dock();
        assert_eq!(
            plan(&roster, &entries, &rects, "a", spot(24.0, -1000.0)),
            DragStep::Remove
        );
    }

    #[test]
    fn an_open_app_dragged_off_the_dock_is_not_removed() {
        let (roster, entries, rects) = dock();
        assert_eq!(
            plan(&roster, &entries, &rects, "c", spot(120.0, -1000.0)),
            DragStep::Stay
        );
    }

    #[test]
    fn a_pin_dragged_past_the_next_pin_moves_after_it() {
        let (roster, entries, rects) = dock();
        // Past the right side of `b`, before the open apps.
        assert_eq!(
            plan(&roster, &entries, &rects, "a", spot(92.0, -4.0)),
            DragStep::Pin(None)
        );
    }

    #[test]
    fn a_pin_held_in_its_own_place_changes_nothing() {
        let (roster, entries, rects) = dock();
        assert_eq!(
            plan(&roster, &entries, &rects, "a", spot(20.0, -4.0)),
            DragStep::Stay
        );
    }

    #[test]
    fn an_open_app_dragged_among_the_pins_is_pinned_there() {
        let (roster, entries, rects) = dock();
        // Over the left side of `b`: between `a` and `b`.
        assert_eq!(
            plan(&roster, &entries, &rects, "d", spot(50.0, -4.0)),
            DragStep::Pin(Some("b".into()))
        );
    }

    #[test]
    fn an_open_app_dragged_among_open_apps_stays_unpinned() {
        let (roster, entries, rects) = dock();
        // `d` over the left side of `c`.
        assert_eq!(
            plan(&roster, &entries, &rects, "d", spot(104.0, -4.0)),
            DragStep::MoveRunning(Some("c".into()))
        );
    }

    #[test]
    fn held_over_the_middle_of_a_pin_it_would_join_it() {
        let (roster, entries, rects) = dock();
        assert_eq!(
            plan(&roster, &entries, &rects, "c", spot(72.0, -24.0)),
            DragStep::Merge("b".into())
        );
    }

    #[test]
    fn an_app_out_of_a_group_is_never_removed() {
        let (roster, entries, rects) = dock();
        assert_eq!(
            plan_drag(
                &roster,
                EXPLORER,
                "a",
                true,
                &entries,
                &rects,
                &spot(24.0, -1000.0)
            ),
            DragStep::Away
        );
    }
}

#[cfg(test)]
mod spring_loaded_tests {
    #[test]
    fn window_cycling_rotates_through_open_windows() -> Result<(), &'static str> {
        let windows = [101, 102, 103];
        let foreground = 101;
        let pos = windows
            .iter()
            .position(|&w| w == foreground)
            .ok_or("foreground window missing")?;
        let next = windows[(pos + 1) % windows.len()];
        assert_eq!(next, 102);

        let pos = windows
            .iter()
            .position(|&w| w == 103)
            .ok_or("last window missing")?;
        let next = windows[(pos + 1) % windows.len()];
        assert_eq!(next, 101);
        Ok(())
    }

    #[test]
    fn single_window_does_not_cycle() {
        let windows = [101];
        let foreground = 101;
        let should_cycle = windows.len() > 1 && windows.contains(&foreground);
        assert!(!should_cycle);
    }
}

#[cfg(test)]
mod pin_drop_tests {
    use super::{Role, should_pin_over_role};

    #[test]
    fn dragging_a_program_pins_across_dock_icons_but_preserves_trash_and_folders() {
        for (name, role) in [
            ("App", Role::App),
            ("Group", Role::Group),
            ("Start", Role::Start),
            ("Window", Role::Window),
            ("Shortcuts", Role::Shortcuts),
            ("Separator", Role::Separator),
        ] {
            assert!(should_pin_over_role(role, true), "pin over {name}");
            assert!(!should_pin_over_role(role, false), "non-pin over {name}");
        }
        for (name, role) in [
            ("Trash", Role::Trash),
            ("Folder", Role::Folder),
            ("PinnedFolder", Role::PinnedFolder),
        ] {
            assert!(!should_pin_over_role(role, true), "keep {name} target");
        }
    }
}
