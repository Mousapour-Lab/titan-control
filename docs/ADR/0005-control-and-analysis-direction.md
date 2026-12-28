# ADR 0005: Control and analysis direction (supersedes read-only scope)

- Status: accepted by the product owner on 2026-12-28. Supersedes the read-only, no-administrator and no-control scope stated in the README and in ADR 0002 for the telemetry phase.
- Date: 2026-12-28
- Source of truth for the product: `docs/PRODUCT_SPEC.md`.

## Context

The first milestones were a read-only hardware monitor. The product owner decided the application must also control hardware and analyse gaming sessions: fan control, RGB/ARGB, a game launcher with play-time tracking, a DNS benchmark with automatic switching during games, an FPS overlay, and a gaming mode that closes nuisance applications.

## Decision

1. TITAN Control is a control and analysis application, not a read-only monitor.
2. The whole application runs with administrator rights. There is no separate privileged service.
3. The application starts with Windows, runs in the background, and is elevated through a scheduled task that runs with highest privileges (see ticket 02).
4. Fan and RGB control use one low-level hardware path that must work across motherboard vendors. Vendor SDKs are not used. The choice of driver is recorded in a later ADR after the spike (ticket 09).
5. Protected fans (the three radiator fans of the CPU liquid cooler and the GPU cooler) are never switched off automatically.
6. Anti-cheat protected games never receive injected code. Injection is allowed only for games that are not protected and are not from Steam or Epic, and only after explicit user approval per game.
7. Gaming mode closes only applications on a user-visible list that consume threads or CPU without reason. Operating system processes, security software, TITAN Control itself and communication apps that the user marked are never closed.

## Consequences

- The README and architecture document are rewritten to match this decision.
- New ADRs are required before implementation of the fan driver, launcher, DNS switching and overlay (tickets 09, 16, 17, 07 and 08).
- Protected-fan and anti-cheat rules become automated tests, not only prose.
- Previous statements in ADR 0002 about stopping before hardware telemetry remain true for history. They no longer describe the product direction.
