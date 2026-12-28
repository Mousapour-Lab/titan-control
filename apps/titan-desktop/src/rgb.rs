//! Pure RGB/ARGB effect generator (Ticket 13).
//!
//! Generates deterministic color frames at time `t` for three built-in effects:
//! - Wave
//! - Breathing
//! - TempCycle (mapped to CPU temperature or load)
//!
//! Channel values are guaranteed to stay in `0..=255` (`u8`), and the module
//! integrates with [`ThemeId`] for theme-matched base colors.

use crate::theme::ThemeId;
use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

/// 24-bit RGB color (each channel is strictly within `0..=255`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RgbColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl RgbColor {
    pub const OFF: Self = Self { r: 0, g: 0, b: 0 };

    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    pub fn scale(self, factor: f64) -> Self {
        let f = factor.clamp(0.0, 1.0);
        Self {
            r: (f64::from(self.r) * f).round().clamp(0.0, 255.0) as u8,
            g: (f64::from(self.g) * f).round().clamp(0.0, 255.0) as u8,
            b: (f64::from(self.b) * f).round().clamp(0.0, 255.0) as u8,
        }
    }

    pub fn lerp(self, other: Self, t: f64) -> Self {
        let t = t.clamp(0.0, 1.0);
        let ch = |a: u8, b: u8| -> u8 {
            (f64::from(a) + (f64::from(b) - f64::from(a)) * t)
                .round()
                .clamp(0.0, 255.0) as u8
        };
        Self {
            r: ch(self.r, other.r),
            g: ch(self.g, other.g),
            b: ch(self.b, other.b),
        }
    }
}

/// Supported built-in RGB/ARGB lighting effects (R1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum RgbEffect {
    Wave,
    #[default]
    Breathing,
    TempCycle,
}

/// Persisted RGB settings (R2, R3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RgbConfig {
    pub effect: RgbEffect,
    pub base_color: RgbColor,
    /// Color applied on application exit. `None` turns LEDs off.
    pub exit_color: Option<RgbColor>,
}

impl Default for RgbConfig {
    fn default() -> Self {
        Self {
            effect: RgbEffect::Breathing,
            base_color: theme_base_color(ThemeId::ViceCity),
            exit_color: None,
        }
    }
}

/// Returns the default accent RGB base color matching the active app theme (R4).
pub fn theme_base_color(theme: ThemeId) -> RgbColor {
    match theme {
        ThemeId::ViceCity => RgbColor::new(255, 64, 178),
        ThemeId::Cyberpunk => RgbColor::new(0, 229, 255),
        ThemeId::Tactical => RgbColor::new(242, 194, 48),
    }
}

/// Maps CPU temperature (°C) or load (%) to a color along a cool→warm→hot ramp.
///
/// Boundary handling:
/// - Temperature <= 35°C or load <= 0% → cool blue `(0, 140, 255)`
/// - Temperature >= 85°C or load >= 100% → hot red `(255, 32, 32)`
pub fn rgb_for_temperature_or_load(
    temp_celsius: Option<f64>,
    load_percent: Option<f64>,
) -> RgbColor {
    let temp_norm = temp_celsius
        .filter(|t| t.is_finite())
        .map(|t| ((t - 35.0) / 50.0).clamp(0.0, 1.0));
    let load_norm = load_percent
        .filter(|l| l.is_finite())
        .map(|l| (l / 100.0).clamp(0.0, 1.0));

    let norm = match (temp_norm, load_norm) {
        (Some(t), Some(l)) => t.max(l),
        (Some(t), None) => t,
        (None, Some(l)) => l,
        (None, None) => 0.0,
    };

    let cool = RgbColor::new(0, 140, 255);
    let mid = RgbColor::new(255, 190, 30);
    let hot = RgbColor::new(255, 32, 32);

    if norm < 0.5 {
        cool.lerp(mid, norm * 2.0)
    } else {
        mid.lerp(hot, (norm - 0.5) * 2.0)
    }
}

/// Pure function that renders one animation frame for `led_count` LEDs at `time_secs`.
pub fn render_effect_frame(
    effect: RgbEffect,
    base_color: RgbColor,
    led_count: usize,
    time_secs: f64,
    temp_celsius: Option<f64>,
    load_percent: Option<f64>,
) -> Vec<RgbColor> {
    if led_count == 0 {
        return Vec::new();
    }
    let t = if time_secs.is_finite() {
        time_secs
    } else {
        0.0
    };

    match effect {
        RgbEffect::Wave => (0..led_count)
            .map(|i| {
                let phase = (i as f64 / led_count as f64) * 2.0 * PI + t * 2.0;
                let intensity = 0.25 + 0.75 * (0.5 + 0.5 * phase.sin());
                base_color.scale(intensity)
            })
            .collect(),
        RgbEffect::Breathing => {
            let intensity = 0.15 + 0.85 * (0.5 + 0.5 * (t * 1.5).sin());
            vec![base_color.scale(intensity); led_count]
        }
        RgbEffect::TempCycle => {
            let target = rgb_for_temperature_or_load(temp_celsius, load_percent);
            let pulse = 0.7 + 0.3 * (0.5 + 0.5 * (t * 1.2).sin());
            vec![target.scale(pulse); led_count]
        }
    }
}

/// Returns the shutdown frame applied when TITAN Control exits (R3).
pub fn exit_frame(config: &RgbConfig, led_count: usize) -> Vec<RgbColor> {
    vec![config.exit_color.unwrap_or(RgbColor::OFF); led_count]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_frames_for_all_effects_with_valid_channels() {
        let base = RgbColor::new(120, 200, 255);
        for effect in [RgbEffect::Wave, RgbEffect::Breathing, RgbEffect::TempCycle] {
            let frame = render_effect_frame(effect, base, 8, 1.25, Some(55.0), Some(40.0));
            assert_eq!(frame.len(), 8);
            // Wave varies across LEDs when count > 1; all channels are u8 (0..=255).
            for c in &frame {
                let _ = (c.r, c.g, c.b);
            }
        }
    }

    #[test]
    fn wave_varies_across_leds_at_fixed_time() {
        let base = RgbColor::new(200, 100, 50);
        let frame = render_effect_frame(RgbEffect::Wave, base, 6, 0.0, None, None);
        assert!(frame.iter().any(|c| *c != frame[0]));
    }

    #[test]
    fn maps_temperature_and_load_boundaries() {
        let cold = rgb_for_temperature_or_load(Some(20.0), Some(0.0));
        let hot = rgb_for_temperature_or_load(Some(100.0), Some(0.0));
        let max_load = rgb_for_temperature_or_load(Some(30.0), Some(120.0));

        assert_eq!(cold, RgbColor::new(0, 140, 255));
        assert_eq!(hot, RgbColor::new(255, 32, 32));
        assert_eq!(max_load, RgbColor::new(255, 32, 32));
    }

    #[test]
    fn exit_frame_defaults_to_off() {
        let cfg = RgbConfig::default();
        assert_eq!(exit_frame(&cfg, 4), vec![RgbColor::OFF; 4]);

        let cfg_with_default = RgbConfig {
            exit_color: Some(RgbColor::new(10, 20, 30)),
            ..cfg
        };
        assert_eq!(
            exit_frame(&cfg_with_default, 4),
            vec![RgbColor::new(10, 20, 30); 4]
        );
    }

    #[test]
    fn theme_base_colors_match_all_themes() {
        for theme in ThemeId::ALL {
            let color = theme_base_color(theme);
            assert!(color.r > 0 || color.g > 0 || color.b > 0);
        }
    }
}
