//! The Calendar card under the clock: the month, the user's calendars, the
//! next events and how the last sync went. The app syncs (`app/calendar.rs`);
//! this draws what it hands over.

use super::{
    IslandAction, MenuBar,
    island::IslandGeometry,
    paint::{add_rounded_box, add_visual, rgba},
};
use crate::{
    gfx::{Gfx, Ink, text::Face},
    strings,
};
use anyhow::Result;
use chrono::{DateTime, Datelike, Duration, Local, NaiveDate, NaiveDateTime, NaiveTime, Utc};
use muelle_calendar::{
    expand::{Event, Span},
    model::{self, FeedHealth},
    sync::{FeedView, Snapshot},
};
use muelle_shell::system::{format_date, format_time};
use std::{collections::HashSet, sync::Arc};
use windows::{UI::Composition::VisualCollection, core::Interface};

pub(super) const CALENDAR_CARD_WIDTH: f32 = 320.0;
const PADDING: f32 = 14.0;
const HEADER: f32 = 30.0;
const WEEKDAYS: f32 = 20.0;
const CELL: f32 = 30.0;
const CHIPS: f32 = 32.0;
const HEADING: f32 = 22.0;
const ROW: f32 = 36.0;
const EMPTY_ROW: f32 = 24.0;
/// "+3 more", under the rows that fit.
const MORE: f32 = 20.0;
const STATUS: f32 = 20.0;
const BUTTONS: f32 = 34.0;
const FOOTER: f32 = 28.0;
const CHEVRON_LEFT: char = '\u{E76B}';
const CHEVRON_RIGHT: char = '\u{E76C}';
const REFRESH: char = '\u{E72C}';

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
        })?;
        self.update_next_event(gfx)
    }

    /// The calendars hidden in the card, on every bar.
    pub fn set_calendar_hidden(&mut self, gfx: &Gfx, hidden: &HashSet<String>) -> Result<()> {
        self.each_bar(|bar| {
            bar.calendar.hidden.clone_from(hidden);
            bar.refresh(gfx)
        })?;
        self.update_next_event(gfx)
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

/// The first of `day`'s month.
pub(super) fn first_of_month(day: NaiveDate) -> NaiveDate {
    day.with_day(1).unwrap_or(day)
}

/// The first of the month `delta` months from `month`'s.
pub(super) fn step_month(month: NaiveDate, delta: i8) -> NaiveDate {
    let index = month.year() * 12 + month.month0() as i32 + i32::from(delta);
    NaiveDate::from_ymd_opt(index.div_euclid(12), index.rem_euclid(12) as u32 + 1, 1)
        .unwrap_or(month)
}

fn shown_month(state: &CalendarState, today: NaiveDate) -> NaiveDate {
    state.month.unwrap_or_else(|| first_of_month(today))
}

/// The snapshot's calendars; none until one is set up.
fn feeds(state: &CalendarState) -> &[FeedView] {
    state
        .snapshot
        .as_ref()
        .map_or(&[], |snapshot| &snapshot.feeds)
}

fn rows(state: &CalendarState, now: DateTime<Utc>) -> Vec<&Event> {
    match &state.snapshot {
        Some(snapshot) if !snapshot.feeds.is_empty() => model::agenda(
            &snapshot.events,
            &state.hidden,
            state.selected,
            now,
            &model::windows_local,
        ),
        _ => Vec::new(),
    }
}

/// The card's height for what it shows, in logical pixels, within `room`
/// (the screen under the bar).
pub(super) fn calendar_card_height(state: &CalendarState, room: f32) -> f32 {
    let feeds = feeds(state).len();
    let (shown, more) = fit(feeds, rows(state, Utc::now()).len(), room);
    height_for(feeds, shown, more > 0)
}

/// How many of `total` rows fit in `room`, and how many a "+N more" line
/// counts instead: a busy day must not push the buttons off the screen.
fn fit(feeds: usize, total: usize, room: f32) -> (usize, usize) {
    if height_for(feeds, total, false) <= room {
        return (total, 0);
    }
    (0..total)
        .rev()
        .find(|shown| height_for(feeds, *shown, true) <= room)
        .map_or((0, total), |shown| (shown, total - shown))
}

fn height_for(feeds: usize, rows: usize, more: bool) -> f32 {
    let calendars = if feeds > 0 { CHIPS + STATUS } else { 0.0 };
    let list = if rows > 0 {
        rows as f32 * ROW
    } else if more {
        0.0
    } else {
        EMPTY_ROW
    } + if more { MORE } else { 0.0 };
    PADDING
        + HEADER
        + WEEKDAYS
        + 6.0 * CELL
        + calendars
        + HEADING
        + list
        + BUTTONS
        + FOOTER
        + PADDING / 2.0
}

/// One line on the sync: the first calendar that failed, else the first
/// out of date, else when the oldest last synced.
fn status_line(
    feeds: &[FeedView],
    now: DateTime<Utc>,
    time: &dyn Fn(DateTime<Utc>) -> String,
) -> Option<String> {
    let text = strings::text();
    let health: Vec<(&FeedView, FeedHealth)> = feeds
        .iter()
        .map(|feed| {
            (
                feed,
                model::health(&feed.status, now, model::REFRESH_MINUTES),
            )
        })
        .collect();
    if let Some((feed, _)) = health
        .iter()
        .find(|(_, health)| matches!(health, FeedHealth::Failed(_)))
    {
        return Some(text.calendar_sync_failed.replace("{}", &feed.name));
    }
    if let Some((feed, _)) = health
        .iter()
        .find(|(_, health)| matches!(health, FeedHealth::Stale(_)))
    {
        return Some(text.calendar_out_of_date.replace("{}", &feed.name));
    }
    health
        .iter()
        .filter_map(|(_, health)| match health {
            FeedHealth::Synced(at) => Some(*at),
            _ => None,
        })
        .min()
        .map(|at| text.calendar_synced.replace("{}", &time(at)))
}

/// When an event happens, as its row's second line.
fn detail_line(
    event: &Event,
    to_local: &dyn Fn(DateTime<Utc>) -> NaiveDateTime,
    date: &dyn Fn(NaiveDate) -> String,
    time: &dyn Fn(NaiveTime) -> String,
) -> String {
    match event.span {
        Span::AllDay { start, end } => {
            let last = (end - Duration::days(1)).max(start);
            if last == start {
                format!("{} · {}", date(start), strings::text().calendar_all_day)
            } else {
                format!("{} – {}", date(start), date(last))
            }
        }
        Span::Timed { start, end } => {
            let (from, to) = (to_local(start), to_local(end));
            if from.date() == to.date() || to <= from {
                format!(
                    "{} · {}–{}",
                    date(from.date()),
                    time(from.time()),
                    time(to.time())
                )
            } else {
                format!(
                    "{} {} – {} {}",
                    date(from.date()),
                    time(from.time()),
                    date(to.date()),
                    time(to.time())
                )
            }
        }
    }
}

/// An event's row line in Windows' own formats and time zone.
pub(super) fn event_detail(event: &Event) -> String {
    let date = |day: NaiveDate| format_date(day.year(), day.month(), day.day(), "ddd d MMM");
    detail_line(event, &local_wall, &date, &time_text)
}

pub(super) fn time_text(at: NaiveTime) -> String {
    use chrono::Timelike;
    format_time(at.hour(), at.minute())
}

/// Which calendars (by index) have an event on each of the grid's days.
fn marks(
    snapshot: &Snapshot,
    hidden: &HashSet<String>,
    cells: &[NaiveDate; 42],
    to_local: &dyn Fn(DateTime<Utc>) -> NaiveDateTime,
) -> Vec<Vec<usize>> {
    let mut marks = vec![Vec::new(); 42];
    let (first, last) = (cells[0], cells[41]);
    for event in &snapshot.events {
        if hidden.contains(&event.feed) {
            continue;
        }
        let Some(feed) = snapshot.feeds.iter().position(|feed| feed.id == event.feed) else {
            continue;
        };
        let (from, to) = match event.span {
            Span::AllDay { start, end } => (start, (end - Duration::days(1)).max(start)),
            Span::Timed { start, end } => {
                let (from, to) = (to_local(start), to_local(end));
                // An end at midnight leaves the day before as the last.
                let last = if to > from && to.time() == NaiveTime::MIN {
                    to.date() - Duration::days(1)
                } else {
                    to.date()
                };
                (from.date(), last.max(from.date()))
            }
        };
        if to < first || from > last {
            continue;
        }
        let mut day = from.max(first);
        while day <= to.min(last) {
            let index = (day - first).num_days() as usize;
            if !marks[index].contains(&feed) {
                marks[index].push(feed);
            }
            day += Duration::days(1);
        }
    }
    for day in &mut marks {
        day.sort_unstable();
    }
    marks
}

pub(super) fn local_wall(at: DateTime<Utc>) -> NaiveDateTime {
    at.with_timezone(&Local).naive_local()
}

/// "#RRGGBB" as its three channels.
fn parse_color(hex: &str) -> Option<(u8, u8, u8)> {
    let hex = hex.trim().strip_prefix('#')?;
    if hex.len() != 6 || !hex.is_ascii() {
        return None;
    }
    let channel = |at: usize| u8::from_str_radix(&hex[at..at + 2], 16).ok();
    Some((channel(0)?, channel(2)?, channel(4)?))
}

/// A calendar whose colour cannot be read.
pub(super) const DEFAULT_COLOR: (u8, u8, u8) = (142, 142, 147);

pub(super) fn feed_rgb(feed: &FeedView) -> (u8, u8, u8) {
    parse_color(&feed.color).unwrap_or(DEFAULT_COLOR)
}

fn feed_color(feed: &FeedView) -> windows::UI::Color {
    let (r, g, b) = feed_rgb(feed);
    rgba(r, g, b, 255)
}

/// Text placed at `(x, y)` with an opacity.
#[expect(
    clippy::too_many_arguments,
    reason = "A label needs its text, size, weight, place, width and opacity"
)]
fn label(
    gfx: &Gfx,
    layers: &VisualCollection,
    geometry: IslandGeometry,
    text: &str,
    size: f32,
    bold: bool,
    ink: Ink,
    max_width: Option<f32>,
    (x, y): (f32, f32),
    opacity: f32,
) -> Result<(f32, f32)> {
    let brush = gfx.face_brush(
        Face::Calendar,
        text,
        geometry.scale,
        size,
        bold,
        ink,
        max_width,
    )?;
    add_visual(
        &gfx.compositor,
        layers,
        &brush.brush.cast()?,
        x.round(),
        y.round(),
        brush.width,
        brush.height,
    )?
    .SetOpacity(opacity)?;
    Ok((brush.width, brush.height))
}

/// A round shape of `side` centred on `center`.
fn disc(
    gfx: &Gfx,
    layers: &VisualCollection,
    (x, y): (f32, f32),
    side: f32,
    fill: windows::UI::Color,
    border: Option<windows::UI::Color>,
) -> Result<()> {
    add_rounded_box(
        &gfx.compositor,
        layers,
        x.round(),
        y.round(),
        side,
        side,
        side / 2.0,
        fill,
        border,
    )
}

impl super::Look {
    /// The screen under the bar, in logical pixels: the most the card takes.
    pub(super) fn calendar_room(&self) -> f32 {
        let available = (self.screen.bottom - self.screen.top) as f32 / self.scale
            - super::HEIGHT
            - super::PANEL_GAP
            - super::PANEL_SHADOW_MARGIN;
        available.max(0.0)
    }
}

impl MenuBar {
    pub(super) fn draw_calendar_card(
        &mut self,
        gfx: &Gfx,
        layers: &VisualCollection,
        geometry: IslandGeometry,
        room: f32,
    ) -> Result<()> {
        let state = self.calendar.clone();
        let today = Local::now().date_naive();
        let now = Utc::now();
        let px = |v: f32| geometry.px(v);
        let c = &gfx.compositor;
        let ink = geometry.ink();
        let text = strings::text();
        let left = px(PADDING);
        let right = geometry.width - px(PADDING);
        let inner = right - left;
        let mut top = PADDING;
        let feeds = feeds(&state);

        // The month, and the arrows and Today to move through months.
        let month = shown_month(&state, today);
        let title = format!(
            "{} {}",
            format_date(month.year(), month.month(), 1, "MMMM"),
            month.year()
        );
        let title = gfx.face_brush(
            Face::Calendar,
            &title,
            geometry.scale,
            14.0,
            true,
            ink,
            None,
        )?;
        let middle = px(top + HEADER / 2.0);
        add_visual(
            c,
            layers,
            &title.brush.cast()?,
            left,
            (middle - title.height / 2.0).round(),
            title.width,
            title.height,
        )?;
        let arrow = px(26.0);
        let today_label = gfx.face_brush(
            Face::Calendar,
            text.calendar_today,
            geometry.scale,
            12.0,
            false,
            ink,
            None,
        )?;
        let next_left = right - arrow;
        let today_width = today_label.width + px(14.0);
        let today_left = next_left - today_width - px(2.0);
        let back_left = today_left - arrow - px(2.0);
        for (glyph, x, action) in [
            (CHEVRON_LEFT, back_left, IslandAction::CalendarMonth(-1)),
            (CHEVRON_RIGHT, next_left, IslandAction::CalendarMonth(1)),
        ] {
            let brush = gfx.glyph_brush(&[(glyph, 1.0)], geometry.scale * 0.6, ink)?;
            add_visual(
                c,
                layers,
                &brush.brush.cast()?,
                (x + (arrow - brush.width) / 2.0).round(),
                (middle - brush.height / 2.0).round(),
                brush.width,
                brush.height,
            )?
            .SetOpacity(0.75)?;
            self.island_hits
                .push(geometry.hit(x, px(top), arrow, px(HEADER), action));
        }
        add_rounded_box(
            c,
            layers,
            today_left,
            middle - px(11.0),
            today_width,
            px(22.0),
            px(11.0),
            geometry.control_fill(),
            None,
        )?;
        add_visual(
            c,
            layers,
            &today_label.brush.cast()?,
            today_left + px(7.0),
            (middle - today_label.height / 2.0).round(),
            today_label.width,
            today_label.height,
        )?;
        self.island_hits.push(geometry.hit(
            today_left,
            px(top),
            today_width,
            px(HEADER),
            IslandAction::CalendarToday,
        ));
        top += HEADER;

        // Monday-first weekdays, then six weeks.
        let cells = model::cells(month.year(), month.month());
        let cell_width = inner / 7.0;
        for (index, day) in cells.iter().take(7).enumerate() {
            let name = format_date(day.year(), day.month(), day.day(), "ddd");
            let brush = gfx.face_brush(
                Face::Calendar,
                &name,
                geometry.scale,
                10.5,
                false,
                ink,
                Some(cell_width),
            )?;
            add_visual(
                c,
                layers,
                &brush.brush.cast()?,
                (left + cell_width * index as f32 + (cell_width - brush.width) / 2.0).round(),
                px(top + 2.0),
                brush.width,
                brush.height,
            )?
            .SetOpacity(0.55)?;
        }
        top += WEEKDAYS;
        let marks = state.snapshot.as_ref().map_or_else(
            || vec![Vec::new(); 42],
            |snapshot| marks(snapshot, &state.hidden, &cells, &local_wall),
        );
        let circle = px(24.0);
        let dot = px(4.0).max(2.0);
        let dot_gap = px(2.0);
        for (index, day) in cells.iter().enumerate() {
            let x = left + cell_width * (index % 7) as f32;
            let y = px(top + CELL * (index / 7) as f32);
            let center = x + cell_width / 2.0;
            let is_today = *day == today;
            let ring = (center - circle / 2.0, y + px(1.0));
            if is_today {
                disc(gfx, layers, ring, circle, rgba(10, 132, 255, 255), None)?;
            } else if state.selected == Some(*day) {
                disc(
                    gfx,
                    layers,
                    ring,
                    circle,
                    geometry.control_fill(),
                    Some(geometry.border()),
                )?;
            }
            let number = gfx.face_brush(
                Face::Calendar,
                &day.day().to_string(),
                geometry.scale,
                12.0,
                is_today,
                if is_today { Ink::Light } else { ink },
                None,
            )?;
            add_visual(
                c,
                layers,
                &number.brush.cast()?,
                (center - number.width / 2.0).round(),
                (ring.1 + (circle - number.height) / 2.0).round(),
                number.width,
                number.height,
            )?
            .SetOpacity(if day.month() == month.month() || is_today {
                1.0
            } else {
                0.35
            })?;
            let shown = marks[index].len().min(3);
            let row_width = shown as f32 * dot + shown.saturating_sub(1) as f32 * dot_gap;
            for (n, feed) in marks[index].iter().take(3).enumerate() {
                if let Some(feed) = feeds.get(*feed) {
                    disc(
                        gfx,
                        layers,
                        (
                            center - row_width / 2.0 + n as f32 * (dot + dot_gap),
                            y + px(CELL - 4.5),
                        ),
                        dot,
                        feed_color(feed),
                        None,
                    )?;
                }
            }
            self.island_hits.push(geometry.hit(
                x,
                y,
                cell_width,
                px(CELL),
                IslandAction::CalendarDay(*day),
            ));
        }
        top += 6.0 * CELL;

        // The calendars, each a chip that hides or shows its events.
        if !feeds.is_empty() {
            let gap = px(6.0);
            let count = feeds.len() as f32;
            let chip_width = ((inner - gap * (count - 1.0)) / count).min(px(110.0));
            let chip_height = px(22.0);
            let chip_top = px(top + 5.0);
            for (index, feed) in feeds.iter().enumerate() {
                let x = left + index as f32 * (chip_width + gap);
                let hidden = state.hidden.contains(&feed.id);
                add_rounded_box(
                    c,
                    layers,
                    x,
                    chip_top,
                    chip_width,
                    chip_height,
                    chip_height / 2.0,
                    geometry.control_fill(),
                    None,
                )?;
                let side = px(8.0);
                disc(
                    gfx,
                    layers,
                    (x + px(8.0), chip_top + (chip_height - side) / 2.0),
                    side,
                    if hidden {
                        geometry.border()
                    } else {
                        feed_color(feed)
                    },
                    None,
                )?;
                let name = gfx.face_brush(
                    Face::Calendar,
                    &feed.name,
                    geometry.scale,
                    11.0,
                    false,
                    ink,
                    Some(chip_width - px(26.0)),
                )?;
                add_visual(
                    c,
                    layers,
                    &name.brush.cast()?,
                    x + px(20.0),
                    (chip_top + (chip_height - name.height) / 2.0).round(),
                    name.width,
                    name.height,
                )?
                .SetOpacity(if hidden { 0.4 } else { 0.9 })?;
                self.island_hits.push(geometry.hit(
                    x,
                    chip_top,
                    chip_width,
                    chip_height,
                    IslandAction::CalendarToggleFeed(index),
                ));
            }
            top += CHIPS;
        }

        // Upcoming, or the chosen day's events.
        let heading = match state.selected {
            Some(day) => format_date(day.year(), day.month(), day.day(), "dddd d MMMM"),
            None => text.calendar_upcoming.to_owned(),
        };
        label(
            gfx,
            layers,
            geometry,
            &heading,
            11.0,
            true,
            ink,
            Some(inner),
            (left, px(top + 4.0)),
            0.7,
        )?;
        top += HEADING;
        let mut list = rows(&state, now);
        let (shown, more) = fit(feeds.len(), list.len(), room);
        list.truncate(shown);
        if list.is_empty() && more == 0 {
            let empty = if feeds.is_empty() {
                text.calendar_not_set_up
            } else {
                text.calendar_no_events
            };
            label(
                gfx,
                layers,
                geometry,
                empty,
                12.0,
                false,
                ink,
                Some(inner),
                (left, px(top + 3.0)),
                0.55,
            )?;
            top += EMPTY_ROW;
        }
        for event in &list {
            if let Some(feed) = feeds.iter().find(|feed| feed.id == event.feed) {
                add_rounded_box(
                    c,
                    layers,
                    left,
                    px(top + 4.0),
                    px(3.0).max(2.0),
                    px(ROW - 8.0),
                    px(1.5),
                    feed_color(feed),
                    None,
                )?;
            }
            label(
                gfx,
                layers,
                geometry,
                &event.title,
                12.5,
                false,
                ink,
                Some(inner - px(12.0)),
                (left + px(10.0), px(top + 3.0)),
                1.0,
            )?;
            label(
                gfx,
                layers,
                geometry,
                &event_detail(event),
                10.5,
                false,
                ink,
                Some(inner - px(12.0)),
                (left + px(10.0), px(top + 19.0)),
                0.6,
            )?;
            top += ROW;
        }

        if more > 0 {
            label(
                gfx,
                layers,
                geometry,
                &text.calendar_more.replace("{}", &more.to_string()),
                11.0,
                false,
                ink,
                Some(inner),
                (left + px(10.0), px(top + 2.0)),
                0.6,
            )?;
            top += MORE;
        }

        // How the last sync went.
        if !feeds.is_empty() {
            let time_of = |at: DateTime<Utc>| time_text(local_wall(at).time());
            if let Some(status) = status_line(feeds, now, &time_of) {
                label(
                    gfx,
                    layers,
                    geometry,
                    &status,
                    10.5,
                    false,
                    ink,
                    Some(inner),
                    (left, px(top + 3.0)),
                    0.55,
                )?;
            }
            top += STATUS;
        }

        // Refresh and Calendar settings.
        let button_top = px(top + 5.0);
        let button_height = px(24.0);
        let button_width = (inner - px(8.0)) / 2.0;
        for (index, (name, glyph, action, enabled)) in [
            (
                text.calendar_refresh,
                Some(REFRESH),
                IslandAction::CalendarRefresh,
                !state.refreshing,
            ),
            (
                text.calendar_settings,
                None,
                IslandAction::CalendarSettings,
                true,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let x = left + index as f32 * (button_width + px(8.0));
            add_rounded_box(
                c,
                layers,
                x,
                button_top,
                button_width,
                button_height,
                px(7.0),
                geometry.control_fill(),
                None,
            )?;
            let icon = glyph
                .map(|glyph| gfx.glyph_brush(&[(glyph, 1.0)], geometry.scale * 0.6, ink))
                .transpose()?;
            let icon_width = icon.as_ref().map_or(0.0, |icon| icon.width + px(4.0));
            let words = gfx.face_brush(
                Face::Calendar,
                name,
                geometry.scale,
                11.5,
                false,
                ink,
                Some(button_width - icon_width - px(12.0)),
            )?;
            let start = (x + (button_width - icon_width - words.width) / 2.0).round();
            let opacity = if enabled { 0.9 } else { 0.4 };
            if let Some(icon) = &icon {
                add_visual(
                    c,
                    layers,
                    &icon.brush.cast()?,
                    start,
                    (button_top + (button_height - icon.height) / 2.0).round(),
                    icon.width,
                    icon.height,
                )?
                .SetOpacity(opacity)?;
            }
            add_visual(
                c,
                layers,
                &words.brush.cast()?,
                start + icon_width,
                (button_top + (button_height - words.height) / 2.0).round(),
                words.width,
                words.height,
            )?
            .SetOpacity(opacity)?;
            if enabled {
                self.island_hits.push(geometry.hit(
                    x,
                    button_top,
                    button_width,
                    button_height,
                    action,
                ));
            }
        }
        top += BUTTONS;

        // What the clock opened before the card.
        add_rounded_box(
            c,
            layers,
            left,
            px(top),
            inner,
            px(1.0).max(1.0),
            0.0,
            geometry.border(),
            None,
        )?;
        let label_top = px(top + 8.0);
        let (_, label_height) = label(
            gfx,
            layers,
            geometry,
            text.calendar_open_windows,
            12.0,
            false,
            ink,
            Some(inner - px(20.0)),
            (left, label_top),
            0.85,
        )?;
        let chevron = gfx.glyph_brush(&[(CHEVRON_RIGHT, 1.0)], geometry.scale * 0.55, ink)?;
        add_visual(
            c,
            layers,
            &chevron.brush.cast()?,
            (right - chevron.width).round(),
            (label_top + (label_height - chevron.height) / 2.0 + px(1.0)).round(),
            chevron.width,
            chevron.height,
        )?
        .SetOpacity(0.6)?;
        self.island_hits.push(geometry.hit(
            left - px(6.0),
            px(top + 2.0),
            inner + px(12.0),
            px(FOOTER - 2.0),
            IslandAction::OpenWindowsCalendar,
        ));
        Ok(())
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "fixed test dates")]
mod tests {
    use super::*;
    use muelle_calendar::model::FeedStatus;

    #[test]
    fn every_card_label_is_set_in_the_calendar_face() {
        let source = include_str!("calendar_card.rs");
        let drawing = source.split("mod tests {").next().unwrap();
        for interface in ["text_brush_sized(", "text_brush_fitted(", "text_brush("] {
            assert!(
                !drawing.contains(&format!(".{interface}")),
                "the card draws {interface} in the interface face"
            );
        }
        assert!(drawing.contains("Face::Calendar"));
    }

    fn feed(name: &str, ok: bool, minutes_ago: i64, now: DateTime<Utc>) -> FeedView {
        FeedView {
            id: name.to_lowercase(),
            name: name.into(),
            color: "#4285F4".into(),
            status: FeedStatus {
                ok,
                error: (!ok).then(|| "HTTP 404".into()),
                last_attempt: Some(now),
                last_success: Some(now - Duration::minutes(minutes_ago)),
            },
        }
    }

    fn at(text: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(text)
            .unwrap()
            .with_timezone(&Utc)
    }

    fn day(d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, d).unwrap()
    }

    fn event(feed: &str, span: Span) -> Event {
        Event {
            id: "x".into(),
            feed: feed.into(),
            title: "Standup".into(),
            span,
        }
    }

    #[test]
    fn height_follows_agenda_rows() {
        let none = height_for(2, 0, false);
        assert_eq!(height_for(2, 3, false) - none, 3.0 * ROW - EMPTY_ROW);
        assert_eq!(height_for(2, 5, false) - height_for(2, 4, false), ROW);
        assert_eq!(height_for(2, 5, true) - height_for(2, 5, false), MORE);
        assert!(
            height_for(0, 0, false) < none,
            "no calendars: no chips or status"
        );
    }

    #[test]
    fn rows_that_do_not_fit_the_screen_become_a_more_line() {
        assert_eq!(fit(2, 3, 2000.0), (3, 0), "room for all");
        let room = height_for(2, 5, true);
        assert_eq!(fit(2, 20, room), (5, 15));
        assert_eq!(fit(2, 20, room + ROW - 1.0), (5, 15));
        assert!(height_for(2, 5, true) <= room);
        assert_eq!(fit(0, 0, 100.0), (0, 0), "nothing to fit");
        assert_eq!(fit(2, 4, 10.0), (0, 4), "no room at all: only the count");
    }

    #[test]
    fn status_line_prefers_first_failure() {
        let now = at("2026-12-16T10:00:00Z");
        let time = |at: DateTime<Utc>| at.format("%H:%M").to_string();
        let text = strings::text();
        let failing = [
            feed("Google", true, 5, now),
            feed("Hotmail", false, 400, now),
            feed("Holidays", false, 400, now),
        ];
        assert_eq!(
            status_line(&failing, now, &time),
            Some(text.calendar_sync_failed.replace("{}", "Hotmail"))
        );
        let stale = [
            feed("Google", true, 5, now),
            feed("Hotmail", true, 400, now),
        ];
        assert_eq!(
            status_line(&stale, now, &time),
            Some(text.calendar_out_of_date.replace("{}", "Hotmail"))
        );
        let fine = [feed("Google", true, 5, now), feed("Hotmail", true, 20, now)];
        assert_eq!(
            status_line(&fine, now, &time),
            Some(text.calendar_synced.replace("{}", "09:40")),
            "the oldest sync is the one to trust"
        );
        assert_eq!(status_line(&[], now, &time), None);
    }

    #[test]
    fn detail_line_formats() {
        let to_local = |at: DateTime<Utc>| at.naive_utc();
        let date = |day: NaiveDate| day.format("%a %-d %b").to_string();
        let time = |at: NaiveTime| at.format("%H:%M").to_string();
        let line = |span| detail_line(&event("google", span), &to_local, &date, &time);
        let all_day = strings::text().calendar_all_day;
        assert_eq!(
            line(Span::AllDay {
                start: day(16),
                end: day(17)
            }),
            format!("Wed 16 Dec · {all_day}")
        );
        assert_eq!(
            line(Span::AllDay {
                start: day(16),
                end: day(19)
            }),
            "Wed 16 Dec – Fri 18 Dec"
        );
        assert_eq!(
            line(Span::Timed {
                start: at("2026-12-16T14:00:00Z"),
                end: at("2026-12-16T15:30:00Z")
            }),
            "Wed 16 Dec · 14:00–15:30"
        );
        assert_eq!(
            line(Span::Timed {
                start: at("2026-12-16T22:00:00Z"),
                end: at("2026-12-17T02:00:00Z")
            }),
            "Wed 16 Dec 22:00 – Thu 17 Dec 02:00"
        );
    }

    #[test]
    fn month_step_wraps_year() {
        let first = |y, m| NaiveDate::from_ymd_opt(y, m, 1).unwrap();
        assert_eq!(step_month(first(2026, 12), 1), first(2027, 1));
        assert_eq!(step_month(first(2026, 1), -1), first(2025, 12));
        assert_eq!(step_month(first(2026, 6), 0), first(2026, 6));
        assert_eq!(first_of_month(day(16)), first(2026, 12));
    }

    #[test]
    fn marks_cover_every_day_an_event_spans_and_skip_hidden() {
        let to_local = |at: DateTime<Utc>| at.naive_utc();
        let cells = model::cells(2026, 12);
        let feed_view = |id: &str| FeedView {
            id: id.into(),
            ..FeedView::default()
        };
        let snapshot = Snapshot {
            feeds: vec![feed_view("a"), feed_view("b")],
            events: vec![
                event(
                    "a",
                    Span::AllDay {
                        start: day(10),
                        end: day(13),
                    },
                ),
                event(
                    "b",
                    Span::Timed {
                        start: at("2026-12-11T20:00:00Z"),
                        end: at("2026-12-12T00:00:00Z"),
                    },
                ),
            ],
        };
        let index = |d: u32| cells.iter().position(|c| *c == day(d)).unwrap();
        let shown = marks(&snapshot, &HashSet::new(), &cells, &to_local);
        assert_eq!(shown[index(10)], vec![0]);
        assert_eq!(shown[index(11)], vec![0, 1]);
        assert_eq!(shown[index(12)], vec![0], "ends at midnight: not the 12th");
        assert!(shown[index(13)].is_empty(), "all-day end is exclusive");
        let hidden = HashSet::from(["a".to_owned()]);
        let shown = marks(&snapshot, &hidden, &cells, &to_local);
        assert_eq!(shown[index(11)], vec![1]);
        assert!(shown[index(10)].is_empty());
    }

    #[test]
    fn colors_parse_only_full_hex() {
        assert_eq!(parse_color("#4285F4"), Some((0x42, 0x85, 0xF4)));
        assert_eq!(parse_color("4285F4"), None);
        assert_eq!(parse_color("#fff"), None);
        assert_eq!(parse_color("#ééé"), None);
    }
}
