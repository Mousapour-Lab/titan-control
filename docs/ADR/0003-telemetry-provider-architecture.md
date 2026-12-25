# ADR 0003: Telemetry provider and snapshot architecture

- Status: **partially implemented; full architecture reconciliation and owner approval are still pending**.
- Date: 2026-12-25
- Update: read-only preview integrated with owner approval; bounded shutdown correction, test-only lifecycle coverage, shared snapshot handles, provider-panic recovery, and the Hardware Center view added in the working tree.

## Context

The product requires real, low-overhead hardware telemetry with explicit limitations and no fabricated production values. The exact motherboard, firmware, storage devices, driver versions, and sensor capabilities are not yet known. Hardware compatibility and privilege requirements must be established on the target PC rather than inferred from component names.

## Implemented in the preview

### Contracts and ownership

The app has a common `HardwareProvider` contract, platform selection, one scheduler worker, and target-gated Windows/NVML/WMI adapters. The UI does not call hardware APIs. The current snapshot slot has one consumer; a general multi-subscriber event system is not implemented.

### Data model

Snapshots and readings carry string device/sensor IDs, display names, optional values, a `Unit` enum, source strings, timestamps, and explicit status variants. Missing values are `None`; valid zero is preserved; non-finite values become errors. Providers do not yet emit core `ReadingStatus::Stale` readings. The UI uses `TelemetrySnapshot::into_stale` for a retained display snapshot, preserving values and timestamps while retaining non-valid provider statuses. The Hardware page renders device inventory and readings from the snapshot, with explicit unavailable, unsupported, error, and stale labels.

Strongly typed IDs, provider/driver version fields, and separate source/observation timestamps from the original proposal are not complete. These are architecture follow-ups, not silently claimed features.

### Sampling and events

One worker performs one provider collection per interval. The control channel is bounded to 4 and the latest snapshot slot stores shared `Arc<TelemetrySnapshot>` handles and coalesces intermediate values. Normal mode is 3 seconds; Idle 10 seconds and Gaming 1 second are defined, but automatic game/visibility transitions are not wired. Static discovery metadata is cached. A collection panic is contained at the provider boundary so the worker can retry; it does not manufacture a replacement snapshot.

### Lifecycle decision

Shutdown is idempotent. It sets a stop flag, uses non-blocking `try_send(Stop)`, closes the command sender, and waits on a bounded completion channel for at most one second. A finished worker is joined and panics are logged. If a provider call exceeds the timeout, the worker is detached and a warning is logged instead of blocking application shutdown indefinitely.

A vendor call cannot be cancelled safely from another thread. The detach fallback is intended for application process shutdown; process exit terminates any remaining thread. It is not a general cancellation guarantee while the process continues. Provider reverse-order shutdown and multi-provider failure isolation remain unimplemented because the current preview has one provider.

### Testing

Provider injection exists only under `cfg(test)`. Test-only immediate, flaky, and blocking providers cover idempotent shutdown, shutdown with a full control queue plus a stuck provider, and retry after a provider panic. Additional mock-only UI tests cover stale value retention and unavailable/error formatting. Mocks never count as hardware verification. The complete test suite has not been executed in this workspace because Cargo/Rust is unavailable.

## Remaining decisions and consequences

- Strongly typed IDs, provider/driver version metadata, separate source/observation timestamps, and provider-originated stale-reading semantics need an architecture review. UI-only stale display conversion is implemented in this stage.
- General multi-subscriber delivery, provider isolation, reverse-order provider shutdown, and safe cancellation of stuck vendor calls need design review before more providers are added.
- Automatic adaptive mode/visibility behavior, history, and resource tuning remain outside this correction stage.
- Exact polling intervals, channel capacity, freshness thresholds, CPU measurement normalization, and the memory metric used for the ≤50 MB target remain open decisions requiring Windows measurements and owner confirmation.
- Provider privilege, optional kernel drivers, and vendor SDK redistribution require separate review. The default remains read-only and does not require administrator startup.
- No fan control, GPU tuning, overclocking, voltage modification, game injection, or recording is authorized.

## Related documents

- `docs/ARCHITECTURE.md`
- `docs/HARDWARE_SUPPORT.md`
- `docs/RESOURCE_BUDGET.md`
- `docs/VERIFICATION.md`
- ADR 0001: foundation stack and licensing
- ADR 0002: original stop-at-shell checkpoint
