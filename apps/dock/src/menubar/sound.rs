//! The Sound card under the speaker: the default speakers and microphone,
//! each with its device list, volume and mute.

use anyhow::Result;
use muelle_shell::{
    audio_devices::{self, Device, Flow},
    status::{AudioWatch, Volume},
};

use super::MenuBar;
use crate::gfx::Gfx;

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

pub(super) fn sound_card_height(state: &SoundState) -> f32 {
    let list = state
        .open_list
        .map_or(0, |flow| state.listed(flow).len());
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
        assert_eq!(state.current(Flow::Output).map(|d| d.name.as_str()), Some("b"));
        assert_eq!(state.current(Flow::Input), None);
        assert_eq!(state.devices(Flow::Output).len(), 2);
    }
}
