//! Startup, shutdown, taskbar takeover, updates and the message loop.

use std::{
    collections::HashMap,
    env,
    sync::atomic::Ordering,
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use muelle_core::{attention::Attention, spring::Spring};
use muelle_shell::{
    appbar::AppBar,
    power, power_mode,
    recycle_bin::BinWatch,
    status,
    system::downloads_folder,
    taskbar,
    tracker::{self, WindowTracker},
};
use windows::{
    UI::Composition::Desktop::DesktopWindowTarget,
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        Graphics::Dwm::DwmFlush,
        System::{
            Console::{CTRL_C_EVENT, SetConsoleCtrlHandler},
            LibraryLoader::GetModuleHandleW,
            Ole::{IDropTarget, OleInitialize, RegisterDragDrop, RevokeDragDrop},
            RemoteDesktop::{
                NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification,
                WTSUnRegisterSessionNotification,
            },
            WinRT::Composition::ICompositorDesktopInterop,
        },
        UI::{
            Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent},
            Input::KeyboardAndMouse::{GetAsyncKeyState, VK_MENU, VK_TAB},
            WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
                EVENT_OBJECT_CLOAKED, EVENT_OBJECT_CREATE, EVENT_OBJECT_LOCATIONCHANGE,
                EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MOVESIZEEND,
                FindWindowW, GetMessageW, IDC_ARROW, KillTimer, LoadCursorW, MSG, PM_REMOVE,
                PeekMessageW, PostMessageW, RegisterClassW, RegisterShellHookWindow,
                RegisterWindowMessageW, SetTimer, TranslateMessage, WINDOW_EX_STYLE,
                WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_CLOSE, WM_QUIT, WNDCLASSW,
                WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
                WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
            },
        },
    },
    core::{BOOL, Interface, w},
};

use crate::{assets::Visuals, drop::DropTarget, gfx::Gfx, strings, thumbnails::Thumbnails};

use super::{
    APP, APPBAR_CALLBACK, ASSETS_READY, App, BIN_CHANGED, CLOAK_HOOK, CONFIG_CHANGED, DROP_WINDOW,
    FOREGROUND_HOOK, GUARD_READY_WAIT, HOVER_OMEGA, LAST_FRONT, LATE_STARTUP_DELAY_MS,
    LATE_STARTUP_TIMER, LAUNCH_BOUNCE_LIMIT, LOCATION_HOOK, MAIN_WINDOW, MAX_SNAPSHOTS,
    MENU_BAR_START, MINIMIZE_HOOK, MOVESIZE_HOOK, Outside, PINS_CHANGED, PreviewOrder, SHELL_HOOK,
    SHOW_HOOK, STRIP_HELD, STRIP_MAX_REPAIRS, SYNC_DELAY_MS, SYNC_TIMER, TASKBAR_CREATED,
    TASKBAR_DELAY_MS, TASKBAR_MAX_ATTEMPTS, TASKBAR_PREFS_CHANGED, TASKBAR_TAKEN, TASKBAR_TIMER,
    UPDATE_AFTER_START, UPDATE_EVERY, UPDATE_RETRY, UPDATE_TIMER, VISUAL_WINDOW_CLASS,
    WINDOW_CLASS,
    events::{on_win_event, wndproc},
    feedback::query_bin_in_background,
    millis,
    preferences::load_settings,
    with_app, with_app_then,
};

pub fn request_quit() {
    // SAFETY: Searches for the window and posts a message with no associated data.
    unsafe {
        if let Ok(hwnd) = FindWindowW(WINDOW_CLASS, None) {
            let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}

pub(super) unsafe extern "system" fn on_console_ctrl(event: u32) -> BOOL {
    let hwnd = MAIN_WINDOW.load(Ordering::Relaxed);
    if event == CTRL_C_EVENT && hwnd != 0 {
        // SAFETY: Only a message is sent; if the window no longer exists, the call has no effect.
        unsafe {
            let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
        return true.into();
    }
    false.into()
}

pub(super) fn main_window() -> HWND {
    HWND(MAIN_WINDOW.load(Ordering::Relaxed) as *mut _)
}

unsafe extern "system" fn visual_window_proc(
    hwnd: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
) -> LRESULT {
    // SAFETY: Forwards messages for the click-through visual surface to Win32 default handling.
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

/// Creates a fresh click-through composition HWND and binds its host backdrop
/// BEFORE attaching `DesktopWindowTarget`. Safe on both Windows 11 and
/// Windows 10 (1903+), where `SetWindowCompositionAttribute` must only run on
/// a brand-new window that has never had a composition target attached.
pub(super) fn create_visual_surface(
    gfx: &Gfx,
    recovery: bool,
) -> Result<(HWND, DesktopWindowTarget)> {
    // SAFETY: Standard Win32 class registration and window creation on the UI
    // thread; on target failure, the new window is destroyed before returning.
    unsafe {
        let instance = GetModuleHandleW(None)?;
        // Registering an already-registered class fails harmlessly.
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(visual_window_proc),
            hInstance: instance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: VISUAL_WINDOW_CLASS,
            ..Default::default()
        });
        let style = WS_EX_NOREDIRECTIONBITMAP
            | WS_EX_TOPMOST
            | WS_EX_TOOLWINDOW
            | WS_EX_NOACTIVATE
            | WS_EX_LAYERED
            | WS_EX_TRANSPARENT;
        let visual = CreateWindowExW(
            style,
            VISUAL_WINDOW_CLASS,
            w!("Muelle"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        // Without this, the system backdrop brush appears black. Windows 11
        // uses `DWMWA_USE_HOSTBACKDROPBRUSH`; Windows 10 (1903+) uses
        // `SetWindowCompositionAttribute`. Failures fall back to solid glass
        // via `system::transparency_enabled`, so the return value is ignored.
        let _ = if recovery {
            muelle_shell::system::enable_host_backdrop_for_recovery(visual.0 as isize)
        } else {
            muelle_shell::system::enable_host_backdrop(visual.0 as isize)
        };
        muelle_shell::system::set_window_transitions(visual.0 as isize, false);
        let target = match gfx
            .compositor
            .cast::<ICompositorDesktopInterop>()?
            .CreateDesktopWindowTarget(visual, true)
        {
            Ok(target) => target,
            Err(error) => {
                let _ = DestroyWindow(visual);
                return Err(error.into());
            }
        };
        Ok((visual, target))
    }
}

/// `true` if the dock already lists the window `hwnd`.
pub(super) fn is_tracked(hwnd: isize) -> bool {
    APP.with(|cell| {
        cell.try_borrow().is_ok_and(|app| {
            app.as_ref()
                .is_some_and(|app| app.windows.iter().any(|window| window.hwnd == hwnd))
        })
    })
}

pub(super) fn is_animating() -> bool {
    APP.with_borrow(|app| app.as_ref().is_some_and(App::is_animating))
}

/// Longest wait at shutdown for Explorer to take back every screen edge.
const RELEASE_WAIT: std::time::Duration = std::time::Duration::from_secs(5);
/// Longest wait at shutdown for the taskbar to come back. Past it this thread
/// still waits, but no longer answers Explorer, which then waits out its
/// timeout for this hung thread on each message.
const GIVE_BACK_WAIT: std::time::Duration = std::time::Duration::from_secs(20);

/// Set once the taskbar was given back during shutdown, so `main` does not
/// give it back a second time.
static TASKBAR_GIVEN_BACK: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Whether shutdown already gave the taskbar back.
pub(crate) fn taskbar_given_back() -> bool {
    TASKBAR_GIVEN_BACK.load(Ordering::Acquire)
}

/// Answers messages other threads send to this thread's windows until `done`
/// or `deadline`. Each change Explorer makes at shutdown (an edge released,
/// the taskbar shown) is announced to every window and waits for them to
/// answer; once the message loop has ended nothing answered, and each step
/// waited out Explorer's timeout for a hung window: 14-17 s to quit.
/// Only sent messages are handled: no posted message runs app code here.
fn answer_sent_messages(done: impl Fn() -> bool, deadline: Instant) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        MsgWaitForMultipleObjects, PM_NOREMOVE, PM_QS_SENDMESSAGE, QS_SENDMESSAGE,
    };
    let mut msg = MSG::default();
    while !done() {
        if Instant::now() >= deadline {
            return false;
        }
        // SAFETY: Waits on and peeks this thread's own queue; peeking with
        // PM_QS_SENDMESSAGE only answers messages other threads send.
        unsafe {
            let _ = MsgWaitForMultipleObjects(None, false, 20, QS_SENDMESSAGE);
            let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE | PM_QS_SENDMESSAGE);
        }
    }
    true
}

/// Gives every reserved screen edge back at once. Explorer takes them back
/// one after another; removed one by one as their windows were destroyed,
/// the six edges of a two-display setup took 11 s.
fn release_screen_edges() {
    muelle_shell::appbar::release_all();
    let released = answer_sent_messages(
        || muelle_shell::appbar::held() == 0,
        Instant::now() + RELEASE_WAIT,
    );
    if !released {
        let left = muelle_shell::appbar::held();
        muelle_shell::log::line(&format!(
            "cierre: {left} bordes de pantalla sin liberar tras 5 s"
        ));
    }
}

/// Waits for `worker` without ever leaving Explorer unanswered: a plain join
/// after the deadline would hold up the very call the worker is waiting on.
fn finish<T>(worker: thread::JoinHandle<T>, name: &str, wait: std::time::Duration) {
    if !answer_sent_messages(|| worker.is_finished(), Instant::now() + wait) {
        muelle_shell::log::line(&format!("cierre: {name} sigue tras {} s", wait.as_secs()));
        while !answer_sent_messages(|| worker.is_finished(), Instant::now() + wait) {}
    }
    let _ = worker.join();
}

/// Lets the taskbar takeover finish, then gives the taskbar back, on another
/// thread while this one answers Explorer.
fn give_back_taskbar() {
    let worker = APP.with_borrow_mut(|app| app.as_mut().and_then(|app| app.taskbar_worker.take()));
    if let Some(worker) = worker {
        finish(worker, "toma de la barra de tareas", RELEASE_WAIT);
    }
    let giving = thread::Builder::new()
        .name("muelle-taskbar-exit".into())
        .spawn(muelle_shell::taskbar::give_back_on_exit);
    match giving {
        Ok(giving) => finish(giving, "devolución de la barra de tareas", GIVE_BACK_WAIT),
        Err(_) => muelle_shell::taskbar::give_back_on_exit(),
    }
    TASKBAR_GIVEN_BACK.store(true, Ordering::Release);
}

/// Main loop. Sleeps while idle (0% CPU) and advances one frame per display
/// refresh while an animation is running.
///
/// Outside animations, the thread uses EcoQoS because remaining work (window
/// tracking and recomposition) is not time-sensitive.
pub(super) fn message_loop() {
    let mut msg = MSG::default();
    let mut was_animating = None;
    unsafe {
        loop {
            let animating = is_animating();
            if was_animating != Some(animating) {
                power::set_thread_efficiency(!animating);
                if was_animating == Some(true) {
                    with_app("recorte de memoria", |app| {
                        app.schedule_trim();
                        Ok(())
                    });
                }
                was_animating = Some(animating);
            }
            if animating {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    if msg.message == WM_QUIT {
                        return;
                    }
                    let _ = TranslateMessage(&msg);
                    let t = Instant::now();
                    set_activity(2, msg.message);
                    DispatchMessageW(&msg);
                    slow_probe("dispatch(anim)", t, Some(&msg));
                }
                let t = Instant::now();
                set_activity(3, 0);
                with_app_then("animación", App::tick);
                slow_probe("tick", t, None);
                // Wait for the next refresh to pace animation without timers.
                let t = Instant::now();
                set_activity(4, 0);
                let _ = DwmFlush();
                slow_probe("DwmFlush", t, None);
                set_activity(0, 0);
            } else {
                set_activity(1, 0);
                let status = GetMessageW(&mut msg, None, 0, 0);
                if status.0 <= 0 {
                    if status.0 < 0 {
                        eprintln!("muelle: error al leer la cola de mensajes de Windows");
                    }
                    return;
                }
                let _ = TranslateMessage(&msg);
                let t = Instant::now();
                set_activity(2, msg.message);
                DispatchMessageW(&msg);
                slow_probe("dispatch", t, Some(&msg));
                set_activity(0, 0);
            }
        }
    }
}

/// Probe: what the UI thread is doing, for the heartbeat thread: kind << 32 | message.
/// Kinds: 0 between steps, 1 waiting in GetMessage, 2 dispatching, 3 animation
/// tick, 4 DwmFlush, 5 a sent message.
pub(super) static ACTIVITY: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Tick of the last heartbeat the UI thread answered.
pub(super) static ANSWERED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

fn set_activity(kind: u64, message: u32) {
    ACTIVITY.store(kind << 32 | u64::from(message), Ordering::Relaxed);
}

fn describe_activity() -> String {
    let value = ACTIVITY.load(Ordering::Relaxed);
    let kind = match value >> 32 {
        0 => "between",
        1 => "GetMessage",
        2 => "dispatch",
        3 => "tick",
        4 => "DwmFlush",
        5 => "sent",
        _ => "?",
    };
    format!("{kind} 0x{:X}", value & 0xFFFF_FFFF)
}

/// Probe: logs `what` if it took 50 ms or more, with the message's window class.
fn slow_probe(what: &str, started: Instant, msg: Option<&MSG>) {
    let ms = started.elapsed().as_millis();
    if ms < 50 {
        return;
    }
    let detail = msg.map_or_else(String::new, |m| {
        format!(
            " msg=0x{:X} w={} class={}",
            m.message,
            m.wParam.0,
            class_of(m.hwnd)
        )
    });
    probe(&format!("SLOW {what} {ms} ms{detail}"));
}

fn class_of(hwnd: HWND) -> String {
    let mut name = [0u16; 64];
    // SAFETY: Reads a window's class name into a local buffer.
    let n = unsafe { windows::Win32::UI::WindowsAndMessaging::GetClassNameW(hwnd, &mut name) };
    String::from_utf16_lossy(&name[..n.max(0) as usize])
}

thread_local! {
    static SENT: std::cell::RefCell<Vec<Instant>> = const { std::cell::RefCell::new(Vec::new()) };
    static PREVIOUS: std::cell::RefCell<Vec<u64>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Probe: times messages sent to this thread's windows (including those
/// another thread or process sends, which never pass through the loop).
pub(super) fn install_sent_probe() {
    use windows::Win32::{
        System::Threading::GetCurrentThreadId,
        UI::WindowsAndMessaging::{
            CWPRETSTRUCT, CallNextHookEx, SetWindowsHookExW, WH_CALLWNDPROC, WH_CALLWNDPROCRET,
        },
    };
    unsafe extern "system" fn before(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
        SENT.with(|s| s.borrow_mut().push(Instant::now()));
        PREVIOUS.with(|p| p.borrow_mut().push(ACTIVITY.load(Ordering::Relaxed)));
        // SAFETY: lParam of WH_CALLWNDPROC is a CWPSTRUCT.
        let info = unsafe { &*(l.0 as *const windows::Win32::UI::WindowsAndMessaging::CWPSTRUCT) };
        set_activity(5, info.message);
        unsafe { CallNextHookEx(None, code, w, l) }
    }
    unsafe extern "system" fn after(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
        if let Some(previous) = PREVIOUS.with(|p| p.borrow_mut().pop()) {
            ACTIVITY.store(previous, Ordering::Relaxed);
        }
        if let Some(t) = SENT.with(|s| s.borrow_mut().pop()) {
            let ms = t.elapsed().as_millis();
            if ms >= 50 {
                // SAFETY: lParam of WH_CALLWNDPROCRET is a CWPRETSTRUCT.
                let info = unsafe { &*(l.0 as *const CWPRETSTRUCT) };
                probe(&format!(
                    "SLOW sent {ms} ms msg=0x{:X} w={} class={}",
                    info.message,
                    info.wParam.0,
                    class_of(info.hwnd)
                ));
            }
        }
        unsafe { CallNextHookEx(None, code, w, l) }
    }
    // SAFETY: Thread-local hooks on this thread with procedures in this module.
    unsafe {
        let thread = GetCurrentThreadId();
        let _ = SetWindowsHookExW(WH_CALLWNDPROC, Some(before), None, thread);
        let _ = SetWindowsHookExW(WH_CALLWNDPROCRET, Some(after), None, thread);
    }
}

static GATE_OPENED: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
/// When the last work-area change reached the Dock, in ms since `PROBE_T0`.
static LAST_WORK_AREA_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
const REVEAL_CHECK_MS: u32 = 100;
/// The reveal waits at least this long after the gate opens: the first
/// work-area change can take that long to reach the Dock.
const REVEAL_MIN_WAIT: std::time::Duration = std::time::Duration::from_millis(1500);
/// ...until no work-area change has arrived for this long...
const REVEAL_QUIET: std::time::Duration = std::time::Duration::from_millis(500);
/// Without the gate ever opening, the reveal comes this long after startup.
const REVEAL_WITHOUT_GATE: std::time::Duration = std::time::Duration::from_secs(12);
/// ...but never longer than this.
const REVEAL_MAX_WAIT: std::time::Duration = std::time::Duration::from_secs(6);

pub(super) fn note_work_area_change() {
    if let Some(t0) = PROBE_T0.get() {
        LAST_WORK_AREA_MS.store(t0.elapsed().as_millis() as u64, Ordering::Relaxed);
    }
}

/// Shows the windows `REVEAL_MAX_WAIT` from now if they still are not.
///
/// The timer that reveals them cannot be counted on for that: Windows sends
/// each work-area change to every window here, and those come before any
/// timer. On a PC where each took 0.1-0.5 s to answer, the Dock stayed out of
/// view for 15-21 s.
fn reveal_at_the_latest() {
    let started = thread::Builder::new()
        .name("muelle-reveal".into())
        .spawn(|| {
            thread::sleep(REVEAL_MAX_WAIT);
            if super::startup_hidden() {
                super::startup_uncloak();
                probe("REVEAL at the latest: the message loop is busy");
            }
        });
    if let Err(error) = started {
        // The timer still does it, if later.
        muelle_shell::log::line(&format!("inicio: sin límite para aparecer: {error}"));
    }
}

impl App {
    /// See `STARTUP_HIDDEN`: shows the Dock, the menu bar, their copies and
    /// cards once the work-area changes of startup have settled.
    pub(super) fn reveal_when_settled(&mut self) -> Result<()> {
        if !super::startup_hidden() {
            // SAFETY: Our own timer on our own window.
            unsafe {
                let _ = KillTimer(Some(self.input), super::REVEAL_TIMER);
            }
            return Ok(());
        }
        let Some(t0) = PROBE_T0.get() else {
            return Ok(());
        };
        // Armed at startup too, in case the menu bar never finishes starting.
        let Some(opened) = GATE_OPENED.get() else {
            if t0.elapsed() >= REVEAL_WITHOUT_GATE {
                return self.reveal(t0.elapsed(), std::time::Duration::ZERO);
            }
            return Ok(());
        };
        let waited = opened.elapsed();
        let since_change = t0
            .elapsed()
            .saturating_sub(std::time::Duration::from_millis(
                LAST_WORK_AREA_MS.load(Ordering::Relaxed),
            ));
        let settled = waited >= REVEAL_MIN_WAIT && since_change >= REVEAL_QUIET;
        if !settled && waited < REVEAL_MAX_WAIT {
            return Ok(());
        }
        self.reveal(waited, since_change)
    }

    fn reveal(
        &mut self,
        waited: std::time::Duration,
        since_change: std::time::Duration,
    ) -> Result<()> {
        // SAFETY: Our own timer on our own window.
        unsafe {
            let _ = KillTimer(Some(self.input), super::REVEAL_TIMER);
        }
        super::startup_uncloak();
        probe(&format!(
            "REVEAL after {} ms (last work-area change {} ms ago)",
            waited.as_millis(),
            since_change.as_millis()
        ));
        probe("REVEAL done");
        Ok(())
    }
}

static PROBE_T0: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
static MENU_BAR_STARTED: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
/// Probe message: see the heartbeat thread in `run`.
pub(super) const HEARTBEAT: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 250;
/// Set while startup's first menu bar step runs, so that the copies on the
/// other displays wait for the following steps.
pub(super) static MENU_BAR_STAGED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
const MENU_BAR_LAST_STEP: usize = usize::MAX;

/// Timing probe usable from anywhere in the crate: logs ms since `run` began.
pub(crate) fn probe(label: &str) {
    if let Some(t0) = PROBE_T0.get() {
        muelle_shell::log::line(&format!("[t] +{} ms   . {label}", t0.elapsed().as_millis()));
    }
}

pub fn run() -> Result<()> {
    let startup = Instant::now();
    let _ = PROBE_T0.set(startup);
    super::STARTUP_HIDDEN.store(true, Ordering::Relaxed);
    install_sent_probe();
    // Timing probe: logs elapsed ms since startup at each labelled step.
    let lap = |label: &str| {
        muelle_shell::log::line(&format!(
            "[t] +{} ms {label}",
            startup.elapsed().as_millis()
        ));
    };
    muelle_shell::log::line(concat!("inicio, versión ", env!("CARGO_PKG_VERSION")));
    // Reading the settings (0.8 s from a cold disk at sign-in) overlaps with
    // starting the graphics (2 s cold), which does not need them.
    let settings = thread::Builder::new()
        .name("muelle-settings".into())
        .spawn(load_settings);
    // Coarse, asynchronous checkpoints run only at startup. Native failures
    // need a last-known phase; Rust error handling cannot catch an access violation.
    muelle_shell::log::line("inicio: gráficos y compositor");
    let gfx = Gfx::new()?.with_error_handler(crate::recovery::graphics_error);
    lap("Gfx::new done");
    muelle_shell::log::line("inicio: ventanas y destino de composición");
    // SAFETY: The thread is already a single-threaded COM apartment (see
    // `main`); OLE adds drag and drop on top of it and is released at the end.
    unsafe { OleInitialize(None).context("inicio: inicializar OLE")? };
    lap("OleInitialize done");
    power_mode::restore_saver();
    // Copies left on the shelf by a dock that did not quit cleanly.
    crate::shelf::reset();

    unsafe {
        let instance = GetModuleHandleW(None)?;
        let class = WINDOW_CLASS;
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: class,
            ..Default::default()
        });

        let base = WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        lap("RegisterClassW done");
        let input = CreateWindowExW(
            base | WINDOW_EX_STYLE::default(),
            class,
            w!("Muelle"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        lap("input window created");
        let (visual, target) = create_visual_surface(&gfx, false)?;
        lap("create_visual_surface done");

        muelle_shell::log::line("inicio: configuración y servicios de Windows");
        let (config, roster) = match settings.map(thread::JoinHandle::join) {
            Ok(Ok(loaded)) => loaded,
            _ => load_settings(),
        };
        lap("config loaded");
        strings::set_language(config.language);
        crate::mascot::custom::set(config.mascot_design.as_ref());
        crate::appearance::set(config.appearance);
        crate::appearance::set_menu_bar(config.menu_bar_appearance);
        lap("roster_from done");
        let auto_hide = config.auto_hide;
        let slide_omega = config.dock_auto_hide_speed.omega();
        // Resolve before the first composition, so a fixed secondary display
        // never flashes the Dock on the primary during startup.
        let dock_display = config
            .dock_monitor
            .as_deref()
            .and_then(|id| {
                let displays = muelle_shell::system::displays::connected();
                muelle_shell::system::displays::selected(&displays, id)
                    .or_else(muelle_shell::system::primary_monitor)
            })
            .map(|monitor| monitor.screen);
        lap("dock_display resolved");
        let probe_appbar = AppBar::register_background(input, APPBAR_CALLBACK);
        lap("AppBar::register done");
        let probe_icons = Visuals::new(input, ASSETS_READY)?;
        lap("Visuals::new done");
        let probe_bin = BinWatch::register(input, BIN_CHANGED);
        lap("BinWatch::register done");
        let probe_saver = power::SaverWatch::new(input.0 as isize);
        lap("SaverWatch::new done");
        let probe_pin = muelle_shell::pins::watch(input.0 as isize, PINS_CHANGED);
        lap("pins::watch done");
        let probe_badge = status::watch_taskbar_settings(input.0 as isize, TASKBAR_PREFS_CHANGED);
        lap("watch_taskbar_settings done");
        let probe_att = status::taskbar_badges_enabled();
        lap("taskbar_badges_enabled done");
        let probe_dl = downloads_folder();
        lap("downloads_folder done");
        let probe_thumbs = Thumbnails::new(visual);
        lap("Thumbnails::new done");
        let mut app = App {
            visual,
            owns_visual: true,
            input,
            gfx,
            target,
            appbar: probe_appbar,
            taskbar_worker: None,
            taskbar_retry: false,
            taskbar_attempts: 0,
            taskbar_repaired: None,
            strip_repairs: 0,
            edge_free: false,
            fullscreen: false,
            behind_lock_screen: false,
            bar_behind_lock_screen: false,
            bar_win10_recovered: false,
            desktop_date: None,
            smart_hidden: false,
            peek_until: None,
            moving_since: None,
            roster,
            tracker: WindowTracker::default(),
            windows: Vec::new(),
            display_apps: crate::app::display_apps::DisplayApps::default(),
            preview_order: PreviewOrder::default(),
            last_rects: HashMap::new(),
            entries: Vec::new(),
            icons: probe_icons,
            downloads: probe_dl,
            bin_full: false,
            bin_watch: probe_bin,
            _saver_watch: probe_saver,
            app_watches: super::pin_sync::watch_installs(input.0 as isize),
            pin_watch: probe_pin,
            badge_watch: probe_badge,
            attention: Attention::default(),
            attention_enabled: probe_att,
            app_badges: None,
            tray_apps: None,
            quiet: None,
            badge_counts: HashMap::new(),
            assets: HashMap::new(),
            assets_for: None,
            tiles_for: None,
            glyphs: HashMap::new(),
            placeholder: None,
            remove_label: None,
            config,
            slide: Spring::at(if auto_hide { 1.0 } else { 0.0 }, slide_omega),
            press: None,
            drag: None,
            incoming: Vec::new(),
            incoming_pin: None,
            incoming_folder: None,
            drag_over: false,
            drop_on: Default::default(),
            spring: None,
            spring_opened_group: false,
            switching: false,
            switch_started: Instant::now(),
            switch_ended: None,
            launched: Instant::now(),
            update_tried: None,
            follow: None,
            pointed: false,
            pending_drop: None,
            pending_created: Vec::new(),
            bounces: HashMap::new(),
            minimized: Vec::new(),
            thumbnails: probe_thumbs,
            flights: Vec::new(),
            snapshots: Vec::new(),
            menubar: None,
            dock_mirrors: Vec::new(),
            desktop_corner: None,
            edge_watch: None,
            dock_display,
            display_ids: Vec::new(),
            followed_display: None,
            names: HashMap::new(),
            calmed: Vec::new(),
            ordinary: Vec::new(),
            started: false,
            stage: None,
            backdrop_startup: super::backdrops::StartupRecovery::default(),
            recent_dedup: super::recent_dedup::RecentDedup::default(),
            hovering: false,
            hovered: None,
            preview_candidate: None,
            preview: None,
            preview_on: Default::default(),
            jump_lists: crate::jump_lists::JumpLists::default(),
            group_view: None,
            group_was_open: None,
            folder_stack: None,
            folder_stack_was_open: None,
            ghost: None,
            menu_open: false,
            start_open: false,
            win_key: None,
            mascot: None,
            companion: super::companion::State::default(),
            weather: super::weather::State::default(),
            calendar: super::calendar::State::default(),
            clock: super::clock::State::default(),
            dock_media: super::dock_media::State::default(),
            dock_usage: super::dock_usage::State::default(),
            dock_shelf: super::dock_shelf::State::default(),
            dock_quote: super::dock_quote::State::default(),
            dock_accessories: super::dock_accessories::State::default(),
            focus: None,
            dock_moments: super::dock_moments::State::default(),
            postcards: super::postcards::State::default(),
            popup_screen: None,
            dock_monitor: super::dock_monitor::State::default(),
            dock_status: super::dock_status::State::default(),
            // Initial registration notifications establish the baseline after
            // the queue starts, without playing a startup charging/saver act.
            power_seen: None,
            charging_shown: None,
            moments: crate::moments::Moments::default(),
            welcome_tries: 0,
            cursor: 0.0,
            amount: Spring::at(0.0, HOVER_OMEGA),
            last_frame: Instant::now(),
        };
        let _ = TASKBAR_CREATED.set(RegisterWindowMessageW(w!("TaskbarCreated")));
        let _ = CONFIG_CHANGED.set(RegisterWindowMessageW(
            muelle_shell::dock_link::CONFIG_CHANGED,
        ));
        MAIN_WINDOW.store(input.0 as isize, Ordering::Relaxed);
        // The dock inherits the "ignore Ctrl+C" attribute from its parent
        // (some tools enable it), so clear it to ensure Ctrl+C is handled.
        let _ = SetConsoleCtrlHandler(None, false);
        let _ = SetConsoleCtrlHandler(Some(on_console_ctrl), true);

        // Replace any broken `shell:AppsFolder\Microsoft.Windows.Explorer` pin
        // imported before File Explorer was excluded from targetless shortcuts.
        app.migrate_legacy_explorer_pin();
        lap("App struct built");
        muelle_shell::log::line("inicio: composición inicial del Dock");
        app.sync().context("inicio: componer el Dock")?;
        lap("sync done");
        // `sync` recomposes only when the list changes; run it unconditionally at startup.
        if app.stage.is_none() {
            app.refresh()?;
        }
        lap("refresh done");
        // Hide the Windows taskbar as soon as the dock exists, in the
        // background: it is a synchronous Explorer call (50-500 ms, longer
        // while Explorer itself starts at sign-in).
        app.request_taskbar(false)
            .context("inicio: ocultar la barra de Windows")?;
        lap("request_taskbar done");
        // The menu bar waits until the dock's first frame is on screen. It
        // takes ~150 ms warm, but 2-5 s at sign-in while Explorer starts (its
        // strip is reserved through Explorer), and composition cannot show
        // anything until the message loop runs. See `start_menu_bar`.
        if let Err(error) = app.on_commit(MENU_BAR_START) {
            muelle_shell::log::line(&format!("inicio: primer fotograma del Dock: {error:#}"));
            app.start_menu_bar(0)?;
        }
        lap("menu bar start scheduled");

        // The shell notifies this window when a window is created, closed,
        // activated, or requests attention.
        muelle_shell::log::line("inicio: eventos y arrastrar/soltar");
        let _ = SHELL_HOOK.set(RegisterWindowMessageW(w!("SHELLHOOK")));
        RegisterShellHookWindow(input)
            .ok()
            .context("inicio: registrar eventos del shell")?;
        // Delivered through this thread's message loop; no code runs in other processes.
        let minimize_hook = SetWinEventHook(
            EVENT_SYSTEM_MINIMIZESTART,
            EVENT_SYSTEM_MINIMIZEEND,
            None,
            Some(on_win_event),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        );
        MINIMIZE_HOOK.store(minimize_hook.0 as isize, Ordering::Relaxed);
        // Switching virtual desktops hides (cloaks) the windows of the one
        // left and shows those of the one entered, and no shell hook says so.
        let cloak_hook = SetWinEventHook(
            EVENT_OBJECT_CLOAKED,
            EVENT_OBJECT_UNCLOAKED,
            None,
            Some(on_win_event),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        );
        CLOAK_HOOK.store(cloak_hook.0 as isize, Ordering::Relaxed);
        // Alt+Tab: the switcher coming to the front. One event per window
        // switch, so it costs nothing while the user works in one app.
        let foreground_hook = SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(on_win_event),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        );
        FOREGROUND_HOOK.store(foreground_hook.0 as isize, Ordering::Relaxed);
        let location_hook = SetWinEventHook(
            EVENT_OBJECT_LOCATIONCHANGE,
            EVENT_OBJECT_LOCATIONCHANGE,
            None,
            Some(on_win_event),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        );
        LOCATION_HOOK.store(location_hook.0 as isize, Ordering::Relaxed);
        let movesize_hook = SetWinEventHook(
            EVENT_SYSTEM_MOVESIZEEND,
            EVENT_SYSTEM_MOVESIZEEND,
            None,
            Some(on_win_event),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        );
        MOVESIZE_HOOK.store(movesize_hook.0 as isize, Ordering::Relaxed);
        // The hidden-icons flyout as soon as Windows creates or shows it,
        // before it draws at the bottom of the screen (see
        // `launcher::follow_hidden_icons`), and EVENT_OBJECT_DESTROY, for
        // the apps that quit from the notification area. The range
        // runs to EVENT_OBJECT_NAMECHANGE: Explorer reuses its tooltip
        // window across hovers, changing its text (and place) without a
        // fresh SHOW (issue #258).
        let show_hook = SetWinEventHook(
            EVENT_OBJECT_CREATE,
            EVENT_OBJECT_NAMECHANGE,
            None,
            Some(on_win_event),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        );
        SHOW_HOOK.store(show_hook.0 as isize, Ordering::Relaxed);
        LAST_FRONT.store(tracker::foreground_window(), Ordering::Relaxed);
        let target: IDropTarget = DropTarget::new(input).into();
        RegisterDragDrop(input, &target).context("inicio: registrar arrastrar/soltar")?;
        DROP_WINDOW.store(input.0 as isize, Ordering::Relaxed);

        lap("hooks + drag/drop registered");
        app.schedule_backdrop_recovery();
        app.schedule_update();
        lap("schedule_update done");
        // The search worker, break timer and taskband overlay cost about 2 s
        // together and nothing on screen depends on them: they run once the
        // message loop is up and the Dock can already answer the pointer.
        SetTimer(Some(input), LATE_STARTUP_TIMER, LATE_STARTUP_DELAY_MS, None);
        SetTimer(Some(input), super::REVEAL_TIMER, REVEAL_CHECK_MS, None);
        // Probe: pings the message loop every 50 ms for a minute.
        {
            let window = input.0 as isize;
            let _ = thread::Builder::new()
                .name("muelle-heartbeat".into())
                .spawn(move || {
                    ANSWERED.store(
                        windows::Win32::System::SystemInformation::GetTickCount(),
                        Ordering::Relaxed,
                    );
                    for _ in 0..1200 {
                        thread::sleep(std::time::Duration::from_millis(50));
                        let tick = windows::Win32::System::SystemInformation::GetTickCount();
                        let late = tick.wrapping_sub(ANSWERED.load(Ordering::Relaxed));
                        if (200..60_000).contains(&late) {
                            probe(&format!("BUSY {late} ms in {}", describe_activity()));
                        }
                        let _ = PostMessageW(
                            Some(HWND(window as *mut _)),
                            HEARTBEAT,
                            WPARAM(0),
                            LPARAM(tick as isize),
                        );
                    }
                });
        }
        lap("late startup scheduled");
        // The day's greeting, or a new version's celebration; and again
        // after an unlock (see `on_session_change`).
        app.arm_welcome();
        // Pins and unpins made on the Windows taskbar, and apps uninstalled,
        // while Muelle was closed.
        app.read_pins();
        let _ = WTSRegisterSessionNotification(input, NOTIFY_FOR_THIS_SESSION);
        APP.set(Some(app));
    }

    query_bin_in_background();

    muelle_shell::log::line(&format!(
        "interfaz inicializada en {} ms desde app::run; comienza el bucle de mensajes",
        startup.elapsed().as_millis()
    ));
    message_loop();
    // The taskbar first: after the edges are released Explorer is busy
    // settling them for about 10 s, and showing the taskbar waited for that.
    give_back_taskbar();
    release_screen_edges();
    power_mode::restore_saver();
    muelle_shell::screen::release_capture_cache();
    // The taskbar's overlay calls go back to Explorer.
    crate::overlays::stop();
    // SAFETY: The drop target was registered on this window in this thread.
    unsafe {
        let _ = RevokeDragDrop(HWND(DROP_WINDOW.load(Ordering::Relaxed) as *mut _));
        let _ =
            WTSUnRegisterSessionNotification(HWND(DROP_WINDOW.load(Ordering::Relaxed) as *mut _));
        for hook in [
            &MINIMIZE_HOOK,
            &CLOAK_HOOK,
            &FOREGROUND_HOOK,
            &LOCATION_HOOK,
            &MOVESIZE_HOOK,
            &SHOW_HOOK,
        ] {
            let _ = UnhookWinEvent(HWINEVENTHOOK(hook.load(Ordering::Relaxed) as *mut _));
        }
    }
    // Out of the other programs before the dock is gone.
    crate::minimize_hook::stop();
    // Start opened on another display goes back where Windows keeps it.
    muelle_shell::launcher::restore_start_menu();
    // Other apps' windows get their system transitions back.
    APP.with_borrow_mut(|app| {
        if let Some(app) = app.as_mut() {
            app.restore_transitions();
        }
    });
    // The shelf empties when the dock quits.
    crate::shelf::clear();
    // The app's own windows, threads and handles are left to Windows, which
    // reclaims them when the process ends. Destroyed here, each window waited
    // on Explorer, still busy with the edges just released: 9 s more to quit.
    // Nothing the app owns outlives the process: its helper processes end
    // with it, and settings are saved as they change.
    if let Some(app) = APP.take() {
        std::mem::forget(app);
    }
    Ok(())
}

impl App {
    /// Aims the update timer at the next look: a day after the last one,
    /// which survives restarts, and never sooner than two minutes after the
    /// dock starts. So the dock wakes for it once a day, not on a schedule.
    pub(super) fn schedule_update(&self) {
        // SAFETY: Timers on our own window; setting one again replaces it.
        unsafe {
            if !self.config.check_updates || !self.config.auto_update {
                let _ = KillTimer(Some(self.input), UPDATE_TIMER);
                return;
            }
            // Also counted from the last try in this session: if the date
            // could not be saved, the registry would call it due again at
            // once, and the dock would start one update after another.
            let since_try = self
                .update_tried
                .map_or(std::time::Duration::ZERO, |tried| {
                    UPDATE_EVERY.saturating_sub(tried.elapsed())
                });
            let wait = muelle_shell::updates::due_in(UPDATE_EVERY)
                .max(UPDATE_AFTER_START.saturating_sub(self.launched.elapsed()))
                .max(since_try);
            SetTimer(Some(self.input), UPDATE_TIMER, millis(wait), None);
        }
    }

    /// Starts the background update: Settings without a window, which does
    /// the network part and exits when there is nothing to install. The
    /// dock itself never touches the network.
    pub(super) fn update_now(&mut self) {
        // SAFETY: Our own timer.
        unsafe {
            let _ = KillTimer(Some(self.input), UPDATE_TIMER);
        }
        if !self.config.check_updates || !self.config.auto_update {
            return;
        }
        // Installing restarts the dock: not in the middle of a game.
        if self.fullscreen {
            // SAFETY: Our own timer.
            unsafe { SetTimer(Some(self.input), UPDATE_TIMER, millis(UPDATE_RETRY), None) };
            return;
        }
        // Recorded first: whatever happens, the next look is tomorrow.
        muelle_shell::updates::mark_checked();
        self.update_tried = Some(Instant::now());
        self.schedule_update();
        let settings = env::current_exe()
            .ok()
            .map(|exe| exe.with_file_name("muelle-settings.exe"))
            .filter(|path| path.exists());
        if let Some(settings) = settings
            && let Err(error) = std::process::Command::new(settings).arg("--update").spawn()
        {
            eprintln!("muelle: actualización: {error}");
        }
    }

    pub(super) fn tick(&mut self) -> Result<Option<Outside>> {
        let now = Instant::now();
        let flying = self.flights.len();
        let gfx = &self.gfx;
        let snapshots = &mut self.snapshots;
        let mut restore = None;
        let foreground = tracker::foreground_window();
        // The Alt+Tab switcher can briefly have no foreground HWND. Cancel
        // before a deferred restore gets a chance to fight the keyboard.
        let switching = unsafe {
            GetAsyncKeyState(i32::from(VK_MENU.0)) < 0 && GetAsyncKeyState(i32::from(VK_TAB.0)) < 0
        };
        self.flights.retain_mut(|flight| {
            if switching || !flight.is_current(foreground) {
                return false;
            }
            let going = flight.step(gfx, now);
            if flight.take_restore(!going) {
                // Re-assert disabled DWM transitions immediately before handing
                // back to the real window so apps that reset the attribute
                // (e.g. Firefox) do not play Windows' restore zoom over genie.
                muelle_shell::system::set_window_transitions(flight.hwnd, false);
                restore = Some(flight.hwnd);
            }
            if !going && let Some(snapshot) = flight.take_snapshot_for_restore() {
                if snapshots.len() >= MAX_SNAPSHOTS {
                    snapshots.remove(0);
                }
                snapshots.push((flight.hwnd, snapshot));
            }
            going
        });
        if self.flights.len() != flying {
            // Confirm the windows really are minimized, or restored.
            // SAFETY: Timer on our own window.
            unsafe { SetTimer(Some(self.input), SYNC_TIMER, SYNC_DELAY_MS, None) };
        }
        let dt = now.duration_since(self.last_frame).as_secs_f32();
        self.amount.step(dt);
        self.slide.step(dt);
        self.step_dock_mirrors(dt);
        self.last_frame = now;
        if self
            .moving_since
            .is_some_and(|since| since.elapsed() >= super::DOCK_MOVED_LIMIT)
        {
            self.set_moving(false);
        }

        self.bounces.retain(|_, bounce| {
            let elapsed = now.duration_since(bounce.start).as_secs_f32();
            let until = bounce.until.unwrap_or(LAUNCH_BOUNCE_LIMIT);
            elapsed < until
        });
        self.render()?;
        Ok(restore.map(|hwnd| Outside::Activate(vec![hwnd])))
    }

    /// Startup's last step, once the dock's first frame is on screen: the
    /// menu bar, which talks to Explorer and can wait on it at sign-in.
    ///
    /// It runs in steps, one window per message (`step` is the message's
    /// wParam): each window's first show can wait 0.5-1.5 s on the window
    /// manager at startup, and done in one go it kept the Dock from answering
    /// the pointer for 4-11 s.
    pub(super) fn start_menu_bar(&mut self, step: usize) -> Result<()> {
        if step == 0 {
            let _ = MENU_BAR_STARTED.set(Instant::now());
            probe("menubar start: begin");
            MENU_BAR_STAGED.store(true, Ordering::Relaxed);
            self.bar_behind_lock_screen = tracker::foreground_is_lock_screen();
            self.apply_menu_bar_setting();
            MENU_BAR_STAGED.store(false, Ordering::Relaxed);
            probe("menubar start: primary bar done");
            self.watch_win_key();
            // A dock that ended without exiting may have left Start's window on
            // another display.
            muelle_shell::launcher::restore_start_menu();
            return self.next_menu_bar_step(1);
        }
        if step != MENU_BAR_LAST_STEP {
            // One more copy on the other displays.
            let more = self.sync_menu_bar_displays_up_to(step);
            probe(&format!("menubar start: copy {step} done"));
            return self.next_menu_bar_step(if more { step + 1 } else { MENU_BAR_LAST_STEP });
        }
        self.sync_desktop_date();
        // Otherwise the bar shows no app name until the user switches windows.
        if let Err(error) = self.update_menu_bar_app() {
            eprintln!("muelle: barra superior: {error:#}");
        }
        probe("menubar start: update_menu_bar_app done");
        // Otherwise no bar is dimmed until the user switches windows.
        if self.config.menu_bar_dim_inactive {
            self.follow_focus();
            if let Err(error) = self.update_fullscreen() {
                eprintln!("muelle: atenuar la barra de otras pantallas: {error:#}");
            }
        }
        // The work-area changes (every bar's and dock's registration and
        // reservation and the taskbar's auto-hide) were held back: while
        // Explorer applies them, each window call here waited 0.1-1.4 s. Now
        // that every window is created and shown, they land together.
        muelle_shell::appbar::open_reservation_gate();
        probe("menubar start: reservation gate opened");
        let _ = GATE_OPENED.set(Instant::now());
        if super::startup_hidden() {
            reveal_at_the_latest();
        }
        // SAFETY: A timer on our own window, on its UI thread.
        unsafe { SetTimer(Some(self.input), super::REVEAL_TIMER, REVEAL_CHECK_MS, None) };
        muelle_shell::log::line(&format!(
            "inicio: barra superior lista en {} ms, tras el primer fotograma del Dock",
            MENU_BAR_STARTED
                .get()
                .map_or(0, |t| t.elapsed().as_millis())
        ));
        Ok(())
    }

    fn next_menu_bar_step(&self, step: usize) -> Result<()> {
        // SAFETY: Posting a scalar message to our own window.
        unsafe { PostMessageW(Some(self.input), MENU_BAR_START, WPARAM(step), LPARAM(0)) }
            .context("barra superior: siguiente paso")
    }

    /// Explorer can block on taking over the taskbar, especially after it
    /// restarts. Coalesce notifications while the worker owns that request.
    pub(super) fn request_taskbar(&mut self, rebuild: bool) -> Result<()> {
        if self.taskbar_worker.is_some() {
            self.taskbar_retry |= rebuild;
            return Ok(());
        }
        let window = self.input.0 as isize;
        self.taskbar_attempts = self.taskbar_attempts.saturating_add(1);
        self.taskbar_worker = Some(thread::Builder::new().name("muelle-taskbar".into()).spawn(
            move || {
                // Only with the guard watching, which gives the taskbar back
                // if the dock dies. At sign-in it may still be starting.
                let hidden = crate::guard::wait_ready(GUARD_READY_WAIT) && taskbar::take_over();
                // SAFETY: Only a message with scalar data is sent to our UI.
                unsafe {
                    let _ = PostMessageW(
                        Some(HWND(window as *mut _)),
                        TASKBAR_TAKEN,
                        WPARAM(usize::from(rebuild)),
                        LPARAM(isize::from(hidden)),
                    );
                }
            },
        )?);
        Ok(())
    }

    /// A taskbar shows although the dock hides them all (issue #230): Explorer
    /// drew it again, or finished starting after the retries ran out, as on a
    /// slow Windows 10 sign-in. Hides it at once, with a new set of retries.
    /// A taskbar sliding in reports many moves: one request per retry delay.
    pub(super) fn repair_taskbar(&mut self) -> Result<()> {
        let now = Instant::now();
        let recent = self.taskbar_repaired.is_some_and(|at| {
            now.duration_since(at) < Duration::from_millis(TASKBAR_DELAY_MS.into())
        });
        if self.taskbar_worker.is_some() || recent {
            return Ok(());
        }
        self.taskbar_repaired = Some(now);
        self.taskbar_attempts = 0;
        muelle_shell::log::line("barra de Windows visible de nuevo; se vuelve a ocultar");
        self.request_taskbar(false)
    }

    /// Asks Explorer, away from the UI, whether its invisible taskbar holds a
    /// strip of the screen; `STRIP_HELD` follows if so.
    pub(super) fn check_strip(&mut self) -> Result<()> {
        if self.taskbar_worker.is_some() || self.strip_repairs >= STRIP_MAX_REPAIRS {
            return Ok(());
        }
        let window = self.input.0 as isize;
        thread::Builder::new()
            .name("muelle-strip".into())
            .spawn(move || {
                if taskbar::holds_empty_strip() {
                    // SAFETY: A message without data; fails if the dock is gone.
                    unsafe {
                        let _ = PostMessageW(
                            Some(HWND(window as *mut _)),
                            STRIP_HELD,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }
            })?;
        Ok(())
    }

    /// Sets the taskbar to hide itself again, which gives the strip back.
    pub(super) fn repair_strip(&mut self) -> Result<()> {
        if self.taskbar_worker.is_some() || self.strip_repairs >= STRIP_MAX_REPAIRS {
            return Ok(());
        }
        self.strip_repairs += 1;
        self.taskbar_attempts = 0;
        muelle_shell::log::line("la barra de Windows dejó de ocultarse sola; se corrige");
        self.request_taskbar(false)
    }

    pub(super) fn taskbar_taken(&mut self, rebuild: bool, hidden: bool) -> Result<()> {
        // The worker has finished its Explorer call and posted this reply.
        self.taskbar_worker = None;
        if std::mem::take(&mut self.taskbar_retry) {
            return self.request_taskbar(true);
        }
        if !hidden {
            // Explorer is still starting or recreated its taskbar during our
            // request. Retry briefly without blocking the UI or polling forever.
            if self.taskbar_attempts < TASKBAR_MAX_ATTEMPTS {
                unsafe {
                    SetTimer(Some(self.input), TASKBAR_TIMER, TASKBAR_DELAY_MS, None);
                }
            } else {
                muelle_shell::log::line(
                    "barra de Windows pendiente tras 50 intentos; se reintentará en cuanto se muestre, al reiniciarse Explorer o al reanudar Windows",
                );
                // Beside the taskbar, then, rather than under maximized windows.
                if !std::mem::replace(&mut self.edge_free, true) {
                    self.stage = None;
                    return self.refresh();
                }
            }
            return Ok(());
        }
        self.taskbar_attempts = 0;
        self.edge_free = true;
        // The taskbar may have had the focus while it showed, as Windows gives
        // it at sign-in: it is invisible now, so the focus leaves it (#48).
        self.leave_hidden_taskbar()?;
        if rebuild {
            self.appbar = None;
            self.appbar = AppBar::register_background(self.input, APPBAR_CALLBACK);
            self.menubar = None;
            self.apply_menu_bar_setting();
            return self.recover_dock_backdrops();
        }
        self.stage = None;
        self.refresh()
    }

    /// Refresh the Dock reservations on the next layout pass. A menu bar
    /// can skip layout entirely when its appearance hasn't changed.
    pub(super) fn invalidate_appbars(&mut self) {
        if let Some(bar) = &mut self.menubar {
            bar.repair_work_areas();
        }
        if let Some(appbar) = &mut self.appbar {
            appbar.invalidate();
        }
        for mirror in &mut self.dock_mirrors {
            if let Some(appbar) = &mut mirror.appbar {
                appbar.invalidate();
            }
        }
    }

    pub(super) fn is_animating(&self) -> bool {
        !self.amount.is_settled()
            || !self.slide.is_settled()
            || self
                .stage
                .as_ref()
                .is_some_and(|stage| stage.reorder.is_some())
            || !self.bounces.is_empty()
            || !self.flights.is_empty()
            || self.moving_since.is_some()
            || self.dock_mirrors_animating()
    }
}

#[cfg(test)]
mod reveal_tests {
    use super::*;

    #[test]
    #[ignore = "Owned window off the screens only; waits out the six seconds"]
    fn native_a_busy_message_loop_does_not_keep_the_dock_out_of_view() -> Result<()> {
        use windows::Win32::{
            Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
            UI::WindowsAndMessaging::{SW_SHOWNA, ShowWindow},
        };
        let cloaked = |window: HWND| -> Result<bool> {
            let mut value = 0u32;
            // SAFETY: Writes a DWORD into a local of that size.
            unsafe {
                DwmGetWindowAttribute(
                    window,
                    DWMWA_CLOAKED,
                    (&raw mut value).cast(),
                    size_of::<u32>() as u32,
                )?;
            }
            Ok(value != 0)
        };
        // SAFETY: A window of a system class, owned by this thread.
        let window = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("Static"),
                w!("muelle-reveal-test"),
                WS_POPUP,
                -32000,
                -32000,
                16,
                16,
                None,
                None,
                None,
                None,
            )?
        };
        super::super::STARTUP_HIDDEN.store(true, Ordering::Relaxed);
        super::super::startup_cloak(window);
        // SAFETY: Our own window.
        unsafe {
            let _ = ShowWindow(window, SW_SHOWNA);
        }
        assert!(cloaked(window)?);
        reveal_at_the_latest();
        // This thread never reads a message, so no timer could reveal it.
        thread::sleep(REVEAL_MAX_WAIT + std::time::Duration::from_secs(1));
        assert!(!cloaked(window)? && !super::super::startup_hidden());
        // A window that comes after that is not cloaked, for good.
        super::super::startup_cloak(window);
        assert!(!cloaked(window)?);
        // SAFETY: Our own window.
        unsafe { DestroyWindow(window)? };
        Ok(())
    }
}
