//! Central theme identity for TITAN Control.
//!
//! The visual tokens themselves live in the Slint `ThemeTokens` global in
//! `ui/main.slint` (the single source used by every component). This module
//! owns the *identity* of the three themes — parsing, persistence values,
//! display names and the Rust-side mirror of the key tokens — so that:
//!
//! * the persisted `settings.toml` value is validated in one place,
//! * unknown/legacy values fall back to the safe default instead of failing,
//! * unit tests can assert that the Rust tokens and the Slint tokens agree
//!   (see `rust_tokens_are_present_in_the_slint_theme_global`).

/// The three supported global themes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ThemeId {
    /// Deep purple / neon pink / cyan, cinematic dark glass (default).
    ViceCity,
    /// Charcoal/black industrial theme with electric cyan and magenta.
    Cyberpunk,
    /// Graphite tactical theme with yellow accent. Inspired by tactical UIs
    /// only — no third-party artwork, logos or icons are used.
    Tactical,
}

impl Default for ThemeId {
    fn default() -> Self {
        Self::ViceCity
    }
}

impl ThemeId {
    /// All themes, in UI order. The index in this slice is the Slint id.
    pub const ALL: [Self; 3] = [Self::ViceCity, Self::Cyberpunk, Self::Tactical];

    /// Parses a persisted value. Unknown values (including legacy files
    /// written before the theme setting existed) fall back to the safe
    /// default rather than producing an error.
    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "cyberpunk" | "cyber-punk" | "2" => Self::Cyberpunk,
            "tactical" | "rainbow-six-siege-tactical" | "rainbow6" | "siege" | "r6" | "3" => {
                Self::Tactical
            }
            // "vice-city" and every unknown value land on the safe default.
            _ => Self::ViceCity,
        }
    }

    /// Slint-side identifier used by `ThemeTokens.theme-id`.
    pub const fn id(self) -> i32 {
        match self {
            Self::ViceCity => 0,
            Self::Cyberpunk => 1,
            Self::Tactical => 2,
        }
    }

    /// Inverse of [`Self::id`]; unknown ids fall back to the default theme.
    pub fn from_id(id: i32) -> Self {
        match id {
            1 => Self::Cyberpunk,
            2 => Self::Tactical,
            _ => Self::ViceCity,
        }
    }

    /// Stable persisted value written to `settings.toml`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ViceCity => "vice-city",
            Self::Cyberpunk => "cyberpunk",
            Self::Tactical => "tactical",
        }
    }

    /// Human-readable name shown in the header and the Settings picker.
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::ViceCity => "Vice City",
            Self::Cyberpunk => "Cyberpunk",
            Self::Tactical => "Tactical",
        }
    }

    /// One-line description shown under the theme picker card.
    pub const fn description(self) -> &'static str {
        match self {
            Self::ViceCity => "Deep purple, neon pink and cyan. Cinematic glass.",
            Self::Cyberpunk => "Charcoal industrial UI, electric cyan and magenta.",
            Self::Tactical => "Graphite and tactical yellow. Minimal, no neon.",
        }
    }

    /// Rust mirror of the key `ThemeTokens` values defined in `main.slint`.
    /// Kept to the load-bearing tokens; the Slint global remains authoritative
    /// for rendering and a unit test guards against drift.
    pub const fn tokens(self) -> ThemeTokens {
        match self {
            Self::ViceCity => ThemeTokens {
                background: "#0b0b16",
                sidebar: "#12122a",
                card: "#1a1a35",
                border: "#2d2d5a",
                accent: "#ff2d95",
                accent_secondary: "#00e5ff",
                text: "#ffffff",
                text_secondary: "#c9c9e3",
                success: "#2ee6a8",
                warning: "#ffc857",
                danger: "#ff5470",
            },
            Self::Cyberpunk => ThemeTokens {
                background: "#0a0a0c",
                sidebar: "#0e0e11",
                card: "#17171c",
                border: "#2b2b33",
                accent: "#00e5ff",
                accent_secondary: "#ff2e88",
                text: "#f2f2f5",
                text_secondary: "#b9b9c4",
                success: "#00e6a8",
                warning: "#ffc400",
                danger: "#ff3b5c",
            },
            Self::Tactical => ThemeTokens {
                background: "#14161a",
                sidebar: "#1b1e24",
                card: "#1f2229",
                border: "#343b47",
                accent: "#eab308",
                accent_secondary: "#e5e7eb",
                text: "#f4f4f5",
                text_secondary: "#c9ccd3",
                success: "#4caf7d",
                warning: "#eab308",
                danger: "#d64545",
            },
        }
    }
}

/// Mirror of the load-bearing design tokens (hex strings, lower-case).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThemeTokens {
    pub background: &'static str,
    pub sidebar: &'static str,
    pub card: &'static str,
    pub border: &'static str,
    pub accent: &'static str,
    pub accent_secondary: &'static str,
    pub text: &'static str,
    pub text_secondary: &'static str,
    pub success: &'static str,
    pub warning: &'static str,
    pub danger: &'static str,
}

impl ThemeTokens {
    /// Every mirrored hex value, for parity checks against the Slint source.
    pub const fn all_hex(self) -> [&'static str; 11] {
        [
            self.background,
            self.sidebar,
            self.card,
            self.border,
            self.accent,
            self.accent_secondary,
            self.text,
            self.text_secondary,
            self.success,
            self.warning,
            self.danger,
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_theme_is_vice_city() {
        assert_eq!(ThemeId::default(), ThemeId::ViceCity);
        assert_eq!(ThemeId::parse("vice-city"), ThemeId::ViceCity);
    }

    #[test]
    fn parse_accepts_all_persisted_values_and_aliases() {
        assert_eq!(ThemeId::parse("vice-city"), ThemeId::ViceCity);
        assert_eq!(ThemeId::parse("cyberpunk"), ThemeId::Cyberpunk);
        assert_eq!(ThemeId::parse(" CYBERPUNK "), ThemeId::Cyberpunk);
        assert_eq!(ThemeId::parse("tactical"), ThemeId::Tactical);
        assert_eq!(
            ThemeId::parse("rainbow-six-siege-tactical"),
            ThemeId::Tactical
        );
    }

    #[test]
    fn parse_falls_back_to_the_safe_default_for_unknown_values() {
        assert_eq!(ThemeId::parse(""), ThemeId::ViceCity);
        assert_eq!(ThemeId::parse("neon-unicorn"), ThemeId::ViceCity);
        assert_eq!(ThemeId::parse("999"), ThemeId::ViceCity);
    }

    #[test]
    fn ids_round_trip_and_unknown_ids_fall_back() {
        for theme in ThemeId::ALL {
            assert_eq!(ThemeId::from_id(theme.id()), theme);
            assert_eq!(ThemeId::parse(theme.as_str()), theme);
        }
        assert_eq!(ThemeId::from_id(-1), ThemeId::ViceCity);
        assert_eq!(ThemeId::from_id(99), ThemeId::ViceCity);
    }

    #[test]
    fn themes_have_distinct_backgrounds_and_accents() {
        let themes: Vec<ThemeTokens> = ThemeId::ALL.iter().map(|t| t.tokens()).collect();
        for (index, left) in themes.iter().enumerate() {
            for right in &themes[index + 1..] {
                assert_ne!(left.background, right.background);
                assert_ne!(left.accent, right.accent);
                assert_ne!(left.sidebar, right.sidebar);
            }
        }
        // Tactical keeps the yellow accent identity and no pink/cyan neon.
        let tactical = ThemeId::Tactical.tokens();
        assert_eq!(tactical.accent, "#eab308");
        assert_ne!(tactical.accent, "#ff2d95");
        assert_ne!(tactical.accent, "#00e5ff");
    }

    #[test]
    fn rust_tokens_are_present_in_the_slint_theme_global() {
        // Guards the documented mirror: if a token changes in Slint without
        // updating theme.rs (or vice versa), this test fails.
        let slint = include_str!("../ui/main.slint").to_ascii_lowercase();
        for theme in ThemeId::ALL {
            for hex in theme.tokens().all_hex() {
                let hex = hex.to_ascii_lowercase();
                assert!(
                    slint.contains(&hex),
                    "token {hex} of {} is missing from ui/main.slint",
                    theme.display_name()
                );
            }
        }
    }
}
