# TITAN Control

TITAN Control is a lightweight native Windows hardware-monitoring and gaming-control application under staged development. The repository contains the Milestone 1 shell and an integrated Milestone 2 **read-only preview**. Game detection, history, recording, and system controls are not implemented.

## Current status

The source baseline now includes `8c0f5c6` (read-only telemetry) and `e92aa2a` (the Persian Milestone 2 report), with follow-up lifecycle and documentation edits in the working tree.

Implemented in source:

- typed telemetry snapshots with explicit `Valid`, `Unsupported`, `Unavailable`, `Error`, and `Stale` status variants;
- one sampling worker, a bounded control channel, and latest-only shared snapshot storage;
- provider panic recovery that retains the last snapshot and retries the next interval;
- read-only Windows CPU, memory, commit, process-working-set, optional NVIDIA NVML, and WMI inventory adapters;
- CPU/GPU/RAM dashboard cards with freshness labels;
- a Hardware Center page connected to real device inventory and sensor readings, including unavailable, error, unsupported, and stale states;
- a central design-token system (`ThemeTokens` in `ui/main.slint`, see `docs/DESIGN_SYSTEM.md`) with three instantly switchable, persisted themes (Vice City default, Cyberpunk, Tactical) and redesigned Overview/Hardware pages plus honestly-labelled planned pages for the remaining nine sections;
- a read-only DNS benchmark (ticket 14) that runs at launch and on demand: six IPv4 queries are sent to the current system DNS (read from the Windows adapter configuration) and to five default public resolvers, then mean latency, jitter (standard deviation) and packet loss are scored against documented thresholds (`mean ≤ 120 ms`, `jitter σ ≤ 30 ms`, `loss ≤ 5 %`, `score = mean + 2 × jitter + 5 × loss`); failing resolvers are rejected, the rest are ranked, the report is stored as `dns-benchmark.toml` next to `settings.toml`, and the full run happens on a low-priority background thread that the user can re-trigger from the Network page. DNS settings are never modified;
- a provider temperature of 0 °C is treated as an invalid sentinel (never displayed as a live temperature), and release builds log to `%APPDATA%\TITAN Control\logs\titan.log` with startup rotation and no console window;
- test-only provider injection for scheduler lifecycle tests.

Milestone 2 is **not accepted or hardware-verified**. A Windows Release build, Windows runtime launch, comparison with independent tools, and resource measurements are still required. Unsupported CPU, DIMM, motherboard, and storage sensors must not be inferred from component names.

## Verification environment

This workspace is Linux x86_64 and has Git and Python, but no `cargo`, `rustc`, or `rustup`. No Cargo build or test command has succeeded here. The Persian report records passes from a separate Linux aarch64 environment; those claims have not been reproduced in this workspace. See `docs/VERIFICATION.md` for the exact distinction between static inspection, executed commands, and target-PC validation.

## Prerequisites

- Rust stable 1.95 or newer for the declared Slint 1.19.1 baseline; record the exact tested toolchain on the target machine.
- Windows 11 x64 and Visual Studio 2022 Build Tools with **Desktop development with C++** and a recent Windows SDK.
- The intended Rust target is `x86_64-pc-windows-msvc`.

## Commands

Run these from the repository root on the actual Windows development machine:

```sh
cargo fmt --check
cargo check --workspace --locked
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo build --release --workspace --locked --target x86_64-pc-windows-msvc
```

`cargo run -p titan-desktop` starts the app on a configured development host. On non-Windows hosts the explicit fallback provider reports unavailable data and does not present host measurements as target-PC telemetry. Set `RUST_LOG` to adjust the default `info` filter, for example `RUST_LOG=titan_desktop=debug`.

Exact installation, transcript, and exit-code instructions are in `docs/VERIFICATION.md`.

## Configuration and logging

On first launch the app creates `settings.toml` under `%APPDATA%/TITAN Control/` on Windows, or `$XDG_CONFIG_HOME/TITAN Control/` / `$HOME/.config/TITAN Control/` on Linux. The initial keys are `language`, `start_minimized`, and `launch_at_startup`; the latter two are settings only and do not change OS behavior. This first-launch write must be included in disk-activity measurements.

Tracing events are JSON on `stderr` and teed to `logs/titan.log` next to `settings.toml` (Windows: `%APPDATA%\TITAN Control\logs\titan.log`), rotated at startup above 2 MB with one generation kept; panics are appended to the same file. There is still no persistent telemetry history. Configuration error paths and future provider diagnostics need sanitization before sensitive local details are logged.

## Scope boundaries

- Default posture is read-only; no administrator requirement or system modification is introduced by the telemetry adapters.
- No production mock readings, persistent telemetry history, game detection, FPS/frame-time path, recording path, or background service. The DNS benchmark is user-triggered and never changes resolver settings (automatic switching remains ticket 17).
- Sampling starts in Normal mode (3 seconds). Idle (10 seconds) and Gaming (1 second) intervals exist, but automatic transitions await game/visibility detection.
- No capability is claimed as verified until tested on the exact Windows 11 target and compared with an independent tool.
- Fan control, GPU tuning, overclocking, voltage modification, game injection, and recording remain prohibited in this stage.

See `docs/ARCHITECTURE.md`, `docs/HARDWARE_SUPPORT.md`, `docs/RESOURCE_BUDGET.md`, `docs/VERIFICATION.md`, and `docs/ADR/` for current decisions and open validation work.
