//! The optional per-app mixer detached beside the Sound card:
//! - Keeps the card itself unmodified at all times.
//! - When one or more app audio sessions exist, floats a small `22x44` frosted
//!   tab `6px` beside the card; clicking it expands a detached `180px`-tall
//!   per-app mixer panel (up to 5 app columns), auto-picking the side with room
//!   so Master stays anchored directly under the speaker icon.
//! - CoreAudio session enumeration, icon loading, and per-app volume/mute
//!   writes all run on a lazy background worker thread (`AppVolumeWorker`).

use anyhow::Result;
use muelle_shell::{icons::IconImage, power, status::AppAudioSession};
use std::{
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, SyncSender, sync_channel},
    },
    thread::{self, JoinHandle},
};
use windows::{
    Foundation::TimeSpan,
    UI::Composition::{ContainerVisual, VisualCollection},
    Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
        UI::WindowsAndMessaging::PostMessageW,
    },
    core::{Interface, h},
};
use windows_numerics::Vector2;

use crate::gfx::Gfx;

use super::{
    APP_SESSIONS_LOADED, AppSliderControls, IslandAction, IslandHit, Look, MenuBar, Span,
    VolumeTrack, glyph,
    island::IslandGeometry,
    paint::{add_rounded_box, add_visual, retained_rounded_box, rgba},
};

pub(crate) const VERTICAL_PANEL_HEIGHT: f32 = 180.0;
pub(crate) const DETACHED_GAP: f32 = 6.0;
pub(crate) const SIDE_TAB_WIDTH: f32 = 22.0;
pub(crate) const SIDE_TAB_HEIGHT: f32 = 44.0;
pub(crate) const MIXER_CHEVRON_STRIP: f32 = 22.0;
pub(crate) const MIXER_DIVIDER_GAP: f32 = 5.0;
pub(crate) const VERTICAL_APP_COL_WIDTH: f32 = 42.0;
pub(crate) const MIXER_OUTER_PAD: f32 = 6.0;
pub(crate) const MAX_APP_MIXER_ROWS: usize = 5;

const APP_ICON_CACHE_MAX: usize = 32;
const WORKER_QUEUE_CAPACITY: usize = 16;

/// Shared icon image with O(1) pointer equality so `Look` comparisons stay cheap.
#[derive(Clone)]
pub(crate) struct AppIcon(pub(crate) Arc<IconImage>);

impl PartialEq for AppIcon {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// CoreAudio session paired with its icon loaded off the UI thread.
#[derive(Clone)]
pub(crate) struct LoadedAppSession {
    pub(crate) session: AppAudioSession,
    pub(crate) icon: Option<AppIcon>,
}

/// Snapshot stored in `Look` for rendering and equality checks.
#[derive(Clone, PartialEq)]
pub(crate) struct AppSessionView {
    pub(crate) name: String,
    pub(crate) percent: u8,
    pub(crate) muted: bool,
    pub(crate) active: bool,
    pub(crate) icon: Option<AppIcon>,
}

impl From<&LoadedAppSession> for AppSessionView {
    fn from(entry: &LoadedAppSession) -> Self {
        Self {
            name: entry.session.name.clone(),
            percent: entry.session.percent,
            muted: entry.session.muted,
            active: entry.session.active,
            icon: entry.icon.clone(),
        }
    }
}

enum WorkerRequest {
    Refresh { icon_side: u32, generation: u64 },
    SetVolume { pids: Vec<u32>, percent: u8 },
    SetMute { pids: Vec<u32>, muted: bool },
}

struct WorkerSnapshot {
    generation: u64,
    sessions: Vec<LoadedAppSession>,
}

struct WorkerHandle {
    sender: SyncSender<WorkerRequest>,
    _thread: JoinHandle<()>,
}

/// Lazy single-thread worker for per-app audio sessions, icons, and writes.
/// No thread is spawned until the speaker popup actually opens.
pub(crate) struct AppVolumeWorker {
    hwnd: isize,
    notify_msg: u32,
    generation: u64,
    latest: Arc<Mutex<Option<WorkerSnapshot>>>,
    worker: Option<WorkerHandle>,
}

impl AppVolumeWorker {
    pub(crate) fn new(hwnd: HWND) -> Self {
        Self::with_message(hwnd, APP_SESSIONS_LOADED)
    }

    pub(crate) fn with_message(hwnd: HWND, notify_msg: u32) -> Self {
        Self {
            hwnd: hwnd.0 as isize,
            notify_msg,
            generation: 0,
            latest: Arc::new(Mutex::new(None)),
            worker: None,
        }
    }

    fn ensure_started(&mut self) -> Option<&SyncSender<WorkerRequest>> {
        if self.worker.is_none() {
            let (sender, receiver) = sync_channel(WORKER_QUEUE_CAPACITY);
            let latest = Arc::clone(&self.latest);
            let hwnd = self.hwnd;
            let notify_msg = self.notify_msg;
            let thread = thread::Builder::new()
                .name("muelle-app-volume".into())
                .spawn(move || run_worker(hwnd, notify_msg, receiver, latest))
                .ok()?;
            self.worker = Some(WorkerHandle {
                sender,
                _thread: thread,
            });
        }
        self.worker.as_ref().map(|w| &w.sender)
    }

    pub(crate) fn request_refresh(&mut self, icon_side: u32) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        if let Some(sender) = self.ensure_started() {
            let _ = sender.try_send(WorkerRequest::Refresh {
                icon_side: icon_side.max(1),
                generation,
            });
        }
    }

    pub(crate) fn set_volume(&mut self, pids: Vec<u32>, percent: u8) {
        if pids.is_empty() {
            return;
        }
        if let Some(sender) = self.ensure_started() {
            let _ = sender.try_send(WorkerRequest::SetVolume { pids, percent });
        }
    }

    pub(crate) fn set_mute(&mut self, pids: Vec<u32>, muted: bool) {
        if pids.is_empty() {
            return;
        }
        if let Some(sender) = self.ensure_started() {
            let _ = sender.try_send(WorkerRequest::SetMute { pids, muted });
        }
    }

    pub(crate) fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        if let Ok(mut guard) = self.latest.lock() {
            *guard = None;
        }
    }

    pub(crate) fn take_ready(&self) -> Option<Vec<LoadedAppSession>> {
        let mut guard = self.latest.lock().ok()?;
        let snapshot = guard.take()?;
        (snapshot.generation == self.generation).then_some(snapshot.sessions)
    }
}

fn run_worker(
    hwnd: isize,
    notify_msg: u32,
    receiver: Receiver<WorkerRequest>,
    latest: Arc<Mutex<Option<WorkerSnapshot>>>,
) {
    power::set_thread_efficiency(true);
    // SAFETY: Dedicated worker thread owns its COM apartment and uninitializes on exit.
    let com_ok = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
    let mut icon_cache: Vec<(String, u32, Option<AppIcon>)> = Vec::new();

    while let Ok(first) = receiver.recv() {
        let mut pending_refresh = None;
        handle_request(first, &mut pending_refresh);
        // Coalesce bursty refresh requests while executing writes immediately.
        while let Ok(req) = receiver.try_recv() {
            handle_request(req, &mut pending_refresh);
        }
        if let Some((icon_side, generation)) = pending_refresh {
            let sessions = muelle_shell::status::list_app_audio_sessions()
                .into_iter()
                .enumerate()
                .map(|(idx, session)| {
                    let icon = if idx < MAX_APP_MIXER_ROWS {
                        session
                            .exe_path
                            .as_deref()
                            .and_then(|path| cached_icon(&mut icon_cache, path, icon_side))
                    } else {
                        None
                    };
                    LoadedAppSession { session, icon }
                })
                .collect();
            if let Ok(mut guard) = latest.lock() {
                *guard = Some(WorkerSnapshot {
                    generation,
                    sessions,
                });
            }
            // SAFETY: Posting a notification message to our own bar window.
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as *mut _)), notify_msg, WPARAM(0), LPARAM(0));
            }
        }
    }

    if com_ok {
        // SAFETY: Balanced with `CoInitializeEx` above after all work completes.
        unsafe {
            CoUninitialize();
        }
    }
}

fn handle_request(req: WorkerRequest, pending_refresh: &mut Option<(u32, u64)>) {
    match req {
        WorkerRequest::Refresh {
            icon_side,
            generation,
        } => {
            *pending_refresh = Some((icon_side, generation));
        }
        WorkerRequest::SetVolume { pids, percent } => {
            let _ = muelle_shell::status::set_app_audio_volume(&pids, percent);
        }
        WorkerRequest::SetMute { pids, muted } => {
            let _ = muelle_shell::status::set_app_audio_mute(&pids, muted);
        }
    }
}

fn cached_icon(
    cache: &mut Vec<(String, u32, Option<AppIcon>)>,
    exe_path: &str,
    side: u32,
) -> Option<AppIcon> {
    if let Some((_, _, cached)) = cache
        .iter()
        .find(|(path, cached_side, _)| path == exe_path && *cached_side == side)
    {
        return cached.clone();
    }
    let icon = muelle_shell::icons::load_icon(exe_path, side)
        .ok()
        .map(|image| AppIcon(Arc::new(image)));
    if cache.len() >= APP_ICON_CACHE_MAX {
        cache.remove(0);
    }
    cache.push((exe_path.to_owned(), side, icon.clone()));
    icon
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MixerSide {
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct VerticalVolumeLayout {
    pub(crate) master: Span,
    pub(crate) side: MixerSide,
    pub(crate) tab: Span,
    pub(crate) tab_top_offset: f32,
    pub(crate) tab_height: f32,
    pub(crate) mixer: Option<Span>,
}

pub(crate) fn max_detached_mixer_width(scale: f32) -> f32 {
    let px = |value: f32| (value * scale).round();
    px(MIXER_CHEVRON_STRIP
        + MIXER_DIVIDER_GAP
        + (MAX_APP_MIXER_ROWS as f32) * VERTICAL_APP_COL_WIDTH
        + MIXER_OUTER_PAD)
}

pub(crate) fn detached_mixer_width(app_count: usize, scale: f32) -> f32 {
    let px = |value: f32| (value * scale).round();
    let count = app_count.min(MAX_APP_MIXER_ROWS) as f32;
    px(MIXER_CHEVRON_STRIP + MIXER_DIVIDER_GAP + count * VERTICAL_APP_COL_WIDTH + MIXER_OUTER_PAD)
}

pub(crate) fn pick_mixer_side(
    master_left: f32,
    master_right: f32,
    min_x: f32,
    max_x: f32,
    scale: f32,
) -> MixerSide {
    let gap = (DETACHED_GAP * scale).round();
    let max_w = max_detached_mixer_width(scale);
    let space_right = (max_x - (master_right + gap)).max(0.0);
    let space_left = ((master_left - gap) - min_x).max(0.0);
    // Choose side stably based on full 5-app capacity so the tab never flips
    // sides as apps start or stop playing.
    if space_right >= max_w {
        MixerSide::Right
    } else if space_left >= max_w {
        MixerSide::Left
    } else if space_right >= space_left {
        MixerSide::Right
    } else {
        MixerSide::Left
    }
}

/// Where the mixer, or its tab, goes beside `master`, the Sound card.
pub(super) fn vertical_volume_layout(
    master: Span,
    screen_width: f32,
    scale: f32,
    app_count: usize,
    expanded: bool,
) -> VerticalVolumeLayout {
    let px = |value: f32| (value * scale).round();
    let margin = px(8.0);
    let gap = px(DETACHED_GAP);
    let min_x = margin;
    let max_x = screen_width - margin;
    let space_right = (max_x - (master.right + gap)).max(0.0);
    let space_left = ((master.left - gap) - min_x).max(0.0);
    let side = pick_mixer_side(master.left, master.right, min_x, max_x, scale);
    let tab_w = px(SIDE_TAB_WIDTH);
    let tab_h = px(SIDE_TAB_HEIGHT);
    let tab_top_offset = px((VERTICAL_PANEL_HEIGHT - SIDE_TAB_HEIGHT) / 2.0);
    let tab = match side {
        MixerSide::Right => {
            let left = (master.right + gap).min((max_x - tab_w).max(min_x));
            Span {
                left,
                right: left + tab_w,
            }
        }
        MixerSide::Left => {
            let right = (master.left - gap).max(min_x + tab_w);
            Span {
                left: right - tab_w,
                right,
            }
        }
    };
    let mixer = if expanded && app_count > 0 {
        let natural = detached_mixer_width(app_count, scale);
        let avail = match side {
            MixerSide::Right => space_right,
            MixerSide::Left => space_left,
        };
        let width = natural.min(avail.max(tab_w));
        Some(match side {
            MixerSide::Right => Span {
                left: tab.left,
                right: tab.left + width,
            },
            MixerSide::Left => Span {
                left: tab.right - width,
                right: tab.right,
            },
        })
    } else {
        None
    };
    VerticalVolumeLayout {
        master,
        side,
        tab,
        tab_top_offset,
        tab_height: tab_h,
        mixer,
    }
}

pub(crate) fn app_silenced(muted: bool, percent: u8) -> bool {
    muted || percent == 0
}

fn fill_color(light: bool, muted: bool) -> windows::UI::Color {
    if muted {
        if light {
            rgba(115, 122, 132, 165)
        } else {
            rgba(160, 168, 180, 155)
        }
    } else if light {
        rgba(40, 48, 58, 220)
    } else {
        rgba(240, 244, 250, 235)
    }
}

pub(crate) type AppTipZone = (usize, (f32, f32, f32, f32));

pub(crate) struct AppMixerSink<'a> {
    pub(crate) hits: &'a mut Vec<IslandHit>,
    pub(crate) controls: &'a mut Vec<(usize, AppSliderControls)>,
    pub(crate) tip_zones: &'a mut Vec<AppTipZone>,
}

/// Draws the compact detached frosted tab (`22x44`) that expands the
/// per-app mixer away from the unmodified Master capsule.
pub(crate) fn draw_detached_mixer_tab(
    gfx: &Gfx,
    content: &VisualCollection,
    geometry: IslandGeometry,
    side: MixerSide,
    hits: &mut Vec<IslandHit>,
) -> Result<()> {
    let c = &gfx.compositor;
    let px = |v: f32| geometry.px(v);
    let ink = geometry.ink();
    let chev_glyph = match side {
        MixerSide::Right => '\u{E76C}',
        MixerSide::Left => '\u{E76B}',
    };
    let chev = gfx.glyph_brush(&[(chev_glyph, 1.0)], geometry.scale * 0.48, ink)?;
    add_visual(
        c,
        content,
        &chev.brush.cast()?,
        (geometry.width - chev.width) / 2.0,
        (px(SIDE_TAB_HEIGHT) - chev.height) / 2.0,
        chev.width,
        chev.height,
    )?
    .SetOpacity(0.62)?;
    hits.push(geometry.hit(
        0.0,
        0.0,
        geometry.width,
        px(SIDE_TAB_HEIGHT),
        IslandAction::ToggleVerticalMixer,
    ));
    Ok(())
}

/// Draws the detached `180px`-tall per-app mixer panel beside Master.
/// Keeps the collapse chevron pinned to the inner edge at the exact same
/// screen position as the collapsed side tab.
pub(crate) fn draw_detached_app_mixer(
    gfx: &Gfx,
    content: &VisualCollection,
    geometry: IslandGeometry,
    sessions: &[AppSessionView],
    side: MixerSide,
    animate_apps: bool,
    sink: AppMixerSink<'_>,
) -> Result<()> {
    let count = sessions.len().min(MAX_APP_MIXER_ROWS);
    if count == 0 {
        return Ok(());
    }
    let c = &gfx.compositor;
    let px = |v: f32| geometry.px(v);
    let ink = geometry.ink();
    let strip_w = px(MIXER_CHEVRON_STRIP);
    let divider_gap = px(MIXER_DIVIDER_GAP);
    let outer_pad = px(MIXER_OUTER_PAD);
    let col_w = ((geometry.width - strip_w - divider_gap - outer_pad) / count as f32)
        .clamp(px(28.0), px(VERTICAL_APP_COL_WIDTH));
    let (toggle_left, divider_x, mut col_x, chev_glyph) = match side {
        MixerSide::Right => (0.0, strip_w + px(2.0), strip_w + divider_gap, '\u{E76B}'),
        MixerSide::Left => {
            let left = geometry.width - strip_w;
            (
                left,
                left - px(2.0) - geometry.scale.max(1.0),
                outer_pad,
                '\u{E76C}',
            )
        }
    };

    let mid_y = px(VERTICAL_PANEL_HEIGHT / 2.0);
    let chev = gfx.glyph_brush(&[(chev_glyph, 1.0)], geometry.scale * 0.48, ink)?;
    add_visual(
        c,
        content,
        &chev.brush.cast()?,
        toggle_left + (strip_w - chev.width) / 2.0,
        mid_y - chev.height / 2.0,
        chev.width,
        chev.height,
    )?
    .SetOpacity(0.62)?;
    sink.hits.push(geometry.hit(
        toggle_left,
        mid_y - px(28.0),
        strip_w,
        px(56.0),
        IslandAction::ToggleVerticalMixer,
    ));

    let apps_group = c.CreateContainerVisual()?;
    let apps_layers = apps_group.Children()?;

    add_visual(
        c,
        &apps_layers,
        &c.CreateColorBrushWithColor(geometry.border())?.cast()?,
        divider_x,
        px(16.0),
        geometry.scale.max(1.0),
        px(VERTICAL_PANEL_HEIGHT - 32.0),
    )?
    .SetOpacity(0.55)?;

    let icon_side = px(18.0).max(1.0);
    let icon_px = icon_side as u32;
    let track_top = px(34.0);
    let track_height = px(96.0);

    for (idx, app) in sessions.iter().take(MAX_APP_MIXER_ROWS).enumerate() {
        let cx = col_x + col_w / 2.0;
        let silenced = app_silenced(app.muted, app.percent);

        let pct_lbl = gfx.text_brush_sized(
            &format!("{}%", app.percent),
            geometry.scale,
            10.5,
            false,
            ink,
        )?;
        let pct_vis = add_visual(
            c,
            &apps_layers,
            &pct_lbl.brush.cast()?,
            cx - pct_lbl.width / 2.0,
            px(12.0),
            pct_lbl.width,
            pct_lbl.height,
        )?;
        pct_vis.SetOpacity(if silenced { 0.45 } else { 0.80 })?;

        let track_left = cx - px(2.0);
        add_rounded_box(
            c,
            &apps_layers,
            track_left,
            track_top,
            px(4.0),
            track_height,
            px(2.0),
            geometry.control_fill(),
            None,
        )?;
        let (_, fill) = retained_rounded_box(
            c,
            &apps_layers,
            track_left,
            track_top,
            px(4.0),
            track_height,
            px(2.0),
            fill_color(geometry.light, silenced),
            None,
        )?;
        let mut slider = AppSliderControls {
            fill,
            value: pct_vis,
            geometry,
            length: track_height,
            center_x: cx,
            top_y: px(12.0),
            position_percent: None,
            label_percent: app.percent,
        };
        slider.move_to(app.percent)?;
        sink.controls.push((idx, slider));

        let hit_w = (col_w - px(10.0)).max(px(24.0));
        sink.hits.push(geometry.hit(
            cx - hit_w / 2.0,
            track_top - px(8.0),
            hit_w,
            track_height + px(16.0),
            IslandAction::AppVolume(
                idx,
                VolumeTrack {
                    start: geometry.top + track_top + track_height,
                    end: geometry.top + track_top,
                    across: geometry.left + cx,
                    horizontal: false,
                    input: false,
                },
            ),
        ));

        // App icon button at y = 155 (click to mute/unmute).
        let btn_s = px(28.0);
        if let Some(icon) = &app.icon
            && let Ok(brush) = gfx.icon_brush(&icon.0, icon_px)
        {
            let vis = add_visual(
                c,
                &apps_layers,
                &brush.cast()?,
                cx - icon_side / 2.0,
                px(155.0) - icon_side / 2.0,
                icon_side,
                icon_side,
            )?;
            if silenced {
                vis.SetOpacity(0.42)?;
            }
        } else {
            let sym = if silenced { glyph::MUTE } else { '\u{E994}' };
            let sym_b = gfx.glyph_brush(&[(sym, 1.0)], geometry.scale * 0.72, ink)?;
            add_visual(
                c,
                &apps_layers,
                &sym_b.brush.cast()?,
                cx - sym_b.width / 2.0,
                px(155.0) - sym_b.height / 2.0,
                sym_b.width,
                sym_b.height,
            )?
            .SetOpacity(if silenced { 0.45 } else { 0.88 })?;
        }
        sink.hits.push(geometry.hit(
            cx - btn_s / 2.0,
            px(155.0) - btn_s / 2.0,
            btn_s,
            btn_s,
            IslandAction::ToggleAppMute(idx),
        ));

        // Active playing dot or subtle muted glyph beneath the app icon.
        let ind_cy = px(171.0);
        if silenced {
            let mute_b = gfx.glyph_brush(&[(glyph::MUTE, 1.0)], geometry.scale * 0.38, ink)?;
            add_visual(
                c,
                &apps_layers,
                &mute_b.brush.cast()?,
                cx - mute_b.width / 2.0,
                ind_cy - mute_b.height / 2.0,
                mute_b.width,
                mute_b.height,
            )?
            .SetOpacity(0.48)?;
        } else if app.active {
            let dot_d = px(4.0).max(4.0);
            add_rounded_box(
                c,
                &apps_layers,
                cx - dot_d / 2.0,
                ind_cy - dot_d / 2.0,
                dot_d,
                dot_d,
                dot_d / 2.0,
                rgba(48, 209, 88, 240),
                None,
            )?;
        }

        // Full-column tooltip zone for native StatusTip showing the app's name.
        sink.tip_zones.push((
            idx,
            (
                geometry.left + col_x,
                geometry.top,
                geometry.left + col_x + col_w,
                geometry.top + px(VERTICAL_PANEL_HEIGHT),
            ),
        ));

        col_x += col_w;
    }

    content.InsertAtTop(&apps_group)?;
    if animate_apps {
        let ease =
            c.CreateCubicBezierEasingFunction(Vector2::new(0.22, 1.0), Vector2::new(0.36, 1.0))?;
        let fade = c.CreateScalarKeyFrameAnimation()?;
        fade.SetDuration(TimeSpan {
            Duration: 180 * 10_000,
        })?;
        fade.InsertKeyFrame(0.0, 0.0)?;
        fade.InsertKeyFrameWithEasingFunction(1.0, 1.0, &ease)?;
        let _ = apps_group.StartAnimation(h!("Opacity"), &fade);
    }
    Ok(())
}

pub(crate) fn animate_detached_mixer_expand(
    gfx: &Gfx,
    visual: &ContainerVisual,
    layout: VerticalVolumeLayout,
    panel_top: f32,
    panel_h: f32,
    radius: f32,
    scale: f32,
) -> Result<()> {
    let Some(mixer_span) = layout.mixer else {
        return Ok(());
    };
    let c = &gfx.compositor;
    let ease =
        c.CreateCubicBezierEasingFunction(Vector2::new(0.22, 1.0), Vector2::new(0.36, 1.0))?;
    let shadow_pad = (20.0 * scale).round();
    let clip_geom = c.CreateRoundedRectangleGeometry()?;
    let clip_radius = radius + shadow_pad;
    clip_geom.SetCornerRadius(Vector2::new(clip_radius, clip_radius))?;

    let start_offset = Vector2::new(
        layout.tab.left.round() - shadow_pad,
        panel_top + layout.tab_top_offset - shadow_pad,
    );
    let end_offset = Vector2::new(mixer_span.left.round() - shadow_pad, panel_top - shadow_pad);
    let start_size = Vector2::new(
        layout.tab.width() + 2.0 * shadow_pad,
        layout.tab_height + 2.0 * shadow_pad,
    );
    let end_size = Vector2::new(
        mixer_span.width() + 2.0 * shadow_pad,
        panel_h + 2.0 * shadow_pad,
    );
    clip_geom.SetOffset(end_offset)?;
    clip_geom.SetSize(end_size)?;
    visual.SetClip(&c.CreateGeometricClipWithGeometry(&clip_geom)?)?;

    let motion = TimeSpan {
        Duration: 220 * 10_000,
    };
    let offset_anim = c.CreateVector2KeyFrameAnimation()?;
    offset_anim.SetDuration(motion)?;
    offset_anim.InsertKeyFrame(0.0, start_offset)?;
    offset_anim.InsertKeyFrameWithEasingFunction(1.0, end_offset, &ease)?;
    clip_geom.StartAnimation(h!("Offset"), &offset_anim)?;

    let size_anim = c.CreateVector2KeyFrameAnimation()?;
    size_anim.SetDuration(motion)?;
    size_anim.InsertKeyFrame(0.0, start_size)?;
    size_anim.InsertKeyFrameWithEasingFunction(1.0, end_size, &ease)?;
    clip_geom.StartAnimation(h!("Size"), &size_anim)?;
    Ok(())
}

pub(crate) fn animate_detached_tab_appear(
    gfx: &Gfx,
    visual: &ContainerVisual,
    side: MixerSide,
    slide_px: f32,
) -> Result<()> {
    let c = &gfx.compositor;
    let ease =
        c.CreateCubicBezierEasingFunction(Vector2::new(0.22, 1.0), Vector2::new(0.36, 1.0))?;
    let motion = TimeSpan {
        Duration: 160 * 10_000,
    };
    let slide = c.CreateScalarKeyFrameAnimation()?;
    slide.SetDuration(motion)?;
    slide.InsertKeyFrame(
        0.0,
        if side == MixerSide::Right {
            -slide_px
        } else {
            slide_px
        },
    )?;
    slide.InsertKeyFrameWithEasingFunction(1.0, 0.0, &ease)?;

    let fade = c.CreateScalarKeyFrameAnimation()?;
    fade.SetDuration(motion)?;
    fade.InsertKeyFrame(0.0, 0.0)?;
    fade.InsertKeyFrameWithEasingFunction(1.0, 1.0, &ease)?;

    visual.StartAnimation(h!("Offset.X"), &slide)?;
    visual.StartAnimation(h!("Opacity"), &fade)?;
    Ok(())
}

pub(crate) fn animate_detached_tab_settle(gfx: &Gfx, visual: &ContainerVisual) -> Result<()> {
    let c = &gfx.compositor;
    let ease =
        c.CreateCubicBezierEasingFunction(Vector2::new(0.22, 1.0), Vector2::new(0.36, 1.0))?;
    let fade = c.CreateScalarKeyFrameAnimation()?;
    fade.SetDuration(TimeSpan {
        Duration: 140 * 10_000,
    })?;
    fade.InsertKeyFrame(0.0, 0.45)?;
    fade.InsertKeyFrameWithEasingFunction(1.0, 1.0, &ease)?;
    visual.StartAnimation(h!("Opacity"), &fade)?;
    Ok(())
}

impl MenuBar {
    pub(super) fn draw_detached_mixer_tab(
        &mut self,
        gfx: &Gfx,
        content: &VisualCollection,
        geometry: IslandGeometry,
        side: MixerSide,
    ) -> Result<()> {
        draw_detached_mixer_tab(gfx, content, geometry, side, &mut self.island_hits)
    }

    pub(super) fn draw_detached_app_mixer(
        &mut self,
        gfx: &Gfx,
        content: &VisualCollection,
        geometry: IslandGeometry,
        look: &Look,
        side: MixerSide,
        animate_apps: bool,
    ) -> Result<()> {
        draw_detached_app_mixer(
            gfx,
            content,
            geometry,
            &look.app_sessions,
            side,
            animate_apps,
            AppMixerSink {
                hits: &mut self.island_hits,
                controls: &mut self.app_volume_controls,
                tip_zones: &mut self.app_tip_zones,
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn master(center: f32, screen_width: f32) -> Span {
        super::super::controls::card_span_under(center, 44.0, screen_width, 1.0)
    }

    #[test]
    fn app_silenced_treats_zero_percent_and_muted_consistently() {
        assert!(app_silenced(true, 50));
        assert!(app_silenced(false, 0));
        assert!(app_silenced(true, 0));
        assert!(!app_silenced(false, 1));
    }

    #[test]
    fn detached_layout_expands_right_when_space_allows_and_caps_at_five_apps() {
        let collapsed = vertical_volume_layout(master(500.0, 1200.0), 1200.0, 1.0, 2, false);
        assert_eq!(collapsed.side, MixerSide::Right);
        assert_eq!(
            collapsed.master,
            Span {
                left: 478.0,
                right: 522.0
            }
        );
        assert_eq!(collapsed.tab.left, 528.0);
        assert_eq!(collapsed.tab.width(), 22.0);
        assert_eq!(collapsed.tab_height, 44.0);
        assert_eq!(collapsed.tab_top_offset, 68.0);
        assert!(collapsed.mixer.is_none());

        let expanded = vertical_volume_layout(master(500.0, 1200.0), 1200.0, 1.0, 2, true);
        assert_eq!(expanded.side, MixerSide::Right);
        assert_eq!(expanded.tab.left, expanded.master.right + 6.0);
        assert_eq!(
            expanded.mixer,
            Some(Span {
                left: expanded.tab.left,
                right: expanded.tab.left + 22.0 + 5.0 + 2.0 * 42.0 + 6.0,
            })
        );

        let five = vertical_volume_layout(master(500.0, 1600.0), 1600.0, 1.0, 5, true);
        let eight = vertical_volume_layout(master(500.0, 1600.0), 1600.0, 1.0, 8, true);
        assert_eq!(five, eight);
    }

    #[test]
    fn detached_layout_flips_left_near_right_edge_keeping_master_anchored() {
        let collapsed = vertical_volume_layout(master(1150.0, 1200.0), 1200.0, 1.0, 3, false);
        assert_eq!(collapsed.side, MixerSide::Left);
        assert_eq!(
            collapsed.master,
            Span {
                left: 1128.0,
                right: 1172.0
            }
        );
        assert_eq!(collapsed.tab.right, collapsed.master.left - 6.0);
        assert_eq!(collapsed.tab.width(), 22.0);
        assert!(collapsed.mixer.is_none());

        let expanded = vertical_volume_layout(master(1150.0, 1200.0), 1200.0, 1.0, 3, true);
        assert_eq!(expanded.side, MixerSide::Left);
        assert_eq!(expanded.master, collapsed.master);
        assert_eq!(collapsed.tab.right, expanded.master.left - 6.0);
        assert_eq!(
            expanded.mixer,
            Some(Span {
                left: collapsed.tab.right - (22.0 + 5.0 + 3.0 * 42.0 + 6.0),
                right: collapsed.tab.right,
            })
        );
    }
}
