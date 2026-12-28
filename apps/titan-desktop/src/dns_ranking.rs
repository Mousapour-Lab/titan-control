//! DNS benchmark scoring (ticket 14).
//!
//! Pure functions only: no sockets, no clock, no OS calls. The benchmark
//! runner feeds per-query round-trip results (`None` = lost query) into
//! these functions, which turn them into metrics, pass/fail decisions and a
//! deterministic ranking.

/// Aggregated metrics for one DNS server.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DnsMetrics {
    /// Mean round-trip time of successful queries, in milliseconds.
    pub mean_ms: f64,
    /// Mean absolute difference between consecutive successful RTTs, in ms.
    pub jitter_ms: f64,
    /// Percentage of queries that got no answer (0.0 ..= 100.0).
    pub loss_pct: f64,
}

/// Acceptance thresholds. A server must stay at or below every limit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Thresholds {
    pub max_mean_ms: f64,
    pub max_jitter_ms: f64,
    pub max_loss_pct: f64,
}

/// Summarise raw query results. Returns `None` when there were no queries.
///
/// If every query was lost, the mean and jitter are `f64::INFINITY` and the
/// loss is 100 %, so such a server can never pass.
pub fn summarize(samples: &[Option<f64>]) -> Option<DnsMetrics> {
    if samples.is_empty() {
        return None;
    }
    let successes: Vec<f64> = samples.iter().flatten().copied().collect();
    let lost = samples.len() - successes.len();
    let loss_pct = lost as f64 * 100.0 / samples.len() as f64;
    if successes.is_empty() {
        return Some(DnsMetrics {
            mean_ms: f64::INFINITY,
            jitter_ms: f64::INFINITY,
            loss_pct,
        });
    }
    let mean_ms = successes.iter().sum::<f64>() / successes.len() as f64;
    let jitter_ms = if successes.len() < 2 {
        0.0
    } else {
        let diffs: f64 = successes.windows(2).map(|w| (w[1] - w[0]).abs()).sum();
        diffs / (successes.len() - 1) as f64
    };
    Some(DnsMetrics {
        mean_ms,
        jitter_ms,
        loss_pct,
    })
}

/// Weighted score used for ranking. Lower is better.
pub fn score(metrics: &DnsMetrics) -> f64 {
    metrics.mean_ms + 2.0 * metrics.jitter_ms + 5.0 * metrics.loss_pct
}

/// True when every metric is within its threshold.
pub fn passes(metrics: &DnsMetrics, thresholds: &Thresholds) -> bool {
    metrics.mean_ms <= thresholds.max_mean_ms
        && metrics.jitter_ms <= thresholds.max_jitter_ms
        && metrics.loss_pct <= thresholds.max_loss_pct
}

/// Keep only passing candidates and order them by ascending score.
/// Ties are broken by name so the result is deterministic.
pub fn rank(candidates: &[(String, DnsMetrics)], thresholds: &Thresholds) -> Vec<String> {
    let mut passing: Vec<(f64, &String)> = candidates
        .iter()
        .filter(|(_, m)| passes(m, thresholds))
        .map(|(name, m)| (score(m), name))
        .collect();
    passing.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(b.1)));
    passing.into_iter().map(|(_, name)| name.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: Thresholds = Thresholds {
        max_mean_ms: 80.0,
        max_jitter_ms: 15.0,
        max_loss_pct: 2.0,
    };

    fn metrics(mean_ms: f64, jitter_ms: f64, loss_pct: f64) -> DnsMetrics {
        DnsMetrics {
            mean_ms,
            jitter_ms,
            loss_pct,
        }
    }

    #[test]
    fn summarize_returns_none_without_queries() {
        assert_eq!(summarize(&[]), None);
    }

    #[test]
    fn summarize_computes_mean_of_successful_queries() {
        let m = summarize(&[Some(10.0), Some(20.0), Some(30.0)]).expect("samples");
        assert!((m.mean_ms - 20.0).abs() < 1e-9);
    }

    #[test]
    fn summarize_computes_jitter_between_consecutive_successes() {
        // Diffs: |20-10| = 10, |10-20| = 10 -> mean 10.
        let m = summarize(&[Some(10.0), Some(20.0), Some(10.0)]).expect("samples");
        assert!((m.jitter_ms - 10.0).abs() < 1e-9);
    }

    #[test]
    fn summarize_skips_lost_queries_when_computing_jitter() {
        // Successes 10 and 30 are consecutive once the loss is skipped: diff 20.
        let m = summarize(&[Some(10.0), None, Some(30.0)]).expect("samples");
        assert!((m.jitter_ms - 20.0).abs() < 1e-9);
    }

    #[test]
    fn summarize_reports_loss_percentage() {
        let m = summarize(&[Some(10.0), None, Some(10.0), None]).expect("samples");
        assert!((m.loss_pct - 50.0).abs() < 1e-9);
    }

    #[test]
    fn summarize_all_lost_is_infinite_and_fails_thresholds() {
        let m = summarize(&[None, None]).expect("samples");
        assert!(m.mean_ms.is_infinite());
        assert!(m.jitter_ms.is_infinite());
        assert!((m.loss_pct - 100.0).abs() < 1e-9);
        assert!(!passes(&m, &LIMITS));
    }

    #[test]
    fn score_weights_jitter_and_loss_over_mean() {
        // mean + 2 * jitter + 5 * loss
        let s = score(&metrics(20.0, 10.0, 1.0));
        assert!((s - (20.0 + 20.0 + 5.0)).abs() < 1e-9);
    }

    #[test]
    fn passes_accepts_values_at_the_limits() {
        assert!(passes(&metrics(80.0, 15.0, 2.0), &LIMITS));
    }

    #[test]
    fn passes_rejects_loss_above_limit() {
        assert!(!passes(&metrics(20.0, 5.0, 2.5), &LIMITS));
    }

    #[test]
    fn passes_rejects_jitter_above_limit() {
        assert!(!passes(&metrics(20.0, 16.0, 0.0), &LIMITS));
    }

    #[test]
    fn passes_rejects_mean_above_limit() {
        assert!(!passes(&metrics(81.0, 1.0, 0.0), &LIMITS));
    }

    #[test]
    fn rank_drops_failing_candidates_and_orders_by_score() {
        let candidates = vec![
            ("slow".to_string(), metrics(70.0, 5.0, 0.0)),
            ("fast".to_string(), metrics(10.0, 1.0, 0.0)),
            ("lossy".to_string(), metrics(5.0, 1.0, 9.0)),
            ("mid".to_string(), metrics(30.0, 4.0, 0.0)),
        ];
        assert_eq!(rank(&candidates, &LIMITS), vec!["fast", "mid", "slow"]);
    }

    #[test]
    fn rank_breaks_ties_by_name() {
        let candidates = vec![
            ("beta".to_string(), metrics(10.0, 1.0, 0.0)),
            ("alpha".to_string(), metrics(10.0, 1.0, 0.0)),
        ];
        assert_eq!(rank(&candidates, &LIMITS), vec!["alpha", "beta"]);
    }

    #[test]
    fn rank_returns_empty_when_nothing_passes() {
        let candidates = vec![(
            "dead".to_string(),
            metrics(f64::INFINITY, f64::INFINITY, 100.0),
        )];
        assert!(rank(&candidates, &LIMITS).is_empty());
    }
}
