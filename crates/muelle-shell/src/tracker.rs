//! Open windows and the apps they belong to.
//!
//! An app identifier is a shell name that can be opened and resolved to an icon
//! and display name: the lowercase executable path or, for packaged (Store) apps
//! and web apps that Windows lists on their own, `shell:AppsFolder\<AppUserModelID>`.

use std::{
    collections::{HashMap, HashSet},
    sync::OnceLock,
};

use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, HWND, LPARAM, POINT, RECT, WPARAM},
        Graphics::Dwm::{
            DWM_CLOAKED_SHELL, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
        },
        Storage::{
            EnhancedStorage::PKEY_AppUserModel_ID, Packaging::Appx::GetApplicationUserModelId,
        },
        System::Threading::{
            GetCurrentProcessId, OpenProcess, PROCESS_NAME_WIN32,
            PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
        },
        UI::{
            Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow},
            WindowsAndMessaging::{
                EnumWindows, FindWindowExW, GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GetClassNameW,
                GetForegroundWindow, GetWindow, GetWindowLongW, GetWindowPlacement, GetWindowRect,
                GetWindowThreadProcessId, InternalGetWindowText, IsIconic, IsWindow,
                IsWindowVisible, IsZoomed, PostMessageW, SC_CLOSE, SM_CXPADDEDBORDER,
                SM_CXSIZEFRAME, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER,
                SWP_NOSIZE, SetWindowPos, WINDOWPLACEMENT, WM_SYSCOMMAND, WPF_RESTORETOMAXIMIZED,
                WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_THICKFRAME,
            },
        },
    },
    core::{BOOL, PWSTR, w},
};

pub const APPS_FOLDER: &str = "shell:AppsFolder\\";
const FRAME_HOST_CLASS: &str = "ApplicationFrameWindow";
/// The window class of a UWP or shell surface outside an app frame.
const CORE_WINDOW_CLASS: &str = "Windows.UI.Core.CoreWindow";

mod fullscreen;
mod helper;
mod hidden;
mod topmost;

pub use helper::program_id;
pub use hidden::{has_hidden_main_window, hidden_main_windows};
pub use topmost::{clear_topmost, is_topmost};

pub use fullscreen::{
    display_is_fullscreen, foreground_is_fullscreen, foreground_is_lock_screen, is_launcher,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrackedWindow {
    pub hwnd: isize,
    pub app_id: String,
    pub minimized: bool,
}

#[must_use]
pub fn normalize_id(id: &str) -> String {
    // Shortcuts kept as pins (see `pins::shortcut_id`) keep their case: the
    // shell shows their file name as the label.
    if id.starts_with(APPS_FOLDER) || is_shortcut(id) || crate::browser_profiles::is_profile(id) {
        id.to_owned()
    } else {
        id.to_lowercase()
    }
}

/// Lists app windows and tracks which app each window belongs to.
///
/// Identifying a window's app requires opening its process or querying shell
/// properties, which makes each lookup expensive. The cache limits this to once
/// per window, when it appears.
#[derive(Debug, Default)]
pub struct WindowTracker {
    app_ids: HashMap<isize, String>,
    /// Native dialogs owned by disposable child copies of our own executable
    /// (such as `--shell-worker` for emptying the Recycle Bin, issue #170), and
    /// those of `is_file_picker`.
    ignored_helpers: HashSet<isize>,
    /// Windows that were on screen and that their app hid without closing
    /// them, as WeChat, Discord or Steam do when they go to the notification
    /// area. They keep their entry in `app_ids`.
    hidden: HashSet<isize>,
}

impl WindowTracker {
    /// Recheck browser identity on focus, including apps that publish it late.
    /// Existing icon workers resolve appearance; no new process scan or polling.
    pub fn refresh_browser(&mut self, hwnd: isize) -> bool {
        if let Some(program) = self.app_ids.get(&hwnd).and_then(|id| {
            crate::browser_profiles::program(id).or_else(|| {
                // Firefox names a private window as such once it is shown
                // (#72): first seen as Firefox, it moves to its own icon.
                crate::browser_profiles::is_gecko(id)
                    .then_some(std::borrow::Cow::Borrowed(id.as_str()))
            })
        }) && let Some(id) = focused_browser_identity(HWND(hwnd as *mut _), &program)
            && self.app_ids.get(&hwnd) != Some(&id)
        {
            self.app_ids.insert(hwnd, id);
            return true;
        }
        if let Some(current) = self.app_ids.get(&hwnd)
            && current.starts_with(APPS_FOLDER)
            && let Some(aumid) = window_aumid(HWND(hwnd as *mut _))
        {
            let current_aumid = current.strip_prefix(APPS_FOLDER).unwrap_or(current);
            if !aumid.eq_ignore_ascii_case(current_aumid) {
                let mut pid = 0u32;
                // SAFETY: Read-only lookup; a closed window leaves `pid` 0.
                unsafe { GetWindowThreadProcessId(HWND(hwnd as *mut _), Some(&mut pid)) };
                let image = (pid != 0).then(|| process_image(pid)).flatten();
                if crate::pins::is_separate_packaged_app(&aumid, image.as_deref()) {
                    self.app_ids.insert(hwnd, format!("{APPS_FOLDER}{aumid}"));
                    return true;
                }
            }
        }
        false
    }

    pub fn list(&mut self) -> Vec<TrackedWindow> {
        self.list_with_workspaces(false)
    }

    /// Optionally includes shell-cloaked windows on other Windows/tiling-WM
    /// workspaces. App-cloaked and inherited-cloak windows remain excluded.
    pub fn list_with_workspaces(&mut self, show_other_workspaces: bool) -> Vec<TrackedWindow> {
        unsafe extern "system" fn collect(hwnd: HWND, list: LPARAM) -> BOOL {
            // SAFETY: `list` points to the Vec passed by `list` and remains
            // alive for the entire synchronous enumeration.
            unsafe { (*(list.0 as *mut Vec<HWND>)).push(hwnd) };
            true.into()
        }

        let mut all: Vec<HWND> = Vec::new();
        // SAFETY: The Vec pointer remains valid until EnumWindows returns.
        unsafe {
            let _ = EnumWindows(Some(collect), LPARAM(&raw mut all as isize));
        }

        let candidates: Vec<HWND> = all
            .into_iter()
            .filter(|&hwnd| is_app_window(hwnd, show_other_workspaces))
            .collect();

        let windows: Vec<TrackedWindow> = candidates
            .iter()
            .copied()
            .filter_map(|hwnd| {
                let key = hwnd.0 as isize;
                if self.ignored_helpers.contains(&key) {
                    return None;
                }
                let app_id = match self.app_ids.get(&key) {
                    Some(id) => id.clone(),
                    // A newly created UWP app may not have declared an
                    // identifier yet (`Pending`): do not cache it so the
                    // lookup can be retried.
                    None => match resolve_app_id(hwnd) {
                        ResolvedApp::Id(id) => {
                            self.app_ids.insert(key, id.clone());
                            id
                        }
                        ResolvedApp::Helper => {
                            self.ignored_helpers.insert(key);
                            return None;
                        }
                        ResolvedApp::Pending => return None,
                    },
                };
                Some(TrackedWindow {
                    hwnd: key,
                    app_id,
                    minimized: unsafe { IsIconic(hwnd).as_bool() },
                })
            })
            .collect();

        self.hidden = self
            .app_ids
            .iter()
            .filter(|(hwnd, id)| {
                windows.iter().all(|window| window.hwnd != **hwnd)
                    && hidden::keeps_app_open(id)
                    && hidden::is_hidden(HWND(**hwnd as *mut _))
            })
            .map(|(hwnd, _)| *hwnd)
            .collect();
        // Remove closed windows because Windows reuses their handles.
        let hidden = &self.hidden;
        self.app_ids.retain(|hwnd, _| {
            hidden.contains(hwnd) || windows.iter().any(|window| window.hwnd == *hwnd)
        });
        self.ignored_helpers.retain(|hwnd| {
            candidates
                .iter()
                .any(|candidate| candidate.0 as isize == *hwnd)
        });
        windows
    }

    /// Apps with a window hidden since it was last seen on screen, as of the
    /// last `list`: still open, in the notification area.
    #[must_use]
    pub fn hidden_apps(&self) -> Vec<String> {
        let mut apps: Vec<String> = self
            .hidden
            .iter()
            .filter_map(|hwnd| self.app_ids.get(hwnd).cloned())
            .collect();
        apps.sort_unstable();
        apps.dedup();
        apps
    }

    /// Whether `hwnd` is one of the windows behind `hidden_apps`.
    #[must_use]
    pub fn is_hidden_window(&self, hwnd: isize) -> bool {
        self.hidden.contains(&hwnd)
    }
}

#[must_use]
pub fn title(hwnd: isize) -> String {
    let mut buffer = [0u16; 256];
    // SAFETY: The buffer remains alive during the call, which returns the number of characters written.
    let len = unsafe { InternalGetWindowText(HWND(hwnd as *mut _), &mut buffer) };
    String::from_utf16_lossy(&buffer[..len.max(0) as usize])
}

/// Whether a window has a title, which Windows itself keeps, as for [`title`].
/// `GetWindowText` would ask a window of our own process with a message, and
/// wait forever if its thread sleeps: the dock froze on a right click.
#[must_use]
pub fn has_title(hwnd: HWND) -> bool {
    let mut buffer = [0u16; 2];
    // SAFETY: The buffer remains alive during the call.
    unsafe { InternalGetWindowText(hwnd, &mut buffer) > 0 }
}

/// Restored-state rectangle of a window, also valid while it is minimized.
/// Workspace coordinates match screen coordinates here: the work area starts at
/// the screen's top-left corner because the dock reserves only the bottom edge.
#[must_use]
pub fn normal_rect(hwnd: isize) -> Option<RECT> {
    let mut placement = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    // SAFETY: The structure has its size initialized and lives for the call.
    unsafe { GetWindowPlacement(HWND(hwnd as *mut _), &mut placement) }.ok()?;
    // Placement uses workspace coordinates, whose origin is the top-left
    // corner of the work area: below the menu bar when it is shown.
    let (dx, dy) = crate::system::primary_monitor().map_or((0, 0), |monitor| {
        (
            monitor.work_left - monitor.screen.left,
            monitor.work_top - monitor.screen.top,
        )
    });
    let local = placement.rcNormalPosition;
    let rect = RECT {
        left: local.left + dx,
        top: local.top + dy,
        right: local.right + dx,
        bottom: local.bottom + dy,
    };
    (rect.right > rect.left && rect.bottom > rect.top).then_some(rect)
}

/// Where a window is on screen now, and whether it is maximized; `None`
/// while it is minimized. Taken whenever the dock looks at its windows, so a
/// minimize knows where a snapped window was: Windows keeps a snapped
/// window's pre-snap rectangle as its "normal" one.
#[must_use]
pub fn screen_rect(hwnd: isize) -> Option<(RECT, bool)> {
    let window = HWND(hwnd as *mut _);
    // SAFETY: Read-only queries on a window handle.
    unsafe {
        if IsIconic(window).as_bool() {
            return None;
        }
        let mut rect = RECT::default();
        GetWindowRect(window, &mut rect).ok()?;
        Some((rect, IsZoomed(window).as_bool()))
    }
}

/// The part of a window that shows on screen: its frame without the
/// invisible resize borders Windows 10 and 11 put around it (some 7 px on
/// each side but the top at 100 %), which `screen_rect` includes. `None`
/// while it is minimized.
#[must_use]
pub fn visible_rect(hwnd: isize) -> Option<RECT> {
    screen_rect(hwnd)?;
    frame_rect(HWND(hwnd as *mut _))
}

/// A window's frame without its invisible resize borders, or its whole
/// rectangle when DWM cannot tell.
fn frame_rect(window: HWND) -> Option<RECT> {
    let mut whole = RECT::default();
    let mut rect = RECT::default();
    // SAFETY: Read-only queries; `rect` is a valid output of the attribute's size.
    unsafe {
        GetWindowRect(window, &mut whole).ok()?;
        let framed = DwmGetWindowAttribute(
            window,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&raw mut rect).cast(),
            size_of::<RECT>() as u32,
        );
        Some(if framed.is_ok() { rect } else { whole })
    }
}

/// Whether the program `app_id` (an executable path, as `normalize_id`
/// writes it) has a process running, windows or not: an app that lives in
/// the notification area, such as Rainmeter. Packaged apps are not looked
/// up: always `false`.
///
/// One process snapshot; only processes with the same file name are opened.
#[must_use]
pub fn is_running(app_id: &str) -> bool {
    process_of(app_id).is_some()
}

/// The first process that runs the program `app_id`, as [`is_running`] looks
/// for it.
#[must_use]
pub fn process_of(app_id: &str) -> Option<u32> {
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    if app_id.starts_with(APPS_FOLDER) {
        return None;
    }
    let name = std::path::Path::new(app_id)
        .file_name()?
        .to_str()?
        .to_lowercase();
    // SAFETY: The snapshot is closed below; `entry` has its size set and
    // belongs to it.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut found = None;
        let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
        while more && found.is_none() {
            let len = entry
                .szExeFile
                .iter()
                .position(|&unit| unit == 0)
                .unwrap_or(entry.szExeFile.len());
            if String::from_utf16_lossy(&entry.szExeFile[..len]).to_lowercase() == name {
                found = process_image(entry.th32ProcessID)
                    .filter(|image| normalize_id(image) == app_id)
                    .map(|_| entry.th32ProcessID);
            }
            more = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
        found
    }
}

/// The app a process belongs to, from the process alone: its package's app, the
/// one its Squirrel launcher registered (Discord), or its program.
#[must_use]
pub fn process_app_id(pid: u32) -> Option<String> {
    // SAFETY: The handle is closed before leaving the block.
    let packaged = unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let packaged = packaged_app_id(process);
        let _ = CloseHandle(process);
        packaged
    };
    packaged.or_else(|| {
        let image = process_image(pid)?;
        Some(squirrel_window_identity(&image).unwrap_or_else(|| program_id(&image)))
    })
}

/// The app a process of a package belongs to. `None` for other programs.
///
/// # Safety
/// `process` must be open with `PROCESS_QUERY_LIMITED_INFORMATION`.
unsafe fn packaged_app_id(process: HANDLE) -> Option<String> {
    let mut buffer = [0u16; 1024];
    let mut len = buffer.len() as u32;
    // SAFETY: The buffer has the declared length.
    unsafe { GetApplicationUserModelId(process, &mut len, Some(PWSTR(buffer.as_mut_ptr()))) }
        .is_ok()
        .then(|| {
            // `len` includes the null terminator.
            let aumid = String::from_utf16_lossy(&buffer[..len.saturating_sub(1) as usize]);
            format!("{APPS_FOLDER}{aumid}")
        })
}

/// The executable a process runs, if it can be queried.
#[must_use]
pub fn process_image(pid: u32) -> Option<String> {
    // SAFETY: The handle is closed before returning; the buffer has the
    // declared length.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buffer = [0u16; 1024];
        let mut len = buffer.len() as u32;
        let read = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(process);
        read.then(|| String::from_utf16_lossy(&buffer[..len as usize]))
    }
}

/// How far a window's top edge (`visible`) must drop for its title bar to
/// clear `strip`, the screen strip the menu bar keeps for itself; `None` when
/// it is not under it.
fn drop_below(visible: RECT, strip: RECT) -> Option<i32> {
    let under = visible.top < strip.bottom
        && visible.bottom > strip.top
        && visible.left < strip.right
        && visible.right > strip.left;
    under.then_some(strip.bottom - visible.top)
}

/// How far [`keep_below`] drops a window: as [`drop_below`], but never a
/// window whose frame (`whole`) covers its whole `screen`. Borderless games
/// such as Dota 2 keep the title bar style while they fill the display;
/// dropped below the bar, they no longer covered it and the dock and the bar
/// stayed over the game.
fn title_bar_drop(whole: RECT, visible: RECT, strip: RECT, screen: RECT) -> Option<i32> {
    if covers(whole, screen) {
        return None;
    }
    drop_below(visible, strip)
}

/// The whole monitor `window` is on (most of it, or the nearest one).
fn monitor_rect(window: HWND) -> Option<RECT> {
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: Read-only queries; `info` has its size set and outlives the call.
    unsafe {
        GetMonitorInfoW(
            MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST),
            &mut info,
        )
        .as_bool()
        .then_some(info.rcMonitor)
    }
}

/// Moves a window whose title bar sits under the menu bar's `strip` to just
/// below it, as macOS keeps windows under its menu bar. The bar's reservation
/// only places maximized windows and those Windows positions itself: an app
/// may still open one at the very top of the screen, such as Firefox popups
/// from `window.open()`, and the bar, always on top, then hid its title bar
/// and caption buttons (issue #53).
///
/// Leaves alone maximized and minimized windows, windows without a title bar
/// (full screen, borderless, popups of menus), and a window the user is
/// still dragging: it moves once they let go.
pub fn keep_below(hwnd: isize, strip: RECT) {
    use windows::Win32::UI::WindowsAndMessaging::{
        GUI_INMOVESIZE, GUITHREADINFO, GetGUIThreadInfo, SWP_NOZORDER, WS_CAPTION, WS_CHILD,
    };
    let window = HWND(hwnd as *mut _);
    // SAFETY: Read-only queries on a window handle; on a window that is gone
    // they fail and nothing moves.
    unsafe {
        if !IsWindowVisible(window).as_bool()
            || IsIconic(window).as_bool()
            || IsZoomed(window).as_bool()
            || is_cloaked(window)
        {
            return;
        }
        let style = GetWindowLongW(window, GWL_STYLE) as u32;
        if style & WS_CAPTION.0 != WS_CAPTION.0 || style & WS_CHILD.0 != 0 {
            return;
        }
        let mut gui = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        let thread = GetWindowThreadProcessId(window, None);
        if GetGUIThreadInfo(thread, &mut gui).is_ok() && gui.flags.contains(GUI_INMOVESIZE) {
            return;
        }
    }
    let (Some(visible), Some((whole, _)), Some(screen)) =
        (visible_rect(hwnd), screen_rect(hwnd), monitor_rect(window))
    else {
        return;
    };
    let Some(drop) = title_bar_drop(whole, visible, strip, screen) else {
        return;
    };
    // SAFETY: Moves another app's window without activating it or changing
    // its size or z-order; asynchronous, so a hung app cannot block the dock.
    unsafe {
        let _ = SetWindowPos(
            window,
            None,
            whole.left,
            whole.top + drop,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
        );
    }
}

/// Where a window that is about to minimize, or has just started to, was on
/// screen. Once it started it no longer says so itself: it is at -32000.
///
/// Returns the whole window, invisible resize borders included (where its
/// live thumbnail goes), and the part that was visible on screen (what the
/// genie copies and flies). `last_seen` is the [`screen_rect`] taken while
/// it was not maximized, if any.
///
/// A maximized window fills its monitor's work area, plus its borders: its
/// "normal" rectangle is the smaller one it returns to when un-maximized,
/// and flying from it made the genie jump first.
#[must_use]
pub fn rect_before_minimize(hwnd: isize, last_seen: Option<RECT>) -> Option<(RECT, RECT)> {
    use windows::Win32::{
        Graphics::Gdi::{
            GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
        },
        UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi},
    };
    let window = HWND(hwnd as *mut _);
    // The hook asks right before the minimize, with the window still in place.
    // "Restore to maximized" only counts once minimized: until then it may be
    // left from an earlier minimize, before the window was made smaller (#464).
    if let Some((rect, false)) = screen_rect(hwnd) {
        return Some((rect, rect));
    }
    let mut placement = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    // SAFETY: The structure has its size initialized and lives for the call.
    unsafe { GetWindowPlacement(window, &mut placement) }.ok()?;
    // SAFETY: Read-only query on a window handle.
    let maximized = unsafe { IsZoomed(window) }.as_bool();
    if !maximized && placement.flags.0 & WPF_RESTORETOMAXIMIZED.0 == 0 {
        let rect = last_seen.or_else(|| normal_rect(hwnd))?;
        return Some((rect, rect));
    }
    // SAFETY: Read-only monitor, DPI and style queries.
    unsafe {
        let monitor = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return None;
        }
        let work = info.rcWork;
        // Windows maximizes a resizable window with its borders past the
        // work area's edges, so that only the window itself shows.
        let resizable = GetWindowLongW(window, GWL_STYLE) as u32 & WS_THICKFRAME.0 != 0;
        let border = if resizable {
            let dpi = GetDpiForWindow(window);
            GetSystemMetricsForDpi(SM_CXSIZEFRAME, dpi)
                + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)
        } else {
            0
        };
        let whole = RECT {
            left: work.left - border,
            top: work.top - border,
            right: work.right + border,
            bottom: work.bottom + border,
        };
        Some((whole, work))
    }
}

#[must_use]
pub fn foreground_window() -> isize {
    unsafe { GetForegroundWindow().0 as isize }
}

/// Recovers from a maximized Edge or Brave window covering the selected app
/// after focus has already moved away from the browser.
pub fn recover_browser_z_order(windows: &[TrackedWindow], foreground: isize) {
    recover_browser_z_order_with(windows, foreground, foreground_window);
}

fn recover_browser_z_order_with(
    windows: &[TrackedWindow],
    foreground: isize,
    read_foreground: impl Fn() -> isize,
) {
    let Some(active) = windows.iter().find(|window| window.hwnd == foreground) else {
        return;
    };
    let topmost = |hwnd: isize| {
        // SAFETY: Read-only query. Closed windows fail the geometry check.
        unsafe { GetWindowLongW(HWND(hwnd as *mut _), GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0 }
    };
    let Some((active_rect, _)) = screen_rect(foreground).filter(|_| !topmost(foreground)) else {
        return;
    };
    for window in windows {
        let browser = window.hwnd;
        if window.app_id == active.app_id
            || is_cloaked(HWND(browser as *mut _))
            || !crate::browser_profiles::program(&window.app_id).is_some_and(|program| {
                program.ends_with("\\msedge.exe") || program.ends_with("\\brave.exe")
            })
            || !topmost(browser)
        {
            continue;
        }
        let hwnd = HWND(browser as *mut _);
        // SAFETY: These queries only inspect the tracked browser window.
        let unowned = unsafe { GetWindow(hwnd, GW_OWNER).is_err() };
        let Some((browser_rect, true)) = screen_rect(browser).filter(|_| unowned) else {
            continue;
        };
        if !covers(browser_rect, active_rect) {
            continue;
        }

        // Place it below the last covered peer too, so a split terminal
        // group does not end up with just the focused half visible.
        let after = windows
            .iter()
            .rev()
            .filter(|peer| peer.app_id == active.app_id && !topmost(peer.hwnd))
            .find(|peer| screen_rect(peer.hwnd).is_some_and(|(rect, _)| covers(browser_rect, rect)))
            .map_or(foreground, |peer| peer.hwnd);
        if read_foreground() != foreground {
            return;
        }
        if topmost(after) || !topmost(browser) {
            continue;
        }
        // A position after a normal window also clears the topmost flag.
        // SAFETY: Queues position changes without moving, sizing or activating either window.
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                Some(HWND(after as *mut _)),
                0,
                0,
                0,
                0,
                SWP_ASYNCWINDOWPOS | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOOWNERZORDER,
            );
        }
    }
}

/// `true` if `point` is on the minimize, maximize or close button of the
/// window under it. `screen` is the monitor the point is on.
pub fn caption_button_at(point: POINT, screen: RECT) -> bool {
    use windows::Win32::{
        Foundation::WPARAM,
        Graphics::Dwm::{DWMWA_CAPTION_BUTTON_BOUNDS, DwmGetWindowAttribute},
        UI::{
            HiDpi::GetDpiForWindow,
            WindowsAndMessaging::{
                GA_ROOT, GetAncestor, GetWindowRect, SMTO_ABORTIFHUNG, SendMessageTimeoutW,
                WM_NCHITTEST, WindowFromPoint,
            },
        },
    };
    const HTMINBUTTON: usize = 8;
    const HTMAXBUTTON: usize = 9;
    const HTCLOSE: usize = 20;
    const HTHELP: usize = 21;
    /// Windows' caption buttons are 46 logical pixels wide, three of them.
    const BUTTONS_WIDTH: i32 = 3 * 46;
    // SAFETY: Read-only queries; the message has a short timeout and is
    // abandoned if the window does not answer.
    unsafe {
        let window = GetAncestor(WindowFromPoint(point), GA_ROOT);
        let mut frame = RECT::default();
        if window.is_invalid() || is_desktop(window) || GetWindowRect(window, &mut frame).is_err() {
            return false;
        }
        // A maximized window's frame overflows the screen by its border, so
        // its buttons reach the screen edge: the corner pixel is "close".
        let visible_right = frame.right.min(screen.right);
        let (x, y) = (point.x - frame.left, point.y - frame.top);

        // The buttons DWM draws for standard title bars.
        let mut buttons = RECT::default();
        if DwmGetWindowAttribute(
            window,
            DWMWA_CAPTION_BUTTON_BOUNDS,
            (&raw mut buttons).cast(),
            size_of::<RECT>() as u32,
        )
        .is_ok()
            && buttons.right > buttons.left
        {
            let right = buttons.right.min(visible_right - frame.left);
            if x >= buttons.left && x <= right && y < buttons.bottom.max(1) {
                return true;
            }
        }
        // Apps that draw their own title bar (browsers, Office) answer with
        // the same hit-test codes, which Windows needs for Snap layouts.
        let position = ((point.y as u32 & 0xFFFF) << 16 | (point.x as u32 & 0xFFFF)) as isize;
        let mut hit = 0usize;
        let answered = SendMessageTimeoutW(
            window,
            WM_NCHITTEST,
            WPARAM(0),
            LPARAM(position),
            SMTO_ABORTIFHUNG,
            50,
            Some(&mut hit),
        );
        if answered.0 != 0 && matches!(hit, HTMINBUTTON | HTMAXBUTTON | HTCLOSE | HTHELP) {
            return true;
        }
        // Some draw them in web content and answer "client area" (Electron
        // apps). Every Windows app keeps them in the top-right corner, so a
        // window touching the top edge keeps that corner free of the bar.
        let width = BUTTONS_WIDTH * GetDpiForWindow(window).max(96) as i32 / 96;
        frame.top >= screen.top - 16 && point.x >= visible_right - width
    }
}

/// The Alt+Tab switcher (and, on Windows 11, Task View and Snap Assist,
/// which share its window class). It covers the screen but is not a
/// full-screen app.
pub fn is_task_switcher(hwnd: HWND) -> bool {
    matches!(
        class_name(hwnd).as_str(),
        "XamlExplorerHostIslandWindow" | "MultitaskingViewFrame"
    )
}

/// A window that is briefly in front while Windows switches between two
/// others (Alt+Tab passes through it), never the user's choice.
pub fn is_switch_transient(hwnd: HWND) -> bool {
    is_task_switcher(hwnd) || class_name(hwnd) == "ForegroundStaging"
}

/// The task switcher in front: `Some(true)` once on screen, `Some(false)`
/// while it is still appearing (it comes to the front some 50 ms before it
/// shows) or after it closed, `None` when another window is in front.
pub fn task_switcher_state() -> Option<bool> {
    // SAFETY: Read-only queries on the foreground window.
    unsafe {
        let front = GetForegroundWindow();
        is_task_switcher(front).then(|| IsWindowVisible(front).as_bool())
    }
}

/// Hidden by the system although "visible": on another virtual desktop, or
/// a suspended Store app.
#[must_use]
pub fn is_cloaked(hwnd: HWND) -> bool {
    cloak_state(hwnd) != 0
}

fn cloak_state(hwnd: HWND) -> u32 {
    let mut cloaked = 0u32;
    // SAFETY: `cloaked` is a valid 4-byte output.
    unsafe {
        let _ = DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&raw mut cloaked).cast(),
            size_of::<u32>() as u32,
        );
    }
    cloaked
}

fn workspace_cloak_allowed(cloaked: u32, show_other_workspaces: bool) -> bool {
    // Do not expose suspended Store apps or owner-cloaked helper windows,
    // including mixed flags. Windows desktops and tiling WMs share SHELL.
    cloaked == 0 || (show_other_workspaces && cloaked == DWM_CLOAKED_SHELL)
}

/// Whether `hwnd` is a top-level `ApplicationFrameWindow` currently hosting a
/// live UWP `CoreWindow` child. When Windows closes, suspends, or prelaunches
/// a UWP/Store app (Settings, Calculator, Store, Photos, etc.), it detaches or
/// hides the `CoreWindow` while leaving both the empty frame and the detached
/// `CoreWindow` cloaked with `DWM_CLOAKED_SHELL`.
fn has_hosted_core_window(hwnd: HWND) -> bool {
    // SAFETY: Read-only child lookup and visibility query; destroyed handles fail harmlessly.
    unsafe {
        FindWindowExW(Some(hwnd), None, w!("Windows.UI.Core.CoreWindow"), None)
            .is_ok_and(|child| !child.is_invalid() && IsWindowVisible(child).as_bool())
    }
}

/// Whether `hwnd` is the frame of a Store app, on screen or not yet.
#[must_use]
pub fn is_app_frame(hwnd: isize) -> bool {
    class_name(HWND(hwnd as *mut _)) == FRAME_HOST_CLASS
}

fn is_shell_ghost_window(class: &str, cloaked: u32, has_core_child: bool) -> bool {
    // On desktop Windows, live UWP apps are always hosted inside an
    // ApplicationFrameWindow. A top-level CoreWindow is either a Windows shell
    // overlay host (Start, Search, TextInputHost, LockApp, Widgets, issue #125)
    // or a detached/closed UWP app surface.
    if class == CORE_WINDOW_CLASS {
        return true;
    }
    // A cloaked ApplicationFrameWindow without a visible hosted CoreWindow is a
    // closed, suspended, or prelaunched UWP app rather than a live window on
    // another virtual desktop or tiling-WM workspace.
    class == FRAME_HOST_CLASS && cloaked != 0 && !has_core_child
}

/// The desktop itself, with its icons on the wallpaper. Unlike
/// [`is_desktop`], not the hidden taskbar, which takes the focus while its
/// notification area flyout is open.
pub fn is_wallpaper(hwnd: HWND) -> bool {
    matches!(class_name(hwnd).as_str(), "Progman" | "WorkerW")
}

/// The desktop and the (hidden) taskbar: shell windows, not apps.
pub fn is_desktop(hwnd: HWND) -> bool {
    matches!(
        class_name(hwnd).as_str(),
        "Progman" | "WorkerW" | "Shell_TrayWnd"
    )
}

fn covers(window: RECT, screen: RECT) -> bool {
    window.left <= screen.left
        && window.top <= screen.top
        && window.right >= screen.right
        && window.bottom >= screen.bottom
}

fn is_app_window(hwnd: HWND, show_other_workspaces: bool) -> bool {
    // SAFETY: Read-only queries; calls on a destroyed `hwnd` have no effect.
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || !has_title(hwnd) {
            return false;
        }
        let style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        let has =
            |flag: windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE| style & flag.0 != 0;
        if has(WS_EX_TOOLWINDOW) {
            return false;
        }
        let owned = GetWindow(hwnd, GW_OWNER).is_ok_and(|owner| !owner.is_invalid());
        if (owned || has(WS_EX_NOACTIVATE)) && !has(WS_EX_APPWINDOW) {
            return false;
        }
        let cloaked = cloak_state(hwnd);
        if !workspace_cloak_allowed(cloaked, show_other_workspaces) {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == GetCurrentProcessId() {
            return false;
        }
        let class = class_name(hwnd);
        let has_core_child =
            class == FRAME_HOST_CLASS && cloaked != 0 && has_hosted_core_window(hwnd);
        !is_shell_ghost_window(&class, cloaked, has_core_child)
    }
}

enum ResolvedApp {
    Id(String),
    Helper,
    Pending,
}

fn own_executable() -> Option<&'static str> {
    static OWN: OnceLock<Option<String>> = OnceLock::new();
    // SAFETY: `GetCurrentProcessId` has no preconditions.
    OWN.get_or_init(|| process_image(unsafe { GetCurrentProcessId() }))
        .as_deref()
}

fn is_own_executable(image: &str, own: Option<&str>) -> bool {
    own.is_some_and(|own| image.eq_ignore_ascii_case(own))
}

/// Windows' own host of the Open and Save dialogs of other apps: never an app
/// (issue #360).
#[must_use]
pub fn is_file_picker(image: &str) -> bool {
    image
        .to_ascii_lowercase()
        .ends_with(r":\windows\system32\pickerhost.exe")
}

fn is_system_ui_host(id: &str) -> bool {
    static WINDOWS: OnceLock<Option<String>> = OnceLock::new();
    WINDOWS
        .get_or_init(|| {
            std::env::var("SystemRoot")
                .ok()
                .map(|path| path.to_ascii_lowercase())
        })
        .as_deref()
        .is_some_and(|root| system_ui_host_under(id, root))
}

fn system_ui_host_under(id: &str, windows: &str) -> bool {
    let id = id.to_ascii_lowercase();
    let Some(relative) = id
        .strip_prefix(windows)
        .and_then(|path| path.strip_prefix('\\'))
    else {
        return false;
    };
    if let Some(name) = relative
        .strip_prefix("system32\\")
        .or_else(|| relative.strip_prefix("syswow64\\"))
    {
        return matches!(
            name,
            "pickerhost.exe" | "filepickeruihost.exe" | "openwith.exe" | "credentialuibroker.exe"
        );
    }
    relative
        .strip_prefix("systemapps\\")
        .and_then(|path| path.split_once('\\'))
        .is_some_and(|(_, name)| {
            matches!(
                name,
                "searchhost.exe"
                    | "searchapp.exe"
                    | "startmenuexperiencehost.exe"
                    | "shellexperiencehost.exe"
                    | "textinputhost.exe"
            )
        })
}

fn resolve_app_id(hwnd: HWND) -> ResolvedApp {
    if class_name(hwnd) == FRAME_HOST_CLASS {
        return match window_aumid(hwnd) {
            Some(aumid) => ResolvedApp::Id(format!("{APPS_FOLDER}{aumid}")),
            None => ResolvedApp::Pending,
        };
    }

    // SAFETY: The process handle is closed before leaving the block, and the
    // buffers have the declared lengths.
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return ResolvedApp::Pending;
        };

        let mut buffer = [0u16; 1024];
        let mut len = buffer.len() as u32;
        let image = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut len,
        )
        .ok()
        .map(|()| String::from_utf16_lossy(&buffer[..len as usize]));

        // Disposable helper instances of the dock itself (e.g. `--shell-worker`
        // running native Recycle Bin / file operation dialogs, issue #170) must
        // not spawn a "Muelle" app icon in the Dock.
        if image.as_deref().is_some_and(|path| {
            is_own_executable(path, own_executable())
                || is_file_picker(path)
                || is_system_ui_host(path)
        }) {
            let _ = CloseHandle(process);
            return ResolvedApp::Helper;
        }

        let resolved = if let Some(id) = packaged_app_id(process) {
            ResolvedApp::Id(packaged_window_identity(id, window_aumid(hwnd), |aumid| {
                crate::pins::is_separate_packaged_app(aumid, image.as_deref())
            }))
        } else if let Some(image) = image {
            // A Control Panel item rundll32.exe runs is its own app.
            ResolvedApp::Id(
                crate::control_panel::window_identity(process, &image)
                    .or_else(|| desktop_window_identity(hwnd, &image))
                    .unwrap_or_else(|| program_id(&image)),
            )
        } else {
            ResolvedApp::Pending
        };
        let _ = CloseHandle(process);
        resolved
    }
}

fn packaged_window_identity(
    package_id: String,
    window_aumid: Option<String>,
    is_separate: impl FnOnce(&str) -> bool,
) -> String {
    let package_aumid = package_id.strip_prefix(APPS_FOLDER).unwrap_or(&package_id);
    match window_aumid {
        Some(aumid)
            if !aumid.is_empty()
                && !aumid.eq_ignore_ascii_case(package_aumid)
                && is_separate(&aumid) =>
        {
            format!("{APPS_FOLDER}{aumid}")
        }
        _ => package_id,
    }
}

fn desktop_window_identity(hwnd: HWND, program: &str) -> Option<String> {
    if let Some(id) = crate::browser_profiles::window_id(hwnd, program) {
        return Some(id);
    }
    // Steam's main window is hosted by its bundled Chromium helper.
    if let Some(steam) = steam_launcher_path(std::path::Path::new(program))
        && steam.is_file()
    {
        return steam.to_str().map(normalize_id);
    }
    declared_window_identity(hwnd, program).or_else(|| squirrel_window_identity(program))
}

fn steam_launcher_path(program: &std::path::Path) -> Option<std::path::PathBuf> {
    if !program
        .file_name()?
        .to_str()?
        .eq_ignore_ascii_case("steamwebhelper.exe")
    {
        return None;
    }
    let architecture = program.parent()?;
    let cef = architecture.parent()?;
    let bin = cef.parent()?;
    let arch = architecture.file_name()?.to_str()?;
    if !["cef.win64", "cef.win32"]
        .iter()
        .any(|name| arch.eq_ignore_ascii_case(name))
        || !cef.file_name()?.to_str()?.eq_ignore_ascii_case("cef")
        || !bin.file_name()?.to_str()?.eq_ignore_ascii_case("bin")
    {
        return None;
    }
    Some(bin.parent()?.join("steam.exe"))
}

fn squirrel_registration(program: &std::path::Path) -> Option<(String, std::path::PathBuf)> {
    let executable = program.file_name()?.to_str()?;
    if !is_program(executable) {
        return None;
    }
    let version = program.parent()?;
    let version_name = version.file_name()?.to_str()?;
    let version_tail = version_name.get(4..)?;
    if !version_name.get(..4)?.eq_ignore_ascii_case("app-")
        || !version_tail.as_bytes().first()?.is_ascii_digit()
    {
        return None;
    }
    let name = program.file_stem()?.to_str()?;
    Some((
        format!("com.squirrel.{name}.{name}"),
        version.parent()?.join(executable),
    ))
}

fn squirrel_window_identity(program: &str) -> Option<String> {
    let (requested, launcher) = squirrel_registration(std::path::Path::new(program))?;
    let (registered, target) = crate::pins::registered_app(&requested)?;
    (normalize_id(launcher.to_str()?) == normalize_id(&target))
        .then(|| format!("{APPS_FOLDER}{registered}"))
}

fn focused_browser_identity(hwnd: HWND, program: &str) -> Option<String> {
    // Firefox private windows use their AUMID, not Chromium's app switches.
    if crate::browser_profiles::is_gecko(program) {
        return desktop_window_identity(hwnd, program);
    }
    crate::browser_profiles::window_id(hwnd, program).or_else(|| {
        crate::browser_profiles::window_web_app(hwnd)
            .then(|| declared_window_identity(hwnd, program))
            .flatten()
    })
}

fn declared_window_identity(hwnd: HWND, program: &str) -> Option<String> {
    // Hosts such as soffice.bin always use the window's app identity. EXE
    // hosts do so only for an app Windows registers separately from the host.
    window_aumid(hwnd)
        .filter(|aumid| !is_program(program) || crate::pins::is_separate_app(aumid, program))
        .map(|aumid| format!("{APPS_FOLDER}{aumid}"))
}

/// `true` for the path of a Windows shortcut (`.lnk`).
#[must_use]
pub fn is_shortcut(id: &str) -> bool {
    id.len() > 4
        && id
            .get(id.len() - 4..)
            .is_some_and(|extension| extension.eq_ignore_ascii_case(".lnk"))
}

/// `true` for the path of a program (`.exe`).
#[must_use]
pub fn is_program(path: &str) -> bool {
    path.len() > 4
        && path
            .get(path.len() - 4..)
            .is_some_and(|extension| extension.eq_ignore_ascii_case(".exe"))
}

/// The class and program of the window in front, to tell in the log what
/// was there.
pub fn foreground_class() -> String {
    // SAFETY: Reads the foreground window handle and its process id.
    let (hwnd, pid) = unsafe {
        let hwnd = GetForegroundWindow();
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        (hwnd, pid)
    };
    let program = process_image(pid)
        .and_then(|image| image.rsplit(['\\', '/']).next().map(str::to_owned))
        .unwrap_or_default();
    format!("{} {program}", class_name(hwnd)).trim().to_owned()
}

pub(crate) fn class_name(hwnd: HWND) -> String {
    let mut buffer = [0u16; 128];
    // SAFETY: The buffer remains alive during the call, which returns the number of characters written.
    let len = unsafe { GetClassNameW(hwnd, &mut buffer) };
    String::from_utf16_lossy(&buffer[..len.max(0) as usize])
}

fn window_aumid(hwnd: HWND) -> Option<String> {
    // SAFETY: COM calls use pointers that remain valid for the duration of each call.
    let value = unsafe {
        let store: IPropertyStore = SHGetPropertyStoreForWindow(hwnd).ok()?;
        store.GetValue(&PKEY_AppUserModel_ID).ok()?
    };
    let aumid = value.to_string();
    (!aumid.is_empty()).then_some(aumid)
}

/// Requests a single window to close gracefully by posting `WM_SYSCOMMAND`
/// with `SC_CLOSE`, matching the Windows taskbar thumbnail close button and
/// `Alt+F4`. Returns `true` if the message was successfully posted.
///
/// Using `WM_SYSCOMMAND(SC_CLOSE)` instead of raw `WM_CLOSE` ensures
/// single-process SDI apps like Microsoft Excel (`XLMAIN`) close only the
/// targeted workbook window rather than shutting down every open window.
/// Never terminates the process; the application can prompt the user to save changes.
pub fn request_close_window(hwnd: isize) -> bool {
    let hwnd = HWND(hwnd as *mut _);
    // SAFETY: Read-only window validation and posting WM_SYSCOMMAND(SC_CLOSE).
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() {
            return false;
        }
        PostMessageW(
            Some(hwnd),
            WM_SYSCOMMAND,
            WPARAM(SC_CLOSE as usize),
            LPARAM(0),
        )
        .is_ok()
    }
}

#[cfg(test)]
#[path = "tracker/browser_identity_tests.rs"]
mod browser_identity_tests;

#[cfg(test)]
mod tests;
