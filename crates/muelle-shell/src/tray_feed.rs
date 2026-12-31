//! The picture each app gives its tray icon, as it gives it (#121, #298, #421).
//!
//! Windows has no way to read another app's tray icon as it is now. Measured on
//! Windows 11 build 26300: the picture in the registry is rewritten now and
//! then, `ITrayNotify` accepts a listener and never calls it, and Explorer
//! paints nothing in a taskbar that is hidden, so there is no pixel to copy.
//!
//! What is left is what the apps say. `Shell_NotifyIcon` sends a message to the
//! first window of class `Shell_TrayWnd`. While a [`Feed`] lives, that is a
//! window of ours, never shown, which hands every message on to Explorer as it
//! came and answers what Explorer answers. Explorer stays the owner of the
//! tray: Muelle only looks at the pictures that go by. Other desktop bars work
//! this way too.
//!
//! The apps wait for the answer, so the window has a thread that does nothing
//! else, and Explorer has [`ANSWER_LIMIT`] to answer. If Muelle ends, however it
//! does, Windows destroys the window and the apps find Explorer's again.
//!
//! Code that wants Explorer's taskbar must ask [`taskbar`], not `FindWindowW`.

use std::{
    cell::RefCell,
    collections::HashMap,
    ffi::c_void,
    sync::{Arc, Mutex, mpsc},
    thread,
};

use windows::{
    Win32::{
        Foundation::{HANDLE, HWND, LPARAM, LRESULT, RECT, WAIT_FAILED, WAIT_OBJECT_0, WPARAM},
        System::{
            DataExchange::COPYDATASTRUCT,
            LibraryLoader::GetModuleHandleW,
            Threading::{INFINITE, OpenProcess, PROCESS_SYNCHRONIZE},
        },
        UI::{
            Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent},
            Shell::{
                NIF_GUID, NIF_ICON, NIM_ADD, NIM_DELETE, NIM_MODIFY, SHAllocShared, SHFreeShared,
                SHLockShared, SHUnlockShared,
            },
            WindowsAndMessaging::{
                ChangeWindowMessageFilterEx, CopyIcon, CreateWindowExW, DefWindowProcW,
                DestroyIcon, DestroyWindow, DispatchMessageW, EVENT_OBJECT_LOCATIONCHANGE,
                EVENT_OBJECT_REORDER, EVENT_OBJECT_SHOW, FindWindowExW, FindWindowW, GetWindowRect,
                GetWindowThreadProcessId, HICON, HWND_TOPMOST, InSendMessage, IsWindow, MSG,
                MSGFLT_ALLOW, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, OBJID_WINDOW,
                PM_REMOVE, PeekMessageW, PostMessageW, PostQuitMessage, QS_ALLINPUT,
                RegisterClassW, SC_TASKLIST, SMTO_ABORTIFHUNG, SWP_NOACTIVATE, SWP_NOMOVE,
                SWP_NOSENDCHANGING, SWP_NOSIZE, SWP_NOZORDER, SendMessageTimeoutW, SetWindowPos,
                WINEVENT_OUTOFCONTEXT, WM_CLOSE, WM_COMMAND, WM_COPYDATA, WM_DESTROY, WM_QUIT,
                WM_SYSCOMMAND, WM_USER, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
                WS_EX_TOPMOST, WS_POPUP,
            },
        },
    },
    core::{GUID, Owned, w},
};

use crate::icons::{IconImage, icon_image};

/// How long an app may wait for a busy Explorer through Muelle, in ms. Windows
/// itself gives Explorer some seconds before `Shell_NotifyIcon` gives up.
const ANSWER_LIMIT: u32 = 3000;
/// Pictures kept at most. Far more than a tray holds.
const MAX_ICONS: usize = 128;
/// `dwData` of the message `Shell_NotifyIcon` sends, and what its data starts with.
const NOTIFY: usize = 1;
/// `dwData` of the message `SHAppBarMessage` sends.
const APP_BAR: usize = 0;
const SIGNATURE: u32 = 0x3475_3423;
/// The first message number of the registered ones, which are broadcast and so
/// reach Explorer by themselves.
const REGISTERED: u32 = 0xC000;

/// What tells one tray icon from another, as `Shell_NotifyIcon` has it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Identity {
    Guid(GUID),
    Window(isize, u32),
}

/// What an app says about its icon.
#[derive(Debug, PartialEq)]
struct Notice {
    identity: Identity,
    owner: isize,
    /// None when the icon is removed.
    icon: Option<isize>,
}

/// Reads the data of a `Shell_NotifyIcon` message: the signature, what to do,
/// and a `NOTIFYICONDATAW` with 32-bit handles, whatever the app's bitness.
/// None if it brings no picture.
fn read_notice(data: &[u8]) -> Option<Notice> {
    let number = |at: usize| -> Option<u32> {
        Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?))
    };
    if number(0)? != SIGNATURE {
        return None;
    }
    let action = number(4)?;
    // Handles have 32 significant bits, sign-extended.
    let handle = |at: usize| number(at).map(|low| low as i32 as isize);
    let (owner, id, flags) = (handle(12)?, number(16)?, number(20)?);
    let identity = if flags & NIF_GUID.0 != 0 {
        let guid = data.get(944..960)?;
        Identity::Guid(GUID::from_values(
            u32::from_le_bytes(guid[..4].try_into().ok()?),
            u16::from_le_bytes(guid[4..6].try_into().ok()?),
            u16::from_le_bytes(guid[6..8].try_into().ok()?),
            guid[8..].try_into().ok()?,
        ))
    } else {
        Identity::Window(owner, id)
    };
    let icon = if action == NIM_DELETE.0 {
        None
    } else if (action == NIM_ADD.0 || action == NIM_MODIFY.0) && flags & NIF_ICON.0 != 0 {
        Some(handle(28).filter(|&icon| icon != 0)?)
    } else {
        return None;
    };
    Some(Notice {
        identity,
        owner,
        icon,
    })
}

type Pictures = HashMap<Identity, (isize, Arc<IconImage>)>;

/// The pictures given since the feed started, and who to tell of a new one.
struct Desk {
    pictures: Arc<Mutex<Pictures>>,
    changed: Box<dyn Fn()>,
    window: HWND,
}

thread_local! {
    static DESK: RefCell<Option<Desk>> = const { RefCell::new(None) };
}

impl Desk {
    fn take(&self, notice: &Notice) {
        let Ok(mut pictures) = self.pictures.lock() else {
            return;
        };
        let Some(icon) = notice.icon else {
            if pictures.remove(&notice.identity).is_some() {
                drop(pictures);
                (self.changed)();
            }
            return;
        };
        let Some(image) = copy(icon) else {
            return;
        };
        if (pictures.get(&notice.identity)).is_some_and(|(_, known)| **known == image) {
            return;
        }
        if pictures.len() >= MAX_ICONS {
            // SAFETY: Read-only checks. Apps that ended without a word.
            pictures.retain(|_, (owner, _)| unsafe { IsWindow(Some(HWND(*owner as _))) }.as_bool());
            if pictures.len() >= MAX_ICONS {
                return;
            }
        }
        pictures.insert(notice.identity, (notice.owner, Arc::new(image)));
        drop(pictures);
        (self.changed)();
    }
}

/// The pixels of an app's icon, from a copy: the app may destroy its own.
fn copy(icon: isize) -> Option<IconImage> {
    // SAFETY: The copy is ours, and destroyed once.
    unsafe {
        let copy = CopyIcon(HICON(icon as _)).ok()?;
        let image = icon_image(copy);
        let _ = DestroyIcon(copy);
        image.filter(|image| {
            image
                .bgra
                .iter()
                .skip(3)
                .step_by(4)
                .any(|&alpha| alpha != 0)
        })
    }
}

/// Explorer's own taskbar, whether or not a [`Feed`] stands before it.
#[must_use]
pub fn taskbar() -> Option<HWND> {
    // SAFETY: Read-only window lookups.
    unsafe {
        let mut previous = None;
        while let Ok(window) = FindWindowExW(None, previous, w!("Shell_TrayWnd"), None) {
            if !is_feed(window) {
                return Some(window);
            }
            previous = Some(window);
        }
        None
    }
}

/// Every [`Feed`] standing now, of this process or another.
pub(crate) fn feeds() -> Vec<HWND> {
    let mut found = Vec::new();
    let mut previous = None;
    // SAFETY: Read-only window lookups, bounded: the order may change meanwhile.
    while found.len() < 8
        && let Ok(window) = unsafe { FindWindowExW(None, previous, w!("Shell_TrayWnd"), None) }
    {
        if is_feed(window) {
            found.push(window);
        }
        previous = Some(window);
    }
    found
}

fn is_feed(window: HWND) -> bool {
    let mut title = [0u16; 32];
    // SAFETY: Reads the caption kept by Windows: no message is sent to the
    // window, which may belong to a process that hangs.
    let length = unsafe {
        windows::Win32::UI::WindowsAndMessaging::InternalGetWindowText(window, &mut title)
    };
    String::from_utf16_lossy(&title[..length.max(0) as usize]) == TITLE
}

const TITLE: &str = "Muelle.TrayFeed";

/// Stands before Explorer's taskbar while it lives.
pub struct Feed {
    pictures: Arc<Mutex<Pictures>>,
    window: isize,
}

impl Feed {
    /// `changed` runs on the feed's thread, with apps waiting: it must only
    /// pass the word on.
    pub fn start(changed: impl Fn() + Send + 'static) -> Option<Self> {
        let pictures = Arc::new(Mutex::new(Pictures::new()));
        let shared = pictures.clone();
        let (send, ready) = mpsc::channel();
        thread::Builder::new()
            .name("iconos de la bandeja".into())
            .spawn(move || run(shared, Box::new(changed), &send))
            .ok()?;
        let window = ready.recv().ok().flatten()?;
        Some(Self { pictures, window })
    }

    #[must_use]
    pub fn picture(&self, identity: &Identity) -> Option<Arc<IconImage>> {
        let pictures = self.pictures.lock().ok()?;
        pictures.get(identity).map(|(_, image)| image.clone())
    }
}

impl Feed {
    /// Whether it still stands: it steps aside when Explorer ends.
    #[must_use]
    pub fn stands(&self) -> bool {
        is_feed(HWND(self.window as _))
    }
}

impl Drop for Feed {
    fn drop(&mut self) {
        if !self.stands() {
            return;
        }
        // Not waited for: its thread may be in the middle of a message.
        // SAFETY: Posting to our own window.
        unsafe {
            let _ = PostMessageW(Some(HWND(self.window as _)), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}

fn run(
    pictures: Arc<Mutex<Pictures>>,
    changed: Box<dyn Fn()>,
    ready: &mpsc::Sender<Option<isize>>,
) {
    let _dpi = crate::system::PerMonitorDpi::enter();
    // SAFETY: The window, its class and its hook belong to this thread, which
    // handles their messages until the window is destroyed.
    unsafe {
        let Ok(module) = GetModuleHandleW(None) else {
            return;
        };
        let Some(taskbar) = taskbar() else {
            return;
        };
        let mut process = 0;
        let explorer_thread = GetWindowThreadProcessId(taskbar, Some(&raw mut process));
        let Ok(explorer) = OpenProcess(PROCESS_SYNCHRONIZE, false, process) else {
            return;
        };
        let explorer = Owned::new(explorer);
        let class = WNDCLASSW {
            hInstance: module.into(),
            lpfnWndProc: Some(procedure),
            lpszClassName: w!("Shell_TrayWnd"),
            ..Default::default()
        };
        // Registered already if this is not the first feed.
        RegisterClassW(&raw const class);
        let Ok(window) = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class.lpszClassName,
            w!("Muelle.TrayFeed"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(module.into()),
            None,
        ) else {
            return;
        };
        // From apps with fewer rights too, as Explorer takes it.
        let _ = ChangeWindowMessageFilterEx(window, WM_COPYDATA, MSGFLT_ALLOW, None);
        DESK.set(Some(Desk {
            pictures,
            changed,
            window,
        }));
        come_first(window);
        // Explorer may bring its taskbar before ours when it shows it.
        let hook = SetWinEventHook(
            EVENT_OBJECT_SHOW,
            EVENT_OBJECT_LOCATIONCHANGE,
            None,
            Some(taskbar_moved),
            process,
            explorer_thread,
            WINEVENT_OUTOFCONTEXT,
        );
        let _ = ready.send(Some(window.0 as isize));
        let mut message = MSG::default();
        'stand: loop {
            let woken = MsgWaitForMultipleObjectsEx(
                Some(&[*explorer]),
                INFINITE,
                QS_ALLINPUT,
                MWMO_INPUTAVAILABLE,
            );
            if woken == WAIT_OBJECT_0 || woken == WAIT_FAILED {
                // Nobody to hand messages to, and the next Explorer must not
                // find a taskbar already there.
                let _ = DestroyWindow(window);
            }
            while PeekMessageW(&raw mut message, None, 0, 0, PM_REMOVE).as_bool() {
                if message.message == WM_QUIT {
                    break 'stand;
                }
                DispatchMessageW(&raw const message);
            }
        }
        let _ = UnhookWinEvent(hook);
        DESK.set(None);
    }
}

/// Puts the feed before Explorer's taskbar and in the same place, if it is
/// not: Windows works out where a tray icon is from this window's corner.
/// Apps also look in it for the task band.
fn come_first(window: HWND) {
    crate::taskband::mirror(window);
    // SAFETY: Moves only our window, never shown.
    unsafe {
        let (mut theirs, mut ours) = (RECT::default(), RECT::default());
        let known = taskbar().is_some_and(|bar| GetWindowRect(bar, &raw mut theirs).is_ok());
        if known && GetWindowRect(window, &raw mut ours).is_ok() && ours != theirs {
            let _ = SetWindowPos(
                window,
                None,
                theirs.left,
                theirs.top,
                theirs.right - theirs.left,
                theirs.bottom - theirs.top,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOSENDCHANGING,
            );
        }
        if FindWindowW(w!("Shell_TrayWnd"), None).ok() != Some(window) {
            let _ = SetWindowPos(
                window,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOSENDCHANGING,
            );
        }
    }
}

/// Whether a notice of the taskbar's thread may mean that it moved or went
/// before the feed. Of a new order Windows tells on the desktop, not on the
/// window that came forward.
fn may_move(event: u32, object: i32) -> bool {
    event == EVENT_OBJECT_REORDER || object == OBJID_WINDOW.0
}

unsafe extern "system" fn taskbar_moved(
    _: HWINEVENTHOOK,
    event: u32,
    _: HWND,
    object: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    if may_move(event, object)
        && let Some(window) = DESK.with_borrow(|desk| desk.as_ref().map(|desk| desk.window))
    {
        come_first(window);
    }
}

unsafe extern "system" fn procedure(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match message {
        WM_SYSCOMMAND if w.0 != SC_TASKLIST as usize => {
            // SAFETY: The arguments Windows gave this window.
            unsafe { DefWindowProcW(window, message, w, l) }
        }
        // `SC_TASKLIST` is how other programs open Start.
        WM_COPYDATA | WM_COMMAND | WM_SYSCOMMAND | WM_USER..REGISTERED => {
            // The taskbar may have moved without its notice handled yet.
            come_first(window);
            // SAFETY: The arguments of the message being handled.
            let answer = unsafe { hand_on(message, w, l) };
            if message == WM_COPYDATA && answer.0 != 0 {
                // SAFETY: Windows lends the data for the length of the call.
                let notice = unsafe {
                    (l.0 as *const COPYDATASTRUCT)
                        .as_ref()
                        .filter(|data| data.dwData == NOTIFY && !data.lpData.is_null())
                        .and_then(|data| {
                            read_notice(std::slice::from_raw_parts(
                                data.lpData.cast(),
                                data.cbData as usize,
                            ))
                        })
                };
                if let Some(notice) = notice {
                    // Handing a message on lets another one in, never while
                    // the desk is in use.
                    DESK.with_borrow(|desk| {
                        if let Some(desk) = desk {
                            desk.take(&notice);
                        }
                    });
                }
            }
            answer
        }
        WM_CLOSE => {
            // SAFETY: Our own window, on its thread.
            unsafe {
                let _ = DestroyWindow(window);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            crate::taskband::unmirror(window);
            // SAFETY: Ends this thread's own loop.
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        // SAFETY: The arguments Windows gave this window.
        _ => unsafe { DefWindowProcW(window, message, w, l) },
    }
}

/// Gives a message meant for the taskbar to Explorer's, as it came.
unsafe fn hand_on(message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let Some(taskbar) = taskbar() else {
        return LRESULT(0);
    };
    // SAFETY: `WM_COPYDATA`'s data is Windows' copy, alive for the call; the
    // others are passed on as numbers, which is what they are to us.
    unsafe {
        if !InSendMessage().as_bool() {
            let _ = PostMessageW(Some(taskbar), message, w, l);
            return LRESULT(0);
        }
        if message == WM_COPYDATA
            && let Some(data) = (l.0 as *const COPYDATASTRUCT).as_ref()
            && data.dwData == APP_BAR
            && !data.lpData.is_null()
        {
            let sent = std::slice::from_raw_parts(data.lpData.cast(), data.cbData as usize);
            if let Some((mut copy, lent)) = AppBarData::lend(sent, taskbar) {
                let data = COPYDATASTRUCT {
                    lpData: copy.as_mut_ptr().cast(),
                    ..*data
                };
                let answer = ask(taskbar, message, w, LPARAM(&raw const data as isize));
                // A slow Explorer may still write there: those few bytes are
                // left to its process, not freed under it.
                if answer.is_some() {
                    lent.give_back();
                }
                return answer.unwrap_or_default();
            }
        }
        ask(taskbar, message, w, l).unwrap_or_default()
    }
}

/// None if no answer came in [`ANSWER_LIMIT`]: Explorer may still take the
/// message later.
unsafe fn ask(taskbar: HWND, message: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
    let mut answer = 0;
    // SAFETY: What `l` may point at is upheld by the caller for the call.
    let answered = unsafe {
        SendMessageTimeoutW(
            taskbar,
            message,
            w,
            l,
            SMTO_ABORTIFHUNG,
            ANSWER_LIMIT,
            Some(&raw mut answer),
        )
    };
    (answered.0 != 0).then_some(LRESULT(answer as isize))
}

/// The `APPBARDATA` that Explorer fills in for a program. It is not in the
/// message but in memory the program shares with the owner of the window it
/// found, us: Explorer gets another one, and its answer goes back.
struct AppBarData {
    /// The program's, and the process it was shared with.
    theirs: (HANDLE, u32),
    /// The same for Explorer.
    ours: (HANDLE, u32),
}

/// `APPBARDATA` with 32-bit handles, as it travels; then the message number,
/// the shared memory, and the process it is for.
const APP_BAR_SIZE: usize = 40;
const SHARED_AT: usize = 48;
const PROCESS_AT: usize = 56;

impl AppBarData {
    /// The message for Explorer. None if `sent` shares nothing, as when the
    /// program only waits for a number.
    fn lend(sent: &[u8], taskbar: HWND) -> Option<(Vec<u8>, Self)> {
        let shared = u64::from_le_bytes(sent.get(SHARED_AT..PROCESS_AT)?.try_into().ok()?);
        let process = u32::from_le_bytes(sent.get(PROCESS_AT..PROCESS_AT + 4)?.try_into().ok()?);
        if shared == 0 {
            return None;
        }
        let theirs = (HANDLE(shared as usize as *mut c_void), process);
        let mut explorer = 0;
        // SAFETY: `SHLockShared` checks the handle, the memory it gives holds
        // at least an `APPBARDATA`, and it is unlocked once.
        let ours = unsafe {
            GetWindowThreadProcessId(taskbar, Some(&raw mut explorer));
            let given = SHLockShared(theirs.0, theirs.1);
            if given.is_null() {
                return None;
            }
            let ours = SHAllocShared(Some(given), APP_BAR_SIZE as u32, explorer);
            let _ = SHUnlockShared(given);
            ours
        };
        if ours.is_invalid() {
            return None;
        }
        let mut copy = sent.to_vec();
        copy[SHARED_AT..PROCESS_AT].copy_from_slice(&(ours.0 as u64).to_le_bytes());
        copy[PROCESS_AT..PROCESS_AT + 4].copy_from_slice(&explorer.to_le_bytes());
        let lent = Self {
            theirs,
            ours: (ours, explorer),
        };
        Some((copy, lent))
    }

    fn give_back(self) {
        // SAFETY: Both hold `APP_BAR_SIZE` bytes and are unlocked once; only
        // ours is ours to free.
        unsafe {
            let answer = SHLockShared(self.ours.0, self.ours.1);
            let given = SHLockShared(self.theirs.0, self.theirs.1);
            if !answer.is_null() && !given.is_null() {
                std::ptr::copy_nonoverlapping(
                    answer.cast::<u8>(),
                    given.cast::<u8>(),
                    APP_BAR_SIZE,
                );
            }
            for locked in [answer, given] {
                if !locked.is_null() {
                    let _ = SHUnlockShared(locked);
                }
            }
            let _ = SHFreeShared(self.ours.0, self.ours.1);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use windows::Win32::UI::{
        Shell::{
            ABM_GETSTATE, ABM_GETTASKBARPOS, APPBARDATA, NIF_TIP, NOTIFYICONDATAW,
            NOTIFYICONIDENTIFIER, SHAppBarMessage, Shell_NotifyIconGetRect, Shell_NotifyIconW,
        },
        WindowsAndMessaging::{CreateIcon, GetPropW, WINDOW_EX_STYLE, WINDOW_STYLE},
    };

    use super::*;

    fn message(action: u32, flags: u32) -> Vec<u8> {
        let mut data = vec![0u8; 964];
        let mut put = |at: usize, value: u32| {
            data[at..at + 4].copy_from_slice(&value.to_le_bytes());
        };
        put(0, SIGNATURE);
        put(4, action);
        put(12, 0x1234);
        put(16, 9);
        put(20, flags);
        put(28, 0xFFFF_FFF0);
        put(944, 0x0102_0304);
        put(956, 0x0807_0605);
        data
    }

    #[test]
    fn a_notice_tells_the_icon_and_its_picture() {
        let given = |notice: Option<Notice>| notice.map(|n| (n.identity, n.owner, n.icon));
        assert_eq!(
            given(read_notice(&message(NIM_MODIFY.0, NIF_ICON.0))),
            Some((Identity::Window(0x1234, 9), 0x1234, Some(-16)))
        );
        let guid = GUID::from_values(0x0102_0304, 0, 0, [0, 0, 0, 0, 5, 6, 7, 8]);
        assert_eq!(
            given(read_notice(&message(NIM_DELETE.0, NIF_GUID.0))),
            Some((Identity::Guid(guid), 0x1234, None))
        );
    }

    /// The program behind the window never looks at its messages.
    #[test]
    fn an_answer_that_never_comes_is_told_apart() -> Result<(), Box<dyn std::error::Error>> {
        let (send, made) = mpsc::channel();
        let (wake, asleep) = mpsc::channel::<()>();
        let sleeper = thread::spawn(move || {
            // SAFETY: A hidden window of this thread, destroyed below.
            let window = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    w!("STATIC"),
                    w!("prueba"),
                    WINDOW_STYLE::default(),
                    0,
                    0,
                    0,
                    0,
                    None,
                    None,
                    None,
                    None,
                )
            };
            let _ = send.send(window.as_ref().map_or(0, |window| window.0 as isize));
            let _ = asleep.recv();
            if let Ok(window) = window {
                // SAFETY: Destroyed once, on its own thread.
                let _ = unsafe { DestroyWindow(window) };
            }
        });
        let window = HWND(made.recv()? as _);
        assert!(!window.is_invalid());
        // SAFETY: A message without data to a window of this test.
        let answer = unsafe { ask(window, WM_USER, WPARAM(0), LPARAM(0)) };
        let _ = wake.send(());
        assert!(sleeper.join().is_ok());
        assert!(answer.is_none());
        Ok(())
    }

    #[test]
    fn a_new_order_is_heard_although_it_is_told_on_the_desktop() {
        use windows::Win32::UI::WindowsAndMessaging::{OBJID_CARET, OBJID_CLIENT};
        assert!(may_move(EVENT_OBJECT_REORDER, OBJID_CLIENT.0));
        assert!(may_move(EVENT_OBJECT_LOCATIONCHANGE, OBJID_WINDOW.0));
        assert!(!may_move(EVENT_OBJECT_LOCATIONCHANGE, OBJID_CARET.0));
    }

    #[test]
    fn what_brings_no_picture_is_left_alone() {
        // Only a new text, a version, another message, and one cut short.
        assert!(read_notice(&message(NIM_MODIFY.0, NIF_TIP.0)).is_none());
        assert!(read_notice(&message(4, NIF_ICON.0)).is_none());
        let mut other = message(NIM_MODIFY.0, NIF_ICON.0);
        other[0] = 0;
        assert!(read_notice(&other).is_none());
        for length in [0, 3, 24, 30, 950] {
            let cut = &message(NIM_ADD.0, NIF_ICON.0 | NIF_GUID.0)[..length];
            assert!(read_notice(cut).is_none(), "{length}");
        }
    }

    /// What Windows and other programs ask the taskbar.
    fn bars() -> (usize, usize, u32, RECT) {
        let mut data = APPBARDATA {
            cbSize: size_of::<APPBARDATA>() as u32,
            ..Default::default()
        };
        // SAFETY: Read-only queries with a valid structure.
        let state = unsafe { SHAppBarMessage(ABM_GETSTATE, &raw mut data) };
        // SAFETY: As above.
        let known = unsafe { SHAppBarMessage(ABM_GETTASKBARPOS, &raw mut data) };
        (state, known, data.uEdge, data.rc)
    }

    /// Not a test of its own: the other program of the one below.
    #[test]
    #[ignore = "only prints where the taskbar is"]
    fn native_another_program_asks() {
        println!("bars {:?}", bars());
    }

    fn bars_for_another_program() -> std::io::Result<Option<String>> {
        let asked = std::process::Command::new(std::env::current_exe()?)
            .args(["--ignored", "--exact", "--nocapture"])
            .arg("tray_feed::tests::native_another_program_asks")
            .output()?;
        let text = String::from_utf8_lossy(&asked.stdout).into_owned();
        Ok(text
            .lines()
            .find_map(|line| Some(line.split_once("bars ")?.1.to_owned())))
    }

    /// What an app does before it badges its button or leaves the taskbar.
    /// With no task band in the window it finds, Windows answers `E_NOTIMPL`
    /// and WinUI apps crash as they start (#442).
    #[test]
    #[ignore = "stands before Explorer's taskbar for a moment"]
    fn native_apps_still_reach_the_task_band() -> Result<(), Box<dyn std::error::Error>> {
        use windows::Win32::{
            System::Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            },
            UI::Shell::{ITaskbarList, TaskbarList},
        };
        // SAFETY: COM on this test's own thread; the calls only look for the band.
        let reach = || unsafe {
            let list: ITaskbarList = CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER)?;
            list.HrInit()
        };
        // SAFETY: As above.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok()?;
        let feed = Feed::start(|| {}).ok_or("no feed")?;
        // SAFETY: Read-only window lookup.
        let first = unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }?;
        assert!(is_feed(first), "the feed is found first");
        let reached = reach();
        // SAFETY: Read-only lookups.
        let same = unsafe {
            let name = w!("TaskbandHWND");
            GetPropW(first, name) == GetPropW(taskbar().ok_or("no taskbar")?, name)
        };
        drop(feed);
        reached?;
        assert!(same, "apps reach whoever Explorer's taskbar points at");
        Ok(())
    }

    /// Run by hand: for about two seconds every tray message of the desktop
    /// goes through this process.
    #[test]
    #[ignore = "stands before Explorer's taskbar for a moment, with an icon of its own"]
    fn native_feed_sees_each_picture_and_explorer_too() -> Result<(), Box<dyn std::error::Error>> {
        let _dpi = crate::system::PerMonitorDpi::enter();
        let square = |color: [u8; 4]| {
            let (and, pixels) = ([0u8; 32], color.repeat(16 * 16));
            // SAFETY: Both arrays have the size the dimensions ask for.
            unsafe { CreateIcon(None, 16, 16, 1, 32, and.as_ptr(), pixels.as_ptr()) }
        };
        let explorer = taskbar().ok_or("no taskbar")?;
        let direct = bars();
        assert!(direct.1 != 0);
        let elsewhere = bars_for_another_program()?;
        assert!(elsewhere.is_some());
        let (send, changes) = mpsc::channel();
        let feed = Feed::start(move || {
            let _ = send.send(());
        })
        .ok_or("no feed")?;
        let first = || unsafe { FindWindowW(w!("Shell_TrayWnd"), None) };
        assert!(is_feed(first()?), "the feed is found first");
        assert_eq!(taskbar(), Some(explorer), "Explorer's is still told apart");

        let asked = Instant::now();
        assert_eq!(bars(), direct);
        println!("two taskbar questions in {:?}", asked.elapsed());
        assert_eq!(bars_for_another_program()?, elsewhere);

        // SAFETY: The icon and its window are removed below.
        unsafe {
            let owner = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                w!("prueba"),
                WINDOW_STYLE::default(),
                0,
                0,
                1,
                1,
                None,
                None,
                None,
                None,
            )?;
            let mut data = NOTIFYICONDATAW {
                cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: owner,
                uID: 7,
                uFlags: NIF_ICON | NIF_TIP,
                ..Default::default()
            };
            let identity = Identity::Window(owner.0 as isize, 7);
            let mut failures = Vec::new();
            for (step, color) in [[0, 0, 255, 255], [255, 0, 0, 255], [0, 255, 0, 255]]
                .into_iter()
                .enumerate()
            {
                data.hIcon = square(color)?;
                let sent = Instant::now();
                let action = if step == 0 { NIM_ADD } else { NIM_MODIFY };
                let accepted = Shell_NotifyIconW(action, &raw const data).as_bool();
                let took = sent.elapsed();
                let _ = DestroyIcon(data.hIcon);
                let _ = changes.recv_timeout(Duration::from_secs(1));
                let middle = feed
                    .picture(&identity)
                    .map(|image| image.bgra[4 * 136..4 * 136 + 4].to_vec());
                println!("{color:?}: accepted {accepted} in {took:?}, seen {middle:?}");
                if !accepted || middle.as_deref() != Some(&color[..]) {
                    failures.push(color);
                }
            }
            // SAFETY: Read-only query of Explorer's own window.
            let mut bar = RECT::default();
            GetWindowRect(explorer, &raw mut bar)?;
            // Explorer has the icon, so it still owns the tray.
            let place = Shell_NotifyIconGetRect(&NOTIFYICONIDENTIFIER {
                cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
                hWnd: owner,
                uID: 7,
                ..Default::default()
            });
            let removed = Shell_NotifyIconW(NIM_DELETE, &raw const data).as_bool();
            let _ = DestroyWindow(owner);
            thread::sleep(Duration::from_secs(1));
            let ours = HWND(feed.window as _);
            let still_first = first().is_ok_and(|window| window == ours);
            let forgotten = feed.picture(&identity).is_none();
            drop(feed);
            let gone = Instant::now();
            while first().is_ok_and(|window| window == ours)
                && gone.elapsed() < Duration::from_secs(2)
            {
                thread::sleep(Duration::from_millis(5));
            }
            println!("handed back in {:?}", gone.elapsed());
            assert!(failures.is_empty(), "{failures:?}");
            let place = place?;
            assert!(
                place.top >= bar.top && place.bottom <= bar.bottom,
                "{place:?} {bar:?}"
            );
            assert!(removed && forgotten && still_first);
            // Or the feed of the Muelle this PC runs.
            let next = first()?;
            assert!(next == explorer || (next != ours && is_feed(next)));
        }
        Ok(())
    }
}
