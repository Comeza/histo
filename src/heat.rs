//! Heatmap output for date histograms.
//!
//! - day:   one calendar block per year, weekdays as rows and weeks as columns
//! - week:  one row per year, one column per week of the year
//! - month: one row per year, twelve columns
//! - year:  one row per decade, ten columns
//!
//! Cells are shaded in four levels relative to the busiest cell. Without
//! color the levels are drawn as `░ ▒ ▓ █`; cells with room for it also show
//! their count.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write};

use chrono::{Datelike, Duration, Months, NaiveDate};

use crate::date::{days_since_week_start, DateData, Period, WeekStart};
use crate::render::RenderOpts;

/// 256-color background / foreground per level 1..=4.
const BG: [u8; 4] = [23, 29, 35, 41];
const FG: [u8; 4] = [255, 255, 16, 16];
const SHADE: [&str; 5] = ["·", "░", "▒", "▓", "█"];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

/// Beyond this many rows only years that have data are shown.
const MAX_ROWS: usize = 60;
/// Width of the row label column ("2026" / "Mon") plus " │ ".
const LABEL_W: usize = 7;

pub fn render_heat(
    data: &DateData,
    period: Period,
    o: &RenderOpts,
    out: &mut impl Write,
) -> io::Result<()> {
    let max = match period {
        Period::Day => day_calendar(data, o, out)?,
        _ => render_matrix(&matrix_for(data, period), o, out)?,
    };
    writeln!(out)?;
    legend(max, o.color, out)?;
    writeln!(out, "{}", data.summary_line(period))
}

// ------------------------------------------------------------------ levels

/// Shade level 0..=4 of `count` relative to `max`; 0 only for no events.
pub fn level(count: usize, max: usize) -> usize {
    if count == 0 || max == 0 {
        0
    } else {
        (count * 4).div_ceil(max).clamp(1, 4)
    }
}

/// Inclusive range of counts that get `level` (None if no count does).
pub fn level_range(level: usize, max: usize) -> Option<(usize, usize)> {
    let lo = (level - 1) * max / 4 + 1;
    let hi = level * max / 4;
    (lo <= hi).then_some((lo, hi))
}

fn legend(max: usize, color: bool, out: &mut impl Write) -> io::Result<()> {
    let mut parts = vec![format!("{} 0", cell(Some(0), max, 1, false, color))];
    for l in 1..=4 {
        if let Some((lo, hi)) = level_range(l, max) {
            let range = if lo == hi {
                lo.to_string()
            } else {
                format!("{lo}–{hi}")
            };
            let swatch = if color {
                paint(BG[l - 1], FG[l - 1], "  ")
            } else {
                SHADE[l].to_string()
            };
            parts.push(format!("{swatch} {range}"));
        }
    }
    writeln!(out, "{}", parts.join("   "))
}

// ------------------------------------------------------------------- cells

fn paint(bg: u8, fg: u8, text: &str) -> String {
    format!("\x1b[48;5;{bg}m\x1b[38;5;{fg}m{text}\x1b[0m")
}

fn dim(text: &str) -> String {
    format!("\x1b[2m{text}\x1b[0m")
}

/// One cell, `w` columns wide. `None` is outside the data's date range.
/// With `numbers` the cell shows its count (right-aligned, one column gap).
fn cell(count: Option<usize>, max: usize, w: usize, numbers: bool, color: bool) -> String {
    let Some(c) = count else {
        return " ".repeat(w);
    };
    let l = level(c, max);
    if numbers {
        let dw = w - 1;
        if l == 0 {
            let z = format!("{:>dw$}", "·");
            return format!("{} ", if color { dim(&z) } else { z });
        }
        let n = format!("{c:>dw$}");
        if color {
            format!("{} ", paint(BG[l - 1], FG[l - 1], &n))
        } else {
            format!("{n}{}", SHADE[l])
        }
    } else if l == 0 {
        let dot = if color { dim("·") } else { "·".to_string() };
        format!("{dot}{}", " ".repeat(w - 1))
    } else if color {
        paint(BG[l - 1], FG[l - 1], &" ".repeat(w))
    } else {
        // One glyph and a gap, so neighbouring cells stay distinct.
        format!("{}{}", SHADE[l], " ".repeat(w - 1))
    }
}

/// Put labels at column positions, skipping any that would touch the
/// previous one.
fn place_labels(labels: &[(usize, String)]) -> String {
    let mut s = String::new();
    let mut len = 0;
    let mut free = 0;
    for (pos, text) in labels {
        if *pos < free {
            continue;
        }
        s.push_str(&" ".repeat(pos - len));
        s.push_str(text);
        len = pos + text.chars().count();
        free = len + 1;
    }
    s
}

fn weekday_names(ws: WeekStart) -> [&'static str; 7] {
    let mut names = WEEKDAYS;
    if ws == WeekStart::Sun {
        names.rotate_right(1);
    }
    names
}

// ---------------------------------------------------------- day calendar

struct Block {
    year: i32,
    /// First day of the week that contains Jan 1; column 0 of the year.
    base: NaiveDate,
    /// First and last day shown (clipped to the data's range).
    lo: NaiveDate,
    hi: NaiveDate,
    sc: usize,
    ec: usize,
}

impl Block {
    fn col(&self, d: NaiveDate) -> usize {
        ((d - self.base).num_days() / 7) as usize
    }
}

fn day_calendar(data: &DateData, o: &RenderOpts, out: &mut impl Write) -> io::Result<usize> {
    let ws = data.week_start;
    let (first, last) = (data.first(), data.last());
    let max = data.days().values().copied().max().unwrap_or(0);
    let years: BTreeSet<i32> = data.days().keys().map(|d| d.year()).collect();

    let blocks: Vec<Block> = years
        .iter()
        .map(|&year| {
            let jan1 = NaiveDate::from_ymd_opt(year, 1, 1).expect("valid");
            let dec31 = NaiveDate::from_ymd_opt(year, 12, 31).expect("valid");
            let mut b = Block {
                year,
                base: jan1 - Duration::days(days_since_week_start(jan1, ws)),
                lo: jan1.max(first),
                hi: dec31.min(last),
                sc: 0,
                ec: 0,
            };
            b.sc = b.col(b.lo);
            b.ec = b.col(b.hi);
            b
        })
        .collect();

    let widest = blocks.iter().map(|b| b.ec - b.sc + 1).max().unwrap_or(1);
    let cw = if LABEL_W + widest * 2 <= o.width {
        2
    } else {
        1
    };
    let names = weekday_names(ws);

    for (i, b) in blocks.iter().enumerate() {
        if i > 0 {
            writeln!(out)?;
        }

        let mut labels: Vec<(usize, String)> = Vec::new();
        for m in 0..12u32 {
            let m1 = NaiveDate::from_ymd_opt(b.year, m + 1, 1).expect("valid");
            if m1 >= b.lo && m1 <= b.hi {
                labels.push(((b.col(m1) - b.sc) * cw, MONTHS[m as usize].to_string()));
            }
        }
        // A range that starts mid-month still names that month.
        if labels.first().is_none_or(|(p, _)| *p != 0) {
            labels.insert(0, (0, MONTHS[b.lo.month0() as usize].to_string()));
        }
        writeln!(out, "{:<4}   {}", b.year, place_labels(&labels))?;

        for (r, name) in names.iter().enumerate() {
            let mut line = format!("{name:<4} │ ");
            for c in b.sc..=b.ec {
                let d = b.base + Duration::days((c * 7 + r) as i64);
                let in_range = d.year() == b.year && d >= first && d <= last;
                let count = in_range.then(|| data.day_count(d));
                line.push_str(&cell(count, max, cw, false, o.color));
            }
            writeln!(out, "{}", line.trim_end())?;
        }
    }
    Ok(max)
}

// --------------------------------------------------------------- matrices

enum Header {
    /// One label per column (aligned with the cell).
    PerColumn(Vec<String>),
    /// A few labels at given column positions.
    Sparse(Vec<(usize, String)>),
}

struct Matrix {
    corner: &'static str,
    /// Width of the row label.
    lw: usize,
    labels: Vec<String>,
    cells: Vec<Vec<Option<usize>>>,
    header: Header,
}

fn build(
    mut rows: BTreeMap<i32, Vec<Option<usize>>>,
    label: impl Fn(i32) -> String,
    lw: usize,
    corner: &'static str,
    header: Header,
) -> Matrix {
    if rows.len() > MAX_ROWS {
        rows.retain(|_, r| r.iter().flatten().any(|c| *c > 0));
    }
    Matrix {
        corner,
        lw,
        labels: rows.keys().map(|k| label(*k)).collect(),
        cells: rows.into_values().collect(),
        header,
    }
}

fn matrix_for(data: &DateData, period: Period) -> Matrix {
    let counts = data.per_period(period);
    let first = *counts.keys().next().expect("non-empty");
    let last = *counts.keys().next_back().expect("non-empty");
    let count_at = |d: NaiveDate| Some(counts.get(&d).copied().unwrap_or(0));
    let mut rows: BTreeMap<i32, Vec<Option<usize>>> = BTreeMap::new();

    match period {
        Period::Week => {
            // A week belongs to the year of its Thursday (the ISO rule), so
            // the week of Mon 29 Dec that contains 1 Jan is week 1 of the
            // new year, and column n is week n+1.
            let to_thursday = Duration::days(if data.week_start == WeekStart::Sun {
                4
            } else {
                3
            });
            let mut d = first;
            while d <= last {
                let thu = d + to_thursday;
                let row = rows.entry(thu.year()).or_insert_with(|| vec![None; 53]);
                row[thu.ordinal0() as usize / 7] = count_at(d);
                d += Duration::days(7);
            }
            let ticks = [1, 10, 20, 30, 40, 50];
            let header = Header::Sparse(ticks.iter().map(|t| (t - 1, t.to_string())).collect());
            build(rows, |y| y.to_string(), 4, "week", header)
        }
        Period::Month => {
            let mut d = first;
            while d <= last {
                let row = rows.entry(d.year()).or_insert_with(|| vec![None; 12]);
                row[d.month0() as usize] = count_at(d);
                d = d.checked_add_months(Months::new(1)).expect("in range");
            }
            let header = Header::PerColumn(MONTHS.iter().map(|m| m.to_string()).collect());
            build(rows, |y| y.to_string(), 4, "", header)
        }
        Period::Year => {
            for y in first.year()..=last.year() {
                let d = NaiveDate::from_ymd_opt(y, 1, 1).expect("valid");
                let row = rows
                    .entry(y.div_euclid(10) * 10)
                    .or_insert_with(|| vec![None; 10]);
                row[y.rem_euclid(10) as usize] = count_at(d);
            }
            let header = Header::PerColumn((0..10).map(|i| i.to_string()).collect());
            build(rows, |decade| format!("{decade}s"), 5, "", header)
        }
        Period::Day => unreachable!("days use the calendar layout"),
    }
}

fn render_matrix(m: &Matrix, o: &RenderOpts, out: &mut impl Write) -> io::Result<usize> {
    let ncols = m.cells[0].len();
    let max = m
        .cells
        .iter()
        .flatten()
        .flatten()
        .copied()
        .max()
        .unwrap_or(0);
    let totals: Vec<usize> = m.cells.iter().map(|r| r.iter().flatten().sum()).collect();
    let tw = totals.iter().max().copied().unwrap_or(0).to_string().len();
    // "label │ " ... " │ total"
    let fixed = m.lw + 3 + 3 + tw;

    // Cell width, and whether the cells have room to show their counts.
    let (w, numbers) = match &m.header {
        Header::PerColumn(h) => {
            let hw = h.iter().map(|s| s.chars().count()).max().unwrap_or(1);
            let dw = hw.max(max.to_string().len());
            if fixed + ncols * (dw + 1) <= o.width {
                (dw + 1, true)
            } else {
                (hw + 1, false)
            }
        }
        Header::Sparse(_) => (if fixed + ncols * 2 <= o.width { 2 } else { 1 }, false),
    };

    let head = match &m.header {
        Header::PerColumn(h) => h
            .iter()
            .map(|s| format!("{:>width$} ", s, width = w - 1))
            .collect::<String>(),
        Header::Sparse(l) => {
            let at: Vec<_> = l.iter().map(|(c, t)| (c * w, t.clone())).collect();
            place_labels(&at)
        }
    };
    writeln!(
        out,
        "{}",
        format!("{:<lw$}   {head}", m.corner, lw = m.lw).trim_end()
    )?;

    for ((label, row), total) in m.labels.iter().zip(&m.cells).zip(&totals) {
        let cells: String = row
            .iter()
            .map(|c| cell(*c, max, w, numbers, o.color))
            .collect();
        writeln!(out, "{label:<lw$} │ {cells} │ {total:>tw$}", lw = m.lw)?;
    }
    Ok(max)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    fn render(dates: &[NaiveDate], p: Period, ws: WeekStart, width: usize) -> String {
        let data = DateData::new(dates, 0, ws);
        let mut buf = Vec::new();
        render_heat(
            &data,
            p,
            &RenderOpts {
                width,
                color: false,
            },
            &mut buf,
        )
        .unwrap();
        String::from_utf8(buf).unwrap()
    }

    #[test]
    fn levels() {
        assert_eq!(level(0, 12), 0);
        assert_eq!(level(1, 12), 1);
        assert_eq!(level(3, 12), 1);
        assert_eq!(level(4, 12), 2);
        assert_eq!(level(12, 12), 4);
        assert_eq!(level(1, 1_000_000), 1);
        assert_eq!(level(5, 0), 0);
    }

    #[test]
    fn level_ranges_match_levels() {
        assert_eq!(level_range(1, 12), Some((1, 3)));
        assert_eq!(level_range(4, 12), Some((10, 12)));
        // With max 2 only two levels are reachable.
        assert_eq!(level_range(1, 2), None);
        assert_eq!(level_range(2, 2), Some((1, 1)));
        assert_eq!(level_range(4, 2), Some((2, 2)));
        // Every count lands in the range of its own level.
        for max in 1..60 {
            for c in 1..=max {
                let (lo, hi) = level_range(level(c, max), max).unwrap();
                assert!((lo..=hi).contains(&c), "count {c} of max {max}");
            }
        }
    }

    #[test]
    fn labels_do_not_overlap() {
        let l = vec![
            (0, "Jan".to_string()),
            (2, "Feb".to_string()),
            (4, "Mar".to_string()),
        ];
        assert_eq!(place_labels(&l), "Jan Mar");
    }

    #[test]
    fn calendar_for_one_week() {
        // Mon 14th twice (the maximum), Sun 20th once.
        let text = render(
            &[d(2026, 12, 14), d(2026, 12, 14), d(2026, 12, 20)],
            Period::Day,
            WeekStart::Mon,
            80,
        );
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "2026   Dec");
        assert_eq!(lines[1], "Mon  │ █");
        assert_eq!(lines[2], "Tue  │ ·");
        assert_eq!(lines[7], "Sun  │ ▒");
        assert!(text.contains("█ 2"), "{text}");
        assert!(text.contains("3 dates from 2026-12-14 to 2026-12-20"));
    }

    #[test]
    fn sunday_start_rotates_the_rows() {
        let text = render(&[d(2026, 12, 20)], Period::Day, WeekStart::Sun, 80);
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines[1].starts_with("Sun  │ █"), "{}", lines[1]);
        assert!(lines[2].starts_with("Mon"));
    }

    #[test]
    fn calendar_cells_outside_the_range_are_blank() {
        // Wed 2026-12-16 .. Fri 2026-12-18: Mon/Tue and Sat/Sun are outside.
        let text = render(
            &[d(2026, 12, 16), d(2026, 12, 18)],
            Period::Day,
            WeekStart::Mon,
            80,
        );
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[1], "Mon  │"); // blank cell, trimmed
        assert_eq!(lines[3], "Wed  │ █");
        assert_eq!(lines[4], "Thu  │ ·");
        assert_eq!(lines[5], "Fri  │ █");
        assert_eq!(lines[6], "Sat  │");
    }

    #[test]
    fn calendar_has_one_block_per_year_with_data() {
        let text = render(
            &[d(2024, 3, 1), d(2026, 3, 1)],
            Period::Day,
            WeekStart::Mon,
            80,
        );
        let headers: Vec<&str> = text.lines().filter(|l| l.starts_with("20")).collect();
        assert_eq!(headers.len(), 2);
        assert!(headers[0].starts_with("2024"));
        assert!(headers[1].starts_with("2026"));
    }

    #[test]
    fn calendar_fits_narrow_terminals() {
        let dates = [d(2026, 1, 1), d(2026, 12, 31)];
        let wide = render(&dates, Period::Day, WeekStart::Mon, 120);
        let narrow = render(&dates, Period::Day, WeekStart::Mon, 70);
        let w = |t: &str| t.lines().map(|l| l.chars().count()).max().unwrap();
        assert!(w(&wide) > 100);
        assert!(w(&narrow) <= 70, "{}", w(&narrow));
    }

    #[test]
    fn month_grid_shows_counts_and_totals() {
        let dates = [
            d(2025, 1, 5),
            d(2025, 1, 9),
            d(2025, 1, 20),
            d(2025, 3, 1),
            d(2026, 2, 2),
            d(2026, 2, 3),
        ];
        let text = render(&dates, Period::Month, WeekStart::Mon, 80);
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines[0].contains("Jan") && lines[0].contains("Dec"));
        // 2025: Jan=3, Feb=0, Mar=1, total 4; Jan 2025 is the max, so it gets the top shade.
        assert!(lines[1].starts_with("2025 │   3█ "), "{}", lines[1]);
        assert!(lines[1].ends_with("│ 4"), "{}", lines[1]);
        assert!(lines[1].starts_with("2025 │   3█  ·   1▒"), "{}", lines[1]);
        // 2026: Jan is inside the range but empty (a dot), Feb has the 2 dates,
        // and everything after the last date is outside the range (blank).
        assert!(lines[2].ends_with("│ 2"), "{}", lines[2]);
        let cells = |line: &str| -> Vec<String> {
            let chars: Vec<char> = line.chars().skip(7).collect(); // after "2026 │ "
            chars
                .chunks(4)
                .take(12)
                .map(|c| c.iter().collect())
                .collect()
        };
        let row = cells(lines[2]);
        assert_eq!(row[0], "  · ");
        assert_eq!(row[1], "  2▓");
        assert_eq!(row[2], "    ");
        assert!(text.contains("6 dates from 2025-01-05 to 2026-02-03"));
    }

    #[test]
    fn month_grid_leaves_months_before_the_first_date_blank() {
        let text = render(
            &[d(2025, 3, 10), d(2025, 3, 11)],
            Period::Month,
            WeekStart::Mon,
            80,
        );
        let row = text.lines().nth(1).unwrap();
        let chars: Vec<char> = row.chars().skip(7).collect();
        let cell = |i: usize| chars[i * 4..i * 4 + 4].iter().collect::<String>();
        assert_eq!(cell(0), "    "); // Jan: before the data
        assert_eq!(cell(1), "    "); // Feb
        assert_eq!(cell(2), "  2█"); // Mar
        assert_eq!(cell(3), "    "); // Apr: after the data
    }

    #[test]
    fn month_grid_without_room_for_numbers_uses_shading() {
        let dates = [d(2025, 1, 1), d(2025, 1, 2), d(2025, 3, 1)];
        let text = render(&dates, Period::Month, WeekStart::Mon, 30);
        let row = text.lines().nth(1).unwrap();
        // Jan has 2 (top level), Feb is empty, Mar has 1 (half of the max).
        assert!(row.starts_with("2025 │ █   ·   ▒   "), "{row}");
    }

    #[test]
    fn week_grid_follows_iso_weeks() {
        // Mon 22 Dec 2025 is ISO week 52 of 2025. Thu 1 Jan 2026 sits in the
        // week that starts Mon 29 Dec: that week is week 1 of 2026, not a
        // stray cell at the end of 2025.
        let text = render(
            &[d(2025, 12, 22), d(2026, 1, 1), d(2026, 1, 13)],
            Period::Week,
            WeekStart::Mon,
            120, // wide enough for 2-column cells
        );
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines[0].starts_with("week"));
        assert!(lines[1].starts_with("2025 │"));
        assert!(lines[2].starts_with("2026 │"));
        assert!(lines[1].ends_with("│ 1"), "{}", lines[1]);
        assert!(lines[2].ends_with("│ 2"), "{}", lines[2]);

        let cells = |line: &str| -> Vec<char> {
            line.chars().skip(7).take(53 * 2).collect::<Vec<_>>() // after "2026 │ "
        };
        let w2026 = cells(lines[2]);
        // Every busy week has exactly 1 date, so each is at the top level.
        assert_eq!(w2026[0], '█'); // week 1: the 29 Dec – 4 Jan week
        assert_eq!(w2026[2], '·'); // week 2: in range, empty
        assert_eq!(w2026[4], '█'); // week 3: 12 – 18 Jan
        let w2025 = cells(lines[1]);
        assert_eq!(w2025[51 * 2], '█'); // week 52
        assert_eq!(w2025[0], ' '); // before the first date: blank
    }

    #[test]
    fn week_numbers_match_the_iso_calendar() {
        // The grid's column must equal chrono's ISO week for Monday weeks.
        for (y, m, day) in [
            (2026, 1, 1),
            (2026, 12, 31),
            (2027, 1, 3),
            (2020, 12, 31),
            (2021, 1, 3),
        ] {
            let date = d(y, m, day);
            let start = date - Duration::days(days_since_week_start(date, WeekStart::Mon));
            let thu = start + Duration::days(3);
            assert_eq!(thu.ordinal0() / 7 + 1, date.iso_week().week(), "{date}");
            assert_eq!(thu.year(), date.iso_week().year(), "{date}");
        }
    }

    #[test]
    fn year_grid_groups_decades() {
        let text = render(
            &[d(1999, 6, 1), d(2001, 1, 1), d(2001, 2, 1), d(2008, 8, 8)],
            Period::Year,
            WeekStart::Mon,
            80,
        );
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines[1].starts_with("1990s │"));
        assert!(lines[1].ends_with("│ 1"), "{}", lines[1]);
        assert!(lines[2].starts_with("2000s │"));
        assert!(lines[2].ends_with("│ 3"), "{}", lines[2]);
    }

    #[test]
    fn color_output_uses_background_colors() {
        let data = DateData::new(&[d(2026, 12, 14), d(2026, 12, 14)], 0, WeekStart::Mon);
        let mut buf = Vec::new();
        let o = RenderOpts {
            width: 80,
            color: true,
        };
        render_heat(&data, Period::Day, &o, &mut buf).unwrap();
        let text = String::from_utf8(buf).unwrap();
        assert!(text.contains("\x1b[48;5;41m"), "{text:?}");
    }
}
