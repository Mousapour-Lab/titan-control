# ADR 0001: Foundation stack and Slint licensing

- Status: accepted for the foundation; distribution license requires owner confirmation before release.
- Date: 2026-12-25

## Context

The project specification selects stable Rust, Slint, a modular monolith and a native Windows x64 target. The first task asks for a minimal shell, structured logging, graceful shutdown, a minimal test, and documentation before starting hardware telemetry.

## Decision

Use a single Cargo workspace member (`titan-desktop`) with Slint 1.19.1, `tracing`/`tracing-subscriber` for structured diagnostics, and `serde`/`toml` for a small user configuration. Keep Rust state and UI navigation in the app crate until additional working modules justify crate boundaries. The UI uses the Windows-targeted native Slint integration; no webview, service, daemon, or sensor provider is introduced.

The current official Slint license page states that the framework is triple licensed: royalty-free, GPLv3, or commercial. For a proprietary general-purpose desktop app, its royalty-free license is available without cost if Slint use is disclosed; otherwise a commercial license is required. Before distribution, the owner must confirm whether TITAN is open source or proprietary and ensure the correct terms and disclosure. The app's project license is deliberately marked `UNLICENSED` until that decision is made. This is an engineering note, not legal advice.

## Consequences

- The small dependency graph is appropriate for the current scope and Rust 1.95+ baseline.
- `Cargo.lock` will record exact resolved versions after dependency resolution.
- A visible “Powered by Slint” notice/About entry must be added if the royalty-free route is selected and requires disclosure; this has not yet been added to this foundation shell.
- Windows MSVC build and user-machine validation are still required.

## Sources checked

- Slint Get Started: https://docs.slint.dev/latest/docs/slint/guide/getting-started/
- Slint Windows build guide: https://github.com/slint-ui/slint/blob/master/docs/building.md
- Slint license: https://github.com/slint-ui/slint/blob/master/LICENSE.md
- `tracing-subscriber` crate metadata: https://crates.io/crates/tracing-subscriber
