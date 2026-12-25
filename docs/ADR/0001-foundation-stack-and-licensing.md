# ADR 0001: Foundation stack and Slint licensing

- Status: accepted for the foundation; the owner approved integration of the read-only Milestone 2 preview. Distribution licensing still requires owner confirmation before release.
- Date: 2026-12-25
- Verification update: 2026-12-25; static review only, with no Cargo build/test or Windows runtime result in this workspace.

## Context

The project specification selects stable Rust, Slint, a modular monolith, and a native Windows x64 target. The first checkpoint asked for a minimal shell, structured logging, graceful shutdown, a minimal test, and documentation before hardware telemetry. The later owner-approved preview adds read-only platform adapters without changing that architectural boundary.

The workspace has one application member, `apps/titan-desktop`, with `slint` and `slint-build` declared as 1.19.1. Static inspection of the integrated lockfile found both packages at 1.19.1 and 574 package entries. The Slint manifest requirements use Cargo caret syntax rather than exact `=1.19.1` pins, and `rust-toolchain.toml` selects the moving stable channel. A recorded Windows toolchain/lockfile verification is still required before reproducibility can be claimed.

## Decision

Use a single Cargo workspace member (`titan-desktop`) with Slint 1.19.1, `tracing`/`tracing-subscriber` for structured diagnostics, and `serde`/`toml` for a small user configuration. Keep Rust state, telemetry contracts, and platform adapters in the app crate until a concrete boundary justifies another crate. The UI uses native Slint integration; no webview, service, daemon, or privileged helper is introduced.

The Milestone 2 preview adds target-gated `nvml-wrapper =0.13.0`, `wmi =0.18.4`, and `windows-sys =0.101.0` dependencies for read-only Windows/NVIDIA access. These dependencies have a concrete provider reason; they are not a feature-count expansion. Their compilation, licensing, redistribution, and target behavior still require review.

The versioned Slint 1.19.1 license offers the framework under a royalty-free license, GNU GPLv3, or a commercial license. For a proprietary general-purpose desktop application, the royalty-free route can be used at no cost with the required Slint disclosure; without that disclosure, a commercial license is required. GPLv3 is an option for an appropriately open-source distribution. Embedded use has different commercial-license requirements. The owner must choose and document the distribution model before release; this is an engineering note, not legal advice.

The project remains `UNLICENSED`, and no Slint About/badge disclosure has been added. If the royalty-free route is selected, add the required visible disclosure and review all direct and transitive dependency notices before distribution.

## Dependency and verification notes

Static inspection found current uses for the direct dependencies: `anyhow` for contextual errors, `serde`/`toml` for configuration, `slint`/`slint-build` for the UI, `tracing`/`tracing-subscriber` for logging, and the target-specific provider crates for their adapters. No direct crate was removed merely to make the tree smaller.

Slint 1.19.1's default features include a default backend, renderers, accessibility, compatibility features, and system-tray support. This is broader than the current shell requires. A future feature reduction needs a successful Windows build and an accessibility/tray decision; do not remove features blindly. Target-specific packages in the lockfile do not prove that they are compiled into the Windows executable.

Use `--locked` for verification and CI until dependency policy is decided. Consider an exact, tested Rust toolchain pin after the first successful Windows build; the current `stable` channel is not an exact reproducibility guarantee.

## Consequences

- The direct dependency graph has a clear use, but Slint and provider transitive graphs are substantial.
- `Cargo.lock` was parsed statically; it was not regenerated or validated by Cargo in this environment.
- A visible Slint disclosure and the project's distribution license remain owner decisions. No release or commercial-distribution claim is made.
- Windows MSVC compilation, tests, runtime behavior, and user-machine validation remain required.

## Sources checked

- Slint 1.19.1 build guide: https://github.com/slint-ui/slint/blob/v1.19.1/docs/building.md
- Slint 1.19.1 license: https://github.com/slint-ui/slint/blob/v1.19.1/LICENSE.md
- Slint 1.19.1 crate features: https://github.com/slint-ui/slint/blob/v1.19.1/api/rs/slint/Cargo.toml
- Microsoft Windows Rust setup: https://learn.microsoft.com/en-us/windows/dev-environment/rust/setup
