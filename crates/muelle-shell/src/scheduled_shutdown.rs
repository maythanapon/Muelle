//! A shutdown at a later time, on Windows' own timer (the one `shutdown -s
//! -t` sets), so Windows warns before it and `shutdown -a` cancels it. Apps
//! are forced closed: nobody is there to answer a "save changes?" prompt.
//!
//! Windows can't say whether a shutdown is pending or when, so the deadline
//! is remembered in a file, with the boot it belongs to: a Muelle restart
//! shows it again, a PC restart (which cancels the timer) forgets it.

/// What the file holds: when it shuts down, and when this boot began, both
/// in Unix seconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Saved {
    pub deadline: i64,
    pub boot: i64,
}

use std::{
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

use windows::{
    Win32::{
        Foundation::ERROR_NO_SHUTDOWN_IN_PROGRESS,
        System::{
            Shutdown::{
                AbortSystemShutdownW, InitiateSystemShutdownExW, SHTDN_REASON_FLAG_PLANNED,
                SHTDN_REASON_MAJOR_OTHER, SHUTDOWN_REASON,
            },
            SystemInformation::GetTickCount64,
        },
    },
    core::{PCWSTR, Result},
};

/// Windows' longest shutdown timer: ten years.
const MAX_DELAY: i64 = 315_360_000;

/// Seconds from `now` to `deadline`, if Windows can time it.
pub fn delay_seconds(now: i64, deadline: i64) -> Option<u32> {
    let delay = deadline - now;
    (delay > 0 && delay <= MAX_DELAY).then_some(delay as u32)
}

/// Whether `saved` is a shutdown still to come on this boot. A boot's start,
/// worked out again from the uptime, can differ by a second or two.
pub fn still_pending(saved: Saved, boot: i64, now: i64) -> bool {
    (saved.boot - boot).abs() <= 60 && saved.deadline > now
}

fn format(saved: Saved) -> String {
    format!("{} {}", saved.deadline, saved.boot)
}

fn parse(text: &str) -> Option<Saved> {
    let mut parts = text.split_whitespace().map(str::parse::<i64>);
    let deadline = parts.next()?.ok()?;
    let boot = parts.next()?.ok()?;
    Some(Saved { deadline, boot })
}

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs() as i64)
}

/// When this boot began, in Unix seconds.
fn boot() -> i64 {
    // SAFETY: No arguments.
    let uptime = unsafe { GetTickCount64() } / 1_000;
    now() - uptime as i64
}

fn store_path() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|folder| {
        PathBuf::from(folder)
            .join("Muelle")
            .join("scheduled-shutdown.txt")
    })
}

/// Asks Windows to shut down at `deadline` (Unix seconds), forcing apps
/// closed, and remembers it. Fails if one is already pending (error 1190).
pub fn schedule(deadline: i64) -> Result<()> {
    let delay = delay_seconds(now(), deadline)
        .ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_INVALIDARG))?;
    crate::session::allow_shutdown()?;
    let reason = SHUTDOWN_REASON(SHTDN_REASON_MAJOR_OTHER.0 | SHTDN_REASON_FLAG_PLANNED.0);
    // SAFETY: This PC, no message, scalar arguments otherwise.
    unsafe {
        InitiateSystemShutdownExW(PCWSTR::null(), PCWSTR::null(), delay, true, false, reason)?;
    }
    if let Some(path) = store_path() {
        let saved = Saved {
            deadline,
            boot: boot(),
        };
        if let Err(error) = std::fs::write(&path, format(saved)) {
            crate::log::line(&format!("guardar apagado programado: {error}"));
        }
    }
    Ok(())
}

/// Cancels a pending shutdown, ours or another tool's, and forgets ours.
/// `Ok(false)` if Windows had none.
pub fn cancel() -> Result<bool> {
    crate::session::allow_shutdown()?;
    // SAFETY: This PC.
    let result = unsafe { AbortSystemShutdownW(PCWSTR::null()) };
    let pending = match result {
        Ok(()) => true,
        Err(error) if error.code() == ERROR_NO_SHUTDOWN_IN_PROGRESS.to_hresult() => false,
        Err(error) => return Err(error),
    };
    forget();
    Ok(pending)
}

/// The deadline of a shutdown this PC scheduled through us on this boot and
/// still to come; a stale file is removed.
pub fn restore() -> Option<i64> {
    let saved = parse(&std::fs::read_to_string(store_path()?).ok()?)?;
    if still_pending(saved, boot(), now()) {
        Some(saved.deadline)
    } else {
        forget();
        None
    }
}

/// Forgets the saved deadline, once it has passed or was cancelled.
pub fn forget() {
    if let Some(path) = store_path() {
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_deadline_reads_back() {
        let saved = Saved {
            deadline: 1_800_000_000,
            boot: 1_799_990_000,
        };
        assert_eq!(parse(&format(saved)), Some(saved));
        assert_eq!(parse("garbage"), None);
        assert_eq!(parse(""), None);
    }

    #[test]
    fn only_a_future_deadline_of_this_boot_is_still_pending() {
        let saved = Saved {
            deadline: 10_000,
            boot: 1_000,
        };
        // This boot: its start, read again, wobbles by a second or two.
        assert!(still_pending(saved, 1_002, 9_000));
        // Already past.
        assert!(!still_pending(saved, 1_000, 10_000));
        // The PC restarted since: Windows dropped the timer.
        assert!(!still_pending(saved, 5_000, 9_000));
    }

    #[test]
    fn delays_are_whole_seconds_within_windows_limit() {
        assert_eq!(delay_seconds(100, 160), Some(60));
        assert_eq!(delay_seconds(100, 100), None);
        assert_eq!(delay_seconds(100, 50), None);
        assert_eq!(delay_seconds(0, 315_360_001), None);
    }
}
