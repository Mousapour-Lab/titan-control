# Hardware support and compatibility research

## Status

The target configuration from the project specification is Intel Core i5-13600K (14 cores / 20 threads), Gigabyte GeForce RTX 4070 SUPER Gaming OC (12 GB), Gigabyte Z790 with exact model/revision/BIOS unknown, Corsair 32 GB DDR5-6000, and Windows 11 x64. The target PC has not been inspected in this environment.

The table distinguishes source implementation from target-PC validation. “Implemented” means code exists; it does not mean a reading works on the target machine.

| Component | Read-only source / fields | Implementation status | Required target-PC validation |
| --- | --- | --- | --- |
| CPU identity and total utilization | x86_64 CPUID brand string; `GetSystemTimes` deltas | Implemented; first sample is a baseline; no runtime result here | Confirm name and compare total busy percentage with a trusted independent tool under idle and load; record Windows build and processor-group limitations |
| CPU temperature, clocks, package power, per-core readings | No verified sensor provider selected | Explicitly unsupported; no fabricated values | Select and validate a trusted provider, units, timestamps, and privileges before implementation |
| NVIDIA GPU | Optional runtime-loaded NVML: utilization, VRAM used/total, core temperature | Adapter implemented; missing NVML/device is unavailable; VRAM temperature unsupported; target driver/device not exercised | Verify DLL discovery, driver compatibility, each query, and values against a trusted tool on the RTX 4070 SUPER; multiple-GPU UI is not implemented |
| Physical memory | `GlobalMemoryStatusEx`: total / available / derived used | Implemented in source; no Windows runtime result here | Compare with Windows tools and test invalid/API-error paths |
| System commit | `GetPerformanceInfo`: commit total / limit / available | Implemented separately from physical memory; `ullTotalPageFile` is not treated as commit | Compare with Task Manager/Performance Monitor and verify units on target |
| TITAN process working set | `GetProcessMemoryInfo` | Implemented as a separate process reading | Confirm against Process Explorer or an equivalent after a Windows launch; keep it distinct from Private Bytes |
| Motherboard and BIOS identity | Local WMI `Win32_BaseBoard` and `Win32_BIOS`; no serial query | Implemented as separate identity results; exact board/revision/BIOS unknown | Confirm exact board/revision/BIOS and WMI field mapping on the target PC; blank or generic firmware values remain unknown |
| Storage inventory and capacity | Local WMI `Win32_DiskDrive`; model/interface/capacity/device ID; no serial query | Implemented for inventory; drive temperature explicitly unsupported | Verify all physical drives, capacity, and device mapping; evaluate per-drive read-only temperature access later |
| Motherboard temperature / fans | No board-specific provider | Unsupported; fan control is not implemented | Identify exact board, BIOS, cooler, fan topology, and headers before selecting a vendor/provider API |
| FPS / frame time | None in this milestone | Not implemented | Evaluate a current verified integration and its overhead in a later approved milestone |

## Status semantics and safety

Missing readings are never encoded as zero. A real zero is a valid numeric reading; unavailable, unsupported, stale, and error states are separately labeled. The Hardware Center displays the snapshot's device inventory and readings; when a retained snapshot becomes stale, its last numeric values remain visible with a stale label rather than being replaced by zero. Device identity is not proof that every sensor works. NVML failures and WMI query failures remain visible in status; no mock measurement is used in production.

All current discovery paths are read-only and do not request administrator access by design. This is a design statement, not a target-PC privilege test. Optional kernel drivers, elevation, and vendor SDK redistribution require separate owner/security/licensing review.

## Target-PC discovery procedure

Run these read-only commands on the actual Windows 11 PC and record the output, Windows build, NVIDIA driver version, and tool versions:

```powershell
Get-CimInstance Win32_Processor |
  Select-Object Name, NumberOfCores, NumberOfLogicalProcessors

Get-CimInstance Win32_VideoController |
  Select-Object Name, DriverVersion, AdapterRAM

Get-CimInstance Win32_BaseBoard |
  Select-Object Manufacturer, Product, Version

Get-CimInstance Win32_BIOS |
  Select-Object Manufacturer, SMBIOSBIOSVersion, BIOSVersion, ReleaseDate

Get-CimInstance Win32_DiskDrive |
  Select-Object Manufacturer, Model, InterfaceType, Size, DeviceID
```

Use `Get-CimInstance`, rather than assuming the deprecated `wmic` command is available. If a field is blank or generic, record it as unknown and obtain the exact board/revision/BIOS from the board label, firmware setup, or the user. Also record the CPU cooler model and fan/pump connections before considering any motherboard sensor provider.

## Validation and acceptance policy

1. Record the exact Windows build, NVIDIA driver version, board model/revision/BIOS, storage models, and relevant provider versions.
2. For each proposed reading, record device ID, sensor ID, display name, unit, source/API, timestamp, freshness, support state, and error state.
3. Compare real readings at approximately the same time with a trusted independent tool. Investigate discrepancies; do not average away or hide them.
4. Distinguish valid zero, stale, unsupported, unavailable, and error states. Never use zero as a missing-value sentinel.
5. Keep all integrations read-only. A failed optional provider must not crash the application or prevent other providers from working.
6. Do not claim motherboard sensor or fan-control support until the exact board and supported interface have been verified. Fan control, GPU tuning, overclocking, voltage modification, game injection, and recording remain prohibited in this stage.

LibreHardwareMonitor or another independent monitoring tool may be useful for comparison, but its sensor coverage, licensing, elevation, and optional kernel-driver paths require separate review. Do not install a driver, elevate TITAN, or add a third-party provider without approval.

## Sources consulted

- Microsoft, memory performance information: https://learn.microsoft.com/en-us/windows/win32/memory/memory-performance-information
- Microsoft, collecting performance data: https://learn.microsoft.com/en-us/windows/win32/perfctrs/collecting-performance-data
- Microsoft, `GetSystemTimes`: https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-getsystemtimes
- Microsoft, `Win32_BaseBoard`: https://learn.microsoft.com/en-us/windows/win32/cimwin32prov/win32-baseboard
- Microsoft, `Win32_BIOS`: https://learn.microsoft.com/en-us/windows/win32/cimwin32prov/win32-bios
- Microsoft, working with NVMe drives: https://learn.microsoft.com/en-us/windows/win32/fileio/working-with-nvme-devices
- NVIDIA, NVML overview: https://developer.nvidia.com/management-library-nvml
- NVIDIA, NVML API reference: https://docs.nvidia.com/deploy/nvml-api/latest/index.html
- LibreHardwareMonitor repository and license notices: https://github.com/LibreHardwareMonitor/LibreHardwareMonitor
