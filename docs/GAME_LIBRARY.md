# Game library, sessions, suggestions, traffic, gaming mode (tickets 03/04/05/15/18)

All state is local, in the per-user app-data directory next to
`settings.toml` (Windows: `%APPDATA%\TITAN Control\`).

| File | Contents | Ticket |
| --- | --- | --- |
| `sessions.json` | Play sessions `{game_key, game_name, started_at, ended_at, last_seen_at, end_reason}` (unix seconds) | 04 |
| `steam-requirements.json` | Cached official Steam `pc_requirements` per app id | 05 |
| `manual-specs.json` | User-entered minimum RAM/VRAM per standalone game | 05 |
| `settings.toml` keys | `custom_game_folders`, `ignored_network_apps`, `nuisance_toggles`, `gaming_auto_close` | 03/15/18 |

## Behaviour notes and honest limits

- **Scan (03):** Steam libraries, Uninstall registry keys, Start-menu
  `.lnk` targets and user folders; de-duplicated by Steam app id or
  normalized exe path; cached in memory until Rescan. Steam launches
  always use `steam://rungameid/<appid>`; exe games run directly with
  their own folder as working directory.
- **Sessions (04):** processes are polled every ~3 s and matched by
  install-folder containment, exe path, then exe name. A session
  ending is recorded at the first poll after the process exits (at
  most one poll late). A crash-interrupted session closes at its
  last heartbeat on next startup — dead time is never credited.
- **Suggestions (05):** labelled "Suggestion" always. RAM and VRAM
  sizes are compared with the minimum/recommended tiers; CPU/GPU
  model *names* are never ranked against each other. Fetching runs
  once per uncached Steam game in the background (WinHTTP, ~3 s
  timeouts on Windows); offline means cache or "unknown", never a
  crash and never a guessed verdict.
- **Traffic (15):** Windows exposes no cheap per-process byte
  counter, so the list shows active connections (established TCP +
  bound UDP endpoints) per app — labelled as approximate traffic.
  The running game is always excluded; ignored apps stay visible
  (flagged, sorted last) so they can be un-ignored. Monitoring runs
  only while a game plays.
- **Gaming mode (18):** default nuisance rules (browsers, OneDrive,
  Teams, Dropbox, Google Drive, Creative Cloud) are individually
  toggleable. A candidate must be at/over 20% total CPU or 64
  threads. System processes, security/anti-virus processes, TITAN
  Control itself and user-ignored (selected communication) apps are
  never closed. Manual listing is the default; automatic closing
  requires the explicit settings switch. Closed apps are listed for
  the session and are never reopened automatically.

All of the above still needs validation on the target Windows 11 PC
(real Steam library, real games, Task Manager comparison) before any
of it is called verified — see `docs/VERIFICATION.md`.
