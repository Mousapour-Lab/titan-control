# Architecture

## Status and scope

The product direction is control and analysis (ADR 0005, `docs/PRODUCT_SPEC.md`). The current code is the read-only telemetry preview. Planned or partly implemented modules (see each ticket for status): `autostart` (elevated scheduled task), `games` (library scan and launch), `playtime` (sessions), `overlay` (ETW FPS, injection only for unprotected non-store games), `fan` and `rgb` (one low-level hardware path, protected fans never switched off), `network` (DNS benchmark, in-game traffic, automatic DNS switching), and `gaming_mode` (filtered nuisance-app closing).

This document describes the integrated Milestone 2 read-only preview and the follow-up lifecycle correction in the working tree. It is not a claim of Windows runtime or hardware acceptance. The application remains a modular monolith: one Rust process, one Slint window, no helper service, embedded browser, or database. Privileged control is planned for the whole process (ADR 0005), not for a separate service.

## Current shape

```text
Slint UI (apps/titan-desktop/ui/main.slint)
  ├── navigation callback → typed AppEvent / AppState
  ├── Overview → CPU/GPU/memory summary cards
  ├── Hardware → device inventory and sensor-reading view
  └── 1 s UI timer → latest-only shared snapshot slot → read-only view update

Rust bootstrap
  ├── config.rs → per-user TOML settings
  ├── dns_bench.rs → read-only DNS benchmark worker and local report
  ├── dns_ranking.rs → pure latency/jitter/loss scoring and ranking
  ├── scheduler.rs → one named sampling worker and bounded control channel
  ├── provider.rs → platform provider selection
  ├── providers/windows.rs → target-gated read-only Windows adapters
  └── tracing → structured JSON to stderr
```

`build.rs` compiles `ui/main.slint` with `slint-build`; `main.rs` includes the generated module with `slint::include_modules!()`. The UI does not call hardware APIs. Overview and Hardware are connected to the latest snapshot; other navigation destinations remain placeholders. Hardware formats the provider's device inventory and readings without inventing missing values or controls.

## Telemetry contract

A `TelemetrySnapshot` contains device inventory, readings, capture time, and a short summary. A `SensorReading` currently contains string device/sensor IDs, display name, optional numeric value, a `Unit` enum, source string, timestamp, and a `ReadingStatus`.

The status variants are `Valid`, `Stale`, `Unsupported`, `Unavailable`, and `Error`. Missing numeric values are `None`, never numeric zero. A real zero remains `Some(0.0)`, and non-finite provider values become errors. Providers do not currently emit a core `ReadingStatus::Stale` reading themselves. When fresh snapshots stop arriving, the UI creates a stale display snapshot with `into_stale`, preserving numeric values and original timestamps while leaving unsupported, unavailable, and error statuses intact.

The snapshot slot is an `Arc<Mutex<Option<Arc<TelemetrySnapshot>>>>`. The UI clones the shared snapshot handle rather than taking the value, so a slow UI coalesces intermediate snapshots instead of growing a queue and repeated timer ticks do not reset the freshness clock. This is suitable for the current single consumer, but it is not yet a general multi-subscriber event system.

## Sampling and lifecycle

One named `titan-telemetry` worker owns the provider and samples once for the current consumer. The control mailbox is a bounded `sync_channel(4)`. Startup uses Normal mode (3 seconds); Idle (10 seconds) and Gaming (1 second) are defined, but automatic game/visibility transitions are not wired. Static WMI inventory is discovered once and NVML is initialized once. A provider panic is caught at the collection boundary: the worker retains the last snapshot, logs the failure, and tries again at the next interval instead of silently stopping telemetry.

Shutdown is idempotent and uses a stop flag, a non-blocking `try_send(Stop)`, and closure of the command sender. A bounded completion channel lets the owner wait for at most one second before joining the worker. If the worker has finished, it is joined and a panic is logged. If a provider call does not finish within the timeout, the worker is detached and a warning is logged rather than blocking application shutdown forever.

A vendor call cannot be cancelled safely from another thread. The detach fallback is intended for application process shutdown: process exit terminates any remaining thread. It does not provide a general cancellation guarantee for a provider that remains alive while the process continues. This limitation must be considered before adding more providers or a long-running service.

Scheduler tests use a provider factory only under `cfg(test)`. Test providers are not compiled into the production telemetry path.

## Windows adapters

The Windows provider uses documented read-only APIs:

- x86_64 CPUID for CPU brand identity and `GetSystemTimes` deltas for total busy time; the first sample establishes a baseline. Windows kernel time includes idle time. On systems with more than 64 logical processors, `GetSystemTimes` covers the calling thread's primary processor group, not necessarily the whole machine.
- `GlobalMemoryStatusEx` for physical total/available memory, with used memory derived as total minus available.
- `GetPerformanceInfo` for system commit, limit, and available commit, kept separate from physical memory and `ullTotalPageFile`.
- `GetProcessMemoryInfo` for TITAN's own working set, kept separate from system memory.
- Optional runtime-loaded NVIDIA NVML for GPU utilization, VRAM used/total, and core temperature when supported. Missing DLLs, devices, and failed queries produce unavailable/error states.
- Local WMI queries for baseboard, BIOS, and physical disk identity/capacity. The app does not request disk serial numbers.

CPU temperature/power, DIMM temperature, motherboard temperature/fan RPM, storage temperature, and VRAM temperature are explicitly unsupported unless a verified provider is added later. The dashboard currently selects the first GPU reading; multiple-GPU presentation is not implemented.

## DNS benchmark (ticket 14)

The Network page is backed by a read-only benchmark that starts at launch and
can be re-run from the interface. Candidates are the DNS servers read from
`Win32_NetworkAdapterConfiguration` through WMI (no elevation) followed by five
public resolvers (Cloudflare, Google, Quad9, OpenDNS, AdGuard); duplicate IPv4
endpoints are listed once. Only IPv4 endpoints are probed — IPv6 addresses are
recorded for the later switching work.

Each resolver receives six standard UDP A queries for `example.com` with an
800 ms timeout. Timeouts, refused replies and malformed answers count as lost
queries. `dns_ranking.rs` is pure (no sockets, no clock): mean RTT, jitter as
the population standard deviation of the successful RTTs, loss percentage, the
weighted score `mean + 2 × jitter + 5 × loss`, and the thresholds
`mean ≤ 120 ms`, `jitter ≤ 30 ms`, `loss ≤ 5 %`. A resolver above any threshold
is rejected; the rest are ranked by score with name tie-breaking.

The run happens on a dedicated `dns-benchmark` thread whose priority is lowered
with `SetThreadPriority(THREAD_PRIORITY_BELOW_NORMAL)` on Windows. A channel
delivers the result to a Slint timer, so the UI thread never blocks. The report
is written atomically to `dns-benchmark.toml` next to `settings.toml` (TOML,
schema version 1) and reloaded at startup. Nothing in this path writes DNS
settings or requires administrator rights; automatic switching remains ticket
17 and is not implemented.

Limitations: the measurement is a single-machine sample without ICMP or TCP
fallback, system discovery is Windows-only (other platforms read
`/etc/resolv.conf` for development), and no target-PC run has yet compared the
numbers with an independent tool.

## Configuration and logging

A missing configuration file causes a first-launch settings write. Existing malformed configuration returns an error and is not overwritten. Saving uses a temporary file and rename, but Windows replacement, ACL behavior, crash durability, and concurrent saves still need target-machine tests.

Tracing emits JSON to `stderr` and tees it to `logs/titan.log` beside `settings.toml` (2 MB startup rotation, one generation kept, panic hook appends to the same file); release Windows builds use the `windows` subsystem so no console window appears. There is still no persistent telemetry history. Configuration errors can contain full local paths, so path-bearing errors and future provider diagnostics need an allowlist/redaction policy before sensitive details are logged.

The UI redesign (branch `arena/ea5eeea9-titan-control`) centralised all colours in the Slint `ThemeTokens` global with three switchable, persisted themes (see `docs/DESIGN_SYSTEM.md` and `docs/ADR/0004-ui-theme-system-and-file-logging.md`). Overview and Hardware remain the only data-connected pages; the other nine render explicit Planned/Not implemented states and reuse live GPU cards where a provider genuinely reports values (Cooling & GPU).

## Verification status

No Cargo build or test command has succeeded in this workspace because Rust/Cargo is not installed. Static inspection, Git whitespace checks, lockfile parsing, and source-scope checks are not substitutes for compilation, tests, Windows linking, hardware validation, or resource measurement. The historical Persian report's claims from another Linux environment remain unverified here.

See `docs/VERIFICATION.md` for commands and `docs/ADR/0003-telemetry-provider-architecture.md` for the remaining architecture decisions.
