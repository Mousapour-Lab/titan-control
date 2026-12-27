# TITAN Control — private Windows x64 installer prototype

Status: **private prototype**. Artifacts are GitHub Actions artifacts visible to repository collaborators only.
No public Release, no code signing, no physical Windows 11 laptop validation.

## Files
- `.github/workflows/windows-installer.yml` — builds, inspects, packages, tests, and uploads artifacts.
- `installer/TITAN-Control.iss` — Inno Setup script (per-user, Start Menu shortcut, optional desktop shortcut).
- `installer/Invoke-InstallerTests.ps1` — silent install, launch, settings preservation, upgrade, uninstall tests.

## Installer behaviour
- Per-user install (`PrivilegesRequired=lowest`) into `%LOCALAPPDATA%\Programs\TITAN Control`. No administrator rights.
- Start Menu shortcut: always created.
- Desktop shortcut: task `desktopicon`, unchecked by default.
- Upgrade: same fixed `AppId`, installs over the previous version.
- Uninstall: removes program files, shortcuts, and the uninstall registration. It does **not** delete `%APPDATA%\TITAN Control` (settings are preserved).
- No hardware drivers, no Windows hardware setting changes, no NVIDIA libraries bundled.

## MSVC runtime strategy (decision from evidence)
- Default Rust `x86_64-pc-windows-msvc` binaries import `VCRUNTIME140.dll` (and possibly `MSVCP140.dll`), which requires the VC++ Redistributable. That redistributable installs with administrator rights, which conflicts with a per-user install.
- Decision: link the VC runtime statically for the target only, through
  `CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS=-C target-feature=+crt-static`.
  The variable applies only to the target build, not to build scripts or proc-macros, and the repository build configuration is not changed.
- The workflow fails if the executable imports `vcruntime140*`, `msvcp140*`, `vcomp140`, `concrt140`, `nvml`, `nvcuda`, or `cudart64_*`. The full import list is logged and recorded in the build manifest.
- Limitation: the Windows system DLLs (KERNEL32, USER32, and others) and the UCRT (`api-ms-win-crt-*`) are still used as usual. They are part of Windows 10/11.

## NVIDIA handling
- NVML (`nvml-wrapper`) loads `nvml.dll` at runtime, not at link time. The import check confirms that `nvml.dll` is not a static import.
- The application already reports NVIDIA absence or NVML errors as runtime status (for example `NVML found no NVIDIA GPU`). The installer does not bundle or install NVIDIA drivers.

## Third-party components and licenses
- Slint 1.19.1 (royalty-free license 2.0): AboutSlint is shown in the Help → About dialog. See `THIRD_PARTY_NOTICES.md` and `docs/LICENSE_COMPLIANCE_PLAN.md`.
- Inno Setup 6.7.1: used only as the build tool; the installer does not bundle the compiler. The windows-2022 runner image already ships this version. The workflow verifies the exact version from the Chocolatey local package list and installs it through Chocolatey only if it is missing. Its license permits commercial use and redistribution with notice retention.
- Rust crates: see the dependency lock file `Cargo.lock`.

## Tests performed by the workflow (automated, on a GitHub-hosted Windows Server 2022 runner)
- Build success (Release, `--locked`, target `x86_64-pc-windows-msvc`).
- Import inspection and runtime policy check (`dumpbin /dependents`).
- Installer creation (Inno Setup, pinned version).
- Installer SHA-256 checksum.
- Silent install, launch from Start Menu (running with a main window for 15 s), graceful close.
- Settings preservation: sentinel `settings.toml` hash unchanged across upgrade and uninstall.
- Upgrade over an existing installation (same binary packaged as `0.1.1` for the test; the first release binary is `0.1.0`).
- Optional desktop shortcut: absent by default, created when the task is selected.
- Silent uninstall: program files, shortcuts, and registration removed; settings kept.

## Not tested (explicit)
- Physical Windows 11 laptop. No claim is made.
- A clean Windows image with no prior profile. The runner is a fresh VM, but the test runs under the runner user profile.
- Real NVIDIA GPU behaviour. The runner's GPU state is recorded in the test results, not assumed.
- SmartScreen reputation. The installer is not code-signed; expect an "unknown publisher" warning.
- Upgrade from a genuinely different previous binary. The upgrade test uses the same binary with a higher installer version.
- Visual inspection of the GUI. Screenshots are not captured in this workflow.
- The uploaded artifacts could not be downloaded from the authoring sandbox. The SHA-256 values are taken from workflow annotations of the same run and must be checked against the downloaded file.
- Build and test logs are attached as the `titan-control-installer-logs` artifact; the per-test report is also published as run annotations.
