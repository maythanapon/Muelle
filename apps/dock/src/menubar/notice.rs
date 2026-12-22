//! The notice the notch grows into: what Claude Code finished or waits for,
//! or an event about to start, and a button that opens it.

use anyhow::Result;
use windows::{
    UI::Composition::VisualCollection,
    Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer},
    core::Interface,
};

use super::{
    Island, IslandAction, Look, MenuBar, NOTICE_HEIGHT, NOTICE_TIMER, NOTICE_WIDTH, Span,
    island::IslandGeometry,
    merged::{Reveal, content_span, merged_span, merged_surface},
    next_event::Reminder,
    paint::{add_rounded_box, add_visual, rgba},
};
use crate::{
    claude::{self, Kind, Notice},
    gfx::{Gfx, Ink},
    strings,
    usage::{self, Provider},
};

const POLL_MS: u32 = 300;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum BarNotice {
    Claude(Notice),
    Event(Reminder),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NoticeButton {
    /// Brings Claude Code's window to the front, or opens the event's day.
    Open,
}

impl MenuBar {
    /// Shows, replaces or closes the notice after the files changed.
    pub fn claude_changed(&mut self, gfx: &Gfx) -> Result<()> {
        // A copy on another display shows no notices of its own.
        if self.mirror.is_some() {
            return Ok(());
        }
        let mut next = claude::pending();
        // Nothing to say with no bar, or with Claude Code already in front.
        while let Some(notice) = &next {
            let shown = self.widgets.claude_notices && self.visible;
            if shown && !claude::in_front(notice) {
                break;
            }
            claude::dismiss(notice);
            next = claude::pending();
        }
        let next = match next {
            // It goes first; a reminder it interrupts starts over after it.
            Some(notice) => {
                self.reminder_until = None;
                Some(BarNotice::Claude(notice))
            }
            None => self.live_reminder().map(BarNotice::Event),
        };
        match next {
            Some(notice) => self.show_notice(gfx, notice),
            None => self.close_notice(gfx),
        }
    }

    fn show_notice(&mut self, gfx: &Gfx, notice: BarNotice) -> Result<()> {
        // SAFETY: A timer of our own live window.
        unsafe { SetTimer(Some(self.hwnd), NOTICE_TIMER, POLL_MS, None) };
        if !self.notice_closing && self.notice.as_ref() == Some(&notice) {
            return Ok(());
        }
        self.cancel_island_hover();
        self.cancel_panel_close();
        self.notice = Some(notice);
        self.notice_closing = false;
        self.panel = Some(Island::Notice);
        if self.auto_hide && !self.revealed {
            self.hover(gfx, true)?;
        }
        self.refresh(gfx)
    }

    fn close_notice(&mut self, gfx: &Gfx) -> Result<()> {
        // SAFETY: A timer of our own live window.
        unsafe {
            let _ = KillTimer(Some(self.hwnd), NOTICE_TIMER);
        }
        if self.notice.is_none() || self.notice_closing {
            return Ok(());
        }
        self.notice_closing = true;
        self.dismiss_island(gfx)?;
        if self.panel.is_none() {
            self.forget_closed_notice();
        }
        Ok(())
    }

    /// Once the closing movement ends, the notice is gone.
    pub(super) fn forget_closed_notice(&mut self) {
        if self.notice_closing {
            self.notice = None;
            self.notice_closing = false;
        }
    }

    /// Whether a notice is up, so pointer movements must not close the popup.
    pub(super) fn holds_notice(&self) -> bool {
        self.notice.is_some() && !self.notice_closing
    }

    pub(super) fn press_notice(&mut self, gfx: &Gfx, button: NoticeButton) -> Result<()> {
        let Some(notice) = self.notice.clone() else {
            return Ok(());
        };
        match (button, notice) {
            (NoticeButton::Open, BarNotice::Claude(notice)) => {
                if notice.window != 0 {
                    muelle_shell::launcher::activate(&[notice.window]);
                }
                claude::dismiss(&notice);
                self.claude_changed(gfx)
            }
            (NoticeButton::Open, BarNotice::Event(reminder)) => {
                self.drop_reminder();
                // SAFETY: A timer of our own live window.
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), NOTICE_TIMER);
                }
                // The card takes the notice's place at once.
                self.notice = None;
                self.notice_closing = false;
                self.open_calendar_on(gfx, reminder.day)
            }
        }
    }

    /// Draws the notice under the island, or on its own without one.
    pub(super) fn draw_notice(
        &mut self,
        gfx: &Gfx,
        look: &Look,
        layers: &VisualCollection,
        width: f32,
        bar_height: f32,
        row: Span,
    ) -> Result<()> {
        let Some(notice) = look.notice.as_ref() else {
            return Ok(());
        };
        let px = |logical: f32| (logical * look.scale).round();
        let c = &gfx.compositor;
        let height = px(NOTICE_HEIGHT);
        self.panel_span = merged_span(row, px(NOTICE_WIDTH), width, look.scale);
        let group = c.CreateContainerVisual()?;
        let (content, shape, clip) = merged_surface(
            gfx,
            look,
            look.popup_theme(),
            &group.Children()?,
            self.panel_span,
            bar_height,
            height,
            None,
        )?;
        let geometry =
            IslandGeometry::new(content_span(self.panel_span, look.scale), bar_height, look);
        self.draw_notice_content(gfx, &content, geometry, notice)?;
        layers.InsertAtTop(&group)?;
        let closed = Reveal {
            left: row.left,
            width: row.width(),
            height: bar_height,
        };
        self.animate_merged(gfx, look, &shape, &clip, closed)?;
        self.merged_clip = Some(clip);
        self.panel_visual = Some(group);
        Ok(())
    }

    fn draw_notice_content(
        &mut self,
        gfx: &Gfx,
        layers: &VisualCollection,
        geometry: IslandGeometry,
        notice: &BarNotice,
    ) -> Result<()> {
        let px = |v| geometry.px(v);
        let c = &gfx.compositor;
        let ink = geometry.ink();
        let scale = geometry.scale;
        let text = strings::text();
        let inset = px(18.0);

        // One row: Claude's mark or the calendar's dot, what happened, where
        // or when, and the button.
        let middle = px(21.0);
        let mut left = inset;
        if let BarNotice::Event(reminder) = notice {
            let side = px(9.0);
            let (r, g, b) = reminder.color;
            add_rounded_box(
                c,
                layers,
                left,
                middle - side / 2.0,
                side,
                side,
                side / 2.0,
                rgba(r, g, b, 255),
                None,
            )?;
            left += side + px(8.0);
        } else if let Some(logo) = usage::logo(Provider::Claude) {
            let side = px(16.0);
            let brush = gfx.icon_brush(logo, side as u32)?;
            add_visual(
                c,
                layers,
                &brush.cast()?,
                left,
                middle - side / 2.0,
                side,
                side,
            )?;
            left += side + px(8.0);
        }
        let label = gfx.text_brush_sized(text.notice_open, scale, 11.5, true, Ink::Light)?;
        let (width, height) = (label.width + px(24.0), px(26.0));
        let (x, y) = (geometry.width - px(12.0) - width, middle - height / 2.0);
        // An event's title gives way to when it starts.
        let (title, detail) = match notice {
            BarNotice::Claude(notice) => {
                let title = match notice.kind {
                    Kind::Permission => text.claude_permission,
                    Kind::Question => text.claude_question,
                    Kind::Done => text.claude_done,
                };
                let title = gfx.text_brush_sized(title, scale, 13.0, true, ink)?;
                let room = (x - px(20.0) - left - title.width).max(px(1.0));
                let detail = (!notice.project.is_empty())
                    .then(|| gfx.text_brush_fitted(&notice.project, scale, 11.5, false, ink, room))
                    .transpose()?;
                (title, detail)
            }
            BarNotice::Event(reminder) => {
                let when = gfx.text_brush_sized(&reminder.when, scale, 11.5, false, ink)?;
                let room = (x - px(20.0) - left - when.width).max(px(1.0));
                let title = gfx.text_brush_fitted(&reminder.title, scale, 13.0, true, ink, room)?;
                (title, Some(when))
            }
        };
        add_visual(
            c,
            layers,
            &title.brush.cast()?,
            left,
            middle - title.height / 2.0,
            title.width,
            title.height,
        )?;
        left += title.width + px(10.0);

        if let Some(detail) = detail {
            add_visual(
                c,
                layers,
                &detail.brush.cast()?,
                left,
                middle - detail.height / 2.0,
                detail.width,
                detail.height,
            )?
            .SetOpacity(0.6)?;
        }
        add_rounded_box(
            c,
            layers,
            x,
            y,
            width,
            height,
            height / 2.0,
            rgba(37, 99, 235, 255),
            None,
        )?;
        add_visual(
            c,
            layers,
            &label.brush.cast()?,
            x + px(12.0),
            y + (height - label.height) / 2.0,
            label.width,
            label.height,
        )?;
        self.island_hits.push(geometry.hit(
            x,
            y,
            width,
            height,
            IslandAction::Notice(NoticeButton::Open),
        ));
        Ok(())
    }
}
