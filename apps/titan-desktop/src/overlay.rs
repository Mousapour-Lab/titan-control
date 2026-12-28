//! FPS overlay logic (ticket 07, pure part).
//!
//! Frame-time statistics and the overlay mode decision. No ETW session, no
//! window and no injection happen here. Those are Windows-only steps that
//! use these functions.

/// Statistics derived from frame times in milliseconds.
#[derive(Debug, Clone, PartialEq)]
pub struct FpsStats {
    pub average_fps: f64,
    pub one_percent_low_fps: f64,
    pub average_frametime_ms: f64,
}

/// How the overlay is shown for the current game.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayMode {
    Disabled,
    /// ETW frame data drawn on a transparent topmost window. No code injection.
    EtwWindow,
    /// Code injection. Only for unprotected games with explicit user approval.
    Injection,
}

/// Result of anti-cheat detection for a game.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AntiCheat {
    Detected,
    NotDetected,
    Unknown,
}

/// Inputs to the overlay mode decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GameContext {
    pub overlay_enabled: bool,
    pub anti_cheat: AntiCheat,
    pub injection_approved: bool,
}

/// Compute FPS statistics. Invalid samples (non-finite or not positive) are
/// ignored. Returns `None` when no valid sample remains.
pub fn fps_stats(frame_times_ms: &[f64]) -> Option<FpsStats> {
    let mut valid: Vec<f64> = frame_times_ms
        .iter()
        .copied()
        .filter(|t| t.is_finite() && *t > 0.0)
        .collect();
    if valid.is_empty() {
        return None;
    }
    let count = valid.len();
    let mean = valid.iter().sum::<f64>() / count as f64;
    // Slowest frames first; the 1 % low uses at least one frame.
    valid.sort_by(|a, b| b.total_cmp(a));
    let slow_count = count.div_ceil(100).max(1);
    let slow_mean = valid[..slow_count].iter().sum::<f64>() / slow_count as f64;
    Some(FpsStats {
        average_fps: 1000.0 / mean,
        one_percent_low_fps: 1000.0 / slow_mean,
        average_frametime_ms: mean,
    })
}

/// Choose the overlay mode.
///
/// Rules, in order:
/// 1. Overlay disabled -> `Disabled`.
/// 2. Anti-cheat detected or unknown -> `EtwWindow` (never inject).
/// 3. Not protected and the user approved injection -> `Injection`.
/// 4. Otherwise -> `EtwWindow`.
pub fn choose_mode(context: &GameContext) -> OverlayMode {
    if !context.overlay_enabled {
        return OverlayMode::Disabled;
    }
    match context.anti_cheat {
        AntiCheat::Detected | AntiCheat::Unknown => OverlayMode::EtwWindow,
        AntiCheat::NotDetected if context.injection_approved => OverlayMode::Injection,
        AntiCheat::NotDetected => OverlayMode::EtwWindow,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_close(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-6,
            "expected {expected}, got {actual}"
        );
    }

    fn context(enabled: bool, anti_cheat: AntiCheat, approved: bool) -> GameContext {
        GameContext {
            overlay_enabled: enabled,
            anti_cheat,
            injection_approved: approved,
        }
    }

    #[test]
    fn fps_stats_is_none_without_samples() {
        assert_eq!(fps_stats(&[]), None);
    }

    #[test]
    fn fps_stats_derives_average_from_constant_frame_times() {
        let stats = fps_stats(&[10.0, 10.0, 10.0]).expect("samples");
        assert_close(stats.average_frametime_ms, 10.0);
        assert_close(stats.average_fps, 100.0);
        assert_close(stats.one_percent_low_fps, 100.0);
    }

    #[test]
    fn one_percent_low_uses_the_slowest_one_percent_of_frames() {
        // 99 frames at 10 ms and one at 100 ms: the slowest 1 % is the 100 ms frame.
        let mut times = vec![10.0; 99];
        times.push(100.0);
        let stats = fps_stats(&times).expect("samples");
        assert_close(stats.one_percent_low_fps, 10.0);
    }

    #[test]
    fn fps_stats_ignores_invalid_samples() {
        let stats = fps_stats(&[10.0, 0.0, -5.0, f64::NAN, 10.0]).expect("valid samples");
        assert_close(stats.average_frametime_ms, 10.0);
    }

    #[test]
    fn fps_stats_is_none_when_every_sample_is_invalid() {
        assert_eq!(fps_stats(&[0.0, -1.0, f64::INFINITY]), None);
    }

    #[test]
    fn overlay_disabled_wins_over_every_other_rule() {
        let mode = choose_mode(&context(false, AntiCheat::NotDetected, true));
        assert_eq!(mode, OverlayMode::Disabled);
    }

    #[test]
    fn detected_anti_cheat_never_injects_even_when_approved() {
        let mode = choose_mode(&context(true, AntiCheat::Detected, true));
        assert_eq!(mode, OverlayMode::EtwWindow);
    }

    #[test]
    fn unknown_anti_cheat_never_injects_even_when_approved() {
        let mode = choose_mode(&context(true, AntiCheat::Unknown, true));
        assert_eq!(mode, OverlayMode::EtwWindow);
    }

    #[test]
    fn unprotected_and_approved_game_gets_injection() {
        let mode = choose_mode(&context(true, AntiCheat::NotDetected, true));
        assert_eq!(mode, OverlayMode::Injection);
    }

    #[test]
    fn unprotected_but_not_approved_game_stays_on_etw_window() {
        let mode = choose_mode(&context(true, AntiCheat::NotDetected, false));
        assert_eq!(mode, OverlayMode::EtwWindow);
    }
}
