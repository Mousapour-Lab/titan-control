# TITAN Performance capture

Status: **capture source unsupported; analysis/session core only**.

The supplied project contains no PresentMon SDK, executable, headers,
documentation, or license file. The app manifest has no PresentMon dependency.
The project's Performance page already states that PresentMon is not integrated.

## PresentMon verification gate

| Requirement | Status |
| --- | --- |
| Official interface and exact version | Not confirmed from supplied files |
| License | Not inspected; no license text supplied |
| Windows compatibility | Not verified |
| Runtime dependencies / permissions | Unknown |
| Decision | Do not claim real capture; report Unsupported |

No PresentMon CLI flags, CSV columns, C ABI, DLL, executable, driver, or
redistributable are assumed. No PresentMon source or binary is included.
Do not add a backend until a specific release has been checked against its
official interface, license, Windows support, and runtime requirements.

## What the new Rust module does

`src/performance.rs` uses only the Rust standard library. It provides:

- A TITAN-owned `CaptureSource` boundary and an explicit Unsupported
  `UnverifiedPresentMonSource`.
- A session state machine with start failure, stop, cancellation, process
  exit, source failure, and explicit Unsupported reports.
- Association to a process instance supplied by Gaming (`PID` plus creation
  time), with frame-event PID validation. It neither enumerates nor modifies
  processes.
- Frame metrics and a structured session report.
- CPU/GPU correlation only when the caller provides utilization samples on
  the same session-relative monotonic timebase as frame events.
- A hard frame/telemetry limit. Frame events are not silently discarded when
  the frame limit is reached.

This is not a real frame source. The internal `titan-frame-v1` parser is not a
PresentMon protocol or CSV parser.

## Metric definitions

For `N` captured displayed-frame timestamps, there are `M = N - 1` observed
intervals:

`d_i = timestamp[i + 1] - timestamp[i]`, in nanoseconds.

- **Last-interval FPS:** `1e9 / d_(M-1)`.
- **Average FPS:** `M * 1e9 / sum(d_i)`. This is the average over the observed
  first-to-last displayed-frame span, not the session wall-clock duration.
- **Mean frametime:** `sum(d_i) / M`, converted to milliseconds.
- **Frametime percentiles:** nearest rank. Sort intervals ascending and choose
  one-based rank `ceil(p * M)` for percentile `p`.
- **1% low FPS:** sort intervals ascending, let `K = ceil(M / 100)`, take the
  `K` largest intervals, calculate their arithmetic mean `D`, then report
  `1e9 / D`. This is the inverse of the mean frametime of the slowest
  ceil-one-percent intervals. It is deliberately defined here because
  “1% low” has multiple conventions.
- If fewer than two displayed frames exist, there are no frame intervals and
  FPS, frametime, percentiles, and 1% low are `None`, not zero.
- **CPU/GPU correlation:** Pearson correlation between utilization and the
  count of displayed frames in each complete trailing one-second window
  `(sample_time - 1s, sample_time]`. Samples before a complete second are
  excluded. A coefficient is `None` when fewer than two pairs exist or either
  series has no variance.

Session duration uses a monotonic elapsed clock. Start/end timestamps are
wall-clock timestamps. Session duration and observed-frame-span average FPS
are separate values.

## TITAN integration boundary

A future verified backend should:

1. Receive the already-discovered `ProcessIdentity` from Gaming. The supplied
   project does not currently expose a Gaming process contract.
2. Implement `CaptureSource` and run it on a worker, not the Slint GUI thread.
   `next_event` must honor its bounded wait.
3. Emit only real displayed-frame events with the target PID and a monotonic
   session-relative timestamp. Do not estimate FPS or use CPU submit time as a
   substitute for displayed-frame events.
4. Feed CPU/GPU utilization only when it can be mapped to the same monotonic
   timebase. Otherwise leave correlation unavailable.
5. On normal stop, cancellation, or a process-exit notification from Gaming,
   stop the source and call `finish_capture` with the appropriate reason.
   Source errors should be surfaced through the session's Failed state.

The app entry point and Slint UI are intentionally unchanged, so this module
is not wired into the application UI and the existing Performance page should
remain Unsupported.

## Dependencies and licensing

- New Rust core: `std` only; no Cargo dependency or lockfile change.
- PresentMon dependency: none added.
- PresentMon license and runtime requirements: unconfirmed; inspect the
  selected release before integrating or redistributing it.
- No third-party PresentMon code or binary is included here.

## Tests

All frame inputs in the tests are synthetic. They exercise parsing of TITAN's
internal normalized record, invalid events, unsupported source behavior,
calculations, empty sessions, process exit, cancellation, limits, correlation,
and a large capture.

With the new test harness file:

`cargo test -p titan-desktop --test performance`
