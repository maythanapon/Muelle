# System Panel Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans. Steps use checkbox (`- [ ]`) syntax.

**Goal:** Clicking the menu bar's system monitor readout opens a System card with CPU, GPU, Memory, Drives and
Network sections. It samples once a second while open.

**Architecture:** Sensor readers live in `muelle_shell::hardware`, written by Codex. The card lives in
`apps/dock/src/menubar/system.rs`, written by Claude. It is a new `Island::System` that hangs from the
monitor readout, the way `Island::Volume` hangs from the speaker icon.

**Tech Stack:** Rust, windows-rs. NVML is loaded at runtime with `LoadLibraryW` and `GetProcAddress`.

**Spec:** `docs/superpowers/specs/2026-12-15-system-panel-design.md`

## Global Constraints

- Nothing samples while the card is closed. While it is open, `SYSTEM_TIMER` fires every 1000 ms.
- A missing source shows "—". The GPU section is left out when `Nvidia::load()` is `None` or `read()` is `None`.
- The bar's own monitor sampling (`MONITOR_EVERY_MS = 2_000`) is unchanged.
- Every user-visible string goes in all ten `strings/*.rs` files.

## Review Focus

- Core Temp not running, or its shared memory off: CPU temperature and clock show "—", with no error and no delay.
- No NVIDIA driver (`nvml.dll` missing): no GPU section, and nothing is logged on every tick.
- An adapter disconnects while the card is open: the Network section shows "—" rates and keeps the graph.
- A counter goes backwards (adapter reset): no huge spike in the graph.
- The card closes: the timer stops, and NVML is shut down.

---

### Task 1 (Codex): sensor readers in `crates/muelle-shell/src/hardware.rs`

**Interfaces (produces):**
- `pub fn cpu() -> Cpu`
- `pub fn decode_core_temp(bytes: &[u8]) -> (Option<f32>, Option<f32>)`. Returns `(hottest °C, clock MHz)`,
  ported from `my-gadget/helper/CoreTempSensors.cs::Decode`.
- `pub struct Nvidia`, with `Nvidia::load() -> Option<Nvidia>` and `Nvidia::read(&self) -> Option<Gpu>`.
  `Drop` calls `nvmlShutdown`.
- `pub fn memory() -> Option<Memory>`
- `pub fn drives() -> Vec<Drive>`: fixed drives only, sorted by letter.
- `pub fn active_adapter() -> Option<Adapter>`
- `pub fn pick_adapter(adapters: Vec<Adapter>) -> Option<Adapter>`: Ethernet first, then Wi-Fi, then none.
  Only adapters that are up and have an IPv4 address are candidates.

**Tests:**
- `decode_core_temp`: Fahrenheit, distance-to-TjMax and Celsius buffers; invalid core counts; out-of-range values.
- `pick_adapter`: preference order.
- An ignored live test that calls every reader on this PC and prints the results.

**Done when:** `cargo test -p muelle-shell` and `cargo clippy -p muelle-shell --all-targets -- -D warnings` pass.

### Task 2 (Claude): System card

**Files:** create `apps/dock/src/menubar/system.rs`. Modify `menubar.rs`, `events.rs`, `render.rs`,
`lifecycle.rs` and the strings.

- `Island::System`, which hangs from the `Action::SystemMonitor` zone. `hangs_from_icon` covers it.
- `SystemState { cpu, gpu, memory, drives, adapter, rates: Option<(u64, u64)>, history: VecDeque<(u64, u64)> /* 60 */ }`,
  plus a sampler that holds the last adapter counters and the `Nvidia` handle.
- `system_card_height(&SystemState) -> f32`. Sections: CPU 64, GPU 64 (when present), Memory 44, 26 per drive
  plus a 20 heading, Network 120 with a 48 px graph, and a 28 Task Manager row.
- Tests: the height for each set of sections; the history cap at 60 entries; counter resets giving no rate;
  and a native test that the card opens from the monitor zone, has a Task Manager hit, and leaves out GPU
  without one.

### Task 3: verify, review, install

- Run fmt, clippy, the full suite and the native tests. Then a fresh review, the fixes, and a reinstall with
  `scripts/build-installer.ps1`.
