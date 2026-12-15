//! Registering the dock as an *AppBar* reserves a strip along a screen edge
//! (bottom, left or right for the dock, top for the menu bar) so maximized
//! windows end beside it, and notifies when an app enters or exits
//! full-screen mode.

use std::mem::size_of;

use windows::Win32::{
    Foundation::{HWND, RECT},
    UI::Shell::{
        ABE_BOTTOM, ABE_LEFT, ABE_RIGHT, ABE_TOP, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS,
        APPBARDATA, SHAppBarMessage,
    },
};

pub const ABN_FULLSCREENAPP: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Top,
    Bottom,
    Left,
    Right,
}

/// The strip `thickness` pixels deep along `edge` of `screen`.
fn strip(edge: Edge, screen: RECT, thickness: i32) -> RECT {
    match edge {
        Edge::Top => RECT {
            bottom: screen.top + thickness,
            ..screen
        },
        Edge::Bottom => RECT {
            top: screen.bottom - thickness,
            ..screen
        },
        Edge::Left => RECT {
            right: screen.left + thickness,
            ..screen
        },
        Edge::Right => RECT {
            left: screen.right - thickness,
            ..screen
        },
    }
}

/// `rect` given back its depth from the edge: another bar on the same edge
/// (the Windows taskbar before it hides) pushes it inward.
fn keep_thickness(edge: Edge, mut rect: RECT, thickness: i32) -> RECT {
    match edge {
        Edge::Top => rect.bottom = rect.top + thickness,
        Edge::Bottom => rect.top = rect.bottom - thickness,
        Edge::Left => rect.right = rect.left + thickness,
        Edge::Right => rect.left = rect.right - thickness,
    }
    rect
}

/// The system granted the strip: right edge, right depth. Along the edge it
/// may be shorter (a side bar ends at the menu bar on top), which is fine;
/// demanding the full length would retry, and notify, forever.
fn granted(edge: Edge, got: RECT, wanted: RECT) -> bool {
    match edge {
        Edge::Top | Edge::Bottom => got.top == wanted.top && got.bottom == wanted.bottom,
        Edge::Left | Edge::Right => got.left == wanted.left && got.right == wanted.right,
    }
}

/// Startup batching of reservations. Each reservation changes the work area,
/// and every maximized window resizes to fit it, so reservations made as the
/// components start one after another resize the windows once per component.
/// While the gate is closed, background AppBars hold their reservations back;
/// opening it (or `GATE_MAX_WAIT` after the first AppBar) releases them
/// together. Later reservations pass straight through.
static GATE_OPEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static GATE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
static GATE_SIGNAL: std::sync::Condvar = std::sync::Condvar::new();
static GATE_STARTED: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
const GATE_MAX_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// Lets every held-back reservation through.
pub fn open_reservation_gate() {
    GATE_OPEN.store(true, std::sync::atomic::Ordering::Release);
    let _guard = GATE_LOCK.lock();
    GATE_SIGNAL.notify_all();
}

/// Blocks the calling background thread until the gate opens or times out.
/// Also used for the taskbar's auto-hide switch, which changes the work area
/// of every display just like a reservation.
pub fn wait_reservation_gate() {
    let deadline = *GATE_STARTED.get_or_init(std::time::Instant::now) + GATE_MAX_WAIT;
    let Ok(mut guard) = GATE_LOCK.lock() else {
        return;
    };
    while !GATE_OPEN.load(std::sync::atomic::Ordering::Acquire) {
        let now = std::time::Instant::now();
        if now >= deadline {
            break;
        }
        match GATE_SIGNAL.wait_timeout(guard, deadline - now) {
            Ok((next, _)) => guard = next,
            Err(_) => return,
        }
    }
}

/// Work for the background thread of an AppBar made with [`AppBar::register_background`].
enum Job {
    Reserve {
        edge: Edge,
        wanted: RECT,
        thickness: i32,
    },
    Remove,
}

/// Background mode: `SHAppBarMessage` is a synchronous call into Explorer,
/// which also broadcasts the work-area change to every window, and on a
/// secondary display it has been measured blocking the UI thread for 1-2 s per
/// call. This thread makes the calls in order, off the UI thread.
struct Worker {
    jobs: std::sync::mpsc::Sender<Job>,
    /// Set by the thread when the system did not grant a reservation, so the
    /// next `reserve` retries it.
    failed: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

fn send_new(hwnd: HWND, callback: u32) -> bool {
    let mut data = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: hwnd,
        uCallbackMessage: callback,
        ..Default::default()
    };
    // SAFETY: `data` is a valid APPBARDATA with its size initialized.
    let ok = unsafe { SHAppBarMessage(ABM_NEW, &mut data) != 0 };
    crate::log::line(&format!("[appbar] NEW hwnd={:?} ok={ok}", hwnd.0));
    ok
}

/// Reserves `wanted` and reports whether the system granted it.
fn send_reserve(hwnd: HWND, edge: Edge, wanted: RECT, thickness: i32) -> bool {
    let mut data = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: hwnd,
        uEdge: match edge {
            Edge::Top => ABE_TOP,
            Edge::Bottom => ABE_BOTTOM,
            Edge::Left => ABE_LEFT,
            Edge::Right => ABE_RIGHT,
        },
        rc: wanted,
        ..Default::default()
    };
    // SAFETY: `data` has its size initialized and remains valid for both synchronous calls.
    unsafe {
        SHAppBarMessage(ABM_QUERYPOS, &mut data);
        // Another bar on the same edge (the Windows taskbar, before it is
        // hidden) pushes the strip inward, so preserve its thickness.
        data.rc = keep_thickness(edge, data.rc, thickness);
        SHAppBarMessage(ABM_SETPOS, &mut data);
    }
    let ok = granted(edge, data.rc, wanted);
    crate::log::line(&format!(
        "[appbar] RESERVE hwnd={:?} edge={edge:?} wanted=({},{})-({},{}) got=({},{})-({},{}) granted={ok}",
        hwnd.0, wanted.left, wanted.top, wanted.right, wanted.bottom,
        data.rc.left, data.rc.top, data.rc.right, data.rc.bottom
    ));
    ok
}

fn send_remove(hwnd: HWND) {
    let mut data = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: hwnd,
        ..Default::default()
    };
    // SAFETY: `data` has its size initialized and remains valid for the synchronous call.
    unsafe { SHAppBarMessage(ABM_REMOVE, &mut data) };
    crate::log::line(&format!("[appbar] REMOVE hwnd={:?}", hwnd.0));
}

pub struct AppBar {
    hwnd: HWND,
    reserved: Option<RECT>,
    worker: Option<Worker>,
}

impl AppBar {
    /// Registers `hwnd` as an AppBar. Notifications are sent to that window
    /// using `callback`, with the notification code in `wParam`.
    #[must_use]
    pub fn register(hwnd: HWND, callback: u32) -> Option<Self> {
        send_new(hwnd, callback).then_some(Self {
            hwnd,
            reserved: None,
            worker: None,
        })
    }

    /// Like [`AppBar::register`], but registration, every later reservation
    /// and the removal run in order on a background thread, so none of them
    /// blocks the caller. Always returns an AppBar: whether the system accepted
    /// it is not known yet.
    #[must_use]
    pub fn register_background(hwnd: HWND, callback: u32) -> Option<Self> {
        let (jobs, queue) = std::sync::mpsc::channel::<Job>();
        let failed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let thread_failed = std::sync::Arc::clone(&failed);
        // The thread only passes the handle value to the system; it does not
        // touch the window itself.
        let raw = hwnd.0 as isize;
        let spawned = std::thread::Builder::new()
            .name("muelle-appbar".into())
            .spawn(move || {
                let hwnd = HWND(raw as *mut _);
                // Registering also waits for the gate: Explorer answers ABM_NEW
                // slowly at startup (0.6-1.2 s) and meanwhile the window being
                // registered was slow to show on the UI thread.
                wait_reservation_gate();
                send_new(hwnd, callback);
                while let Ok(job) = queue.recv() {
                    match job {
                        Job::Reserve {
                            edge,
                            wanted,
                            thickness,
                        } => {
                            wait_reservation_gate();
                            if !send_reserve(hwnd, edge, wanted, thickness) {
                                thread_failed.store(true, std::sync::atomic::Ordering::Relaxed);
                            }
                        }
                        Job::Remove => break,
                    }
                }
                send_remove(hwnd);
            });
        if spawned.is_err() {
            return Self::register(hwnd, callback);
        }
        Some(Self {
            hwnd,
            reserved: None,
            worker: Some(Worker { jobs, failed }),
        })
    }

    /// Reserves a strip `thickness` pixels deep along `edge` of monitor
    /// `screen`. Calls the system only when the strip changes because each
    /// reservation triggers a settings-change notification; repeating it would
    /// create a loop.
    pub fn reserve(&mut self, edge: Edge, screen: RECT, thickness: i32) {
        let wanted = strip(edge, screen, thickness);
        if let Some(worker) = &self.worker {
            // Retry what the system did not grant the last time.
            if worker
                .failed
                .swap(false, std::sync::atomic::Ordering::Relaxed)
            {
                self.reserved = None;
            }
            if self.reserved == Some(wanted) {
                return;
            }
            if worker
                .jobs
                .send(Job::Reserve {
                    edge,
                    wanted,
                    thickness,
                })
                .is_ok()
            {
                self.reserved = Some(wanted);
            }
            return;
        }
        if self.reserved == Some(wanted) {
            return;
        }
        // Treat the reservation as complete only if the system granted the
        // requested area; otherwise, retry on the next call.
        self.reserved = send_reserve(self.hwnd, edge, wanted, thickness).then_some(wanted);
    }
}

impl Drop for AppBar {
    fn drop(&mut self) {
        match &self.worker {
            // The thread removes the AppBar after its pending work.
            Some(worker) => {
                let _ = worker.jobs.send(Job::Remove);
            }
            None => send_remove(self.hwnd),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: RECT = RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    };

    #[test]
    fn each_edge_reserves_its_own_strip() {
        assert_eq!(strip(Edge::Bottom, SCREEN, 90).top, 990);
        assert_eq!(strip(Edge::Top, SCREEN, 35).bottom, 35);
        let left = strip(Edge::Left, SCREEN, 90);
        assert_eq!(
            (left.left, left.right, left.top, left.bottom),
            (0, 90, 0, 1080)
        );
        let right = strip(Edge::Right, SCREEN, 90);
        assert_eq!((right.left, right.right), (1830, 1920));
    }

    #[test]
    fn a_side_strip_shortened_by_the_menu_bar_still_counts_as_granted() {
        let wanted = strip(Edge::Left, SCREEN, 90);
        let below_bar = RECT { top: 35, ..wanted };
        assert!(granted(Edge::Left, below_bar, wanted));
        let pushed = RECT {
            left: 48,
            right: 138,
            ..wanted
        };
        assert!(!granted(Edge::Left, pushed, wanted));
        assert_eq!(keep_thickness(Edge::Left, pushed, 90).right, 138);
        assert_eq!(keep_thickness(Edge::Right, wanted, 60).left, 30);
    }
}
