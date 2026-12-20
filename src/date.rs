//! Date input: parse timestamps and count them per day, week, month or year.
//!
//! Only the calendar date matters. Timestamps that carry a UTC offset are
//! read as the wall-clock date that was written (no timezone conversion);
//! Unix timestamps (`--epoch`) are read as UTC.

use std::cell::Cell;
use std::collections::BTreeMap;

use anyhow::{bail, Result};
use chrono::format::{Item, StrftimeItems};
use chrono::{DateTime, Datelike, Duration, Months, NaiveDate, NaiveDateTime};
use clap::ValueEnum;

use crate::model::{Bar, Histogram, Kind};

/// The bar view has one row per period; refuse to print an absurd number.
const MAX_BAR_ROWS: usize = 5000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Period {
    Day,
    Week,
    Month,
    Year,
}

impl Period {
    pub fn noun(self) -> &'static str {
        match self {
            Period::Day => "day",
            Period::Week => "week",
            Period::Month => "month",
            Period::Year => "year",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum WeekStart {
    Mon,
    Sun,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum View {
    /// Calendar or grid with colored cells
    Heatmap,
    /// One bar per period
    Bars,
}

// ---------------------------------------------------------------- parsing

const OFFSET_FORMATS: &[&str] = &[
    "%Y-%m-%d %H:%M:%S%.f %z",
    "%Y-%m-%dT%H:%M:%S%.f%z",
    "%d/%b/%Y:%H:%M:%S %z",
];

const DATETIME_FORMATS: &[&str] = &[
    "%Y-%m-%dT%H:%M:%S%.f",
    "%Y-%m-%d %H:%M:%S%.f",
    "%Y-%m-%dT%H:%M",
    "%Y-%m-%d %H:%M",
    "%Y/%m/%d %H:%M:%S",
    "%d.%m.%Y %H:%M:%S",
    "%d.%m.%Y %H:%M",
    "%d/%b/%Y:%H:%M:%S",
];

const DATE_FORMATS: &[&str] = &[
    "%Y-%m-%d",
    "%Y/%m/%d",
    "%d.%m.%Y",
    "%d %b %Y",
    "%d-%b-%Y",
    "%b %d, %Y",
];

pub struct DateParser {
    /// Custom strftime format (replaces auto-detection).
    format: Option<String>,
    /// Read numbers as Unix timestamps.
    epoch: bool,
    /// The auto-detection strategy that matched last. Inputs are nearly
    /// always uniform, so trying it first makes most lines a single attempt.
    last: Cell<usize>,
}

impl DateParser {
    pub fn new(format: Option<String>, epoch: bool) -> Self {
        DateParser {
            format,
            epoch,
            last: Cell::new(0),
        }
    }

    pub fn parse(&self, raw: &str) -> Option<NaiveDate> {
        let s = raw
            .trim()
            .trim_matches(|c| matches!(c, '[' | ']' | '"' | '\''));
        if s.is_empty() {
            return None;
        }
        if let Some(f) = &self.format {
            return parse_with(s, f);
        }
        if self.epoch {
            return parse_epoch(s);
        }
        self.parse_auto(s)
    }

    fn parse_auto(&self, s: &str) -> Option<NaiveDate> {
        let start = self.last.get();
        for k in 0..STRATEGIES {
            let i = (start + k) % STRATEGIES;
            // The year check guards against lines like version numbers ("1.2.3").
            let found = try_strategy(i, s).filter(|d| (1000..=9999).contains(&d.year()));
            if found.is_some() {
                self.last.set(i);
                return found;
            }
        }
        None
    }
}

/// Reject strftime formats chrono can't interpret, instead of silently
/// treating every line as "not a date".
pub fn validate_format(f: &str) -> Result<()> {
    if StrftimeItems::new(f).any(|i| matches!(i, Item::Error)) {
        bail!("invalid --date-format '{f}' (expected strftime specifiers like %Y-%m-%d)");
    }
    Ok(())
}

fn parse_with(s: &str, f: &str) -> Option<NaiveDate> {
    if let Ok(dt) = DateTime::parse_from_str(s, f) {
        return Some(dt.naive_local().date());
    }
    if let Ok(dt) = NaiveDateTime::parse_from_str(s, f) {
        return Some(dt.date());
    }
    NaiveDate::parse_from_str(s, f).ok()
}

fn parse_epoch(s: &str) -> Option<NaiveDate> {
    let v: f64 = s.parse().ok()?;
    if !v.is_finite() {
        return None;
    }
    // Values this large can only be milliseconds (1e11 s is the year 5138).
    let secs = if v.abs() >= 1e11 { v / 1000.0 } else { v };
    DateTime::from_timestamp(secs.floor() as i64, 0).map(|d| d.date_naive())
}

// Auto-detection strategies, in the order they are numbered:
// 0 RFC 3339, 1 RFC 2822, then OFFSET_FORMATS, DATETIME_FORMATS,
// DATE_FORMATS, and finally "YYYY-MM".
const STRATEGIES: usize =
    2 + OFFSET_FORMATS.len() + DATETIME_FORMATS.len() + DATE_FORMATS.len() + 1;

fn try_strategy(i: usize, s: &str) -> Option<NaiveDate> {
    let i = match i {
        0 => {
            return DateTime::parse_from_rfc3339(s)
                .ok()
                .map(|d| d.naive_local().date())
        }
        1 => {
            return DateTime::parse_from_rfc2822(s)
                .ok()
                .map(|d| d.naive_local().date())
        }
        _ => i - 2,
    };
    if let Some(f) = OFFSET_FORMATS.get(i) {
        return DateTime::parse_from_str(s, f)
            .ok()
            .map(|d| d.naive_local().date());
    }
    let i = i - OFFSET_FORMATS.len();
    if let Some(f) = DATETIME_FORMATS.get(i) {
        return NaiveDateTime::parse_from_str(s, f).ok().map(|d| d.date());
    }
    let i = i - DATETIME_FORMATS.len();
    if let Some(f) = DATE_FORMATS.get(i) {
        return NaiveDate::parse_from_str(s, f).ok();
    }
    // "2026-12" means the month
    if s.len() == 7 && s.as_bytes()[4] == b'-' {
        return NaiveDate::parse_from_str(&format!("{s}-01"), "%Y-%m-%d").ok();
    }
    None
}

/// Parse every item. Returns the dates and how many items were not dates.
pub fn parse_all(items: &[String], parser: &DateParser) -> (Vec<NaiveDate>, usize) {
    let mut ok = Vec::with_capacity(items.len());
    let mut bad = 0;
    for s in items {
        match parser.parse(s) {
            Some(d) => ok.push(d),
            None => bad += 1,
        }
    }
    (ok, bad)
}

/// Parse every item, giving up at the first one that is not a date. Cheap for
/// inputs that are obviously not dates.
pub fn parse_strict(items: &[String], parser: &DateParser) -> Option<Vec<NaiveDate>> {
    items.iter().map(|s| parser.parse(s)).collect()
}

// ---------------------------------------------------------------- periods

/// How many days after the start of its week `d` falls (0 = first day).
pub fn days_since_week_start(d: NaiveDate, ws: WeekStart) -> i64 {
    i64::from(match ws {
        WeekStart::Mon => d.weekday().num_days_from_monday(),
        WeekStart::Sun => d.weekday().num_days_from_sunday(),
    })
}

/// First day of the period containing `d`.
pub fn period_start(d: NaiveDate, p: Period, ws: WeekStart) -> NaiveDate {
    match p {
        Period::Day => d,
        Period::Week => d - Duration::days(days_since_week_start(d, ws)),
        Period::Month => d.with_day(1).expect("day 1 exists"),
        Period::Year => NaiveDate::from_ymd_opt(d.year(), 1, 1).expect("Jan 1 exists"),
    }
}

fn next_period(d: NaiveDate, p: Period) -> Option<NaiveDate> {
    match p {
        Period::Day => d.checked_add_signed(Duration::days(1)),
        Period::Week => d.checked_add_signed(Duration::days(7)),
        Period::Month => d.checked_add_months(Months::new(1)),
        Period::Year => d.checked_add_months(Months::new(12)),
    }
}

fn label(d: NaiveDate, p: Period) -> String {
    match p {
        Period::Day | Period::Week => d.format("%Y-%m-%d").to_string(),
        Period::Month => d.format("%Y-%m").to_string(),
        Period::Year => d.format("%Y").to_string(),
    }
}

// ------------------------------------------------------------------- data

/// Counts per calendar day. Always non-empty.
pub struct DateData {
    days: BTreeMap<NaiveDate, usize>,
    pub total: usize,
    pub skipped: usize,
    pub week_start: WeekStart,
}

impl DateData {
    pub fn new(dates: &[NaiveDate], skipped: usize, week_start: WeekStart) -> Self {
        let mut days = BTreeMap::new();
        for d in dates {
            *days.entry(*d).or_insert(0) += 1;
        }
        DateData {
            days,
            total: dates.len(),
            skipped,
            week_start,
        }
    }

    pub fn days(&self) -> &BTreeMap<NaiveDate, usize> {
        &self.days
    }

    pub fn first(&self) -> NaiveDate {
        *self.days.keys().next().expect("non-empty")
    }

    pub fn last(&self) -> NaiveDate {
        *self.days.keys().next_back().expect("non-empty")
    }

    pub fn day_count(&self, d: NaiveDate) -> usize {
        self.days.get(&d).copied().unwrap_or(0)
    }

    /// Counts keyed by the first day of each period (periods without data
    /// are absent).
    pub fn per_period(&self, p: Period) -> BTreeMap<NaiveDate, usize> {
        let mut out = BTreeMap::new();
        for (d, n) in &self.days {
            *out.entry(period_start(*d, p, self.week_start)).or_insert(0) += n;
        }
        out
    }

    /// A period that suits the date range: days up to about three years,
    /// then months, then years.
    pub fn default_period(&self) -> Period {
        let span = (self.last() - self.first()).num_days();
        if span <= 3 * 366 {
            Period::Day
        } else if span <= 40 * 366 {
            Period::Month
        } else {
            Period::Year
        }
    }

    pub fn summary_line(&self, p: Period) -> String {
        let counts = self.per_period(p);
        let mut busiest = (self.first(), 0usize);
        for (d, n) in &counts {
            if *n > busiest.1 {
                busiest = (*d, *n);
            }
        }
        format!(
            "{} date{} from {} to {}, busiest {}: {} ({})",
            self.total,
            if self.total == 1 { "" } else { "s" },
            self.first(),
            self.last(),
            p.noun(),
            label(busiest.0, p),
            busiest.1,
        )
    }

    /// One bar per period from the first to the last, empty periods included.
    pub fn to_histogram(&self, p: Period) -> Result<Histogram> {
        let counts = self.per_period(p);
        let first = *counts.keys().next().expect("non-empty");
        let last = *counts.keys().next_back().expect("non-empty");

        let mut bars = Vec::new();
        let mut d = first;
        while d <= last {
            if bars.len() >= MAX_BAR_ROWS {
                bail!(
                    "--by {} would need more than {MAX_BAR_ROWS} rows; use a coarser period \
                     or the heatmap view",
                    p.noun()
                );
            }
            let l = label(d, p);
            bars.push(Bar {
                display: l.clone(),
                label: l,
                count: counts.get(&d).copied().unwrap_or(0),
                ..Bar::default()
            });
            match next_period(d, p) {
                Some(n) => d = n,
                None => break,
            }
        }

        Ok(Histogram {
            kind: Kind::Date,
            bars,
            total: self.total,
            skipped: self.skipped,
            summary: None,
            clusters: 0,
            footer: Some(self.summary_line(p)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    fn auto(s: &str) -> Option<NaiveDate> {
        DateParser::new(None, false).parse(s)
    }

    #[test]
    fn mixed_formats_still_parse_after_the_hint_changes() {
        // The remembered strategy must never stop other formats from matching.
        let p = DateParser::new(None, false);
        let lines = [
            "2026-12-20",
            "20.12.2026",
            "2026-12-20T10:11:12Z",
            "2026-12-20",
            "Sun, 20 Dec 2026 10:11:12 +0000",
            "2026-12",
            "20/Dec/2026:10:11:12",
            "not a date",
            "2026-12-20",
        ];
        let got: Vec<_> = lines.iter().map(|l| p.parse(l)).collect();
        let day = Some(d(2026, 12, 20));
        assert_eq!(
            got,
            vec![
                day,
                day,
                day,
                day,
                day,
                Some(d(2026, 12, 1)),
                day,
                None,
                day
            ]
        );
    }

    #[test]
    fn strict_parsing_stops_at_the_first_bad_line() {
        let p = DateParser::new(None, false);
        let items = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            parse_strict(&items(&["2026-01-01", "2026-01-02"]), &p)
                .unwrap()
                .len(),
            2
        );
        assert!(parse_strict(&items(&["2026-01-01", "oops"]), &p).is_none());
    }

    #[test]
    fn detects_common_formats() {
        let want = Some(d(2026, 12, 20));
        for s in [
            "2026-12-20",
            "2026/12/20",
            "20.12.2026",
            "2026-12-20T10:11:12",
            "2026-12-20T10:11:12.345",
            "2026-12-20 10:11:12",
            "2026-12-20 10:11",
            "2026-12-20T10:11:12Z",
            "2026-12-20T10:11:12+05:30",
            "2026-12-20 10:11:12 +0100",
            "20 Dec 2026",
            "Dec 20, 2026",
            "Sun, 20 Dec 2026 10:11:12 +0000",
            "20/Dec/2026:10:11:12",
            "[20/Dec/2026:10:11:12",
            "\"2026-12-20\"",
        ] {
            assert_eq!(auto(s), want, "{s}");
        }
        assert_eq!(auto("2026-12"), Some(d(2026, 12, 1)));
    }

    #[test]
    fn offsets_keep_the_written_date() {
        // 23:30 at UTC-5 is already the next day in UTC; we keep the 20th.
        assert_eq!(auto("2026-12-20T23:30:00-05:00"), Some(d(2026, 12, 20)));
    }

    #[test]
    fn rejects_non_dates() {
        for s in [
            "",
            "hello",
            "12345",
            "1.5",
            "1.2.3",
            "2026-13-01",
            "2026-02-30",
        ] {
            assert_eq!(auto(s), None, "{s}");
        }
    }

    #[test]
    fn epoch_seconds_and_millis() {
        let p = DateParser::new(None, true);
        assert_eq!(p.parse("0"), Some(d(1970, 1, 1)));
        assert_eq!(p.parse("86400"), Some(d(1970, 1, 2)));
        // below 1e11, so these are seconds: 1000 days after the epoch
        assert_eq!(p.parse("86400000"), Some(d(1972, 9, 27)));
        assert_eq!(p.parse("1766188800"), Some(d(2025, 12, 20)));
        assert_eq!(p.parse("1766188800000"), Some(d(2025, 12, 20)));
        assert_eq!(p.parse("1766188800.9"), Some(d(2025, 12, 20)));
        assert_eq!(p.parse("abc"), None);
    }

    #[test]
    fn custom_format() {
        let p = DateParser::new(Some("%m/%d/%Y".into()), false);
        assert_eq!(p.parse("12/20/2026"), Some(d(2026, 12, 20)));
        assert_eq!(p.parse("2026-12-20"), None);
        let p = DateParser::new(Some("%d.%m.%y %H:%M".into()), false);
        assert_eq!(p.parse("20.12.26 08:00"), Some(d(2026, 12, 20)));
    }

    #[test]
    fn validates_format() {
        assert!(validate_format("%Y-%m-%d").is_ok());
        assert!(validate_format("%Q").is_err());
    }

    #[test]
    fn period_starts() {
        let sun = d(2026, 12, 20);
        assert_eq!(sun.weekday(), chrono::Weekday::Sun);
        assert_eq!(
            period_start(sun, Period::Week, WeekStart::Mon),
            d(2026, 12, 14)
        );
        assert_eq!(period_start(sun, Period::Week, WeekStart::Sun), sun);
        assert_eq!(
            period_start(sun, Period::Month, WeekStart::Mon),
            d(2026, 12, 1)
        );
        assert_eq!(
            period_start(sun, Period::Year, WeekStart::Mon),
            d(2026, 1, 1)
        );
        assert_eq!(period_start(sun, Period::Day, WeekStart::Mon), sun);
    }

    #[test]
    fn groups_by_period() {
        let dates = [
            d(2026, 12, 14),
            d(2026, 12, 20),
            d(2026, 12, 21), // next week when weeks start on Monday
            d(2027, 1, 5),
        ];
        let data = DateData::new(&dates, 0, WeekStart::Mon);
        let week = data.per_period(Period::Week);
        assert_eq!(week[&d(2026, 12, 14)], 2);
        assert_eq!(week[&d(2026, 12, 21)], 1);
        let month = data.per_period(Period::Month);
        assert_eq!(month[&d(2026, 12, 1)], 3);
        assert_eq!(month[&d(2027, 1, 1)], 1);
        assert_eq!(data.per_period(Period::Year).len(), 2);
        // Sunday-start weeks put the 20th and 21st together.
        let data = DateData::new(&dates, 0, WeekStart::Sun);
        assert_eq!(data.per_period(Period::Week)[&d(2026, 12, 20)], 2);
    }

    #[test]
    fn bars_include_empty_periods() {
        let data = DateData::new(
            &[d(2026, 1, 1), d(2026, 1, 3), d(2026, 1, 3)],
            0,
            WeekStart::Mon,
        );
        let h = data.to_histogram(Period::Day).unwrap();
        let rows: Vec<_> = h.bars.iter().map(|b| (b.label.as_str(), b.count)).collect();
        assert_eq!(
            rows,
            vec![("2026-01-01", 1), ("2026-01-02", 0), ("2026-01-03", 2)]
        );

        let data = DateData::new(&[d(2025, 11, 30), d(2026, 2, 1)], 0, WeekStart::Mon);
        let h = data.to_histogram(Period::Month).unwrap();
        let labels: Vec<_> = h.bars.iter().map(|b| b.label.as_str()).collect();
        assert_eq!(labels, vec!["2025-11", "2025-12", "2026-01", "2026-02"]);
    }

    #[test]
    fn bars_refuse_huge_ranges() {
        let data = DateData::new(&[d(2000, 1, 1), d(2026, 1, 1)], 0, WeekStart::Mon);
        assert!(data.to_histogram(Period::Day).is_err());
        assert!(data.to_histogram(Period::Week).is_ok());
    }

    #[test]
    fn default_period_follows_the_range() {
        let pick = |a, b| DateData::new(&[a, b], 0, WeekStart::Mon).default_period();
        assert_eq!(pick(d(2026, 1, 1), d(2026, 12, 31)), Period::Day);
        assert_eq!(pick(d(2020, 1, 1), d(2026, 12, 31)), Period::Month);
        assert_eq!(pick(d(1950, 1, 1), d(2026, 12, 31)), Period::Year);
    }

    #[test]
    fn summary_names_the_busiest_period() {
        let data = DateData::new(
            &[d(2026, 1, 1), d(2026, 2, 1), d(2026, 2, 9)],
            0,
            WeekStart::Mon,
        );
        assert_eq!(
            data.summary_line(Period::Month),
            "3 dates from 2026-01-01 to 2026-02-09, busiest month: 2026-02 (2)"
        );
    }
}
