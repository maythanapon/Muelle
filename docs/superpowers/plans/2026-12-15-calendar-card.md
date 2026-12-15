# Calendar Card Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A Calendar card under the menu bar clock. It shows the user's ICS feeds, which Muelle downloads and
expands itself.

**Architecture:**
- A new crate, `crates/muelle-calendar`, holds everything that needs no window: the ICS reader, time zones,
  recurrence expansion, the month and agenda model, the files, and download and sync. Its tests are unit
  tests.
- The dock runs syncs on a worker thread and hands a `CalendarView` snapshot to the menu bar. The menu bar
  draws `Island::Calendar` the way it draws `Island::System`.
- Muelle Settings edits `calendar.json` through the same crate.

**Tech Stack:** Rust 2024, `rrule` 0.14, `chrono` and `chrono-tz` 0.10, `reqwest` 0.13 blocking with rustls,
`sha2`, windows-rs (ICU for Windows zone names, `GetLocaleInfoEx`), Windows.UI.Composition, Tauri with React.

**Spec:** `docs/superpowers/specs/2026-12-15-calendar-card-design.md`

## Global Constraints

- Feed links never appear in logs, status, error text, caches, diagnostics or the Settings page after
  saving. Errors name a stage only.
- Window: 12 months before today to 18 months after. Upcoming: 5 events within 60 days. Monday first. Sync
  every 15 minutes. "Out of date" means no success in 2 intervals.
- Limits: a 10 MB body, 10,000 occurrences per feed, HTTPS only (`webcal://` becomes `https://`), a 30 s
  timeout, at most 5 redirects, all HTTPS, and no credentials in the URL.
- `menu_bar_calendar` (`menuBarCalendar`) defaults to `false`.
- Settings is the only writer of `calendar.json`. The dock is the only writer of `calendar-view.json`.
- Every new UI string goes into all ten files in `apps/dock/src/strings/` and, for Settings, all ten in
  `apps/settings/src/i18n/`.
- Test fixtures are synthetic only. Never read or copy the user's `%LOCALAPPDATA%` feed files into tests.
- Commits go to local `main`. Never commit `apps/settings/src-tauri/gen/schemas/*`.

## Review Focus

- **A feed with CRLF, a BOM, or lines folded in the middle of a multi-byte character (Thai)** should parse
  to the right text. Test: `ics::thai_title_folded_mid_character_survives` in Task 1.
- **A recurring weekly event across a DST change in its own zone** should keep its wall time.
  Test: `expand::weekly_keeps_wall_time_across_dst` in Task 3.
- **A feed whose server returns an HTML login page (200, not ICS)** should fail that feed and keep its old
  events. Test: `sync::html_body_is_a_failure_and_keeps_last_good` in Task 6.
- **Editing the feed list in Settings while the dock is syncing** should pick up the new list on the next
  tick without a restart. Test: `store::reload_when_modified_time_changes` in Task 5.
- **Day cells at month and year boundaries** (31 Dec to 1 Jan, a February that starts on Monday) should
  show the right days. Test: `model::cells_cover_six_monday_weeks_across_year_end` in Task 4.

---

### Task 1: Crate and ICS reader

**Files:**
- Create: `crates/muelle-calendar/Cargo.toml`, `src/lib.rs`, `src/ics.rs`
- Modify: root `Cargo.toml` (`[workspace.dependencies] muelle-calendar = { path = "crates/muelle-calendar" }`)

**Interfaces:**
- Produces:
  - `pub struct Property { pub name: String, pub params: Vec<(String, String)>, pub value: String }`,
    where `name` and param keys are uppercased.
  - `impl Property { fn param(&self, key) -> Option<&str>; fn text(&self) -> String }`. `text()` unescapes
    `\\ \, \; \n \N`.
  - `pub struct Component { pub name: String, pub props: Vec<Property>, pub children: Vec<Component> }`.
  - `impl Component { fn get(&self, name) -> Option<&Property>; fn all(&self, name) -> impl Iterator }`.
  - `pub fn parse(text: &str) -> Result<Component, Error>`. It returns the VCALENDAR.
  - `pub enum Error { Envelope, Syntax(&'static str), Limit(&'static str), Zone, Download(&'static str), Http(u16), Io }`.
    It carries no feed text.

- [ ] **Step 1: Write the failing tests.** Each is one `#[test]` in `ics.rs`:
  - `unfolds_and_unescapes`: `"SUMMARY:Escaped\\, comma\\;\r\n  folded text"` gives text
    `"Escaped, comma; folded text"`.
  - `params_and_quoted_colons`: `DTSTART;TZID="A:B";VALUE=DATE-TIME:20260101T000000` gives
    `param("TZID") == Some("A:B")`.
  - `thai_title_folded_mid_character_survives`: the UTF-8 bytes of "ประชุมทีม" are split across a fold
    (the text is built with byte slicing on a boundary inside a char, then decoded lossily per line). It
    must come back whole. Unfold must happen on bytes before UTF-8 decoding, so `parse` takes `&[u8]`.
    Change the signature to `pub fn parse(bytes: &[u8]) -> Result<Component, Error>`.
  - `bom_and_lf_only_accepted`.
  - `missing_end_vcalendar_is_envelope_error`.
  - `nested_components`: VEVENT and VTIMEZONE with STANDARD and DAYLIGHT become children.
- [ ] **Step 2:** `cargo test -p muelle-calendar` fails (no crate or functions).
- [ ] **Step 3:** Implement it. Unfold CRLF or LF followed by a space or tab on the raw bytes, then decode
  UTF-8 lossily. Track BEGIN and END on a stack. A mismatched END is `Syntax`.
- [ ] **Step 4:** The tests pass.
- [ ] **Step 5:** Commit `calendar: ICS reader`.

### Task 2: Date values and time zones

**Files:** Create `src/time.rs`, `src/zone.rs`. Copy the gadget's `tests/fixtures/*.ics` into
`crates/muelle-calendar/tests/fixtures/` (they are synthetic).

**Interfaces:**
- Produces:
  - `pub enum When { Date(NaiveDate), Floating(NaiveDateTime), Utc(NaiveDateTime), Zoned(NaiveDateTime, String) }`
  - `pub fn when(prop: &Property) -> Result<When, Error>`. It reads `VALUE=DATE` or an 8-digit date, `...Z`
    and `TZID`.
  - `pub fn duration(value: &str) -> Result<chrono::Duration, Error>` for RFC 5545 `P1W`, `P1DT2H` and `-PT15M`.
  - `pub struct Zones`, built by `Zones::from_calendar(cal: &Component, until: NaiveDate) -> Result<Zones, Error>`.
  - `impl Zones { fn to_utc(&self, local: NaiveDateTime, tzid: &str) -> Result<DateTime<Utc>, Error>; fn to_wall(&self, utc: DateTime<Utc>, tzid: &str) -> Result<NaiveDateTime, Error> }`
  - Lookup order: the embedded VTIMEZONE, then `chrono_tz::Tz::from_str`, then the Windows name through ICU
    (`ucal_getTimeZoneIDForWindowsID` in the `windows` crate's `Win32_Globalization`) and chrono-tz,
    else `Error::Zone`.
  - Embedded zones are a sorted transition list (instant and offset after). The span before the first
    transition uses that observance's TZOFFSETFROM. A nonexistent local time (the DST gap) resolves with
    the offset before the gap. An ambiguous one takes the earlier instant.

- [ ] **Step 1: Write the failing tests:**
  - `embedded_fixed_offset`: Custom/Synthetic 2026-03-05 12:00 is 06:30Z.
  - `embedded_recurring_dst`: Custom/Daylight 01:30 to 03:30 on 2026-03-08 is 1 h.
  - `before_first_transition_uses_offset_from`: Custom/Late gives 10Z on Mar 5 and 09Z on Jul 1.
  - `iana_zone`: `Europe/Madrid` 2026-07-01 12:00 is 10:00Z.
  - `windows_zone_name`: `SE Asia Standard Time` 2026-01-01 12:00 is 05:00Z.
  - `unknown_zone_errors`.
  - `durations`.
- [ ] **Step 2:** The tests fail.
- [ ] **Step 3:** Implement it. Observance RRULEs expand with `rrule` (DTSTART as naive UTC wall time), up
  to `until` plus 2 years, with at most 10,000 transitions.
- [ ] **Step 4:** The tests pass.
- [ ] **Step 5:** Commit `calendar: date values and time zones`.

### Task 3: Occurrence expansion

**Files:** Create `src/expand.rs`.

**Interfaces:**
- Produces:
  - `pub enum Span { AllDay { start: NaiveDate, end: NaiveDate }, Timed { start: DateTime<Utc>, end: DateTime<Utc> } }`
    with `end` exclusive.
  - `pub struct Event { pub id: String, pub feed: String, pub title: String, pub span: Span }`, which
    derives `Serialize` and `Deserialize` (stored in the cache).
  - `pub struct Window { pub start: NaiveDate, pub end: NaiveDate }` with
    `Window::around(today) -> Window` (12 months before to 18 after, first of the month, like the gadget).
  - `pub fn expand(cal: &Component, feed_id: &str, window: Window, local: &dyn Fn(NaiveDateTime) -> DateTime<Utc>) -> Result<Vec<Event>, Error>`.
    The `local` closure resolves floating times. Production uses `chrono::Local`, and tests use a fixed
    offset.
- Rules, as in the gadget's `Program.cs`:
  - Revisions are de-duplicated per (UID, RECURRENCE-ID or "master"), keeping the highest SEQUENCE, then the
    latest DTSTAMP.
  - A blank UID or a missing DTSTART is `Syntax`.
  - RRULE, RDATE and EXDATE expand in wall time. UNTIL in `Z` is converted with `Zones::to_wall` first.
  - Overrides replace the occurrence with the same original start. `RANGE=THISANDFUTURE` shifts later
    occurrences by the same delta.
  - CANCELLED is dropped.
  - Duration comes from DTEND, else DURATION, else 1 day (all-day) or 0 (timed).
  - Keep an occurrence when `end > window.start && start < window.end`.
  - More than 10,000 occurrences is `Limit`.
  - id = hex SHA-256 of `feed_id\nUID\noriginal start` (a date for all-day, RFC 3339 UTC for timed).
  - An empty SUMMARY becomes `"Untitled event"`.
  - Results are sorted by start, then title.

- [ ] **Step 1: Write the failing tests.** Port the gadget's `tests/Run-Tests.ps1` assertions over the
  copied fixtures, with the window `2025-03-01..2027-09-01`:
  - `sample_baseline_count_is_13`.
  - `weekly_count_exdate_rdate_gives_3`.
  - `moved_instance_once`.
  - `monthly_review_3`.
  - `all_day_exclusive_end_2026_03_10_to_12`.
  - `thai_title_kept`.
  - `dst_event_lasts_one_hour`.
  - `spanning_window_included`.
  - `cancelled_occurrence_omitted` (Daily gives 2).
  - `escaped_folded_title`.
  - `leap_birthday_absent_then_present` (the gadget's two windows).
  - `latest_sequence_wins`.
  - `ten_thousand_ok_ten_thousand_one_limit`.
  - `ends_at_window_start_excluded` (timed and all-day).
  - `blank_uid_rejected`.
  - `ids_distinct_across_feeds`.
  - `weekly_keeps_wall_time_across_dst`: weekly at 09:00 Europe/Madrid across the last Sunday of March
    gives 08:00Z, then 07:00Z.
- [ ] **Step 2:** The tests fail.
- [ ] **Step 3:** Implement it.
- [ ] **Step 4:** The tests pass.
- [ ] **Step 5:** Commit `calendar: recurrence expansion`.

### Task 4: Month and agenda model

**Files:** Create `src/model.rs`.

**Interfaces:**
- Produces:
  - `pub fn cells(year: i32, month: u32) -> [NaiveDate; 42]` (Monday first).
  - `pub fn on_day(e: &Event, day: NaiveDate, tz: &impl TimeZone) -> bool`, half-open. A zero-length event
    belongs to its start day.
  - `pub fn agenda<'a>(events: &'a [Event], hidden: &HashSet<String>, day: Option<NaiveDate>, now: DateTime<Utc>, tz) -> Vec<&'a Event>`.
    Upcoming means `end >= now && start < today+60d`, sorted by start then title, at most 5. A selected
    day returns all events on that day.
  - `pub fn day_feeds(events, hidden, day, tz) -> Vec<String>`: unique feed ids in feed order.
  - `pub enum FeedHealth { Synced(DateTime<Utc>), Stale(Option<DateTime<Utc>>), Failed(Option<DateTime<Utc>>) }`,
    with `pub fn health(status: &FeedStatus, now, interval_minutes: u32) -> FeedHealth`. Stale means
    `now - last_success > 2*interval`.
- [ ] **Step 1: Write the failing tests:**
  - `cells_cover_six_monday_weeks_across_year_end`: Jan 2027 starts at 2026-12-28, and Feb 2027 starts on
    Monday the 1st.
  - `zero_length_event_on_start_day`.
  - `agenda_upcoming_limits_and_orders`.
  - `agenda_selected_day_ignores_limit`.
  - `hidden_feeds_removed`.
  - `health_stale_after_two_intervals`.
- [ ] **Steps 2 to 5:** Fail, implement, pass, then commit `calendar: month and agenda model`.

### Task 5: Files: feeds, import, view, cache

**Files:** Create `src/store.rs`.

**Interfaces:**
- Produces:
  - `pub struct Feed { pub id: String, pub name: String, pub color: String, pub enabled: bool, pub url: String }`,
    with serde camelCase.
  - `pub struct Feeds { pub feeds: Vec<Feed> }`.
  - `pub fn load_feeds(dir: &Path) -> io::Result<Option<Feeds>>` and
    `pub fn save_feeds(dir: &Path, feeds: &Feeds) -> io::Result<()>`. Writes are atomic: a temp file, then
    a rename.
  - `pub fn import_gadget(dir: &Path, gadget_settings: &Path) -> io::Result<bool>`. It runs only when
    `calendar.json` is missing. It copies id, name, color, enabled and url, and returns whether it wrote.
  - `pub fn load_hidden(dir) -> HashSet<String>` and `pub fn save_hidden(dir, &HashSet<String>)`, which use
    `calendar-view.json`.
  - `pub struct FeedCache { pub fingerprint: String, pub status: FeedStatus, pub events: Vec<Event> }` and
    `pub struct FeedStatus { pub ok: bool, pub error: Option<String>, pub last_attempt: Option<DateTime<Utc>>, pub last_success: Option<DateTime<Utc>> }`.
  - `pub fn fingerprint(url: &str) -> String` (hex SHA-256).
  - `pub fn load_cache(dir, feed: &Feed) -> Option<FeedCache>`. A fingerprint mismatch deletes the file and
    returns `None`. It reads `calendar/<id>.json`.
  - `pub fn save_cache(dir, feed_id, &FeedCache)`.
  - `pub fn prune_caches(dir, keep: &[&str])`.
  - `pub fn modified(dir) -> Option<SystemTime>`, the `calendar.json` mtime.
  - `pub fn default_dir() -> PathBuf`, which is `%LOCALAPPDATA%\Muelle`.
- [ ] **Step 1: Write the failing tests** (on a tempdir under `std::env::temp_dir()` named per test):
  - `round_trip_feeds`.
  - `import_once_only` (a second call with a changed source returns false).
  - `import_reads_gadget_shape`: synthetic JSON shaped like `config/settings.example.json`.
  - `changed_link_drops_cache`.
  - `cache_never_contains_url`: serialize, then assert the string has no `https://`.
  - `hidden_round_trip`.
  - `reload_when_modified_time_changes`.
- [ ] **Steps 2 to 5:** Fail, implement, pass, then commit `calendar: feed, view and cache files`.

### Task 6: Download and sync

**Files:** Create `src/fetch.rs` and `src/sync.rs`. Add `reqwest` (with the same features as the dock) to
the crate.

**Interfaces:**
- Produces:
  - `pub fn feed_url(raw: &str) -> Result<reqwest::Url, Error>`. It turns webcal into https, and rejects
    non-https and URLs with a username or password.
  - `pub trait Fetch { fn get(&self, url: &reqwest::Url) -> Result<Vec<u8>, Error>; }` with
    `pub struct Http`. Http uses a 30 s timeout, a custom redirect policy (at most 5, https only) and the
    User-Agent `Muelle calendar`. It reads at most 10 MB, and more is `Limit`. A non-2xx response is
    `Http(code)`.
  - `pub struct Snapshot { pub feeds: Vec<FeedView>, pub events: Vec<Event>, pub generated: DateTime<Utc> }`
    and `pub struct FeedView { pub id, name, color, status: FeedStatus }`. Snapshot holds no url.
  - `pub fn sync_all(dir: &Path, fetch: &dyn Fetch, now: DateTime<Utc>, today: NaiveDate, local: &dyn Fn(NaiveDateTime) -> DateTime<Utc>) -> Snapshot`.
    Each enabled feed is fetched and expanded on its own. On error it keeps its cached events with
    `ok=false` and `error = Some(stage)`. On success it replaces them, and an empty result clears them.
    Caches of removed feeds are pruned.
  - `pub fn cached(dir: &Path) -> Snapshot` reads caches only, for startup.
- [ ] **Step 1: Write the failing tests**, with a fake `Fetch` that maps urls to bytes or errors:
  - `webcal_becomes_https`.
  - `http_and_credentials_rejected`.
  - `failure_keeps_last_good`.
  - `empty_feed_clears`.
  - `one_failure_does_not_block_others`.
  - `disabled_feed_omitted`.
  - `html_body_is_a_failure_and_keeps_last_good`.
  - `error_text_has_no_url`: the error string must not contain the host.
- [ ] **Steps 2 to 5:** Fail, implement, pass, then commit `calendar: download and sync`.

### Task 7: Setting and dock worker

**Files:**
- Modify: `crates/muelle-config/src/config.rs` (add `menu_bar_calendar: bool`, default false, with a test
  in `config/tests.rs`).
- Modify: `apps/dock/Cargo.toml`.
- Create: `apps/dock/src/app/calendar.rs`.
- Modify: `apps/dock/src/app.rs` (the module, a timer id `CALENDAR_TIMER`, and message `calendar::READY`).
- Modify: `apps/dock/src/app/preferences.rs` (pass `calendar: bool` into `MenuBarWidgets`).

**Interfaces:**
- Produces:
  - `App::sync_calendar(&mut self)`. It starts or stops the worker and timer when the setting changes. On
    first enable it calls `store::import_gadget(&default_dir(), &gadget_settings_path())`. It sends
    `cached()` to the bar at once.
  - A 15-minute `SetTimer` tick, or `request_calendar_refresh()`, spawns one worker thread at a time
    (an `AtomicBool` busy flag). The thread runs `sync_all` with `Http`, puts the result in a
    `Mutex<Option<Snapshot>>` mailbox and posts `READY`. On `READY` the app calls
    `bar.set_calendar(&gfx, Some(snapshot))`.
  - The tick also checks `store::modified()` and syncs early if the file changed.
  - `MenuBarWidgets.calendar: bool`.
- [ ] **Step 1:** Config test `menu_bar_calendar_defaults_off_and_round_trips`. It fails.
- [ ] **Step 2:** Add the field. The test passes.
- [ ] **Step 3:** Wire the worker. There is no unit test here: the worker logic is `sync_all`, which Task 6
  tests. `cargo build -p muelle` passes.
- [ ] **Step 4:** Commit `calendar: setting and sync worker`.

### Task 8: The card

**Files:**
- Create: `apps/dock/src/menubar/calendar_card.rs`.
- Modify:
  - `menubar.rs`: `Island::Calendar` (hangs from an icon), `IslandAction` variants, fields `calendar:
    CalendarState` and `look.calendar`, and the `panel_content_height` arm.
  - `render.rs`: the clock zone becomes the anchor for `Island::Calendar`, using `CALENDAR_CARD_WIDTH`.
  - `events.rs`: `Action::Clock` opens the panel when `widgets.calendar`, plus the new actions.
  - `lifecycle.rs`: `set_calendar`.
  - `island_tests.rs`.
  - The `strings/*.rs` files: all ten.

**Interfaces:**
- Consumes: `Snapshot` and the `model::*` functions.
- Produces:
  - `pub(super) struct CalendarState { snapshot: Option<Arc<Snapshot>>, month: NaiveDate /* first of month */, selected: Option<NaiveDate>, hidden: HashSet<String>, refreshing: bool }`.
  - `pub(super) const CALENDAR_CARD_WIDTH: f32 = 320.0;` and
    `pub(super) fn calendar_card_height(state: &CalendarState) -> f32`.
  - Island actions: `CalendarMonth(i8)`, `CalendarToday`, `CalendarDay(NaiveDate)`,
    `CalendarToggleFeed(usize)`, `CalendarRefresh`, `CalendarSettings`, `OpenWindowsCalendar`.
  - Refresh posts to the app through the existing `Outside` or message path, as `Action::Rain` does.
    Settings launches Muelle Settings with `--section menubar`. Add `"menubar"` to `section_from`'s allowed
    list in `apps/settings/src-tauri/src/search.rs`. The Windows calendar row does what the clock did
    before (the target, else `launcher::open_calendar_from`).
  - Toggling a feed calls `store::save_hidden`.
  - Month and weekday names come from `GetLocaleInfoEx` (`LOCALE_SMONTHNAME1..12` and
    `LOCALE_SSHORTESTDAYNAME1..7`). The year is formatted with `{year}`.
- New strings (name: en):
  - `calendar_today`: "Today"
  - `calendar_upcoming`: "Upcoming"
  - `calendar_no_events`: "No events"
  - `calendar_all_day`: "All day"
  - `calendar_synced`: "Synced {}"
  - `calendar_sync_failed`: "{}: sync failed"
  - `calendar_out_of_date`: "{}: out of date"
  - `calendar_not_set_up`: "No calendars set up"
  - `calendar_refresh`: "Refresh"
  - `calendar_settings`: "Calendar settings"
  - `calendar_open_windows`: "Open Windows calendar"
  - `calendar_untitled`: "Untitled event"
- Unit tests in `calendar_card.rs`:
  - `height_follows_agenda_rows`.
  - `status_line_prefers_first_failure`.
  - `detail_line_formats` ("16 Dec · 09:00–10:00", multi-day, all day).
  - `month_step_wraps_year`.
- Native tests in `island_tests.rs` (`#[ignore]`, with a `calendar_card_fixture` like
  `system_card_fixture` and a synthetic `Snapshot`):
  - `native_calendar_card_hangs_under_the_clock_with_42_days`: the panel span covers the clock zone
    centre, the panel height matches `calendar_card_height * scale`, and there are 42
    `IslandAction::CalendarDay` hits plus `OpenWindowsCalendar`.
  - `native_calendar_card_off_leaves_the_clock_alone`: with `widgets.calendar = false`, `Action::Clock`
    does not set `panel`. The bar's own dispatch is used, without launching (an assertion on panel state
    only).
  - `native_calendar_card_without_feeds_shows_grid`: `snapshot: None` still gives 42 day hits.
- [ ] Steps: write the failing tests, run them (they fail), implement, run unit and native tests
  (`cargo test -p muelle --bin muelle calendar -- --ignored --test-threads=1`), then commit
  `menubar: calendar card`.

### Task 9: Settings section

**Files:**
- Modify: `apps/settings/src-tauri/Cargo.toml`, `src/main.rs`.
- Create: `src-tauri/src/calendar.rs`.
- Modify: `apps/settings/src/config.ts`, `App.tsx`. Create `src/CalendarSettings.tsx`. Modify the
  `i18n/*.json` files: all ten.

**Interfaces:**
- Tauri commands:
  - `calendar_feeds() -> Vec<FeedEntry>`, where
    `FeedEntry { id, name, color, enabled, has_link: bool }` and there is never a url.
  - `save_calendar_feeds(entries: Vec<FeedEdit>)`, where
    `FeedEdit { id, name, color, enabled, link: Option<String> }`. `None` keeps the stored link. A new id
    gets a random suffix. A link that fails `feed_url` is rejected with an error naming the row, not the
    link.
- UI: on the menubar section, a "Calendar" card with:
  - the `menuBarCalendar` toggle;
  - a row per feed: a name input, a colour input, an enabled toggle, a password-type link input showing
    "Link saved" when `hasLink`, and a remove button;
  - an "Add calendar" button and a Save button.
- Rust test in `calendar.rs`: `entries_never_carry_links` and `none_keeps_existing_link`.
- [ ] Steps: write the failing Rust tests, implement, run `cargo test -p muelle-settings`, check that `npm run build` in `apps/settings` succeeds,
  then commit `settings: calendar section`.

### Task 10: Verify, review, install

- [ ] Run `cargo test -p muelle --bin muelle`, `cargo test -p muelle-calendar`, the native tests with
  `-- --ignored --test-threads=1`, `cargo clippy --workspace --all-targets -- -D warnings` and
  `cargo fmt --all -- --check`. All must be green.
- [ ] Get one fresh review of the whole change, and fix its important findings with tests.
- [ ] Run `git fetch origin` and `git pull origin main`. Run `.\scripts\build-installer.ps1`, then install
  with `Start-Process -PassThru` on `target\release\bundle\nsis\Muelle_ultimate_<version>_x64-setup.exe /S`
  followed by `WaitForExit`.
- [ ] Turn on `menuBarCalendar` in the user's config.
- [ ] After the user confirms the card works, run
  `Disable-ScheduledTask -TaskName CalendarSidebarGadget-Refresh-<SID>`.
- [ ] Commit to local `main`. Do not push.
