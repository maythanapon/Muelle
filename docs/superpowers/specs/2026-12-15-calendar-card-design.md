# Calendar card (menu bar), design

## Intent

This brings the user's Unified Calendar Sidebar gadget (`C:\Users\Ultimate\Repositories\calendar-gadget`) into
Muelle's menu bar, styled like Muelle's own cards (Sound, System). The gadget shows the user's Google, Hotmail
and Thailand-holidays calendars together. Once the card works, the gadget's scheduled sync task is turned off.

## Goals

- **Turning it on:** a new `menu_bar_calendar` setting (`menuBarCalendar`, default off), with a switch in
  Muelle Settings.
- **Opening it:** with the setting on, clicking the menu bar clock opens a Calendar card hanging under the
  clock, like the System card under its readout. With it off, the clock behaves as today. The notification
  bell is unchanged.
- **The card**, top to bottom:
  - **Header:** the month and year, ‹ and › arrows, and a Today button. Today shows the current month and
    clears the selected day.
  - **Grid:** Monday first, six weeks, and weekday initials. Today is filled with the accent. The selected
    day has a ring. Days outside the month are dimmed. Under each day there is one dot per calendar
    (in its colour) that has an event that day.
  - **Calendar chips:** one per enabled calendar, in its colour. Clicking one hides or shows that calendar's
    events everywhere in the card. The choice is remembered.
  - **Agenda:** the heading reads "Upcoming", or the selected day's date. "Upcoming" lists the next 5
    events still running or starting within 60 days, sorted by start, then title. A selected day lists
    every event overlapping that day. Each row has a colour strip, the title (cut short with an ellipsis)
    and a detail line such as "16 Dec · 09:00–10:00" or "16 Dec · All day". If there are none, it says
    "No events".
  - **Status line:** "Synced 13:24" when all calendars are fine. Otherwise it reads e.g. "Hotmail: sync failed"
    or "Hotmail: out of date". "Out of date" means no success in two refresh intervals.
  - **Buttons:** Refresh, which downloads now and is disabled while a download runs. Calendar settings,
    which opens Muelle Settings at the Calendar section.
  - **Last row:** "Open Windows calendar" opens the clock's target app if one is set, else Windows'
    notification centre and calendar. It follows the System card's Task Manager row.
- **Downloading:** Muelle downloads every enabled feed itself.
  - Downloads run on a background thread every 15 minutes while the setting is on, once at start, and on
    Refresh. Feeds download independently.
  - A failure keeps that feed's last good events and marks it "sync failed".
  - A feed that succeeds with no events clears its old events.
- **Offline and restart:** the last good events per feed are saved to a private cache under
  `%LOCALAPPDATA%\Muelle\calendar\`. The card shows them at start before the first download finishes.
- **Feed list:** kept in `%LOCALAPPDATA%\Muelle\calendar.json`, not the roaming `config.json`. Each entry has
  an id, name, colour (`#RRGGBB`), enabled flag and link. The same file holds the hidden-calendar choice.
- **Import:** on first start, when `calendar.json` does not exist, Muelle copies the calendars (name, colour,
  enabled, link) from the gadget's `%LOCALAPPDATA%\CalendarSidebarGadget\settings.json`. This happens once.
- **Settings section:** a "Calendar" section in Muelle Settings, with:
  - the switch;
  - a list of calendars to add or remove, with name, colour, enabled, and a link field that is masked.
    Settings never reads an existing link back to the page. It only shows whether one is set, and accepts a
    new one.

## Calendar semantics (matching the gadget's parser)

- The window runs from 12 months before today to 18 months after.
- Events are half-open `[start, end)`. A zero-length event belongs to the day it starts on.
- **All-day events** are local dates with an exclusive end. With no DTEND or DURATION they last one day.
- **Timed events** are instants shown in Windows' local time zone. Floating times (no TZID and no `Z`) are
  read in local time.
- **Time zones:**
  - A `TZID` that matches a `VTIMEZONE` in the feed uses that block. Its STANDARD and DAYLIGHT observances
    are expanded with their RRULE and RDATE to give transitions.
  - Otherwise the TZID is looked up as an IANA name (chrono-tz).
  - Otherwise it is looked up as a Windows zone name through a mapping table (Outlook uses Windows names).
  - Otherwise the feed fails with an error.
- **Recurrence:** RRULE, RDATE and EXDATE are expanded in wall-clock time in the event's zone, then turned
  into instants. UNTIL, given in UTC, is converted to that wall-clock time first. The `rrule` crate does
  the rule expansion.
  - Overrides (`RECURRENCE-ID`) replace the occurrence they name, including the `THISANDFUTURE` range.
  - `STATUS:CANCELLED` occurrences are dropped.
  - Duplicate revisions of a component keep the highest `SEQUENCE`, then the latest `DTSTAMP`.
- **Text:** text values are unescaped (`\,` `\;` `\n` `\\`), and folded lines are unfolded. A missing
  SUMMARY shows "Untitled event".
- **Event ids** combine the feed id, UID and original start, so a moved occurrence keeps its id.
- **Limits:** a 10 MB body, at most 10,000 occurrences per feed, a bounded number of rule iterations,
  HTTPS only (`webcal://` becomes `https://`), a 30-second timeout, and at most 5 redirects, all HTTPS.
  Breaking a limit fails that feed.

## Privacy

Feed links are secrets. They never appear in logs, status text, error text, the cache, diagnostics or the
Settings page after saving. Error text names only the stage (download, HTTP status, parse, limit).

## Non-goals

- Adding, editing or deleting events. OAuth or account sign-in. Event details beyond title and time
  (location, description). Reminders and notifications.
- Configurable look-ahead, event count or first weekday (fixed at 60 days, 5 and Monday, as the user has
  them today).

## Anti-goals

- The bar never stalls: downloading and parsing never run on the UI thread.
- Nothing downloads while the setting is off.
- A broken feed never hides the other feeds' events or wipes its own last good events.

## Approaches considered

1. Read the gadget's existing sync cache (`events.json`). Cheapest, but Muelle would depend on the
   gadget's PowerShell and .NET sync staying installed.
2. **Chosen by the user:** Muelle downloads and parses the feeds itself, so the gadget can be retired.
3. A month grid with no events. Too small to replace the gadget.

## Calls made by Claude (builder may refine)

- A new crate `crates/muelle-calendar` holds everything that needs no window. It holds the ICS parser, time
  zones, expansion, the month and agenda model, the feed file and import, the cache and the downloader.
  This keeps it unit-testable, like `muelle-weather`. Muelle Settings uses it for the feed file.
- A small ICS reader of our own, rather than the `icalendar` crate's parser, so that unfolding, escaping
  and bad input are under test. Rules come from `rrule`, and zones from `chrono-tz`.
- Month and weekday names follow Windows' locale, as the clock does (`GetDateFormatEx`). New text goes into
  all ten language files of both the dock and Settings.
- The card is about 320 px wide and uses the System card's padding, type, colours and row style.
- Test fixtures are synthetic ICS files, including copies of the gadget's synthetic `tests/fixtures`. They
  never contain the user's real feeds.
- **Feed links at rest** are plain JSON in `%LOCALAPPDATA%\Muelle\calendar.json`, as in the gadget.
  `AppData\Local` is already readable only by the user, and there is no DPAPI.
- **One writer per file.** Settings alone writes `calendar.json`, which holds the feed list. The dock alone
  writes `calendar-view.json`, which holds the hidden calendars, so neither can overwrite the other's
  change. The dock reloads `calendar.json` when the file's modified time changes. It checks on each sync
  tick and when the card opens.
- **A new link drops the old events.** Each feed's cache stores a SHA-256 fingerprint of the link it came
  from. A cache whose fingerprint does not match the current link is ignored and deleted. The fingerprint
  is a one-way hash, never the link.
- **Years are always Gregorian.** Month and weekday names come from the Windows locale
  (`GetLocaleInfoEx`), but the year is printed as a Gregorian number, so a Thai locale never shows 2569
  over a Gregorian grid.
- Turning off the old gadget is a one-time manual step after install, not product code. It means disabling its scheduled task
  (`CalendarSidebarGadget-Refresh-<SID>`). Its files, settings and cache are left in place, so it can be
  turned back on. The user removes the gadget from the Sidebar.
