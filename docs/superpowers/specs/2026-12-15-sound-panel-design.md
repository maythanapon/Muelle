# Sound panel (menu bar), design

## Intent

This is the first step in moving the `my-gadget` Sidebar widgets (`Repositories\my-gadget`) into Muelle's
menu bar, so GadgetPack is no longer needed. The Sound and Mic gadget comes first. It should look and
feel like Muelle's own panels, such as the AI usage and music cards.

## Goals

- Clicking the speaker in the menu bar opens a **Sound card** in place of the vertical volume capsule.
- The card has two sections, **Speakers** and **Microphone**. Each shows:
  - the current default device's name, with a ▾ that opens a device list inside the card;
  - the volume percentage and a mute button;
  - a horizontal slider. Dragging it changes the volume live, the same way the existing slider does.
- Picking a device from a list makes it the Windows default for all three roles (console, multimedia,
  communications), as the gadget did.
- Only active endpoints are listed. A section with no device says so, and its controls are disabled.
- Changes made outside Muelle, such as hardware keys, the Windows Sound settings or unplugging a
  device, update the card immediately through Core Audio callbacks. Nothing polls.
- Scrolling the wheel over the speaker icon still changes the volume without opening the card.

## Non-goals

- Per-app volume (a mixer).
- Spatial sound, formats or enhancements.
- Changing the speaker icon itself, or the microphone privacy icon that appears while an app records.

## Anti-goals

- No regressions to the music card's own volume slider, or to scrolling over the speaker.
- Nothing polls, and opening the card does not stall the UI thread.

## Approaches considered

1. **Chosen:** replace the vertical capsule with a Sound card that has device lists inside it. This
   matches Muelle's card look and puts everything in one place.
2. Keep the capsule, add a second one for the microphone, and switch devices from a right-click
   menu. Less work, but the device menu is a plain Windows menu and the panel doesn't look like a card.
3. Add a permanent microphone icon to the bar. This would be confused with the privacy icon that
   already appears while an app records.

## Constraints

- Switching the default device uses the undocumented `IPolicyConfig` COM interface
  (CLSID `870AF99C-171D-4F9E-AF0D-E63DF40C2BC9`, IID `F8679F50-850A-41CF-9C72-430F290290C8`). If it
  fails, the card shows the error, and nothing crashes.
- This replaces part of the upstream speaker panel. Keep the change contained to the audio module, one
  panel-drawing function and its island plumbing, so that merges from upstream stay manageable.

## Left to the builder

- The exact spacing, type and colors. Copy them from the usage card.
- Whether the device list collapses after a pick (default: yes).
