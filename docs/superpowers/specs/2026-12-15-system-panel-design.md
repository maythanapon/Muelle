# System panel (menu bar), design

## Intent

This is the second of the `my-gadget` widgets to move into Muelle's menu bar, after the Sound card. It merges
the Sidebar's System Monitor and Network Monitor gadgets into one card, in the same look as the Sound card.

## Goals

- Clicking the system monitor readout in the bar (CPU, memory and network speed) opens a **System card**
  under it. Today that click opens Task Manager; Task Manager moves to a link at the bottom of the card.
- The card has these sections, each with a thin bar where a share makes sense:
  - **CPU:** processor name, usage %, temperature °C (the hottest core) and clock GHz.
  - **GPU (NVIDIA):** name, usage %, temperature °C, clock MHz, VRAM used / total.
  - **Memory:** used / total GB and %.
  - **Drives:** each fixed drive's letter, used / total and %.
  - **Network:** the active adapter (Ethernet first, then Wi-Fi) with its name, down / up rates, a
    60-second graph of both, IPv4 address, gateway and link speed.
- While the card is open it samples once a second. When it closes, it stops. The bar keeps its own 2-second
  sampling.
- A missing source shows "—" for its figures and never an error dialog. This covers Core Temp not running,
  no NVIDIA GPU or driver, and no connected adapter. A section whose whole source is missing (no NVIDIA GPU)
  is left out.

## Non-goals

- AMD or Intel GPUs, fan speeds, per-core figures and per-process lists.
- History beyond the network graph's 60 seconds.

## Anti-goals

- Nothing runs while the card is closed. No helper process, no .NET runtime, no admin rights, no driver.
- Opening the card never stalls the bar: each sensor read is a few cheap calls.

## Approaches considered

1. **Chosen:** native Rust readers in `muelle-shell`.
   - CPU temperature and clock come from Core Temp's shared memory (`CoreTempMappingObjectEx`, then
     `CoreTempMappingObject`), read the same way as `my-gadget/helper/CoreTempSensors.cs`.
   - GPU figures come from NVIDIA's `nvml.dll`, loaded at runtime.
   - Drives and adapters use plain Win32 calls.
2. Reuse the gadget's C# helper as a sidecar process. This needs the .NET 9 runtime and an extra process.
3. LibreHardwareMonitor. This needs admin rights and a kernel driver.

## Work split

Codex writes the sensor readers in `crates/muelle-shell/src/hardware.rs`, to the interface fixed in the
plan, and I review it. Claude builds the card in `apps/dock/src/menubar/system.rs`.

## Left to the builder

- The exact layout, which follows the Sound card's padding, type and bar style.
- The graph's colours: down in the accent, up in a lighter tint.
