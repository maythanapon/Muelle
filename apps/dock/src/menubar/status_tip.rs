//! The tooltip of the battery, the speaker and a clock that shows only the
//! time: Windows' own, as the taskbar's icons have, with their figure. It
//! leaves the bar as it is: no panel opens and nothing is drawn again.

use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::UI::Controls::{
    TOOLTIPS_CLASSW, TTF_SUBCLASS, TTM_ADDTOOLW, TTM_NEWTOOLRECTW, TTM_POP, TTM_UPDATETIPTEXTW,
    TTS_ALWAYSTIP, TTS_NOPREFIX, TTTOOLINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CW_USEDEFAULT, CreateWindowExW, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SendMessageW, SetWindowPos, WINDOW_STYLE, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{PCWSTR, PWSTR};

/// What the tip under the pointer tells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tip {
    Date,
    Battery,
    Volume,
    Rain,
    NextEvent,
    AppVolume(usize),
    Tray(u64),
    Weather,
}

/// One tool over the bar's window, moved to the icon under the pointer.
pub(crate) struct StatusTip {
    window: HWND,
    owner: HWND,
    /// The icon it covers now, and what it said; `None` covers nothing.
    showing: Option<(Tip, (i32, i32, i32, i32))>,
}

impl StatusTip {
    /// The tooltip of `owner`, the bar's window. `None` if Windows makes none:
    /// the bar then simply shows no tip.
    pub(crate) fn new(owner: HWND) -> Option<Self> {
        // SAFETY: A tooltip control owned by our live window; Windows
        // destroys it with that window.
        let window = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST,
                TOOLTIPS_CLASSW,
                PCWSTR::null(),
                // Always: the bar never takes the focus.
                WS_POPUP | WINDOW_STYLE(TTS_ALWAYSTIP | TTS_NOPREFIX),
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                Some(owner),
                None,
                None,
                None,
            )
        }
        .ok()?;
        // SAFETY: Our own windows.
        unsafe {
            let _ = SetWindowPos(
                window,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
        let tip = Self {
            window,
            owner,
            showing: None,
        };
        let mut text = [0u16; 1];
        let mut info = tip.info(RECT::default(), &mut text);
        // SAFETY: `info` describes our window and outlives the call. With
        // `TTF_SUBCLASS` the control watches the bar's pointer itself.
        unsafe {
            SendMessageW(
                window,
                TTM_ADDTOOLW,
                Some(WPARAM(0)),
                Some(LPARAM((&raw mut info) as isize)),
            );
        }
        Some(tip)
    }

    fn info(&self, rect: RECT, text: &mut [u16]) -> TTTOOLINFOW {
        TTTOOLINFOW {
            cbSize: size_of::<TTTOOLINFOW>() as u32,
            uFlags: TTF_SUBCLASS,
            hwnd: self.owner,
            uId: 0,
            rect,
            lpszText: PWSTR(text.as_mut_ptr()),
            ..Default::default()
        }
    }

    /// Covers the icon `zone` (window pixels, across the bar's `height`)
    /// with `text`, or nothing. Only a change reaches the control.
    pub(super) fn cover(
        &mut self,
        at: Option<(Tip, (f32, f32))>,
        height: i32,
        text: impl FnOnce() -> String,
    ) {
        let rect = at.map(|(tip, (left, right))| {
            (
                tip,
                RECT {
                    left: left as i32,
                    top: 0,
                    right: right.ceil() as i32,
                    bottom: height,
                },
            )
        });
        self.cover_rect(rect, text);
    }

    /// Covers an arbitrary window-pixel rectangle with `text`, or nothing.
    /// Only a change reaches the control.
    pub(crate) fn cover_rect(&mut self, at: Option<(Tip, RECT)>, text: impl FnOnce() -> String) {
        let key = at.map(|(tip, rect)| (tip, (rect.left, rect.top, rect.right, rect.bottom)));
        if key == self.showing {
            return;
        }
        self.showing = key;
        let rect = at.map_or_else(RECT::default, |(_, rect)| rect);
        let mut text: Vec<u16> = if at.is_some() { text() } else { String::new() }
            .encode_utf16()
            .chain([0])
            .collect();
        let mut info = self.info(rect, &mut text);
        // SAFETY: As in `new`.
        unsafe {
            if at.is_none() {
                SendMessageW(self.window, TTM_POP, None, None);
            }
            SendMessageW(
                self.window,
                TTM_NEWTOOLRECTW,
                Some(WPARAM(0)),
                Some(LPARAM((&raw mut info) as isize)),
            );
            SendMessageW(
                self.window,
                TTM_UPDATETIPTEXTW,
                Some(WPARAM(0)),
                Some(LPARAM((&raw mut info) as isize)),
            );
        }
    }

    /// What it covers now.
    pub(super) fn showing(&self) -> Option<Tip> {
        self.showing.map(|(tip, _)| tip)
    }

    /// Says `text` from now on, on the same icon, as the figure changes.
    pub(super) fn retell(&mut self, height: i32, text: String) {
        if let Some((tip, (left, top, right, bottom))) = self.showing.take() {
            let rect = RECT {
                left,
                top,
                right,
                bottom: if bottom > top { bottom } else { height },
            };
            self.cover_rect(Some((tip, rect)), || text);
        }
    }
}
