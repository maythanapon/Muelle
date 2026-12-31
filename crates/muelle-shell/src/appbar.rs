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

/// How much deeper than needed a fitted dock's strip may be, in pixels.
const FIT_SLACK: i32 = 8;

/// The depth to reserve for a dock that shrinks its icons to fit the screen.
///
/// Such a dock changes depth by a pixel or so with every app that opens or
/// closes. Each new reservation resizes every maximized window and notifies
/// every program, which was measured holding up the mouse for over a second.
/// So the strip `held` stays while it covers the dock and is at most
/// `FIT_SLACK` too deep; a new one leaves room to change either way. It never
/// passes `full`, the depth of the dock before shrinking, so a dock that fits
/// reserves exactly its own.
fn steady_depth(held: Option<i32>, needed: i32, full: i32) -> i32 {
    match held {
        Some(depth) if (needed..=(needed + FIT_SLACK).min(full)).contains(&depth) => depth,
        _ => (needed + FIT_SLACK / 2).min(full.max(needed)),
    }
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

/// A reservation waiting for the background thread.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Reservation {
    edge: Edge,
    wanted: RECT,
    thickness: i32,
}

/// What the UI thread hands the background thread of an AppBar made with
/// [`AppBar::register_background`]. Only the latest reservation is kept: a
/// burst of display changes would otherwise make the thread call Explorer, and
/// resize every maximized window, once per strip that is already out of date.
#[derive(Debug, Default)]
struct Pending {
    reservation: Option<Reservation>,
    remove: bool,
    /// Set by the thread when the system did not grant the latest reservation,
    /// so the next `reserve` retries it.
    failed: bool,
}

/// The next step for the background thread.
#[derive(Debug, PartialEq)]
enum Step {
    Reserve(Reservation),
    Remove,
}

impl Pending {
    /// Replaces any reservation not yet sent.
    fn push(&mut self, reservation: Reservation) {
        self.reservation = Some(reservation);
    }

    /// The next step, if there is one. Removal wins: a strip about to be
    /// released is not worth reserving.
    fn take(&mut self) -> Option<Step> {
        if self.remove {
            self.reservation = None;
            return Some(Step::Remove);
        }
        self.reservation.take().map(Step::Reserve)
    }

    /// Records the result of a reservation. A failure only counts when no newer
    /// reservation is waiting, since that one supersedes it.
    fn finish(&mut self, granted: bool) {
        if !granted && self.reservation.is_none() && !self.remove {
            self.failed = true;
        }
    }
}

/// Background mode: `SHAppBarMessage` is a synchronous call into Explorer,
/// which also broadcasts the work-area change to every window, and on a
/// secondary display it has been measured blocking the UI thread for 1-2 s per
/// call. This thread makes the calls off the UI thread.
type Slot = (std::sync::Mutex<Pending>, std::sync::Condvar);
type Shared = std::sync::Arc<Slot>;

struct Worker {
    shared: Shared,
}

impl Worker {
    /// Changes the pending work and wakes the thread. Does nothing if the
    /// thread panicked while holding the lock.
    fn update(&self, change: impl FnOnce(&mut Pending)) {
        let (lock, signal) = &*self.shared;
        if let Ok(mut pending) = lock.lock() {
            change(&mut pending);
            signal.notify_one();
        }
    }
}

/// Every background AppBar's shared state, for [`release_all`].
static WORKERS: std::sync::Mutex<Vec<std::sync::Weak<Slot>>> = std::sync::Mutex::new(Vec::new());
/// Background AppBars whose thread has not removed them yet.
static HELD: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Asks every background AppBar to give its screen edge back now, instead of
/// one by one as their windows are destroyed. Explorer serializes removals and
/// broadcasts a work-area change to every window after each; at shutdown, with
/// the dock's UI thread inside `DestroyWindow` and unable to answer them, the
/// six removals of a two-display setup took 1.6-4.3 s each, one after another.
/// The caller keeps answering sent messages until [`held`] reaches zero.
pub fn release_all() {
    let Ok(mut workers) = WORKERS.lock() else {
        return;
    };
    for shared in workers.drain(..).filter_map(|weak| weak.upgrade()) {
        let (lock, signal) = &*shared;
        if let Ok(mut pending) = lock.lock() {
            pending.remove = true;
            signal.notify_one();
        }
    }
}

/// How many background AppBars still hold a registration with Explorer.
#[must_use]
pub fn held() -> usize {
    HELD.load(std::sync::atomic::Ordering::Acquire)
}

/// The background thread's loop: registers, sends the latest reservation each
/// time one arrives, and removes the AppBar when asked.
fn run_worker(hwnd: HWND, callback: u32, shared: &Shared) {
    run_worker_inner(hwnd, callback, shared);
    HELD.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
}

fn run_worker_inner(hwnd: HWND, callback: u32, shared: &Shared) {
    // Registering also waits for the gate: Explorer answers ABM_NEW slowly at
    // startup (0.6-1.2 s) and meanwhile the window being registered was slow to
    // show on the UI thread.
    wait_reservation_gate();
    send_new(hwnd, callback);
    let (lock, signal) = &**shared;
    let mut reserved = false;
    loop {
        let step = {
            let Ok(mut pending) = lock.lock() else {
                break;
            };
            loop {
                if let Some(step) = pending.take() {
                    break step;
                }
                match signal.wait(pending) {
                    Ok(next) => pending = next,
                    Err(_) => return send_remove(hwnd, reserved),
                }
            }
        };
        match step {
            Step::Remove => break,
            Step::Reserve(reservation) => {
                wait_reservation_gate();
                reserved = true;
                let granted = send_reserve(
                    hwnd,
                    reservation.edge,
                    reservation.wanted,
                    reservation.thickness,
                );
                if let Ok(mut pending) = lock.lock() {
                    pending.finish(granted);
                }
            }
        }
    }
    send_remove(hwnd, reserved);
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
    crate::desktop_icons::hold();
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
        hwnd.0,
        wanted.left,
        wanted.top,
        wanted.right,
        wanted.bottom,
        data.rc.left,
        data.rc.top,
        data.rc.right,
        data.rc.bottom
    ));
    ok
}

/// Removes the AppBar; `reserved` says whether it held a strip, which moves
/// the desktop icons when it goes.
fn send_remove(hwnd: HWND, reserved: bool) {
    let mut data = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: hwnd,
        ..Default::default()
    };
    if reserved {
        crate::desktop_icons::hold();
    }
    // SAFETY: `data` has its size initialized and remains valid for the synchronous call.
    unsafe { SHAppBarMessage(ABM_REMOVE, &mut data) };
    crate::log::line(&format!("[appbar] REMOVE hwnd={:?}", hwnd.0));
}

/// The strip a fitted dock holds, and what it was worked out for.
#[derive(Clone, Copy, Debug)]
struct Fitted {
    edge: Edge,
    screen: RECT,
    full: i32,
    depth: i32,
}

pub struct AppBar {
    hwnd: HWND,
    reserved: Option<RECT>,
    fitted: Option<Fitted>,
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
            fitted: None,
            worker: None,
        })
    }

    /// Like [`AppBar::register`], but registration, reservations and the
    /// removal run on a background thread, so none of them blocks the caller.
    /// Whether the system accepted the AppBar is not known yet. Returns `None`
    /// only if the thread cannot start: falling back to the synchronous calls
    /// would block the UI thread on Explorer, so the window goes without a
    /// reserved strip instead.
    #[must_use]
    pub fn register_background(hwnd: HWND, callback: u32) -> Option<Self> {
        let shared: Shared = std::sync::Arc::default();
        let thread_shared = std::sync::Arc::clone(&shared);
        // The thread only passes the handle value to the system; it does not
        // touch the window itself.
        let raw = hwnd.0 as isize;
        HELD.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        let spawned = std::thread::Builder::new()
            .name("muelle-appbar".into())
            .spawn(move || run_worker(HWND(raw as *mut _), callback, &thread_shared));
        if let Err(error) = spawned {
            HELD.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
            crate::log::line(&format!(
                "[appbar] no background thread for hwnd={:?}: {error}",
                hwnd.0
            ));
            return None;
        }
        if let Ok(mut workers) = WORKERS.lock() {
            // Forget the AppBars already gone, so the list stays short.
            workers.retain(|weak| weak.strong_count() > 0);
            workers.push(std::sync::Arc::downgrade(&shared));
        }
        Some(Self {
            hwnd,
            reserved: None,
            fitted: None,
            worker: Some(Worker { shared }),
        })
    }

    /// Reserves the strip of a dock that needs `needed` pixels, and `full`
    /// before its icons shrank to fit the screen. Refitting for one more app
    /// keeps the strip (see [`steady_depth`]); another edge, display or dock
    /// size setting (which changes `full`) works it out afresh.
    pub fn reserve_fitted(&mut self, edge: Edge, screen: RECT, needed: i32, full: i32) {
        let held = self
            .fitted
            .filter(|held| (held.edge, held.screen, held.full) == (edge, screen, full))
            .map(|held| held.depth);
        let depth = steady_depth(held, needed, full);
        self.fitted = Some(Fitted {
            edge,
            screen,
            full,
            depth,
        });
        self.reserve(edge, screen, depth);
    }

    /// Clears the cached reservation so the next `reserve` call re-applies
    /// `ABM_QUERYPOS` / `ABM_SETPOS` (e.g. after unlocking the session when
    /// Explorer may have reset the monitor's work area).
    pub fn invalidate(&mut self) {
        self.reserved = None;
    }

    /// Reserves a strip `thickness` pixels deep along `edge` of monitor
    /// `screen`. Calls the system only when the strip changes because each
    /// reservation triggers a settings-change notification; repeating it would
    /// create a loop.
    pub fn reserve(&mut self, edge: Edge, screen: RECT, thickness: i32) {
        let wanted = strip(edge, screen, thickness);
        if let Some(worker) = &self.worker {
            let mut reserved = self.reserved;
            worker.update(|pending| {
                // Retry what the system did not grant the last time.
                if std::mem::take(&mut pending.failed) {
                    reserved = None;
                }
                if reserved != Some(wanted) {
                    pending.push(Reservation {
                        edge,
                        wanted,
                        thickness,
                    });
                    reserved = Some(wanted);
                }
            });
            self.reserved = reserved;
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
            // The thread removes the AppBar once its current call returns.
            Some(worker) => worker.update(|pending| pending.remove = true),
            None => send_remove(self.hwnd, self.reserved.is_some()),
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

    #[test]
    fn a_full_dock_refitting_for_each_app_keeps_its_strip() {
        // Measured: 67 and 66 px with 29 and 30 icons, one reservation each.
        let held = steady_depth(None, 67, 80);
        for needed in [66, 67, 65, 64, 68, 67] {
            assert_eq!(steady_depth(Some(held), needed, 80), held);
        }
    }

    #[test]
    fn a_strip_always_covers_the_dock_and_never_wastes_more_than_the_slack() {
        let mut held = None;
        for needed in (40..=80).chain((40..=80).rev()) {
            let depth = steady_depth(held, needed, 80);
            assert!((needed..=(needed + FIT_SLACK).min(80)).contains(&depth));
            held = Some(depth);
        }
    }

    #[test]
    fn a_dock_that_fits_reserves_exactly_its_depth() {
        assert_eq!(steady_depth(None, 80, 80), 80);
        assert_eq!(steady_depth(Some(76), 80, 80), 80);
        assert_eq!(steady_depth(None, 0, 0), 0);
    }

    fn reservation(thickness: i32) -> Reservation {
        Reservation {
            edge: Edge::Bottom,
            wanted: strip(Edge::Bottom, SCREEN, thickness),
            thickness,
        }
    }

    #[test]
    fn only_the_latest_reservation_is_sent() {
        let mut pending = Pending::default();
        pending.push(reservation(60));
        pending.push(reservation(70));
        pending.push(reservation(90));
        assert_eq!(pending.take(), Some(Step::Reserve(reservation(90))));
        assert_eq!(pending.take(), None);
    }

    #[test]
    fn removal_drops_a_reservation_not_yet_sent() {
        let mut pending = Pending::default();
        pending.push(reservation(90));
        pending.remove = true;
        assert_eq!(pending.take(), Some(Step::Remove));
        assert_eq!(pending.reservation, None);
    }

    #[test]
    fn a_failure_superseded_by_a_newer_reservation_is_not_retried() {
        let mut pending = Pending::default();
        pending.push(reservation(60));
        let _ = pending.take();
        pending.push(reservation(90));
        pending.finish(false);
        assert!(!pending.failed);

        let _ = pending.take();
        pending.finish(false);
        assert!(pending.failed);
    }
}
