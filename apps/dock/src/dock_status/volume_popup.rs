//! Standalone Volume Slider Popup anchored above/beside the Dock Status Card.
//!
//! Reuses `PlayerCanvas::draw_volume_capsule`, the shared detached per-app
//! volume mixer (`menubar::volume_mixer`), and the Dock's adaptive glass theme.
//! Supports smooth slider dragging, mute clicking, mouse wheel / touchpad,
//! native app-name tooltips, Esc and outside-click dismissal, with zero idle
//! overhead when closed.

use std::{
    sync::OnceLock,
    time::{Duration, Instant},
};

use anyhow::Result;
use muelle_core::frame::DockEdge;
use muelle_shell::{
    status::{AudioWatch, Volume},
    system,
};
use windows::{
    UI::Composition::{ContainerVisual, Desktop::DesktopWindowTarget},
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::ScreenToClient,
        System::{LibraryLoader::GetModuleHandleW, WinRT::Composition::ICompositorDesktopInterop},
        UI::{
            Input::KeyboardAndMouse::{
                GetCapture, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
            },
            WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_TOPMOST, IDC_ARROW, KillTimer,
                LoadCursorW, MA_NOACTIVATE, PostMessageW, RegisterClassW, SW_SHOWNOACTIVATE,
                SWP_NOACTIVATE, SWP_SHOWWINDOW, SetCursor, SetTimer, SetWindowPos, ShowWindow,
                WM_ACTIVATE, WM_APP, WM_CANCELMODE, WM_CAPTURECHANGED, WM_CLOSE, WM_ERASEBKGND,
                WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE,
                WM_MOUSEWHEEL, WM_SETCURSOR, WM_TIMER, WNDCLASSW, WS_EX_NOACTIVATE,
                WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
            },
        },
    },
    core::{Interface, w},
};
use windows_numerics::Vector2;

use crate::{
    appearance::Look as AppearanceLook,
    gfx::Gfx,
    media,
    menubar::{
        AppSliderControls, IslandAction, IslandHit, PANEL_SHADOW_MARGIN, Span, VolumeControls,
        VolumeTrack,
        controls::{from_touchpad, volume_percent, wheel_percent},
        island::{IslandGeometry, popup_surface},
        keyboard::MusicKeyboard,
        panels::PlayerCanvas,
        status_tip::{StatusTip, Tip},
        volume_mixer::{
            self, AppMixerSink, AppSessionView, AppVolumeWorker, DETACHED_GAP, LoadedAppSession,
            MixerSide, SIDE_TAB_HEIGHT, SIDE_TAB_WIDTH, VERTICAL_PANEL_HEIGHT,
            VerticalVolumeLayout,
        },
    },
    scene::Theme,
};

const CAPSULE_WIDTH: f32 = 44.0;
const CAPSULE_HEIGHT: f32 = VERTICAL_PANEL_HEIGHT;
const POPUP_GAP: f32 = 8.0;
const WM_MOUSELEAVE: u32 = 0x02A3;

const AUDIO_CHANGED: u32 = WM_APP + 140;
const FOCUS_LOST: u32 = WM_APP + 141;
const CAPTURE_LOST: u32 = WM_APP + 142;
const APP_SESSIONS_LOADED: u32 = WM_APP + 143;
const VOLUME_TIMER: usize = 1;
const APP_VOLUME_TIMER: usize = 2;

pub enum VolumePopupEvent {
    Press(f32, f32),
    Move(f32, f32),
    Release(f32, f32),
    Wheel(f32, f32, i16),
    Leave,
    Key(u16),
    AudioChanged,
    AppSessionsLoaded,
    VolumeFlush,
    AppVolumeFlush,
    CaptureLost,
    FocusLost,
    Close,
}

#[derive(Clone, Copy, PartialEq)]
pub struct Context {
    pub anchor: RECT,
    pub screen: RECT,
    pub edge: DockEdge,
    pub scale: f32,
    pub look: AppearanceLook,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PopupLayout {
    pub(crate) bounds: RECT,
    pub(crate) shadow: f32,
    pub(crate) local: VerticalVolumeLayout,
    pub(crate) panel_top: f32,
}

/// Computes the volume popup window rect (including shadow room) and local
/// spans for the unmodified `44x180` Master capsule plus the optional detached
/// side tab or expanded per-app mixer surface.
pub(crate) fn compute_layout(
    anchor: RECT,
    screen: RECT,
    edge: DockEdge,
    scale: f32,
    app_count: usize,
    expanded: bool,
) -> PopupLayout {
    let px = |v: f32| (v * scale).round();
    let shadow = px(PANEL_SHADOW_MARGIN);
    let gap = px(POPUP_GAP);
    let margin = px(8.0);
    let w = px(CAPSULE_WIDTH);
    let h = px(CAPSULE_HEIGHT);

    let min_x = screen.left as f32 + margin;
    let max_x = (screen.right as f32 - margin - w).max(min_x);
    let min_y = screen.top as f32 + margin;
    let max_y = (screen.bottom as f32 - margin - h).max(min_y);

    let (master_left, master_top) = match edge {
        DockEdge::Bottom => {
            let cx = (anchor.left + anchor.right) as f32 / 2.0;
            (
                (cx - w / 2.0).clamp(min_x, max_x).round(),
                (anchor.top as f32 - gap - h).clamp(min_y, max_y).round(),
            )
        }
        DockEdge::Left => {
            let cy = (anchor.top + anchor.bottom) as f32 / 2.0;
            (
                (anchor.right as f32 + gap).clamp(min_x, max_x).round(),
                (cy - h / 2.0).clamp(min_y, max_y).round(),
            )
        }
        DockEdge::Right => {
            let cy = (anchor.top + anchor.bottom) as f32 / 2.0;
            (
                (anchor.left as f32 - gap - w).clamp(min_x, max_x).round(),
                (cy - h / 2.0).clamp(min_y, max_y).round(),
            )
        }
    };

    let master_screen = Span {
        left: master_left,
        right: master_left + w,
    };

    // Keep the detached mixer away from Left/Right docks so it never overlaps
    // the dock itself.
    let (avail_min_x, avail_max_x) = match edge {
        DockEdge::Bottom => (screen.left as f32 + margin, screen.right as f32 - margin),
        DockEdge::Left => (master_left, screen.right as f32 - margin),
        DockEdge::Right => (screen.left as f32 + margin, master_left + w),
    };
    let side = volume_mixer::pick_mixer_side(
        master_screen.left,
        master_screen.right,
        avail_min_x,
        avail_max_x,
        scale,
    );
    let detach_gap = px(DETACHED_GAP);
    let tab_w = px(SIDE_TAB_WIDTH);
    let tab_h = px(SIDE_TAB_HEIGHT);
    let tab_top_offset = px((CAPSULE_HEIGHT - SIDE_TAB_HEIGHT) / 2.0);
    let space_right = (avail_max_x - (master_screen.right + detach_gap)).max(0.0);
    let space_left = ((master_screen.left - detach_gap) - avail_min_x).max(0.0);

    let tab_screen = match side {
        MixerSide::Right => {
            let left =
                (master_screen.right + detach_gap).min((avail_max_x - tab_w).max(avail_min_x));
            Span {
                left,
                right: left + tab_w,
            }
        }
        MixerSide::Left => {
            let right = (master_screen.left - detach_gap).max(avail_min_x + tab_w);
            Span {
                left: right - tab_w,
                right,
            }
        }
    };

    let mixer_screen = if expanded && app_count > 0 {
        let natural = volume_mixer::detached_mixer_width(app_count, scale);
        let avail = match side {
            MixerSide::Right => space_right,
            MixerSide::Left => space_left,
        };
        let width = natural.min(avail.max(tab_w));
        Some(match side {
            MixerSide::Right => Span {
                left: tab_screen.left,
                right: tab_screen.left + width,
            },
            MixerSide::Left => Span {
                left: tab_screen.right - width,
                right: tab_screen.right,
            },
        })
    } else {
        None
    };

    let (content_left, content_right) = if let Some(mixer) = mixer_screen {
        (
            master_screen.left.min(mixer.left),
            master_screen.right.max(mixer.right),
        )
    } else if app_count > 0 {
        (
            master_screen.left.min(tab_screen.left),
            master_screen.right.max(tab_screen.right),
        )
    } else {
        (master_screen.left, master_screen.right)
    };

    let bounds = RECT {
        left: (content_left - shadow).round() as i32,
        top: (master_top - shadow).round() as i32,
        right: (content_right + shadow).round() as i32,
        bottom: (master_top + h + shadow).round() as i32,
    };
    let origin_x = bounds.left as f32;
    let to_local = |span: Span| Span {
        left: span.left - origin_x,
        right: span.right - origin_x,
    };

    PopupLayout {
        bounds,
        shadow,
        local: VerticalVolumeLayout {
            master: to_local(master_screen),
            side,
            tab: to_local(tab_screen),
            tab_top_offset,
            tab_height: tab_h,
            mixer: mixer_screen.map(to_local),
        },
        panel_top: shadow,
    }
}

/// Computes the volume capsule popup window rectangle (including shadow room).
#[cfg(test)]
#[must_use]
pub fn compute_bounds(anchor: RECT, screen: RECT, edge: DockEdge, scale: f32) -> (RECT, f32) {
    let layout = compute_layout(anchor, screen, edge, scale, 0, false);
    (layout.bounds, layout.shadow)
}

pub struct VolumePopup {
    hwnd: HWND,
    target: DesktopWindowTarget,
    context: Context,
    bounds: RECT,
    audio: Option<AudioWatch>,
    volume: Option<Volume>,
    app_volume_worker: AppVolumeWorker,
    app_sessions: Vec<LoadedAppSession>,
    expanded: bool,
    last_side: Option<MixerSide>,
    last_had_apps: bool,
    last_expanded: bool,
    hits: Vec<IslandHit>,
    controls: Option<VolumeControls>,
    app_controls: Vec<(usize, AppSliderControls)>,
    app_tip_zones: Vec<(usize, (f32, f32, f32, f32))>,
    drag: Option<VolumeTrack>,
    app_drag: Option<(usize, VolumeTrack)>,
    suppress_release: bool,
    suppress_app_release: bool,
    pending_volume: Option<u8>,
    pending_app_volume: Option<(usize, u8)>,
    volume_target: Option<u8>,
    wheel_remainder: f32,
    wheel_level: Option<(Instant, u8)>,
    touchpad_at: Option<Instant>,
    status_tip: Option<StatusTip>,
    tracking_leave: bool,
    keyboard: Option<MusicKeyboard>,
}

impl VolumePopup {
    pub fn open(gfx: &Gfx, context: Context, initial_volume: Option<Volume>) -> Result<Self> {
        let hwnd = create_window(RECT::default())?;
        let target = unsafe {
            gfx.compositor
                .cast::<ICompositorDesktopInterop>()?
                .CreateDesktopWindowTarget(hwnd, true)
        };
        let target = match target {
            Ok(target) => target,
            Err(error) => {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                return Err(error.into());
            }
        };

        let mut audio = AudioWatch::new(hwnd.0 as isize, AUDIO_CHANGED);
        let volume = audio
            .as_mut()
            .and_then(AudioWatch::volume)
            .or(initial_volume);

        let mut popup = Self {
            hwnd,
            target,
            context,
            bounds: RECT::default(),
            audio,
            volume,
            app_volume_worker: AppVolumeWorker::with_message(hwnd, APP_SESSIONS_LOADED),
            app_sessions: Vec::new(),
            expanded: false,
            last_side: None,
            last_had_apps: false,
            last_expanded: false,
            hits: Vec::new(),
            controls: None,
            app_controls: Vec::new(),
            app_tip_zones: Vec::new(),
            drag: None,
            app_drag: None,
            suppress_release: false,
            suppress_app_release: false,
            pending_volume: None,
            pending_app_volume: None,
            volume_target: None,
            wheel_remainder: 0.0,
            wheel_level: None,
            touchpad_at: None,
            status_tip: None,
            tracking_leave: false,
            keyboard: None,
        };
        popup.rebuild(gfx)?;
        popup.request_app_sessions_refresh();
        unsafe {
            let _ = ShowWindow(popup.hwnd, SW_SHOWNOACTIVATE);
        }
        popup.keyboard = MusicKeyboard::acquire_or_close(popup.hwnd);
        Ok(popup)
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn refresh_backdrops(&self, gfx: &Gfx) -> Result<()> {
        if let Ok(root) = self.target.Root()
            && let Ok(container) = root.cast()
        {
            gfx.refresh_window_backdrops(self.hwnd, &container)?;
        }
        Ok(())
    }

    pub fn update_context(&mut self, gfx: &Gfx, context: Context) -> Result<()> {
        if self.context == context {
            return Ok(());
        }
        let anchor_only = self.context.screen == context.screen
            && self.context.edge == context.edge
            && self.context.scale == context.scale
            && self.context.look == context.look;
        self.context = context;
        if anchor_only {
            let layout = compute_layout(
                context.anchor,
                context.screen,
                context.edge,
                context.scale,
                self.app_sessions.len(),
                self.expanded,
            );
            let same_size = (self.bounds.right - self.bounds.left)
                == (layout.bounds.right - layout.bounds.left)
                && (self.bounds.bottom - self.bounds.top)
                    == (layout.bounds.bottom - layout.bounds.top);
            if self.last_side == Some(layout.local.side) && same_size {
                self.place(layout.bounds)?;
                return Ok(());
            }
        }
        self.rebuild(gfx)
    }

    fn request_app_sessions_refresh(&mut self) {
        let icon_side = (18.0 * self.context.scale).round().max(1.0) as u32;
        self.app_volume_worker.request_refresh(icon_side);
    }

    fn place(&mut self, bounds: RECT) -> Result<()> {
        if self.bounds == bounds {
            return Ok(());
        }
        self.bounds = bounds;
        unsafe {
            SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                bounds.left,
                bounds.top,
                bounds.right - bounds.left,
                bounds.bottom - bounds.top,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )?;
        }
        Ok(())
    }

    fn rebuild(&mut self, gfx: &Gfx) -> Result<()> {
        let layout = compute_layout(
            self.context.anchor,
            self.context.screen,
            self.context.edge,
            self.context.scale,
            self.app_sessions.len(),
            self.expanded,
        );
        let width = (layout.bounds.right - layout.bounds.left) as f32;
        let height = (layout.bounds.bottom - layout.bounds.top) as f32;
        let px = |v: f32| (v * self.context.scale).round();

        let root = gfx.compositor.CreateContainerVisual()?;
        root.SetSize(Vector2::new(width, height))?;
        let layers = root.Children()?;

        self.hits.clear();
        self.controls = None;
        self.app_controls.clear();
        self.app_tip_zones.clear();

        // Surface 1: Master capsule stays 100% original (44x180).
        let master_geometry = IslandGeometry {
            left: layout.local.master.left,
            top: layout.panel_top,
            width: layout.local.master.width(),
            scale: self.context.scale,
            light: self.context.look.light,
        };
        let theme = Theme::new(self.context.look);
        let panel_h = px(CAPSULE_HEIGHT);
        let master_content = popup_surface(
            gfx,
            theme,
            &layers,
            master_geometry,
            panel_h,
            layout.local.master.width() / 2.0,
        )?;

        let mut list_hit = None;
        let mut search_hit = None;
        let mut viewport = None;
        let mut scroll = 0.0;
        let mut covers = (0, std::array::from_fn(|_| None));
        let mut progress = None;
        let empty_lib = media::LibrarySnapshot::default();
        let empty_search = muelle_search::textfield::TextField::default();
        let mut canvas = PlayerCanvas {
            island_hits: &mut self.hits,
            library_list_hit: &mut list_hit,
            library_search_hit: &mut search_hit,
            library_viewport: &mut viewport,
            library_scroll: &mut scroll,
            library_dragging: false,
            library_covers: &mut covers,
            progress_controls: &mut progress,
            volume_controls: &mut self.controls,
            volume_target: self.volume_target,
            volume: self.volume,
            library: &empty_lib,
            library_open: false,
            library_search: &empty_search,
            library_search_focused: false,
            library_selected: None,
            player_height: CAPSULE_HEIGHT,
            chevron_down: true,
        };
        canvas.draw_volume_capsule(gfx, &master_content, master_geometry)?;

        // Surface 2: Detached side tab or expanded per-app mixer surface.
        let has_apps = !self.app_sessions.is_empty();
        let is_expanded = self.expanded && has_apps;
        if has_apps {
            let mixer_group = gfx.compositor.CreateContainerVisual()?;
            let mixer_layers = mixer_group.Children()?;
            if let Some(mixer_span) = layout.local.mixer {
                let mixer_geometry = IslandGeometry {
                    left: mixer_span.left,
                    top: layout.panel_top,
                    width: mixer_span.width(),
                    scale: self.context.scale,
                    light: self.context.look.light,
                };
                let mixer_radius = px(22.0);
                let mixer_content = popup_surface(
                    gfx,
                    theme,
                    &mixer_layers,
                    mixer_geometry,
                    panel_h,
                    mixer_radius,
                )?;
                let views: Vec<AppSessionView> =
                    self.app_sessions.iter().map(AppSessionView::from).collect();
                let animate_apps = !self.last_expanded && is_expanded;
                volume_mixer::draw_detached_app_mixer(
                    gfx,
                    &mixer_content,
                    mixer_geometry,
                    &views,
                    layout.local.side,
                    animate_apps,
                    AppMixerSink {
                        hits: &mut self.hits,
                        controls: &mut self.app_controls,
                        tip_zones: &mut self.app_tip_zones,
                    },
                )?;
                if system::animations_enabled() && !self.last_expanded && is_expanded {
                    let _ = volume_mixer::animate_detached_mixer_expand(
                        gfx,
                        &mixer_group,
                        layout.local,
                        layout.panel_top,
                        panel_h,
                        mixer_radius,
                        self.context.scale,
                    );
                }
            } else {
                let tab_geometry = IslandGeometry {
                    left: layout.local.tab.left,
                    top: layout.panel_top + layout.local.tab_top_offset,
                    width: layout.local.tab.width(),
                    scale: self.context.scale,
                    light: self.context.look.light,
                };
                let tab_content = popup_surface(
                    gfx,
                    theme,
                    &mixer_layers,
                    tab_geometry,
                    layout.local.tab_height,
                    layout.local.tab.width() / 2.0,
                )?;
                volume_mixer::draw_detached_mixer_tab(
                    gfx,
                    &tab_content,
                    tab_geometry,
                    layout.local.side,
                    &mut self.hits,
                )?;
                if system::animations_enabled() {
                    if !self.last_had_apps {
                        let _ = volume_mixer::animate_detached_tab_appear(
                            gfx,
                            &mixer_group,
                            layout.local.side,
                            px(6.0),
                        );
                    } else if self.last_expanded {
                        let _ = volume_mixer::animate_detached_tab_settle(gfx, &mixer_group);
                    }
                }
            }
            layers.InsertAtTop(&mixer_group)?;
        }

        self.last_side = Some(layout.local.side);
        self.last_had_apps = has_apps;
        self.last_expanded = is_expanded;

        self.place(layout.bounds)?;
        let previous = self
            .target
            .Root()
            .ok()
            .and_then(|v| v.cast::<ContainerVisual>().ok());
        self.target.SetRoot(&root)?;
        if let Some(prev) = previous {
            crate::weather::close_tree(&prev);
        }

        if let Some(drag) = self.drag {
            let new_span = self.hits.iter().find_map(|hit| match hit.action {
                IslandAction::Volume(span) => Some(span),
                _ => None,
            });
            if new_span != Some(drag) {
                self.release_drag(None)?;
            }
        }
        if let Some((drag_idx, drag_track)) = self.app_drag {
            let new_track = self.hits.iter().find_map(|hit| match hit.action {
                IslandAction::AppVolume(idx, track) if idx == drag_idx => Some(track),
                _ => None,
            });
            if new_track != Some(drag_track) {
                self.release_app_drag(None);
            }
        }
        Ok(())
    }

    /// Processes a volume popup event. Returns `Ok(true)` if the popup should
    /// be closed.
    pub fn handle_event(&mut self, gfx: &Gfx, event: VolumePopupEvent) -> Result<bool> {
        match event {
            VolumePopupEvent::Close => return Ok(true),
            VolumePopupEvent::Key(0x1b) => return Ok(true),
            VolumePopupEvent::Key(_) => {}
            VolumePopupEvent::FocusLost => {
                if self.keyboard.as_ref().is_some_and(|kb| !kb.owns_focus()) {
                    return Ok(true);
                }
            }
            VolumePopupEvent::AudioChanged => {
                let next = self.audio.as_mut().and_then(AudioWatch::volume);
                let muted_or_gone = self.volume.is_some() != next.is_some()
                    || self.volume.map(|v| (v.level, v.muted)) != next.map(|v| (v.level, v.muted));
                self.volume = next;
                if next.is_none() {
                    return Ok(true);
                }
                if muted_or_gone {
                    self.request_app_sessions_refresh();
                    self.rebuild(gfx)?;
                } else if let Some(vol) = next
                    && let Some(controls) = &mut self.controls
                {
                    controls.paint(gfx, self.volume_target.unwrap_or(vol.percent))?;
                }
            }
            VolumePopupEvent::AppSessionsLoaded => {
                let Some(sessions) = self.app_volume_worker.take_ready() else {
                    return Ok(false);
                };
                if self.app_drag.is_some() {
                    return Ok(false);
                }
                self.app_sessions = sessions;
                if self.app_sessions.is_empty() {
                    self.expanded = false;
                }
                self.rebuild(gfx)?;
            }
            VolumePopupEvent::VolumeFlush => {
                self.flush_volume()?;
            }
            VolumePopupEvent::AppVolumeFlush => {
                self.flush_app_volume();
            }
            VolumePopupEvent::CaptureLost => {
                self.release_drag(None)?;
                self.release_app_drag(None);
            }
            VolumePopupEvent::Leave => {
                self.tracking_leave = false;
                if let Some(tip) = &mut self.status_tip {
                    tip.cover_rect(None, String::new);
                }
            }
            VolumePopupEvent::Press(x, y) => {
                self.suppress_release = false;
                self.suppress_app_release = false;
                if let Some(IslandAction::AppVolume(idx, track)) = self
                    .hits
                    .iter()
                    .find(|hit| hit.at(x, y) && matches!(hit.action, IslandAction::AppVolume(_, _)))
                    .map(|hit| hit.action)
                {
                    self.release_drag(None)?;
                    self.app_drag = Some((idx, track));
                    unsafe {
                        SetCapture(self.hwnd);
                    }
                    self.drag_app_volume(gfx, x, y)?;
                } else if let Some(IslandAction::Volume(span)) = self
                    .hits
                    .iter()
                    .find(|hit| hit.at(x, y) && matches!(hit.action, IslandAction::Volume(_)))
                    .map(|hit| hit.action)
                {
                    self.drag = Some(span);
                    unsafe {
                        SetCapture(self.hwnd);
                    }
                    self.queue_volume(span, x, y);
                    if let Some(percent) = self.volume_target
                        && let Some(controls) = &mut self.controls
                    {
                        controls.paint(gfx, percent)?;
                    }
                }
            }
            VolumePopupEvent::Move(x, y) => {
                if !self.tracking_leave {
                    let mut track = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: self.hwnd,
                        dwHoverTime: 0,
                    };
                    // SAFETY: `track` describes our live window.
                    self.tracking_leave = unsafe { TrackMouseEvent(&mut track) }.is_ok();
                }
                if self.app_drag.is_some() {
                    self.drag_app_volume(gfx, x, y)?;
                } else if let Some(span) = self.drag {
                    self.queue_volume(span, x, y);
                    if let Some(percent) = self.volume_target
                        && let Some(controls) = &mut self.controls
                    {
                        controls.paint(gfx, percent)?;
                    }
                } else {
                    self.update_app_tip(x, y);
                }
            }
            VolumePopupEvent::Release(x, y) => {
                if self.release_app_drag(Some((x, y))) {
                    return Ok(false);
                }
                if self.release_drag(Some((x, y)))? {
                    return Ok(false);
                }
                let action = self
                    .hits
                    .iter()
                    .find(|hit| hit.at(x, y))
                    .map(|hit| hit.action);
                match action {
                    Some(IslandAction::ToggleVerticalMixer) => {
                        if !self.expanded {
                            self.expanded = !self.app_sessions.is_empty();
                            if self.expanded {
                                self.request_app_sessions_refresh();
                            }
                        } else {
                            self.expanded = false;
                        }
                        self.rebuild(gfx)?;
                    }
                    Some(IslandAction::ToggleAppMute(idx)) => {
                        if let Some(entry) = self.app_sessions.get_mut(idx) {
                            if entry.session.percent == 0 {
                                entry.session.muted = false;
                                entry.session.percent = 50;
                                self.app_volume_worker
                                    .set_volume(entry.session.pids.clone(), 50);
                            } else {
                                let next = !entry.session.muted;
                                self.app_volume_worker
                                    .set_mute(entry.session.pids.clone(), next);
                                entry.session.muted = next;
                            }
                            self.rebuild(gfx)?;
                        }
                    }
                    Some(IslandAction::Mute) => {
                        if let Some(audio) = &mut self.audio {
                            audio.toggle_mute()?;
                            self.volume = audio.volume();
                        }
                        self.rebuild(gfx)?;
                    }
                    _ => {}
                }
            }
            VolumePopupEvent::Wheel(x, y, delta) => {
                if delta != 0 {
                    if self.scroll_app_volume_at(gfx, x, y, delta)? {
                        return Ok(false);
                    }
                    if let Some(volume) = self.volume {
                        let delta = if from_touchpad(&mut self.touchpad_at, Instant::now(), delta) {
                            delta.saturating_neg()
                        } else {
                            delta
                        };
                        let change = wheel_percent(&mut self.wheel_remainder, delta);
                        if change != 0 {
                            let now = Instant::now();
                            let from = self
                                .wheel_level
                                .filter(|(at, _)| {
                                    now.saturating_duration_since(*at) < Duration::from_millis(600)
                                })
                                .map_or(volume.percent, |(_, level)| level);
                            let level = (i32::from(from) + change).clamp(0, 100) as u8;
                            self.wheel_level = Some((now, level));
                            if let Some(audio) = &mut self.audio {
                                audio.set_percent(level)?;
                            }
                            if let Some(controls) = &mut self.controls {
                                controls.paint(gfx, level)?;
                            }
                        }
                    }
                }
            }
        }
        Ok(false)
    }

    fn update_app_tip(&mut self, x: f32, y: f32) {
        let app_at = if self.expanded && !self.app_tip_zones.is_empty() {
            self.app_tip_zones
                .iter()
                .find(|(_, (l, t, r, b))| x >= *l && x < *r && y >= *t && y < *b)
                .map(|(idx, (l, t, r, b))| {
                    (
                        Tip::AppVolume(*idx),
                        RECT {
                            left: *l as i32,
                            top: *t as i32,
                            right: r.ceil() as i32,
                            bottom: b.ceil() as i32,
                        },
                    )
                })
        } else {
            None
        };
        if app_at.is_none() && self.status_tip.is_none() {
            return;
        }
        if self.status_tip.is_none() {
            self.status_tip = StatusTip::new(self.hwnd);
        }
        let text = app_at.and_then(|(tip, _)| match tip {
            Tip::AppVolume(idx) => self.app_sessions.get(idx).map(|entry| {
                if volume_mixer::app_silenced(entry.session.muted, entry.session.percent) {
                    format!(
                        "{} — {}",
                        entry.session.name,
                        crate::strings::text().volume_muted
                    )
                } else {
                    entry.session.name.clone()
                }
            }),
            _ => None,
        });
        if let Some(tip) = &mut self.status_tip {
            tip.cover_rect(app_at, || text.unwrap_or_default());
        }
    }

    fn drag_app_volume(&mut self, gfx: &Gfx, x: f32, y: f32) -> Result<()> {
        let Some((idx, track)) = self.app_drag else {
            return Ok(());
        };
        let percent = volume_percent(track, x, y);
        let silenced_changed = if let Some(entry) = self.app_sessions.get_mut(idx) {
            if entry.session.percent == percent && (!entry.session.muted || percent == 0) {
                return Ok(());
            }
            let was_silenced =
                volume_mixer::app_silenced(entry.session.muted, entry.session.percent);
            entry.session.percent = percent;
            if percent > 0 {
                entry.session.muted = false;
            }
            let now_silenced =
                volume_mixer::app_silenced(entry.session.muted, entry.session.percent);
            was_silenced != now_silenced
        } else {
            return Ok(());
        };
        let arm = self.pending_app_volume.is_none();
        self.pending_app_volume = Some((idx, percent));
        if arm {
            unsafe {
                SetTimer(Some(self.hwnd), APP_VOLUME_TIMER, 33, None);
            }
        }
        if silenced_changed {
            return self.rebuild(gfx);
        }
        if let Some((_, controls)) = self.app_controls.iter_mut().find(|(slot, _)| *slot == idx) {
            controls.paint(gfx, percent)?;
        }
        Ok(())
    }

    fn flush_app_volume(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), APP_VOLUME_TIMER);
        }
        if let Some((idx, percent)) = self.pending_app_volume.take()
            && let Some(entry) = self.app_sessions.get(idx)
        {
            self.app_volume_worker
                .set_volume(entry.session.pids.clone(), percent);
        }
    }

    fn release_app_drag(&mut self, point: Option<(f32, f32)>) -> bool {
        let Some((idx, track)) = self.app_drag.take() else {
            return point.is_some() && std::mem::take(&mut self.suppress_app_release);
        };
        self.suppress_app_release = true;
        if let Some((x, y)) = point
            && let Some(entry) = self.app_sessions.get_mut(idx)
        {
            let percent = volume_percent(track, x, y);
            entry.session.percent = percent;
            if percent > 0 {
                entry.session.muted = false;
            }
            self.pending_app_volume = Some((idx, percent));
        }
        unsafe {
            if GetCapture() == self.hwnd {
                let _ = ReleaseCapture();
            }
        }
        self.flush_app_volume();
        true
    }

    fn scroll_app_volume_at(&mut self, gfx: &Gfx, x: f32, y: f32, delta: i16) -> Result<bool> {
        let Some(idx) = self
            .hits
            .iter()
            .find_map(|hit| match hit.action {
                IslandAction::AppVolume(idx, _) if hit.at(x, y) => Some(idx),
                _ => None,
            })
            .or_else(|| {
                self.app_tip_zones
                    .iter()
                    .find(|(_, (l, t, r, b))| x >= *l && x < *r && y >= *t && y < *b)
                    .map(|(idx, _)| *idx)
            })
        else {
            return Ok(false);
        };
        let delta = if from_touchpad(&mut self.touchpad_at, Instant::now(), delta) {
            delta.saturating_neg()
        } else {
            delta
        };
        let change = wheel_percent(&mut self.wheel_remainder, delta);
        if change == 0 {
            return Ok(true);
        }
        let (was_silenced, now_silenced, next, pids) = {
            let Some(entry) = self.app_sessions.get_mut(idx) else {
                return Ok(false);
            };
            let next = (i32::from(entry.session.percent) + change).clamp(0, 100) as u8;
            let was_muted = entry.session.muted;
            let was_silenced = volume_mixer::app_silenced(was_muted, entry.session.percent);
            let muted = if next > 0 { false } else { was_muted };
            if next == entry.session.percent && muted == was_muted {
                return Ok(true);
            }
            let now_silenced = volume_mixer::app_silenced(muted, next);
            entry.session.percent = next;
            entry.session.muted = muted;
            (was_silenced, now_silenced, next, entry.session.pids.clone())
        };
        self.app_volume_worker.set_volume(pids, next);
        if was_silenced == now_silenced
            && let Some((_, controls)) = self.app_controls.iter_mut().find(|(slot, _)| *slot == idx)
        {
            controls.paint(gfx, next)?;
            return Ok(true);
        }
        self.rebuild(gfx)?;
        Ok(true)
    }

    fn queue_volume(&mut self, span: VolumeTrack, x: f32, y: f32) {
        let percent = volume_percent(span, x, y);
        self.volume_target = Some(percent);
        if let Some(controls) = &mut self.controls {
            let _ = controls.move_to(percent);
        }
        if self.pending_volume == Some(percent)
            || (self.pending_volume.is_none()
                && self
                    .volume
                    .is_some_and(|v| v.percent == percent && !v.muted))
        {
            return;
        }
        let arm = self.pending_volume.is_none();
        self.pending_volume = Some(percent);
        if arm {
            unsafe {
                SetTimer(Some(self.hwnd), VOLUME_TIMER, 33, None);
            }
        }
    }

    fn flush_volume(&mut self) -> Result<()> {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), VOLUME_TIMER);
        }
        if let Some(percent) = self.pending_volume.take()
            && let Some(audio) = &mut self.audio
        {
            audio.set_percent(percent)?;
        }
        Ok(())
    }

    fn release_drag(&mut self, point: Option<(f32, f32)>) -> Result<bool> {
        let Some(span) = self.drag.take() else {
            return Ok(point.is_some() && std::mem::take(&mut self.suppress_release));
        };
        self.suppress_release = true;
        if let Some((x, y)) = point {
            self.queue_volume(span, x, y);
        }
        unsafe {
            if GetCapture() == self.hwnd {
                let _ = ReleaseCapture();
            }
        }
        if let Err(error) = self.flush_volume() {
            muelle_shell::log::line(&format!("ajustar volumen (estado dock): {error:#}"));
        }
        self.volume_target = None;
        Ok(true)
    }
}

impl Drop for VolumePopup {
    fn drop(&mut self) {
        self.status_tip = None;
        self.app_volume_worker.invalidate();
        self.keyboard = None;
        self.audio = None;
        let previous = self
            .target
            .Root()
            .ok()
            .and_then(|v| v.cast::<ContainerVisual>().ok());
        let _ = self
            .target
            .SetRoot(None::<&windows::UI::Composition::Visual>);
        let _ = self.target.Close();
        if let Some(root) = previous {
            crate::weather::close_tree(&root);
        }
        unsafe {
            let _ = KillTimer(Some(self.hwnd), VOLUME_TIMER);
            let _ = KillTimer(Some(self.hwnd), APP_VOLUME_TIMER);
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

fn create_window(bounds: RECT) -> Result<HWND> {
    static CLASS: OnceLock<()> = OnceLock::new();
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let class = w!("MuelleDockVolumePopup");
        CLASS.get_or_init(|| {
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(popup_proc),
                hInstance: instance.into(),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: class,
                ..Default::default()
            });
        });
        let hwnd = CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class,
            w!("Muelle Volume"),
            WS_POPUP,
            bounds.left,
            bounds.top,
            bounds.right - bounds.left,
            bounds.bottom - bounds.top,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        let _ = system::enable_host_backdrop(hwnd.0 as isize);
        system::set_window_transitions(hwnd.0 as isize, false);
        Ok(hwnd)
    }
}

unsafe extern "system" fn popup_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let at = || ((l.0 & 0xFFFF) as i16 as f32, (l.0 >> 16) as i16 as f32);
    let event = match msg {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => return LRESULT(1),
        // Windows, or its panel in front, did not give up the focus.
        WM_CLOSE | WM_CANCELMODE => VolumePopupEvent::Close,
        WM_ACTIVATE if w.0 & 0xffff == 0 => {
            unsafe {
                let _ = PostMessageW(Some(hwnd), FOCUS_LOST, WPARAM(0), LPARAM(0));
            }
            return LRESULT(0);
        }
        FOCUS_LOST => VolumePopupEvent::FocusLost,
        WM_KEYDOWN => VolumePopupEvent::Key(w.0 as u16),
        WM_LBUTTONDOWN => {
            let (x, y) = at();
            VolumePopupEvent::Press(x, y)
        }
        WM_LBUTTONUP => {
            let (x, y) = at();
            VolumePopupEvent::Release(x, y)
        }
        WM_MOUSEMOVE => {
            let (x, y) = at();
            VolumePopupEvent::Move(x, y)
        }
        WM_MOUSELEAVE => VolumePopupEvent::Leave,
        WM_MOUSEWHEEL => {
            let mut pt = POINT {
                x: (l.0 & 0xFFFF) as i16 as i32,
                y: (l.0 >> 16) as i16 as i32,
            };
            // SAFETY: Converts `WM_MOUSEWHEEL` screen coordinates into our client coords.
            unsafe {
                let _ = ScreenToClient(hwnd, &mut pt);
            }
            VolumePopupEvent::Wheel(pt.x as f32, pt.y as f32, (w.0 >> 16) as u16 as i16)
        }
        WM_CAPTURECHANGED => {
            unsafe {
                let _ = PostMessageW(Some(hwnd), CAPTURE_LOST, WPARAM(0), LPARAM(0));
            }
            return LRESULT(0);
        }
        CAPTURE_LOST if unsafe { GetCapture() } != hwnd => VolumePopupEvent::CaptureLost,
        AUDIO_CHANGED => VolumePopupEvent::AudioChanged,
        APP_SESSIONS_LOADED => VolumePopupEvent::AppSessionsLoaded,
        WM_TIMER if w.0 == VOLUME_TIMER => VolumePopupEvent::VolumeFlush,
        WM_TIMER if w.0 == APP_VOLUME_TIMER => VolumePopupEvent::AppVolumeFlush,
        WM_SETCURSOR => {
            if let Ok(arrow) = unsafe { LoadCursorW(None, IDC_ARROW) } {
                unsafe { SetCursor(Some(arrow)) };
                return LRESULT(1);
            }
            return unsafe { DefWindowProcW(hwnd, msg, w, l) };
        }
        _ => return unsafe { DefWindowProcW(hwnd, msg, w, l) },
    };
    crate::app::dock_status_volume_event(hwnd, event);
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use super::{compute_bounds, compute_layout};
    use crate::menubar::{Span, volume_mixer::MixerSide};
    use muelle_core::frame::DockEdge;
    use windows::Win32::Foundation::RECT;

    fn screen() -> RECT {
        RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        }
    }

    #[test]
    fn volume_popup_anchors_above_bottom_dock_and_beside_side_docks() {
        let screen = screen();
        let bottom_anchor = RECT {
            left: 1400,
            top: 1016,
            right: 1440,
            bottom: 1036,
        };
        let (bottom_bounds, shadow) = compute_bounds(bottom_anchor, screen, DockEdge::Bottom, 1.0);
        assert!(bottom_bounds.bottom - shadow as i32 <= bottom_anchor.top);
        assert!(bottom_bounds.top + shadow as i32 >= screen.top);

        let left_anchor = RECT {
            left: 8,
            top: 600,
            right: 56,
            bottom: 620,
        };
        let (left_bounds, shadow) = compute_bounds(left_anchor, screen, DockEdge::Left, 1.0);
        assert!(left_bounds.left + shadow as i32 >= left_anchor.right);

        let right_anchor = RECT {
            left: 1864,
            top: 600,
            right: 1912,
            bottom: 620,
        };
        let (right_bounds, shadow) = compute_bounds(right_anchor, screen, DockEdge::Right, 1.0);
        assert!(right_bounds.right - shadow as i32 <= right_anchor.left);
    }

    #[test]
    fn bottom_dock_mixer_keeps_master_anchored_flips_left_near_edge_and_caps_at_five() {
        let screen = screen();
        let center_anchor = RECT {
            left: 900,
            top: 1016,
            right: 940,
            bottom: 1036,
        };
        let collapsed = compute_layout(center_anchor, screen, DockEdge::Bottom, 1.0, 2, false);
        assert_eq!(collapsed.local.side, MixerSide::Right);
        assert_eq!(collapsed.local.tab.left, collapsed.local.master.right + 6.0);
        assert!(collapsed.local.mixer.is_none());

        let expanded = compute_layout(center_anchor, screen, DockEdge::Bottom, 1.0, 2, true);
        let collapsed_master_x = collapsed.bounds.left as f32 + collapsed.local.master.left;
        let expanded_master_x = expanded.bounds.left as f32 + expanded.local.master.left;
        assert_eq!(collapsed_master_x, expanded_master_x);
        assert_eq!(
            expanded.local.mixer,
            Some(Span {
                left: expanded.local.tab.left,
                right: expanded.local.tab.left + 22.0 + 5.0 + 2.0 * 42.0 + 6.0,
            })
        );

        let right_edge_anchor = RECT {
            left: 1840,
            top: 1016,
            right: 1880,
            bottom: 1036,
        };
        let flipped_c = compute_layout(right_edge_anchor, screen, DockEdge::Bottom, 1.0, 3, false);
        let flipped_e = compute_layout(right_edge_anchor, screen, DockEdge::Bottom, 1.0, 3, true);
        assert_eq!(flipped_c.local.side, MixerSide::Left);
        assert_eq!(flipped_e.local.side, MixerSide::Left);
        assert_eq!(
            flipped_c.bounds.left as f32 + flipped_c.local.master.left,
            flipped_e.bounds.left as f32 + flipped_e.local.master.left
        );
        assert_eq!(
            flipped_e.local.mixer,
            Some(Span {
                left: flipped_e.local.tab.right - (22.0 + 5.0 + 3.0 * 42.0 + 6.0),
                right: flipped_e.local.tab.right,
            })
        );

        let five = compute_layout(center_anchor, screen, DockEdge::Bottom, 1.0, 5, true);
        let eight = compute_layout(center_anchor, screen, DockEdge::Bottom, 1.0, 8, true);
        assert_eq!(five, eight);
    }

    #[test]
    fn side_docks_always_expand_away_from_the_dock() {
        let screen = screen();
        let left_anchor = RECT {
            left: 8,
            top: 600,
            right: 56,
            bottom: 620,
        };
        let left_layout = compute_layout(left_anchor, screen, DockEdge::Left, 1.0, 3, true);
        assert_eq!(left_layout.local.side, MixerSide::Right);
        assert!(left_layout.bounds.left + left_layout.shadow as i32 >= left_anchor.right);

        let right_anchor = RECT {
            left: 1864,
            top: 600,
            right: 1912,
            bottom: 620,
        };
        let right_layout = compute_layout(right_anchor, screen, DockEdge::Right, 1.0, 3, true);
        assert_eq!(right_layout.local.side, MixerSide::Left);
        assert!(right_layout.bounds.right - right_layout.shadow as i32 <= right_anchor.left);
    }
}
