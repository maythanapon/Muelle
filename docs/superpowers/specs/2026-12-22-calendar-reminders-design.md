# Next event and reminders (menu bar), design

## Intent

The user always wants to see what comes next, however far off: on Sunday the bar already shows Saturday's
event. A pop-up then warns shortly before a timed event starts. Builds on the Calendar card.

## Next event, beside the clock

- Always shown while the Calendar card is on: a dot in the calendar's colour, when, and the title.
- When: `14:00` today, `Sat 14:00` within the next six days, `3 Jan` further off. All-day: `Sat` or `3 Jan`.
- It is the first event that has not started, all-day ones included, with no limit on how far ahead.
  Calendars hidden in the card are skipped. With none, nothing shows.
- Long titles are cut short; the tooltip gives the full title and time. On very narrow bars it is left out.
- Clicking it opens the Calendar card on that day.
- Setting `menuBarCalendarNext`, on by default. Titles are visible to anyone who sees the screen.

## Reminder pop-up

- The notch grows into a notice, as for Claude Code, for 10 seconds: title, "in 10 min · 14:00", Open.
- Setting `menuBarCalendarReminder`: minutes before the start, 0 for off, 10 by default.
- Once per event and start time, also across restarts (`calendar-reminded.json`). A moved event reminds again.
- Timed events only. Starting or waking late still reminds, if the event has not started.
- Over a full-screen app it waits, and shows on leaving it if the event has not started.
- Several due together: the first, and "+1 more". A Claude Code notice goes first; the reminder follows.

## Non-goals

Snooze, sounds, Windows notifications, a different lead time per calendar.

## Approaches

1. **Chosen:** a label beside the clock plus the notch notice. Reuses the synced events and the notice.
2. Windows notifications: kept in the notification centre, but need app registration and look foreign.
3. The pop-up alone: does not show an event that is days away, which the user asked for.
