//! Numeric input: parse, summarise and sort values into buckets.

use anyhow::{bail, Result};

use crate::model::{Bar, Histogram, Kind, Summary};

const MAX_BUCKETS: usize = 10_000;

#[derive(Debug, Default, Clone)]
pub struct NumericOpts {
    pub buckets: Option<usize>,
    pub bin_width: Option<f64>,
    pub edges: Option<Vec<f64>>,
    pub min: Option<f64>,
    pub max: Option<f64>,
}

/// Parse every item as a finite number. Returns the numbers and how many
/// items were not numbers (`inf` and `NaN` count as not numbers).
pub fn parse_all(items: &[String]) -> (Vec<f64>, usize) {
    let mut ok = Vec::with_capacity(items.len());
    let mut bad = 0;
    for s in items {
        match s.parse::<f64>() {
            Ok(v) if v.is_finite() => ok.push(v),
            _ => bad += 1,
        }
    }
    (ok, bad)
}

/// Descriptive statistics. `values` must not be empty.
pub fn summarize(values: &[f64]) -> Summary {
    let n = values.len();
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let mean = sorted.iter().sum::<f64>() / n as f64;
    let var = sorted.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / n as f64;
    let median = if n % 2 == 1 {
        sorted[n / 2]
    } else {
        (sorted[n / 2 - 1] + sorted[n / 2]) / 2.0
    };
    Summary {
        count: n,
        min: sorted[0],
        max: sorted[n - 1],
        mean,
        median,
        stddev: var.sqrt(),
    }
}

/// Sturges' rule, which is a reasonable default for small to medium inputs.
fn sturges(n: usize) -> usize {
    (((n as f64).log2().ceil() as usize) + 1).clamp(1, 50)
}

/// Compute bucket edges: `edges.len() - 1` buckets, each `[edge[i], edge[i+1])`,
/// except the last one which also includes its upper edge.
fn make_edges(n_values: usize, summary: &Summary, o: &NumericOpts) -> Result<Vec<f64>> {
    if let Some(e) = &o.edges {
        if e.len() < 2 {
            bail!("--edges needs at least two values");
        }
        if e.iter().any(|v| !v.is_finite()) {
            bail!("--edges must be finite numbers");
        }
        if e.windows(2).any(|w| w[0] >= w[1]) {
            bail!("--edges must be strictly increasing");
        }
        return Ok(e.clone());
    }

    let lo = o.min.unwrap_or(summary.min);
    let hi = o.max.unwrap_or(summary.max);
    if lo > hi {
        bail!("--min ({lo}) is greater than --max ({hi})");
    }
    if lo == hi {
        return Ok(vec![lo, hi]);
    }

    let (n, width) = match (o.bin_width, o.buckets) {
        (Some(w), _) => {
            if !(w > 0.0 && w.is_finite()) {
                bail!("--bin-width must be a positive number");
            }
            let n = ((hi - lo) / w).ceil().max(1.0);
            if n > MAX_BUCKETS as f64 {
                bail!(
                    "--bin-width {w} would need {n:.0} buckets (limit {MAX_BUCKETS}); use a wider bucket"
                );
            }
            (n as usize, w)
        }
        (None, Some(b)) => {
            if b == 0 || b > MAX_BUCKETS {
                bail!("--buckets must be between 1 and {MAX_BUCKETS}");
            }
            (b, (hi - lo) / b as f64)
        }
        (None, None) => {
            let b = sturges(n_values);
            (b, (hi - lo) / b as f64)
        }
    };

    let mut edges: Vec<f64> = (0..=n).map(|i| lo + width * i as f64).collect();
    // Avoid floating point drift at the top end.
    let last = edges.last_mut().unwrap();
    if o.bin_width.is_none() || *last < hi {
        *last = hi;
    }
    Ok(edges)
}

/// Format bucket edges with a consistent number of decimals.
pub fn format_edges(edges: &[f64]) -> Vec<String> {
    let norm = |e: f64| if e == 0.0 { 0.0 } else { e }; // turn -0.0 into 0.0
    let max_abs = edges.iter().fold(0.0f64, |m, e| m.max(e.abs()));
    let min_nonzero = edges
        .iter()
        .map(|e| e.abs())
        .filter(|e| *e > 0.0)
        .fold(f64::INFINITY, f64::min);

    if max_abs >= 1e9 || (min_nonzero.is_finite() && min_nonzero < 1e-4) {
        return edges.iter().map(|e| format!("{:.3e}", norm(*e))).collect();
    }
    if edges.iter().all(|e| e.fract() == 0.0) {
        return edges.iter().map(|e| format!("{:.0}", norm(*e))).collect();
    }
    let step = edges
        .windows(2)
        .map(|w| w[1] - w[0])
        .filter(|d| *d > 0.0)
        .fold(f64::INFINITY, f64::min);
    // Show roughly two significant digits of the bucket width. Labels are
    // rounded for display only; the JSON output carries the exact bounds.
    let decimals = if step.is_finite() {
        (1.0 - step.log10().floor()).max(1.0) as usize
    } else {
        2
    };
    edges
        .iter()
        .map(|e| format!("{:.*}", decimals.min(10), norm(*e)))
        .collect()
}

/// Build the histogram. `values` must not be empty.
pub fn build(values: &[f64], skipped: usize, o: &NumericOpts) -> Result<Histogram> {
    let summary = summarize(values);
    let edges = make_edges(values.len(), &summary, o)?;
    let nb = edges.len() - 1;
    let first = edges[0];
    let last = edges[nb];

    let mut counts = vec![0usize; nb];
    let (mut under, mut over) = (0usize, 0usize);
    for &v in values {
        if v < first {
            under += 1;
        } else if v > last {
            over += 1;
        } else {
            // Number of edges <= v, minus one, is the bucket index. A value
            // equal to the final edge belongs to the last bucket.
            let idx = edges.partition_point(|e| *e <= v).saturating_sub(1);
            counts[idx.min(nb - 1)] += 1;
        }
    }

    let labels = format_edges(&edges);
    let w = labels.iter().map(|s| s.len()).max().unwrap_or(0);

    let mut bars = Vec::with_capacity(nb + 2);
    if under > 0 {
        let label = format!("(-inf, {})", labels[0]);
        bars.push(Bar {
            display: label.clone(),
            label,
            count: under,
            lo: None,
            hi: Some(first),
            variants: Vec::new(),
        });
    }
    for (i, &count) in counts.iter().enumerate() {
        let close = if i == nb - 1 { ']' } else { ')' };
        bars.push(Bar {
            label: format!("[{}, {}{}", labels[i], labels[i + 1], close),
            display: format!("[{:>w$}, {:>w$}{}", labels[i], labels[i + 1], close, w = w),
            count,
            lo: Some(edges[i]),
            hi: Some(edges[i + 1]),
            variants: Vec::new(),
        });
    }
    if over > 0 {
        let label = format!("({}, +inf)", labels[nb]);
        bars.push(Bar {
            display: label.clone(),
            label,
            count: over,
            lo: Some(last),
            hi: None,
            variants: Vec::new(),
        });
    }

    Ok(Histogram {
        kind: Kind::Numeric,
        bars,
        total: values.len(),
        skipped,
        summary: Some(summary),
        clusters: 0,
        footer: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counts(h: &Histogram) -> Vec<usize> {
        h.bars.iter().map(|b| b.count).collect()
    }

    fn opts() -> NumericOpts {
        NumericOpts::default()
    }

    #[test]
    fn equal_width_buckets_include_max_in_last() {
        let v: Vec<f64> = (0..=10).map(f64::from).collect();
        let h = build(
            &v,
            0,
            &NumericOpts {
                buckets: Some(2),
                ..opts()
            },
        )
        .unwrap();
        // [0,5) holds 0..4, [5,10] holds 5..10
        assert_eq!(counts(&h), vec![5, 6]);
        assert_eq!(h.bars[1].label, "[5, 10]");
    }

    #[test]
    fn explicit_edges_with_under_and_over() {
        let v = [-5.0, 0.0, 9.9, 10.0, 50.0, 100.0, 101.0, 7000.0];
        let h = build(
            &v,
            0,
            &NumericOpts {
                edges: Some(vec![0.0, 10.0, 100.0]),
                ..opts()
            },
        )
        .unwrap();
        assert_eq!(counts(&h), vec![1, 2, 3, 2]);
        assert_eq!(h.bars[0].label, "(-inf, 0)");
        assert_eq!(h.bars[3].label, "(100, +inf)");
    }

    #[test]
    fn bin_width_covers_the_whole_range() {
        let v = [0.0, 1.0, 2.5, 4.9, 5.0];
        let h = build(
            &v,
            0,
            &NumericOpts {
                bin_width: Some(2.0),
                ..opts()
            },
        )
        .unwrap();
        // edges 0,2,4,6
        assert_eq!(counts(&h), vec![2, 1, 2]);
    }

    #[test]
    fn min_max_clip_into_under_over() {
        let v: Vec<f64> = (1..=10).map(f64::from).collect();
        let h = build(
            &v,
            0,
            &NumericOpts {
                buckets: Some(2),
                min: Some(3.0),
                max: Some(8.0),
                ..opts()
            },
        )
        .unwrap();
        assert_eq!(counts(&h), vec![2, 3, 3, 2]); // under, [3,5.5), [5.5,8], over
    }

    #[test]
    fn identical_values_make_one_bucket() {
        let h = build(&[4.0, 4.0, 4.0], 0, &opts()).unwrap();
        assert_eq!(counts(&h), vec![3]);
        assert_eq!(h.bars[0].label, "[4, 4]");
    }

    #[test]
    fn every_value_is_counted() {
        let v: Vec<f64> = (0..997).map(|i| (i as f64 * 0.37).sin() * 100.0).collect();
        let h = build(&v, 0, &opts()).unwrap();
        assert_eq!(counts(&h).iter().sum::<usize>(), v.len());
    }

    #[test]
    fn rejects_bad_options() {
        let v = [1.0, 2.0];
        let bad = |o: NumericOpts| build(&v, 0, &o).is_err();
        assert!(bad(NumericOpts {
            edges: Some(vec![1.0]),
            ..opts()
        }));
        assert!(bad(NumericOpts {
            edges: Some(vec![3.0, 2.0]),
            ..opts()
        }));
        assert!(bad(NumericOpts {
            bin_width: Some(0.0),
            ..opts()
        }));
        assert!(bad(NumericOpts {
            bin_width: Some(1e-9),
            ..opts()
        }));
        assert!(bad(NumericOpts {
            buckets: Some(0),
            ..opts()
        }));
        assert!(bad(NumericOpts {
            min: Some(5.0),
            max: Some(1.0),
            ..opts()
        }));
    }

    #[test]
    fn parses_numbers_and_rejects_non_finite() {
        let items: Vec<String> = ["1", "-2.5", "1e3", "abc", "NaN", "inf", ""]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let (ok, bad) = parse_all(&items);
        assert_eq!(ok, vec![1.0, -2.5, 1000.0]);
        assert_eq!(bad, 4);
    }

    #[test]
    fn summary_statistics() {
        let s = summarize(&[1.0, 2.0, 3.0, 4.0]);
        assert_eq!(s.count, 4);
        assert_eq!(s.min, 1.0);
        assert_eq!(s.max, 4.0);
        assert_eq!(s.mean, 2.5);
        assert_eq!(s.median, 2.5);
        assert!((s.stddev - 1.118_033_988).abs() < 1e-6);
    }

    #[test]
    fn edge_formatting() {
        assert_eq!(format_edges(&[0.0, 10.0, 20.0]), vec!["0", "10", "20"]);
        assert_eq!(format_edges(&[0.0, 0.5, 1.0]), vec!["0.00", "0.50", "1.00"]);
        assert_eq!(format_edges(&[-0.0, 2.5, 5.0]), vec!["0.0", "2.5", "5.0"]);
        assert_eq!(format_edges(&[0.0, 5e9]), vec!["0.000e0", "5.000e9"]);
    }
}
