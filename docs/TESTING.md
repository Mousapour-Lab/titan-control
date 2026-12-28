# Testing TITAN Control

## Running the regular test suite

```powershell
cargo test -p titan-desktop --locked
```

CI (`.github/workflows/windows-ci.yml`) runs `cargo fmt --check`,
`cargo check --workspace --locked`, `cargo test --workspace --locked` and a
release build on every push/PR. The committed `Cargo.lock` is authoritative;
`--locked` makes CI fail instead of silently re-resolving if it drifts.

Useful filters:

```powershell
cargo test -p titan-desktop --locked recording::tests
cargo test -p titan-desktop --locked overlay::tests
cargo test -p titan-desktop --locked history::tests
```

## Ignored tests (require a real Windows environment)

Three tests are marked `#[ignore]` because they need resources CI does not
provide: a real FFmpeg installation and/or an interactive desktop session.
They are **not** deleted or weakened — they are the acceptance tests for the
recording and overlay subsystems on the owner's machine. Run them locally
with `--ignored`. Do not "fix" a failure by removing the ignore or relaxing
assertions; a failure here is a real defect to report with the output.

### 1. Synthetic FFmpeg encode → probe → playback validation

- **Test:** `recording::desktop_capture_tests::real_ffmpeg_synthetic_encode_probe_and_playback_validation`
- **What it does:** discovers `ffmpeg`/`ffprobe`, probes encoder
  capabilities, encodes a 1 s 640×360 `lavfi` test pattern with the resolved
  H.264 encoder, then validates the MP4 with ffprobe (`Verified`,
  `decode_checked == true`). No desktop capture is involved.
- **Prerequisites:** `ffmpeg` **and** `ffprobe` discoverable via the same
  resolution order the app uses: config override → `TITAN_FFMPEG_PATH` /
  `TITAN_FFPROBE_PATH` env vars → `PATH`. Headless is fine.
- **Command:**
  ```powershell
  cargo test -p titan-desktop --locked recording::desktop_capture_tests::real_ffmpeg_synthetic_encode_probe_and_playback_validation -- --ignored --exact --nocapture
  ```

### 2. Real desktop capture: start → pause → resume → stop

- **Test:** `recording::desktop_capture_tests::real_desktop_capture_pause_resume_stop_and_playback_validation`
- **What it does:** starts a real 1280×720@30 capture (ddagrab on
  FFmpeg ≥ 6.0, gdigrab fallback), pauses (finalizes segment 0), resumes
  (segment 1), stops, and asserts a playable MP4 with exactly 2 segments,
  ffprobe `Verified` at 1280×720, duration ≥ 1 s, `decode_checked == true`.
- **Prerequisites:** everything from test 1, **plus** an interactive Windows
  desktop session with a real display (DXGI Desktop Duplication or GDI
  capture must be able to grab the screen). Cannot run in a service/session-0
  context.
- **Command:**
  ```powershell
  cargo test -p titan-desktop --locked recording::desktop_capture_tests::real_desktop_capture_pause_resume_stop_and_playback_validation -- --ignored --exact --nocapture
  ```

### 3. Native overlay window creation (Win32)

- **Test:** `overlay::win32::tests::native_window_creation_is_layered_borderless_topmost_and_click_through`
- **What it does:** creates the real layered, borderless, topmost,
  click-through overlay window; asserts required styles, layered attributes
  (color key + alpha = 123), layout against the first enumerated monitor,
  and show/hide transitions.
- **Prerequisites:** interactive Windows desktop session (a usable window
  station). In CI's non-interactive session `CreateWindowExW` fails
  (returns NULL with `ERROR_SUCCESS`), which is exactly why this test is
  ignored in CI rather than allowed to fake-pass.
- **Command:**
  ```powershell
  cargo test -p titan-desktop --locked overlay::win32::tests::native_window_creation_is_layered_borderless_topmost_and_click_through -- --ignored --exact --nocapture
  ```

### All three at once

```powershell
cargo test -p titan-desktop --locked -- --ignored
```

### Where each test can run

| Test | CI (GitHub windows runner) | Owner desktop, no FFmpeg | Owner desktop + FFmpeg in PATH |
|---|---|---|---|
| 1. Synthetic FFmpeg validation | ❌ (FFmpeg presence not guaranteed by the workflow) | ❌ (no binaries) | ✅ |
| 2. Real desktop capture | ❌ (no interactive desktop) | ❌ (no binaries / no capture) | ✅ |
| 3. Native overlay window | ❌ (no window station) | ✅ | ✅ |

Installing FFmpeg on the owner machine (one-time):

```powershell
winget install --id Gyan.FFmpeg
# reopen the terminal so PATH picks up ffmpeg/ffprobe, then:
ffmpeg -version
ffprobe -version
```

TITAN never bundles or downloads FFmpeg; if the binaries are absent the
recording feature reports `Missing FFmpeg` and stays unavailable.

## Expected runtimes

- Regular suite: seconds.
- Test 1: a few seconds (probe + 1 s encode + validation).
- Test 2: ~5 s (1 s capture + pause/resume + 1 s capture + finalize probe).
- Test 3: instant (window create/show/hide).
