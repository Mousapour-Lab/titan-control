# Resource budget and measurement record

The project specification's initial targets are idle/tray RAM ≤ 50 MB, average idle CPU < 0.5%, and near-zero disk writes after startup settles. These are goals, not measured results. No runtime measurement has been performed for this milestone preview.

## Current implementation observations (not measurements)

- One telemetry worker is created; it owns the provider and is joined on normal application shutdown.
- The current sampling mode is Normal: one provider collection every 3 seconds. Idle (10 seconds) and Gaming (1 second) intervals are defined, but automatic mode transitions are not connected yet.
- The UI timer polls the latest-only mailbox every 1 second. It does not trigger a second hardware collection.
- The bounded control channel has capacity 4; telemetry storage is one optional snapshot, so queued readings do not grow without bound.
- Current snapshot providers write no database/history and no persistent telemetry log. WMI/NVML/Windows API cost has not been measured.
- Windows `GetProcessMemoryInfo` support is implemented in source but has not been measured on Windows.

## Current baseline

- Build mode: Windows target Rust `cargo check` completed; no Windows link, Release executable, or runtime launch was produced in this Linux aarch64 sandbox.
- Target: Windows 11 x64, MSVC; target PC is not connected.
- CPU, private bytes, working set, thread count, wakeups, disk I/O and GPU usage: not measured.
- Measurement tool/version, sampling duration, visible/idle scenario and raw observations: not measured.

## Required repeatable method

After a Release build on the target Windows PC, record app version, Windows build, CPU/GPU/RAM, build profile, whether the window is visible or minimized, observation duration, and measurement tool/version. Measure private bytes and working set separately, average CPU over a fixed interval, process thread count, wakeups, disk I/O after startup settles, and GPU use. Preserve raw observations. Repeat idle/tray and visible-dashboard scenarios and test a representative GPU workload. Do not claim compliance from a Debug build, cross-compilation, or this Linux ARM sandbox.
