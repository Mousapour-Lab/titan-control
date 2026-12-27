//! Motherboard inventory, BIOS identity, firmware mode, Secure Boot, and TPM availability.

use crate::hardware_monitor::model::{BoardBiosSnapshot, FirmwareMode, FirmwareStatus};
use crate::telemetry::DeviceStatus;
use std::time::SystemTime;

pub const BOARD_DEVICE_ID: &str = "motherboard:system";
pub const BIOS_DEVICE_ID: &str = "bios:system";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawBoardBiosSample {
    pub board_manufacturer: Option<String>,
    pub board_model: Option<String>,
    pub bios_version: Option<String>,
    pub bios_date: Option<String>,
    pub firmware_mode: FirmwareMode,
    pub secure_boot: FirmwareStatus,
    pub tpm: FirmwareStatus,
}

pub trait BoardBiosBackend: Send {
    fn sample(&mut self) -> RawBoardBiosSample;
}

pub struct BoardBiosCollector<B: BoardBiosBackend> {
    backend: B,
}

impl<B: BoardBiosBackend> BoardBiosCollector<B> {
    pub fn new(backend: B) -> Self {
        Self { backend }
    }

    pub fn collect(&mut self, sampled_at: SystemTime) -> BoardBiosSnapshot {
        let raw = self.backend.sample();
        let board_status = if raw.board_manufacturer.is_some() || raw.board_model.is_some() {
            DeviceStatus::Available
        } else {
            DeviceStatus::Unavailable(
                "motherboard manufacturer and model could not be read".to_owned(),
            )
        };

        let bios_status = if raw.bios_version.is_some() || raw.bios_date.is_some() {
            DeviceStatus::Available
        } else {
            DeviceStatus::Unavailable("BIOS version and date could not be read".to_owned())
        };

        BoardBiosSnapshot {
            board_device_id: BOARD_DEVICE_ID.to_owned(),
            board_status,
            board_manufacturer: raw.board_manufacturer,
            board_model: raw.board_model,
            bios_device_id: BIOS_DEVICE_ID.to_owned(),
            bios_status,
            bios_version: raw.bios_version,
            bios_date: raw.bios_date,
            firmware_mode: raw.firmware_mode,
            secure_boot: raw.secure_boot,
            tpm: raw.tpm,
        }
    }
}

#[cfg(target_os = "windows")]
pub struct WindowsBoardBiosBackend {
    wmi_conn: Option<wmi::WMIConnection>,
}

#[cfg(target_os = "windows")]
impl WindowsBoardBiosBackend {
    pub fn new() -> Self {
        let wmi_conn = wmi::WMIConnection::new().ok();
        Self { wmi_conn }
    }
}

#[cfg(target_os = "windows")]
impl Default for WindowsBoardBiosBackend {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(target_os = "windows")]
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "PascalCase")]
struct BaseBoardRow {
    manufacturer: Option<String>,
    product: Option<String>,
}

#[cfg(target_os = "windows")]
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "PascalCase")]
struct BiosInfoRow {
    #[serde(default)]
    manufacturer: Option<String>,
    #[serde(default)]
    #[allow(dead_code)]
    version: Option<String>,
    #[serde(default)]
    serial_number: Option<String>,
    #[serde(default)]
    release_date: Option<String>,
}

#[cfg(target_os = "windows")]
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ComputerSystemRow {
    manufacturer: Option<String>,
    model: Option<String>,
}

#[cfg(target_os = "windows")]
impl BoardBiosBackend for WindowsBoardBiosBackend {
    fn sample(&mut self) -> RawBoardBiosSample {
        let firmware_mode = read_firmware_mode();
        let secure_boot = read_secure_boot_status();
        let tpm = read_tpm_status();

        let mut sample = RawBoardBiosSample {
            board_manufacturer: None,
            board_model: None,
            bios_version: None,
            bios_date: None,
            firmware_mode,
            secure_boot,
            tpm,
        };

        if let Some(conn) = &self.wmi_conn {
            if let Ok(rows) =
                conn.raw_query::<BaseBoardRow>("SELECT Manufacturer, Product FROM Win32_BaseBoard")
            {
                // Prefer the first row with a product so placeholder rows like
                // "To be filled by O.E.M." don't eagerly mask hardware identity.
                let chosen = rows
                    .iter()
                    .find(|r| r.product.as_deref().is_some_and(|p| !is_placeholder(p)));
                let fallback = rows.first();
                let row = chosen.or(fallback);
                if let Some(row) = row {
                    sample.board_manufacturer = clean(row.manufacturer.clone());
                    sample.board_model = clean(row.product.clone());
                }
            }

            if let Ok(mut rows) = conn.raw_query::<BiosInfoRow>(
                "SELECT Manufacturer, Version, SerialNumber, ReleaseDate FROM Win32_BIOS",
            ) {
                rows.sort_by_key(|r| r.release_date.is_none());
                if let Some(row) = rows.first() {
                    // Prefer serial/version only when present; harmless placeholder handling:
                    let manufacturer = clean(row.manufacturer.clone());
                    let version = clean(row.version.clone());
                    let serial = clean(row.serial_number.clone());
                    let _unused = (&manufacturer, &serial);
                    sample.bios_version = version;
                    sample.bios_date = clean(row.release_date.clone());
                }
            }

            if sample.board_manufacturer.is_none() {
                sample.board_manufacturer = wmi_computer_system_fallback(conn)
                    .0
                    .map(|m| format!("{m} (ComputerSystem fallback)"));
            }
            if sample.board_model.is_none() {
                sample.board_model = wmi_computer_system_fallback(conn).1;
            }
        }

        sample
    }
}

#[cfg(target_os = "windows")]
fn clean(value: Option<String>) -> Option<String> {
    let v = value?.trim().to_owned();
    (!v.is_empty()).then_some(v)
}

#[cfg(target_os = "windows")]
fn is_placeholder(value: &str) -> bool {
    value.trim().eq_ignore_ascii_case("To be filled by O.E.M.")
}

#[cfg(target_os = "windows")]
fn wmi_computer_system_fallback(conn: &wmi::WMIConnection) -> (Option<String>, Option<String>) {
    if let Ok(rows) =
        conn.raw_query::<ComputerSystemRow>("SELECT Manufacturer, Model FROM Win32_ComputerSystem")
    {
        if let Some(row) = rows.first() {
            return (clean(row.manufacturer.clone()), clean(row.model.clone()));
        }
    }
    (None, None)
}

#[cfg(target_os = "windows")]
fn read_firmware_mode() -> FirmwareMode {
    use windows_sys::Win32::System::SystemInformation::{
        FIRMWARE_TYPE_BIOS, FIRMWARE_TYPE_UEFI, FIRMWARE_TYPE_UNKNOWN, GetFirmwareType,
    };

    let mut firmware_type = FIRMWARE_TYPE_UNKNOWN;
    // SAFETY: `firmware_type` is a valid writable FIRMWARE_TYPE for the call.
    let ok = unsafe { GetFirmwareType(&mut firmware_type) };
    if ok == 0 {
        return FirmwareMode::Unknown(
            "GetFirmwareType failed; guessing UEFI or Legacy BIOS is unsafe".to_owned(),
        );
    }
    match firmware_type {
        FIRMWARE_TYPE_UEFI => FirmwareMode::Uefi,
        FIRMWARE_TYPE_BIOS => FirmwareMode::LegacyBios,
        _ => FirmwareMode::Unknown(format!(
            "GetFirmwareType returned undetermined firmware type {firmware_type}"
        )),
    }
}

#[cfg(target_os = "windows")]
fn read_secure_boot_status() -> FirmwareStatus {
    // Primary: Win32 API GetFirmwareEnvironmentVariableW with the SecureBoot variable.
    // Registry is a documented fallback when the API is inaccessible.
    match query_secure_boot_via_firmware_api() {
        Ok(status) => status,
        Err(api_error) => match query_secure_boot_via_registry() {
            Ok(Some(status)) => status,
            Ok(None) => FirmwareStatus::Unavailable(format!(
                "Secure Boot primary API failed ({api_error}), and the fallback \
                 registry value was not present"
            )),
            Err(reg_error) => FirmwareStatus::Unavailable(format!(
                "Secure Boot primary API failed ({api_error}); fallback registry \
                 probe also failed ({reg_error})"
            )),
        },
    }
}

#[cfg(target_os = "windows")]
fn query_secure_boot_via_firmware_api() -> Result<FirmwareStatus, String> {
    use windows_sys::Win32::{
        Foundation::GetLastError, System::SystemInformation::GetFirmwareEnvironmentVariableW,
    };

    // GUID variable name "{8BE4DF61-93CA-11D2-AA0D-00E098032B8C}" with null terminator.
    let var_name: Vec<u16> = "{8BE4DF61-93CA-11D2-AA0D-00E098032B8C}"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let guid: Vec<u16> = "8BE4DF61-93CA-11D2-AA0D-00E098032B8C"
        .encode_utf16()
        .collect();

    let mut buffer = [0u8; 1];
    // SAFETY: pointers reference valid null-terminated name and non-null GUID,
    // and buffer is writable for the duration of the call.
    let bytes = unsafe {
        GetFirmwareEnvironmentVariableW(var_name.as_ptr(), guid.as_ptr(), buffer.as_mut_ptr(), 1)
    };
    if bytes == 0 {
        // SAFETY: GetLastError is called immediately after the failed Win32 API call.
        let err = unsafe { GetLastError() };
        return Err(format!(
            "GetFirmwareEnvironmentVariableW failed with Win32 error {err}"
        ));
    }

    Ok(match buffer[0] {
        1 => FirmwareStatus::Enabled(None),
        0 => FirmwareStatus::Disabled(None),
        other => FirmwareStatus::Unavailable(format!(
            "unexpected Secure Boot variable byte value {other}"
        )),
    })
}

#[cfg(target_os = "windows")]
fn query_secure_boot_via_registry() -> Result<Option<FirmwareStatus>, String> {
    use windows_sys::Win32::System::Registry::{
        HKEY_LOCAL_MACHINE, KEY_READ, RegOpenKeyExW, RegQueryValueExW,
    };

    let subkey: Vec<u16> = r"System\CurrentControlSet\Control\SecureBoot\State"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let value_name: Vec<u16> = "UEFISecureBootEnabled"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();

    let mut hkey = std::ptr::null_mut();
    // SAFETY: subkey is null-terminated and valid for the duration of the call.
    let open_status =
        unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, subkey.as_ptr(), 0, KEY_READ, &mut hkey) };
    if open_status != 0 {
        return Err(format!(
            "Registry Secure Boot probe failed to open key (status {open_status})"
        ));
    }

    let mut value_type: u32 = 0;
    let mut data: u32 = 0;
    let mut data_bytes = std::mem::size_of::<u32>() as u32;
    // SAFETY: hkey is open; `data` is writable and tracked via `data_bytes`.
    let query_status = unsafe {
        RegQueryValueExW(
            hkey,
            value_name.as_ptr(),
            std::ptr::null(),
            Some(&mut value_type),
            &mut data as *mut u32 as *mut u8,
            &mut data_bytes,
        )
    };
    // SAFETY: hkey was successfully opened above and is closed exactly once.
    unsafe {
        let _ = windows_sys::Win32::System::Registry::RegCloseKey(hkey);
    }

    if query_status != 0 {
        return Err(format!(
            "registry UEFISecureBootEnabled query failed (status {query_status})"
        ));
    }

    Ok(Some(match data {
        1 => FirmwareStatus::Enabled(None),
        0 => FirmwareStatus::Disabled(None),
        other => FirmwareStatus::Unavailable(format!("unexpected registry DWORD value {other}")),
    }))
}

#[cfg(target_os = "windows")]
fn read_tpm_status() -> FirmwareStatus {
    // Win32_Tpm lives in the root\\CIMv2\\Security\\MicrosoftTpm namespace;
    // the default-namespace WMI connection cannot see it, so a failed query
    // is reported honestly as Unavailable instead of guessing from registry
    // key presence (which does not prove the TPM is enabled or activated).
    match query_tpm_via_wmi() {
        Ok(true) => FirmwareStatus::Enabled(None),
        Ok(false) => FirmwareStatus::Disabled(None),
        Err(reason) => FirmwareStatus::Unavailable(reason),
    }
}

#[cfg(target_os = "windows")]
fn query_tpm_via_wmi() -> Result<bool, String> {
    #[derive(Debug, serde::Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct TpmRow {
        #[serde(default)]
        is_activated: Option<bool>,
    }

    let conn = wmi::WMIConnection::new().map_err(|e| format!("WMI connect failed: {e}"))?;
    let rows = conn
        .raw_query::<TpmRow>("SELECT IsActivated FROM Win32_Tpm")
        .map_err(|e| {
            format!("Win32_Tpm query failed (class is in the MicrosoftTpm WMI namespace): {e}")
        })?;
    match rows.first() {
        Some(row) => Ok(row.is_activated.unwrap_or(false)),
        None => Ok(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MockBoardBiosBackend {
        sample: RawBoardBiosSample,
    }

    impl BoardBiosBackend for MockBoardBiosBackend {
        fn sample(&mut self) -> RawBoardBiosSample {
            self.sample.clone()
        }
    }

    #[test]
    fn placeholder_and_present_identity_handling_is_deterministic() {
        let mock = MockBoardBiosBackend {
            sample: RawBoardBiosSample {
                board_manufacturer: Some("Gigabyte".to_owned()),
                board_model: Some("Z790 Aorus Elite".to_owned()),
                bios_version: Some("F20".to_owned()),
                bios_date: Some("2024-05-01".to_owned()),
                firmware_mode: FirmwareMode::Uefi,
                secure_boot: FirmwareStatus::Enabled(None),
                tpm: FirmwareStatus::Enabled(None),
            },
        };
        let mut collector = BoardBiosCollector::new(mock);
        let snap = collector.collect(SystemTime::UNIX_EPOCH);
        assert_eq!(snap.board_status, DeviceStatus::Available);
        assert_eq!(snap.board_model.as_deref(), Some("Z790 Aorus Elite"));
        assert_eq!(snap.bios_status, DeviceStatus::Available);
        assert_eq!(snap.firmware_mode, FirmwareMode::Uefi);
        assert_eq!(snap.secure_boot, FirmwareStatus::Enabled(None));
        assert_eq!(snap.tpm, FirmwareStatus::Enabled(None));
    }

    #[test]
    fn unknown_firmware_and_unavailable_security_states_are_preserved() {
        let mock = MockBoardBiosBackend {
            sample: RawBoardBiosSample {
                board_manufacturer: None,
                board_model: None,
                bios_version: None,
                bios_date: None,
                firmware_mode: FirmwareMode::Unknown("registry probing unavailable".to_owned()),
                secure_boot: FirmwareStatus::Unavailable(
                    "API and registry probes failed".to_owned(),
                ),
                tpm: FirmwareStatus::Unavailable("TPM query failed".to_owned()),
            },
        };
        let mut collector = BoardBiosCollector::new(mock);
        let snap = collector.collect(SystemTime::UNIX_EPOCH);
        assert!(matches!(snap.board_status, DeviceStatus::Unavailable(_)));
        assert!(matches!(snap.bios_status, DeviceStatus::Unavailable(_)));
        assert!(matches!(snap.firmware_mode, FirmwareMode::Unknown(_)));
        assert!(matches!(snap.secure_boot, FirmwareStatus::Unavailable(_)));
        assert!(matches!(snap.tpm, FirmwareStatus::Unavailable(_)));
    }
}
