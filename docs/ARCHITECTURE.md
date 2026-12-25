# Architecture (Milestone 2 hardware MVP preview)

## Current shape

The repository is a Cargo workspace with one application member (`apps/titan-desktop`). The desktop app remains a modular monolith: one Rust process, one Slint window, no helper service, embedded browser, database, or privileged control path.

```text
Slint UI (main.slint)
  ├── navigation callback → typed AppEvent / AppState
  └── 1 s UI timer → latest-only snapshot mailbox → read-only view update

Rust bootstrap
  ├── config.rs → per-user TOML settings
  ├── scheduler.rs → one named sampling worker, bounded control channel
  ├── provider.rs → platform provider selection
  └── tracing → structured JSON to stderr

WindowsProvider (Windows 11 x64 only)
  ├── GetSystemTimes + CPUID → system CPU identity / utilization
  ├── GlobalMemoryStatusEx + GetPerformanceInfo + GetProcessMemoryInfo → RAM / commit / process working set
  ├── optional runtime-loaded NVIDIA NVML → GPU utilization, memory, core temperature
  └── local WMI queries → baseboard, BIOS, and physical disk inventory
```

The Linux/aarch64 build uses an explicit unsupported-platform provider; it does not inspect the host or return host measurements as target-PC telemetry. All hardware APIs are kept outside the UI.

## Telemetry contract

A `TelemetrySnapshot` contains device inventory, sampled readings, capture time, and a short summary. Readings carry device/sensor IDs, display name, optional numeric value, unit, source, timestamp, and a `Valid`, `Stale`, `Unsupported`, `Unavailable`, or `Error` state. A missing numeric value is `None`; a measured zero remains `Some(0.0)`. Non-finite provider values become errors.

CPU utilization uses deltas of Windows kernel, user, and idle time counters. Windows kernel time includes idle time, so busy time is `(delta(kernel + user) - delta(idle)) / delta(kernel + user)`. The first sample only establishes a baseline. Physical memory, available memory, system commit, commit limit, and TITAN's own working set are separate readings; `ullTotalPageFile` is not used as system commit.

NVML is optional and dynamically loaded. If the DLL or NVIDIA runtime is unavailable, the GPU reports unavailable; failed NVML queries report errors; GPU-memory temperature remains unsupported unless a verified source is added. WMI is queried for identity/capacity only and does not request serial numbers. Board and BIOS query results are represented independently so a BIOS query failure does not hide a successfully discovered board.

## Sampling and lifecycle

One named `titan-telemetry` worker owns the provider and samples once for all consumers. The control mailbox is a bounded `sync_channel(4)`; the UI data mailbox is `Arc<Mutex<Option<TelemetrySnapshot>>>`, which retains only the latest snapshot and bounds memory independently of UI speed. Current startup mode is Normal (3 s); Idle (10 s) and Gaming (1 s) intervals and a mode-change command exist, but automatic transitions are not wired because active-game/visibility detection is not implemented yet. The UI polls the mailbox once per second. If no snapshot arrives for three Normal intervals, live readings are marked stale; before the first snapshot, the UI reports unavailable. Closing the window stops the timer and joins the worker.

There is no history database, disk logging, game detection, frame-time sampling, overclocking, fan control, or other system-changing operation in this milestone preview. The setup/startup config keys remain settings only.

## Verification status

`cargo test --workspace`, strict host Clippy, and `cargo check -p titan-desktop --target x86_64-pc-windows-msvc` pass in the current sandbox. The latter checks the Windows target's Rust/API bindings but is not a Windows link, launch, sensor test, or performance measurement. This environment is Linux aarch64 and the specified Windows 11 target PC is not connected. Runtime behavior, source accuracy, target comparison against independent tools, and resource acceptance remain open. See `HARDWARE_SUPPORT.md` and `RESOURCE_BUDGET.md`.
