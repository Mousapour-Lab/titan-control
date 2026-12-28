# TITAN Control

TITAN Control is a lightweight native Windows hardware-monitoring and gaming-control application under staged development. The repository contains the Milestone 1 shell and an integrated Milestone 2 **read-only preview**, plus the game-library branch (tickets 03–05, 15, 18): game scanning/launching, play-time sessions, setting suggestions, the in-game network monitor and gaming-mode nuisance handling are implemented in source and covered by unit tests. Recording, overlay/FPS and fan/RGB controls are not implemented.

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
- a provider temperature of 0 °C is treated as an invalid sentinel (never displayed as a live temperature), and release builds log to `%APPDATA%\TITAN Control\logs\titan.log` with startup rotation and no console window;
- test-only provider injection for scheduler lifecycle tests;
- a local game library (ticket 03): Steam `libraryfolders.vdf`/`appmanifest_*.acf` parsing, Windows Uninstall registry entries, Start-menu entries and user-chosen/common folders, deduplicated by Steam appid or normalized executable path, cached in memory and in `game-library.json`; Steam games launch via `steam://rungameid/<appid>`, standalone games directly with their install folder as working directory;
- play-time tracking (ticket 04): running-game detection from the process list, persisted sessions in `sessions.json` (open sessions are closed on the next start after a crash), per-game totals/last session on the Gaming page, and Gaming sampling mode (1 s) while a game runs;
- setting suggestions (ticket 05): official Steam requirements are fetched in the background (short timeout, 30-day cache in `game-requirements.json`, offline-safe), parsed for minimum/recommended CPU/RAM/GPU/VRAM/storage and compared with detected hardware as a labelled suggestion (پیشنهاد) — never a certainty; standalone games accept a user-entered manual spec;
- the in-game network monitor (ticket 15): apps with active TCP/UDP connections and approximate IO-counter traffic rates, active only while a game runs, with a persisted per-app ignore list; the running game itself is always excluded;
- gaming mode (ticket 18): a default nuisance list (browsers, OneDrive, Teams, sync tools) with per-app toggles; candidates must cross the CPU (5% of one core) or thread (50) thresholds and are listed with reasons before any close, unless the user opted into auto-close; Windows system processes, security/antivirus software, TITAN itself, the game and protected comms apps are never closed, and closed apps are listed after the session without being reopened.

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

On first launch the app creates `settings.toml` under `%APPDATA%/TITAN Control/` on Windows, or `$XDG_CONFIG_HOME/TITAN Control/` / `$HOME/.config/TITAN Control/` on Linux. The initial keys are `language`, `start_minimized`, `launch_at_startup` and `theme`; the first two are settings only and do not change OS behavior. Game-library keys (`game_folders`), the network ignore list (`network_ignored_apps`) and gaming-mode keys (`nuisance_disabled_apps`, `nuisance_auto_close`, `protected_comms_apps`) are appended as the corresponding features are used. Scans and sessions also persist next to `settings.toml` (`game-library.json`, `sessions.json`, `game-requirements.json`). This first-launch write must be included in disk-activity measurements.

Tracing events are JSON on `stderr` and teed to `logs/titan.log` next to `settings.toml` (Windows: `%APPDATA%\TITAN Control\logs\titan.log`), rotated at startup above 2 MB with one generation kept; panics are appended to the same file. There is still no persistent telemetry history. Configuration error paths and future provider diagnostics need sanitization before sensitive local details are logged.

## Scope boundaries

- Default posture is read-only; no administrator requirement or system modification is introduced by the telemetry adapters.
- No production mock readings, persistent telemetry history, FPS/frame-time path, recording path, or background service. (Game detection, play-time sessions, the network monitor and gaming-mode closing exist as described above; their OS-level effects still need target-PC validation.)
- Sampling starts in Normal mode (3 seconds). Idle (10 seconds) and Gaming (1 second) intervals exist, but automatic transitions await game/visibility detection.
- No capability is claimed as verified until tested on the exact Windows 11 target and compared with an independent tool.
- Fan control, GPU tuning, overclocking, voltage modification, game injection, and recording remain prohibited in this stage.

See `docs/ARCHITECTURE.md`, `docs/HARDWARE_SUPPORT.md`, `docs/RESOURCE_BUDGET.md`, `docs/VERIFICATION.md`, and `docs/ADR/` for current decisions and open validation work.
