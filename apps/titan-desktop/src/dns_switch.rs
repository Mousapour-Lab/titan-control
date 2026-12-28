//! Automatic DNS switch decision (ticket 17, pure part).
//!
//! Decides when the in-game link is bad enough to change resolver, and which
//! resolver to use. No DNS setting is changed here. Applying the change is a
//! separate Windows-only step that needs owner approval.

/// Thresholds for a "bad" in-game link.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    pub max_ping_ms: f64,
    pub max_jitter_ms: f64,
    pub max_loss_pct: f64,
}

/// Behaviour knobs for switching.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Policy {
    pub enabled: bool,
    /// Consecutive bad samples required before a switch (hysteresis).
    pub bad_samples_required: u32,
    /// Minimum time after a switch before another switch is allowed.
    pub cooldown_ms: u64,
    /// A candidate must beat the current score by at least this much.
    pub min_score_gain: f64,
}

/// One live measurement of the in-game link.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Health {
    /// `None` means no reply arrived in this sample.
    pub ping_ms: Option<f64>,
    pub jitter_ms: f64,
    pub loss_pct: f64,
}

/// A resolver from the benchmark list with its score (lower is better).
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub name: String,
    pub score: f64,
}

/// Everything the decision needs about the current moment.
#[derive(Debug, Clone, PartialEq)]
pub struct Input<'a> {
    pub health: Health,
    pub current: &'a str,
    pub current_score: f64,
    pub candidates: &'a [Candidate],
    pub now_ms: u64,
}

/// Mutable state carried between samples.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct State {
    pub consecutive_bad: u32,
    pub cooldown_until_ms: u64,
}

/// Outcome of one decision.
#[derive(Debug, Clone, PartialEq)]
pub enum Decision {
    Stay,
    Switch(String),
}

/// True when the sample breaks any limit. A missing reply is bad.
pub fn is_degraded(health: &Health, limits: &Limits) -> bool {
    let ping_bad = match health.ping_ms {
        None => true,
        Some(ping) => ping > limits.max_ping_ms,
    };
    ping_bad || health.jitter_ms > limits.max_jitter_ms || health.loss_pct > limits.max_loss_pct
}

/// Update `state` with this sample and decide whether to switch resolver.
pub fn decide(state: &mut State, policy: &Policy, limits: &Limits, input: &Input) -> Decision {
    if !policy.enabled {
        state.consecutive_bad = 0;
        return Decision::Stay;
    }
    if !is_degraded(&input.health, limits) {
        state.consecutive_bad = 0;
        return Decision::Stay;
    }
    state.consecutive_bad = state.consecutive_bad.saturating_add(1);
    if input.now_ms < state.cooldown_until_ms || state.consecutive_bad < policy.bad_samples_required
    {
        return Decision::Stay;
    }
    let best = input
        .candidates
        .iter()
        .filter(|candidate| candidate.name != input.current)
        .min_by(|a, b| a.score.total_cmp(&b.score));
    match best {
        Some(candidate) if input.current_score - candidate.score >= policy.min_score_gain => {
            state.consecutive_bad = 0;
            state.cooldown_until_ms = input.now_ms + policy.cooldown_ms;
            Decision::Switch(candidate.name.clone())
        }
        _ => Decision::Stay,
    }
}

/// Resolver to restore after the game ends. `None` when nothing to restore.
pub fn restore_target(original: &str, current: &str, game_running: bool) -> Option<String> {
    if game_running || original == current {
        None
    } else {
        Some(original.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: Limits = Limits {
        max_ping_ms: 80.0,
        max_jitter_ms: 15.0,
        max_loss_pct: 3.0,
    };

    const POLICY: Policy = Policy {
        enabled: true,
        bad_samples_required: 3,
        cooldown_ms: 60_000,
        min_score_gain: 10.0,
    };

    fn good() -> Health {
        Health {
            ping_ms: Some(30.0),
            jitter_ms: 2.0,
            loss_pct: 0.0,
        }
    }

    fn bad() -> Health {
        Health {
            ping_ms: Some(200.0),
            jitter_ms: 2.0,
            loss_pct: 0.0,
        }
    }

    fn candidates() -> Vec<Candidate> {
        vec![
            Candidate {
                name: "cloudflare".to_owned(),
                score: 20.0,
            },
            Candidate {
                name: "quad9".to_owned(),
                score: 35.0,
            },
            Candidate {
                name: "google".to_owned(),
                score: 50.0,
            },
        ]
    }

    fn input(health: Health, now_ms: u64, list: &[Candidate]) -> Input<'_> {
        Input {
            health,
            current: "current-dns",
            current_score: 90.0,
            candidates: list,
            now_ms,
        }
    }

    #[test]
    fn healthy_sample_is_not_degraded() {
        assert!(!is_degraded(&good(), &LIMITS));
    }

    #[test]
    fn ping_jitter_or_loss_over_limit_is_degraded() {
        assert!(is_degraded(&bad(), &LIMITS));
        assert!(is_degraded(
            &Health {
                jitter_ms: 16.0,
                ..good()
            },
            &LIMITS
        ));
        assert!(is_degraded(
            &Health {
                loss_pct: 4.0,
                ..good()
            },
            &LIMITS
        ));
    }

    #[test]
    fn missing_reply_counts_as_degraded() {
        let health = Health {
            ping_ms: None,
            ..good()
        };
        assert!(is_degraded(&health, &LIMITS));
    }

    #[test]
    fn two_bad_samples_do_not_switch_yet() {
        let list = candidates();
        let mut state = State::default();
        assert_eq!(
            decide(&mut state, &POLICY, &LIMITS, &input(bad(), 0, &list)),
            Decision::Stay
        );
        assert_eq!(
            decide(&mut state, &POLICY, &LIMITS, &input(bad(), 1, &list)),
            Decision::Stay
        );
    }

    #[test]
    fn third_consecutive_bad_sample_switches_to_the_best_candidate() {
        let list = candidates();
        let mut state = State::default();
        for t in 0..2 {
            decide(&mut state, &POLICY, &LIMITS, &input(bad(), t, &list));
        }
        assert_eq!(
            decide(&mut state, &POLICY, &LIMITS, &input(bad(), 2, &list)),
            Decision::Switch("cloudflare".to_owned())
        );
    }

    #[test]
    fn a_good_sample_resets_the_bad_streak() {
        let list = candidates();
        let mut state = State::default();
        decide(&mut state, &POLICY, &LIMITS, &input(bad(), 0, &list));
        decide(&mut state, &POLICY, &LIMITS, &input(bad(), 1, &list));
        decide(&mut state, &POLICY, &LIMITS, &input(good(), 2, &list));
        assert_eq!(state.consecutive_bad, 0);
        assert_eq!(
            decide(&mut state, &POLICY, &LIMITS, &input(bad(), 3, &list)),
            Decision::Stay
        );
    }

    #[test]
    fn cooldown_blocks_a_second_switch() {
        let list = candidates();
        let mut state = State::default();
        for t in 0..3 {
            decide(&mut state, &POLICY, &LIMITS, &input(bad(), t, &list));
        }
        // Still inside the cooldown window: no switch even with a long streak.
        for t in 3..6 {
            assert_eq!(
                decide(&mut state, &POLICY, &LIMITS, &input(bad(), t, &list)),
                Decision::Stay
            );
        }
    }

    #[test]
    fn candidate_must_beat_current_score_by_the_minimum_gain() {
        // Best candidate scores 85, current 90: gain 5 < required 10.
        let list = vec![Candidate {
            name: "close".to_owned(),
            score: 85.0,
        }];
        let mut state = State::default();
        for t in 0..3 {
            assert_eq!(
                decide(&mut state, &POLICY, &LIMITS, &input(bad(), t, &list)),
                Decision::Stay
            );
        }
    }

    #[test]
    fn never_switches_to_the_current_resolver() {
        let list = vec![Candidate {
            name: "current-dns".to_owned(),
            score: 1.0,
        }];
        let mut state = State::default();
        for t in 0..3 {
            assert_eq!(
                decide(&mut state, &POLICY, &LIMITS, &input(bad(), t, &list)),
                Decision::Stay
            );
        }
    }

    #[test]
    fn disabled_policy_never_switches() {
        let off = Policy {
            enabled: false,
            ..POLICY
        };
        let list = candidates();
        let mut state = State::default();
        for t in 0..5 {
            assert_eq!(
                decide(&mut state, &off, &LIMITS, &input(bad(), t, &list)),
                Decision::Stay
            );
        }
    }

    #[test]
    fn restore_returns_original_when_game_ends_on_another_resolver() {
        assert_eq!(
            restore_target("isp", "cloudflare", false),
            Some("isp".to_owned())
        );
    }

    #[test]
    fn restore_does_nothing_while_game_runs_or_already_original() {
        assert_eq!(restore_target("isp", "cloudflare", true), None);
        assert_eq!(restore_target("isp", "isp", false), None);
    }
}
