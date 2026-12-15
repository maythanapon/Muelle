# Sound Panel Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Clicking the speaker in the menu bar opens a Sound card, with a Speakers section and a Microphone section. Each section has a device picker, a percentage, a mute button and a horizontal slider. The card replaces the vertical volume capsule.

**Architecture:** Generalise `muelle_shell::status::AudioWatch` so it can follow either flow, and give the bar a second watch for the microphone. Device lists and switching reuse `muelle_shell::audio_devices`, which already lists active endpoints and switches the default through `IPolicyConfig`. The card is drawn by a new `menubar/sound.rs`. It reuses the existing volume-drag machinery, extended with a flag that says which flow a slider drives.

**Tech Stack:** Rust, windows-rs (Core Audio, Windows.UI.Composition), the existing `menubar` retained-visual helpers.

**Spec:** `docs/superpowers/specs/2026-12-15-sound-panel-design.md`

## Global Constraints

- Nothing polls. Updates come from Core Audio callbacks, which post the bar's existing audio message.
- Switching a device calls `audio_devices::set_default`, which covers all three roles. If it fails, log it and call `shell_work::notify_not_started()`, as `app/status_menus.rs` does.
- The classic player's volume capsule beside the music card (`render.rs`, `volume_popover_layout`) and the card player's volume row are unchanged.
- Scrolling over the speaker icon still changes the speaker volume. It opens the Sound card instead of the capsule.
- Keep upstream diffs small. New UI goes in `apps/dock/src/menubar/sound.rs`. Existing files only gain plumbing.
- Every user-visible string goes in all ten `strings/*.rs` files.

## Review Focus

- No microphone connected: the Microphone section shows "No microphone", has no slider or mute hits, and the card stays usable for speakers.
- The default device changes while the card is open (unplugged, or changed in Windows): names, percentages and lists update without the card closing.
- Dragging the mic slider must never change the speaker volume, and the reverse. A redraw in the middle of a drag must not move the drag to the other slider.
- More devices than fit (for example 8 outputs): the open list caps at `SOUND_LIST_MAX_ROWS = 6` visible rows. Extra devices are left out; the speaker's right-click menu still has them all.
- Multi-monitor mirrors: the mic watch moves with the audio watch when the primary bar changes (`lifecycle.rs` swaps `audio` between bars).

---

### Task 1: AudioWatch follows either flow

**Files:**
- Modify: `crates/muelle-shell/src/status.rs`

**Interfaces:**
- Produces: `AudioWatch::input(window: isize, message: u32) -> Option<AudioWatch>`. `AudioWatch::new` stays as it is (output). The existing `volume()`, `set_percent()`, `toggle_mute()` and `take_default_changed()` work for whichever flow the watch was built for.

- [ ] **Step 1: Write the failing test.** In `status.rs` `mod tests`, add `fn input_watch_reads_the_default_microphone_without_changing_it()`, marked `#[ignore = "Live Core Audio, read-only"]`. Initialise COM (STA), build `AudioWatch::input(0, 0)` and assert it is `Some`. Then, if `audio_devices::devices(Flow::Input)` has a default device, assert `watch.volume().is_some()`.
- [ ] **Step 2: Run it.** Run `cargo test -p muelle-shell input_watch -- --ignored`. It should fail to compile, because `input` is missing.
- [ ] **Step 3: Implement.** Add a `flow: EDataFlow` field to `AudioWatch` and to `DeviceChanged`. `OnDefaultDeviceChanged` checks `flow == self.flow && role == eConsole`. `follow_default` uses `GetDefaultAudioEndpoint(self.flow, eConsole)`. `new` passes `eRender`; `input` passes `eCapture`. `OnDeviceStateChanged` also calls `notify`, so that plugging a device in or out refreshes the lists.
- [ ] **Step 4: Run it.** Run `cargo test -p muelle-shell -- --ignored input_watch` and `cargo test -p muelle-shell`. Both should pass.
- [ ] **Step 5: Commit** with the message `feat(shell): follow the default microphone's volume`.

### Task 2: The bar's sound state and actions

**Files:**
- Modify: `apps/dock/src/menubar.rs`, `apps/dock/src/menubar/events.rs`, `apps/dock/src/menubar/controls.rs`, `apps/dock/src/menubar/lifecycle.rs`
- Create: `apps/dock/src/menubar/sound.rs` (state helpers only in this task)

**Interfaces:**
- Consumes: `AudioWatch::input` from Task 1, and `audio_devices::{devices, set_default, Device, Flow}`.
- Produces:
  - In `sound.rs`: `#[derive(Clone, Debug, Default, PartialEq)] pub(super) struct SoundState { pub outputs: Vec<Device>, pub inputs: Vec<Device>, pub mic: Option<Volume>, pub open_list: Option<Flow> }`.
  - `impl SoundState { fn devices(&self, flow: Flow) -> &[Device]; fn current(&self, flow: Flow) -> Option<&Device> }`.
  - `pub(super) fn sound_card_height(state: &SoundState) -> f32`.
  - `pub(super) const SOUND_CARD_WIDTH: f32 = 320.0;`, `SOUND_SECTION_HEIGHT: f32 = 64.0`, `SOUND_LIST_ROW: f32 = 28.0`, `SOUND_LIST_MAX_ROWS: usize = 6`, `SOUND_CARD_PADDING: f32 = 14.0`.
  - New fields: `Look.sound: SoundState`; `MenuBar.mic: Option<AudioWatch>`, `MenuBar.sound: SoundState`, `MenuBar.mic_controls: Option<VolumeControls>`.
  - `VolumeTrack` gains `input: bool`.
  - New `IslandAction` variants: `MuteMic`, `ToggleDevices(Flow)` and `PickDevice(Flow, usize)`.

- [ ] **Step 1: Write the failing tests** in `sound.rs` `#[cfg(test)]`.
  - `card_height_is_two_sections_plus_the_open_list`: with no list open, the height is `2.0 * SOUND_SECTION_HEIGHT + 2.0 * SOUND_CARD_PADDING`. With `open_list = Some(Flow::Output)` and 3 outputs, it is that plus `3.0 * SOUND_LIST_ROW`. With 9 outputs, it is that plus `6.0 * SOUND_LIST_ROW`.
  - `current_is_the_default_device_or_none`: with two outputs, the second of which has `default: true`, `current(Output)` returns the second. With no inputs, `current(Input)` is `None`.
  - In `island_tests.rs`, `volume_percent_ignores_which_flow_a_track_drives`: two `VolumeTrack`s that differ only in `input` give the same percentage for the same point.
- [ ] **Step 2: Run them.** Run `cargo test -p muelle sound`. It should fail to compile.
- [ ] **Step 3: Implement the state.**
  - `panel_content_height` returns `sound_card_height(&self.sound)` for `Island::Volume`.
  - `MenuBar::create` builds `mic` next to `audio`, with the same window and message. `lifecycle.rs` swaps `mic` wherever it swaps `audio`.
  - `audio_changed` reads `mic.volume()` into `self.sound.mic`. While `self.panel == Some(Island::Volume)`, it also re-reads both device lists. Opening the volume panel reads them as well.
  - Routing: `queue_volume`, `flush_volume` and `release_volume` use `span.input` to pick between `mic` and `audio`, between `sound.mic` and `status.volume` for the "already at that level" check, and between `mic_controls` and `volume_controls` for the preview. `pending_volume` becomes `Option<(bool, u8)>`.
  - `MuteMic` calls `mic.toggle_mute()` and then `audio_changed`.
  - `ToggleDevices(f)` sets `sound.open_list` to `Some(f)`, or to `None` when that list is already open, then redraws.
  - `PickDevice(f, i)` calls `audio_devices::set_default(&devices(f)[i].id)` and then closes the list. On error it logs `cambiar el dispositivo de sonido: {error}` and calls `shell_work::notify_not_started()`.
- [ ] **Step 4: Run the tests.** Run `cargo test -p muelle`. Everything that isn't ignored should pass.
- [ ] **Step 5: Commit** with the message `feat(menubar): sound state, mic volume and device actions`.

### Task 3: Draw the Sound card

**Files:**
- Modify: `apps/dock/src/menubar/sound.rs`, `apps/dock/src/menubar/render.rs` (the `Island::Volume` icon-panel branch only), `apps/dock/src/menubar/controls.rs` (`sound_span_under`), `apps/dock/src/strings.rs` and `apps/dock/src/strings/*.rs`
- Test: `apps/dock/src/menubar/island_tests.rs`

**Interfaces:**
- Consumes: Task 2's state, constants and actions, plus `add_visual`, `add_rounded_box`, `retained_rounded_box`, `gfx.text_brush_fitted` and `glyph::{VOLUME, MUTE, MICROPHONE}` from `panels.rs`.
- Produces: `MenuBar::draw_sound_card(&mut self, gfx: &Gfx, layers: &VisualCollection, geometry: IslandGeometry) -> Result<()>` and `pub(super) fn sound_span_under(center: f32, width: f32, scale: f32) -> Span`. The span is `SOUND_CARD_WIDTH` wide, centred under the speaker and clamped 8 px from the screen edges, like `volume_span_under`.
- New strings: `sound_speakers` ("Speakers"), `sound_microphone` ("Microphone") and `sound_no_microphone` ("No microphone"). The existing `media_no_output` is reused.

Layout for each section, top to bottom:
1. Row 1: the section label at 11 px with 0.6 opacity on the left, the percentage on the right, and a 28 px mute button at the far right.
2. Row 2: the device name at 13 px followed by "▾", fitted to the width. This whole row is a `ToggleDevices` hit.
3. Row 3: a 4 px horizontal slider across the full width, built like `draw_card_volume`. Its hit is `Volume(VolumeTrack { input, .. })`.

When a section's list is open, its rows come right after that section: a ✓ on the default device, each row a `PickDevice` hit. A section with no device shows its empty-state text on row 2 and gets no slider or mute hits.

- [ ] **Step 1: Write the failing native test** `native_sound_card_has_both_sections_and_opens_device_lists`, `#[ignore = "Hidden compositor fixture; synthetic devices, no audio writes"]`, modelled on `native_volume_slider_hangs_under_the_speaker_while_there_is_an_output`. Use synthetic `SoundState` with 2 outputs, 1 input and `mic` at 70%.
  - With `panel = Some(Island::Volume)`, assert `panel_span.width() == SOUND_CARD_WIDTH * scale` (rounded), centred under the speaker.
  - Assert there are hits for `Volume` with `input == false` and with `input == true`, for `Mute`, `MuteMic`, `ToggleDevices(Output)` and `ToggleDevices(Input)`, and that `volume_controls` and `mic_controls` are both `Some`.
  - Set `open_list = Some(Flow::Output)` and apply: there are exactly 2 `PickDevice(Flow::Output, _)` hits.
  - Set `inputs = vec![]` and `mic = None`: there is no `MuteMic` hit and no `Volume` hit with `input`.
  - Keep the existing capsule test passing: update its width assertion to the card's, and leave its click and close behaviour unchanged.
- [ ] **Step 2: Run it.** Run `cargo test -p muelle native_sound_card -- --ignored`. It should fail.
- [ ] **Step 3: Implement.** In `render.rs`, the `icon_zone` branch uses `sound_span_under` and `draw_sound_card` in place of `volume_span_under` and `draw_volume_capsule`. The popup corner radius is `px(PANEL_RADIUS)` rather than half the width. Add the strings to all ten language files, in English for the languages you can't translate confidently: es, fr and pt get real translations.
- [ ] **Step 4: Run the tests.** Run `cargo test -p muelle -- --ignored native_` and then `cargo test -p muelle`. Both should pass.
- [ ] **Step 5: Commit** with the message `feat(menubar): Sound card with speakers and microphone`.

### Task 4: Verify the whole thing

- [ ] **Step 1:** Run `cargo fmt --all -- --check` and `cargo clippy --workspace --all-targets -- -D warnings`. Both should be clean.
- [ ] **Step 2:** Run `cargo build --release -p muelle`. Run the built dock and check by hand: click the speaker and the card opens. Drag each slider; mute each section; switch the output device from the list and confirm playback moves; scroll over the speaker icon. Take a screenshot.
- [ ] **Step 3:** Commit any fixes, then pull upstream and push to `fork` as `CLAUDE.md` describes.
