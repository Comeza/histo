//! Data shared between the analysis modules and the renderer.

use serde::Serialize;

/// One spelling of a text cluster, with how often it occurred.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Variant {
    pub text: String,
    pub count: usize,
}

/// One row of the histogram.
#[derive(Debug, Clone, Default)]
pub struct Bar {
    /// Clean label, used for machine-readable output.
    pub label: String,
    /// Label shown in the terminal (aligned / annotated).
    pub display: String,
    pub count: usize,
    /// Numeric buckets only: lower and upper bound (None = unbounded).
    pub lo: Option<f64>,
    pub hi: Option<f64>,
    /// Text clusters only: the distinct spellings merged into this bar
    /// (empty when the cluster has a single spelling).
    pub variants: Vec<Variant>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Summary {
    pub count: usize,
    pub min: f64,
    pub max: f64,
    pub mean: f64,
    pub median: f64,
    pub stddev: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Numeric,
    Text,
    Date,
}

#[derive(Debug, Clone)]
pub struct Histogram {
    pub kind: Kind,
    pub bars: Vec<Bar>,
    /// Number of values / items that were counted.
    pub total: usize,
    /// Lines that could not be used (non-numeric, missing field, ...).
    pub skipped: usize,
    pub summary: Option<Summary>,
    /// Text only: number of clusters before `--top` truncation.
    pub clusters: usize,
    /// Date only: the line printed below the bars.
    pub footer: Option<String>,
}
