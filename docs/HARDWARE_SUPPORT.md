# Hardware support matrix — Milestone 2 preview

The target configuration from the project specification is Intel Core i5-13600K (14 cores / 20 threads), Gigabyte GeForce RTX 4070 SUPER Gaming OC (12 GB), Gigabyte Z790 (exact model/revision/BIOS unknown), Corsair 32 GB DDR5-6000, and Windows 11 x64. The target PC is not accessible in the current environment. The statuses below describe source implementation and cross-compilation only, not hardware verification.

| Component | Read-only source / fields | Implementation status | Required target-PC validation |
| --- | --- | --- | --- |
| CPU identity and total utilization | x86_64 CPUID brand string; `GetSystemTimes` deltas | Implemented; first sample is baseline; target code cross-check passes | Confirm name and compare total busy percentage against a trusted independent tool under idle and load; document Windows build and timing differences |
| CPU temperature, clocks, package power, per-core | No verified sensor provider selected | Explicitly unsupported; no fabricated values | Select/validate a trusted provider and units before implementation |
| NVIDIA GPU | Optional runtime-loaded NVML: utilization, VRAM used/total, GPU core temperature; NVML errors remain explicit | Adapter implemented; missing NVML/device is unavailable; VRAM temperature unsupported; target driver/device not exercised | Verify DLL discovery, driver compatibility, each query and values against a trusted tool on the RTX 4070 SUPER |
| Physical memory | `GlobalMemoryStatusEx`: total / available / derived used | Implemented and cross-checked for target compilation | Compare with Windows tools; test invalid/API-error paths |
| System commit | `GetPerformanceInfo`: commit total / limit / available | Implemented separately from physical memory; `ullTotalPageFile` is not treated as commit | Compare to Task Manager/Performance Monitor and verify units on target |
| TITAN process working set | `GetProcessMemoryInfo` | Implemented as a separate process reading | Confirm against Process Explorer or an equivalent after a Windows launch |
| Motherboard and BIOS identity | Local WMI `Win32_BaseBoard` and `Win32_BIOS`; no serial query | Implemented as separate identity results; no verified board sensor | Confirm exact board/revision/BIOS and WMI field mapping on the target PC |
| Storage inventory and capacity | Local WMI `Win32_DiskDrive`; model/interface/capacity/device ID; no serial query | Implemented for inventory; drive temperature explicitly unsupported | Verify all physical drives, capacity and device mapping; evaluate per-drive read-only temperature access later |
| Motherboard temperature / fans | No board-specific provider | Unsupported; fan control is not implemented | Identify board, BIOS, cooler, fan topology and headers before selecting a vendor/provider API |
| FPS / frame time | None in this milestone | Not implemented | Evaluate current PresentMon integration, compatibility and overhead in a later milestone |

## Status semantics and safety

Missing readings are never encoded as zero. A real zero is a valid numeric reading; unavailable, unsupported, stale, and error states have no numeric value and are separately labeled. Device identity is not proof that every sensor works. NVML failures and WMI query failures must remain visible in status; no mock measurement is used in production. All current discovery paths are read-only and request no administrator access by design.

## Acceptance still pending

Milestone 2 acceptance in the project specification requires testing on the actual target PC and comparing values to a trusted independent tool. This cannot be claimed from Linux/aarch64 cross-compilation. A Windows 11 x64 runtime session on the specified PC, with GPU drivers and independent monitoring tools available, is still required. Record unsupported/missing sensors and repeatable measurements before treating this milestone as accepted.

## Sources

- [GetSystemTimes](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-getsystemtimes)
- [GlobalMemoryStatusEx](https://learn.microsoft.com/en-us/windows/win32/api/sysinfoapi/nf-sysinfoapi-globalmemorystatusex)
- [GetPerformanceInfo](https://learn.microsoft.com/en-us/windows/win32/api/psapi/nf-psapi-getperformanceinfo)
- [GetProcessMemoryInfo](https://learn.microsoft.com/en-us/windows/win32/api/psapi/nf-psapi-getprocessmemoryinfo)
- [NVIDIA Management Library API](https://docs.nvidia.com/deploy/nvml-api/latest/nvml-api-reference.html)
- [Win32_BaseBoard](https://learn.microsoft.com/en-us/windows/win32/cimwin32prov/win32-baseboard)
- [Win32_BIOS](https://learn.microsoft.com/en-us/windows/win32/cimwin32prov/win32-bios)
- [WMI crate](https://crates.io/crates/wmi)
- [nvml-wrapper crate](https://crates.io/crates/nvml-wrapper)
