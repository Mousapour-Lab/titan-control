# TITAN Control

TITAN Control is a lightweight native Windows hardware-monitoring and gaming-control application under staged development. The repository contains the Milestone 1 shell, an integrated Milestone 2 **read-only preview**, and the game-library branch (tickets 03/04/05/15/18): local game scan + launch, play-session tracking, Steam-requirement suggestions, an in-game traffic monitor, and gaming-mode nuisance handling. Recording and system controls are not implemented.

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
- a local game library scanned from Steam (`libraryfolders.vdf`/`appmanifest_*.acf`), the Windows Uninstall registry keys, Start-menu shortcuts, and user-selected folders (`custom_game_folders` in `settings.toml`), de-duplicated by appid/exe path, cached in memory, and launchable from the Gaming page (Steam games via `steam://rungameid/<appid>`);
- play-session tracking: running games are matched to the library by process, sessions persist to `sessions.json` in the app-data directory, crash-interrupted sessions close at their last heartbeat on the next start, totals/last sessions show on the Gaming page, and the sampler switches to Gaming mode while a game runs;
- suggested settings per game from official Steam `pc_requirements` (fetched once in the background with short timeouts, cached in `steam-requirements.json`) or a user-entered manual spec (`manual-specs.json`), always labelled as a suggestion with likely-smooth / likely-not-smooth / unknown levels — RAM/VRAM are compared, CPU/GPU model names are never ranked;
- an in-game traffic monitor listing apps by active connections (established TCP + bound UDP, the observable proxy for traffic) with a persisted ignore list — the running game itself is always excluded, and monitoring only runs while a game plays;
- gaming mode's nuisance list (browsers, OneDrive, Teams, sync tools) with per-rule toggles, CPU/thread thresholds, protected system/security/self/selected processes that are never closed, manual-by-default closing (automatic only when opted in), and a post-session closed list — closed apps are never reopened automatically.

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
- No production mock readings, persistent telemetry history, FPS/frame-time path, recording path, or background service.
- Sampling starts in Normal mode (3 seconds) and automatically switches to Gaming mode (1 second) while a tracked game runs, back to Normal afterwards. The Idle interval (10 seconds) exists but no automatic Idle transition is wired yet.
- No capability is claimed as verified until tested on the exact Windows 11 target and compared with an independent tool.
- Fan control, GPU tuning, overclocking, voltage modification, game injection, and recording remain prohibited in this stage.

See `docs/ARCHITECTURE.md`, `docs/HARDWARE_SUPPORT.md`, `docs/RESOURCE_BUDGET.md`, `docs/VERIFICATION.md`, and `docs/ADR/` for current decisions and open validation work.
