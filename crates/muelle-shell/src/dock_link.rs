//! How other Muelle processes talk to the running dock.

use windows::{
    Win32::{
        Foundation::{LPARAM, WPARAM},
        System::DataExchange::COPYDATASTRUCT,
        UI::WindowsAndMessaging::{
            FindWindowW, PostMessageW, RegisterWindowMessageW, SMTO_ABORTIFHUNG,
            SPI_SETDESKWALLPAPER, SendMessageTimeoutW, WM_COPYDATA, WM_SETTINGCHANGE,
        },
    },
    core::{PCWSTR, w},
};

pub const DOCK_WINDOW_CLASS: PCWSTR = w!("MuelleWindow");
/// Name of the registered window message meaning "the configuration file changed".
pub const CONFIG_CHANGED: PCWSTR = w!("Muelle.ConfigChanged");
/// A direct selection in Settings requests a finite preview after reloading.
pub const PREVIEW_MASCOT: usize = 1;
/// `dwData` of the `WM_COPYDATA` that pins or unpins the app it carries: the
/// pins are the dock's own, so other processes ask for them.
const PIN: usize = 0x4D50_0001;
const UNPIN: usize = 0x4D50_0000;
/// The longest id taken, in UTF-16 units.
const LONGEST_ID: usize = 4096;

/// Has the dock pin or unpin the app `id`. `false` if it did not hear.
#[must_use]
pub fn set_pinned(id: &str, pinned: bool) -> bool {
    let text: Vec<u16> = id.encode_utf16().collect();
    let data = COPYDATASTRUCT {
        dwData: if pinned { PIN } else { UNPIN },
        cbData: (text.len() * 2) as u32,
        lpData: text.as_ptr().cast_mut().cast(),
    };
    let mut heard = 0;
    // SAFETY: Windows copies the data to the dock; it outlives the call, which
    // gives up on a dock that does not answer.
    unsafe {
        FindWindowW(DOCK_WINDOW_CLASS, None).is_ok_and(|dock| {
            let data = LPARAM(&raw const data as isize);
            SendMessageTimeoutW(
                dock,
                WM_COPYDATA,
                WPARAM(0),
                data,
                SMTO_ABORTIFHUNG,
                1000,
                Some(&raw mut heard),
            );
            heard == 1
        })
    }
}

/// What a `WM_COPYDATA` from [`set_pinned`] asks for: the app, and whether to
/// pin it. `None` for anything else.
///
/// # Safety
/// `data` must be the `LPARAM` of a `WM_COPYDATA` being handled.
#[must_use]
pub unsafe fn pin_request(data: LPARAM) -> Option<(String, bool)> {
    // SAFETY: Upheld by the caller; the text is read within its stated size,
    // whatever its alignment.
    unsafe {
        let data = (data.0 as *const COPYDATASTRUCT).as_ref()?;
        let pinned = match data.dwData {
            PIN => true,
            UNPIN => false,
            _ => return None,
        };
        let length = data.cbData as usize / 2;
        if data.lpData.is_null() || length == 0 || length > LONGEST_ID {
            return None;
        }
        let text: Vec<u16> = (0..length)
            .map(|i| data.lpData.cast::<u16>().add(i).read_unaligned())
            .collect();
        Some((String::from_utf16(&text).ok()?, pinned))
    }
}

/// `true` if a dock is running in this session.
#[must_use]
pub fn is_running() -> bool {
    // SAFETY: Read-only window lookup.
    unsafe { FindWindowW(DOCK_WINDOW_CLASS, None).is_ok() }
}

/// Tells the dock, if it is running, to reload its configuration. A window
/// message instead of a file watcher: the dock spends nothing while idle.
pub fn notify_config_changed() {
    notify_config_changed_with_preview(false);
}

/// Like `notify_config_changed`, with an explicit selection preview. No
/// character or pointer crosses processes; the saved config stays authoritative.
pub fn notify_config_changed_with_preview(preview_mascot: bool) {
    // SAFETY: Looks up a window and posts a message without associated data.
    unsafe {
        if let Ok(dock) = FindWindowW(DOCK_WINDOW_CLASS, None) {
            let message = RegisterWindowMessageW(CONFIG_CHANGED);
            let _ = PostMessageW(
                Some(dock),
                message,
                WPARAM(if preview_mascot { PREVIEW_MASCOT } else { 0 }),
                LPARAM(0),
            );
        }
    }
}

/// Refreshes Muelle's backdrop after a successful wallpaper change. Posting
/// only to our window neither waits for nor wakes unrelated applications.
pub fn notify_wallpaper_changed() {
    // SAFETY: No pointers or borrowed data cross the process boundary.
    unsafe {
        if let Ok(dock) = FindWindowW(DOCK_WINDOW_CLASS, None) {
            let _ = PostMessageW(
                Some(dock),
                WM_SETTINGCHANGE,
                WPARAM(SPI_SETDESKWALLPAPER.0 as usize),
                LPARAM(0),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_whole_pin_request_is_taken() {
        let text: Vec<u16> = r"shell:AppsFolder\Ñandú!App".encode_utf16().collect();
        let ask = |kind, size: usize| {
            let data = COPYDATASTRUCT {
                dwData: kind,
                cbData: size as u32,
                lpData: text.as_ptr().cast_mut().cast(),
            };
            // SAFETY: The structure and its text outlive the call.
            unsafe { pin_request(LPARAM(&raw const data as isize)) }
        };
        let id = r"shell:AppsFolder\Ñandú!App".to_owned();
        assert_eq!(ask(PIN, text.len() * 2), Some((id.clone(), true)));
        assert_eq!(ask(UNPIN, text.len() * 2), Some((id, false)));
        assert_eq!(ask(7, text.len() * 2), None);
        assert_eq!(ask(PIN, 0), None);
        assert_eq!(ask(PIN, 2 * LONGEST_ID + 2), None);
    }
}
