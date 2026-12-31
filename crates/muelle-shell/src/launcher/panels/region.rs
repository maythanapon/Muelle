//! What Windows leaves behind when Muelle takes one of its panels to a display
//! of another scale (#308): the region it cuts the panel with, still that of
//! the old size, and the notification center where Muelle put it.
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::{HWND, RECT},
    Graphics::Gdi::{CreateRectRgn, DeleteObject, GetWindowRgnBox, HGDIOBJ, SetWindowRgn},
    UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetWindowLongW, IsWindow, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOZORDER,
        SetWindowPos, WS_EX_LAYOUTRTL,
    },
};

/// The part of a panel `size` large that shows, in the window's coordinates.
/// Quick Settings is a window about as tall as the display, with its content
/// at the foot and the rest cut off. All of it, if it is not cut, or while it
/// is hidden: its region is then an empty one off the window.
pub(super) fn shown(window: HWND, size: (i32, i32)) -> RECT {
    let whole = RECT {
        left: 0,
        top: 0,
        right: size.0,
        bottom: size.1,
    };
    bounds(window)
        .filter(|cut| is_part(*cut, size))
        .unwrap_or(whole)
}

/// The bounds of a window's region, or `None` without one. While Windows
/// draws the panel, reading them fails now and then for up to 50 µs: one such
/// miss would take a cut panel for a whole one.
fn bounds(window: HWND) -> Option<RECT> {
    let started = Instant::now();
    loop {
        let mut cut = RECT::default();
        // SAFETY: Reads the region's bounds into a local; 0 without a region.
        if unsafe { GetWindowRgnBox(window, &mut cut) }.0 != 0 {
            return Some(cut);
        }
        if started.elapsed() > Duration::from_micros(300) {
            return None;
        }
        std::hint::spin_loop();
    }
}

fn is_part(cut: RECT, size: (i32, i32)) -> bool {
    cut.right > cut.left && cut.bottom > cut.top && (0..size.1).contains(&cut.top)
}

/// How much of a panel that will be `size` large stays empty above its
/// content, of which `shown` shows now. With a `ratio`, that is still the
/// region of Windows, for another scale (see `fit`).
pub(super) fn empty_above(shown: RECT, size: (i32, i32), ratio: Option<f32>) -> i32 {
    match ratio {
        Some(_) if shown.top == 0 => 0,
        Some(ratio) => scaled(shown, size, ratio).top,
        None => shown.top,
    }
}

/// Enlarges the region Windows gave a panel, now `size` large, to its content
/// there, `ratio` times as large: Windows works it out at the scale it opened
/// the panel at, each time its content changes. The content stands on the
/// window's foot, and the empty part above it stays cut off, for clicks to go
/// through. Returns the region set; `last` was the one before.
pub(super) fn fit(window: HWND, size: (i32, i32), ratio: f32, last: Option<RECT>) -> Option<RECT> {
    let cut = bounds(window).filter(|cut| last != Some(*cut))?;
    let cut = scaled(cut, size, ratio);
    let id = window.0 as isize;
    // Setting it waits for the panel, up to 120 ms as it opens: not here, on
    // the Dock's own thread.
    let started = std::thread::Builder::new()
        .name("muelle-panel-region".into())
        .spawn(move || {
            // SAFETY: Fails without effect if the window is gone. Windows owns
            // the region once it is set; until then it is ours.
            unsafe {
                let region = CreateRectRgn(cut.left, cut.top, cut.right, cut.bottom);
                if SetWindowRgn(HWND(id as *mut _), Some(region), true) == 0 {
                    let _ = DeleteObject(HGDIOBJ::from(region));
                }
            }
        });
    started.is_ok().then_some(cut)
}

fn scaled(cut: RECT, size: (i32, i32), ratio: f32) -> RECT {
    // Never less than Windows shows: too much only leaves empty space.
    let height = ((cut.bottom - cut.top) as f32 * ratio.max(1.0)).ceil() as i32;
    RECT {
        left: 0,
        top: (size.1 - height).max(0),
        right: size.0,
        bottom: size.1,
    }
}

/// The notification center and its place before Muelle moved it. Windows does
/// not put it back by itself: it would open there from then on, also with
/// Win+N, at a size made for that display.
static HOME: Mutex<Option<(isize, RECT)>> = Mutex::new(None);

fn window_is_rtl(window: HWND) -> bool {
    // SAFETY: Read-only style query on a window handle.
    let style = unsafe { GetWindowLongW(window, GWL_EXSTYLE) } as u32;
    style & WS_EX_LAYOUTRTL.0 != 0
}

/// Validates a captured Notification Center rect against the primary display's
/// expected edge (right half in LTR, left half in RTL). If Windows reported a
/// transient `(0, 0)` initialization rect or a stale secondary-display rect,
/// falls back to the canonical primary edge so `restore()` never strands the
/// Notification Center on the wrong side of the screen (#422).
pub(super) fn sanitize_home(rect: RECT, primary: RECT, primary_work: RECT, rtl: bool) -> RECT {
    let width = (rect.right - rect.left).max(0);
    let height = (rect.bottom - rect.top).max(0);
    let mid_x = primary.left + (primary.right - primary.left) / 2;
    let center_x = rect.left + width / 2;
    let center_y = rect.top + height / 2;
    const SLOP: i32 = 64;
    let on_primary_y = center_y >= primary.top && center_y < primary.bottom;
    let on_expected_side = if rtl {
        center_x <= mid_x && rect.left >= primary.left - SLOP
    } else {
        center_x >= mid_x && rect.right <= primary.right + SLOP
    };
    if width > 0 && height > 0 && on_primary_y && on_expected_side {
        return rect;
    }
    let left = if rtl {
        primary_work.left
    } else {
        primary_work
            .right
            .saturating_sub(width)
            .max(primary_work.left)
    };
    let max_top = primary.bottom.saturating_sub(height).max(primary.top);
    let top = primary_work
        .bottom
        .saturating_sub(height)
        .clamp(primary.top, max_top);
    RECT {
        left,
        top,
        right: left + width,
        bottom: top + height,
    }
}

pub(super) fn leaving_home(window: HWND, rect: RECT) {
    let id = window.0 as isize;
    let safe_rect = crate::system::primary_monitor().map_or(rect, |primary| {
        let work = RECT {
            left: primary.work_left,
            top: primary.work_top,
            right: primary.work_right,
            bottom: primary.work_bottom,
        };
        sanitize_home(rect, primary.screen, work, window_is_rtl(window))
    });
    if let Ok(mut home) = HOME.lock()
        && home.is_none_or(|(known, _)| known != id)
    {
        *home = Some((id, safe_rect));
    }
}

/// `window` was hidden: it goes home if Muelle had moved it.
pub(super) fn hidden(window: HWND) {
    if HOME
        .try_lock()
        .is_ok_and(|home| home.is_some_and(|(id, _)| id == window.0 as isize))
    {
        restore();
    }
}

pub(super) fn restore() {
    let Some((id, recorded)) = HOME.lock().ok().and_then(|mut home| home.take()) else {
        return;
    };
    let window = HWND(id as *mut _);
    let _dpi = super::PhysicalCoordinates::new();
    // SAFETY: Moves another process's window without waiting for it.
    let moved = unsafe {
        if !IsWindow(Some(window)).as_bool() {
            return;
        }
        let home = crate::system::primary_monitor().map_or(recorded, |primary| {
            let work = RECT {
                left: primary.work_left,
                top: primary.work_top,
                right: primary.work_right,
                bottom: primary.work_bottom,
            };
            sanitize_home(recorded, primary.screen, work, window_is_rtl(window))
        });
        SetWindowPos(
            window,
            None,
            home.left,
            home.top,
            home.right - home.left,
            home.bottom - home.top,
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
        )
    };
    if let Err(error) = moved {
        crate::log::line(&format!("panel de Windows: no se pudo devolver: {error}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hidden_or_uncut_panel_has_nothing_empty_above() {
        let rect = |left, top, right, bottom| RECT {
            left,
            top,
            right,
            bottom,
        };
        // Quick Settings at 200%, open and then closed.
        assert!(is_part(rect(0, 890, 768, 1704), (768, 1704)));
        assert!(!is_part(rect(-2100, -56, -2100, -56), (768, 1704)));
        assert_eq!(empty_above(rect(0, 890, 768, 1704), (768, 1704), None), 890);
        assert_eq!(empty_above(rect(0, 0, 768, 1704), (768, 1704), None), 0);
        // On its way from a 100% display to a 150% one.
        let cut = rect(0, 632, 384, 1032);
        assert_eq!(empty_above(cut, (576, 1500), Some(1.5)), 900);
        assert_eq!(
            empty_above(rect(0, 0, 384, 1032), (576, 1500), Some(1.5)),
            0
        );
    }

    #[test]
    fn the_region_grows_with_the_content() {
        let rect = |left, top, right, bottom| RECT {
            left,
            top,
            right,
            bottom,
        };
        // Quick Settings, 384x1032 at 100% with its content 400 px high, on a
        // 150% display that leaves room for 1500 px.
        let grown = rect(0, 900, 576, 1500);
        assert_eq!(scaled(rect(0, 632, 384, 1032), (576, 1500), 1.5), grown);
        // Later Windows knows the new width, but still not the new height.
        assert_eq!(scaled(rect(0, 1100, 576, 1500), (576, 1500), 1.5), grown);
        // The notification center fills its window.
        assert_eq!(
            scaled(rect(0, 7, 360, 1032), (540, 1500), 1.5),
            rect(0, 0, 540, 1500)
        );
        // On a display of a lower scale nothing of it is lost.
        assert_eq!(
            scaled(rect(0, 511, 480, 1020), (384, 816), 0.8),
            rect(0, 307, 384, 816)
        );
    }

    #[test]
    fn transient_left_edge_notification_rect_is_never_saved_as_ltr_home() {
        let rect = |left, top, right, bottom| RECT {
            left,
            top,
            right,
            bottom,
        };
        let primary = rect(0, 0, 1920, 1080);
        let work = rect(0, 30, 1920, 1032);
        // Valid LTR home on the right edge stays untouched.
        let right_home = rect(1548, 0, 1908, 1032);
        assert_eq!(sanitize_home(right_home, primary, work, false), right_home);
        // Transient (0, 0) initial ShellExperienceHost rect must NOT become LTR home (#422).
        let bogus_left = rect(0, 0, 360, 1032);
        let sanitized = sanitize_home(bogus_left, primary, work, false);
        assert_eq!(sanitized, rect(1560, 0, 1920, 1032));
        // Secondary monitor rect (left of primary) also falls back to primary right edge.
        let secondary_left = rect(-400, 30, -40, 1062);
        assert_eq!(
            sanitize_home(secondary_left, primary, work, false),
            rect(1560, 0, 1920, 1032)
        );
        // RTL Windows keeps its Notification Center on the left edge.
        let rtl_home = rect(12, 0, 372, 1032);
        assert_eq!(sanitize_home(rtl_home, primary, work, true), rtl_home);
        assert_eq!(
            sanitize_home(right_home, primary, work, true),
            rect(0, 0, 360, 1032)
        );
    }
}
