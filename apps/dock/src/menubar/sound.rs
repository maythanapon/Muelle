//! The Sound card under the speaker: the default speakers and microphone,
//! each with its device list, volume and mute.

use anyhow::Result;
use muelle_shell::{
    audio_devices::{self, Device, Flow},
    status::{AudioWatch, Volume},
};

use windows::{UI::Composition::VisualCollection, core::Interface};

use super::{
    IslandAction, MenuBar, VolumeControls, VolumeTrack, glyph,
    island::IslandGeometry,
    paint::{add_rounded_box, add_visual, retained_rounded_box, rgba},
};
use crate::{gfx::Gfx, strings};

pub(super) const SOUND_CARD_WIDTH: f32 = 320.0;
/// One section: its label row, device row and slider.
pub(super) const SOUND_SECTION_HEIGHT: f32 = 64.0;
pub(super) const SOUND_LIST_ROW: f32 = 28.0;
/// More devices than this are left to the speaker's right-click menu.
pub(super) const SOUND_LIST_MAX_ROWS: usize = 6;
pub(super) const SOUND_CARD_PADDING: f32 = 14.0;

/// What the card shows, read when it opens and on every audio notification
/// while it is open. The speakers' volume is `Status::volume`.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct SoundState {
    pub outputs: Vec<Device>,
    pub inputs: Vec<Device>,
    /// The default microphone's volume, `None` without one.
    pub mic: Option<Volume>,
    /// The section whose device list is open.
    pub open_list: Option<Flow>,
}

impl SoundState {
    pub fn devices(&self, flow: Flow) -> &[Device] {
        match flow {
            Flow::Output => &self.outputs,
            Flow::Input => &self.inputs,
        }
    }

    pub fn current(&self, flow: Flow) -> Option<&Device> {
        self.devices(flow).iter().find(|device| device.default)
    }

    /// The rows the open list shows.
    pub fn listed(&self, flow: Flow) -> &[Device] {
        let devices = self.devices(flow);
        &devices[..devices.len().min(SOUND_LIST_MAX_ROWS)]
    }
}

impl SoundState {
    /// Whether `other` draws the same card, the microphone's level aside:
    /// a level alone moves its slider without a rebuild.
    pub fn same_layout(&self, other: &Self) -> bool {
        let mic = |state: &Self| state.mic.map(|volume| volume.muted);
        self.outputs == other.outputs
            && self.inputs == other.inputs
            && self.open_list == other.open_list
            && mic(self) == mic(other)
    }
}

impl MenuBar {
    /// Reads both device lists and the microphone's volume. Only while the
    /// card is open: nothing is listed in the background.
    pub(super) fn read_sound(&mut self) {
        self.sound.outputs = audio_devices::devices(Flow::Output);
        self.sound.inputs = audio_devices::devices(Flow::Input);
        self.sound.mic = self.mic.as_mut().and_then(AudioWatch::volume);
    }

    pub(super) fn toggle_devices(&mut self, gfx: &Gfx, flow: Flow) -> Result<()> {
        self.sound.open_list = (self.sound.open_list != Some(flow)).then_some(flow);
        self.redraw_sound(gfx)
    }

    pub(super) fn pick_device(&mut self, gfx: &Gfx, flow: Flow, index: usize) -> Result<()> {
        if let Some(device) = self.sound.listed(flow).get(index)
            && !device.default
            && let Err(error) = audio_devices::set_default(&device.id)
        {
            muelle_shell::log::line(&format!("cambiar el dispositivo de sonido: {error}"));
            crate::shell_work::notify_not_started();
        }
        self.sound.open_list = None;
        // Windows' notification of the new default redraws it again.
        self.read_sound();
        self.redraw_sound(gfx)
    }

    fn redraw_sound(&mut self, gfx: &Gfx) -> Result<()> {
        let Some(mut look) = self.look.clone() else {
            return Ok(());
        };
        look.sound = self.sound.clone();
        self.apply_look(gfx, look)
    }
}

/// Segoe Fluent Icons' crossed-out microphone, chevron and check mark.
const MIC_OFF: char = '\u{EC54}';
const CHEVRON_DOWN: char = '\u{E70D}';
const CHECK: char = '\u{E73E}';
const MUTE_BUTTON: f32 = 28.0;

impl MenuBar {
    /// The card: Speakers, then Microphone, each followed by its device
    /// list while open.
    pub(super) fn draw_sound_card(
        &mut self,
        gfx: &Gfx,
        layers: &VisualCollection,
        geometry: IslandGeometry,
    ) -> Result<()> {
        let mut top = SOUND_CARD_PADDING;
        for flow in [Flow::Output, Flow::Input] {
            if flow == Flow::Input {
                self.sound_mic_top = Some(geometry.top + geometry.px(top));
            }
            self.draw_sound_section(gfx, layers, geometry, flow, top)?;
            top += SOUND_SECTION_HEIGHT;
            if self.sound.open_list == Some(flow) {
                let rows = self.sound.listed(flow).to_vec();
                for (index, device) in rows.iter().enumerate() {
                    draw_device_row(gfx, layers, geometry, device, top)?;
                    // Inset so that rows never reach the next section's mute.
                    self.island_hits.push(geometry.hit(
                        geometry.px(SOUND_CARD_PADDING - 6.0),
                        geometry.px(top + 2.0),
                        geometry.width - geometry.px(2.0 * SOUND_CARD_PADDING - 12.0),
                        geometry.px(SOUND_LIST_ROW - 4.0),
                        IslandAction::PickDevice(flow, index),
                    ));
                    top += SOUND_LIST_ROW;
                }
            }
        }
        Ok(())
    }

    fn draw_sound_section(
        &mut self,
        gfx: &Gfx,
        layers: &VisualCollection,
        geometry: IslandGeometry,
        flow: Flow,
        top: f32,
    ) -> Result<()> {
        let px = |v| geometry.px(v);
        let c = &gfx.compositor;
        let ink = geometry.ink();
        let text = strings::text();
        let input = flow == Flow::Input;
        let volume = if input {
            self.sound.mic
        } else {
            self.status.volume
        };
        let left = px(SOUND_CARD_PADDING);
        let right = geometry.width - px(SOUND_CARD_PADDING);
        let label = if input {
            text.sound_microphone
        } else {
            text.sound_speakers
        };
        let heading = gfx.text_brush_sized(label, geometry.scale, 11.0, false, ink)?;
        add_visual(
            c,
            layers,
            &heading.brush.cast()?,
            left,
            px(top),
            heading.width,
            heading.height,
        )?
        .SetOpacity(0.6)?;

        // The device, which opens the list; or why there is none.
        let device_top = px(top + 18.0);
        let Some(volume) = volume else {
            let empty = if input {
                text.sound_no_microphone
            } else {
                text.media_no_output
            };
            let line =
                gfx.text_brush_fitted(empty, geometry.scale, 13.0, false, ink, right - left)?;
            add_visual(
                c,
                layers,
                &line.brush.cast()?,
                left,
                device_top,
                line.width,
                line.height,
            )?
            .SetOpacity(0.6)?;
            return Ok(());
        };
        let name = self
            .sound
            .current(flow)
            .map_or(label, |device| device.name.as_str())
            .to_owned();
        let chevron = gfx.glyph_brush(&[(CHEVRON_DOWN, 1.0)], geometry.scale * 0.6, ink)?;
        let line = gfx.text_brush_fitted(
            &name,
            geometry.scale,
            13.0,
            false,
            ink,
            right - left - chevron.width - px(6.0),
        )?;
        add_visual(
            c,
            layers,
            &line.brush.cast()?,
            left,
            device_top,
            line.width,
            line.height,
        )?;
        if !self.sound.devices(flow).is_empty() {
            add_visual(
                c,
                layers,
                &chevron.brush.cast()?,
                left + line.width + px(6.0),
                // The chevron's ink sits high in its box: one pixel down
                // centres it on the name.
                device_top + (line.height - chevron.height) / 2.0 + px(1.0),
                chevron.width,
                chevron.height,
            )?
            .SetOpacity(0.7)?;
            self.island_hits.push(geometry.hit(
                left - px(6.0),
                device_top - px(3.0),
                right - left + px(12.0),
                line.height + px(6.0),
                IslandAction::ToggleDevices(flow),
            ));
        }

        // Mute, at the right of the heading row, with the level before it.
        let symbol = match (input, volume.muted) {
            (true, true) => MIC_OFF,
            (true, false) => glyph::MICROPHONE,
            (false, true) => glyph::MUTE,
            (false, false) => glyph::VOLUME[volume.level.min(3) as usize],
        };
        let button = px(MUTE_BUTTON);
        let button_left = right - button + px(6.0);
        // The microphone glyph fills more of its box than the speaker's: a
        // little smaller, the two look the same size.
        let glyph_scale = if input { 0.75 } else { 0.8 };
        let icon = gfx.glyph_brush(&[(symbol, 1.0)], geometry.scale * glyph_scale, ink)?;
        let icon_left = button_left + (button - icon.width) / 2.0;
        // Centred on the heading's line, as the percentage beside it is.
        add_visual(
            c,
            layers,
            &icon.brush.cast()?,
            icon_left.round(),
            (px(top) + (heading.height - icon.height) / 2.0).round(),
            icon.width,
            icon.height,
        )?
        .SetOpacity(0.88)?;
        // Only its own row: the device row and the slider above are close.
        self.island_hits.push(geometry.hit(
            button_left,
            px(top - 2.0),
            button,
            px(17.0),
            if input {
                IslandAction::MuteMic
            } else {
                IslandAction::Mute
            },
        ));
        let target = if input {
            self.mic_target
        } else {
            self.volume_target
        };
        let percent = target.unwrap_or(volume.percent);
        // From the icon itself, not its wider button.
        let label_right = (icon_left - px(4.0)).round();
        let value_brush =
            gfx.text_brush_sized(&format!("{percent}%"), geometry.scale, 11.0, false, ink)?;
        let value = add_visual(
            c,
            layers,
            &value_brush.brush.cast()?,
            label_right - value_brush.width,
            px(top),
            value_brush.width,
            value_brush.height,
        )?;
        value.SetOpacity(0.8)?;

        // The slider, across the section.
        let center_y = px(top + 48.0);
        let slider_top = (center_y - px(2.0)).round();
        let length = (right - left).max(px(1.0));
        add_rounded_box(
            c,
            layers,
            left,
            slider_top,
            length,
            px(4.0),
            px(2.0),
            geometry.control_fill(),
            None,
        )?;
        let (_, fill) = retained_rounded_box(
            c,
            layers,
            left,
            slider_top,
            length,
            px(4.0),
            px(2.0),
            if geometry.light {
                rgba(40, 48, 58, 220)
            } else {
                rgba(240, 244, 250, 235)
            },
            None,
        )?;
        let mut controls = VolumeControls {
            fill,
            value: Some(value),
            geometry,
            length,
            horizontal: true,
            center_x: None,
            position_percent: None,
            label_percent: percent,
            label_anchor: Some((label_right, px(top))),
        };
        controls.move_to(percent)?;
        if input {
            self.mic_controls = Some(controls);
        } else {
            self.volume_controls = Some(controls);
        }
        // Less above the track than below: the device row is close.
        self.island_hits.push(geometry.hit(
            left - px(4.0),
            center_y - px(8.0),
            length + px(8.0),
            px(18.0),
            IslandAction::Volume(VolumeTrack {
                start: geometry.left + left,
                end: geometry.left + left + length,
                across: geometry.top + center_y,
                horizontal: true,
                input,
            }),
        ));
        Ok(())
    }
}

/// One device in an open list: a check on the one in use, then its name.
fn draw_device_row(
    gfx: &Gfx,
    layers: &VisualCollection,
    geometry: IslandGeometry,
    device: &Device,
    top: f32,
) -> Result<()> {
    let px = |v| geometry.px(v);
    let c = &gfx.compositor;
    let ink = geometry.ink();
    let left = px(SOUND_CARD_PADDING);
    let right = geometry.width - px(SOUND_CARD_PADDING);
    let row = px(SOUND_LIST_ROW);
    let indent = px(22.0);
    if device.default {
        add_rounded_box(
            c,
            layers,
            left - px(6.0),
            px(top) + px(2.0),
            right - left + px(12.0),
            row - px(4.0),
            px(6.0),
            geometry.control_fill(),
            None,
        )?;
        let check = gfx.glyph_brush(&[(CHECK, 1.0)], geometry.scale * 0.6, ink)?;
        add_visual(
            c,
            layers,
            &check.brush.cast()?,
            left,
            px(top) + (row - check.height) / 2.0,
            check.width,
            check.height,
        )?;
    }
    let name = gfx.text_brush_fitted(
        &device.name,
        geometry.scale,
        12.0,
        false,
        ink,
        right - left - indent,
    )?;
    let visual = add_visual(
        c,
        layers,
        &name.brush.cast()?,
        left + indent,
        px(top) + (row - name.height) / 2.0,
        name.width,
        name.height,
    )?;
    if !device.default {
        visual.SetOpacity(0.85)?;
    }
    Ok(())
}

pub(super) fn sound_card_height(state: &SoundState) -> f32 {
    let list = state.open_list.map_or(0, |flow| state.listed(flow).len());
    2.0 * SOUND_SECTION_HEIGHT + 2.0 * SOUND_CARD_PADDING + list as f32 * SOUND_LIST_ROW
}

#[cfg(test)]
mod tests {
    use super::*;
    use muelle_shell::audio_devices::{Device, Flow};

    fn device(name: &str, default: bool) -> Device {
        Device {
            id: format!("id-{name}"),
            name: name.into(),
            default,
        }
    }

    #[test]
    fn card_height_is_two_sections_plus_the_open_list() {
        let closed = 2.0 * SOUND_SECTION_HEIGHT + 2.0 * SOUND_CARD_PADDING;
        let mut state = SoundState {
            outputs: vec![device("a", true), device("b", false), device("c", false)],
            ..SoundState::default()
        };
        assert_eq!(sound_card_height(&state), closed);
        state.open_list = Some(Flow::Output);
        assert_eq!(sound_card_height(&state), closed + 3.0 * SOUND_LIST_ROW);
        state.outputs = (0..9).map(|i| device(&i.to_string(), i == 0)).collect();
        assert_eq!(sound_card_height(&state), closed + 6.0 * SOUND_LIST_ROW);
    }

    #[test]
    fn current_is_the_default_device_or_none() {
        let state = SoundState {
            outputs: vec![device("a", false), device("b", true)],
            ..SoundState::default()
        };
        assert_eq!(
            state.current(Flow::Output).map(|d| d.name.as_str()),
            Some("b")
        );
        assert_eq!(state.current(Flow::Input), None);
        assert_eq!(state.devices(Flow::Output).len(), 2);
    }
}
