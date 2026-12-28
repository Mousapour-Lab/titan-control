# TITAN Control — Design System

Status: implemented in `apps/titan-desktop/ui/main.slint` on branch
`arena/ea5eeea9-titan-control`. This document describes the system as built;
verification states (CI vs physical hardware) live in
`docs/UI_REDESIGN_REPORT.md`.

## Principles

1. **Tokens, not colours.** Every colour in the Slint file is a property of
   the central `ThemeTokens` global. Components never pick a raw hex value;
   they reference a token. A static test
   (`rust_tokens_are_present_in_the_slint_theme_global`) guards the Rust
   mirror of the load-bearing tokens against drift.
2. **Three global themes, one shell.** `ThemeTokens.theme-id`
   (0 Vice City · 1 Cyberpunk · 2 Tactical) re-skins every page, card,
   badge, chart container and dialog surface at once. Switching is instant
   (no restart) and persists in `settings.toml` (`theme` key).
3. **Honest states.** Missing data renders as `—` plus an explicit status
   word (`Unavailable`, `Unsupported`, `Stale`, `Error`, `Planned`,
   `Not implemented`, `Prohibited`). Unsupported is never a numeric zero,
   and no chart is drawn without samples.
4. **Read-only posture.** Nothing in the UI can control fans, voltage,
   clocks or DNS. Disabled controls say why they are disabled.
   The single, explicitly scoped exception is gaming mode: it may close
   nuisance apps, but only apps from the known nuisance list, only above a
   CPU/thread threshold, never Windows system processes, security software,
   TITAN Control itself or protected communication apps, and only after the
   list and the reasons were shown — unless the user enabled auto-close.
   Games are only ever *started* (Steam URL or the executable itself);
   nothing is suspended, injected into or force-terminated.

## Tokens (`ThemeTokens` global)

| Group | Tokens |
| --- | --- |
| Surfaces | `background`, `background-elevated`, `sidebar`, `card`, `card-hover` |
| Borders | `border`, `border-strong` |
| Accents | `accent`, `accent-secondary`, `accent-tertiary`, `on-accent` |
| Text | `text`, `text-secondary`, `text-muted`, `text-faint` |
| State | `success`, `warning`, `danger`, `selected` |
| Picker only | `swatch-vice-city[-alt]`, `swatch-cyberpunk[-alt]`, `swatch-tactical[-alt]` |
| Spacing | `sp-xxs` 4 · `sp-xs` 8 · `sp-sm` 12 · `sp-md` 16 · `sp-lg` 20 · `sp-xl` 24 · `sp-xxl` 32 |
| Radius | `radius-sm` 8 · `radius-card` 12 · `radius-lg` 16 |

Type scale (literal sizes in components, by role): 11px labels/badges,
12px secondary, 13px body rows, 14px navigation, 16px card titles,
20px hero titles, 24–26px values/page title.

## Themes

| Theme | Identity | Accent | Secondary | Background |
| --- | --- | --- | --- | --- |
| Vice City (default) | Deep purple, neon pink + cyan, controlled glow, glass-like cards | `#ff2d95` | `#00e5ff` | `#0b0b16` |
| Cyberpunk | Charcoal/black industrial, electric cyan + magenta, precise borders | `#00e5ff` | `#ff2e88` | `#0a0a0c` |
| Tactical | Graphite/charcoal, tactical yellow, neutral white/grey, no neon, plain borders | `#eab308` | `#e5e7eb` | `#14161a` |

The Tactical theme is only *inspired* by tactical UIs. No Rainbow Six
logo, artwork or iconography is used anywhere.

Theme identity, parsing and fallback live in `src/theme.rs`
(`ThemeId::parse` falls back to Vice City for unknown/legacy values);
persistence lives in `src/config.rs` (`theme` key, normalised on load).

## Components

| Component | Role |
| --- | --- |
| `SidebarEntry` | Monogram chip + label + selection accent/dot; fixed 40px height (also the screenshot-probe click geometry) |
| `Surface` | Shared card/panel: radius, border, top highlight |
| `MetricCard` | Label, value, status, accent and a progress bar (`percent = -1` hides the bar; `0` is a real zero) |
| `StatusBadge` | kind 0 Planned · 1 Live/Available · 2 Not implemented · 3 Prohibited |
| `CapabilityRow` | Feature name + honest detail + status badge (planned pages) |
| `FeatureHero` | Per-page title, purpose sentence and status badge |
| `EmptyState` | Monogram disc, title, message, status badge (empty library/history) |
| `ActionButton` | Disabled-by-default action (Recording, DNS benchmark, exports) |
| `ToggleSwitch` / `SettingRow` | Stored-preference toggles; `active: false` renders dimmed and inert |
| `ThemeCard` | Settings theme picker with per-theme swatches and ACTIVE marker |

## Shell & pages

- **Sidebar (248px):** brand block, `WORKSPACE` group label, 11 entries
  with monograms, footer with version, active theme name and the
  "No fake data · No controls" posture line.
- **Header:** breadcrumb (`TITAN CONTROL / <page>`), 26px page title,
  per-page subtitle (set from Rust), active-theme pill and a
  telemetry-state pill (Live/Stale/Unavailable dot) on the right.
- **Notice bar:** per-page module notice from Rust.
- **Overview:** CPU/GPU/Memory/GPU-temperature metric cards with progress
  bars, telemetry-status card, device-inventory card, active-game empty
  card, an honest no-history chart container and a performance-summary card.
- **Hardware:** summary strip with device counts, device inventory panel,
  sensor panel with the status legend, zero-sentinel footnote.
- **Cooling & GPU:** reuses the live GPU cards (utilisation, temperature,
  VRAM, fan, power) plus prohibited-control rows.
- **Gaming:** live library list (Steam, installed apps, Start menu, added
  folders) with per-game play time, a settings suggestion labelled
  **پیشنهاد** (never a promise), a manual specification form for standalone
  games and the gaming-mode nuisance list with per-app switches, the
  review/apply pair and the auto-close toggle.
- **Network:** per-app connections and an explicitly *approximate* traffic
  figure, sampled only while a library game runs, with a stored per-app
  ignore list; the DNS candidate table stays "not measured".
- **Performance / Overlay / Recording / System / History:** page-specific
  layouts (hero, empty state, capability rows, inactive overlay preview,
  disabled recording controls, stored-preference toggles, history empty
  state) — every row carries its real status; nothing pretends to work.
- **Settings:** functional theme picker, stored-preference toggles wired
  to `settings.toml`, language value display, sampling/log/about rows.

## Icons

No icon font or image assets are used (none are vendored in this build).
Navigation identity comes from two-letter monogram chips rendered as text,
which keeps the binary free of unlicensed artwork and renders identically
on every Windows font setup.

## Responsive behaviour

Layouts are nested
`HorizontalLayout`/`VerticalLayout` trees with stretch factors, so cards
reflow with the window; text blocks wrap or clip explicitly instead of
overlapping. Very long sensor inventories clip within their panel
(scrollable inventories are a known limitation, see the report).
