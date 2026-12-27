# Third-party notices — TITAN Control (private installer prototype)

This file records third-party license terms and attribution requirements that apply to the
TITAN Control private Windows prototype. It is not legal advice.

## 1. Slint 1.19.1 (user interface toolkit)

- Version: `slint` and `slint-build` 1.19.1 (verified in `Cargo.lock`).
- License route selected by the owner: **Slint Royalty-free Desktop, Mobile, and Web Applications License, Version 2.0** (`LicenseRef-Slint-Royalty-free-2.0`), verified from the v1.19.1 tag at
  `LICENSES/LicenseRef-Slint-Royalty-free-2.0.md`.
- Attribution condition used (section 2(a)): the official `AboutSlint` widget is displayed in an
  "About" dialog accessible from the application's top-level menu. The About entry is under the
  **Help** menu of the main window ("About TITAN Control").
- Limitations (section 3): the Slint framework may not be distributed alone or made publicly
  available without integration into an application; the Slint APIs may not be exposed by the
  application; Embedded Systems are excluded; license notices in source files must not be removed.
- Desktop applications only. TITAN Control is a Windows desktop application.
- Verified source references: `LICENSE.md`, `FAQ.md`, `internal/compiler/widgets/common/about-slint.slint`
  (exported by std-widgets for all styles at v1.19.1).

## 2. Inno Setup (installer compiler and runtime)

- Used only to build `TITAN-Control-Setup-x64.exe`.
- License verified from `https://jrsoftware.org/files/is/license.txt` (Copyright Jordan Russell and Martijn Laan).
  It grants permission to use, alter, and redistribute for any purpose including commercial
  applications, with conditions: retain copyright notices and web site addresses in redistributed
  copies of the software; do not misrepresent the origin; mark modified versions.
- The jrsoftware website asks commercial users to purchase a license. That is a request, not a
  condition of the license text above. Owner decision on whether to purchase is recorded separately.

## 3. Microsoft Visual C++ runtime

- Decision in the compliance plan (`docs/LICENSE_COMPLIANCE_PLAN.md`): link the MSVC C runtime
  statically into `titan-desktop.exe` for the release target, so that no VC++ redistributable is
  shipped. The Universal CRT remains a Windows component.
- Status: to be confirmed by the PE import table produced by the installer workflow. UNKNOWN until that run.

## 4. Rust crates

- Direct dependencies (from `Cargo.toml`): anyhow, serde, slint, slint-build, toml, tracing,
  tracing-subscriber, nvml-wrapper, windows-sys, wmi.
- Each crate's license is recorded in its own package. A complete transitive license inventory has
  NOT been generated in this prototype. UNKNOWN until a dependency license report is produced.

## 5. Not included

- No NVIDIA driver, NVML redistributable, or hardware driver is bundled. `nvml.dll` is loaded from the
  system NVIDIA driver at run time when present.
- No font, image, or other asset from third parties is added by this prototype.
