# ADR 0004 — Central theme tokens, persisted theme, file logging

- Status: Accepted for the UI-redesign branch (pending owner review)
- Date: 2026-12-27

## Context

The Milestone 2 UI hard-coded one Vice-City-like palette in many places,
had no theme manager and no persistence for appearance. The release build
also lacked `windows_subsystem = "windows"`, so a console window could
appear and JSON logs on stderr were effectively lost in GUI runs.

## Decision

1. **Single token source.** All colours live in the Slint `ThemeTokens`
   global (`ui/main.slint`). `theme-id` selects one of three token sets
   (Vice City default, Cyberpunk, Tactical). Components reference tokens
   only; a unit test asserts the Rust mirror in `src/theme.rs` matches.
2. **Theme identity in Rust.** `src/theme.rs` owns parsing/fallback and
   display names. `src/config.rs` persists `theme` in `settings.toml`,
   normalising unknown or legacy values to the safe default on load.
   Switching applies immediately via the `apply-theme` callback and is
   saved best-effort (a failed save logs a warning, theme still applies
   for the session).
3. **File logging without new dependencies.** JSON logs tee to
   `logs/titan.log` beside `settings.toml` and to stderr (stderr keeps the
   Windows screenshot probe's navigation confirmation working). At
   startup a log over 2 MB rotates to `titan.log.1` (one generation). A
   panic hook appends panics to the same file. Release Windows builds use
   `windows_subsystem = "windows"`; debug builds keep a console.
4. **No fake data.** Planned backends (history/SQLite, recording,
   overlay, DNS benchmark, PresentMon, game detection) render explicit
   Planned/Not implemented states. A provider temperature of 0 °C is an
   invalid sentinel (`SensorReading::validated` + UI guard), never a
   displayed temperature; genuine 0% utilisation stays valid.

## Consequences

- Adding a token means editing the global once; adding a theme means one
  new ternary branch per token plus `ThemeId` plumbing and tests.
- The Settings toggles for startup/minimised remain *stored preferences
  only* until OS integration exists; the UI says so.
- Screenshot-probe click geometry for the first sidebar entries is
  preserved (40px entries, 6px spacing, nav starting near y=100).
