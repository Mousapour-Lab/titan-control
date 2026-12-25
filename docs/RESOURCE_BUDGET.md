# Resource budget and measurement record

The specification's initial engineering targets are idle/tray RAM ≤ 50 MB, average idle CPU < 0.5%, and near-zero disk writes after settling. These are targets, not claims. No measurement has been run for this checkpoint.

## Current baseline

- Build mode: not measured (Linux host build only if available; intended Windows Release build is outstanding).
- Target: Windows 11 x64, MSVC.
- CPU, memory, thread count, wakeups, I/O and GPU usage: not measured.
- Method/tool/version, sampling duration and conditions: not measured.

## Required repeatable method

After a Release build on the target Windows PC, record app version, Windows build, CPU/GPU/RAM, build profile, whether the window is visible, observation duration, and measurement tool. Measure private bytes and working set separately (do not compare them as if interchangeable), average CPU over a fixed interval, process thread count, wakeups, disk I/O after startup settles, and GPU use. Record raw observations and tool versions. Repeat idle/tray and visible dashboard scenarios; do not claim target compliance from a debug build or from this Linux ARM sandbox.

The current UI has no timer, hardware polling, or database writes. That is a design observation, not a measured resource guarantee.
