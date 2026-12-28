# ADR 0006: Low-Level Driver Path for Fan and RGB Control

- Status: Proposed (awaiting human hardware verification on >= 2 motherboards)
- Date: 2026-12-28
- Related Ticket: 09 (Fan and RGB driver spike)
- Supersedes: None
- Related: ADR 0002 (stop before hardware telemetry), ADR 0003 (telemetry provider architecture)

## Context

TITAN Control needs to identify individual fans, read RPM/temperature values, manually adjust unprotected case fans, apply automatic fan policies (hysteresis + idle timer), and drive RGB/ARGB lighting effects on Windows 10/11 desktops.

Reading and writing Super I/O (ISA/LPC) registers and SMBus/I2C controllers requires kernel-mode access or a vendor-provided signed service/SDK. Unverified kernel drivers carry severe security risks (arbitrary MSR/I/O port/physical memory read/write) and are frequently blocked by Windows Defender, Vulnerable Driver Blocklist, and HVCI (Memory Integrity).

## Decision

1. **Do NOT bundle or ship WinRing0.** WinRing0 (`WinRing0x64.sys`) is explicitly flagged as a vulnerable driver (`VulnerableDriver:WinNT/Winring0`) by Microsoft Defender and blocked under HVCI/WDAC on modern Windows 11 installations.
2. **Adopt a pluggable, consent-gated provider model** (extending ADR 0003):
   - **Primary recommended low-level path (read/write, opt-in):** **PawnIO** (signed, actively maintained successor designed with scoped module execution rather than raw unrestricted I/O exposure) or a **signed vendor/open service** when available.
   - **Read-only telemetry fallback:** **LibreHardwareMonitor / NVML / WMI** where supported without installing an unsigned driver.
   - **RGB/ARGB path:** Prefer **OpenRGB SDK server** (localhost IPC, decoupled from kernel access) or vendor SDKs (read/write without shipping our own kernel driver).
3. **Explicit user consent is mandatory** before installing, enabling, or loading any kernel-mode helper driver. Without consent, the application stays in read-only / unavailable mode and clearly reports `Unavailable`.
4. **This ticket performs NO writes** to fan or RGB hardware.

## R1: Comparison of WinRing0 and Alternatives

| Option | Motherboard Support | Code Signing | Windows Blocklist / HVCI | License | Recommendation |
| --- | --- | --- | --- | --- | --- |
| **WinRing0 (`WinRing0x64.sys`)** | Broad (Super I/O, SMBus, MSR) | Legacy signature; no active maintenance | Blocked by Microsoft Defender & HVCI Vulnerable Driver Blocklist | Open-source (BSD-like) | **Reject** — unacceptable security risk and Defender removal |
| **PawnIO** | Growing (Super I/O, SMBus modules) | EV-signed driver with scoped modules | Designed to avoid raw I/O exposure; monitor blocklist status | Open-source (GPL/compatible review required before bundling) | **Preferred candidate** — requires separate installer & explicit user consent |
| **LibreHardwareMonitor** | Broad (Super I/O, NVML, ADL, Intel) | Depends on bundled driver (WinRing0 historically, PawnIO migration) | Same as underlying driver | MPL-2.0 | **Use as reference/adapter**, not with bundled WinRing0 |
| **Vendor SDKs (ASUS/MSI/Gigabyte/Corsair)** | High within vendor ecosystem | Vendor EV-signed | Generally allowed | Proprietary / NDA / EULA | **Optional adapter** where user already has vendor software |
| **OpenRGB (SDK server)** | Very broad RGB/ARGB device matrix | Userspace IPC; hardware access varies by platform | No kernel driver shipped by TITAN Control | GPL-2.0 | **Recommended RGB path** via external IPC |

## R2: Motherboard Verification Matrix (Pending Human Execution)

Physical hardware testing on real motherboards cannot be performed inside a Linux CI/agent sandbox. The matrix below defines the required human verification targets before promoting this ADR to `Accepted`:

| Sample # | Archetype / Controller | Read-Only Fixture | Physical Test Status |
| --- | --- | --- | --- |
| Sample 1 | Desktop ATX with **Nuvoton NCT6798D** (e.g., ASUS/ASRock Z-series/B-series) | `docs/fixtures/fan-read-sample.json` | Pending human test |
| Sample 2 | Desktop ATX with **ITE IT8688E** (e.g., Gigabyte/MSI B-series/X-series) | `docs/fixtures/fan-read-sample.json` | Pending human test |

## R3: SMBus / ISA & Fan Controller Access Table

| Bus / Controller | Typical Address / Port | Purpose | Read Risk | Write Risk | Notes |
| --- | --- | --- | --- | --- | --- |
| **ISA / LPC Super I/O** (Nuvoton NCT67xx, ITE IT86xx/IT87xx) | Index/Data `0x2E`/`0x2F` or `0x4E`/`0x4F` | Fan RPM tachometers, PWM duty cycle, board temps | Low (read-only) | High (misconfigured PWM can stall CPU/GPU fans) | Must enforce protected-fan locks in software |
| **SMBus / I2C** (Intel PCH / AMD FCH) | Base via PCI BAR, slaves `0x2C–0x2F`, `0x50–0x57` (SPD), RGB controllers | RAM/motherboard RGB, auxiliary fan hubs | Low | Medium–High (wrong writes can hang bus or corrupt SPD) | Never probe blindly; use explicit allowlist |
| **GPU Fan (NVIDIA NVML)** | Userspace DLL (`nvml.dll`) | GPU fan RPM & temperature | Very low | Medium | Protected by default in TITAN Control |
| **USB HID Fan/RGB Hubs** (Corsair, NZXT, Lian Li) | Userspace HID (`hidapi`) | Case fan hubs & ARGB strips | Very low | Low | Safe userspace alternative when present |

## R4: Security Risks & User Consent Requirement

### Identified Risks
1. **Privilege escalation:** Any kernel driver exposing arbitrary physical memory, MSR, or I/O port writes can be abused by malware (BYOVD — Bring Your Own Vulnerable Driver).
2. **Thermal damage:** Stopping CPU AIO radiator fans or GPU fans can cause overheating, throttling, or hardware shutdown.
3. **Antivirus interference:** Windows Defender / SmartScreen / HVCI may quarantine vulnerable drivers, breaking the app or alarming users.
4. **SMBus contention:** Concurrent access from TITAN Control and vendor software (Armoury Crate, iCUE, HWInfo) can return corrupted readings or hang the bus.

### Mandatory User Consent & Mitigation
- The installer and first-run setup must **not** silently install any kernel driver.
- Enabling low-level hardware control requires an explicit opt-in dialog explaining:
  - What driver/service is used and where it comes from.
  - Security trade-offs and HVCI/Defender implications.
  - That protected fans (CPU AIO / GPU) are locked and never set to 0 RPM by automatic policy.
- Users can revoke consent / disable low-level access at any time, returning to read-only or `Unavailable` mode.

## Verification

- Read-only sample fixture provided at `docs/fixtures/fan-read-sample.json` with zero write commands.
- Unit tests in `apps/titan-desktop/src/fan.rs` validate parsing and rejection of invalid/zero readings without touching hardware.
