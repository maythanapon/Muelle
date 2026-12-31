//! Which AI clients are running, and whether Claude is Code or Desktop.

use std::{
    fs,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::Mutex,
};
use windows::Win32::{
    Foundation::{CloseHandle, HWND, LPARAM},
    System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    },
};

use super::{ActiveProviders, Provider};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct ActiveClients {
    pub(super) providers: ActiveProviders,
    pub(super) antigravity: bool,
    pub(super) claude_desktop: bool,
}

/// Only show a provider while its local client is running. A stored login by
/// itself does not imply the client is in use. Walks every process: call it
/// off the UI thread (see `Monitor::active`).
pub(super) fn active_clients(include_background: bool) -> ActiveClients {
    // SAFETY: The snapshot handle is closed before this function returns.
    let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return ActiveClients::default();
    };
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut active = ActiveProviders::default();
    let mut antigravity = false;
    let mut claude_desktop = false;
    let mut claude_windows = None;
    // SAFETY: `entry` has the documented size and belongs to this snapshot.
    if unsafe { Process32FirstW(snapshot, &mut entry) }.is_ok() {
        loop {
            let name_len = entry
                .szExeFile
                .iter()
                .position(|&unit| unit == 0)
                .unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..name_len]);
            match name.to_ascii_lowercase().as_str() {
                "claude.exe" => {
                    if !claude_desktop
                        && let Some(desktop) = claude_process_in_use(
                            entry.th32ProcessID,
                            include_background,
                            &mut claude_windows,
                        )
                    {
                        active.0[Provider::Claude as usize] = true;
                        claude_desktop = desktop;
                    }
                }
                "codex.exe" => active.0[Provider::Codex as usize] = true,
                "opencode.exe" | "opencode-desktop.exe" | "opencode-cli.exe" => {
                    active.0[Provider::OpenCode as usize] = true;
                    active.0[Provider::Zai as usize] = true;
                }
                "zai.exe" => active.0[Provider::Zai as usize] = true,
                "gemini.exe" => active.0[Provider::Gemini as usize] = true,
                "antigravity.exe" | "agy.exe" => {
                    active.0[Provider::Gemini as usize] = true;
                    antigravity = true;
                }
                _ => {}
            }
            // SAFETY: The snapshot and entry remain valid for this iteration.
            if unsafe { Process32NextW(snapshot, &mut entry) }.is_err() {
                break;
            }
        }
    }
    // SAFETY: `snapshot` came from CreateToolhelp32Snapshot above.
    unsafe {
        let _ = CloseHandle(snapshot);
    }
    ActiveClients {
        providers: active,
        antigravity,
        claude_desktop,
    }
}

/// Classifies a `claude.exe` process from its PE subsystem (`console`) and
/// whether background GUI apps without a visible window count (`include_background`).
/// Returns `Some(false)` for Claude Code (console), `Some(true)` for Claude Desktop
/// (GUI), or `None` when a Desktop process is not considered active.
pub(super) fn classify_claude_process(
    console: Option<bool>,
    include_background: bool,
    has_window: impl FnOnce() -> bool,
) -> Option<bool> {
    match console {
        Some(true) => Some(false),
        Some(false) if include_background => Some(true),
        _ => has_window().then_some(true),
    }
}

/// Some(false) is Code, Some(true) is Desktop (with a visible window, or in
/// the background when `include_background` is enabled, issue #473).
pub(super) fn claude_process_in_use(
    pid: u32,
    include_background: bool,
    windows: &mut Option<Vec<u32>>,
) -> Option<bool> {
    use windows::Win32::{
        System::Threading::{
            OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW,
        },
        UI::WindowsAndMessaging::{
            EnumWindows, GWL_EXSTYLE, GetWindowLongPtrW, GetWindowThreadProcessId, IsWindowVisible,
            WS_EX_TOOLWINDOW,
        },
    };
    use windows::core::{BOOL, PWSTR};
    static IMAGES: std::sync::OnceLock<Mutex<std::collections::HashMap<PathBuf, bool>>> =
        std::sync::OnceLock::new();
    let path = unsafe {
        OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)
            .ok()
            .and_then(|handle| {
                let mut buffer = [0u16; 1024];
                let mut length = buffer.len() as u32;
                let result = QueryFullProcessImageNameW(
                    handle,
                    PROCESS_NAME_WIN32,
                    PWSTR(buffer.as_mut_ptr()),
                    &mut length,
                );
                let _ = CloseHandle(handle);
                result
                    .ok()
                    .map(|()| PathBuf::from(String::from_utf16_lossy(&buffer[..length as usize])))
            })
    };
    let console = path.and_then(|path| {
        let cache = IMAGES.get_or_init(Default::default);
        let cached = cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&path)
            .copied();
        cached.or_else(|| {
            // The CLI and Desktop share a filename. Their PE subsystem reliably
            // distinguishes a console client from Electron, independent of install path.
            let console = console_image(&path)?;
            let mut cache = cache
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if cache.len() >= 32 {
                cache.clear();
            }
            cache.insert(path, console);
            Some(console)
        })
    });
    classify_claude_process(console, include_background, || {
        // Desktop is in use while it owns an application window (minimized
        // windows count). Background renderers only qualify when opted in.
        unsafe extern "system" fn find(hwnd: HWND, data: LPARAM) -> BOOL {
            let owners = unsafe { &mut *(data.0 as *mut Vec<u32>) };
            if unsafe { IsWindowVisible(hwnd) }.as_bool()
                && unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } & WS_EX_TOOLWINDOW.0 as isize
                    == 0
                && muelle_shell::tracker::has_title(hwnd)
            {
                let mut owner = 0;
                unsafe {
                    GetWindowThreadProcessId(hwnd, Some(&mut owner));
                }
                owners.push(owner);
            }
            BOOL(1)
        }
        // Share one lazy window enumeration for all Desktop renderers in this
        // process snapshot. Code-only scans never enumerate windows.
        let owners = windows.get_or_insert_with(|| {
            let mut owners = Vec::<u32>::new();
            // SAFETY: The callback runs synchronously while this vector lives.
            unsafe {
                let _ = EnumWindows(Some(find), LPARAM((&raw mut owners) as isize));
            }
            owners
        });
        owners.contains(&pid)
    })
}

pub(super) fn console_image(path: &Path) -> Option<bool> {
    let mut file = fs::File::open(path).ok()?;
    let mut dos = [0u8; 64];
    file.read_exact(&mut dos).ok()?;
    if &dos[..2] != b"MZ" {
        return None;
    }
    let offset = u32::from_le_bytes(dos[60..64].try_into().ok()?);
    if !(64..=1024 * 1024).contains(&offset) {
        return None;
    }
    file.seek(SeekFrom::Start(u64::from(offset))).ok()?;
    let mut pe = [0u8; 94];
    file.read_exact(&mut pe).ok()?;
    if &pe[..4] != b"PE\0\0" {
        return None;
    }
    Some(u16::from_le_bytes([pe[92], pe[93]]) == 3)
}
