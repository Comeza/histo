//! Text input: group lines (or words) into clusters.
//!
//! Clustering happens in up to two stages:
//! 1. exact grouping, optionally case-insensitive;
//! 2. optional fuzzy merging: groups are visited from most to least frequent,
//!    and each joins the most similar existing cluster if the similarity of
//!    their representatives (1 - edit distance / longer length) reaches the
//!    threshold, otherwise it starts a new cluster.

use std::collections::HashMap;

use clap::ValueEnum;

use crate::model::{Bar, Histogram, Kind, Variant};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum SortOrder {
    /// Most frequent first
    Count,
    /// Alphabetical
    Alpha,
}

#[derive(Debug, Clone)]
pub struct TextOpts {
    pub ignore_case: bool,
    pub fuzzy: Option<f64>,
    pub words: bool,
    pub top: Option<usize>,
    pub sort: SortOrder,
}

struct Cluster {
    /// Representative used for fuzzy comparison.
    rep: Vec<char>,
    count: usize,
    first_seen: usize,
    variants: HashMap<String, usize>,
}

/// Turn lines into the items to be counted: either the lines themselves,
/// or the words they contain.
pub fn tokens(items: &[String], words: bool) -> Vec<String> {
    if !words {
        return items.to_vec();
    }
    items
        .iter()
        .flat_map(|line| {
            line.split(|c: char| !(c.is_alphanumeric() || c == '\'' || c == '-'))
                .map(|w| w.trim_matches(|c| c == '\'' || c == '-'))
                .filter(|w| !w.is_empty())
        })
        .map(str::to_string)
        .collect()
}

fn levenshtein(a: &[char], b: &[char]) -> usize {
    if a.is_empty() {
        return b.len();
    }
    if b.is_empty() {
        return a.len();
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0; b.len() + 1];
    for (i, ca) in a.iter().enumerate() {
        cur[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            cur[j + 1] = (prev[j] + cost).min(prev[j + 1] + 1).min(cur[j] + 1);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

/// Similarity in 0..=1, or None if it is certainly below `threshold`.
fn similarity(a: &[char], b: &[char], threshold: f64) -> Option<f64> {
    let longest = a.len().max(b.len());
    if longest == 0 {
        return Some(1.0);
    }
    // Cheap pruning: the edit distance is at least the length difference.
    let len_gap = a.len().abs_diff(b.len()) as f64 / longest as f64;
    if 1.0 - len_gap + 1e-9 < threshold {
        return None;
    }
    let s = 1.0 - levenshtein(a, b) as f64 / longest as f64;
    (s + 1e-9 >= threshold).then_some(s)
}

fn merge_fuzzy(mut groups: Vec<Cluster>, threshold: f64) -> Vec<Cluster> {
    groups.sort_by(|a, b| {
        b.count
            .cmp(&a.count)
            .then(a.first_seen.cmp(&b.first_seen))
    });
    let mut out: Vec<Cluster> = Vec::new();
    for g in groups {
        let mut best: Option<(usize, f64)> = None;
        for (i, c) in out.iter().enumerate() {
            if let Some(s) = similarity(&c.rep, &g.rep, threshold) {
                if best.is_none_or(|(_, bs)| s > bs) {
                    best = Some((i, s));
                }
            }
        }
        match best {
            Some((i, _)) => {
                let c = &mut out[i];
                c.count += g.count;
                for (text, n) in g.variants {
                    *c.variants.entry(text).or_insert(0) += n;
                }
            }
            None => out.push(g),
        }
    }
    out
}

fn by_count(a: &Bar, b: &Bar) -> std::cmp::Ordering {
    b.count.cmp(&a.count).then_with(|| a.label.cmp(&b.label))
}

fn by_alpha(a: &Bar, b: &Bar) -> std::cmp::Ordering {
    a.label
        .to_lowercase()
        .cmp(&b.label.to_lowercase())
        .then_with(|| a.label.cmp(&b.label))
}

pub fn build(items: &[String], skipped: usize, o: &TextOpts) -> Histogram {
    let toks = tokens(items, o.words);

    // Stage 1: exact grouping.
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut groups: Vec<Cluster> = Vec::new();
    for t in &toks {
        let key = if o.ignore_case {
            t.to_lowercase()
        } else {
            t.clone()
        };
        let gi = match index.get(&key) {
            Some(&i) => i,
            None => {
                let i = groups.len();
                groups.push(Cluster {
                    rep: key.chars().collect(),
                    count: 0,
                    first_seen: i,
                    variants: HashMap::new(),
                });
                index.insert(key, i);
                i
            }
        };
        groups[gi].count += 1;
        *groups[gi].variants.entry(t.clone()).or_insert(0) += 1;
    }

    // Stage 2: fuzzy merging.
    let clusters = match o.fuzzy {
        Some(t) => merge_fuzzy(groups, t),
        None => groups,
    };
    let n_clusters = clusters.len();

    let mut bars: Vec<Bar> = clusters
        .into_iter()
        .map(|c| {
            let mut variants: Vec<Variant> = c
                .variants
                .into_iter()
                .map(|(text, count)| Variant { text, count })
                .collect();
            variants.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.text.cmp(&b.text)));
            let label = variants[0].text.clone();
            let merged = variants.len() > 1;
            let display = if merged {
                format!("{} (+{})", label, variants.len() - 1)
            } else {
                label.clone()
            };
            Bar {
                label,
                display,
                count: c.count,
                lo: None,
                hi: None,
                variants: if merged { variants } else { Vec::new() },
            }
        })
        .collect();

    // --top always keeps the most frequent clusters, whatever the display order.
    bars.sort_by(by_count);
    let mut other = None;
    if let Some(n) = o.top {
        if bars.len() > n {
            let rest = bars.split_off(n);
            let label = format!("(other: {} clusters)", rest.len());
            other = Some(Bar {
                display: label.clone(),
                label,
                count: rest.iter().map(|b| b.count).sum(),
                ..Bar::default()
            });
        }
    }
    if o.sort == SortOrder::Alpha {
        bars.sort_by(by_alpha);
    }
    bars.extend(other);

    Histogram {
        kind: Kind::Text,
        bars,
        total: toks.len(),
        skipped,
        summary: None,
        clusters: n_clusters,
        footer: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| x.to_string()).collect()
    }

    fn opts() -> TextOpts {
        TextOpts {
            ignore_case: false,
            fuzzy: None,
            words: false,
            top: None,
            sort: SortOrder::Count,
        }
    }

    fn summary(h: &Histogram) -> Vec<(String, usize)> {
        h.bars.iter().map(|b| (b.label.clone(), b.count)).collect()
    }

    #[test]
    fn exact_counts_sorted_by_frequency_then_label() {
        let h = build(&items(&["b", "a", "b", "c", "a", "b"]), 0, &opts());
        assert_eq!(
            summary(&h),
            vec![("b".into(), 3), ("a".into(), 2), ("c".into(), 1)]
        );
        assert_eq!(h.total, 6);
        assert_eq!(h.clusters, 3);
    }

    #[test]
    fn ignore_case_merges_and_picks_most_common_spelling() {
        let o = TextOpts {
            ignore_case: true,
            ..opts()
        };
        let h = build(&items(&["Error", "error", "error", "ERROR", "ok"]), 0, &o);
        assert_eq!(summary(&h)[0], ("error".into(), 4));
        assert_eq!(h.bars[0].display, "error (+2)");
        assert_eq!(h.bars[0].variants.len(), 3);
    }

    #[test]
    fn case_sensitive_by_default() {
        let h = build(&items(&["A", "a"]), 0, &opts());
        assert_eq!(h.clusters, 2);
    }

    #[test]
    fn fuzzy_merges_near_duplicates_only() {
        let o = TextOpts {
            fuzzy: Some(0.8),
            ..opts()
        };
        let h = build(
            &items(&[
                "connection refused",
                "connection refused",
                "connection refusd",
                "connection reffused",
                "timeout",
            ]),
            0,
            &o,
        );
        assert_eq!(
            summary(&h),
            vec![("connection refused".into(), 4), ("timeout".into(), 1)]
        );
        assert_eq!(h.bars[0].variants.len(), 3);
    }

    #[test]
    fn fuzzy_threshold_one_means_exact() {
        let o = TextOpts {
            fuzzy: Some(1.0),
            ..opts()
        };
        let h = build(&items(&["color", "colour"]), 0, &o);
        assert_eq!(h.clusters, 2);
    }

    #[test]
    fn top_collapses_the_rest_into_other() {
        let o = TextOpts {
            top: Some(2),
            ..opts()
        };
        let h = build(&items(&["a", "a", "a", "b", "b", "c", "d"]), 0, &o);
        assert_eq!(
            summary(&h),
            vec![
                ("a".into(), 3),
                ("b".into(), 2),
                ("(other: 2 clusters)".into(), 2)
            ]
        );
        assert_eq!(h.clusters, 4);
    }

    #[test]
    fn alpha_sort_keeps_top_selection() {
        let o = TextOpts {
            top: Some(2),
            sort: SortOrder::Alpha,
            ..opts()
        };
        let h = build(&items(&["z", "z", "z", "a", "a", "m"]), 0, &o);
        let labels: Vec<_> = h.bars.iter().map(|b| b.label.as_str()).collect();
        assert_eq!(labels, vec!["a", "z", "(other: 1 clusters)"]);
    }

    #[test]
    fn words_mode_splits_lines() {
        let t = tokens(&items(&["The cat, the dog.", "don't -stop- it"]), true);
        assert_eq!(t, vec!["The", "cat", "the", "dog", "don't", "stop", "it"]);
    }

    #[test]
    fn levenshtein_basics() {
        let d = |a: &str, b: &str| {
            levenshtein(
                &a.chars().collect::<Vec<_>>(),
                &b.chars().collect::<Vec<_>>(),
            )
        };
        assert_eq!(d("", "abc"), 3);
        assert_eq!(d("kitten", "sitting"), 3);
        assert_eq!(d("same", "same"), 0);
        assert_eq!(d("über", "uber"), 1);
    }
}
