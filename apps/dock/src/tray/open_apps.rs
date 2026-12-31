//! Pinned apps that stay open with no window at all, only their notification
//! icon: some destroy their window when it is closed instead of hiding it
//! (Unigram, a Telegram client from the Store).
//!
//! A mere process says nothing: Windows keeps closed Store apps suspended, and
//! others work in the background. An icon that Explorer has now, of a process
//! that runs now, does. Nothing is polled: the thread sleeps until the closed
//! apps change or one of those processes ends.
use super::registry;
use muelle_shell::{tracker, tray_feed::Identity};
use std::{
    collections::HashSet,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use windows::{
    Win32::{
        Foundation::{HANDLE, HWND, LPARAM, WAIT_FAILED, WAIT_TIMEOUT, WPARAM},
        System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
        System::Threading::{
            CreateEventW, INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, SetEvent,
            WaitForMultipleObjects, WaitForSingleObject,
        },
        UI::WindowsAndMessaging::{GetWindowThreadProcessId, PostMessageW},
    },
    core::Owned,
};

/// Some apps only add their icon once their window is gone: a second look.
const SECOND_LOOK_MS: u32 = 2000;
/// Processes waited for at most: Windows takes 64 handles, one is the event.
const MAX_OPEN: usize = 63;

/// Windows only tells which apps are registered to a thread with COM.
/// Multithreaded: this one sleeps without looking at messages.
struct Com(bool);

impl Com {
    fn start() -> Self {
        // SAFETY: Balanced in `drop`, on the same thread, when it succeeds.
        Self(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: Balances the successful start above.
            unsafe { CoUninitialize() };
        }
    }
}

struct Event(Owned<HANDLE>);
// SAFETY: A kernel event, meant to be set and waited for from any thread. Only
// the last owner closes it.
unsafe impl Send for Event {}
unsafe impl Sync for Event {}

struct Shared {
    wake: Event,
    /// Pinned apps with no window on screen: the only ones worth a look.
    closed: Mutex<HashSet<String>>,
    /// Those of them that are still open.
    open: Mutex<HashSet<String>>,
    stopped: AtomicBool,
}

impl Shared {
    fn wake(&self) {
        // SAFETY: The event lives as long as `self`.
        unsafe {
            let _ = SetEvent(*self.wake.0);
        }
    }
}

pub struct Watch(Arc<Shared>);

impl Watch {
    /// Posts `message` to `window` when the open apps change.
    pub fn start(window: isize, message: u32) -> Option<Self> {
        // SAFETY: An unnamed event of our own, reset by the wait it ends.
        let wake = Event(unsafe { Owned::new(CreateEventW(None, false, false, None).ok()?) });
        let shared = Arc::new(Shared {
            wake,
            closed: Mutex::default(),
            open: Mutex::default(),
            stopped: AtomicBool::new(false),
        });
        let state = shared.clone();
        std::thread::Builder::new()
            .name("apps de la bandeja".into())
            .spawn(move || run(&state, window, message))
            .ok()?;
        Some(Self(shared))
    }

    /// Tells which pinned apps have no window now. Cheap if they are the same.
    pub fn set_closed(&self, apps: HashSet<String>) {
        let Ok(mut closed) = self.0.closed.lock() else {
            return;
        };
        if *closed == apps {
            return;
        }
        *closed = apps;
        drop(closed);
        self.0.wake();
    }

    /// The apps of the last [`Self::set_closed`] that are still open.
    pub fn open(&self) -> Vec<String> {
        let (Ok(closed), Ok(open)) = (self.0.closed.lock(), self.0.open.lock()) else {
            return Vec::new();
        };
        open.intersection(&closed).cloned().collect()
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        // Not waited for: it may be asking Explorer.
        self.0.stopped.store(true, Ordering::Release);
        self.0.wake();
    }
}

fn run(shared: &Shared, window: isize, message: u32) {
    let _com = Com::start();
    let mut processes: Vec<Owned<HANDLE>> = Vec::new();
    let mut limit = INFINITE;
    loop {
        let mut handles = vec![*shared.wake.0];
        handles.extend(processes.iter().map(|process| **process));
        // SAFETY: Every handle is owned by `shared` or `processes`.
        let woken = unsafe { WaitForMultipleObjects(&handles, false, limit) };
        if shared.stopped.load(Ordering::Acquire) || woken == WAIT_FAILED {
            return;
        }
        limit = if woken == WAIT_TIMEOUT {
            INFINITE
        } else {
            SECOND_LOOK_MS
        };
        let Ok(closed) = shared.closed.lock().map(|closed| closed.clone()) else {
            return;
        };
        let found = with_icon(&closed);
        let open: HashSet<String> = found.iter().map(|(app, _)| app.clone()).collect();
        processes = found.into_iter().map(|(_, process)| process).collect();
        let Ok(mut known) = shared.open.lock() else {
            return;
        };
        if *known != open {
            *known = open;
            drop(known);
            // SAFETY: Only posts; harmless if the window is gone.
            unsafe {
                let _ = PostMessageW(Some(HWND(window as _)), message, WPARAM(0), LPARAM(0));
            }
        }
    }
}

/// Which of `apps` have an icon in the notification area now, hidden behind
/// the arrow or not, each with the process that keeps it there.
fn with_icon(apps: &HashSet<String>) -> Vec<(String, Owned<HANDLE>)> {
    if apps.is_empty() {
        return Vec::new();
    }
    let records = registry::records();
    let owners = registry::owners(&records);
    let mut found: Vec<(String, Owned<HANDLE>)> = Vec::new();
    for record in &records {
        let Some((_, identity)) = registry::location(record, &owners) else {
            continue;
        };
        let pid = match identity {
            Identity::Window(window, _) => {
                let mut pid = 0;
                // SAFETY: Read-only; leaves zero if the window is gone.
                unsafe { GetWindowThreadProcessId(HWND(window as _), Some(&raw mut pid)) };
                (pid != 0).then_some(pid)
            }
            // Its window is not known, only its program.
            Identity::Guid(_) => record
                .executable
                .as_ref()
                .and_then(|path| tracker::process_of(&path.to_string_lossy().to_lowercase())),
        };
        let Some((pid, app)) = pid.and_then(|pid| Some((pid, tracker::process_app_id(pid)?)))
        else {
            continue;
        };
        if !apps.contains(&app) || found.iter().any(|(known, _)| *known == app) {
            continue;
        }
        // SAFETY: The handle is owned here, and the wait returns at once. One
        // that ended already would wake the thread without end.
        let process = unsafe {
            let Ok(process) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) else {
                continue;
            };
            let process = Owned::new(process);
            if WaitForSingleObject(*process, 0) != WAIT_TIMEOUT {
                continue;
            }
            process
        };
        found.push((app, process));
        if found.len() == MAX_OPEN {
            break;
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_apps_that_are_closed_now_are_open_in_the_tray() -> anyhow::Result<()> {
        let set = |apps: [&str; 2]| Mutex::new(apps.map(str::to_owned).into());
        // SAFETY: An event of this test.
        let wake = Event(unsafe { Owned::new(CreateEventW(None, false, false, None)?) });
        let watch = Watch(Arc::new(Shared {
            wake,
            // "a" got its window back since the last look.
            closed: set(["b", "c"]),
            open: set(["a", "b"]),
            stopped: AtomicBool::new(false),
        }));
        assert_eq!(watch.open(), ["b"]);
        Ok(())
    }

    #[test]
    fn a_running_program_without_an_icon_is_not_open() {
        let this = std::env::current_exe().unwrap_or_default();
        let this = tracker::program_id(&this.to_string_lossy());
        assert!(tracker::process_of(&this).is_some());
        assert!(with_icon(&HashSet::from([this])).is_empty());
    }

    /// Lists the apps of this PC whose icon is in the notification area.
    #[test]
    #[ignore = "Reads the real notification area: set MUELLE_TRAY_APP to an app in it"]
    fn native_an_app_with_only_its_icon_is_open() -> anyhow::Result<()> {
        let app = std::env::var("MUELLE_TRAY_APP")?;
        let _com = Com::start();
        let started = std::time::Instant::now();
        let found = with_icon(&HashSet::from([app.clone(), "c:\\apps\\closed.exe".into()]));
        println!("looked in {:?}", started.elapsed());
        let found: Vec<_> = found.into_iter().map(|(app, _)| app).collect();
        assert_eq!(found, [app]);
        Ok(())
    }

    /// A program with only an icon, from its start to its end.
    #[test]
    #[ignore = "Adds an icon of PowerShell to the real notification area for a few seconds"]
    fn native_an_app_is_open_until_it_ends() -> anyhow::Result<()> {
        use std::{process::Command, thread::sleep, time::Duration};
        let program = format!(
            "{}\\System32\\WindowsPowerShell\\v1.0\\powershell.exe",
            std::env::var("WINDIR")?
        );
        let app = tracker::program_id(&program);
        let mut child = Command::new(&program)
            .args(["-NoProfile", "-Command"])
            .arg(
                "Add-Type -AssemblyName System.Windows.Forms, System.Drawing; \
                 $icon = New-Object Windows.Forms.NotifyIcon; \
                 $icon.Icon = [Drawing.SystemIcons]::Information; $icon.Visible = $true; \
                 [Windows.Forms.Application]::Run()",
            )
            .spawn()?;
        let watch = Watch::start(0, 0);
        let is_open = |expected: bool| {
            (0..100).any(|_| {
                sleep(Duration::from_millis(100));
                watch
                    .as_ref()
                    .is_some_and(|watch| watch.open().contains(&app))
                    == expected
            })
        };
        sleep(Duration::from_secs(4));
        if let Some(watch) = &watch {
            watch.set_closed(HashSet::from([app.clone()]));
        }
        let while_running = is_open(true);
        child.kill()?;
        child.wait()?;
        let ended = std::time::Instant::now();
        let after = is_open(false);
        println!("noticed its end in {:?}", ended.elapsed());
        assert!(while_running, "its icon was not seen");
        assert!(after, "it stayed open after it ended");
        Ok(())
    }
}
