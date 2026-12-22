//! The calendar card's data: a sync of the user's ICS feeds on a worker
//! thread, once at start, every 15 minutes, when `calendar.json` changes
//! and on the card's Refresh. Nothing runs while the card is off.
use super::{App, MAIN_WINDOW};
use muelle_calendar::{fetch::Http, model, store, sync};
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Instant, SystemTime},
};
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    UI::WindowsAndMessaging::{KillTimer, PostMessageW, SetTimer, WM_APP},
};

/// A sync finished: its snapshot is in the mailbox.
pub(super) const READY: u32 = WM_APP + 116;
/// The card's Refresh.
pub(super) const REFRESH: u32 = WM_APP + 117;
/// A calendar was hidden or shown in a card.
pub(super) const VIEW: u32 = WM_APP + 118;
pub(super) const TIMER: usize = super::CALENDAR_TIMER;

/// Until just after the next whole minute, where events start and reminders
/// fall due. Each minute also looks for a changed feed list; a sync is every
/// 15.
fn next_minute_ms(now_ms: i64) -> u32 {
    60_050 - now_ms.rem_euclid(60_000) as u32
}

#[derive(Default)]
pub(super) struct State {
    on: bool,
    busy: Arc<AtomicBool>,
    mailbox: Arc<Mutex<Option<sync::Snapshot>>>,
    last_sync: Option<Instant>,
    /// `calendar.json`'s time when last synced.
    feeds_seen: Option<SystemTime>,
    /// The events already reminded of; read from disk with the first look.
    reminded: Option<BTreeMap<String, chrono::DateTime<chrono::Utc>>>,
}

fn post(message: u32) {
    let window = MAIN_WINDOW.load(Ordering::Relaxed);
    // SAFETY: Posting to our own main window; a stale handle only fails.
    unsafe {
        let _ = PostMessageW(Some(HWND(window as *mut _)), message, WPARAM(0), LPARAM(0));
    }
}

/// From the card's Refresh button.
pub(crate) fn request_refresh() {
    post(REFRESH);
}

/// From the card's calendar buttons, after `calendar-view.json` changed.
pub(crate) fn view_changed() {
    post(VIEW);
}

impl App {
    /// Starts or stops the calendar to match the settings.
    pub(super) fn sync_calendar(&mut self) {
        let on = self.config.menu_bar && self.config.menu_bar_calendar;
        if on == self.calendar.on {
            // A bar made again (the menu bar turned off and on) starts empty.
            if on && self.menubar.as_ref().is_some_and(|bar| !bar.has_calendar()) {
                self.show_calendar(sync::cached(&store::default_dir(), &model::windows_local));
            }
            return;
        }
        self.calendar.on = on;
        let hwnd = HWND(MAIN_WINDOW.load(Ordering::Relaxed) as *mut _);
        if !on {
            // SAFETY: A timer on our own window.
            unsafe {
                let _ = KillTimer(Some(hwnd), TIMER);
            }
            self.calendar.last_sync = None;
            self.calendar.feeds_seen = None;
            return;
        }
        let dir = store::default_dir();
        if let Err(error) = store::import_gadget(&dir, &store::gadget_settings()) {
            muelle_shell::log::line(&format!("calendario: importación ({})", error.kind()));
        }
        self.show_calendar(sync::cached(&dir, &model::windows_local));
        self.arm_calendar_timer();
        self.start_calendar_sync();
    }

    fn arm_calendar_timer(&self) {
        let hwnd = HWND(MAIN_WINDOW.load(Ordering::Relaxed) as *mut _);
        // SAFETY: A timer on our own window; setting it again replaces it.
        unsafe {
            SetTimer(
                Some(hwnd),
                TIMER,
                next_minute_ms(chrono::Utc::now().timestamp_millis()),
                None,
            );
        }
    }

    /// Shows the reminders due now, once the bar is in sight.
    pub(super) fn calendar_remind(&mut self) {
        let lead = self.config.menu_bar_calendar_reminder;
        if !self.calendar.on || lead == 0 {
            return;
        }
        let Some(bar) = &mut self.menubar else {
            return;
        };
        let dir = store::default_dir();
        let reminded = self
            .calendar
            .reminded
            .get_or_insert_with(|| store::load_reminded(&dir));
        match bar.remind(&self.gfx, lead, reminded) {
            Ok(true) => {
                if let Err(error) = store::save_reminded(&dir, reminded) {
                    muelle_shell::log::line(&format!("calendario: avisos ({})", error.kind()));
                }
            }
            Ok(false) => {}
            Err(error) => muelle_shell::log::line(&format!("calendario: {error:#}")),
        }
    }

    /// Each minute: the next event and reminders, and a sync when 15 minutes have passed or the feed list changed.
    pub(super) fn calendar_tick(&mut self) {
        if !self.calendar.on {
            return;
        }
        self.arm_calendar_timer();
        if let Some(bar) = &mut self.menubar
            && let Err(error) = bar.update_next_event(&self.gfx)
        {
            muelle_shell::log::line(&format!("calendario: {error:#}"));
        }
        self.calendar_remind();
        let due = self
            .calendar
            .last_sync
            .is_none_or(|at| at.elapsed().as_secs() >= u64::from(model::REFRESH_MINUTES) * 60);
        let changed = store::modified(&store::default_dir()) != self.calendar.feeds_seen;
        if due || changed {
            self.start_calendar_sync();
        }
    }

    pub(super) fn calendar_refresh(&mut self) {
        if self.calendar.on {
            self.start_calendar_sync();
        }
    }

    /// The card's hidden calendars changed in one bar: every bar follows.
    pub(super) fn calendar_view(&mut self) {
        let hidden = store::load_hidden(&store::default_dir());
        if let Some(bar) = &mut self.menubar
            && let Err(error) = bar.set_calendar_hidden(&self.gfx, &hidden)
        {
            muelle_shell::log::line(&format!("calendario: {error:#}"));
        }
    }

    fn start_calendar_sync(&mut self) {
        if self.calendar.busy.swap(true, Ordering::AcqRel) {
            return;
        }
        let dir = store::default_dir();
        self.calendar.last_sync = Some(Instant::now());
        self.calendar.feeds_seen = store::modified(&dir);
        if let Some(bar) = &mut self.menubar {
            let _ = bar.set_calendar_refreshing(&self.gfx, true);
        }
        let busy = self.calendar.busy.clone();
        let mailbox = self.calendar.mailbox.clone();
        let spawned = thread::Builder::new()
            .name("calendar sync".into())
            .spawn(move || {
                let snapshot = match Http::new() {
                    Ok(http) => sync::sync_all(
                        &dir,
                        &http,
                        chrono::Utc::now(),
                        chrono::Local::now().date_naive(),
                        &model::windows_local,
                    ),
                    Err(_) => sync::cached(&dir, &model::windows_local),
                };
                if let Ok(mut slot) = mailbox.lock() {
                    *slot = Some(snapshot);
                }
                busy.store(false, Ordering::Release);
                post(READY);
            });
        if spawned.is_err() {
            self.calendar.busy.store(false, Ordering::Release);
        }
    }

    pub(super) fn calendar_ready(&mut self) {
        let snapshot = self
            .calendar
            .mailbox
            .lock()
            .ok()
            .and_then(|mut slot| slot.take());
        if let Some(snapshot) = snapshot
            && self.calendar.on
        {
            self.show_calendar(snapshot);
        }
    }

    fn show_calendar(&mut self, snapshot: sync::Snapshot) {
        let hidden = store::load_hidden(&store::default_dir());
        if let Some(bar) = &mut self.menubar
            && let Err(error) = bar.set_calendar(&self.gfx, Some(Arc::new(snapshot)), &hidden)
        {
            muelle_shell::log::line(&format!("calendario: {error:#}"));
        }
        self.calendar_remind();
    }
}

#[cfg(test)]
mod tests {
    use super::next_minute_ms;

    #[test]
    fn the_minute_timer_lands_just_after_each_whole_minute() {
        assert_eq!(next_minute_ms(0), 60_050);
        assert_eq!(next_minute_ms(59_999), 51);
        assert_eq!(next_minute_ms(90_000), 30_050);
    }
}
