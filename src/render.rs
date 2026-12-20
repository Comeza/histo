//! Terminal and JSON output.

use std::io::{self, Write};

use serde::Serialize;
use unicode_width::UnicodeWidthStr;

use crate::model::{Histogram, Kind, Summary, Variant};

/// Left-aligned partial blocks, 1/8 to 7/8 of a cell.
const PARTIAL: [&str; 8] = ["", "▏", "▎", "▍", "▌", "▋", "▊", "▉"];

pub struct RenderOpts {
    pub width: usize,
    pub color: bool,
}

/// A bar of `count / max` of `cells` cells, with 1/8-cell resolution.
/// Any non-zero count gets at least a sliver.
pub fn bar_string(count: usize, max: usize, cells: usize) -> String {
    if max == 0 || cells == 0 {
        return String::new();
    }
    let mut eighths = (count as f64 / max as f64 * (cells * 8) as f64).round() as usize;
    if count > 0 && eighths == 0 {
        eighths = 1;
    }
    let mut s = "█".repeat(eighths / 8);
    s.push_str(PARTIAL[eighths % 8]);
    s
}

fn truncate_to_width(s: &str, max: usize) -> String {
    if s.width() <= max {
        return s.to_string();
    }
    let mut out = String::new();
    let mut w = 0;
    for c in s.chars() {
        let cw = unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
        if w + cw > max.saturating_sub(1) {
            break;
        }
        out.push(c);
        w += cw;
    }
    out.push('…');
    out
}

fn pad_right(s: &str, width: usize) -> String {
    let gap = width.saturating_sub(s.width());
    format!("{s}{}", " ".repeat(gap))
}

/// Short number formatting for the statistics line.
fn fmt_num(x: f64) -> String {
    if x != 0.0 && (x.abs() >= 1e9 || x.abs() < 1e-4) {
        return format!("{x:.3e}");
    }
    let s = format!("{x:.4}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" {
        "0".to_string()
    } else {
        s.to_string()
    }
}

fn plural(n: usize, noun: &str) -> String {
    if n == 1 {
        format!("{n} {noun}")
    } else {
        format!("{n} {noun}s")
    }
}

pub fn render(h: &Histogram, o: &RenderOpts, out: &mut impl Write) -> io::Result<()> {
    let max = h.bars.iter().map(|b| b.count).max().unwrap_or(0);
    let count_w = max.to_string().len();
    // Only free-form text labels are shortened; bucket ranges must stay readable.
    let label_cap = match h.kind {
        Kind::Text => (o.width / 3).clamp(8, 40),
        Kind::Numeric | Kind::Date => usize::MAX,
    };

    let labels: Vec<String> = h
        .bars
        .iter()
        .map(|b| truncate_to_width(&b.display, label_cap))
        .collect();
    let label_w = labels.iter().map(|l| l.width()).max().unwrap_or(0);

    // label " │ " bar " " count " " pct
    let overhead = label_w + 3 + 1 + count_w + 1 + 6;
    let bar_w = o.width.saturating_sub(overhead).max(10);

    for (bar, label) in h.bars.iter().zip(&labels) {
        let cells = bar_string(bar.count, max, bar_w);
        let pad = " ".repeat(bar_w - cells.chars().count());
        let pct = if h.total > 0 {
            bar.count as f64 * 100.0 / h.total as f64
        } else {
            0.0
        };
        let shown = if o.color && !cells.is_empty() {
            format!("\x1b[36m{cells}\x1b[0m")
        } else {
            cells
        };
        writeln!(
            out,
            "{} │ {shown}{pad} {:>count_w$} {:>5.1}%",
            pad_right(label, label_w),
            bar.count,
            pct,
        )?;
    }

    writeln!(out)?;
    match (&h.kind, &h.summary) {
        (Kind::Numeric, Some(s)) => writeln!(
            out,
            "n={}  min={}  max={}  mean={}  median={}  stddev={}",
            s.count,
            fmt_num(s.min),
            fmt_num(s.max),
            fmt_num(s.mean),
            fmt_num(s.median),
            fmt_num(s.stddev),
        )?,
        (Kind::Date, _) => writeln!(out, "{}", h.footer.as_deref().unwrap_or(""))?,
        _ => writeln!(
            out,
            "{} in {}",
            plural(h.total, "item"),
            plural(h.clusters, "cluster"),
        )?,
    }
    Ok(())
}

#[derive(Serialize)]
struct JsonBar<'a> {
    label: &'a str,
    count: usize,
    percent: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    lo: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    hi: Option<f64>,
    #[serde(skip_serializing_if = "<[Variant]>::is_empty")]
    variants: &'a [Variant],
}

#[derive(Serialize)]
struct JsonReport<'a> {
    kind: &'static str,
    total: usize,
    skipped: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    summary: Option<&'a Summary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    clusters: Option<usize>,
    buckets: Vec<JsonBar<'a>>,
}

pub fn render_json(h: &Histogram, out: &mut impl Write) -> io::Result<()> {
    let report = JsonReport {
        kind: match h.kind {
            Kind::Numeric => "numeric",
            Kind::Text => "text",
            Kind::Date => "date",
        },
        total: h.total,
        skipped: h.skipped,
        summary: h.summary.as_ref(),
        clusters: (h.kind == Kind::Text).then_some(h.clusters),
        buckets: h
            .bars
            .iter()
            .map(|b| JsonBar {
                label: &b.label,
                count: b.count,
                percent: if h.total > 0 {
                    (b.count as f64 * 10_000.0 / h.total as f64).round() / 100.0
                } else {
                    0.0
                },
                lo: b.lo,
                hi: b.hi,
                variants: &b.variants,
            })
            .collect(),
    };
    let text = serde_json::to_string_pretty(&report).map_err(io::Error::other)?;
    writeln!(out, "{text}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Bar;

    #[test]
    fn bar_resolution() {
        assert_eq!(bar_string(10, 10, 4), "████");
        assert_eq!(bar_string(5, 10, 4), "██");
        assert_eq!(bar_string(3, 10, 4), "█▎"); // 0.3 * 32 = 9.6 -> 10 eighths = 1 + 2/8
        assert_eq!(bar_string(0, 10, 4), "");
        assert_eq!(bar_string(1, 1_000_000, 4), "▏"); // never invisible
    }

    #[test]
    fn truncation_respects_width() {
        assert_eq!(truncate_to_width("short", 10), "short");
        assert_eq!(truncate_to_width("abcdefghij", 5), "abcd…");
        assert_eq!(truncate_to_width("日本語のテキスト", 7), "日本語…");
    }

    #[test]
    fn rows_have_equal_display_width() {
        let bars = ["short", "a much longer label", "日本語"]
            .iter()
            .enumerate()
            .map(|(i, l)| Bar {
                label: l.to_string(),
                display: l.to_string(),
                count: (i + 1) * 7,
                ..Bar::default()
            })
            .collect();
        let h = Histogram {
            kind: Kind::Text,
            bars,
            total: 42,
            skipped: 0,
            summary: None,
            clusters: 3,
            footer: None,
        };
        let mut buf = Vec::new();
        render(
            &h,
            &RenderOpts {
                width: 60,
                color: false,
            },
            &mut buf,
        )
        .unwrap();
        let text = String::from_utf8(buf).unwrap();
        let widths: Vec<usize> = text.lines().take(3).map(|l| l.width()).collect();
        assert!(widths.iter().all(|w| *w == widths[0]), "{widths:?}\n{text}");
        assert!(text.contains("3 clusters"));
    }

    #[test]
    fn json_output_is_valid() {
        let h = Histogram {
            kind: Kind::Text,
            bars: vec![Bar {
                label: "x".into(),
                display: "x".into(),
                count: 1,
                ..Bar::default()
            }],
            total: 1,
            skipped: 0,
            summary: None,
            clusters: 1,
            footer: None,
        };
        let mut buf = Vec::new();
        render_json(&h, &mut buf).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&buf).unwrap();
        assert_eq!(v["kind"], "text");
        assert_eq!(v["buckets"][0]["percent"], 100.0);
    }
}
