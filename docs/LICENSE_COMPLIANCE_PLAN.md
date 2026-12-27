# License compliance plan — private installer prototype

Status: documented before implementation, as required by the owner's authorization.

| Item | Verified fact | Compliance action | Status |
|---|---|---|---|
| Slint version | 1.19.1 in `Cargo.lock` (slint, slint-build, slint-macros) | none | VERIFIED |
| Slint route | Royalty-free 2.0 (owner approval) | Show AboutSlint in an About dialog reachable from the Help menu | Implementation pending in this branch |
| AboutSlint availability | Exported from std-widgets in fluent, cosmic, material, cupertino, qt at v1.19.1 | Use `import { AboutSlint } from "std-widgets.slint";` | VERIFIED (source) |
| Top-level menu | No public `MenuBar` in std-widgets at v1.19.1 | Implement a small Help menu inside `MainWindow` (no new feature) | Planned |
| Attribution in built app | — | Verify at run time through UI Automation: After opening About, the accessible element "#MadeWithSlint" must exist | To be verified in the workflow |
| Slint limitation: no standalone distribution | Prototype ships only as part of the application | Installer contains the application only | OK |
| Inno Setup | Permission for commercial use; notice retention conditions | Keep the notice file; purchase decision separate | VERIFIED (license text) |
| MSVC runtime | Default dynamic link on MSVC | Static CRT for the release target; verify import table; no VC++ redistributable | Planned; verify in workflow |
| NVIDIA driver | Not redistributable here | Not bundled | OK |
| Public distribution | Not authorized | Private workflow artifact only | Owner approval needed before any public release |

Notices file: `THIRD_PARTY_NOTICES.md` (must be installed with the application).
