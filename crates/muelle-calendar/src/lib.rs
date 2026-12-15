//! The user's ICS calendars: reading, time zones, recurrence, the month and
//! agenda model, the private files, and downloading. Nothing here needs a
//! window; the dock and Settings both use it.

pub mod ics;

pub use ics::{Component, Error, Property};
