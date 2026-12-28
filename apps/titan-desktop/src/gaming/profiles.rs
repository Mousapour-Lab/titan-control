use serde::{Deserialize, Serialize};

/// Safe, read-only / application-level sampling preference for a game.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SamplingModePreference {
    Idle,
    Normal,
    Gaming,
}

impl Default for SamplingModePreference {
    fn default() -> Self {
        Self::Gaming
    }
}

/// Per-game TITAN configuration model.
///
/// Scope boundary: contains only safe TITAN application preferences (sampling
/// cadence, planned separate-window overlay preference, DNS profile hint, user
/// notes). Overclocking, driver modification, fan control, DLL injection, and
/// game-file editing are explicitly prohibited and absent from this model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GameProfile {
    pub profile_version: u32,
    pub sampling_mode: SamplingModePreference,
    pub overlay_enabled: bool,
    pub track_sessions: bool,
    pub preferred_dns_profile: Option<String>,
    pub notes: String,
}

impl Default for GameProfile {
    fn default() -> Self {
        Self {
            profile_version: 1,
            sampling_mode: SamplingModePreference::Gaming,
            overlay_enabled: false,
            track_sessions: true,
            preferred_dns_profile: None,
            notes: String::new(),
        }
    }
}

impl GameProfile {
    pub fn validate(&self) -> Result<(), String> {
        if self.profile_version == 0 {
            return Err("profile_version must be >= 1".to_owned());
        }
        if let Some(dns) = &self.preferred_dns_profile {
            if dns.trim().is_empty() {
                return Err("preferred_dns_profile cannot be blank when set".to_owned());
            }
        }
        Ok(())
    }
}
