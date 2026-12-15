//! A shutdown at a later time, on Windows' own timer (the one `shutdown -s
//! -t` sets), so Windows warns before it and `shutdown -a` cancels it. Apps
//! are forced closed: nobody is there to answer a "save changes?" prompt.
//!
//! Windows can't say whether a shutdown is pending or when, so the deadline
//! is remembered in a file. Windows' timer counts a delay, not a time of day,
//! so the deadline is kept in seconds since the PC started, which a clock
//! change doesn't move, together with the sign-in it belongs to: a Muelle
//! restart shows it again; a restart, or a shutdown with Fast Startup (which
//! keeps the uptime counting but ends the sign-in), forgets it.

use std::{
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

use windows::{
    Win32::{
        Foundation::{
            E_INVALIDARG, ERROR_NO_SHUTDOWN_IN_PROGRESS, ERROR_SHUTDOWN_IS_SCHEDULED, HANDLE,
        },
        Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_STATISTICS, TokenStatistics},
        System::{
            Shutdown::{
                AbortSystemShutdownW, InitiateSystemShutdownExW, SHTDN_REASON_FLAG_PLANNED,
                SHTDN_REASON_MAJOR_OTHER, SHUTDOWN_REASON,
            },
            SystemInformation::GetTickCount64,
            Threading::{GetCurrentProcess, OpenProcessToken},
        },
    },
    core::{Error, PCWSTR, Result},
};

/// Windows' longest shutdown timer: ten years.
const MAX_DELAY: i64 = 315_360_000;

/// What the file holds, in seconds since the PC started: when it shuts
/// down and when that was asked; and the sign-in it was asked in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Saved {
    pub deadline: u64,
    pub scheduled: u64,
    pub session: u64,
}

/// Seconds from `now` to `deadline`, if Windows can time it.
pub fn delay_seconds(now: i64, deadline: i64) -> Option<u32> {
    let delay = deadline - now;
    (delay > 0 && delay <= MAX_DELAY).then_some(delay as u32)
}

/// Whether `saved` is a shutdown still to come: the same sign-in, the uptime
/// not begun again since, the deadline ahead.
pub fn still_pending(saved: Saved, uptime: u64, session: u64) -> bool {
    saved.session == session && uptime >= saved.scheduled && uptime < saved.deadline
}

fn format(saved: Saved) -> String {
    format!("{} {} {}", saved.deadline, saved.scheduled, saved.session)
}

fn parse(text: &str) -> Option<Saved> {
    let mut parts = text.split_whitespace().map(str::parse::<u64>);
    Some(Saved {
        deadline: parts.next()?.ok()?,
        scheduled: parts.next()?.ok()?,
        session: parts.next()?.ok()?,
    })
}

/// The time of day, in Unix seconds.
pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs() as i64)
}

/// Seconds since the PC started, as Windows' shutdown timer counts.
pub fn uptime() -> u64 {
    // SAFETY: No arguments.
    unsafe { GetTickCount64() / 1_000 }
}

/// Seconds left until `deadline` (in uptime seconds).
pub fn remaining(deadline: u64) -> i64 {
    deadline as i64 - uptime() as i64
}

/// This sign-in's identity, new at each sign-in, Fast Startup's included.
fn session() -> u64 {
    let mut raw = HANDLE::default();
    // SAFETY: A pseudo handle for this process and a valid output.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) }.is_err() {
        return 0;
    }
    // SAFETY: OpenProcessToken transferred one valid, uniquely owned handle.
    let token = unsafe { OwnedHandle::from_raw_handle(raw.0) };
    let mut statistics = TOKEN_STATISTICS::default();
    let mut size = 0;
    // SAFETY: The buffer is a TOKEN_STATISTICS of the size given.
    let read = unsafe {
        GetTokenInformation(
            HANDLE(token.as_raw_handle()),
            TokenStatistics,
            Some((&raw mut statistics).cast()),
            size_of::<TOKEN_STATISTICS>() as u32,
            &mut size,
        )
    };
    if read.is_err() {
        return 0;
    }
    let id = statistics.AuthenticationId;
    (u64::from(id.HighPart as u32) << 32) | u64::from(id.LowPart)
}

fn store_path() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|folder| PathBuf::from(folder).join("Muelle"))
}

fn initiate(delay: u32) -> Result<()> {
    let reason = SHUTDOWN_REASON(SHTDN_REASON_MAJOR_OTHER.0 | SHTDN_REASON_FLAG_PLANNED.0);
    // SAFETY: This PC, no message, scalar arguments otherwise.
    unsafe { InitiateSystemShutdownExW(PCWSTR::null(), PCWSTR::null(), delay, true, false, reason) }
}

/// Asks Windows to shut down in `delay` seconds, forcing apps closed, and
/// remembers it. One already pending, set by another tool or lost track of,
/// is replaced: the user just chose a time. Returns the deadline in uptime
/// seconds.
pub fn schedule(delay: u32) -> Result<u64> {
    if i64::from(delay) > MAX_DELAY || delay == 0 {
        return Err(Error::from(E_INVALIDARG));
    }
    crate::session::allow_shutdown()?;
    let scheduled = uptime();
    match initiate(delay) {
        Err(error) if error.code() == ERROR_SHUTDOWN_IS_SCHEDULED.to_hresult() => {
            // SAFETY: This PC.
            unsafe { AbortSystemShutdownW(PCWSTR::null())? };
            initiate(delay)?;
        }
        other => other?,
    }
    let saved = Saved {
        deadline: scheduled + u64::from(delay),
        scheduled,
        session: session(),
    };
    if let Some(folder) = store_path() {
        let written = std::fs::create_dir_all(&folder)
            .and_then(|()| std::fs::write(folder.join(FILE), format(saved)));
        if let Err(error) = written {
            crate::log::line(&format!("guardar apagado programado: {error}"));
        }
    }
    Ok(saved.deadline)
}

const FILE: &str = "scheduled-shutdown.txt";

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

/// The deadline (uptime seconds) of a shutdown scheduled through us in this
/// sign-in and still to come; a stale file is removed.
pub fn restore() -> Option<u64> {
    let saved = parse(&std::fs::read_to_string(store_path()?.join(FILE)).ok()?)?;
    if still_pending(saved, uptime(), session()) {
        Some(saved.deadline)
    } else {
        forget();
        None
    }
}

/// Forgets the saved deadline, once it has passed or was cancelled.
pub fn forget() {
    if let Some(folder) = store_path() {
        let _ = std::fs::remove_file(folder.join(FILE));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAVED: Saved = Saved {
        deadline: 10_000,
        scheduled: 1_000,
        session: 77,
    };

    #[test]
    fn a_saved_deadline_reads_back() {
        assert_eq!(parse(&format(SAVED)), Some(SAVED));
        assert_eq!(parse("garbage"), None);
        assert_eq!(parse("1 2"), None);
        assert_eq!(parse(""), None);
    }

    #[test]
    fn only_a_future_deadline_of_this_session_and_boot_is_still_pending() {
        assert!(still_pending(SAVED, 9_000, 77));
        // Already past.
        assert!(!still_pending(SAVED, 10_000, 77));
        // A new sign-in, as after Fast Startup: Windows dropped the timer
        // though the uptime kept counting.
        assert!(!still_pending(SAVED, 9_000, 78));
        // A real restart: the uptime began again below when it was set.
        assert!(!still_pending(SAVED, 500, 77));
    }

    #[test]
    fn delays_are_whole_seconds_within_windows_limit() {
        assert_eq!(delay_seconds(100, 160), Some(60));
        assert_eq!(delay_seconds(100, 100), None);
        assert_eq!(delay_seconds(100, 50), None);
        assert_eq!(delay_seconds(0, 315_360_001), None);
    }
}
