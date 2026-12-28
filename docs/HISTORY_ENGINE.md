# TITAN Control history engine

## Scope and integration boundary

`apps/titan-desktop/src/history.rs` is an additive SQLite persistence module.
It uses namespaced `titan_history_*` tables and a namespaced migration table.
It does not use `PRAGMA user_version`, alter existing DNS tables, or choose a
database location.

The supplied source snapshot references `dns_store` from `main.rs` but does
not include `dns_store.rs`. Before integration, inspect that module and pass
its existing database path to `HistoryStore::open` or `HistoryWorker::start`.
Do not point this engine at a new, guessed database file if the goal is a
single shared database. The current snapshot is not enough to establish the
existing path or migration conventions.

This delivery does not edit `main.rs`. The integrating application must add
the module declaration and wire the worker in its owning layer.

## Threading and write bounds

Repository methods are synchronous. They can wait on SQLite locks, read files,
or perform migrations; do not call them from Slint callbacks.

Use `HistoryWorker::start(path, queue_capacity)` and poll `poll_ready()` from
the UI timer. After successful initialization, submit work using
`try_execute`. The queue is bounded and submission does not wait for SQLite:
`QueueFull`, `WorkerNotReady`, and `WorkerStopped` are explicit errors.
Poll `HistoryRequest::try_take()` for a result. `wait_ready`, `HistoryRequest
::wait`, and `shutdown` are blocking APIs; call them only from a non-UI
thread or an appropriate shutdown worker.

`Drop` closes the worker's submission channel without waiting on disk I/O.
For a graceful bounded shutdown, call `shutdown(timeout)` off the UI thread.
Already-queued jobs are drained before the worker's passive WAL checkpoint.

Hardware insertion is transactional and bounded to 512 samples and 10,000
sensor rows per batch. Event and DNS result batches have explicit limits.
Pagination is capped at 1,000 rows. CSV export requires selected sensor IDs,
uses a half-open time range, streams UTF-8 CSV, quotes fields correctly, and
checks a 2,000,000-row cap before writing.

## Data integrity and recovery posture

Migrations run inside an immediate transaction. Each migration is recorded
only after its SQL succeeds; a failed migration rolls back. A newer schema is
rejected. SQLite busy/locked, disk-full, corruption, validation, and worker
errors are reported as distinct error kinds.

Corrupt databases are not deleted, renamed, or silently replaced. Recovery
and backup policy remain an application-level decision. `integrity_check`,
WAL checkpointing, `vacuum`, and retention are explicit calls; none runs
automatically. Retention deletes only rows named by caller-supplied cutoffs.
There is no automatic downsampling in this version, so the integrating
application must choose a retention policy appropriate to its sampling rate.

Values in performance and recording records are caller-supplied facts. This
module does not estimate FPS, measure recording duration, inspect output
files, or invent file sizes. The recording controller must obtain the
produced file's actual size and duration before persisting completed
metadata.

Game-session persistence is passive metadata only. It does not enumerate,
open, stop, suspend, or modify processes.

## Repository API

`HistoryStore` exposes typed repository facades:

* `hardware()` — atomic hardware/sensor batch insertion, time-range queries,
  metric-specific sensor history, and CSV export on the store.
* `dns()` — atomic DNS benchmark session and resolver-result insertion,
  session pagination, and result pagination.
* `games()` — game-session insertion, end-time update, and pagination.
* `performance()` — performance-session insertion and pagination.
* `recordings()` — recording metadata insertion and pagination.
* `events()` — bounded application-event batch insertion and pagination.

Timestamps are Unix milliseconds. Time ranges include the start and exclude
the end. Pages are ordered newest-first except CSV, which is chronological.
Missing numeric values remain `NULL`; unsupported or unavailable readings
cannot be stored as numeric zero by these input types.

## Dependencies and licenses

No Cargo dependency change is proposed. The supplied
`apps/titan-desktop/Cargo.toml` already includes `rusqlite = "0.34"` with the
`bundled` feature. `rusqlite` is MIT-licensed; its bundled SQLite engine is
public domain. The dependency is compatible with Windows builds through the
existing bundled SQLite setup and requires no separate SQLite runtime DLL.
The owner should confirm the project's third-party notices cover the exact
resolved dependency versions.

## Tests

Unit tests are included in `history.rs` and use unique temporary database
files without adding a test dependency. They cover creation, migration,
restart persistence, pagination, transaction rollback, corruption refusal,
retention cascades, CSV escaping, typed repository writes, lock errors,
concurrent connections, and bounded-worker shutdown/back-pressure.

These tests were not executed in the supplied environment.
