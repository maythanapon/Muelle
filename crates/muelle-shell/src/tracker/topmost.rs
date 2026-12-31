//! Windows left "always on top" by Windows itself (issue #374).

use windows::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetWindowLongW, HWND_NOTOPMOST, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE,
        SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SetWindowPos, WS_EX_TOPMOST,
    },
};

/// Whether `hwnd` stays above ordinary windows ("always on top").
#[must_use]
pub fn is_topmost(hwnd: isize) -> bool {
    // SAFETY: Read-only query; zero for a window that is gone.
    unsafe { GetWindowLongW(HWND(hwnd as *mut _), GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0 }
}

/// Makes `windows` (front to back) ordinary again if they are topmost, without
/// activating or moving them. They go right behind `foreground`, so none of
/// them covers what the user is looking at, or above the ordinary windows when
/// `foreground` is itself one of them or not an app.
pub fn clear_topmost(windows: &[isize], foreground: Option<isize>) {
    let front = foreground.filter(|front| !windows.contains(front) && !is_topmost(*front));
    // A position after an ordinary window clears the flag, too.
    let after = front.map_or(HWND_NOTOPMOST, |front| HWND(front as *mut _));
    // Back to front: each one lands ahead of the one before.
    for &hwnd in windows.iter().rev().filter(|&&hwnd| is_topmost(hwnd)) {
        // SAFETY: Queues a change of stacking only; fails if the window is gone.
        unsafe {
            let _ = SetWindowPos(
                HWND(hwnd as *mut _),
                Some(after),
                0,
                0,
                0,
                0,
                SWP_ASYNCWINDOWPOS | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOOWNERZORDER,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use windows::{
        Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, GW_HWNDNEXT, GetWindow, SW_SHOWNOACTIVATE, ShowWindow,
            WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
        },
        core::w,
    };

    use super::*;

    struct Window(HWND);
    impl Window {
        /// Off screen: nothing is seen while the test runs.
        fn new(after: Option<&Self>, topmost: bool) -> windows::core::Result<Self> {
            let style = WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
            let style = if topmost {
                style | WS_EX_TOPMOST
            } else {
                style
            };
            // SAFETY: The test owns this window until it is dropped.
            unsafe {
                let window = Self(CreateWindowExW(
                    style,
                    w!("STATIC"),
                    w!("Muelle topmost test"),
                    WS_POPUP,
                    -30000,
                    -30000,
                    120,
                    80,
                    None,
                    None,
                    None,
                    None,
                )?);
                let _ = ShowWindow(window.0, SW_SHOWNOACTIVATE);
                if let Some(after) = after {
                    let flags = SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE;
                    SetWindowPos(window.0, Some(after.0), 0, 0, 0, 0, flags)?;
                }
                Ok(window)
            }
        }
        fn id(&self) -> isize {
            self.0.0 as isize
        }
    }
    impl Drop for Window {
        fn drop(&mut self) {
            // SAFETY: Made by this test, on this thread.
            unsafe {
                let _ = DestroyWindow(self.0);
            }
        }
    }

    #[test]
    #[ignore = "requires an interactive Windows desktop; only its own off-screen windows"]
    fn native_windows_left_on_top_become_ordinary_in_order() -> windows::core::Result<()> {
        let active = Window::new(None, false)?;
        let bar = Window::new(None, true)?;
        // What Show Desktop does: an ordinary window put back right behind a
        // topmost one becomes topmost.
        let front = Window::new(Some(&bar), false)?;
        let back = Window::new(Some(&front), false)?;
        assert!(is_topmost(front.id()) && is_topmost(back.id()));

        clear_topmost(&[front.id(), back.id()], Some(active.id()));
        assert!(is_topmost(bar.id()));
        assert!(![&active, &front, &back].iter().any(|w| is_topmost(w.id())));
        // SAFETY: Read-only queries of the test's own windows.
        unsafe {
            assert_eq!(GetWindow(active.0, GW_HWNDNEXT)?, front.0);
            assert_eq!(GetWindow(front.0, GW_HWNDNEXT)?, back.0);
        }

        // The active window is itself the one left on top.
        let stuck = Window::new(Some(&bar), false)?;
        assert!(is_topmost(stuck.id()));
        clear_topmost(&[stuck.id()], Some(stuck.id()));
        assert!(!is_topmost(stuck.id()));
        Ok(())
    }
}
