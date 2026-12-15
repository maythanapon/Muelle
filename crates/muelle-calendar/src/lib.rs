//! The user's ICS calendars: reading, time zones, recurrence, the month and
//! agenda model, the private files, and downloading. Nothing here needs a
//! window; the dock and Settings both use it.
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

pub mod expand;
pub mod fetch;
pub mod ics;
pub mod model;
mod recur;
pub mod store;
pub mod sync;
pub mod time;
pub mod zone;

pub use ics::{Component, Error, Property};
