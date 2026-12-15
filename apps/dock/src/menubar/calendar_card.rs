//! The Calendar card under the clock: the month, the user's calendars, the
//! next events and how the last sync went. The app syncs (`app/calendar.rs`);
//! this draws what it hands over.

use super::MenuBar;
use crate::gfx::Gfx;
use anyhow::Result;
use chrono::NaiveDate;
use muelle_calendar::sync::Snapshot;
use std::{collections::HashSet, sync::Arc};

/// What the card shows; each bar (one per display) keeps its own month
/// and selected day.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct CalendarState {
    /// `None` until the app hands over the first one.
    pub snapshot: Option<Arc<Snapshot>>,
    pub hidden: HashSet<String>,
    /// The first of the month shown; `None` for the current month.
    pub month: Option<NaiveDate>,
    pub selected: Option<NaiveDate>,
    /// A sync is running: Refresh is disabled.
    pub refreshing: bool,
}

impl MenuBar {
    /// The feeds and events from the app's last sync, on every bar.
    pub fn set_calendar(
        &mut self,
        gfx: &Gfx,
        snapshot: Option<Arc<Snapshot>>,
        hidden: &HashSet<String>,
    ) -> Result<()> {
        self.each_bar(|bar| {
            bar.calendar.snapshot.clone_from(&snapshot);
            bar.calendar.hidden.clone_from(hidden);
            bar.calendar.refreshing = false;
            bar.refresh(gfx)
        })
    }

    /// The calendars hidden in the card, on every bar.
    pub fn set_calendar_hidden(&mut self, gfx: &Gfx, hidden: &HashSet<String>) -> Result<()> {
        self.each_bar(|bar| {
            bar.calendar.hidden.clone_from(hidden);
            bar.refresh(gfx)
        })
    }

    /// A sync started; `set_calendar` ends it.
    pub fn set_calendar_refreshing(&mut self, gfx: &Gfx, refreshing: bool) -> Result<()> {
        self.each_bar(|bar| {
            bar.calendar.refreshing = refreshing;
            bar.refresh(gfx)
        })
    }

    /// Whether the app has handed this bar its calendar yet.
    pub fn has_calendar(&self) -> bool {
        self.calendar.snapshot.is_some()
    }
}
