//! Desktop icons stay on their own display when Muelle changes the work area.
//!
//! Reserving the menu bar and the Dock, and giving the taskbar back, change
//! the space Windows leaves for desktop icons. Explorer then moves the icons
//! that no longer fit, and may also bring back the layout it remembers from
//! the last time the space was that size, with icons on another display they
//! have since been taken from (#292). Before the first change of a burst,
//! [`hold`] notes where every icon is; once the work area has been quiet for
//! a moment, the icons Explorer moved to another display go back to their
//! own, near their old spot. The notes are kept until Explorer has left the
//! icons there for a while, as it may move them more than once. Icons
//! Explorer kept on their display (a row moved up, as Windows does with one
//! display) are left alone, and so is a desktop that arranges itself.
//!
//! Nothing can note the icons before a display is plugged in or out, nor while
//! Explorer still fills the desktop at sign-in: there, [`memory`] tells which
//! display each icon was last left on.
//!
//! An Intelligent menu bar or Dock shows over the desktop but reserves nothing,
//! so windows can use the whole screen. [`keep_clear`] has Explorer lay the
//! icons out beside them all the same, on a desktop that arranges itself. Where
//! the user places them by hand, only those they cover move: see [`aside`].
//!
//! Only the documented Shell view interfaces are used (`IShellWindows`,
//! `IFolderView`), nothing runs inside Explorer, and nothing runs between
//! changes.

mod aside;
mod memory;

use std::{
    env, fs, io,
    path::{Path, PathBuf},
    sync::{
        Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, POINT, RECT, WPARAM},
        Graphics::Gdi::MapWindowPoints,
        System::{
            Com::{
                CLSCTX_LOCAL_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                CoTaskMemFree, CoUninitialize, IServiceProvider,
            },
            Variant::{VARIANT, VT_I4},
        },
        UI::{
            Shell::{
                CSIDL_DESKTOP,
                Common::{ITEMIDLIST, STRRET},
                FWF_AUTOARRANGE, FWF_SNAPTOGRID, IEnumIDList, IFolderView2, ILGetSize,
                IShellBrowser, IShellWindows, SHGDN_FORPARSING, SHGetDesktopFolder,
                SID_STopLevelBrowser, SVGIO_ALLVIEW, SVSI_POSITIONITEM, SWC_DESKTOP,
                SWFO_NEEDDISPATCH, ShellWindows, StrRetToStrW,
            },
            WindowsAndMessaging::{
                FindWindowExW, GetShellWindow, GetSystemMetrics, SM_SHUTTINGDOWN, SMTO_ABORTIFHUNG,
                SPI_SETWORKAREA, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SendMessageTimeoutW,
                SystemParametersInfoW, WM_SETTINGCHANGE,
            },
        },
    },
    core::{Interface, PWSTR, w},
};

/// How long the work area stays unchanged before icons are put back:
/// Explorer moves them a moment after each change, and Muelle makes several
/// changes in a row (taskbar, menu bar, Dock).
const SETTLE: Duration = Duration::from_millis(700);
/// The longest a work-area change waits for the icon positions. Past it
/// (Explorer restarting) the change goes ahead without them. Explorer was
/// measured busy for up to 0.9 s after a change, with 130 icons.
const READ_LIMIT: Duration = Duration::from_millis(1500);
/// How many looks in a row, `SETTLE` apart, must find every icon on its own
/// display before their old positions are forgotten.
const CLEAN_LOOKS: u8 = 2;
/// How many times icons are put back after one change, so that Muelle never
/// keeps fighting over them with Explorer or another program.
const MAX_TRIES: u8 = 4;
/// More looks after a display change or a sign-in, when Explorer lays the
/// icons out again seconds later, without announcing it. Few and soon: past
/// them, an icon on another display is one the user moved.
const LATE_LOOKS: [Duration; 3] = [
    Duration::from_secs(2),
    Duration::from_secs(3),
    Duration::from_secs(4),
];
/// The longest quitting waits for the icons to be put back. The installer
/// ends a Muelle that takes 5 s to quit.
const FINISH_LIMIT: Duration = Duration::from_secs(3);
/// How long after a change the icons are laid out beside the bar and the Dock:
/// after the changes that come with it, and Explorer's own layout.
const FIT_DELAY: Duration = Duration::from_millis(300);
/// When to look, after a layout, whether Explorer undid it: at sign-in it has
/// done so 3.5 s later, without announcing it. Then no more until a change.
const LOOKS: [Duration; 3] = [
    Duration::from_secs(1),
    Duration::from_secs(3),
    Duration::from_secs(6),
];
/// The longest the work area stays smaller, whether or not Explorer answers:
/// it does in 1-30 ms. If it is busy for longer, a later look tries again.
const TELL_LIMIT: Duration = Duration::from_millis(300);

/// A desktop item and its position in screen pixels (top-left of its cell).
#[derive(Clone, Debug, PartialEq)]
struct Icon {
    /// The item's ID list, stable for the item while Explorer runs.
    id: Vec<u8>,
    at: POINT,
}

/// Where the icons belong.
#[derive(Clone)]
enum Notes {
    /// Where they were before the first change of the burst.
    Seen(Vec<Icon>),
    /// Where [`memory`] has them for the displays there are at each look.
    Remembered,
}

struct Hold {
    before: Option<Notes>,
    /// When the work area counts as settled.
    until: Option<Instant>,
    /// Looks in a row that found every icon on its own display.
    clean: u8,
    /// Times icons were put back since the last change.
    tries: u8,
    /// How many of `LATE_LOOKS` are done, or being waited for.
    late: usize,
    /// A thread is waiting to put the icons back.
    running: bool,
}

/// What a look at the icons found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    /// Every icon is on its own display, or has no room there.
    InPlace,
    /// Some were on another display and were sent back.
    Moved,
    /// The desktop arranges itself: nothing to do, now or later.
    Arranged,
    /// Explorer did not answer.
    Unknown,
}

impl Hold {
    /// Counts a look at the icons; whether it was the last one needed.
    fn after(&mut self, outcome: Outcome) -> bool {
        match outcome {
            Outcome::Arranged => return true,
            Outcome::InPlace => self.clean += 1,
            Outcome::Moved | Outcome::Unknown => {
                self.clean = 0;
                self.tries += 1;
            }
        }
        self.clean >= CLEAN_LOOKS || self.tries >= MAX_TRIES
    }

    /// Starts counting again, from a change made now.
    fn restart(&mut self) {
        self.clean = 0;
        self.tries = 0;
        self.late = 0;
        self.until = Some(Instant::now() + SETTLE);
    }

    /// Has the icons go back to where `notes` say once all is quiet.
    fn watch(&mut self, notes: Notes) {
        if !self.running {
            self.running = thread::Builder::new()
                .name("iconos del escritorio".into())
                .spawn(put_back_when_settled)
                .is_ok();
        }
        // Without the thread, nothing would ever use them or forget them.
        self.before = self.running.then_some(notes);
    }
}

static STATE: Mutex<Hold> = Mutex::new(Hold {
    before: None,
    until: None,
    clean: 0,
    tries: 0,
    late: 0,
    running: false,
});
static SETTLED: Condvar = Condvar::new();

/// Call right before Muelle changes the work area. The first call of a burst
/// notes where the desktop icons are (cross-process, bounded by
/// `READ_LIMIT`); every call pushes back the moment they are put back.
pub fn hold() {
    if shutting_down() {
        return;
    }
    let Ok(mut state) = STATE.lock() else {
        return;
    };
    state.restart();
    if state.before.is_some() {
        return;
    }
    // Explorer may have only some of the icons yet, or have moved them already.
    if memory::MEMORY
        .lock()
        .is_ok_and(|mut memory| memory.take_sign_in())
    {
        state.watch(Notes::Remembered);
        return;
    }
    // None yet: an empty desktop, or one Explorer is still filling at sign-in.
    let Some(icons) = read_with_limit().filter(|icons| !icons.is_empty()) else {
        return;
    };
    state.until = Some(Instant::now() + SETTLE);
    state.watch(Notes::Seen(icons));
}

/// A display was plugged in or out, or changed size: Explorer has moved icons
/// already, so they go by what is remembered.
pub fn displays_changed() {
    if shutting_down() || memory::MEMORY.lock().is_ok_and(|memory| memory.is_empty()) {
        return;
    }
    if let Ok(mut state) = STATE.lock() {
        state.restart();
        state.watch(Notes::Remembered);
    }
}

/// Brings back what the last session remembered, if this is the first start
/// since the user signed in. Call before anything changes the work area.
pub fn remember() {
    if let Ok(mut memory) = memory::MEMORY.lock() {
        memory.load();
    }
}

/// The dock quits and the session goes on: the user may move icons with nobody
/// noting it, so nothing is remembered past this.
pub fn forget() {
    if !shutting_down()
        && let Ok(mut memory) = memory::MEMORY.lock()
    {
        memory.forget();
    }
}

/// The foreground changed, to the desktop or to something else. Leaving the
/// desktop is when the user has finished moving icons.
pub fn foreground_changed(desktop: bool) {
    static THERE: AtomicBool = AtomicBool::new(false);
    static NOTING: AtomicBool = AtomicBool::new(false);
    if desktop {
        desktop_visited();
    }
    if !THERE.swap(desktop, Ordering::Relaxed) || desktop || NOTING.swap(true, Ordering::Relaxed) {
        return;
    }
    let started = thread::Builder::new()
        .name("posición de los iconos".into())
        .spawn(|| {
            // A drop may still be landing.
            thread::sleep(SETTLE);
            NOTING.store(false, Ordering::Relaxed);
            let _com = Mta::enter();
            if let Some(desktop) = Desktop::open() {
                desktop.note();
            }
        })
        .is_ok();
    if !started {
        NOTING.store(false, Ordering::Relaxed);
    }
}

/// Waits, briefly, for icons moved by the last work-area change to be put
/// back. For a process about to exit, whose threads would die with it.
pub fn finish() {
    if shutting_down() {
        return;
    }
    if let Ok(state) = STATE.lock() {
        let _ = SETTLED.wait_timeout_while(state, FINISH_LIMIT, |state| {
            // The late looks only watch over icons that are in place.
            state.running && state.late == 0
        });
    }
}

/// The strips of the screen that `keep_clear` keeps icons out of.
struct Fit {
    strips: Vec<RECT>,
    /// When to do the next step, and which.
    due: Option<(Instant, Step)>,
    /// Where the icons were left by the last layout.
    left_at: Vec<Icon>,
    /// The icons placed by hand that stepped aside.
    moved: Vec<aside::Moved>,
    /// The thread that does the steps is running.
    running: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    LayOut,
    /// Look whether Explorer undid it, for the nth time since the change.
    Look(usize),
    /// The user went to the desktop.
    Visit,
}

static FIT: Mutex<Fit> = Mutex::new(Fit {
    strips: Vec::new(),
    due: None,
    left_at: Vec::new(),
    moved: Vec::new(),
    running: false,
});
/// Held for a whole layout, so that the last one asked for is the last one done.
static LAYOUT: Mutex<()> = Mutex::new(());

/// Keeps desktop icons off `strips`: the menu bar and the Dock when they show
/// over the desktop without reserving their space (Intelligent hiding). None
/// gives the icons all the room back. Cheap to repeat: it only acts on a change.
pub fn keep_clear(strips: Vec<RECT>) {
    if let Ok(mut fit) = FIT.lock()
        && fit.strips != strips
    {
        fit.strips = strips;
        fit.schedule(FIT_DELAY, Step::LayOut);
    }
}

/// Windows announced a new work area, which made Explorer lay the icons out
/// for it, strips included.
pub fn work_area_changed() {
    if let Ok(mut fit) = FIT.lock()
        && !fit.strips.is_empty()
    {
        fit.schedule(FIT_DELAY, Step::LayOut);
    }
}

/// The desktop came to the front: Explorer may have laid the icons out again
/// since, which it does not always announce.
fn desktop_visited() {
    if let Ok(mut fit) = FIT.lock()
        && !fit.strips.is_empty()
    {
        // Not ahead of a layout, which waits for the changes to end.
        match fit.due {
            Some((_, Step::LayOut)) => {}
            Some((_, look)) => fit.schedule(Duration::ZERO, look),
            None => fit.schedule(Duration::ZERO, Step::Visit),
        }
    }
}

/// Lets icons use the whole work area again, whichever process kept them off
/// a part of it. For a process about to exit: it does not return before.
pub fn release() {
    if let Ok(mut fit) = FIT.lock() {
        fit.strips.clear();
        fit.due = None;
    }
    if shutting_down() {
        return;
    }
    let _turn = LAYOUT.lock();
    recover();
    let arranges = ask(|desktop| {
        let arranges = desktop.arranges_itself();
        if !arranges {
            desktop.step_aside(&[]);
        }
        arranges
    });
    if arranges == Some(true) {
        lay_out(&[]);
    }
}

/// Gives back the work area of a Muelle that ended in the middle of a layout.
pub fn recover() {
    let _dpi = crate::system::PerMonitorDpi::enter();
    Shrunk::recover(&shrunk_file());
}

impl Fit {
    /// Explorer is a cross-process call away, so never from the caller's thread.
    fn schedule(&mut self, delay: Duration, step: Step) {
        self.due = Some((Instant::now() + delay, step));
        if !self.running {
            self.running = thread::Builder::new()
                .name("espacio de los iconos".into())
                .spawn(run_steps)
                .is_ok();
        }
    }
}

fn run_steps() {
    let _com = Mta::enter();
    loop {
        let Ok(mut fit) = FIT.lock() else {
            return;
        };
        let Some((due, step)) = fit.due else {
            fit.running = false;
            return;
        };
        let wait = due.saturating_duration_since(Instant::now());
        if !wait.is_zero() {
            drop(fit);
            // In short steps: a change meanwhile brings the next one forward.
            thread::sleep(wait.min(FIT_DELAY));
            continue;
        }
        fit.due = None;
        let (strips, left_at) = (fit.strips.clone(), std::mem::take(&mut fit.left_at));
        drop(fit);
        if shutting_down() {
            continue;
        }
        let left_at = take_step(step, &strips, left_at);
        let Ok(mut fit) = FIT.lock() else {
            return;
        };
        fit.left_at = left_at;
        let next = match step {
            Step::LayOut => 0,
            Step::Look(nth) => nth + 1,
            Step::Visit => continue,
        };
        if fit.due.is_none()
            && !fit.strips.is_empty()
            && let Some(&delay) = LOOKS.get(next)
        {
            fit.schedule(delay, Step::Look(next));
        }
    }
}

/// Does `step`; returns where it left the icons.
fn take_step(step: Step, strips: &[RECT], left_at: Vec<Icon>) -> Vec<Icon> {
    let Some(desktop) = Desktop::open() else {
        return left_at;
    };
    let arranges = desktop.arranges_itself();
    if step != Step::LayOut {
        let icons = desktop.icons();
        // On a visit, icons still where the last layout left them have no more
        // room to get. The looks after a change are few: they always try.
        let kept = step == Step::Visit && icons == left_at;
        if kept || !desktop.covered(&icons, strips) {
            return left_at;
        }
    }
    {
        let _turn = LAYOUT.lock();
        // `release` or a change may have come meanwhile: theirs is the last.
        if !FIT.lock().is_ok_and(|fit| fit.strips == strips) {
            return Vec::new();
        }
        if !arranges {
            desktop.step_aside(strips);
            return desktop.icons();
        }
        lay_out(strips);
    }
    thread::sleep(FIT_DELAY);
    desktop.icons()
}

/// Has Explorer lay the icons out in the work area without `strips`.
///
/// Explorer places icons in the work area it finds when it is told of a change,
/// and keeps to it until it is told of another. So the smaller area is there
/// only while Explorer, and no one else, is told (1-30 ms measured), and then
/// the real one is back: windows maximize over the whole of it, and those
/// already maximized never move.
fn lay_out(strips: &[RECT]) {
    // Work areas are given in the coordinates this thread sees the displays in.
    let _dpi = crate::system::PerMonitorDpi::enter();
    let file = shrunk_file();
    // One left by a Muelle that was ended would be taken for the real one.
    if !Shrunk::recover(&file) {
        return;
    }
    let shrunk = match Shrunk::start(file, changes(&displays(), strips)) {
        Ok(shrunk) => shrunk,
        Err(error) => {
            crate::log::line(&format!("área de los iconos sin respaldo: {error}"));
            return;
        }
    };
    let told = tell_explorer();
    drop(shrunk);
    if !told {
        crate::log::line("el escritorio no respondió al colocar los iconos");
    }
}

/// Tells Explorer's desktop, and no other window, of a new work area. On a
/// thread of its own, so that no stall in the call outlasts `TELL_LIMIT`.
fn tell_explorer() -> bool {
    let (send, receive) = mpsc::channel();
    let started = thread::Builder::new()
        .name("aviso al escritorio".into())
        .spawn(move || {
            // SAFETY: A bounded message to Explorer's desktop window; no pointers.
            let told = unsafe {
                SendMessageTimeoutW(
                    GetShellWindow(),
                    WM_SETTINGCHANGE,
                    WPARAM(SPI_SETWORKAREA.0 as usize),
                    LPARAM(0),
                    SMTO_ABORTIFHUNG,
                    TELL_LIMIT.as_millis() as u32,
                    None,
                )
            };
            let _ = send.send(told.0 != 0);
        })
        .is_ok();
    started && receive.recv_timeout(TELL_LIMIT).unwrap_or(false)
}

/// A display's real work area, and the smaller one it has for a moment.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Change {
    work: RECT,
    clear: RECT,
}

/// Only the displays with a strip change; the others are never set.
fn changes(displays: &[Display], strips: &[RECT]) -> Vec<Change> {
    displays
        .iter()
        .map(|display| Change {
            work: display.work,
            clear: without(*display, strips),
        })
        .filter(|change| change.work != change.clear)
        .collect()
}

/// The work areas are smaller while this lives. The real ones are on disk from
/// before the first change until they are back, so that the watchdog, or the
/// next start, returns them if this process is ended meanwhile.
struct Shrunk {
    file: PathBuf,
    changes: Vec<Change>,
}

impl Shrunk {
    /// Without the record on disk, nothing changes.
    fn start(file: PathBuf, changes: Vec<Change>) -> io::Result<Self> {
        if !changes.is_empty() {
            if let Some(folder) = file.parent() {
                fs::create_dir_all(folder)?;
            }
            fs::write(&file, record(&changes))?;
        }
        let shrunk = Self { file, changes };
        for change in &shrunk.changes {
            set_work_area(change.clear);
        }
        Ok(shrunk)
    }

    /// Whether no smaller work area is left from a process that was ended.
    fn recover(file: &Path) -> bool {
        match fs::read(file) {
            Ok(text) => give_back(file, &parse_record(&String::from_utf8_lossy(&text))),
            Err(error) => error.kind() == io::ErrorKind::NotFound,
        }
    }
}

impl Drop for Shrunk {
    fn drop(&mut self) {
        if !self.changes.is_empty() {
            give_back(&self.file, &self.changes);
        }
    }
}

/// Returns the real work areas, and forgets them once they are back.
fn give_back(file: &Path, changes: &[Change]) -> bool {
    for work in still_shrunk(&displays(), changes) {
        set_work_area(work);
    }
    if !still_shrunk(&displays(), changes).is_empty() {
        crate::log::line("no se pudo devolver el área de trabajo; se conserva el respaldo");
        return false;
    }
    match fs::remove_file(file) {
        Ok(()) => true,
        Err(error) => error.kind() == io::ErrorKind::NotFound,
    }
}

/// The real areas of the displays that still have the smaller one. Any other
/// area was set since, by Windows or another program, and is left alone.
fn still_shrunk(displays: &[Display], changes: &[Change]) -> Vec<RECT> {
    changes
        .iter()
        .filter(|change| displays.iter().any(|display| display.work == change.clear))
        .map(|change| change.work)
        .collect()
}

fn shrunk_file() -> PathBuf {
    PathBuf::from(env::var_os("LOCALAPPDATA").unwrap_or_default())
        .join("Muelle")
        .join("desktop-work-area")
}

/// One display a line: its real area, then the smaller one.
fn record(changes: &[Change]) -> String {
    changes
        .iter()
        .map(|Change { work, clear }| {
            let sides = [work, clear].map(|r| [r.left, r.top, r.right, r.bottom]);
            sides
                .concat()
                .iter()
                .map(i32::to_string)
                .collect::<Vec<_>>()
                .join(" ")
                + "\n"
        })
        .collect()
}

/// A line cut short, by a power cut for one, was written before any change.
fn parse_record(text: &str) -> Vec<Change> {
    let rect = |sides: &[i32]| RECT {
        left: sides[0],
        top: sides[1],
        right: sides[2],
        bottom: sides[3],
    };
    text.split_inclusive('\n')
        .filter(|line| line.ends_with('\n'))
        .filter_map(|line| {
            let sides: Vec<i32> = line
                .split_whitespace()
                .map(|side| side.parse().ok())
                .collect::<Option<_>>()?;
            (sides.len() == 8).then(|| Change {
                work: rect(&sides[..4]),
                clear: rect(&sides[4..]),
            })
        })
        .collect()
}

/// Changes the work area of the display `area` is on, without telling anyone.
fn set_work_area(mut area: RECT) {
    // SAFETY: `area` is a valid rectangle for the synchronous call.
    let set = unsafe {
        SystemParametersInfoW(
            SPI_SETWORKAREA,
            0,
            Some((&raw mut area).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    if let Err(error) = set {
        crate::log::line(&format!("área de los iconos del escritorio: {error}"));
    }
}

fn displays() -> Vec<Display> {
    crate::system::monitors()
        .into_iter()
        .map(|monitor| Display {
            screen: monitor.screen,
            work: RECT {
                left: monitor.work_left,
                top: monitor.work_top,
                right: monitor.work_right,
                bottom: monitor.work_bottom,
            },
        })
        .collect()
}

/// The display's work area with the `strips` along its edges left out.
fn without(display: Display, strips: &[RECT]) -> RECT {
    let Display { screen, work } = display;
    let mut clear = work;
    for strip in strips {
        let middle = POINT {
            x: strip.left + (strip.right - strip.left) / 2,
            y: strip.top + (strip.bottom - strip.top) / 2,
        };
        if !inside(screen, middle) {
            continue;
        }
        if strip.right - strip.left >= strip.bottom - strip.top {
            if strip.top <= screen.top {
                clear.top = clear.top.max(strip.bottom);
            } else {
                clear.bottom = clear.bottom.min(strip.top);
            }
        } else if strip.left <= screen.left {
            clear.left = clear.left.max(strip.right);
        } else {
            clear.right = clear.right.min(strip.left);
        }
    }
    if clear.right > clear.left && clear.bottom > clear.top {
        clear
    } else {
        work
    }
}

fn shutting_down() -> bool {
    // SAFETY: Read-only system query.
    unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) != 0 }
}

fn read_with_limit() -> Option<Vec<Icon>> {
    ask(Desktop::icons)
}

/// Asks the desktop on a thread of its own, so a caller on a UI thread neither
/// pumps messages during the cross-process calls nor waits on a hung Explorer.
fn ask<T: Send + 'static>(question: impl FnOnce(&Desktop) -> T + Send + 'static) -> Option<T> {
    let (send, receive) = mpsc::channel();
    thread::Builder::new()
        .name("iconos del escritorio".into())
        .spawn(move || {
            let _com = Mta::enter();
            let _ = send.send(Desktop::open().map(|desktop| question(&desktop)));
        })
        .ok()?;
    receive.recv_timeout(READ_LIMIT).ok().flatten()
}

fn put_back_when_settled() {
    let _com = Mta::enter();
    let Ok(mut state) = STATE.lock() else {
        return;
    };
    loop {
        let now = Instant::now();
        if let Some(until) = state.until.filter(|&until| until > now) {
            state = match SETTLED.wait_timeout(state, until - now) {
                Ok((state, _)) => state,
                Err(_) => return,
            };
            continue;
        }
        let Some(before) = state.before.clone() else {
            break;
        };
        state.until = None;
        // Not held while Explorer answers: a change must not wait for it.
        drop(state);
        let desktop = Desktop::open();
        let outcome = desktop
            .as_ref()
            .map_or(Outcome::Unknown, |desktop| desktop.settle(&before));
        state = match STATE.lock() {
            Ok(state) => state,
            Err(_) => return,
        };
        // The work area changed meanwhile: look again once it settles.
        if state.until.is_some() {
            continue;
        }
        if state.after(outcome) {
            let in_place = outcome == Outcome::InPlace;
            if in_place
                && matches!(before, Notes::Remembered)
                && let Some(&delay) = LATE_LOOKS.get(state.late)
            {
                // One more look is enough each time, unless they moved.
                state.late += 1;
                state.clean = CLEAN_LOOKS - 1;
                state.until = Some(Instant::now() + delay);
                SETTLED.notify_all();
                continue;
            }
            state.before = None;
            if in_place && let Some(desktop) = desktop {
                state.running = false;
                drop(state);
                SETTLED.notify_all();
                desktop.note();
                return;
            }
            break;
        }
        state.until = Some(Instant::now() + SETTLE);
    }
    state.running = false;
    drop(state);
    SETTLED.notify_all();
}

/// Joins the multithreaded apartment for the life of the value.
struct Mta(bool);

impl Mta {
    fn enter() -> Self {
        // SAFETY: Balanced by `Drop` on the same thread when it succeeds.
        Self(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok())
    }
}

impl Drop for Mta {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: Balances the successful `CoInitializeEx` in `enter`.
            unsafe { CoUninitialize() };
        }
    }
}

/// Explorer's desktop view.
struct Desktop {
    view: IFolderView2,
    /// The list view the positions are relative to.
    list: HWND,
}

impl Desktop {
    fn arranges_itself(&self) -> bool {
        // SAFETY: Synchronous COM query on this thread's apartment.
        unsafe { self.view.GetCurrentFolderFlags() }
            .is_ok_and(|flags| flags & FWF_AUTOARRANGE.0 as u32 != 0)
    }

    /// Whether any of `icons` is under one of `strips`.
    fn covered(&self, icons: &[Icon], strips: &[RECT]) -> bool {
        let Some((spacing, _)) = self.grid() else {
            return false;
        };
        icons
            .iter()
            .any(|icon| strips.iter().any(|strip| under(icon.at, spacing, *strip)))
    }

    fn open() -> Option<Self> {
        // SAFETY: COM calls on a thread in the multithreaded apartment; every
        // pointer passed lives through its synchronous call.
        unsafe {
            let windows: IShellWindows =
                CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER).ok()?;
            let mut location = VARIANT::default();
            (*location.Anonymous.Anonymous).vt = VT_I4;
            (*location.Anonymous.Anonymous).Anonymous.lVal = CSIDL_DESKTOP as i32;
            let root = VARIANT::default();
            let mut window = 0;
            let found = windows
                .FindWindowSW(
                    &location,
                    &root,
                    SWC_DESKTOP,
                    &mut window,
                    SWFO_NEEDDISPATCH,
                )
                .ok()?;
            let provider: IServiceProvider = found.cast().ok()?;
            let browser: IShellBrowser = provider.QueryService(&SID_STopLevelBrowser).ok()?;
            let shell_view = browser.QueryActiveShellView().ok()?;
            Some(Self {
                view: shell_view.cast().ok()?,
                list: desktop_list()?,
            })
        }
    }

    /// Notes which display each icon is on, unless they are being put back.
    fn note(&self) {
        let quiet = || STATE.lock().is_ok_and(|state| !state.running) && !shutting_down();
        if !quiet() {
            return;
        }
        if self.arranges_itself() {
            forget();
            return;
        }
        let screens = screens(&displays());
        let icons: Vec<_> = named(&self.icons()).into_iter().flatten().collect();
        // Explorer moves the icons before a display change is announced.
        if icons.is_empty() || screens != self::screens(&displays()) || !quiet() {
            return;
        }
        if let Ok(mut memory) = memory::MEMORY.lock()
            && memory.note(screens, icons)
        {
            memory.save();
        }
    }

    fn settle(&self, notes: &Notes) -> Outcome {
        match notes {
            Notes::Seen(before) => self.put_back(before),
            Notes::Remembered => {
                let displays = displays();
                // With one display there is nowhere else to be.
                if displays.len() < 2 {
                    return Outcome::Arranged;
                }
                let wanted = memory::MEMORY
                    .lock()
                    .map(|memory| memory.wanted(&screens(&displays)))
                    .unwrap_or_default();
                let now = self.icons();
                self.put_back(&remembered(&now, &named(&now), &wanted))
            }
        }
    }

    fn put_back(&self, before: &[Icon]) -> Outcome {
        let Some((spacing, flags)) = self.grid() else {
            return Outcome::Unknown;
        };
        if flags & FWF_AUTOARRANGE.0 as u32 != 0 {
            return Outcome::Arranged;
        }
        let displays = displays();
        let now = self.icons();
        let snaps = flags & FWF_SNAPTOGRID.0 as u32 != 0;
        let moves = plan(before, &now, &displays, spacing, snaps);
        if moves.is_empty() {
            return Outcome::InPlace;
        }
        if let Err(error) = self.place(&now, &moves) {
            crate::log::line(&format!(
                "no se pudieron devolver los iconos del escritorio: {error}"
            ));
            return Outcome::Unknown;
        }
        crate::log::line(&format!(
            "iconos del escritorio devueltos a su pantalla: {}",
            moves.len()
        ));
        Outcome::Moved
    }

    /// The main display's cell size, and the view's flags.
    fn grid(&self) -> Option<(POINT, u32)> {
        let mut spacing = POINT::default();
        // SAFETY: Synchronous COM queries on this thread's apartment;
        // `spacing` is a valid output.
        let flags = unsafe {
            self.view.GetSpacing(&mut spacing).ok()?;
            self.view.GetCurrentFolderFlags().ok()?
        };
        (spacing.x > 0 && spacing.y > 0).then_some((spacing, flags))
    }

    /// Moves icons, as indexes into `now` with their new screen position.
    fn place(&self, now: &[Icon], moves: &[(usize, POINT)]) -> windows::core::Result<()> {
        // All in one call: one at a time, Explorer took 3.4 s for 120 icons,
        // longer than quitting waits.
        let items: Vec<*const ITEMIDLIST> = moves
            .iter()
            .map(|(index, _)| now[*index].id.as_ptr().cast())
            .collect();
        let targets: Vec<POINT> = moves
            .iter()
            .map(|(_, to)| self.screen_to_list(*to))
            .collect();
        // SAFETY: Both arrays have `items.len()` elements, and the ID lists
        // they point at live in `now` through the synchronous call.
        unsafe {
            self.view.SelectAndPositionItems(
                items.len() as u32,
                items.as_ptr(),
                Some(targets.as_ptr()),
                SVSI_POSITIONITEM.0 as u32,
            )
        }
    }

    fn icons(&self) -> Vec<Icon> {
        let mut icons = Vec::new();
        // SAFETY: Synchronous COM calls; each ID list the enumerator hands
        // out is read while alive and freed once.
        unsafe {
            let Ok(items) = self.view.Items::<IEnumIDList>(SVGIO_ALLVIEW) else {
                return icons;
            };
            loop {
                let mut pidl = [std::ptr::null_mut::<ITEMIDLIST>()];
                if items.Next(&mut pidl, None).is_err() || pidl[0].is_null() {
                    break;
                }
                let pidl = pidl[0];
                let size = ILGetSize(Some(pidl)) as usize;
                let id = std::slice::from_raw_parts(pidl.cast::<u8>(), size).to_vec();
                if let Ok(at) = self.view.GetItemPosition(pidl) {
                    icons.push(Icon {
                        id,
                        at: self.list_to_screen(at),
                    });
                }
                CoTaskMemFree(Some(pidl.cast()));
            }
        }
        icons
    }

    fn list_to_screen(&self, point: POINT) -> POINT {
        let mut points = [point];
        // SAFETY: Maps one point from the list view to the screen.
        unsafe { MapWindowPoints(Some(self.list), None, &mut points) };
        points[0]
    }

    fn screen_to_list(&self, point: POINT) -> POINT {
        let mut points = [point];
        // SAFETY: Maps one point from the screen to the list view.
        unsafe { MapWindowPoints(None, Some(self.list), &mut points) };
        points[0]
    }
}

/// The desktop's list view. Its host is under Progman, or under a WorkerW
/// once Windows has drawn the wallpaper behind it. Found by class, as asking
/// the view for its window is a call Windows refuses across processes.
fn desktop_list() -> Option<HWND> {
    // SAFETY: Read-only window lookups.
    unsafe {
        let host = FindWindowExW(Some(GetShellWindow()), None, w!("SHELLDLL_DefView"), None)
            .ok()
            .or_else(|| {
                let mut worker = None;
                loop {
                    worker = Some(FindWindowExW(None, worker, w!("WorkerW"), None).ok()?);
                    if let Ok(host) = FindWindowExW(worker, None, w!("SHELLDLL_DefView"), None) {
                        return Some(host);
                    }
                }
            })?;
        FindWindowExW(Some(host), None, w!("SysListView32"), None).ok()
    }
}

/// Where the icons that have a place in `wanted` belong. `names` has one entry
/// for each of `now`, in the same order.
fn remembered(
    now: &[Icon],
    names: &[Option<memory::Named>],
    wanted: &[memory::Named],
) -> Vec<Icon> {
    now.iter()
        .zip(names)
        .filter_map(|(icon, named)| {
            let (name, _) = named.as_ref()?;
            let (_, at) = wanted.iter().find(|(known, _)| known == name)?;
            Some(Icon {
                id: icon.id.clone(),
                at: *at,
            })
        })
        .collect()
}

/// The icons by name, one entry for each: `None` where Windows gives no name.
/// Empty without a desktop folder. Names are worked out here, not in Explorer.
fn named(icons: &[Icon]) -> Vec<Option<memory::Named>> {
    // SAFETY: Each ID list lives in `icons` through its synchronous calls,
    // and `StrRetToStrW` frees what `GetDisplayNameOf` returned.
    unsafe {
        let Ok(folder) = SHGetDesktopFolder() else {
            return Vec::new();
        };
        icons
            .iter()
            .map(|icon| {
                let id = icon.id.as_ptr().cast::<ITEMIDLIST>();
                let mut name = STRRET::default();
                folder
                    .GetDisplayNameOf(id, SHGDN_FORPARSING, &raw mut name)
                    .ok()?;
                let mut text = PWSTR::null();
                StrRetToStrW(&raw mut name, Some(id), &raw mut text).ok()?;
                let named = text.to_string().ok();
                CoTaskMemFree(Some(text.0.cast()));
                Some((named?, icon.at))
            })
            .collect()
    }
}

/// The displays' rectangles, in an order that does not depend on Windows'.
fn screens(displays: &[Display]) -> Vec<RECT> {
    let mut screens: Vec<RECT> = displays.iter().map(|display| display.screen).collect();
    screens.sort_unstable_by_key(|screen| (screen.left, screen.top));
    screens
}

#[derive(Clone, Copy, Debug)]
struct Display {
    screen: RECT,
    work: RECT,
}

/// The icons to move back, as indexes into `now` with their new screen
/// position: those that were on one display in `before` and are on another
/// now. Each goes to its old spot, pushed inside the work area, if icons do
/// not snap to the grid and the spot is free; else to the free grid cell
/// nearest to it. An icon whose display has no free cell left stays where
/// Explorer put it. `spacing` is the main display's.
fn plan(
    before: &[Icon],
    now: &[Icon],
    displays: &[Display],
    spacing: POINT,
    snaps: bool,
) -> Vec<(usize, POINT)> {
    let display_of = |at: POINT| {
        let middle = POINT {
            x: at.x + spacing.x / 2,
            y: at.y + spacing.y / 2,
        };
        displays
            .iter()
            .position(|display| inside(display.screen, middle))
    };
    let mut taken: Vec<POINT> = now.iter().map(|icon| icon.at).collect();
    let mut moves = Vec::new();
    for (index, icon) in now.iter().enumerate() {
        let Some(old) = before.iter().find(|old| old.id == icon.id) else {
            continue;
        };
        let (Some(home), Some(here)) = (display_of(old.at), display_of(icon.at)) else {
            continue;
        };
        if home == here {
            continue;
        }
        let on_home = |icons: &[Icon]| -> Vec<POINT> {
            icons
                .iter()
                .map(|other| other.at)
                .filter(|&at| display_of(at) == Some(home))
                .collect()
        };
        // Explorer's grid on that display now: the cells of the icons still
        // on it. Without any, the old spots keep their own grid.
        let kept = on_home(now);
        let origin = kept.first().copied().unwrap_or(old.at);
        let cell = if snaps {
            let sample = if kept.len() > 1 {
                kept
            } else {
                on_home(before)
            };
            pitch(&sample, spacing)
        } else {
            spacing
        };
        let work = displays[home].work;
        let free = |spot: &POINT| free(&taken, index, *spot, cell);
        let same = (!snaps)
            .then(|| POINT {
                x: old.at.x.min(work.right - cell.x).max(work.left),
                y: old.at.y.min(work.bottom - cell.y).max(work.top),
            })
            .filter(free);
        if let Some(spot) = same.or_else(|| {
            cells(origin, work, cell)
                .filter(free)
                .min_by_key(|spot| distance(*spot, old.at))
        }) {
            taken[index] = spot;
            moves.push((index, spot));
        }
    }
    moves
}

/// Whether no icon but the one at `index` is at `spot`.
fn free(taken: &[POINT], index: usize, spot: POINT, cell: POINT) -> bool {
    taken.iter().enumerate().all(|(other, at)| {
        other == index || (at.x - spot.x).abs() >= cell.x / 2 || (at.y - spot.y).abs() >= cell.y / 2
    })
}

/// The grid's cell size on one display, from the icons on it: each display
/// has its own, by its scale and height, and the Shell only tells the main
/// one's (`spacing`, the answer when the icons do not show it).
fn pitch(icons: &[POINT], spacing: POINT) -> POINT {
    let step = |mut values: Vec<i32>, usual: i32| {
        values.sort_unstable();
        values
            .windows(2)
            .map(|pair| pair[1] - pair[0])
            .filter(|gap| (usual / 2..usual * 2).contains(gap))
            .min()
            .unwrap_or(usual)
    };
    POINT {
        x: step(icons.iter().map(|at| at.x).collect(), spacing.x),
        y: step(icons.iter().map(|at| at.y).collect(), spacing.y),
    }
}

/// Every cell of the grid through `grid` that fits whole inside `work`.
fn cells(grid: POINT, work: RECT, cell: POINT) -> impl Iterator<Item = POINT> {
    let first =
        |start: i32, origin: i32, size: i32| origin + (start - origin).div_euclid(size) * size;
    let left = first(work.left, grid.x, cell.x);
    let top = first(work.top, grid.y, cell.y);
    let columns = (left..work.right).step_by(cell.x as usize);
    columns
        .flat_map(move |x| {
            (top..work.bottom)
                .step_by(cell.y as usize)
                .map(move |y| POINT { x, y })
        })
        .filter(move |spot| {
            spot.x >= work.left
                && spot.y >= work.top
                && spot.x + cell.x <= work.right
                && spot.y + cell.y <= work.bottom
        })
}

/// Whether the icon whose cell starts at `at` is under `strip`: the lower
/// quarter of a cell is left out, as it is usually empty.
fn under(at: POINT, cell: POINT, strip: RECT) -> bool {
    at.x < strip.right
        && at.x + cell.x > strip.left
        && at.y < strip.bottom
        && at.y + cell.y * 3 / 4 > strip.top
}

fn inside(rect: RECT, point: POINT) -> bool {
    point.x >= rect.left && point.x < rect.right && point.y >= rect.top && point.y < rect.bottom
}

fn distance(a: POINT, b: POINT) -> i64 {
    let (x, y) = (i64::from(a.x - b.x), i64::from(a.y - b.y));
    x * x + y * y
}

#[cfg(test)]
mod tests;
