//! A7 / R6: self-contained JSON and HTML reports for a single-API load test.
//! Builds purely from `cyberapi_core::load` structures so reports are identical
//! regardless of where they are exported.

use crate::format;
use crate::grpc::GrpcStatus;
use crate::load::{
    AssertionSample, LatencyBucket, Limit, Outcome, Plan, Sample, Summary, TimelinePoint, latency_histogram, timeline,
};
use crate::response::{format_duration, format_size};
use serde_json::json;
use std::fmt::Write as _;
use std::time::Duration;

/// Describing what was load-tested and how.
pub struct LoadReportMeta<'a> {
    pub name: &'a str,
    pub method: &'a str,
    pub uri: &'a str,
    pub plan: Plan,
    pub elapsed: Duration,
    pub generated_at: Option<&'a str>,
}

fn outcome_parts(outcome: &Outcome) -> (&'static str, String, bool) {
    match outcome {
        Outcome::Status(status) => ("status", status.to_string(), *status >= 400),
        Outcome::Grpc(code) => (
            "grpc",
            GrpcStatus {
                code: *code,
                message: String::new(),
            }
            .name()
            .to_string(),
            *code != 0,
        ),
        Outcome::Error(why) => ("error", why.clone(), true),
    }
}

fn ms_f64(duration: Duration) -> f64 {
    (duration.as_secs_f64() * 1_000.0 * 1000.0).round() / 1000.0
}

/// R6: full machine-readable load report indented with [`format::JSON_INDENT`].
pub fn json_report(meta: &LoadReportMeta<'_>, summary: &Summary, samples: &[Sample]) -> String {
    let histogram = latency_histogram(samples, 12);
    let points = timeline(samples, meta.elapsed, 30);
    let (mode, target) = match meta.plan.limit {
        Limit::Count(count) => ("count", count),
        Limit::Seconds(seconds) => ("seconds", seconds),
    };
    let outcomes: Vec<_> = summary
        .outcomes
        .iter()
        .map(|(outcome, count)| {
            let (kind, label, bad) = outcome_parts(outcome);
            let share = if summary.sent > 0 {
                *count as f64 / summary.sent as f64
            } else {
                0.0
            };
            json!({
                "kind": kind,
                "label": label,
                "failed": bad,
                "count": count,
                "share": share,
            })
        })
        .collect();
    let histogram_json: Vec<_> = histogram
        .iter()
        .map(|b| {
            json!({
                "fromMs": b.from_ms,
                "toMs": b.to_ms,
                "label": b.label,
                "count": b.count,
            })
        })
        .collect();
    let timeline_json: Vec<_> = points
        .iter()
        .map(|p| {
            json!({
                "second": p.second,
                "label": p.label,
                "rps": p.rps,
                "meanMs": p.mean_ms,
                "p95Ms": p.p95_ms,
                "count": p.count,
                "failed": p.failed,
            })
        })
        .collect();
    let doc = json!({
        "api": {
            "name": meta.name,
            "method": meta.method,
            "uri": meta.uri,
        },
        "plan": {
            "senders": meta.plan.senders,
            "mode": mode,
            "target": target,
            "rampUpSecs": meta.plan.ramp_up_secs,
            "assertionSample": meta.plan.assertion_sample.as_str(),
        },
        "generatedAt": meta.generated_at,
        "elapsedMs": ms_f64(meta.elapsed),
        "summary": {
            "sent": summary.sent,
            "failed": summary.failed,
            "errorRate": summary.error_rate(),
            "assertionsChecked": summary.assertions_checked,
            "assertionsFailed": summary.assertions_failed,
            "assertionPassRate": summary.assertion_pass_rate(),
            "perSecond": summary.per_second,
            "bytes": summary.bytes,
            "latencyMs": {
                "min": ms_f64(summary.min),
                "mean": ms_f64(summary.mean),
                "p50": ms_f64(summary.p50),
                "p90": ms_f64(summary.p90),
                "p95": ms_f64(summary.p95),
                "p99": ms_f64(summary.p99),
                "max": ms_f64(summary.max),
            }
        },
        "outcomes": outcomes,
        "histogram": histogram_json,
        "timeline": timeline_json,
    });
    format::json(&doc)
}

fn html_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

fn svg_frame(max_label: &str) -> String {
    let mut out = String::new();
    for step in 0..=4 {
        let y = 18.0 + (step as f64) * 38.0;
        let _ = writeln!(
            out,
            "<line x1=\"48\" y1=\"{y:.1}\" x2=\"544\" y2=\"{y:.1}\" class=\"grid\" />"
        );
    }
    let _ = writeln!(
        out,
        "<text x=\"42\" y=\"22\" text-anchor=\"end\" class=\"axis\">{}</text>\
         <text x=\"42\" y=\"174\" text-anchor=\"end\" class=\"axis\">0</text>",
        html_escape(max_label)
    );
    out
}

fn render_histogram_svg(buckets: &[LatencyBucket]) -> String {
    if buckets.is_empty() {
        return "<p class=\"empty\">No latency samples recorded.</p>".into();
    }
    let max_count = buckets.iter().map(|b| b.count).max().unwrap_or(1).max(1);
    let mut body = svg_frame(&max_count.to_string());
    let plot_w = 496.0;
    let plot_h = 152.0;
    let band_w = plot_w / buckets.len() as f64;
    let bar_w = (band_w * 0.68).max(4.0);
    let label_step = buckets.len().div_ceil(5).max(1);

    for (idx, bucket) in buckets.iter().enumerate() {
        let h = (bucket.count as f64 / max_count as f64) * plot_h;
        let x = 48.0 + idx as f64 * band_w + (band_w - bar_w) * 0.5;
        let y = 170.0 - h;
        let _ = writeln!(
            body,
            "<rect x=\"{x:.1}\" y=\"{y:.1}\" width=\"{bar_w:.1}\" height=\"{h:.1}\" rx=\"3\" class=\"bar-fill\">\
             <title>{}: {}</title></rect>",
            html_escape(&bucket.label),
            bucket.count
        );
        if bucket.count > 0 && h > 16.0 {
            let cx = x + bar_w * 0.5;
            let _ = writeln!(
                body,
                "<text x=\"{cx:.1}\" y=\"{:.1}\" text-anchor=\"middle\" class=\"bar-val\">{}</text>",
                (y - 4.0).max(12.0),
                bucket.count
            );
        }
        if idx % label_step == 0 || idx + 1 == buckets.len() {
            let cx = x + bar_w * 0.5;
            let _ = writeln!(
                body,
                "<text x=\"{cx:.1}\" y=\"192\" text-anchor=\"middle\" class=\"axis\">{}</text>",
                html_escape(&bucket.label)
            );
        }
    }

    format!("<svg viewBox=\"0 0 560 210\" class=\"chart\" role=\"img\" aria-label=\"Latency histogram\">{body}</svg>")
}

fn polyline_coords(values: &[f64], max_val: f64) -> String {
    let count = values.len();
    let mut coords = String::new();
    for (idx, &val) in values.iter().enumerate() {
        let x = if count <= 1 {
            48.0
        } else {
            48.0 + (idx as f64 / (count - 1) as f64) * 496.0
        };
        let y = 170.0 - (val.max(0.0) / max_val) * 152.0;
        let _ = write!(coords, "{x:.1},{y:.1} ");
    }
    coords.trim_end().to_string()
}

fn append_time_labels(out: &mut String, points: &[TimelinePoint]) {
    let label_step = points.len().div_ceil(5).max(1);
    let count = points.len();
    for (idx, pt) in points.iter().enumerate() {
        if idx % label_step == 0 || idx + 1 == count {
            let x = if count <= 1 {
                48.0
            } else {
                48.0 + (idx as f64 / (count - 1) as f64) * 496.0
            };
            let _ = writeln!(
                out,
                "<text x=\"{x:.1}\" y=\"192\" text-anchor=\"middle\" class=\"axis\">{}</text>",
                html_escape(&pt.label)
            );
        }
    }
}

fn render_rps_svg(points: &[TimelinePoint]) -> String {
    if points.len() < 2 {
        return "<p class=\"empty\">Not enough samples to plot throughput over time.</p>".into();
    }
    let values: Vec<f64> = points.iter().map(|p| p.rps).collect();
    let max_rps = values.iter().copied().fold(0.0_f64, f64::max).max(1.0);
    let max_label = if max_rps < 10.0 {
        format!("{max_rps:.1}/s")
    } else {
        format!("{max_rps:.0}/s")
    };
    let mut body = svg_frame(&max_label);
    let line = polyline_coords(&values, max_rps);
    let area = format!("48.0,170.0 {line} 544.0,170.0");
    let _ = writeln!(
        body,
        "<polygon points=\"{area}\" class=\"rps-area\" />\
         <polyline points=\"{line}\" fill=\"none\" class=\"rps-line\" />"
    );
    append_time_labels(&mut body, points);
    format!(
        "<svg viewBox=\"0 0 560 210\" class=\"chart\" role=\"img\" aria-label=\"Requests per second over time\">{body}</svg>"
    )
}

fn render_latency_svg(points: &[TimelinePoint]) -> String {
    if points.len() < 2 {
        return "<p class=\"empty\">Not enough samples to plot latency over time.</p>".into();
    }
    let p95: Vec<f64> = points.iter().map(|p| p.p95_ms).collect();
    let mean: Vec<f64> = points.iter().map(|p| p.mean_ms).collect();
    let max_ms = p95.iter().chain(mean.iter()).copied().fold(0.0_f64, f64::max).max(1.0);
    let max_label = if max_ms < 10.0 {
        format!("{max_ms:.1}ms")
    } else {
        format!("{max_ms:.0}ms")
    };
    let mut body = svg_frame(&max_label);
    let p95_line = polyline_coords(&p95, max_ms);
    let mean_line = polyline_coords(&mean, max_ms);
    let _ = writeln!(
        body,
        "<polyline points=\"{p95_line}\" fill=\"none\" class=\"p95-line\" />\
         <polyline points=\"{mean_line}\" fill=\"none\" class=\"mean-line\" />"
    );
    append_time_labels(&mut body, points);
    format!(
        "<svg viewBox=\"0 0 560 210\" class=\"chart\" role=\"img\" aria-label=\"P95 and mean latency over time\">{body}</svg>"
    )
}

fn render_kpi_cards(summary: &Summary) -> String {
    let rate = summary.error_rate() * 100.0;
    let mut items = vec![
        ("Throughput", format!("{:.1} req/s", summary.per_second), false),
        ("Error Rate", format!("{rate:.1}%"), rate > 0.0),
        (
            "Sent / Failed",
            format!("{} / {}", summary.sent, summary.failed),
            summary.failed > 0,
        ),
        ("Mean", format_duration(summary.mean), false),
        ("Min", format_duration(summary.min), false),
        ("P50", format_duration(summary.p50), false),
        ("P90", format_duration(summary.p90), false),
        ("P95", format_duration(summary.p95), false),
        ("P99", format_duration(summary.p99), false),
        ("Max", format_duration(summary.max), false),
        ("Received", format_size(summary.bytes), false),
    ];
    if let Some(pass_rate) = summary.assertion_pass_rate() {
        let passed = summary.assertions_checked.saturating_sub(summary.assertions_failed);
        items.push((
            "Assertion Pass Rate",
            format!("{:.1}% ({passed}/{})", pass_rate * 100.0, summary.assertions_checked),
            summary.assertions_failed > 0,
        ));
    }
    let mut out = String::new();
    for (label, value, bad) in items {
        let cls = if bad { "kpi-value bad" } else { "kpi-value" };
        let _ = writeln!(
            out,
            "<div class=\"kpi\"><div class=\"kpi-label\">{label}</div><div class=\"{cls}\">{}</div></div>",
            html_escape(&value)
        );
    }
    out
}

fn render_outcomes_rows(summary: &Summary) -> String {
    let mut out = String::new();
    for (outcome, count) in &summary.outcomes {
        let (_, label, bad) = outcome_parts(outcome);
        let pct = if summary.sent > 0 {
            (*count as f64 / summary.sent as f64) * 100.0
        } else {
            0.0
        };
        let badge = if bad { "badge fail" } else { "badge pass" };
        let fill = if bad { "share-fill fail" } else { "share-fill pass" };
        let _ = writeln!(
            out,
            "<tr>\
                <td><span class=\"{badge}\">{}</span></td>\
                <td class=\"mono right\">{count}</td>\
                <td class=\"bar-cell\"><div class=\"share-track\"><div class=\"{fill}\" style=\"width:{pct:.1}%\"></div></div></td>\
                <td class=\"mono right\">{pct:.1}%</td>\
             </tr>",
            html_escape(&label)
        );
    }
    out
}

/// R6: self-contained single-file HTML load test report with inline SVG charts
/// and automatic dark/light theme support.
pub fn html_report(meta: &LoadReportMeta<'_>, summary: &Summary, samples: &[Sample]) -> String {
    let histogram = latency_histogram(samples, 12);
    let points = timeline(samples, meta.elapsed, 30);
    let title = if meta.name.trim().is_empty() {
        "Load Test"
    } else {
        meta.name.trim()
    };
    let escaped_title = html_escape(title);
    let mut plan_desc = match meta.plan.limit {
        Limit::Count(count) => format!("{} senders · {} requests", meta.plan.senders, count),
        Limit::Seconds(seconds) => format!("{} senders · {}s", meta.plan.senders, seconds),
    };
    if meta.plan.ramp_up_secs > 0 {
        let _ = write!(plan_desc, " · {}s ramp-up", meta.plan.ramp_up_secs);
    }
    if meta.plan.assertion_sample != AssertionSample::None {
        let _ = write!(plan_desc, " · assertions {}", meta.plan.assertion_sample.as_str());
    }
    let generated = meta
        .generated_at
        .filter(|s| !s.trim().is_empty())
        .map(|s| format!(" · Generated {}", html_escape(s)))
        .unwrap_or_default();
    let kpis = render_kpi_cards(summary);
    let histogram_svg = render_histogram_svg(&histogram);
    let rps_svg = render_rps_svg(&points);
    let latency_svg = render_latency_svg(&points);
    let outcome_rows = render_outcomes_rows(summary);
    let elapsed = html_escape(&format_duration(meta.elapsed));

    format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{escaped_title} — CyberAPI Load Report</title>
<style>
:root {{
  --bg: #f8fafc;
  --panel: #ffffff;
  --fg: #0f172a;
  --muted: #64748b;
  --border: #e2e8f0;
  --accent: #2563eb;
  --warn: #d97706;
  --pass-bg: #dcfce7;
  --pass-fg: #15803d;
  --fail-bg: #fee2e2;
  --fail-fg: #b91c1c;
}}
@media (prefers-color-scheme: dark) {{
  :root {{
    --bg: #0b0f19;
    --panel: #111827;
    --fg: #f1f5f9;
    --muted: #94a3b8;
    --border: #1e293b;
    --accent: #60a5fa;
    --warn: #fbbf24;
    --pass-bg: #064e3b;
    --pass-fg: #6ee7b7;
    --fail-bg: #7f1d1d;
    --fail-fg: #fca5a5;
  }}
}}
* {{ box-sizing: border-box; }}
body {{
  margin: 0;
  padding: 28px 20px 44px;
  font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif;
  background: var(--bg);
  color: var(--fg);
  line-height: 1.5;
}}
.container {{ max-width: 1080px; margin: 0 auto; }}
header {{ margin-bottom: 20px; }}
h1 {{ margin: 0 0 6px; font-size: 22px; }}
.target {{
  display: flex;
  flex-wrap: wrap;
  gap: 10px;
  align-items: center;
  font-size: 13px;
  color: var(--muted);
}}
.method {{
  font-weight: 700;
  color: var(--accent);
  background: color-mix(in srgb, var(--accent) 14%, transparent);
  padding: 2px 8px;
  border-radius: 5px;
}}
.mono {{ font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; }}
.kpis {{
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(135px, 1fr));
  gap: 10px;
  margin-bottom: 18px;
}}
.kpi {{
  background: var(--panel);
  border: 1px solid var(--border);
  border-radius: 8px;
  padding: 10px 12px;
}}
.kpi-label {{ font-size: 12px; color: var(--muted); }}
.kpi-value {{ font-size: 16px; font-weight: 600; margin-top: 2px; }}
.kpi-value.bad {{ color: var(--fail-fg); }}
.charts {{
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 14px;
  margin-bottom: 18px;
}}
.card {{
  background: var(--panel);
  border: 1px solid var(--border);
  border-radius: 8px;
  padding: 14px;
}}
.card.wide {{ grid-column: 1 / -1; }}
.card-head {{
  display: flex;
  justify-content: space-between;
  align-items: center;
  margin-bottom: 8px;
}}
h2 {{ margin: 0; font-size: 14px; font-weight: 600; }}
.legend {{ font-size: 12px; color: var(--muted); display: flex; gap: 12px; }}
.legend span {{ display: inline-flex; align-items: center; gap: 5px; }}
.dot {{ width: 8px; height: 8px; border-radius: 99px; display: inline-block; }}
.dot.p95 {{ background: var(--warn); }}
.dot.mean {{ background: var(--accent); }}
svg.chart {{ width: 100%; height: auto; display: block; }}
.grid {{ stroke: var(--border); stroke-width: 1; stroke-dasharray: 3 3; }}
.axis {{ fill: var(--muted); font-size: 11px; }}
.bar-fill {{ fill: var(--accent); opacity: 0.85; }}
.bar-val {{ fill: var(--fg); font-size: 10px; font-weight: 600; }}
.rps-area {{ fill: var(--accent); opacity: 0.16; }}
.rps-line {{ stroke: var(--accent); stroke-width: 2; }}
.p95-line {{ stroke: var(--warn); stroke-width: 2; }}
.mean-line {{ stroke: var(--accent); stroke-width: 2; }}
.empty {{ color: var(--muted); font-size: 13px; margin: 24px 0; text-align: center; }}
table {{
  width: 100%;
  border-collapse: collapse;
  background: var(--panel);
  border: 1px solid var(--border);
  border-radius: 8px;
  overflow: hidden;
  font-size: 13px;
}}
th, td {{ padding: 10px 12px; text-align: left; border-bottom: 1px solid var(--border); }}
th {{ color: var(--muted); font-weight: 600; background: var(--bg); }}
.right {{ text-align: right; }}
.bar-cell {{ width: 35%; }}
.share-track {{ height: 6px; background: var(--border); border-radius: 99px; overflow: hidden; }}
.share-fill {{ height: 100%; border-radius: 99px; }}
.share-fill.pass {{ background: var(--pass-fg); }}
.share-fill.fail {{ background: var(--fail-fg); }}
.badge {{
  display: inline-block;
  padding: 2px 7px;
  border-radius: 4px;
  font-weight: 600;
  font-size: 12px;
}}
.badge.pass {{ background: var(--pass-bg); color: var(--pass-fg); }}
.badge.fail {{ background: var(--fail-bg); color: var(--fail-fg); }}
@media (max-width: 720px) {{
  .charts {{ grid-template-columns: 1fr; }}
  .card.wide {{ grid-column: auto; }}
  .bar-cell {{ display: none; }}
}}
</style>
</head>
<body>
<div class="container">
  <header>
    <h1>{escaped_title}</h1>
    <div class="target">
      <span class="method mono">{method}</span>
      <span class="mono">{uri}</span>
      <span>{plan} · Duration {elapsed}{generated}</span>
    </div>
  </header>
  <section class="kpis">{kpis}</section>
  <section class="charts">
    <div class="card">
      <div class="card-head"><h2>Latency Distribution</h2></div>
      {histogram_svg}
    </div>
    <div class="card">
      <div class="card-head"><h2>Throughput (RPS)</h2></div>
      {rps_svg}
    </div>
    <div class="card wide">
      <div class="card-head">
        <h2>Latency Over Time</h2>
        <div class="legend">
          <span><i class="dot p95"></i>P95</span>
          <span><i class="dot mean"></i>Mean</span>
        </div>
      </div>
      {latency_svg}
    </div>
  </section>
  <table>
    <thead>
      <tr><th>Outcome</th><th class="right">Count</th><th class="bar-cell">Share</th><th class="right">%</th></tr>
    </thead>
    <tbody>{outcome_rows}</tbody>
  </table>
</div>
</body>
</html>
"#,
        method = html_escape(meta.method),
        uri = html_escape(meta.uri),
        plan = html_escape(&plan_desc),
    )
}

/// Escapes a CSV cell per RFC 4180 while guarding against spreadsheet formula
/// injection by prefixing leading `=`, `+`, `-`, `@`, `\t`, or `\r` with `'`.
fn csv_escape(raw: &str) -> String {
    let guarded: std::borrow::Cow<'_, str> = if raw.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        std::borrow::Cow::Owned(format!("'{raw}"))
    } else {
        std::borrow::Cow::Borrowed(raw)
    };
    if guarded.contains([',', '"', '\n', '\r']) {
        let mut out = String::with_capacity(guarded.len() + 2);
        out.push('"');
        for ch in guarded.chars() {
            if ch == '"' {
                out.push_str("\"\"");
            } else {
                out.push(ch);
            }
        }
        out.push('"');
        out
    } else {
        guarded.into_owned()
    }
}

/// Exports raw load test `samples` as RFC 4180 CSV with formula-injection
/// protection (`offset_ms,step,status,grpc_status,duration_us,bytes,assertion_result,error`).
pub fn to_csv(samples: &[Sample]) -> String {
    let mut out = String::from("offset_ms,step,status,grpc_status,duration_us,bytes,assertion_result,error\n");
    for sample in samples {
        let offset_ms = sample.at.as_millis();
        let step = csv_escape(sample.step.as_deref().unwrap_or(""));
        let status = sample.status.map(|s| s.to_string()).unwrap_or_default();
        let grpc_status = sample.grpc.map(|g| g.to_string()).unwrap_or_default();
        let duration_us = sample.took.as_micros();
        let assertion_result = match (sample.assertion_checked, sample.assertion_failed) {
            (false, _) => "skipped",
            (true, false) => "passed",
            (true, true) => "failed",
        };
        let error = csv_escape(sample.error.as_deref().unwrap_or(""));
        let _ = writeln!(
            out,
            "{offset_ms},{step},{status},{grpc_status},{duration_us},{},{assertion_result},{error}",
            sample.size
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::load::summary;

    fn sample(at_ms: u64, took_ms: u64, status: Option<u16>, error: Option<&str>) -> Sample {
        Sample {
            at: Duration::from_millis(at_ms),
            took: Duration::from_millis(took_ms),
            status,
            grpc: None,
            error: error.map(str::to_string),
            size: 128,
            ..Default::default()
        }
    }

    #[test]
    fn json_report_includes_metrics_histogram_timeline_and_uses_four_space_indent() {
        let mut samples = vec![
            sample(100, 12, Some(200), None),
            sample(600, 24, Some(200), None),
            sample(1200, 48, Some(503), None),
            sample(2100, 32, Some(200), None),
        ];
        samples[0].assertion_checked = true;
        samples[1].assertion_checked = true;
        samples[1].assertion_failed = true;
        let elapsed = Duration::from_millis(2100);
        let sum = summary(&samples, elapsed);
        let meta = LoadReportMeta {
            name: "Create Order",
            method: "POST",
            uri: "https://api.example.com/orders",
            plan: Plan {
                senders: 4,
                limit: Limit::Count(4),
                ramp_up_secs: 5,
                assertion_sample: AssertionSample::TenPercent,
            },
            elapsed,
            generated_at: Some("2026-11-29T12:00:00Z"),
        };

        let raw = json_report(&meta, &sum, &samples);
        assert!(raw.contains("\n    \"api\": {"));
        let parsed: serde_json::Value = serde_json::from_str(&raw).expect("valid json");
        assert_eq!(parsed["api"]["name"], "Create Order");
        assert_eq!(parsed["plan"]["rampUpSecs"], 5);
        assert_eq!(parsed["plan"]["assertionSample"], "10%");
        assert_eq!(parsed["summary"]["sent"], 4);
        assert_eq!(parsed["summary"]["failed"], 2);
        assert_eq!(parsed["summary"]["assertionsChecked"], 2);
        assert_eq!(parsed["summary"]["assertionsFailed"], 1);
        assert_eq!(parsed["summary"]["assertionPassRate"], 0.5);
        assert!(!parsed["histogram"].as_array().expect("histogram").is_empty());
        assert!(parsed["timeline"].as_array().expect("timeline").len() >= 2);
    }

    #[test]
    fn html_report_renders_svgs_dark_mode_and_escapes_untrusted_text() {
        let mut samples = vec![
            sample(100, 15, Some(200), None),
            sample(700, 35, None, Some("<script>alert(1)</script>")),
            sample(1500, 22, Some(200), None),
        ];
        samples[0].assertion_checked = true;
        let elapsed = Duration::from_millis(1500);
        let sum = summary(&samples, elapsed);
        let meta = LoadReportMeta {
            name: "<script>evil</script>",
            method: "GET",
            uri: "https://api.example.com/v1?x=<tag>",
            plan: Plan {
                senders: 2,
                limit: Limit::Seconds(2),
                ramp_up_secs: 3,
                assertion_sample: AssertionSample::All,
            },
            elapsed,
            generated_at: None,
        };

        let html = html_report(&meta, &sum, &samples);
        assert!(html.contains("@media (prefers-color-scheme: dark)"));
        assert!(html.matches("<svg ").count() >= 3);
        assert!(!html.contains("<script>"));
        assert!(html.contains("&lt;script&gt;evil&lt;/script&gt;"));
        assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(html.contains("3s ramp-up"));
        assert!(html.contains("assertions 100%"));
        assert!(html.contains("Assertion Pass Rate"));
        assert!(html.contains("100.0% (1/1)"));
    }

    #[test]
    fn csv_report_escapes_rfc4180_and_guards_against_formula_injection() {
        let samples = vec![
            Sample {
                at: Duration::from_millis(15),
                took: Duration::from_micros(4_200),
                status: Some(200),
                grpc: None,
                error: None,
                size: 512,
                step: Some("Login, \"step\" 1".into()),
                assertion_checked: true,
                assertion_failed: false,
            },
            Sample {
                at: Duration::from_millis(40),
                took: Duration::from_micros(9_000),
                status: Some(200),
                grpc: Some(14),
                error: Some("=CMD|'/C calc'!A0".into()),
                size: 64,
                step: Some("+Step2\nline2".into()),
                assertion_checked: true,
                assertion_failed: true,
            },
            Sample {
                at: Duration::from_millis(50),
                took: Duration::from_micros(1_000),
                status: None,
                grpc: None,
                error: Some("-1+1".into()),
                size: 0,
                step: Some("@mention".into()),
                assertion_checked: false,
                assertion_failed: false,
            },
            Sample {
                at: Duration::from_millis(60),
                took: Duration::from_micros(500),
                status: None,
                grpc: None,
                error: Some("\t=tab".into()),
                size: 0,
                step: Some("\r=cr".into()),
                assertion_checked: false,
                assertion_failed: false,
            },
        ];

        let csv = to_csv(&samples);
        let expected_header = "offset_ms,step,status,grpc_status,duration_us,bytes,assertion_result,error\n";
        assert!(csv.starts_with(expected_header));
        assert!(csv.contains("15,\"Login, \"\"step\"\" 1\",200,,4200,512,passed,\n"));
        assert!(csv.contains("40,\"'+Step2\nline2\",200,14,9000,64,failed,'=CMD|'/C calc'!A0\n"));
        assert!(csv.contains("50,'@mention,,,1000,0,skipped,'-1+1\n"));
        assert!(csv.contains("60,\"'\r=cr\",,,500,0,skipped,'\t=tab\n"));
    }
}
