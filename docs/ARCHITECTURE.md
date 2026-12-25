# Architecture (foundation milestone)

## Current shape

The repository is a Cargo workspace with one application member (`apps/titan-desktop`). No feature crates are created before there is working behavior to own. The app is a modular-monolith starting point: one process, one Slint window, and no helper service or embedded browser.

```text
Slint UI (apps/titan-desktop/ui/main.slint)
        │ navigation callback
        ▼
Rust bootstrap + typed AppEvent/AppState
   ├── config.rs (per-user TOML settings)
   └── tracing (structured JSON to stderr)
```

The UI does not call hardware APIs. No telemetry provider or sampler is part of this checkpoint. The empty/unsupported presentation is explicit; the em dash is a visual “no reading” marker and never represents zero.

## Lifecycle

`main` initializes the subscriber, loads or creates the user config, constructs the Slint window, registers the typed navigation callback, runs the UI event loop, and returns with contextual errors if initialization or the event loop fails. Closing the native window ends the event loop; shutdown is logged. There is no worker thread to leak or poll continuously.

## Configuration

`AppConfig` has safe defaults (`language = "en"`; startup-related booleans are false). Loading an existing malformed configuration returns an error without overwriting the file. Config creation uses a temporary file followed by rename. The startup keys are not yet wired to OS behavior.

## Future dependency direction

As the next milestone is authorized, add core contracts and provider interfaces behind Rust abstractions. UI view models must not call Windows/vendor APIs. Platform FFI, if needed, will be isolated in a small adapter. Hardware reads must be shared per sampling interval; subscribers must not cause duplicate reads. Do not add crates merely to match the PDF's proposed tree.

## Platform status

The intended deployment is Windows 11 x64/MSVC. Current development/verification environment is Linux aarch64, so Windows linking, behavior, and performance are outstanding. See `HARDWARE_SUPPORT.md` and `RESOURCE_BUDGET.md`.
