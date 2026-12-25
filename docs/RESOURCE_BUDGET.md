# Resource budget and measurement record

## Targets are not results

The product specification's initial engineering targets are:

| Scenario | Target | Current result |
| --- | --- | --- |
| Idle / tray | RAM ≤ 50 MB (which memory metric applies must be agreed) | **Not measured** |
| Idle / tray | Average CPU < 0.5% | **Not measured; CPU denominator must be defined** |
| After startup settles | Minimal / near-zero disk writes | **Not measured** |
| Normal dashboard | No unbounded polling, redraw loops, or growing queues | Design constraint only; not measured |
| Gaming | Only required telemetry active; bounded pipeline | Not implemented or measured |
| Recording | Explicitly higher use is acceptable while active | Not implemented or measured |

No Release build, Windows runtime, hardware reading, or resource measurement has been completed in this verification environment. The following are design observations, **not proof of low resource use**.

## Current implementation observations

- One application-owned telemetry worker is created; the UI has a separate one-second timer for reading the latest snapshot slot.
- Startup uses Normal mode: one provider collection every 3 seconds after the initial collection. Idle (10 seconds) and Gaming (1 second) intervals are defined, but automatic mode transitions are not connected.
- The control channel has capacity 4 and telemetry storage is one optional snapshot, so queued readings do not grow without bound.
- Static WMI discovery and NVML initialization happen once rather than on every UI refresh.
- Snapshot providers write no database/history and no persistent telemetry log. The existing first-launch configuration creation does write a small settings file and must be measured.
- Normal shutdown waits at most one second for the worker. If a provider call is stuck, the worker is detached and a warning is logged; process exit terminates any remaining thread. This is not a measured resource result or a general vendor-call cancellation guarantee.
- Windows `GetProcessMemoryInfo` support is implemented in source but has not been measured on Windows.

## Required Windows baseline

Perform this procedure on the actual Windows 11 x64 development machine after the commands in `VERIFICATION.md` have produced recorded results. Use a Release build and the same executable for all runs. Do not use a Debug build, a Linux build, or a cross-compiled binary as a substitute for the target-machine baseline.

### 1. Record the run identity

Record all of the following before starting:

- Git commit and app version.
- `rustc --version`, `cargo --version`, and active rustup toolchain.
- Windows 11 edition/build and update level.
- CPU, GPU, driver version, RAM, and storage configuration.
- Release build profile and executable path.
- Measurement tool names and versions.
- Whether the window is visible, minimized, occluded, or in a tray (tray is not implemented yet).
- Other significant background activity and whether antivirus or Windows Update was active.

Use a quiet, repeatable session. A proposed default is five minutes after the first frame for startup settling, followed by a ten-minute measurement window. Repeat at least three runs under the same conditions and retain raw samples. These durations are a proposed method, not historical measurements.

### 2. Process memory, CPU, threads, and disk I/O

Use Windows Performance Monitor or an equivalent counter collector with the actual process instance. The executable is named `titan-desktop`; if the process instance differs, use the observed instance or the Windows 11 Process V2/PID form rather than guessing. Rate counters require two samples; use a fixed sample interval and retain the raw data.

| Metric | Counter / source | How to record it |
| --- | --- | --- |
| Private Bytes | `\Process(<instance>)\Private Bytes` | Current private committed memory in bytes; also report MiB. Do not call this resident RAM. |
| Working Set | `\Process(<instance>)\Working Set` | Current resident private + shared pages in bytes; also report MiB. Keep separate from Private Bytes. |
| CPU usage | `\Process(<instance>)\% Processor Time` | Record raw average/min/max over the fixed window. The raw multicore counter can exceed 100%; record logical processor count and the normalization used for the <0.5% target. |
| Thread count | `\Process(<instance>)\Thread Count` | Record current, minimum, maximum, and average; look for growth over time. |
| Disk read/write rates | `\Process(<instance>)\IO Read Bytes/sec`, `\Process(<instance>)\IO Write Bytes/sec` | Record average and peak rates over the settled window. |
| Disk read/write operations | `\Process(<instance>)\IO Read Operations/sec`, `\Process(<instance>)\IO Write Operations/sec` | Record rates and cumulative operation deltas; do not infer writes from bytes alone. |

For CPU, retain both the raw process counter and a clearly labeled normalized value. One possible normalization for a whole-machine-capacity percentage is `raw process percent / logical processor count`, but the product owner must confirm that this is the intended meaning of the <0.5% target. Do not silently compare a raw multicore value with 0.5%.

For disk writes, report both rate and total bytes/operations written during the measurement window. Process counters describe I/O issued by the process; they do not by themselves prove that no physical disk write occurred because of caching or another process.

An example counter collection command, after replacing `<instance>` with the observed instance, is:

```powershell
Get-Counter `
  '\Process(<instance>)\Private Bytes',
  '\Process(<instance>)\Working Set',
  '\Process(<instance>)\% Processor Time',
  '\Process(<instance>)\Thread Count',
  '\Process(<instance>)\IO Read Bytes/sec',
  '\Process(<instance>)\IO Write Bytes/sec',
  '\Process(<instance>)\IO Read Operations/sec',
  '\Process(<instance>)\IO Write Operations/sec' `
  -SampleInterval 1 -MaxSamples 600
```

This is an instruction for the future Windows run, not a command executed here. Save the resulting samples and the exact command/output.

### 3. Process wakeups

There is no single generic “process wakeups” counter to quote without defining the metric. Use the Windows Performance Recorder/Analyzer method for background wake analysis:

1. Start from an idle system and minimize or otherwise hide the app as appropriate for the scenario.
2. In an **administrator** command line, as required by Microsoft's WPR power-profile procedure, run:

   ```text
   wpr -start power -filemode
   ```

3. Leave the system idle for five minutes.
4. Run:

   ```text
   wpr -stop idletrace.etl
   wpa.exe idletrace.etl
   ```

5. In WPA open **Computation → CPU Usage (Precise)**. Filter to the TITAN process and inspect the context-switch (`Cswitch`) count and **New Thread Stack** fields. Record the exact columns, time window, and whether the events are timer, I/O, UI, or other wakeups.

WPR/WPA tracing adds observer overhead and may require elevation for the tracing tool. Keep this trace separate from the ordinary CPU/RAM baseline, or explicitly document the tracing conditions. Do not describe context switches as a directly measured universal “wakeup count” without recording the definition.

### 4. Scenarios and acceptance

Repeat at least these scenarios:

- visible dashboard, no user input;
- minimized/hidden app, no user input;
- startup and shutdown, recorded separately from the settled baseline;
- a later 24-hour idle soak test before release claims are made.

For each run, save raw samples and calculate averages over the same interval. Compare Private Bytes and Working Set separately. A target is met only when the actual Windows Release measurement meets the agreed definition; otherwise record the result and revise the target or design based on evidence.

## Current measurement record

| Field | Value |
| --- | --- |
| Build / commit | Source baseline `e92aa2a` plus uncommitted lifecycle/documentation edits; not built here |
| Target OS | Windows 11 x64 / MSVC intended; not accessed |
| Rust / Cargo | Not installed in the verification environment |
| Private Bytes | Not measured |
| Working Set | Not measured |
| CPU usage | Not measured |
| Thread count | Not measured |
| Process wakeups / context switches | Not measured |
| Disk read/write I/O | Not measured |
| Tool versions and sampling conditions | Not established |

## Sources consulted

- Microsoft, memory performance information: https://learn.microsoft.com/en-us/windows/win32/memory/memory-performance-information
- Microsoft, collecting performance data: https://learn.microsoft.com/en-us/windows/win32/perfctrs/collecting-performance-data
- Microsoft, background power/wakeup measurement with WPR and WPA: https://learn.microsoft.com/en-us/windows/apps/develop/performance/power
