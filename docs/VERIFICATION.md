# Verification report

- Date: 2026-12-25
- Branch: `arena/3802772c-titan-control`
- Original foundation: `d70edd205421c89ce321379bb819d2ea3179bfd0`
- Integrated source/report baseline: `e92aa2aefc4726cd01b6f38d5062c125a24cc1cb`
- Scope: safe integration of the existing read-only preview, lifecycle correction, test-only coverage, documentation alignment, and Windows 11 verification preparation.

## 1. Backup and integration

Before integration, all six modified tracked files and two untracked files were backed up. A Git stash containing all eight paths was created and retained:

```text
stash=ac2ea0bcbfa372c3e1e7fc0dba336a35f8fa948c
message=arena-backup-before-milestone2-integration-20261225
```

A temporary external copy was also made at `/tmp/titan-control-pre-m2-backup.G2ULtN`. The stash is the durable rollback copy; the temporary directory is only an additional safeguard.

Verification performed before integration:

- `git stash show --include-untracked` listed all eight expected files.
- `git apply --check` succeeded for the tracked_changes patch against the clean foundation.
- Both saved untracked files matched the stash's untracked parent.
- The working tree was clean after the stash, and the branch had not been changed.

The current branch was then fast-forwarded with:

```text
git merge --ff-only e92aa2aefc4726cd01b6f38d5062c125a24cc1cb
```

The operation succeeded. History is linear: `d70edd2` → `8c0f5c6` → `e92aa2a`. The backup stash was not dropped.

Restoring the stash produced expected content conflicts in `README.md`, `docs/ARCHITECTURE.md`, `docs/HARDWARE_SUPPORT.md`, and `docs/RESOURCE_BUDGET.md`. Those files were reconciled with the integrated code and the owner's earlier verification research. ADR 0001–0003 and `docs/VERIFICATION.md` were also updated. No conflict markers remain in the working files.

## 2. Implemented, executed, and independently validated

| Category | Status |
| --- | --- |
| Read-only provider preview, scheduler, UI cards, and report integrated from the reported commits | **Implemented in source** |
| Stop flag, non-blocking stop enqueue, bounded completion wait, idempotent shutdown, and timeout/detach fallback | **Implemented in the working-tree correction; not compiled here** |
| Two test-only scheduler lifecycle tests using immediate and blocking providers | **Added in source; not executed here** |
| Git backup, fast-forward, static lockfile parsing, Markdown checks, source-scope scan, and whitespace checks | **Executed successfully as static checks** |
| Cargo formatting, compilation, tests, Clippy, and Release build | **Not executed successfully in this workspace; Cargo/Rust is absent** |
| Windows MSVC link, Windows runtime launch, target sensor comparison, and resource measurements | **Not performed; no Windows 11 target PC is available here** |

The Persian report at `docs/reports/Milestone-2-Implementation-Report-fa.pdf` is a historical report from a separate Linux aarch64 environment. Its claims of formatting, 14 passing tests, Clippy, and Windows cross-check have not been reproduced in this workspace. The earlier checkpoint counted 16 `#[test]` attributes; the current continuation source count is 21 after the new mock-only tests. Neither count is a test result.

## 3. Commands and static checks actually run

The following checks were run in this workspace:

```text
git stash push --include-untracked ...       # succeeded; all 8 paths listed
git apply --check <tracked-changes.patch>   # exit 0
git merge --ff-only e92aa2a...              # succeeded
git diff HEAD --check                       # exit 0
```

A read-only Python `tomllib` inspection reported:

```text
lock_format=4
package_entries=574
missing_dependency_names=[]
```

A Markdown sanity check reported:

```text
markdown_files_checked=8
markdown_issues=[]
```

A source scan found no process-creation, fan-control, overclocking, voltage-modification, injection, or recording implementation in the Rust source. These are static observations, not proof of runtime safety or hardware support.

Earlier foundation inspection attempted `cargo fmt --check`, `cargo check --workspace`, `cargo test --workspace`, and `cargo build --release --workspace`; each returned `sh: 1: cargo: not found` with exit `127`. Those commands were not rerun in this continuation because the same missing-tool limitation applies. No passing Cargo result is claimed.

## 4. Follow-up files changed

- `apps/titan-desktop/src/scheduler.rs`: bounded/idempotent shutdown and test-only provider injection.
- `apps/titan-desktop/src/main.rs`: shutdown log now reports the event-loop boundary without claiming every worker stopped.
- `README.md`: current preview and verification status.
- `docs/ARCHITECTURE.md`: actual data flow, lifecycle fallback, and limitations.
- `docs/HARDWARE_SUPPORT.md`: source status versus target-PC validation and discovery procedure.
- `docs/RESOURCE_BUDGET.md`: current design observations and repeatable Windows measurement method.
- `docs/ADR/0001-foundation-stack-and-licensing.md`: integrated dependencies and unresolved release licensing.
- `docs/ADR/0002-stop-before-hardware-telemetry.md`: historical checkpoint versus owner-approved preview.
- `docs/ADR/0003-telemetry-provider-architecture.md`: partially implemented status and remaining architecture decisions.
- `docs/VERIFICATION.md`: this report.

The integrated commit also contains the previously reported provider, scheduler, telemetry, UI, manifest/lockfile, and Persian report changes. No new feature, major architecture change, or licensing decision was made in this follow-up.

## 5. Exact Windows 11 installation and verification procedure

Use the actual Windows 11 x64 development machine, not a Linux cross-build, for release verification.

1. Install Visual Studio 2022 Build Tools with the **Desktop development with C++** workload and a recent Windows SDK. Use Visual Studio Installer if the workload is not already selected.
2. Install rustup and open a new terminal afterward:

   ```powershell
   winget install Microsoft.VisualStudio.2022.BuildTools
   winget install Rustlang.Rustup
   ```

   Installation may require elevation. Microsoft warns that Smart App Control can block an unsigned Rust toolchain; record the exact Windows Security event and resolve the environment issue rather than bypassing policy.
3. Open **Developer PowerShell for VS 2022** or an x64 Native Tools environment so the MSVC linker is available:

   ```powershell
   rustup toolchain install stable-x86_64-pc-windows-msvc
   rustup default stable-x86_64-pc-windows-msvc
   rustup target add x86_64-pc-windows-msvc
   rustup component add rustfmt clippy
   rustc --version
   cargo --version
   rustup show active-toolchain
   ```
4. Confirm the checkout:

   ```powershell
   git status --short --branch
   git rev-parse HEAD
   ```

Run the following from the repository root and capture the transcript locally. The transcript can contain a username or local paths, so redact it before committing or publishing.

```powershell
$verifyDir = Join-Path $env:USERPROFILE 'Desktop\titan-verification'
New-Item -ItemType Directory -Force $verifyDir | Out-Null
Start-Transcript -Path (Join-Path $verifyDir 'verification.txt')

rustc --version
cargo --version
rustup show active-toolchain

cargo fmt --check
"cargo fmt exit=$LASTEXITCODE"

cargo check --workspace --locked
"cargo check exit=$LASTEXITCODE"

cargo test --workspace --locked
"cargo test exit=$LASTEXITCODE"

cargo clippy --workspace --all-targets --locked -- -D warnings
"cargo clippy exit=$LASTEXITCODE"

cargo build --release --workspace --locked --target x86_64-pc-windows-msvc
"cargo build exit=$LASTEXITCODE"

Stop-Transcript
```

Each command must have exit code `0` to be called passed. If one fails, retain its exact output and exit code; do not silently rerun it until it passes or auto-fix source during a verification-only run.

## 6. Hardware and performance validation still required

- Run the read-only discovery commands in `HARDWARE_SUPPORT.md` on the target PC and record exact board/revision/BIOS, driver versions, storage devices, and Windows build.
- Launch the Windows Release executable and compare CPU, memory, commit, GPU, and inventory values with trusted independent tools at approximately the same time.
- Test unavailable, unsupported, stale, zero, and error states without turning missing data into zero.
- Follow `RESOURCE_BUDGET.md` for Private Bytes, Working Set, CPU, threads, wakeups/context switches, disk I/O, and GPU usage. Record tool versions, durations, raw samples, and conditions.
- The ≤50 MB RAM and <0.5% CPU figures remain targets, not measured results. The CPU denominator and memory metric need owner confirmation.
- Test startup/shutdown, a stuck optional provider, sleep/resume, device/driver unavailability, and repeated runs before making stability or resource claims.

## 7. Remaining risks and owner decisions

- The timeout/detach fallback prevents an indefinite UI wait, but it cannot safely cancel a stuck vendor call. Process exit terminates any remaining thread; a general long-running cancellation design needs separate architecture review.
- Strongly typed IDs, provider/driver version metadata, separate source/observation timestamps, provider-originated stale-reading semantics, multi-provider isolation, and reverse-order provider shutdown remain incomplete. UI-only stale display conversion is implemented in the current continuation.
- Multiple-GPU dashboard presentation and systems with more than 64 logical processors need explicit validation/limits.
- Configuration replacement, ACL behavior, malformed/unknown fields, Windows paths, and first-launch disk writes need target-machine tests. Path-bearing errors need sanitization before provider logging expands.
- Exact motherboard sensor/fan access, CPU extended sensors, storage temperature, and NVIDIA function support remain unknown until verified on the exact PC.
- Slint distribution licensing/disclosure, the project's `UNLICENSED` state, and vendor SDK redistribution remain owner decisions. No release decision was made here.

## 8. Final validation remains deferred

Run the Windows 11 procedure above when a target machine and Rust toolchain are available, and return the real outputs and target-PC observations. Final hardware validation, release licensing, and later feature modules remain deferred pending the owner's approval.

## 9. Core stabilization and Hardware Center continuation

Date: 2026-12-25. This section records only the current working-tree stage; it does not claim compilation, test execution, or Windows validation.

### Reversible backup

Before this continuation's edits, a new backup was created at `/tmp/titan-core-hardware-before.u4kpzJ`. It contains the tracked binary patch, status, untracked-file list, and copies of untracked files. A temporary Git index was used for `git apply --cached --check`; the check exited `0`. The working tree was not reset or overwritten by the backup operation. The earlier stash `ac2ea0bcbfa372c3e1e7fc0dba336a35f8fa948c` remains preserved.

### Implemented in source

- `apps/titan-desktop/src/telemetry.rs`: added `TelemetrySnapshot::into_stale`, which preserves numeric values and timestamps and leaves unsupported/unavailable/error statuses unchanged; added a mock-only unit test.
- `apps/titan-desktop/src/scheduler.rs`: changed the latest slot to shared `Arc<TelemetrySnapshot>` handles, contained provider collection panics so the worker can retry, and added a mock-only flaky-provider test.
- `apps/titan-desktop/src/main.rs`: UI now clones shared snapshot handles without taking the slot, distinguishes repeated snapshots from new ones, marks retained snapshots stale after the freshness threshold, preserves last numeric values in stale views, and formats Hardware device/sensor inventories. Added mock-only formatting and stale-state tests.
- `apps/titan-desktop/ui/main.slint`: added a Hardware page with device inventory and sensor-reading panels, explicit status text, and page-specific visibility. Other pages remain placeholders.
- `README.md`, `docs/ARCHITECTURE.md`, `docs/HARDWARE_SUPPORT.md`, `docs/ADR/0003-telemetry-provider-architecture.md`, and this file were synchronized with the implementation.

No production mock telemetry, fan control, GPU tuning, overclocking, voltage modification, game injection, recording, or later-module implementation was added.

### Checks actually executed in this workspace

```text
git diff --check                         exit 0
git diff HEAD --check                    exit 0
Python tomllib Cargo.lock parse          lock_format=4, package_entries=574
Markdown conflict-marker scan            markdown_files_checked=8, markdown_conflict_issues=[]
Rust source conflict-marker scan         source_conflict_issues=[]
Rust test-attribute count                rust_test_attributes=21
```

The count `21` is a source count, not a test result. `cargo`, `rustc`, `rustup`, and `rustfmt` are still `NOT_FOUND`; therefore no Cargo formatting, compilation, unit test, Clippy, or Release build was executed successfully in this continuation. The new Rust and Slint changes remain uncompiled here.

### Still unverified on Windows/hardware

- Rust 1.95/MSVC compilation and Slint compilation on the target toolchain.
- Windows runtime navigation and live provider output.
- CPU, memory, GPU, WMI inventory, and sensor values against independent tools.
- Exact motherboard/revision/BIOS sensor and fan capabilities.
- Stale behavior during a real provider interruption, sleep/resume, and stuck vendor calls.
- Idle CPU/RAM/disk measurements; the existing resource figures remain targets, not measurements.

### Proposed next stage

After owner approval, the next technical step is to run formatting, compilation, and the complete mock-only test suite in an environment with the declared Rust toolchain, fix any discovered issues, and then propose the next provider/UI stage. Gaming, Performance, Network, Overlay, Recording, Cooling/GPU controls, and public-release work are not started by this stage.
