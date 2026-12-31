//! The System card under the menu bar's monitor readout: CPU, GPU, memory,
//! drives and the active network adapter, sampled once a second while open.

use std::{
    collections::VecDeque,
    sync::mpsc::{Receiver, TryRecvError, channel},
    thread,
    time::{Duration, Instant},
};

use anyhow::Result;
use muelle_config::Language;
use muelle_shell::hardware::{self, Adapter, Cpu, Drive, Gpu, Memory, Nvidia};
use windows::{
    UI::Composition::VisualCollection,
    Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer},
    core::Interface,
};

use super::{
    Island, IslandAction, MenuBar, SYSTEM_TIMER,
    island::IslandGeometry,
    paint::{add_rounded_box, add_visual, rgba},
};
use crate::{gfx::Gfx, strings};

pub(super) const SYSTEM_CARD_WIDTH: f32 = 340.0;
pub(super) const SYSTEM_CARD_PADDING: f32 = 14.0;
pub(super) const SYSTEM_CPU_HEIGHT: f32 = 64.0;
pub(super) const SYSTEM_GPU_HEIGHT: f32 = 64.0;
pub(super) const SYSTEM_MEMORY_HEIGHT: f32 = 44.0;
pub(super) const SYSTEM_DRIVES_HEADING: f32 = 20.0;
pub(super) const SYSTEM_DRIVE_ROW: f32 = 26.0;
pub(super) const SYSTEM_NETWORK_HEIGHT: f32 = 120.0;
pub(super) const SYSTEM_FOOTER_HEIGHT: f32 = 28.0;
/// The network graph's span, one sample a second.
pub(super) const HISTORY_SECONDS: usize = 60;
/// How often the card samples while it is open.
pub(super) const SYSTEM_EVERY_MS: u32 = 1_000;

/// What the card shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct SystemState {
    pub cpu: Cpu,
    /// Processor time in use, 0 to 100.
    pub cpu_usage: Option<u8>,
    pub gpu: Option<Gpu>,
    pub memory: Option<Memory>,
    pub drives: Vec<Drive>,
    pub adapter: Option<Adapter>,
    /// Bytes per second received and sent this second.
    pub rates: Option<(u64, u64)>,
    /// The last minute of rates, oldest first.
    pub history: VecDeque<(u64, u64)>,
}

impl SystemState {
    /// This second's rates. A second without one adds nothing: the graph
    /// keeps what it had.
    pub fn push_rates(&mut self, rates: Option<(u64, u64)>) {
        self.rates = rates;
        if let Some(rates) = rates {
            if self.history.len() == HISTORY_SECONDS {
                self.history.pop_front();
            }
            self.history.push_back(rates);
        }
    }
}

/// Reads the sensors once a second while the card is open, keeping what a
/// rate needs between two readings.
pub(super) struct SystemSampler {
    monitor: muelle_shell::monitor::Sampler,
    /// `None` without an NVIDIA driver: the card has no GPU section.
    nvidia: Option<Nvidia>,
    last: Option<Counters>,
    drives: DriveReader,
    /// Samples taken since the card opened.
    samples: u32,
}

/// Whether this sample re-reads the drives' space: it changes slowly, and
/// asking every second could keep a sleeping hard disk awake.
pub(super) fn drives_due(sample: u32) -> bool {
    sample.is_multiple_of(10)
}

/// How long opening the card waits for the drives.
const DRIVES_PATIENCE: Duration = Duration::from_millis(50);

/// Reads the drives on a thread of its own: Windows answers for a sleeping
/// hard disk only once it has spun up, and the Dock froze meanwhile. One
/// thread at a time, however long it takes.
#[derive(Default)]
struct DriveReader(Option<Receiver<Vec<Drive>>>);

impl DriveReader {
    fn ask(&mut self, read: impl FnOnce() -> Vec<Drive> + Send + 'static) {
        if self.0.is_some() {
            return;
        }
        let (sender, receiver) = channel();
        let reading = thread::Builder::new()
            .name("muelle-drives".into())
            .spawn(move || {
                let _ = sender.send(read());
            });
        self.0 = reading.is_ok().then_some(receiver);
    }

    /// The drives, once they have been read.
    fn answer(&mut self, patience: Duration) -> Option<Vec<Drive>> {
        let receiver = self.0.as_ref()?;
        let answer = if patience.is_zero() {
            receiver.try_recv()
        } else {
            receiver
                .recv_timeout(patience)
                .map_err(|error| match error {
                    std::sync::mpsc::RecvTimeoutError::Timeout => TryRecvError::Empty,
                    std::sync::mpsc::RecvTimeoutError::Disconnected => TryRecvError::Disconnected,
                })
        };
        if !matches!(answer, Err(TryRecvError::Empty)) {
            self.0 = None;
        }
        answer.ok()
    }
}

impl SystemSampler {
    pub fn new() -> Self {
        Self {
            monitor: muelle_shell::monitor::Sampler::default(),
            nvidia: Nvidia::load(),
            last: None,
            drives: DriveReader::default(),
            samples: 0,
        }
    }

    pub fn sample(&mut self, state: &mut SystemState) {
        state.cpu_usage = self.monitor.sample().cpu;
        state.cpu = hardware::cpu();
        state.gpu = self.nvidia.as_ref().and_then(Nvidia::read);
        state.memory = hardware::memory();
        if drives_due(self.samples) {
            self.drives.ask(hardware::drives);
        }
        // Awake disks answer at once, and the card opens at its full height.
        let patience = if self.samples == 0 {
            DRIVES_PATIENCE
        } else {
            Duration::ZERO
        };
        if let Some(drives) = self.drives.answer(patience) {
            state.drives = drives;
        }
        self.samples = self.samples.wrapping_add(1);
        state.adapter = hardware::active_adapter();
        let rates = match &state.adapter {
            Some(adapter) => {
                let now = Counters {
                    at: Instant::now(),
                    adapter: adapter.name.clone(),
                    received: adapter.received,
                    sent: adapter.sent,
                };
                let rates = adapter_rates(self.last.as_ref(), &now);
                self.last = Some(now);
                rates
            }
            None => {
                self.last = None;
                None
            }
        };
        state.push_rates(rates);
    }
}

/// An adapter's byte counters at one moment.
#[derive(Clone, Debug)]
pub(super) struct Counters {
    pub at: Instant,
    pub adapter: String,
    pub received: u64,
    pub sent: u64,
}

/// Bytes per second between two readings of the same adapter. Another
/// adapter, or a counter that went back (a reset), gives none.
pub(super) fn adapter_rates(last: Option<&Counters>, now: &Counters) -> Option<(u64, u64)> {
    let last = last.filter(|last| last.adapter == now.adapter)?;
    let seconds = now.at.checked_duration_since(last.at)?.as_secs_f64();
    if seconds <= 0.0 {
        return None;
    }
    let per_second = |then: u64, now: u64| {
        now.checked_sub(then)
            .map(|bytes| (bytes as f64 / seconds).round() as u64)
    };
    Some((
        per_second(last.received, now.received)?,
        per_second(last.sent, now.sent)?,
    ))
}

/// "16.0 / 64.0 GB", or in terabytes from 1024 GB, in binary units with
/// the labels Task Manager and Explorer give them.
pub(super) fn size_text(used: u64, total: u64) -> String {
    const GB: f64 = (1u64 << 30) as f64;
    let (divisor, unit, places) = if total as f64 >= 1_024.0 * GB {
        (1_024.0 * GB, "TB", 2)
    } else {
        (GB, "GB", 1)
    };
    format!(
        "{:.places$} / {:.places$} {unit}",
        used as f64 / divisor,
        total as f64 / divisor
    )
}

pub(super) fn percent_text(value: Option<u8>) -> String {
    value.map_or_else(|| "—".into(), |value| format!("{value}%"))
}

pub(super) fn celsius_text(value: Option<f32>) -> String {
    value.map_or_else(|| "—".into(), |value| format!("{value:.0} °C"))
}

/// In GHz from 1000 MHz, as a processor's clock is quoted.
pub(super) fn clock_text(mhz: Option<f32>) -> String {
    match mhz {
        None => "—".into(),
        Some(mhz) if mhz >= 1_000.0 => format!("{:.2} GHz", mhz / 1_000.0),
        Some(mhz) => format!("{mhz:.0} MHz"),
    }
}

/// A link's speed as Windows' adapter details show it.
pub(super) fn link_text(bps: u64) -> String {
    if bps >= 1_000_000_000 {
        let gbps = bps as f64 / 1e9;
        let text = format!("{gbps:.1}");
        format!("{} Gbps", text.trim_end_matches(".0"))
    } else {
        format!("{:.0} Mbps", bps as f64 / 1e6)
    }
}

/// How full a bar is, 0 to 1.
pub(super) fn used_share(used: u64, total: u64) -> f32 {
    if total == 0 {
        return 0.0;
    }
    (used as f64 / total as f64).clamp(0.0, 1.0) as f32
}

pub(super) fn system_card_height(state: &SystemState) -> f32 {
    let gpu = if state.gpu.is_some() {
        SYSTEM_GPU_HEIGHT
    } else {
        0.0
    };
    let drives = if state.drives.is_empty() {
        0.0
    } else {
        SYSTEM_DRIVES_HEADING + state.drives.len() as f32 * SYSTEM_DRIVE_ROW
    };
    2.0 * SYSTEM_CARD_PADDING
        + SYSTEM_CPU_HEIGHT
        + gpu
        + SYSTEM_MEMORY_HEIGHT
        + drives
        + SYSTEM_NETWORK_HEIGHT
        + SYSTEM_FOOTER_HEIGHT
}

impl MenuBar {
    /// Opens the card with a first reading, then samples once a second
    /// until it closes.
    pub(super) fn open_system_panel(&mut self, gfx: &Gfx) -> Result<()> {
        let mut sampler = SystemSampler::new();
        // A new graph: the last one would have a gap of however long the
        // card was closed.
        self.system = SystemState::default();
        sampler.sample(&mut self.system);
        self.system_sampler = Some(sampler);
        // SAFETY: A timer on our own window.
        unsafe {
            SetTimer(Some(self.hwnd), SYSTEM_TIMER, SYSTEM_EVERY_MS, None);
        }
        self.open_icon_panel(gfx, Island::System)
    }

    /// A second of the open card. Once it has closed, the timer and the
    /// sensors (NVML among them) go.
    pub fn system_tick(&mut self, gfx: &Gfx) -> Result<()> {
        if self.panel != Some(Island::System) {
            self.system_sampler = None;
            // SAFETY: A timer on our own window.
            unsafe {
                let _ = KillTimer(Some(self.hwnd), SYSTEM_TIMER);
            }
            return Ok(());
        }
        let Some(sampler) = &mut self.system_sampler else {
            return Ok(());
        };
        sampler.sample(&mut self.system);
        let Some(mut look) = self.look.clone() else {
            return Ok(());
        };
        look.system = self.system.clone();
        self.apply_look(gfx, look)
    }
}

fn decimal_comma() -> bool {
    matches!(
        strings::language(),
        Language::Es | Language::Fr | Language::Pt | Language::Ru
    )
}

/// Segoe Fluent Icons' chevron pointing right.
const CHEVRON_RIGHT: char = '\u{E76C}';
const BAR_HEIGHT: f32 = 4.0;
const DRIVE_BAR_HEIGHT: f32 = 3.0;
const GRAPH_HEIGHT: f32 = 48.0;

/// One section's text, laid out by `draw_system_card`.
struct Section<'a> {
    heading: &'a str,
    figures: String,
    /// The second line: a name, with a figure at its right.
    line: Option<(String, Option<String>)>,
    /// How full its bar is.
    share: Option<f32>,
}

impl MenuBar {
    /// CPU, GPU, memory, drives and network, then the Task Manager link.
    pub(super) fn draw_system_card(
        &mut self,
        gfx: &Gfx,
        layers: &VisualCollection,
        geometry: IslandGeometry,
    ) -> Result<()> {
        let text = strings::text();
        let state = self.system.clone();
        let mut top = SYSTEM_CARD_PADDING;

        let cpu = Section {
            heading: "CPU",
            figures: [
                percent_text(state.cpu_usage),
                celsius_text(state.cpu.temperature),
                clock_text(state.cpu.clock_mhz),
            ]
            .join("  ·  "),
            line: state.cpu.name.clone().map(|name| (name, None)),
            share: state.cpu_usage.map(|usage| f32::from(usage) / 100.0),
        };
        draw_section(gfx, layers, geometry, &cpu, top, SYSTEM_CPU_HEIGHT)?;
        top += SYSTEM_CPU_HEIGHT;

        if let Some(gpu) = &state.gpu {
            let vram = gpu
                .memory_used
                .zip(gpu.memory_total)
                .map(|(used, total)| size_text(used, total));
            let section = Section {
                heading: "GPU",
                figures: [
                    percent_text(gpu.usage),
                    celsius_text(gpu.temperature.map(|value| value as f32)),
                    clock_text(gpu.clock_mhz.map(|value| value as f32)),
                ]
                .join("  ·  "),
                line: Some((gpu.name.clone().unwrap_or_else(|| "GPU".into()), vram)),
                share: gpu.usage.map(|usage| f32::from(usage) / 100.0),
            };
            draw_section(gfx, layers, geometry, &section, top, SYSTEM_GPU_HEIGHT)?;
            top += SYSTEM_GPU_HEIGHT;
        }

        let memory = Section {
            heading: text.system_memory,
            figures: state.memory.map_or_else(
                || "—".into(),
                |memory| {
                    let share = used_share(memory.used, memory.total);
                    format!(
                        "{}  ·  {:.0}%",
                        size_text(memory.used, memory.total),
                        share * 100.0
                    )
                },
            ),
            line: None,
            share: state
                .memory
                .map(|memory| used_share(memory.used, memory.total)),
        };
        draw_section(gfx, layers, geometry, &memory, top, SYSTEM_MEMORY_HEIGHT)?;
        top += SYSTEM_MEMORY_HEIGHT;

        if !state.drives.is_empty() {
            heading(gfx, layers, geometry, text.system_drives, top)?;
            top += SYSTEM_DRIVES_HEADING;
            for drive in &state.drives {
                draw_drive(gfx, layers, geometry, drive, top)?;
                top += SYSTEM_DRIVE_ROW;
            }
        }

        self.draw_network(gfx, layers, geometry, &state, top)?;
        top += SYSTEM_NETWORK_HEIGHT;

        self.draw_task_manager_row(gfx, layers, geometry, top)
    }

    fn draw_network(
        &mut self,
        gfx: &Gfx,
        layers: &VisualCollection,
        geometry: IslandGeometry,
        state: &SystemState,
        top: f32,
    ) -> Result<()> {
        let text = strings::text();
        let comma = decimal_comma();
        let rate = |value: Option<u64>| {
            value.map_or_else(
                || "—".into(),
                |value| muelle_shell::monitor::format_rate(value, comma),
            )
        };
        let figures = format!(
            "↓ {}   ↑ {}",
            rate(state.rates.map(|(down, _)| down)),
            rate(state.rates.map(|(_, up)| up))
        );
        let Some(adapter) = &state.adapter else {
            let section = Section {
                heading: text.system_network,
                figures,
                line: Some((text.system_no_network.into(), None)),
                share: None,
            };
            draw_section(gfx, layers, geometry, &section, top, SYSTEM_NETWORK_HEIGHT)?;
            // The last minute stays, flat from the moment it went.
            return draw_graph(gfx, layers, geometry, &state.history, top + 58.0);
        };
        let section = Section {
            heading: text.system_network,
            figures,
            line: Some((adapter.name.clone(), adapter.link_bps.map(link_text))),
            share: None,
        };
        draw_section(gfx, layers, geometry, &section, top, SYSTEM_NETWORK_HEIGHT)?;

        // Addresses, under the adapter's name.
        let px = |v| geometry.px(v);
        let left = px(SYSTEM_CARD_PADDING);
        let right = geometry.width - px(SYSTEM_CARD_PADDING);
        let mut details = adapter.ipv4.join(", ");
        if let Some(gateway) = &adapter.gateway {
            if !details.is_empty() {
                details.push_str("  ·  ");
            }
            details.push_str("GW ");
            details.push_str(gateway);
        }
        if !details.is_empty() {
            let line = gfx.text_brush_fitted(
                &details,
                geometry.scale,
                11.0,
                false,
                geometry.ink(),
                right - left,
            )?;
            add_visual(
                &gfx.compositor,
                layers,
                &line.brush.cast()?,
                left,
                px(top + 38.0),
                line.width,
                line.height,
            )?
            .SetOpacity(0.6)?;
        }
        draw_graph(gfx, layers, geometry, &state.history, top + 58.0)
    }

    fn draw_task_manager_row(
        &mut self,
        gfx: &Gfx,
        layers: &VisualCollection,
        geometry: IslandGeometry,
        top: f32,
    ) -> Result<()> {
        let px = |v| geometry.px(v);
        let c = &gfx.compositor;
        let ink = geometry.ink();
        let left = px(SYSTEM_CARD_PADDING);
        let right = geometry.width - px(SYSTEM_CARD_PADDING);
        // A hairline above, as macOS menus separate their last item.
        add_rounded_box(
            c,
            layers,
            left,
            px(top),
            right - left,
            px(1.0).max(1.0),
            0.0,
            geometry.border(),
            None,
        )?;
        let label = gfx.text_brush_sized(
            strings::text().system_task_manager,
            geometry.scale,
            12.0,
            false,
            ink,
        )?;
        let label_top = px(top + 8.0);
        add_visual(
            c,
            layers,
            &label.brush.cast()?,
            left,
            label_top,
            label.width,
            label.height,
        )?
        .SetOpacity(0.85)?;
        let chevron = gfx.glyph_brush(&[(CHEVRON_RIGHT, 1.0)], geometry.scale * 0.55, ink)?;
        add_visual(
            c,
            layers,
            &chevron.brush.cast()?,
            (right - chevron.width).round(),
            (label_top + (label.height - chevron.height) / 2.0 + px(1.0)).round(),
            chevron.width,
            chevron.height,
        )?
        .SetOpacity(0.6)?;
        self.island_hits.push(geometry.hit(
            left - px(6.0),
            px(top + 2.0),
            right - left + px(12.0),
            px(SYSTEM_FOOTER_HEIGHT - 2.0),
            IslandAction::OpenTaskManager,
        ));
        Ok(())
    }
}

/// A section's heading, at the left of its first row.
fn heading(
    gfx: &Gfx,
    layers: &VisualCollection,
    geometry: IslandGeometry,
    label: &str,
    top: f32,
) -> Result<f32> {
    let brush = gfx.text_brush_sized(label, geometry.scale, 11.0, false, geometry.ink())?;
    add_visual(
        &gfx.compositor,
        layers,
        &brush.brush.cast()?,
        geometry.px(SYSTEM_CARD_PADDING),
        geometry.px(top),
        brush.width,
        brush.height,
    )?
    .SetOpacity(0.6)?;
    Ok(brush.height)
}

/// Text at the right edge, `top` its line's top.
fn right_text(
    gfx: &Gfx,
    layers: &VisualCollection,
    geometry: IslandGeometry,
    value: &str,
    size: f32,
    top: f32,
    opacity: f32,
) -> Result<f32> {
    let brush = gfx.text_brush_sized(value, geometry.scale, size, false, geometry.ink())?;
    let right = geometry.width - geometry.px(SYSTEM_CARD_PADDING);
    add_visual(
        &gfx.compositor,
        layers,
        &brush.brush.cast()?,
        (right - brush.width).round(),
        top,
        brush.width,
        brush.height,
    )?
    .SetOpacity(opacity)?;
    Ok(brush.width)
}

fn draw_section(
    gfx: &Gfx,
    layers: &VisualCollection,
    geometry: IslandGeometry,
    section: &Section<'_>,
    top: f32,
    height: f32,
) -> Result<()> {
    let px = |v| geometry.px(v);
    let left = px(SYSTEM_CARD_PADDING);
    let right = geometry.width - px(SYSTEM_CARD_PADDING);
    heading(gfx, layers, geometry, section.heading, top)?;
    right_text(gfx, layers, geometry, &section.figures, 11.0, px(top), 0.8)?;
    if let Some((name, figure)) = &section.line {
        let line_top = px(top + 18.0);
        let figure_width = match figure {
            Some(figure) => {
                right_text(gfx, layers, geometry, figure, 11.0, line_top + px(2.0), 0.6)?
            }
            None => 0.0,
        };
        let room = right - left - figure_width - if figure_width > 0.0 { px(10.0) } else { 0.0 };
        let line = gfx.text_brush_fitted(
            name,
            geometry.scale,
            13.0,
            false,
            geometry.ink(),
            room.max(px(40.0)),
        )?;
        add_visual(
            &gfx.compositor,
            layers,
            &line.brush.cast()?,
            left,
            line_top,
            line.width,
            line.height,
        )?;
    }
    if let Some(share) = section.share {
        // The bar sits where the section ends, less its own gap.
        let bar_top = px(top + height - 14.0 - BAR_HEIGHT / 2.0);
        draw_bar(gfx, layers, geometry, bar_top, px(BAR_HEIGHT), share)?;
    }
    Ok(())
}

fn draw_drive(
    gfx: &Gfx,
    layers: &VisualCollection,
    geometry: IslandGeometry,
    drive: &Drive,
    top: f32,
) -> Result<()> {
    let px = |v| geometry.px(v);
    let left = px(SYSTEM_CARD_PADDING);
    let right = geometry.width - px(SYSTEM_CARD_PADDING);
    let used = drive.total.saturating_sub(drive.free);
    let figure = right_text(
        gfx,
        layers,
        geometry,
        &size_text(used, drive.total),
        11.0,
        px(top),
        0.6,
    )?;
    let name = match &drive.label {
        Some(label) => format!("{}  {label}", drive.letter),
        None => drive.letter.clone(),
    };
    let line = gfx.text_brush_fitted(
        &name,
        geometry.scale,
        12.0,
        false,
        geometry.ink(),
        (right - left - figure - px(10.0)).max(px(30.0)),
    )?;
    add_visual(
        &gfx.compositor,
        layers,
        &line.brush.cast()?,
        left,
        px(top - 1.0),
        line.width,
        line.height,
    )?;
    draw_bar(
        gfx,
        layers,
        geometry,
        px(top + 17.0),
        px(DRIVE_BAR_HEIGHT),
        used_share(used, drive.total),
    )
}

/// A track across the card, filled to `share`.
fn draw_bar(
    gfx: &Gfx,
    layers: &VisualCollection,
    geometry: IslandGeometry,
    top: f32,
    height: f32,
    share: f32,
) -> Result<()> {
    let c = &gfx.compositor;
    let left = geometry.px(SYSTEM_CARD_PADDING);
    let length = (geometry.width - 2.0 * left).max(1.0);
    let radius = height / 2.0;
    add_rounded_box(
        c,
        layers,
        left,
        top,
        length,
        height,
        radius,
        geometry.control_fill(),
        None,
    )?;
    let fill = (length * share.clamp(0.0, 1.0)).round();
    if fill >= 1.0 {
        add_rounded_box(
            c,
            layers,
            left,
            top,
            fill.max(height),
            height,
            radius,
            fill_color(geometry, share),
            None,
        )?;
    }
    Ok(())
}

/// The bar's fill: the bar's own ink, amber from 75% and red from 90%, as
/// macOS's storage bars warn.
fn fill_color(geometry: IslandGeometry, share: f32) -> windows::UI::Color {
    if share >= 0.9 {
        rgba(255, 69, 58, 235)
    } else if share >= 0.75 {
        rgba(255, 159, 10, 235)
    } else if geometry.light {
        rgba(40, 48, 58, 220)
    } else {
        rgba(240, 244, 250, 235)
    }
}

/// The last minute of download (accent) and upload (lighter) rates, newest
/// at the right, scaled to the busiest second.
fn draw_graph(
    gfx: &Gfx,
    layers: &VisualCollection,
    geometry: IslandGeometry,
    history: &VecDeque<(u64, u64)>,
    top: f32,
) -> Result<()> {
    let c = &gfx.compositor;
    let px = |v| geometry.px(v);
    let left = px(SYSTEM_CARD_PADDING);
    let width = geometry.width - 2.0 * left;
    let top = px(top);
    let height = px(GRAPH_HEIGHT);
    add_rounded_box(
        c,
        layers,
        left,
        top,
        width,
        height,
        px(6.0),
        geometry.control_fill(),
        None,
    )?;
    let busiest = history
        .iter()
        .map(|(down, up)| (*down).max(*up))
        .max()
        .unwrap_or(0)
        .max(1);
    let slot = width / HISTORY_SECONDS as f32;
    let accent = muelle_shell::system::accent_color()
        .map_or(rgba(10, 132, 255, 235), |[r, g, b]| rgba(r, g, b, 235));
    let up_color = if geometry.light {
        rgba(40, 48, 58, 150)
    } else {
        rgba(240, 244, 250, 170)
    };
    let inner = height - px(4.0);
    let first = HISTORY_SECONDS - history.len();
    for (index, (down, up)) in history.iter().enumerate() {
        let x = left + (first + index) as f32 * slot;
        for (value, color, inset) in [(*down, accent, 0.0), (*up, up_color, slot * 0.25)] {
            let bar = (inner * value as f32 / busiest as f32).round();
            if bar < 1.0 {
                continue;
            }
            add_rounded_box(
                c,
                layers,
                (x + inset).round(),
                top + height - px(2.0) - bar,
                (slot - 1.0 - 2.0 * inset).max(1.0),
                bar,
                0.0,
                color,
                None,
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use muelle_shell::hardware::{Drive, Gpu};
    use std::time::{Duration, Instant};

    fn drive(letter: &str) -> Drive {
        Drive {
            letter: letter.into(),
            label: None,
            total: 100,
            free: 40,
        }
    }

    #[test]
    fn sizes_use_gigabytes_until_a_terabyte() {
        // Binary units, as Task Manager and Explorer count: 64 GB of RAM
        // reads as 64, not 68.7.
        const GIB: u64 = 1 << 30;
        assert_eq!(size_text(16 * GIB, 64 * GIB), "16.0 / 64.0 GB");
        assert_eq!(size_text(GIB / 2, 2 * GIB), "0.5 / 2.0 GB");
        assert_eq!(size_text(1_024 * GIB, 4 * 1_024 * GIB), "1.00 / 4.00 TB");
        assert_eq!(size_text(0, 0), "0.0 / 0.0 GB");
    }

    #[test]
    fn figures_show_a_dash_without_a_reading() {
        assert_eq!(percent_text(Some(34)), "34%");
        assert_eq!(percent_text(None), "—");
        assert_eq!(celsius_text(Some(61.6)), "62 °C");
        assert_eq!(celsius_text(None), "—");
        assert_eq!(clock_text(Some(4_850.0)), "4.85 GHz");
        assert_eq!(clock_text(Some(210.0)), "210 MHz");
        assert_eq!(clock_text(None), "—");
    }

    #[test]
    fn drives_are_read_on_open_then_every_ten_seconds() {
        let due: Vec<u32> = (0..25).filter(|&sample| drives_due(sample)).collect();
        assert_eq!(due, [0, 10, 20]);
    }

    #[test]
    fn link_speed_reads_as_windows_shows_it() {
        assert_eq!(link_text(1_000_000_000), "1 Gbps");
        assert_eq!(link_text(2_500_000_000), "2.5 Gbps");
        assert_eq!(link_text(100_000_000), "100 Mbps");
        assert_eq!(link_text(866_700_000), "867 Mbps");
    }

    #[test]
    fn used_share_is_a_fraction_and_never_divides_by_zero() {
        assert_eq!(used_share(25, 100), 0.25);
        assert_eq!(used_share(5, 0), 0.0);
        assert_eq!(used_share(150, 100), 1.0);
    }

    #[test]
    fn card_height_follows_the_sections_it_has() {
        let base = 2.0 * SYSTEM_CARD_PADDING
            + SYSTEM_CPU_HEIGHT
            + SYSTEM_MEMORY_HEIGHT
            + SYSTEM_NETWORK_HEIGHT
            + SYSTEM_FOOTER_HEIGHT;
        let mut state = SystemState::default();
        assert_eq!(system_card_height(&state), base);
        state.gpu = Some(Gpu::default());
        assert_eq!(system_card_height(&state), base + SYSTEM_GPU_HEIGHT);
        state.drives = vec![drive("C:"), drive("D:")];
        assert_eq!(
            system_card_height(&state),
            base + SYSTEM_GPU_HEIGHT + SYSTEM_DRIVES_HEADING + 2.0 * SYSTEM_DRIVE_ROW
        );
    }

    #[test]
    fn history_keeps_the_last_sixty_seconds() {
        let mut state = SystemState::default();
        for second in 0..75u64 {
            state.push_rates(Some((second, second * 2)));
        }
        assert_eq!(state.history.len(), HISTORY_SECONDS);
        assert_eq!(state.history.front(), Some(&(15, 30)));
        assert_eq!(state.history.back(), Some(&(74, 148)));
        assert_eq!(state.rates, Some((74, 148)));
        // No rate this second: nothing is added, the graph stays.
        state.push_rates(None);
        assert_eq!(state.history.len(), HISTORY_SECONDS);
        assert_eq!(state.rates, None);
    }

    #[test]
    fn rates_need_the_same_adapter_and_counters_that_only_grow() {
        let then = Instant::now();
        let now = then + Duration::from_secs(2);
        let last = Counters {
            at: then,
            adapter: "Ethernet".into(),
            received: 1_000,
            sent: 500,
        };
        let next = |adapter: &str, received, sent| Counters {
            at: now,
            adapter: adapter.into(),
            received,
            sent,
        };
        assert_eq!(
            adapter_rates(Some(&last), &next("Ethernet", 3_000, 1_500)),
            Some((1_000, 500))
        );
        assert_eq!(
            adapter_rates(Some(&last), &next("Wi-Fi", 3_000, 1_500)),
            None
        );
        assert_eq!(
            adapter_rates(Some(&last), &next("Ethernet", 10, 1_500)),
            None
        );
        assert_eq!(adapter_rates(None, &next("Ethernet", 3_000, 1_500)), None);
    }

    #[test]
    fn a_sleeping_disk_is_waited_for_off_the_ui_thread() {
        let drive = Drive {
            letter: "D:".into(),
            label: None,
            total: 2,
            free: 1,
        };
        let (wake, asleep) = channel::<()>();
        let mut reader = DriveReader::default();
        let read = vec![drive.clone()];
        reader.ask(move || {
            let _ = asleep.recv();
            read
        });
        assert!(reader.answer(Duration::ZERO).is_none());
        reader.ask(|| panic!("one reading at a time"));
        assert!(wake.send(()).is_ok());
        assert_eq!(reader.answer(Duration::from_secs(5)), Some(vec![drive]));
        assert!(reader.0.is_none(), "ready to ask again");
    }
}
