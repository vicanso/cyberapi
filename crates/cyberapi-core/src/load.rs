//! A7: a load test — one API sent over and over by a number of senders at
//! once, a number of times or for a while — and what came of it: how many
//! went and how many failed, how many a second, how long they took (the
//! percentiles), and how they ended. It is only shown: nothing goes into
//! the history.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::time::Duration;

/// The most senders at once.
pub const MAX_SENDERS: u32 = 200;
/// Above this concurrency, the UI warns about local FDs/ports and target load.
pub const HIGH_SENDERS_WARN: u32 = 50;
/// The most sends.
pub const MAX_COUNT: u32 = 100_000;
/// The longest a test goes on, in seconds.
pub const MAX_SECONDS: u32 = 600;
/// The most sends a test that goes on for a while makes: each is kept to
/// be counted.
pub const MAX_SENDS: u32 = 1_000_000;

/// What share of responses run declarative assertions during a load test.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AssertionSample {
    #[default]
    None,
    OnePercent,
    TenPercent,
    All,
}

impl AssertionSample {
    /// All choices in display order.
    pub const ALL: [Self; 4] = [Self::None, Self::OnePercent, Self::TenPercent, Self::All];

    /// Whether request sequence `seq` should have its assertions checked.
    pub fn should_check(self, seq: u32) -> bool {
        match self {
            Self::None => false,
            Self::OnePercent => seq.is_multiple_of(100),
            Self::TenPercent => seq.is_multiple_of(10),
            Self::All => true,
        }
    }

    /// Short machine-readable representation for reports.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::OnePercent => "1%",
            Self::TenPercent => "10%",
            Self::All => "100%",
        }
    }
}

/// When a test ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Limit {
    /// Once this many have been sent.
    Count(u32),
    /// Once this many seconds have gone by: the sends under way then end
    /// as they will.
    Seconds(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    /// How many send at once.
    pub senders: u32,
    pub limit: Limit,
    /// Seconds over which virtual workers linearly stagger their start (`0` = instant).
    #[serde(default)]
    pub ramp_up_secs: u32,
    /// Share of responses on which declarative assertions are evaluated.
    #[serde(default)]
    pub assertion_sample: AssertionSample,
}

impl Default for Plan {
    fn default() -> Self {
        Self {
            senders: 1,
            limit: Limit::Count(1),
            ramp_up_secs: 0,
            assertion_sample: AssertionSample::None,
        }
    }
}

impl Plan {
    /// Within the bounds: 1 to [`MAX_SENDERS`] senders, 1 to
    /// [`MAX_COUNT`] sends or [`MAX_SECONDS`] seconds, and `0..=MAX_SECONDS` ramp-up.
    pub fn bounded(self) -> Self {
        Self {
            senders: self.senders.clamp(1, MAX_SENDERS),
            limit: match self.limit {
                Limit::Count(count) => Limit::Count(count.clamp(1, MAX_COUNT)),
                Limit::Seconds(seconds) => Limit::Seconds(seconds.clamp(1, MAX_SECONDS)),
            },
            ramp_up_secs: self.ramp_up_secs.min(MAX_SECONDS),
            assertion_sample: self.assertion_sample,
        }
    }

    /// Whether one more send starts, `started` having, `elapsed` into the
    /// test.
    pub fn goes_on(&self, started: u32, elapsed: Duration) -> bool {
        match self.limit {
            Limit::Count(count) => started < count,
            Limit::Seconds(seconds) => started < MAX_SENDS && elapsed < Duration::from_secs(u64::from(seconds)),
        }
    }

    /// How many senders are worth starting: no more than there are sends.
    pub fn senders_needed(&self) -> u32 {
        match self.limit {
            Limit::Count(count) => self.senders.min(count),
            Limit::Seconds(_) => self.senders,
        }
    }

    /// Linearly staggers virtual workers `0..senders_needed` across `ramp_up_secs`
    /// (`worker 0 = 0`, `worker k = ramp_up_secs * k / senders_needed`; `0` when
    /// `ramp_up_secs == 0 || senders_needed <= 1`).
    pub fn worker_delay(&self, worker_index: u32) -> Duration {
        let senders_needed = self.senders_needed();
        if self.ramp_up_secs == 0 || senders_needed <= 1 || worker_index == 0 {
            return Duration::ZERO;
        }
        let k = worker_index.min(senders_needed - 1);
        let millis = (u128::from(self.ramp_up_secs) * 1_000 * u128::from(k)) / u128::from(senders_needed);
        Duration::from_millis(millis.min(u128::from(u64::MAX)) as u64)
    }
}

/// One send of a test.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sample {
    /// When it ended, from the test's start.
    pub at: Duration,
    /// How long it took.
    pub took: Duration,
    /// What the server answered; `None` when it did not.
    pub status: Option<u16>,
    /// A gRPC call's own status code, which an HTTP 200 carries (BUG-8);
    /// `None` for any other request.
    pub grpc: Option<u32>,
    /// Why it was not answered.
    pub error: Option<String>,
    /// The body's size.
    pub size: u64,
    /// Scenario step name when running a `RunPlan` scenario.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
    /// Whether declarative assertions ran on this response.
    #[serde(default)]
    pub assertion_checked: bool,
    /// Whether any evaluated assertion failed on this response.
    #[serde(default)]
    pub assertion_failed: bool,
}

impl Sample {
    /// Not answered, answered with an error status (HTTP >= 400 or gRPC != OK),
    /// or failed sampled assertions.
    pub fn failed(&self) -> bool {
        self.status.is_none_or(|status| status >= 400)
            || self.grpc.is_some_and(|code| code != 0)
            || (self.assertion_checked && self.assertion_failed)
    }
}

/// How a send ended.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Outcome {
    Status(u16),
    /// A gRPC call's status code, its HTTP status a 200.
    Grpc(u32),
    /// Not answered, and why.
    Error(String),
}

/// What came of a test so far.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Summary {
    pub sent: usize,
    pub failed: usize,
    /// Sends a second, over the time the test has taken.
    pub per_second: f64,
    pub min: Duration,
    pub mean: Duration,
    pub p50: Duration,
    pub p90: Duration,
    pub p95: Duration,
    pub p99: Duration,
    pub max: Duration,
    /// The bodies' sizes, all told.
    pub bytes: u64,
    /// How the sends ended, the most common first.
    pub outcomes: Vec<(Outcome, usize)>,
    /// Total samples on which assertions were evaluated.
    pub assertions_checked: usize,
    /// Total assertion-checked samples that failed assertions.
    pub assertions_failed: usize,
}

impl Summary {
    /// The share of the sends that failed, 0 to 1.
    pub fn error_rate(&self) -> f64 {
        match self.sent {
            0 => 0.0,
            sent => self.failed as f64 / sent as f64,
        }
    }

    /// The share of assertion-checked samples that passed, 0 to 1 (`None` when none checked).
    pub fn assertion_pass_rate(&self) -> Option<f64> {
        if self.assertions_checked == 0 {
            return None;
        }
        let passed = self.assertions_checked.saturating_sub(self.assertions_failed);
        Some(passed as f64 / self.assertions_checked as f64)
    }
}

/// The `percent`th percentile of `sorted`, by nearest rank: the least
/// value no fewer than that share of them are at or under.
pub fn percentile(sorted: &[Duration], percent: u32) -> Duration {
    if sorted.is_empty() {
        return Duration::ZERO;
    }
    let rank = (u64::from(percent.min(100)) * sorted.len() as u64).div_ceil(100).max(1);
    sorted[(rank as usize - 1).min(sorted.len() - 1)]
}

/// What `samples` came to, `elapsed` into the test.
pub fn summary(samples: &[Sample], elapsed: Duration) -> Summary {
    if samples.is_empty() {
        return Summary::default();
    }
    let mut took: Vec<Duration> = samples.iter().map(|sample| sample.took).collect();
    took.sort_unstable();
    let total: Duration = took.iter().sum();
    let mut outcomes: Vec<(Outcome, usize)> = Vec::new();
    for sample in samples {
        let outcome = match (&sample.status, sample.grpc, &sample.error) {
            (Some(status), Some(code), _) if *status < 400 => Outcome::Grpc(code),
            (Some(status), _, _) => Outcome::Status(*status),
            (None, _, error) => Outcome::Error(error.clone().unwrap_or_default()),
        };
        match outcomes.iter_mut().find(|(known, _)| *known == outcome) {
            Some((_, count)) => *count += 1,
            None => outcomes.push((outcome, 1)),
        }
    }
    outcomes.sort_by(|(a, a_count), (b, b_count)| b_count.cmp(a_count).then_with(|| a.cmp(b)));
    let seconds = elapsed.as_secs_f64();
    Summary {
        sent: samples.len(),
        failed: samples.iter().filter(|sample| sample.failed()).count(),
        per_second: if seconds > 0.0 {
            samples.len() as f64 / seconds
        } else {
            0.0
        },
        min: took[0],
        mean: total / took.len() as u32,
        p50: percentile(&took, 50),
        p90: percentile(&took, 90),
        p95: percentile(&took, 95),
        p99: percentile(&took, 99),
        max: took[took.len() - 1],
        bytes: samples.iter().map(|sample| sample.size).sum(),
        outcomes,
        assertions_checked: samples.iter().filter(|sample| sample.assertion_checked).count(),
        assertions_failed: samples
            .iter()
            .filter(|sample| sample.assertion_checked && sample.assertion_failed)
            .count(),
    }
}

/// One bucket of a load test's latency distribution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LatencyBucket {
    pub from_ms: u64,
    pub to_ms: u64,
    pub label: String,
    pub count: usize,
}

/// One time slice along a load test's duration.
#[derive(Clone, Debug, PartialEq)]
pub struct TimelinePoint {
    pub second: f64,
    pub label: String,
    pub rps: f64,
    pub mean_ms: f64,
    pub p95_ms: f64,
    pub count: usize,
    pub failed: usize,
}

fn format_single_us(us: u64) -> String {
    if us < 1_000 {
        format!("{us}µs")
    } else if us < 1_000_000 {
        let ms = us as f64 / 1_000.0;
        if us.is_multiple_of(1_000) {
            format!("{}ms", us / 1_000)
        } else {
            format!("{ms:.1}ms")
        }
    } else {
        format!("{:.2}s", us as f64 / 1_000_000.0)
    }
}

fn format_bucket_pair(low_us: u64, high_us: u64, max_us: u64, step_us: u64, exact_us: bool) -> String {
    if exact_us || max_us < 1_000 {
        return format!("{low_us}–{high_us}µs");
    }
    if step_us < 1_000 || max_us < 10_000 {
        return format!("{:.1}–{:.1}ms", low_us as f64 / 1_000.0, high_us as f64 / 1_000.0);
    }
    if max_us < 10_000_000 {
        return format!("{}–{}ms", low_us / 1_000, high_us.div_ceil(1_000));
    }
    format!(
        "{:.2}–{:.2}s",
        low_us as f64 / 1_000_000.0,
        high_us as f64 / 1_000_000.0
    )
}

fn all_unique(labels: &[String]) -> bool {
    let seen: HashSet<&str> = labels.iter().map(String::as_str).collect();
    seen.len() == labels.len()
}

/// Splits `samples`'s durations into up to `bucket_count` non-overlapping buckets
/// with strictly unique labels (`ScaleBand`-safe).
pub fn latency_histogram(samples: &[Sample], bucket_count: usize) -> Vec<LatencyBucket> {
    if samples.is_empty() {
        return Vec::new();
    }
    let durations_us: Vec<u64> = samples
        .iter()
        .map(|s| s.took.as_micros().min(u128::from(u64::MAX)) as u64)
        .collect();
    let Some(&min_us) = durations_us.iter().min() else {
        return Vec::new();
    };
    let Some(&max_us) = durations_us.iter().max() else {
        return Vec::new();
    };
    if min_us == max_us {
        return vec![LatencyBucket {
            from_ms: min_us / 1_000,
            to_ms: max_us.div_ceil(1_000),
            label: format_single_us(min_us),
            count: samples.len(),
        }];
    }
    let span_us = max_us - min_us;
    let buckets = bucket_count
        .clamp(1, 24)
        .min(samples.len())
        .min((span_us as usize).max(1))
        .max(1);
    let step = span_us.div_ceil(buckets as u64).max(1);
    let mut counts = vec![0usize; buckets];
    for us in durations_us {
        let index = ((us - min_us) / step).min(buckets as u64 - 1) as usize;
        counts[index] += 1;
    }
    let ranges: Vec<(u64, u64)> = (0..buckets)
        .map(|i| {
            let low = min_us + i as u64 * step;
            let high = if i + 1 == buckets {
                max_us
            } else {
                (min_us + (i as u64 + 1) * step).min(max_us)
            };
            (low, high)
        })
        .collect();

    let mut labels: Vec<String> = ranges
        .iter()
        .map(|&(low, high)| format_bucket_pair(low, high, max_us, step, false))
        .collect();
    if !all_unique(&labels) {
        labels = ranges
            .iter()
            .map(|&(low, high)| format_bucket_pair(low, high, max_us, step, true))
            .collect();
    }

    ranges
        .into_iter()
        .zip(labels)
        .zip(counts)
        .map(|(((low, high), label), count)| LatencyBucket {
            from_ms: low / 1_000,
            to_ms: high.div_ceil(1_000),
            label,
            count,
        })
        .collect()
}

fn format_slice_label(end_secs: f64, slice_secs: f64, precise: bool) -> String {
    if precise {
        return if slice_secs < 1.0 {
            format!("{:.2}ms", end_secs * 1_000.0)
        } else {
            format!("{end_secs:.3}s")
        };
    }
    if slice_secs < 0.01 {
        format!("{:.1}ms", end_secs * 1_000.0)
    } else if slice_secs < 0.1 {
        format!("{:.0}ms", end_secs * 1_000.0)
    } else if slice_secs < 1.0 {
        format!("{end_secs:.2}s")
    } else if slice_secs < 10.0 {
        format!("{end_secs:.1}s")
    } else {
        format!("{end_secs:.0}s")
    }
}

/// Aggregates `samples` across evenly spaced time slices for trend charts
/// with strictly unique x labels (`ScalePoint`-safe).
pub fn timeline(samples: &[Sample], elapsed: Duration, max_points: usize) -> Vec<TimelinePoint> {
    if samples.is_empty() {
        return Vec::new();
    }
    let span = elapsed.max(samples.iter().map(|s| s.at).max().unwrap_or(Duration::ZERO));
    let total_secs = span.as_secs_f64();
    if total_secs <= 0.0 {
        let mut took: Vec<Duration> = samples.iter().map(|s| s.took).collect();
        took.sort_unstable();
        let total: Duration = took.iter().sum();
        let mean_ms = (total / took.len() as u32).as_secs_f64() * 1_000.0;
        let p95_ms = percentile(&took, 95).as_secs_f64() * 1_000.0;
        let failed = samples.iter().filter(|s| s.failed()).count();
        return vec![TimelinePoint {
            second: 0.0,
            label: "0s".into(),
            rps: 0.0,
            mean_ms,
            p95_ms,
            count: samples.len(),
            failed,
        }];
    }

    let cap = max_points.clamp(2, 60);
    let points = if total_secs >= 2.0 {
        (total_secs.ceil() as usize).clamp(2, cap)
    } else {
        samples.len().min(cap).clamp(2, 12)
    };
    let slice_secs = total_secs / points as f64;
    let mut slices: Vec<Vec<&Sample>> = vec![Vec::new(); points];
    for sample in samples {
        let idx = ((sample.at.as_secs_f64() / slice_secs).floor() as usize).min(points - 1);
        slices[idx].push(sample);
    }

    let ends: Vec<f64> = (0..points).map(|i| (i + 1) as f64 * slice_secs).collect();
    let mut labels: Vec<String> = ends
        .iter()
        .map(|&end| format_slice_label(end, slice_secs, false))
        .collect();
    if !all_unique(&labels) {
        labels = ends
            .iter()
            .map(|&end| format_slice_label(end, slice_secs, true))
            .collect();
    }

    slices
        .into_iter()
        .zip(ends)
        .zip(labels)
        .map(|((slice, second), label)| {
            let count = slice.len();
            if count == 0 {
                return TimelinePoint {
                    second,
                    label,
                    rps: 0.0,
                    mean_ms: 0.0,
                    p95_ms: 0.0,
                    count: 0,
                    failed: 0,
                };
            }
            let failed = slice.iter().filter(|s| s.failed()).count();
            let mut took: Vec<Duration> = slice.iter().map(|s| s.took).collect();
            took.sort_unstable();
            let total: Duration = took.iter().sum();
            let mean_ms = (total / count as u32).as_secs_f64() * 1_000.0;
            let p95_ms = percentile(&took, 95).as_secs_f64() * 1_000.0;
            TimelinePoint {
                second,
                label,
                rps: count as f64 / slice_secs,
                mean_ms,
                p95_ms,
                count,
                failed,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn ms(count: u64) -> Duration {
        Duration::from_millis(count)
    }

    fn sample(took: u64, status: Option<u16>) -> Sample {
        Sample {
            at: ms(took),
            took: ms(took),
            status,
            grpc: None,
            error: status.is_none().then(|| "refused".to_string()),
            size: 10,
            ..Default::default()
        }
    }

    #[test]
    fn percentiles_by_nearest_rank() {
        let sorted: Vec<Duration> = (1..=100).map(ms).collect();
        assert_eq!(percentile(&sorted, 50), ms(50));
        assert_eq!(percentile(&sorted, 95), ms(95));
        assert_eq!(percentile(&sorted, 99), ms(99));
        assert_eq!(percentile(&sorted, 100), ms(100));
        assert_eq!(percentile(&sorted, 0), ms(1));
        let few = [ms(10), ms(20), ms(30)];
        assert_eq!(percentile(&few, 50), ms(20));
        assert_eq!(percentile(&few, 99), ms(30));
        assert_eq!(percentile(&[], 50), Duration::ZERO);
    }

    #[test]
    fn what_a_test_came_to() {
        let samples = [
            sample(30, Some(200)),
            sample(10, Some(200)),
            sample(20, Some(503)),
            sample(40, None),
        ];
        let summary = summary(&samples, Duration::from_secs(2));
        assert_eq!((summary.sent, summary.failed), (4, 2));
        assert_eq!(summary.error_rate(), 0.5);
        assert_eq!(summary.per_second, 2.0);
        assert_eq!((summary.min, summary.mean, summary.max), (ms(10), ms(25), ms(40)));
        assert_eq!((summary.p50, summary.p99), (ms(20), ms(40)));
        assert_eq!(summary.bytes, 40);
        assert_eq!(
            summary.outcomes,
            [
                (Outcome::Status(200), 2),
                (Outcome::Status(503), 1),
                (Outcome::Error("refused".into()), 1)
            ]
        );
        assert_eq!(super::summary(&[], ms(5)), Summary::default());
    }

    /// BUG-8: a gRPC call fails by its own status, which comes in an HTTP
    /// 200; an HTTP error before it (a proxy's 502) is still that.
    #[test]
    fn a_grpc_call_fails_by_its_status() {
        let call = |status: u16, grpc: u32| Sample {
            status: Some(status),
            grpc: Some(grpc),
            ..sample(10, Some(status))
        };
        let samples = [call(200, 0), call(200, 14), call(200, 14), call(502, 14)];
        assert!(!samples[0].failed());
        assert!(samples[1].failed());
        let summary = summary(&samples, Duration::from_secs(1));
        assert_eq!(summary.failed, 3);
        assert_eq!(
            summary.outcomes,
            [(Outcome::Grpc(14), 2), (Outcome::Status(502), 1), (Outcome::Grpc(0), 1)]
        );
    }

    #[test]
    fn a_plan_within_bounds_and_when_it_ends() {
        assert_eq!(MAX_SENDERS, 200);
        assert_eq!(HIGH_SENDERS_WARN, 50);

        let plan = Plan {
            senders: 250,
            limit: Limit::Count(0),
            ramp_up_secs: MAX_SECONDS + 100,
            assertion_sample: AssertionSample::TenPercent,
        }
        .bounded();
        assert_eq!(
            plan,
            Plan {
                senders: MAX_SENDERS,
                limit: Limit::Count(1),
                ramp_up_secs: MAX_SECONDS,
                assertion_sample: AssertionSample::TenPercent,
            }
        );
        assert_eq!(plan.senders_needed(), 1, "no more senders than sends");
        assert!(plan.goes_on(0, ms(0)) && !plan.goes_on(1, ms(0)));
        let timed = Plan {
            senders: 4,
            limit: Limit::Seconds(2),
            ..Default::default()
        };
        assert!(timed.goes_on(MAX_SENDS - 1, ms(1_999)) && !timed.goes_on(0, ms(2_000)));
        assert!(!timed.goes_on(MAX_SENDS, ms(0)));
        assert_eq!(timed.senders_needed(), 4);
    }

    #[test]
    fn worker_delay_staggers_linearly_and_handles_edge_cases() {
        let instant = Plan {
            senders: 10,
            limit: Limit::Count(100),
            ramp_up_secs: 0,
            assertion_sample: AssertionSample::None,
        };
        assert_eq!(instant.worker_delay(0), Duration::ZERO);
        assert_eq!(instant.worker_delay(5), Duration::ZERO);

        let single = Plan {
            senders: 10,
            limit: Limit::Count(1),
            ramp_up_secs: 20,
            assertion_sample: AssertionSample::None,
        };
        assert_eq!(single.senders_needed(), 1);
        assert_eq!(single.worker_delay(0), Duration::ZERO);

        let staged = Plan {
            senders: 4,
            limit: Limit::Seconds(30),
            ramp_up_secs: 10,
            assertion_sample: AssertionSample::None,
        };
        assert_eq!(staged.worker_delay(0), Duration::ZERO);
        assert_eq!(staged.worker_delay(1), Duration::from_millis(2_500));
        assert_eq!(staged.worker_delay(2), Duration::from_millis(5_000));
        assert_eq!(staged.worker_delay(3), Duration::from_millis(7_500));

        let capped = Plan {
            senders: 50,
            limit: Limit::Count(5),
            ramp_up_secs: 10,
            assertion_sample: AssertionSample::None,
        };
        assert_eq!(capped.senders_needed(), 5);
        assert_eq!(capped.worker_delay(0), Duration::ZERO);
        assert_eq!(capped.worker_delay(1), Duration::from_secs(2));
        assert_eq!(capped.worker_delay(4), Duration::from_secs(8));
    }

    #[test]
    fn assertion_sample_strides_and_sample_failed_behavior() {
        assert!(!(0..200).any(|i| AssertionSample::None.should_check(i)));
        assert!((0..200).all(|i| AssertionSample::All.should_check(i)));
        let one_pct = (0..200)
            .filter(|&i| AssertionSample::OnePercent.should_check(i))
            .count();
        assert_eq!(one_pct, 2);
        let ten_pct = (0..100)
            .filter(|&i| AssertionSample::TenPercent.should_check(i))
            .count();
        assert_eq!(ten_pct, 10);

        let unchecked = Sample {
            assertion_checked: false,
            assertion_failed: true,
            ..sample(10, Some(200))
        };
        assert!(!unchecked.failed());

        let passed = Sample {
            assertion_checked: true,
            assertion_failed: false,
            ..sample(10, Some(200))
        };
        assert!(!passed.failed());

        let failed = Sample {
            assertion_checked: true,
            assertion_failed: true,
            ..sample(10, Some(200))
        };
        assert!(failed.failed());

        let sum = summary(&[unchecked, passed, failed], Duration::from_secs(1));
        assert_eq!(sum.sent, 3);
        assert_eq!(sum.failed, 1);
        assert_eq!(sum.assertions_checked, 2);
        assert_eq!(sum.assertions_failed, 1);
        assert_eq!(sum.assertion_pass_rate(), Some(0.5));
    }

    #[test]
    fn latency_histogram_splits_ranges_and_keeps_unique_labels() {
        assert!(latency_histogram(&[], 10).is_empty());

        let flat = vec![sample(12, Some(200)), sample(12, Some(200))];
        let flat_hist = latency_histogram(&flat, 8);
        assert_eq!(flat_hist.len(), 1);
        assert_eq!(flat_hist[0].count, 2);
        assert_eq!(flat_hist[0].label, "12ms");

        let sub_ms: Vec<Sample> = [100_u64, 250, 420, 780]
            .into_iter()
            .map(|us| Sample {
                at: Duration::from_micros(us),
                took: Duration::from_micros(us),
                status: Some(200),
                ..Default::default()
            })
            .collect();
        let sub_hist = latency_histogram(&sub_ms, 4);
        assert_eq!(sub_hist.iter().map(|b| b.count).sum::<usize>(), 4);
        assert!(all_unique(
            &sub_hist.iter().map(|b| b.label.clone()).collect::<Vec<_>>()
        ));

        let spread: Vec<Sample> = (1..=40).map(|i| sample(i * 3, Some(200))).collect();
        let hist = latency_histogram(&spread, 10);
        assert_eq!(hist.len(), 10);
        assert_eq!(hist.iter().map(|b| b.count).sum::<usize>(), 40);
        assert!(all_unique(&hist.iter().map(|b| b.label.clone()).collect::<Vec<_>>()));
    }

    #[test]
    fn timeline_handles_subsecond_bursts_and_multisecond_runs() {
        assert!(timeline(&[], ms(100), 20).is_empty());

        let zero = vec![sample(5, Some(200)), sample(8, Some(500))];
        let zero = zero
            .into_iter()
            .map(|mut s| {
                s.at = Duration::ZERO;
                s
            })
            .collect::<Vec<_>>();
        let zero_pts = timeline(&zero, Duration::ZERO, 20);
        assert_eq!(zero_pts.len(), 1);
        assert_eq!(zero_pts[0].failed, 1);

        let burst: Vec<Sample> = (1..=8)
            .map(|i| Sample {
                at: ms(i * 50),
                took: ms(i * 4),
                status: Some(200),
                size: 10,
                ..Default::default()
            })
            .collect();
        let burst_pts = timeline(&burst, ms(400), 20);
        assert!(burst_pts.len() >= 2);
        assert!(all_unique(
            &burst_pts.iter().map(|p| p.label.clone()).collect::<Vec<_>>()
        ));
        assert_eq!(burst_pts.iter().map(|p| p.count).sum::<usize>(), 8);

        let run: Vec<Sample> = (0..10)
            .map(|i| Sample {
                at: ms(i * 500 + 100),
                took: ms(10 + i * 5),
                status: Some(if i == 3 || i == 7 { 500 } else { 200 }),
                size: 20,
                ..Default::default()
            })
            .collect();
        let pts = timeline(&run, Duration::from_secs(5), 20);
        assert_eq!(pts.len(), 5);
        assert!(pts.iter().all(|p| (p.rps - 2.0).abs() < 1e-6));
        assert_eq!(pts.iter().map(|p| p.failed).sum::<usize>(), 2);
        assert!(pts.last().expect("last").p95_ms >= 50.0);
    }
}
