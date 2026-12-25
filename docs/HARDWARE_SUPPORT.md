# Hardware support matrix

No hardware integration has been implemented or verified in this foundation milestone. The target machine described in the project specification is an Intel Core i5-13600K, Gigabyte GeForce RTX 4070 SUPER Gaming OC (12 GB), Gigabyte Z790 board (exact model/revision/BIOS unknown), and 32 GB Corsair DDR5-6000 on Windows 11 x64. The actual machine has not been inspected.

| Component | Planned source | Current status | Evidence / next validation |
| --- | --- | --- | --- |
| CPU identity/utilization | Documented Windows APIs / counters | Not implemented | Inspect exact Windows 11 build and compare to an independent tool |
| CPU temperature/clocks/power | Verified sensor provider | Not implemented; availability unknown | Validate provider, source, units, timestamps and per-core support on target PC |
| NVIDIA GPU telemetry | NVML, vendor API only where justified | Not implemented | Verify supported fields against a trusted independent tool on RTX 4070 SUPER |
| RAM | Documented Windows memory APIs | Not implemented | Keep physical use, available memory, commit and process working set distinct |
| Motherboard/fans | SMBIOS and verified vendor/provider integration | Not implemented; exact board unknown | Discover board revision/BIOS and test each sensor/header; fan control remains disabled |
| Storage | Documented Windows/provider data | Not implemented | Discover exact drives and verify each available sensor |
| FPS/frame time | PresentMon or verified alternative | Not implemented | Evaluate current integration, game compatibility and overhead in a later milestone |

Policy: missing readings must not be encoded as zero. Future sensor records must identify device, sensor, display name, unit, source, timestamp/freshness, support status and error state. Mocks may be used in unit tests only and must never appear as production measurements.
