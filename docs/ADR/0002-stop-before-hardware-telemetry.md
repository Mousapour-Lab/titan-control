# ADR 0002: Stop at the shell before hardware telemetry

- Superseded in direction by ADR 0005 (control and analysis). The historical decision below remains valid for the earlier milestone only.
- Status: accepted for the first checkpoint. A later read-only Milestone 2 preview was integrated with explicit owner approval on 2026-12-25; this is not full hardware acceptance.
- Date: 2026-12-25

## Context

The project specification originally limited the first task to Milestone 0 and the smallest Milestone 1 foundation, with a report before hardware telemetry. The foundation was created in a Linux ARM sandbox without the target Windows/MSVC tools or access to the specified PC.

The current verification environment is Linux x86_64 and has no `cargo`, `rustc`, or `rustup`. This is an environment limitation, not a project test failure. It does not provide a Windows 11 machine or target PC for hardware validation.

## Decision

The first checkpoint implemented workspace/bootstrap, typed navigation events/state, structured logging, per-user configuration, a minimal Slint shell, and unit tests only. That checkpoint prohibited Windows sensor APIs, vendor libraries, production mock readings, periodic sampling, SQLite, and system controls.

The owner subsequently approved integrating the already-written read-only Milestone 2 preview and correcting its current lifecycle/documentation issues. This approval does not authorize fan control, GPU tuning, overclocking, voltage modification, game injection, recording, new product features, major architecture changes, or a distribution-license decision.

## Consequences

The current source contains a read-only provider preview and scheduler, so statements that no provider exists are historical and have been corrected in the other documents. The UI still does not invent measurements, and unsupported capabilities remain explicit.

The immediate next step is to run the documented commands and read-only discovery procedure on the actual Windows 11 machine, record real outputs, and compare readings with independent tools. Resource targets remain unmeasured. Any expansion beyond this preview requires a separate review.
